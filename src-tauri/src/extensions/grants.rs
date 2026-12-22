use crate::extensions::manifest::{
    is_ssrf_blocked_host, is_ssrf_blocked_ip, normalize_http_origin, strip_ipv6_brackets,
    validate_http_method, ApprovedOriginEntry, ExtApproveOriginRequest, ExtError,
    ExtensionGrantRecord, ExtensionGrantStatus, ExtensionManifestV1, ManifestCapability,
    PendingOriginPrompt,
};
use crate::store::{ExtensionGrantRow, Store};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::Duration;
use url::Url;

const DNS_PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(5);

/// Deterministic SHA-256 capability fingerprint per Spec 4.1.3:
/// `hex(SHA-256("keel-ext-cap-v1:{ext_id}:{canonical_caps_json}"))`.
pub fn compute_capability_fingerprint(ext_id: &str, caps: &[ManifestCapability]) -> String {
    let mut normalized: Vec<(&'static str, String)> = Vec::with_capacity(caps.len());

    for cap in caps {
        let (kind, val) = match cap {
            ManifestCapability::StorageOwn
            | ManifestCapability::SecretsOwn
            | ManifestCapability::SettingsOwn
            | ManifestCapability::NotificationsShow
            | ManifestCapability::ShellOpenExternal
            | ManifestCapability::NavigationOpen
            | ManifestCapability::BotsList => {
                let k = cap.kind_name();
                let mut m = Map::new();
                m.insert("kind".to_string(), Value::String(k.to_string()));
                (k, Value::Object(m))
            }
            ManifestCapability::NetworkHttp {
                allow_setting_origins,
                allow_static_origins,
                methods,
            } => {
                let setting_set: BTreeSet<String> = allow_setting_origins
                    .iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let static_set: BTreeSet<String> = allow_static_origins
                    .iter()
                    .filter_map(|s| normalize_http_origin(s).ok())
                    .collect();
                let method_set: BTreeSet<String> = methods
                    .iter()
                    .map(|m| m.trim().to_ascii_uppercase())
                    .filter(|m| !m.is_empty())
                    .collect();

                let mut m = Map::new();
                m.insert(
                    "allowSettingOrigins".to_string(),
                    Value::Array(setting_set.into_iter().map(Value::String).collect()),
                );
                m.insert(
                    "allowStaticOrigins".to_string(),
                    Value::Array(static_set.into_iter().map(Value::String).collect()),
                );
                m.insert("kind".to_string(), Value::String("network:http".to_string()));
                m.insert(
                    "methods".to_string(),
                    Value::Array(method_set.into_iter().map(Value::String).collect()),
                );
                ("network:http", Value::Object(m))
            }
            ManifestCapability::BotsDispatch { allow_todo_create } => {
                let mut m = Map::new();
                m.insert(
                    "allowTodoCreate".to_string(),
                    Value::Bool(*allow_todo_create),
                );
                m.insert(
                    "kind".to_string(),
                    Value::String("bots:dispatch".to_string()),
                );
                ("bots:dispatch", Value::Object(m))
            }
        };
        let compact = serde_json::to_string(&val).unwrap_or_else(|_| "{}".to_string());
        normalized.push((kind, compact));
    }

    normalized.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(&b.1)));
    normalized.dedup();

    let canonical_caps_json = format!(
        "[{}]",
        normalized
            .into_iter()
            .map(|(_, s)| s)
            .collect::<Vec<_>>()
            .join(",")
    );

    let payload = format!("keel-ext-cap-v1:{ext_id}:{canonical_caps_json}");
    hex::encode(Sha256::digest(payload.as_bytes()))
}

pub fn resolve_grant_status(
    caps: &[ManifestCapability],
    current_fingerprint: &str,
    grant_row: Option<&ExtensionGrantRow>,
) -> ExtensionGrantStatus {
    if caps.is_empty() {
        return ExtensionGrantStatus::NotRequired;
    }
    if let Some(row) = grant_row {
        if row.capability_fingerprint == current_fingerprint {
            return ExtensionGrantStatus::Granted;
        }
    }
    ExtensionGrantStatus::GrantPending
}

pub fn parse_granted_capabilities(row: Option<&ExtensionGrantRow>) -> Vec<ManifestCapability> {
    row.and_then(|r| {
        serde_json::from_str::<Vec<ManifestCapability>>(&r.granted_capabilities_json).ok()
    })
    .unwrap_or_default()
}

pub fn parse_approved_origins(row: Option<&ExtensionGrantRow>) -> Vec<ApprovedOriginEntry> {
    row.and_then(|r| {
        serde_json::from_str::<Vec<ApprovedOriginEntry>>(&r.approved_origins_json).ok()
    })
    .unwrap_or_default()
}

pub fn manifest_network_cap(
    manifest: &ExtensionManifestV1,
) -> Option<(&[String], &[String], &[String])> {
    manifest.capabilities.iter().find_map(|cap| match cap {
        ManifestCapability::NetworkHttp {
            allow_setting_origins,
            allow_static_origins,
            methods,
        } => Some((
            allow_setting_origins.as_slice(),
            allow_static_origins.as_slice(),
            methods.as_slice(),
        )),
        _ => None,
    })
}

/// Compute setting-backed origins that are configured by the user (and not SSRF-blocked)
/// but not yet approved in `extension_grants.approved_origins_json`.
pub fn compute_pending_origins(
    manifest: &ExtensionManifestV1,
    merged_settings: &Map<String, Value>,
    approved_origins: &[ApprovedOriginEntry],
) -> Vec<PendingOriginPrompt> {
    let Some((allow_setting_origins, _, declared_methods)) = manifest_network_cap(manifest) else {
        return Vec::new();
    };
    let req_methods: Vec<String> = declared_methods
        .iter()
        .map(|m| m.trim().to_ascii_uppercase())
        .collect();
    let mut pending = Vec::new();

    for setting_key in allow_setting_origins {
        let Some(raw_val) = merged_settings
            .get(setting_key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Ok(origin) = normalize_http_origin(raw_val) else {
            continue;
        };
        if let Ok(parsed) = Url::parse(&origin) {
            if parsed.host_str().is_some_and(is_ssrf_blocked_host) {
                continue;
            }
        }
        let already_approved = approved_origins.iter().any(|entry| {
            entry.origin == origin
                && req_methods
                    .iter()
                    .all(|m| entry.methods.iter().any(|em| em.eq_ignore_ascii_case(m)))
        });
        if !already_approved {
            pending.push(PendingOriginPrompt {
                setting_key: setting_key.clone(),
                origin,
                methods: req_methods.clone(),
            });
        }
    }
    pending
}

/// Persist user approval of the extension's current capability fingerprint.
pub fn approve_extension_capabilities(
    store: &Store,
    manifest: &ExtensionManifestV1,
) -> Result<ExtensionGrantRow, ExtError> {
    let now = chrono::Utc::now().to_rfc3339();
    let fp = compute_capability_fingerprint(&manifest.id, &manifest.capabilities);
    let existing = store
        .get_extension_grant(&manifest.id)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取授权记录失败: {e}")))?;

    let approved_origins_json = existing
        .as_ref()
        .map(|r| r.approved_origins_json.clone())
        .unwrap_or_else(|| "[]".to_string());
    let granted_capabilities_json =
        serde_json::to_string(&manifest.capabilities).unwrap_or_else(|_| "[]".to_string());

    let row = ExtensionGrantRow {
        ext_id: manifest.id.clone(),
        capability_fingerprint: fp,
        granted_capabilities_json,
        approved_origins_json,
        granted_at: existing
            .as_ref()
            .map(|r| r.granted_at.clone())
            .unwrap_or_else(|| now.clone()),
        updated_at: now,
    };
    store
        .upsert_extension_grant(&row)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("写入授权记录失败: {e}")))?;
    Ok(row)
}

/// Async SSRF + DNS preflight check for `ext_approve_origin` (non-blocking, bounded to 5s).
pub async fn preflight_origin_ssrf(origin_raw: &str) -> Result<(), ExtError> {
    let parsed_raw = Url::parse(origin_raw.trim()).map_err(|err| {
        ExtError::new(
            "ERR_INVALID_PARAMS",
            format!("非法的 Origin '{origin_raw}': {err}"),
        )
    })?;
    let host = parsed_raw
        .host_str()
        .ok_or_else(|| ExtError::new("ERR_INVALID_PARAMS", "Origin 缺少主机名"))?;
    if is_ssrf_blocked_host(host) {
        return Err(ExtError::new(
            "ERR_SSRF_BLOCKED",
            format!("目标主机 '{host}' 命中 SSRF 封禁规则，拒绝授权"),
        ));
    }
    let clean_host = strip_ipv6_brackets(host);
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        if is_ssrf_blocked_ip(ip) {
            return Err(ExtError::new(
                "ERR_SSRF_BLOCKED",
                format!("目标地址 '{clean_host}' 命中 SSRF 封禁规则，拒绝授权"),
            ));
        }
        return Ok(());
    }

    let port = parsed_raw
        .port_or_known_default()
        .unwrap_or(if parsed_raw.scheme() == "https" { 443 } else { 80 });
    if let Ok(Ok(addrs)) =
        tokio::time::timeout(DNS_PREFLIGHT_TIMEOUT, tokio::net::lookup_host((clean_host, port)))
            .await
    {
        for addr in addrs {
            if is_ssrf_blocked_ip(addr.ip()) {
                return Err(ExtError::new(
                    "ERR_SSRF_BLOCKED",
                    format!("目标主机 '{clean_host}' 解析到封禁地址，拒绝授权"),
                ));
            }
        }
    }
    Ok(())
}

/// Persist origin approval or revocation into SQLite (sync helper meant for `spawn_blocking`).
pub fn persist_origin_grant(
    store: &Store,
    manifest: &ExtensionManifestV1,
    req: &ExtApproveOriginRequest,
) -> Result<ExtensionGrantRecord, ExtError> {
    let (allow_setting_origins, allow_static_origins, declared_methods) =
        manifest_network_cap(manifest).ok_or_else(|| {
            ExtError::new(
                "ERR_CAPABILITY_DENIED",
                format!("扩展 '{}' 未声明 network:http 能力", manifest.id),
            )
        })?;

    let normalized_origin = normalize_http_origin(&req.origin)?;

    if !req.revoke {
        let setting_key_clean = req
            .setting_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(sk) = setting_key_clean {
            if !allow_setting_origins.iter().any(|k| k == sk) {
                return Err(ExtError::new(
                    "ERR_INVALID_PARAMS",
                    format!("settingKey '{sk}' 未在 network:http.allowSettingOrigins 中声明"),
                ));
            }
        } else {
            let matches_static = allow_static_origins.iter().any(|s| {
                normalize_http_origin(s)
                    .map(|o| o == normalized_origin)
                    .unwrap_or(false)
            });
            if !matches_static && allow_setting_origins.is_empty() {
                return Err(ExtError::new(
                    "ERR_CAPABILITY_DENIED",
                    format!(
                        "Origin '{normalized_origin}' 未在扩展清单 allowStaticOrigins 中声明"
                    ),
                ));
            }
        }
    }

    let declared_upper: BTreeSet<String> = declared_methods
        .iter()
        .map(|m| m.trim().to_ascii_uppercase())
        .collect();
    let effective_methods: Vec<String> = if req.revoke {
        Vec::new()
    } else if req.methods.is_empty() {
        declared_upper.iter().cloned().collect()
    } else {
        let mut set = BTreeSet::new();
        for m in &req.methods {
            let norm = validate_http_method(m)?;
            if !declared_upper.contains(&norm) {
                return Err(ExtError::new(
                    "ERR_METHOD_NOT_ALLOWED",
                    format!("方法 '{norm}' 未在扩展清单 network:http.methods 中声明"),
                ));
            }
            set.insert(norm);
        }
        set.into_iter().collect()
    };

    let now = chrono::Utc::now().to_rfc3339();
    let existing = store
        .get_extension_grant(&manifest.id)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("读取授权记录失败: {e}")))?;

    let mut approved = parse_approved_origins(existing.as_ref());
    if req.revoke {
        approved.retain(|e| e.origin != normalized_origin);
    } else {
        approved.retain(|e| e.origin != normalized_origin);
        approved.push(ApprovedOriginEntry {
            origin: normalized_origin,
            methods: effective_methods,
            setting_key: req
                .setting_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            approved_at: now.clone(),
        });
        approved.sort_by(|a, b| a.origin.cmp(&b.origin));
    }

    let approved_origins_json =
        serde_json::to_string(&approved).unwrap_or_else(|_| "[]".to_string());

    let (cap_fp, granted_caps_json, granted_at) = match existing {
        Some(row) => (
            row.capability_fingerprint,
            row.granted_capabilities_json,
            row.granted_at,
        ),
        None => (String::new(), "[]".to_string(), now.clone()),
    };

    let updated = ExtensionGrantRow {
        ext_id: manifest.id.clone(),
        capability_fingerprint: cap_fp.clone(),
        granted_capabilities_json: granted_caps_json,
        approved_origins_json,
        granted_at,
        updated_at: now.clone(),
    };
    store
        .upsert_extension_grant(&updated)
        .map_err(|e| ExtError::new("ERR_INTERNAL", format!("保存域名授权失败: {e}")))?;

    Ok(ExtensionGrantRecord {
        ext_id: manifest.id.clone(),
        capability_fingerprint: cap_fp,
        approved_origins: approved,
        updated_at: now,
    })
}

/// Convenience async wrapper combining SSRF DNS preflight and SQLite persistence.
pub async fn approve_or_revoke_origin(
    store: &Store,
    manifest: &ExtensionManifestV1,
    req: &ExtApproveOriginRequest,
) -> Result<ExtensionGrantRecord, ExtError> {
    if manifest_network_cap(manifest).is_none() {
        return Err(ExtError::new(
            "ERR_CAPABILITY_DENIED",
            format!("扩展 '{}' 未声明 network:http 能力", manifest.id),
        ));
    }
    if !req.revoke {
        preflight_origin_ssrf(&req.origin).await?;
    }
    persist_origin_grant(store, manifest, req)
}

/// Build the structured detail payload for `ERR_ORIGIN_APPROVAL_REQUIRED`.
pub fn origin_approval_detail(
    origin: &str,
    setting_key: Option<&str>,
    methods: &[String],
) -> Value {
    json!({
        "origin": origin,
        "settingKey": setting_key,
        "methods": methods,
    })
}

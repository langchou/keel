use crate::remote::event_bus::SeqEventBus;
use crate::remote::p2p::P2pServerConfig;
use crate::store::Store;
use crate::traits::StoreApi;
use crate::types::PushWebhookTestResult;
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

const PUSH_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT_BLIND_PUSHES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlindPushKind {
    Permission,
    Decision,
    Done,
    Test,
}

impl BlindPushKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Decision => "decision",
            Self::Done => "done",
            Self::Test => "test",
        }
    }
}

/// Sanitized blind push notification payload.
/// NEVER includes source code, diff lines, command strings, prompts, or file contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlindPushNotification {
    pub host_name: String,
    pub kind: BlindPushKind,
    pub title: String,
    pub subtitle: String,
    pub deep_link: String,
    pub timestamp: String,
}

pub fn default_host_name() -> String {
    P2pServerConfig::default().host_name
}

fn sanitize_host_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    if cleaned.is_empty() {
        "keel-host".to_string()
    } else {
        cleaned
    }
}

fn sanitize_thread_id(raw: Option<&str>) -> Option<String> {
    let id = raw?.trim();
    if id.is_empty() || id.len() > 64 {
        return None;
    }
    if id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Some(id.to_string())
    } else {
        None
    }
}

fn sanitize_engine_label(raw: Option<&str>) -> Option<&'static str> {
    match raw?.trim().to_ascii_uppercase().as_str() {
        "AGY" | "ANTIGRAVITY" => Some("Antigravity"),
        "CDX" | "CODEX" => Some("Codex"),
        "CLAUDE" | "CLAUDECODE" | "CLAUDE-CODE" => Some("Claude Code"),
        "OPENCODE" => Some("OpenCode"),
        "GOOSE" => Some("Goose"),
        "GEMINI" | "GEMINICLI" => Some("Gemini"),
        _ => None,
    }
}

fn sanitize_bot_handle(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim().trim_start_matches('@');
    if trimmed.is_empty() || trimmed.len() > 32 {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn parse_positive_seq_str(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let without_scheme = trimmed
        .strip_prefix("keel://todo/")
        .or_else(|| trimmed.strip_prefix("KEEL://TODO/"))
        .unwrap_or(trimmed);
    let clean = without_scheme
        .strip_prefix('#')
        .unwrap_or(without_scheme)
        .trim();
    if !clean.is_empty() && clean.bytes().all(|b| b.is_ascii_digit()) {
        clean.parse::<i64>().ok().filter(|&n| n > 0)
    } else {
        None
    }
}

fn extract_todo_seq_from_payload(payload: &Value) -> Option<i64> {
    let qset = payload.get("questionSet").or_else(|| payload.get("question_set"));
    for candidate in [
        payload.get("todoSeq"),
        payload.get("todo_seq"),
        payload.get("seq"),
        qset.and_then(|q| q.get("todoSeq")),
        qset.and_then(|q| q.get("todo_seq")),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(n) = candidate.as_i64().filter(|&n| n > 0) {
            return Some(n);
        }
        if let Some(s) = candidate.as_str().and_then(parse_positive_seq_str) {
            return Some(s);
        }
    }
    for id_cand in [
        payload.get("todoId"),
        payload.get("todo_id"),
        qset.and_then(|q| q.get("todoId")),
        qset.and_then(|q| q.get("todo_id")),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(s) = id_cand.as_str().and_then(parse_positive_seq_str) {
            return Some(s);
        }
    }
    None
}

fn extract_todo_id_from_payload(payload: &Value) -> Option<String> {
    let qset = payload.get("questionSet").or_else(|| payload.get("question_set"));
    [
        payload.get("todoId"),
        payload.get("todo_id"),
        qset.and_then(|q| q.get("todoId")),
        qset.and_then(|q| q.get("todo_id")),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string)
}

fn extract_bot_handle_from_payload(payload: &Value) -> Option<String> {
    let qset = payload.get("questionSet").or_else(|| payload.get("question_set"));
    let raw = payload
        .get("botHandle")
        .or_else(|| payload.get("bot_handle"))
        .or_else(|| payload.get("handle"))
        .or_else(|| qset.and_then(|q| q.get("botHandle")))
        .or_else(|| qset.and_then(|q| q.get("bot_handle")))
        .and_then(Value::as_str);
    sanitize_bot_handle(raw)
}

fn extract_thread_id(payload: &Value) -> Option<String> {
    let qset = payload.get("questionSet").or_else(|| payload.get("question_set"));
    let raw = payload
        .get("threadId")
        .or_else(|| payload.get("thread_id"))
        .or_else(|| qset.and_then(|q| q.get("threadId")))
        .or_else(|| qset.and_then(|q| q.get("thread_id")))
        .and_then(Value::as_str);
    sanitize_thread_id(raw)
}

fn make_deep_link(thread_id: Option<&str>) -> String {
    match thread_id {
        Some(id) if !id.is_empty() => format!("keel://thread/{id}"),
        _ => "keel://home".to_string(),
    }
}

fn has_pending_decision(payload: &Value) -> bool {
    if let Some(count) = payload
        .get("pendingCount")
        .or_else(|| payload.get("pending_count"))
        .and_then(Value::as_u64)
    {
        return count > 0;
    }
    if let Some(flag) = payload
        .get("hasPending")
        .or_else(|| payload.get("has_pending"))
        .and_then(Value::as_bool)
    {
        return flag;
    }
    if let Some(resolved) = payload.get("resolved") {
        return resolved.is_null();
    }
    if let Some(decision) = payload.get("decision") {
        if let Some(resolved) = decision.get("resolved") {
            return resolved.is_null();
        }
        return true;
    }
    if let Some(decisions) = payload.get("decisions").and_then(Value::as_array) {
        return decisions
            .iter()
            .any(|d| d.get("resolved").map_or(true, Value::is_null));
    }
    true
}

fn lookup_todo_seq_and_handle_lightweight(store: &Store, todo_id: &str) -> Option<(i64, String)> {
    use rusqlite::{OpenFlags, OptionalExtension};
    let conn = rusqlite::Connection::open_with_flags(
        store.data_dir().join("keel.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let _ = conn.execute_batch("PRAGMA busy_timeout = 5000;");
    conn.query_row(
        "SELECT seq, bot_handle FROM bot_todos WHERE id = ?1",
        rusqlite::params![todo_id],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

fn is_blind_push_candidate_event(event: &str) -> bool {
    matches!(
        event,
        "qa:questions_created"
            | "acp:permission_request"
            | "store:decisions_updated"
            | "swarm:decision_requested"
            | "bot:run_notify"
    )
}

/// Convert a kernel event into a strictly sanitized blind push notification (if applicable).
/// Zero source code, command text, prompts, question stems, options, or todo titles are copied.
pub fn build_blind_push_for_event(
    host_name: &str,
    event: &str,
    payload: &Value,
) -> Option<BlindPushNotification> {
    build_blind_push_for_event_with_store(host_name, event, payload, None)
}

/// Store-backed variant used by `spawn_blind_push_observer` so `qa:questions_created` events
/// carrying a UUID `todoId` resolve ONLY `(todo.seq, todo.bot_handle)` via a lightweight 2-column
/// SQLite projection for `keel://todo/{seq}` without reading todo titles, questions, or options.
pub fn build_blind_push_for_event_with_store(
    host_name: &str,
    event: &str,
    payload: &Value,
    store: Option<&Store>,
) -> Option<BlindPushNotification> {
    let host = sanitize_host_name(host_name);
    let now = chrono::Utc::now().to_rfc3339();

    match event {
        "qa:questions_created" => {
            let mut todo_seq = extract_todo_seq_from_payload(payload);
            let mut bot_handle = extract_bot_handle_from_payload(payload);

            if (todo_seq.is_none() || bot_handle.is_none()) && store.is_some() {
                if let (Some(st), Some(todo_id)) = (store, extract_todo_id_from_payload(payload)) {
                    if let Some((seq, handle)) = lookup_todo_seq_and_handle_lightweight(st, &todo_id) {
                        if todo_seq.is_none() && seq > 0 {
                            todo_seq = Some(seq);
                        }
                        if bot_handle.is_none() {
                            bot_handle = sanitize_bot_handle(Some(&handle));
                        }
                    }
                }
            }

            if let Some(seq) = todo_seq {
                let handle_display = match bot_handle {
                    Some(h) => format!("@{h}"),
                    None => "智能体".to_string(),
                };
                Some(BlindPushNotification {
                    host_name: host.clone(),
                    kind: BlindPushKind::Decision,
                    title: format!("[{host}] 事项 #{seq} 等待拍板"),
                    subtitle: format!("{handle_display} 提交了待确认方案，点此单手拍板"),
                    deep_link: format!("keel://todo/{seq}"),
                    timestamp: now,
                })
            } else {
                let thread_id = extract_thread_id(payload);
                Some(BlindPushNotification {
                    host_name: host.clone(),
                    kind: BlindPushKind::Decision,
                    title: format!("[{host}] 有待确认的方案选项"),
                    subtitle: "请打开 Keel 查看并选择执行方案".to_string(),
                    deep_link: make_deep_link(thread_id.as_deref()),
                    timestamp: now,
                })
            }
        }
        "acp:permission_request" => {
            let thread_id = extract_thread_id(payload);
            let engine_label = sanitize_engine_label(payload.get("engine").and_then(Value::as_str));
            let subtitle = match engine_label {
                Some(eng) => format!("{eng} 正在等待权限审批"),
                None => "智能体正在等待权限审批".to_string(),
            };
            Some(BlindPushNotification {
                host_name: host.clone(),
                kind: BlindPushKind::Permission,
                title: format!("[{host}] 需要授权确认"),
                subtitle,
                deep_link: make_deep_link(thread_id.as_deref()),
                timestamp: now,
            })
        }
        "store:decisions_updated" | "swarm:decision_requested" => {
            if !has_pending_decision(payload) {
                return None;
            }
            let thread_id = extract_thread_id(payload);
            Some(BlindPushNotification {
                host_name: host.clone(),
                kind: BlindPushKind::Decision,
                title: format!("[{host}] 有待拍板的决策"),
                subtitle: "请打开 Keel 查看并确认决策选项".to_string(),
                deep_link: make_deep_link(thread_id.as_deref()),
                timestamp: now,
            })
        }
        "bot:run_notify" => {
            let handle_no_at = extract_bot_handle_from_payload(payload)?;
            Some(BlindPushNotification {
                host_name: host.clone(),
                kind: BlindPushKind::Done,
                title: format!("[{host}] @{handle_no_at} 已完成任务"),
                subtitle: "点此打开 Keel 查看最新汇报".to_string(),
                deep_link: format!("keel://bot/{handle_no_at}"),
                timestamp: now,
            })
        }
        _ => None,
    }
}

pub fn build_test_notification(host_name: &str) -> BlindPushNotification {
    let host = sanitize_host_name(host_name);
    BlindPushNotification {
        host_name: host.clone(),
        kind: BlindPushKind::Test,
        title: format!("[{host}] Keel 盲推测试成功"),
        subtitle: "仅推送状态元数据，不含任何源码或提示词".to_string(),
        deep_link: "keel://thread/test".to_string(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    }
}

fn normalize_bark_scheme(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    if trimmed.len() >= 8 && trimmed.is_char_boundary(8) && trimmed[..8].eq_ignore_ascii_case("barks://") {
        return (format!("https://{}", &trimmed[8..]), true);
    }
    if trimmed.len() >= 7 && trimmed.is_char_boundary(7) && trimmed[..7].eq_ignore_ascii_case("bark://") {
        return (format!("http://{}", &trimmed[7..]), true);
    }
    (trimmed.to_string(), false)
}

/// Detect whether `webhook_url` uses Bark push format (`api.day.app`, `/push` path,
/// `provider=bark` query parameter, `bark://`/`barks://` custom scheme, or self-hosted
/// `finab/bark-server` `/<20..=32 alnum deviceKey>` path).
pub fn is_bark_webhook_url(webhook_url: &str) -> bool {
    let (normalized, is_bark_scheme) = normalize_bark_scheme(webhook_url);
    let Ok(parsed) = url::Url::parse(&normalized) else {
        return false;
    };
    if is_bark_scheme && parsed.host_str().is_some() {
        return true;
    }
    let host_is_bark = parsed.host_str().is_some_and(|h| {
        let lower = h.to_ascii_lowercase();
        lower == "api.day.app" || lower.ends_with(".api.day.app")
    });
    if host_is_bark {
        return true;
    }
    if parsed
        .query_pairs()
        .any(|(k, v)| k.eq_ignore_ascii_case("provider") && v.eq_ignore_ascii_case("bark"))
    {
        return true;
    }
    let path = parsed.path().trim_end_matches('/');
    if path.eq_ignore_ascii_case("/push") || path.to_ascii_lowercase().ends_with("/push") {
        return true;
    }
    // Self-hosted `finab/bark-server` device key URL: single path segment of 20..=32 ASCII alphanumeric chars
    let trimmed_seg = path.trim_start_matches('/');
    !trimmed_seg.contains('/')
        && (20..=32).contains(&trimmed_seg.len())
        && trimmed_seg.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Build the outgoing HTTP JSON body for either Bark or Generic Blind Push Webhook.
pub fn build_webhook_payload(webhook_url: &str, notif: &BlindPushNotification) -> Value {
    if is_bark_webhook_url(webhook_url) {
        json!({
            "title": notif.title,
            "body": notif.subtitle,
            "group": "Keel",
            "url": notif.deep_link,
            "sound": "minuet",
            "level": "active",
        })
    } else {
        json!({
            "hostName": notif.host_name,
            "kind": notif.kind.as_str(),
            "title": notif.title,
            "subtitle": notif.subtitle,
            "deepLink": notif.deep_link,
            "timestamp": notif.timestamp,
        })
    }
}

fn validate_webhook_url(raw: &str) -> Result<url::Url> {
    let (normalized, _) = normalize_bark_scheme(raw);
    if normalized.is_empty() {
        bail!("请先填写 Bark 或 Webhook 推送地址");
    }
    let parsed = url::Url::parse(&normalized).map_err(|_| anyhow!("无效的推送 URL 格式"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => bail!("推送 URL 仅支持 http/https/bark/barks 协议（当前为 {other}）"),
    }
    if parsed.host_str().is_none() {
        bail!("推送 URL 缺少有效主机名");
    }
    Ok(parsed)
}

/* ── Decoupled Push Channel Abstraction & Native APNs Stub (Spec §4.3) ── */

#[async_trait]
pub trait PushChannelAdapter: Send + Sync {
    fn channel_id(&self) -> &'static str;
    async fn send(&self, notif: &BlindPushNotification) -> Result<()>;
}

/// Active default push adapter delivering zero-source blind notifications via self-hosted Bark or Webhook.
pub struct BarkWebhookAdapter {
    client: reqwest::Client,
    webhook_url: String,
}

impl BarkWebhookAdapter {
    pub fn new(client: reqwest::Client, webhook_url: impl Into<String>) -> Self {
        Self {
            client,
            webhook_url: webhook_url.into(),
        }
    }
}

#[async_trait]
impl PushChannelAdapter for BarkWebhookAdapter {
    fn channel_id(&self) -> &'static str {
        if is_bark_webhook_url(&self.webhook_url) {
            "bark"
        } else {
            "webhook"
        }
    }

    async fn send(&self, notif: &BlindPushNotification) -> Result<()> {
        send_blind_push(&self.client, &self.webhook_url, notif).await
    }
}

/// Reserved configuration struct for future paid Apple Developer APNs relay (disabled in MVP).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApnsRelayConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_token_hex: Option<String>,
}

/// Placeholder APNs adapter that retains clean decoupling without opening network connections
/// or requiring paid Apple `aps-environment` entitlements.
pub struct ApnsRelayAdapterStub {
    config: ApnsRelayConfig,
}

impl ApnsRelayAdapterStub {
    pub fn new(config: ApnsRelayConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &ApnsRelayConfig {
        &self.config
    }
}

#[async_trait]
impl PushChannelAdapter for ApnsRelayAdapterStub {
    fn channel_id(&self) -> &'static str {
        "apns_stub"
    }

    async fn send(&self, _notif: &BlindPushNotification) -> Result<()> {
        bail!("APNs 推送通道当前为解耦预留占位（enabled={}），请使用自托管 Bark 盲推通道", self.config.enabled)
    }
}

#[allow(deprecated)]
fn ensure_rustls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

fn build_push_client() -> Result<reqwest::Client> {
    ensure_rustls_provider();
    reqwest::Client::builder()
        .user_agent(format!("Keel/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .timeout(PUSH_TIMEOUT)
        .build()
        .context("failed to build blind push HTTP client")
}

/// Send a single blind push notification to `webhook_url`.
pub async fn send_blind_push(
    client: &reqwest::Client,
    webhook_url: &str,
    notif: &BlindPushNotification,
) -> Result<()> {
    let parsed = validate_webhook_url(webhook_url)?;
    let host_for_log = parsed.host_str().unwrap_or("webhook").to_string();
    let body = build_webhook_payload(webhook_url, notif);

    let resp = client
        .post(parsed)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("推送请求发送失败 ({host_for_log})"))?;

    let status = resp.status();
    if !status.is_success() {
        bail!("推送目标 ({host_for_log}) 返回 HTTP {}", status.as_u16());
    }
    Ok(())
}

/// Send a test blind push notification and return a UI-friendly result.
pub async fn send_test_push_webhook(webhook_url: &str, host_name: &str) -> PushWebhookTestResult {
    let trimmed = webhook_url.trim();
    if let Err(err) = validate_webhook_url(trimmed) {
        return PushWebhookTestResult {
            ok: false,
            message: err.to_string(),
        };
    }

    let client = match build_push_client() {
        Ok(c) => c,
        Err(err) => {
            return PushWebhookTestResult {
                ok: false,
                message: err.to_string(),
            };
        }
    };

    let notif = build_test_notification(host_name);
    let mode_label = if is_bark_webhook_url(trimmed) {
        "Bark"
    } else {
        "Webhook"
    };

    match send_blind_push(&client, trimmed, &notif).await {
        Ok(()) => PushWebhookTestResult {
            ok: true,
            message: format!("已发送 {mode_label} 测试盲推通知（仅包含元数据）"),
        },
        Err(err) => PushWebhookTestResult {
            ok: false,
            message: err.to_string(),
        },
    }
}

fn resolve_push_webhook_url(store: &Store) -> Option<String> {
    if let Ok(settings) = store.get_settings() {
        if let Some(url) = settings
            .push_webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(url.to_string());
        }
    }
    std::env::var("KEEL_PUSH_WEBHOOK_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Spawn a non-blocking background observer on `SeqEventBus` that dispatches fire-and-forget
/// blind push webhooks whenever `acp:permission_request` or pending decision events occur.
pub fn spawn_blind_push_observer(
    event_bus: Arc<SeqEventBus>,
    store: Arc<Store>,
    host_name: String,
) -> JoinHandle<()> {
    let (_, mut rx) = event_bus.subscribe_from(event_bus.latest_seq());
    let client = build_push_client().ok();

    tokio::spawn(async move {
        let Some(client) = client else {
            tracing::warn!("Blind push observer disabled: failed to initialize HTTP client");
            return;
        };
        let push_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_BLIND_PUSHES));

        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if !is_blind_push_candidate_event(&ev.event) {
                        continue;
                    }
                    let store_bg = store.clone();
                    let host_bg = host_name.clone();
                    let prepared = tokio::task::spawn_blocking(move || {
                        // Resolve webhook URL FIRST to avoid opening SQLite when push is unconfigured.
                        let webhook_url = resolve_push_webhook_url(&store_bg)?;
                        let notif = build_blind_push_for_event_with_store(
                            &host_bg,
                            &ev.event,
                            &ev.payload,
                            Some(&store_bg),
                        )?;
                        Some((notif, webhook_url))
                    })
                    .await
                    .ok()
                    .flatten();
                    let Some((notif, webhook_url)) = prepared else {
                        continue;
                    };

                    let Ok(permit) = push_semaphore.clone().try_acquire_owned() else {
                        tracing::debug!("Blind push skipped: concurrency limit reached");
                        continue;
                    };
                    let adapter = BarkWebhookAdapter::new(client.clone(), webhook_url);
                    tokio::spawn(async move {
                        let _permit = permit;
                        if let Err(err) = adapter.send(&notif).await {
                            tracing::debug!(
                                "Blind push delivery failed (channel={}, kind={}): {err}",
                                adapter.channel_id(),
                                notif.kind.as_str()
                            );
                        }
                    });
                }
                Err(RecvError::Lagged(skipped)) => {
                    tracing::debug!("Blind push observer lagged by {skipped} events");
                }
                Err(RecvError::Closed) => break,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State as AxumState;
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::{Json, Router};
    use std::sync::Mutex;
    use tokio::sync::Notify;

    #[test]
    fn test_bark_url_detection_and_payload_formats() {
        assert!(is_bark_webhook_url("https://api.day.app/abc123devicekey"));
        assert!(is_bark_webhook_url("https://api.day.app/abc123devicekey/"));
        assert!(is_bark_webhook_url("https://bark.example.com/push"));
        assert!(is_bark_webhook_url("https://bark.example.com/v2/push/"));
        assert!(!is_bark_webhook_url("https://hooks.example.com/keel/notify"));

        let notif = BlindPushNotification {
            host_name: "dev-macbook".to_string(),
            kind: BlindPushKind::Permission,
            title: "[dev-macbook] 需要授权确认".to_string(),
            subtitle: "Claude Code 正在等待审批".to_string(),
            deep_link: "keel://thread/t-42".to_string(),
            timestamp: "2026-12-11T00:00:00Z".to_string(),
        };

        let bark_json = build_webhook_payload("https://api.day.app/mykey", &notif);
        assert_eq!(bark_json["title"], "[dev-macbook] 需要授权确认");
        assert_eq!(bark_json["body"], "Claude Code 正在等待审批");
        assert_eq!(bark_json["group"], "Keel");
        assert_eq!(bark_json["url"], "keel://thread/t-42");
        assert_eq!(bark_json["sound"], "minuet");
        assert!(bark_json.get("hostName").is_none());

        let generic_json = build_webhook_payload("https://hooks.example.com/keel", &notif);
        assert_eq!(generic_json["hostName"], "dev-macbook");
        assert_eq!(generic_json["kind"], "permission");
        assert_eq!(generic_json["title"], "[dev-macbook] 需要授权确认");
        assert_eq!(generic_json["subtitle"], "Claude Code 正在等待审批");
        assert_eq!(generic_json["deepLink"], "keel://thread/t-42");
        assert_eq!(generic_json["timestamp"], "2026-12-11T00:00:00Z");
    }

    #[test]
    fn test_blind_push_zero_secret_and_source_leakage() {
        let sensitive_perm = json!({
            "requestId": "perm-1",
            "sessionId": "sess-1",
            "threadId": "thread_abc-123",
            "engine": "CLAUDE",
            "title": "Run shell command: export API_KEY=SUPER_SECRET_TOKEN_999 && rm -rf /Users/dev/private_repo",
            "description": "fn private_trading_alpha() { let secret = \"sk-live-abcdef123456\"; }",
            "options": [
                { "id": "allow", "label": "Allow secret access" }
            ]
        });

        let notif = build_blind_push_for_event("workstation", "acp:permission_request", &sensitive_perm)
            .expect("permission event must produce blind notification");
        assert_eq!(notif.kind, BlindPushKind::Permission);
        assert_eq!(notif.deep_link, "keel://thread/thread_abc-123");

        for url in [
            "https://api.day.app/devicekey",
            "https://hooks.example.com/blind",
        ] {
            let serialized = serde_json::to_string(&build_webhook_payload(url, &notif)).unwrap();
            assert!(!serialized.contains("SUPER_SECRET_TOKEN_999"));
            assert!(!serialized.contains("private_trading_alpha"));
            assert!(!serialized.contains("sk-live-abcdef123456"));
            assert!(!serialized.contains("rm -rf"));
            assert!(!serialized.contains("private_repo"));
            assert!(serialized.contains("keel://thread/thread_abc-123"));
        }

        // Pending decision triggers push without leaking decision title/options
        let pending_decision = json!({
            "threadId": "t-dec-9",
            "pendingCount": 1,
            "decision": {
                "id": "dec-1",
                "title": "Should we rotate PROD_DB_PASSWORD=hunter2?",
                "options": [{ "id": "yes", "label": "Rotate hunter2 immediately" }],
                "resolved": null
            }
        });
        let dec_notif =
            build_blind_push_for_event("workstation", "store:decisions_updated", &pending_decision)
                .expect("pending decision must trigger blind push");
        assert_eq!(dec_notif.kind, BlindPushKind::Decision);
        assert_eq!(dec_notif.deep_link, "keel://thread/t-dec-9");
        let dec_serialized =
            serde_json::to_string(&build_webhook_payload("https://hooks.example.com/blind", &dec_notif))
                .unwrap();
        assert!(!dec_serialized.contains("PROD_DB_PASSWORD"));
        assert!(!dec_serialized.contains("hunter2"));

        // Resolved decision MUST NOT trigger push
        let resolved_decision = json!({
            "threadId": "t-dec-9",
            "pendingCount": 0,
            "decision": {
                "id": "dec-1",
                "resolved": "yes"
            }
        });
        assert!(build_blind_push_for_event(
            "workstation",
            "store:decisions_updated",
            &resolved_decision
        )
        .is_none());
    }

    #[tokio::test]
    async fn test_blind_push_observer_and_test_webhook_e2e() {
        #[derive(Default)]
        struct CaptureState {
            generic: Mutex<Vec<Value>>,
            bark: Mutex<Vec<Value>>,
            notify: Notify,
        }

        let capture = Arc::new(CaptureState::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let app = Router::new()
            .route(
                "/webhook",
                post({
                    move |AxumState(st): AxumState<Arc<CaptureState>>, Json(body): Json<Value>| async move {
                        st.generic.lock().unwrap().push(body);
                        st.notify.notify_waiters();
                        StatusCode::OK
                    }
                }),
            )
            .route(
                "/push",
                post({
                    move |AxumState(st): AxumState<Arc<CaptureState>>, Json(body): Json<Value>| async move {
                        st.bark.lock().unwrap().push(body);
                        st.notify.notify_waiters();
                        StatusCode::OK
                    }
                }),
            )
            .with_state(capture.clone());

        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let generic_url = format!("http://{addr}/webhook");
        let bark_url = format!("http://{addr}/push");

        // 1. Test explicit send_test_push_webhook for Bark /push endpoint
        let bark_test = send_test_push_webhook(&bark_url, "mac-studio").await;
        assert!(bark_test.ok, "{}", bark_test.message);
        {
            let bark_received = capture.bark.lock().unwrap();
            assert_eq!(bark_received.len(), 1);
            assert_eq!(bark_received[0]["group"], "Keel");
            assert_eq!(bark_received[0]["sound"], "minuet");
            assert_eq!(bark_received[0]["url"], "keel://thread/test");
        }

        // 2. Test SeqEventBus observer with Store settings -> generic webhook
        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf()).unwrap());
        let mut settings = store.get_settings().unwrap();
        settings.push_webhook_url = Some(generic_url.clone());
        store.update_settings(settings).unwrap();

        let bus = Arc::new(SeqEventBus::default_capacity());
        let observer = spawn_blind_push_observer(bus.clone(), store.clone(), "mac-studio".into());

        bus.publish(
            "acp:permission_request",
            json!({
                "requestId": "perm-99",
                "threadId": "t-live-1",
                "engine": "CDX",
                "title": "SECRET_PROMPT_DO_NOT_SEND",
                "description": "let top_secret = 42;"
            }),
        );
        bus.publish(
            "store:decisions_updated",
            json!({
                "threadId": "t-live-2",
                "pendingCount": 1,
                "title": "ANOTHER_SECRET_PROMPT"
            }),
        );

        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if capture.generic.lock().unwrap().len() >= 2 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for blind push observer notifications"
            );
            let _ = tokio::time::timeout(Duration::from_millis(200), capture.notify.notified()).await;
        }

        let received = capture.generic.lock().unwrap().clone();
        assert_eq!(received.len(), 2);
        let all_json = serde_json::to_string(&received).unwrap();
        assert!(!all_json.contains("SECRET_PROMPT_DO_NOT_SEND"));
        assert!(!all_json.contains("top_secret"));
        assert!(!all_json.contains("ANOTHER_SECRET_PROMPT"));
        assert!(received.iter().any(|v| v["kind"] == "permission" && v["deepLink"] == "keel://thread/t-live-1"));
        assert!(received.iter().any(|v| v["kind"] == "decision" && v["deepLink"] == "keel://thread/t-live-2"));

        observer.abort();
        server.abort();
    }

    #[tokio::test]
    async fn ac_m1_4_qa_questions_created_bark_deep_link_zero_leak_and_apns_stub() {
        // 1. Self-hosted Bark URL variants detection & scheme normalization
        assert!(is_bark_webhook_url("https://bark.example.com/aBcDeFgHiJkLmNoPqRsT12"));
        assert!(is_bark_webhook_url("https://bark.example.com/aBcDeFgHiJkLmNoPqRsT12/"));
        assert!(is_bark_webhook_url("https://notify.example.com/hook?provider=bark"));
        assert!(is_bark_webhook_url("bark://127.0.0.1:8080/mykey"));
        assert!(is_bark_webhook_url("barks://bark.example.com/mykey"));
        assert!(!is_bark_webhook_url("https://hooks.example.com/keel/notify"));
        assert!(!is_bark_webhook_url("https://evil-api.day.app.attacker.com/hook"));
        assert_eq!(
            validate_webhook_url("barks://bark.example.com/mykey").unwrap().scheme(),
            "https"
        );
        assert_eq!(
            validate_webhook_url("bark://127.0.0.1:8080/mykey").unwrap().scheme(),
            "http"
        );

        // 2. `qa:questions_created` linked to a real Bot Todo via Store resolves `keel://todo/<seq>`
        //    with ZERO leakage of question stem, options, or todo title
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open_in_dir(tmp.path().to_path_buf()).unwrap();
        let todo = store
            .bot_todo_create(crate::types::CreateBotTodoParams {
                bot_id: "bot-chief".into(),
                bot_handle: "@chief".into(),
                bot_name: "研发主管".into(),
                thread_id: "bot-thread-chief".into(),
                repo_id: None,
                title: "TOP_SECRET_TODO_TITLE_XYZ".into(),
                acceptance_criteria: "SECRET_AC_CONTENT".into(),
                status: Some("waiting".into()),
                priority: Some("P0".into()),
                created_by: Some("bot".into()),
                actor_id: None,
                actor_name: Some("@chief".into()),
                actor_handle: Some("@chief".into()),
                initial_body: None,
                child_thread_id: None,
                question_set_id: None,
                client_op_id: None,
                firewall_tainted: false,
            })
            .unwrap();

        let qa_payload = json!({
            "threadId": "bot-thread-chief",
            "questionSet": {
                "id": "qset-1",
                "threadId": "bot-thread-chief",
                "todoId": todo.detail.todo.id,
                "title": "CONFIDENTIAL_QUESTION_SET_TITLE",
                "questions": [{
                    "id": "q1",
                    "question": "Should we deploy SECRET_PROD_KEY=hunter99?",
                    "options": [{ "id": "opt1", "label": "OPTION_SECRET_PAYLOAD" }]
                }]
            }
        });
        let notif = build_blind_push_for_event_with_store(
            "Workstation-Mac",
            "qa:questions_created",
            &qa_payload,
            Some(&store),
        )
        .expect("qa:questions_created must generate blind push");
        let seq = todo.detail.todo.seq;
        assert_eq!(notif.kind, BlindPushKind::Decision);
        assert_eq!(notif.title, format!("[Workstation-Mac] 事项 #{seq} 等待拍板"));
        assert_eq!(notif.subtitle, "@chief 提交了待确认方案，点此单手拍板");
        assert_eq!(notif.deep_link, format!("keel://todo/{seq}"));

        let bark_body = build_webhook_payload("https://bark.example.com/aBcDeFgHiJkLmNoPqRsT12", &notif);
        assert_eq!(bark_body["url"], format!("keel://todo/{seq}"));
        assert_eq!(bark_body["level"], "active");
        let serialized = serde_json::to_string(&bark_body).unwrap();
        for forbidden in [
            "TOP_SECRET_TODO_TITLE_XYZ",
            "SECRET_AC_CONTENT",
            "CONFIDENTIAL_QUESTION_SET_TITLE",
            "SECRET_PROD_KEY",
            "hunter99",
            "OPTION_SECRET_PAYLOAD",
        ] {
            assert!(!serialized.contains(forbidden), "leaked {forbidden} in {serialized}");
        }

        // 3. `qa:questions_created` without `todoId` routes to `keel://thread/<id>`
        let qa_no_todo = json!({
            "threadId": "thread_free_7",
            "questionSet": {
                "id": "qset-2",
                "title": "SECRET_FREE_TITLE",
                "questions": []
            }
        });
        let notif_thread =
            build_blind_push_for_event("Workstation-Mac", "qa:questions_created", &qa_no_todo)
                .expect("qa without todo must still notify");
        assert_eq!(notif_thread.deep_link, "keel://thread/thread_free_7");
        assert!(!notif_thread.title.contains("SECRET_FREE_TITLE"));
        assert!(!notif_thread.subtitle.contains("SECRET_FREE_TITLE"));

        // 4. `bot:run_notify` routes to `keel://bot/<handleNoAt>` without leaking report summary
        let bot_done = json!({
            "botHandle": "@ops-hk",
            "summary": "SECRET_SERVER_CREDENTIALS_DUMP"
        });
        let notif_bot =
            build_blind_push_for_event("Workstation-Mac", "bot:run_notify", &bot_done)
                .expect("bot:run_notify must generate Done blind push");
        assert_eq!(notif_bot.kind, BlindPushKind::Done);
        assert_eq!(notif_bot.title, "[Workstation-Mac] @ops-hk 已完成任务");
        assert_eq!(notif_bot.deep_link, "keel://bot/ops-hk");
        assert!(!notif_bot.subtitle.contains("SECRET_SERVER_CREDENTIALS_DUMP"));

        // 5. Native APNs stub remains decoupled & never connects
        let stub = ApnsRelayAdapterStub::new(ApnsRelayConfig::default());
        assert_eq!(stub.channel_id(), "apns_stub");
        assert!(!stub.config().enabled);
        assert!(stub.send(&notif).await.is_err());
    }
}

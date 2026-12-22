use crate::acp_runtime::{AcpEngineId, AcpRuntime, RemoteAcpPromptRequest};
use crate::error::{ServerError, ServerResult};
use crate::hub_store::{HubBotRun, KeelHubStore, SharedBotSpec};
use chrono::{DateTime, Datelike, FixedOffset, Timelike, Utc};
use keel_mesh::identity::csprng_bytes;
use keel_mesh::RpcStreamSender;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Hard output capture ceiling per stream (stdout / stderr) for a single BOT run.
pub const MAX_BOT_STREAM_BYTES: usize = 64 * 1024;

/// Bounded precheck shell timeout (60s) and output ceiling (8KB).
const PRECHECK_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_PRECHECK_STREAM_BYTES: usize = 8 * 1024;

/// Consecutive failure count before opening the bot schedule circuit breaker.
const CIRCUIT_BREAKER_THRESHOLD: i64 = 3;

/// Maximum blind push HTTP timeout.
const BLIND_PUSH_TIMEOUT: Duration = Duration::from_secs(10);

/// Sensitive environment variables scrubbed from BOT child processes.
const SCRUBBED_CHILD_ENV_VARS: &[&str] = &[
    "KEEL_SERVER_API_TOKEN",
    "KEEL_PUSH_WEBHOOK_URL",
    "KEEL_ENROLL_TICKET",
    "KEEL_MESH_ROOT_MNEMONIC",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];

/// Anonymized blind push event categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlindPushKind {
    BotCompleted,
    BotFailed,
    BotTimedOut,
    ApprovalRequired,
    Test,
}

impl BlindPushKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BotCompleted => "bot_completed",
            Self::BotFailed => "bot_failed",
            Self::BotTimedOut => "bot_timed_out",
            Self::ApprovalRequired => "approval_required",
            Self::Test => "test",
        }
    }
}

/// Strictly anonymized blind push payload.
///
/// SECURITY INVARIANT:
/// Contains ONLY event kind, short static/handle title, sanitized host name, and deep link.
/// NEVER contains source code, stdout/stderr logs, secrets, command arguments, or prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlindPushPayload {
    pub host_name: String,
    pub kind: BlindPushKind,
    pub title: String,
    pub deep_link: String,
    pub timestamp: String,
}

/// Sanitizes an untrusted identifier to strict ASCII alphanumeric/`-`/`_` with bounded length.
pub fn sanitize_identifier(raw: &str, max_len: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(max_len)
        .collect()
}

pub fn sanitize_host_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .take(36)
        .collect();
    if cleaned.is_empty() {
        "keel-super-node".to_string()
    } else {
        cleaned
    }
}

/// Builds a strictly anonymized blind push notification for a completed/failed/timed-out BOT run.
///
/// Deliberately accepts ONLY metadata (`host_name`, `bot.id`, `bot.handle`, `bot.thread_id`,
/// and run status) and NEVER inspects `stdout_log`, `stderr_log`, `summary`, `command`, or
/// `description` — guaranteeing zero secret/source/log leakage by construction.
pub fn build_blind_push_for_bot_run(
    host_name: &str,
    bot: &SharedBotSpec,
    run_status: &str,
) -> BlindPushPayload {
    let host = sanitize_host_name(host_name);
    let safe_handle = {
        let h = sanitize_identifier(bot.handle.trim_start_matches('@'), 24);
        if h.is_empty() {
            "ops-bot".to_string()
        } else {
            h
        }
    };

    let (kind, status_phrase) = match run_status {
        "succeeded" => (BlindPushKind::BotCompleted, "completed"),
        "timed_out" => (BlindPushKind::BotTimedOut, "timed out"),
        _ => (BlindPushKind::BotFailed, "alert requires review"),
    };

    let deep_link = if let Some(tid) = bot.thread_id.as_deref() {
        let safe_tid = sanitize_identifier(tid, 64);
        if !safe_tid.is_empty() {
            format!("keel://thread/{safe_tid}")
        } else {
            make_bot_deep_link(&bot.id)
        }
    } else {
        make_bot_deep_link(&bot.id)
    };

    BlindPushPayload {
        host_name: host.clone(),
        kind,
        title: format!("[{host}] @{safe_handle} {status_phrase}"),
        deep_link,
        timestamp: Utc::now().to_rfc3339(),
    }
}

fn make_bot_deep_link(bot_id: &str) -> String {
    let safe_id = sanitize_identifier(bot_id, 64);
    if safe_id.is_empty() {
        "keel://bots".to_string()
    } else {
        format!("keel://bot/{safe_id}")
    }
}

pub fn is_bark_webhook_url(webhook_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(webhook_url.trim()) else {
        return false;
    };
    if parsed
        .host_str()
        .is_some_and(|h| h.to_ascii_lowercase().contains("api.day.app"))
    {
        return true;
    }
    let path = parsed.path().trim_end_matches('/');
    path.eq_ignore_ascii_case("/push") || path.to_ascii_lowercase().ends_with("/push")
}

/// Serializes an anonymized `BlindPushPayload` into either Bark or generic webhook JSON.
/// Strictly emits ONLY kind, short title, deep link, host name, and timestamp.
pub fn build_blind_webhook_json(webhook_url: &str, payload: &BlindPushPayload) -> Value {
    if is_bark_webhook_url(webhook_url) {
        json!({
            "title": payload.title,
            "body": format!("event={}", payload.kind.as_str()),
            "group": "Keel",
            "url": payload.deep_link,
        })
    } else {
        json!({
            "hostName": payload.host_name,
            "kind": payload.kind.as_str(),
            "title": payload.title,
            "deepLink": payload.deep_link,
            "timestamp": payload.timestamp,
        })
    }
}

fn validate_webhook_url(raw: &str) -> ServerResult<url::Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ServerError::InvalidRequest(
            "blind push webhook URL cannot be empty".into(),
        ));
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|e| ServerError::InvalidRequest(format!("invalid blind push webhook URL: {e}")))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(ServerError::InvalidRequest(format!(
                "blind push webhook scheme must be http or https, got '{other}'"
            )));
        }
    }
    if parsed.host_str().is_none() {
        return Err(ServerError::InvalidRequest(
            "blind push webhook URL missing host".into(),
        ));
    }
    Ok(parsed)
}

#[allow(deprecated)]
fn ensure_rustls_ring_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// Sends strictly anonymized blind push notifications over `reqwest` + `rustls` (`ring`).
#[derive(Clone)]
pub struct BlindPushNotifier {
    webhook_url: Option<String>,
    host_name: String,
    client: reqwest::Client,
}

impl std::fmt::Debug for BlindPushNotifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlindPushNotifier")
            .field("configured", &self.webhook_url.is_some())
            .field("host_name", &self.host_name)
            .finish()
    }
}

impl BlindPushNotifier {
    pub fn new(host_name: impl Into<String>, webhook_url: Option<String>) -> ServerResult<Self> {
        ensure_rustls_ring_provider();
        let cleaned_url = webhook_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        if let Some(ref url_str) = cleaned_url {
            let _ = validate_webhook_url(url_str)?;
        }
        let client = reqwest::Client::builder()
            .user_agent(format!("keel-server/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(BLIND_PUSH_TIMEOUT)
            .build()
            .map_err(|e| ServerError::Http(format!("failed to build blind push client: {e}")))?;
        Ok(Self {
            webhook_url: cleaned_url,
            host_name: sanitize_host_name(&host_name.into()),
            client,
        })
    }

    pub fn is_configured(&self) -> bool {
        self.webhook_url.is_some()
    }

    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    /// Dispatches a strictly anonymized blind push notification.
    /// Returns `Ok(true)` if sent, `Ok(false)` if no webhook URL is configured.
    pub async fn send(&self, payload: &BlindPushPayload) -> ServerResult<bool> {
        let Some(ref webhook_url) = self.webhook_url else {
            return Ok(false);
        };
        let parsed = validate_webhook_url(webhook_url)?;
        let body = build_blind_webhook_json(webhook_url, payload);
        let resp = self
            .client
            .post(parsed)
            .json(&body)
            .send()
            .await
            .map_err(|e| ServerError::Http(format!("blind push delivery failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(ServerError::Http(format!(
                "blind push endpoint returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        Ok(true)
    }
}

/// 7x24 headless Shared BOT runtime backed by `KeelHubStore`, `BlindPushNotifier`,
/// and the universal headless `AcpRuntime` (AGY / Claude / Codex / Gemini / OpenCode).
pub struct BotRunner {
    store: KeelHubStore,
    notifier: BlindPushNotifier,
    acp_runtime: Arc<AcpRuntime>,
    last_cron_minute: Mutex<HashMap<String, i64>>,
}

impl std::fmt::Debug for BotRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BotRunner")
            .field("store", &self.store)
            .field("notifier", &self.notifier)
            .field("acp_runtime", &self.acp_runtime)
            .finish()
    }
}

impl BotRunner {
    pub fn new(store: KeelHubStore, notifier: BlindPushNotifier) -> Self {
        let acp_runtime = Arc::new(AcpRuntime::new(notifier.host_name(), notifier.clone()));
        Self {
            store,
            notifier,
            acp_runtime,
            last_cron_minute: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_acp_runtime(
        store: KeelHubStore,
        notifier: BlindPushNotifier,
        acp_runtime: Arc<AcpRuntime>,
    ) -> Self {
        Self {
            store,
            notifier,
            acp_runtime,
            last_cron_minute: Mutex::new(HashMap::new()),
        }
    }

    pub fn store(&self) -> &KeelHubStore {
        &self.store
    }

    pub fn notifier(&self) -> &BlindPushNotifier {
        &self.notifier
    }

    pub fn acp_runtime(&self) -> &Arc<AcpRuntime> {
        &self.acp_runtime
    }

    /// Executes a configured Shared BOT immediately with bounded timeout and output caps,
    /// persists run logs in `KeelHubStore`, and dispatches an anonymized blind push notification.
    pub async fn trigger_bot(
        &self,
        bot_id: &str,
        trigger_source: &str,
        triggered_by_node: Option<String>,
    ) -> ServerResult<HubBotRun> {
        self.trigger_bot_with_prompt(bot_id, trigger_source, triggered_by_node, None)
            .await
    }

    /// Executes a configured Shared BOT (either bounded shell command or headless universal ACP
    /// engine turn when `bot.engine` is an ACP engine), persisting `HubBotRun` and dispatching
    /// an anonymized blind push notification.
    pub async fn trigger_bot_with_prompt(
        &self,
        bot_id: &str,
        trigger_source: &str,
        triggered_by_node: Option<String>,
        prompt_override: Option<String>,
    ) -> ServerResult<HubBotRun> {
        let bot = self
            .store
            .get_bot(bot_id)?
            .ok_or_else(|| ServerError::NotFound(format!("shared bot '{bot_id}' not found")))?;
        let runtime_meta = self.store.get_bot_runtime_meta(&bot.id).unwrap_or_default();

        let is_acp_bot =
            AcpEngineId::from_str_lossy(&bot.engine).is_some() && bot.command.is_empty();

        if !is_acp_bot && (bot.command.is_empty() || bot.command[0].trim().is_empty()) {
            return Err(ServerError::BotExecution(format!(
                "shared bot '{}' has an empty command",
                bot.id
            )));
        }

        let is_scheduled_trigger = matches!(
            trigger_source.trim().to_ascii_lowercase().as_str(),
            "schedule" | "cron" | "scheduled"
        );
        let run_id = format!("run_{}", hex::encode(csprng_bytes::<8>()));
        let started_at = Utc::now().to_rfc3339();
        let started_instant = Instant::now();

        // 1. 60s zero-token restricted shell precheck (only on scheduled triggers; manual bypasses).
        let mut precheck_exit_code: Option<i32> = None;
        if is_scheduled_trigger && !runtime_meta.precheck_cmd.trim().is_empty() {
            let pre_cmd = vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                runtime_meta.precheck_cmd.trim().to_string(),
            ];
            let pre_res = execute_bounded_command_capped(
                &pre_cmd,
                bot.working_dir.as_deref(),
                PRECHECK_TIMEOUT,
                MAX_PRECHECK_STREAM_BYTES,
            )
            .await;
            let (passed, code, stdout_s, stderr_s, summary_s) = match pre_res {
                Ok(CommandOutcome::Exited {
                    exit_code,
                    stdout,
                    stderr,
                }) => {
                    let ok = exit_code == Some(0);
                    let sum = if ok {
                        "precheck passed (exit 0)".to_string()
                    } else {
                        format!(
                            "skipped_precheck (exit {})",
                            exit_code.map_or_else(|| "signal".to_string(), |c| c.to_string())
                        )
                    };
                    (ok, exit_code, stdout, stderr, sum)
                }
                Ok(CommandOutcome::TimedOut { stdout, stderr }) => (
                    false,
                    Some(124),
                    stdout,
                    stderr,
                    "skipped_precheck (timed out after 60s)".to_string(),
                ),
                Err(err) => (
                    false,
                    None,
                    String::new(),
                    truncate_utf8(&err.to_string(), MAX_PRECHECK_STREAM_BYTES),
                    format!("skipped_precheck (spawn failed: {err})"),
                ),
            };
            precheck_exit_code = code;
            if !passed {
                let duration_ms = started_instant.elapsed().as_millis() as i64;
                let finished_at = Utc::now().to_rfc3339();
                let skipped = HubBotRun {
                    run_id,
                    bot_id: bot.id.clone(),
                    trigger_source: trigger_source.to_string(),
                    triggered_by_node,
                    status: "skipped_precheck".to_string(),
                    exit_code: code,
                    stdout_log: stdout_s,
                    stderr_log: stderr_s,
                    summary: truncate_utf8(&summary_s, 240),
                    started_at,
                    finished_at: Some(finished_at),
                    duration_ms: Some(duration_ms),
                    blind_push_sent: false,
                    precheck_exit_code,
                };
                self.store.insert_bot_run(&skipped)?;
                return Ok(skipped);
            }
        }

        let mut run = HubBotRun {
            run_id: run_id.clone(),
            bot_id: bot.id.clone(),
            trigger_source: trigger_source.to_string(),
            triggered_by_node,
            status: "running".to_string(),
            exit_code: None,
            stdout_log: String::new(),
            stderr_log: String::new(),
            summary: "running".to_string(),
            started_at: started_at.clone(),
            finished_at: None,
            duration_ms: None,
            blind_push_sent: false,
            precheck_exit_code,
        };

        self.store.insert_bot_run(&run)?;
        let _ = self
            .store
            .update_bot_run_state(&bot.id, "running", Some(&started_at), None);

        if is_acp_bot {
            let mut prompt_text = prompt_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if !bot.description.trim().is_empty() {
                        format!("Execute scheduled task for @{}: {}", bot.handle, bot.description.trim())
                    } else {
                        format!("Execute routine status inspection for @{}.", bot.handle)
                    }
                });
            if is_scheduled_trigger {
                prompt_text.push_str(
                    "\n\n[Silent Patrol Protocol] If everything is healthy and there is nothing actionable to report, reply ONLY with `[SILENT_OK]` (or `NO_REPLY`).",
                );
            }
            let thread_id = if is_scheduled_trigger && runtime_meta.runs_in == "new_chat" {
                format!("bot-run-{}-{}", bot.id, &run_id[..run_id.len().min(12)])
            } else {
                bot.thread_id
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("bot-thread-{}", bot.id))
            };
            let timeout_secs = bot.timeout_secs.clamp(5, 1800);
            let acp_outcome = self
                .acp_runtime
                .send_prompt(
                    RemoteAcpPromptRequest {
                        bot_id: bot.id.clone(),
                        thread_id,
                        engine: bot.engine.clone(),
                        prompt: prompt_text,
                        system_prompt: bot.system_prompt.clone(),
                        model_id: bot.model_id.clone(),
                        effort: bot.effort.clone(),
                        working_dir: bot.working_dir.clone(),
                        permission_mode: Some(bot.permission_mode.clone()),
                        author: Some(bot.name.clone()),
                        bot_handle: Some(bot.handle.clone()),
                        timeout_secs: Some(timeout_secs),
                        permission_timeout_secs: None,
                    },
                    RpcStreamSender::noop(),
                )
                .await;

            let duration_ms = started_instant.elapsed().as_millis() as i64;
            let finished_at = Utc::now().to_rfc3339();
            let mut succeeded = false;
            let mut silent_ok = false;

            match acp_outcome {
                Ok(resp) => {
                    succeeded = true;
                    run.exit_code = Some(0);
                    run.stdout_log = truncate_utf8(&resp.text, MAX_BOT_STREAM_BYTES);
                    if is_scheduled_trigger && is_silent_ok_reply(&resp.text) {
                        silent_ok = true;
                        run.status = "silent_ok".to_string();
                        run.summary = "[SILENT_OK]".to_string();
                    } else {
                        run.status = "succeeded".to_string();
                        let preview = resp
                            .text
                            .lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("completed")
                            .trim();
                        run.summary = truncate_utf8(preview, 240);
                    }
                }
                Err(err) => {
                    run.status = "failed".to_string();
                    run.exit_code = None;
                    run.stderr_log = truncate_utf8(&err.to_string(), MAX_BOT_STREAM_BYTES);
                    run.summary = truncate_utf8(&format!("acp failed: {err}"), 240);
                }
            }

            run.finished_at = Some(finished_at.clone());
            run.duration_ms = Some(duration_ms);

            let (_failures, next_bot_status) = self
                .store
                .record_bot_run_outcome_state(
                    &bot.id,
                    succeeded,
                    CIRCUIT_BREAKER_THRESHOLD,
                    Some(&finished_at),
                    Some(&run.summary),
                )
                .unwrap_or((0, if succeeded { "idle".to_string() } else { "error".to_string() }));

            let should_notify = if silent_ok {
                false
            } else if next_bot_status == "circuit_open" {
                true
            } else {
                match run.status.as_str() {
                    "succeeded" => bot.notify_on_success,
                    _ => bot.notify_on_failure,
                }
            };
            if should_notify && self.notifier.is_configured() {
                let push_payload =
                    build_blind_push_for_bot_run(self.notifier.host_name(), &bot, &run.status);
                if let Ok(sent) = self.notifier.send(&push_payload).await {
                    run.blind_push_sent = sent;
                }
            }

            self.store.finish_bot_run(&run)?;
            return Ok(run);
        }

        let timeout_secs = bot.timeout_secs.clamp(1, 300);
        let exec_outcome = execute_bounded_command(
            &bot.command,
            bot.working_dir.as_deref(),
            Duration::from_secs(timeout_secs),
        )
        .await;

        let duration_ms = started_instant.elapsed().as_millis() as i64;
        let finished_at = Utc::now().to_rfc3339();
        let mut succeeded = false;
        let mut silent_ok = false;

        match exec_outcome {
            Ok(CommandOutcome::Exited {
                exit_code,
                stdout,
                stderr,
            }) => {
                succeeded = exit_code == Some(0);
                silent_ok = succeeded && is_scheduled_trigger && is_silent_ok_reply(&stdout);
                run.status = if silent_ok {
                    "silent_ok".to_string()
                } else if succeeded {
                    "succeeded".to_string()
                } else {
                    "failed".to_string()
                };
                run.exit_code = exit_code;
                run.stdout_log = stdout;
                run.stderr_log = stderr;
                run.summary = if silent_ok {
                    "[SILENT_OK]".to_string()
                } else if succeeded {
                    format!("exit 0 in {duration_ms}ms")
                } else {
                    format!(
                        "exit {} in {duration_ms}ms",
                        exit_code.map_or_else(|| "signal".to_string(), |c| c.to_string())
                    )
                };
            }
            Ok(CommandOutcome::TimedOut { stdout, stderr }) => {
                run.status = "timed_out".to_string();
                run.exit_code = None;
                run.stdout_log = stdout;
                run.stderr_log = stderr;
                run.summary = format!("timed out after {timeout_secs}s");
            }
            Err(err) => {
                run.status = "failed".to_string();
                run.exit_code = None;
                run.stderr_log = truncate_utf8(&err.to_string(), MAX_BOT_STREAM_BYTES);
                run.summary = format!("spawn failed: {err}");
            }
        }

        run.finished_at = Some(finished_at.clone());
        run.duration_ms = Some(duration_ms);

        let (_failures, next_bot_status) = self
            .store
            .record_bot_run_outcome_state(
                &bot.id,
                succeeded,
                CIRCUIT_BREAKER_THRESHOLD,
                Some(&finished_at),
                Some(&run.summary),
            )
            .unwrap_or((0, if succeeded { "idle".to_string() } else { "error".to_string() }));

        // Anonymized blind push notification (ZERO logs, ZERO source, ZERO secrets!)
        let should_notify = if silent_ok {
            false
        } else if next_bot_status == "circuit_open" {
            true
        } else {
            match run.status.as_str() {
                "succeeded" => bot.notify_on_success,
                _ => bot.notify_on_failure,
            }
        };
        if should_notify && self.notifier.is_configured() {
            let push_payload =
                build_blind_push_for_bot_run(self.notifier.host_name(), &bot, &run.status);
            match self.notifier.send(&push_payload).await {
                Ok(sent) => {
                    run.blind_push_sent = sent;
                }
                Err(err) => {
                    tracing::warn!(
                        bot_id = %bot.id,
                        status = %run.status,
                        %err,
                        "blind push dispatch failed"
                    );
                }
            }
        }

        self.store.finish_bot_run(&run)?;
        Ok(run)
    }

    /// Evaluates due interval & cron BOT schedules at timestamp `now` and triggers eligible BOTs.
    pub async fn run_due_schedules_once(&self, now: DateTime<Utc>) -> Vec<HubBotRun> {
        let bots = match self.store.list_bots() {
            Ok(b) => b,
            Err(err) => {
                tracing::warn!(%err, "failed to load shared bots for scheduler tick");
                return Vec::new();
            }
        };
        let meta_map = self.store.list_all_bot_runtime_meta().unwrap_or_default();

        let mut executed = Vec::new();
        for bot in bots {
            if !bot.enabled
                || bot.status == "running"
                || bot.status == "paused"
                || bot.status == "circuit_open"
            {
                continue;
            }
            let runtime_meta = meta_map.get(&bot.id).cloned().unwrap_or_default();
            if runtime_meta.consecutive_failures >= CIRCUIT_BREAKER_THRESHOLD {
                continue;
            }
            if !self.is_bot_due(&bot, &runtime_meta.timezone, now) {
                continue;
            }
            match self.trigger_bot(&bot.id, "schedule", None).await {
                Ok(run) => executed.push(run),
                Err(err) => {
                    tracing::warn!(bot_id = %bot.id, %err, "scheduled bot run failed");
                }
            }
        }
        executed
    }

    fn is_bot_due(&self, bot: &SharedBotSpec, timezone: &str, now: DateTime<Utc>) -> bool {
        // 1. Interval scheduling (`interval_secs`)
        if let Some(interval) = bot.interval_secs {
            if interval > 0 {
                let due = match bot.last_run_at.as_deref() {
                    None => true,
                    Some(ts) => DateTime::parse_from_rfc3339(ts)
                        .map(|last| {
                            let elapsed = now.signed_duration_since(last.with_timezone(&Utc));
                            elapsed.num_seconds() >= interval as i64
                        })
                        .unwrap_or(true),
                };
                if due {
                    return true;
                }
            }
        }

        // 2. 5-field cron scheduling (`schedule_cron`, evaluated in explicit IANA `timezone`
        //    when configured, or UTC otherwise; deduped per matching minute).
        if let Some(expr) = bot.schedule_cron.as_deref() {
            if cron_matches_in_timezone(expr, now, timezone) {
                let minute_bucket = now.timestamp() / 60;
                if let Ok(mut guard) = self.last_cron_minute.lock() {
                    let prev = guard.get(&bot.id).copied();
                    if prev != Some(minute_bucket) {
                        guard.insert(bot.id.clone(), minute_bucket);
                        return true;
                    }
                }
            }
        }

        false
    }

    /// Spawns the 7x24 background scheduling loop until `shutdown_rx` signals `true`.
    pub fn spawn_scheduler(
        self: Arc<Self>,
        tick_interval: Duration,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> JoinHandle<()> {
        let interval = tick_interval.max(Duration::from_secs(1));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        let _ = self.run_due_schedules_once(Utc::now()).await;
                    }
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                }
            }
        })
    }
}

enum CommandOutcome {
    Exited {
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
    },
    TimedOut {
        stdout: String,
        stderr: String,
    },
}

async fn execute_bounded_command(
    command: &[String],
    working_dir: Option<&str>,
    timeout: Duration,
) -> ServerResult<CommandOutcome> {
    execute_bounded_command_capped(command, working_dir, timeout, MAX_BOT_STREAM_BYTES).await
}

async fn execute_bounded_command_capped(
    command: &[String],
    working_dir: Option<&str>,
    timeout: Duration,
    max_stream_bytes: usize,
) -> ServerResult<CommandOutcome> {
    let mut cmd = Command::new(&command[0]);
    if command.len() > 1 {
        cmd.args(&command[1..]);
    }
    if let Some(dir) = working_dir.map(str::trim).filter(|d| !d.is_empty()) {
        cmd.current_dir(dir);
    }
    for var in SCRUBBED_CHILD_ENV_VARS {
        cmd.env_remove(var);
    }
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| ServerError::BotExecution(format!("failed to spawn '{}': {e}", command[0])))?;
    let child_pid = child.id();

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        if let Some(pipe) = stdout_pipe {
            read_bounded_stream(pipe, max_stream_bytes).await
        } else {
            String::new()
        }
    });
    let stderr_task = tokio::spawn(async move {
        if let Some(pipe) = stderr_pipe {
            read_bounded_stream(pipe, max_stream_bytes).await
        } else {
            String::new()
        }
    });

    match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => {
            let stdout = stdout_task.await.unwrap_or_default();
            let stderr = stderr_task.await.unwrap_or_default();
            Ok(CommandOutcome::Exited {
                exit_code: status.code(),
                stdout,
                stderr,
            })
        }
        Ok(Err(err)) => {
            kill_child_process_group(child_pid);
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            Err(ServerError::BotExecution(format!("wait failed: {err}")))
        }
        Err(_) => {
            kill_child_process_group(child_pid);
            let _ = child.kill().await;
            let _ = child.wait().await;
            let stdout_handle = stdout_task.abort_handle();
            let stderr_handle = stderr_task.abort_handle();
            let stdout = tokio::time::timeout(Duration::from_millis(250), stdout_task)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_else(|| {
                    stdout_handle.abort();
                    String::new()
                });
            let stderr = tokio::time::timeout(Duration::from_millis(250), stderr_task)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_else(|| {
                    stderr_handle.abort();
                    String::new()
                });
            Ok(CommandOutcome::TimedOut { stdout, stderr })
        }
    }
}

fn kill_child_process_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(p) = pid {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-KILL", &format!("-{p}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    let _ = pid;
}

async fn read_bounded_stream<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if remaining > 0 {
                    let take = remaining.min(n);
                    buf.extend_from_slice(&chunk[..take]);
                }
                if n > remaining {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if truncated {
        text.push_str("\n...[truncated]");
    }
    text
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    s[..idx].to_string()
}

/// Returns true when a Bot's patrol reply is an explicit silent-OK sentinel (`[SILENT_OK]` / `NO_REPLY`).
pub fn is_silent_ok_reply(text: &str) -> bool {
    let trimmed = text.trim().trim_matches(|c: char| {
        matches!(c, '`' | '*' | '_' | '"' | '\'' | ' ' | '\t' | '\r' | '\n')
    });
    let upper = trimmed.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "[SILENT_OK]" | "SILENT_OK" | "NO_REPLY" | "[NO_REPLY]"
    )
}

/// Evaluates a standard 5-field cron expression (`min hour dom month dow`) against `dt` (UTC).
/// Supports `*`, `*/step`, exact integers, ranges `a-b`, stepped ranges `a-b/s`, and comma lists.
pub fn cron_matches(expr: &str, dt: DateTime<Utc>) -> bool {
    cron_matches_tz(expr, &dt)
}

/// Evaluates a 5-field cron expression in an explicit IANA timezone (empty falls back to UTC).
pub fn cron_matches_in_timezone(expr: &str, utc: DateTime<Utc>, tz_name: &str) -> bool {
    let dt = resolve_datetime_in_timezone(utc, tz_name);
    cron_matches_tz(expr, &dt)
}

pub fn resolve_datetime_in_timezone(utc: DateTime<Utc>, tz_name: &str) -> DateTime<FixedOffset> {
    let clean = tz_name.trim();
    if clean.is_empty() {
        return utc.fixed_offset();
    }
    if let Some(off) =
        resolve_timezone_offset_secs(clean, utc.timestamp()).and_then(FixedOffset::east_opt)
    {
        return utc.with_timezone(&off);
    }
    utc.fixed_offset()
}

fn is_safe_iana_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('/')
        && !name.contains("..")
        && !name.contains('\\')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+' | b'.'))
}

fn resolve_timezone_offset_secs(tz_name: &str, unix_ts: i64) -> Option<i32> {
    let clean = tz_name.trim();
    if clean.is_empty()
        || clean.eq_ignore_ascii_case("UTC")
        || clean.eq_ignore_ascii_case("GMT")
        || clean.eq_ignore_ascii_case("Z")
        || clean.eq_ignore_ascii_case("Etc/UTC")
        || clean.eq_ignore_ascii_case("Etc/GMT")
    {
        return Some(0);
    }
    if let Some(fixed) = parse_fixed_offset_secs(clean) {
        return Some(fixed);
    }
    if is_safe_iana_name(clean) {
        if let Some(secs) = resolve_tzif_offset_secs(clean, unix_ts) {
            return Some(secs);
        }
    }
    match clean {
        "Asia/Shanghai" | "Asia/Chongqing" | "Asia/Hong_Kong" | "Asia/Taipei"
        | "Asia/Singapore" | "Asia/Manila" | "Asia/Kuala_Lumpur" | "Australia/Perth" => {
            Some(8 * 3600)
        }
        "Asia/Tokyo" | "Asia/Seoul" => Some(9 * 3600),
        "Asia/Bangkok" | "Asia/Ho_Chi_Minh" | "Asia/Jakarta" => Some(7 * 3600),
        "Asia/Kolkata" | "Asia/Calcutta" => Some(5 * 3600 + 1800),
        "Asia/Dubai" => Some(4 * 3600),
        "Europe/Moscow" => Some(3 * 3600),
        _ => None,
    }
}

fn parse_fixed_offset_secs(raw: &str) -> Option<i32> {
    if let Some(rest) = raw
        .strip_prefix("Etc/GMT")
        .or_else(|| raw.strip_prefix("etc/gmt"))
    {
        if rest.is_empty() {
            return Some(0);
        }
        let hours: i32 = rest.parse().ok()?;
        if (-14..=14).contains(&hours) {
            return Some(-hours * 3600);
        }
        return None;
    }
    let trimmed = raw
        .strip_prefix("UTC")
        .or_else(|| raw.strip_prefix("utc"))
        .or_else(|| raw.strip_prefix("GMT"))
        .or_else(|| raw.strip_prefix("gmt"))
        .unwrap_or(raw)
        .trim();
    let (sign, digits) = if let Some(rest) = trimmed.strip_prefix('+') {
        (1, rest)
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        (-1, rest)
    } else {
        return None;
    };
    let (h, m) = if let Some((hs, ms)) = digits.split_once(':') {
        (hs.parse::<i32>().ok()?, ms.parse::<i32>().ok()?)
    } else if digits.is_ascii() && digits.len() == 4 {
        (
            digits[..2].parse::<i32>().ok()?,
            digits[2..].parse::<i32>().ok()?,
        )
    } else {
        (digits.parse::<i32>().ok()?, 0)
    };
    if (0..=14).contains(&h) && (0..60).contains(&m) {
        Some(sign * (h * 3600 + m * 60))
    } else {
        None
    }
}

static SERVER_TZIF_CACHE: std::sync::OnceLock<std::sync::RwLock<HashMap<String, Vec<u8>>>> =
    std::sync::OnceLock::new();

fn resolve_tzif_offset_secs(tz_name: &str, unix_ts: i64) -> Option<i32> {
    let cache = SERVER_TZIF_CACHE.get_or_init(|| std::sync::RwLock::new(HashMap::new()));
    if let Ok(guard) = cache.read() {
        if let Some(bytes) = guard.get(tz_name) {
            return parse_tzif_offset_at(bytes, unix_ts);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::with_capacity(3);
    if let Ok(tzdir) = std::env::var("TZDIR") {
        if !tzdir.trim().is_empty() {
            candidates.push(PathBuf::from(tzdir).join(tz_name));
        }
    }
    candidates.push(PathBuf::from("/usr/share/zoneinfo").join(tz_name));
    candidates.push(PathBuf::from("/var/db/timezone/zoneinfo").join(tz_name));

    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Some(off) = parse_tzif_offset_at(&bytes, unix_ts) {
                if let Ok(mut guard) = cache.write() {
                    if guard.len() >= 64 {
                        guard.clear();
                    }
                    guard.insert(tz_name.to_string(), bytes);
                }
                return Some(off);
            }
        }
    }
    None
}

fn parse_tzif_offset_at(data: &[u8], unix_ts: i64) -> Option<i32> {
    fn read_u32(b: &[u8], off: usize) -> Option<u32> {
        let slice: [u8; 4] = b.get(off..off + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(slice))
    }
    fn read_i32(b: &[u8], off: usize) -> Option<i32> {
        let slice: [u8; 4] = b.get(off..off + 4)?.try_into().ok()?;
        Some(i32::from_be_bytes(slice))
    }
    fn read_i64(b: &[u8], off: usize) -> Option<i64> {
        let slice: [u8; 8] = b.get(off..off + 8)?.try_into().ok()?;
        Some(i64::from_be_bytes(slice))
    }

    if data.len() < 44 || &data[0..4] != b"TZif" {
        return None;
    }
    let version = data[4];
    let isutcnt_v1 = read_u32(data, 20)? as usize;
    let isstdcnt_v1 = read_u32(data, 24)? as usize;
    let leapcnt_v1 = read_u32(data, 28)? as usize;
    let timecnt_v1 = read_u32(data, 32)? as usize;
    let typecnt_v1 = read_u32(data, 36)? as usize;
    let charcnt_v1 = read_u32(data, 40)? as usize;

    let v1_body_len = timecnt_v1
        .checked_mul(5)?
        .checked_add(typecnt_v1.checked_mul(6)?)?
        .checked_add(charcnt_v1)?
        .checked_add(leapcnt_v1.checked_mul(8)?)?
        .checked_add(isstdcnt_v1)?
        .checked_add(isutcnt_v1)?;

    let (header_off, is_64bit) = if matches!(version, b'2' | b'3' | b'4') {
        let v2_off = 44usize.checked_add(v1_body_len)?;
        if data.get(v2_off..v2_off + 4) == Some(b"TZif") && data.len() >= v2_off + 44 {
            (v2_off, true)
        } else {
            (0, false)
        }
    } else {
        (0, false)
    };

    let isutcnt = read_u32(data, header_off + 20)? as usize;
    let isstdcnt = read_u32(data, header_off + 24)? as usize;
    let leapcnt = read_u32(data, header_off + 28)? as usize;
    let timecnt = read_u32(data, header_off + 32)? as usize;
    let typecnt = read_u32(data, header_off + 36)? as usize;
    let charcnt = read_u32(data, header_off + 40)? as usize;
    if typecnt == 0 {
        return None;
    }

    let time_size = if is_64bit { 8usize } else { 4usize };
    let leap_size = if is_64bit { 12usize } else { 8usize };
    let times_off = header_off + 44;
    let indices_off = times_off.checked_add(timecnt.checked_mul(time_size)?)?;
    let types_off = indices_off.checked_add(timecnt)?;
    let types_end = types_off.checked_add(typecnt.checked_mul(6)?)?;
    if types_end > data.len() {
        return None;
    }

    let mut chosen_type: usize = 0;
    let mut past_last_transition = timecnt == 0;
    if timecnt > 0 {
        let mut lo = 0usize;
        let mut hi = timecnt;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let t = if is_64bit {
                read_i64(data, times_off + mid * 8)?
            } else {
                read_i32(data, times_off + mid * 4)? as i64
            };
            if t <= unix_ts {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        past_last_transition = lo == timecnt;
        if lo > 0 {
            chosen_type = *data.get(indices_off + lo - 1)? as usize;
        } else {
            for idx in 0..typecnt {
                if *data.get(types_off + idx * 6 + 4)? == 0 {
                    chosen_type = idx;
                    break;
                }
            }
        }
    }

    // RFC 8536 v2/v3 slim tzdata: timestamps past the last transition use the trailing POSIX TZ footer.
    if is_64bit && past_last_transition {
        if let Some(footer_off) = types_end
            .checked_add(charcnt)
            .and_then(|o| o.checked_add(leapcnt.checked_mul(leap_size)?))
            .and_then(|o| o.checked_add(isstdcnt))
            .and_then(|o| o.checked_add(isutcnt))
        {
            if footer_off < data.len() {
                if let Ok(footer_str) = std::str::from_utf8(&data[footer_off..]) {
                    let tz_rule = footer_str.trim();
                    if !tz_rule.is_empty() {
                        if let Some(off) = evaluate_posix_tz_footer(tz_rule, unix_ts) {
                            return Some(off);
                        }
                    }
                }
            }
        }
    }

    if chosen_type >= typecnt {
        return None;
    }
    read_i32(data, types_off + chosen_type * 6)
}

/// Pure-Rust RFC 8536 Section 3.3.1 POSIX TZ footer evaluator (e.g. `EST5EDT,M3.2.0,M11.1.0`,
/// `CET-1CEST,M3.5.0,M10.5.0/3`, `AEST-10AEDT,M10.1.0,M4.1.0/3`, `CST-8`).
fn evaluate_posix_tz_footer(rule: &str, unix_ts: i64) -> Option<i32> {
    fn skip_tz_name(s: &str) -> Option<&str> {
        let bytes = s.as_bytes();
        if bytes.is_empty() {
            return None;
        }
        if bytes[0] == b'<' {
            let end = s.find('>')?;
            Some(&s[end + 1..])
        } else {
            let len = bytes.iter().take_while(|b| b.is_ascii_alphabetic()).count();
            if len == 0 {
                return None;
            }
            Some(&s[len..])
        }
    }

    fn parse_hms_secs(s: &str, allow_sign: bool) -> Option<(i32, &str)> {
        let mut rest = s;
        let mut sign = 1i32;
        if allow_sign {
            if let Some(r) = rest.strip_prefix('-') {
                sign = -1;
                rest = r;
            } else if let Some(r) = rest.strip_prefix('+') {
                rest = r;
            }
        }
        let h_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if h_len == 0 {
            return None;
        }
        let h: i32 = rest[..h_len].parse().ok()?;
        rest = &rest[h_len..];
        let mut m = 0i32;
        let mut sec = 0i32;
        if let Some(after_colon) = rest.strip_prefix(':') {
            let m_len = after_colon.bytes().take_while(|b| b.is_ascii_digit()).count();
            if m_len == 0 {
                return None;
            }
            m = after_colon[..m_len].parse().ok()?;
            rest = &after_colon[m_len..];
            if let Some(after_colon2) = rest.strip_prefix(':') {
                let s_len = after_colon2.bytes().take_while(|b| b.is_ascii_digit()).count();
                if s_len == 0 {
                    return None;
                }
                sec = after_colon2[..s_len].parse().ok()?;
                rest = &after_colon2[s_len..];
            }
        }
        Some((sign * (h * 3600 + m * 60 + sec), rest))
    }

    fn resolve_rule_midnight_utc(spec: &str, year: i32) -> Option<(i64, i32)> {
        let (date_part, time_secs) = match spec.split_once('/') {
            Some((d, t)) => {
                let (secs, rem) = parse_hms_secs(t, true)?;
                if !rem.is_empty() {
                    return None;
                }
                (d, secs)
            }
            None => (spec, 2 * 3600),
        };
        let naive_date = if let Some(m_rest) = date_part.strip_prefix('M') {
            let mut parts = m_rest.split('.');
            let month: u32 = parts.next()?.parse().ok()?;
            let week: u32 = parts.next()?.parse().ok()?;
            let dow: u32 = parts.next()?.parse().ok()?;
            if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=5).contains(&week) || dow > 6 {
                return None;
            }
            let first = chrono::NaiveDate::from_ymd_opt(year, month, 1)?;
            let first_dow = first.weekday().num_days_from_sunday();
            let offset_days = (dow + 7 - first_dow) % 7;
            let mut day = 1 + offset_days + (week - 1) * 7;
            let next_month_first = if month == 12 {
                chrono::NaiveDate::from_ymd_opt(year + 1, 1, 1)?
            } else {
                chrono::NaiveDate::from_ymd_opt(year, month + 1, 1)?
            };
            let days_in_month = (next_month_first - first).num_days() as u32;
            while day > days_in_month {
                day -= 7;
            }
            chrono::NaiveDate::from_ymd_opt(year, month, day)?
        } else if let Some(j_rest) = date_part.strip_prefix('J') {
            let jday: u32 = j_rest.parse().ok()?;
            if !(1..=365).contains(&jday) {
                return None;
            }
            let is_leap = chrono::NaiveDate::from_ymd_opt(year, 2, 29).is_some();
            let ordinal = if is_leap && jday >= 60 { jday + 1 } else { jday };
            chrono::NaiveDate::from_yo_opt(year, ordinal)?
        } else {
            let zday: u32 = date_part.parse().ok()?;
            chrono::NaiveDate::from_yo_opt(year, zday + 1)?
        };
        let midnight = naive_date.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
        Some((midnight, time_secs))
    }

    let rest = skip_tz_name(rule)?;
    let (posix_std, rest) = parse_hms_secs(rest, true)?;
    // POSIX TZ offset has inverted sign relative to UTC (e.g. EST5 == UTC-5, CST-8 == UTC+8).
    let std_offset_secs = -posix_std;
    if rest.is_empty() {
        return Some(std_offset_secs);
    }
    let rest = skip_tz_name(rest)?;
    let (dst_offset_secs, rest) = if rest.is_empty() || rest.starts_with(',') {
        (std_offset_secs + 3600, rest)
    } else {
        let (posix_dst, after) = parse_hms_secs(rest, true)?;
        (-posix_dst, after)
    };
    let Some(rules_part) = rest.strip_prefix(',') else {
        return Some(std_offset_secs);
    };
    let (start_spec, end_spec) = rules_part.split_once(',')?;
    let approx_dt = DateTime::from_timestamp(unix_ts + std_offset_secs as i64, 0)?;
    let year = approx_dt.year();
    let (start_mid, start_t) = resolve_rule_midnight_utc(start_spec, year)?;
    let (end_mid, end_t) = resolve_rule_midnight_utc(end_spec, year)?;
    let start_utc = start_mid + start_t as i64 - std_offset_secs as i64;
    let end_utc = end_mid + end_t as i64 - dst_offset_secs as i64;
    let in_dst = if start_utc < end_utc {
        unix_ts >= start_utc && unix_ts < end_utc
    } else {
        unix_ts >= start_utc || unix_ts < end_utc
    };
    Some(if in_dst { dst_offset_secs } else { std_offset_secs })
}

fn cron_matches_tz<Tz: chrono::TimeZone>(expr: &str, dt: &DateTime<Tz>) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }
    let minute = dt.minute();
    let hour = dt.hour();
    let dom = dt.day();
    let month = dt.month();
    let dow = dt.weekday().num_days_from_sunday(); // 0=Sun..6=Sat

    cron_field_matches(fields[0], minute, 0, 59)
        && cron_field_matches(fields[1], hour, 0, 23)
        && cron_field_matches(fields[2], dom, 1, 31)
        && cron_field_matches(fields[3], month, 1, 12)
        && cron_dow_matches(fields[4], dow)
}

fn cron_dow_matches(field: &str, dow: u32) -> bool {
    // Allow both 0 and 7 for Sunday.
    cron_field_matches(field, dow, 0, 7) || (dow == 0 && cron_field_matches(field, 7, 0, 7))
}

fn cron_field_matches(field: &str, value: u32, min: u32, max: u32) -> bool {
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (range_part, step) = match part.split_once('/') {
            Some((lhs, rhs)) => {
                let Ok(step_val) = rhs.parse::<u32>() else {
                    return false;
                };
                if step_val == 0 {
                    return false;
                }
                (lhs, step_val)
            }
            None => (part, 1),
        };

        if range_part == "*" {
            if value >= min && value <= max && (value - min).is_multiple_of(step) {
                return true;
            }
            continue;
        }

        if let Some((start_s, end_s)) = range_part.split_once('-') {
            let (Ok(start), Ok(end)) = (start_s.parse::<u32>(), end_s.parse::<u32>()) else {
                return false;
            };
            if start < min || end > max || start > end {
                return false;
            }
            if value >= start && value <= end && (value - start).is_multiple_of(step) {
                return true;
            }
            continue;
        }

        let Ok(exact) = range_part.parse::<u32>() else {
            return false;
        };
        if exact < min || exact > max {
            return false;
        }
        if value == exact {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn cron_matcher_handles_standard_expressions() {
        let dt = Utc.with_ymd_and_hms(2026, 12, 11, 14, 15, 0).unwrap(); // Friday (dow=5)
        assert!(cron_matches("*/5 * * * *", dt));
        assert!(cron_matches("15 14 11 12 5", dt));
        assert!(cron_matches("0,15,30 10-16 * * 1-5", dt));
        assert!(!cron_matches("*/10 * * * *", dt));
        assert!(!cron_matches("15 14 * * 0", dt));
        assert!(!cron_matches("invalid cron", dt));
    }

    #[test]
    fn cron_timezone_parity_and_silent_ok_markers() {
        // 2026-12-22 01:30 UTC == 2026-12-22 09:30 Asia/Shanghai (+08:00)
        let utc_dt = Utc.with_ymd_and_hms(2026, 12, 22, 1, 30, 0).unwrap();
        assert!(cron_matches_in_timezone("30 1 * * *", utc_dt, "UTC"));
        assert!(!cron_matches_in_timezone("30 9 * * *", utc_dt, "UTC"));
        assert!(cron_matches_in_timezone("30 9 * * *", utc_dt, "Asia/Shanghai"));
        assert!(!cron_matches_in_timezone("30 1 * * *", utc_dt, "Asia/Shanghai"));

        assert!(is_silent_ok_reply("[SILENT_OK]"));
        assert!(is_silent_ok_reply("  `[silent_ok]` \n"));
        assert!(is_silent_ok_reply("NO_REPLY"));
        assert!(is_silent_ok_reply("  no_reply\n"));
        assert!(!is_silent_ok_reply("[SILENT_OK] failed: disk 99% full"));
        assert!(!is_silent_ok_reply("Service nginx restarted"));

        // P1-1: 4-byte non-ASCII UTF-8 offset strings must never panic
        assert_eq!(parse_fixed_offset_secs("+东8"), None);
        assert_eq!(parse_fixed_offset_secs("+0800"), Some(8 * 3600));

        // P1-6: RFC 8536 POSIX TZ footer DST evaluation (Northern & Southern Hemisphere)
        let winter_utc = Utc.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).unwrap().timestamp();
        let summer_utc = Utc.with_ymd_and_hms(2026, 7, 15, 12, 0, 0).unwrap().timestamp();
        assert_eq!(
            evaluate_posix_tz_footer("EST5EDT,M3.2.0,M11.1.0", winter_utc),
            Some(-5 * 3600)
        );
        assert_eq!(
            evaluate_posix_tz_footer("EST5EDT,M3.2.0,M11.1.0", summer_utc),
            Some(-4 * 3600)
        );
        assert_eq!(
            evaluate_posix_tz_footer("CET-1CEST,M3.5.0,M10.5.0/3", winter_utc),
            Some(3600)
        );
        assert_eq!(
            evaluate_posix_tz_footer("CET-1CEST,M3.5.0,M10.5.0/3", summer_utc),
            Some(2 * 3600)
        );
        assert_eq!(
            evaluate_posix_tz_footer("AEST-10AEDT,M10.1.0,M4.1.0/3", winter_utc),
            Some(11 * 3600)
        );
        assert_eq!(
            evaluate_posix_tz_footer("AEST-10AEDT,M10.1.0,M4.1.0/3", summer_utc),
            Some(10 * 3600)
        );
        assert_eq!(evaluate_posix_tz_footer("CST-8", winter_utc), Some(8 * 3600));
    }

    #[tokio::test]
    async fn server_bot_precheck_short_circuit_and_circuit_breaker() {
        let tmp = tempfile::TempDir::new().unwrap();
        let store = KeelHubStore::open(tmp.path().join("hub.db")).unwrap();
        let bot = SharedBotSpec {
            id: "bot-srv-patrol".into(),
            name: "Server Patrol".into(),
            handle: "@srv-patrol".into(),
            description: "Patrol bot".into(),
            host_node_id: "srv-1".into(),
            host_node_name: "HK Server".into(),
            engine: "shell".into(),
            model_id: None,
            effort: None,
            permission_mode: "auto".into(),
            system_prompt: None,
            command: vec!["/bin/sh".into(), "-c".into(), "echo '[SILENT_OK]'".into()],
            working_dir: None,
            timeout_secs: 15,
            interval_secs: None,
            schedule_cron: Some("* * * * *".into()),
            enabled: true,
            status: "online".into(),
            scope_summary: "patrol".into(),
            thread_id: None,
            notify_on_success: true,
            notify_on_failure: true,
            last_run_at: None,
            last_summary: None,
            created_at: Utc::now().to_rfc3339(),
            updated_at: Utc::now().to_rfc3339(),
        };
        store.upsert_bot(bot.clone()).unwrap();
        store
            .set_bot_runtime_meta(
                &bot.id,
                Some("Asia/Shanghai"),
                Some("exit 1"),
                Some("home_chat"),
            )
            .unwrap();

        let notifier = BlindPushNotifier::new("test-node", None).unwrap();
        let runner = BotRunner::new(store.clone(), notifier);
        // Cron run short-circuits on non-zero precheck with 0 agent execution
        let skipped = runner.trigger_bot(&bot.id, "cron", None).await.unwrap();
        assert_eq!(skipped.status, "skipped_precheck");
        assert_eq!(skipped.exit_code, Some(1));

        // Manual run bypasses precheck and completes normally
        let manual = runner.trigger_bot(&bot.id, "manual", None).await.unwrap();
        assert_eq!(manual.status, "succeeded");

        // Cron run with exit 0 precheck executes and produces silent_ok
        store
            .set_bot_runtime_meta(&bot.id, None, Some("exit 0"), None)
            .unwrap();
        let silent = runner.trigger_bot(&bot.id, "cron", None).await.unwrap();
        assert_eq!(silent.status, "silent_ok");

        // 3 consecutive failures open circuit breaker
        let (f1, s1) = store
            .record_bot_run_outcome_state(&bot.id, false, 3, None, None)
            .unwrap();
        let (f2, s2) = store
            .record_bot_run_outcome_state(&bot.id, false, 3, None, None)
            .unwrap();
        let (f3, s3) = store
            .record_bot_run_outcome_state(&bot.id, false, 3, None, None)
            .unwrap();
        assert_eq!((f1, s1.as_str()), (1, "error"));
        assert_eq!((f2, s2.as_str()), (2, "error"));
        assert_eq!((f3, s3.as_str()), (3, "circuit_open"));
        assert_eq!(
            store.get_bot(&bot.id).unwrap().unwrap().status,
            "circuit_open"
        );

        // Reset restores online & 0 failures
        store.reset_bot_circuit_breaker(&bot.id).unwrap();
        let meta = store.get_bot_runtime_meta(&bot.id).unwrap();
        assert_eq!(meta.consecutive_failures, 0);
        assert_eq!(store.get_bot(&bot.id).unwrap().unwrap().status, "idle");
    }
}

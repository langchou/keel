use crate::acp_runtime::{AcpEngineId, AcpRuntime, RemoteAcpPromptRequest};
use crate::error::{ServerError, ServerResult};
use crate::hub_store::{HubBotRun, KeelHubStore, SharedBotSpec};
use chrono::{DateTime, Datelike, Timelike, Utc};
use keel_mesh::identity::csprng_bytes;
use keel_mesh::RpcStreamSender;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Hard output capture ceiling per stream (stdout / stderr) for a single BOT run.
pub const MAX_BOT_STREAM_BYTES: usize = 64 * 1024;

/// Maximum blind push HTTP timeout.
const BLIND_PUSH_TIMEOUT: Duration = Duration::from_secs(10);

/// Sensitive environment variables scrubbed from BOT child processes.
const SCRUBBED_CHILD_ENV_VARS: &[&str] = &[
    "KEEL_SERVER_API_TOKEN",
    "KEEL_PUSH_WEBHOOK_URL",
    "KEEL_ENROLL_TICKET",
    "KEEL_MESH_ROOT_MNEMONIC",
    "AWS_SECRET_ACCESS_KEY",
    "GITHUB_TOKEN",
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

        let is_acp_bot =
            AcpEngineId::from_str_lossy(&bot.engine).is_some() && bot.command.is_empty();

        if !is_acp_bot && (bot.command.is_empty() || bot.command[0].trim().is_empty()) {
            return Err(ServerError::BotExecution(format!(
                "shared bot '{}' has an empty command",
                bot.id
            )));
        }

        let run_id = format!("run_{}", hex::encode(csprng_bytes::<8>()));
        let started_at = Utc::now().to_rfc3339();
        let started_instant = Instant::now();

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
        };

        self.store.insert_bot_run(&run)?;
        let _ = self
            .store
            .update_bot_run_state(&bot.id, "running", Some(&started_at), None);

        if is_acp_bot {
            let prompt_text = prompt_override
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
            let thread_id = bot
                .thread_id
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("bot-thread-{}", bot.id));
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

            match acp_outcome {
                Ok(resp) => {
                    run.status = "succeeded".to_string();
                    run.exit_code = Some(0);
                    run.stdout_log = truncate_utf8(&resp.text, MAX_BOT_STREAM_BYTES);
                    let preview = resp
                        .text
                        .lines()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("completed")
                        .trim();
                    run.summary = truncate_utf8(preview, 240);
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

            let should_notify = match run.status.as_str() {
                "succeeded" => bot.notify_on_success,
                _ => bot.notify_on_failure,
            };
            if should_notify && self.notifier.is_configured() {
                let push_payload =
                    build_blind_push_for_bot_run(self.notifier.host_name(), &bot, &run.status);
                if let Ok(sent) = self.notifier.send(&push_payload).await {
                    run.blind_push_sent = sent;
                }
            }

            self.store.finish_bot_run(&run)?;
            let next_bot_status = if run.status == "succeeded" {
                "idle"
            } else {
                "error"
            };
            let _ = self.store.update_bot_run_state(
                &bot.id,
                next_bot_status,
                Some(&finished_at),
                Some(&run.summary),
            );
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

        match exec_outcome {
            Ok(CommandOutcome::Exited {
                exit_code,
                stdout,
                stderr,
            }) => {
                let succeeded = exit_code == Some(0);
                run.status = if succeeded {
                    "succeeded".to_string()
                } else {
                    "failed".to_string()
                };
                run.exit_code = exit_code;
                run.stdout_log = stdout;
                run.stderr_log = stderr;
                run.summary = if succeeded {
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

        // Anonymized blind push notification (ZERO logs, ZERO source, ZERO secrets!)
        let should_notify = match run.status.as_str() {
            "succeeded" => bot.notify_on_success,
            _ => bot.notify_on_failure,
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
        let next_bot_status = if run.status == "succeeded" {
            "idle"
        } else {
            "error"
        };
        let _ = self.store.update_bot_run_state(
            &bot.id,
            next_bot_status,
            Some(&finished_at),
            Some(&run.summary),
        );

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

        let mut executed = Vec::new();
        for bot in bots {
            if !bot.enabled || bot.status == "running" || bot.status == "paused" {
                continue;
            }
            if !self.is_bot_due(&bot, now) {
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

    fn is_bot_due(&self, bot: &SharedBotSpec, now: DateTime<Utc>) -> bool {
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

        // 2. 5-field cron scheduling (`schedule_cron`, at most once per matching UTC minute)
        if let Some(expr) = bot.schedule_cron.as_deref() {
            if cron_matches(expr, now) {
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
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| ServerError::BotExecution(format!("failed to spawn '{}': {e}", command[0])))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        if let Some(pipe) = stdout_pipe {
            read_bounded_stream(pipe, MAX_BOT_STREAM_BYTES).await
        } else {
            String::new()
        }
    });
    let stderr_task = tokio::spawn(async move {
        if let Some(pipe) = stderr_pipe {
            read_bounded_stream(pipe, MAX_BOT_STREAM_BYTES).await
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
            let _ = child.kill().await;
            Err(ServerError::BotExecution(format!("wait failed: {err}")))
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let stdout = tokio::time::timeout(Duration::from_millis(250), stdout_task)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            let stderr = tokio::time::timeout(Duration::from_millis(250), stderr_task)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            Ok(CommandOutcome::TimedOut { stdout, stderr })
        }
    }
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

/// Evaluates a standard 5-field cron expression (`min hour dom month dow`) against `dt` (UTC).
/// Supports `*`, `*/step`, exact integers, ranges `a-b`, stepped ranges `a-b/s`, and comma lists.
pub fn cron_matches(expr: &str, dt: DateTime<Utc>) -> bool {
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
}

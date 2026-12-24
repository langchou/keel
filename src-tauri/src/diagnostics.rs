use crate::traits::EventSink;
use crate::types::{
    DiagnosticLogEntry, SelfCheckResult, SelfDebugInstanceInfo, SelfDebugLogLine,
};
use anyhow::{anyhow, Result};
use std::collections::VecDeque;
use std::fmt;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::Layer;

pub const DEFAULT_LOG_CAPACITY: usize = 200;
pub const SELF_DEBUG_LOG_CAPACITY: usize = 250;
pub const MAX_TRACKED_INSTANCES: usize = 12;

/// Thread-safe bounded ring buffer capturing recent `tracing` events in memory
/// for live inspection inside Keel's Self-Bootstrap & Diagnostics panel.
pub struct LogRingBuffer {
    capacity: usize,
    entries: Mutex<VecDeque<DiagnosticLogEntry>>,
}

impl LogRingBuffer {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: Mutex::new(VecDeque::with_capacity(cap)),
        }
    }

    pub fn default_capacity() -> Self {
        Self::new(DEFAULT_LOG_CAPACITY)
    }

    pub fn push(&self, entry: DiagnosticLogEntry) {
        if let Ok(mut guard) = self.entries.lock() {
            while guard.len() >= self.capacity {
                guard.pop_front();
            }
            guard.push_back(entry);
        }
    }

    pub fn snapshot(&self) -> Vec<DiagnosticLogEntry> {
        self.entries
            .lock()
            .map(|guard| guard.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.clear();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.lock().map(|guard| guard.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// `tracing_subscriber::Layer` forwarding events into a shared [`LogRingBuffer`].
pub struct RingBufferLayer {
    buffer: Arc<LogRingBuffer>,
}

impl RingBufferLayer {
    pub fn new(buffer: Arc<LogRingBuffer>) -> Self {
        Self { buffer }
    }
}

#[derive(Default)]
struct MessageVisitor {
    message: Option<String>,
    fields: Vec<String>,
}

impl MessageVisitor {
    fn into_message(self) -> String {
        match (self.message, self.fields.is_empty()) {
            (Some(msg), true) => msg,
            (Some(msg), false) => format!("{msg} ({})", self.fields.join(", ")),
            (None, false) => self.fields.join(", "),
            (None, true) => String::new(),
        }
    }
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        } else {
            self.fields.push(format!("{}={}", field.name(), value));
        }
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        } else {
            self.fields.push(format!("{}={}", field.name(), value));
        }
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        } else {
            self.fields.push(format!("{}={}", field.name(), value));
        }
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        } else {
            self.fields.push(format!("{}={}", field.name(), value));
        }
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        } else {
            self.fields.push(format!("{}={}", field.name(), value));
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let rendered = format!("{value:?}");
        if field.name() == "message" {
            self.message = Some(rendered);
        } else {
            self.fields.push(format!("{}={}", field.name(), rendered));
        }
    }
}

impl<S: Subscriber> Layer<S> for RingBufferLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);

        let entry = DiagnosticLogEntry {
            timestamp: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            level: meta.level().as_str().to_string(),
            target: meta.target().to_string(),
            message: visitor.into_message(),
        };
        self.buffer.push(entry);
    }
}

/// Optional human-readable instance label from `KEEL_INSTANCE_LABEL` (e.g. `SELF-DEBUG :5174`).
pub fn instance_label() -> Option<String> {
    std::env::var("KEEL_INSTANCE_LABEL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Resolved development server URL when running in dev or self-debug mode.
pub fn dev_url() -> Option<String> {
    if let Ok(raw) = std::env::var("KEEL_DEV_URL") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Ok(port) = std::env::var("KEEL_DEV_PORT") {
        let trimmed = port.trim();
        if !trimmed.is_empty() {
            return Some(format!("http://127.0.0.1:{trimmed}"));
        }
    }
    if cfg!(debug_assertions) {
        Some("http://127.0.0.1:5173".to_string())
    } else {
        None
    }
}

/// Format the native window title for an optional instance label.
pub fn window_title_for_label(label: Option<&str>) -> String {
    match label.map(str::trim).filter(|s| !s.is_empty()) {
        Some(lbl) => format!("Keel — {lbl}"),
        None => "Keel".to_string(),
    }
}

/// Native window title for the current Keel process.
pub fn window_title() -> String {
    window_title_for_label(instance_label().as_deref())
}

/// Shared runtime diagnostics bundle passed to both Tauri commands and the embedded MCP Hub.
#[derive(Clone)]
pub struct DiagnosticsContext {
    pub logs: Arc<LogRingBuffer>,
    pub self_debug: Arc<SelfDebugManager>,
}

struct ManagedSelfDebug {
    info: Mutex<SelfDebugInstanceInfo>,
    logs: Mutex<VecDeque<SelfDebugLogLine>>,
    child: Mutex<Option<Child>>,
}

impl ManagedSelfDebug {
    fn snapshot_info(&self) -> SelfDebugInstanceInfo {
        let log_count = self.logs.lock().map(|g| g.len()).unwrap_or(0);
        let mut info = self
            .info
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| SelfDebugInstanceInfo {
                id: String::new(),
                pid: 0,
                mode: "tauri-dev".to_string(),
                status: "exited".to_string(),
                port: None,
                dev_url: None,
                instance_label: None,
                data_dir: None,
                repo_root: String::new(),
                started_at: String::new(),
                exit_code: None,
                log_count,
            });
        info.log_count = log_count;
        info
    }

    fn push_log(
        &self,
        stream: &str,
        raw_line: &str,
        events: &Arc<dyn EventSink>,
    ) {
        let cleaned = strip_ansi(raw_line).trim_end_matches(&['\r', '\n'][..]).to_string();
        if cleaned.trim().is_empty() {
            return;
        }

        let instance_id = self
            .info
            .lock()
            .map(|g| g.id.clone())
            .unwrap_or_default();

        let entry = SelfDebugLogLine {
            instance_id: instance_id.clone(),
            timestamp: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            stream: stream.to_string(),
            line: cleaned.clone(),
        };

        let log_count = if let Ok(mut guard) = self.logs.lock() {
            while guard.len() >= SELF_DEBUG_LOG_CAPACITY {
                guard.pop_front();
            }
            guard.push_back(entry.clone());
            guard.len()
        } else {
            0
        };

        let mut status_changed = false;
        if let Ok(mut info) = self.info.lock() {
            info.log_count = log_count;
            if apply_output_metadata(&mut info, &cleaned) {
                status_changed = true;
            }
        }

        if let Ok(payload) = serde_json::to_value(&entry) {
            events.emit_json("keel-self-debug-log", payload);
        }

        if status_changed {
            let snap = self.snapshot_info();
            if let Ok(payload) = serde_json::to_value(&snap) {
                events.emit_json("keel-self-debug-status", payload);
            }
        }
    }
}

/// Manages sandboxed self-debug child processes, piped stdout/stderr logs, and self-check results.
pub struct SelfDebugManager {
    events: Arc<dyn EventSink>,
    host_data_dir: Option<PathBuf>,
    instances: Arc<Mutex<Vec<Arc<ManagedSelfDebug>>>>,
    last_self_check: Arc<Mutex<Option<SelfCheckResult>>>,
}

impl SelfDebugManager {
    pub fn new(events: Arc<dyn EventSink>) -> Self {
        Self {
            events,
            host_data_dir: None,
            instances: Arc::new(Mutex::new(Vec::new())),
            last_self_check: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_host_data_dir(mut self, dir: PathBuf) -> Self {
        self.host_data_dir = Some(dir);
        self
    }

    pub fn launch(
        &self,
        node_bin: &Path,
        script_path: &Path,
        repo_root: &Path,
        web_only: bool,
        augmented_path: Option<String>,
    ) -> Result<SelfDebugInstanceInfo> {
        let mut cmd = Command::new(node_bin);
        cmd.current_dir(repo_root)
            .arg(script_path)
            // Clear instance-scoped env vars so the child cleanly picks a fresh port & label.
            .env_remove("KEEL_DEV_PORT")
            .env_remove("KEEL_DEV_URL")
            .env_remove("KEEL_INSTANCE_LABEL")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if web_only {
            cmd.arg("--web-only");
        }

        if let Some(path_val) = augmented_path {
            cmd.env("PATH", path_val);
        }

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = cmd.spawn().map_err(|err| {
            anyhow!(
                "启动自举调试脚本失败 ({} {}): {err}",
                node_bin.display(),
                script_path.display()
            )
        })?;

        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let mode = if web_only { "web-only" } else { "tauri-dev" }.to_string();
        let id = format!("sdbg-{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let started_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

        let info = SelfDebugInstanceInfo {
            id: id.clone(),
            pid,
            mode: mode.clone(),
            status: "starting".to_string(),
            port: None,
            dev_url: None,
            instance_label: None,
            data_dir: None,
            repo_root: repo_root.display().to_string(),
            started_at,
            exit_code: None,
            log_count: 0,
        };

        let managed = Arc::new(ManagedSelfDebug {
            info: Mutex::new(info.clone()),
            logs: Mutex::new(VecDeque::with_capacity(SELF_DEBUG_LOG_CAPACITY)),
            child: Mutex::new(Some(child)),
        });

        {
            if let Ok(mut list) = self.instances.lock() {
                list.push(managed.clone());
                // Retain recent history without leaking unbounded exited entries
                while list.len() > MAX_TRACKED_INSTANCES {
                    if let Some(pos) = list.iter().position(|inst| {
                        let st = inst.snapshot_info().status;
                        st == "exited" || st == "failed"
                    }) {
                        list.remove(pos);
                    } else {
                        break;
                    }
                }
            }
        }

        managed.push_log(
            "system",
            &format!("启动隔离自举实例 (PID {pid}, mode={mode})…"),
            &self.events,
        );

        if let Some(out) = stdout {
            let m = managed.clone();
            let ev = self.events.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(out);
                for line in reader.lines().map_while(Result::ok) {
                    m.push_log("stdout", &line, &ev);
                }
            });
        }

        if let Some(err) = stderr {
            let m = managed.clone();
            let ev = self.events.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(err);
                for line in reader.lines().map_while(Result::ok) {
                    m.push_log("stderr", &line, &ev);
                }
            });
        }

        // Background non-blocking exit monitor (never holds child lock across sleep)
        {
            let m = managed.clone();
            let ev = self.events.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(250));
                let exit_outcome = {
                    let Ok(mut guard) = m.child.lock() else {
                        break;
                    };
                    match guard.as_mut() {
                        Some(child_proc) => match child_proc.try_wait() {
                            Ok(Some(status)) => {
                                *guard = None;
                                Some(status.code())
                            }
                            Ok(None) => None,
                            Err(_) => {
                                *guard = None;
                                Some(None)
                            }
                        },
                        None => break,
                    }
                };

                if let Some(code) = exit_outcome {
                    let already_stopped = m
                        .info
                        .lock()
                        .map(|g| g.status == "exited")
                        .unwrap_or(false);
                    if let Ok(mut guard) = m.info.lock() {
                        guard.exit_code = code;
                        if !already_stopped {
                            guard.status = if code == Some(0) || code.is_none() {
                                "exited".to_string()
                            } else {
                                "failed".to_string()
                            };
                        }
                    }
                    let snap = m.snapshot_info();
                    m.push_log(
                        "system",
                        &format!(
                            "沙箱实例已结束 (status={}, exit={})",
                            snap.status,
                            code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into())
                        ),
                        &ev,
                    );
                    if let Ok(payload) = serde_json::to_value(&snap) {
                        ev.emit_json("keel-self-debug-status", payload);
                    }
                    break;
                }
            });
        }

        let snap = managed.snapshot_info();
        if let Ok(payload) = serde_json::to_value(&snap) {
            self.events.emit_json("keel-self-debug-status", payload);
        }

        Ok(snap)
    }

    pub fn list_instances(&self) -> Vec<SelfDebugInstanceInfo> {
        let mut out: Vec<SelfDebugInstanceInfo> = self
            .instances
            .lock()
            .map(|list| list.iter().map(|m| m.snapshot_info()).collect())
            .unwrap_or_default();
        out.reverse();
        out
    }

    pub fn get_logs(&self, instance_id: &str, limit: Option<usize>) -> Vec<SelfDebugLogLine> {
        let max_lines = limit.unwrap_or(SELF_DEBUG_LOG_CAPACITY).clamp(1, SELF_DEBUG_LOG_CAPACITY);
        let target = self.instances.lock().ok().and_then(|list| {
            list.iter()
                .find(|m| m.info.lock().map(|i| i.id == instance_id).unwrap_or(false))
                .cloned()
        });
        let Some(inst) = target else {
            return Vec::new();
        };
        let guard = match inst.logs.lock() {
            Ok(g) => g,
            Err(_) => return Vec::new(),
        };
        let skip = guard.len().saturating_sub(max_lines);
        guard.iter().skip(skip).cloned().collect()
    }

    pub fn stop_instance(&self, instance_id: &str) -> Result<SelfDebugInstanceInfo> {
        let target = self
            .instances
            .lock()
            .map_err(|_| anyhow!("self-debug lock poisoned"))?
            .iter()
            .find(|m| m.info.lock().map(|i| i.id == instance_id).unwrap_or(false))
            .cloned()
            .ok_or_else(|| anyhow!("未找到自举实例: {instance_id}"))?;

        let snap_before = target.snapshot_info();
        let pid = snap_before.pid;
        if let Ok(mut guard) = target.info.lock() {
            guard.status = "exited".to_string();
        }

        terminate_managed_child(&target, pid);
        shutdown_isolated_debug_daemon_for_host(
            snap_before.data_dir.as_deref(),
            self.host_data_dir.as_deref(),
        );
        target.push_log("system", &format!("已手动停止沙箱实例 (PID {pid})"), &self.events);

        let snap = target.snapshot_info();
        if let Ok(payload) = serde_json::to_value(&snap) {
            self.events.emit_json("keel-self-debug-status", payload);
        }
        Ok(snap)
    }

    pub fn stop_all(&self) {
        let snapshot: Vec<Arc<ManagedSelfDebug>> = self
            .instances
            .lock()
            .map(|list| list.clone())
            .unwrap_or_default();
        for inst in snapshot {
            let info = inst.snapshot_info();
            terminate_managed_child(&inst, info.pid);
            shutdown_isolated_debug_daemon_for_host(
                info.data_dir.as_deref(),
                self.host_data_dir.as_deref(),
            );
        }
    }

    pub fn record_self_check(&self, result: SelfCheckResult) {
        if let Ok(mut guard) = self.last_self_check.lock() {
            *guard = Some(result.clone());
        }
        if let Ok(payload) = serde_json::to_value(&result) {
            self.events.emit_json("keel-self-check-result", payload);
        }
    }

    pub fn last_self_check(&self) -> Option<SelfCheckResult> {
        self.last_self_check.lock().ok().and_then(|g| g.clone())
    }
}

impl Drop for SelfDebugManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// Shut down ONLY the isolated self-debug `keeld` instance belonging to `debug_data_dir`,
/// strictly failing closed if `target_path` is relative, if primary `data_dir` cannot be resolved,
/// if `target_path` or its `run/` subdir aliases the host's primary `data_dir`, or if both resolve
/// to the same `keeld` PID.
pub fn shutdown_isolated_debug_daemon(debug_data_dir: Option<&str>) -> bool {
    shutdown_isolated_debug_daemon_for_host(debug_data_dir, None)
}

pub fn shutdown_isolated_debug_daemon_for_host(
    debug_data_dir: Option<&str>,
    host_data_dir: Option<&Path>,
) -> bool {
    let Some(raw) = debug_data_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let target_path = Path::new(raw);
    if !target_path.is_absolute() {
        tracing::warn!(
            target = %target_path.display(),
            "Refusing to shut down self-debug keeld with non-absolute data_dir"
        );
        return false;
    }

    // Fail closed if primary data_dir cannot be determined.
    let primary_dir = match host_data_dir
        .map(Path::to_path_buf)
        .or_else(|| crate::store::migration::resolve_default_data_dir().ok())
    {
        Some(dir) => dir,
        None => {
            tracing::warn!(
                target = %target_path.display(),
                "Refusing to shut down self-debug keeld because primary data_dir could not be resolved"
            );
            return false;
        }
    };

    let same_path_or_run = |a: &Path, b: &Path| -> bool {
        if a == b {
            return true;
        }
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => ca == cb,
            _ => false,
        }
    };
    if same_path_or_run(target_path, &primary_dir)
        || same_path_or_run(&target_path.join("run"), &primary_dir.join("run"))
    {
        tracing::warn!(
            target = %target_path.display(),
            primary = %primary_dir.display(),
            "Refusing to shut down host primary keeld from SelfDebugManager"
        );
        return false;
    }

    // Additional PID safety check: never target a discovery file whose PID equals the primary daemon.
    if let (Ok(Some(target_disc)), Ok(Some(primary_disc))) = (
        crate::daemon::lock_and_discovery::read_discovery(target_path),
        crate::daemon::lock_and_discovery::read_discovery(&primary_dir),
    ) {
        if target_disc.pid == primary_disc.pid {
            tracing::warn!(
                pid = target_disc.pid,
                target = %target_path.display(),
                "Refusing to shut down keeld PID shared with host primary daemon"
            );
            return false;
        }
    }

    crate::daemon::shutdown_daemon_in_dir_sync(target_path, true)
}

fn terminate_managed_child(target: &ManagedSelfDebug, pid: u32) {
    #[cfg(unix)]
    {
        // Send SIGTERM to the entire process group (-pid) so Vite/pnpm/Tauri children exit cleanly.
        let _ = Command::new("/bin/kill")
            .args(["-TERM", "--", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    if let Ok(mut guard) = target.child.lock() {
        if let Some(mut child) = guard.take() {
            // Give the process group a tiny grace window, then ensure termination.
            std::thread::sleep(Duration::from_millis(120));
            if let Ok(None) = child.try_wait() {
                #[cfg(unix)]
                {
                    let _ = Command::new("/bin/kill")
                        .args(["-KILL", "--", &format!("-{pid}")])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// Strip ANSI / ECMA-48 escape sequences (7-bit & 8-bit CSI, OSC, DCS/SOS/PM/APC, and
/// 2-3 byte ESC sequences) from Vite / Cargo / Node / Pi terminal output.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                // 7-bit CSI: ESC [ ... final byte 0x40..=0x7E
                Some('[') => {
                    let _ = chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... terminated by BEL (\x07), C1 ST (\u{009c}), or 7-bit ST (ESC \)
                Some(']') => {
                    let _ = chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' || c == '\u{009c}' {
                            break;
                        }
                        if c == '\x1b' && matches!(chars.peek(), Some('\\')) {
                            let _ = chars.next();
                            break;
                        }
                    }
                }
                // DCS (P), SOS (X), PM (^), APC (_): terminated by ST (ESC \ or \u{009c}) or BEL
                Some('P' | 'X' | '^' | '_') => {
                    let _ = chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{009c}' || c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && matches!(chars.peek(), Some('\\')) {
                            let _ = chars.next();
                            break;
                        }
                    }
                }
                // nF sequences: ESC + intermediate bytes (0x20..=0x2F) + final byte (0x30..=0x7E)
                Some(next) if (' '..='/').contains(&next) => {
                    let _ = chars.next();
                    for c in chars.by_ref() {
                        if ('0'..='~').contains(&c) || !(' '..='/').contains(&c) {
                            break;
                        }
                    }
                }
                // 2-byte ESC sequences: ESC + final byte (0x30..=0x7E), e.g. ESC =, ESC >
                Some(next) if ('0'..='~').contains(&next) => {
                    let _ = chars.next();
                }
                _ => {}
            }
            continue;
        }
        // 8-bit C1 CSI: U+009B ... final byte 0x40..=0x7E
        if ch == '\u{009b}' {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn extract_port_from_url(url: &str) -> Option<u16> {
    let trimmed = url.trim().trim_end_matches('/');
    let after_scheme = trimmed.split("://").nth(1).unwrap_or(trimmed);
    let host_port = after_scheme.split('/').next().unwrap_or(after_scheme);
    let port_str = host_port.rsplit(':').next()?;
    port_str.parse::<u16>().ok()
}

/// Parse metadata lines emitted by `scripts/keel-self-debug.mjs`, Vite, and Tauri.
/// Returns true if any externally visible field (`dev_url`, `instance_label`, `data_dir`, `status`) changed.
pub fn apply_output_metadata(info: &mut SelfDebugInstanceInfo, line: &str) -> bool {
    let mut changed = false;

    if let Some(rest) = line.split("[keel-self-debug] dev url:").nth(1) {
        let url = rest.trim().trim_end_matches('/').to_string();
        if !url.is_empty() && info.dev_url.as_deref() != Some(url.as_str()) {
            info.port = extract_port_from_url(&url);
            info.dev_url = Some(url);
            changed = true;
        }
    } else if let Some(rest) = line.split("[keel-self-debug] instance label:").nth(1) {
        let label = rest.trim().to_string();
        if !label.is_empty() && info.instance_label.as_deref() != Some(label.as_str()) {
            info.instance_label = Some(label);
            changed = true;
        }
    } else if let Some(rest) = line.split("[keel-self-debug] data dir:").nth(1) {
        let dir = rest
            .split(" (seeded")
            .next()
            .unwrap_or(rest)
            .trim()
            .to_string();
        if !dir.is_empty() && info.data_dir.as_deref() != Some(dir.as_str()) {
            info.data_dir = Some(dir);
            changed = true;
        }
    }

    // Detect Vite ready / Local URL / Keel kernel ready signals
    if line.contains("Local:") && line.contains("http://127.0.0.1:") {
        if let Some(start) = line.find("http://127.0.0.1:") {
            let url = line[start..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_string();
            if !url.is_empty() && info.dev_url.as_deref() != Some(url.as_str()) {
                info.port = extract_port_from_url(&url);
                info.dev_url = Some(url);
                changed = true;
            }
        }
        if info.status == "starting" {
            info.status = "running".to_string();
            changed = true;
        }
    } else if info.status == "starting"
        && (line.contains("ready in ")
            || line.contains("Keel kernel initialized")
            || line.contains("Keel Orchestrator MCP Hub listening"))
    {
        info.status = "running".to_string();
        changed = true;
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    #[test]
    fn ring_buffer_caps_at_capacity_and_clears() {
        let buf = LogRingBuffer::new(3);
        assert!(buf.is_empty());

        for idx in 0..5 {
            buf.push(DiagnosticLogEntry {
                timestamp: format!("2026-01-01T00:00:0{idx}.000Z"),
                level: "INFO".to_string(),
                target: "keel_lib::test".to_string(),
                message: format!("event-{idx}"),
            });
        }

        let snap = buf.snapshot();
        assert_eq!(snap.len(), 3);
        assert_eq!(snap[0].message, "event-2");
        assert_eq!(snap[1].message, "event-3");
        assert_eq!(snap[2].message, "event-4");

        buf.clear();
        assert!(buf.is_empty());
        assert!(buf.snapshot().is_empty());
    }

    #[test]
    fn ring_buffer_layer_captures_tracing_events_and_respects_cap() {
        let buf = Arc::new(LogRingBuffer::new(200));
        let subscriber = tracing_subscriber::registry().with(RingBufferLayer::new(buf.clone()));

        tracing::subscriber::with_default(subscriber, || {
            for idx in 0..205 {
                tracing::info!(seq = idx, "acp handshake tick {idx}");
            }
            tracing::warn!("isolated debug warning");
        });

        let snap = buf.snapshot();
        assert_eq!(snap.len(), 200);
        // 206 total events -> oldest 6 dropped (0..=5), so first remaining is seq=6
        assert!(snap[0].message.contains("acp handshake tick 6"));
        assert!(snap[0].message.contains("seq=6"));
        assert_eq!(snap[0].level, "INFO");

        let last = snap.last().expect("last entry present");
        assert_eq!(last.level, "WARN");
        assert_eq!(last.message, "isolated debug warning");
        assert!(last.target.contains("diagnostics"));
        assert!(!last.timestamp.is_empty());
    }

    #[test]
    fn window_title_formats_primary_and_debug_instances() {
        assert_eq!(window_title_for_label(None), "Keel");
        assert_eq!(window_title_for_label(Some("   ")), "Keel");
        assert_eq!(
            window_title_for_label(Some("SELF-DEBUG :5174")),
            "Keel — SELF-DEBUG :5174"
        );
    }

    #[test]
    fn strip_ansi_and_parse_self_debug_output_metadata() {
        let colored = "\x1b[32m  ➜  \x1b[1mLocal:\x1b[0m   \x1b[36mhttp://127.0.0.1:5175/\x1b[0m";
        let plain = strip_ansi(colored);
        assert!(plain.contains("Local:"));
        assert!(plain.contains("http://127.0.0.1:5175/"));
        assert!(!plain.contains('\x1b'));

        let mut info = SelfDebugInstanceInfo {
            id: "sdbg-test".to_string(),
            pid: 42,
            mode: "web-only".to_string(),
            status: "starting".to_string(),
            port: None,
            dev_url: None,
            instance_label: None,
            data_dir: None,
            repo_root: "/tmp/keel".to_string(),
            started_at: "2026-01-01T00:00:00Z".to_string(),
            exit_code: None,
            log_count: 0,
        };

        assert!(apply_output_metadata(
            &mut info,
            "[keel-self-debug] instance label:  SELF-DEBUG :5175"
        ));
        assert_eq!(info.instance_label.as_deref(), Some("SELF-DEBUG :5175"));

        assert!(apply_output_metadata(
            &mut info,
            "[keel-self-debug] dev url:         http://127.0.0.1:5175"
        ));
        assert_eq!(info.port, Some(5175));
        assert_eq!(info.dev_url.as_deref(), Some("http://127.0.0.1:5175"));

        assert!(apply_output_metadata(
            &mut info,
            "[keel-self-debug] data dir:        /tmp/.keel-debug (seeded config.toml from ~/.keel)"
        ));
        assert_eq!(info.data_dir.as_deref(), Some("/tmp/.keel-debug"));

        assert!(apply_output_metadata(&mut info, &plain));
        assert_eq!(info.status, "running");
    }
}

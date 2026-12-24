//! Detached `keeld` process supervisor & `DrainMode` zero-interruption upgrade handoff.

use crate::control_plane::CONTROL_PLANE_PROTOCOL_VERSION;
use crate::daemon::lock_and_discovery::{is_daemon_lock_free, read_auth_token, read_discovery};
use crate::daemon::DaemonHealthz;
use crate::host_shell::HOST_EVENT_DAEMON_STATE_CHANGED;
use crate::remote::rpc::KernelServices;
use crate::traits::EventSink;
use crate::types::HostDaemonStatus;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const MAX_DAEMON_LOG_BYTES: u64 = 10 * 1024 * 1024;
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(10);
const DAEMON_EXIT_WAIT_TIMEOUT: Duration = Duration::from_secs(4);
const HEALTHZ_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
const DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(40);
const TRAY_BG_SYNC_INTERVAL: Duration = Duration::from_secs(2);

pub struct DaemonSupervisor {
    data_dir: PathBuf,
    expected_version: String,
    keeld_binary_override: RwLock<Option<PathBuf>>,
    embedded_kernel: Option<Arc<KernelServices>>,
    events: Arc<dyn EventSink>,
    client: reqwest::Client,
    last_status: Mutex<HostDaemonStatus>,
    op_lock: tokio::sync::Mutex<()>,
    drain_watcher_active: AtomicBool,
    intentionally_stopped: AtomicBool,
}

impl DaemonSupervisor {
    pub fn new_daemon(
        data_dir: PathBuf,
        events: Arc<dyn EventSink>,
    ) -> Arc<Self> {
        Self::new_daemon_with_version(data_dir, env!("CARGO_PKG_VERSION").to_string(), events)
    }

    pub fn new_daemon_with_version(
        data_dir: PathBuf,
        expected_version: String,
        events: Arc<dyn EventSink>,
    ) -> Arc<Self> {
        let initial = HostDaemonStatus {
            mode: "daemon".to_string(),
            running: false,
            pid: None,
            version: expected_version.clone(),
            protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
            http_base_url: None,
            ws_url: None,
            auth_token: None,
            draining: false,
            pending_upgrade_version: None,
            active_turns: 0,
            active_ptys: 0,
            latest_seq: 0,
            socket_path: None,
        };
        Arc::new(Self {
            data_dir,
            expected_version,
            keeld_binary_override: RwLock::new(None),
            embedded_kernel: None,
            events,
            client: build_loopback_http_client(),
            last_status: Mutex::new(initial),
            op_lock: tokio::sync::Mutex::new(()),
            drain_watcher_active: AtomicBool::new(false),
            intentionally_stopped: AtomicBool::new(false),
        })
    }

    pub fn new_embedded(
        data_dir: PathBuf,
        kernel: Arc<KernelServices>,
        events: Arc<dyn EventSink>,
    ) -> Arc<Self> {
        let version = env!("CARGO_PKG_VERSION").to_string();
        let initial = HostDaemonStatus {
            mode: "embedded".to_string(),
            running: true,
            pid: Some(std::process::id()),
            version: version.clone(),
            protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
            http_base_url: None,
            ws_url: None,
            auth_token: None,
            draining: false,
            pending_upgrade_version: None,
            active_turns: 0,
            active_ptys: 0,
            latest_seq: kernel.event_bus.latest_seq(),
            socket_path: None,
        };
        Arc::new(Self {
            data_dir,
            expected_version: version,
            keeld_binary_override: RwLock::new(None),
            embedded_kernel: Some(kernel),
            events,
            client: build_loopback_http_client(),
            last_status: Mutex::new(initial),
            op_lock: tokio::sync::Mutex::new(()),
            drain_watcher_active: AtomicBool::new(false),
            intentionally_stopped: AtomicBool::new(false),
        })
    }

    pub fn set_keeld_binary_override(&self, path: Option<PathBuf>) {
        if let Ok(mut guard) = self.keeld_binary_override.write() {
            *guard = path;
        }
    }

    pub fn is_embedded(&self) -> bool {
        self.embedded_kernel.is_some()
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn publish_status(&self, next: HostDaemonStatus, force_emit: bool) -> HostDaemonStatus {
        let changed = if let Ok(mut guard) = self.last_status.lock() {
            let diff = status_structurally_changed(&guard, &next);
            *guard = next.clone();
            diff
        } else {
            true
        };
        if force_emit || changed {
            if let Ok(payload) = serde_json::to_value(&next) {
                self.events
                    .emit_json(HOST_EVENT_DAEMON_STATE_CHANGED, payload);
            }
        }
        next
    }

    async fn embedded_status(&self, kernel: &Arc<KernelServices>) -> HostDaemonStatus {
        HostDaemonStatus {
            mode: "embedded".to_string(),
            running: true,
            pid: Some(std::process::id()),
            version: self.expected_version.clone(),
            protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
            http_base_url: None,
            ws_url: None,
            auth_token: None,
            draining: false,
            pending_upgrade_version: None,
            active_turns: kernel.active_turn_count().await,
            active_ptys: kernel.active_pty_count(),
            latest_seq: kernel.event_bus.latest_seq(),
            socket_path: None,
        }
    }

    /// Probe current daemon (or embedded kernel) status without spawning a new process.
    pub async fn status(&self) -> HostDaemonStatus {
        if let Some(ref kernel) = self.embedded_kernel {
            let st = self.embedded_status(kernel).await;
            return self.publish_status(st, false);
        }

        if let Some(live) = self.probe_live_daemon().await {
            return self.publish_status(live, false);
        }

        let offline = HostDaemonStatus {
            mode: "daemon".to_string(),
            running: false,
            pid: None,
            version: self.expected_version.clone(),
            protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
            http_base_url: None,
            ws_url: None,
            auth_token: None,
            draining: false,
            pending_upgrade_version: None,
            active_turns: 0,
            active_ptys: 0,
            latest_seq: 0,
            socket_path: None,
        };
        self.publish_status(offline, false)
    }

    /// Ensure `keeld` is running and healthy; handles version mismatch via zero-interruption
    /// `DrainMode` handoff when in-flight turns/PTYs exist, or immediate hot swap when idle.
    pub async fn ensure_daemon(self: &Arc<Self>) -> Result<HostDaemonStatus> {
        if let Some(ref kernel) = self.embedded_kernel {
            let st = self.embedded_status(kernel).await;
            return Ok(self.publish_status(st, false));
        }

        let _guard = self.op_lock.lock().await;
        self.intentionally_stopped.store(false, Ordering::Release);

        if let Some(live) = self.probe_live_daemon().await {
            if live.version == self.expected_version {
                return Ok(self.publish_status(live, false));
            }

            // Detected an older/different running `keeld` version!
            tracing::info!(
                running_version = %live.version,
                expected_version = %self.expected_version,
                active_turns = live.active_turns,
                active_ptys = live.active_ptys,
                "Detected keeld version mismatch; coordinating upgrade handoff"
            );

            if live.active_turns == 0 && live.active_ptys == 0 {
                let _ = self.send_drain_or_shutdown(&live, true, false).await;
                self.wait_for_daemon_exit(live.pid, live.http_base_url.as_deref())
                    .await;
                let fresh = self.spawn_detached_and_wait_ready(live.pid).await?;
                return Ok(self.publish_status(fresh, true));
            }

            // Busy workload in flight: place old `keeld` into `DrainMode`, stay compatibly connected,
            // and let the background watcher hot-swap to the new `keeld` <1s after turns finish.
            if !live.draining {
                let _ = self.send_drain_or_shutdown(&live, false, false).await;
            }
            let draining_status = self
                .probe_live_daemon()
                .await
                .unwrap_or_else(|| HostDaemonStatus {
                    draining: true,
                    pending_upgrade_version: Some(self.expected_version.clone()),
                    ..live
                });
            let draining_pid = draining_status.pid;
            let draining_base_url = draining_status.http_base_url.clone();
            let published = self.publish_status(draining_status, true);
            self.spawn_drain_handoff_watcher(draining_pid, draining_base_url);
            return Ok(published);
        }

        let fresh = self.spawn_detached_and_wait_ready(None).await?;
        Ok(self.publish_status(fresh, true))
    }

    /// Trigger graceful `DrainMode` restart (`force=false`) or immediate forced restart (`force=true`).
    pub async fn drain_restart(self: &Arc<Self>, force: bool) -> Result<HostDaemonStatus> {
        if let Some(ref kernel) = self.embedded_kernel {
            let st = self.embedded_status(kernel).await;
            return Ok(self.publish_status(st, false));
        }

        let _guard = self.op_lock.lock().await;
        self.intentionally_stopped.store(false, Ordering::Release);

        let Some(live) = self.probe_live_daemon().await else {
            let fresh = self.spawn_detached_and_wait_ready(None).await?;
            return Ok(self.publish_status(fresh, true));
        };

        if force {
            let _ = self.send_drain_or_shutdown(&live, true, true).await;
            self.wait_for_daemon_exit(live.pid, live.http_base_url.as_deref())
                .await;
            let fresh = self.spawn_detached_and_wait_ready(live.pid).await?;
            return Ok(self.publish_status(fresh, true));
        }

        let drain_resp = self.send_drain_or_shutdown(&live, false, false).await?;
        let exiting_immediately = drain_resp
            .get("exitingImmediately")
            .and_then(Value::as_bool)
            .unwrap_or(live.active_turns == 0 && live.active_ptys == 0);

        if exiting_immediately {
            self.wait_for_daemon_exit(live.pid, live.http_base_url.as_deref())
                .await;
            let fresh = self.spawn_detached_and_wait_ready(live.pid).await?;
            return Ok(self.publish_status(fresh, true));
        }

        let mut next = self.probe_live_daemon().await.unwrap_or(live);
        next.draining = true;
        if next.pending_upgrade_version.is_none() {
            next.pending_upgrade_version = Some(self.expected_version.clone());
        }
        let draining_pid = next.pid;
        let draining_base_url = next.http_base_url.clone();
        let published = self.publish_status(next, true);
        self.spawn_drain_handoff_watcher(draining_pid, draining_base_url);
        Ok(published)
    }

    /// Explicitly stop the detached `keeld` daemon (used by tray "完全退出 Keel").
    pub async fn stop_daemon(&self, force: bool) -> Result<()> {
        if self.embedded_kernel.is_some() {
            return Ok(());
        }

        let _guard = self.op_lock.lock().await;
        // Automatically roll back `intentionally_stopped` on any error return path so a failed
        // stop attempt never silently wedges future DrainMode handoff watchers.
        struct StoppedFlagGuard<'a> {
            flag: &'a AtomicBool,
            committed: bool,
        }
        impl Drop for StoppedFlagGuard<'_> {
            fn drop(&mut self) {
                if !self.committed {
                    self.flag.store(false, Ordering::Release);
                }
            }
        }
        self.intentionally_stopped.store(true, Ordering::Release);
        let mut stop_guard = StoppedFlagGuard {
            flag: &self.intentionally_stopped,
            committed: false,
        };

        let Some(live) = self.probe_live_daemon().await else {
            stop_guard.committed = true;
            let _ = self.publish_status(
                HostDaemonStatus {
                    mode: "daemon".to_string(),
                    running: false,
                    pid: None,
                    version: self.expected_version.clone(),
                    protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
                    http_base_url: None,
                    ws_url: None,
                    auth_token: None,
                    draining: false,
                    pending_upgrade_version: None,
                    active_turns: 0,
                    active_ptys: 0,
                    latest_seq: 0,
                    socket_path: None,
                },
                false,
            );
            return Ok(());
        };

        let base_url = live
            .http_base_url
            .as_deref()
            .ok_or_else(|| anyhow!("keeld discovery missing http_base_url"))?;
        let token = live
            .auth_token
            .as_deref()
            .ok_or_else(|| anyhow!("keeld auth token missing"))?;

        let url = format!("{}/api/v1/daemon/shutdown", base_url.trim_end_matches('/'));
        let resp = self
            .client
            .post(&url)
            .bearer_auth(token)
            .json(&json!({ "force": force }))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .context("failed to call /api/v1/daemon/shutdown")?;

        if resp.status() == reqwest::StatusCode::CONFLICT {
            let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
            let msg = body
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("keeld has active tasks; confirm force stop");
            bail!("{msg}");
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            bail!("keeld shutdown failed ({status}): {text}");
        }

        self.wait_for_daemon_exit(live.pid, Some(base_url)).await;
        stop_guard.committed = true;
        let _ = self.publish_status(
            HostDaemonStatus {
                mode: "daemon".to_string(),
                running: false,
                pid: None,
                version: self.expected_version.clone(),
                protocol_version: CONTROL_PLANE_PROTOCOL_VERSION,
                http_base_url: None,
                ws_url: None,
                auth_token: None,
                draining: false,
                pending_upgrade_version: None,
                active_turns: 0,
                active_ptys: 0,
                latest_seq: 0,
                socket_path: None,
            },
            true,
        );
        Ok(())
    }

    /// Call a Control Plane RPC method on the supervised `keeld` over loopback HTTP.
    /// Used by the tiny subset of host-shell helpers (`updater_check`, `launch_self_debug_instance`)
    /// that read `AppSettings` or `list_repos` without holding an in-process `Store`.
    pub async fn call_rpc(&self, method: &str, params: Value) -> Result<Value> {
        let live = self
            .probe_live_daemon()
            .await
            .ok_or_else(|| anyhow!("keeld daemon is not currently reachable"))?;
        self.call_rpc_with_live(&live, method, params).await
    }

    /// Call a Control Plane RPC method reusing an already-probed live `HostDaemonStatus`
    /// (avoids double `/api/v1/healthz` round-trips in background tray sync).
    pub async fn call_rpc_with_live(
        &self,
        live: &HostDaemonStatus,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let base_url = live
            .http_base_url
            .as_deref()
            .ok_or_else(|| anyhow!("keeld http_base_url unavailable"))?;
        if !is_loopback_http_url(base_url) {
            bail!("refusing to dispatch keeld RPC to non-loopback URL");
        }
        let token = live
            .auth_token
            .as_deref()
            .ok_or_else(|| anyhow!("keeld auth_token unavailable"))?;
        let url = format!("{}/api/v1/rpc/{method}", base_url.trim_end_matches('/'));
        let resp = self
            .client
            .post(&url)
            .bearer_auth(token)
            .json(&params)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .with_context(|| format!("keeld RPC '{method}' transport error"))?;

        let status = resp.status();
        let envelope: Value = resp
            .json()
            .await
            .with_context(|| format!("keeld RPC '{method}' invalid JSON response"))?;
        if !status.is_success() || envelope.get("ok").and_then(Value::as_bool) != Some(true) {
            let err_msg = envelope
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown daemon RPC error");
            bail!("keeld RPC '{method}' failed ({status}): {err_msg}");
        }
        Ok(envelope.get("result").cloned().unwrap_or(Value::Null))
    }

    fn spawn_drain_handoff_watcher(
        self: &Arc<Self>,
        initial_draining_pid: Option<u32>,
        initial_draining_base_url: Option<String>,
    ) {
        if self.drain_watcher_active.swap(true, Ordering::AcqRel) {
            return;
        }
        let sup = self.clone();
        tokio::spawn(async move {
            struct WatcherReset(Arc<DaemonSupervisor>);
            impl Drop for WatcherReset {
                fn drop(&mut self) {
                    self.0.drain_watcher_active.store(false, Ordering::Release);
                }
            }
            let _reset = WatcherReset(sup.clone());
            let mut last_draining_pid = initial_draining_pid;
            let mut last_draining_base_url = initial_draining_base_url;

            loop {
                tokio::time::sleep(DRAIN_POLL_INTERVAL).await;
                if sup.intentionally_stopped.load(Ordering::Acquire) {
                    break;
                }
                match sup.probe_live_daemon().await {
                    Some(live) => {
                        if live.version == sup.expected_version && !live.draining {
                            sup.publish_status(live, false);
                            break;
                        }
                        if live.pid.is_some() {
                            last_draining_pid = live.pid;
                        }
                        if live.http_base_url.is_some() {
                            last_draining_base_url = live.http_base_url.clone();
                        }
                        sup.publish_status(live, false);
                    }
                    None => {
                        // Old draining `keeld` is exiting: wait for lock release before spawning
                        // replacement so transient flock contention never aborts the hot switch.
                        let _guard = sup.op_lock.lock().await;
                        if sup.intentionally_stopped.load(Ordering::Acquire) {
                            break;
                        }
                        sup.wait_for_daemon_exit(
                            last_draining_pid,
                            last_draining_base_url.as_deref(),
                        )
                        .await;
                        if let Some(already_up) = sup.probe_live_daemon().await {
                            if last_draining_pid.is_none_or(|old| already_up.pid != Some(old)) {
                                sup.publish_status(already_up, true);
                                break;
                            }
                        }
                        let retry_deadline = Instant::now() + Duration::from_secs(3);
                        let mut spawned_ok = false;
                        while Instant::now() < retry_deadline {
                            if sup.intentionally_stopped.load(Ordering::Acquire) {
                                break;
                            }
                            match sup.spawn_detached_and_wait_ready(last_draining_pid).await {
                                Ok(fresh) => {
                                    tracing::info!(
                                        pid = fresh.pid,
                                        version = %fresh.version,
                                        "keeld DrainMode handoff complete; new daemon live"
                                    );
                                    sup.publish_status(fresh, true);
                                    spawned_ok = true;
                                    break;
                                }
                                Err(err) => {
                                    tracing::warn!(
                                        "keeld DrainMode handoff spawn attempt failed (retrying): {err:#}"
                                    );
                                    tokio::time::sleep(Duration::from_millis(50)).await;
                                }
                            }
                        }
                        if !spawned_ok && !sup.intentionally_stopped.load(Ordering::Acquire) {
                            tracing::error!(
                                "keeld DrainMode handoff exhausted retries spawning replacement daemon"
                            );
                        }
                        break;
                    }
                }
            }
        });
    }

    async fn probe_live_daemon(&self) -> Option<HostDaemonStatus> {
        let dir = self.data_dir.clone();
        let (discovery_opt, token) = tokio::task::spawn_blocking(move || {
            let disc = read_discovery(&dir).ok().flatten();
            let tok = read_auth_token(&dir).ok().flatten();
            (disc, tok)
        })
        .await
        .ok()?;
        let discovery = discovery_opt?;
        if !is_loopback_http_url(&discovery.http_base_url) {
            tracing::warn!(
                url = %discovery.http_base_url,
                "Refusing non-loopback httpBaseUrl in keeld.json discovery"
            );
            return None;
        }
        let url = format!(
            "{}/api/v1/healthz",
            discovery.http_base_url.trim_end_matches('/')
        );

        let resp = self
            .client
            .get(&url)
            .timeout(HEALTHZ_PROBE_TIMEOUT)
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let health: DaemonHealthz = resp.json().await.ok()?;
        if !health.ok || health.pid != discovery.pid {
            return None;
        }

        let pending_upgrade_version = if health.version != self.expected_version {
            Some(self.expected_version.clone())
        } else {
            None
        };

        Some(HostDaemonStatus {
            mode: "daemon".to_string(),
            running: true,
            pid: Some(health.pid),
            version: health.version,
            protocol_version: health.protocol_version,
            http_base_url: Some(discovery.http_base_url),
            ws_url: Some(discovery.ws_url),
            auth_token: token,
            draining: health.draining,
            pending_upgrade_version,
            active_turns: health.active_turns,
            active_ptys: health.active_ptys,
            latest_seq: health.latest_seq,
            socket_path: Some(discovery.socket_path),
        })
    }

    async fn send_drain_or_shutdown(
        &self,
        live: &HostDaemonStatus,
        is_shutdown: bool,
        force: bool,
    ) -> Result<Value> {
        let base_url = live
            .http_base_url
            .as_deref()
            .ok_or_else(|| anyhow!("keeld http_base_url missing"))?;
        if !is_loopback_http_url(base_url) {
            bail!("refusing to send lifecycle request to non-loopback URL");
        }
        let token = live
            .auth_token
            .as_deref()
            .ok_or_else(|| anyhow!("keeld auth_token missing"))?;
        let endpoint = if is_shutdown {
            "/api/v1/daemon/shutdown"
        } else {
            "/api/v1/daemon/drain"
        };
        let url = format!("{}{endpoint}", base_url.trim_end_matches('/'));
        let resp = self
            .client
            .post(&url)
            .bearer_auth(token)
            .json(&json!({ "force": force }))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .with_context(|| format!("failed to POST {endpoint}"))?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
        if !status.is_success() {
            bail!("POST {endpoint} returned {status}: {body}");
        }
        Ok(body)
    }

    async fn wait_for_daemon_exit(&self, _old_pid: Option<u32>, old_base_url: Option<&str>) {
        let deadline = Instant::now() + DAEMON_EXIT_WAIT_TIMEOUT;
        while Instant::now() < deadline {
            let dir = self.data_dir.clone();
            let lock_free = tokio::task::spawn_blocking(move || is_daemon_lock_free(&dir))
                .await
                .unwrap_or(false);
            let http_gone = match old_base_url {
                Some(base) if is_loopback_http_url(base) => self
                    .client
                    .get(format!("{}/api/v1/healthz", base.trim_end_matches('/')))
                    .timeout(Duration::from_millis(250))
                    .send()
                    .await
                    .is_err(),
                _ => true,
            };
            // `DaemonLockGuard` is dropped as the very last resource in `keeld` after listener
            // shutdown, session/PTY teardown, and `keeld.{json,sock}` cleanup. Once BOTH
            // `http_gone` and `lock_free` hold, the new `keeld` can bind and acquire `keeld.lock`
            // immediately across Unix (`flock` per-OFD) and Windows (exclusive handle).
            if http_gone && lock_free {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn resolve_keeld_binary(&self) -> Result<PathBuf> {
        if let Ok(guard) = self.keeld_binary_override.read() {
            if let Some(ref p) = *guard {
                if p.is_file() {
                    return Ok(p.clone());
                }
            }
        }
        find_keeld_binary().ok_or_else(|| {
            anyhow!(
                "could not locate 'keeld' binary next to keel executable or in target/PATH"
            )
        })
    }

    async fn spawn_detached_and_wait_ready(
        &self,
        exclude_pid: Option<u32>,
    ) -> Result<HostDaemonStatus> {
        let bin = self.resolve_keeld_binary()?;
        let data_dir = self.data_dir.clone();
        let bin_for_spawn = bin.clone();
        let child = tokio::task::spawn_blocking(move || -> Result<std::process::Child> {
            fs::create_dir_all(&data_dir)
                .with_context(|| format!("create data dir {}", data_dir.display()))?;

            let log_file = open_daemon_log_file(&data_dir);
            let mut cmd = Command::new(&bin_for_spawn);
            cmd.arg("--data-dir")
                .arg(&data_dir)
                .env("KEEL_DATA_DIR", &data_dir)
                .stdin(Stdio::null());

            match log_file {
                Some(file) => {
                    let err_file = file.try_clone().ok();
                    cmd.stdout(Stdio::from(file));
                    if let Some(ef) = err_file {
                        cmd.stderr(Stdio::from(ef));
                    } else {
                        cmd.stderr(Stdio::null());
                    }
                }
                None => {
                    cmd.stdout(Stdio::null()).stderr(Stdio::null());
                }
            }

            // Completely detach `keeld` into its own OS session/process group so GUI crashes,
            // WebView destruction, or `updater_relaunch` NEVER terminate `keeld` or its child engines.
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                unsafe {
                    cmd.pre_exec(|| {
                        if libc::setsid() == -1 {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const DETACHED_PROCESS: u32 = 0x0000_0008;
                const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
            }

            cmd.spawn().with_context(|| {
                format!("failed to spawn detached keeld ({})", bin_for_spawn.display())
            })
        })
        .await
        .context("join keeld spawn worker")??;

        let spawned_pid = child.id();
        tracing::info!(
            pid = spawned_pid,
            bin = %bin.display(),
            data_dir = %self.data_dir.display(),
            "Spawned detached keeld microkernel daemon"
        );

        let deadline = Instant::now() + DAEMON_START_TIMEOUT;
        let mut child_opt = Some(child);
        while Instant::now() < deadline {
            if let Some(live) = self.probe_live_daemon().await {
                if exclude_pid.is_none_or(|old| live.pid != Some(old)) {
                    // Reap the detached child handle in a tiny background thread so if `keeld`
                    // exits while this desktop host is still running it never becomes a zombie.
                    if let Some(c) = child_opt.take() {
                        spawn_child_reaper_thread(c);
                    }
                    return Ok(live);
                }
            }
            if let Some(ref mut c) = child_opt {
                if let Ok(Some(exit_status)) = c.try_wait() {
                    // If another `keeld` beat us to the flock, accept it only if it is NOT `exclude_pid`.
                    if let Some(live) = self.probe_live_daemon().await {
                        if exclude_pid.is_none_or(|old| live.pid != Some(old)) {
                            return Ok(live);
                        }
                    }
                    bail!(
                        "keeld exited prematurely with status {exit_status} (see {}/logs/keeld.log)",
                        self.data_dir.display()
                    );
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        if let Some(c) = child_opt.take() {
            spawn_child_reaper_thread(c);
        }
        bail!(
            "timed out waiting for keeld (pid={spawned_pid}) to become healthy at {}",
            self.data_dir.display()
        )
    }
}

/// Start a lightweight background loop in the Tauri thin host that keeps the system tray
/// summary (`运行中 N · 待审批 M`) accurate and fires OS notifications for newly arriving
/// pending approvals even while `"main"` `WebviewWindow` is destroyed to save ~800MB RAM.
pub fn spawn_background_tray_daemon_sync(
    app: tauri::AppHandle,
    supervisor: Arc<DaemonSupervisor>,
) {
    if supervisor.is_embedded() {
        return;
    }

    tauri::async_runtime::spawn(async move {
        let mut last_summary: Option<(u32, u32)> = None;
        let mut notified_approval_ids: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut ticker = tokio::time::interval(TRAY_BG_SYNC_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            ticker.tick().await;

            // Check window presence FIRST: when `"main"` WebView is open, the frontend owns
            // live tray updates over its active WS connection so avoid idle HTTP polling.
            use tauri::Manager;
            if app.get_webview_window("main").is_some() {
                continue;
            }

            let live = supervisor.status().await;
            if !live.running {
                continue;
            }

            let pending_approvals: Vec<crate::types::AcpPermissionRequestEvent> = supervisor
                .call_rpc_with_live(&live, "get_pending_approvals", json!({}))
                .await
                .ok()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();

            let running = live.active_turns.min(u32::MAX as usize) as u32;
            let pending = pending_approvals.len().min(u32::MAX as usize) as u32;

            if last_summary != Some((running, pending)) {
                let items: Vec<crate::tray_menu::TrayThreadSummary> = pending_approvals
                    .iter()
                    .take(8)
                    .map(|p| crate::tray_menu::TrayThreadSummary {
                        thread_id: p.thread_id.clone(),
                        title: p.title.clone(),
                        repo: String::new(),
                        status: "approval".to_string(),
                    })
                    .collect();
                let _ = crate::tray_menu::apply_tray_summary(&app, running, pending, &items);
                last_summary = Some((running, pending));
            }

            // Fire a clickable native OS notification once per unseen pending approval while closed.
            let active_ids: std::collections::HashSet<String> = pending_approvals
                .iter()
                .map(|p| p.request_id.clone())
                .collect();
            notified_approval_ids.retain(|id| active_ids.contains(id));

            for req in pending_approvals {
                if notified_approval_ids.insert(req.request_id.clone()) {
                    let tid = req.thread_id.clone();
                    let title = "Keel 等待权限审批".to_string();
                    let body = if req.title.trim().is_empty() {
                        "后台任务需要你确认权限后继续执行".to_string()
                    } else {
                        req.title.clone()
                    };
                    crate::tray_menu::notify_thread_background(&tid, &title, &body, None).await;
                }
            }
        }
    });
}

fn spawn_child_reaper_thread(mut child: std::process::Child) {
    let _ = std::thread::Builder::new()
        .name("keeld-child-reap".to_string())
        .spawn(move || {
            let _ = child.wait();
        });
}

fn status_structurally_changed(a: &HostDaemonStatus, b: &HostDaemonStatus) -> bool {
    a.mode != b.mode
        || a.running != b.running
        || a.pid != b.pid
        || a.version != b.version
        || a.protocol_version != b.protocol_version
        || a.http_base_url != b.http_base_url
        || a.ws_url != b.ws_url
        || a.auth_token != b.auth_token
        || a.draining != b.draining
        || a.pending_upgrade_version != b.pending_upgrade_version
        || a.active_turns != b.active_turns
        || a.active_ptys != b.active_ptys
        || a.socket_path != b.socket_path
}

fn is_loopback_http_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "http" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    matches!(
        parsed.host_str(),
        Some("127.0.0.1") | Some("::1") | Some("[::1]")
    ) || parsed
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("localhost"))
}

fn build_loopback_http_client() -> reqwest::Client {
    crate::daemon::ensure_rustls_provider();
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(1200))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn open_daemon_log_file(data_dir: &Path) -> Option<fs::File> {
    let log_dir = data_dir.join("logs");
    fs::create_dir_all(&log_dir).ok()?;
    let log_path = log_dir.join("keeld.log");
    if let Ok(meta) = fs::metadata(&log_path) {
        if meta.len() > MAX_DAEMON_LOG_BYTES {
            let rotated = log_dir.join("keeld.log.prev");
            let _ = fs::rename(&log_path, &rotated);
        }
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok()
}

pub fn find_keeld_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "keeld.exe" } else { "keeld" };

    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return Some(sibling);
            }
            if let Some(parent_dir) = dir.parent() {
                let parent_cand = parent_dir.join(exe_name);
                if parent_cand.is_file() {
                    return Some(parent_cand);
                }
            }
        }
    }

    if let Ok(target_dir) = std::env::var("CARGO_TARGET_DIR") {
        let base = PathBuf::from(target_dir);
        for rel in [format!("debug/{exe_name}"), format!("release/{exe_name}")] {
            let cand = base.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
        let base = PathBuf::from(manifest);
        for rel in [
            format!("target/debug/{exe_name}"),
            format!("target/release/{exe_name}"),
        ] {
            let cand = base.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    which::which(exe_name).ok()
}

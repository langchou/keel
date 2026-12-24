//! Background daemon maintenance:
//! 1. Non-`agy` ACP session idle TTL reaper (default 600s; active turns and pending approvals exempt).
//! 2. Autonomous macOS `caffeinate -i` keep-awake power assertion whenever `active_turns > 0`,
//!    completely decoupled from Tauri GUI lifetime.

use crate::remote::rpc::KernelServices;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Default idle TTL for non-`agy` ACP sessions (`600s`, Spec Section 5 Phase 2).
pub const DEFAULT_NON_AGY_IDLE_TTL: Duration = Duration::from_secs(600);
/// Default sweep cadence for idle session reaping.
pub const DEFAULT_REAPER_SWEEP_INTERVAL: Duration = Duration::from_secs(30);
/// Default poll cadence for daemon power assertion evaluation.
pub const DEFAULT_POWER_CHECK_INTERVAL: Duration = Duration::from_secs(2);
/// Brief grace window before releasing `caffeinate -i` after turns drop to 0 (avoids process thrash).
pub const DEFAULT_POWER_RELEASE_GRACE: Duration = Duration::from_secs(5);

#[cfg(target_os = "macos")]
struct CaffeinateChild {
    child: std::process::Child,
}

#[cfg(target_os = "macos")]
impl CaffeinateChild {
    fn spawn() -> std::io::Result<Self> {
        use std::process::{Command, Stdio};
        let pid_str = std::process::id().to_string();
        // `-w <pid>` binds the power assertion lifetime to `keeld`'s PID so even `SIGKILL`
        // releases keep-awake immediately with zero orphan `caffeinate` processes.
        let child = Command::new("caffeinate")
            .args(["-i", "-w", &pid_str])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self { child })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Daemon-local macOS `caffeinate -i` power assertion guard.
/// Releases the assertion unconditionally on `Drop` so no orphan `caffeinate` ever survives.
pub struct DaemonPowerGuard {
    active: bool,
    idle_since: Option<Instant>,
    release_grace: Duration,
    #[cfg(target_os = "macos")]
    child: Option<CaffeinateChild>,
}

impl Default for DaemonPowerGuard {
    fn default() -> Self {
        Self::new(DEFAULT_POWER_RELEASE_GRACE)
    }
}

impl DaemonPowerGuard {
    pub fn new(release_grace: Duration) -> Self {
        Self {
            active: false,
            idle_since: None,
            release_grace,
            #[cfg(target_os = "macos")]
            child: None,
        }
    }

    pub fn is_assertion_active(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        {
            if let Some(ref mut proc_guard) = self.child {
                if proc_guard.is_alive() {
                    return true;
                }
                self.child = None;
                self.active = false;
            }
            false
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.active
        }
    }

    pub fn assertion_pid(&mut self) -> Option<u32> {
        if !self.is_assertion_active() {
            return None;
        }
        #[cfg(target_os = "macos")]
        {
            self.child.as_ref().map(CaffeinateChild::pid)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    /// Reconcile desired keep-awake state against the current number of active ACP turns.
    /// Returns `true` when the power assertion is active after reconciliation.
    pub fn reconcile(&mut self, active_turns: usize) -> bool {
        if active_turns > 0 {
            self.idle_since = None;
            if !self.is_assertion_active() {
                #[cfg(target_os = "macos")]
                {
                    match CaffeinateChild::spawn() {
                        Ok(c) => {
                            tracing::debug!(pid = c.pid(), active_turns, "keeld enabled caffeinate -i keep-awake");
                            self.child = Some(c);
                            self.active = true;
                        }
                        Err(err) => {
                            tracing::debug!("keeld failed to spawn caffeinate -i (non-fatal): {err}");
                            self.active = false;
                        }
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    self.active = true;
                }
            }
            return self.active;
        }

        if !self.is_assertion_active() {
            self.idle_since = None;
            return false;
        }

        let now = Instant::now();
        match self.idle_since {
            None => {
                if self.release_grace.is_zero() {
                    self.release_immediately();
                } else {
                    self.idle_since = Some(now);
                }
            }
            Some(since) if now.saturating_duration_since(since) >= self.release_grace => {
                self.release_immediately();
            }
            Some(_) => {}
        }
        self.active
    }

    pub fn release_immediately(&mut self) {
        self.active = false;
        self.idle_since = None;
        #[cfg(target_os = "macos")]
        {
            if let Some(mut c) = self.child.take() {
                let pid = c.pid();
                c.terminate();
                tracing::debug!(pid, "keeld released caffeinate -i keep-awake");
            }
        }
    }

    /// Async-safe release that offloads `kill` + `wait` to `spawn_blocking` so Tokio workers
    /// never block on child process reaping.
    pub async fn release_async(&mut self) {
        self.active = false;
        self.idle_since = None;
        #[cfg(target_os = "macos")]
        {
            if let Some(mut c) = self.child.take() {
                let pid = c.pid();
                let _ = tokio::task::spawn_blocking(move || {
                    c.terminate();
                })
                .await;
                tracing::debug!(pid, "keeld released caffeinate -i keep-awake");
            }
        }
    }

    /// Async-safe reconciliation that offloads macOS `caffeinate` spawn/reap to `spawn_blocking`.
    pub async fn reconcile_async(&mut self, active_turns: usize) -> bool {
        if active_turns > 0 {
            self.idle_since = None;
            if !self.is_assertion_active() {
                #[cfg(target_os = "macos")]
                {
                    match tokio::task::spawn_blocking(CaffeinateChild::spawn).await {
                        Ok(Ok(c)) => {
                            tracing::debug!(
                                pid = c.pid(),
                                active_turns,
                                "keeld enabled caffeinate -i keep-awake"
                            );
                            self.child = Some(c);
                            self.active = true;
                        }
                        Ok(Err(err)) => {
                            tracing::debug!(
                                "keeld failed to spawn caffeinate -i (non-fatal): {err}"
                            );
                            self.active = false;
                        }
                        Err(_) => {
                            self.active = false;
                        }
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    self.active = true;
                }
            }
            return self.active;
        }

        if !self.is_assertion_active() {
            self.idle_since = None;
            return false;
        }

        let now = Instant::now();
        match self.idle_since {
            None => {
                if self.release_grace.is_zero() {
                    self.release_async().await;
                } else {
                    self.idle_since = Some(now);
                }
            }
            Some(since) if now.saturating_duration_since(since) >= self.release_grace => {
                self.release_async().await;
            }
            Some(_) => {}
        }
        self.active
    }
}

impl Drop for DaemonPowerGuard {
    fn drop(&mut self) {
        self.release_immediately();
    }
}

#[derive(Debug, Clone)]
pub struct ReaperAndPowerConfig {
    pub non_agy_idle_ttl: Duration,
    pub reaper_sweep_interval: Duration,
    pub power_check_interval: Duration,
    pub power_release_grace: Duration,
    pub enable_power_assertion: bool,
}

impl Default for ReaperAndPowerConfig {
    fn default() -> Self {
        Self {
            non_agy_idle_ttl: DEFAULT_NON_AGY_IDLE_TTL,
            reaper_sweep_interval: DEFAULT_REAPER_SWEEP_INTERVAL,
            power_check_interval: DEFAULT_POWER_CHECK_INTERVAL,
            power_release_grace: DEFAULT_POWER_RELEASE_GRACE,
            enable_power_assertion: true,
        }
    }
}

/// Spawn the daemon background maintenance task covering both non-`agy` idle TTL reaping
/// and autonomous macOS `caffeinate -i` power assertions until `shutdown_rx` signals `true`.
pub fn spawn_reaper_and_power_task(
    kernel: Arc<KernelServices>,
    extra_active_turns: Arc<AtomicUsize>,
    config: ReaperAndPowerConfig,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut reaper_tick = tokio::time::interval(config.reaper_sweep_interval.max(Duration::from_millis(50)));
        reaper_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut power_tick = tokio::time::interval(config.power_check_interval.max(Duration::from_millis(50)));
        power_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut power_guard = DaemonPowerGuard::new(config.power_release_grace);
        let stopped = AtomicBool::new(false);

        loop {
            tokio::select! {
                _ = reaper_tick.tick() => {
                    let _ = kernel
                        .acp
                        .reap_idle_non_agy_sessions(
                            config.non_agy_idle_ttl,
                            Some(kernel.pending_approvals.as_ref()),
                        )
                        .await;
                }
                _ = power_tick.tick(), if config.enable_power_assertion => {
                    let turns = kernel
                        .active_turn_count()
                        .await
                        .saturating_add(extra_active_turns.load(Ordering::Acquire));
                    power_guard.reconcile_async(turns).await;
                }
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        stopped.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
        }

        if stopped.load(Ordering::SeqCst) {
            power_guard.release_async().await;
        }
    })
}

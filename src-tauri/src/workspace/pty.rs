use crate::acp::registry;
use crate::security::{
    self, RecordToolAuditInput, SandboxPolicy, SandboxedCommandGuard,
};
use crate::traits::{EventSink, StoreApi};
use crate::types::{PtyExitEvent, PtyInfo, PtyOutputEvent, PtySpawnRequest};
use crate::workspace::git::expand_tilde;
use crate::workspace::ipc_batcher::{ChunkBatcher, ChunkBatcherConfig};
use anyhow::{anyhow, bail, Context, Result};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

const MAX_SCROLLBACK_BYTES: usize = 128 * 1024;

#[derive(Default)]
struct ScrollbackBuffer {
    chunks: VecDeque<String>,
    total_bytes: usize,
}

impl ScrollbackBuffer {
    fn push(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.total_bytes += text.len();
        self.chunks.push_back(text.to_string());
        while self.total_bytes > MAX_SCROLLBACK_BYTES && self.chunks.len() > 1 {
            if let Some(dropped) = self.chunks.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(dropped.len());
            }
        }
    }

    fn snapshot(&self) -> String {
        let mut out = String::with_capacity(self.total_bytes);
        for chunk in &self.chunks {
            out.push_str(chunk);
        }
        out
    }
}

struct PtySession {
    session_key: String,
    cwd: String,
    shell: String,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    alive: Arc<AtomicBool>,
    scrollback: Arc<Mutex<ScrollbackBuffer>>,
}

fn emit_pty_output(events: &Arc<dyn EventSink>, session_key: String, data: String) {
    if data.is_empty() {
        return;
    }
    if let Ok(payload) = serde_json::to_value(PtyOutputEvent { session_key, data }) {
        events.emit_json("pty:output", payload);
    }
}

/// Lazy-mounted `portable-pty` session manager with 16ms IPC chunk coalescing and optional Track N
/// OS-level sandbox wrapping.
/// Idle footprint is strictly 0 child processes / 0MB PTY overhead until `spawn` is invoked.
pub struct PtyManager {
    events: Arc<dyn EventSink>,
    sessions: Arc<Mutex<HashMap<String, PtySession>>>,
    batcher: Arc<ChunkBatcher>,
    emit_lock: Arc<Mutex<()>>,
    flush_signal: Arc<(Mutex<u64>, Condvar)>,
    flusher_stop: Arc<AtomicBool>,
    flusher_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    sandbox_data_dir: Option<PathBuf>,
    sandbox_store: Option<Arc<dyn StoreApi>>,
}

impl PtyManager {
    pub fn new(events: Arc<dyn EventSink>) -> Self {
        Self {
            events,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            batcher: Arc::new(ChunkBatcher::new(ChunkBatcherConfig::for_pty())),
            emit_lock: Arc::new(Mutex::new(())),
            flush_signal: Arc::new((Mutex::new(0), Condvar::new())),
            flusher_stop: Arc::new(AtomicBool::new(false)),
            flusher_thread: Mutex::new(None),
            sandbox_data_dir: None,
            sandbox_store: None,
        }
    }

    pub fn with_sandbox_context(
        mut self,
        data_dir: PathBuf,
        store: Arc<dyn StoreApi>,
    ) -> Self {
        self.sandbox_data_dir = Some(data_dir);
        self.sandbox_store = Some(store);
        self
    }

    fn ensure_flusher_started(&self) {
        let mut handle_slot = self
            .flusher_thread
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if handle_slot.is_some() {
            return;
        }
        let batcher = self.batcher.clone();
        let emit_lock = self.emit_lock.clone();
        let signal_pair = self.flush_signal.clone();
        let stop = self.flusher_stop.clone();
        let events = self.events.clone();

        if let Ok(handle) = std::thread::Builder::new()
            .name("keel-pty-flush".to_string())
            .spawn(move || {
                loop {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let seen_gen = *signal_pair.0.lock().unwrap_or_else(|p| p.into_inner());
                    match batcher.next_flush_delay() {
                        None => {
                            let mut guard = signal_pair.0.lock().unwrap_or_else(|p| p.into_inner());
                            while *guard == seen_gen && !stop.load(Ordering::Acquire) {
                                guard = signal_pair
                                    .1
                                    .wait(guard)
                                    .unwrap_or_else(|p| p.into_inner());
                            }
                        }
                        Some(delay) if !delay.is_zero() => {
                            let guard = signal_pair.0.lock().unwrap_or_else(|p| p.into_inner());
                            if *guard == seen_gen && !stop.load(Ordering::Acquire) {
                                let _ = signal_pair
                                    .1
                                    .wait_timeout(guard, delay)
                                    .unwrap_or_else(|p| p.into_inner());
                            }
                        }
                        Some(_) => {}
                    }
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let _emit_guard = emit_lock.lock().unwrap_or_else(|p| p.into_inner());
                    for (session_key, data) in batcher.flush_due() {
                        emit_pty_output(&events, session_key, data);
                    }
                }
            })
        {
            *handle_slot = Some(handle);
        }
    }

    fn resolve_configured_terminal_shell(&self) -> Option<String> {
        let data_dir = self.sandbox_data_dir.as_ref()?;
        if !data_dir.join("keel.db").is_file() {
            return None;
        }
        let ext = crate::commands::permissions_mcp::load_extended_settings(data_dir).ok()?;
        let pref = ext.terminal_shell.trim();
        if pref.is_empty()
            || pref.eq_ignore_ascii_case("auto")
            || pref.eq_ignore_ascii_case("system")
        {
            return None;
        }
        Some(pref.to_string())
    }

    fn resolve_active_sandbox_policy(
        &self,
        cwd: &Path,
        explicit_repo_id: Option<&str>,
    ) -> Option<(PathBuf, String, SandboxPolicy)> {
        let data_dir = self.sandbox_data_dir.as_ref()?;
        let mut candidates: Vec<String> = Vec::new();
        let mut push_unique = |val: &str| {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !candidates.iter().any(|c| c == trimmed) {
                candidates.push(trimmed.to_string());
            }
        };

        if let Some(rid) = explicit_repo_id {
            push_unique(rid);
        }

        if let Some(ref store) = self.sandbox_store {
            if let Ok(repos) = store.list_repos() {
                let canon_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
                for repo in repos {
                    let repo_path = expand_tilde(&repo.path);
                    let canon_repo = std::fs::canonicalize(&repo_path).unwrap_or(repo_path);
                    if canon_cwd.starts_with(&canon_repo) {
                        push_unique(&repo.id);
                        push_unique(&repo.name);
                    }
                }
            }
        }

        if candidates.is_empty() {
            return None;
        }

        // Check stored policies across candidate repo IDs/names in priority order.
        if let Ok(all_policies) = security::list_sandbox_policies(data_dir) {
            for cand in &candidates {
                if let Some(found) = all_policies.iter().find(|p| p.repo_id == *cand) {
                    return if found.enabled {
                        Some((data_dir.clone(), found.repo_id.clone(), found.clone()))
                    } else {
                        None
                    };
                }
            }
        }

        let primary = &candidates[0];
        match security::get_sandbox_policy(data_dir, primary) {
            Ok(policy) if policy.enabled => Some((data_dir.clone(), policy.repo_id.clone(), policy)),
            _ => None,
        }
    }

    pub fn spawn(&self, req: PtySpawnRequest) -> Result<PtyInfo> {
        let key = req.session_key.trim().to_string();
        if key.is_empty() {
            bail!("pty session_key cannot be empty");
        }

        // Return existing live session idempotently; prune dead slot if present.
        {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("pty sessions mutex poisoned"))?;
            if let Some(existing) = guard.get(&key) {
                if existing.alive.load(Ordering::SeqCst) {
                    return Ok(PtyInfo {
                        session_key: existing.session_key.clone(),
                        cwd: existing.cwd.clone(),
                        shell: existing.shell.clone(),
                        alive: true,
                    });
                }
            }
            guard.remove(&key);
        }

        let program = req
            .program
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let configured_shell = if program.is_none()
            && req
                .shell
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
        {
            self.resolve_configured_terminal_shell()
        } else {
            None
        };
        let launch_bin = program.clone().unwrap_or_else(|| {
            resolve_shell(req.shell.as_deref().or(configured_shell.as_deref()))
        });
        let launch_args = req.args.unwrap_or_default();
        let cwd = resolve_cwd(&req.cwd);
        let cols = req.cols.unwrap_or(100).max(20);
        let rows = req.rows.unwrap_or(28).max(6);

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("open native portable-pty")?;

        let mut sandbox_guard: Option<SandboxedCommandGuard> = None;
        let mut cmd = if let Some((data_dir, repo_id, policy)) =
            self.resolve_active_sandbox_policy(&cwd, req.repo_id.as_deref())
        {
            match security::prepare_sandboxed_command_guarded(
                &cwd,
                &policy,
                &launch_bin,
                &launch_args,
            ) {
                Ok(guard) if guard.sandboxed => {
                    let built = guard.to_pty_command();
                    let _ = security::record_tool_audit_event(
                        &data_dir,
                        RecordToolAuditInput {
                            id: None,
                            thread_id: key.clone(),
                            repo_id,
                            engine: "PTY".to_string(),
                            tool_name: "pty_spawn".to_string(),
                            risk_level: "workspace_write".to_string(),
                            decision: "allowed".to_string(),
                            decision_source: "sandbox".to_string(),
                            summary: format!(
                                "sandbox({}) {} {}",
                                guard.backend,
                                launch_bin,
                                launch_args.join(" ")
                            )
                            .trim()
                            .to_string(),
                            sandboxed: true,
                            created_at: None,
                        },
                    );
                    sandbox_guard = Some(guard);
                    built
                }
                Ok(guard) => {
                    if let Some(ref warn) = guard.warning {
                        tracing::warn!(
                            session_key = %key,
                            repo_id = %repo_id,
                            "OS sandbox unavailable for PTY spawn (degrading gracefully): {warn}"
                        );
                    }
                    let mut direct = CommandBuilder::new(&launch_bin);
                    if !launch_args.is_empty() {
                        direct.args(&launch_args);
                    }
                    direct
                }
                Err(err) => {
                    bail!("failed to prepare OS sandbox for PTY spawn: {err}");
                }
            }
        } else {
            let mut direct = CommandBuilder::new(&launch_bin);
            if !launch_args.is_empty() {
                direct.args(&launch_args);
            }
            direct
        };
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("PATH", registry::augmented_path_env());
        if std::env::var("LANG").is_err() {
            cmd.env("LANG", "en_US.UTF-8");
        }
        if program.is_none() {
            cmd.env("PROMPT_EOL_MARK", "");
        }
        if let Some(extra_env) = req.env {
            for (k, v) in extra_env {
                let key = k.trim();
                if !key.is_empty() {
                    cmd.env(key, v);
                }
            }
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("spawn {launch_bin} in {}", cwd.display()))?;

        // Drop slave side in parent so master reader gets clean EOF when child exits.
        drop(pair.slave);

        let killer = child.clone_killer();
        let mut reader = pair
            .master
            .try_clone_reader()
            .context("clone pty master reader")?;
        let writer = pair
            .master
            .take_writer()
            .context("take pty master writer")?;

        let alive = Arc::new(AtomicBool::new(true));
        let scrollback = Arc::new(Mutex::new(ScrollbackBuffer::default()));
        let cwd_str = cwd.display().to_string();

        let info = PtyInfo {
            session_key: key.clone(),
            cwd: cwd_str.clone(),
            shell: launch_bin.clone(),
            alive: true,
        };

        {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("pty sessions mutex poisoned"))?;
            guard.insert(
                key.clone(),
                PtySession {
                    session_key: key.clone(),
                    cwd: cwd_str,
                    shell: launch_bin,
                    master: pair.master,
                    writer,
                    killer,
                    alive: alive.clone(),
                    scrollback: scrollback.clone(),
                },
            );
        }

        self.ensure_flusher_started();

        // Background blocking reader thread streams coalesced `pty:output` and reaps child -> `pty:exit`.
        let events = self.events.clone();
        let sessions = self.sessions.clone();
        let batcher_bg = self.batcher.clone();
        let emit_lock_bg = self.emit_lock.clone();
        let flush_signal_bg = self.flush_signal.clone();
        let alive_bg = alive;
        let scrollback_bg = scrollback;
        let key_bg = key;

        std::thread::Builder::new()
            .name(format!("keel-pty-{key_bg}"))
            .spawn(move || {
                // Retain any temporary OS sandbox profile until the child process exits.
                let _sandbox_guard = sandbox_guard;
                let mut buf = [0u8; 4096];
                let mut utf8_carry: Vec<u8> = Vec::new();

                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let text = decode_utf8_stream(&mut utf8_carry, &buf[..n]);
                            if !text.is_empty() {
                                if let Ok(mut sb) = scrollback_bg.lock() {
                                    sb.push(&text);
                                }
                                let flushed_immediately = {
                                    let _emit_guard =
                                        emit_lock_bg.lock().unwrap_or_else(|p| p.into_inner());
                                    if let Some(coalesced) = batcher_bg.push(key_bg.clone(), &text)
                                    {
                                        emit_pty_output(&events, key_bg.clone(), coalesced);
                                        true
                                    } else {
                                        false
                                    }
                                };
                                if !flushed_immediately {
                                    let mut gen_guard =
                                        flush_signal_bg.0.lock().unwrap_or_else(|p| p.into_inner());
                                    *gen_guard = gen_guard.wrapping_add(1);
                                    flush_signal_bg.1.notify_one();
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }

                if !utf8_carry.is_empty() {
                    let tail = String::from_utf8_lossy(&utf8_carry).into_owned();
                    if let Ok(mut sb) = scrollback_bg.lock() {
                        sb.push(&tail);
                    }
                    let _emit_guard = emit_lock_bg.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(coalesced) = batcher_bg.push(key_bg.clone(), &tail) {
                        emit_pty_output(&events, key_bg.clone(), coalesced);
                    }
                }

                // Always flush any remaining buffered terminal output BEFORE emitting `pty:exit`.
                {
                    let _emit_guard = emit_lock_bg.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(remaining) = batcher_bg.flush_key(&key_bg) {
                        emit_pty_output(&events, key_bg.clone(), remaining);
                    }
                }

                let exit_code = child.wait().ok().map(|s| s.exit_code() as i32);
                alive_bg.store(false, Ordering::SeqCst);

                if let Ok(mut guard) = sessions.lock() {
                    let same_session = guard
                        .get(&key_bg)
                        .map(|s| Arc::ptr_eq(&s.alive, &alive_bg))
                        .unwrap_or(false);
                    if same_session {
                        guard.remove(&key_bg);
                    }
                }

                if let Ok(payload) = serde_json::to_value(PtyExitEvent {
                    session_key: key_bg,
                    exit_code,
                }) {
                    events.emit_json("pty:exit", payload);
                }
            })
            .context("spawn pty reader thread")?;

        Ok(info)
    }

    pub fn write(&self, session_key: &str, data: &str) -> Result<()> {
        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("pty sessions mutex poisoned"))?;
        let session = guard
            .get_mut(session_key)
            .ok_or_else(|| anyhow!("pty session not found: {session_key}"))?;
        session
            .writer
            .write_all(data.as_bytes())
            .context("write to pty stdin")?;
        session.writer.flush().context("flush pty stdin")?;
        Ok(())
    }

    pub fn resize(&self, session_key: &str, cols: u16, rows: u16) -> Result<()> {
        let guard = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("pty sessions mutex poisoned"))?;
        let session = guard
            .get(session_key)
            .ok_or_else(|| anyhow!("pty session not found: {session_key}"))?;
        session
            .master
            .resize(PtySize {
                rows: rows.max(1),
                cols: cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("resize pty")?;
        Ok(())
    }

    pub fn kill(&self, session_key: &str) -> Result<()> {
        let removed = {
            let mut guard = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("pty sessions mutex poisoned"))?;
            guard.remove(session_key)
        };

        if let Some(mut session) = removed {
            session.alive.store(false, Ordering::SeqCst);
            let _ = session.killer.kill();
            drop(session.writer);
            drop(session.master);
        }
        Ok(())
    }

    /// Terminate all live PTY sessions immediately (used during `keeld` shutdown so no shells leak).
    pub fn kill_all(&self) {
        let drained: Vec<PtySession> = match self.sessions.lock() {
            Ok(mut guard) => guard.drain().map(|(_, s)| s).collect(),
            Err(_) => return,
        };
        for mut session in drained {
            session.alive.store(false, Ordering::SeqCst);
            let _ = session.killer.kill();
            drop(session.writer);
            drop(session.master);
        }
    }

    pub fn is_alive(&self, session_key: &str) -> bool {
        let Ok(guard) = self.sessions.lock() else {
            return false;
        };
        guard
            .get(session_key)
            .map(|s| s.alive.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    pub fn snapshot(&self, session_key: &str) -> Option<String> {
        let guard = self.sessions.lock().ok()?;
        let session = guard.get(session_key)?;
        if !session.alive.load(Ordering::SeqCst) {
            return None;
        }
        let sb = session.scrollback.lock().ok()?;
        Some(sb.snapshot())
    }

    pub fn list(&self) -> Vec<PtyInfo> {
        let Ok(guard) = self.sessions.lock() else {
            return vec![];
        };
        guard
            .values()
            .filter(|s| s.alive.load(Ordering::SeqCst))
            .map(|s| PtyInfo {
                session_key: s.session_key.clone(),
                cwd: s.cwd.clone(),
                shell: s.shell.clone(),
                alive: true,
            })
            .collect()
    }
}

impl Drop for PtyManager {
    fn drop(&mut self) {
        self.flusher_stop.store(true, Ordering::Release);
        {
            let mut gen_guard = self.flush_signal.0.lock().unwrap_or_else(|p| p.into_inner());
            *gen_guard = gen_guard.wrapping_add(1);
            self.flush_signal.1.notify_all();
        }
        if let Ok(mut slot) = self.flusher_thread.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
        if let Ok(mut guard) = self.sessions.lock() {
            for (_, mut session) in guard.drain() {
                session.alive.store(false, Ordering::SeqCst);
                let _ = session.killer.kill();
            }
        }
    }
}

fn resolve_shell(override_shell: Option<&str>) -> String {
    if let Some(sh) = override_shell.map(str::trim).filter(|s| {
        !s.is_empty()
            && !s.eq_ignore_ascii_case("auto")
            && !s.eq_ignore_ascii_case("system")
    }) {
        if PathBuf::from(sh).exists() {
            return sh.to_string();
        }
        if let Ok(resolved) = which::which_in(sh, Some(registry::augmented_path_env()), ".") {
            return resolved.to_string_lossy().into_owned();
        }
        if which::which(sh).is_ok() {
            return sh.to_string();
        }
    }
    if let Ok(env_sh) = std::env::var("SHELL") {
        let trimmed = env_sh.trim();
        if !trimmed.is_empty() && PathBuf::from(trimmed).exists() {
            return trimmed.to_string();
        }
    }
    #[cfg(windows)]
    {
        for candidate in ["pwsh.exe", "powershell.exe", "cmd.exe"] {
            if let Ok(found) = which::which(candidate) {
                return found.to_string_lossy().into_owned();
            }
        }
        return "cmd.exe".to_string();
    }
    #[cfg(not(windows))]
    {
        for candidate in ["/bin/zsh", "/bin/bash", "/bin/sh"] {
            if PathBuf::from(candidate).exists() {
                return candidate.to_string();
            }
        }
        "/bin/sh".to_string()
    }
}

fn resolve_cwd(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if !trimmed.is_empty() {
        let expanded = expand_tilde(trimmed);
        if expanded.is_dir() {
            return expanded;
        }
    }
    dirs::home_dir()
        .filter(|p| p.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Decodes streaming UTF-8 bytes without breaking multi-byte characters (e.g., CJK)
/// split across adjacent PTY read chunks.
fn decode_utf8_stream(carry: &mut Vec<u8>, chunk: &[u8]) -> String {
    carry.extend_from_slice(chunk);
    let mut out = String::new();

    loop {
        match std::str::from_utf8(carry) {
            Ok(valid) => {
                out.push_str(valid);
                carry.clear();
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    if let Ok(prefix) = std::str::from_utf8(&carry[..valid_len]) {
                        out.push_str(prefix);
                    }
                }
                match err.error_len() {
                    Some(invalid_len) => {
                        out.push('\u{FFFD}');
                        carry.drain(..valid_len + invalid_len);
                    }
                    None => {
                        // Incomplete multi-byte UTF-8 sequence at end; keep for next read.
                        carry.drain(..valid_len);
                        break;
                    }
                }
            }
        }
    }

    out
}

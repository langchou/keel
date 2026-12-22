use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Default coalescing window (~60fps) for PTY terminal chunks.
pub const DEFAULT_FLUSH_INTERVAL_MS: u64 = 16;

/// Recommended coalescing window (~40fps) for ACP streaming token deltas.
pub const ACP_TOKEN_FLUSH_INTERVAL_MS: u64 = 24;

/// Upper bound of the recommended 16–33ms interactive coalescing window (~30fps).
pub const MAX_RECOMMENDED_FLUSH_INTERVAL_MS: u64 = 33;

/// Default maximum buffered bytes per stream key before an immediate eager flush (32 KiB).
pub const DEFAULT_MAX_BATCH_BYTES: usize = 32 * 1024;

/* =========================================================================
 * 1. ChunkBatcher — 16–33ms Time-Window + Max-Byte IPC Coalescer
 * ========================================================================= */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkBatcherConfig {
    /// Maximum coalescing window before buffered text is flushed.
    pub flush_interval: Duration,
    /// Maximum buffered UTF-8 bytes per stream key before an immediate eager flush.
    pub max_batch_bytes: usize,
    /// When `true`, flushes the first chunk arriving on an idle stream immediately (0ms delay),
    /// while still coalescing subsequent rapid burst chunks over `flush_interval`.
    pub leading_edge: bool,
}

impl Default for ChunkBatcherConfig {
    fn default() -> Self {
        Self::for_pty()
    }
}

impl ChunkBatcherConfig {
    pub fn new(flush_interval: Duration, max_batch_bytes: usize) -> Self {
        Self {
            flush_interval: flush_interval.max(Duration::from_millis(1)),
            max_batch_bytes: max_batch_bytes.max(1),
            leading_edge: false,
        }
    }

    /// Enable or disable leading-edge 0ms first-chunk flush on idle streams.
    pub fn with_leading_edge(mut self, leading_edge: bool) -> Self {
        self.leading_edge = leading_edge;
        self
    }

    /// Tuned for high-frequency `pty:output` terminal streaming (16ms window, 32 KiB cap).
    pub fn for_pty() -> Self {
        Self {
            flush_interval: Duration::from_millis(DEFAULT_FLUSH_INTERVAL_MS),
            max_batch_bytes: DEFAULT_MAX_BATCH_BYTES,
            leading_edge: false,
        }
    }

    /// Tuned for ACP token/thought deltas (leading-edge 0ms first token, 24ms burst coalescing, 16 KiB cap).
    pub fn for_acp_tokens() -> Self {
        Self {
            flush_interval: Duration::from_millis(ACP_TOKEN_FLUSH_INTERVAL_MS),
            max_batch_bytes: 16 * 1024,
            leading_edge: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatcherStats {
    pub chunks_in: u64,
    pub bytes_in: u64,
    pub flushes_out: u64,
    pub eager_byte_flushes: u64,
    pub timer_flushes: u64,
    pub manual_flushes: u64,
    #[serde(default)]
    pub leading_edge_flushes: u64,
}

#[derive(Debug)]
struct StreamBuffer {
    data: String,
    first_buffered_at: Instant,
}

#[derive(Debug, Default)]
struct BatcherInner {
    buffers: HashMap<String, StreamBuffer>,
    last_flushed_at: HashMap<String, Instant>,
    stats: BatcherStats,
}

impl BatcherInner {
    fn is_leading_edge_ready(&self, key: &str, now: Instant, flush_interval: Duration) -> bool {
        !self.buffers.contains_key(key)
            && self
                .last_flushed_at
                .get(key)
                .map(|last| now.saturating_duration_since(*last) >= flush_interval)
                .unwrap_or(true)
    }

    fn record_flush_timestamp(&mut self, key: &str, now: Instant, flush_interval: Duration) {
        self.last_flushed_at.insert(key.to_string(), now);
        if self.last_flushed_at.len() > 256 {
            let cutoff = flush_interval.saturating_mul(4);
            self.last_flushed_at
                .retain(|_, ts| now.saturating_duration_since(*ts) < cutoff);
        }
    }
}

/// Reusable, thread-safe text chunk coalescer designed for high-frequency `pty:output` and ACP
/// streaming token deltas. Coalesces small rapid chunks per stream key over a 16–33ms time window
/// while eagerly flushing whenever a stream reaches `max_batch_bytes` (and optionally flushing the
/// leading-edge first chunk of an idle stream immediately with 0ms delay).
pub struct ChunkBatcher {
    config: ChunkBatcherConfig,
    inner: Mutex<BatcherInner>,
}

impl ChunkBatcher {
    pub fn new(config: ChunkBatcherConfig) -> Self {
        Self {
            config: ChunkBatcherConfig {
                flush_interval: config.flush_interval.max(Duration::from_millis(1)),
                max_batch_bytes: config.max_batch_bytes.max(1),
                leading_edge: config.leading_edge,
            },
            inner: Mutex::new(BatcherInner::default()),
        }
    }

    pub fn with_defaults() -> Self {
        Self::new(ChunkBatcherConfig::default())
    }

    pub fn config(&self) -> ChunkBatcherConfig {
        self.config
    }

    /// Push a UTF-8 chunk for `key`.
    ///
    /// Returns `Some(coalesced)` immediately if leading-edge flush applies (idle stream with
    /// `leading_edge = true`), if the buffer reached `max_batch_bytes`, or if the key's coalescing
    /// time window has already elapsed; otherwise buffers the chunk and returns `None`.
    pub fn push(&self, key: impl Into<String>, chunk: &str) -> Option<String> {
        if chunk.is_empty() {
            return None;
        }
        let key = key.into();
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.stats.chunks_in += 1;
        guard.stats.bytes_in += chunk.len() as u64;

        if self.config.leading_edge
            && guard.is_leading_edge_ready(&key, now, self.config.flush_interval)
        {
            guard.stats.flushes_out += 1;
            if chunk.len() >= self.config.max_batch_bytes {
                guard.stats.eager_byte_flushes += 1;
            } else {
                guard.stats.leading_edge_flushes += 1;
            }
            guard.record_flush_timestamp(&key, now, self.config.flush_interval);
            return Some(chunk.to_string());
        }

        let should_flush = {
            let entry = guard.buffers.entry(key.clone()).or_insert_with(|| StreamBuffer {
                data: String::with_capacity(chunk.len().min(self.config.max_batch_bytes)),
                first_buffered_at: now,
            });
            entry.data.push_str(chunk);

            if entry.data.len() >= self.config.max_batch_bytes {
                Some(true) // eager byte cap flush
            } else if now.saturating_duration_since(entry.first_buffered_at)
                >= self.config.flush_interval
            {
                Some(false) // time window elapsed flush
            } else {
                None
            }
        };

        if let Some(is_byte_cap) = should_flush {
            let drained = guard.buffers.remove(&key).map(|b| b.data);
            if drained.is_some() {
                guard.stats.flushes_out += 1;
                if is_byte_cap {
                    guard.stats.eager_byte_flushes += 1;
                } else {
                    guard.stats.timer_flushes += 1;
                }
                guard.record_flush_timestamp(&key, now, self.config.flush_interval);
            }
            drained
        } else {
            None
        }
    }

    /// Fast-path helper used by [`AsyncChunkBatcher`]: appends `chunk` ONLY when it will NOT
    /// trigger an immediate flush, returning `Ok(was_newly_buffered)`. Returns `Err(())` without
    /// mutating state if an immediate flush is required so the caller can acquire its ordered emit
    /// lock first.
    fn try_buffer_without_flush(&self, key: &str, chunk: &str) -> Result<bool, ()> {
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let will_flush = match guard.buffers.get(key) {
            Some(existing) => {
                existing.data.len() + chunk.len() >= self.config.max_batch_bytes
                    || now.saturating_duration_since(existing.first_buffered_at)
                        >= self.config.flush_interval
            }
            None => {
                chunk.len() >= self.config.max_batch_bytes
                    || (self.config.leading_edge
                        && guard.is_leading_edge_ready(key, now, self.config.flush_interval))
            }
        };
        if will_flush {
            return Err(());
        }

        let was_empty = guard.buffers.is_empty();
        guard.stats.chunks_in += 1;
        guard.stats.bytes_in += chunk.len() as u64;
        let entry = guard
            .buffers
            .entry(key.to_string())
            .or_insert_with(|| StreamBuffer {
                data: String::with_capacity(chunk.len().min(self.config.max_batch_bytes)),
                first_buffered_at: now,
            });
        entry.data.push_str(chunk);
        Ok(was_empty)
    }

    /// Append `chunk` and immediately drain the entire buffer for `key` (preserving FIFO order).
    fn push_and_drain(&self, key: &str, chunk: &str) -> Option<String> {
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let was_leading_edge = self.config.leading_edge
            && guard.is_leading_edge_ready(key, now, self.config.flush_interval);
        guard.stats.chunks_in += 1;
        guard.stats.bytes_in += chunk.len() as u64;

        let mut buf = guard.buffers.remove(key).unwrap_or_else(|| StreamBuffer {
            data: String::with_capacity(chunk.len()),
            first_buffered_at: now,
        });
        buf.data.push_str(chunk);

        if buf.data.is_empty() {
            return None;
        }
        guard.stats.flushes_out += 1;
        if buf.data.len() >= self.config.max_batch_bytes {
            guard.stats.eager_byte_flushes += 1;
        } else if was_leading_edge {
            guard.stats.leading_edge_flushes += 1;
        } else {
            guard.stats.timer_flushes += 1;
        }
        guard.record_flush_timestamp(key, now, self.config.flush_interval);
        Some(buf.data)
    }

    /// Force-flush a single stream key (e.g., right before emitting `pty:exit` or turn completion).
    pub fn flush_key(&self, key: &str) -> Option<String> {
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let drained = guard.buffers.remove(key).map(|b| b.data).filter(|s| !s.is_empty());
        if drained.is_some() {
            guard.stats.flushes_out += 1;
            guard.stats.manual_flushes += 1;
            guard.record_flush_timestamp(key, now, self.config.flush_interval);
        }
        drained
    }

    /// Drain all stream keys whose coalescing time window has elapsed.
    pub fn flush_due(&self) -> Vec<(String, String)> {
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let due_keys: Vec<String> = guard
            .buffers
            .iter()
            .filter(|(_, buf)| {
                now.saturating_duration_since(buf.first_buffered_at) >= self.config.flush_interval
            })
            .map(|(k, _)| k.clone())
            .collect();

        let mut out = Vec::with_capacity(due_keys.len());
        for key in due_keys {
            if let Some(buf) = guard.buffers.remove(&key) {
                if !buf.data.is_empty() {
                    guard.stats.flushes_out += 1;
                    guard.stats.timer_flushes += 1;
                    guard.record_flush_timestamp(&key, now, self.config.flush_interval);
                    out.push((key, buf.data));
                }
            }
        }
        out
    }

    /// Drain every buffered stream key immediately regardless of timer (e.g. on shutdown).
    pub fn flush_all(&self) -> Vec<(String, String)> {
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::with_capacity(guard.buffers.len());
        let drained: Vec<(String, StreamBuffer)> = guard.buffers.drain().collect();
        for (key, buf) in drained {
            if !buf.data.is_empty() {
                guard.stats.flushes_out += 1;
                guard.stats.manual_flushes += 1;
                guard.record_flush_timestamp(&key, now, self.config.flush_interval);
                out.push((key, buf.data));
            }
        }
        out
    }

    /// Shortest remaining duration until the next buffered stream becomes due (`None` if idle).
    pub fn next_flush_delay(&self) -> Option<Duration> {
        let now = Instant::now();
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .buffers
            .values()
            .map(|buf| {
                let elapsed = now.saturating_duration_since(buf.first_buffered_at);
                self.config.flush_interval.saturating_sub(elapsed)
            })
            .min()
    }

    pub fn pending_bytes(&self, key: &str) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.buffers.get(key).map(|b| b.data.len()).unwrap_or(0)
    }

    pub fn total_pending_bytes(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.buffers.values().map(|b| b.data.len()).sum()
    }

    pub fn stats(&self) -> BatcherStats {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.stats
    }
}

type FlushCallback = Arc<dyn Fn(String, String) + Send + Sync>;

/// Tokio-driven auto-flushing wrapper around [`ChunkBatcher`].
///
/// - Zero wakeups / zero CPU when idle (sleeps on a `Notify` until data arrives).
/// - Guarantees strict FIFO emission order per key even when eager byte-cap flushes race with
///   timer flushes or explicit `flush_key` calls.
pub struct AsyncChunkBatcher {
    batcher: Arc<ChunkBatcher>,
    emit_lock: Arc<Mutex<()>>,
    on_flush: FlushCallback,
    notify: Arc<Notify>,
    stopped: Arc<AtomicBool>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl AsyncChunkBatcher {
    pub fn spawn<F>(config: ChunkBatcherConfig, on_flush: F) -> Self
    where
        F: Fn(String, String) + Send + Sync + 'static,
    {
        let batcher = Arc::new(ChunkBatcher::new(config));
        let emit_lock = Arc::new(Mutex::new(()));
        let on_flush: FlushCallback = Arc::new(on_flush);
        let notify = Arc::new(Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));

        let bg_batcher = batcher.clone();
        let bg_emit_lock = emit_lock.clone();
        let bg_on_flush = on_flush.clone();
        let bg_notify = notify.clone();
        let bg_stopped = stopped.clone();

        let task = tokio::spawn(async move {
            loop {
                if bg_stopped.load(Ordering::Acquire) {
                    break;
                }

                match bg_batcher.next_flush_delay() {
                    None => {
                        bg_notify.notified().await;
                    }
                    Some(delay) if !delay.is_zero() => {
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => {}
                            _ = bg_notify.notified() => {}
                        }
                    }
                    Some(_) => {}
                }

                if bg_stopped.load(Ordering::Acquire) {
                    break;
                }

                let _emit_guard = bg_emit_lock.lock().unwrap_or_else(|p| p.into_inner());
                let due = bg_batcher.flush_due();
                for (key, data) in due {
                    (bg_on_flush)(key, data);
                }
            }
        });

        Self {
            batcher,
            emit_lock,
            on_flush,
            notify,
            stopped,
            task: Some(task),
        }
    }

    /// Push a chunk into the coalescing batcher. Eagerly emits if `max_batch_bytes` or the time
    /// window is exceeded; otherwise schedules a background timer flush.
    pub fn push(&self, key: &str, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        match self.batcher.try_buffer_without_flush(key, chunk) {
            Ok(was_empty) => {
                if was_empty {
                    self.notify.notify_one();
                }
            }
            Err(()) => {
                let _emit_guard = self.emit_lock.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(data) = self.batcher.push_and_drain(key, chunk) {
                    (self.on_flush)(key.to_string(), data);
                }
            }
        }
    }

    /// Synchronously flush all buffered bytes for `key` (preserving strict FIFO order).
    pub fn flush_key(&self, key: &str) {
        let _emit_guard = self.emit_lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(data) = self.batcher.flush_key(key) {
            (self.on_flush)(key.to_string(), data);
        }
    }

    /// Synchronously flush all buffered keys.
    pub fn flush_all(&self) {
        let _emit_guard = self.emit_lock.lock().unwrap_or_else(|p| p.into_inner());
        for (key, data) in self.batcher.flush_all() {
            (self.on_flush)(key, data);
        }
    }

    pub fn stats(&self) -> BatcherStats {
        self.batcher.stats()
    }
}

impl Drop for AsyncChunkBatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.notify.notify_one();
        if let Some(handle) = self.task.take() {
            handle.abort();
        }
    }
}

/* =========================================================================
 * 2. FrameDropGate — Latest-Frame-Wins Backpressure Gate (`mesh:desktop-frame`)
 * ========================================================================= */

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameDropStats {
    pub offered: u64,
    pub delivered: u64,
    pub dropped: u64,
    pub in_flight: bool,
    pub has_pending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferOutcome {
    /// Consumer was idle and ready to receive this frame immediately.
    Accepted,
    /// Consumer was busy; frame stored in the single pending slot (no drop occurred).
    QueuedPending,
    /// Consumer was busy; frame overwrote an older undelivered frame (latest-frame-wins drop).
    ReplacedPending,
    /// Gate is closed; offered frame was dropped.
    Closed,
}

struct GateInner<T> {
    in_flight: bool,
    pending: Option<T>,
    last_delivered_at: Option<Instant>,
    closed: bool,
    offered: u64,
    delivered: u64,
    dropped: u64,
}

/// Latest-frame-wins backpressure gate for high-rate video/desktop frame streams
/// (`mesh:desktop-frame`). Keeps at most ONE pending frame in memory at any moment so a slow
/// WebView or IPC consumer never accumulates latency or unbounded frame queues.
pub struct FrameDropGate<T> {
    min_frame_interval: Option<Duration>,
    inner: Mutex<GateInner<T>>,
    notify: Notify,
}

impl<T> Default for FrameDropGate<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> FrameDropGate<T> {
    /// Create a pure ack-driven latest-frame-wins gate (zero artificial frame interval delay).
    pub fn new() -> Self {
        Self {
            min_frame_interval: None,
            inner: Mutex::new(GateInner {
                in_flight: false,
                pending: None,
                last_delivered_at: None,
                closed: false,
                offered: 0,
                delivered: 0,
                dropped: 0,
            }),
            notify: Notify::new(),
        }
    }

    /// Create a latest-frame-wins gate that also enforces a minimum interval between delivered
    /// frames (e.g. `Duration::from_millis(16)` for <= 60fps pacing).
    pub fn with_min_interval(min_frame_interval: Duration) -> Self {
        Self {
            min_frame_interval: Some(min_frame_interval),
            inner: Mutex::new(GateInner {
                in_flight: false,
                pending: None,
                last_delivered_at: None,
                closed: false,
                offered: 0,
                delivered: 0,
                dropped: 0,
            }),
            notify: Notify::new(),
        }
    }

    fn interval_remaining(&self, inner: &GateInner<T>, now: Instant) -> Duration {
        let Some(min_iv) = self.min_frame_interval else {
            return Duration::ZERO;
        };
        let Some(last) = inner.last_delivered_at else {
            return Duration::ZERO;
        };
        min_iv.saturating_sub(now.saturating_duration_since(last))
    }

    /// Producer pull-mode API: enqueue `frame` into the single pending slot, overwriting and
    /// dropping any older undelivered frame.
    pub fn push(&self, frame: T) -> OfferOutcome {
        let outcome = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.offered += 1;
            if guard.closed {
                guard.dropped += 1;
                return OfferOutcome::Closed;
            }
            let replaced = guard.pending.replace(frame).is_some();
            if replaced {
                guard.dropped += 1;
                OfferOutcome::ReplacedPending
            } else if guard.in_flight {
                OfferOutcome::QueuedPending
            } else {
                OfferOutcome::Accepted
            }
        };
        self.notify.notify_one();
        outcome
    }

    /// Producer push-mode API: if the consumer is idle and pacing allows, immediately returns
    /// `Some(frame)` (marking the gate `in_flight = true`); otherwise stores `frame` in the single
    /// pending slot (dropping any stale pending frame) and returns `None`.
    pub fn offer_immediate_or_buffer(&self, frame: T) -> Option<T> {
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.offered += 1;
        if guard.closed {
            guard.dropped += 1;
            return None;
        }

        let ready_now = !guard.in_flight
            && guard.pending.is_none()
            && self.interval_remaining(&guard, now).is_zero();
        if ready_now {
            guard.in_flight = true;
            guard.delivered += 1;
            guard.last_delivered_at = Some(now);
            Some(frame)
        } else {
            if guard.pending.replace(frame).is_some() {
                guard.dropped += 1;
            }
            drop(guard);
            self.notify.notify_one();
            None
        }
    }

    /// Consumer push-mode completion callback: acknowledges the currently in-flight frame and, if
    /// a newer frame arrived while busy (and pacing allows), immediately returns that single
    /// latest frame while keeping `in_flight = true`.
    pub fn ack_and_take_next(&self) -> Option<T> {
        let now = Instant::now();
        let next = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !guard.closed && self.interval_remaining(&guard, now).is_zero() {
                if let Some(frame) = guard.pending.take() {
                    guard.in_flight = true;
                    guard.delivered += 1;
                    guard.last_delivered_at = Some(now);
                    return Some(frame);
                }
            }
            guard.in_flight = false;
            None
        };
        self.notify.notify_one();
        next
    }

    /// Consumer non-blocking pull API: returns the latest pending frame if the consumer is idle
    /// and pacing allows, marking `in_flight = true`. Caller must invoke [`ack`](Self::ack) once
    /// the frame finishes rendering/transmitting.
    pub fn try_take(&self) -> Option<T> {
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.in_flight || !self.interval_remaining(&guard, now).is_zero() {
            return None;
        }
        let frame = guard.pending.take()?;
        guard.in_flight = true;
        guard.delivered += 1;
        guard.last_delivered_at = Some(now);
        Some(frame)
    }

    /// Mark the currently in-flight frame as acknowledged/rendered so the next pending frame can
    /// be delivered.
    pub fn ack(&self) {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.in_flight = false;
        }
        self.notify.notify_one();
    }

    /// Async consumer pull API: waits until a frame is deliverable (`!in_flight`, pacing elapsed,
    /// and a pending frame exists), marking `in_flight = true`. Returns `None` once closed and no
    /// pending frame remains.
    pub async fn next_frame(&self) -> Option<T> {
        loop {
            let wait_for = {
                let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                let now = Instant::now();
                if !guard.in_flight && guard.pending.is_some() {
                    let rem = self.interval_remaining(&guard, now);
                    if rem.is_zero() {
                        let frame = guard.pending.take().unwrap();
                        guard.in_flight = true;
                        guard.delivered += 1;
                        guard.last_delivered_at = Some(now);
                        return Some(frame);
                    }
                    Some(rem)
                } else if guard.closed && guard.pending.is_none() {
                    return None;
                } else {
                    None
                }
            };

            match wait_for {
                Some(delay) => {
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = self.notify.notified() => {}
                    }
                }
                None => {
                    self.notify.notified().await;
                }
            }
        }
    }

    /// Async consumer RAII API: returns a [`FrameLease`] that automatically calls [`ack`](Self::ack)
    /// when dropped.
    pub async fn next_leased_frame(&self) -> Option<FrameLease<'_, T>> {
        let frame = self.next_frame().await?;
        Some(FrameLease {
            gate: self,
            frame: Some(frame),
        })
    }

    /// Close the gate and wake any waiting async consumers.
    pub fn close(&self) {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            guard.closed = true;
        }
        self.notify.notify_waiters();
    }

    pub fn is_closed(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.closed
    }

    pub fn stats(&self) -> FrameDropStats {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        FrameDropStats {
            offered: guard.offered,
            delivered: guard.delivered,
            dropped: guard.dropped,
            in_flight: guard.in_flight,
            has_pending: guard.pending.is_some(),
        }
    }
}

/// RAII frame guard returned by [`FrameDropGate::next_leased_frame`]. Automatically acknowledges
/// the gate when dropped so consumers can never leak `in_flight = true`.
pub struct FrameLease<'a, T> {
    gate: &'a FrameDropGate<T>,
    frame: Option<T>,
}

impl<T> FrameLease<'_, T> {
    pub fn into_inner(mut self) -> T {
        self.frame
            .take()
            .expect("FrameLease inner value already taken")
    }
}

impl<T> Deref for FrameLease<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.frame.as_ref().expect("FrameLease active")
    }
}

impl<T> DerefMut for FrameLease<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.frame.as_mut().expect("FrameLease active")
    }
}

impl<T> Drop for FrameLease<'_, T> {
    fn drop(&mut self) {
        self.gate.ack();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunk_batcher_coalesces_by_time_window_and_eager_byte_cap() {
        let batcher = ChunkBatcher::new(ChunkBatcherConfig::new(Duration::from_millis(20), 10));

        // Rapid small chunks stay buffered below max_batch_bytes
        assert_eq!(batcher.push("pty-1", "abc"), None);
        assert_eq!(batcher.push("pty-1", "def"), None);
        assert_eq!(batcher.pending_bytes("pty-1"), 6);

        // Separate stream key buffers independently
        assert_eq!(batcher.push("acp-1", "hi"), None);
        assert_eq!(batcher.total_pending_bytes(), 8);

        // Crossing max_batch_bytes (10) flushes `pty-1` eagerly while preserving FIFO order
        let eager = batcher.push("pty-1", "ghij");
        assert_eq!(eager.as_deref(), Some("abcdefghij"));
        assert_eq!(batcher.pending_bytes("pty-1"), 0);
        assert_eq!(batcher.pending_bytes("acp-1"), 2);

        // Waiting past 20ms window makes `acp-1` due
        std::thread::sleep(Duration::from_millis(28));
        let due = batcher.flush_due();
        assert_eq!(due, vec![("acp-1".to_string(), "hi".to_string())]);

        // Manual flush_key drains immediately
        assert_eq!(batcher.push("pty-1", "tail"), None);
        assert_eq!(batcher.flush_key("pty-1").as_deref(), Some("tail"));

        let stats = batcher.stats();
        assert_eq!(stats.chunks_in, 5);
        assert_eq!(stats.flushes_out, 3);
        assert_eq!(stats.eager_byte_flushes, 1);
        assert_eq!(stats.timer_flushes, 1);
        assert_eq!(stats.manual_flushes, 1);
    }

    #[tokio::test]
    async fn test_async_chunk_batcher_preserves_fifo_order_across_timer_and_byte_flushes() {
        let emitted: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = emitted.clone();

        let batcher = AsyncChunkBatcher::spawn(
            ChunkBatcherConfig::new(Duration::from_millis(18), 16),
            move |key, data| {
                sink.lock().unwrap().push((key, data));
            },
        );

        // Coalesced batch flushed by timer
        batcher.push("s1", "hello ");
        batcher.push("s1", "world");
        tokio::time::sleep(Duration::from_millis(45)).await;

        // Eager byte-cap flush (>= 16 bytes) + trailing manual flush
        batcher.push("s1", "0123456789");
        batcher.push("s1", "ABCDEF");
        batcher.push("s1", "!END");
        batcher.flush_key("s1");

        let captured = emitted.lock().unwrap().clone();
        assert!(
            captured.len() >= 2 && captured.len() <= 3,
            "expected 2-3 coalesced batches, got {:?}",
            captured
        );
        let reassembled: String = captured.into_iter().map(|(_, s)| s).collect();
        assert_eq!(reassembled, "hello world0123456789ABCDEF!END");
    }

    #[test]
    fn test_chunk_batcher_leading_edge_flushes_first_chunk_immediately_and_coalesces_burst() {
        let batcher = ChunkBatcher::new(
            ChunkBatcherConfig::new(Duration::from_millis(25), 64).with_leading_edge(true),
        );

        // First chunk on an idle stream flushes immediately (0ms wait)
        assert_eq!(batcher.push("text", "First"), Some("First".to_string()));
        assert_eq!(batcher.pending_bytes("text"), 0);

        // Subsequent rapid burst chunks within the 25ms window coalesce instead of flooding
        assert_eq!(batcher.push("text", " token"), None);
        assert_eq!(batcher.push("text", " burst"), None);
        assert_eq!(batcher.pending_bytes("text"), 12);

        // Separate stream key ("thought") is still idle and gets its own 0ms leading-edge flush
        assert_eq!(batcher.push("thought", "Thinking"), Some("Thinking".to_string()));

        // Wait past coalescing window -> burst drains as one coalesced batch
        std::thread::sleep(Duration::from_millis(32));
        let due = batcher.flush_due();
        assert_eq!(due, vec![("text".to_string(), " token burst".to_string())]);

        // After staying idle for another window, next chunk triggers leading-edge flush again
        std::thread::sleep(Duration::from_millis(32));
        assert_eq!(batcher.push("text", "Turn2"), Some("Turn2".to_string()));

        let stats = batcher.stats();
        assert_eq!(stats.leading_edge_flushes, 3);
        assert_eq!(stats.timer_flushes, 1);
        assert_eq!(stats.flushes_out, 4);
    }

    #[tokio::test]
    async fn test_async_chunk_batcher_leading_edge_zero_delay_first_token() {
        let emitted: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = emitted.clone();

        let batcher = AsyncChunkBatcher::spawn(
            ChunkBatcherConfig::new(Duration::from_millis(60), 1024).with_leading_edge(true),
            move |key, data| {
                sink.lock().unwrap().push((key, data));
            },
        );

        // First token emits synchronously before push() returns (0ms delay!)
        let first_budget = if std::env::var_os("CI").is_some() {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(100)
        };
        let started = Instant::now();
        batcher.push("text", "Hello");
        let first_elapsed = started.elapsed();
        {
            let snap = emitted.lock().unwrap();
            assert_eq!(snap.len(), 1, "first token must flush immediately without waiting for timer");
            assert_eq!(snap[0], ("text".to_string(), "Hello".to_string()));
        }
        let immediate_stats = batcher.stats();
        assert_eq!(immediate_stats.leading_edge_flushes, 1);
        assert_eq!(immediate_stats.timer_flushes, 0);
        assert!(
            first_elapsed < first_budget,
            "leading-edge flush should be synchronous (budget {:?}), took {:?}",
            first_budget,
            first_elapsed
        );

        // Rapid follow-up deltas within 60ms coalesce into a single emission
        batcher.push("text", ", ");
        batcher.push("text", "world");
        batcher.push("text", "!");
        assert_eq!(emitted.lock().unwrap().len(), 1, "burst deltas must stay buffered");

        tokio::time::sleep(Duration::from_millis(110)).await;
        let captured = emitted.lock().unwrap().clone();
        assert_eq!(
            captured,
            vec![
                ("text".to_string(), "Hello".to_string()),
                ("text".to_string(), ", world!".to_string()),
            ]
        );
        assert_eq!(batcher.stats().leading_edge_flushes, 1);
    }

    #[test]
    fn test_frame_drop_gate_latest_frame_wins_push_mode() {
        let gate = FrameDropGate::<u32>::new();

        // First frame dispatches immediately
        assert_eq!(gate.offer_immediate_or_buffer(1), Some(1));
        assert!(gate.stats().in_flight);

        // While frame 1 is in flight, frames 2..=5 arrive rapidly: only latest (5) survives!
        assert_eq!(gate.offer_immediate_or_buffer(2), None);
        assert_eq!(gate.offer_immediate_or_buffer(3), None);
        assert_eq!(gate.offer_immediate_or_buffer(4), None);
        assert_eq!(gate.offer_immediate_or_buffer(5), None);

        let mid = gate.stats();
        assert_eq!(mid.offered, 5);
        assert_eq!(mid.delivered, 1);
        assert_eq!(mid.dropped, 3); // frames 2, 3, 4 dropped
        assert!(mid.has_pending);

        // Consumer acks frame 1 -> immediately receives frame 5 (latest wins!)
        assert_eq!(gate.ack_and_take_next(), Some(5));
        assert_eq!(gate.ack_and_take_next(), None);

        let end = gate.stats();
        assert_eq!(end.offered, 5);
        assert_eq!(end.delivered, 2);
        assert_eq!(end.dropped, 3);
        assert!(!end.in_flight);
        assert!(!end.has_pending);
    }

    #[tokio::test]
    async fn test_frame_drop_gate_async_leased_consumer_and_close() {
        let gate = Arc::new(FrameDropGate::<u64>::new());

        assert_eq!(gate.push(10), OfferOutcome::Accepted);
        let lease1 = gate.next_leased_frame().await.expect("frame 10 delivered");
        assert_eq!(*lease1, 10);

        // While lease1 is held (in_flight = true), burst frames 11, 12, 13
        assert_eq!(gate.push(11), OfferOutcome::QueuedPending);
        assert_eq!(gate.push(12), OfferOutcome::ReplacedPending);
        assert_eq!(gate.push(13), OfferOutcome::ReplacedPending);
        assert!(gate.try_take().is_none()); // blocked while in_flight

        // Dropping lease1 automatically acks the gate!
        drop(lease1);

        let lease2 = gate.next_leased_frame().await.expect("latest frame 13 delivered");
        assert_eq!(*lease2, 13);
        drop(lease2);

        gate.close();
        assert_eq!(gate.push(99), OfferOutcome::Closed);
        assert!(gate.next_leased_frame().await.is_none());

        let stats = gate.stats();
        assert_eq!(stats.delivered, 2);
        assert_eq!(stats.dropped, 3); // 11, 12, and post-close 99
    }
}

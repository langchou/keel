use crate::control_plane::pending_approvals::PendingApprovalsRegistry;
use crate::control_plane::pty_stream::PtyStreamHub;
use crate::traits::EventSink;
use crate::types::AcpPermissionRequestEvent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;

/// Bounded control-plane event ring capacity (Spec Section 3.4 & AC-1.2).
pub const DEFAULT_EVENT_HISTORY_CAPACITY: usize = 4096;

/// High-frequency media / terminal stream events that are physically excluded from the
/// `SeqEventBus` 4096 control ring so bursty PTY/desktop traffic can never evict control events.
pub fn is_high_frequency_bypass_event(event: &str) -> bool {
    matches!(event, "pty:output" | "mesh:desktop-frame")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeqEvent {
    pub seq: u64,
    pub timestamp: String,
    pub event: String,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub enum ReplayOutcome {
    /// Complete ordered catch-up slice (`since_seq + 1 ..= latest_seq`).
    Events(Vec<SeqEvent>),
    /// Client fell behind the bounded ring buffer and must perform a full `bootstrap_state` resync.
    Gap {
        oldest_available_seq: u64,
        latest_seq: u64,
    },
}

/// Sequenced EventBus (zero Tauri dependency):
/// - Assigns a strictly monotonic `seq` to every control-plane kernel event.
/// - Retains a bounded 4096 ring buffer for fast `since_seq` reconnect catch-up.
/// - Physically bypasses high-frequency `pty:output` (routed to `PtyStreamHub`) and
///   `mesh:desktop-frame` from the control ring while preserving local desktop `EventSink` forwarding.
/// - Broadcasts live control events to all subscribed remote QUIC and loopback WS clients.
pub struct SeqEventBus {
    next_seq: AtomicU64,
    capacity: usize,
    history: RwLock<VecDeque<SeqEvent>>,
    tx: broadcast::Sender<SeqEvent>,
    local_forward: RwLock<Option<Arc<dyn EventSink>>>,
    pty_stream: RwLock<Option<Arc<PtyStreamHub>>>,
    pending_approvals: RwLock<Option<Arc<PendingApprovalsRegistry>>>,
}

impl SeqEventBus {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        let (tx, _) = broadcast::channel(cap.min(4096));
        Self {
            next_seq: AtomicU64::new(1),
            capacity: cap,
            history: RwLock::new(VecDeque::with_capacity(cap.min(256))),
            tx,
            local_forward: RwLock::new(None),
            pty_stream: RwLock::new(None),
            pending_approvals: RwLock::new(None),
        }
    }

    pub fn default_capacity() -> Self {
        Self::new(DEFAULT_EVENT_HISTORY_CAPACITY)
    }

    pub fn with_local_forward(self, sink: Arc<dyn EventSink>) -> Self {
        self.set_local_forward(Some(sink));
        self
    }

    pub fn set_local_forward(&self, sink: Option<Arc<dyn EventSink>>) {
        if let Ok(mut guard) = self.local_forward.write() {
            *guard = sink;
        }
    }

    pub fn set_pty_stream(&self, hub: Option<Arc<PtyStreamHub>>) {
        if let Ok(mut guard) = self.pty_stream.write() {
            *guard = hub;
        }
    }

    pub fn set_pending_approvals(&self, registry: Option<Arc<PendingApprovalsRegistry>>) {
        if let Ok(mut guard) = self.pending_approvals.write() {
            *guard = registry;
        }
    }

    fn sync_pending_approvals(&self, event: &str, payload: &Value) {
        let registry = self
            .pending_approvals
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().cloned());
        let Some(registry) = registry else {
            return;
        };
        match event {
            "acp:permission_request" => {
                if let Ok(ev) = serde_json::from_value::<AcpPermissionRequestEvent>(payload.clone())
                {
                    registry.register(ev);
                }
            }
            "acp:session_closed" => {
                if let Some(session_id) = payload
                    .get("sessionId")
                    .or_else(|| payload.get("session_id"))
                    .and_then(Value::as_str)
                {
                    registry.clear_session(session_id);
                }
            }
            _ => {}
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn latest_seq(&self) -> u64 {
        self.next_seq.load(Ordering::SeqCst).saturating_sub(1)
    }

    pub fn history_len(&self) -> usize {
        self.history
            .read()
            .map(|h| h.len())
            .unwrap_or(0)
    }

    pub fn oldest_available_seq(&self) -> Option<u64> {
        self.history
            .read()
            .ok()
            .and_then(|h| h.front().map(|e| e.seq))
    }

    fn forward_pty_event(&self, event: &str, payload: &Value) {
        let hub = self
            .pty_stream
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().cloned());
        let Some(hub) = hub else {
            return;
        };
        let session_key = payload
            .get("sessionKey")
            .or_else(|| payload.get("session_key"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if session_key.is_empty() {
            return;
        }
        match event {
            "pty:output" => {
                if let Some(data) = payload.get("data").and_then(Value::as_str) {
                    hub.publish_output(session_key, data);
                }
            }
            "pty:exit" => {
                let exit_code = payload
                    .get("exitCode")
                    .or_else(|| payload.get("exit_code"))
                    .and_then(Value::as_i64)
                    .map(|v| v as i32);
                hub.publish_exit(session_key, exit_code);
            }
            _ => {}
        }
    }

    fn forward_to_local_sink(&self, event: &str, payload: Value) {
        let sink = self
            .local_forward
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().cloned());
        if let Some(sink) = sink {
            sink.emit_json(event, payload);
        }
    }

    fn emit_bypass_without_return(&self, event: &str, payload: Value) {
        if event == "pty:output" {
            self.forward_pty_event(event, &payload);
        }
        self.forward_to_local_sink(event, payload);
    }

    pub fn publish(&self, event: &str, payload: Value) -> SeqEvent {
        // Physically isolate high-frequency terminal & desktop video frames from the 4096
        // control-plane ring so bursts can never evict control events or inflate control seq.
        if is_high_frequency_bypass_event(event) {
            if event == "pty:output" {
                self.forward_pty_event(event, &payload);
            }
            self.forward_to_local_sink(event, payload.clone());
            return SeqEvent {
                seq: 0,
                timestamp: chrono::Utc::now().to_rfc3339(),
                event: event.to_string(),
                payload,
            };
        }

        if event == "pty:exit" {
            self.forward_pty_event(event, &payload);
        }
        if matches!(event, "acp:permission_request" | "acp:session_closed") {
            self.sync_pending_approvals(event, &payload);
        }

        let timestamp = chrono::Utc::now().to_rfc3339();
        let event_name = event.to_string();

        // Allocate `seq`, append to ring buffer, AND publish to `broadcast::Sender` inside
        // the SAME write critical section so concurrent publishers never emit out-of-order
        // sequence numbers (which would cause consumers to permanently skip lower-seq events).
        let entry = {
            let mut hist = self.history.write().unwrap_or_else(|p| p.into_inner());
            let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
            let entry = SeqEvent {
                seq,
                timestamp,
                event: event_name,
                payload: payload.clone(),
            };
            if hist.len() >= self.capacity {
                hist.pop_front();
            }
            hist.push_back(entry.clone());
            if self.tx.receiver_count() > 0 {
                let _ = self.tx.send(entry.clone());
            }
            entry
        };

        self.forward_to_local_sink(event, payload);

        entry
    }

    /// Atomically snapshot `latest_seq`, subscribe to live broadcasts, AND compute any catch-up
    /// replay after `since_seq` under the same history read lock so zero events can be missed
    /// or mis-ordered between handshake `hello` and the live broadcast stream.
    pub fn subscribe_from_snapshot(
        &self,
        since_seq: u64,
    ) -> (u64, ReplayOutcome, broadcast::Receiver<SeqEvent>) {
        let hist = self.history.read().unwrap_or_else(|p| p.into_inner());
        let rx = self.tx.subscribe();
        let latest = self.latest_seq();
        if latest == 0 || since_seq >= latest {
            return (latest, ReplayOutcome::Events(Vec::new()), rx);
        }

        let outcome = if let Some(oldest) = hist.front() {
            if since_seq.saturating_add(1) < oldest.seq {
                ReplayOutcome::Gap {
                    oldest_available_seq: oldest.seq,
                    latest_seq: latest,
                }
            } else {
                let missed: Vec<SeqEvent> = hist
                    .iter()
                    .filter(|e| e.seq > since_seq)
                    .cloned()
                    .collect();
                ReplayOutcome::Events(missed)
            }
        } else {
            ReplayOutcome::Events(Vec::new())
        };

        (latest, outcome, rx)
    }

    /// Atomically subscribe to live broadcasts AND compute any catch-up replay after `since_seq`.
    /// Callers should drain the returned `ReplayOutcome` first, then read from the `Receiver`
    /// while ignoring any `ev.seq <= last_delivered_seq` for seamless deduplication.
    pub fn subscribe_from(&self, since_seq: u64) -> (ReplayOutcome, broadcast::Receiver<SeqEvent>) {
        let (_latest, outcome, rx) = self.subscribe_from_snapshot(since_seq);
        (outcome, rx)
    }
}

impl EventSink for SeqEventBus {
    fn emit_json(&self, event: &str, payload: Value) {
        if is_high_frequency_bypass_event(event) {
            self.emit_bypass_without_return(event, payload);
            return;
        }
        let _ = self.publish(event, payload);
    }

    fn on_permission_resolved(&self, request_id: &str) {
        if let Ok(guard) = self.pending_approvals.read() {
            if let Some(registry) = guard.as_ref() {
                registry.resolve(request_id);
            }
        }
    }

    fn on_session_permissions_cleared(&self, session_id: &str) {
        if let Ok(guard) = self.pending_approvals.read() {
            if let Some(registry) = guard.as_ref() {
                registry.clear_session(session_id);
            }
        }
    }

    fn on_thread_permissions_cleared(&self, thread_id: &str) {
        if let Ok(guard) = self.pending_approvals.read() {
            if let Some(registry) = guard.as_ref() {
                registry.clear_thread(thread_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_seq_event_bus_catchup_and_replay_gap() {
        let bus = SeqEventBus::new(16);
        assert_eq!(bus.latest_seq(), 0);

        for i in 1..=5 {
            let ev = bus.publish("test:ev", json!({ "n": i }));
            assert_eq!(ev.seq, i);
        }
        assert_eq!(bus.latest_seq(), 5);

        // Catch-up from seq 2 -> returns 3, 4, 5
        let (outcome, _rx) = bus.subscribe_from(2);
        match outcome {
            ReplayOutcome::Events(evs) => {
                let seqs: Vec<u64> = evs.iter().map(|e| e.seq).collect();
                assert_eq!(seqs, vec![3, 4, 5]);
            }
            ReplayOutcome::Gap { .. } => panic!("expected clean catch-up"),
        }

        // Overfill buffer (capacity 16) so seq 1..=5 are evicted
        for i in 6..=25 {
            bus.publish("test:ev", json!({ "n": i }));
        }
        let (gap_outcome, _rx2) = bus.subscribe_from(2);
        match gap_outcome {
            ReplayOutcome::Gap {
                oldest_available_seq,
                latest_seq,
            } => {
                assert_eq!(oldest_available_seq, 10);
                assert_eq!(latest_seq, 25);
            }
            ReplayOutcome::Events(_) => panic!("expected ReplayGap after ring eviction"),
        }
    }

    #[test]
    fn test_seq_event_bus_physically_bypasses_pty_output_and_desktop_frames() {
        let bus = SeqEventBus::default_capacity();
        assert_eq!(bus.capacity(), 4096);

        let control_ev = bus.publish("acp:session_update", json!({ "threadId": "t-1", "delta": "hi" }));
        assert_eq!(control_ev.seq, 1);

        for i in 0..5000 {
            let pty_ev = bus.publish("pty:output", json!({ "sessionKey": "s1", "data": format!("line-{i}\n") }));
            assert_eq!(pty_ev.seq, 0);
            let frame_ev = bus.publish("mesh:desktop-frame", json!({ "seq": i }));
            assert_eq!(frame_ev.seq, 0);
        }

        assert_eq!(bus.latest_seq(), 1);
        assert_eq!(bus.history_len(), 1);
        assert_eq!(bus.oldest_available_seq(), Some(1));
    }
}

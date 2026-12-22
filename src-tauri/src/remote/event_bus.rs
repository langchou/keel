use crate::traits::EventSink;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::broadcast;

pub const DEFAULT_EVENT_HISTORY_CAPACITY: usize = 2048;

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
/// - Assigns a strictly monotonic `seq` to every kernel event.
/// - Retains a bounded ring buffer for fast `since_seq` mobile/desktop reconnect catch-up.
/// - Broadcasts live events to all subscribed remote QUIC clients.
/// - Optionally forwards every event to a local `EventSink` (e.g. `TauriEventSink` on desktop).
pub struct SeqEventBus {
    next_seq: AtomicU64,
    capacity: usize,
    history: RwLock<VecDeque<SeqEvent>>,
    tx: broadcast::Sender<SeqEvent>,
    local_forward: RwLock<Option<Arc<dyn EventSink>>>,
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

    pub fn latest_seq(&self) -> u64 {
        self.next_seq.load(Ordering::SeqCst).saturating_sub(1)
    }

    pub fn publish(&self, event: &str, payload: Value) -> SeqEvent {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        let entry = SeqEvent {
            seq,
            timestamp: chrono::Utc::now().to_rfc3339(),
            event: event.to_string(),
            payload: payload.clone(),
        };

        if let Ok(mut hist) = self.history.write() {
            if hist.len() >= self.capacity {
                hist.pop_front();
            }
            hist.push_back(entry.clone());
        }

        let _ = self.tx.send(entry.clone());

        if let Ok(guard) = self.local_forward.read() {
            if let Some(sink) = guard.as_ref() {
                sink.emit_json(event, payload);
            }
        }

        entry
    }

    /// Atomically subscribe to live broadcasts AND compute any catch-up replay after `since_seq`.
    /// Callers should drain the returned `ReplayOutcome` first, then read from the `Receiver`
    /// while ignoring any `ev.seq <= last_delivered_seq` for seamless deduplication.
    pub fn subscribe_from(&self, since_seq: u64) -> (ReplayOutcome, broadcast::Receiver<SeqEvent>) {
        // Subscribe BEFORE snapshotting history so zero events can slip in between.
        let rx = self.tx.subscribe();
        let latest = self.latest_seq();
        if latest == 0 || since_seq >= latest {
            return (ReplayOutcome::Events(Vec::new()), rx);
        }

        let outcome = if let Ok(hist) = self.history.read() {
            if let Some(oldest) = hist.front() {
                // If client wants events strictly older than what's still buffered (excluding fresh since_seq == 0 when buffer hasn't evicted)
                if since_seq + 1 < oldest.seq {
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
            }
        } else {
            ReplayOutcome::Events(Vec::new())
        };

        (outcome, rx)
    }
}

impl EventSink for SeqEventBus {
    fn emit_json(&self, event: &str, payload: Value) {
        let _ = self.publish(event, payload);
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
}

use crate::acp::client::{MidTurnSteerOutcome, CANCEL_GRACE_TIMEOUT};
use crate::acp::{ActiveThreadSessionContext, AcpRouter};
use crate::store::queue::{now_epoch_ms, QueueAdmitParams};
use crate::store::Store;
use crate::traits::{EventSink, StoreApi};
use crate::types::{
    AcpPromptRequest, AcpTurnFinishedEvent, AcpTurnStartedEvent, BatchBlockReason,
    EditLeaseResult, EnqueueThreadPromptRequest, EnqueueThreadPromptResponse, EngineId,
    ManageQueuedEditLeaseRequest, MoveQueuedMessageRequest, PromptAttachment,
    PromptDeliveryPreference, QueuePauseReason, QueuedDeliveryMode, QueuedMessageCard,
    QueuedMessageSource, QueuedMessageState, QueuedSendNowMode, SendAllQueuedRequest,
    SendAllQueuedResponse, SteeringCapability, StreamItem, ThreadQueuePause, ThreadQueueSnapshot,
    ThreadQueueStateRow, UpdateQueuedMessageRequest, UpdateQueuedMessageResponse,
};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

pub const MAX_IN_FLIGHT_STEERS: usize = 8;
pub const MAX_BATCH_TEXT_BYTES: usize = 256 * 1024; // 256 KB
pub const MAX_BATCH_ATTACHMENTS: usize = 16;

/// Runtime evaluation snapshot used by the 7-rule blocking selector (`select_next_card`).
#[derive(Debug, Clone)]
pub struct QueueSelectionContext {
    pub is_busy: bool,
    pub is_stopping: bool,
    pub active_turn_id: Option<String>,
    pub in_flight_steers: usize,
    pub has_pending_permissions: bool,
    pub has_pending_questions: bool,
    pub has_active_child_threads: bool,
    pub current_engine: Option<EngineId>,
    pub current_custom_agent_id: Option<String>,
    pub active_model: Option<String>,
    pub active_effort: Option<String>,
    pub has_pending_config_override: bool,
    pub steering_capability: SteeringCapability,
}

#[derive(Debug, Clone, Default)]
pub struct SelectionOutcome {
    pub next_card_id: Option<String>,
    pub editing_blocked_from_id: Option<String>,
}

/// Pure, deterministic 7-rule queue selection algorithm shared by the drainer and UI snapshots.
///
/// Priority order:
/// 1. Pending permissions or pending `structured_question_sets` -> block all
/// 2. In-flight backpressure (`!is_busy` with `dispatched` card, or `is_busy` with `in_flight_steers >= 8`, or stopping)
/// 3. Edit-lease head-of-line blocking (stop scanning at the first leased card; earlier cards remain eligible)
/// 4. Per-card isolation (skip `returned` / `hold_reason.is_some()` / non-`waiting` cards)
/// 5. Queue-level pauses (`stopped` allows `agent_wake`; `failed`/`cleared`/`restarted` freeze all `queued_seq <= pause_seq`)
/// 6. Active-turn busy routing (only eligible `steer` cards when `steering_capability != QueueOnly`)
/// 7. Cross-engine switch protection when active delegated child threads exist (allow `agent_wake` through)
pub fn select_next_card(
    cards: &[QueuedMessageCard],
    state: &ThreadQueueStateRow,
    ctx: &QueueSelectionContext,
) -> SelectionOutcome {
    let editing_blocked_from_id = cards
        .iter()
        .find(|c| c.editing_by.is_some())
        .map(|c| c.id.clone());

    // Rule 1: Pending permissions or structured questions block everything.
    if ctx.has_pending_permissions || ctx.has_pending_questions {
        return SelectionOutcome {
            next_card_id: None,
            editing_blocked_from_id,
        };
    }

    // Rule 2: Stopping or in-flight backpressure.
    if ctx.is_stopping {
        return SelectionOutcome {
            next_card_id: None,
            editing_blocked_from_id,
        };
    }
    let has_dispatched = cards.iter().any(|c| c.state == QueuedMessageState::Dispatched);
    if (!ctx.is_busy && has_dispatched)
        || (ctx.is_busy && ctx.in_flight_steers >= MAX_IN_FLIGHT_STEERS)
    {
        return SelectionOutcome {
            next_card_id: None,
            editing_blocked_from_id,
        };
    }

    let pause_active = state.pause_reason.is_some() && state.pause_seq > state.resumed_seq;
    let mut blocked_non_wake_after_switch = false;

    for card in cards {
        // Rule 3: Head-of-line edit-lease blocking — stop scanning immediately on any leased card.
        if card.editing_by.is_some() {
            break;
        }

        // Rule 4: Per-card isolation — skip non-waiting or held/returned cards so they don't stall later cards.
        if card.state != QueuedMessageState::Waiting || card.hold_reason.is_some() {
            continue;
        }

        // Rule 5: Queue-level pause boundary (`queued_seq <= pause_seq`).
        if pause_active && card.queued_seq <= state.pause_seq {
            match state.pause_reason {
                Some(QueuePauseReason::Stopped) => {
                    if card.source != QueuedMessageSource::AgentWake {
                        continue;
                    }
                }
                Some(
                    QueuePauseReason::Failed
                    | QueuePauseReason::Cleared
                    | QueuePauseReason::Restarted,
                ) => {
                    continue;
                }
                None => {}
            }
        }

        // Rule 6: Busy-turn routing — only eligible `steer` cards can run during an active turn.
        if ctx.is_busy {
            if !can_card_steer_active_turn(card, ctx) {
                continue;
            }
            return SelectionOutcome {
                next_card_id: Some(card.id.clone()),
                editing_blocked_from_id,
            };
        }

        // Rule 7: Cross-engine switch + active child thread protection.
        if blocked_non_wake_after_switch && card.source != QueuedMessageSource::AgentWake {
            continue;
        }
        if ctx.has_active_child_threads && is_cross_engine_switch(card, ctx) {
            blocked_non_wake_after_switch = true;
            continue;
        }

        return SelectionOutcome {
            next_card_id: Some(card.id.clone()),
            editing_blocked_from_id,
        };
    }

    SelectionOutcome {
        next_card_id: None,
        editing_blocked_from_id,
    }
}

pub fn is_cross_engine_switch(card: &QueuedMessageCard, ctx: &QueueSelectionContext) -> bool {
    if let Some(cur_engine) = ctx.current_engine {
        if card.engine != cur_engine {
            return true;
        }
    }
    card.custom_agent_id != ctx.current_custom_agent_id
}

/// Returns `true` iff a queued card explicitly specifies a model or effort override that
/// actually differs (case-insensitively after trimming) from the thread's currently active
/// model/effort configuration.
pub fn card_has_effective_config_change(
    card: &QueuedMessageCard,
    active_model: Option<&str>,
    active_effort: Option<&str>,
) -> bool {
    let clean_active_model = active_model.map(str::trim).filter(|s| !s.is_empty());
    let clean_active_effort = active_effort.map(str::trim).filter(|s| !s.is_empty());

    let card_model = card
        .model_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let card_effort = card
        .effort_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let model_differs = card_model.is_some_and(|m| {
        clean_active_model
            .map(|a| !a.eq_ignore_ascii_case(m))
            .unwrap_or(true)
    });
    let effort_differs = card_effort.is_some_and(|e| {
        clean_active_effort
            .map(|a| !a.eq_ignore_ascii_case(e))
            .unwrap_or(true)
    });

    model_differs || effort_differs
}

pub fn can_card_steer_active_turn(card: &QueuedMessageCard, ctx: &QueueSelectionContext) -> bool {
    // Hard invariant: firewall-tainted cards, background `AgentWake`, and external `Automation`
    // payloads must NEVER steer mid-turn into an active turn (prevents leaking tainted/extension
    // payloads into an untainted turn).
    if card.firewall_tainted
        || matches!(
            card.source,
            QueuedMessageSource::AgentWake | QueuedMessageSource::Automation
        )
    {
        return false;
    }
    if card.delivery_mode != QueuedDeliveryMode::Steer {
        return false;
    }
    if ctx.steering_capability == SteeringCapability::QueueOnly {
        return false;
    }
    if ctx.has_pending_config_override {
        return false;
    }
    if card.text.trim().starts_with('/') {
        return false;
    }
    if is_cross_engine_switch(card, ctx) {
        return false;
    }
    if card_has_effective_config_change(
        card,
        ctx.active_model.as_deref(),
        ctx.active_effort.as_deref(),
    ) {
        return false;
    }
    if let Some(ref target_turn) = card.steer_into_turn_id {
        if ctx.active_turn_id.as_deref() != Some(target_turn.as_str()) {
            return false;
        }
    }
    true
}

/// Evaluate the 10 structured `BatchBlockReason` checks for `Send all`.
/// Returns `None` if batch merge is currently permitted.
pub fn evaluate_batch_block(
    cards: &[QueuedMessageCard],
    ctx: &QueueSelectionContext,
) -> Option<BatchBlockReason> {
    let waiting: Vec<&QueuedMessageCard> = cards
        .iter()
        .filter(|c| c.state == QueuedMessageState::Waiting)
        .collect();
    if waiting.is_empty() {
        return None;
    }

    if ctx.is_stopping {
        return Some(BatchBlockReason::Stopping);
    }
    if ctx.is_busy || cards.iter().any(|c| c.state == QueuedMessageState::Dispatched) {
        return Some(BatchBlockReason::Working);
    }
    if ctx.has_pending_permissions || ctx.has_pending_questions {
        return Some(BatchBlockReason::Prompt);
    }
    if cards.iter().any(|c| c.editing_by.is_some()) {
        return Some(BatchBlockReason::Editing);
    }
    if cards
        .iter()
        .any(|c| c.hold_reason.is_some() || c.state == QueuedMessageState::Returned)
    {
        return Some(BatchBlockReason::Held);
    }
    if waiting
        .iter()
        .any(|c| c.source != QueuedMessageSource::User || c.firewall_tainted)
    {
        return Some(BatchBlockReason::Separate);
    }
    if waiting.iter().any(|c| c.text.trim().starts_with('/')) {
        return Some(BatchBlockReason::Command);
    }

    // Group consecutive runs by `(engine, custom_agent_id)` and check `Settings` & `Limits`.
    let mut run_start = 0usize;
    while run_start < waiting.len() {
        let first = waiting[run_start];
        let mut run_end = run_start + 1;
        while run_end < waiting.len()
            && waiting[run_end].engine == first.engine
            && waiting[run_end].custom_agent_id == first.custom_agent_id
        {
            run_end += 1;
        }
        let slice = &waiting[run_start..run_end];
        for c in &slice[1..] {
            if c.model_override != first.model_override
                || c.effort_override != first.effort_override
            {
                return Some(BatchBlockReason::Settings);
            }
        }
        let (merged_text, merged_atts) = merge_queued_run_payload(slice);
        if merged_text.len() > MAX_BATCH_TEXT_BYTES || merged_atts.len() > MAX_BATCH_ATTACHMENTS {
            return Some(BatchBlockReason::Limits);
        }
        run_start = run_end;
    }

    None
}

pub fn format_merged_run_text(cards: &[&QueuedMessageCard]) -> String {
    if cards.len() == 1 {
        return cards[0].text.clone();
    }
    let mut sections = Vec::with_capacity(cards.len());
    for (idx, card) in cards.iter().enumerate() {
        let body = card.text.trim();
        sections.push(format!("Queued #{}\n\n{}", idx + 1, body));
    }
    sections.join("\n\n---\n\n")
}

fn remap_plain_image_placeholders(
    segment: &str,
    remap: &std::collections::HashMap<u32, u32>,
    out: &mut String,
) {
    const PREFIX: &str = "[图片 #";
    let mut rest = segment;
    while let Some(pos) = rest.find(PREFIX) {
        out.push_str(&rest[..pos]);
        let after_prefix = &rest[pos + PREFIX.len()..];
        let digits_len = after_prefix
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits_len > 0 && after_prefix.as_bytes().get(digits_len) == Some(&b']') {
            let digits = &after_prefix[..digits_len];
            if !digits.starts_with('0') {
                if let Ok(old_idx) = digits.parse::<u32>() {
                    if let Some(&new_idx) = remap.get(&old_idx) {
                        out.push_str(&format!("[图片 #{new_idx}]"));
                        rest = &after_prefix[digits_len + 1..];
                        continue;
                    }
                }
            }
        }
        out.push_str(PREFIX);
        rest = after_prefix;
    }
    out.push_str(rest);
}

fn remap_image_placeholders_in_text(
    text: &str,
    remap: &std::collections::HashMap<u32, u32>,
) -> String {
    if remap.is_empty() || !text.contains("[图片 #") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(bt_pos) = rest.find('`') {
        remap_plain_image_placeholders(&rest[..bt_pos], remap, &mut out);
        let after_start = &rest[bt_pos..];
        let tick_len = after_start.bytes().take_while(|&b| b == b'`').count();
        let fence = &after_start[..tick_len];
        let body = &after_start[tick_len..];
        // Skip inline/fenced code spans verbatim so literal `` `[图片 #1]` `` is not rewritten.
        if let Some(close_pos) = body.find(fence) {
            let span_end = tick_len + close_pos + tick_len;
            out.push_str(&after_start[..span_end]);
            rest = &after_start[span_end..];
        } else {
            out.push_str(fence);
            rest = body;
        }
    }
    remap_plain_image_placeholders(rest, remap, &mut out);
    out
}

fn alloc_next_unused_image_index(used: &mut HashSet<u32>, hint: &mut u32) -> u32 {
    let mut candidate = hint.checked_add(1).filter(|&n| n >= 1).unwrap_or(1);
    while !used.insert(candidate) {
        candidate = candidate.checked_add(1).filter(|&n| n >= 1).unwrap_or(1);
    }
    *hint = candidate;
    candidate
}

pub fn merge_queued_run_payload(cards: &[&QueuedMessageCard]) -> (String, Vec<PromptAttachment>) {
    if cards.len() == 1 {
        return (cards[0].text.clone(), cards[0].attachments.clone());
    }
    let mut sections = Vec::with_capacity(cards.len());
    let mut merged_attachments: Vec<PromptAttachment> = Vec::new();
    let mut used_indices: HashSet<u32> = HashSet::new();
    let mut next_seq: u32 = 0;

    for (idx, card) in cards.iter().enumerate() {
        let resolved_indices = super::resolve_image_attachment_indices(&card.attachments);
        let mut remap: HashMap<u32, u32> = HashMap::new();
        for (att, resolved) in card.attachments.iter().zip(resolved_indices.iter()) {
            let mut cloned = att.clone();
            if cloned.kind == "image" {
                let old_idx = resolved.unwrap_or(1);
                let final_idx = if used_indices.insert(old_idx) {
                    next_seq = next_seq.max(old_idx);
                    old_idx
                } else {
                    let allocated = alloc_next_unused_image_index(&mut used_indices, &mut next_seq);
                    remap.insert(old_idx, allocated);
                    allocated
                };
                cloned.image_index = Some(final_idx);
            }
            merged_attachments.push(cloned);
        }
        let body = remap_image_placeholders_in_text(card.text.trim(), &remap);
        sections.push(format!("Queued #{}\n\n{}", idx + 1, body));
    }

    (sections.join("\n\n---\n\n"), merged_attachments)
}

/// Authoritative SQLite-backed per-thread prompt queue coordinator & single-drainer scheduler.
pub struct ThreadQueueCoordinator {
    store: Arc<Store>,
    acp: Arc<AcpRouter>,
    events: Arc<dyn EventSink>,
    mesh_runtime: Arc<tokio::sync::RwLock<Option<Arc<crate::remote::MeshRuntime>>>>,
    /// Guarantees at most one active drainer loop per `thread_id`.
    active_drainers: Arc<Mutex<HashSet<String>>>,
    /// Signals a running drainer to re-scan once more before exiting (zero missed wakes).
    pending_recheck: Arc<Mutex<HashSet<String>>>,
    /// Threads currently executing a Stop/Cancel transition (reference-counted so overlapping
    /// Stop / Interrupt-and-Send operations never prematurely clear each other).
    stopping_threads: Arc<Mutex<HashMap<String, usize>>>,
    /// Threads currently running a main turn (covers cold session startup & remote bots).
    in_flight_main_turns: Arc<Mutex<HashSet<String>>>,
    /// Dispatched card IDs that have already been handed off to `acp.send_prompt` / `steer_active_turn`.
    in_engine_cards: Arc<Mutex<HashSet<String>>>,
    /// Tracks active edit-lease wake timer deadlines per thread so we don't spam timers.
    scheduled_lease_wakes: Arc<Mutex<HashMap<String, i64>>>,
    /// Per-thread monotonic `batch_revision` watermark so out-of-order async snapshot emissions
    /// can never roll the frontend queue state backwards to a stale `waiting` revision.
    last_emitted_revision: Arc<std::sync::Mutex<HashMap<String, i64>>>,
}

impl ThreadQueueCoordinator {
    pub fn new(
        store: Arc<Store>,
        acp: Arc<AcpRouter>,
        events: Arc<dyn EventSink>,
    ) -> Arc<Self> {
        let coord = Arc::new(Self {
            store,
            acp,
            events,
            mesh_runtime: Arc::new(tokio::sync::RwLock::new(None)),
            active_drainers: Arc::new(Mutex::new(HashSet::new())),
            pending_recheck: Arc::new(Mutex::new(HashSet::new())),
            stopping_threads: Arc::new(Mutex::new(HashMap::new())),
            in_flight_main_turns: Arc::new(Mutex::new(HashSet::new())),
            in_engine_cards: Arc::new(Mutex::new(HashSet::new())),
            scheduled_lease_wakes: Arc::new(Mutex::new(HashMap::new())),
            last_emitted_revision: Arc::new(std::sync::Mutex::new(HashMap::new())),
        });

        // Reconcile any leftover dispatched/waiting cards from an unclean previous exit.
        if let Err(err) = coord.reconcile_on_startup() {
            tracing::warn!("ThreadQueueCoordinator startup reconciliation failed: {err}");
        }

        // Bind AcpRouter hooks (permission resolved, cancel recycle, `/clear` context reset)
        // using Weak references so there is zero reference-cycle leak.
        let wake_weak = Arc::downgrade(&coord);
        let clear_weak = Arc::downgrade(&coord);
        let acp_for_hooks = coord.acp.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                acp_for_hooks
                    .set_queue_wake_hook(Arc::new(move |tid: String| {
                        if let Some(c) = wake_weak.upgrade() {
                            c.schedule_drain(tid);
                        }
                    }))
                    .await;
                acp_for_hooks
                    .set_queue_clear_hook(Arc::new(move |tid: String| {
                        if let Some(c) = clear_weak.upgrade() {
                            tokio::spawn(async move {
                                let _ = c.pause_for_context_clear(&tid).await;
                            });
                        }
                    }))
                    .await;
            });
        }

        coord
    }

    async fn acquire_stopping_guard(&self, thread_id: &str) {
        let mut map = self.stopping_threads.lock().await;
        *map.entry(thread_id.to_string()).or_insert(0) += 1;
    }

    async fn release_stopping_guard(&self, thread_id: &str) {
        let mut map = self.stopping_threads.lock().await;
        if let Some(count) = map.get_mut(thread_id) {
            if *count <= 1 {
                map.remove(thread_id);
            } else {
                *count -= 1;
            }
        }
    }

    async fn is_thread_stopping(&self, thread_id: &str) -> bool {
        self.stopping_threads
            .lock()
            .await
            .get(thread_id)
            .copied()
            .unwrap_or(0)
            > 0
    }

    /// Attach `MeshRuntime` so remote shared-bot prompts also route cleanly through this queue.
    pub fn set_mesh_runtime(&self, mesh_runtime: Arc<crate::remote::MeshRuntime>) {
        if let Ok(mut guard) = self.mesh_runtime.try_write() {
            *guard = Some(mesh_runtime);
        } else {
            let slot = self.mesh_runtime.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    *slot.write().await = Some(mesh_runtime);
                });
            }
        }
    }

    /// Explicitly attach ACP hooks in async contexts (useful in tests created before runtime hooks run).
    pub async fn attach_acp_hooks(self: &Arc<Self>) {
        let wake_weak = Arc::downgrade(self);
        let clear_weak = Arc::downgrade(self);
        self.acp
            .set_queue_wake_hook(Arc::new(move |tid: String| {
                if let Some(c) = wake_weak.upgrade() {
                    c.schedule_drain(tid);
                }
            }))
            .await;
        self.acp
            .set_queue_clear_hook(Arc::new(move |tid: String| {
                if let Some(c) = clear_weak.upgrade() {
                    tokio::spawn(async move {
                        let _ = c.pause_for_context_clear(&tid).await;
                    });
                }
            }))
            .await;
    }

    pub fn reconcile_on_startup(&self) -> Result<Vec<String>> {
        self.store.queue_reconcile_on_startup()
    }

    pub async fn pause_for_context_clear(&self, thread_id: &str) -> Result<ThreadQueueSnapshot> {
        let raw = self.store.queue_load_raw(thread_id, now_epoch_ms())?;
        if raw.cards.iter().any(|c| c.state == QueuedMessageState::Waiting) {
            let _ = self.store.queue_set_pause(thread_id, QueuePauseReason::Cleared)?;
        }
        let snap = self.get_snapshot(thread_id).await?;
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    async fn build_selection_context(
        &self,
        thread_id: &str,
        fallback_engine_override: Option<EngineId>,
    ) -> (QueueSelectionContext, ActiveThreadSessionContext) {
        let thread = self.store.get_thread(thread_id).ok().flatten();
        let thread_agent_handle = thread
            .as_ref()
            .and_then(|t| t.delegated_agent_handle.as_deref());
        let fallback_engine = fallback_engine_override
            .or_else(|| thread.as_ref().and_then(|t| t.acp_engine))
            .or_else(|| {
                thread.as_ref().and_then(|t| {
                    t.stream.iter().rev().find_map(|item| match item {
                        StreamItem::Assistant { engine, .. } => Some(*engine),
                        _ => None,
                    })
                })
            });
        let session_ctx = self
            .acp
            .active_session_context_with_handle(thread_id, fallback_engine, thread_agent_handle)
            .await;
        let has_pending_permissions = self.acp.has_pending_permissions(thread_id).await;
        let has_pending_questions = self
            .store
            .queue_has_pending_questions(thread_id)
            .unwrap_or(false);
        let has_pending_config_override = self.acp.has_pending_config_overrides(thread_id).await;
        let has_active_child_threads = self
            .store
            .list_child_threads(thread_id)
            .unwrap_or_default()
            .iter()
            .any(|c| {
                matches!(
                    c.delegated_status.as_deref(),
                    Some("running") | Some("waiting_reply") | Some("pending")
                )
            });
        let is_stopping = self.is_thread_stopping(thread_id).await;
        let has_in_flight_main = self.in_flight_main_turns.lock().await.contains(thread_id);

        let sel_ctx = QueueSelectionContext {
            is_busy: session_ctx.is_busy || has_in_flight_main,
            is_stopping,
            active_turn_id: session_ctx.active_turn_id.clone(),
            in_flight_steers: session_ctx.in_flight_steers,
            has_pending_permissions,
            has_pending_questions,
            has_active_child_threads,
            current_engine: session_ctx.engine,
            current_custom_agent_id: session_ctx.custom_agent_id.clone(),
            active_model: session_ctx.active_model.clone(),
            active_effort: session_ctx.active_effort.clone(),
            has_pending_config_override,
            steering_capability: session_ctx.steering_capability,
        };
        (sel_ctx, session_ctx)
    }

    pub async fn get_snapshot(&self, thread_id: &str) -> Result<ThreadQueueSnapshot> {
        let now_ms = now_epoch_ms();
        let raw = self.store.queue_load_raw(thread_id, now_ms)?;
        let (sel_ctx, _session_ctx) = self.build_selection_context(thread_id, None).await;
        let selection = select_next_card(&raw.cards, &raw.state, &sel_ctx);
        let batch_block = evaluate_batch_block(&raw.cards, &sel_ctx);

        let queue_pause = if raw.state.pause_seq > raw.state.resumed_seq {
            raw.state.pause_reason.map(|reason| ThreadQueuePause {
                reason,
                pause_seq: raw.state.pause_seq,
                updated_at: raw.state.updated_at.clone(),
            })
        } else {
            None
        };

        Ok(ThreadQueueSnapshot {
            thread_id: thread_id.to_string(),
            cards: raw.cards,
            queue_pause,
            next_eligible_id: selection.next_card_id,
            blocked_by_interaction: sel_ctx.has_pending_permissions
                || sel_ctx.has_pending_questions,
            editing_blocked_from_id: selection.editing_blocked_from_id,
            batch_revision: raw.state.queue_seq,
            batch_block,
            steering_capability: sel_ctx.steering_capability,
            is_busy: sel_ctx.is_busy,
            active_turn_id: sel_ctx.active_turn_id,
            active_model: sel_ctx.active_model,
            active_effort: sel_ctx.active_effort,
        })
    }

    fn emit_snapshot(&self, snapshot: &ThreadQueueSnapshot) {
        {
            let mut guard = self
                .last_emitted_revision
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(&last_rev) = guard.get(&snapshot.thread_id) {
                if snapshot.batch_revision < last_rev {
                    return;
                }
            }
            guard.insert(snapshot.thread_id.clone(), snapshot.batch_revision);
        }
        self.events.emit_json(
            "acp:queue_updated",
            serde_json::to_value(snapshot).unwrap_or(Value::Null),
        );
    }

    /// Unified prompt admission endpoint (`enqueue_thread_prompt`).
    ///
    /// Performs two-phase atomic admission:
    /// - If idle, no pending interactions, no waiting cards ahead, no active pause/edit leases, and
    ///   not forced to queue -> marks `dispatched` in SQLite, persists `StreamItem::User`, spawns
    ///   execution in background, and returns immediately (`status = "dispatched"`).
    /// - If busy & `InterruptAndSend` -> promotes as head `waiting` card and triggers cancel + drain.
    /// - Otherwise inserts into `thread_queued_messages` as `waiting` (`queue` or `steer`) and
    ///   schedules the serialized drainer (`status = "queued"` or `"steered"`).
    pub async fn enqueue_prompt(
        self: &Arc<Self>,
        req: EnqueueThreadPromptRequest,
    ) -> Result<EnqueueThreadPromptResponse> {
        let thread_id = req.thread_id.trim().to_string();
        if thread_id.is_empty() {
            bail!("threadId 不能为空。");
        }
        if req.text.trim().is_empty() && req.attachments.is_empty() {
            bail!("消息内容与附件不能同时为空。");
        }

        let card_id = req
            .client_operation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("q-{}", uuid::Uuid::new_v4()));

        let settings = self.store.get_settings().unwrap_or_default();
        let (sel_ctx, _) = self
            .build_selection_context(&thread_id, Some(req.engine))
            .await;

        let effective_pref = if req.firewall_tainted
            || matches!(
                req.source,
                QueuedMessageSource::AgentWake | QueuedMessageSource::Automation
            )
        {
            // Background wake, external automation, and firewall-tainted turns run immediately
            // when idle or serialize in queue when busy; they must never steer mid-turn into an
            // active untainted turn.
            if sel_ctx.is_busy {
                PromptDeliveryPreference::QueueIfActive
            } else {
                PromptDeliveryPreference::Auto
            }
        } else {
            match req.delivery {
                PromptDeliveryPreference::Auto => {
                    if sel_ctx.is_busy {
                        if !settings.queue_follow_ups_while_busy
                            && sel_ctx.steering_capability != SteeringCapability::QueueOnly
                        {
                            PromptDeliveryPreference::SteerNow
                        } else {
                            PromptDeliveryPreference::QueueIfActive
                        }
                    } else {
                        PromptDeliveryPreference::Auto
                    }
                }
                other => other,
            }
        };

        let delivery_mode = if req.firewall_tainted
            || matches!(
                req.source,
                QueuedMessageSource::AgentWake | QueuedMessageSource::Automation
            )
        {
            QueuedDeliveryMode::Queue
        } else {
            match effective_pref {
                PromptDeliveryPreference::SteerNow => {
                    if sel_ctx.steering_capability != SteeringCapability::QueueOnly {
                        QueuedDeliveryMode::Steer
                    } else {
                        QueuedDeliveryMode::Queue
                    }
                }
                _ => QueuedDeliveryMode::Queue,
            }
        };

        let blocked_runtime = sel_ctx.is_busy
            || sel_ctx.is_stopping
            || sel_ctx.has_pending_permissions
            || sel_ctx.has_pending_questions
            || (sel_ctx.has_active_child_threads
                && (sel_ctx.current_engine.is_some_and(|e| e != req.engine)
                    || req.custom_agent_id != sel_ctx.current_custom_agent_id));

        let allow_immediate_dispatch = !blocked_runtime
            && !matches!(effective_pref, PromptDeliveryPreference::QueueIfActive);

        let implicit_resume_pause = req.source == QueuedMessageSource::User;
        let steer_into_turn_id = if delivery_mode == QueuedDeliveryMode::Steer {
            req.steer_into_turn_id
                .clone()
                .or_else(|| sel_ctx.active_turn_id.clone())
        } else {
            None
        };

        let admit = self.store.queue_admit_card(
            QueueAdmitParams {
                id: card_id,
                thread_id: thread_id.clone(),
                source: req.source,
                delivery_mode,
                engine: req.engine,
                custom_agent_id: req.custom_agent_id.clone(),
                mention: req.mention.clone(),
                cwd: req.cwd.clone(),
                agent_handle: req.agent_handle.clone(),
                model_override: req.model_override.clone(),
                effort_override: req.effort_override.clone(),
                skip_orchestration_hint: req.skip_orchestration_hint,
                text: req.text.clone(),
                attachments: req.attachments.clone(),
                steer_into_turn_id,
                allow_immediate_dispatch,
                implicit_resume_pause,
                firewall_tainted: req.firewall_tainted,
            },
            now_epoch_ms(),
        )?;

        if admit.deduplicated {
            let snap = self.get_snapshot(&thread_id).await?;
            return Ok(EnqueueThreadPromptResponse {
                status: if admit.dispatched_immediately {
                    "dispatched".to_string()
                } else {
                    "queued".to_string()
                },
                card: Some(admit.card),
                turn_id: snap.active_turn_id.clone(),
                user_item: None,
                snapshot: snap,
            });
        }

        if admit.dispatched_immediately {
            let turn_id = format!("turn-{}", uuid::Uuid::new_v4());
            let user_item = self.persist_user_stream_item_if_needed(&admit.card);
            let snap = self.get_snapshot(&thread_id).await?;
            self.emit_snapshot(&snap);
            self.spawn_main_turn_execution(admit.card.clone(), turn_id.clone(), user_item.clone());
            return Ok(EnqueueThreadPromptResponse {
                status: "dispatched".to_string(),
                card: Some(admit.card),
                turn_id: Some(turn_id),
                user_item,
                snapshot: snap,
            });
        }

        // Handle explicit `InterruptAndSend` when the thread is busy.
        if matches!(effective_pref, PromptDeliveryPreference::InterruptAndSend) && sel_ctx.is_busy {
            if sel_ctx.has_pending_permissions || sel_ctx.has_pending_questions {
                let snap = self.get_snapshot(&thread_id).await?;
                self.emit_snapshot(&snap);
                return Ok(EnqueueThreadPromptResponse {
                    status: "queued".to_string(),
                    card: Some(admit.card),
                    turn_id: None,
                    user_item: None,
                    snapshot: snap,
                });
            }
            // Acquire stopping guard BEFORE promoting to head so the background drainer cannot
            // race ahead and claim the newly promoted card before we cancel the previous turn.
            self.acquire_stopping_guard(&thread_id).await;
            let promoted = match self.store.queue_promote_card_to_head(
                &thread_id,
                &admit.card.id,
                QueuedDeliveryMode::Queue,
                None,
            ) {
                Ok(p) => p,
                Err(err) => {
                    self.release_stopping_guard(&thread_id).await;
                    return Err(err);
                }
            };
            let Some(promoted) = promoted else {
                self.release_stopping_guard(&thread_id).await;
                let snap = self.get_snapshot(&thread_id).await?;
                return Ok(EnqueueThreadPromptResponse {
                    status: "queued".to_string(),
                    card: Some(admit.card),
                    turn_id: None,
                    user_item: None,
                    snapshot: snap,
                });
            };
            self.trigger_interrupt_and_drain_holding_stop(thread_id.clone())
                .await?;
            let snap = self.get_snapshot(&thread_id).await?;
            self.emit_snapshot(&snap);
            return Ok(EnqueueThreadPromptResponse {
                status: "queued".to_string(),
                card: Some(promoted),
                turn_id: None,
                user_item: None,
                snapshot: snap,
            });
        }

        let status = if admit.card.delivery_mode == QueuedDeliveryMode::Steer && sel_ctx.is_busy {
            "steered".to_string()
        } else {
            "queued".to_string()
        };
        let snap = self.get_snapshot(&thread_id).await?;
        self.emit_snapshot(&snap);
        self.schedule_drain(thread_id);

        Ok(EnqueueThreadPromptResponse {
            status,
            card: Some(admit.card),
            turn_id: None,
            user_item: None,
            snapshot: snap,
        })
    }

    /// Trigger a single queued/returned card immediately (`steer` / `interrupt` / `send` / `retry`).
    pub async fn send_queued_message_now(
        self: &Arc<Self>,
        thread_id: &str,
        message_id: &str,
        mode: QueuedSendNowMode,
    ) -> Result<ThreadQueueSnapshot> {
        let now_ms = now_epoch_ms();
        let raw = self.store.queue_load_raw(thread_id, now_ms)?;
        let (sel_ctx, _) = self.build_selection_context(thread_id, None).await;

        if sel_ctx.has_pending_permissions || sel_ctx.has_pending_questions {
            bail!("当前有待处理的权限审批或提问，请先完成确认后再发送排队消息。");
        }

        let card = raw
            .cards
            .iter()
            .find(|c| c.id == message_id)
            .ok_or_else(|| anyhow!("未找到排队消息 '{message_id}'（可能已被发送或删除）。"))?
            .clone();

        if card.state == QueuedMessageState::Dispatched {
            let snap = self.get_snapshot(thread_id).await?;
            return Ok(snap);
        }

        if sel_ctx.is_busy {
            // Check whether lossless mid-turn steer is both requested/allowed and technically compatible.
            let mut probe_card = card.clone();
            probe_card.delivery_mode = QueuedDeliveryMode::Steer;
            probe_card.steer_into_turn_id = sel_ctx.active_turn_id.clone();

            let want_steer = matches!(mode, QueuedSendNowMode::Auto | QueuedSendNowMode::Steer)
                && can_card_steer_active_turn(&probe_card, &sel_ctx);

            if want_steer {
                let promoted = self.store.queue_promote_card_to_head(
                    thread_id,
                    message_id,
                    QueuedDeliveryMode::Steer,
                    sel_ctx.active_turn_id.clone(),
                )?;
                let snap = self.get_snapshot(thread_id).await?;
                if promoted.is_none() {
                    return Ok(snap);
                }
                self.emit_snapshot(&snap);
                self.schedule_drain(thread_id.to_string());
                return Ok(snap);
            }

            // Interrupt & send: acquire stopping guard BEFORE promoting so a naturally-finishing
            // Turn 1 cannot let the drainer claim `message_id` right before `cancel_thread_sessions`
            // runs (which would accidentally cancel the newly promoted card!).
            self.acquire_stopping_guard(thread_id).await;
            let promoted = match self.store.queue_promote_card_to_head(
                thread_id,
                message_id,
                QueuedDeliveryMode::Queue,
                None,
            ) {
                Ok(p) => p,
                Err(err) => {
                    self.release_stopping_guard(thread_id).await;
                    return Err(err);
                }
            };
            if promoted.is_none() {
                // Card was already claimed (`dispatched`) or withdrawn concurrently — release
                // stopping guard and NEVER interrupt the newly dispatched turn.
                self.release_stopping_guard(thread_id).await;
                let snap = self.get_snapshot(thread_id).await?;
                return Ok(snap);
            }
            self.trigger_interrupt_and_drain_holding_stop(thread_id.to_string())
                .await?;
            let snap = self.get_snapshot(thread_id).await?;
            self.emit_snapshot(&snap);
            return Ok(snap);
        }

        // Idle thread: promote card to head (bypasses any older pause_seq cleanly) and drain!
        let promoted = self.store.queue_promote_card_to_head(
            thread_id,
            message_id,
            QueuedDeliveryMode::Queue,
            None,
        )?;
        let snap = self.get_snapshot(thread_id).await?;
        if promoted.is_none() {
            return Ok(snap);
        }
        self.emit_snapshot(&snap);
        self.schedule_drain(thread_id.to_string());
        Ok(snap)
    }

    /// Merge all waiting user cards into one prompt (or cross-engine split runs) and dispatch immediately.
    pub async fn send_all_queued_messages(
        self: &Arc<Self>,
        req: SendAllQueuedRequest,
    ) -> Result<SendAllQueuedResponse> {
        let now_ms = now_epoch_ms();
        let raw = self.store.queue_load_raw(&req.thread_id, now_ms)?;
        let (sel_ctx, _) = self.build_selection_context(&req.thread_id, None).await;

        let all_waiting_cards: Vec<&QueuedMessageCard> = raw
            .cards
            .iter()
            .filter(|c| c.state == QueuedMessageState::Waiting)
            .collect();
        // Hard invariant (AC-2): `AgentWake` (and other non-User) cards must NEVER be merged into a
        // `QueuedMessageSource::User` prompt or persisted as `StreamItem::User`.
        if all_waiting_cards
            .iter()
            .any(|c| c.source != QueuedMessageSource::User)
        {
            let snap = self.get_snapshot(&req.thread_id).await?;
            return Ok(SendAllQueuedResponse {
                ok: false,
                block_reason: Some(BatchBlockReason::Separate),
                dispatched_card_id: None,
                split_card_ids: Vec::new(),
                snapshot: snap,
            });
        }
        let waiting_cards: Vec<&QueuedMessageCard> = all_waiting_cards
            .into_iter()
            .filter(|c| c.source == QueuedMessageSource::User)
            .collect();
        let waiting_ids: Vec<String> = waiting_cards.iter().map(|c| c.id.clone()).collect();

        if raw.state.queue_seq != req.expected_revision || waiting_ids != req.message_ids {
            let snap = self.get_snapshot(&req.thread_id).await?;
            return Ok(SendAllQueuedResponse {
                ok: false,
                block_reason: Some(BatchBlockReason::Changed),
                dispatched_card_id: None,
                split_card_ids: Vec::new(),
                snapshot: snap,
            });
        }

        if let Some(reason) = evaluate_batch_block(&raw.cards, &sel_ctx) {
            let snap = self.get_snapshot(&req.thread_id).await?;
            return Ok(SendAllQueuedResponse {
                ok: false,
                block_reason: Some(reason),
                dispatched_card_id: None,
                split_card_ids: Vec::new(),
                snapshot: snap,
            });
        }

        if waiting_cards.is_empty() {
            let snap = self.get_snapshot(&req.thread_id).await?;
            return Ok(SendAllQueuedResponse {
                ok: false,
                block_reason: Some(BatchBlockReason::Changed),
                dispatched_card_id: None,
                split_card_ids: Vec::new(),
                snapshot: snap,
            });
        }

        // Partition waiting cards into consecutive runs sharing `(engine, custom_agent_id)`.
        let batch_id = format!("batch-{}", uuid::Uuid::new_v4());
        let mut runs: Vec<Vec<&QueuedMessageCard>> = Vec::new();
        for card in &waiting_cards {
            if let Some(last_run) = runs.last_mut() {
                let head = last_run[0];
                if head.engine == card.engine && head.custom_agent_id == card.custom_agent_id {
                    last_run.push(*card);
                    continue;
                }
            }
            runs.push(vec![*card]);
        }

        let build_run_params = |run: &[&QueuedMessageCard], id: String| -> QueueAdmitParams {
            let head = run[0];
            let (merged_text, merged_attachments) = merge_queued_run_payload(run);
            QueueAdmitParams {
                id,
                thread_id: req.thread_id.clone(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: head.engine,
                custom_agent_id: head.custom_agent_id.clone(),
                mention: head.mention.clone(),
                cwd: head.cwd.clone(),
                agent_handle: head.agent_handle.clone(),
                model_override: head.model_override.clone(),
                effort_override: head.effort_override.clone(),
                skip_orchestration_hint: head.skip_orchestration_hint,
                text: merged_text,
                attachments: merged_attachments,
                steer_into_turn_id: None,
                allow_immediate_dispatch: false,
                implicit_resume_pause: true,
                firewall_tainted: run.iter().any(|c| c.firewall_tainted),
            }
        };

        let first_params = build_run_params(&runs[0], batch_id.clone());
        let mut split_params: Vec<QueueAdmitParams> = Vec::new();
        let mut split_ids: Vec<String> = Vec::new();
        for (idx, run) in runs.iter().enumerate().skip(1) {
            let split_id = format!("{batch_id}:split:{idx}");
            split_ids.push(split_id.clone());
            split_params.push(build_run_params(run, split_id));
        }

        match self.store.queue_commit_batch_send(
            &req.thread_id,
            req.expected_revision,
            &req.message_ids,
            &first_params,
            &split_params,
            now_epoch_ms(),
        )? {
            Ok(dispatched_card) => {
                let turn_id = format!("turn-{}", uuid::Uuid::new_v4());
                let user_item = self.persist_user_stream_item_if_needed(&dispatched_card);
                let snap = self.get_snapshot(&req.thread_id).await?;
                self.emit_snapshot(&snap);
                self.spawn_main_turn_execution(dispatched_card.clone(), turn_id, user_item);
                Ok(SendAllQueuedResponse {
                    ok: true,
                    block_reason: None,
                    dispatched_card_id: Some(dispatched_card.id),
                    split_card_ids: split_ids,
                    snapshot: snap,
                })
            }
            Err(block_reason) => {
                let snap = self.get_snapshot(&req.thread_id).await?;
                Ok(SendAllQueuedResponse {
                    ok: false,
                    block_reason: Some(block_reason),
                    dispatched_card_id: None,
                    split_card_ids: Vec::new(),
                    snapshot: snap,
                })
            }
        }
    }

    /// Manual user Stop (`cancel_acp_thread`):
    /// 1. Atomically set `pause_reason = 'stopped'`, downgrade waiting `steer` -> `queue`, and
    ///    return any not-yet-handed `dispatched` cards.
    /// 2. Emit `acp:queue_updated`.
    /// 3. Cancel active ACP sessions (with 4s unresponsive recycle watchdog).
    pub async fn handle_thread_stop(&self, thread_id: &str) -> Result<bool> {
        self.acquire_stopping_guard(thread_id).await;

        let handed_snapshot = self.in_engine_cards.lock().await.clone();
        if let Err(err) = self.store.queue_pause_on_stop(thread_id, &handed_snapshot) {
            self.release_stopping_guard(thread_id).await;
            return Err(err);
        }

        if let Ok(snap) = self.get_snapshot(thread_id).await {
            self.emit_snapshot(&snap);
        }

        let remote_cancelled = if let Some(mesh) = self.mesh_runtime.read().await.clone() {
            mesh.cancel_remote_bot_thread(thread_id).await.unwrap_or(false)
        } else {
            false
        };
        let cancel_res = self.acp.cancel_thread_sessions(thread_id).await;

        self.release_stopping_guard(thread_id).await;
        if let Ok(snap) = self.get_snapshot(thread_id).await {
            self.emit_snapshot(&snap);
        }

        cancel_res.map(|local| local || remote_cancelled)
    }

    pub async fn resume_thread_queue(
        self: &Arc<Self>,
        thread_id: &str,
    ) -> Result<ThreadQueueSnapshot> {
        let _ = self.store.queue_resume(thread_id)?;
        let snap = self.get_snapshot(thread_id).await?;
        self.emit_snapshot(&snap);
        self.schedule_drain(thread_id.to_string());
        Ok(snap)
    }

    pub async fn clear_thread_queue(&self, thread_id: &str) -> Result<ThreadQueueSnapshot> {
        let _ = self.store.queue_clear_waiting(thread_id)?;
        let snap = self.get_snapshot(thread_id).await?;
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub async fn delete_queued_message(
        self: &Arc<Self>,
        thread_id: &str,
        message_id: &str,
    ) -> Result<ThreadQueueSnapshot> {
        let _ = self.store.queue_withdraw_message(thread_id, message_id)?;
        let snap = self.get_snapshot(thread_id).await?;
        self.emit_snapshot(&snap);
        self.schedule_drain(thread_id.to_string());
        Ok(snap)
    }

    pub async fn move_queued_message(
        self: &Arc<Self>,
        req: MoveQueuedMessageRequest,
    ) -> Result<ThreadQueueSnapshot> {
        let _ = self.store.queue_move_message(&req)?;
        let snap = self.get_snapshot(&req.thread_id).await?;
        self.emit_snapshot(&snap);
        self.schedule_drain(req.thread_id);
        Ok(snap)
    }

    pub async fn update_queued_message(
        self: &Arc<Self>,
        req: UpdateQueuedMessageRequest,
    ) -> Result<UpdateQueuedMessageResponse> {
        let (updated, conflict_reason, card) =
            self.store.queue_update_message(&req, now_epoch_ms())?;
        let snap = self.get_snapshot(&req.thread_id).await?;
        self.emit_snapshot(&snap);
        if updated {
            self.schedule_drain(req.thread_id);
        }
        Ok(UpdateQueuedMessageResponse {
            updated,
            conflict_reason,
            card,
            snapshot: snap,
        })
    }

    pub async fn manage_edit_lease(
        self: &Arc<Self>,
        req: ManageQueuedEditLeaseRequest,
    ) -> Result<EditLeaseResult> {
        let (ok, reason, expires_at_ms) =
            self.store.queue_manage_edit_lease(&req, now_epoch_ms())?;
        let snap = self.get_snapshot(&req.thread_id).await?;
        self.emit_snapshot(&snap);

        if let Some(exp) = expires_at_ms {
            self.schedule_lease_expiry_wake(&req.thread_id, exp).await;
        } else {
            // Lease released -> immediately try draining newly unblocked cards.
            self.schedule_drain(req.thread_id);
        }

        Ok(EditLeaseResult {
            ok,
            reason,
            expires_at_ms,
            snapshot: snap,
        })
    }

    async fn schedule_lease_expiry_wake(self: &Arc<Self>, thread_id: &str, expires_at_ms: i64) {
        let should_spawn = {
            let mut map = self.scheduled_lease_wakes.lock().await;
            match map.get(thread_id) {
                Some(&existing) if existing <= expires_at_ms && existing > now_epoch_ms() => false,
                _ => {
                    map.insert(thread_id.to_string(), expires_at_ms);
                    true
                }
            }
        };
        if !should_spawn {
            return;
        }

        let coord = self.clone();
        let tid = thread_id.to_string();
        tokio::spawn(async move {
            let wait_ms = (expires_at_ms - now_epoch_ms()).max(0) as u64 + 35;
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
            {
                let mut map = coord.scheduled_lease_wakes.lock().await;
                if map.get(&tid).copied() == Some(expires_at_ms) {
                    map.remove(&tid);
                }
            }
            if let Ok(snap) = coord.get_snapshot(&tid).await {
                coord.emit_snapshot(&snap);
            }
            coord.schedule_drain(tid);
        });
    }

    async fn trigger_interrupt_and_drain(self: &Arc<Self>, thread_id: String) -> Result<()> {
        self.acquire_stopping_guard(&thread_id).await;
        self.trigger_interrupt_and_drain_holding_stop(thread_id)
            .await
    }

    async fn trigger_interrupt_and_drain_holding_stop(
        self: &Arc<Self>,
        thread_id: String,
    ) -> Result<()> {
        if let Some(mesh) = self.mesh_runtime.read().await.clone() {
            let _ = mesh.cancel_remote_bot_thread(&thread_id).await;
        }

        // Send cancel ONCE and capture the exact active turn generations being cancelled
        // so the background wait NEVER double-cancels a subsequently started turn.
        let targets = match self
            .acp
            .cancel_thread_sessions_with_targets(&thread_id)
            .await
        {
            Ok((_, targets)) => targets,
            Err(err) => {
                self.release_stopping_guard(&thread_id).await;
                return Err(err);
            }
        };

        let coord = self.clone();
        tokio::spawn(async move {
            let _ = coord
                .acp
                .wait_for_cancelled_targets(targets, CANCEL_GRACE_TIMEOUT)
                .await;
            coord.release_stopping_guard(&thread_id).await;
            if let Ok(snap) = coord.get_snapshot(&thread_id).await {
                coord.emit_snapshot(&snap);
            }
            coord.schedule_drain(thread_id);
        });
        Ok(())
    }

    /// Schedule the serialized single-drainer loop for `thread_id`.
    /// Safe to call from any event hook or command; guarantees zero TOCTOU missed wakes.
    pub fn schedule_drain(self: &Arc<Self>, thread_id: String) {
        let coord = self.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let should_spawn = {
                    let mut drainers = coord.active_drainers.lock().await;
                    if drainers.contains(&thread_id) {
                        coord.pending_recheck.lock().await.insert(thread_id.clone());
                        false
                    } else {
                        drainers.insert(thread_id.clone());
                        true
                    }
                };
                if should_spawn {
                    coord.drain_loop(thread_id).await;
                }
            });
        }
    }

    async fn drain_loop(self: Arc<Self>, thread_id: String) {
        loop {
            let _ = self.pending_recheck.lock().await.remove(&thread_id);

            let now_ms = now_epoch_ms();
            let raw = match self.store.queue_load_raw(&thread_id, now_ms) {
                Ok(r) => r,
                Err(err) => {
                    tracing::warn!(thread_id = %thread_id, "Queue load failed in drainer: {err}");
                    break;
                }
            };

            let (sel_ctx, _) = self.build_selection_context(&thread_id, None).await;
            let selection = select_next_card(&raw.cards, &raw.state, &sel_ctx);

            // If an edit lease is blocking cards, ensure we wake when it expires.
            if selection.editing_blocked_from_id.is_some() {
                if let Ok(Some(next_exp)) = self.store.queue_next_lease_expiry_ms(&thread_id, now_ms)
                {
                    self.schedule_lease_expiry_wake(&thread_id, next_exp).await;
                }
            }

            if let Some(card_id) = selection.next_card_id {
                match self.store.queue_claim_card(&thread_id, &card_id, now_epoch_ms()) {
                    Ok(Some(claimed)) => {
                        if let Ok(snap) = self.get_snapshot(&thread_id).await {
                            self.emit_snapshot(&snap);
                        }
                        if sel_ctx.is_busy && can_card_steer_active_turn(&claimed, &sel_ctx) {
                            let turn_id = sel_ctx
                                .active_turn_id
                                .clone()
                                .unwrap_or_else(|| format!("steer-{}", uuid::Uuid::new_v4()));
                            let user_item = self.persist_user_stream_item_if_needed(&claimed);
                            self.spawn_steer_execution(claimed, turn_id, user_item);
                            // Allow multiple steers (up to MAX_IN_FLIGHT_STEERS) to evaluate next loop.
                            if self.pending_recheck.lock().await.contains(&thread_id) {
                                continue;
                            }
                        } else {
                            let turn_id = format!("turn-{}", uuid::Uuid::new_v4());
                            let user_item = self.persist_user_stream_item_if_needed(&claimed);
                            self.spawn_main_turn_execution(claimed, turn_id, user_item);
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!(
                            thread_id = %thread_id,
                            card_id = %card_id,
                            "Failed to claim queued card: {err}"
                        );
                    }
                }
            }

            // Atomically check whether another wake arrived while we were inspecting/claiming.
            let should_continue = {
                let mut recheck = self.pending_recheck.lock().await;
                if recheck.remove(&thread_id) {
                    true
                } else {
                    self.active_drainers.lock().await.remove(&thread_id);
                    false
                }
            };
            if !should_continue {
                return;
            }
        }

        self.active_drainers.lock().await.remove(&thread_id);
    }

    fn persist_user_stream_item_if_needed(&self, card: &QueuedMessageCard) -> Option<StreamItem> {
        if card.source == QueuedMessageSource::AgentWake {
            return None;
        }
        let is_ephemeral = card.thread_id.starts_with("side:")
            || card.thread_id.contains("::swarm::")
            || card.thread_id.starts_with("review::")
            || card.thread_id.starts_with("titlegen::");
        let item_id = format!("u-{}", card.id);
        if !is_ephemeral {
            if let Ok(Some(thread)) = self.store.get_thread(&card.thread_id) {
                if let Some(existing) = thread.stream.iter().find(|s| match s {
                    StreamItem::User { id, .. } => id == &item_id,
                    _ => false,
                }) {
                    return Some(existing.clone());
                }
            }
        }
        let item = StreamItem::User {
            id: item_id,
            time: chrono::Local::now().format("%H:%M").to_string(),
            text: card.text.clone(),
            mention: card.mention.clone(),
            attachments: card.attachments.clone(),
        };
        if !is_ephemeral {
            if let Err(err) = self.store.append_stream_item(&card.thread_id, item.clone()) {
                tracing::debug!(
                    thread_id = %card.thread_id,
                    "Skipped persisting queued user stream item: {err}"
                );
            }
        }
        Some(item)
    }

    fn spawn_main_turn_execution(
        self: &Arc<Self>,
        card: QueuedMessageCard,
        turn_id: String,
        user_item: Option<StreamItem>,
    ) {
        let coord = self.clone();
        tokio::spawn(async move {
            coord.execute_main_turn(card, turn_id, user_item).await;
        });
    }

    async fn execute_main_turn(
        self: Arc<Self>,
        card: QueuedMessageCard,
        turn_id: String,
        user_item: Option<StreamItem>,
    ) {
        let thread_id = card.thread_id.clone();
        let card_id = card.id.clone();

        // Check if Stop already returned this card before engine handoff!
        {
            if let Ok(raw) = self.store.queue_load_raw(&thread_id, now_epoch_ms()) {
                let still_dispatched = raw
                    .cards
                    .iter()
                    .any(|c| c.id == card_id && c.state == QueuedMessageState::Dispatched);
                if !still_dispatched {
                    return;
                }
            }
        }

        self.in_flight_main_turns
            .lock()
            .await
            .insert(thread_id.clone());
        self.in_engine_cards.lock().await.insert(card_id.clone());

        self.events.emit_json(
            "acp:turn_started",
            serde_json::to_value(AcpTurnStartedEvent {
                thread_id: thread_id.clone(),
                turn_id: turn_id.clone(),
                card_id: Some(card_id.clone()),
                engine: card.engine,
                custom_agent_id: card.custom_agent_id.clone(),
                source: card.source,
                user_item,
                is_steer: false,
            })
            .unwrap_or(Value::Null),
        );

        let prompt_req = AcpPromptRequest {
            thread_id: thread_id.clone(),
            engine: card.engine,
            text: card.text.clone(),
            mention: card.mention.clone(),
            cwd: card.cwd.clone(),
            agent_handle: card.agent_handle.clone(),
            custom_agent_id: card.custom_agent_id.clone(),
            attachments: card.attachments.clone(),
            model_override: card.model_override.clone(),
            effort_override: card.effort_override.clone(),
            skip_orchestration_hint: card.skip_orchestration_hint
                || card.source == QueuedMessageSource::AgentWake,
        };

        struct ActiveTurnFirewallTaintGuard {
            store: Arc<Store>,
            thread_id: String,
        }
        impl Drop for ActiveTurnFirewallTaintGuard {
            fn drop(&mut self) {
                let _ = self
                    .store
                    .set_thread_active_turn_firewall_tainted(&self.thread_id, false);
            }
        }

        let (active_taint_guard, taint_setup_err) = if card.firewall_tainted {
            match self
                .store
                .set_thread_active_turn_firewall_tainted(&thread_id, true)
            {
                Ok(()) => (
                    Some(ActiveTurnFirewallTaintGuard {
                        store: self.store.clone(),
                        thread_id: thread_id.clone(),
                    }),
                    None,
                ),
                Err(err) => (
                    None,
                    Some(anyhow::anyhow!(
                        "firewall taint guard arm failed (fail-closed): {err}"
                    )),
                ),
            }
        } else {
            (None, None)
        };

        let result = if let Some(err) = taint_setup_err {
            Err(err)
        } else if let Some(mesh) = self.mesh_runtime.read().await.clone() {
            if let Some(remote_bot) = mesh.resolve_remote_bot_for_prompt(&prompt_req) {
                mesh.send_remote_bot_prompt(prompt_req, remote_bot).await
            } else {
                self.acp.send_prompt(prompt_req).await
            }
        } else {
            self.acp.send_prompt(prompt_req).await
        };
        drop(active_taint_guard);
        self.in_engine_cards.lock().await.remove(&card_id);
        self.in_flight_main_turns.lock().await.remove(&thread_id);

        match result {
            Ok(resp) => {
                let was_cancelled = resp.cancelled
                    || match &resp.assistant_item {
                        StreamItem::Assistant { text, .. } => {
                            let t = text.trim();
                            t == "(已取消当前生成)" || t == "(已停止当前生成)"
                        }
                        _ => false,
                    };
                let has_visible_assistant_content = match &resp.assistant_item {
                    StreamItem::Assistant {
                        text,
                        thought,
                        tool_calls,
                        artifact_id,
                        artifact_ids,
                        memory_refs,
                        memory_write,
                        ..
                    } => {
                        let clean_text = crate::acp::sanitize::sanitize_assistant_text(text);
                        !clean_text.trim().is_empty()
                            || thought.as_deref().is_some_and(|s| !s.trim().is_empty())
                            || tool_calls.as_ref().is_some_and(|v| !v.is_empty())
                            || artifact_id.as_deref().is_some_and(|s| !s.trim().is_empty())
                            || artifact_ids.as_ref().is_some_and(|v| !v.is_empty())
                            || memory_refs.as_ref().is_some_and(|v| !v.is_empty())
                            || memory_write.as_ref().is_some_and(|m| !m.undone)
                    }
                    _ => true,
                };
                let _ = self.store.queue_complete_card(&thread_id, &card_id);

                if card.source == QueuedMessageSource::AgentWake
                    && !was_cancelled
                    && has_visible_assistant_content
                {
                    self.events.emit_json(
                        "swarm:stream_item",
                        json!({
                            "threadId": thread_id,
                            "item": resp.assistant_item,
                        }),
                    );
                }

                self.events.emit_json(
                    "acp:turn_finished",
                    serde_json::to_value(AcpTurnFinishedEvent {
                        thread_id: thread_id.clone(),
                        turn_id: resp.turn_id,
                        card_id: Some(card_id),
                        engine: card.engine,
                        session_id: Some(resp.session_id),
                        acp_session_id: resp.acp_session_id,
                        assistant_item: Some(resp.assistant_item),
                        cancelled: was_cancelled,
                        error: None,
                        is_steer: false,
                    })
                    .unwrap_or(Value::Null),
                );
            }
            Err(err) => {
                let err_msg = err.to_string();
                let is_stopped = self.acp.is_thread_cancelled(&thread_id).await
                    || self.is_thread_stopping(&thread_id).await;

                if is_stopped {
                    let _ = self.store.queue_complete_card(&thread_id, &card_id);
                } else {
                    // Return the failing card with inline reason AND pause subsequent waiting cards
                    // (`pause_reason = 'failed'`) so the user can inspect before continuing.
                    let _ = self.store.queue_return_card(
                        &thread_id,
                        &card_id,
                        Some("send_failed"),
                        &err_msg,
                        true,
                    );
                }

                self.events.emit_json(
                    "acp:turn_finished",
                    serde_json::to_value(AcpTurnFinishedEvent {
                        thread_id: thread_id.clone(),
                        turn_id,
                        card_id: Some(card_id),
                        engine: card.engine,
                        session_id: None,
                        acp_session_id: None,
                        assistant_item: None,
                        cancelled: is_stopped,
                        error: if is_stopped { None } else { Some(err_msg) },
                        is_steer: false,
                    })
                    .unwrap_or(Value::Null),
                );
            }
        }

        if let Ok(snap) = self.get_snapshot(&thread_id).await {
            self.emit_snapshot(&snap);
        }
        self.schedule_drain(thread_id);
    }

    fn spawn_steer_execution(
        self: &Arc<Self>,
        card: QueuedMessageCard,
        turn_id: String,
        user_item: Option<StreamItem>,
    ) {
        let coord = self.clone();
        tokio::spawn(async move {
            coord.execute_mid_turn_steer(card, turn_id, user_item).await;
        });
    }

    async fn execute_mid_turn_steer(
        self: Arc<Self>,
        card: QueuedMessageCard,
        turn_id: String,
        user_item: Option<StreamItem>,
    ) {
        let thread_id = card.thread_id.clone();
        let card_id = card.id.clone();
        self.in_engine_cards.lock().await.insert(card_id.clone());

        self.events.emit_json(
            "acp:turn_started",
            serde_json::to_value(AcpTurnStartedEvent {
                thread_id: thread_id.clone(),
                turn_id: turn_id.clone(),
                card_id: Some(card_id.clone()),
                engine: card.engine,
                custom_agent_id: card.custom_agent_id.clone(),
                source: card.source,
                user_item: user_item.clone(),
                is_steer: true,
            })
            .unwrap_or(Value::Null),
        );

        let steer_res = self
            .acp
            .steer_active_turn(&thread_id, &card_id, &card.text, &card.attachments)
            .await;

        self.in_engine_cards.lock().await.remove(&card_id);

        match steer_res {
            Ok(MidTurnSteerOutcome::Injected) => {
                let _ = self.store.queue_complete_card(&thread_id, &card_id);
                self.events.emit_json(
                    "acp:turn_finished",
                    serde_json::to_value(AcpTurnFinishedEvent {
                        thread_id: thread_id.clone(),
                        turn_id,
                        card_id: Some(card_id),
                        engine: card.engine,
                        session_id: None,
                        acp_session_id: None,
                        assistant_item: None,
                        cancelled: false,
                        error: None,
                        is_steer: true,
                    })
                    .unwrap_or(Value::Null),
                );
                if let Ok(snap) = self.get_snapshot(&thread_id).await {
                    self.emit_snapshot(&snap);
                }
                self.schedule_drain(thread_id);
            }
            Ok(MidTurnSteerOutcome::PromptRequired) => {
                // Active turn already exited cleanly after `promptRequired` -> run as main turn!
                // Note: user_item was already persisted once, so pass `None` to avoid duplicate bubble.
                self.execute_main_turn(card, format!("turn-{}", uuid::Uuid::new_v4()), None)
                    .await;
            }
            Ok(MidTurnSteerOutcome::FallbackCancel) => {
                // Fallback to cancel + new turn: promote back to head as `queue` and trigger interrupt!
                let _ = self.store.queue_return_card(
                    &thread_id,
                    &card_id,
                    None,
                    "正在中断当前轮并重发",
                    false,
                );
                let _ = self.store.queue_promote_card_to_head(
                    &thread_id,
                    &card_id,
                    QueuedDeliveryMode::Queue,
                    None,
                );
                if let Ok(snap) = self.get_snapshot(&thread_id).await {
                    self.emit_snapshot(&snap);
                }
                let _ = self.trigger_interrupt_and_drain(thread_id).await;
            }
            Err(err) => {
                let err_msg = err.to_string();
                let is_stopped = self.acp.is_thread_cancelled(&thread_id).await
                    || self.is_thread_stopping(&thread_id).await;
                if is_stopped {
                    let _ = self.store.queue_complete_card(&thread_id, &card_id);
                } else {
                    let _ = self.store.queue_return_card(
                        &thread_id,
                        &card_id,
                        Some("send_failed"),
                        &err_msg,
                        false,
                    );
                }
                self.events.emit_json(
                    "acp:turn_finished",
                    serde_json::to_value(AcpTurnFinishedEvent {
                        thread_id: thread_id.clone(),
                        turn_id,
                        card_id: Some(card_id),
                        engine: card.engine,
                        session_id: None,
                        acp_session_id: None,
                        assistant_item: None,
                        cancelled: is_stopped,
                        error: if is_stopped { None } else { Some(err_msg) },
                        is_steer: true,
                    })
                    .unwrap_or(Value::Null),
                );
                if let Ok(snap) = self.get_snapshot(&thread_id).await {
                    self.emit_snapshot(&snap);
                }
                if is_stopped {
                    self.schedule_drain(thread_id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::client::{AcpLaunchConfig, AcpStdioClient, MidTurnSteerOutcome};
    use crate::acp::protocol::parse_initialize_result;
    use crate::store::queue::{
        compute_body_fingerprint, now_epoch_ms, QueueAdmitParams, QUEUE_NON_USER_MAX_BYTES,
    };
    use crate::store::Store;
    use crate::traits::EventSink;
    use crate::types::{
        AcpEngineOverride, EditLeaseAction, ManageQueuedEditLeaseRequest, MoveQueuedMessageRequest,
        ProjectRun, PromptAttachment, SteerStatusPhase, UpdateQueuedMessageRequest,
        UpsertSharedBotRequest,
    };
    use serde_json::json;
    use std::sync::Mutex as StdMutex;
    use tempfile::TempDir;

    struct RecordingEventSink {
        events: StdMutex<Vec<(String, Value)>>,
    }

    impl RecordingEventSink {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                events: StdMutex::new(Vec::new()),
            })
        }

        fn events_named(&self, name: &str) -> Vec<Value> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
                .collect()
        }
    }

    impl EventSink for RecordingEventSink {
        fn emit_json(&self, event: &str, payload: Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }
    }

    fn make_card(id: &str, pos: i64, seq: i64) -> QueuedMessageCard {
        QueuedMessageCard {
            id: id.to_string(),
            thread_id: "t-1".to_string(),
            position: pos,
            source: QueuedMessageSource::User,
            delivery_mode: QueuedDeliveryMode::Queue,
            state: QueuedMessageState::Waiting,
            hold_reason: None,
            returned_reason: None,
            engine: EngineId::Agy,
            custom_agent_id: None,
            mention: None,
            cwd: None,
            agent_handle: None,
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
            text: format!("msg {id}"),
            attachments: Vec::new(),
            body_fingerprint: compute_body_fingerprint(&format!("msg {id}"), &[], None),
            steer_into_turn_id: None,
            queued_seq: seq,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            firewall_tainted: false,
            editing_by: None,
            edit_lease_expires_at_ms: None,
        }
    }

    fn base_state(seq: i64) -> ThreadQueueStateRow {
        ThreadQueueStateRow {
            thread_id: "t-1".to_string(),
            queue_seq: seq,
            pause_reason: None,
            pause_seq: 0,
            resumed_seq: 0,
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn base_ctx() -> QueueSelectionContext {
        QueueSelectionContext {
            is_busy: false,
            is_stopping: false,
            active_turn_id: None,
            in_flight_steers: 0,
            has_pending_permissions: false,
            has_pending_questions: false,
            has_active_child_threads: false,
            current_engine: Some(EngineId::Agy),
            current_custom_agent_id: None,
            active_model: None,
            active_effort: None,
            has_pending_config_override: false,
            steering_capability: SteeringCapability::ConcurrentPrompt,
        }
    }

    #[test]
    fn test_atomic_anti_overtake_idempotency_and_move_reorder() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;
        let now = now_epoch_ms();

        // 1. First card on idle thread dispatches immediately.
        let r1 = store.queue_admit_card(
            QueueAdmitParams {
                id: "op-1".into(),
                thread_id: "t-anti".into(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "first".into(),
                attachments: vec![],
                steer_into_turn_id: None,
                allow_immediate_dispatch: true,
                implicit_resume_pause: true,
                firewall_tainted: false,
            },
            now,
        )?;
        assert!(r1.dispatched_immediately);
        assert_eq!(r1.card.state, QueuedMessageState::Dispatched);

        // Idempotent duplicate client_operation_id does not create a second card.
        let dup = store.queue_admit_card(
            QueueAdmitParams {
                id: "op-1".into(),
                thread_id: "t-anti".into(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "first".into(),
                attachments: vec![],
                steer_into_turn_id: None,
                allow_immediate_dispatch: true,
                implicit_resume_pause: true,
                firewall_tainted: false,
            },
            now,
        )?;
        assert!(dup.deduplicated);

        // 2. Concurrent second & third cards CANNOT overtake even if caller passed allow_immediate_dispatch=true.
        for (id, text) in [("op-2", "second"), ("op-3", "third"), ("op-4", "fourth")] {
            let res = store.queue_admit_card(
                QueueAdmitParams {
                    id: id.into(),
                    thread_id: "t-anti".into(),
                    source: QueuedMessageSource::User,
                    delivery_mode: QueuedDeliveryMode::Queue,
                    engine: EngineId::Agy,
                    custom_agent_id: None,
                    mention: None,
                    cwd: None,
                    agent_handle: None,
                    model_override: None,
                    effort_override: None,
                    skip_orchestration_hint: false,
                    text: text.into(),
                    attachments: vec![],
                    steer_into_turn_id: None,
                    allow_immediate_dispatch: true,
                    implicit_resume_pause: true,
                    firewall_tainted: false,
                },
                now,
            )?;
            assert!(
                !res.dispatched_immediately,
                "card {id} must NOT overtake active dispatched card"
            );
            assert_eq!(res.card.state, QueuedMessageState::Waiting);
        }

        // Complete op-1 -> op-2..op-4 remain ordered.
        store.queue_complete_card("t-anti", "op-1")?;

        // Move op-4 before op-2 -> new order: op-4, op-2, op-3.
        assert!(store.queue_move_message(&MoveQueuedMessageRequest {
            thread_id: "t-anti".into(),
            message_id: "op-4".into(),
            before_id: Some("op-2".into()),
            after_id: None,
        })?);

        let raw = store.queue_load_raw("t-anti", now)?;
        let ids: Vec<&str> = raw.cards.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["op-4", "op-2", "op-3"]);

        // Repeated midpoint moves trigger rebalance cleanly without collapsing order.
        for _ in 0..16 {
            store.queue_move_message(&MoveQueuedMessageRequest {
                thread_id: "t-anti".into(),
                message_id: "op-3".into(),
                before_id: Some("op-2".into()),
                after_id: None,
            })?;
            store.queue_move_message(&MoveQueuedMessageRequest {
                thread_id: "t-anti".into(),
                message_id: "op-2".into(),
                before_id: Some("op-3".into()),
                after_id: None,
            })?;
        }
        let raw_after = store.queue_load_raw("t-anti", now)?;
        let ids_after: Vec<&str> = raw_after.cards.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids_after, vec!["op-4", "op-2", "op-3"]);
        Ok(())
    }

    #[test]
    fn test_all_seven_blocking_rules() {
        // Rule 1: pending permissions & pending questions block everything.
        let cards = vec![make_card("c1", 1024, 1), make_card("c2", 2048, 2)];
        let st = base_state(2);
        let mut ctx = base_ctx();
        ctx.has_pending_permissions = true;
        assert_eq!(select_next_card(&cards, &st, &ctx).next_card_id, None);
        ctx.has_pending_permissions = false;
        ctx.has_pending_questions = true;
        assert_eq!(select_next_card(&cards, &st, &ctx).next_card_id, None);

        // Rule 2: in-flight backpressure (!is_busy + dispatched; or is_busy + in_flight_steers >= 8).
        let mut disp_cards = vec![make_card("c1", 1024, 1), make_card("c2", 2048, 2)];
        disp_cards[0].state = QueuedMessageState::Dispatched;
        assert_eq!(
            select_next_card(&disp_cards, &st, &base_ctx()).next_card_id,
            None
        );

        let mut steer_cards = vec![make_card("s1", 1024, 1)];
        steer_cards[0].delivery_mode = QueuedDeliveryMode::Steer;
        let mut busy_ctx = base_ctx();
        busy_ctx.is_busy = true;
        busy_ctx.in_flight_steers = MAX_IN_FLIGHT_STEERS;
        assert_eq!(
            select_next_card(&steer_cards, &st, &busy_ctx).next_card_id,
            None
        );
        busy_ctx.in_flight_steers = MAX_IN_FLIGHT_STEERS - 1;
        assert_eq!(
            select_next_card(&steer_cards, &st, &busy_ctx)
                .next_card_id
                .as_deref(),
            Some("s1")
        );

        // Rule 3: edit-lease head-of-line blocking (card before leased card CAN drain; leased card and after freeze).
        let mut leased_cards = vec![
            make_card("c1", 1024, 1),
            make_card("c2", 2048, 2),
            make_card("c3", 3072, 3),
        ];
        leased_cards[1].editing_by = Some("ed-1".into());
        let sel1 = select_next_card(&leased_cards, &st, &base_ctx());
        assert_eq!(sel1.next_card_id.as_deref(), Some("c1"));
        assert_eq!(sel1.editing_blocked_from_id.as_deref(), Some("c2"));

        // After c1 is removed, c2 (leased) AND c3 (behind c2) are both blocked!
        let remaining_after_c1 = vec![leased_cards[1].clone(), leased_cards[2].clone()];
        let sel2 = select_next_card(&remaining_after_c1, &st, &base_ctx());
        assert_eq!(sel2.next_card_id, None);
        assert_eq!(sel2.editing_blocked_from_id.as_deref(), Some("c2"));

        // Rule 4: per-card isolation — failed/returned card is skipped so subsequent healthy card drains.
        let mut isolated = vec![make_card("c1", 1024, 1), make_card("c2", 2048, 2)];
        isolated[0].state = QueuedMessageState::Returned;
        isolated[0].hold_reason = Some("send_failed".into());
        assert_eq!(
            select_next_card(&isolated, &st, &base_ctx())
                .next_card_id
                .as_deref(),
            Some("c2")
        );

        // Rule 5: queue-level pause reasons (stopped lets agent_wake pass; failed/cleared/restarted freeze all <= pause_seq).
        let mut wake_card = make_card("w1", 2048, 2);
        wake_card.source = QueuedMessageSource::AgentWake;
        let pause_cards = vec![make_card("u1", 1024, 1), wake_card];

        let mut stopped_st = base_state(2);
        stopped_st.pause_reason = Some(QueuePauseReason::Stopped);
        stopped_st.pause_seq = 2;
        assert_eq!(
            select_next_card(&pause_cards, &stopped_st, &base_ctx())
                .next_card_id
                .as_deref(),
            Some("w1")
        );

        for reason in [
            QueuePauseReason::Failed,
            QueuePauseReason::Cleared,
            QueuePauseReason::Restarted,
        ] {
            let mut st_p = base_state(2);
            st_p.pause_reason = Some(reason);
            st_p.pause_seq = 2;
            assert_eq!(
                select_next_card(&pause_cards, &st_p, &base_ctx()).next_card_id,
                None,
                "pause reason {:?} must freeze both user and agent_wake cards <= pause_seq",
                reason
            );
        }

        // Rule 6: busy-turn routing skips queue, slash cmd, cross-engine, model/effort override, wrong turn_id, pending config, QueueOnly.
        let mut busy = base_ctx();
        busy.is_busy = true;
        busy.active_turn_id = Some("turn-A".into());

        let mut c_queue = make_card("q", 1024, 1);
        c_queue.delivery_mode = QueuedDeliveryMode::Queue;

        let mut c_slash = make_card("slash", 2048, 2);
        c_slash.delivery_mode = QueuedDeliveryMode::Steer;
        c_slash.text = "/compact".into();

        let mut c_cross = make_card("cross", 3072, 3);
        c_cross.delivery_mode = QueuedDeliveryMode::Steer;
        c_cross.engine = EngineId::Claude;

        let mut c_model = make_card("model", 4096, 4);
        c_model.delivery_mode = QueuedDeliveryMode::Steer;
        c_model.model_override = Some("sonnet".into());

        let mut c_wrong_turn = make_card("turn", 5120, 5);
        c_wrong_turn.delivery_mode = QueuedDeliveryMode::Steer;
        c_wrong_turn.steer_into_turn_id = Some("turn-OLD".into());

        let mut c_valid_steer = make_card("ok", 6144, 6);
        c_valid_steer.delivery_mode = QueuedDeliveryMode::Steer;
        c_valid_steer.steer_into_turn_id = Some("turn-A".into());

        let mixed = vec![
            c_queue,
            c_slash,
            c_cross,
            c_model,
            c_wrong_turn,
            c_valid_steer.clone(),
        ];
        assert_eq!(
            select_next_card(&mixed, &base_state(6), &busy)
                .next_card_id
                .as_deref(),
            Some("ok")
        );

        let mut busy_qonly = busy.clone();
        busy_qonly.steering_capability = SteeringCapability::QueueOnly;
        assert_eq!(
            select_next_card(&mixed, &base_state(6), &busy_qonly).next_card_id,
            None
        );

        let mut busy_pending_cfg = busy.clone();
        busy_pending_cfg.has_pending_config_override = true;
        assert_eq!(
            select_next_card(&mixed, &base_state(6), &busy_pending_cfg).next_card_id,
            None
        );

        // Rule 7: cross-engine switch blocked while child threads active, blocking subsequent user card but allowing agent_wake.
        let mut child_ctx = base_ctx();
        child_ctx.has_active_child_threads = true;
        let mut sw = make_card("sw", 1024, 1);
        sw.engine = EngineId::Claude;
        let user_after = make_card("u_after", 2048, 2);
        let mut wake_after = make_card("wake_after", 3072, 3);
        wake_after.source = QueuedMessageSource::AgentWake;

        assert_eq!(
            select_next_card(&[sw.clone(), user_after.clone()], &base_state(2), &child_ctx)
                .next_card_id,
            None
        );
        assert_eq!(
            select_next_card(
                &[sw, user_after, wake_after],
                &base_state(3),
                &child_ctx
            )
            .next_card_id
            .as_deref(),
            Some("wake_after")
        );
    }

    #[test]
    fn test_merge_queued_run_payload_remaps_colliding_image_placeholders_without_double_rewrite() {
        let mut c1 = make_card("c1", 1024, 1);
        c1.text = "[图片 #1] 顶部导航错位".to_string();
        c1.attachments = vec![PromptAttachment {
            id: "a1".to_string(),
            kind: "image".to_string(),
            path: "/tmp/nav.png".to_string(),
            name: "nav.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(1),
        }];

        let mut c2 = make_card("c2", 2048, 2);
        c2.text = "[图片 #1] 按钮裁切，对照 [图片 #2] 的边距".to_string();
        c2.attachments = vec![
            PromptAttachment {
                id: "b1".to_string(),
                kind: "image".to_string(),
                path: "/tmp/btn.png".to_string(),
                name: "btn.png".to_string(),
                mime_type: Some("image/png".to_string()),
                is_directory: false,
                image_index: Some(1),
            },
            PromptAttachment {
                id: "b2".to_string(),
                kind: "image".to_string(),
                path: "/tmp/pad.png".to_string(),
                name: "pad.png".to_string(),
                mime_type: Some("image/png".to_string()),
                is_directory: false,
                image_index: Some(2),
            },
        ];

        let (merged_text, merged_atts) = merge_queued_run_payload(&[&c1, &c2]);
        assert_eq!(
            merged_atts.iter().map(|a| a.image_index).collect::<Vec<_>>(),
            vec![Some(1), Some(2), Some(3)]
        );
        assert!(merged_text.contains("[图片 #1] 顶部导航错位"));
        assert!(merged_text.contains("[图片 #2] 按钮裁切，对照 [图片 #3] 的边距"));

        // Verify u32::MAX collision never panics/wraps to 0 and inline backtick literals stay intact
        let mut max1 = make_card("m1", 1024, 1);
        max1.text = format!("[图片 #{}] 第一张", u32::MAX);
        max1.attachments = vec![PromptAttachment {
            id: "mx1".to_string(),
            kind: "image".to_string(),
            path: "/tmp/mx1.png".to_string(),
            name: "mx1.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(u32::MAX),
        }];
        let mut max2 = make_card("m2", 2048, 2);
        max2.text = format!("[图片 #{}] 第二张，保留字面量 `[图片 #{}]`", u32::MAX, u32::MAX);
        max2.attachments = vec![PromptAttachment {
            id: "mx2".to_string(),
            kind: "image".to_string(),
            path: "/tmp/mx2.png".to_string(),
            name: "mx2.png".to_string(),
            mime_type: Some("image/png".to_string()),
            is_directory: false,
            image_index: Some(u32::MAX),
        }];
        let (max_text, max_atts) = merge_queued_run_payload(&[&max1, &max2]);
        assert_eq!(
            max_atts.iter().map(|a| a.image_index).collect::<Vec<_>>(),
            vec![Some(u32::MAX), Some(1)]
        );
        assert!(max_text.contains(&format!("[图片 #1] 第二张，保留字面量 `[图片 #{}]`", u32::MAX)));
    }

    #[tokio::test]
    async fn test_send_all_ten_block_reasons_and_cross_engine_split() -> Result<()> {
        let c1 = make_card("c1", 1024, 1);
        let c2 = make_card("c2", 2048, 2);

        // 1. Working
        let mut ctx = base_ctx();
        ctx.is_busy = true;
        assert_eq!(
            evaluate_batch_block(&[c1.clone(), c2.clone()], &ctx),
            Some(BatchBlockReason::Working)
        );
        // 2. Stopping
        ctx = base_ctx();
        ctx.is_stopping = true;
        assert_eq!(
            evaluate_batch_block(&[c1.clone(), c2.clone()], &ctx),
            Some(BatchBlockReason::Stopping)
        );
        // 3. Prompt
        ctx = base_ctx();
        ctx.has_pending_questions = true;
        assert_eq!(
            evaluate_batch_block(&[c1.clone(), c2.clone()], &ctx),
            Some(BatchBlockReason::Prompt)
        );
        // 4. Editing
        let mut editing = c1.clone();
        editing.editing_by = Some("ed".into());
        assert_eq!(
            evaluate_batch_block(&[editing, c2.clone()], &base_ctx()),
            Some(BatchBlockReason::Editing)
        );
        // 5. Held
        let mut held = c1.clone();
        held.hold_reason = Some("send_failed".into());
        assert_eq!(
            evaluate_batch_block(&[held, c2.clone()], &base_ctx()),
            Some(BatchBlockReason::Held)
        );
        // 6. Separate (non-user)
        let mut wake = c2.clone();
        wake.source = QueuedMessageSource::AgentWake;
        assert_eq!(
            evaluate_batch_block(&[c1.clone(), wake], &base_ctx()),
            Some(BatchBlockReason::Separate)
        );
        // 7. Command
        let mut slash = c2.clone();
        slash.text = "/clear".into();
        assert_eq!(
            evaluate_batch_block(&[c1.clone(), slash], &base_ctx()),
            Some(BatchBlockReason::Command)
        );
        // 8. Settings (conflicting model override within same engine run)
        let mut diff_model = c2.clone();
        diff_model.model_override = Some("gpt-5".into());
        assert_eq!(
            evaluate_batch_block(&[c1.clone(), diff_model], &base_ctx()),
            Some(BatchBlockReason::Settings)
        );
        // 9. Limits (> 256KB)
        let mut huge = c2.clone();
        huge.text = "x".repeat(MAX_BATCH_TEXT_BYTES + 10);
        assert_eq!(
            evaluate_batch_block(&[c1.clone(), huge], &base_ctx()),
            Some(BatchBlockReason::Limits)
        );

        // Verify merge text formatting
        let merged = format_merged_run_text(&[&c1, &c2]);
        assert_eq!(merged, "Queued #1\n\nmsg c1\n\n---\n\nQueued #2\n\nmsg c2");

        // 10. Changed + real SQLite cross-engine split commit!
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp, events);
        let now = now_epoch_ms();

        // Enqueue 4 waiting cards: [AGY#1, AGY#2, CLAUDE#1, CLAUDE#2]
        for (id, eng, txt) in [
            ("b1", EngineId::Agy, "agy one"),
            ("b2", EngineId::Agy, "agy two"),
            ("b3", EngineId::Claude, "claude one"),
            ("b4", EngineId::Claude, "claude two"),
        ] {
            store.queue_admit_card(
                QueueAdmitParams {
                    id: id.into(),
                    thread_id: "t-batch".into(),
                    source: QueuedMessageSource::User,
                    delivery_mode: QueuedDeliveryMode::Queue,
                    engine: eng,
                    custom_agent_id: None,
                    mention: None,
                    cwd: None,
                    agent_handle: None,
                    model_override: None,
                    effort_override: None,
                    skip_orchestration_hint: false,
                    text: txt.into(),
                    attachments: vec![],
                    steer_into_turn_id: None,
                    allow_immediate_dispatch: false,
                    implicit_resume_pause: false,
                    firewall_tainted: false,
                },
                now,
            )?;
        }

        // Wrong expected_revision -> BatchBlockReason::Changed
        let stale_resp = coord
            .send_all_queued_messages(SendAllQueuedRequest {
                thread_id: "t-batch".into(),
                expected_revision: 999,
                message_ids: vec!["b1".into(), "b2".into(), "b3".into(), "b4".into()],
            })
            .await?;
        assert!(!stale_resp.ok);
        assert_eq!(stale_resp.block_reason, Some(BatchBlockReason::Changed));

        // Direct atomic commit verifies cross-engine split (`batch:split:1` waiting for Claude)
        let raw_before = store.queue_load_raw("t-batch", now)?;
        let waiting: Vec<&QueuedMessageCard> = raw_before.cards.iter().collect();
        let first_run = QueueAdmitParams {
            id: "batch-test".into(),
            thread_id: "t-batch".into(),
            source: QueuedMessageSource::User,
            delivery_mode: QueuedDeliveryMode::Queue,
            engine: EngineId::Agy,
            custom_agent_id: None,
            mention: None,
            cwd: None,
            agent_handle: None,
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
            text: format_merged_run_text(&[waiting[0], waiting[1]]),
            attachments: vec![],
            steer_into_turn_id: None,
            allow_immediate_dispatch: false,
            implicit_resume_pause: true,
            firewall_tainted: false,
        };
        let split_run = QueueAdmitParams {
            id: "batch-test:split:1".into(),
            thread_id: "t-batch".into(),
            source: QueuedMessageSource::User,
            delivery_mode: QueuedDeliveryMode::Queue,
            engine: EngineId::Claude,
            custom_agent_id: None,
            mention: None,
            cwd: None,
            agent_handle: None,
            model_override: None,
            effort_override: None,
            skip_orchestration_hint: false,
            text: format_merged_run_text(&[waiting[2], waiting[3]]),
            attachments: vec![],
            steer_into_turn_id: None,
            allow_immediate_dispatch: false,
            implicit_resume_pause: true,
            firewall_tainted: false,
        };
        let committed = store.queue_commit_batch_send(
            "t-batch",
            raw_before.state.queue_seq,
            &["b1".into(), "b2".into(), "b3".into(), "b4".into()],
            &first_run,
            &[split_run],
            now,
        )?;
        let dispatched = committed.expect("batch commit should succeed");
        assert_eq!(dispatched.id, "batch-test");
        assert_eq!(dispatched.state, QueuedMessageState::Dispatched);
        assert_eq!(
            dispatched.text,
            "Queued #1\n\nagy one\n\n---\n\nQueued #2\n\nagy two"
        );

        let raw_after = store.queue_load_raw("t-batch", now)?;
        assert_eq!(raw_after.cards.len(), 2);
        assert_eq!(raw_after.cards[1].id, "batch-test:split:1");
        assert_eq!(raw_after.cards[1].engine, EngineId::Claude);
        assert_eq!(raw_after.cards[1].state, QueuedMessageState::Waiting);
        assert_eq!(
            raw_after.cards[1].text,
            "Queued #1\n\nclaude one\n\n---\n\nQueued #2\n\nclaude two"
        );
        Ok(())
    }

    #[test]
    fn test_quota_human_reservation_startup_reconcile_stop_and_edit_conflicts() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Store::open_in_dir(tmp.path().to_path_buf())?;
        let now = now_epoch_ms();

        // Non-user exceeds 768 KB -> rejected, while human user can still enqueue into reserved 256 KB.
        let big_auto = "a".repeat(QUEUE_NON_USER_MAX_BYTES + 1024);
        assert!(store
            .queue_admit_card(
                QueueAdmitParams {
                    id: "auto-big".into(),
                    thread_id: "t-quota".into(),
                    source: QueuedMessageSource::Automation,
                    delivery_mode: QueuedDeliveryMode::Queue,
                    engine: EngineId::Agy,
                    custom_agent_id: None,
                    mention: None,
                    cwd: None,
                    agent_handle: None,
                    model_override: None,
                    effort_override: None,
                    skip_orchestration_hint: false,
                    text: big_auto,
                    attachments: vec![],
                    steer_into_turn_id: None,
                    allow_immediate_dispatch: false,
                    implicit_resume_pause: false,
                    firewall_tainted: false,
                },
                now,
            )
            .is_err());

        // Fill 760 KB with automation, then verify human 200 KB still fits!
        store.queue_admit_card(
            QueueAdmitParams {
                id: "auto-ok".into(),
                thread_id: "t-quota".into(),
                source: QueuedMessageSource::Automation,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "a".repeat(760 * 1024),
                attachments: vec![],
                steer_into_turn_id: None,
                allow_immediate_dispatch: false,
                implicit_resume_pause: false,
                firewall_tainted: false,
            },
            now,
        )?;
        assert!(store
            .queue_admit_card(
                QueueAdmitParams {
                    id: "user-ok".into(),
                    thread_id: "t-quota".into(),
                    source: QueuedMessageSource::User,
                    delivery_mode: QueuedDeliveryMode::Queue,
                    engine: EngineId::Agy,
                    custom_agent_id: None,
                    mention: None,
                    cwd: None,
                    agent_handle: None,
                    model_override: None,
                    effort_override: None,
                    skip_orchestration_hint: false,
                    text: "u".repeat(200 * 1024),
                    attachments: vec![],
                    steer_into_turn_id: None,
                    allow_immediate_dispatch: false,
                    implicit_resume_pause: false,
                    firewall_tainted: false,
                },
                now,
            )
            .is_ok());

        // Startup reconciliation + Stop pause + Edit lease optimistic conflict tests.
        let d1 = store.queue_admit_card(
            QueueAdmitParams {
                id: "rec-disp".into(),
                thread_id: "t-rec".into(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "in flight".into(),
                attachments: vec![],
                steer_into_turn_id: None,
                allow_immediate_dispatch: true,
                implicit_resume_pause: true,
                firewall_tainted: false,
            },
            now,
        )?;
        let w1 = store.queue_admit_card(
            QueueAdmitParams {
                id: "rec-wait".into(),
                thread_id: "t-rec".into(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Steer,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "waiting steer".into(),
                attachments: vec![],
                steer_into_turn_id: None,
                allow_immediate_dispatch: false,
                implicit_resume_pause: false,
                firewall_tainted: false,
            },
            now,
        )?;

        // Acquire edit lease on rec-wait and test fingerprint mismatch + successful edit
        let (ok_lease, _, exp) = store.queue_manage_edit_lease(
            &ManageQueuedEditLeaseRequest {
                thread_id: "t-rec".into(),
                message_id: "rec-wait".into(),
                editor_id: "ed-1".into(),
                action: EditLeaseAction::Acquire,
                expected_fingerprint: Some(w1.card.body_fingerprint.clone()),
                ttl_ms: Some(120_000),
            },
            now,
        )?;
        assert!(ok_lease && exp.is_some());

        // Editing an already-dispatched card fails with `already_sent`
        let (upd_disp, reason_disp, _) = store.queue_update_message(
            &UpdateQueuedMessageRequest {
                thread_id: "t-rec".into(),
                message_id: d1.card.id.clone(),
                expected_fingerprint: d1.card.body_fingerprint.clone(),
                text: "nope".into(),
                attachments: vec![],
                editor_id: Some("ed-1".into()),
            },
            now,
        )?;
        assert!(!upd_disp);
        assert_eq!(reason_disp.as_deref(), Some("already_sent"));

        // Editing with stale fingerprint fails with `fingerprint_mismatch`
        let (upd_fp, reason_fp, _) = store.queue_update_message(
            &UpdateQueuedMessageRequest {
                thread_id: "t-rec".into(),
                message_id: "rec-wait".into(),
                expected_fingerprint: "wrong-fp".into(),
                text: "edited".into(),
                attachments: vec![],
                editor_id: Some("ed-1".into()),
            },
            now,
        )?;
        assert!(!upd_fp);
        assert_eq!(reason_fp.as_deref(), Some("fingerprint_mismatch"));

        // Stop pauses queue, downgrades steer->queue, returns unhanded dispatched card.
        let returned_on_stop = store.queue_pause_on_stop("t-rec", &HashSet::new())?;
        assert_eq!(returned_on_stop, vec!["rec-disp".to_string()]);
        let after_stop = store.queue_load_raw("t-rec", now)?;
        assert_eq!(after_stop.state.pause_reason, Some(QueuePauseReason::Stopped));
        let wait_after_stop = after_stop.cards.iter().find(|c| c.id == "rec-wait").unwrap();
        assert_eq!(wait_after_stop.delivery_mode, QueuedDeliveryMode::Queue);

        // Now simulate restart reconciliation on another thread with a fresh dispatched + waiting + lease.
        store.queue_admit_card(
            QueueAdmitParams {
                id: "crash-disp".into(),
                thread_id: "t-crash".into(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "mid flight".into(),
                attachments: vec![],
                steer_into_turn_id: None,
                allow_immediate_dispatch: true,
                implicit_resume_pause: true,
                firewall_tainted: false,
            },
            now,
        )?;
        store.queue_admit_card(
            QueueAdmitParams {
                id: "crash-wait".into(),
                thread_id: "t-crash".into(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "queued behind".into(),
                attachments: vec![],
                steer_into_turn_id: None,
                allow_immediate_dispatch: false,
                implicit_resume_pause: false,
                firewall_tainted: false,
            },
            now,
        )?;
        let affected = store.queue_reconcile_on_startup()?;
        assert!(affected.contains(&"t-crash".to_string()));
        let after_rec = store.queue_load_raw("t-crash", now)?;
        assert_eq!(after_rec.state.pause_reason, Some(QueuePauseReason::Restarted));
        let disp_card = after_rec.cards.iter().find(|c| c.id == "crash-disp").unwrap();
        assert_eq!(disp_card.state, QueuedMessageState::Returned);
        assert!(disp_card
            .returned_reason
            .as_deref()
            .unwrap_or("")
            .contains("退出"));
        Ok(())
    }

    #[tokio::test]
    async fn test_structured_questions_block_and_unblock_snapshot() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp, events);

        // Insert a pending structured question set via plan_qa API into the exact same keel.db
        let qset = crate::commands::plan_qa::create_structured_question_set(
            tmp.path(),
            "t-qa",
            "Confirm API design",
            None,
            vec![crate::commands::plan_qa::StructuredQuestionItem {
                id: "q1".into(),
                question: "Choose protocol".into(),
                description: None,
                multi_select: false,
                allow_free_text: false,
                required: true,
                options: vec![
                    crate::commands::plan_qa::StructuredQuestionOption {
                        id: "opt-a".into(),
                        label: "A".into(),
                        description: None,
                        recommended: true,
                    },
                    crate::commands::plan_qa::StructuredQuestionOption {
                        id: "opt-b".into(),
                        label: "B".into(),
                        description: None,
                        recommended: false,
                    },
                ],
            }],
        )?;

        store.queue_admit_card(
            QueueAdmitParams {
                id: "qa-card".into(),
                thread_id: "t-qa".into(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "follow up".into(),
                attachments: Vec::<PromptAttachment>::new(),
                steer_into_turn_id: None,
                allow_immediate_dispatch: false,
                implicit_resume_pause: false,
                firewall_tainted: false,
            },
            now_epoch_ms(),
        )?;

        let snap_blocked = coord.get_snapshot("t-qa").await?;
        assert!(snap_blocked.blocked_by_interaction);
        assert_eq!(snap_blocked.next_eligible_id, None);
        assert_eq!(snap_blocked.batch_block, Some(BatchBlockReason::Prompt));

        // Answer question set -> snapshot immediately unblocks!
        let _ = crate::commands::plan_qa::submit_structured_question_answers_in_dir(
            tmp.path(),
            &qset.id,
            vec![crate::commands::plan_qa::StructuredQuestionAnswer {
                question_id: "q1".into(),
                selected_options: vec!["A".into()],
                free_text: None,
            }],
        )?;

        let snap_unblocked = coord.get_snapshot("t-qa").await?;
        assert!(!snap_unblocked.blocked_by_interaction);
        assert_eq!(snap_unblocked.next_eligible_id.as_deref(), Some("qa-card"));
        assert_eq!(snap_unblocked.batch_block, None);
        Ok(())
    }

    #[tokio::test]
    async fn test_steering_capability_detection_concurrent_steer_and_cancel_timeout_recycle(
    ) -> Result<()> {
        // 1. Unit verify capability detection from initialize results
        let agy_caps = parse_initialize_result(&json!({
            "protocolVersion": 1,
            "agentInfo": { "name": "Antigravity Agent", "version": "1.0" },
            "agentCapabilities": {}
        }));
        assert_eq!(
            agy_caps.steering_capability,
            SteeringCapability::ConcurrentPrompt
        );

        let ext_caps = parse_initialize_result(&json!({
            "protocolVersion": 1,
            "agentInfo": { "name": "Custom", "version": "1.0" },
            "agentCapabilities": { "_meta": { "sessionSteering": true } }
        }));
        assert_eq!(
            ext_caps.steering_capability,
            SteeringCapability::ExtensionSteer
        );

        let plain_caps = parse_initialize_result(&json!({
            "protocolVersion": 1,
            "agentInfo": { "name": "Plain Agent", "version": "1.0" },
            "agentCapabilities": {}
        }));
        assert_eq!(plain_caps.steering_capability, SteeringCapability::QueueOnly);

        // 2. Real mock Python ACP server verifying ConcurrentPrompt + SteerReadTracker transitions!
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let pending_perms = Arc::new(tokio::sync::RwLock::new(HashMap::new()));

        let mock_steer_script = tmp.path().join("mock_agy_steer.py");
        std::fs::write(
            &mock_steer_script,
            r#"import sys, json, threading, time
pending_turn1 = None
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1,"agentInfo":{"name":"Antigravity Mock","version":"1.0"},"agentCapabilities":{}}}), flush=True)
    elif method == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":"agy-s1"}}), flush=True)
    elif method == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        if "TURN1" in txt:
            pending_turn1 = rid
            print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy-s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Working on turn 1..."}}}}), flush=True)
        elif "STEER2" in txt:
            print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy-s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" Got steer 2!"}}}}), flush=True)
            print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"stopReason":"end_turn"}}), flush=True)
            if pending_turn1 is not None:
                print(json.dumps({"jsonrpc":"2.0","id":pending_turn1,"result":{"stopReason":"end_turn"}}), flush=True)
                pending_turn1 = None
"#,
        )?;

        let client = AcpStdioClient::spawn_and_handshake(
            AcpLaunchConfig {
                session_id: "sess-steer".into(),
                thread_id: "t-steer".into(),
                engine: EngineId::Agy,
                binary: "python3".into(),
                args: vec![mock_steer_script.display().to_string()],
                env: HashMap::new(),
                cwd: tmp.path().display().to_string(),
                mcp_url: None,
                bridge_binary: None,
                resume_acp_session_id: None,
                handshake_timeout: Duration::from_secs(10),
                initial_config_overrides: vec![],
            },
            store.clone(),
            events.clone(),
            pending_perms.clone(),
        )
        .await?;

        assert_eq!(
            client.effective_steering_capability().await,
            SteeringCapability::ConcurrentPrompt
        );

        let c_bg = client.clone();
        let turn1_handle = tokio::spawn(async move {
            c_bg.prompt("TURN1", None, Duration::from_secs(10)).await
        });

        // Wait until turn 1 is actively busy
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !client.is_busy() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(client.is_busy(), "Turn 1 should be active");

        // Send concurrent mid-turn steer while Turn 1 holds prompt_lock!
        let steer_outcome = client
            .steer_mid_turn("steer-msg-1", "STEER2", &[], Duration::from_secs(10))
            .await?;
        assert_eq!(steer_outcome, MidTurnSteerOutcome::Injected);

        let turn1_text = turn1_handle.await??;
        assert!(turn1_text.contains("Working on turn 1"));
        assert!(turn1_text.contains("Got steer 2!"));

        let steer_evs = events.events_named("acp:steer_status");
        let phases: Vec<SteerStatusPhase> = steer_evs
            .iter()
            .filter_map(|v| serde_json::from_value(v.get("phase")?.clone()).ok())
            .collect();
        assert!(phases.contains(&SteerStatusPhase::WaitingRead));
        assert!(phases.contains(&SteerStatusPhase::Read));
        assert!(phases.contains(&SteerStatusPhase::Answered));

        let _ = client.close("test_done").await;

        // 3. Unresponsive cancel timeout recycle test!
        let mock_hung_script = tmp.path().join("mock_hung_cancel.py");
        std::fs::write(
            &mock_hung_script,
            r#"import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1,"agentInfo":{"name":"HungMock","version":"1.0"},"agentCapabilities":{}}}), flush=True)
    elif method == "session/new":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"sessionId":"hung-s1"}}), flush=True)
    elif method == "session/prompt":
        # Deliberately never respond and ignore session/cancel
        pass
"#,
        )?;

        let hung_client = AcpStdioClient::spawn_and_handshake(
            AcpLaunchConfig {
                session_id: "sess-hung".into(),
                thread_id: "t-hung".into(),
                engine: EngineId::Claude,
                binary: "python3".into(),
                args: vec![mock_hung_script.display().to_string()],
                env: HashMap::new(),
                cwd: tmp.path().display().to_string(),
                mcp_url: None,
                bridge_binary: None,
                resume_acp_session_id: None,
                handshake_timeout: Duration::from_secs(10),
                initial_config_overrides: vec![],
            },
            store,
            events,
            pending_perms,
        )
        .await?;

        let hc_bg = hung_client.clone();
        let hung_turn = tokio::spawn(async move {
            hc_bg.prompt("STUCK", None, Duration::from_secs(30)).await
        });
        let wait_busy = std::time::Instant::now() + Duration::from_secs(5);
        while !hung_client.is_busy() && std::time::Instant::now() < wait_busy {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(hung_client.is_busy());

        let recycled = hung_client
            .cancel_with_grace_timeout(Duration::from_millis(250))
            .await?;
        assert!(recycled, "unresponsive session must be recycled after grace timeout");
        assert!(hung_client.is_closed());
        let _ = tokio::time::timeout(Duration::from_secs(2), hung_turn).await;

        Ok(())
    }

    #[tokio::test]
    async fn test_cancel_watchdog_aba_does_not_kill_subsequent_turn() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let pending_perms = Arc::new(tokio::sync::RwLock::new(HashMap::new()));

        let script = tmp.path().join("mock_aba_cancel.py");
        std::fs::write(
            &script,
            r#"import sys, json, threading, time

lock = threading.Lock()
pending_turn1 = None

def send(obj):
    with lock:
        print(json.dumps(obj), flush=True)

def run_turn2(rid):
    time.sleep(0.35)
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "aba-s1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "TURN2_OK"}}}})
    send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentInfo": {"name": "AbaMock", "version": "1.0"}, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "aba-s1"}})
    elif method == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        if "TURN1" in txt:
            pending_turn1 = rid
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "aba-s1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "turn1-started"}}}})
        elif "TURN2" in txt:
            threading.Thread(target=run_turn2, args=(rid,), daemon=True).start()
    elif method == "session/cancel":
        if pending_turn1 is not None:
            send({"jsonrpc": "2.0", "id": pending_turn1, "result": {"stopReason": "cancelled"}})
            pending_turn1 = None
"#,
        )?;

        let client = AcpStdioClient::spawn_and_handshake(
            AcpLaunchConfig {
                session_id: "sess-aba".into(),
                thread_id: "t-aba".into(),
                engine: EngineId::Claude,
                binary: "python3".into(),
                args: vec![script.display().to_string()],
                env: HashMap::new(),
                cwd: tmp.path().display().to_string(),
                mcp_url: None,
                bridge_binary: None,
                resume_acp_session_id: None,
                handshake_timeout: Duration::from_secs(10),
                initial_config_overrides: vec![],
            },
            store,
            events,
            pending_perms,
        )
        .await?;

        let c1 = client.clone();
        let turn1_handle =
            tokio::spawn(async move { c1.prompt("TURN1", None, Duration::from_secs(10)).await });

        let wait_t1 = std::time::Instant::now() + Duration::from_secs(5);
        while client.active_turn_seq() == 0 && std::time::Instant::now() < wait_t1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let seq1 = client.active_turn_seq();
        assert_eq!(seq1, 1);

        // Cancel Turn 1 and spawn its grace watchdog pinned to seq1 (150ms < Turn 2's 350ms runtime).
        let cancel_info = client.cancel_for_turn().await?;
        assert_eq!(cancel_info, Some((seq1, false)));

        let c_wd = client.clone();
        let watchdog_handle = tokio::spawn(async move {
            c_wd.wait_turn_settled_or_recycle(seq1, Duration::from_millis(150))
                .await
        });

        let _ = tokio::time::timeout(Duration::from_secs(5), turn1_handle).await??;

        // Immediately start Turn 2 on the exact same client and run past Turn 1's 150ms grace window.
        let c2 = client.clone();
        let turn2_handle =
            tokio::spawn(async move { c2.prompt("TURN2", None, Duration::from_secs(10)).await });

        let wait_t2 = std::time::Instant::now() + Duration::from_secs(5);
        while client.active_turn_seq() != 2 && std::time::Instant::now() < wait_t2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(client.active_turn_seq(), 2);

        // Even a late watchdog call targeting stale seq1 while seq2 is busy must return false immediately.
        assert!(
            !client
                .wait_turn_settled_or_recycle(seq1, Duration::from_millis(100))
                .await,
            "stale seq1 watchdog must never recycle active turn seq2"
        );

        let turn2_text = tokio::time::timeout(Duration::from_secs(5), turn2_handle).await???;
        let watchdog_recycled = tokio::time::timeout(Duration::from_secs(5), watchdog_handle).await??;

        assert!(!watchdog_recycled, "Turn 1 watchdog must not recycle Turn 2");
        assert!(!client.is_closed(), "Client must stay open after Turn 2 succeeds");
        assert_eq!(turn2_text, "TURN2_OK");

        let _ = client.close("test_done").await;
        Ok(())
    }

    #[tokio::test]
    async fn test_acp_cancel_and_stale_session_auto_rebuild_via_coordinator() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let counter_file = tmp.path().join("spawn_counter.txt");
        let script = tmp.path().join("mock_cancel_rebuild.py");
        std::fs::write(
            &script,
            r#"import sys, json, os

counter_path = sys.argv[1]
try:
    with open(counter_path, "r") as f:
        spawn_num = int(f.read().strip() or "0") + 1
except FileNotFoundError:
    spawn_num = 1
with open(counter_path, "w") as f:
    f.write(str(spawn_num))

sid = f"mock-s{spawn_num}"
pending_slow = None

def send(obj):
    print(json.dumps(obj), flush=True)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentInfo": {"name": "Antigravity Mock", "version": "1.0"}, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": sid}})
    elif method in ("session/set_mode", "session/set_config_option", "session/close"):
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        if "SLOW_TURN1" in txt:
            pending_slow = rid
        elif "FOLLOWUP_TURN2" in txt:
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"RECOVERED_TURN2:{sid}"}}}})
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        elif "STALE_CLOSE_TURN3" in txt:
            if spawn_num == 2:
                # Reused session dies before producing any output -> router must rebuild transparently!
                sys.exit(0)
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"REBUILT_TURN3:{sid}"}}}})
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
        elif "HUNG_TURN4" in txt:
            # Deliberately ignore cancel until recycled by cancel timeout
            pass
        elif "AFTER_RECYCLE_TURN5" in txt:
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"AFTER_RECYCLE_OK:{sid}"}}}})
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
    elif method == "session/cancel":
        if pending_slow is not None:
            # Simulate an engine/session that drops stdout when cancelled
            sys.exit(0)
"#,
        )?;

        let mut settings = store.get_settings()?;
        settings.acp_overrides.insert(
            "AGY".to_string(),
            AcpEngineOverride {
                engine_id: EngineId::Agy,
                enabled: true,
                binary_path: "python3".to_string(),
                extra_args: vec![
                    script.display().to_string(),
                    counter_file.display().to_string(),
                ],
                env: HashMap::new(),
            },
        );
        store.update_settings(settings)?;

        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp.clone(), events.clone());
        coord.attach_acp_hooks().await;

        let tid = "t-recover";

        let wait_for_card_finish = |card_id: &str| {
            let events = events.clone();
            let cid = card_id.to_string();
            async move {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let finished = events.events_named("acp:turn_finished");
                    if let Some(ev) = finished
                        .into_iter()
                        .find(|v| v.get("cardId").and_then(Value::as_str) == Some(cid.as_str()))
                    {
                        return Ok::<Value, anyhow::Error>(ev);
                    }
                    if std::time::Instant::now() >= deadline {
                        bail!("timed out waiting for acp:turn_finished for card '{cid}'");
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        };

        // Scenario A: Turn 1 drops session on cancel, immediate queued follow-up Turn 2 recovers cleanly.
        let r1 = coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Agy,
                text: "SLOW_TURN1".into(),
                client_operation_id: Some("card-t1".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;
        assert_eq!(r1.status, "dispatched");

        let wait_busy = std::time::Instant::now() + Duration::from_secs(5);
        while !acp.is_thread_busy(tid).await && std::time::Instant::now() < wait_busy {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(acp.is_thread_busy(tid).await);

        let _ = coord.handle_thread_stop(tid).await?;
        let ev1 = wait_for_card_finish("card-t1").await?;
        assert_eq!(ev1.get("cancelled").and_then(Value::as_bool), Some(true));
        assert!(ev1.get("error").is_none() || ev1.get("error") == Some(&Value::Null));

        // Immediately enqueue Turn 2 -> transparently creates fresh session mock-s2 and succeeds!
        coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Agy,
                text: "FOLLOWUP_TURN2".into(),
                client_operation_id: Some("card-t2".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;

        let ev2 = wait_for_card_finish("card-t2").await?;
        assert_eq!(ev2.get("cancelled").and_then(Value::as_bool), Some(false));
        assert!(ev2.get("error").is_none() || ev2.get("error") == Some(&Value::Null));
        let txt2 = ev2
            .get("assistantItem")
            .and_then(|v| v.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("");
        assert!(txt2.contains("RECOVERED_TURN2:mock-s2"), "unexpected turn2 text: {txt2}");

        // Scenario B: Turn 3 reuses mock-s2 which closes before any output -> auto-rebuild to mock-s3!
        coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Agy,
                text: "STALE_CLOSE_TURN3".into(),
                client_operation_id: Some("card-t3".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;

        let ev3 = wait_for_card_finish("card-t3").await?;
        assert_eq!(ev3.get("cancelled").and_then(Value::as_bool), Some(false));
        assert!(ev3.get("error").is_none() || ev3.get("error") == Some(&Value::Null));
        let txt3 = ev3
            .get("assistantItem")
            .and_then(|v| v.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("");
        assert!(txt3.contains("REBUILT_TURN3:mock-s3"), "unexpected turn3 text: {txt3}");

        // Scenario C: Turn 4 hangs on cancel -> recycled cleanly after grace -> Turn 5 succeeds!
        coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Agy,
                text: "HUNG_TURN4".into(),
                client_operation_id: Some("card-t4".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;

        let wait_t4 = std::time::Instant::now() + Duration::from_secs(5);
        while !acp.is_thread_busy(tid).await && std::time::Instant::now() < wait_t4 {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(acp.is_thread_busy(tid).await);

        let _ = acp
            .cancel_thread_sessions_and_wait(tid, Duration::from_millis(200))
            .await?;
        let ev4 = wait_for_card_finish("card-t4").await?;
        assert_eq!(ev4.get("cancelled").and_then(Value::as_bool), Some(true));
        assert!(ev4.get("error").is_none() || ev4.get("error") == Some(&Value::Null));

        coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Agy,
                text: "AFTER_RECYCLE_TURN5".into(),
                client_operation_id: Some("card-t5".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;

        let ev5 = wait_for_card_finish("card-t5").await?;
        assert_eq!(ev5.get("cancelled").and_then(Value::as_bool), Some(false));
        assert!(ev5.get("error").is_none() || ev5.get("error") == Some(&Value::Null));
        let txt5 = ev5
            .get("assistantItem")
            .and_then(|v| v.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("");
        assert!(txt5.contains("AFTER_RECYCLE_OK"), "unexpected turn5 text: {txt5}");

        // Verify zero spurious `acp:turn_error`, zero `closed while awaiting`, zero failed/paused queue state!
        assert!(
            events.events_named("acp:turn_error").is_empty(),
            "expected zero acp:turn_error events, got: {:?}",
            events.events_named("acp:turn_error")
        );
        let session_errors: Vec<Value> = events
            .events_named("acp:session_update")
            .into_iter()
            .filter(|v| v.get("kind").and_then(Value::as_str) == Some("error"))
            .collect();
        assert!(
            session_errors.is_empty(),
            "expected zero session error updates, got: {:?}",
            session_errors
        );

        let snap = coord.get_snapshot(tid).await?;
        assert!(snap.queue_pause.is_none(), "queue must not be paused: {:?}", snap.queue_pause);
        assert!(snap.cards.is_empty(), "expected zero send_failed/remaining cards: {:?}", snap.cards);

        acp.shutdown_daemons().await;
        Ok(())
    }

    #[tokio::test]
    async fn test_trigger_interrupt_and_drain_does_not_double_cancel_promoted_turn() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let cancel_log = tmp.path().join("cancel_log.txt");
        let script = tmp.path().join("mock_interrupt_no_double_cancel.py");
        std::fs::write(
            &script,
            r#"import sys, json, threading, time

log_path = sys.argv[1]
lock = threading.Lock()
active_req = {"id": None, "tag": None, "cancelled": False}

def send(obj):
    with lock:
        print(json.dumps(obj), flush=True)

def log_line(s):
    with open(log_path, "a") as f:
        f.write(s + "\n")
        f.flush()

def finish_turn2(rid):
    time.sleep(0.18)
    with lock:
        if active_req["id"] == rid and not active_req["cancelled"]:
            active_req["id"] = None
            active_req["tag"] = None
            print(json.dumps({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "int-s1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "PROMOTED_TURN2_OK"}}}}), flush=True)
            print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}}), flush=True)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentInfo": {"name": "InterruptMock", "version": "1.0"}, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "int-s1"}})
    elif method in ("session/set_mode", "session/set_config_option", "session/close"):
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        if "TURN1" in txt:
            with lock:
                active_req["id"] = rid
                active_req["tag"] = "TURN1"
                active_req["cancelled"] = False
        elif "PROMOTED_TURN2" in txt:
            with lock:
                active_req["id"] = rid
                active_req["tag"] = "TURN2"
                active_req["cancelled"] = False
            threading.Thread(target=finish_turn2, args=(rid,), daemon=True).start()
    elif method == "session/cancel":
        with lock:
            tag = active_req["tag"] or "IDLE"
            log_line(f"CANCEL_{tag}")
            if active_req["id"] is not None:
                active_req["cancelled"] = True
                req_id = active_req["id"]
                active_req["id"] = None
                active_req["tag"] = None
                print(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled"}}), flush=True)
"#,
        )?;

        let mut settings = store.get_settings()?;
        settings.acp_overrides.insert(
            "CLAUDE".to_string(),
            AcpEngineOverride {
                engine_id: EngineId::Claude,
                enabled: true,
                binary_path: "python3".to_string(),
                extra_args: vec![
                    script.display().to_string(),
                    cancel_log.display().to_string(),
                ],
                env: HashMap::new(),
            },
        );
        store.update_settings(settings)?;

        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp.clone(), events.clone());
        coord.attach_acp_hooks().await;

        let tid = "t-interrupt";

        let r1 = coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Claude,
                text: "TURN1".into(),
                client_operation_id: Some("int-c1".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;
        assert_eq!(r1.status, "dispatched");

        let wait_busy = std::time::Instant::now() + Duration::from_secs(5);
        while !acp.is_thread_busy(tid).await && std::time::Instant::now() < wait_busy {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(acp.is_thread_busy(tid).await);

        // Interrupt Turn 1 and promote Turn 2!
        let r2 = coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Claude,
                text: "PROMOTED_TURN2".into(),
                client_operation_id: Some("int-c2".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::InterruptAndSend,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;
        assert_eq!(r2.status, "queued");

        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let ev2 = loop {
            if let Some(ev) = events
                .events_named("acp:turn_finished")
                .into_iter()
                .find(|v| v.get("cardId").and_then(Value::as_str) == Some("int-c2"))
            {
                break ev;
            }
            if std::time::Instant::now() >= deadline {
                bail!("timed out waiting for promoted Turn 2 to finish");
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        assert_eq!(
            ev2.get("cancelled").and_then(Value::as_bool),
            Some(false),
            "promoted Turn 2 must NOT be double-cancelled: {:?}",
            ev2
        );
        assert!(ev2.get("error").is_none() || ev2.get("error") == Some(&Value::Null));
        let txt2 = ev2
            .get("assistantItem")
            .and_then(|v| v.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("");
        assert_eq!(txt2, "PROMOTED_TURN2_OK");

        let log_contents = std::fs::read_to_string(&cancel_log).unwrap_or_default();
        let cancel_lines: Vec<&str> = log_contents.lines().collect();
        assert_eq!(
            cancel_lines,
            vec!["CANCEL_TURN1"],
            "expected exactly one cancel targeting TURN1, got: {:?}",
            cancel_lines
        );

        let snap = coord.get_snapshot(tid).await?;
        assert!(snap.queue_pause.is_none());
        assert!(snap.cards.is_empty());

        acp.close_thread_sessions(tid).await;
        Ok(())
    }

    #[tokio::test]
    async fn test_queue_active_model_effort_snapshot_and_effective_config_change() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp, events);

        // 1. Bot home chat thread resolves bot's default model & effort even before any live session.
        let bot = store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some("bot-dev".into()),
            name: "Dev Bot".into(),
            handle: "@dev-bot".into(),
            description: Some("Test bot".into()),
            host_node_id: None,
            host_node_name: None,
            engine: "AGY".into(),
            model_id: Some("gemini-2.5-pro".into()),
            effort: Some("high".into()),
            schedule_cron: None,
            status: Some("active".into()),
            scope_summary: None,
            thread_id: Some("bot-chat-dev".into()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(false),
        })?;
        assert_eq!(bot.thread_id.as_deref(), Some("bot-chat-dev"));

        let snap_home = coord.get_snapshot("bot-chat-dev").await?;
        assert_eq!(snap_home.active_model.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(snap_home.active_effort.as_deref(), Some("high"));

        // Verify camelCase serialization for frontend consumption.
        let snap_json = serde_json::to_value(&snap_home)?;
        assert_eq!(
            snap_json.get("activeModel").and_then(Value::as_str),
            Some("gemini-2.5-pro")
        );
        assert_eq!(
            snap_json.get("activeEffort").and_then(Value::as_str),
            Some("high")
        );

        // 2. Secondary bot chat thread linked via `delegated_agent_handle` also resolves bot config.
        let extra_thread = ProjectRun {
            id: "bot-chat-dev-extra".into(),
            slug: "dev-extra".into(),
            title_source: None,
            repo: "global-space".into(),
            project_state: "chat".into(),
            ambient: "emerald".into(),
            selected_worker_id: String::new(),
            active_file_idx: 0,
            pr_number: None,
            pr_url: None,
            worktree_path: None,
            branch_name: None,
            acp_session_id: None,
            acp_engine: Some(EngineId::Agy),
            parent_thread_id: None,
            thread_source: Some("user".into()),
            delegated_role: None,
            delegated_status: None,
            delegated_engine: None,
            delegated_model: None,
            delegated_effort: None,
            delegated_agent_handle: Some("@dev-bot".into()),
            linked_todo_id: None,
            linked_todo_seq: None,
            pending_question: None,
            tests_label: "—".into(),
            tests_log: String::new(),
            swarm_goal: None,
            swarm_board: vec![],
            swarm_snapshots: vec![],
            artifacts: vec![],
            workers: vec![],
            pty_mounted: HashMap::new(),
            pty_logs: HashMap::new(),
            files: vec![],
            notes: vec![],
            stream: vec![],
        };
        store.save_thread(&extra_thread)?;

        let snap_extra = coord.get_snapshot("bot-chat-dev-extra").await?;
        assert_eq!(snap_extra.active_model.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(snap_extra.active_effort.as_deref(), Some("high"));

        // 3. `card_has_effective_config_change` & `can_card_steer_active_turn` comparison semantics.
        let mut ctx = base_ctx();
        ctx.is_busy = true;
        ctx.active_turn_id = Some("turn-1".into());
        ctx.active_model = Some("gemini-2.5-pro".into());
        ctx.active_effort = Some("high".into());

        // Matching model & effort (with whitespace & case differences) -> NOT a config change; CAN steer!
        let mut same_cfg = make_card("same", 1024, 1);
        same_cfg.delivery_mode = QueuedDeliveryMode::Steer;
        same_cfg.steer_into_turn_id = Some("turn-1".into());
        same_cfg.model_override = Some("  Gemini-2.5-Pro ".into());
        same_cfg.effort_override = Some(" HIGH ".into());
        assert!(!card_has_effective_config_change(
            &same_cfg,
            ctx.active_model.as_deref(),
            ctx.active_effort.as_deref(),
        ));
        assert!(can_card_steer_active_turn(&same_cfg, &ctx));

        // Different model -> IS a config change; CANNOT steer!
        let mut diff_model = same_cfg.clone();
        diff_model.model_override = Some("claude-sonnet-4".into());
        assert!(card_has_effective_config_change(
            &diff_model,
            ctx.active_model.as_deref(),
            ctx.active_effort.as_deref(),
        ));
        assert!(!can_card_steer_active_turn(&diff_model, &ctx));

        // Same model, different effort -> IS a config change; CANNOT steer!
        let mut diff_effort = same_cfg.clone();
        diff_effort.effort_override = Some("low".into());
        assert!(card_has_effective_config_change(
            &diff_effort,
            ctx.active_model.as_deref(),
            ctx.active_effort.as_deref(),
        ));
        assert!(!can_card_steer_active_turn(&diff_effort, &ctx));

        // Whitespace-only overrides -> treated as None (NOT a config change); CAN steer!
        let mut blank_cfg = same_cfg.clone();
        blank_cfg.model_override = Some("   ".into());
        blank_cfg.effort_override = Some("".into());
        assert!(!card_has_effective_config_change(&blank_cfg, None, None));
        let mut ctx_no_active = ctx.clone();
        ctx_no_active.active_model = None;
        ctx_no_active.active_effort = None;
        assert!(can_card_steer_active_turn(&blank_cfg, &ctx_no_active));

        // Explicit override when active config is unknown (None) -> treated as effective change; CANNOT steer!
        let mut explicit_on_none = same_cfg.clone();
        explicit_on_none.effort_override = None;
        assert!(card_has_effective_config_change(&explicit_on_none, None, None));
        assert!(!can_card_steer_active_turn(&explicit_on_none, &ctx_no_active));

        Ok(())
    }

    #[tokio::test]
    async fn test_interrupt_and_send_dispatches_once_with_monotonic_snapshots_and_no_residual_card(
    ) -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let prompt_log = tmp.path().join("prompts.log");

        // Mock ACP engine that cancels TURN1 promptly and takes ~350ms on TURN2 so we can
        // inspect mid-turn snapshot state and verify duplicate `send_queued_message_now` is a no-op.
        let mock_script = tmp.path().join("mock_interrupt_send_once.py");
        std::fs::write(
            &mock_script,
            format!(
                r#"import sys, json, threading, time
log_path = {log:?}
lock = threading.Lock()
pending_turn1 = None

def send(obj):
    with lock:
        print(json.dumps(obj), flush=True)

def finish_turn2(rid, sid):
    time.sleep(0.35)
    send({{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":sid,"update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"TURN2_DONE"}}}}}}}})
    send({{"jsonrpc":"2.0","id":rid,"result":{{"stopReason":"end_turn"}}}})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    if method == "initialize":
        send({{"jsonrpc":"2.0","id":rid,"result":{{"protocolVersion":1,"agentInfo":{{"name":"ClaudeMock","version":"1.0"}},"agentCapabilities":{{}}}}}})
    elif method == "session/new":
        send({{"jsonrpc":"2.0","id":rid,"result":{{"sessionId":"int-s1"}}}})
    elif method == "session/prompt":
        txt = msg["params"]["prompt"][0]["text"]
        with open(log_path, "a", encoding="utf-8") as f:
            f.write(txt.strip() + "\n")
        if "TURN1" in txt:
            pending_turn1 = rid
            send({{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"int-s1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"working..."}}}}}}}})
        elif "TURN2" in txt:
            threading.Thread(target=finish_turn2, args=(rid, "int-s1"), daemon=True).start()
    elif method == "session/cancel":
        if pending_turn1 is not None:
            send({{"jsonrpc":"2.0","id":pending_turn1,"result":{{"stopReason":"cancelled"}}}})
            pending_turn1 = None
"#,
                log = prompt_log.display().to_string(),
            ),
        )?;

        let mut settings = store.get_settings()?;
        settings.acp_overrides.insert(
            "CLAUDE".to_string(),
            AcpEngineOverride {
                engine_id: EngineId::Claude,
                enabled: true,
                binary_path: "python3".to_string(),
                extra_args: vec![mock_script.display().to_string()],
                env: HashMap::new(),
            },
        );
        store.update_settings(settings)?;

        let tid = "t-interrupt-send-once";
        store.save_thread(&ProjectRun {
            id: tid.into(),
            slug: "interrupt-send-once".into(),
            title_source: None,
            repo: "r1".into(),
            project_state: "chat".into(),
            ambient: "blue".into(),
            selected_worker_id: String::new(),
            active_file_idx: 0,
            pr_number: None,
            pr_url: None,
            worktree_path: None,
            branch_name: None,
            acp_session_id: None,
            acp_engine: Some(EngineId::Claude),
            parent_thread_id: None,
            thread_source: Some("user".into()),
            delegated_role: None,
            delegated_status: None,
            delegated_engine: None,
            delegated_model: None,
            delegated_effort: None,
            delegated_agent_handle: None,
            linked_todo_id: None,
            linked_todo_seq: None,
            pending_question: None,
            tests_label: "—".into(),
            tests_log: String::new(),
            swarm_goal: None,
            swarm_board: vec![],
            swarm_snapshots: vec![],
            artifacts: vec![],
            workers: vec![],
            pty_mounted: HashMap::new(),
            pty_logs: HashMap::new(),
            files: vec![],
            notes: vec![],
            stream: vec![],
        })?;

        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp.clone(), events.clone());
        coord.attach_acp_hooks().await;

        // 1. Start Turn 1
        let r1 = coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Claude,
                text: "TURN1_FIRST".into(),
                client_operation_id: Some("card-int-1".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;
        assert_eq!(r1.status, "dispatched");

        // Wait until Turn 1 is actively running in ACP
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !acp.is_thread_busy(tid).await && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(acp.is_thread_busy(tid).await, "Turn 1 must be busy");

        // 2. Enqueue Card #2 while Turn 1 is busy
        let r2 = coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Claude,
                text: "TURN2_INTERRUPT_ONCE".into(),
                client_operation_id: Some("card-int-2".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::QueueIfActive,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;
        assert_eq!(r2.status, "queued");

        // 3. Click "打断并发送" (`QueuedSendNowMode::Interrupt`)
        let _snap_after_click = coord
            .send_queued_message_now(tid, "card-int-2", QueuedSendNowMode::Interrupt)
            .await?;

        // Wait until Card #2 is dispatched and executing Turn 2
        let wait_turn2 = std::time::Instant::now() + Duration::from_secs(5);
        let mut saw_dispatched = false;
        while std::time::Instant::now() < wait_turn2 {
            let snap = coord.get_snapshot(tid).await?;
            if let Some(c) = snap.cards.iter().find(|c| c.id == "card-int-2") {
                if c.state == QueuedMessageState::Dispatched {
                    saw_dispatched = true;
                    break;
                }
            }
            if snap.cards.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // Duplicate click while Card #2 is already dispatched must be a safe no-op (must NOT re-cancel or re-send!)
        if saw_dispatched {
            let dup_snap = coord
                .send_queued_message_now(tid, "card-int-2", QueuedSendNowMode::Interrupt)
                .await?;
            assert!(
                dup_snap
                    .cards
                    .iter()
                    .all(|c| c.id != "card-int-2" || c.state != QueuedMessageState::Waiting),
                "duplicate send_queued_message_now must never revert dispatched card to waiting"
            );
        }

        // Wait until Turn 2 finishes completely
        let wait_done = std::time::Instant::now() + Duration::from_secs(8);
        let mut turn2_finished = false;
        while std::time::Instant::now() < wait_done {
            let fin = events.events_named("acp:turn_finished");
            if fin
                .iter()
                .any(|e| e.get("cardId").and_then(Value::as_str) == Some("card-int-2"))
            {
                turn2_finished = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(turn2_finished, "Card #2 must finish cleanly");

        // Verify: zero errors, zero residual cards, no pause, exactly 1 prompt sent for TURN2,
        // exactly 1 user bubble `u-card-int-2`, and strictly monotonic `acp:queue_updated` revisions!
        let fin_card2 = events
            .events_named("acp:turn_finished")
            .into_iter()
            .find(|e| e.get("cardId").and_then(Value::as_str) == Some("card-int-2"))
            .expect("card-int-2 finished event");
        assert_eq!(fin_card2.get("error").and_then(Value::as_str), None);
        assert_eq!(fin_card2.get("cancelled").and_then(Value::as_bool), Some(false));

        let final_snap = coord.get_snapshot(tid).await?;
        assert!(
            final_snap.cards.is_empty(),
            "queue must have zero residual cards after interrupt-and-send completes, got {:?}",
            final_snap.cards
        );
        assert!(final_snap.queue_pause.is_none());

        // Check monotonic emitted `batchRevision`
        let queue_evs = events.events_named("acp:queue_updated");
        let mut prev_rev = -1i64;
        for ev in &queue_evs {
            if ev.get("threadId").and_then(Value::as_str) == Some(tid) {
                let rev = ev
                    .get("batchRevision")
                    .and_then(Value::as_i64)
                    .unwrap_or(-1);
                assert!(
                    rev >= prev_rev,
                    "acp:queue_updated batchRevision regressed from {prev_rev} to {rev}"
                );
                prev_rev = rev;
            }
        }

        // Check formal stream has exactly one `u-card-int-2` user bubble & engine received TURN2 once
        let thread_after = store.get_thread(tid)?.expect("thread exists");
        let user_card2_count = thread_after
            .stream
            .iter()
            .filter(|s| matches!(s, StreamItem::User { id, .. } if id == "u-card-int-2"))
            .count();
        assert_eq!(user_card2_count, 1, "must persist exactly one user bubble for card-int-2");

        let logged = std::fs::read_to_string(&prompt_log).unwrap_or_default();
        let turn2_sends = logged.lines().filter(|l| l.contains("TURN2_INTERRUPT_ONCE")).count();
        assert_eq!(turn2_sends, 1, "ACP engine must receive TURN2_INTERRUPT_ONCE exactly once");

        for s in acp.list_sessions().await {
            let _ = acp.close_session(&s.session_id).await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn test_refcounted_stopping_guard_survives_overlapping_stops() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store, acp, events);

        let tid = "t-refcount-stop";
        assert!(!coord.is_thread_stopping(tid).await);

        coord.acquire_stopping_guard(tid).await;
        coord.acquire_stopping_guard(tid).await;
        assert!(coord.is_thread_stopping(tid).await);

        // First overlapping stop finishes -> second stop must keep thread protected
        coord.release_stopping_guard(tid).await;
        assert!(coord.is_thread_stopping(tid).await);

        // Final stop finishes -> stopping guard clears cleanly (extra release is safe no-op)
        coord.release_stopping_guard(tid).await;
        assert!(!coord.is_thread_stopping(tid).await);
        coord.release_stopping_guard(tid).await;
        assert!(!coord.is_thread_stopping(tid).await);

        Ok(())
    }

    #[tokio::test]
    async fn test_send_all_never_merges_agent_wake_into_user_stream_item() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp, events);
        let tid = "t-no-merge-wake";
        let now = now_epoch_ms();

        // Admit 1 user card and 1 invisible AgentWake card (both waiting)
        let u1 = store.queue_admit_card(
            QueueAdmitParams {
                id: "u-card-1".into(),
                thread_id: tid.into(),
                source: QueuedMessageSource::User,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: false,
                text: "用户消息 1".into(),
                attachments: Vec::new(),
                steer_into_turn_id: None,
                allow_immediate_dispatch: false,
                implicit_resume_pause: false,
                firewall_tainted: false,
            },
            now,
        )?;
        let w1 = store.queue_admit_card(
            QueueAdmitParams {
                id: "wake-card-1".into(),
                thread_id: tid.into(),
                source: QueuedMessageSource::AgentWake,
                delivery_mode: QueuedDeliveryMode::Queue,
                engine: EngineId::Agy,
                custom_agent_id: None,
                mention: None,
                cwd: None,
                agent_handle: None,
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                text: "[系统唤醒 · 子任务进展回报] 内部详情".into(),
                attachments: Vec::new(),
                steer_into_turn_id: None,
                allow_immediate_dispatch: false,
                implicit_resume_pause: false,
                firewall_tainted: false,
            },
            now,
        )?;
        let raw = store.queue_load_raw(tid, now)?;
        let resp = coord
            .send_all_queued_messages(SendAllQueuedRequest {
                thread_id: tid.into(),
                expected_revision: raw.state.queue_seq,
                message_ids: vec![u1.card.id.clone(), w1.card.id.clone()],
            })
            .await?;
        assert!(!resp.ok);
        assert_eq!(resp.block_reason, Some(BatchBlockReason::Separate));

        // Ensure AgentWake was NEVER persisted as a StreamItem::User
        let thread_opt = store.get_thread(tid)?;
        let has_wake_user_bubble = thread_opt.is_some_and(|t| {
            t.stream.iter().any(|s| match s {
                StreamItem::User { text, .. } => text.contains("[系统唤醒 · "),
                _ => false,
            })
        });
        assert!(
            !has_wake_user_bubble,
            "AgentWake must never be merged or written into StreamItem::User"
        );
        Ok(())
    }

    #[tokio::test]
    async fn test_agent_wake_never_steers_active_user_turn() -> Result<()> {
        let mut wake_card = make_card("w-steer-1", 1, 1);
        wake_card.delivery_mode = QueuedDeliveryMode::Steer;
        wake_card.source = QueuedMessageSource::AgentWake;
        wake_card.text = "[系统唤醒 · 子任务进展回报]\n内容".into();

        let busy_steer_ctx = QueueSelectionContext {
            is_busy: true,
            is_stopping: false,
            active_turn_id: Some("turn-active-1".into()),
            in_flight_steers: 0,
            has_pending_permissions: false,
            has_pending_questions: false,
            has_active_child_threads: false,
            current_engine: Some(EngineId::Agy),
            current_custom_agent_id: None,
            active_model: None,
            active_effort: None,
            has_pending_config_override: false,
            steering_capability: SteeringCapability::ConcurrentPrompt,
        };

        assert!(
            !can_card_steer_active_turn(&wake_card, &busy_steer_ctx),
            "AgentWake must NEVER be eligible to steer mid-turn into an active user turn"
        );

        let sel = select_next_card(&[wake_card], &base_state(1), &busy_steer_ctx);
        assert_eq!(sel.next_card_id, None);

        // Also verify `enqueue_prompt` coerces `AgentWake` to `QueuedDeliveryMode::Queue` even
        // when `queue_follow_ups_while_busy` is false and `SteerNow` is requested while busy.
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let mut settings = store.get_settings()?;
        settings.queue_follow_ups_while_busy = false;
        store.update_settings(settings)?;

        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp, events);
        let tid = "t-wake-no-steer";

        // Mark thread as currently executing a main turn
        coord.in_flight_main_turns.lock().await.insert(tid.into());

        for pref in [
            PromptDeliveryPreference::Auto,
            PromptDeliveryPreference::SteerNow,
            PromptDeliveryPreference::InterruptAndSend,
        ] {
            let resp = coord
                .enqueue_prompt(EnqueueThreadPromptRequest {
                    thread_id: tid.into(),
                    engine: EngineId::Agy,
                    text: format!("[系统唤醒 · 子任务进展回报]\n子任务完成 ({pref:?})"),
                    client_operation_id: None,
                    source: QueuedMessageSource::AgentWake,
                    delivery: pref,
                    mention: None,
                    cwd: None,
                    agent_handle: None,
                    custom_agent_id: None,
                    attachments: Vec::new(),
                    model_override: None,
                    effort_override: None,
                    skip_orchestration_hint: true,
                    steer_into_turn_id: Some("turn-active-1".into()),
                    firewall_tainted: false,
                })
                .await?;

            let card = resp.card.expect("queued wake card should be returned");
            assert_eq!(resp.status, "queued");
            assert_eq!(card.delivery_mode, QueuedDeliveryMode::Queue);
            assert_eq!(card.source, QueuedMessageSource::AgentWake);
        }
        Ok(())
    }

    #[tokio::test]
    async fn test_bot_chat_switched_engine_snapshot_does_not_leak_bot_default_model() -> Result<()> {
        let tmp = TempDir::new()?;
        let store = Arc::new(Store::open_in_dir(tmp.path().to_path_buf())?);
        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp, events);

        store.upsert_shared_bot(UpsertSharedBotRequest {
            id: Some("bot-agy".into()),
            name: "AGY Bot".into(),
            handle: "@agy-bot".into(),
            description: Some("AGY default bot".into()),
            host_node_id: None,
            host_node_name: None,
            engine: "AGY".into(),
            model_id: Some("gemini-3-pro".into()),
            effort: Some("high".into()),
            schedule_cron: None,
            status: Some("active".into()),
            scope_summary: None,
            thread_id: Some("bot-chat-agy-switched".into()),
            last_run_at: None,
            last_summary: None,
            is_supervisor: Some(false),
        })?;

        // Thread switched from AGY -> PI and persisted `acp_engine = Some(Pi)`
        let switched_thread = ProjectRun {
            id: "bot-chat-agy-switched".into(),
            slug: "AGY Bot (@agy-bot)".into(),
            title_source: Some("user".into()),
            repo: "global".into(),
            project_state: "chat".into(),
            ambient: "emerald".into(),
            selected_worker_id: String::new(),
            active_file_idx: 0,
            pr_number: None,
            pr_url: None,
            worktree_path: None,
            branch_name: None,
            acp_session_id: Some("pi-conv-1".into()),
            acp_engine: Some(EngineId::Pi),
            parent_thread_id: None,
            thread_source: Some("bot".into()),
            delegated_role: None,
            delegated_status: None,
            delegated_engine: None,
            delegated_model: None,
            delegated_effort: None,
            delegated_agent_handle: Some("@agy-bot".into()),
            linked_todo_id: None,
            linked_todo_seq: None,
            pending_question: None,
            tests_label: "—".into(),
            tests_log: String::new(),
            swarm_goal: None,
            swarm_board: vec![],
            swarm_snapshots: vec![],
            artifacts: vec![],
            workers: vec![],
            pty_mounted: HashMap::new(),
            pty_logs: HashMap::new(),
            files: vec![],
            notes: vec![],
            stream: vec![],
        };
        store.save_thread(&switched_thread)?;

        let snap = coord.get_snapshot("bot-chat-agy-switched").await?;
        assert_eq!(snap.active_model, None);
        assert_eq!(snap.active_effort, None);
        assert_eq!(snap.steering_capability, SteeringCapability::QueueOnly);
        Ok(())
    }

    #[tokio::test]
    async fn test_mid_turn_steered_tool_only_turn_not_marked_cancelled_or_placeholder() -> Result<()>
    {
        let Ok(python_bin) = which::which("python3") else {
            return Ok(());
        };
        let tmp = tempfile::tempdir()?;
        let script_path = tmp.path().join("mock_steer_tool_only.py");
        let script = r####"
import json, sys, threading, time

lock = threading.Lock()
def send(obj):
    with lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

pending_turn = {"id": None}

def finish_turn_without_text(req_id):
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-steer-empty",
            "update": {
                "sessionUpdate": "agent_thought_chunk",
                "content": {"type": "text", "text": "收到中途补充，直接派发子任务"}
            }
        }
    })
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-steer-empty",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-1",
                "title": "delegate_task",
                "status": "in_progress"
            }
        }
    })
    send({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s-steer-empty",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-1",
                "title": "delegate_task",
                "status": "completed"
            }
        }
    })
    send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "mock-steer-tool-only", "version": "1.0"},
                "agentCapabilities": {"_meta": {"sessionSteering": True}}
            }
        })
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "s-steer-empty"}})
    elif method == "session/prompt":
        pending_turn["id"] = req_id
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "s-steer-empty",
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": {"type": "text", "text": "开始对比分析..."}
                }
            }
        })
    elif method == "_session/steering":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"outcome": "injected"}})
        if pending_turn["id"] is not None:
            rid = pending_turn["id"]
            pending_turn["id"] = None
            threading.Thread(target=finish_turn_without_text, args=(rid,), daemon=True).start()
    elif req_id is not None:
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
"####;
        std::fs::write(&script_path, script)?;

        let store = Arc::new(Store::open_in_dir(tmp.path().join("keel-data"))?);
        let mut settings = store.get_settings()?;
        settings.acp_overrides.insert(
            "AGY".to_string(),
            AcpEngineOverride {
                engine_id: EngineId::Agy,
                enabled: true,
                binary_path: python_bin.to_string_lossy().to_string(),
                extra_args: vec!["-u".to_string(), script_path.to_string_lossy().to_string()],
                env: HashMap::new(),
            },
        );
        store.update_settings(settings)?;

        let tid = "thread-steer-tool-only";
        store.create_thread(crate::types::CreateThreadRequest {
            id: Some(tid.into()),
            slug: "steer-tool-only".into(),
            repo: "global".into(),
            ..Default::default()
        })?;

        let events = RecordingEventSink::new();
        let acp = Arc::new(AcpRouter::new(store.clone(), events.clone()));
        let coord = ThreadQueueCoordinator::new(store.clone(), acp.clone(), events.clone());
        coord.attach_acp_hooks().await;

        let r1 = coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Agy,
                text: "对比两个项目".into(),
                client_operation_id: Some("card-main".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::Auto,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;
        assert_eq!(r1.status, "dispatched");

        let wait_busy = std::time::Instant::now() + Duration::from_secs(5);
        while !acp.is_thread_busy(tid).await && std::time::Instant::now() < wait_busy {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(acp.is_thread_busy(tid).await);

        let r_steer = coord
            .enqueue_prompt(EnqueueThreadPromptRequest {
                thread_id: tid.into(),
                engine: EngineId::Agy,
                text: "另外，把原生keel砍了。".into(),
                client_operation_id: Some("card-steer".into()),
                source: QueuedMessageSource::User,
                delivery: PromptDeliveryPreference::SteerNow,
                mention: None,
                cwd: Some(tmp.path().display().to_string()),
                agent_handle: None,
                custom_agent_id: None,
                attachments: vec![],
                model_override: None,
                effort_override: None,
                skip_orchestration_hint: true,
                steer_into_turn_id: None,
                firewall_tainted: false,
            })
            .await?;
        assert_eq!(r_steer.status, "steered");

        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut main_finished: Option<Value> = None;
        while std::time::Instant::now() < deadline {
            for payload in events.events_named("acp:turn_finished") {
                if payload.get("cardId").and_then(Value::as_str) == Some("card-main") {
                    main_finished = Some(payload);
                    break;
                }
            }
            if main_finished.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let fin = main_finished.expect("expected main turn acp:turn_finished event");
        assert_eq!(
            fin.get("cancelled").and_then(Value::as_bool),
            Some(false),
            "steered tool/thinking-only turn must NOT be misclassified as cancelled: {fin}"
        );
        let assistant = fin.get("assistantItem").expect("expected assistantItem payload");
        assert_eq!(
            assistant.get("text").and_then(Value::as_str),
            Some(""),
            "must emit empty text instead of legacy placeholder: {assistant}"
        );
        assert!(
            assistant
                .get("thought")
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains("收到中途补充")),
            "thought must be preserved: {assistant}"
        );
        assert_eq!(
            assistant
                .get("toolCalls")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(1),
            "toolCalls must be preserved: {assistant}"
        );
        Ok(())
    }
}


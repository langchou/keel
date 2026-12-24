use crate::store::Store;
use crate::types::{
    BatchBlockReason, EditLeaseAction, EngineId, ManageQueuedEditLeaseRequest,
    MoveQueuedMessageRequest, PromptAttachment, QueuePauseReason, QueuedDeliveryMode,
    QueuedEditLease, QueuedMessageCard, QueuedMessageSource, QueuedMessageState,
    ThreadQueueStateRow, UpdateQueuedMessageRequest,
};
use anyhow::{anyhow, bail, Result};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub const QUEUE_POSITION_STEP: i64 = 1024;
pub const QUEUE_TOTAL_MAX_BYTES: usize = 1024 * 1024; // 1 MB total per thread
pub const QUEUE_NON_USER_MAX_BYTES: usize = 768 * 1024; // 768 KB non-user cap (reserving 256 KB for human user)
pub const DEFAULT_EDIT_LEASE_TTL_MS: i64 = 120_000;

pub fn now_epoch_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn compute_body_fingerprint(
    text: &str,
    attachments: &[PromptAttachment],
    mention: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher.update(b"\x1f");
    if let Some(m) = mention {
        hasher.update(m.as_bytes());
    }
    hasher.update(b"\x1f");
    let att_json = serde_json::to_string(attachments).unwrap_or_else(|_| "[]".to_string());
    hasher.update(att_json.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn estimate_card_bytes(text: &str, attachments_json: &str, mention: Option<&str>) -> usize {
    text.len()
        + attachments_json.len()
        + mention.map_or(0, str::len)
}

#[derive(Debug, Clone)]
pub struct QueueAdmitParams {
    pub id: String,
    pub thread_id: String,
    pub source: QueuedMessageSource,
    pub delivery_mode: QueuedDeliveryMode,
    pub engine: EngineId,
    pub custom_agent_id: Option<String>,
    pub mention: Option<String>,
    pub cwd: Option<String>,
    pub agent_handle: Option<String>,
    pub model_override: Option<String>,
    pub effort_override: Option<String>,
    pub skip_orchestration_hint: bool,
    pub text: String,
    pub attachments: Vec<PromptAttachment>,
    pub steer_into_turn_id: Option<String>,
    /// Whether runtime conditions allow immediate dispatch (idle, no pending perms/questions,
    /// not forced to queue, etc.). The SQLite transaction STILL verifies no waiting/dispatched
    /// cards ahead, no active pause (unless user bypasses), and no active edit leases.
    pub allow_immediate_dispatch: bool,
    /// If true and this card is immediately dispatched (e.g. fresh user send), lift old pause.
    pub implicit_resume_pause: bool,
    pub firewall_tainted: bool,
}

#[derive(Debug, Clone)]
pub struct QueueAdmitResult {
    pub card: QueuedMessageCard,
    pub dispatched_immediately: bool,
    pub deduplicated: bool,
}

#[derive(Debug, Clone)]
pub struct QueueRawSnapshot {
    pub cards: Vec<QueuedMessageCard>,
    pub state: ThreadQueueStateRow,
    pub leases: Vec<QueuedEditLease>,
}

fn row_to_card(row: &Row<'_>) -> rusqlite::Result<QueuedMessageCard> {
    let source_raw: String = row.get(3)?;
    let delivery_raw: String = row.get(4)?;
    let state_raw: String = row.get(5)?;
    let engine_raw: String = row.get(8)?;
    let skip_hint: i64 = row.get(15)?;
    let attachments_json: String = row.get(17)?;
    let attachments: Vec<PromptAttachment> =
        serde_json::from_str(&attachments_json).unwrap_or_default();

    Ok(QueuedMessageCard {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        position: row.get(2)?,
        source: QueuedMessageSource::from_str_lossy(&source_raw),
        delivery_mode: QueuedDeliveryMode::from_str_lossy(&delivery_raw),
        state: QueuedMessageState::from_str_lossy(&state_raw),
        hold_reason: row.get(6)?,
        returned_reason: row.get(7)?,
        engine: EngineId::from_str_lossy(&engine_raw),
        custom_agent_id: row.get(9)?,
        mention: row.get(10)?,
        cwd: row.get(11)?,
        agent_handle: row.get(12)?,
        model_override: row.get(13)?,
        effort_override: row.get(14)?,
        skip_orchestration_hint: skip_hint != 0,
        text: row.get(16)?,
        attachments,
        body_fingerprint: row.get(18)?,
        steer_into_turn_id: row.get(19)?,
        queued_seq: row.get(20)?,
        created_at: row.get(21)?,
        updated_at: row.get(22)?,
        firewall_tainted: row.get::<_, i64>(23).unwrap_or(0) != 0,
        editing_by: None,
        edit_lease_expires_at_ms: None,
    })
}

const CARD_SELECT_COLS: &str = "id, thread_id, position, source, delivery_mode, state, \
    hold_reason, returned_reason, engine, custom_agent_id, mention, cwd, agent_handle, \
    model_override, effort_override, skip_orchestration_hint, text, attachments_json, \
    body_fingerprint, steer_into_turn_id, queued_seq, created_at, updated_at, \
    COALESCE(firewall_tainted, 0)";

fn load_state_tx(conn: &Connection, thread_id: &str) -> Result<ThreadQueueStateRow> {
    let row: Option<(i64, Option<String>, i64, i64, String)> = conn
        .query_row(
            "SELECT queue_seq, pause_reason, pause_seq, resumed_seq, updated_at \
             FROM thread_queue_state WHERE thread_id = ?1",
            params![thread_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    Ok(match row {
        Some((queue_seq, pause_raw, pause_seq, resumed_seq, updated_at)) => ThreadQueueStateRow {
            thread_id: thread_id.to_string(),
            queue_seq,
            pause_reason: pause_raw.as_deref().and_then(QueuePauseReason::from_str_opt),
            pause_seq,
            resumed_seq,
            updated_at,
        },
        None => ThreadQueueStateRow {
            thread_id: thread_id.to_string(),
            queue_seq: 0,
            pause_reason: None,
            pause_seq: 0,
            resumed_seq: 0,
            updated_at: String::new(),
        },
    })
}

fn bump_queue_seq_tx(tx: &Transaction<'_>, thread_id: &str, now: &str) -> Result<i64> {
    tx.execute(
        r#"
        INSERT INTO thread_queue_state (thread_id, queue_seq, pause_reason, pause_seq, resumed_seq, updated_at)
        VALUES (?1, 1, NULL, 0, 0, ?2)
        ON CONFLICT(thread_id) DO UPDATE SET
            queue_seq = queue_seq + 1,
            updated_at = excluded.updated_at
        "#,
        params![thread_id, now],
    )?;
    let seq: i64 = tx.query_row(
        "SELECT queue_seq FROM thread_queue_state WHERE thread_id = ?1",
        params![thread_id],
        |r| r.get(0),
    )?;
    Ok(seq)
}

fn cleanup_expired_leases_tx(tx: &Transaction<'_>, thread_id: &str, now_ms: i64) -> Result<usize> {
    let removed = tx.execute(
        "DELETE FROM thread_queue_edit_leases WHERE thread_id = ?1 AND expires_at_ms <= ?2",
        params![thread_id, now_ms],
    )?;
    Ok(removed)
}

fn load_active_leases_conn(
    conn: &Connection,
    thread_id: &str,
    now_ms: i64,
) -> Result<Vec<QueuedEditLease>> {
    let mut stmt = conn.prepare(
        "SELECT thread_id, message_id, editor_id, expected_fingerprint, expires_at_ms \
         FROM thread_queue_edit_leases \
         WHERE thread_id = ?1 AND expires_at_ms > ?2 \
         ORDER BY expires_at_ms DESC",
    )?;
    let rows = stmt.query_map(params![thread_id, now_ms], |r| {
        Ok(QueuedEditLease {
            thread_id: r.get(0)?,
            message_id: r.get(1)?,
            editor_id: r.get(2)?,
            expected_fingerprint: r.get(3)?,
            expires_at_ms: r.get(4)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn load_visible_cards_conn(
    conn: &Connection,
    thread_id: &str,
) -> Result<Vec<QueuedMessageCard>> {
    let sql = format!(
        "SELECT {CARD_SELECT_COLS} FROM thread_queued_messages \
         WHERE thread_id = ?1 AND state IN ('waiting', 'dispatched', 'returned') \
         ORDER BY position ASC, id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![thread_id], row_to_card)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn check_quota_tx(
    tx: &Transaction<'_>,
    thread_id: &str,
    source: QueuedMessageSource,
    incoming_bytes: usize,
    exclude_message_id: Option<&str>,
) -> Result<()> {
    let mut stmt = tx.prepare(
        "SELECT id, source, text, attachments_json, mention \
         FROM thread_queued_messages \
         WHERE thread_id = ?1 AND state IN ('waiting', 'returned')",
    )?;
    let rows = stmt.query_map(params![thread_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut total_bytes = 0usize;
    let mut non_user_bytes = 0usize;
    for r in rows {
        let (id, src_raw, text, att_json, mention) = r?;
        if exclude_message_id == Some(id.as_str()) {
            continue;
        }
        let sz = estimate_card_bytes(&text, &att_json, mention.as_deref());
        total_bytes = total_bytes.saturating_add(sz);
        if QueuedMessageSource::from_str_lossy(&src_raw) != QueuedMessageSource::User {
            non_user_bytes = non_user_bytes.saturating_add(sz);
        }
    }
    if total_bytes.saturating_add(incoming_bytes) > QUEUE_TOTAL_MAX_BYTES {
        bail!(
            "当前会话排队消息已达到 1 MB 容量上限，请先清理或发送部分排队消息后再试。"
        );
    }
    if source != QueuedMessageSource::User
        && non_user_bytes.saturating_add(incoming_bytes) > QUEUE_NON_USER_MAX_BYTES
    {
        bail!(
            "自动/子任务排队消息已达到 768 KB 配额上限（已为人工消息保留 256 KB 缓冲）。"
        );
    }
    Ok(())
}

fn get_card_by_id_conn(conn: &Connection, card_id: &str) -> Result<Option<QueuedMessageCard>> {
    let sql = format!("SELECT {CARD_SELECT_COLS} FROM thread_queued_messages WHERE id = ?1");
    conn.query_row(&sql, params![card_id], row_to_card)
        .optional()
        .map_err(Into::into)
}

fn rebalance_positions_tx(tx: &Transaction<'_>, thread_id: &str) -> Result<Vec<(String, i64)>> {
    let mut stmt = tx.prepare(
        "SELECT id FROM thread_queued_messages \
         WHERE thread_id = ?1 AND state IN ('waiting', 'dispatched', 'returned') \
         ORDER BY position ASC, id ASC",
    )?;
    let ids: Vec<String> = stmt
        .query_map(params![thread_id], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let mut updated = Vec::with_capacity(ids.len());
    for (idx, id) in ids.into_iter().enumerate() {
        let pos = ((idx as i64) + 1) * QUEUE_POSITION_STEP;
        tx.execute(
            "UPDATE thread_queued_messages SET position = ?1 WHERE id = ?2",
            params![pos, id],
        )?;
        updated.push((id, pos));
    }
    Ok(updated)
}

impl Store {
    /// Startup reconciliation: recover any orphaned `dispatched` cards into `returned` and
    /// pause threads that have pending `waiting` cards with `pause_reason = 'restarted'`.
    pub fn queue_reconcile_on_startup(&self) -> Result<Vec<String>> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        // All in-memory editors died on process restart, so clear stale edit leases.
        tx.execute("DELETE FROM thread_queue_edit_leases", [])?;

        let mut affected: HashSet<String> = HashSet::new();
        {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT thread_id FROM thread_queued_messages \
                 WHERE state IN ('dispatched', 'waiting')",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for r in rows {
                affected.insert(r?);
            }
        }

        if affected.is_empty() {
            tx.commit()?;
            return Ok(Vec::new());
        }

        tx.execute(
            "UPDATE thread_queued_messages \
             SET state = 'returned', \
                 hold_reason = 'send_failed', \
                 returned_reason = COALESCE(returned_reason, '应用在上次执行完成前退出'), \
                 updated_at = ?1 \
             WHERE state = 'dispatched'",
            params![now],
        )?;

        let mut out: Vec<String> = affected.into_iter().collect();
        out.sort();

        for thread_id in &out {
            let seq = bump_queue_seq_tx(&tx, thread_id, &now)?;
            let has_waiting: i64 = tx.query_row(
                "SELECT COUNT(*) FROM thread_queued_messages \
                 WHERE thread_id = ?1 AND state = 'waiting'",
                params![thread_id],
                |r| r.get(0),
            )?;
            if has_waiting > 0 {
                tx.execute(
                    "UPDATE thread_queue_state \
                     SET pause_reason = 'restarted', pause_seq = ?1, updated_at = ?2 \
                     WHERE thread_id = ?3",
                    params![seq, now, thread_id],
                )?;
            }
        }

        tx.commit()?;
        Ok(out)
    }

    /// Check whether the thread currently has any unanswered `structured_question_sets`
    /// mounted in the blocking `chat_dock` surface. Non-blocking `todo_sidebar` decision
    /// cards are explicitly exempt so main chat and follow-up queues remain completely free.
    /// Fast path: single indexed `EXISTS` query (zero `sqlite_master` / `pragma_table_info` overhead).
    pub fn queue_has_pending_questions(&self, thread_id: &str) -> Result<bool> {
        let conn = self.read_conn()?;
        match conn
            .prepare_cached(
                "SELECT EXISTS( \
                    SELECT 1 FROM structured_question_sets \
                    WHERE thread_id = ?1 \
                      AND status = 'pending' \
                      AND COALESCE(surface, 'chat_dock') = 'chat_dock' \
                 )",
            )
            .and_then(|mut stmt| stmt.query_row(params![thread_id], |r| r.get::<_, i64>(0)))
        {
            Ok(exists) => Ok(exists != 0),
            Err(err) => {
                let msg = err.to_string();
                if msg.contains("no such table") {
                    Ok(false)
                } else if msg.contains("no such column") {
                    let exists: i64 = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM structured_question_sets WHERE thread_id = ?1 AND status = 'pending')",
                        params![thread_id],
                        |r| r.get(0),
                    )?;
                    Ok(exists != 0)
                } else {
                    Err(err.into())
                }
            }
        }
    }

    /// Load raw queue cards, state row, and active (unexpired) edit leases for a thread.
    pub fn queue_load_raw(&self, thread_id: &str, now_ms: i64) -> Result<QueueRawSnapshot> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = cleanup_expired_leases_tx(&tx, thread_id, now_ms)?;
        let leases = load_active_leases_conn(&tx, thread_id, now_ms)?;
        let mut cards = load_visible_cards_conn(&tx, thread_id)?;
        let state = load_state_tx(&tx, thread_id)?;
        tx.commit()?;

        let mut lease_by_card: HashMap<&str, &QueuedEditLease> = HashMap::new();
        for lease in &leases {
            lease_by_card.entry(lease.message_id.as_str()).or_insert(lease);
        }
        for card in &mut cards {
            if let Some(lease) = lease_by_card.get(card.id.as_str()) {
                card.editing_by = Some(lease.editor_id.clone());
                card.edit_lease_expires_at_ms = Some(lease.expires_at_ms);
            }
        }

        Ok(QueueRawSnapshot {
            cards,
            state,
            leases,
        })
    }

    /// Atomically admit a prompt card into SQLite. Guarantees anti-overtake: even if the caller
    /// believed the thread was idle, if any `waiting`, `dispatched`, or unexpired edit lease exists
    /// (or an active pause blocks it), the card is admitted as `waiting` instead of `dispatched`.
    pub fn queue_admit_card(
        &self,
        params_in: QueueAdmitParams,
        now_ms: i64,
    ) -> Result<QueueAdmitResult> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        // Idempotency check on `id` (`client_operation_id`).
        if let Some(existing) = get_card_by_id_conn(&tx, &params_in.id)? {
            if existing.thread_id == params_in.thread_id {
                let dispatched = existing.state == QueuedMessageState::Dispatched;
                tx.commit()?;
                return Ok(QueueAdmitResult {
                    card: existing,
                    dispatched_immediately: dispatched,
                    deduplicated: true,
                });
            }
        }

        let _ = cleanup_expired_leases_tx(&tx, &params_in.thread_id, now_ms)?;
        let attachments_json = serde_json::to_string(&params_in.attachments)?;
        let incoming_bytes = estimate_card_bytes(
            &params_in.text,
            &attachments_json,
            params_in.mention.as_deref(),
        );
        check_quota_tx(
            &tx,
            &params_in.thread_id,
            params_in.source,
            incoming_bytes,
            None,
        )?;

        let state_row = load_state_tx(&tx, &params_in.thread_id)?;
        let has_active_pause =
            state_row.pause_reason.is_some() && state_row.pause_seq > state_row.resumed_seq;
        let waiting_ahead: i64 = tx.query_row(
            "SELECT COUNT(*) FROM thread_queued_messages \
             WHERE thread_id = ?1 AND state = 'waiting' AND hold_reason IS NULL",
            params![params_in.thread_id],
            |r| r.get(0),
        )?;
        let dispatched_now: i64 = tx.query_row(
            "SELECT COUNT(*) FROM thread_queued_messages \
             WHERE thread_id = ?1 AND state = 'dispatched'",
            params![params_in.thread_id],
            |r| r.get(0),
        )?;
        let active_leases: i64 = tx.query_row(
            "SELECT COUNT(*) FROM thread_queue_edit_leases \
             WHERE thread_id = ?1 AND expires_at_ms > ?2",
            params![params_in.thread_id, now_ms],
            |r| r.get(0),
        )?;

        // Anti-overtake: if there are already un-held waiting cards ahead, or an active dispatched
        // turn, or an active edit lease, or an un-bypassed pause, force admission into `waiting`.
        let pause_blocks_direct = has_active_pause && !params_in.implicit_resume_pause;
        let dispatched_immediately = params_in.allow_immediate_dispatch
            && waiting_ahead == 0
            && dispatched_now == 0
            && active_leases == 0
            && !pause_blocks_direct;

        let seq = bump_queue_seq_tx(&tx, &params_in.thread_id, &now)?;

        // If a fresh user send goes straight to execution, implicitly lift old stopped/failed/restarted pause.
        if dispatched_immediately
            && params_in.implicit_resume_pause
            && matches!(
                state_row.pause_reason,
                Some(
                    QueuePauseReason::Stopped
                        | QueuePauseReason::Failed
                        | QueuePauseReason::Restarted
                )
            )
        {
            tx.execute(
                "UPDATE thread_queue_state \
                 SET pause_reason = NULL, resumed_seq = ?1, updated_at = ?2 \
                 WHERE thread_id = ?3",
                params![seq, now, params_in.thread_id],
            )?;
        }

        let max_pos: Option<i64> = tx
            .query_row(
                "SELECT MAX(position) FROM thread_queued_messages \
                 WHERE thread_id = ?1 AND state IN ('waiting', 'dispatched', 'returned')",
                params![params_in.thread_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let position = max_pos.unwrap_or(0).saturating_add(QUEUE_POSITION_STEP);

        let body_fingerprint = compute_body_fingerprint(
            &params_in.text,
            &params_in.attachments,
            params_in.mention.as_deref(),
        );
        let initial_state = if dispatched_immediately {
            QueuedMessageState::Dispatched
        } else {
            QueuedMessageState::Waiting
        };

        tx.execute(
            r#"
            INSERT INTO thread_queued_messages (
                id, thread_id, position, source, delivery_mode, state,
                hold_reason, returned_reason, engine, custom_agent_id, mention,
                cwd, agent_handle, model_override, effort_override, skip_orchestration_hint,
                text, attachments_json, body_fingerprint, steer_into_turn_id,
                queued_seq, created_at, updated_at, firewall_tainted
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                NULL, NULL, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18,
                ?19, ?20, ?20, ?21
            )
            "#,
            params![
                params_in.id,
                params_in.thread_id,
                position,
                params_in.source.as_str(),
                params_in.delivery_mode.as_str(),
                initial_state.as_str(),
                params_in.engine.as_str(),
                params_in.custom_agent_id,
                params_in.mention,
                params_in.cwd,
                params_in.agent_handle,
                params_in.model_override,
                params_in.effort_override,
                if params_in.skip_orchestration_hint { 1i64 } else { 0i64 },
                params_in.text,
                attachments_json,
                body_fingerprint,
                params_in.steer_into_turn_id,
                seq,
                now,
                if params_in.firewall_tainted { 1i64 } else { 0i64 },
            ],
        )?;

        let card = get_card_by_id_conn(&tx, &params_in.id)?
            .ok_or_else(|| anyhow!("failed to read inserted queued card {}", params_in.id))?;
        tx.commit()?;

        Ok(QueueAdmitResult {
            card,
            dispatched_immediately,
            deduplicated: false,
        })
    }

    /// Atomically claim a specific `waiting` card as `dispatched`, verifying no unexpired edit lease
    /// blocks it or any card ahead of it (head-of-line blocking) and no `hold_reason` is set.
    pub fn queue_claim_card(
        &self,
        thread_id: &str,
        card_id: &str,
        now_ms: i64,
    ) -> Result<Option<QueuedMessageCard>> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let _ = cleanup_expired_leases_tx(&tx, thread_id, now_ms)?;
        let leases = load_active_leases_conn(&tx, thread_id, now_ms)?;
        let leased_ids: HashSet<&str> = leases.iter().map(|l| l.message_id.as_str()).collect();

        let cards = load_visible_cards_conn(&tx, thread_id)?;
        let mut found_target: Option<QueuedMessageCard> = None;
        for card in cards {
            if leased_ids.contains(card.id.as_str()) {
                // Head-of-line edit lease freeze: stop scanning here.
                break;
            }
            if card.id == card_id {
                if card.state == QueuedMessageState::Waiting && card.hold_reason.is_none() {
                    found_target = Some(card);
                }
                break;
            }
        }

        let Some(mut target) = found_target else {
            tx.commit()?;
            return Ok(None);
        };

        let _ = bump_queue_seq_tx(&tx, thread_id, &now)?;
        let affected = tx.execute(
            "UPDATE thread_queued_messages \
             SET state = 'dispatched', updated_at = ?1 \
             WHERE id = ?2 AND thread_id = ?3 AND state = 'waiting' AND hold_reason IS NULL",
            params![now, card_id, thread_id],
        )?;
        if affected == 0 {
            tx.commit()?;
            return Ok(None);
        }
        target.state = QueuedMessageState::Dispatched;
        target.updated_at = now;
        tx.commit()?;
        Ok(Some(target))
    }

    /// Mark a dispatched card as fully consumed/withdrawn (retaining row for idempotency).
    pub fn queue_complete_card(&self, thread_id: &str, card_id: &str) -> Result<()> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE thread_queued_messages \
             SET state = 'withdrawn', updated_at = ?1 \
             WHERE id = ?2 AND thread_id = ?3",
            params![now, card_id, thread_id],
        )?;
        tx.execute(
            "DELETE FROM thread_queue_edit_leases WHERE thread_id = ?1 AND message_id = ?2",
            params![thread_id, card_id],
        )?;
        let _ = bump_queue_seq_tx(&tx, thread_id, &now)?;
        tx.commit()?;
        Ok(())
    }

    /// Return a card to `returned` state with inline reason (and optional `send_failed` hold),
    /// optionally pausing the thread queue with `pause_reason = 'failed'`.
    pub fn queue_return_card(
        &self,
        thread_id: &str,
        card_id: &str,
        hold_reason: Option<&str>,
        returned_reason: &str,
        pause_on_failure: bool,
    ) -> Result<()> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = bump_queue_seq_tx(&tx, thread_id, &now)?;
        tx.execute(
            "UPDATE thread_queued_messages \
             SET state = 'returned', hold_reason = ?1, returned_reason = ?2, updated_at = ?3 \
             WHERE id = ?4 AND thread_id = ?5",
            params![hold_reason, returned_reason, now, card_id, thread_id],
        )?;
        if pause_on_failure {
            tx.execute(
                "UPDATE thread_queue_state \
                 SET pause_reason = 'failed', pause_seq = ?1, updated_at = ?2 \
                 WHERE thread_id = ?3",
                params![seq, now, thread_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Atomically handle manual Stop:
    /// 1. Set `pause_reason = 'stopped', pause_seq = queue_seq`.
    /// 2. Downgrade all `waiting` steer cards to `delivery_mode = 'queue'`.
    /// 3. Return any `dispatched` cards that have NOT yet been handed to the engine.
    pub fn queue_pause_on_stop(
        &self,
        thread_id: &str,
        already_handed_card_ids: &HashSet<String>,
    ) -> Result<Vec<String>> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let seq = bump_queue_seq_tx(&tx, thread_id, &now)?;
        tx.execute(
            "UPDATE thread_queue_state \
             SET pause_reason = 'stopped', pause_seq = ?1, updated_at = ?2 \
             WHERE thread_id = ?3",
            params![seq, now, thread_id],
        )?;
        tx.execute(
            "UPDATE thread_queued_messages \
             SET delivery_mode = 'queue', updated_at = ?1 \
             WHERE thread_id = ?2 AND state = 'waiting' AND delivery_mode = 'steer'",
            params![now, thread_id],
        )?;

        let mut returned_ids = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id FROM thread_queued_messages \
                 WHERE thread_id = ?1 AND state = 'dispatched'",
            )?;
            let ids: Vec<String> = stmt
                .query_map(params![thread_id], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);

            for id in ids {
                if !already_handed_card_ids.contains(&id) {
                    tx.execute(
                        "UPDATE thread_queued_messages \
                         SET state = 'returned', \
                             hold_reason = 'send_failed', \
                             returned_reason = '发送前已手动停止', \
                             updated_at = ?1 \
                         WHERE id = ?2 AND thread_id = ?3 AND state = 'dispatched'",
                        params![now, id, thread_id],
                    )?;
                    returned_ids.push(id);
                }
            }
        }

        tx.commit()?;
        Ok(returned_ids)
    }

    pub fn queue_set_pause(&self, thread_id: &str, reason: QueuePauseReason) -> Result<i64> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = bump_queue_seq_tx(&tx, thread_id, &now)?;
        tx.execute(
            "UPDATE thread_queue_state \
             SET pause_reason = ?1, pause_seq = ?2, updated_at = ?3 \
             WHERE thread_id = ?4",
            params![reason.as_str(), seq, now, thread_id],
        )?;
        tx.commit()?;
        Ok(seq)
    }

    pub fn queue_resume(&self, thread_id: &str) -> Result<i64> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = bump_queue_seq_tx(&tx, thread_id, &now)?;
        tx.execute(
            "UPDATE thread_queue_state \
             SET pause_reason = NULL, resumed_seq = ?1, updated_at = ?2 \
             WHERE thread_id = ?3",
            params![seq, now, thread_id],
        )?;
        tx.commit()?;
        Ok(seq)
    }

    /// Promote a specific card to the head of the queue (smallest `position`), mark it `waiting`,
    /// clear any hold/returned reason, update its `delivery_mode` and `queued_seq` (so it can run
    /// past an older pause boundary), and clear any edit lease on it.
    pub fn queue_promote_card_to_head(
        &self,
        thread_id: &str,
        card_id: &str,
        delivery_mode: QueuedDeliveryMode,
        steer_into_turn_id: Option<String>,
    ) -> Result<Option<QueuedMessageCard>> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let Some(existing) = get_card_by_id_conn(&tx, card_id)? else {
            tx.commit()?;
            return Ok(None);
        };
        if existing.thread_id != thread_id
            || !matches!(
                existing.state,
                QueuedMessageState::Waiting | QueuedMessageState::Returned
            )
        {
            tx.commit()?;
            return Ok(None);
        }

        let min_pos: Option<i64> = tx
            .query_row(
                "SELECT MIN(position) FROM thread_queued_messages \
                 WHERE thread_id = ?1 AND state IN ('waiting', 'dispatched', 'returned') AND id != ?2",
                params![thread_id, card_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let new_pos = min_pos
            .map(|m| m.saturating_sub(QUEUE_POSITION_STEP))
            .unwrap_or(QUEUE_POSITION_STEP);
        let seq = bump_queue_seq_tx(&tx, thread_id, &now)?;

        tx.execute(
            "UPDATE thread_queued_messages \
             SET position = ?1, \
                 state = 'waiting', \
                 delivery_mode = ?2, \
                 hold_reason = NULL, \
                 returned_reason = NULL, \
                 steer_into_turn_id = ?3, \
                 queued_seq = ?4, \
                 updated_at = ?5 \
             WHERE id = ?6 AND thread_id = ?7",
            params![
                new_pos,
                delivery_mode.as_str(),
                steer_into_turn_id,
                seq,
                now,
                card_id,
                thread_id
            ],
        )?;
        tx.execute(
            "DELETE FROM thread_queue_edit_leases WHERE thread_id = ?1 AND message_id = ?2",
            params![thread_id, card_id],
        )?;

        let updated = get_card_by_id_conn(&tx, card_id)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn queue_manage_edit_lease(
        &self,
        req: &ManageQueuedEditLeaseRequest,
        now_ms: i64,
    ) -> Result<(bool, Option<String>, Option<i64>)> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let _ = cleanup_expired_leases_tx(&tx, &req.thread_id, now_ms)?;

        match req.action {
            EditLeaseAction::Release => {
                let removed = tx.execute(
                    "DELETE FROM thread_queue_edit_leases \
                     WHERE thread_id = ?1 AND message_id = ?2 AND editor_id = ?3",
                    params![req.thread_id, req.message_id, req.editor_id],
                )?;
                if removed > 0 {
                    let _ = bump_queue_seq_tx(&tx, &req.thread_id, &now)?;
                }
                tx.commit()?;
                Ok((true, None, None))
            }
            EditLeaseAction::Acquire | EditLeaseAction::Renew => {
                let Some(card) = get_card_by_id_conn(&tx, &req.message_id)? else {
                    tx.commit()?;
                    return Ok((false, Some("not_found".to_string()), None));
                };
                if card.thread_id != req.thread_id {
                    tx.commit()?;
                    return Ok((false, Some("not_found".to_string()), None));
                }
                if !matches!(
                    card.state,
                    QueuedMessageState::Waiting | QueuedMessageState::Returned
                ) {
                    tx.commit()?;
                    return Ok((false, Some("already_sent".to_string()), None));
                }
                if let Some(ref expected_fp) = req.expected_fingerprint {
                    if !expected_fp.is_empty() && *expected_fp != card.body_fingerprint {
                        tx.commit()?;
                        return Ok((false, Some("fingerprint_mismatch".to_string()), None));
                    }
                }

                let ttl_ms = req
                    .ttl_ms
                    .unwrap_or(DEFAULT_EDIT_LEASE_TTL_MS)
                    .clamp(1_000, 300_000);
                let expires_at_ms = now_ms.saturating_add(ttl_ms);
                let fp = req
                    .expected_fingerprint
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| card.body_fingerprint.clone());

                tx.execute(
                    r#"
                    INSERT INTO thread_queue_edit_leases
                        (thread_id, message_id, editor_id, expected_fingerprint, expires_at_ms)
                    VALUES (?1, ?2, ?3, ?4, ?5)
                    ON CONFLICT(thread_id, message_id, editor_id) DO UPDATE SET
                        expected_fingerprint = excluded.expected_fingerprint,
                        expires_at_ms = excluded.expires_at_ms
                    "#,
                    params![req.thread_id, req.message_id, req.editor_id, fp, expires_at_ms],
                )?;
                if req.action == EditLeaseAction::Acquire {
                    let _ = bump_queue_seq_tx(&tx, &req.thread_id, &now)?;
                }
                tx.commit()?;
                Ok((true, None, Some(expires_at_ms)))
            }
        }
    }

    pub fn queue_update_message(
        &self,
        req: &UpdateQueuedMessageRequest,
        now_ms: i64,
    ) -> Result<(bool, Option<String>, Option<QueuedMessageCard>)> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let _ = cleanup_expired_leases_tx(&tx, &req.thread_id, now_ms)?;

        let Some(existing) = get_card_by_id_conn(&tx, &req.message_id)? else {
            tx.commit()?;
            return Ok((false, Some("not_found".to_string()), None));
        };
        if existing.thread_id != req.thread_id {
            tx.commit()?;
            return Ok((false, Some("not_found".to_string()), None));
        }
        if !matches!(
            existing.state,
            QueuedMessageState::Waiting | QueuedMessageState::Returned
        ) {
            tx.commit()?;
            return Ok((false, Some("already_sent".to_string()), None));
        }
        if !req.expected_fingerprint.is_empty()
            && existing.body_fingerprint != req.expected_fingerprint
        {
            tx.commit()?;
            return Ok((false, Some("fingerprint_mismatch".to_string()), Some(existing)));
        }

        let trimmed_text = req.text.trim();
        if trimmed_text.is_empty() && req.attachments.is_empty() {
            bail!("排队消息内容与附件不能同时为空。");
        }

        let attachments_json = serde_json::to_string(&req.attachments)?;
        let incoming_bytes = estimate_card_bytes(
            &req.text,
            &attachments_json,
            existing.mention.as_deref(),
        );
        check_quota_tx(
            &tx,
            &req.thread_id,
            existing.source,
            incoming_bytes,
            Some(&existing.id),
        )?;

        let new_fp = compute_body_fingerprint(
            &req.text,
            &req.attachments,
            existing.mention.as_deref(),
        );
        let _ = bump_queue_seq_tx(&tx, &req.thread_id, &now)?;

        tx.execute(
            "UPDATE thread_queued_messages \
             SET text = ?1, attachments_json = ?2, body_fingerprint = ?3, updated_at = ?4 \
             WHERE id = ?5 AND thread_id = ?6",
            params![
                req.text,
                attachments_json,
                new_fp,
                now,
                req.message_id,
                req.thread_id
            ],
        )?;

        if let Some(ref editor_id) = req.editor_id {
            tx.execute(
                "DELETE FROM thread_queue_edit_leases \
                 WHERE thread_id = ?1 AND message_id = ?2 AND editor_id = ?3",
                params![req.thread_id, req.message_id, editor_id],
            )?;
        } else {
            tx.execute(
                "DELETE FROM thread_queue_edit_leases \
                 WHERE thread_id = ?1 AND message_id = ?2",
                params![req.thread_id, req.message_id],
            )?;
        }

        let updated = get_card_by_id_conn(&tx, &req.message_id)?;
        tx.commit()?;
        Ok((true, None, updated))
    }

    pub fn queue_move_message(&self, req: &MoveQueuedMessageRequest) -> Result<bool> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let cards = load_visible_cards_conn(&tx, &req.thread_id)?;
        let Some(current_idx) = cards.iter().position(|c| c.id == req.message_id) else {
            tx.commit()?;
            return Ok(false);
        };
        if !matches!(
            cards[current_idx].state,
            QueuedMessageState::Waiting | QueuedMessageState::Returned
        ) {
            tx.commit()?;
            return Ok(false);
        }

        let remaining: Vec<&QueuedMessageCard> =
            cards.iter().filter(|c| c.id != req.message_id).collect();
        if remaining.is_empty() {
            tx.commit()?;
            return Ok(true);
        }

        let insert_idx = if let Some(ref before_id) = req.before_id {
            remaining
                .iter()
                .position(|c| c.id == *before_id)
                .unwrap_or(remaining.len())
        } else if let Some(ref after_id) = req.after_id {
            remaining
                .iter()
                .position(|c| c.id == *after_id)
                .map(|i| i + 1)
                .unwrap_or(remaining.len())
        } else {
            remaining.len()
        };

        let prev_pos = if insert_idx > 0 {
            Some(remaining[insert_idx - 1].position)
        } else {
            None
        };
        let next_pos = if insert_idx < remaining.len() {
            Some(remaining[insert_idx].position)
        } else {
            None
        };

        let desired_pos = match (prev_pos, next_pos) {
            (None, Some(n)) => Some(n.saturating_sub(QUEUE_POSITION_STEP)),
            (Some(p), None) => Some(p.saturating_add(QUEUE_POSITION_STEP)),
            (Some(p), Some(n)) if n - p > 1 => Some(p + (n - p) / 2),
            (Some(_), Some(_)) => None, // Need rebalance
            (None, None) => Some(QUEUE_POSITION_STEP),
        };

        if let Some(pos) = desired_pos {
            tx.execute(
                "UPDATE thread_queued_messages SET position = ?1, updated_at = ?2 \
                 WHERE id = ?3 AND thread_id = ?4",
                params![pos, now, req.message_id, req.thread_id],
            )?;
        } else {
            // Rebalance every card in the exact new order with fresh 1024 spacing.
            let mut ordered_ids: Vec<String> = Vec::with_capacity(cards.len());
            for (idx, c) in remaining.iter().enumerate() {
                if idx == insert_idx {
                    ordered_ids.push(req.message_id.clone());
                }
                ordered_ids.push(c.id.clone());
            }
            if insert_idx >= remaining.len() {
                ordered_ids.push(req.message_id.clone());
            }
            for (idx, id) in ordered_ids.into_iter().enumerate() {
                let pos = ((idx as i64) + 1) * QUEUE_POSITION_STEP;
                tx.execute(
                    "UPDATE thread_queued_messages SET position = ?1, updated_at = ?2 \
                     WHERE id = ?3 AND thread_id = ?4",
                    params![pos, now, id, req.thread_id],
                )?;
            }
        }

        // Guard against extreme drift by rebalancing if positions ever get crowded.
        let _ = bump_queue_seq_tx(&tx, &req.thread_id, &now)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn queue_withdraw_message(&self, thread_id: &str, message_id: &str) -> Result<bool> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let affected = tx.execute(
            "UPDATE thread_queued_messages \
             SET state = 'withdrawn', updated_at = ?1 \
             WHERE id = ?2 AND thread_id = ?3 AND state IN ('waiting', 'returned')",
            params![now, message_id, thread_id],
        )?;
        tx.execute(
            "DELETE FROM thread_queue_edit_leases WHERE thread_id = ?1 AND message_id = ?2",
            params![thread_id, message_id],
        )?;
        if affected > 0 {
            let _ = bump_queue_seq_tx(&tx, thread_id, &now)?;
            let _ = rebalance_positions_tx(&tx, thread_id);
        }
        tx.commit()?;
        Ok(affected > 0)
    }

    pub fn queue_clear_waiting(&self, thread_id: &str) -> Result<usize> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let affected = tx.execute(
            "UPDATE thread_queued_messages \
             SET state = 'withdrawn', updated_at = ?1 \
             WHERE thread_id = ?2 AND state IN ('waiting', 'returned')",
            params![now, thread_id],
        )?;
        tx.execute(
            "DELETE FROM thread_queue_edit_leases WHERE thread_id = ?1",
            params![thread_id],
        )?;
        let seq = bump_queue_seq_tx(&tx, thread_id, &now)?;
        // Clearing all waiting cards also clears any stale pause.
        tx.execute(
            "UPDATE thread_queue_state \
             SET pause_reason = NULL, resumed_seq = ?1, updated_at = ?2 \
             WHERE thread_id = ?3",
            params![seq, now, thread_id],
        )?;
        tx.commit()?;
        Ok(affected)
    }

    /// Atomically commit a `Send all` merge operation:
    /// verifies `expected_revision`, matching waiting `message_ids`, no unexpired edit leases,
    /// withdraws originals, inserts the first merged segment as `dispatched`, and any subsequent
    /// cross-engine segments as `waiting` split cards.
    pub fn queue_commit_batch_send(
        &self,
        thread_id: &str,
        expected_revision: i64,
        expected_ids: &[String],
        first_merged: &QueueAdmitParams,
        split_segments: &[QueueAdmitParams],
        now_ms: i64,
    ) -> Result<std::result::Result<QueuedMessageCard, BatchBlockReason>> {
        let mut conn = self.lock_conn()?;
        let now = chrono::Utc::now().to_rfc3339();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let _ = cleanup_expired_leases_tx(&tx, thread_id, now_ms)?;
        let state_row = load_state_tx(&tx, thread_id)?;
        if state_row.queue_seq != expected_revision {
            tx.commit()?;
            return Ok(Err(BatchBlockReason::Changed));
        }

        let leases = load_active_leases_conn(&tx, thread_id, now_ms)?;
        if !leases.is_empty() {
            tx.commit()?;
            return Ok(Err(BatchBlockReason::Editing));
        }

        let visible = load_visible_cards_conn(&tx, thread_id)?;
        if visible.iter().any(|c| c.state == QueuedMessageState::Dispatched) {
            tx.commit()?;
            return Ok(Err(BatchBlockReason::Working));
        }
        if visible.iter().any(|c| c.hold_reason.is_some() || c.state == QueuedMessageState::Returned) {
            tx.commit()?;
            return Ok(Err(BatchBlockReason::Held));
        }

        let waiting_cards: Vec<&QueuedMessageCard> = visible
            .iter()
            .filter(|c| c.state == QueuedMessageState::Waiting)
            .collect();
        // Never allow background `AgentWake` (or other non-User) cards to be merged into a `User` turn.
        if waiting_cards
            .iter()
            .any(|c| c.source != QueuedMessageSource::User)
        {
            tx.commit()?;
            return Ok(Err(BatchBlockReason::Separate));
        }
        let waiting_ids: Vec<String> = waiting_cards.iter().map(|c| c.id.clone()).collect();
        if waiting_ids != expected_ids || waiting_ids.is_empty() {
            tx.commit()?;
            return Ok(Err(BatchBlockReason::Changed));
        }

        // Withdraw all merged original cards.
        for id in &waiting_ids {
            tx.execute(
                "UPDATE thread_queued_messages SET state = 'withdrawn', updated_at = ?1 \
                 WHERE id = ?2 AND thread_id = ?3",
                params![now, id, thread_id],
            )?;
        }

        let seq = bump_queue_seq_tx(&tx, thread_id, &now)?;
        // User explicitly invoked Send all -> clear active pause so split segments flow cleanly.
        tx.execute(
            "UPDATE thread_queue_state \
             SET pause_reason = NULL, resumed_seq = ?1, updated_at = ?2 \
             WHERE thread_id = ?3",
            params![seq, now, thread_id],
        )?;

        let insert_card = |tx: &Transaction<'_>,
                           p: &QueueAdmitParams,
                           pos: i64,
                           st: QueuedMessageState|
         -> Result<()> {
            let att_json = serde_json::to_string(&p.attachments)?;
            let fp = compute_body_fingerprint(&p.text, &p.attachments, p.mention.as_deref());
            tx.execute(
                r#"
                INSERT INTO thread_queued_messages (
                    id, thread_id, position, source, delivery_mode, state,
                    hold_reason, returned_reason, engine, custom_agent_id, mention,
                    cwd, agent_handle, model_override, effort_override, skip_orchestration_hint,
                    text, attachments_json, body_fingerprint, steer_into_turn_id,
                    queued_seq, created_at, updated_at, firewall_tainted
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    NULL, NULL, ?7, ?8, ?9,
                    ?10, ?11, ?12, ?13, ?14,
                    ?15, ?16, ?17, ?18,
                    ?19, ?20, ?20, ?21
                )
                "#,
                params![
                    p.id,
                    p.thread_id,
                    pos,
                    p.source.as_str(),
                    p.delivery_mode.as_str(),
                    st.as_str(),
                    p.engine.as_str(),
                    p.custom_agent_id,
                    p.mention,
                    p.cwd,
                    p.agent_handle,
                    p.model_override,
                    p.effort_override,
                    if p.skip_orchestration_hint { 1i64 } else { 0i64 },
                    p.text,
                    att_json,
                    fp,
                    p.steer_into_turn_id,
                    seq,
                    now,
                    if p.firewall_tainted { 1i64 } else { 0i64 },
                ],
            )?;
            Ok(())
        };

        insert_card(&tx, first_merged, QUEUE_POSITION_STEP, QueuedMessageState::Dispatched)?;
        for (idx, seg) in split_segments.iter().enumerate() {
            let pos = ((idx as i64) + 2) * QUEUE_POSITION_STEP;
            insert_card(&tx, seg, pos, QueuedMessageState::Waiting)?;
        }

        let dispatched_card = get_card_by_id_conn(&tx, &first_merged.id)?
            .ok_or_else(|| anyhow!("failed to load dispatched batch card"))?;
        tx.commit()?;
        Ok(Ok(dispatched_card))
    }

    pub fn queue_next_lease_expiry_ms(&self, thread_id: &str, now_ms: i64) -> Result<Option<i64>> {
        let conn = self.read_conn()?;
        let min_exp: Option<i64> = conn
            .prepare_cached(
                "SELECT MIN(expires_at_ms) FROM thread_queue_edit_leases \
                 WHERE thread_id = ?1 AND expires_at_ms > ?2",
            )?
            .query_row(params![thread_id, now_ms], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(min_exp)
    }
}

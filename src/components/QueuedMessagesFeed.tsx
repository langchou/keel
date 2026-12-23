import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ChevronDown,
  ChevronUp,
  CircleAlert,
  Clock,
  Pencil,
  Play,
  RotateCw,
  Send,
  Trash,
  X,
  Zap,
} from 'lucide-react';
import {
  filterVisibleQueuedCards,
  hasQueuedCardConfigChange,
  normalizeConfigValue,
  type ActiveSessionModelConfig,
} from '../lib/queueModelConfig';
import type {
  AcpSteerStatusEvent,
  BatchBlockReason,
  EngineId,
  PromptAttachment,
  QueuePauseReason,
  QueuedMessageCard,
  QueuedSendNowMode,
  ThreadQueueSnapshot,
} from '../types/ipc';
import { MessageAttachmentsRow, renderUserTextWithImageRefs } from './PromptAttachments';
import { ENGINE_META } from './VendorLogo';

export const MAX_VISIBLE_QUEUED_CARDS = 3;

const PAUSE_REASON_LABELS: Record<QueuePauseReason, string> = {
  stopped: '手动停止',
  failed: '上轮执行失败',
  cleared: '上下文已重置',
  restarted: '应用重启恢复',
};

const BATCH_BLOCK_LABELS: Record<BatchBlockReason, string> = {
  changed: '队列刚发生变化，请稍候重试',
  working: '当前回复尚未完成，空闲后可合并发送',
  stopping: '正在停止当前回复，请稍候',
  prompt: '请先处理待确认的权限审批或提问',
  editing: '请先完成或取消正在编辑的排队消息',
  held: '存在发送失败的卡片，请先重试或删除',
  command: '队列包含 / 斜杠命令，无法合并发送',
  separate: '队列包含子任务回报或自动消息，无法合并发送',
  settings: '同引擎下存在不同的模型/思考强度配置，无法合并',
  limits: '合并后超出单条消息大小或附件数量上限',
};

const STEER_PHASE_LABELS: Record<AcpSteerStatusEvent['phase'], string> = {
  waiting_read: '等待模型读取',
  read: '模型已读取',
  answered: '已吸收并响应',
  not_answered_before_stop: '停止前未被读取',
};

export function describeBatchBlockReason(reason?: BatchBlockReason | null): string | null {
  if (!reason) return null;
  return BATCH_BLOCK_LABELS[reason] ?? '当前暂不可合并发送';
}

export function canCardSteerNow(
  card: QueuedMessageCard,
  snapshot: ThreadQueueSnapshot,
  currentEngine: EngineId,
  currentCustomAgentId: string | null,
  hasPendingConfigOverride: boolean,
  activeModelConfig?: ActiveSessionModelConfig | null,
): boolean {
  if (card.source === 'agent_wake') return false;
  if (snapshot.steeringCapability === 'queue_only') return false;
  if (hasPendingConfigOverride) return false;
  if (card.text.trim().startsWith('/')) return false;
  if (card.engine !== currentEngine) return false;
  if ((card.customAgentId ?? null) !== currentCustomAgentId) return false;
  const effectiveConfig: ActiveSessionModelConfig = {
    model:
      normalizeConfigValue(snapshot.activeModel) ??
      normalizeConfigValue(activeModelConfig?.model),
    effort:
      normalizeConfigValue(snapshot.activeEffort) ??
      normalizeConfigValue(activeModelConfig?.effort),
  };
  if (hasQueuedCardConfigChange(card, effectiveConfig)) return false;
  return true;
}

export interface QueuedMessagesFeedProps {
  threadId: string;
  snapshot: ThreadQueueSnapshot | null;
  /** Stream item IDs currently rendered in the feed so dispatched cards don't duplicate user bubbles. */
  renderedUserItemIds: Set<string>;
  currentEngine: EngineId;
  currentCustomAgentId: string | null;
  currentModel?: string | null;
  currentEffort?: string | null;
  hasPendingConfigOverride?: boolean;
  isBusy: boolean;
  modKey?: string;
  repoPath?: string | null;
  /** Highlighted head card ID during 150ms Cmd/Ctrl hold preview with empty composer. */
  highlightHeadCardId?: string | null;
  highlightPreviewLabel?: string | null;
  /** Card ID currently loaded into the main Composer for backfill editing. */
  editingCardId?: string | null;
  /** Live steer read-point statuses keyed by messageId. */
  steerStatuses?: Record<string, AcpSteerStatusEvent>;
  onOpenFile?: (path: string) => void;
  onPreviewImage?: (att: PromptAttachment) => void;
  onSendNow: (threadId: string, messageId: string, mode: QueuedSendNowMode) => void | Promise<void>;
  onSendAll: (
    threadId: string,
    expectedRevision: number,
    messageIds: string[],
  ) => void | Promise<void>;
  onResumeQueue: (threadId: string) => void | Promise<void>;
  onClearQueue: (threadId: string) => void | Promise<void>;
  onDeleteCard: (threadId: string, messageId: string) => void | Promise<void>;
  onMoveCard: (
    threadId: string,
    messageId: string,
    beforeId?: string | null,
    afterId?: string | null,
  ) => void | Promise<void>;
  /** Backfill this queued card into the main Composer for editing (Wave 3B: zero inline bubble textarea). */
  onRequestEditInComposer?: (card: QueuedMessageCard) => void | Promise<void>;
}

/**
 * Wave 3B Restrained Queued Messages Stack:
 * - No floating pill wrapper, no inline bubble editor, no 30s lease countdown timer.
 * - Directly displays at most `MAX_VISIBLE_QUEUED_CARDS` (3) borderless-fill dashed rounded bubbles
 *   with a compact fold/expand toggle for overflow cards.
 * - Clicking `编辑` (or pressing `↑` in an empty Composer) loads the card directly into the main Composer.
 */
export const QueuedMessagesFeed: React.FC<QueuedMessagesFeedProps> = ({
  threadId,
  snapshot,
  renderedUserItemIds,
  currentEngine,
  currentCustomAgentId,
  currentModel = null,
  currentEffort = null,
  hasPendingConfigOverride = false,
  isBusy,
  modKey = '⌘',
  repoPath,
  highlightHeadCardId = null,
  highlightPreviewLabel = null,
  editingCardId = null,
  steerStatuses = {},
  onOpenFile,
  onPreviewImage,
  onSendNow,
  onSendAll,
  onResumeQueue,
  onClearQueue,
  onDeleteCard,
  onMoveCard,
  onRequestEditInComposer,
}) => {
  const [expandedAll, setExpandedAll] = useState(false);
  const [sendingCardIds, setSendingCardIds] = useState<Record<string, boolean>>({});
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [dragOverInfo, setDragOverInfo] = useState<{
    targetId: string;
    position: 'before' | 'after';
  } | null>(null);

  useEffect(() => {
    setExpandedAll(false);
  }, [threadId]);

  const visibleCards = useMemo(
    () => filterVisibleQueuedCards(snapshot?.cards, renderedUserItemIds),
    [snapshot?.cards, renderedUserItemIds],
  );

  const displayedCards = useMemo(() => {
    if (expandedAll || visibleCards.length <= MAX_VISIBLE_QUEUED_CARDS) {
      return visibleCards;
    }
    return visibleCards.slice(0, MAX_VISIBLE_QUEUED_CARDS);
  }, [expandedAll, visibleCards]);

  const hiddenOverflowCount = Math.max(0, visibleCards.length - displayedCards.length);

  const triggerSendNow = useCallback(
    async (cardId: string, mode: QueuedSendNowMode) => {
      if (sendingCardIds[cardId]) return;
      setSendingCardIds((prev) => ({ ...prev, [cardId]: true }));
      try {
        await onSendNow(threadId, cardId, mode);
      } finally {
        setSendingCardIds((prev) => {
          if (!prev[cardId]) return prev;
          const next = { ...prev };
          delete next[cardId];
          return next;
        });
      }
    },
    [onSendNow, sendingCardIds, threadId],
  );

  const waitingCards = useMemo(
    () => visibleCards.filter((c) => c.state === 'waiting'),
    [visibleCards],
  );

  const effectiveActiveModelConfig = useMemo<ActiveSessionModelConfig>(
    () => ({
      model: normalizeConfigValue(snapshot?.activeModel) ?? normalizeConfigValue(currentModel),
      effort: normalizeConfigValue(snapshot?.activeEffort) ?? normalizeConfigValue(currentEffort),
    }),
    [snapshot?.activeModel, snapshot?.activeEffort, currentModel, currentEffort],
  );

  const activeSteerPills = useMemo(
    () => Object.values(steerStatuses).filter((s) => s.threadId === threadId),
    [steerStatuses, threadId],
  );

  if (visibleCards.length === 0 && activeSteerPills.length === 0) {
    return null;
  }

  const pause = snapshot?.queuePause ?? null;
  const blockedByInteraction = Boolean(snapshot?.blockedByInteraction);
  const hasReturned = visibleCards.some(
    (c) => c.state === 'returned' || c.holdReason === 'send_failed',
  );
  const showHeader =
    visibleCards.length >= 2 ||
    Boolean(pause) ||
    blockedByInteraction ||
    hasReturned ||
    Boolean(snapshot?.editingBlockedFromId) ||
    Boolean(editingCardId);

  const headerStatusText = (() => {
    if (blockedByInteraction) {
      return `等待处理权限或提问 · ${visibleCards.length} 条`;
    }
    if (pause) {
      return `已暂停 · ${PAUSE_REASON_LABELS[pause.reason] ?? pause.reason}`;
    }
    if (editingCardId || snapshot?.editingBlockedFromId) {
      return `编辑锁定中 · ${visibleCards.length} 条`;
    }
    if (hasReturned && waitingCards.length === 0) {
      return `发送失败 · ${visibleCards.length} 条待处理`;
    }
    return `排队中 · ${visibleCards.length} 条`;
  })();

  const batchBlockReason = snapshot?.batchBlock ?? null;
  const batchBlockTip = describeBatchBlockReason(batchBlockReason);
  const canClickSendAll = waitingCards.length >= 2 && !batchBlockReason && !isBusy && !editingCardId;

  const editingBlockIdx = (() => {
    const targetId = editingCardId ?? snapshot?.editingBlockedFromId ?? null;
    if (!targetId) return -1;
    return visibleCards.findIndex((c) => c.id === targetId);
  })();

  const handleMoveByOffset = (cardIdx: number, delta: -1 | 1) => {
    const targetIdx = cardIdx + delta;
    if (targetIdx < 0 || targetIdx >= visibleCards.length) return;
    const card = visibleCards[cardIdx];
    const neighbor = visibleCards[targetIdx];
    if (delta < 0) {
      void onMoveCard(threadId, card.id, neighbor.id, null);
    } else {
      void onMoveCard(threadId, card.id, null, neighbor.id);
    }
  };

  return (
    <div
      className="queued-feed-section"
      data-queued-section="true"
      aria-label="待发送消息队列"
    >
      {/* Active mid-turn steer read-point status pills */}
      {activeSteerPills.length > 0 && (
        <div className="steer-status-strip">
          {activeSteerPills.map((st) => (
            <div
              key={st.messageId}
              className={`steer-status-pill phase-${st.phase}`}
              title={st.textPreview ? `中途注入：${st.textPreview}` : undefined}
            >
              <Zap size={11} strokeWidth={1.75} />
              <span className="steer-status-phase">{STEER_PHASE_LABELS[st.phase]}</span>
              {st.textPreview && (
                <span className="steer-status-preview">“{st.textPreview}”</span>
              )}
            </div>
          ))}
        </div>
      )}

      {/* Lightweight Queued Section Header */}
      {showHeader && visibleCards.length > 0 && (
        <div
          className={`queued-section-header ${
            pause || blockedByInteraction || hasReturned ? 'is-paused' : ''
          }`}
        >
          <span className="queued-section-title">
            {blockedByInteraction || hasReturned ? (
              <CircleAlert size={12} strokeWidth={1.75} />
            ) : (
              <Clock size={12} strokeWidth={1.75} />
            )}
            <span>{headerStatusText}</span>
          </span>

          <div className="queued-section-actions">
            {pause && !blockedByInteraction && !isBusy && waitingCards.length > 0 && (
              <button
                type="button"
                className="queued-header-btn primary"
                onClick={() => void onResumeQueue(threadId)}
              >
                <Play size={11} strokeWidth={1.75} />
                <span>继续排队</span>
              </button>
            )}

            {waitingCards.length >= 2 && snapshot && (
              <button
                type="button"
                className="queued-header-btn"
                disabled={!canClickSendAll}
                title={
                  canClickSendAll
                    ? `将 ${waitingCards.length} 条排队消息合并为一条立即发送`
                    : batchBlockTip ?? '当前不可合并发送'
                }
                onClick={() =>
                  void onSendAll(
                    threadId,
                    snapshot.batchRevision,
                    waitingCards.map((c) => c.id),
                  )
                }
              >
                <Send size={11} strokeWidth={1.75} />
                <span>全部合并发送</span>
              </button>
            )}

            <button
              type="button"
              className="queued-header-btn danger"
              title="清空所有排队中的消息"
              onClick={() => void onClearQueue(threadId)}
            >
              <Trash size={11} strokeWidth={1.75} />
              <span>清空</span>
            </button>
          </div>
        </div>
      )}

      {/* Dashed Borderless-Fill Rounded-2xl Bubbles (capped at 3 visible unless expanded) */}
      {displayedCards.map((card, idx) => {
        const isEditingThis = editingCardId === card.id;
        const isLeasedByOther = Boolean(card.editingBy && !isEditingThis);
        const isFrozenBehindEdit = editingBlockIdx >= 0 && idx > editingBlockIdx;
        const isReturned = card.state === 'returned' || card.holdReason === 'send_failed';
        const isDispatched = card.state === 'dispatched';
        const isPausedCard =
          Boolean(pause) &&
          card.state === 'waiting' &&
          card.queuedSeq <= (pause?.pauseSeq ?? 0) &&
          !(pause?.reason === 'stopped' && card.source === 'agent_wake');
        const isHighlightedPreview = highlightHeadCardId === card.id;

        const trueSteerEligible =
          snapshot != null &&
          canCardSteerNow(
            card,
            snapshot,
            currentEngine,
            currentCustomAgentId,
            hasPendingConfigOverride,
            effectiveActiveModelConfig,
          );

        const isCrossEngine = card.engine !== currentEngine;
        const hasConfigChange = hasQueuedCardConfigChange(card, effectiveActiveModelConfig);
        const canReorder = visibleCards.length >= 2 && !isEditingThis && !isDispatched;

        const statusLabel = (() => {
          if (isDispatched) return '正在发送…';
          if (isEditingThis) return '正在主输入框编辑（已锁定队列）';
          if (isLeasedByOther) return '另一窗口正在编辑…';
          if (isReturned) return '发送失败';
          if (isFrozenBehindEdit) return '等待上方编辑完成';
          if (blockedByInteraction) return '等待确认后发送';
          if (isPausedCard) return '已暂停排队';
          return visibleCards.length > 1 ? `待发送 #${idx + 1}` : '待发送';
        })();

        const actionSpec: {
          label: string;
          title: string;
          mode: QueuedSendNowMode;
          icon: 'retry' | 'steer' | 'interrupt' | 'send';
        } = isReturned
          ? {
              label: '重试',
              title: '重新发送这条消息',
              mode: 'retry',
              icon: 'retry',
            }
          : !isBusy
          ? {
              label: '发送',
              title: '立即发送这条消息',
              mode: 'send',
              icon: 'send',
            }
          : trueSteerEligible
          ? {
              label: '注入',
              title: '不打断当前轮，直接中途注入给运行中的智能体',
              mode: 'steer',
              icon: 'steer',
            }
          : {
              label: '打断并发送',
              title: isCrossEngine
                ? '停止当前回复、切换引擎并立即发送'
                : '停止当前回复并立即发送这条消息',
              mode: 'interrupt',
              icon: 'interrupt',
            };

        const dragClass =
          dragOverInfo?.targetId === card.id
            ? dragOverInfo.position === 'before'
              ? 'drag-over-before'
              : 'drag-over-after'
            : '';

        return (
          <div
            key={card.id}
            className={`msg-user queued queued-dashed-row ${isReturned ? 'is-returned' : ''} ${
              isFrozenBehindEdit ? 'is-frozen-behind-edit' : ''
            } ${isEditingThis ? 'is-editing' : ''} ${
              isHighlightedPreview ? 'is-mod-preview' : ''
            } ${draggingId === card.id ? 'is-dragging' : ''} ${dragClass}`}
            draggable={canReorder}
            onDragStart={(e) => {
              if (!canReorder) return;
              setDraggingId(card.id);
              e.dataTransfer.effectAllowed = 'move';
              e.dataTransfer.setData('text/plain', card.id);
            }}
            onDragOver={(e) => {
              if (!draggingId || draggingId === card.id || isDispatched) return;
              e.preventDefault();
              const rect = e.currentTarget.getBoundingClientRect();
              const pos = e.clientY < rect.top + rect.height / 2 ? 'before' : 'after';
              setDragOverInfo({ targetId: card.id, position: pos });
            }}
            onDragLeave={() => {
              setDragOverInfo((prev) => (prev?.targetId === card.id ? null : prev));
            }}
            onDrop={(e) => {
              e.preventDefault();
              const srcId = draggingId || e.dataTransfer.getData('text/plain');
              const info = dragOverInfo;
              setDraggingId(null);
              setDragOverInfo(null);
              if (!srcId || srcId === card.id) return;
              if (info?.position === 'before') {
                void onMoveCard(threadId, srcId, card.id, null);
              } else {
                void onMoveCard(threadId, srcId, null, card.id);
              }
            }}
            onDragEnd={() => {
              setDraggingId(null);
              setDragOverInfo(null);
            }}
          >
            <div
              className={`msg-bubble queued queued-dashed-bubble ${isReturned ? 'is-returned' : ''} ${
                isEditingThis ? 'is-editing' : ''
              }`}
              onDoubleClick={() => {
                if (!isEditingThis && !isDispatched && onRequestEditInComposer) {
                  void onRequestEditInComposer(card);
                }
              }}
              title={
                !isEditingThis && !isDispatched
                  ? '点击编辑按钮或双击，将此条消息回填至主输入框编辑'
                  : undefined
              }
            >
              {(isCrossEngine || hasConfigChange || isHighlightedPreview) && (
                <div className="msg-queued-badges">
                  {isHighlightedPreview && (
                    <span className="msg-queued-badge accent">
                      {highlightPreviewLabel || `${modKey}↵ 立即执行`}
                    </span>
                  )}
                  {isCrossEngine && (
                    <span className="msg-queued-badge">
                      将切换至 {ENGINE_META[card.engine]?.name ?? card.engine}
                    </span>
                  )}
                  {hasConfigChange && (
                    <span className="msg-queued-badge">将应用新模型配置</span>
                  )}
                </div>
              )}

              <MessageAttachmentsRow
                attachments={card.attachments}
                repoPath={repoPath}
                onOpenFile={onOpenFile}
                onPreviewImage={onPreviewImage}
              />
              {(card.mention || card.text) && (
                <div className="msg-user-text">
                  {card.mention && <span className="mention-ink">{card.mention} </span>}
                  {renderUserTextWithImageRefs(card.text, card.attachments, onPreviewImage)}
                </div>
              )}
              {isReturned && card.returnedReason && (
                <div className="msg-queued-error-note">
                  <CircleAlert size={12} strokeWidth={1.75} />
                  <span>{card.returnedReason}</span>
                </div>
              )}
            </div>

            <div className="msg-queued-bar">
              <span className={`msg-queued-status ${isReturned ? 'is-error' : ''}`}>
                {isReturned ? (
                  <CircleAlert size={11} strokeWidth={1.75} />
                ) : (
                  <Clock size={11} strokeWidth={1.75} />
                )}
                <span>{statusLabel}</span>
              </span>

              {!isDispatched && (
                <div className="msg-queued-actions">
                  {canReorder && (
                    <div className="msg-queued-reorder-group">
                      <button
                        type="button"
                        className="icon-btn xs"
                        disabled={idx === 0}
                        title="上移一条"
                        aria-label="上移待发送消息"
                        onClick={() => handleMoveByOffset(idx, -1)}
                      >
                        <ChevronUp size={12} strokeWidth={1.75} />
                      </button>
                      <button
                        type="button"
                        className="icon-btn xs"
                        disabled={idx === visibleCards.length - 1}
                        title="下移一条"
                        aria-label="下移待发送消息"
                        onClick={() => handleMoveByOffset(idx, 1)}
                      >
                        <ChevronDown size={12} strokeWidth={1.75} />
                      </button>
                    </div>
                  )}

                  <button
                    type="button"
                    className={`link-btn ${actionSpec.icon === 'steer' ? 'is-steer' : ''}`}
                    disabled={
                      blockedByInteraction ||
                      isEditingThis ||
                      Boolean(sendingCardIds[card.id])
                    }
                    title={
                      blockedByInteraction
                        ? '请先处理待确认的权限审批或提问'
                        : actionSpec.title
                    }
                    onClick={() => void triggerSendNow(card.id, actionSpec.mode)}
                  >
                    {actionSpec.icon === 'retry' ? (
                      <RotateCw size={11} strokeWidth={1.75} />
                    ) : actionSpec.icon === 'send' ? (
                      <Send size={11} strokeWidth={1.75} />
                    ) : (
                      <Zap size={11} strokeWidth={1.75} />
                    )}
                    <span>{actionSpec.label}</span>
                  </button>

                  {onRequestEditInComposer && (
                    <button
                      type="button"
                      className={`icon-btn xs ${isEditingThis ? 'active' : ''}`}
                      title="回填至主输入框编辑（空输入框按 ↑ 也可快速编辑）"
                      aria-label="编辑待发送消息"
                      onClick={() => void onRequestEditInComposer(card)}
                    >
                      <Pencil size={12} strokeWidth={1.75} />
                    </button>
                  )}

                  <button
                    type="button"
                    className="icon-btn xs danger"
                    title="取消这条待发送消息"
                    aria-label="取消待发送消息"
                    onClick={() => void onDeleteCard(threadId, card.id)}
                  >
                    <X size={12} strokeWidth={1.75} />
                  </button>
                </div>
              )}
            </div>
          </div>
        );
      })}

      {/* Overflow Fold/Expand Toggle when > 3 queued cards */}
      {visibleCards.length > MAX_VISIBLE_QUEUED_CARDS && (
        <div className="queued-overflow-toggle-wrap">
          <button
            type="button"
            className="queued-overflow-toggle"
            onClick={() => setExpandedAll((v) => !v)}
          >
            {expandedAll ? (
              <>
                <ChevronUp size={12} strokeWidth={1.75} />
                <span>收起至前 {MAX_VISIBLE_QUEUED_CARDS} 条排队消息</span>
              </>
            ) : (
              <>
                <ChevronDown size={12} strokeWidth={1.75} />
                <span>展开其余 {hiddenOverflowCount} 条排队消息</span>
              </>
            )}
          </button>
        </div>
      )}
    </div>
  );
};

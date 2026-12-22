import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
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
} from 'kubai-icons-react/line';
import {
  removeAttachmentAndSyncSeq,
  removeImagePlaceholderFromText,
  resolveImageIndexList,
} from '../lib/imagePlaceholders';
import { useImeGuard } from '../lib/ime';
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
    model: normalizeConfigValue(snapshot.activeModel) ?? normalizeConfigValue(activeModelConfig?.model),
    effort: normalizeConfigValue(snapshot.activeEffort) ?? normalizeConfigValue(activeModelConfig?.effort),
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
  /** Optional scroll container ref used for IntersectionObserver to drive the floating queue pill. */
  feedRef?: React.RefObject<HTMLDivElement | null>;
  /** Highlighted head card ID during 150ms Cmd/Ctrl hold preview with empty composer. */
  highlightHeadCardId?: string | null;
  highlightPreviewLabel?: string | null;
  /** Live steer read-point statuses keyed by messageId. */
  steerStatuses?: Record<string, AcpSteerStatusEvent>;
  onVisibilityChange?: (visible: boolean) => void;
  onOpenFile?: (path: string) => void;
  onPreviewImage?: (att: PromptAttachment) => void;
  onSendNow: (threadId: string, messageId: string, mode: QueuedSendNowMode) => void | Promise<void>;
  onSendAll: (threadId: string, expectedRevision: number, messageIds: string[]) => void | Promise<void>;
  onResumeQueue: (threadId: string) => void | Promise<void>;
  onClearQueue: (threadId: string) => void | Promise<void>;
  onDeleteCard: (threadId: string, messageId: string) => void | Promise<void>;
  onMoveCard: (
    threadId: string,
    messageId: string,
    beforeId?: string | null,
    afterId?: string | null,
  ) => void | Promise<void>;
  onManageEditLease: (
    threadId: string,
    messageId: string,
    editorId: string,
    action: 'acquire' | 'renew' | 'release',
    expectedFingerprint?: string,
  ) => Promise<{ ok: boolean; reason?: string | null }>;
  onSaveEdit: (
    threadId: string,
    messageId: string,
    expectedFingerprint: string,
    text: string,
    attachments: PromptAttachment[],
    editorId: string,
  ) => Promise<{ updated: boolean; conflictReason?: string | null }>;
  onRecoverConflictToComposer?: (text: string, reason: string) => void;
}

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
  feedRef,
  highlightHeadCardId = null,
  highlightPreviewLabel = null,
  steerStatuses = {},
  onVisibilityChange,
  onOpenFile,
  onPreviewImage,
  onSendNow,
  onSendAll,
  onResumeQueue,
  onClearQueue,
  onDeleteCard,
  onMoveCard,
  onManageEditLease,
  onSaveEdit,
  onRecoverConflictToComposer,
}) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const editorIdRef = useRef<string>(
    `ed-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
  );
  const editTextareaRef = useRef<HTMLTextAreaElement | null>(null);
  const editIme = useImeGuard();

  const [editingCardId, setEditingCardId] = useState<string | null>(null);
  const [editingFingerprint, setEditingFingerprint] = useState<string>('');
  const [editingText, setEditingText] = useState<string>('');
  const [editingAttachments, setEditingAttachments] = useState<PromptAttachment[]>([]);
  const editingImageIndexList = useMemo(
    () => resolveImageIndexList(editingAttachments),
    [editingAttachments],
  );
  const [savingEdit, setSavingEdit] = useState(false);
  const [sendingCardIds, setSendingCardIds] = useState<Record<string, boolean>>({});

  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [dragOverInfo, setDragOverInfo] = useState<{
    targetId: string;
    position: 'before' | 'after';
  } | null>(null);

  const visibleCards = useMemo(
    () => filterVisibleQueuedCards(snapshot?.cards, renderedUserItemIds),
    [snapshot?.cards, renderedUserItemIds],
  );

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

  // Release any active edit lease when switching threads or unmounting.
  const activeEditRef = useRef<{ threadId: string; cardId: string } | null>(null);
  useEffect(() => {
    activeEditRef.current = editingCardId ? { threadId, cardId: editingCardId } : null;
  }, [threadId, editingCardId]);

  useEffect(() => {
    setEditingCardId(null);
    setEditingText('');
    setEditingAttachments([]);
    setEditingFingerprint('');
    return () => {
      const cur = activeEditRef.current;
      if (cur) {
        void onManageEditLease(cur.threadId, cur.cardId, editorIdRef.current, 'release').catch(
          () => {},
        );
      }
    };
  }, [threadId, onManageEditLease]);

  // Renew edit lease every 30s while an inline bubble editor is open.
  useEffect(() => {
    if (!editingCardId) return;
    const timer = window.setInterval(() => {
      void onManageEditLease(
        threadId,
        editingCardId,
        editorIdRef.current,
        'renew',
        editingFingerprint,
      ).catch(() => {});
    }, 30_000);
    return () => window.clearInterval(timer);
  }, [threadId, editingCardId, editingFingerprint, onManageEditLease]);

  // Observe whether the queued bubbles section is currently visible inside the chat feed scroll container.
  useEffect(() => {
    if (!onVisibilityChange) return;
    if (visibleCards.length === 0) {
      onVisibilityChange(true);
      return;
    }
    const target = containerRef.current;
    if (!target || typeof IntersectionObserver === 'undefined') {
      onVisibilityChange(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        const entry = entries[0];
        if (entry) {
          onVisibilityChange(entry.isIntersecting);
        }
      },
      {
        root: feedRef?.current ?? null,
        threshold: 0.05,
      },
    );
    observer.observe(target);
    return () => observer.disconnect();
  }, [visibleCards.length, feedRef, onVisibilityChange]);

  const startInlineEdit = useCallback(
    async (card: QueuedMessageCard) => {
      if (card.state === 'dispatched') return;
      // Release previous lease if switching directly from another card
      if (editingCardId && editingCardId !== card.id) {
        await onManageEditLease(threadId, editingCardId, editorIdRef.current, 'release').catch(
          () => {},
        );
      }
      const leaseRes = await onManageEditLease(
        threadId,
        card.id,
        editorIdRef.current,
        'acquire',
        card.bodyFingerprint,
      );
      if (!leaseRes.ok) {
        if (leaseRes.reason === 'already_sent') {
          onRecoverConflictToComposer?.(card.text, '这条消息已被发出，无法再编辑');
        }
        return;
      }
      setEditingCardId(card.id);
      setEditingFingerprint(card.bodyFingerprint);
      setEditingText(card.text);
      setEditingAttachments(card.attachments ?? []);
      window.requestAnimationFrame(() => {
        const el = editTextareaRef.current;
        if (el) {
          el.focus();
          el.setSelectionRange(el.value.length, el.value.length);
        }
      });
    },
    [editingCardId, onManageEditLease, onRecoverConflictToComposer, threadId],
  );

  const cancelInlineEdit = useCallback(async () => {
    const cid = editingCardId;
    setEditingCardId(null);
    setEditingText('');
    setEditingAttachments([]);
    setEditingFingerprint('');
    if (cid) {
      await onManageEditLease(threadId, cid, editorIdRef.current, 'release').catch(() => {});
    }
  }, [editingCardId, onManageEditLease, threadId]);

  const commitInlineEdit = useCallback(async () => {
    if (!editingCardId || savingEdit) return;
    if (!editingText.trim() && editingAttachments.length === 0) {
      return;
    }
    setSavingEdit(true);
    try {
      const res = await onSaveEdit(
        threadId,
        editingCardId,
        editingFingerprint,
        editingText,
        editingAttachments,
        editorIdRef.current,
      );
      if (res.updated) {
        setEditingCardId(null);
        setEditingText('');
        setEditingAttachments([]);
        setEditingFingerprint('');
      } else {
        const reasonText =
          res.conflictReason === 'already_sent'
            ? '这条消息刚刚已被自动发出，已将你的修改安全保留在输入框中'
            : '排队消息在编辑期间发生了变更，已将你的修改保留在输入框中';
        const draftCopy = editingText;
        setEditingCardId(null);
        setEditingText('');
        setEditingAttachments([]);
        setEditingFingerprint('');
        onRecoverConflictToComposer?.(draftCopy, reasonText);
      }
    } finally {
      setSavingEdit(false);
    }
  }, [
    editingCardId,
    editingFingerprint,
    editingText,
    editingAttachments,
    savingEdit,
    onSaveEdit,
    onRecoverConflictToComposer,
    threadId,
  ]);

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
    Boolean(snapshot?.editingBlockedFromId);

  const headerStatusText = (() => {
    if (blockedByInteraction) {
      return `等待处理权限或提问 · ${visibleCards.length} 条`;
    }
    if (pause) {
      return `已暂停 · ${PAUSE_REASON_LABELS[pause.reason] ?? pause.reason}`;
    }
    if (snapshot?.editingBlockedFromId) {
      return `编辑锁定中 · ${visibleCards.length} 条`;
    }
    if (hasReturned && waitingCards.length === 0) {
      return `发送失败 · ${visibleCards.length} 条待处理`;
    }
    return `排队中 · ${visibleCards.length} 条`;
  })();

  const batchBlockReason = snapshot?.batchBlock ?? null;
  const batchBlockTip = describeBatchBlockReason(batchBlockReason);
  const canClickSendAll = waitingCards.length >= 2 && !batchBlockReason && !isBusy;

  const editingBlockIdx = snapshot?.editingBlockedFromId
    ? visibleCards.findIndex((c) => c.id === snapshot.editingBlockedFromId)
    : -1;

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
      ref={containerRef}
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
              <Zap size={11} strokeWidth={1.7} trigger="none" />
              <span className="steer-status-phase">{STEER_PHASE_LABELS[st.phase]}</span>
              {st.textPreview && (
                <span className="steer-status-preview">“{st.textPreview}”</span>
              )}
            </div>
          ))}
        </div>
      )}

      {/* Lightweight Queued Section Header (>= 2 cards, paused, blocked, or editing) */}
      {showHeader && visibleCards.length > 0 && (
        <div
          className={`queued-section-header ${
            pause || blockedByInteraction || hasReturned ? 'is-paused' : ''
          }`}
        >
          <span className="queued-section-title">
            {blockedByInteraction || hasReturned ? (
              <CircleAlert size={12} strokeWidth={1.7} trigger="none" />
            ) : (
              <Clock size={12} strokeWidth={1.7} trigger="none" />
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
                <Play size={11} strokeWidth={1.7} trigger="none" />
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
                <Send size={11} strokeWidth={1.7} trigger="none" />
                <span>全部合并发送</span>
              </button>
            )}

            <button
              type="button"
              className="queued-header-btn danger"
              title="清空所有排队中的消息"
              onClick={() => void onClearQueue(threadId)}
            >
              <Trash size={11} strokeWidth={1.6} trigger="none" />
              <span>清空</span>
            </button>
          </div>
        </div>
      )}

      {/* In-Conversation Right-Aligned Dashed Bubbles */}
      {visibleCards.map((card, idx) => {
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
          if (isEditingThis) return '编辑中（已锁定后续顺序）';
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
            className={`msg-user queued ${isReturned ? 'is-returned' : ''} ${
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
              className={`msg-bubble queued ${isReturned ? 'is-returned' : ''} ${
                isEditingThis ? 'is-editing' : ''
              }`}
              onDoubleClick={() => {
                if (!isEditingThis && !isDispatched) {
                  void startInlineEdit(card);
                }
              }}
              title={
                !isEditingThis && !isDispatched ? '双击气泡可直接原地编辑' : undefined
              }
            >
              {/* Inline badges (cross-engine / config change / preview) */}
              {(isCrossEngine ||
                hasConfigChange ||
                isHighlightedPreview) && (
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

              {isEditingThis ? (
                <div className="msg-queued-editor">
                  {editingAttachments.length > 0 && (
                    <div className="msg-queued-editor-atts">
                      {editingAttachments.map((att, idx) => {
                        const imgIdx =
                          att.kind === 'image' ? editingImageIndexList[idx] : null;
                        return (
                        <span key={att.id} className="msg-queued-att-chip">
                          {imgIdx !== null && (
                            <span className="msg-queued-att-idx">#{imgIdx}</span>
                          )}
                          <span className="msg-queued-att-name">{att.name}</span>
                          <button
                            type="button"
                            className="icon-btn xs"
                            title="移除附件"
                            onClick={() => {
                              setEditingAttachments((prev) =>
                                removeAttachmentAndSyncSeq(prev, att.id).nextAttachments,
                              );
                              if (imgIdx !== null) {
                                setEditingText((prevText) =>
                                  removeImagePlaceholderFromText(prevText, imgIdx).nextText,
                                );
                              }
                            }}
                          >
                            <X size={11} strokeWidth={1.7} trigger="none" />
                          </button>
                        </span>
                        );
                      })}
                    </div>
                  )}
                  <textarea
                    ref={editTextareaRef}
                    className="msg-queued-textarea"
                    rows={Math.min(8, Math.max(2, editingText.split('\n').length))}
                    value={editingText}
                    onChange={(e) => setEditingText(e.target.value)}
                    {...editIme.compositionProps}
                    onKeyDown={(e) => {
                      if (editIme.handleImeKeyDown(e)) return;
                      if (e.key === 'Escape') {
                        e.preventDefault();
                        void cancelInlineEdit();
                      } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                        e.preventDefault();
                        void commitInlineEdit();
                      }
                    }}
                    placeholder="编辑待发送内容…"
                    aria-label="编辑排队消息"
                  />
                  <div className="msg-queued-editor-footer">
                    <span className="msg-queued-editor-hint">
                      编辑期间已自动锁定队列顺序
                    </span>
                    <div className="msg-queued-editor-btns">
                      <button
                        type="button"
                        className="queued-header-btn"
                        disabled={savingEdit}
                        onClick={() => void cancelInlineEdit()}
                      >
                        <span>取消 (Esc)</span>
                      </button>
                      <button
                        type="button"
                        className="queued-header-btn primary"
                        disabled={
                          savingEdit ||
                          (!editingText.trim() && editingAttachments.length === 0)
                        }
                        onClick={() => void commitInlineEdit()}
                      >
                        <Check size={11} strokeWidth={1.8} trigger="none" />
                        <span>保存 ({modKey}↵)</span>
                      </button>
                    </div>
                  </div>
                </div>
              ) : (
                <>
                  <MessageAttachmentsRow
                    attachments={card.attachments}
                    repoPath={repoPath}
                    onOpenFile={onOpenFile}
                    onPreviewImage={onPreviewImage}
                  />
                  {(card.mention || card.text) && (
                    <div className="msg-user-text">
                      {card.mention && (
                        <span className="mention-ink">{card.mention} </span>
                      )}
                      {renderUserTextWithImageRefs(card.text, card.attachments, onPreviewImage)}
                    </div>
                  )}
                  {isReturned && card.returnedReason && (
                    <div className="msg-queued-error-note">
                      <CircleAlert size={12} strokeWidth={1.7} trigger="none" />
                      <span>{card.returnedReason}</span>
                    </div>
                  )}
                </>
              )}
            </div>

            {/* Action Bar below the right-aligned dashed bubble */}
            {!isEditingThis && (
              <div className="msg-queued-bar">
                <span className={`msg-queued-status ${isReturned ? 'is-error' : ''}`}>
                  {isReturned ? (
                    <CircleAlert size={11} strokeWidth={1.6} trigger="none" />
                  ) : (
                    <Clock size={11} strokeWidth={1.6} trigger="none" />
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
                          <ChevronUp size={12} strokeWidth={1.7} trigger="none" />
                        </button>
                        <button
                          type="button"
                          className="icon-btn xs"
                          disabled={idx === visibleCards.length - 1}
                          title="下移一条"
                          aria-label="下移待发送消息"
                          onClick={() => handleMoveByOffset(idx, 1)}
                        >
                          <ChevronDown size={12} strokeWidth={1.7} trigger="none" />
                        </button>
                      </div>
                    )}

                    <button
                      type="button"
                      className={`link-btn ${
                        actionSpec.icon === 'steer' ? 'is-steer' : ''
                      }`}
                      disabled={blockedByInteraction || Boolean(sendingCardIds[card.id])}
                      title={
                        blockedByInteraction
                          ? '请先处理待确认的权限审批或提问'
                          : actionSpec.title
                      }
                      onClick={() => void triggerSendNow(card.id, actionSpec.mode)}
                    >
                      {actionSpec.icon === 'retry' ? (
                        <RotateCw size={11} strokeWidth={1.7} trigger="none" />
                      ) : actionSpec.icon === 'send' ? (
                        <Send size={11} strokeWidth={1.6} trigger="none" />
                      ) : (
                        <Zap size={11} strokeWidth={1.6} trigger="none" />
                      )}
                      <span>{actionSpec.label}</span>
                    </button>

                    <button
                      type="button"
                      className="icon-btn xs"
                      title="气泡内原地编辑"
                      aria-label="编辑待发送消息"
                      onClick={() => void startInlineEdit(card)}
                    >
                      <Pencil size={12} strokeWidth={1.6} trigger="none" />
                    </button>

                    <button
                      type="button"
                      className="icon-btn xs danger"
                      title="取消这条待发送消息"
                      aria-label="取消待发送消息"
                      onClick={() => void onDeleteCard(threadId, card.id)}
                    >
                      <X size={12} strokeWidth={1.6} trigger="none" />
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
};

export interface QueuedFloatingPillProps {
  visibleCount: number;
  pausedReason?: QueuePauseReason | null;
  blockedByInteraction?: boolean;
  returnedCount?: number;
  onJumpToQueue: () => void;
}

export const QueuedFloatingPill: React.FC<QueuedFloatingPillProps> = ({
  visibleCount,
  pausedReason,
  blockedByInteraction,
  returnedCount = 0,
  onJumpToQueue,
}) => {
  if (visibleCount <= 0) return null;
  const label = blockedByInteraction
    ? `${visibleCount} 条等待确认`
    : pausedReason
    ? `${visibleCount} 条已暂停`
    : returnedCount > 0 && returnedCount === visibleCount
    ? `${returnedCount} 条发送失败待重试`
    : `${visibleCount} 条待发送`;

  return (
    <div className="queued-floating-pill-wrap">
      <button
        type="button"
        className={`queued-floating-pill ${
          pausedReason || blockedByInteraction || returnedCount > 0 ? 'is-attention' : ''
        }`}
        onClick={onJumpToQueue}
        title="跳转到底部待发送消息气泡"
      >
        <ChevronDown size={13} strokeWidth={1.8} trigger="none" />
        <span>{label}</span>
      </button>
    </div>
  );
};

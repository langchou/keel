import React, { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowUpRight,
  Brain,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CircleStop,
  FileDiff,
  Folder,
  GitBranch,
  GitFork,
  Layers,
  LoaderCircle,
  MessageCircleQuestion,
  PanelRightClose,
  PanelRightOpen,
  Plus,
  RotateCw,
  Send,
  Server,
  Wrench,
} from 'lucide-react';
import { sanitizeAssistantDisplayText } from '../lib/assistantSanitize';
import { flushComposerDrafts, usePersistedDraftText } from '../lib/composerDraftStore';
import { syncAutoGrowTextarea, useImeGuard } from '../lib/ime';
import { ipc } from '../lib/ipc';
import {
  createInitialOverviewRailState,
  getSubthreadOverviewRailToggleCopy,
  reconcileOverviewRailStateForScope,
  reduceOverviewRailState,
  resolveEffectiveOverviewRailOpen,
  SUBTHREAD_OVERVIEW_RAIL_DOCK_MIN_WIDTH,
  type SubthreadOverviewRailState,
} from '../lib/subthreadOverviewRail';
import {
  hydrateThreadLiveStream,
  useThreadActiveSessionId,
  useThreadStreamSnapshot,
} from '../lib/streamStore';
import {
  formatCacheTooltip,
  formatCompactTokens,
  formatDurationMs,
  formatMetricsBreakdownTooltip,
  formatTps,
  formatTtft,
  hasVisibleTurnMetrics,
} from '../lib/telemetry';
import type { AcpPlanEntry, EngineId, ProjectRun } from '../types/ipc';
import type { DelegationCardItem } from './DelegationCard';
import { LiveStreamView, ThoughtDisclosure, ToolCallRows } from './LiveStreamView';
import { MarkdownContent } from './MarkdownContent';
import { AnchoredPopover } from './motion/Overlays';
import { MessageAttachmentsRow, renderUserTextWithImageRefs } from './PromptAttachments';
import { ENGINE_META, EngineLogo, ModelLogo } from './VendorLogo';

interface ChildThreadStagePanelProps {
  childThreads: ProjectRun[];
  selectedChildId: string | null;
  parentStreamCards?: DelegationCardItem[];
  planEntriesByThread?: Record<string, AcpPlanEntry[]>;
  onHydratePlanEntries?: (threadId: string, entries: AcpPlanEntry[]) => void;
  onSelectChild: (childThreadId: string | null) => void;
  onOpenInMain: (childThreadId: string) => void;
  onOpenDiff: (child: ProjectRun) => void;
  onSendMessage: (childThreadId: string, text: string) => Promise<void>;
  onReplyQuestion: (childThreadId: string, questionId: string, answer: string) => Promise<void>;
  onCancelChild: (childThreadId: string) => void;
  onRetryChild?: (childThreadId: string) => Promise<void> | void;
  onStopAllChildren: () => void;
  onOpenFile: (localPath: string) => void;
  onOpenDelegateModal: () => void;
  /** Jump back to the parent Todo detail in RightStage `事项` tab (`1:N` reverse navigation). */
  onOpenTodo?: (todoRef: string) => void;
}

function extractCompactPreview(raw: string, maxLen = 150): string {
  const clean = raw.replace(/\r\n/g, '\n').trim();
  if (!clean) return '';
  const lines = clean
    .split('\n')
    .map((l) => l.replace(/^#{1,4}\s+/, '').replace(/[*`>]/g, '').trim())
    .filter(Boolean);
  if (!lines.length) return '';
  const candidate = lines[lines.length - 1];
  if (candidate.length <= maxLen) return candidate;
  return `${candidate.slice(0, maxLen - 1).trimEnd()}…`;
}

function resolveChildMeta(child: ProjectRun, linkedCard?: DelegationCardItem) {
  const engine: EngineId =
    child.delegatedEngine ?? linkedCard?.engine ?? child.acpEngine ?? 'AGY';
  const model = child.delegatedModel ?? linkedCard?.model ?? null;
  const effort = child.delegatedEffort ?? linkedCard?.effort ?? null;
  const role = child.delegatedRole ?? linkedCard?.role ?? '子任务';
  const status = child.delegatedStatus ?? linkedCard?.status ?? 'running';
  const isWorktree = Boolean(child.worktreePath || linkedCard?.isolation === 'worktree');
  const branchLabel = child.branchName || linkedCard?.branch || (isWorktree ? 'worktree' : null);
  const repoName = linkedCard?.repoName ?? null;
  const nodeName = linkedCard?.nodeName ?? null;
  const add = child.files.reduce((sum, f) => sum + f.add, 0) || linkedCard?.add || 0;
  const del = child.files.reduce((sum, f) => sum + f.del, 0) || linkedCard?.del || 0;
  const elapsed = linkedCard?.elapsed ?? null;
  const time = linkedCard?.time ?? '';
  return { engine, model, effort, role, status, isWorktree, branchLabel, repoName, nodeName, add, del, elapsed, time };
}

function ChildStatusPill({
  status,
  elapsed,
  compact = false,
}: {
  status: string;
  elapsed?: string | null;
  compact?: boolean;
}) {
  if (status === 'running') {
    return (
      <span className={`del-status-pill running ${compact ? 'compact' : ''}`}>
        <LoaderCircle size={12} strokeWidth={1.85} className="run-icon" aria-hidden="true" />
        <span>执行中</span>
      </span>
    );
  }
  if (status === 'waiting_reply') {
    return (
      <span className={`del-status-pill waiting ${compact ? 'compact' : ''}`}>
        <MessageCircleQuestion size={11} strokeWidth={1.7} />
        <span>待回复</span>
      </span>
    );
  }
  if (status === 'done') {
    return (
      <span className={`del-status-pill done ${compact ? 'compact' : ''}`}>
        <CircleCheck size={11} strokeWidth={1.7} />
        <span>已完成{!compact && elapsed ? ` ${elapsed}` : ''}</span>
      </span>
    );
  }
  if (status === 'cancelled') {
    return (
      <span className={`del-status-pill cancelled ${compact ? 'compact' : ''}`}>
        <span>已取消</span>
      </span>
    );
  }
  if (status === 'interrupted') {
    return (
      <span className={`del-status-pill failed ${compact ? 'compact' : ''}`}>
        <CircleAlert size={11} strokeWidth={1.7} />
        <span>已中断</span>
      </span>
    );
  }
  if (status === 'failed') {
    return (
      <span className={`del-status-pill failed ${compact ? 'compact' : ''}`}>
        <CircleAlert size={11} strokeWidth={1.7} />
        <span>需关注</span>
      </span>
    );
  }
  return (
    <span className={`del-status-pill ${compact ? 'compact' : ''}`}>
      <span>{status}</span>
    </span>
  );
}

const SubthreadOverviewCard = React.memo(function SubthreadOverviewCard({
  child,
  linkedCard,
  onSelect,
  onOpenInMain,
  onReplyQuestion,
  onCancelChild,
  onRetryChild,
  retrying,
}: {
  child: ProjectRun;
  linkedCard?: DelegationCardItem;
  onSelect: (childThreadId: string) => void;
  onOpenInMain: (childThreadId: string) => void;
  onReplyQuestion: (childThreadId: string, questionId: string, answer: string) => Promise<void>;
  onCancelChild: (childThreadId: string) => void;
  onRetryChild: (childThreadId: string) => void | Promise<void>;
  retrying?: boolean;
}) {
  const snap = useThreadStreamSnapshot(child.id);
  const [replyDraft, setReplyDraft] = usePersistedDraftText(`subthread-q:${child.id}`);
  const [replyBusy, setReplyBusy] = useState(false);
  const replyIme = useImeGuard();

  const meta = resolveChildMeta(child, linkedCard);
  const isWaitingReply = meta.status === 'waiting_reply';
  const effectiveStatus = !isWaitingReply && snap ? 'running' : meta.status;
  const isActiveRun = effectiveStatus === 'running' || effectiveStatus === 'waiting_reply';
  const canRetryInPlace =
    effectiveStatus === 'failed' ||
    effectiveStatus === 'interrupted' ||
    effectiveStatus === 'cancelled';
  const hasDiff = meta.add > 0 || meta.del > 0;

  const pendingQ = child.pendingQuestion ?? null;
  const questionText = pendingQ?.question ?? (isWaitingReply ? linkedCard?.question ?? null : null);
  const questionId = pendingQ?.id ?? linkedCard?.questionId ?? `q-${child.id}`;
  const questionOptions = pendingQ?.options ?? [];

  const latestAssistantText = useMemo(() => {
    for (let i = child.stream.length - 1; i >= 0; i -= 1) {
      const it = child.stream[i];
      if (it.type === 'assistant') {
        const clean = sanitizeAssistantDisplayText(it.text).trim();
        if (clean) return clean;
      }
    }
    return '';
  }, [child.stream]);

  const livePreview = useMemo(() => {
    if (snap) {
      const opSuffix = snap.totalToolCalls > 0 ? `（已执行 ${snap.totalToolCalls} 项操作）` : '';
      if (snap.focusText?.trim()) {
        return { kind: 'live' as const, text: `${snap.focusText.trim()}${opSuffix}` };
      }
      if (snap.activeActivityLabel?.trim()) {
        return { kind: 'tool' as const, text: `${snap.activeActivityLabel.trim()}${opSuffix}` };
      }
      if (snap.toolName) {
        return { kind: 'tool' as const, text: `正在调用 ${snap.toolName}${opSuffix}` };
      }
      if (snap.text.trim()) return { kind: 'live' as const, text: extractCompactPreview(snap.text) };
      if (snap.thought.trim()) return { kind: 'thought' as const, text: extractCompactPreview(snap.thought) };
      if (snap.lastActivityLabel?.trim()) {
        return { kind: 'thought' as const, text: `最近：${snap.lastActivityLabel.trim()}${opSuffix}` };
      }
      return { kind: 'thought' as const, text: `正在连接并分析任务…${opSuffix}` };
    }
    const persistedProgress = child.stream.find(
      (s): s is Extract<(typeof child.stream)[number], { type: 'auto_summary' }> =>
        s.type === 'auto_summary' && s.id === 'live-progress',
    );
    if (persistedProgress && effectiveStatus === 'running') {
      return { kind: 'live' as const, text: persistedProgress.headline };
    }
    if (latestAssistantText) {
      return { kind: 'settled' as const, text: extractCompactPreview(latestAssistantText) };
    }
    if (linkedCard?.summary) {
      return { kind: 'settled' as const, text: extractCompactPreview(linkedCard.summary) };
    }
    return null;
  }, [snap, child.stream, effectiveStatus, latestAssistantText, linkedCard?.summary]);

  const handleReply = async (answer: string) => {
    const clean = answer.trim();
    if (!clean || replyBusy) return;
    setReplyBusy(true);
    try {
      await onReplyQuestion(child.id, questionId, clean);
      setReplyDraft('');
      flushComposerDrafts();
    } finally {
      setReplyBusy(false);
    }
  };

  return (
    <div
      className={`subthread-ov-card ${effectiveStatus}`}
      role="button"
      tabIndex={0}
      onClick={() => onSelect(child.id)}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onSelect(child.id);
        }
      }}
    >
      <div className="subthread-ov-card-head">
        <div className="subthread-ov-card-ident">
          <span
            className="del-card-logos"
            title={meta.model ? `${ENGINE_META[meta.engine]?.name ?? meta.engine} · ${meta.model}` : ENGINE_META[meta.engine]?.name ?? meta.engine}
          >
            <EngineLogo engine={meta.engine} size={14} />
            {meta.model && (
              <span className="del-card-model-logo">
                <ModelLogo modelId={meta.model} engine={meta.engine} size={12} />
              </span>
            )}
          </span>
          <span className="del-card-role">{meta.role}</span>
          <span className="del-card-slug mono">@{child.slug.replace(/^@/, '')}</span>
          {meta.repoName && (
            <span className="del-iso-pill del-repo-pill mono" title={`目标仓库：${meta.repoName}`}>
              <Folder size={11} strokeWidth={1.6} />
              <span>{meta.repoName}</span>
            </span>
          )}
          {meta.nodeName && (
            <span className="del-iso-pill del-node-pill mono" title={`执行节点：${meta.nodeName}`}>
              <Server size={11} strokeWidth={1.6} />
              <span>{meta.nodeName}</span>
            </span>
          )}
          {meta.isWorktree ? (
            <span
              className="del-iso-pill worktree mono"
              title={child.worktreePath ?? '独立 Worktree'}
            >
              <GitBranch size={11} strokeWidth={1.6} />
              <span>{meta.branchLabel || 'worktree'}</span>
            </span>
          ) : (
            <span className="del-iso-pill shared">主目录</span>
          )}
          {(meta.model || meta.effort) && (
            <span
              className="del-model-badge mono"
              title={[meta.model, meta.effort].filter(Boolean).join(' · ')}
            >
              {meta.model && <ModelLogo modelId={meta.model} engine={meta.engine} size={11} />}
              {meta.model && <span className="del-model-badge-name">{meta.model}</span>}
              {meta.model && meta.effort && <span className="del-model-badge-sep">·</span>}
              {meta.effort && <span className="del-model-badge-effort">{meta.effort}</span>}
            </span>
          )}
        </div>

        <div className="subthread-ov-card-right">
          {hasDiff && (
            <span className="diffstat del-card-diff">
              <span className="add">+{meta.add}</span>
              <span className="del">−{meta.del}</span>
            </span>
          )}
          <ChildStatusPill status={effectiveStatus} elapsed={meta.elapsed} />
        </div>
      </div>

      {livePreview && (
        <div className={`subthread-ov-preview ${livePreview.kind}`}>
          {livePreview.kind === 'tool' && (
            <Wrench size={12} strokeWidth={1.6} color="var(--ink-secondary)" />
          )}
          <span className="subthread-ov-preview-text">{livePreview.text}</span>
          {snap?.ttftMs != null && (
            <span className="subthread-ov-ttft mono">TTFT {formatTtft(snap.ttftMs)}</span>
          )}
        </div>
      )}

      {isWaitingReply && questionText && (
        <div
          className="del-question-box"
          onClick={(e) => e.stopPropagation()}
          onKeyDown={(e) => e.stopPropagation()}
        >
          <div className="del-question-head">
            <MessageCircleQuestion size={13} strokeWidth={1.7} />
            <span className="del-question-label">等待回复确认</span>
          </div>
          <div className="del-question-text">{questionText}</div>
          {questionOptions.length > 0 && (
            <div className="del-question-options">
              {questionOptions.map((opt, idx) => (
                <button
                  key={`ov-q-${child.id}-${idx}`}
                  type="button"
                  className={`btn xs ${idx === 0 ? 'primary' : 'secondary'}`}
                  disabled={replyBusy}
                  onClick={() => void handleReply(opt)}
                >
                  {opt}
                </button>
              ))}
            </div>
          )}
          <div className="del-question-form">
            <input
              type="text"
              className="field-input sm del-question-input"
              value={replyDraft}
              disabled={replyBusy}
              placeholder="输入回复并回车确认…"
              onChange={(e) => setReplyDraft(e.target.value)}
              {...replyIme.compositionProps}
              onKeyDown={(e) => {
                if (replyIme.handleImeKeyDown(e)) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  void handleReply(replyDraft);
                }
              }}
            />
            <button
              type="button"
              className="btn primary xs"
              disabled={replyBusy || !replyDraft.trim()}
              onClick={() => void handleReply(replyDraft)}
            >
              <Send size={11} strokeWidth={1.7} />
              <span>{replyBusy ? '发送中' : '回复'}</span>
            </button>
          </div>
        </div>
      )}

      <div className="subthread-ov-card-foot" onClick={(e) => e.stopPropagation()}>
        <span className="del-card-time mono">
          {meta.time || `${child.stream.length} 条记录`}
        </span>
        <div className="del-card-actions">
          <button
            type="button"
            className="btn ghost xs"
            onClick={() => onSelect(child.id)}
          >
            <span>进入对话</span>
            <ChevronRight size={12} strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className="btn ghost xs"
            title="在主对话区全屏打开"
            onClick={() => onOpenInMain(child.id)}
          >
            <ArrowUpRight size={12} strokeWidth={1.6} />
            <span>主视图</span>
          </button>
          {canRetryInPlace && (
            <button
              type="button"
              className="btn ghost xs"
              disabled={retrying}
              title="在原 Worktree 原址重试该子任务（连续 3 次失败后熔断）"
              onClick={() => onRetryChild(child.id)}
            >
              {retrying ? (
                <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" />
              ) : (
                <RotateCw size={12} strokeWidth={1.65} />
              )}
              <span>{retrying ? '重试中' : '原址重试'}</span>
            </button>
          )}
          {isActiveRun && (
            <button
              type="button"
              className="btn ghost xs del-stop-btn"
              title="停止该子任务"
              onClick={() => onCancelChild(child.id)}
            >
              <CircleStop size={12} strokeWidth={1.6} />
              <span>停止</span>
            </button>
          )}
        </div>
      </div>
    </div>
  );
});

const SubthreadNavList = React.memo(function SubthreadNavList({
  childThreads,
  cardByChildId,
  selectedChildId,
  totalCount,
  runningCount,
  waitingCount,
  doneCount,
  onPick,
}: {
  childThreads: ProjectRun[];
  cardByChildId: Map<string, DelegationCardItem>;
  selectedChildId: string | null;
  totalCount: number;
  runningCount: number;
  waitingCount: number;
  doneCount: number;
  onPick: (id: string | null) => void;
}) {
  return (
    <>
      <button
        type="button"
        className={`subthread-nav-item overview ${selectedChildId === null ? 'active' : ''}`}
        aria-current={selectedChildId === null ? 'page' : undefined}
        onClick={() => onPick(null)}
      >
        <span className="subthread-nav-item-top">
          <span className="subthread-nav-item-ident">
            <Layers size={13} strokeWidth={1.65} />
            <span className="subthread-nav-item-title">总览</span>
          </span>
          <span className="subthread-nav-count mono">{totalCount}</span>
        </span>
        <span className="subthread-nav-item-sub">
          {waitingCount > 0
            ? `${waitingCount} 待回复 · ${runningCount} 运行中`
            : runningCount > 0
            ? `${runningCount} 运行中 · ${doneCount} 已完成`
            : `${doneCount} 已完成`}
        </span>
      </button>

      <div className="subthread-nav-sep" />

      {childThreads.map((ct) => {
        const m = resolveChildMeta(ct, cardByChildId.get(ct.id));
        const isSelected = selectedChildId === ct.id;
        const hasDiff = m.add > 0 || m.del > 0;
        return (
          <button
            key={ct.id}
            type="button"
            className={`subthread-nav-item ${isSelected ? 'active' : ''}`}
            aria-current={isSelected ? 'page' : undefined}
            onClick={() => onPick(ct.id)}
          >
            <span className="subthread-nav-item-top">
              <span className="subthread-nav-item-ident">
                <span className={`subthread-dot ${m.status}`} aria-hidden="true" />
                <EngineLogo engine={m.engine} size={13} />
                <span className="subthread-nav-item-title">{m.role}</span>
              </span>
              <ChildStatusPill status={m.status} compact />
            </span>
            <span className="subthread-nav-item-meta">
              <span className="mono">@{ct.slug.replace(/^@/, '')}</span>
              {hasDiff && (
                <span className="diffstat del-card-diff">
                  <span className="add">+{m.add}</span>
                  <span className="del">−{m.del}</span>
                </span>
              )}
            </span>
          </button>
        );
      })}
    </>
  );
});

export function ChildThreadStagePanel({
  childThreads,
  selectedChildId,
  parentStreamCards = [],
  planEntriesByThread,
  onHydratePlanEntries,
  onSelectChild,
  onOpenInMain,
  onOpenDiff,
  onSendMessage,
  onReplyQuestion,
  onCancelChild,
  onRetryChild,
  onStopAllChildren,
  onOpenFile,
  onOpenDelegateModal,
  onOpenTodo,
}: ChildThreadStagePanelProps) {
  const parentScopeKey = useMemo(
    () => childThreads.find((c) => Boolean(c.parentThreadId))?.parentThreadId ?? null,
    [childThreads],
  );
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [overviewRailState, setOverviewRailState] = useState<SubthreadOverviewRailState>(() =>
    createInitialOverviewRailState(parentScopeKey),
  );
  const [sending, setSending] = useState(false);
  const [replyBusy, setReplyBusy] = useState(false);
  const [retryingChildId, setRetryingChildId] = useState<string | null>(null);
  const [retryFeedback, setRetryFeedback] = useState<{ childId: string; message: string } | null>(
    null,
  );
  const overviewRailId = useId();
  const panelRef = useRef<HTMLDivElement | null>(null);
  const railToggleBtnRef = useRef<HTMLButtonElement | null>(null);
  const railAsideRef = useRef<HTMLElement | null>(null);
  const railCloseBtnRef = useRef<HTMLButtonElement | null>(null);
  const focusRailOnOpenRef = useRef(false);
  const restoreFocusOnCloseRef = useRef(false);
  const feedRef = useRef<HTMLDivElement | null>(null);
  const composerRef = useRef<HTMLTextAreaElement | null>(null);
  const composerIme = useImeGuard();
  const questionIme = useImeGuard();

  const overviewRailOpen = resolveEffectiveOverviewRailOpen(
    overviewRailState,
    parentScopeKey,
    childThreads.length,
  );

  // Lazy stale-state cleanup: after leaving an expanded scope or clearing the child list,
  // commit collapsed state so `A(open) -> B -> A` or `A(open) -> 0 -> A` never resurrects it.
  // No-ops completely when `overviewRailState.open` is already `false`.
  useEffect(() => {
    if (
      overviewRailState.open &&
      (childThreads.length === 0 || overviewRailState.scopeKey !== parentScopeKey)
    ) {
      setOverviewRailState((curr) =>
        reconcileOverviewRailStateForScope(curr, parentScopeKey, childThreads.length),
      );
    }
  }, [overviewRailState.open, overviewRailState.scopeKey, parentScopeKey, childThreads.length]);

  const getContainerWidthPx = useCallback((): number | null => {
    const el = panelRef.current;
    if (!el) return null;
    const rectWidth = el.getBoundingClientRect().width;
    return Number.isFinite(rectWidth) && rectWidth > 0 ? rectWidth : null;
  }, []);

  const closeOverviewRail = useCallback(
    (restoreFocus = false) => {
      const activeEl = document.activeElement;
      const focusInsideRail =
        activeEl instanceof Node && Boolean(railAsideRef.current?.contains(activeEl));
      if (restoreFocus || focusInsideRail) {
        restoreFocusOnCloseRef.current = true;
      }
      setOverviewRailState((curr) =>
        reduceOverviewRailState(curr, parentScopeKey, childThreads.length, { type: 'close' }),
      );
    },
    [parentScopeKey, childThreads.length],
  );

  const handleToggleOverviewRail = useCallback(() => {
    setSwitcherOpen(false);
    if (!overviewRailOpen) {
      const width = getContainerWidthPx();
      if (width !== null && width < SUBTHREAD_OVERVIEW_RAIL_DOCK_MIN_WIDTH) {
        focusRailOnOpenRef.current = true;
      }
    }
    setOverviewRailState((curr) =>
      reduceOverviewRailState(curr, parentScopeKey, childThreads.length, { type: 'toggle' }),
    );
  }, [overviewRailOpen, getContainerWidthPx, parentScopeKey, childThreads.length]);

  const handleCloseOverviewRail = useCallback(() => {
    closeOverviewRail(false);
  }, [closeOverviewRail]);

  const handleCloseOverviewRailFromButton = useCallback(() => {
    closeOverviewRail(true);
  }, [closeOverviewRail]);

  const handleRailPick = useCallback(
    (id: string | null) => {
      onSelectChild(id);
      const containerWidthPx = getContainerWidthPx();
      const willAutoClose =
        containerWidthPx !== null && containerWidthPx < SUBTHREAD_OVERVIEW_RAIL_DOCK_MIN_WIDTH;
      if (willAutoClose) {
        const activeEl = document.activeElement;
        if (activeEl instanceof Node && railAsideRef.current?.contains(activeEl)) {
          restoreFocusOnCloseRef.current = true;
        }
      }
      setOverviewRailState((curr) =>
        reduceOverviewRailState(curr, parentScopeKey, childThreads.length, {
          type: 'select_item',
          containerWidthPx,
        }),
      );
    },
    [onSelectChild, getContainerWidthPx, parentScopeKey, childThreads.length],
  );

  const handleSwitcherPick = useCallback(
    (id: string | null) => {
      onSelectChild(id);
      setSwitcherOpen(false);
    },
    [onSelectChild],
  );

  // Move focus into overlay rail on narrow open and restore focus to toggle on keyboard close
  useEffect(() => {
    if (overviewRailOpen && focusRailOnOpenRef.current) {
      focusRailOnOpenRef.current = false;
      const raf = requestAnimationFrame(() => {
        railCloseBtnRef.current?.focus({ preventScroll: true });
      });
      return () => cancelAnimationFrame(raf);
    }
    if (!overviewRailOpen && restoreFocusOnCloseRef.current) {
      restoreFocusOnCloseRef.current = false;
      const raf = requestAnimationFrame(() => {
        if (railToggleBtnRef.current?.isConnected) {
          railToggleBtnRef.current.focus({ preventScroll: true });
        }
      });
      return () => cancelAnimationFrame(raf);
    }
    return undefined;
  }, [overviewRailOpen]);

  // Escape closes expanded right rail when in narrow overlay mode or when focus is within this panel
  useEffect(() => {
    if (!overviewRailOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        e.key !== 'Escape' ||
        e.defaultPrevented ||
        e.isComposing ||
        e.keyCode === 229 ||
        composerIme.isComposingNow() ||
        questionIme.isComposingNow()
      ) {
        return;
      }
      const width = getContainerWidthPx();
      const isOverlayMode =
        width !== null && width < SUBTHREAD_OVERVIEW_RAIL_DOCK_MIN_WIDTH;
      const activeEl = document.activeElement;
      const focusInsidePanel =
        activeEl instanceof Node && Boolean(panelRef.current?.contains(activeEl));
      if (!isOverlayMode && !focusInsidePanel) return;
      e.preventDefault();
      closeOverviewRail(false);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [overviewRailOpen, getContainerWidthPx, closeOverviewRail, composerIme, questionIme]);

  const cardByChildId = useMemo(() => {
    const map = new Map<string, DelegationCardItem>();
    for (const c of parentStreamCards) {
      map.set(c.childThreadId, c);
    }
    return map;
  }, [parentStreamCards]);

  // `selectedChildId === null` intentionally selects the Overview (`总览`) page!
  const selectedChildIdx = useMemo(() => {
    if (!selectedChildId) return -1;
    return childThreads.findIndex((c) => c.id === selectedChildId);
  }, [childThreads, selectedChildId]);

  const selectedChild = selectedChildIdx >= 0 ? childThreads[selectedChildIdx] : null;
  const [draft, setDraft] = usePersistedDraftText(
    selectedChild ? `subthread:${selectedChild.id}` : null,
  );
  const [questionDraft, setQuestionDraft] = usePersistedDraftText(
    selectedChild ? `subthread-q:${selectedChild.id}` : null,
  );
  const linkedCard = selectedChild ? cardByChildId.get(selectedChild.id) : undefined;
  const activeLiveSid = useThreadActiveSessionId(selectedChild?.id ?? '__none__');
  const selectedLiveSnap = useThreadStreamSnapshot(selectedChild?.id ?? '__none__');
  const [fetchedChildPlan, setFetchedChildPlan] = useState<AcpPlanEntry[]>([]);
  const selectedChildStatus = selectedChild
    ? resolveChildMeta(selectedChild, linkedCard).status
    : null;
  const selectedIsRunning =
    selectedChildStatus === 'running' || Boolean(activeLiveSid);
  const selectedChildPlanEntries = useMemo(() => {
    if (!selectedChild) return [];
    const fromMap = planEntriesByThread?.[selectedChild.id];
    if (fromMap && fromMap.length > 0) return fromMap;
    return fetchedChildPlan;
  }, [fetchedChildPlan, planEntriesByThread, selectedChild]);

  // Mid-run snapshot hydration: when opening or switching to a running subagent thread
  // mid-run (or after reload/HMR), pull its active backend turn snapshot + plan checklist
  // immediately so elapsed time, steps, and recent operations are never missing.
  useEffect(() => {
    setFetchedChildPlan([]);
    if (!selectedChild || !selectedIsRunning) return;
    let cancelled = false;
    const tid = selectedChild.id;
    void ipc
      .getAcpLiveTurnSnapshot(tid)
      .then((snap) => {
        if (cancelled) return;
        if (snap) {
          hydrateThreadLiveStream(snap);
          if (snap.planEntries?.length) {
            setFetchedChildPlan(snap.planEntries);
            onHydratePlanEntries?.(tid, snap.planEntries);
            return;
          }
        }
        return ipc.getAcpPlan(tid).then((entries) => {
          if (!cancelled && entries?.length) {
            setFetchedChildPlan(entries);
            onHydratePlanEntries?.(tid, entries);
          }
        });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [selectedChild?.id, selectedIsRunning, onHydratePlanEntries]);

  // Close narrow switcher popover on outside click or Escape
  useEffect(() => {
    if (!switcherOpen) return;
    const onDocClick = () => setSwitcherOpen(false);
    const onDocKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setSwitcherOpen(false);
    };
    window.addEventListener('click', onDocClick);
    window.addEventListener('keydown', onDocKey);
    return () => {
      window.removeEventListener('click', onDocClick);
      window.removeEventListener('keydown', onDocKey);
    };
  }, [switcherOpen]);

  useEffect(() => {
    const el = feedRef.current;
    if (!el) return;
    requestAnimationFrame(() => {
      el.scrollTop = el.scrollHeight;
    });
  }, [selectedChild?.id, selectedChild?.stream.length, activeLiveSid]);

  const syncSubthreadComposerHeight = useCallback((allowShrink: boolean) => {
    syncAutoGrowTextarea(composerRef.current, {
      minHeight: 32,
      maxHeight: 112,
      allowShrink,
    });
  }, []);

  useLayoutEffect(() => {
    syncSubthreadComposerHeight(!composerIme.isComposingNow());
  }, [draft, selectedChild?.id, composerIme, syncSubthreadComposerHeight]);

  const summaryStats = useMemo(() => {
    let running = 0;
    let waiting = 0;
    let done = 0;
    let failed = 0;
    let totalAdd = 0;
    let totalDel = 0;
    for (const ct of childThreads) {
      const m = resolveChildMeta(ct, cardByChildId.get(ct.id));
      if (m.status === 'running') running += 1;
      else if (m.status === 'waiting_reply') waiting += 1;
      else if (m.status === 'done') done += 1;
      else if (m.status === 'failed' || m.status === 'interrupted' || m.status === 'cancelled') {
        failed += 1;
      }
      totalAdd += m.add;
      totalDel += m.del;
    }
    return {
      total: childThreads.length,
      running,
      waiting,
      done,
      failed,
      activeCount: running + waiting,
      totalAdd,
      totalDel,
    };
  }, [childThreads, cardByChildId]);

  const retryingChildIdRef = useRef<string | null>(retryingChildId);
  retryingChildIdRef.current = retryingChildId;

  const handleRetryChild = useCallback(
    async (childThreadId: string) => {
      if (retryingChildIdRef.current === childThreadId) return;
      retryingChildIdRef.current = childThreadId;
      setRetryingChildId(childThreadId);
      setRetryFeedback(null);
      try {
        if (onRetryChild) {
          await onRetryChild(childThreadId);
        } else {
          await ipc.retryDelegatedChild(childThreadId);
        }
      } catch (err) {
        const msg = String(err).replace(/^Error:\s*/, '').trim() || '原址重试失败';
        setRetryFeedback({ childId: childThreadId, message: msg });
      } finally {
        if (retryingChildIdRef.current === childThreadId) {
          retryingChildIdRef.current = null;
        }
        setRetryingChildId((cur) => (cur === childThreadId ? null : cur));
      }
    },
    [onRetryChild],
  );

  if (childThreads.length === 0) {
    return (
      <div className="subthread-panel">
        <div className="subthread-empty">
          <div className="subthread-empty-icon">
            <GitFork size={22} strokeWidth={1.5} color="var(--ink-secondary)" />
          </div>
          <div className="subthread-empty-title">暂无委派的子任务</div>
          <div className="subthread-empty-sub">
            将独立调研、代码实现或审查委派给指定智能体；它在后台推进，完成后自动唤醒主对话汇总。
          </div>
          <button type="button" className="btn primary sm" onClick={onOpenDelegateModal}>
            <Plus size={14} strokeWidth={1.6} />
            <span>委派子任务</span>
          </button>
        </div>
      </div>
    );
  }

  const stepChild = (delta: -1 | 1) => {
    if (childThreads.length === 0) return;
    if (selectedChildIdx < 0) {
      onSelectChild(delta > 0 ? childThreads[0].id : childThreads[childThreads.length - 1].id);
      return;
    }
    const nextIdx = (selectedChildIdx + delta + childThreads.length) % childThreads.length;
    onSelectChild(childThreads[nextIdx].id);
  };

  // Active child derived state (only when a specific child is selected)
  const activeMeta = selectedChild ? resolveChildMeta(selectedChild, linkedCard) : null;
  const isWaitingReply = activeMeta?.status === 'waiting_reply';
  const isRunning =
    Boolean(selectedChild) &&
    !isWaitingReply &&
    (activeMeta?.status === 'running' || Boolean(activeLiveSid));
  const isActiveRun = isRunning || isWaitingReply;
  const effectiveChildStatus = isWaitingReply
    ? 'waiting_reply'
    : isRunning
    ? 'running'
    : activeMeta?.status ?? 'done';
  const canRetrySelectedChild =
    Boolean(selectedChild) &&
    (effectiveChildStatus === 'failed' ||
      effectiveChildStatus === 'interrupted' ||
      effectiveChildStatus === 'cancelled');

  const hasChildDiff = Boolean(activeMeta && (activeMeta.add > 0 || activeMeta.del > 0));
  const canOpenDiff = Boolean(
    selectedChild &&
      (selectedChild.files.length > 0 ||
        selectedChild.worktreePath ||
        Boolean(selectedChild.repo && selectedChild.repo !== 'global-space')),
  );
  const pendingQ = selectedChild?.pendingQuestion ?? null;
  const pendingQuestionText =
    pendingQ?.question ?? (isWaitingReply ? linkedCard?.question ?? null : null);
  const pendingQuestionId =
    pendingQ?.id ?? linkedCard?.questionId ?? (selectedChild ? `q-${selectedChild.id}` : '');
  const pendingQuestionOptions = pendingQ?.options ?? [];

  const handleSend = async () => {
    if (!selectedChild) return;
    const clean = draft.trim();
    if (!clean || sending) return;
    setSending(true);
    setDraft('');
    flushComposerDrafts();
    try {
      await onSendMessage(selectedChild.id, clean);
    } finally {
      setSending(false);
      composerRef.current?.focus();
    }
  };

  const handleReplyQ = async (answer: string) => {
    if (!selectedChild) return;
    const clean = answer.trim();
    if (!clean || replyBusy) return;
    setReplyBusy(true);
    try {
      await onReplyQuestion(selectedChild.id, pendingQuestionId, clean);
      setQuestionDraft('');
      flushComposerDrafts();
    } finally {
      setReplyBusy(false);
    }
  };

  const railToggleCopy = getSubthreadOverviewRailToggleCopy(
    overviewRailOpen,
    summaryStats.total,
  );

  const renderOverviewRailToggle = () => (
    <button
      ref={railToggleBtnRef}
      type="button"
      className={`btn ghost xs subthread-rail-toggle ${overviewRailOpen ? 'active' : ''}`}
      title={railToggleCopy.tooltip}
      aria-label={railToggleCopy.ariaLabel}
      aria-expanded={overviewRailOpen}
      aria-controls={overviewRailOpen ? overviewRailId : undefined}
      onClick={handleToggleOverviewRail}
    >
      {overviewRailOpen ? (
        <PanelRightClose size={13} strokeWidth={1.6} />
      ) : (
        <PanelRightOpen size={13} strokeWidth={1.6} />
      )}
      <span>{railToggleCopy.label}</span>
      <span className="subthread-rail-toggle-count mono">{railToggleCopy.count}</span>
    </button>
  );

  return (
    <div
      className="subthread-panel"
      ref={panelRef}
      data-overview-rail-open={overviewRailOpen ? 'true' : 'false'}
    >
      {/* Narrow (< 720px) compact container-adaptive top navigation bar */}
      <div className="subthread-nav-bar">
        <div className="subthread-nav-left">
          <button
            type="button"
            className={`subthread-ov-btn ${selectedChild === null ? 'active' : ''}`}
            title="打开子任务总览页"
            onClick={() => {
              setSwitcherOpen(false);
              closeOverviewRail(false);
              onSelectChild(null);
            }}
          >
            <Layers size={13} strokeWidth={1.65} />
            <span>总览</span>
            <span className="subthread-ov-btn-count mono">{summaryStats.total}</span>
          </button>

          <div className="subthread-switcher-anchor" onClick={(e) => e.stopPropagation()}>
            <button
              type="button"
              className={`subthread-switcher-btn ${switcherOpen ? 'open' : ''}`}
              aria-haspopup="menu"
              aria-expanded={switcherOpen}
              onClick={() => {
                const next = !switcherOpen;
                setSwitcherOpen(next);
                if (next) closeOverviewRail(false);
              }}
            >
              {selectedChild && activeMeta ? (
                <>
                  <span className={`subthread-dot ${effectiveChildStatus}`} aria-hidden="true" />
                  <EngineLogo engine={activeMeta.engine} size={13} />
                  <span className="subthread-switcher-label mono">
                    @{selectedChild.slug.replace(/^@/, '')}
                  </span>
                </>
              ) : (
                <span className="subthread-switcher-label">
                  全部子任务 ({summaryStats.total})
                </span>
              )}
              <ChevronDown size={13} strokeWidth={1.7} className="subthread-switcher-chev" />
            </button>

            <AnchoredPopover
              open={switcherOpen}
              origin="top left"
              className="subthread-switcher-menu"
              role="menu"
              ariaLabel="切换子任务"
              onClick={(e) => e.stopPropagation()}
            >
              {switcherOpen && (
                <div className="subthread-switcher-scroll">
                  <SubthreadNavList
                    childThreads={childThreads}
                    cardByChildId={cardByChildId}
                    selectedChildId={selectedChild?.id ?? null}
                    totalCount={summaryStats.total}
                    runningCount={summaryStats.running}
                    waitingCount={summaryStats.waiting}
                    doneCount={summaryStats.done}
                    onPick={handleSwitcherPick}
                  />
                </div>
              )}
            </AnchoredPopover>
          </div>
        </div>

        <div className="subthread-nav-right">
          <div className="subthread-stepper" aria-label="上下切换子任务">
            <button
              type="button"
              className="icon-btn xs"
              title="上一个子任务"
              aria-label="上一个子任务"
              onClick={() => stepChild(-1)}
            >
              <ChevronLeft size={13} strokeWidth={1.7} />
            </button>
            <span className="subthread-stepper-num mono">
              {selectedChildIdx >= 0 ? `${selectedChildIdx + 1}/${summaryStats.total}` : `0/${summaryStats.total}`}
            </span>
            <button
              type="button"
              className="icon-btn xs"
              title="下一个子任务"
              aria-label="下一个子任务"
              onClick={() => stepChild(1)}
            >
              <ChevronRight size={13} strokeWidth={1.7} />
            </button>
          </div>

          <button
            type="button"
            className="btn ghost xs"
            title="委派新的子任务"
            onClick={onOpenDelegateModal}
          >
            <Plus size={12} strokeWidth={1.7} />
            <span>委派</span>
          </button>
        </div>
      </div>

      {/* Container-adaptive workspace split: main content first (full width by default), optional right overview rail */}
      <div className={`subthread-body ${overviewRailOpen ? 'rail-open' : 'rail-collapsed'}`}>
        <div className="subthread-main">
          {selectedChild === null ? (
            /* ── Dedicated Subthread Overview Page (总览) ── */
            <div className="subthread-overview">
              <div className="subthread-overview-head">
                <div className="subthread-overview-metrics">
                  <span className="subthread-metric-total">
                    共 <span className="mono">{summaryStats.total}</span> 个子任务
                  </span>
                  {summaryStats.running > 0 && (
                    <span className="subthread-metric-chip running mono">
                      运行中 {summaryStats.running}
                    </span>
                  )}
                  {summaryStats.waiting > 0 && (
                    <span className="subthread-metric-chip waiting mono">
                      待回复 {summaryStats.waiting}
                    </span>
                  )}
                  {summaryStats.done > 0 && (
                    <span className="subthread-metric-chip done mono">
                      已完成 {summaryStats.done}
                    </span>
                  )}
                  {summaryStats.failed > 0 && (
                    <span className="subthread-metric-chip failed mono">
                      异常 {summaryStats.failed}
                    </span>
                  )}
                  {(summaryStats.totalAdd > 0 || summaryStats.totalDel > 0) && (
                    <span className="diffstat del-card-diff">
                      <span className="add">+{summaryStats.totalAdd}</span>
                      <span className="del">−{summaryStats.totalDel}</span>
                    </span>
                  )}
                </div>

                <div className="subthread-overview-actions">
                  {summaryStats.activeCount > 0 && (
                    <button
                      type="button"
                      className="btn ghost xs del-stop-btn"
                      onClick={onStopAllChildren}
                    >
                      <CircleStop size={12} strokeWidth={1.6} />
                      <span>全部停止</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn secondary xs"
                    onClick={onOpenDelegateModal}
                  >
                    <Plus size={12} strokeWidth={1.7} />
                    <span>委派</span>
                  </button>
                  {renderOverviewRailToggle()}
                </div>
              </div>

              <div className="subthread-overview-list">
                {retryFeedback && (
                  <div className="bt-inline-alert" role="alert">
                    <CircleAlert size={13} strokeWidth={1.7} />
                    <span>{retryFeedback.message}</span>
                  </div>
                )}
                {childThreads.map((ct) => (
                  <SubthreadOverviewCard
                    key={ct.id}
                    child={ct}
                    linkedCard={cardByChildId.get(ct.id)}
                    onSelect={onSelectChild}
                    onOpenInMain={onOpenInMain}
                    onReplyQuestion={onReplyQuestion}
                    onCancelChild={onCancelChild}
                    onRetryChild={handleRetryChild}
                    retrying={retryingChildId === ct.id}
                  />
                ))}
              </div>
            </div>
          ) : (
            /* ── Interactive Active Child Thread Conversation ── */
            <>
              <div className="subthread-head">
                <div className="subthread-head-top">
                  <div className="subthread-ident">
                    <span className="del-card-logos">
                      <EngineLogo engine={activeMeta!.engine} size={15} />
                      {activeMeta!.model && (
                        <span className="del-card-model-logo">
                          <ModelLogo modelId={activeMeta!.model} engine={activeMeta!.engine} size={12} />
                        </span>
                      )}
                    </span>
                    <span className="subthread-role" title={activeMeta!.role}>
                      {activeMeta!.role}
                    </span>
                    <span
                      className="subthread-slug mono"
                      title={`@${selectedChild.slug.replace(/^@/, '')}`}
                    >
                      @{selectedChild.slug.replace(/^@/, '')}
                    </span>
                  </div>

                  <div className="subthread-head-actions">
                    {(selectedChild.linkedTodoSeq != null || selectedChild.linkedTodoId) &&
                      onOpenTodo && (
                        <button
                          type="button"
                          className="btn ghost xs subthread-todo-badge"
                          title="返回右栏关联事项详情"
                          onClick={() =>
                            onOpenTodo(
                              selectedChild.linkedTodoSeq != null
                                ? String(selectedChild.linkedTodoSeq)
                                : selectedChild.linkedTodoId!,
                            )
                          }
                        >
                          <span className="mono">
                            事项 #{selectedChild.linkedTodoSeq ?? selectedChild.linkedTodoId}
                          </span>
                          <ArrowUpRight size={11} strokeWidth={1.7} />
                        </button>
                      )}
                    {canOpenDiff && (
                      <button
                        type="button"
                        className="btn ghost xs"
                        title="查看该子任务的 Git Diff"
                        onClick={() => onOpenDiff(selectedChild)}
                      >
                        <FileDiff size={12} strokeWidth={1.6} />
                        <span>验收 Diff</span>
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn ghost xs"
                      title="在主对话区打开该子任务"
                      onClick={() => onOpenInMain(selectedChild.id)}
                    >
                      <ArrowUpRight size={12} strokeWidth={1.6} />
                      <span>主视图打开</span>
                    </button>
                    {canRetrySelectedChild && selectedChild && (
                      <button
                        type="button"
                        className="btn ghost xs"
                        disabled={retryingChildId === selectedChild.id}
                        title="在原 Worktree 原址重试该子任务（连续 3 次失败后熔断）"
                        onClick={() => void handleRetryChild(selectedChild.id)}
                      >
                        {retryingChildId === selectedChild.id ? (
                          <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" />
                        ) : (
                          <RotateCw size={12} strokeWidth={1.65} />
                        )}
                        <span>{retryingChildId === selectedChild.id ? '重试中' : '原址重试'}</span>
                      </button>
                    )}
                    {isActiveRun && (
                      <button
                        type="button"
                        className="btn ghost xs del-stop-btn"
                        title="停止该子任务"
                        onClick={() => onCancelChild(selectedChild.id)}
                      >
                        <CircleStop size={12} strokeWidth={1.6} />
                        <span>停止</span>
                      </button>
                    )}
                    {renderOverviewRailToggle()}
                  </div>
                </div>

                <div className="subthread-meta-row">
                  <ChildStatusPill status={effectiveChildStatus} elapsed={activeMeta!.elapsed} />

                  {activeMeta!.repoName && (
                    <span
                      className="del-iso-pill del-repo-pill mono"
                      title={`目标仓库：${activeMeta!.repoName}`}
                    >
                      <Folder size={11} strokeWidth={1.6} />
                      <span>{activeMeta!.repoName}</span>
                    </span>
                  )}

                  {activeMeta!.nodeName && (
                    <span
                      className="del-iso-pill del-node-pill mono"
                      title={`执行节点：${activeMeta!.nodeName}`}
                    >
                      <Server size={11} strokeWidth={1.6} />
                      <span>{activeMeta!.nodeName}</span>
                    </span>
                  )}

                  {activeMeta!.isWorktree ? (
                    <span
                      className="del-iso-pill worktree mono"
                      title={selectedChild.worktreePath ?? '独立 Worktree'}
                    >
                      <GitBranch size={11} strokeWidth={1.6} />
                      <span>{activeMeta!.branchLabel || 'worktree'}</span>
                    </span>
                  ) : (
                    <span className="del-iso-pill shared">主目录共享</span>
                  )}

                  {activeMeta!.model || activeMeta!.effort ? (
                    <span
                      className="del-model-badge mono"
                      title={[
                        ENGINE_META[activeMeta!.engine]?.name ?? activeMeta!.engine,
                        activeMeta!.model,
                        activeMeta!.effort,
                      ]
                        .filter(Boolean)
                        .join(' · ')}
                    >
                      {activeMeta!.model && (
                        <ModelLogo modelId={activeMeta!.model} engine={activeMeta!.engine} size={11} />
                      )}
                      {activeMeta!.model && (
                        <span className="del-model-badge-name">{activeMeta!.model}</span>
                      )}
                      {activeMeta!.model && activeMeta!.effort && (
                        <span className="del-model-badge-sep">·</span>
                      )}
                      {activeMeta!.effort && (
                        <span className="del-model-badge-effort">{activeMeta!.effort}</span>
                      )}
                    </span>
                  ) : (
                    <span className="del-meta-chip mono">
                      {ENGINE_META[activeMeta!.engine]?.name ?? activeMeta!.engine}
                    </span>
                  )}

                  {hasChildDiff && (
                    <span className="diffstat del-card-diff">
                      <span className="add">+{activeMeta!.add}</span>
                      <span className="del">−{activeMeta!.del}</span>
                    </span>
                  )}
                </div>
              </div>

              <div className="subthread-feed" ref={feedRef}>
                {retryFeedback && selectedChild && retryFeedback.childId === selectedChild.id && (
                  <div className="bt-inline-alert" role="alert">
                    <CircleAlert size={13} strokeWidth={1.7} />
                    <span>{retryFeedback.message}</span>
                  </div>
                )}
                {selectedChild.stream.length === 0 && !isRunning && (
                  <div className="subthread-feed-empty">子任务已创建，正在等待首条消息…</div>
                )}

                {selectedChild.stream.map((item) => {
                  if (item.type === 'user') {
                    return (
                      <div className="msg-user subthread-msg-user" key={item.id}>
                        <div className="msg-bubble">
                          <MessageAttachmentsRow
                            attachments={item.attachments}
                            onOpenFile={onOpenFile}
                          />
                          {(item.mention || item.text) && (
                            <div className="msg-user-text">
                              {item.mention && <span className="mention-ink">{item.mention} </span>}
                              {renderUserTextWithImageRefs(item.text, item.attachments)}
                            </div>
                          )}
                        </div>
                      </div>
                    );
                  }

                  if (item.type === 'assistant') {
                    const displayText = sanitizeAssistantDisplayText(item.text);
                    const hasDisplayText = displayText.trim().length > 0;
                    const hasVisiblePanelContent =
                      hasDisplayText ||
                      Boolean(item.thought?.trim()) ||
                      Boolean(item.toolCalls && item.toolCalls.length > 0);
                    if (!hasVisiblePanelContent) {
                      return null;
                    }
                    return (
                      <div className="msg-agent subthread-msg-agent" key={item.id}>
                        <div className="msg-agent-head">
                          <span className="agent-plate sm">
                            <EngineLogo engine={item.engine} size={13} />
                          </span>
                          <span className="msg-author">
                            {item.author ?? ENGINE_META[item.engine]?.name ?? item.engine}
                          </span>
                          {item.badge && <span className="msg-role">{item.badge}</span>}
                          <span className="msg-time">{item.time}</span>
                        </div>
                        <ThoughtDisclosure thought={item.thought} elapsedSec={item.thoughtSec} />
                        <ToolCallRows calls={item.toolCalls} />
                        {hasDisplayText && (
                          <div className="msg-body">
                            <MarkdownContent text={displayText} onOpenFile={onOpenFile} />
                          </div>
                        )}
                        {hasVisibleTurnMetrics(item.metrics) && (() => {
                          const m = item.metrics;
                          const breakdownTip = formatMetricsBreakdownTooltip(m);
                          const cacheTip = formatCacheTooltip(m);
                          const parts: Array<{ key: string; label: string; title?: string }> = [];
                          if (m.ttftMs != null) {
                            parts.push({
                              key: 'ttft',
                              label: `TTFT ${formatTtft(m.ttftMs)}`,
                              title: `首字延迟 ${Math.round(m.ttftMs)}ms`,
                            });
                          }
                          if (m.tps != null && m.tps > 0) {
                            parts.push({
                              key: 'tps',
                              label: formatTps(m.tps),
                              title: `生成速度 ${m.tps.toFixed(1)} tokens/s`,
                            });
                          }
                          if (m.cacheHitRate != null) {
                            parts.push({
                              key: 'cache',
                              label: `缓存 ${Math.round(m.cacheHitRate)}%`,
                              title: cacheTip || undefined,
                            });
                          }
                          if (m.outputTokens != null && m.outputTokens > 0) {
                            parts.push({
                              key: 'out',
                              label: `${formatCompactTokens(m.outputTokens)} tok`,
                              title: breakdownTip || undefined,
                            });
                          }
                          if (m.durationMs != null && m.durationMs > 0) {
                            parts.push({
                              key: 'dur',
                              label: formatDurationMs(m.durationMs),
                              title: breakdownTip || undefined,
                            });
                          }
                          if (!parts.length) return null;
                          return (
                            <div
                              className="turn-metrics-bar"
                              title={breakdownTip || undefined}
                              aria-label="模型耗时与性能指标"
                            >
                              {parts.map((part, idx) => (
                                <React.Fragment key={part.key}>
                                  {idx > 0 && (
                                    <span className="tm-sep" aria-hidden="true">
                                      ·
                                    </span>
                                  )}
                                  <span className="tm-item" title={part.title}>
                                    {part.label}
                                  </span>
                                </React.Fragment>
                              ))}
                            </div>
                          );
                        })()}
                      </div>
                    );
                  }

                  if (item.type === 'auto_summary') {
                    if (item.id === 'live-progress') {
                      // When live stream is already hydrated/active, `LiveStreamView` surfaces the
                      // live progress card directly; only render the persisted checkpoint as fallback
                      // when no live snapshot is mounted yet.
                      if (selectedLiveSnap) {
                        return null;
                      }
                      return (
                        <div className="slp-card open is-checkpoint" key={item.id}>
                          <div className="slp-head is-static">
                            <div className="slp-head-left">
                              {isRunning ? (
                                <LoaderCircle size={14} strokeWidth={1.75} className="run-icon" aria-hidden="true" />
                              ) : (
                                <Brain size={14} strokeWidth={1.75} className="thought-status-icon settled" aria-hidden="true" />
                              )}
                              <span className="slp-headline">{item.headline}</span>
                            </div>
                            {item.duration && (
                              <div className="slp-head-right mono">
                                <span>{item.duration}</span>
                              </div>
                            )}
                          </div>
                          {item.steps.length > 0 && (
                            <div className="slp-body">
                              <div className="slp-tool-list" role="list">
                                {item.steps.map((st) => (
                                  <div className="slp-tool-row done" key={st.id} role="listitem">
                                    <span className="slp-ckpt-tag mono">{st.tag}</span>
                                    <span className="slp-tool-name">{st.summary}</span>
                                    {st.time && (
                                      <span className="slp-tool-tail mono">{st.time}</span>
                                    )}
                                  </div>
                                ))}
                              </div>
                            </div>
                          )}
                        </div>
                      );
                    }
                    return (
                      <div className="sys-line" key={item.id}>
                        <span>{item.headline}</span>
                        {item.duration && <span className="mono">{item.duration}</span>}
                      </div>
                    );
                  }

                  return null;
                })}

                <LiveStreamView
                  threadId={selectedChild.id}
                  isBusy={isRunning}
                  fallbackEngine={activeMeta!.engine}
                  fallbackAuthor={`@${selectedChild.slug.replace(/^@/, '')}`}
                  planEntries={selectedChildPlanEntries}
                  expandLiveProgress={isRunning}
                  feedRef={feedRef}
                  onCancel={() => onCancelChild(selectedChild.id)}
                  onOpenFile={onOpenFile}
                />
              </div>

              {isWaitingReply && pendingQuestionText && (
                <div className="subthread-question-banner">
                  <div className="del-question-head">
                    <MessageCircleQuestion size={13} strokeWidth={1.7} />
                    <span className="del-question-label">等待确认后继续执行</span>
                  </div>
                  <div className="del-question-text">{pendingQuestionText}</div>
                  {pendingQuestionOptions.length > 0 && (
                    <div className="del-question-options">
                      {pendingQuestionOptions.map((opt, idx) => (
                        <button
                          key={`stage-q-opt-${idx}`}
                          type="button"
                          className={`btn xs ${idx === 0 ? 'primary' : 'secondary'}`}
                          disabled={replyBusy}
                          onClick={() => void handleReplyQ(opt)}
                        >
                          {opt}
                        </button>
                      ))}
                    </div>
                  )}
                  <div className="del-question-form">
                    <input
                      type="text"
                      className="field-input sm del-question-input"
                      value={questionDraft}
                      disabled={replyBusy}
                      placeholder="或输入自定义回复…"
                      onChange={(e) => setQuestionDraft(e.target.value)}
                      {...questionIme.compositionProps}
                      onKeyDown={(e) => {
                        if (questionIme.handleImeKeyDown(e)) return;
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          void handleReplyQ(questionDraft);
                        }
                      }}
                    />
                    <button
                      type="button"
                      className="btn primary xs"
                      disabled={replyBusy || !questionDraft.trim()}
                      onClick={() => void handleReplyQ(questionDraft)}
                    >
                      <span>{replyBusy ? '发送中' : '确认回复'}</span>
                    </button>
                  </div>
                </div>
              )}

              <div className="subthread-composer">
                <textarea
                  ref={composerRef}
                  rows={1}
                  className="subthread-composer-in"
                  value={draft}
                  disabled={sending}
                  placeholder={`直接对 @${selectedChild.slug.replace(/^@/, '')} 补充指令或追问…（Enter 发送，Shift+Enter 换行）`}
                  onChange={(e) => setDraft(e.target.value)}
                  {...composerIme.compositionProps}
                  onCompositionUpdate={() => {
                    composerIme.compositionProps.onCompositionUpdate();
                    syncSubthreadComposerHeight(false);
                    requestAnimationFrame(() => syncSubthreadComposerHeight(false));
                  }}
                  onCompositionEnd={() => {
                    composerIme.compositionProps.onCompositionEnd();
                    syncSubthreadComposerHeight(true);
                    requestAnimationFrame(() => syncSubthreadComposerHeight(true));
                  }}
                  onKeyDown={(e) => {
                    if (composerIme.handleImeKeyDown(e)) return;
                    if (e.key === 'Enter' && !e.shiftKey) {
                      e.preventDefault();
                      void handleSend();
                    }
                  }}
                />
                <button
                  type="button"
                  className="send-btn sm"
                  disabled={sending || !draft.trim()}
                  aria-label="向子任务发送消息"
                  onClick={() => void handleSend()}
                >
                  <Send size={13} strokeWidth={1.6} />
                </button>
              </div>
            </>
          )}
        </div>

        {overviewRailOpen && (
          <>
            <div
              className="subthread-rail-backdrop"
              aria-hidden="true"
              onClick={handleCloseOverviewRail}
            />
            <aside
              ref={railAsideRef}
              id={overviewRailId}
              className="subthread-rail"
              aria-label="子任务总览侧边栏"
              data-side="right"
            >
              <div className="subthread-rail-head">
                <span className="subthread-rail-head-title">
                  <span>总览目录</span>
                  <span className="subthread-rail-head-count mono">{summaryStats.total}</span>
                </span>
                <button
                  ref={railCloseBtnRef}
                  type="button"
                  className="icon-btn xs"
                  title="收拢总览侧边栏"
                  aria-label="收拢总览侧边栏"
                  onClick={handleCloseOverviewRailFromButton}
                >
                  <PanelRightClose size={13} strokeWidth={1.6} />
                </button>
              </div>
              <div className="subthread-rail-list">
                <SubthreadNavList
                  childThreads={childThreads}
                  cardByChildId={cardByChildId}
                  selectedChildId={selectedChild?.id ?? null}
                  totalCount={summaryStats.total}
                  runningCount={summaryStats.running}
                  waitingCount={summaryStats.waiting}
                  doneCount={summaryStats.done}
                  onPick={handleRailPick}
                />
              </div>
              <div className="subthread-rail-foot">
                <button
                  type="button"
                  className="btn secondary xs subthread-rail-add"
                  onClick={onOpenDelegateModal}
                >
                  <Plus size={12} strokeWidth={1.7} />
                  <span>委派子任务</span>
                </button>
                {summaryStats.activeCount > 0 && (
                  <button
                    type="button"
                    className="btn ghost xs del-stop-btn"
                    title="停止全部运行中的子任务"
                    onClick={onStopAllChildren}
                  >
                    <CircleStop size={12} strokeWidth={1.6} />
                    <span>全部停止</span>
                  </button>
                )}
              </div>
            </aside>
          </>
        )}
      </div>
    </div>
  );
}

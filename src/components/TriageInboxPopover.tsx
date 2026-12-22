import React, { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import {
  ArrowUpRight,
  BotMessageSquare,
  Check,
  CheckCheck,
  CircleAlert,
  CircleCheck,
  Eye,
  Inbox,
  LoaderCircle,
  PackageCheck,
  RotateCw,
  ShieldAlert,
  ShieldCheck,
  X,
} from 'lucide-react';
import { AnimatePresence, m } from 'motion/react';
import { ipc } from '../lib/ipc';
import { FAST_EXIT, SPRING_SNAPPY } from '../lib/motion';
import type { EngineId } from '../types/ipc';
import { AnchoredPopover, type PopoverOrigin } from './motion/Overlays';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { EngineLogo } from './VendorLogo';
import '../styles/orca-inbox-split.css';

export type SidebarThreadFilter = 'all' | 'running' | 'attention';

export type TriageApprovalKind = 'permission' | 'question' | 'decision' | 'child_question';

export interface TriageApprovalItem {
  id: string;
  /** Defaults to 'permission' for interactive ACP tool approval items */
  kind?: TriageApprovalKind;
  requestId?: string;
  sessionId?: string;
  threadId: string;
  threadTitle: string;
  repoName?: string | null;
  engine?: EngineId | null;
  title: string;
  /** Command or tool invocation preview displayed inside the inbox card */
  commandPreview?: string | null;
  toolName?: string | null;
  description?: string | null;
  /** Explicit prefix for「总是允许此前缀」; auto-derived if omitted */
  commandPrefix?: string | null;
  risk?: 'low' | 'medium' | 'high' | 'critical' | string | null;
  riskLabel?: string | null;
  /** Optional custom CTA label for non-permission items (e.g. '前往回答') */
  actionLabel?: string | null;
  /** Optional linked BotTodo ref (`seq` or `id`) to open directly in RightStage `事项` tab */
  todoRef?: string | null;
  createdAt?: string | null;
  options?: Array<{ id: string; label: string; kind?: string }>;
}

export interface TriageInterruptedItem {
  id: string;
  threadId: string;
  threadTitle: string;
  repoName?: string | null;
  engine?: EngineId | null;
  reason: string;
  errorCode?: string | null;
  turnId?: string | null;
  occurredAt?: string | null;
}

export interface TriageCompletedItem {
  id: string;
  kind?: 'thread' | 'todo_deliverable';
  todoSeq?: number;
  todoRef?: string;
  botName?: string;
  deliverableLinksCount?: number;
  threadId: string;
  threadTitle: string;
  repoName?: string | null;
  engine?: EngineId | null;
  summary?: string | null;
  filesChanged?: number | null;
  add?: number | null;
  del?: number | null;
  completedAt?: string | null;
}

export interface TriageBotRunItem {
  id: string;
  botId: string;
  botName: string;
  threadId?: string | null;
  status: 'running' | 'ok' | 'error' | string;
  triggerKind?: 'manual' | 'cron' | string;
  engine?: EngineId | string | null;
  outputSummary?: string | null;
  startedAt?: string | null;
  finishedAt?: string | null;
  durationMs?: number | null;
}

export type TriageInboxPlacement = 'bottom-left' | 'bottom-right' | 'top-left' | 'top-right';

export interface TriageInboxPopoverProps {
  approvals: TriageApprovalItem[];
  interrupted: TriageInterruptedItem[];
  completed: TriageCompletedItem[];
  botRuns: TriageBotRunItem[];
  /** Optional controlled open state */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  /** Popover placement relative to trigger button */
  placement?: TriageInboxPlacement;
  /** Tighter trigger padding for compact TitleBar / Sidebar headers */
  compact?: boolean;
  className?: string;
  onJumpToThread: (threadId: string) => void;
  onJumpToTodo?: (threadId: string, todoRef: string) => void;
  onApproveOnce?: (item: TriageApprovalItem) => void | Promise<void>;
  onAlwaysAllowPrefix?: (item: TriageApprovalItem, prefix: string) => void | Promise<void>;
  onDenyApproval?: (item: TriageApprovalItem) => void | Promise<void>;
  onJumpAndRetry?: (threadId: string) => void | Promise<void>;
  onMarkRead?: (threadId: string) => void | Promise<void>;
  onMarkTodoDeliverableRead?: (todoRef: string) => void | Promise<void>;
  onMarkAllRead?: () => void | Promise<void>;
  onJumpToBotThread?: (threadId: string | null, botId: string) => void;
}

export interface SidebarStatusFilterBarProps {
  value: SidebarThreadFilter;
  onChange: (next: SidebarThreadFilter) => void;
  counts?: {
    all?: number;
    running?: number;
    attention?: number;
  };
  className?: string;
}

type InboxSectionScope = 'all' | 'approvals' | 'interrupted' | 'completed' | 'bots';

const POPOVER_ORIGIN: Record<TriageInboxPlacement, PopoverOrigin> = {
  'bottom-left': 'top left',
  'bottom-right': 'top right',
  'top-left': 'bottom left',
  'top-right': 'bottom right',
};

function formatRelativeTime(raw?: string | null): string | null {
  const clean = raw?.trim();
  if (!clean) return null;
  if (/^\d{4}-\d{2}-\d{2}/.test(clean)) {
    const ts = Date.parse(clean);
    if (!Number.isNaN(ts)) {
      const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
      if (diffSec < 60) return '刚刚';
      const diffMin = Math.floor(diffSec / 60);
      if (diffMin < 60) return `${diffMin}m`;
      const diffHour = Math.floor(diffMin / 60);
      if (diffHour < 24) return `${diffHour}h`;
      const diffDay = Math.floor(diffHour / 24);
      if (diffDay < 30) return `${diffDay}d`;
      const d = new Date(ts);
      return `${d.getMonth() + 1}/${d.getDate()}`;
    }
  }
  return clean;
}

function formatDurationMs(durationMs?: number | null): string | null {
  if (typeof durationMs !== 'number' || !Number.isFinite(durationMs) || durationMs < 0) {
    return null;
  }
  if (durationMs < 1000) return `${Math.round(durationMs)}ms`;
  const secs = durationMs / 1000;
  if (secs < 60) return `${secs.toFixed(secs < 10 ? 1 : 0)}s`;
  const mins = Math.floor(secs / 60);
  const remSecs = Math.round(secs % 60);
  return remSecs > 0 ? `${mins}m${remSecs}s` : `${mins}m`;
}

function deriveCommandPrefix(item: TriageApprovalItem): string {
  const explicit = item.commandPrefix?.trim();
  if (explicit) return explicit;
  const candidate = (item.commandPreview || item.description || item.toolName || item.title || '')
    .split('\n')[0]
    ?.trim();
  if (!candidate) return item.title || 'tool';
  const cleaned = candidate.replace(/^[$>]\s*/, '').trim();
  const tokens = cleaned.split(/\s+/).filter(Boolean);
  if (tokens.length >= 1 && /^[a-z0-9_./:-]+$/i.test(tokens[0])) {
    return tokens.slice(0, Math.min(2, tokens.length)).join(' ');
  }
  return item.toolName?.trim() || item.title.trim() || 'tool';
}

function normalizeRiskMeta(
  risk?: string | null,
  riskLabel?: string | null,
): { tone: 'high' | 'medium' | 'low'; label: string } | null {
  const raw = (risk || '').trim().toLowerCase();
  if (!raw && !riskLabel?.trim()) return null;
  if (raw === 'critical' || raw === 'high' || raw === 'danger' || raw === 'destructive') {
    return { tone: 'high', label: riskLabel?.trim() || (raw === 'critical' ? '极高风险' : '高风险') };
  }
  if (raw === 'medium' || raw === 'moderate' || raw === 'warn' || raw === 'warning') {
    return { tone: 'medium', label: riskLabel?.trim() || '中风险' };
  }
  if (raw === 'low' || raw === 'safe' || raw === 'info') {
    return { tone: 'low', label: riskLabel?.trim() || '低风险' };
  }
  return { tone: 'medium', label: riskLabel?.trim() || risk || '需确认' };
}

function normalizeBotStatus(status: string): {
  tone: 'run' | 'ok' | 'danger' | 'neutral';
  label: string;
} {
  const s = (status || '').trim().toLowerCase();
  if (s === 'running' || s === 'active' || s === 'queued') {
    return { tone: 'run', label: '运行中' };
  }
  if (s === 'silent_ok') {
    return { tone: 'ok', label: '静默通过' };
  }
  if (s === 'skipped_precheck') {
    return { tone: 'neutral', label: '预检跳过' };
  }
  if (s === 'circuit_open') {
    return { tone: 'danger', label: '已熔断' };
  }
  if (s === 'ok' || s === 'done' || s === 'success' || s === 'completed') {
    return { tone: 'ok', label: '已完成' };
  }
  if (s === 'error' || s === 'failed' || s === 'timeout') {
    return { tone: 'danger', label: '异常' };
  }
  return { tone: 'neutral', label: status || '已结束' };
}

export function TriageInboxPopover({
  approvals,
  interrupted,
  completed,
  botRuns,
  open: controlledOpen,
  onOpenChange,
  placement = 'bottom-right',
  compact = false,
  className = '',
  onJumpToThread,
  onJumpToTodo,
  onApproveOnce,
  onAlwaysAllowPrefix,
  onDenyApproval,
  onJumpAndRetry,
  onMarkRead,
  onMarkTodoDeliverableRead,
  onMarkAllRead,
  onJumpToBotThread,
}: TriageInboxPopoverProps) {
  const scopeLayoutId = useId();
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  const [activeScope, setActiveScope] = useState<InboxSectionScope>('all');
  const [busyIds, setBusyIds] = useState<Record<string, boolean>>({});
  const [markingAll, setMarkingAll] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);

  const isControlled = typeof controlledOpen === 'boolean';
  const isOpen = isControlled ? controlledOpen : uncontrolledOpen;

  const setOpen = useCallback(
    (next: boolean) => {
      if (!isControlled) {
        setUncontrolledOpen(next);
      }
      onOpenChange?.(next);
    },
    [isControlled, onOpenChange],
  );

  useEffect(() => {
    if (!isOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown, true);
    };
  }, [isOpen, setOpen]);

  const urgentCount = approvals.length + interrupted.length;
  const actionableCount = urgentCount + completed.length;
  const sortedCompleted = useMemo(() => {
    if (completed.length <= 1) return completed;
    const deliverables: TriageCompletedItem[] = [];
    const threads: TriageCompletedItem[] = [];
    for (let i = 0; i < completed.length; i += 1) {
      if (completed[i].kind === 'todo_deliverable') {
        deliverables.push(completed[i]);
      } else {
        threads.push(completed[i]);
      }
    }
    return deliverables.length === 0 || threads.length === 0
      ? completed
      : [...deliverables, ...threads];
  }, [completed]);

  const botErrorCount = useMemo(
    () =>
      botRuns.filter((run) => {
        const s = run.status.toLowerCase();
        return s === 'error' || s === 'failed' || s === 'circuit_open';
      }).length,
    [botRuns],
  );
  const badgeCount = actionableCount > 0 ? actionableCount : botErrorCount;
  const badgeTone: 'danger' | 'warn' | 'neutral' =
    interrupted.length > 0 || botErrorCount > 0
      ? 'danger'
      : approvals.length > 0
      ? 'warn'
      : 'neutral';

  const totalEntries =
    approvals.length + interrupted.length + completed.length + botRuns.length;

  const runBusyAction = useCallback(async (busyKey: string, task: () => void | Promise<void>) => {
    setBusyIds((prev) => ({ ...prev, [busyKey]: true }));
    try {
      await task();
    } finally {
      setBusyIds((prev) => {
        if (!prev[busyKey]) return prev;
        const next = { ...prev };
        delete next[busyKey];
        return next;
      });
    }
  }, []);

  const handleJump = useCallback(
    (threadId: string) => {
      setOpen(false);
      onJumpToThread(threadId);
    },
    [onJumpToThread, setOpen],
  );

  const handleJumpApproval = useCallback(
    (item: TriageApprovalItem) => {
      setOpen(false);
      if (item.todoRef && onJumpToTodo) {
        onJumpToTodo(item.threadId, item.todoRef);
        return;
      }
      onJumpToThread(item.threadId);
    },
    [onJumpToThread, onJumpToTodo, setOpen],
  );

  const handleJumpCompleted = useCallback(
    (item: TriageCompletedItem) => {
      setOpen(false);
      const ref = item.todoRef ?? (item.todoSeq != null ? String(item.todoSeq) : null);
      if (item.kind === 'todo_deliverable' && ref && onJumpToTodo) {
        onJumpToTodo(item.threadId, ref);
        return;
      }
      onJumpToThread(item.threadId);
    },
    [onJumpToThread, onJumpToTodo, setOpen],
  );

  const handleMarkAllReadClick = useCallback(async () => {
    if (markingAll || completed.length === 0) return;
    setMarkingAll(true);
    try {
      if (onMarkAllRead) {
        await onMarkAllRead();
      } else {
        for (const item of completed) {
          const ref = item.todoRef ?? (item.todoSeq != null ? String(item.todoSeq) : null);
          if (item.kind === 'todo_deliverable' && ref) {
            if (onMarkTodoDeliverableRead) {
              await onMarkTodoDeliverableRead(ref);
            } else {
              await ipc.markBotTodoDeliverableRead(ref);
            }
          } else if (onMarkRead) {
            await onMarkRead(item.threadId);
          }
        }
      }
    } finally {
      setMarkingAll(false);
    }
  }, [completed, markingAll, onMarkAllRead, onMarkRead, onMarkTodoDeliverableRead]);

  const showApprovals =
    activeScope === 'approvals' || (activeScope === 'all' && approvals.length > 0);
  const showInterrupted =
    activeScope === 'interrupted' || (activeScope === 'all' && interrupted.length > 0);
  const showCompleted =
    activeScope === 'completed' || (activeScope === 'all' && completed.length > 0);
  const showBots = activeScope === 'bots' || (activeScope === 'all' && botRuns.length > 0);

  return (
    <div
      ref={rootRef}
      className={`ois-inbox-root ${className}`.trim()}
      onMouseDown={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        className={`ois-inbox-trigger ${compact ? 'is-compact' : ''} ${
          isOpen ? 'is-open' : ''
        } ${urgentCount > 0 ? 'has-urgent' : ''} ${badgeCount > 0 ? 'has-badge' : ''}`.trim()}
        aria-expanded={isOpen}
        aria-haspopup="dialog"
        aria-label={badgeCount > 0 ? `收件箱（${badgeCount} 项待处理）` : '收件箱'}
        title={badgeCount > 0 ? `收件箱 · ${badgeCount} 项待处理` : '收件箱'}
        onClick={() => setOpen(!isOpen)}
      >
        <Inbox size={14} strokeWidth={1.65} />
        <AnimatePresence mode="popLayout" initial={false}>
          {badgeCount > 0 && (
            <m.span
              key={`badge-${badgeCount}-${badgeTone}`}
              initial={{ opacity: 0, scale: 0.72 }}
              animate={{ opacity: 1, scale: 1, transition: SPRING_SNAPPY }}
              exit={{ opacity: 0, scale: 0.72, transition: FAST_EXIT }}
              className={`ois-inbox-trigger-badge tone-${badgeTone}`}
            >
              {badgeCount > 99 ? '99+' : badgeCount}
            </m.span>
          )}
        </AnimatePresence>
      </button>

      <AnchoredPopover
        open={isOpen}
        origin={POPOVER_ORIGIN[placement]}
        role="dialog"
        ariaLabel="统一收件箱"
        className={`ois-inbox-popover place-${placement}`}
      >
        <div className="ois-inbox-head">
          <div className="ois-inbox-head-title">
            <Inbox size={14} strokeWidth={1.7} />
            <span>收件箱</span>
            <span className="ois-inbox-head-count">
              {totalEntries > 0 ? `${totalEntries} 条` : '已清空'}
            </span>
          </div>
          <div className="ois-inbox-head-actions">
            {completed.length > 0 && (onMarkAllRead || onMarkRead) && (
              <button
                type="button"
                className="ois-inbox-quiet-btn"
                disabled={markingAll}
                onClick={() => {
                  void handleMarkAllReadClick();
                }}
              >
                {markingAll ? (
                  <LoaderCircle size={12} strokeWidth={1.8} className="ois-spin" />
                ) : (
                  <CheckCheck size={12} strokeWidth={1.7} />
                )}
                <span>全部已阅</span>
              </button>
            )}
            <button
              type="button"
              className="ois-icon-btn"
              aria-label="关闭收件箱"
              title="关闭 (Esc)"
              onClick={() => setOpen(false)}
            >
              <X size={13} strokeWidth={1.7} />
            </button>
          </div>
        </div>

        <div className="ois-inbox-scope-bar" role="tablist" aria-label="收件箱分组筛选">
          {(
            [
              { id: 'all', label: '全部', count: totalEntries, tone: 'neutral' },
              { id: 'approvals', label: '待审批', count: approvals.length, tone: 'warn' },
              { id: 'interrupted', label: '异常中断', count: interrupted.length, tone: 'danger' },
              { id: 'completed', label: '待验收', count: completed.length, tone: 'neutral' },
              { id: 'bots', label: 'Bot', count: botRuns.length, tone: 'neutral' },
            ] as const
          ).map((tab) => {
            const active = activeScope === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                className={`ois-inbox-scope-chip tone-${tab.tone} ${
                  active ? 'is-active' : ''
                }`.trim()}
                onClick={() => setActiveScope(tab.id)}
              >
                {active && (
                  <SlidingIndicator
                    layoutId={`ois-inbox-scope-${scopeLayoutId}`}
                    className="ois-inbox-scope-pill"
                  />
                )}
                <span className="ois-inbox-scope-content">
                  <span>{tab.label}</span>
                  {tab.count > 0 && <span className="ois-inbox-scope-num">{tab.count}</span>}
                </span>
              </button>
            );
          })}
        </div>

        <div className="ois-inbox-scroll">
          {totalEntries === 0 ? (
            <div className="ois-inbox-empty">
              <CircleCheck size={20} strokeWidth={1.5} />
              <div className="ois-inbox-empty-title">收件箱已清空</div>
              <div className="ois-inbox-empty-sub">暂无待审批、异常中断、待验收或 Bot 动态</div>
            </div>
          ) : (
            <>
              {showApprovals && (
                <section className="ois-inbox-section" aria-label="待审批">
                  <div className="ois-inbox-sec-head">
                    <span className="ois-inbox-sec-title tone-warn">
                      <ShieldAlert size={12} strokeWidth={1.8} />
                      <span>待审批 · Needs You</span>
                    </span>
                    <span className="ois-inbox-sec-count">{approvals.length}</span>
                  </div>
                  {approvals.length === 0 ? (
                    <div className="ois-inbox-empty">
                      <div className="ois-inbox-empty-sub">当前没有待审批请求</div>
                    </div>
                  ) : (
                    <div className="ois-inbox-list">
                      {approvals.map((item) => {
                        const itemKind: TriageApprovalKind = item.kind ?? 'permission';
                        const isPermission = itemKind === 'permission';
                        const busy = Boolean(busyIds[`approval:${item.id}`]);
                        const riskMeta = normalizeRiskMeta(
                          item.risk,
                          item.riskLabel ??
                            (itemKind === 'question'
                              ? '待回答'
                              : itemKind === 'decision'
                              ? '待决策'
                              : itemKind === 'child_question'
                              ? '子代理提问'
                              : null),
                        );
                        const previewText =
                          item.commandPreview?.trim() ||
                          item.description?.trim() ||
                          item.toolName?.trim() ||
                          '';
                        const suggestedPrefix = isPermission ? deriveCommandPrefix(item) : '';
                        const timeText = formatRelativeTime(item.createdAt);
                        const jumpCtaLabel =
                          item.actionLabel?.trim() ||
                          (itemKind === 'question'
                            ? '前往回答'
                            : itemKind === 'decision'
                            ? '前往决策'
                            : '前往回复');

                        return (
                          <div key={item.id} className="ois-inbox-card tone-approval">
                            <div className="ois-inbox-card-top">
                              <button
                                type="button"
                                className="ois-inbox-thread-link"
                                title={
                                  item.todoRef
                                    ? `打开事项 #${item.todoRef} 拍板：${item.threadTitle}`
                                    : `跳转到对话：${item.threadTitle}`
                                }
                                onClick={() => handleJumpApproval(item)}
                              >
                                <span className="ois-inbox-meta-row">
                                  {item.engine && <EngineLogo engine={item.engine} size={12} />}
                                  {item.repoName && (
                                    <span className="ois-inbox-repo-tag">{item.repoName}</span>
                                  )}
                                  <span className="ois-inbox-thread-tag">{item.threadTitle}</span>
                                </span>
                                <span className="ois-inbox-card-title">{item.title}</span>
                              </button>

                              {riskMeta ? (
                                <span className={`ois-risk-badge tone-${riskMeta.tone}`}>
                                  {riskMeta.label}
                                </span>
                              ) : (
                                timeText && <span className="ois-inbox-time">{timeText}</span>
                              )}
                            </div>

                            {previewText && (
                              <div
                                className={
                                  isPermission ? 'ois-inbox-cmd-preview' : 'ois-inbox-card-desc'
                                }
                                title={previewText}
                              >
                                {isPermission &&
                                item.toolName &&
                                item.commandPreview &&
                                !previewText.startsWith(item.toolName)
                                  ? `${item.toolName} · ${previewText}`
                                  : previewText}
                              </div>
                            )}

                            <div className="ois-inbox-actions">
                              {isPermission ? (
                                <>
                                  <button
                                    type="button"
                                    className="ois-btn tone-ok"
                                    disabled={busy || !onApproveOnce}
                                    onClick={() => {
                                      if (!onApproveOnce) return;
                                      void runBusyAction(`approval:${item.id}`, () =>
                                        onApproveOnce(item),
                                      );
                                    }}
                                  >
                                    {busy ? (
                                      <LoaderCircle
                                        size={11}
                                        strokeWidth={1.8}
                                        className="ois-spin"
                                      />
                                    ) : (
                                      <Check size={11} strokeWidth={1.9} />
                                    )}
                                    <span>允许</span>
                                  </button>

                                  <button
                                    type="button"
                                    className="ois-btn tone-primary"
                                    disabled={busy || !onAlwaysAllowPrefix}
                                    title={`添加规则并允许：${suggestedPrefix}`}
                                    onClick={() => {
                                      if (!onAlwaysAllowPrefix) return;
                                      void runBusyAction(`approval:${item.id}`, () =>
                                        onAlwaysAllowPrefix(item, suggestedPrefix),
                                      );
                                    }}
                                  >
                                    <ShieldCheck size={11} strokeWidth={1.8} />
                                    <span>总是允许此前缀</span>
                                  </button>

                                  <button
                                    type="button"
                                    className="ois-btn tone-danger"
                                    disabled={busy || !onDenyApproval}
                                    onClick={() => {
                                      if (!onDenyApproval) return;
                                      void runBusyAction(`approval:${item.id}`, () =>
                                        onDenyApproval(item),
                                      );
                                    }}
                                  >
                                    <X size={11} strokeWidth={1.8} />
                                    <span>拒绝</span>
                                  </button>
                                </>
                              ) : (
                                <button
                                  type="button"
                                  className="ois-btn tone-primary"
                                  onClick={() => handleJumpApproval(item)}
                                >
                                  <ArrowUpRight size={11} strokeWidth={1.8} />
                                  <span>{jumpCtaLabel}</span>
                                </button>
                              )}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </section>
              )}

              {showInterrupted && (
                <section className="ois-inbox-section" aria-label="异常中断">
                  <div className="ois-inbox-sec-head">
                    <span className="ois-inbox-sec-title tone-danger">
                      <CircleAlert size={12} strokeWidth={1.8} />
                      <span>异常中断</span>
                    </span>
                    <span className="ois-inbox-sec-count">{interrupted.length}</span>
                  </div>
                  {interrupted.length === 0 ? (
                    <div className="ois-inbox-empty">
                      <div className="ois-inbox-empty-sub">没有异常中断的会话</div>
                    </div>
                  ) : (
                    <div className="ois-inbox-list">
                      {interrupted.map((item) => {
                        const busy = Boolean(busyIds[`retry:${item.id}`]);
                        const timeText = formatRelativeTime(item.occurredAt);
                        return (
                          <div key={item.id} className="ois-inbox-card tone-danger">
                            <div className="ois-inbox-card-top">
                              <button
                                type="button"
                                className="ois-inbox-thread-link"
                                onClick={() => handleJump(item.threadId)}
                              >
                                <span className="ois-inbox-meta-row">
                                  {item.engine && <EngineLogo engine={item.engine} size={12} />}
                                  {item.repoName && (
                                    <span className="ois-inbox-repo-tag">{item.repoName}</span>
                                  )}
                                  {item.errorCode && (
                                    <span className="ois-inbox-time">{item.errorCode}</span>
                                  )}
                                </span>
                                <span className="ois-inbox-card-title">{item.threadTitle}</span>
                              </button>
                              {timeText && <span className="ois-inbox-time">{timeText}</span>}
                            </div>

                            <div className="ois-inbox-card-desc">{item.reason}</div>

                            <div className="ois-inbox-actions">
                              <button
                                type="button"
                                className="ois-btn tone-primary"
                                disabled={busy || !onJumpAndRetry}
                                onClick={() => {
                                  if (!onJumpAndRetry) return;
                                  setOpen(false);
                                  void runBusyAction(`retry:${item.id}`, () =>
                                    onJumpAndRetry(item.threadId),
                                  );
                                }}
                              >
                                {busy ? (
                                  <LoaderCircle
                                    size={11}
                                    strokeWidth={1.8}
                                    className="ois-spin"
                                  />
                                ) : (
                                  <RotateCw size={11} strokeWidth={1.8} />
                                )}
                                <span>跳转并重试</span>
                              </button>
                              <button
                                type="button"
                                className="ois-btn tone-ghost"
                                onClick={() => handleJump(item.threadId)}
                              >
                                <span>仅查看</span>
                              </button>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </section>
              )}

              {showCompleted && (
                <section className="ois-inbox-section" aria-label="已完成待验收">
                  <div className="ois-inbox-sec-head">
                    <span className="ois-inbox-sec-title tone-ok">
                      <CircleCheck size={12} strokeWidth={1.8} />
                      <span>已完成待验收</span>
                    </span>
                    <span className="ois-inbox-sec-count">{completed.length}</span>
                  </div>
                  {completed.length === 0 ? (
                    <div className="ois-inbox-empty">
                      <div className="ois-inbox-empty-sub">没有未阅的已完成任务</div>
                    </div>
                  ) : (
                    <div className="ois-inbox-list">
                      {sortedCompleted.map((item) => {
                        const busy = Boolean(busyIds[`read:${item.id}`]);
                        const timeText = formatRelativeTime(item.completedAt);
                        const isDeliverable = item.kind === 'todo_deliverable';
                        const todoRef =
                          item.todoRef ?? (item.todoSeq != null ? String(item.todoSeq) : null);
                        const canMarkItemRead = isDeliverable
                          ? Boolean(todoRef || onMarkRead)
                          : Boolean(onMarkRead);
                        const hasDiffStats =
                          (typeof item.add === 'number' && item.add > 0) ||
                          (typeof item.del === 'number' && item.del > 0);
                        return (
                          <div
                            key={item.id}
                            className={`ois-inbox-card ${isDeliverable ? 'is-deliverable' : ''}`.trim()}
                          >
                            <div className="ois-inbox-card-top">
                              <button
                                type="button"
                                className="ois-inbox-thread-link"
                                onClick={() => handleJumpCompleted(item)}
                              >
                                <span className="ois-inbox-meta-row">
                                  {isDeliverable ? (
                                    <PackageCheck size={12} strokeWidth={1.8} />
                                  ) : (
                                    item.engine && <EngineLogo engine={item.engine} size={12} />
                                  )}
                                  {isDeliverable && item.todoSeq != null && (
                                    <span className="ois-inbox-repo-tag">#{item.todoSeq}</span>
                                  )}
                                  {isDeliverable && item.botName && (
                                    <span className="ois-inbox-thread-tag">{item.botName}</span>
                                  )}
                                  {isDeliverable &&
                                    typeof item.deliverableLinksCount === 'number' &&
                                    item.deliverableLinksCount > 0 && (
                                      <span className="ois-inbox-time">
                                        {item.deliverableLinksCount} 个直达链接
                                      </span>
                                    )}
                                  {!isDeliverable && item.repoName && (
                                    <span className="ois-inbox-repo-tag">{item.repoName}</span>
                                  )}
                                  {typeof item.filesChanged === 'number' && item.filesChanged > 0 && (
                                    <span className="ois-inbox-time">{item.filesChanged} 文件</span>
                                  )}
                                  {hasDiffStats && (
                                    <span className="ois-diff-stat">
                                      <span className="ois-stat-add">+{item.add ?? 0}</span>
                                      <span className="ois-stat-del">-{item.del ?? 0}</span>
                                    </span>
                                  )}
                                </span>
                                <span className="ois-inbox-card-title">{item.threadTitle}</span>
                              </button>
                              {timeText && <span className="ois-inbox-time">{timeText}</span>}
                            </div>

                            {item.summary && (
                              <div className="ois-inbox-card-desc">{item.summary}</div>
                            )}

                            <div className="ois-inbox-actions">
                              <button
                                type="button"
                                className="ois-btn tone-primary"
                                onClick={() => handleJumpCompleted(item)}
                              >
                                <Eye size={11} strokeWidth={1.8} />
                                <span>{isDeliverable ? '查阅交付' : '查看'}</span>
                              </button>
                              {canMarkItemRead && (
                                <button
                                  type="button"
                                  className="ois-btn tone-ghost"
                                  disabled={busy}
                                  onClick={() => {
                                    void runBusyAction(`read:${item.id}`, async () => {
                                      if (isDeliverable && todoRef) {
                                        if (onMarkTodoDeliverableRead) {
                                          await onMarkTodoDeliverableRead(todoRef);
                                        } else {
                                          await ipc.markBotTodoDeliverableRead(todoRef);
                                        }
                                        return;
                                      }
                                      if (onMarkRead) {
                                        await onMarkRead(item.threadId);
                                      }
                                    });
                                  }}
                                >
                                  {busy ? (
                                    <LoaderCircle
                                      size={11}
                                      strokeWidth={1.8}
                                      className="ois-spin"
                                    />
                                  ) : (
                                    <Check size={11} strokeWidth={1.8} />
                                  )}
                                  <span>标为已阅</span>
                                </button>
                              )}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </section>
              )}

              {showBots && (
                <section className="ois-inbox-section" aria-label="Bot 动态">
                  <div className="ois-inbox-sec-head">
                    <span className="ois-inbox-sec-title">
                      <BotMessageSquare size={12} strokeWidth={1.8} />
                      <span>Bot 动态</span>
                    </span>
                    <span className="ois-inbox-sec-count">{botRuns.length}</span>
                  </div>
                  {botRuns.length === 0 ? (
                    <div className="ois-inbox-empty">
                      <div className="ois-inbox-empty-sub">暂无近期 Bot 运行记录</div>
                    </div>
                  ) : (
                    <div className="ois-inbox-list">
                      {botRuns.map((run) => {
                        const st = normalizeBotStatus(run.status);
                        const dur = formatDurationMs(run.durationMs);
                        const timeText = formatRelativeTime(run.finishedAt || run.startedAt);
                        const canJump = Boolean(run.threadId || onJumpToBotThread);

                        const handleOpenBot = () => {
                          setOpen(false);
                          if (onJumpToBotThread) {
                            onJumpToBotThread(run.threadId ?? null, run.botId);
                          } else if (run.threadId) {
                            onJumpToThread(run.threadId);
                          }
                        };

                        return (
                          <div key={run.id} className="ois-inbox-card">
                            <div className="ois-inbox-card-top">
                              <button
                                type="button"
                                className="ois-inbox-thread-link"
                                disabled={!canJump}
                                onClick={handleOpenBot}
                              >
                                <span className="ois-inbox-meta-row">
                                  <span className="ois-inbox-repo-tag">
                                    {run.triggerKind === 'cron' ? '定时触发' : '手动触发'}
                                  </span>
                                  {dur && <span className="ois-inbox-time">{dur}</span>}
                                  {timeText && <span className="ois-inbox-time">{timeText}</span>}
                                </span>
                                <span className="ois-inbox-card-title">{run.botName}</span>
                              </button>
                              <span className={`ois-status-pill tone-${st.tone}`}>
                                {st.tone === 'run' && (
                                  <LoaderCircle
                                    size={10}
                                    strokeWidth={1.9}
                                    className="ois-spin"
                                  />
                                )}
                                <span>{st.label}</span>
                              </span>
                            </div>

                            {run.outputSummary && (
                              <div className="ois-inbox-card-desc">{run.outputSummary}</div>
                            )}

                            {canJump && (
                              <div className="ois-inbox-actions">
                                <button
                                  type="button"
                                  className="ois-btn tone-ghost"
                                  onClick={handleOpenBot}
                                >
                                  <ArrowUpRight size={11} strokeWidth={1.8} />
                                  <span>前往 Bot 对话</span>
                                </button>
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </section>
              )}
            </>
          )}
        </div>
      </AnchoredPopover>
    </div>
  );
}

const FILTER_OPTIONS: ReadonlyArray<{
  id: SidebarThreadFilter;
  label: string;
  countTone: 'neutral' | 'run' | 'warn';
}> = [
  { id: 'all', label: '全部', countTone: 'neutral' },
  { id: 'running', label: '运行中', countTone: 'run' },
  { id: 'attention', label: '待处理', countTone: 'warn' },
];

export function SidebarStatusFilterBar({
  value,
  onChange,
  counts,
  className = '',
}: SidebarStatusFilterBarProps) {
  const layoutId = useId();

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const idx = FILTER_OPTIONS.findIndex((opt) => opt.id === value);
    if (idx < 0) return;
    if (e.key === 'ArrowRight') {
      e.preventDefault();
      onChange(FILTER_OPTIONS[(idx + 1) % FILTER_OPTIONS.length].id);
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault();
      onChange(FILTER_OPTIONS[(idx - 1 + FILTER_OPTIONS.length) % FILTER_OPTIONS.length].id);
    }
  };

  return (
    <div
      role="tablist"
      aria-label="对话状态筛选"
      className={`ois-sb-filter ${className}`.trim()}
      onKeyDown={handleKeyDown}
    >
      {FILTER_OPTIONS.map((opt) => {
        const active = value === opt.id;
        const count =
          opt.id === 'all'
            ? counts?.all
            : opt.id === 'running'
            ? counts?.running
            : counts?.attention;
        const showCount = typeof count === 'number' && count > 0;

        return (
          <button
            key={opt.id}
            type="button"
            role="tab"
            aria-selected={active}
            tabIndex={active ? 0 : -1}
            className={`ois-sb-filter-btn ${active ? 'is-active' : ''}`.trim()}
            onClick={() => onChange(opt.id)}
          >
            {active && (
              <SlidingIndicator
                layoutId={`ois-sb-filter-${layoutId}`}
                className="ois-sb-filter-pill"
              />
            )}
            <span className="ois-sb-filter-content">
              <span>{opt.label}</span>
              {showCount && (
                <span className={`ois-sb-filter-count tone-${opt.countTone}`}>
                  {count > 99 ? '99+' : count}
                </span>
              )}
            </span>
          </button>
        );
      })}
    </div>
  );
}

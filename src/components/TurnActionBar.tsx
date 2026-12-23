import React, { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { AnimatePresence, m } from 'motion/react';
import {
  ArrowDown,
  Check,
  Copy,
  GitFork,
  History,
  Info,
  Pencil,
  RotateCcw,
} from 'lucide-react';
import { ipc } from '../lib/ipc';
import {
  hasVisibleAssistantContent,
  sanitizeAssistantDisplayText,
} from '../lib/assistantSanitize';
import {
  formatCacheTooltip,
  formatCompactTokens,
  formatDurationMs,
  formatMetricsBreakdownTooltip,
  formatTps,
  formatTtft,
  hasVisibleTurnMetrics,
} from '../lib/telemetry';
import { FAST_EXIT, SPRING_POPOVER } from '../lib/motion';
import {
  TURN_RESTORE_CONFIRM_MS,
  canCopyTurnText,
  createTurnCopyController,
  getRestoreCheckpointMeta,
  getTurnCopyLabel,
  hasTurnActionFeedback,
  nextRestoreConfirmStep,
  type TurnActionRole,
  type TurnCopyController,
} from '../lib/turnActionBar';
import type { EngineId, StreamItem, TurnMetrics } from '../types/ipc';
import { ENGINE_META, EngineLogo } from './VendorLogo';
import {
  beginSmoothProgrammaticScroll,
  clearExternalGrowthSpacer,
  getExternalFollowLock,
  recordProgrammaticScrollTop,
} from './VirtualizedStreamList';
import '../styles/composer-chat-orca.css';

/* ============================================================================
   Per-Turn Action Bar (User & Assistant — Restraint Icon-Only Toolbar)
   ============================================================================ */

const DEFAULT_CLIPBOARD_WRITERS = {
  writePrimary: (value: string) => ipc.writeClipboardText(value),
} as const;

export const SCROLL_BOTTOM_SHOW_DEBOUNCE_MS = 150;

export function buildTurnMetricsCompactSummary(metrics?: TurnMetrics | null): {
  shortLabel: string;
  detailLines: string[];
  tooltipText: string;
} | null {
  if (!hasVisibleTurnMetrics(metrics)) return null;
  const shortLabel =
    metrics.durationMs != null && metrics.durationMs > 0
      ? formatDurationMs(metrics.durationMs)
      : metrics.ttftMs != null
      ? formatTtft(metrics.ttftMs)
      : metrics.outputTokens != null && metrics.outputTokens > 0
      ? `${formatCompactTokens(metrics.outputTokens)} tok`
      : metrics.tps != null && metrics.tps > 0
      ? formatTps(metrics.tps)
      : '';

  const detailLines: string[] = [];
  if (metrics.durationMs != null && metrics.durationMs > 0) {
    detailLines.push(`耗时 ${formatDurationMs(metrics.durationMs)}`);
  }
  if (metrics.ttftMs != null) {
    detailLines.push(`首字延迟 TTFT ${formatTtft(metrics.ttftMs)}`);
  }
  if (metrics.tps != null && metrics.tps > 0) {
    detailLines.push(`速度 ${formatTps(metrics.tps)}`);
  }
  const cacheTip = formatCacheTooltip(metrics);
  if (cacheTip) {
    detailLines.push(cacheTip);
  }
  const breakdown = formatMetricsBreakdownTooltip(metrics);
  if (breakdown) {
    for (const line of breakdown.split('\n')) {
      if (line.trim() && !detailLines.includes(line.trim())) {
        detailLines.push(line.trim());
      }
    }
  }
  if (!shortLabel && detailLines.length === 0) return null;
  return {
    shortLabel: shortLabel || '详情',
    detailLines,
    tooltipText: detailLines.join('\n'),
  };
}

export interface TurnActionBarProps {
  role: TurnActionRole;
  turnId: string;
  /** Raw text or Markdown to copy */
  text: string;
  /** Optional settled turn telemetry shown compactly on hover/focus with Info tooltip */
  metrics?: TurnMetrics | null;
  /** Checkpoint ID recorded before this user turn; enables `回退代码到此轮前` */
  checkpointId?: string | null;
  /** Optional descriptive checkpoint label for tooltip */
  checkpointLabel?: string | null;
  /** Disable mutating actions while a turn is currently running */
  disabled?: boolean;
  /** Keep visible without requiring parent hover */
  alwaysVisible?: boolean;
  /** Require a second click within 3s before triggering checkpoint restore */
  confirmRestore?: boolean;
  className?: string;
  onCopy?: (text: string) => void;
  onRetry?: (turnId: string) => void | Promise<void>;
  onEditResend?: (turnId: string, text: string) => void | Promise<void>;
  onRestoreCheckpoint?: (checkpointId: string, turnId: string) => void | Promise<void>;
  onFork?: (turnId: string) => void | Promise<void>;
}

export const TurnActionBar = React.memo(function TurnActionBar({
  role,
  turnId,
  text,
  metrics,
  checkpointId,
  checkpointLabel,
  disabled = false,
  alwaysVisible = false,
  confirmRestore = false,
  className,
  onCopy,
  onRetry,
  onEditResend,
  onRestoreCheckpoint,
  onFork,
}: TurnActionBarProps) {
  const [copied, setCopied] = useState(false);
  const [pendingRestoreConfirm, setPendingRestoreConfirm] = useState(false);
  const metricsTooltipId = useId();

  const copyControllerRef = useRef<TurnCopyController | null>(null);
  if (copyControllerRef.current === null) {
    copyControllerRef.current = createTurnCopyController();
  }
  const restoreTimerRef = useRef<number | null>(null);
  const prevTurnIdRef = useRef(turnId);
  const prevRestoreScopeRef = useRef<{
    checkpointId: string | null | undefined;
    canRestore: boolean;
  }>({
    checkpointId,
    canRestore: role === 'user' && Boolean(checkpointId && onRestoreCheckpoint),
  });

  const canCopy = canCopyTurnText(text);
  const canRestore = role === 'user' && Boolean(checkpointId && onRestoreCheckpoint);

  useEffect(() => {
    const controller = copyControllerRef.current;
    if (prevTurnIdRef.current !== turnId) {
      prevTurnIdRef.current = turnId;
      setCopied(false);
      setPendingRestoreConfirm(false);
    }
    return () => {
      controller?.invalidate();
      if (restoreTimerRef.current !== null) {
        window.clearTimeout(restoreTimerRef.current);
        restoreTimerRef.current = null;
      }
    };
  }, [turnId]);

  useEffect(() => {
    if (!canCopy) {
      copyControllerRef.current?.invalidate();
      setCopied((prev) => (prev ? false : prev));
    }
  }, [canCopy]);

  useEffect(() => {
    const scopeChanged =
      prevRestoreScopeRef.current.checkpointId !== checkpointId ||
      prevRestoreScopeRef.current.canRestore !== canRestore;
    prevRestoreScopeRef.current = { checkpointId, canRestore };
    if (disabled || !canRestore || scopeChanged) {
      if (restoreTimerRef.current !== null) {
        window.clearTimeout(restoreTimerRef.current);
        restoreTimerRef.current = null;
      }
      setPendingRestoreConfirm((prev) => (prev ? false : prev));
    }
  }, [checkpointId, canRestore, disabled]);

  const handleCopy = useCallback(() => {
    if (!canCopy) return;
    void copyControllerRef.current?.copy({
      text,
      writers: DEFAULT_CLIPBOARD_WRITERS,
      onCopiedChange: setCopied,
      onSuccess: onCopy,
    });
  }, [canCopy, text, onCopy]);

  const handleRestoreClick = useCallback(() => {
    if (!checkpointId || !onRestoreCheckpoint || disabled) return;
    if (nextRestoreConfirmStep({ confirmRestore, pendingRestoreConfirm }) === 'arm') {
      setPendingRestoreConfirm(true);
      if (restoreTimerRef.current !== null) window.clearTimeout(restoreTimerRef.current);
      restoreTimerRef.current = window.setTimeout(() => {
        setPendingRestoreConfirm(false);
        restoreTimerRef.current = null;
      }, TURN_RESTORE_CONFIRM_MS);
      return;
    }
    setPendingRestoreConfirm(false);
    if (restoreTimerRef.current !== null) {
      window.clearTimeout(restoreTimerRef.current);
      restoreTimerRef.current = null;
    }
    void onRestoreCheckpoint(checkpointId, turnId);
  }, [checkpointId, confirmRestore, disabled, pendingRestoreConfirm, onRestoreCheckpoint, turnId]);

  const copyLabel = getTurnCopyLabel(role, copied);
  const restoreMeta = canRestore && checkpointId
    ? getRestoreCheckpointMeta(checkpointId, checkpointLabel, pendingRestoreConfirm)
    : null;
  const hasFeedback = hasTurnActionFeedback({
    copied,
    pendingRestoreConfirm,
    canRestore,
    disabled,
  });

  const metricsSummary = useMemo(
    () => (role === 'assistant' ? buildTurnMetricsCompactSummary(metrics) : null),
    [role, metrics],
  );

  const hasAnyAction =
    canCopy ||
    Boolean(metricsSummary) ||
    (role === 'assistant' && Boolean(onRetry || onFork)) ||
    (role === 'user' && Boolean(onEditResend || canRestore || onFork));
  if (!hasAnyAction) {
    return null;
  }

  return (
    <div
      className={[
        'turn-action-bar',
        role === 'user' ? 'role-user' : 'role-assistant',
        alwaysVisible ? 'always-visible' : '',
        hasFeedback ? 'has-feedback' : '',
        className ?? '',
      ]
        .filter(Boolean)
        .join(' ')}
      role="toolbar"
      aria-label={role === 'assistant' ? '回复操作栏' : '消息操作栏'}
    >
      {/* Copy / Copy Markdown (static icons without spring transition wrapper) */}
      {canCopy && (
        <button
          type="button"
          className={`turn-act-btn ${copied ? 'copied' : ''}`}
          title={copyLabel}
          aria-label={copyLabel}
          onClick={handleCopy}
        >
          <span className="turn-act-icon-slot" aria-hidden="true">
            {copied ? (
              <Check size={14} strokeWidth={1.8} />
            ) : (
              <Copy size={14} strokeWidth={1.6} />
            )}
          </span>
        </button>
      )}

      {/* Assistant-Specific Actions */}
      {role === 'assistant' && (
        <>
          {onRetry && (
            <button
              type="button"
              className="turn-act-btn"
              disabled={disabled}
              title="重试"
              aria-label="重试"
              onClick={() => void onRetry(turnId)}
            >
              <RotateCcw size={14} strokeWidth={1.6} />
            </button>
          )}

          {onFork && (
            <button
              type="button"
              className="turn-act-btn"
              disabled={disabled}
              title="从此轮 Fork 分支"
              aria-label="从此轮 Fork 分支"
              onClick={() => void onFork(turnId)}
            >
              <GitFork size={14} strokeWidth={1.6} />
            </button>
          )}
        </>
      )}

      {/* User-Specific Actions */}
      {role === 'user' && (
        <>
          {onEditResend && (
            <button
              type="button"
              className="turn-act-btn"
              disabled={disabled}
              title="编辑并重发"
              aria-label="编辑并重发"
              onClick={() => void onEditResend(turnId, text)}
            >
              <Pencil size={14} strokeWidth={1.6} />
            </button>
          )}

          {canRestore && restoreMeta && (
            <button
              type="button"
              className={`turn-act-btn ${
                pendingRestoreConfirm ? 'has-label restore-confirm' : 'restore-warn'
              }`}
              disabled={disabled}
              title={restoreMeta.title}
              aria-label={restoreMeta.ariaLabel}
              onClick={handleRestoreClick}
            >
              <History size={14} strokeWidth={1.6} />
              {pendingRestoreConfirm && <span>再次点击确认回退</span>}
            </button>
          )}

          {onFork && (
            <button
              type="button"
              className="turn-act-btn"
              disabled={disabled}
              title="从此轮 Fork 分支"
              aria-label="从此轮 Fork 分支"
              onClick={() => void onFork(turnId)}
            >
              <GitFork size={14} strokeWidth={1.6} />
            </button>
          )}
        </>
      )}
      {/* Compact settled telemetry readout + hover/focus Info Tooltip (no duplicate native title) */}
      {metricsSummary && (
        <span
          className="turn-act-metrics"
          tabIndex={0}
          role="note"
          aria-label={`本轮指标：${metricsSummary.shortLabel}`}
          aria-describedby={metricsSummary.detailLines.length > 0 ? metricsTooltipId : undefined}
        >
          <span className="turn-act-metrics-dur">{metricsSummary.shortLabel}</span>
          <Info size={12.5} strokeWidth={1.75} className="turn-act-metrics-ico" aria-hidden="true" />
          {metricsSummary.detailLines.length > 0 && (
            <span id={metricsTooltipId} className="turn-act-metrics-popover" role="tooltip">
              {metricsSummary.detailLines.map((line, idx) => (
                <span key={idx} className="turn-act-metrics-line">
                  {line}
                </span>
              ))}
            </span>
          )}
        </span>
      )}
    </div>
  );
});

/* ============================================================================
   ChatScrollNavigator (Floating "回到底部" Pill + Turn Outline Jump)
   ============================================================================ */

export interface ChatTurnOutlineItem {
  id: string;
  role: 'user' | 'assistant';
  preview: string;
  time?: string;
  engine?: EngineId;
  /** 1-based display number */
  index?: number;
}

function stripInlineMarkdownForOutline(raw: string): string {
  return raw
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/(\*\*|__)(.*?)\1/g, '$2')
    .replace(/(\*|_)(.*?)\1/g, '$2')
    .replace(/~~(.*?)~~/g, '$1')
    .replace(/^[#>*\-\s]+/, '')
    .replace(/\s+/g, ' ')
    .trim();
}

export function extractTurnOutlineFromStream(
  stream: readonly StreamItem[],
): ChatTurnOutlineItem[] {
  const result: ChatTurnOutlineItem[] = [];
  let seq = 0;
  for (const item of stream) {
    if (item.type === 'user') {
      seq += 1;
      const clean = stripInlineMarkdownForOutline(item.text);
      const mentionPrefix = item.mention ? `${item.mention} ` : '';
      const preview = `${mentionPrefix}${clean || '(附件消息)'}`.slice(0, 140);
      result.push({
        id: item.id,
        role: 'user',
        preview,
        time: item.time,
        index: seq,
      });
    } else if (item.type === 'assistant') {
      if (!hasVisibleAssistantContent(item)) continue;
      seq += 1;
      const cleanText = sanitizeAssistantDisplayText(item.text);
      const firstLine =
        cleanText
          .split('\n')
          .map((l) => stripInlineMarkdownForOutline(l))
          .find((l) => l.length > 0) ??
        (item.toolCalls && item.toolCalls.length > 0
          ? `已执行 ${item.toolCalls.length} 项操作`
          : item.thought?.trim()
          ? '思考过程'
          : '(回复)');
      result.push({
        id: item.id,
        role: 'assistant',
        preview: firstLine.slice(0, 140),
        time: item.time,
        engine: item.engine,
        index: seq,
      });
    }
  }
  return result;
}

export interface ChatScrollNavigatorProps {
  /** Scroll container ref for automatic scrolled-up detection & smooth scroll */
  scrollContainerRef?: React.RefObject<HTMLElement | null>;
  /** Controlled visibility override (omit for automatic scroll detection) */
  visible?: boolean;
  /** Distance from bottom (px) required before showing pill (default 140) */
  thresholdPx?: number;
  /** Optional badge count of unseen/new content below viewport */
  unreadCount?: number;
  /** Explicit turn outline list */
  turns?: readonly ChatTurnOutlineItem[];
  /** Stream items to derive turn outline from when `turns` is omitted */
  stream?: readonly StreamItem[];
  /** Currently highlighted turn id in the outline */
  activeTurnId?: string | null;
  /** Custom scroll-to-bottom handler */
  onScrollToBottom?: () => void;
  /** Custom jump-to-turn handler */
  onJumpToTurn?: (turnId: string) => void;
  /** Position with `position: absolute` instead of `position: sticky` */
  floating?: boolean;
  className?: string;
}

const OUTLINE_OPEN_DWELL_MS = 220;
const OUTLINE_SWITCH_DWELL_MS = 120;

export function ChatScrollNavigator({
  scrollContainerRef,
  visible,
  thresholdPx = 140,
  unreadCount = 0,
  turns,
  stream,
  activeTurnId = null,
  onScrollToBottom,
  onJumpToTurn,
  floating = true,
  className,
}: ChatScrollNavigatorProps) {
  const [autoVisible, setAutoVisible] = useState(false);
  const autoVisibleRef = useRef(false);
  autoVisibleRef.current = autoVisible;
  const [isScrollable, setIsScrollable] = useState(false);
  const [refAttachTick, setRefAttachTick] = useState(0);
  const [hoveredTick, setHoveredTick] = useState<{
    entry: ChatTurnOutlineItem;
    displayIndex: number;
    centerY: number;
  } | null>(null);
  const hoveredTickRef = useRef(hoveredTick);
  hoveredTickRef.current = hoveredTick;
  const hoverTimerRef = useRef<number | null>(null);
  const showDebounceTimerRef = useRef<number | null>(null);
  const [detectedActiveTurnId, setDetectedActiveTurnId] = useState<string | null>(null);
  const railRef = useRef<HTMLDivElement | null>(null);

  const clearShowDebounce = useCallback(() => {
    if (showDebounceTimerRef.current !== null) {
      window.clearTimeout(showDebounceTimerRef.current);
      showDebounceTimerRef.current = null;
    }
  }, []);

  const cancelPendingHover = useCallback(() => {
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
  }, []);

  const clearHover = useCallback(() => {
    cancelPendingHover();
    setHoveredTick(null);
  }, [cancelPendingHover]);

  useEffect(() => cancelPendingHover, [cancelPendingHover]);

  const outlineItems = useMemo<readonly ChatTurnOutlineItem[]>(() => {
    if (turns) return turns;
    if (stream) return extractTurnOutlineFromStream(stream);
    return [];
  }, [turns, stream]);

  const firstOutlineId = outlineItems[0]?.id ?? '';
  useEffect(() => {
    clearHover();
  }, [firstOutlineId, clearHover]);

  // Keep the tick rail calm and scannable even in very long threads (at most 32 ticks)
  const railItems = useMemo<readonly ChatTurnOutlineItem[]>(() => {
    if (outlineItems.length <= 32) return outlineItems;
    const userTurns = outlineItems.filter((item) => item.role === 'user');
    if (userTurns.length > 0 && userTurns.length <= 32) return userTurns;
    const step = outlineItems.length / 32;
    const sampled: ChatTurnOutlineItem[] = [];
    for (let i = 0; i < 32; i += 1) {
      const idx = Math.min(outlineItems.length - 1, Math.floor(i * step));
      sampled.push(outlineItems[idx]);
    }
    return sampled;
  }, [outlineItems]);

  useEffect(() => {
    const el = scrollContainerRef?.current;
    if (!el) {
      clearShowDebounce();
      if (typeof visible !== 'boolean') {
        autoVisibleRef.current = false;
        setAutoVisible(false);
      }
      setIsScrollable(false);
      // Retry binding once on next frame if caller attaches `scrollContainerRef` after initial mount
      if (scrollContainerRef && refAttachTick < 2 && typeof window !== 'undefined') {
        const retryId = window.requestAnimationFrame(() => {
          setRefAttachTick((t) => t + 1);
        });
        return () => window.cancelAnimationFrame(retryId);
      }
      return undefined;
    }

    const readEffectiveScrollHeight = (): number => {
      const spacerPx = getExternalFollowLock(el)?.growthSpacerPx ?? 0;
      return Math.max(0, el.scrollHeight - spacerPx);
    };

    let rafId = 0;
    const compute = () => {
      rafId = 0;
      const effectiveScrollHeight = readEffectiveScrollHeight();
      const overflowPx = effectiveScrollHeight - el.clientHeight;
      setIsScrollable(overflowPx > 48);
      if (typeof visible !== 'boolean') {
        const distanceFromBottom = effectiveScrollHeight - el.scrollTop - el.clientHeight;
        if (distanceFromBottom <= thresholdPx) {
          // Instant 0ms hide when returning to bottom
          clearShowDebounce();
          if (autoVisibleRef.current) {
            autoVisibleRef.current = false;
            setAutoVisible(false);
          }
        } else if (!autoVisibleRef.current && showDebounceTimerRef.current === null) {
          // 150ms debounced reveal prevents jitter flash; skip timer once already visible
          showDebounceTimerRef.current = window.setTimeout(() => {
            showDebounceTimerRef.current = null;
            const liveEffective = readEffectiveScrollHeight();
            const liveDist = liveEffective - el.scrollTop - el.clientHeight;
            if (liveDist > thresholdPx) {
              autoVisibleRef.current = true;
              setAutoVisible(true);
            }
          }, SCROLL_BOTTOM_SHOW_DEBOUNCE_MS);
        }
      }

      if (!activeTurnId && outlineItems.length >= 2) {
        const nodes = el.querySelectorAll<HTMLElement>('[data-turn-id]');
        if (nodes.length > 0) {
          const containerTop = el.getBoundingClientRect().top;
          const anchorY = containerTop + Math.min(180, el.clientHeight * 0.35);
          let bestId: string | null = null;
          let bestDist = Number.POSITIVE_INFINITY;
          for (let i = 0; i < nodes.length; i += 1) {
            const node = nodes[i];
            const rect = node.getBoundingClientRect();
            if (rect.bottom < containerTop - 40) continue;
            const dist = Math.abs(rect.top - anchorY);
            if (dist < bestDist) {
              bestDist = dist;
              bestId = node.dataset.turnId ?? null;
            }
          }
          if (bestId) {
            setDetectedActiveTurnId((prev) => (prev === bestId ? prev : bestId));
          }
        }
      }
    };

    const schedule = () => {
      if (rafId !== 0) return;
      rafId = window.requestAnimationFrame(compute);
    };

    compute();
    el.addEventListener('scroll', schedule, { passive: true });
    const resizeObs =
      typeof ResizeObserver !== 'undefined' ? new ResizeObserver(schedule) : null;
    resizeObs?.observe(el);

    return () => {
      if (rafId !== 0) window.cancelAnimationFrame(rafId);
      clearShowDebounce();
      el.removeEventListener('scroll', schedule);
      resizeObs?.disconnect();
    };
  }, [
    scrollContainerRef,
    refAttachTick,
    visible,
    thresholdPx,
    activeTurnId,
    outlineItems.length,
    clearShowDebounce,
  ]);

  const isVisible = typeof visible === 'boolean' ? visible : autoVisible;
  const resolvedActiveTurnId =
    activeTurnId ?? detectedActiveTurnId ?? outlineItems[outlineItems.length - 1]?.id ?? null;

  useEffect(() => {
    if (!hoveredTick) return undefined;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') clearHover();
    };
    const handleVisibility = () => {
      if (document.hidden) clearHover();
    };
    const feedEl = scrollContainerRef?.current ?? null;
    window.addEventListener('keydown', handleKeyDown, true);
    window.addEventListener('blur', clearHover);
    document.addEventListener('visibilitychange', handleVisibility);
    feedEl?.addEventListener('wheel', clearHover, { passive: true });
    return () => {
      window.removeEventListener('keydown', handleKeyDown, true);
      window.removeEventListener('blur', clearHover);
      document.removeEventListener('visibilitychange', handleVisibility);
      feedEl?.removeEventListener('wheel', clearHover);
    };
  }, [hoveredTick, scrollContainerRef, clearHover]);

  const handleTickHover = useCallback(
    (
      entry: ChatTurnOutlineItem,
      displayIndex: number,
      target: HTMLButtonElement,
      immediate = false,
    ) => {
      const centerY = target.offsetTop + target.offsetHeight / 2;
      cancelPendingHover();
      if (immediate) {
        setHoveredTick({ entry, displayIndex, centerY });
        return;
      }
      // Require intentional pointer dwell so brushing past the rail or sweeping rapidly
      // across ticks never flashes intermediate preview bubbles.
      const delayMs = hoveredTickRef.current ? OUTLINE_SWITCH_DWELL_MS : OUTLINE_OPEN_DWELL_MS;
      hoverTimerRef.current = window.setTimeout(() => {
        hoverTimerRef.current = null;
        setHoveredTick({ entry, displayIndex, centerY });
      }, delayMs);
    },
    [cancelPendingHover],
  );

  const handleRailLeave = useCallback(() => {
    clearHover();
  }, [clearHover]);

  const handleScrollBottom = useCallback(() => {
    clearHover();
    if (onScrollToBottom) {
      onScrollToBottom();
      return;
    }
    const el = scrollContainerRef?.current;
    if (el) {
      clearExternalGrowthSpacer(el);
      const reducedMotion =
        (typeof document !== 'undefined' &&
          document.documentElement.dataset.reducedMotion === 'true') ||
        (typeof window !== 'undefined' &&
          typeof window.matchMedia === 'function' &&
          window.matchMedia('(prefers-reduced-motion: reduce)').matches);
      const lock = getExternalFollowLock(el);
      if (lock) {
        const maxTop = Math.max(0, el.scrollHeight - el.clientHeight);
        if (reducedMotion) {
          lock.pinned = true;
          recordProgrammaticScrollTop(el, maxTop);
        } else {
          beginSmoothProgrammaticScroll(lock, el.scrollTop, maxTop, Date.now(), true);
        }
      }
      el.scrollTo({ top: el.scrollHeight, behavior: reducedMotion ? 'auto' : 'smooth' });
    }
  }, [onScrollToBottom, scrollContainerRef, clearHover]);

  const handleJump = useCallback(
    (turnId: string) => {
      clearHover();
      setDetectedActiveTurnId(turnId);
      if (onJumpToTurn) {
        onJumpToTurn(turnId);
        return;
      }
      const root = scrollContainerRef?.current ?? document;
      const escaped =
        typeof CSS !== 'undefined' && typeof CSS.escape === 'function'
          ? CSS.escape(turnId)
          : turnId.replace(/["\\]/g, '\\$&');
      const target = root.querySelector<HTMLElement>(
        `[data-turn-id="${escaped}"], #turn-${escaped}`,
      );
      target?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    },
    [onJumpToTurn, scrollContainerRef, clearHover],
  );

  // Only show the quiet edge minimap once the conversation actually scrolls and has multiple turns
  const showOutlineRail = isScrollable && outlineItems.length >= 2;

  return (
    <>
      {/* Quiet right-edge tick-rail minimap: hovering a tick previews ONLY that turn right beside it */}
      {showOutlineRail && (
        <div
          ref={railRef}
          className={`chat-outline-rail-wrap ${hoveredTick ? 'open' : ''}`}
          aria-label="对话大纲导航"
        >
          <div
            className="chat-outline-rail is-quiet"
            role="navigation"
            aria-label="对话轮次目录"
            onMouseLeave={handleRailLeave}
            onBlur={(e) => {
              if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
                handleRailLeave();
              }
            }}
          >
            {railItems.map((entry, idx) => {
              const displayIndex = entry.index ?? idx + 1;
              const isAct = resolvedActiveTurnId === entry.id;
              const isHovered = hoveredTick?.entry.id === entry.id;
              return (
                <button
                  key={entry.id}
                  type="button"
                  className={`chat-outline-tick ${entry.role} ${isAct ? 'active' : ''} ${
                    isHovered ? 'hovered' : ''
                  }`}
                  aria-label={`跳转到第 ${displayIndex} 条：${entry.preview}`}
                  onMouseEnter={(e) => handleTickHover(entry, displayIndex, e.currentTarget, false)}
                  onFocus={(e) => handleTickHover(entry, displayIndex, e.currentTarget, true)}
                  onClick={() => handleJump(entry.id)}
                >
                  <span className="chat-outline-tick-bar" aria-hidden="true" />
                </button>
              );
            })}
          </div>

          <AnimatePresence>
            {hoveredTick && (
              <div
                className="chat-outline-tick-tooltip-slot"
                style={{ top: `${hoveredTick.centerY}px` }}
                aria-hidden="true"
              >
                <m.div
                  className="chat-outline-tick-tooltip"
                  initial={{ opacity: 0, x: 6, scale: 0.96 }}
                  animate={{ opacity: 1, x: 0, scale: 1, transition: SPRING_POPOVER }}
                  exit={{ opacity: 0, x: 4, scale: 0.97, transition: FAST_EXIT }}
                >
                  <div className="chat-outline-tip-meta">
                    <span className="chat-outline-idx">#{hoveredTick.displayIndex}</span>
                    {hoveredTick.entry.role === 'assistant' && hoveredTick.entry.engine ? (
                      <EngineLogo engine={hoveredTick.entry.engine} size={13} />
                    ) : (
                      <span className="avatar user xs">我</span>
                    )}
                    <span className="chat-outline-tip-role">
                      {hoveredTick.entry.role === 'user'
                        ? ''
                        : hoveredTick.entry.engine
                        ? ENGINE_META[hoveredTick.entry.engine]?.name ?? hoveredTick.entry.engine
                        : '助手'}
                    </span>
                    {hoveredTick.entry.time && (
                      <span className="chat-outline-time">{hoveredTick.entry.time}</span>
                    )}
                  </div>
                  <div className="chat-outline-tip-text">{hoveredTick.entry.preview}</div>
                </m.div>
              </div>
            )}
          </AnimatePresence>
        </div>
      )}

      {/* Quiet circular Scroll-to-Bottom button centered above the Composer */}
      <div
        className={[
          'chat-scroll-nav-anchor',
          floating ? 'floating' : '',
          className ?? '',
        ]
          .filter(Boolean)
          .join(' ')}
      >
        <AnimatePresence>
          {isVisible && (
            <m.button
              type="button"
              className="chat-scroll-bottom-btn"
              onClick={handleScrollBottom}
              title="回到底部"
              aria-label="回到底部"
              initial={{ opacity: 0, y: 8, scale: 0.92 }}
              animate={{ opacity: 1, y: 0, scale: 1, transition: SPRING_POPOVER }}
              exit={{ opacity: 0, y: 6, scale: 0.92, transition: FAST_EXIT }}
            >
              <ArrowDown size={15} strokeWidth={1.85} />
              {unreadCount > 0 && (
                <span className="chat-scroll-unread" aria-label={`${unreadCount} 条新消息`}>
                  {unreadCount > 99 ? '99+' : unreadCount}
                </span>
              )}
            </m.button>
          )}
        </AnimatePresence>
      </div>
    </>
  );
}

import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleDot,
  FileCode,
  LoaderCircle,
  Search,
  Terminal,
  Waypoints,
  Wrench,
} from 'kubai-icons-react/line';
import {
  formatSemanticToolActivity,
  getThreadStream,
  subscribeThreadStream,
  type LiveStreamSnapshot,
  type StreamTraceEntry,
} from '../lib/streamStore';
import { extractLiveThoughtSummary, summarizePlanSteps } from '../lib/subthreadLiveProgress';
import { formatTtft } from '../lib/telemetry';
import type { AcpPlanEntry, EngineId, ToolCallSummary } from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { MarkdownContent } from './MarkdownContent';
import { EngineLogo } from './VendorLogo';
import { CollapsibleToolLogList } from './VirtualizedStreamList';
import '../styles/bot-todo-orca.css';

interface LiveStreamViewProps {
  threadId: string;
  isBusy?: boolean;
  fallbackEngine?: EngineId;
  fallbackAuthor?: string;
  planEntries?: AcpPlanEntry[];
  /** When true (e.g. running subagent thread), surface steps + latest 5 operations + thought excerpt expanded by default (collapsible). */
  expandLiveProgress?: boolean;
  feedRef?: React.RefObject<HTMLDivElement | null>;
  onCancel: (sessionId: string, threadId: string) => void;
  onOpenFile?: (localPath: string) => void;
  onOpenUrl?: (url: string) => void;
  onOpenTodo?: (todoRef: string) => void;
}

/**
 * Advance a string slice index safely without splitting UTF-16 surrogate pairs (emoji / CJK ext).
 */
export function safeSliceEnd(str: string, target: number): number {
  if (target >= str.length) return str.length;
  const code = str.charCodeAt(target - 1);
  if (code >= 0xd800 && code <= 0xdbff && target < str.length) {
    return target + 1;
  }
  return target;
}

/**
 * Framerate-independent (`dt`-scaled) smooth character reveal velocity:
 * - Uses an exponential catch-up curve (`backlog / tau`) with a gentle minimum glide speed
 *   so irregular LLM/ACP network packets (10–80 char bursts every 50–120ms) flow continuously
 *   across frames instead of dumping in chunky lumps and freezing between packets.
 * - Adapts automatically to both 60Hz and 120Hz ProMotion displays via `dtMs`, while keeping
 *   steady-state lag under ~75–95ms even on high-throughput models.
 */
export function computeRevealStep(backlog: number, dtMs = 16.67): number {
  if (backlog <= 0) return 0;
  const dt = Math.min(48, Math.max(4, dtMs)) / 1000;
  const tau =
    backlog > 280
      ? 0.04
      : backlog > 120
      ? 0.056
      : backlog > 36
      ? 0.075
      : 0.095;
  const charsPerSec = Math.max(110, backlog / tau);
  return Math.min(backlog, charsPerSec * dt);
}

function isReducedMotionPreferred(): boolean {
  if (typeof document !== 'undefined' && document.documentElement.dataset.reducedMotion === 'true') {
    return true;
  }
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  }
  return false;
}

function hasSnapshotMetaChanged(
  prev: LiveStreamSnapshot | undefined,
  next: LiveStreamSnapshot | undefined,
): boolean {
  if (prev === next) return false;
  if (!prev || !next) return true;
  return (
    prev.sessionId !== next.sessionId ||
    prev.engine !== next.engine ||
    prev.author !== next.author ||
    prev.phase !== next.phase ||
    prev.isPendingSession !== next.isPendingSession ||
    prev.startedAt !== next.startedAt ||
    prev.ttftMs !== next.ttftMs ||
    prev.thought !== next.thought ||
    prev.thoughtStartedAt !== next.thoughtStartedAt ||
    prev.thoughtEndedAt !== next.thoughtEndedAt ||
    prev.toolName !== next.toolName ||
    prev.focusText !== next.focusText ||
    prev.activeActivityLabel !== next.activeActivityLabel ||
    prev.lastActivityLabel !== next.lastActivityLabel ||
    prev.totalToolCalls !== next.totalToolCalls ||
    prev.toolLog !== next.toolLog
  );
}

function formatElapsed(sec: number): string {
  if (sec < 60) return `${sec}s`;
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${m}m ${String(s).padStart(2, '0')}s`;
}

/**
 * Extract the latest concise reasoning heading (e.g. `**Checking layout**` or `### Plan`)
 * so active thinking feels alive like Claude Desktop without dumping raw wall-of-text.
 */
function extractThoughtHeadline(thought: string): string | null {
  if (!thought) return null;
  const lines = thought
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean);
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const line = lines[i];
    const bold = /^\*\*([^*\n]{2,48})\*\*:?$/.exec(line);
    if (bold) return bold[1].trim();
    const heading = /^#{1,4}\s+(.{2,48})$/.exec(line);
    if (heading) return heading[1].replace(/\*\*/g, '').trim();
  }
  return null;
}

/**
 * Claude Desktop–inspired organic 8-ray living thinking spark.
 * Pure GPU transform + opacity (zero paint-clip glitches in macOS WKWebView):
 * - Active: calm multi-beat organic twist & dual-ray petal breathing.
 * - Settled: crisp quiet static mark unifying live and finished thought disclosures.
 */
export function ThinkingSpark({ active }: { active: boolean }) {
  return (
    <span className={`thought-spark ${active ? 'active' : 'settled'}`} aria-hidden="true">
      <svg width="15" height="15" viewBox="0 0 16 16" fill="none">
        {/* Primary cardinal rays */}
        <g className="spark-rays-primary" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round">
          <line x1="8" y1="2.1" x2="8" y2="5.1" />
          <line x1="8" y1="10.9" x2="8" y2="13.9" />
          <line x1="2.1" y1="8" x2="5.1" y2="8" />
          <line x1="10.9" y1="8" x2="13.9" y2="8" />
        </g>
        {/* Secondary diagonal rays (staggered gentle breathing) */}
        <g className="spark-rays-secondary" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round">
          <line x1="3.85" y1="3.85" x2="5.9" y2="5.9" />
          <line x1="10.1" y1="10.1" x2="12.15" y2="12.15" />
          <line x1="12.15" y1="3.85" x2="10.1" y2="5.9" />
          <line x1="5.9" y1="10.1" x2="3.85" y2="12.15" />
        </g>
        <circle className="spark-core" cx="8" cy="8" r="1.15" fill="currentColor" />
      </svg>
    </span>
  );
}

/**
 * Claude Desktop–aligned borderless chain-of-thought disclosure:
 * - Living morphing starburst glyph + WKWebView-safe luminous sheen sweep (never uses
 *   fragile `color: transparent` / `background-clip: text`, so text can never vanish).
 * - Collapsed by default (`open = false`); clicking reveals a quiet left-hairline reasoning drawer.
 */
export const ThoughtDisclosure = React.memo(function ThoughtDisclosure({
  thought,
  isActive = false,
  priorityFocusLabel,
  stepProgressLabel,
  statusLabel,
  elapsedSec,
  ttftMs,
}: {
  thought?: string | null;
  isActive?: boolean;
  priorityFocusLabel?: string | null;
  stepProgressLabel?: string | null;
  statusLabel?: string;
  elapsedSec?: number;
  ttftMs?: number | null;
}) {
  const [open, setOpen] = useState(false);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const clean = thought?.trim() ?? '';
  const hasThought = clean.length > 0;

  useEffect(() => {
    if (!open || !isActive) return;
    const el = panelRef.current;
    if (!el) return;
    const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    if (distFromBottom < 64) {
      el.scrollTop = el.scrollHeight;
    }
  }, [clean, open, isActive]);

  if (!hasThought && !isActive) return null;

  const liveHeadline = isActive ? extractThoughtHeadline(clean) : null;
  const baseLabel = isActive
    ? priorityFocusLabel?.trim() || liveHeadline || statusLabel || '思考中'
    : elapsedSec && elapsedSec > 0
    ? `已思考 ${formatElapsed(elapsedSec)}`
    : '思考过程';

  const showStepProgress = isActive && Boolean(stepProgressLabel?.trim());
  const showLiveTimer = isActive && typeof elapsedSec === 'number' && elapsedSec > 0;
  const showLiveTtft = isActive && typeof ttftMs === 'number' && ttftMs >= 0;

  return (
    <div className={`thought-disclosure ${open ? 'open' : ''} ${isActive ? 'active' : 'settled'}`}>
      <button
        type="button"
        className={`thought-trigger ${hasThought ? '' : 'static'}`}
        tabIndex={hasThought ? undefined : -1}
        aria-expanded={hasThought ? open : undefined}
        onClick={hasThought ? () => setOpen((prev) => !prev) : undefined}
      >
        <ThinkingSpark active={isActive} />
        <span
          className={`thought-trigger-label ${isActive ? 'thought-shimmer' : ''}`}
          title={baseLabel}
        >
          <span className="thought-label-base">{baseLabel}</span>
          {isActive && (
            <span className="thought-label-glow" aria-hidden="true">
              {baseLabel}
            </span>
          )}
        </span>
        {showStepProgress && (
          <span className="thought-trigger-step" title={`任务步骤进度 ${stepProgressLabel}`}>
            {stepProgressLabel}
          </span>
        )}
        {showLiveTimer && (
          <span className="thought-trigger-time">{formatElapsed(elapsedSec)}</span>
        )}
        {showLiveTtft && (
          <span className="thought-trigger-ttft" title={`首字延迟 ${Math.round(ttftMs)}ms`}>
            TTFT {formatTtft(ttftMs)}
          </span>
        )}
        {hasThought && (
          <ChevronRight size={13} strokeWidth={1.65} className="thought-chev" trigger="none" />
        )}
      </button>

      {hasThought && (
        <CollapseRegion open={open}>
          <div
            ref={panelRef}
            className={`thought-panel ${isActive ? 'streaming' : ''}`}
          >
            {clean}
          </div>
        </CollapseRegion>
      )}
    </div>
  );
});

/**
 * Dmitry Sergushkin–caliber crisp single-row Chat Tool Call list:
 * borderless whisper hairline rows with leading monochrome icon, verb + truncated monospace target,
 * and tabular-nums right status / timing. Expandable on demand when a result summary is attached.
 */
function ToolKindGlyph({ toolName }: { toolName: string }) {
  const n = toolName.toLowerCase();
  if (/shell|bash|exec|run_command|terminal|cargo|pnpm|xcode/.test(n)) {
    return <Terminal size={12.5} strokeWidth={1.65} trigger="none" />;
  }
  if (/read|write|edit|file|patch|diff/.test(n)) {
    return <FileCode size={12.5} strokeWidth={1.65} trigger="none" />;
  }
  if (/search|grep|find|glob|query|web/.test(n)) {
    return <Search size={12.5} strokeWidth={1.65} trigger="none" />;
  }
  if (/mesh|tunnel|remote|node|bot/.test(n)) {
    return <Waypoints size={12.5} strokeWidth={1.65} trigger="none" />;
  }
  return <Wrench size={12.5} strokeWidth={1.65} trigger="none" />;
}

export function traceLogToToolCalls(log: StreamTraceEntry[], activeToolName: string | null): ToolCallSummary[] {
  const rows: ToolCallSummary[] = [];
  for (const entry of log) {
    if (entry.kind === 'tool_call') {
      const name = entry.toolName || 'tool';
      const colonIdx = entry.text.indexOf(': ');
      const target = colonIdx >= 0 ? entry.text.slice(colonIdx + 2) : null;
      rows.push({
        id: entry.id,
        toolName: name,
        target,
        status: 'running',
        summary: null,
        time: entry.time,
      });
    } else if (entry.kind === 'tool_result') {
      const name = entry.toolName || 'tool';
      const arrowIdx = entry.text.indexOf('→ ');
      const summary = arrowIdx >= 0 ? entry.text.slice(arrowIdx + 2) : entry.text;
      let matched = false;
      for (let i = rows.length - 1; i >= 0; i -= 1) {
        if (rows[i].toolName === name && rows[i].status === 'running') {
          rows[i] = { ...rows[i], status: 'done', summary, time: entry.time };
          matched = true;
          break;
        }
      }
      if (!matched) {
        rows.push({
          id: entry.id,
          toolName: name,
          target: null,
          status: 'done',
          summary,
          time: entry.time,
        });
      }
    }
  }
  return rows.map((row, idx) => {
    const isLast = idx === rows.length - 1;
    if (row.status === 'running' && (!isLast || activeToolName !== row.toolName)) {
      return { ...row, status: 'done' };
    }
    return row;
  });
}

export const ToolCallRows = React.memo(function ToolCallRows({
  calls,
  totalCount,
  defaultOpen = false,
  activeLabel,
  recentLabel,
}: {
  calls?: ToolCallSummary[] | null;
  totalCount?: number;
  defaultOpen?: boolean;
  activeLabel?: string | null;
  recentLabel?: string | null;
}) {
  const [open, setOpen] = useState(defaultOpen);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const panelRef = useRef<HTMLDivElement | null>(null);

  const summary = useMemo(() => {
    if (!calls || calls.length === 0) {
      return {
        total: 0,
        runningCall: null as ToolCallSummary | null,
        errorCount: 0,
        totalDurationMs: 0,
      };
    }
    let runningCall: ToolCallSummary | null = null;
    let errorCount = 0;
    let totalDurationMs = 0;
    for (const c of calls) {
      if (c.status === 'running') runningCall = c;
      if (c.status === 'error') errorCount += 1;
      if (typeof c.durationMs === 'number' && c.durationMs > 0) {
        totalDurationMs += c.durationMs;
      }
    }
    return {
      total: calls.length,
      runningCall,
      errorCount,
      totalDurationMs,
    };
  }, [calls]);

  useEffect(() => {
    if (!open || !summary.runningCall) return;
    const el = panelRef.current;
    if (!el) return;
    const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    if (distFromBottom < 64) {
      el.scrollTop = el.scrollHeight;
    }
  }, [open, summary.total, summary.runningCall]);

  if (!calls || calls.length === 0) return null;

  const { total, runningCall, errorCount, totalDurationMs } = summary;
  const displayTotal = Math.max(total, totalCount ?? 0);
  const triggerLabel =
    runningCall && displayTotal === 1 ? '正在执行步骤' : `已执行 ${displayTotal} 项操作`;
  const runningSemantic = runningCall
    ? activeLabel?.trim() ||
      formatSemanticToolActivity(runningCall.toolName, runningCall.target)?.active ||
      runningCall.toolName
    : null;
  const settledRecent = !runningCall ? recentLabel?.trim() || null : null;

  return (
    <div className={`tool-disclosure ${open ? 'open' : ''} ${runningCall ? 'active' : 'settled'}`}>
      <button
        type="button"
        className="tool-disclosure-trigger"
        aria-expanded={open}
        title={open ? '收起详细操作记录' : '展开查看详细操作记录'}
        onClick={() => setOpen((prev) => !prev)}
      >
        <span
          className={`tool-disclosure-icon ${
            runningCall ? 'running' : errorCount > 0 ? 'error' : ''
          }`}
          aria-hidden="true"
        >
          {runningCall ? (
            <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" trigger="none" />
          ) : errorCount > 0 ? (
            <CircleAlert size={13} strokeWidth={1.7} trigger="none" />
          ) : (
            <Wrench size={13} strokeWidth={1.6} trigger="none" />
          )}
        </span>
        <span className="tool-disclosure-summary">{triggerLabel}</span>
        {runningSemantic && (
          <span className="tool-disclosure-active" title={runningSemantic}>
            · {runningSemantic}
          </span>
        )}
        {settledRecent && (
          <span className="tool-disclosure-recent" title={`最近：${settledRecent}`}>
            · 最近：{settledRecent}
          </span>
        )}
        {!runningCall && errorCount > 0 && (
          <span className="tool-disclosure-err">· {errorCount} 项异常</span>
        )}
        {!runningCall && totalDurationMs > 0 && (
          <span className="tool-disclosure-dur">
            {totalDurationMs >= 1000
              ? `${(totalDurationMs / 1000).toFixed(1)}s`
              : `${Math.round(totalDurationMs)}ms`}
          </span>
        )}
        <ChevronRight size={13} strokeWidth={1.65} className="tool-disclosure-chev" trigger="none" />
      </button>

      <CollapseRegion open={open}>
        <div ref={panelRef} className="tool-disclosure-panel">
          <CollapsibleToolLogList
            entries={calls}
            visibleCount={12}
            className="tool-call-list"
            ariaLabel="工具调用记录"
            renderEntry={(call) => {
              const hasDetail = Boolean(call.summary?.trim());
              const isOpen = Boolean(expanded[call.id]);
              return (
                <div className={`tool-call-item ${call.status} ${isOpen ? 'open' : ''}`} role="listitem">
                  <button
                    type="button"
                    className={`tool-call-row ${hasDetail ? '' : 'static'}`}
                    aria-expanded={hasDetail ? isOpen : undefined}
                    tabIndex={hasDetail ? undefined : -1}
                    onClick={
                      hasDetail
                        ? () => setExpanded((prev) => ({ ...prev, [call.id]: !prev[call.id] }))
                        : undefined
                    }
                  >
                    <span className="tool-call-icon" aria-hidden="true">
                      <ToolKindGlyph toolName={call.toolName} />
                    </span>
                    <span className="tool-call-name" title={call.toolName}>
                      {call.toolName}
                    </span>
                    {call.target && (
                      <span className="tool-call-target mono" title={call.target}>
                        {call.target}
                      </span>
                    )}
                    <span className="tool-call-tail">
                      {call.durationMs != null && call.durationMs > 0 && (
                        <span className="tool-call-dur mono">
                          {call.durationMs >= 1000
                            ? `${(call.durationMs / 1000).toFixed(1)}s`
                            : `${Math.round(call.durationMs)}ms`}
                        </span>
                      )}
                      {call.status === 'running' ? (
                        <LoaderCircle size={12} strokeWidth={1.7} className="run-icon tool-call-state running" trigger="none" />
                      ) : call.status === 'error' ? (
                        <CircleAlert size={12} strokeWidth={1.7} className="tool-call-state error" trigger="none" />
                      ) : (
                        <Check size={12} strokeWidth={1.8} className="tool-call-state done" trigger="none" />
                      )}
                      {hasDetail && (
                        <ChevronRight size={11} strokeWidth={1.6} className="tool-call-chev" trigger="none" />
                      )}
                    </span>
                  </button>
                  {hasDetail && (
                    <CollapseRegion open={isOpen}>
                      <div className="tool-call-detail mono">{call.summary}</div>
                    </CollapseRegion>
                  )}
                </div>
              );
            }}
          />
        </div>
      </CollapseRegion>
    </div>
  );
});

/**
 * Isolated 60fps streaming bubble that subscribes directly to `streamStore`.
 *
 * Guarantees:
 * 1. Whenever `isBusy` is true, renders a rock-solid Claude Desktop thinking row even if
 *    `streamStore` is still handshaking or was reset by Vite HMR (never vanishes into blank space).
 * 2. Never remounts `<ThoughtDisclosure>` when `__pending__` upgrades to a real ACP sessionId.
 * 3. Smooth rAF text reveal with zero parent `<App />` re-renders per token.
 */
export const LiveStreamView = React.memo(function LiveStreamView({
  threadId,
  isBusy = false,
  fallbackEngine = 'AGY',
  fallbackAuthor,
  planEntries = [],
  expandLiveProgress = false,
  feedRef,
  onCancel,
  onOpenFile,
  onOpenUrl,
  onOpenTodo,
}: LiveStreamViewProps) {
  const [snap, setSnap] = useState<LiveStreamSnapshot | undefined>(() => getThreadStream(threadId));
  const [displayedText, setDisplayedText] = useState<string>(() => getThreadStream(threadId)?.text ?? '');
  const [nowMs, setNowMs] = useState<number>(() => Date.now());
  const [progressExpanded, setProgressExpanded] = useState<boolean>(true);
  const [showAllSubagentTools, setShowAllSubagentTools] = useState<boolean>(false);
  const [showFullSubagentThought, setShowFullSubagentThought] = useState<boolean>(false);
  const busyStartRef = useRef<number>(Date.now());

  useEffect(() => {
    setProgressExpanded(true);
    setShowAllSubagentTools(false);
    setShowFullSubagentThought(false);
  }, [threadId]);

  const prevThreadIdRef = useRef<string>(threadId);
  const prevSnapRef = useRef<LiveStreamSnapshot | undefined>(snap);
  const rawTextRef = useRef<string>(snap?.text ?? '');
  const textRewriteSeqRef = useRef<number>(snap?.textRewriteSeq ?? 0);
  const displayedLenRef = useRef<number>(snap?.text.length ?? 0);
  const charCarryRef = useRef<number>(0);
  const lastFrameMsRef = useRef<number>(0);
  const rafIdRef = useRef<number | null>(null);
  const sessionIdRef = useRef<string | null>(snap?.sessionId ?? null);
  const isPinnedRef = useRef<boolean>(true);
  const lastAutoScrollTopRef = useRef<number>(-1);

  useEffect(() => {
    if (isBusy) {
      busyStartRef.current = Date.now();
    }
  }, [isBusy, threadId]);

  useEffect(() => {
    const stopLoop = () => {
      if (rafIdRef.current != null) {
        cancelAnimationFrame(rafIdRef.current);
        rafIdRef.current = null;
      }
      lastFrameMsRef.current = 0;
    };

    const advanceReveal = (nowPerfMs: number, initialFrame = false): boolean => {
      const full = rawTextRef.current;
      const cur = displayedLenRef.current;
      const backlog = full.length - cur;

      if (backlog <= 0) {
        charCarryRef.current = 0;
        lastFrameMsRef.current = 0;
        return false;
      }

      if (isReducedMotionPreferred()) {
        displayedLenRef.current = full.length;
        charCarryRef.current = 0;
        lastFrameMsRef.current = 0;
        setDisplayedText(full);
        return false;
      }

      const dtMs =
        initialFrame || lastFrameMsRef.current <= 0
          ? 16.67
          : Math.min(48, Math.max(4, nowPerfMs - lastFrameMsRef.current));
      lastFrameMsRef.current = nowPerfMs;

      const rawStep = computeRevealStep(backlog, dtMs);
      const budget = charCarryRef.current + rawStep;
      let wholeChars = Math.floor(budget);

      if (wholeChars < 1) {
        if (initialFrame) {
          wholeChars = 1;
          charCarryRef.current = 0;
        } else {
          charCarryRef.current = budget;
          return true;
        }
      } else {
        charCarryRef.current = Math.max(0, budget - wholeChars);
      }

      const nextLen = safeSliceEnd(full, Math.min(full.length, cur + wholeChars));
      if (nextLen >= full.length) {
        charCarryRef.current = 0;
      }
      displayedLenRef.current = nextLen;
      setDisplayedText(full.slice(0, nextLen));
      return nextLen < rawTextRef.current.length;
    };

    const tick = (frameTime: number) => {
      if (advanceReveal(frameTime, false)) {
        rafIdRef.current = requestAnimationFrame(tick);
      } else {
        rafIdRef.current = null;
        lastFrameMsRef.current = 0;
      }
    };

    const syncFromStore = () => {
      const threadChanged = prevThreadIdRef.current !== threadId;
      prevThreadIdRef.current = threadId;

      const next = getThreadStream(threadId);
      // Only trigger a React state update for `snap` when non-text UI metadata changed.
      // Pure `text_delta` arrivals are driven solely by the rAF reveal loop below, cutting
      // redundant double-renders in half during active streaming.
      if (threadChanged || hasSnapshotMetaChanged(prevSnapRef.current, next)) {
        prevSnapRef.current = next;
        setSnap(next);
      } else {
        prevSnapRef.current = next;
      }

      if (!next) {
        rawTextRef.current = '';
        textRewriteSeqRef.current = 0;
        displayedLenRef.current = 0;
        charCarryRef.current = 0;
        sessionIdRef.current = null;
        setDisplayedText('');
        stopLoop();
        return;
      }

      const nextText = next.text;

      if (threadChanged) {
        // Switching into another thread that is already streaming: snap to its current text
        // immediately instead of replaying old paragraphs from character 0.
        stopLoop();
        charCarryRef.current = 0;
        sessionIdRef.current = next.sessionId;
        rawTextRef.current = nextText;
        textRewriteSeqRef.current = next.textRewriteSeq;
        displayedLenRef.current = nextText.length;
        setDisplayedText(nextText);
        setNowMs(Date.now());
        return;
      }

      const wasEmpty = sessionIdRef.current == null;
      const switchedSession =
        sessionIdRef.current != null &&
        sessionIdRef.current !== next.sessionId &&
        !sessionIdRef.current.startsWith('__pending__:');

      if (
        !wasEmpty &&
        !switchedSession &&
        nextText === rawTextRef.current &&
        next.textRewriteSeq === textRewriteSeqRef.current
      ) {
        sessionIdRef.current = next.sessionId;
        return;
      }

      if (switchedSession) {
        displayedLenRef.current = 0;
        charCarryRef.current = 0;
        stopLoop();
        if (nextText.length === 0) {
          setDisplayedText('');
        }
      } else if (
        next.textRewriteSeq !== textRewriteSeqRef.current ||
        nextText.length < displayedLenRef.current
      ) {
        const clampedLen = safeSliceEnd(nextText, Math.min(displayedLenRef.current, nextText.length));
        displayedLenRef.current = clampedLen;
        charCarryRef.current = 0;
        stopLoop();
        setDisplayedText(nextText.slice(0, clampedLen));
      }
      if (wasEmpty || switchedSession) {
        setNowMs(Date.now());
      }
      sessionIdRef.current = next.sessionId;
      rawTextRef.current = nextText;
      textRewriteSeqRef.current = next.textRewriteSeq;

      if (displayedLenRef.current < rawTextRef.current.length) {
        // Reveal the initial smooth slice synchronously (0-frame TTFT) then glide via rAF.
        if (displayedLenRef.current === 0) {
          stopLoop();
          if (advanceReveal(performance.now(), true)) {
            rafIdRef.current = requestAnimationFrame(tick);
          }
        } else if (rafIdRef.current == null) {
          lastFrameMsRef.current = 0;
          rafIdRef.current = requestAnimationFrame(tick);
        }
      }
    };

    syncFromStore();
    const unsub = subscribeThreadStream(threadId, syncFromStore);
    return () => {
      unsub();
      stopLoop();
    };
  }, [threadId]);

  const isActive = Boolean(snap) || isBusy;
  useEffect(() => {
    if (!isActive) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [isActive, snap?.startedAt]);

  const liveToolCalls = useMemo(
    () => (snap?.toolLog?.length ? traceLogToToolCalls(snap.toolLog, snap.toolName) : []),
    [snap?.toolLog, snap?.toolName],
  );

  // Track whether the feed is pinned to bottom; immediately yield control if the user scrolls up.
  useEffect(() => {
    const el = feedRef?.current;
    if (!el || !isActive) return undefined;

    const syncPin = () => {
      const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
      if (
        lastAutoScrollTopRef.current >= 0 &&
        el.scrollTop < lastAutoScrollTopRef.current - 4
      ) {
        isPinnedRef.current = false;
        lastAutoScrollTopRef.current = -1;
        return;
      }
      isPinnedRef.current = distFromBottom < 96;
      if (!isPinnedRef.current) {
        lastAutoScrollTopRef.current = -1;
      }
    };

    isPinnedRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 96;
    lastAutoScrollTopRef.current = isPinnedRef.current ? el.scrollTop : -1;
    el.addEventListener('scroll', syncPin, { passive: true });
    return () => {
      el.removeEventListener('scroll', syncPin);
    };
  }, [feedRef, threadId, isActive]);

  // Synchronously follow streaming tail growth before paint (zero 1-frame scroll lag).
  useLayoutEffect(() => {
    if (!isActive || !isPinnedRef.current) return;
    const el = feedRef?.current;
    if (!el) return;
    const targetTop = Math.max(0, el.scrollHeight - el.clientHeight);
    if (targetTop - el.scrollTop > 1) {
      el.scrollTop = targetTop;
      lastAutoScrollTopRef.current = el.scrollTop;
    }
  }, [feedRef, isActive, displayedText, liveToolCalls.length, snap?.phase]);

  const planSummary = useMemo(() => {
    const s = summarizePlanSteps(planEntries);
    return {
      activeStepTitle: s.activeTitle,
      progressLabel: s.progressLabel,
      doneCount: s.done,
      totalCount: s.total,
    };
  }, [planEntries]);

  if (!snap && !isBusy) return null;

  const effectiveEngine: EngineId = snap?.engine ?? fallbackEngine;
  const effectiveAuthor = snap?.author ?? fallbackAuthor ?? effectiveEngine;
  const effectiveSessionId = snap?.sessionId ?? `__pending__:${threadId}`;
  const effectivePhase = snap?.phase ?? 'thinking';
  const effectiveStartedAt = snap?.startedAt ?? busyStartRef.current;

  const elapsedSec = Math.max(0, Math.floor((nowMs - effectiveStartedAt) / 1000));
  const thoughtText = snap?.thought.trim() ?? '';
  const hasVisibleText = displayedText.trim().length > 0;
  const isThinkingActive =
    !hasVisibleText ||
    effectivePhase === 'connecting' ||
    effectivePhase === 'thinking' ||
    effectivePhase === 'tool' ||
    effectivePhase === 'cancelling';
  const isInterleavedProgress =
    hasVisibleText &&
    (effectivePhase === 'thinking' || effectivePhase === 'tool' || effectivePhase === 'cancelling');

  const thoughtElapsedSec =
    snap?.thoughtStartedAt != null
      ? Math.max(
          1,
          Math.floor(((snap.thoughtEndedAt ?? nowMs) - snap.thoughtStartedAt) / 1000),
        )
      : elapsedSec;

  const priorityFocusLabel =
    effectivePhase === 'cancelling'
      ? '正在停止'
      : effectivePhase === 'connecting'
      ? '正在连接'
      : snap?.focusText?.trim() ||
        planSummary.activeStepTitle ||
        (effectivePhase === 'tool' ? snap?.activeActivityLabel : null) ||
        null;

  const effectiveTotalTools = Math.max(liveToolCalls.length, snap?.totalToolCalls ?? 0);

  const statusLabel =
    effectivePhase === 'cancelling'
      ? '正在停止'
      : effectivePhase === 'connecting'
      ? '正在连接'
      : effectivePhase === 'tool'
      ? snap?.activeActivityLabel || (snap?.toolName ? `正在处理 · ${snap.toolName}` : '正在执行')
      : effectiveTotalTools > 0
      ? '正在分析下一步'
      : '思考中';

  const liveTtftMs = snap?.ttftMs ?? null;
  const recentToolCalls = liveToolCalls.slice(-5);
  const thoughtExcerpt = extractLiveThoughtSummary(thoughtText, 180);
  const progressHeadline =
    priorityFocusLabel || extractThoughtHeadline(thoughtText) || statusLabel;

  return (
    <div
      className={`msg-agent live-working-msg${isInterleavedProgress ? ' is-interleaved-progress' : ''}`}
      role="status"
      aria-live="polite"
    >
      <div className="msg-agent-head">
        <span className="agent-plate sm">
          <EngineLogo engine={effectiveEngine} size={14} />
        </span>
        <span className="msg-author">{effectiveAuthor}</span>
        {!isThinkingActive && liveTtftMs != null && (
          <span className="live-ttft-meta" title={`首字延迟 ${Math.round(liveTtftMs)}ms`}>
            TTFT {formatTtft(liveTtftMs)}
          </span>
        )}
        <button
          type="button"
          className="link-btn danger msg-head-action"
          disabled={effectivePhase === 'cancelling'}
          onClick={() => onCancel(effectiveSessionId, threadId)}
        >
          {effectivePhase === 'cancelling' ? '停止中…' : '停止'}
        </button>
      </div>

      {expandLiveProgress ? (
        <div className={`slp-card ${progressExpanded ? 'open' : 'collapsed'}`}>
          <button
            type="button"
            className="slp-head"
            aria-expanded={progressExpanded}
            title={progressExpanded ? '收起实时进度明细' : '展开实时进度明细'}
            onClick={() => setProgressExpanded((v) => !v)}
          >
            <div className="slp-head-left">
              <ThinkingSpark active={isThinkingActive} />
              <span className="slp-headline" title={progressHeadline}>
                {progressHeadline}
              </span>
              {planSummary.progressLabel && (
                <span className="slp-pill mono" title={`阶段进度 ${planSummary.progressLabel}`}>
                  {planSummary.progressLabel}
                </span>
              )}
              {effectiveTotalTools > 0 && (
                <span className="slp-pill mono">{effectiveTotalTools} 项操作</span>
              )}
            </div>
            <div className="slp-head-right mono">
              {elapsedSec > 0 && <span>{formatElapsed(elapsedSec)}</span>}
              {liveTtftMs != null && liveTtftMs >= 0 && (
                <span className="slp-ttft" title={`首字延迟 ${Math.round(liveTtftMs)}ms`}>
                  TTFT {formatTtft(liveTtftMs)}
                </span>
              )}
              <span className="slp-toggle-label">
                {progressExpanded ? (
                  <ChevronDown size={13} strokeWidth={1.7} trigger="none" />
                ) : (
                  <ChevronRight size={13} strokeWidth={1.7} trigger="none" />
                )}
              </span>
            </div>
          </button>

          <CollapseRegion open={progressExpanded}>
            <div className="slp-body">
              {planEntries.length > 0 && (
                <div className="slp-section">
                  <div className="slp-section-label">
                    <span>实时步骤</span>
                    {planSummary.progressLabel && (
                      <span className="mono">{planSummary.progressLabel}</span>
                    )}
                  </div>
                  <ol className="slp-plan-list">
                    {planEntries.map((entry, idx) => {
                      const st = (entry.status || '').trim().toLowerCase();
                      const isDoneStep = st === 'completed' || st === 'done';
                      const isActiveStep =
                        st === 'in_progress' ||
                        st === 'in-progress' ||
                        st === 'running' ||
                        st === 'working' ||
                        st === 'active';
                      return (
                        <li
                          key={`slp-step-${idx}`}
                          className={`slp-plan-item ${
                            isDoneStep ? 'done' : isActiveStep ? 'active' : 'pending'
                          }`}
                        >
                          <span className="slp-plan-ico" aria-hidden="true">
                            {isDoneStep ? (
                              <Check size={11} strokeWidth={2} trigger="none" />
                            ) : isActiveStep ? (
                              <LoaderCircle size={11} strokeWidth={1.8} className="run-icon" trigger="none" />
                            ) : (
                              <CircleDot size={10} strokeWidth={1.7} trigger="none" />
                            )}
                          </span>
                          <span className="slp-plan-text">{entry.content}</span>
                        </li>
                      );
                    })}
                  </ol>
                </div>
              )}

              {recentToolCalls.length > 0 && (
                <div className="slp-section">
                  <div className="slp-section-label">
                    <span>
                      最近操作（最新 {recentToolCalls.length}
                      {effectiveTotalTools > recentToolCalls.length
                        ? ` / 共 ${effectiveTotalTools}`
                        : ''}
                      ）
                    </span>
                    {effectiveTotalTools > recentToolCalls.length && (
                      <button
                        type="button"
                        className="slp-inline-btn"
                        onClick={() => setShowAllSubagentTools((v) => !v)}
                      >
                        {showAllSubagentTools
                          ? '收起全部操作'
                          : `查看全部 ${effectiveTotalTools} 项`}
                      </button>
                    )}
                  </div>

                  {!showAllSubagentTools ? (
                    <div className="slp-tool-list" role="list" aria-label="最近实时操作">
                      {recentToolCalls.map((call) => {
                        const sem = formatSemanticToolActivity(call.toolName, call.target);
                        const labelText =
                          call.status === 'running'
                            ? sem?.active || call.toolName
                            : sem?.settled || call.toolName;
                        return (
                          <div
                            key={call.id}
                            className={`slp-tool-row ${call.status}`}
                            role="listitem"
                          >
                            <span className="slp-tool-ico" aria-hidden="true">
                              <ToolKindGlyph toolName={call.toolName} />
                            </span>
                            <span className="slp-tool-name" title={call.toolName}>
                              {labelText}
                            </span>
                            {call.target && !labelText.includes(call.target.slice(0, 12)) && (
                              <span className="slp-tool-target mono" title={call.target}>
                                {call.target}
                              </span>
                            )}
                            <span className="slp-tool-tail mono">
                              {call.time && <span>{call.time}</span>}
                              {call.status === 'running' ? (
                                <LoaderCircle size={11} strokeWidth={1.8} className="run-icon slp-st-run" trigger="none" />
                              ) : call.status === 'error' ? (
                                <CircleAlert size={11} strokeWidth={1.8} className="slp-st-err" trigger="none" />
                              ) : (
                                <Check size={11} strokeWidth={1.9} className="slp-st-ok" trigger="none" />
                              )}
                            </span>
                          </div>
                        );
                      })}
                    </div>
                  ) : (
                    <ToolCallRows
                      calls={liveToolCalls}
                      totalCount={effectiveTotalTools}
                      defaultOpen
                      activeLabel={snap?.activeActivityLabel}
                      recentLabel={isThinkingActive ? snap?.lastActivityLabel : null}
                    />
                  )}
                </div>
              )}

              {thoughtExcerpt && (
                <div className="slp-section">
                  <div className="slp-section-label">
                    <span>最新思考摘要</span>
                    {thoughtText.length > thoughtExcerpt.length + 12 && (
                      <button
                        type="button"
                        className="slp-inline-btn"
                        onClick={() => setShowFullSubagentThought((v) => !v)}
                      >
                        {showFullSubagentThought ? '收起思考' : '展开完整思考'}
                      </button>
                    )}
                  </div>
                  {showFullSubagentThought ? (
                    <div className="slp-thought-full">{thoughtText}</div>
                  ) : (
                    <div className="slp-thought-excerpt">{thoughtExcerpt}</div>
                  )}
                </div>
              )}

              {planEntries.length === 0 &&
                recentToolCalls.length === 0 &&
                !thoughtExcerpt &&
                !hasVisibleText && (
                  <div className="slp-waiting-hint">
                    正在初始化子任务上下文并等待首条执行反馈…
                  </div>
                )}
            </div>
          </CollapseRegion>
        </div>
      ) : (
        <>
          {/* Stable Claude Desktop–style thinking & live focus indicator (never unmounts on sessionId upgrade) */}
          <ThoughtDisclosure
            thought={thoughtText}
            isActive={isThinkingActive}
            priorityFocusLabel={priorityFocusLabel}
            stepProgressLabel={planSummary.progressLabel}
            statusLabel={statusLabel}
            elapsedSec={thoughtElapsedSec}
            ttftMs={liveTtftMs}
          />

          {liveToolCalls.length > 0 && (
            <ToolCallRows
              calls={liveToolCalls}
              totalCount={effectiveTotalTools}
              activeLabel={snap?.activeActivityLabel}
              recentLabel={isThinkingActive ? snap?.lastActivityLabel : null}
            />
          )}
        </>
      )}

      {hasVisibleText && (
        <div className="msg-body">
          <MarkdownContent
            text={displayedText}
            streaming
            onOpenFile={onOpenFile}
            onOpenUrl={onOpenUrl}
            onOpenTodo={onOpenTodo}
          />
        </div>
      )}
    </div>
  );
});

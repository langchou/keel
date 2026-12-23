import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowUpRight,
  Brain,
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
} from 'lucide-react';
import {
  formatSemanticToolActivity,
  getThreadStream,
  subscribeThreadStream,
  type LiveStreamSnapshot,
  type StreamTraceEntry,
} from '../lib/streamStore';
import { extractLiveThoughtSummary, summarizePlanSteps } from '../lib/subthreadLiveProgress';
import type { AcpPlanEntry, DiffFile, EngineId, ToolCallSummary } from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { EntityMonogram } from './EntityMonogram';
import { MarkdownContent } from './MarkdownContent';
import { ENGINE_META, EngineLogo } from './VendorLogo';
import {
  CollapsibleToolLogList,
  DEFAULT_NEAR_BOTTOM_THRESHOLD,
  clearExternalGrowthSpacer,
  evaluateScrollFollowState,
  getExternalFollowLock,
  recordProgrammaticScrollTop,
  setExternalFollowPinned,
  useStreamScrollControllerRef,
} from './VirtualizedStreamList';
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
 * Prevent accidental collapse/expand when the user is dragging or holding a text selection
 * inside a disclosure header or tool row.
 */
export function hasActiveTextSelection(): boolean {
  if (typeof window === 'undefined') return false;
  return Boolean(window.getSelection()?.toString());
}

/**
 * Detect whether a tool call modifies or creates a file so clicking the row can jump
 * directly to the RightStage Diff / File preview.
 * Excludes non-file meta/orchestration tools (`TodoWrite`, `write_todos`, `dispatch_*`).
 */
export function isFileChangeToolName(toolName?: string | null): boolean {
  const n = (toolName ?? '')
    .trim()
    .toLowerCase()
    .replace(/^(?:default_api:|functions\.|tools\.|mcp__[a-z0-9_-]+__)/, '');
  if (!n) return false;
  if (/^(todo_?write|write_?todos|dispatch\w*|update_?plan|update_?steps)$/.test(n)) {
    return false;
  }
  return (
    /^(edit|multi_?edit|notebook_?edit|write|patch|apply_?patch|str_replace(?:_editor)?|insert_?edit|create_?file|delete_?file|remove_?file|rename_?file|edit_?file|write_?file|write_to_file|replace_file_content|multi_replace_file_content|modify_?file|update_?file|patch_?file)$/.test(
      n,
    ) ||
    /(^|[_:\-\s])(edit_file|write_file|write_to_file|replace_file_content|multi_replace_file_content|apply_patch|patch_file|create_file|delete_file|modify_file|update_file|str_replace|notebook_?edit|multi_?edit)($|[_:\-\s])/.test(
      n,
    )
  );
}

/**
 * Clean a raw tool target string into a local file path candidate:
 * - Decodes `file://` URLs safely (including `%20` spaces)
 * - Strips trailing `#L10-L20`, `:10-20`, `:10:5`, `:10` line/range suffixes
 * - Allows legitimate spaces inside paths while rejecting shell command strings
 */
export function extractToolFilePath(target?: string | null): string | null {
  if (!target) return null;
  const firstLine = target.trim().split('\n')[0]?.trim() ?? '';
  if (!firstLine) return null;
  if (/^https?:\/\//i.test(firstLine)) return null;
  const unquoted = firstLine.replace(/^['"`]|['"`]$/g, '').trim();
  let stripped = unquoted;
  if (/^file:\/\//i.test(stripped)) {
    stripped = stripped.replace(/^file:\/\//i, '');
    try {
      stripped = decodeURIComponent(stripped);
    } catch {
      // keep raw path if malformed percent-encoding
    }
  }
  stripped = stripped
    .replace(/#L\d+(?:-L?\d+)?$/i, '')
    .replace(/:\d+(?:-\d+|:\d+)?$/, '')
    .trim();
  if (!stripped) return null;
  if (/[|&;<>`$]/.test(stripped)) return null;
  if (/^(?:--?[a-z]|(?:git|npm|pnpm|yarn|cargo|cd|ls|cat|rg|grep|find|node|python3?|bash|sh|zsh|curl)\s)/i.test(stripped)) {
    return null;
  }
  if (!stripped.includes('/') && !stripped.includes('\\') && !/\.[a-z0-9]{1,10}$/i.test(stripped)) {
    return null;
  }
  return stripped;
}

function normalizePathSlashes(p: string): string {
  return p.replace(/\\/g, '/').replace(/^\.\//, '').replace(/\/+$/, '');
}

/**
 * Match a tool target path against `projFiles` (git diff entries) so clicking a file-edit
 * tool row opens the exact file in the RightStage Diff panel when modified.
 * Basename fallback is only used when `target` is a bare filename (no directory segments)
 * so cross-directory homonyms (e.g. `packages/foo/index.ts` vs `packages/bar/index.ts`)
 * never jump to the wrong Diff entry.
 */
export function findMatchingDiffFileIndex(
  target: string | null | undefined,
  projFiles?: readonly DiffFile[] | null,
  repoPath?: string | null,
): number {
  if (!projFiles || projFiles.length === 0) return -1;
  const rawPath = extractToolFilePath(target);
  if (!rawPath) return -1;

  let candidate = normalizePathSlashes(rawPath);
  if (repoPath) {
    const normRepo = normalizePathSlashes(repoPath);
    if (candidate.startsWith(`${normRepo}/`)) {
      candidate = candidate.slice(normRepo.length + 1);
    }
  }

  for (let i = 0; i < projFiles.length; i += 1) {
    const fNorm = normalizePathSlashes(projFiles[i].path);
    if (fNorm === candidate) return i;
  }
  for (let i = 0; i < projFiles.length; i += 1) {
    const fNorm = normalizePathSlashes(projFiles[i].path);
    if (candidate.endsWith(`/${fNorm}`) || fNorm.endsWith(`/${candidate}`)) {
      return i;
    }
  }
  // Only fall back to unique basename matching when caller passed a bare filename without dirs
  if (!candidate.includes('/')) {
    let uniqueIdx = -1;
    let matches = 0;
    for (let i = 0; i < projFiles.length; i += 1) {
      const fBase = normalizePathSlashes(projFiles[i].path).split('/').pop() ?? '';
      if (fBase === candidate) {
        uniqueIdx = i;
        matches += 1;
      }
    }
    if (matches === 1) return uniqueIdx;
  }
  return -1;
}

/**
 * Settled turn auto-collapse gate (Spec W3-AC1):
 * collapse to a 1-line `WorkGroupDisclosure` when a settled assistant turn has body text
 * AND either chain-of-thought or `>= 2` tool calls.
 */
export function shouldCollapseTurnToWorkGroup(params: {
  hasDisplayText: boolean;
  hasThought: boolean;
  toolCount: number;
}): boolean {
  return params.hasDisplayText && (params.hasThought || params.toolCount >= 2);
}

export function formatWorkGroupSummary(params: {
  hasThought: boolean;
  thoughtSec?: number;
  toolCount: number;
}): string {
  const parts: string[] = [];
  if (params.hasThought) {
    parts.push(
      params.thoughtSec && params.thoughtSec > 0
        ? `已思考 ${formatElapsed(params.thoughtSec)}`
        : '思考过程',
    );
  }
  if (params.toolCount > 0) {
    parts.push(`执行 ${params.toolCount} 项操作`);
  }
  return parts.join(' · ') || '思考过程';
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
 * Borderless chain-of-thought disclosure aligned with t3code WorkLog:
 * - Static 14px Brain icon (zero spinning/animated icons, zero inline TTFT).
 * - Active shimmer sweeps with discrete `steps(24)` and unmounts immediately on settle.
 * - Collapsed by default (`open = false`); selection-guarded clicks prevent copy mishaps.
 */
export const ThoughtDisclosure = React.memo(function ThoughtDisclosure({
  thought,
  isActive = false,
  priorityFocusLabel,
  stepProgressLabel,
  statusLabel,
  elapsedSec,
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

  return (
    <div className={`thought-disclosure ${open ? 'open' : ''} ${isActive ? 'active' : 'settled'}`}>
      <button
        type="button"
        className={`thought-trigger ${hasThought ? '' : 'static'}`}
        tabIndex={hasThought ? undefined : -1}
        aria-expanded={hasThought ? open : undefined}
        onClick={
          hasThought
            ? () => {
                if (window.getSelection()?.toString()) return;
                setOpen((prev) => !prev);
              }
            : undefined
        }
      >
        <Brain
          size={14}
          strokeWidth={1.75}
          className={`thought-status-icon ${isActive ? 'active' : 'settled'}`}
          aria-hidden="true"
        />
        <span
          className={`thought-trigger-label ${isActive ? 'thought-shimmer' : ''}`}
          title={baseLabel}
        >
          <span className="thought-label-base">{baseLabel}</span>
          {isActive && (
            <span className="thought-label-shimmer" aria-hidden="true">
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
        {hasThought && (
          <ChevronRight size={13} strokeWidth={1.65} className="thought-chev" />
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
    return <Terminal size={12.5} strokeWidth={1.65} />;
  }
  if (/read|write|edit|file|patch|diff/.test(n)) {
    return <FileCode size={12.5} strokeWidth={1.65} />;
  }
  if (/search|grep|find|glob|query|web/.test(n)) {
    return <Search size={12.5} strokeWidth={1.65} />;
  }
  if (/mesh|tunnel|remote|node|bot/.test(n)) {
    return <Waypoints size={12.5} strokeWidth={1.65} />;
  }
  return <Wrench size={12.5} strokeWidth={1.65} />;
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

interface ToolCallListBodyProps {
  calls: readonly ToolCallSummary[];
  expanded: Record<string, boolean>;
  onToggleDetail: (callId: string) => void;
  projFiles?: readonly DiffFile[];
  repoPath?: string;
  onSelectDiffFile?: (fileIdx: number) => void;
  onOpenFile?: (localPath: string) => void;
}

const ToolCallListBody = React.memo(function ToolCallListBody({
  calls,
  expanded,
  onToggleDetail,
  projFiles,
  repoPath,
  onSelectDiffFile,
  onOpenFile,
}: ToolCallListBodyProps) {
  return (
    <CollapsibleToolLogList
      entries={calls}
      visibleCount={12}
      className="tool-call-list"
      ariaLabel="工具调用记录"
      renderEntry={(call) => {
        const hasDetail = Boolean(call.summary?.trim());
        const isOpen = Boolean(expanded[call.id]);
        const filePath = isFileChangeToolName(call.toolName)
          ? extractToolFilePath(call.target)
          : null;
        const diffIdx =
          filePath && onSelectDiffFile
            ? findMatchingDiffFileIndex(call.target, projFiles, repoPath)
            : -1;
        const canJumpToFile = Boolean(
          filePath && ((diffIdx >= 0 && onSelectDiffFile) || onOpenFile),
        );
        const isInteractive = canJumpToFile || hasDetail;

        const handleRowClick = () => {
          if (window.getSelection()?.toString()) return;
          if (canJumpToFile) {
            if (diffIdx >= 0 && onSelectDiffFile) {
              onSelectDiffFile(diffIdx);
              return;
            }
            if (filePath && onOpenFile) {
              onOpenFile(filePath);
              return;
            }
          }
          if (hasDetail) {
            onToggleDetail(call.id);
          }
        };

        return (
          <div
            className={`tool-call-item ${call.status} ${isOpen ? 'open' : ''} ${
              canJumpToFile ? 'is-file-jump' : ''
            }`}
            role="listitem"
          >
            <div className="tool-call-row-wrap">
              <button
                type="button"
                className={`tool-call-row ${isInteractive ? '' : 'static'}`}
                aria-expanded={!canJumpToFile && hasDetail ? isOpen : undefined}
                tabIndex={isInteractive ? undefined : -1}
                title={
                  canJumpToFile
                    ? diffIdx >= 0
                      ? `在右侧 Diff 视图查看 ${filePath}`
                      : `在右侧预览文件 ${filePath}`
                    : undefined
                }
                onClick={isInteractive ? handleRowClick : undefined}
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
                  {canJumpToFile && (
                    <ArrowUpRight
                      size={11.5}
                      strokeWidth={1.75}
                      className="tool-call-jump-ico"
                      aria-hidden="true"
                    />
                  )}
                  {call.status === 'running' ? (
                    <LoaderCircle
                      size={12}
                      strokeWidth={1.7}
                      className="run-icon tool-call-state running"
                    />
                  ) : call.status === 'error' ? (
                    <CircleAlert size={12} strokeWidth={1.7} className="tool-call-state error" />
                  ) : (
                    <Check size={12} strokeWidth={1.8} className="tool-call-state done" />
                  )}
                  {!canJumpToFile && hasDetail && (
                    <ChevronRight size={11} strokeWidth={1.6} className="tool-call-chev" />
                  )}
                </span>
              </button>
              {canJumpToFile && hasDetail && (
                <button
                  type="button"
                  className="tool-call-detail-toggle"
                  aria-expanded={isOpen}
                  aria-label={isOpen ? '收起工具输出' : '展开工具输出'}
                  title={isOpen ? '收起工具输出' : '展开工具输出'}
                  onClick={() => {
                    if (window.getSelection()?.toString()) return;
                    onToggleDetail(call.id);
                  }}
                >
                  <ChevronRight size={11} strokeWidth={1.65} className="tool-call-chev" />
                </button>
              )}
            </div>
            {hasDetail && (
              <CollapseRegion open={isOpen}>
                <div className="tool-call-detail mono">{call.summary}</div>
              </CollapseRegion>
            )}
          </div>
        );
      }}
    />
  );
});

export const ToolCallRows = React.memo(function ToolCallRows({
  calls,
  totalCount,
  defaultOpen = false,
  activeLabel,
  recentLabel,
  projFiles,
  repoPath,
  onSelectDiffFile,
  onOpenFile,
}: {
  calls?: ToolCallSummary[] | null;
  totalCount?: number;
  defaultOpen?: boolean;
  activeLabel?: string | null;
  recentLabel?: string | null;
  projFiles?: readonly DiffFile[];
  repoPath?: string;
  onSelectDiffFile?: (fileIdx: number) => void;
  onOpenFile?: (localPath: string) => void;
}) {
  const [open, setOpen] = useState(defaultOpen);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const panelRef = useRef<HTMLDivElement | null>(null);

  const handleToggleDetail = useCallback((callId: string) => {
    setExpanded((prev) => ({ ...prev, [callId]: !prev[callId] }));
  }, []);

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
        onClick={() => {
          if (window.getSelection()?.toString()) return;
          setOpen((prev) => !prev);
        }}
      >
        <span
          className={`tool-disclosure-icon ${
            runningCall ? 'running' : errorCount > 0 ? 'error' : ''
          }`}
          aria-hidden="true"
        >
          {runningCall ? (
            <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" />
          ) : errorCount > 0 ? (
            <CircleAlert size={13} strokeWidth={1.7} />
          ) : (
            <Wrench size={13} strokeWidth={1.6} />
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
        <ChevronRight size={13} strokeWidth={1.65} className="tool-disclosure-chev" />
      </button>

      <CollapseRegion open={open}>
        <div ref={panelRef} className="tool-disclosure-panel">
          <ToolCallListBody
            calls={calls}
            expanded={expanded}
            onToggleDetail={handleToggleDetail}
            projFiles={projFiles}
            repoPath={repoPath}
            onSelectDiffFile={onSelectDiffFile}
            onOpenFile={onOpenFile}
          />
        </div>
      </CollapseRegion>
    </div>
  );
});

/**
 * Settled-turn WorkLog summary (t3code WorkGroupDisclosure):
 * Collapses a completed turn's chain-of-thought and tool calls into a single quiet line
 * by default (`defaultOpen = false`), revealing a `max-height: min(288px, 50dvh)` faded
 * drawer when expanded. All triggers guard `window.getSelection()` to prevent copy mishaps.
 */
export const WorkGroupDisclosure = React.memo(function WorkGroupDisclosure({
  thought,
  thoughtSec,
  calls,
  defaultOpen = false,
  projFiles,
  repoPath,
  onSelectDiffFile,
  onOpenFile,
}: {
  thought?: string | null;
  thoughtSec?: number;
  calls?: ToolCallSummary[] | null;
  defaultOpen?: boolean;
  projFiles?: readonly DiffFile[];
  repoPath?: string;
  onSelectDiffFile?: (fileIdx: number) => void;
  onOpenFile?: (localPath: string) => void;
}) {
  const [open, setOpen] = useState(defaultOpen);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});

  const handleToggleDetail = useCallback((callId: string) => {
    setExpanded((prev) => ({ ...prev, [callId]: !prev[callId] }));
  }, []);

  const cleanThought = thought?.trim() ?? '';
  const hasThought = cleanThought.length > 0;
  const toolList = calls ?? [];
  const toolCount = toolList.length;

  const { errorCount, totalDurationMs } = useMemo(() => {
    let errs = 0;
    let dur = 0;
    for (const c of toolList) {
      if (c.status === 'error') errs += 1;
      if (typeof c.durationMs === 'number' && c.durationMs > 0) dur += c.durationMs;
    }
    return { errorCount: errs, totalDurationMs: dur };
  }, [toolList]);

  if (!hasThought && toolCount === 0) return null;

  const summaryLabel = formatWorkGroupSummary({
    hasThought,
    thoughtSec,
    toolCount,
  });

  return (
    <div
      className={`tool-disclosure work-group-disclosure ${open ? 'open' : ''} settled`}
      data-work-group="true"
    >
      <button
        type="button"
        className="tool-disclosure-trigger"
        aria-expanded={open}
        title={open ? '收起思考与操作过程' : '展开查看思考与操作过程'}
        onClick={() => {
          if (window.getSelection()?.toString()) return;
          setOpen((prev) => !prev);
        }}
      >
        <span
          className={`tool-disclosure-icon ${errorCount > 0 ? 'error' : ''}`}
          aria-hidden="true"
        >
          {errorCount > 0 ? (
            <CircleAlert size={14} strokeWidth={1.75} />
          ) : hasThought ? (
            <Brain size={14} strokeWidth={1.75} />
          ) : (
            <Wrench size={14} strokeWidth={1.75} />
          )}
        </span>
        <span className="tool-disclosure-summary">{summaryLabel}</span>
        {errorCount > 0 && (
          <span className="tool-disclosure-err">· {errorCount} 项异常</span>
        )}
        {!thoughtSec && totalDurationMs > 0 && (
          <span className="tool-disclosure-dur">
            {totalDurationMs >= 1000
              ? `${(totalDurationMs / 1000).toFixed(1)}s`
              : `${Math.round(totalDurationMs)}ms`}
          </span>
        )}
        <ChevronRight size={13} strokeWidth={1.65} className="tool-disclosure-chev" />
      </button>

      <CollapseRegion open={open}>
        <div className="tool-disclosure-panel work-group-panel">
          {hasThought && <div className="work-group-thought">{cleanThought}</div>}
          {toolCount > 0 && (
            <ToolCallListBody
              calls={toolList}
              expanded={expanded}
              onToggleDetail={handleToggleDetail}
              projFiles={projFiles}
              repoPath={repoPath}
              onSelectDiffFile={onSelectDiffFile}
              onOpenFile={onOpenFile}
            />
          )}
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
  const prevActiveRef = useRef<boolean>(Boolean(snap) || isBusy);
  const scrollControllerRef = useStreamScrollControllerRef();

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

  // Single-source-of-truth external follow lock:
  // - Clears any leftover new-turn growth spacer when streaming settles/cancels/fails.
  // - Detects main-feed ownership via `StreamScrollControllerContext` (zero React 19
  //   parent-ref timing races in production builds) OR `lock.hasScrollController`.
  // - Only binds standalone `wheel`/`scroll` listeners when mounted outside `VirtualizedStreamList`
  //   (e.g. `ChildThreadStagePanel`), deducting `growthSpacerPx` as defense-in-depth.
  useEffect(() => {
    const el = feedRef?.current ?? null;
    if (prevActiveRef.current && !isActive && el) {
      clearExternalGrowthSpacer(el);
    }
    prevActiveRef.current = isActive;

    if (!el || !isActive) return undefined;

    const lock = getExternalFollowLock(el);
    const managedByVirtualList =
      Boolean(
        scrollControllerRef &&
          (scrollControllerRef === feedRef || scrollControllerRef.current === el),
      ) || Boolean(lock?.hasScrollController);
    if (managedByVirtualList) return undefined;

    if (lock) {
      const effectiveScrollHeight = Math.max(0, el.scrollHeight - lock.growthSpacerPx);
      const dist = effectiveScrollHeight - el.scrollTop - el.clientHeight;
      lock.pinned = dist <= DEFAULT_NEAR_BOTTOM_THRESHOLD;
      lock.lastInstantTop = lock.pinned ? el.scrollTop : -1;
      lock.lastObservedTop = el.scrollTop;
    }

    const handleWheel = (ev: WheelEvent) => {
      if (ev.deltaY < 0) {
        if (el.scrollHeight <= el.clientHeight && el.scrollTop <= 0) return;
        setExternalFollowPinned(el, false);
        clearExternalGrowthSpacer(el);
      }
    };

    const handleStandaloneScroll = () => {
      const curLock = getExternalFollowLock(el);
      if (!curLock || curLock.hasScrollController) return;
      evaluateScrollFollowState({
        lock: curLock,
        nextTop: el.scrollTop,
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight,
        nearBottomThreshold: DEFAULT_NEAR_BOTTOM_THRESHOLD,
      });
    };

    el.addEventListener('wheel', handleWheel, { passive: true });
    el.addEventListener('scroll', handleStandaloneScroll, { passive: true });
    return () => {
      el.removeEventListener('wheel', handleWheel);
      el.removeEventListener('scroll', handleStandaloneScroll);
    };
  }, [feedRef, scrollControllerRef, threadId, isActive]);

  // Synchronously follow streaming tail growth before paint using the shared external lock.
  useLayoutEffect(() => {
    const el = feedRef?.current;
    if (!isActive || !el) return;
    const lock = getExternalFollowLock(el);
    if (!lock || !lock.pinned) return;
    if (lock.topAnchorKey) {
      const contentBottom = el.scrollHeight - lock.growthSpacerPx;
      if (contentBottom <= lock.topAnchorTargetTop + el.clientHeight) {
        return;
      }
      clearExternalGrowthSpacer(el);
    }
    const targetTop = Math.max(0, el.scrollHeight - el.clientHeight);
    if (targetTop - el.scrollTop > 1) {
      el.scrollTop = targetTop;
      recordProgrammaticScrollTop(el, el.scrollTop);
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

  const recentToolCalls = liveToolCalls.slice(-5);
  const thoughtExcerpt = extractLiveThoughtSummary(thoughtText, 180);
  const progressHeadline =
    priorityFocusLabel || extractThoughtHeadline(thoughtText) || statusLabel;
  const engineDisplayName = ENGINE_META[effectiveEngine]?.name ?? effectiveEngine;
  const isCustomBotAuthor =
    Boolean(effectiveAuthor) &&
    effectiveAuthor !== effectiveEngine &&
    effectiveAuthor !== engineDisplayName;

  return (
    <div
      className={`msg-agent live-working-msg${isInterleavedProgress ? ' is-interleaved-progress' : ''}`}
      role="status"
      aria-live="polite"
    >
      <div className="msg-agent-head">
        {isCustomBotAuthor ? (
          <EntityMonogram seed={effectiveAuthor} label={effectiveAuthor} size={16} />
        ) : (
          <EngineLogo engine={effectiveEngine} size={14} />
        )}
        <span className="msg-author">{effectiveAuthor}</span>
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
            onClick={() => {
              if (window.getSelection()?.toString()) return;
              setProgressExpanded((v) => !v);
            }}
          >
            <div className="slp-head-left">
              <Brain
                size={14}
                strokeWidth={1.75}
                className={`thought-status-icon ${isThinkingActive ? 'active' : 'settled'}`}
                aria-hidden="true"
              />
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
              <span className="slp-toggle-label">
                {progressExpanded ? (
                  <ChevronDown size={13} strokeWidth={1.7} />
                ) : (
                  <ChevronRight size={13} strokeWidth={1.7} />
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
                              <Check size={11} strokeWidth={2} />
                            ) : isActiveStep ? (
                              <LoaderCircle size={11} strokeWidth={1.8} className="run-icon" />
                            ) : (
                              <CircleDot size={10} strokeWidth={1.7} />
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
                                <LoaderCircle size={11} strokeWidth={1.8} className="run-icon slp-st-run" />
                              ) : call.status === 'error' ? (
                                <CircleAlert size={11} strokeWidth={1.8} className="slp-st-err" />
                              ) : (
                                <Check size={11} strokeWidth={1.9} className="slp-st-ok" />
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
                      onOpenFile={onOpenFile}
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
          {/* Stable borderless thinking & live focus indicator (static 14px icon, zero inline TTFT) */}
          <ThoughtDisclosure
            thought={thoughtText}
            isActive={isThinkingActive}
            priorityFocusLabel={priorityFocusLabel}
            stepProgressLabel={planSummary.progressLabel}
            statusLabel={statusLabel}
            elapsedSec={thoughtElapsedSec}
          />

          {liveToolCalls.length > 0 && (
            <ToolCallRows
              calls={liveToolCalls}
              totalCount={effectiveTotalTools}
              defaultOpen
              activeLabel={snap?.activeActivityLabel}
              recentLabel={isThinkingActive ? snap?.lastActivityLabel : null}
              onOpenFile={onOpenFile}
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

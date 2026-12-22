import { useSyncExternalStore } from 'react';
import { ENGINE_META } from '../components/VendorLogo';
import type { AcpLiveTurnSnapshot, AcpSessionUpdateEvent, EngineId } from '../types/ipc';
import {
  StreamingAssistantSanitizer,
  trimEdgeBlankLines,
} from './assistantSanitize';
import { shouldHydrateLiveSnapshot } from './subthreadLiveProgress';

export interface StreamTraceEntry {
  id: string;
  kind: 'tool_call' | 'tool_result' | 'status';
  toolName?: string;
  text: string;
  time: string;
}

export type StreamPhase = 'connecting' | 'thinking' | 'tool' | 'streaming' | 'cancelling';

export interface LiveStreamSnapshot {
  sessionId: string;
  threadId: string;
  engine: EngineId;
  author: string;
  startedAt: number;
  lastEventAt: number;
  firstTokenAt: number | null;
  ttftMs: number | null;
  contextUsed: number | null;
  contextSize: number | null;
  phase: StreamPhase;
  isPendingSession: boolean;
  /** True only for foreground turns started via `beginOptimisticStream` (cleared by caller's `finally`). */
  managedByCaller?: boolean;
  text: string;
  /** Monotonic counter incremented only when `text` is rewritten non-monotonically (e.g. `done` edge-trim or hydration replace), enabling O(1) prefix sync in `LiveStreamView`. */
  textRewriteSeq: number;
  thought: string;
  thoughtStartedAt: number | null;
  thoughtEndedAt: number | null;
  toolName: string | null;
  /** Explicit live focus string from `update_focus` / ACP `focus_update`. */
  focusText: string | null;
  /** Human-readable semantic phrase for the currently running tool (e.g. `正在修改 mesh_runtime.rs`). */
  activeActivityLabel: string | null;
  /** Human-readable semantic phrase for the most recent completed tool (e.g. `修改 mesh_runtime.rs`). */
  lastActivityLabel: string | null;
  /** True count of non-meta tool calls observed during this active turn (even if `toolLog` is capped). */
  totalToolCalls: number;
  toolLog: StreamTraceEntry[];
}

function normalizeToolKey(raw?: string | null): string {
  return (raw ?? '')
    .trim()
    .toLowerCase()
    .replace(/^default_api:/, '')
    .replace(/^functions\./, '');
}

/**
 * Internal UI-progress tools (`update_steps`, `update_focus`, `TodoWrite`, `update_plan`)
 * drive dedicated live checklist/focus chrome rather than inflating raw tool-call counters.
 */
export function isMetaProgressTool(toolName?: string | null): boolean {
  const n = normalizeToolKey(toolName);
  if (!n) return false;
  return (
    n === 'update_steps' ||
    n === 'update steps' ||
    n === 'updating steps' ||
    n === 'update_focus' ||
    n === 'update focus' ||
    n === 'updating focus' ||
    n === 'set_focus' ||
    n === 'todo_write' ||
    n === 'todowrite' ||
    n === 'write_todos' ||
    n === 'update_plan' ||
    n === 'update plan' ||
    n.endsWith(':update_steps') ||
    n.endsWith('_update_steps') ||
    n.endsWith(':update_focus') ||
    n.endsWith('_update_focus') ||
    n.endsWith(':todo_write') ||
    n.endsWith(':update_plan')
  );
}

function compactSemanticTarget(raw?: string | null, maxLen = 30): string | null {
  if (!raw) return null;
  const firstLine = raw.trim().split('\n')[0]?.trim() ?? '';
  if (!firstLine) return null;
  // Extract basename when a file path is passed
  if (
    (firstLine.includes('/') || firstLine.includes('\\')) &&
    !firstLine.includes(' ') &&
    !firstLine.startsWith('http://') &&
    !firstLine.startsWith('https://')
  ) {
    const segs = firstLine.replace(/\\/g, '/').split('/').filter(Boolean);
    if (segs.length > 0) {
      const last = segs[segs.length - 1];
      const prev = segs.length > 1 ? segs[segs.length - 2] : null;
      const pick =
        prev && /^(mod\.rs|index\.[jt]sx?|lib\.rs|main\.rs|skill\.md)$/i.test(last)
          ? `${prev}/${last}`
          : last;
      return pick.length > maxLen ? `${pick.slice(0, maxLen - 1)}…` : pick;
    }
  }
  return firstLine.length > maxLen ? `${firstLine.slice(0, maxLen - 1)}…` : firstLine;
}

/**
 * Translate raw ACP tool calls into calm, high-signal Chinese activity phrases so users
 * can follow progress effortlessly without ever expanding raw tool logs.
 */
export function formatSemanticToolActivity(
  toolName?: string | null,
  rawTarget?: string | null,
): { active: string; settled: string } | null {
  const n = normalizeToolKey(toolName);
  if (!n || isMetaProgressTool(n)) return null;
  const cleanTarget = compactSemanticTarget(rawTarget);
  const rawLower = (rawTarget ?? '').toLowerCase();

  if (/(^|[_:\-\s])(ask_user_questions|ask_question)($|[_:\-\s])/.test(n)) {
    return { active: '等待你确认选项', settled: '发起交互确认' };
  }
  if (/(^|[_:\-\s])(read_file|view_file|read_resource|read)($|[_:\-\s])/.test(n) || /^read\b/.test(n)) {
    return cleanTarget
      ? { active: `正在查看 ${cleanTarget}`, settled: `查看 ${cleanTarget}` }
      : { active: '正在查阅代码', settled: '查阅代码' };
  }
  if (
    /(edit_file|write_file|write_to_file|replace_file_content|multi_replace_file_content|apply_patch|patch|write)/.test(
      n,
    )
  ) {
    return cleanTarget
      ? { active: `正在修改 ${cleanTarget}`, settled: `修改 ${cleanTarget}` }
      : { active: '正在编辑代码', settled: '编辑代码' };
  }
  if (/(run_command|bash|shell|exec|terminal|command)/.test(n)) {
    if (/\b(cargo\s+test|pytest|vitest|jest|go\s+test|pnpm\s+test|npm\s+test)\b/.test(rawLower)) {
      return { active: '正在运行测试', settled: '运行测试' };
    }
    if (
      /\b(cargo\s+(check|build|clippy)|tsc\b|typecheck|pnpm\s+(run\s+)?build|vite\s+build|npm\s+run\s+build)\b/.test(
        rawLower,
      )
    ) {
      return { active: '正在检查编译构建', settled: '检查编译构建' };
    }
    if (/\bgit\s+(status|diff|log|show|branch)\b/.test(rawLower)) {
      return { active: '正在检查仓库变更', settled: '检查仓库变更' };
    }
    if (/\b(rg|grep|git\s+grep|find)\b/.test(rawLower)) {
      return { active: '正在检索代码库', settled: '检索代码库' };
    }
    const looksLikeCleanSummary =
      Boolean(cleanTarget) &&
      !/[|&;<>`$]/.test(rawTarget ?? '') &&
      !/^(cd|ls|cat|python3?|node|sh|zsh|bash|curl)\s/.test(rawLower);
    if (looksLikeCleanSummary && cleanTarget) {
      return { active: `正在执行 · ${cleanTarget}`, settled: cleanTarget };
    }
    return { active: '正在运行终端命令', settled: '运行终端命令' };
  }
  if (/(grep|find_by_name|glob|code_search|list_dir|search_code|symbol)/.test(n)) {
    return { active: '正在检索代码库', settled: '检索代码库' };
  }
  if (/(search_web|web_search|read_url|fetch_url|fetch)/.test(n)) {
    return { active: '正在检索参考资料', settled: '检索参考资料' };
  }
  if (/(delegate_task|invoke_subagent|spawn_agent|swarm|thread_send|reply_child)/.test(n)) {
    return { active: '正在协同子智能体', settled: '协同子智能体' };
  }
  if (/(keel_mesh|mesh_|remote_|tunnel)/.test(n)) {
    return { active: '正在检查 Keel Connect 节点', settled: '检查 Keel Connect 节点' };
  }
  if (/(browser_|screenshot|visual_qa)/.test(n)) {
    return { active: '正在检查页面渲染', settled: '检查页面渲染' };
  }
  if (/memory_/.test(n)) {
    return { active: '正在同步项目记忆', settled: '同步项目记忆' };
  }

  const trimmedName = (toolName ?? '').trim();
  const displayName =
    trimmedName.length > 28 ? `${trimmedName.slice(0, 27)}…` : trimmedName;
  if (/[\u4e00-\u9fa5\s]/.test(displayName)) {
    return { active: displayName, settled: displayName };
  }
  return cleanTarget
    ? { active: `正在处理 ${cleanTarget}`, settled: `处理 ${cleanTarget}` }
    : { active: `正在处理 · ${displayName}`, settled: displayName };
}

export interface ThreadContextUsage {
  used: number;
  size: number;
}

type Listener = () => void;

const streams = new Map<string, LiveStreamSnapshot>();
const streamSanitizers = new Map<
  string,
  { sessionId: string; sanitizer: StreamingAssistantSanitizer }
>();
const threadListeners = new Map<string, Set<Listener>>();
const contextUsageByThread = new Map<string, ThreadContextUsage>();
const contextListeners = new Map<string, Set<Listener>>();
const metaListeners = new Set<Listener>();

/** Preserves recent tool/status traces per thread even after the turn settles, for TUI inspection. */
const threadTraceHistory = new Map<string, StreamTraceEntry[]>();

/** Preserves the just-completed turn's chain-of-thought across `done` -> `sendAcpPrompt` resolution. */
const lastCompletedThought = new Map<string, { thought: string; thoughtSec?: number }>();

let runningIdsSnapshot: ReadonlySet<string> = new Set();
let traceSeq = 0;

function nowHms(): string {
  const d = new Date();
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}:${String(d.getSeconds()).padStart(2, '0')}`;
}

function notifyThread(threadId: string): void {
  const set = threadListeners.get(threadId);
  if (!set) return;
  set.forEach((fn) => fn());
}

function updateThreadContextUsage(
  threadId: string,
  used?: number | null,
  size?: number | null,
): void {
  if (used == null || size == null || size <= 0) return;
  const prev = contextUsageByThread.get(threadId);
  if (prev && prev.used === used && prev.size === size) return;
  contextUsageByThread.set(threadId, { used, size });
  const set = contextListeners.get(threadId);
  if (!set) return;
  set.forEach((fn) => fn());
}

function syncRunningIdsAndNotifyMeta(): void {
  const next = new Set(streams.keys());
  let changed = next.size !== runningIdsSnapshot.size;
  if (!changed) {
    for (const id of next) {
      if (!runningIdsSnapshot.has(id)) {
        changed = true;
        break;
      }
    }
  }
  if (changed) {
    runningIdsSnapshot = next;
    metaListeners.forEach((fn) => fn());
  }
}

const MAX_LIVE_TOOL_LOG_ENTRIES = 500;

function recordTrace(threadId: string, entry: StreamTraceEntry): void {
  const prev = threadTraceHistory.get(threadId) ?? [];
  const next = [...prev, entry].slice(-MAX_LIVE_TOOL_LOG_ENTRIES);
  threadTraceHistory.set(threadId, next);
}

/**
 * Immediately seed an optimistic "received & working" live stream state on frame 0
 * when the user submits a prompt, so the UI shows clear agent activity before the first
 * ACP `session/update` arrives (covering process startup + handshake + LLM TTFT).
 */
export function beginOptimisticStream(
  threadId: string,
  engine: EngineId,
  author?: string | null,
): void {
  lastCompletedThought.delete(threadId);
  const now = Date.now();
  const snapshot: LiveStreamSnapshot = {
    sessionId: `__pending__:${threadId}`,
    threadId,
    engine,
    author: author || ENGINE_META[engine]?.name || engine,
    startedAt: now,
    lastEventAt: now,
    firstTokenAt: null,
    ttftMs: null,
    contextUsed: contextUsageByThread.get(threadId)?.used ?? null,
    contextSize: contextUsageByThread.get(threadId)?.size ?? null,
    phase: 'connecting',
    isPendingSession: true,
    managedByCaller: true,
    text: '',
    textRewriteSeq: 0,
    thought: '',
    thoughtStartedAt: null,
    thoughtEndedAt: null,
    toolName: null,
    focusText: null,
    activeActivityLabel: null,
    lastActivityLabel: null,
    totalToolCalls: 0,
    toolLog: [],
  };
  streams.set(threadId, snapshot);
  streamSanitizers.set(threadId, {
    sessionId: snapshot.sessionId,
    sanitizer: new StreamingAssistantSanitizer(),
  });
  notifyThread(threadId);
  syncRunningIdsAndNotifyMeta();
}

export function markThreadCancelling(threadId: string): void {
  const cur = streams.get(threadId);
  if (!cur) return;
  streams.set(threadId, { ...cur, phase: 'cancelling' });
  notifyThread(threadId);
}

export function pushAcpStreamEvent(
  ev: AcpSessionUpdateEvent,
  fallbackThreadId: string,
): { isError: boolean; errorText?: string } {
  const tid = ev.threadId || fallbackThreadId;
  const prev = streams.get(tid);

  if (ev.metrics?.contextUsed != null && ev.metrics?.contextSize != null) {
    updateThreadContextUsage(tid, ev.metrics.contextUsed, ev.metrics.contextSize);
  }

  if (ev.kind === 'usage') {
    if (prev && (!ev.sessionId || prev.isPendingSession || prev.sessionId === ev.sessionId)) {
      const nextContextUsed = ev.metrics?.contextUsed ?? prev.contextUsed;
      const nextContextSize = ev.metrics?.contextSize ?? prev.contextSize;
      if (nextContextUsed !== prev.contextUsed || nextContextSize !== prev.contextSize) {
        streams.set(tid, {
          ...prev,
          contextUsed: nextContextUsed,
          contextSize: nextContextSize,
        });
        notifyThread(tid);
      }
    }
    return { isError: false };
  }

  if (ev.kind === 'done') {
    // Ignore stale `done` notifications from a previously closed/cancelled session
    // or while a brand-new optimistic `__pending__` turn is still handshaking!
    if (!prev || prev.isPendingSession) {
      return { isError: false };
    }
    if (ev.sessionId && prev.sessionId !== ev.sessionId) {
      return { isError: false };
    }
    stashThoughtBeforeClear(tid, prev);
    // Keep foreground turns started via `beginOptimisticStream` mounted until
    // `dispatchAcpPromptTurn` commits the settled assistant bubble and clears in `finally`
    // (eliminates blank flicker before reply renders). All backend-driven turns (delegated
    // subthreads, handoff threads, reactive parent wakes, Swarm workers) clear directly on `done`.
    const sanEntry = streamSanitizers.get(tid);
    streamSanitizers.delete(tid);
    if (!prev.managedByCaller || tid.includes('::swarm::')) {
      clearThreadStream(tid);
    } else if (sanEntry) {
      const tail = sanEntry.sanitizer.finish();
      const combined = tail ? prev.text + tail : prev.text;
      const finalizedText = sanEntry.sanitizer.strippedAny
        ? trimEdgeBlankLines(combined)
        : combined;
      if (finalizedText !== prev.text) {
        const isPureAppend = !sanEntry.sanitizer.strippedAny && finalizedText.startsWith(prev.text);
        streams.set(tid, {
          ...prev,
          text: finalizedText,
          textRewriteSeq: isPureAppend ? prev.textRewriteSeq : prev.textRewriteSeq + 1,
        });
        notifyThread(tid);
      }
    }
    return { isError: false };
  }
  if (ev.kind === 'error') {
    if (!prev || prev.isPendingSession) {
      return { isError: false };
    }
    if (ev.sessionId && prev.sessionId !== ev.sessionId) {
      return { isError: false };
    }
    streamSanitizers.delete(tid);
    if (!prev.managedByCaller || tid.includes('::swarm::')) {
      clearThreadStream(tid);
    }
    return { isError: true, errorText: ev.text ?? undefined };
  }

  const isNew = !prev;
  // Never let a trailing passive event (`tool_result` or non-`working` status such as
  // `config_updated`, `auto_approved`, `idle`, etc.) resurrect a ghost live stream after a turn ends.
  if (isNew) {
    const canStartStream =
      ev.kind === 'text_delta' ||
      ev.kind === 'thought_delta' ||
      ev.kind === 'tool_call' ||
      (ev.kind === 'status' && ev.status === 'working');
    if (!canStartStream) {
      return { isError: false };
    }
  }
  const eventNow = Date.now();
  const cur: LiveStreamSnapshot = prev ?? {
    sessionId: ev.sessionId,
    threadId: tid,
    engine: ev.engine,
    author: ev.author || ENGINE_META[ev.engine]?.name || ev.engine,
    startedAt: eventNow,
    lastEventAt: eventNow,
    firstTokenAt: null,
    ttftMs: null,
    contextUsed: contextUsageByThread.get(tid)?.used ?? null,
    contextSize: contextUsageByThread.get(tid)?.size ?? null,
    phase: 'thinking',
    isPendingSession: false,
    managedByCaller: false,
    text: '',
    textRewriteSeq: 0,
    thought: '',
    thoughtStartedAt: null,
    thoughtEndedAt: null,
    toolName: null,
    focusText: null,
    activeActivityLabel: null,
    lastActivityLabel: null,
    totalToolCalls: 0,
    toolLog: [],
  };

  const incomingToolLabel = ev.toolName || ev.text || 'tool';
  const isMetaToolEvent =
    (ev.kind === 'tool_call' || ev.kind === 'tool_result') &&
    isMetaProgressTool(incomingToolLabel);
  const isFocusStatusEvent =
    ev.kind === 'status' && ev.status === 'focus' && Boolean(ev.text?.trim());

  let nextToolLog = cur.toolLog;
  let nextTotalToolCalls = cur.totalToolCalls;
  if (ev.kind === 'tool_call' && !isMetaToolEvent) {
    nextTotalToolCalls += 1;
    const label = incomingToolLabel;
    const entry: StreamTraceEntry = {
      id: `tr-${++traceSeq}`,
      kind: 'tool_call',
      toolName: label,
      text: ev.text && ev.text !== label ? `${label}: ${ev.text}` : label,
      time: nowHms(),
    };
    nextToolLog = [...cur.toolLog, entry].slice(-MAX_LIVE_TOOL_LOG_ENTRIES);
    recordTrace(tid, entry);
  } else if (ev.kind === 'tool_result' && !isMetaToolEvent) {
    const label = ev.toolName || cur.toolName || 'tool';
    const entry: StreamTraceEntry = {
      id: `tr-${++traceSeq}`,
      kind: 'tool_result',
      toolName: label,
      text: ev.text ? `${label} → ${ev.text.slice(0, 140)}` : `${label} 完成`,
      time: nowHms(),
    };
    nextToolLog = [...cur.toolLog, entry].slice(-MAX_LIVE_TOOL_LOG_ENTRIES);
    recordTrace(tid, entry);
  } else if (
    ev.kind === 'status' &&
    !isFocusStatusEvent &&
    ev.text &&
    ev.status !== 'working' &&
    ev.text.trim().toLowerCase() !== 'config_updated'
  ) {
    const entry: StreamTraceEntry = {
      id: `tr-${++traceSeq}`,
      kind: 'status',
      text: ev.text,
      time: nowHms(),
    };
    nextToolLog = [...cur.toolLog, entry].slice(-MAX_LIVE_TOOL_LOG_ENTRIES);
    recordTrace(tid, entry);
  }

  let cleanDelta = '';
  if (ev.kind === 'text_delta') {
    const rawDelta = ev.text ?? '';
    if (rawDelta.length > 0) {
      let sanEntry = streamSanitizers.get(tid);
      const incomingSid = ev.sessionId || cur.sessionId;
      if (
        !sanEntry ||
        (incomingSid &&
          sanEntry.sessionId !== incomingSid &&
          !sanEntry.sessionId.startsWith('__pending__:'))
      ) {
        sanEntry = {
          sessionId: incomingSid,
          sanitizer: new StreamingAssistantSanitizer(),
        };
        streamSanitizers.set(tid, sanEntry);
      } else if (incomingSid && sanEntry.sessionId.startsWith('__pending__:')) {
        sanEntry.sessionId = incomingSid;
      }
      cleanDelta = sanEntry.sanitizer.push(rawDelta);
    }
  }

  const nextText = ev.kind === 'text_delta' ? cur.text + cleanDelta : cur.text;
  const nextThought =
    ev.kind === 'thought_delta'
      ? `${cur.thought}${ev.text ?? ''}`.slice(-16000)
      : cur.thought;
  const now = Date.now();
  const isFirstTokenEvent =
    (ev.kind === 'thought_delta' || ev.kind === 'text_delta') && (ev.text ?? '').length > 0;
  const nextFirstTokenAt = cur.firstTokenAt ?? (isFirstTokenEvent ? now : null);
  const nextTtftMs =
    ev.metrics?.ttftMs ??
    cur.ttftMs ??
    (nextFirstTokenAt != null ? Math.max(0, nextFirstTokenAt - cur.startedAt) : null);
  const nextContextUsed = ev.metrics?.contextUsed ?? cur.contextUsed;
  const nextContextSize = ev.metrics?.contextSize ?? cur.contextSize;
  const nextThoughtStartedAt =
    cur.thoughtStartedAt ??
    (ev.kind === 'thought_delta' && (ev.text ?? '').length > 0 ? now : null);
  const nextThoughtEndedAt =
    ev.kind === 'thought_delta'
      ? null
      : ev.kind === 'text_delta' &&
        cleanDelta.trim().length > 0 &&
        nextThoughtStartedAt != null &&
        cur.thoughtEndedAt == null
      ? now
      : cur.thoughtEndedAt;
  const nextToolName =
    ev.kind === 'tool_call' && !isMetaToolEvent
      ? incomingToolLabel
      : ev.kind === 'tool_result' && !isMetaToolEvent
      ? null
      : cur.toolName;

  const semanticActivity =
    ev.kind === 'tool_call' && !isMetaToolEvent
      ? formatSemanticToolActivity(
          ev.toolName || ev.text,
          ev.text && ev.text !== ev.toolName ? ev.text : null,
        )
      : null;

  const nextFocusText = isFocusStatusEvent ? (ev.text ?? '').trim() : cur.focusText;
  const nextActiveActivityLabel =
    ev.kind === 'tool_call' && !isMetaToolEvent
      ? semanticActivity?.active ?? cur.activeActivityLabel
      : ev.kind === 'tool_result' && !isMetaToolEvent
      ? null
      : ev.kind === 'text_delta' && cleanDelta.trim().length > 0
      ? null
      : cur.activeActivityLabel;
  const nextLastActivityLabel =
    ev.kind === 'tool_call' && !isMetaToolEvent && semanticActivity
      ? semanticActivity.settled
      : cur.lastActivityLabel;

  const nextPhase: StreamPhase = (() => {
    if (cur.phase === 'cancelling') return 'cancelling';
    if (isMetaToolEvent) return cur.phase === 'connecting' ? 'thinking' : cur.phase;
    if (ev.kind === 'tool_call') return 'tool';
    if (ev.kind === 'tool_result') return 'thinking';
    if (ev.kind === 'thought_delta') return 'thinking';
    if (ev.kind === 'text_delta') {
      if (cleanDelta.trim().length > 0) {
        return 'streaming';
      }
      return cur.phase === 'connecting' ? 'thinking' : cur.phase;
    }
    if (ev.kind === 'status') {
      return cur.phase === 'connecting' ? 'thinking' : cur.phase;
    }
    return nextToolName ? 'tool' : nextText.trim().length > 0 ? 'streaming' : 'thinking';
  })();

  const next: LiveStreamSnapshot = {
    ...cur,
    sessionId: ev.sessionId || cur.sessionId,
    engine: ev.engine || cur.engine,
    author: ev.author || cur.author,
    lastEventAt: eventNow,
    firstTokenAt: nextFirstTokenAt,
    ttftMs: nextTtftMs,
    contextUsed: nextContextUsed,
    contextSize: nextContextSize,
    isPendingSession: false,
    phase: nextPhase,
    text: nextText,
    textRewriteSeq: cur.textRewriteSeq,
    thought: nextThought,
    thoughtStartedAt: nextThoughtStartedAt,
    thoughtEndedAt: nextThoughtEndedAt,
    toolName: nextToolName,
    focusText: nextFocusText,
    activeActivityLabel: nextActiveActivityLabel,
    lastActivityLabel: nextLastActivityLabel,
    totalToolCalls: nextTotalToolCalls,
    toolLog: nextToolLog,
  };

  streams.set(tid, next);
  notifyThread(tid);
  if (isNew) {
    syncRunningIdsAndNotifyMeta();
  }
  return { isError: false };
}

function stashThoughtBeforeClear(threadId: string, snap: LiveStreamSnapshot | undefined): void {
  if (!snap) return;
  const trimmed = snap.thought.trim();
  if (!trimmed) return;
  const endMs = snap.thoughtEndedAt ?? Date.now();
  const startMs = snap.thoughtStartedAt ?? snap.startedAt;
  const sec = Math.max(1, Math.round((endMs - startMs) / 1000));
  lastCompletedThought.set(threadId, { thought: trimmed, thoughtSec: sec });
}

export function consumeLastThreadThought(
  threadId: string,
): { thought: string; thoughtSec?: number } | null {
  const active = streams.get(threadId);
  if (active && active.thought.trim()) {
    const endMs = active.thoughtEndedAt ?? Date.now();
    const startMs = active.thoughtStartedAt ?? active.startedAt;
    const sec = Math.max(1, Math.round((endMs - startMs) / 1000));
    lastCompletedThought.delete(threadId);
    return { thought: active.thought.trim(), thoughtSec: sec };
  }
  const saved = lastCompletedThought.get(threadId) ?? null;
  if (saved) lastCompletedThought.delete(threadId);
  return saved;
}

export function clearThreadStream(threadId: string): void {
  streamSanitizers.delete(threadId);
  const prev = streams.get(threadId);
  if (!prev) return;
  stashThoughtBeforeClear(threadId, prev);
  streams.delete(threadId);
  notifyThread(threadId);
  syncRunningIdsAndNotifyMeta();
}

export function clearStreamBySession(sessionId: string): void {
  if (!sessionId) return;
  const removed: string[] = [];
  for (const [tid, snap] of streams.entries()) {
    // Match strictly by sessionId so closing a stale/old session NEVER wipes a newly started turn's optimistic stream!
    if (snap.sessionId === sessionId) {
      removed.push(tid);
    }
  }
  if (!removed.length) return;
  for (const tid of removed) {
    streamSanitizers.delete(tid);
    streams.delete(tid);
    notifyThread(tid);
  }
  syncRunningIdsAndNotifyMeta();
}

export function getThreadStream(threadId: string): LiveStreamSnapshot | undefined {
  return streams.get(threadId);
}

/**
 * Hydrate an in-flight thread's `LiveStreamSnapshot` from the backend `get_acp_live_turn_snapshot`
 * response when opening a running subthread mid-run or after a frontend reload/HMR.
 */
export function hydrateThreadLiveStream(snap: AcpLiveTurnSnapshot): boolean {
  const tid = snap.threadId;
  if (!tid) return false;
  const prev = streams.get(tid);
  if (
    !shouldHydrateLiveSnapshot(
      prev
        ? {
            sessionId: prev.sessionId,
            isPendingSession: prev.isPendingSession,
            text: prev.text,
            thought: prev.thought,
            totalToolCalls: prev.totalToolCalls,
            toolLogLength: prev.toolLog.length,
          }
        : undefined,
      snap,
    )
  ) {
    return false;
  }

  const hydratedLog: StreamTraceEntry[] = snap.recentToolEvents.map((ev, idx) => ({
    id: `hyd-${snap.sessionId}-${idx}`,
    kind:
      ev.kind === 'tool_call' || ev.kind === 'tool_result' || ev.kind === 'status'
        ? ev.kind
        : 'status',
    toolName: ev.toolName ?? undefined,
    text: ev.text,
    time: ev.time,
  }));

  let lastActivityLabel: string | null = prev?.lastActivityLabel ?? null;
  let activeActivityLabel: string | null = prev?.activeActivityLabel ?? null;
  for (let i = hydratedLog.length - 1; i >= 0; i -= 1) {
    const entry = hydratedLog[i];
    if (entry.kind === 'tool_call') {
      const colonIdx = entry.text.indexOf(': ');
      const target = colonIdx >= 0 ? entry.text.slice(colonIdx + 2) : null;
      const sem = formatSemanticToolActivity(entry.toolName, target);
      if (sem) {
        if (!lastActivityLabel) lastActivityLabel = sem.settled;
        if (snap.activeToolName && entry.toolName === snap.activeToolName && !activeActivityLabel) {
          activeActivityLabel = sem.active;
        }
        break;
      }
    }
  }
  if (snap.activeToolName && !activeActivityLabel) {
    activeActivityLabel = formatSemanticToolActivity(snap.activeToolName, null)?.active ?? null;
  }
  if (!snap.activeToolName) {
    activeActivityLabel = null;
  }

  const normalizedPhase: StreamPhase =
    snap.phase === 'cancelling' ||
    snap.phase === 'tool' ||
    snap.phase === 'streaming' ||
    snap.phase === 'thinking'
      ? snap.phase
      : 'thinking';

  // Replay snapshot text through a fresh incremental sanitizer (without `finish()`) so active
  // code-fence / XML-suppression / pending-line state is preserved verbatim for subsequent deltas.
  const hydSan = new StreamingAssistantSanitizer();
  const sanitizedSnapText = hydSan.push(snap.text);
  const keepPrev =
    Boolean(prev) &&
    prev!.sessionId === snap.sessionId &&
    prev!.text.length >= sanitizedSnapText.length;
  const mergedText = keepPrev ? prev!.text : sanitizedSnapText;
  if (!keepPrev || !streamSanitizers.has(tid) || prev?.sessionId !== snap.sessionId) {
    streamSanitizers.set(tid, {
      sessionId: snap.sessionId,
      sanitizer: hydSan,
    });
  }
  const prevRewriteSeq = prev?.textRewriteSeq ?? 0;
  const nextRewriteSeq =
    prev && !keepPrev && mergedText !== prev.text ? prevRewriteSeq + 1 : prevRewriteSeq;
  const mergedThought =
    prev && prev.sessionId === snap.sessionId && prev.thought.length > snap.thought.length
      ? prev.thought
      : snap.thought;
  const mergedToolLog =
    prev && prev.sessionId === snap.sessionId && prev.toolLog.length > hydratedLog.length
      ? prev.toolLog
      : hydratedLog;

  const now = Date.now();
  const next: LiveStreamSnapshot = {
    sessionId: snap.sessionId,
    threadId: tid,
    engine: snap.engine,
    author: snap.author || prev?.author || ENGINE_META[snap.engine]?.name || snap.engine,
    startedAt: snap.startedAtMs > 0 ? snap.startedAtMs : prev?.startedAt ?? now,
    lastEventAt: now,
    firstTokenAt:
      snap.ttftMs != null && snap.startedAtMs > 0
        ? snap.startedAtMs + snap.ttftMs
        : prev?.firstTokenAt ?? null,
    ttftMs: snap.ttftMs ?? prev?.ttftMs ?? null,
    contextUsed: prev?.contextUsed ?? contextUsageByThread.get(tid)?.used ?? null,
    contextSize: prev?.contextSize ?? contextUsageByThread.get(tid)?.size ?? null,
    phase: normalizedPhase,
    isPendingSession: false,
    managedByCaller: prev?.managedByCaller ?? false,
    text: mergedText,
    textRewriteSeq: nextRewriteSeq,
    thought: mergedThought,
    thoughtStartedAt:
      mergedThought.trim().length > 0
        ? prev?.thoughtStartedAt ?? (snap.startedAtMs > 0 ? snap.startedAtMs : now)
        : prev?.thoughtStartedAt ?? null,
    thoughtEndedAt:
      mergedText.trim().length > 0 ? prev?.thoughtEndedAt ?? now : null,
    toolName: snap.activeToolName ?? null,
    focusText: snap.focusText ?? prev?.focusText ?? null,
    activeActivityLabel,
    lastActivityLabel,
    totalToolCalls: Math.max(prev?.totalToolCalls ?? 0, snap.totalToolCalls),
    toolLog: mergedToolLog,
  };

  streams.set(tid, next);
  notifyThread(tid);
  if (!prev) {
    syncRunningIdsAndNotifyMeta();
  }
  return true;
}

export function getThreadTraceHistory(threadId: string): StreamTraceEntry[] {
  return threadTraceHistory.get(threadId) ?? [];
}

export function subscribeThreadStream(threadId: string, listener: Listener): () => void {
  let set = threadListeners.get(threadId);
  if (!set) {
    set = new Set();
    threadListeners.set(threadId, set);
  }
  set.add(listener);
  return () => {
    set?.delete(listener);
    if (set && set.size === 0) {
      threadListeners.delete(threadId);
    }
  };
}

export function useRunningStreamThreadIds(): ReadonlySet<string> {
  return useSyncExternalStore(
    (cb) => {
      metaListeners.add(cb);
      return () => {
        metaListeners.delete(cb);
      };
    },
    () => runningIdsSnapshot,
  );
}

export function useThreadActiveSessionId(threadId: string): string | null {
  return useSyncExternalStore(
    (cb) => subscribeThreadStream(threadId, cb),
    () => streams.get(threadId)?.sessionId ?? null,
  );
}

export function useThreadStreamSnapshot(threadId: string): LiveStreamSnapshot | undefined {
  return useSyncExternalStore(
    (cb) => subscribeThreadStream(threadId, cb),
    () => streams.get(threadId),
  );
}

export function subscribeThreadContextUsage(threadId: string, listener: Listener): () => void {
  let set = contextListeners.get(threadId);
  if (!set) {
    set = new Set();
    contextListeners.set(threadId, set);
  }
  set.add(listener);
  return () => {
    set?.delete(listener);
    if (set && set.size === 0) {
      contextListeners.delete(threadId);
    }
  };
}

export function useThreadContextUsage(threadId: string): ThreadContextUsage | undefined {
  return useSyncExternalStore(
    (cb) => subscribeThreadContextUsage(threadId, cb),
    () => contextUsageByThread.get(threadId),
  );
}

export function stripTerminalEscapes(input: string): string {
  // eslint-disable-next-line no-control-regex
  let out = input
    .replace(/\x1B\][^\x07\x1B]*(?:\x07|\x1B\\)/g, '')
    .replace(/\x1B[PX^_][\s\S]*?\x1B\\/g, '')
    .replace(/\x1B\[[0-?]*[ -/]*[@-~]/g, '')
    .replace(/\x1B[()#%*+\-./][0-9A-Za-z]/g, '')
    .replace(/\x1B[@-Z\\-_=>]/g, '')
    .replace(/[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]/g, '');

  out = out.replace(/^\s*%\s*$/gm, '');
  return out;
}

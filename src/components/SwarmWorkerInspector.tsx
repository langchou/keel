import React, { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import {
  Check,
  CircleAlert,
  CircleCheck,
  Copy,
  FileDiff,
  FolderGit,
  GitBranch,
  GitMerge,
  LoaderCircle,
  MessageSquare,
  RotateCw,
  Terminal,
  Trash,
  TriangleAlert,
  X,
} from 'kubai-icons-react/line';
import { AnimatePresence, m } from 'motion/react';
import { FAST_EXIT, SPRING_SMOOTH } from '../lib/motion';
import type { DiffFile, DiffLine, EngineId, GitDiffResponse } from '../types/ipc';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { ENGINE_META, EngineLogo } from './VendorLogo';
import '../styles/orca-inbox-split.css';

export interface SwarmInspectableWorker {
  id?: string;
  name: string;
  role?: string | null;
  engine?: EngineId | null;
  model?: string | null;
  state: string;
  summary?: string | null;
  worktreePath?: string | null;
  branch?: string | null;
  baseBranch?: string | null;
  isMainWorktree?: boolean;
  dirtyCount?: number | null;
  isDirty?: boolean | null;
  ahead?: number | null;
  behind?: number | null;
  add?: number | null;
  del?: number | null;
  elapsed?: string | null;
  logs?: string[];
}

export interface SwarmInspectorBoardPost {
  seq?: number;
  id?: string;
  agent: string;
  text: string;
  time?: string | null;
  kind?: string | null;
}

export type SwarmWorkerActionResult =
  | void
  | boolean
  | {
      ok?: boolean;
      message?: string;
    };

export interface SwarmWorkerInspectorProps {
  worker: SwarmInspectableWorker | null;
  /** Optional explicit open toggle; defaults to `Boolean(worker)` */
  open?: boolean;
  /** Render as slide-over drawer (default) or inline embedded inspector */
  mode?: 'drawer' | 'inline';
  initialTab?: 'diff' | 'logs';
  boardPosts?: SwarmInspectorBoardPost[];
  logs?: string[];
  initialDiffFiles?: DiffFile[];
  onLoadWorkerDiff?: (
    worktreePath: string,
  ) => Promise<GitDiffResponse | DiffFile[] | null | undefined>;
  onMergeWorker?: (
    worktreePath: string,
    branch: string,
  ) => Promise<SwarmWorkerActionResult> | SwarmWorkerActionResult;
  onDiscardWorker?: (
    worktreePath: string,
  ) => Promise<SwarmWorkerActionResult> | SwarmWorkerActionResult;
  onClose: () => void;
  className?: string;
}

type InspectorTabId = 'diff' | 'logs';
type PendingConfirmKind = 'merge' | 'discard' | null;

interface LoadedDiffBundle {
  files: DiffFile[];
  branch?: string | null;
  isDirty?: boolean | null;
  totalAdd: number;
  totalDel: number;
}

/* ── Lightweight Zero-Dep Syntax Tokenizer for Compact Unified Diff ── */

type SyntaxKind =
  | 'plain'
  | 'keyword'
  | 'string'
  | 'comment'
  | 'number'
  | 'type'
  | 'property'
  | 'tag';

interface SyntaxToken {
  kind: SyntaxKind;
  text: string;
}

const MAX_SYNTAX_LINE_LEN = 1200;

const COMMON_KEYWORDS = new Set([
  'const',
  'let',
  'var',
  'function',
  'return',
  'if',
  'else',
  'for',
  'while',
  'switch',
  'case',
  'break',
  'continue',
  'import',
  'export',
  'from',
  'default',
  'type',
  'interface',
  'extends',
  'implements',
  'async',
  'await',
  'try',
  'catch',
  'finally',
  'throw',
  'new',
  'class',
  'public',
  'private',
  'readonly',
  'true',
  'false',
  'null',
  'undefined',
  'fn',
  'pub',
  'struct',
  'enum',
  'impl',
  'trait',
  'match',
  'mut',
  'use',
  'mod',
  'crate',
  'self',
  'Self',
  'def',
  'elif',
  'pass',
  'None',
  'True',
  'False',
  'func',
  'package',
  'defer',
  'go',
  'chan',
]);

function inferFileExt(path: string): string {
  const base = path.split('/').pop() ?? path;
  const idx = base.lastIndexOf('.');
  return idx >= 0 ? base.slice(idx + 1).toLowerCase() : '';
}

function tokenizeCodeLine(line: string, ext: string): SyntaxToken[] {
  if (!line || line.length > MAX_SYNTAX_LINE_LEN) {
    return [{ kind: 'plain', text: line }];
  }

  const isHashCommentLang = ext === 'py' || ext === 'sh' || ext === 'bash' || ext === 'zsh' || ext === 'toml' || ext === 'yaml' || ext === 'yml';
  const isMarkupLang = ext === 'html' || ext === 'htm' || ext === 'svg' || ext === 'xml' || ext === 'tsx' || ext === 'jsx';
  const isCssLang = ext === 'css' || ext === 'scss';
  const isJsonLang = ext === 'json' || ext === 'jsonc';

  const tokens: SyntaxToken[] = [];
  let i = 0;
  const n = line.length;

  const push = (kind: SyntaxKind, text: string) => {
    if (!text) return;
    const prev = tokens[tokens.length - 1];
    if (prev && prev.kind === kind) {
      prev.text += text;
    } else {
      tokens.push({ kind, text });
    }
  };

  while (i < n) {
    const ch = line[i];
    const next = i + 1 < n ? line[i + 1] : '';

    // Line comments
    if (ch === '/' && next === '/') {
      push('comment', line.slice(i));
      break;
    }
    if (isHashCommentLang && ch === '#') {
      push('comment', line.slice(i));
      break;
    }
    if (ch === '/' && next === '*') {
      const end = line.indexOf('*/', i + 2);
      if (end >= 0) {
        push('comment', line.slice(i, end + 2));
        i = end + 2;
        continue;
      }
      push('comment', line.slice(i));
      break;
    }

    // Quoted strings
    if (ch === '"' || ch === "'" || ch === '`') {
      let j = i + 1;
      while (j < n) {
        if (line[j] === '\\') {
          j += 2;
          continue;
        }
        if (line[j] === ch) {
          j += 1;
          break;
        }
        j += 1;
      }
      const raw = line.slice(i, j);
      const afterStr = line.slice(j).trimStart();
      if (isJsonLang && ch === '"' && afterStr.startsWith(':')) {
        push('property', raw);
      } else {
        push('string', raw);
      }
      i = j;
      continue;
    }

    // CSS custom property or property name
    if (isCssLang && ch === '-' && next === '-') {
      let j = i + 2;
      while (j < n && /[a-zA-Z0-9_-]/.test(line[j])) j += 1;
      push('property', line.slice(i, j));
      i = j;
      continue;
    }

    // JSX / HTML tags
    if (isMarkupLang && ch === '<' && (next === '/' || /[A-Za-z]/.test(next))) {
      let j = i + 1;
      if (line[j] === '/') j += 1;
      const nameStart = j;
      while (j < n && /[A-Za-z0-9_.:-]/.test(line[j])) j += 1;
      if (j > nameStart) {
        push('plain', line.slice(i, nameStart));
        push('tag', line.slice(nameStart, j));
        i = j;
        continue;
      }
    }

    // Numbers
    if (/[0-9]/.test(ch) && (i === 0 || !/[A-Za-z0-9_$]/.test(line[i - 1]))) {
      let j = i + 1;
      while (j < n && /[0-9a-fA-FxXoObB._]/.test(line[j])) j += 1;
      push('number', line.slice(i, j));
      i = j;
      continue;
    }

    // Identifiers
    if (/[A-Za-z_$]/.test(ch)) {
      let j = i + 1;
      while (j < n && /[A-Za-z0-9_$]/.test(line[j])) j += 1;
      const word = line.slice(i, j);
      if (COMMON_KEYWORDS.has(word)) {
        push('keyword', word);
      } else if (/^[A-Z][A-Za-z0-9_]*$/.test(word)) {
        push('type', word);
      } else if (isCssLang && line.slice(j).trimStart().startsWith(':')) {
        push('property', word);
      } else {
        push('plain', word);
      }
      i = j;
      continue;
    }

    push('plain', ch);
    i += 1;
  }

  return tokens;
}

function stripLeadingDiffSign(lineObj: DiffLine): string {
  if (lineObj.kind === 'add' && lineObj.code.startsWith('+')) {
    return lineObj.code.slice(1);
  }
  if (lineObj.kind === 'del' && lineObj.code.startsWith('-')) {
    return lineObj.code.slice(1);
  }
  return lineObj.code;
}

function inferEngineId(engine?: EngineId | null, model?: string | null): EngineId {
  if (engine && ENGINE_META[engine]) return engine;
  const hay = (model || '').toLowerCase();
  if (/claude|sonnet|opus|haiku/.test(hay)) return 'CLAUDE';
  if (/codex|gpt|openai|^o[134]/.test(hay)) return 'CDX';
  if (/gemini|gemma/.test(hay)) return 'GEMINI';
  if (/deepseek/.test(hay)) return 'DSH';
  if (/qwen/.test(hay)) return 'QWEN';
  if (/kimi|moonshot/.test(hay)) return 'KIMI';
  if (/mistral|codestral|devstral/.test(hay)) return 'VIBE';
  return 'AGY';
}

function normalizeWorkerStateMeta(state: string): {
  tone: 'run' | 'ok' | 'warn' | 'danger' | 'neutral';
  label: string;
} {
  const s = (state || '').trim().toLowerCase();
  if (s === 'working' || s === 'run' || s === 'running' || s === 'active' || s === 'starting') {
    return { tone: 'run', label: s === 'starting' ? '启动中' : '运行中' };
  }
  if (s === 'done' || s === 'completed' || s === 'finished') {
    return { tone: 'ok', label: '已完成' };
  }
  if (s === 'blocked' || s === 'gate' || s === 'waiting_reply') {
    return { tone: 'warn', label: '待确认' };
  }
  if (s === 'failed' || s === 'error') {
    return { tone: 'danger', label: '异常' };
  }
  if (s === 'waiting' || s === 'wait' || s === 'idle') {
    return { tone: 'neutral', label: '待命' };
  }
  if (s === 'stopped' || s === 'paused') {
    return { tone: 'neutral', label: '已停止' };
  }
  if (s === 'killed' || s === 'terminated' || s === 'cancelled') {
    return { tone: 'neutral', label: '已结束' };
  }
  return { tone: 'neutral', label: state || '未知' };
}

function inferDiffFileKind(file: DiffFile): { code: string; tone: 'add' | 'del' | 'mod' } {
  const summary = (file.summary || '').trim();
  if (summary.startsWith('新增') || (file.add > 0 && file.del === 0 && file.lines.length > 0 && file.lines.every((l) => l.kind === 'add'))) {
    return { code: 'A', tone: 'add' };
  }
  if (summary.startsWith('删除') || (file.del > 0 && file.add === 0 && file.lines.length > 0 && file.lines.every((l) => l.kind === 'del'))) {
    return { code: 'D', tone: 'del' };
  }
  return { code: 'M', tone: 'mod' };
}

function basenameOf(rawPath: string): string {
  const normalized = rawPath.replace(/\\/g, '/').replace(/\/+$/, '');
  const idx = normalized.lastIndexOf('/');
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}

function normalizeLoadedDiff(
  raw: GitDiffResponse | DiffFile[] | null | undefined,
): LoadedDiffBundle {
  if (!raw) {
    return { files: [], totalAdd: 0, totalDel: 0 };
  }
  if (Array.isArray(raw)) {
    const totalAdd = raw.reduce((acc, f) => acc + (f.add || 0), 0);
    const totalDel = raw.reduce((acc, f) => acc + (f.del || 0), 0);
    return {
      files: raw,
      isDirty: raw.length > 0,
      totalAdd,
      totalDel,
    };
  }
  const files = Array.isArray(raw.files) ? raw.files : [];
  const totalAdd =
    typeof raw.totalAdd === 'number'
      ? raw.totalAdd
      : files.reduce((acc, f) => acc + (f.add || 0), 0);
  const totalDel =
    typeof raw.totalDel === 'number'
      ? raw.totalDel
      : files.reduce((acc, f) => acc + (f.del || 0), 0);
  return {
    files,
    branch: raw.branch || null,
    isDirty: typeof raw.isDirty === 'boolean' ? raw.isDirty : files.length > 0,
    totalAdd,
    totalDel,
  };
}

function normalizeActionOutcome(
  result: SwarmWorkerActionResult,
  defaultSuccessMsg: string,
): { ok: boolean; message: string } {
  if (result === false) {
    return { ok: false, message: '操作未完成，请检查工作区状态' };
  }
  if (result && typeof result === 'object') {
    const ok = result.ok !== false;
    return {
      ok,
      message: result.message?.trim() || (ok ? defaultSuccessMsg : '操作失败'),
    };
  }
  return { ok: true, message: defaultSuccessMsg };
}

function renderRichBoardMessage(text: string): React.ReactNode {
  const parts = text.split(/(`[^`\n]+`|@[a-zA-Z0-9_-]+)/g);
  return parts.map((part, idx) => {
    if (!part) return null;
    if (part.startsWith('`') && part.endsWith('`') && part.length >= 2) {
      return (
        <code key={idx} className="ois-board-inline-code">
          {part.slice(1, -1)}
        </code>
      );
    }
    if (/^@[a-zA-Z0-9_-]+$/.test(part)) {
      return (
        <span key={idx} className="ois-board-mention">
          {part}
        </span>
      );
    }
    return <React.Fragment key={idx}>{part}</React.Fragment>;
  });
}

async function copyTextSafe(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fallback below
  }
  try {
    const el = document.createElement('textarea');
    el.value = text;
    el.setAttribute('readonly', '');
    el.style.position = 'fixed';
    el.style.opacity = '0';
    document.body.appendChild(el);
    el.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(el);
    return ok;
  } catch {
    return false;
  }
}

export function SwarmWorkerInspector({
  worker,
  open,
  mode = 'drawer',
  initialTab = 'diff',
  boardPosts = [],
  logs,
  initialDiffFiles,
  onLoadWorkerDiff,
  onMergeWorker,
  onDiscardWorker,
  onClose,
  className = '',
}: SwarmWorkerInspectorProps) {
  const isOpen = (open ?? true) && Boolean(worker);
  const tabGroupId = useId();
  const panelRef = useRef<HTMLDivElement | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  const [activeTab, setActiveTab] = useState<InspectorTabId>(initialTab);
  const [selectedFileIdx, setSelectedFileIdx] = useState(0);
  const [diffBundle, setDiffBundle] = useState<LoadedDiffBundle>(() =>
    normalizeLoadedDiff(initialDiffFiles ?? null),
  );
  const [diffLoading, setDiffLoading] = useState(false);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [copiedPath, setCopiedPath] = useState<'worktree' | 'file' | null>(null);
  const [onlyAuthoredPosts, setOnlyAuthoredPosts] = useState(false);
  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirmKind>(null);
  const [runningAction, setRunningAction] = useState<PendingConfirmKind>(null);
  const [actionFeedback, setActionFeedback] = useState<{
    tone: 'ok' | 'danger';
    text: string;
  } | null>(null);

  const workerKey = worker ? `${worker.id ?? worker.name}::${worker.worktreePath ?? ''}` : '';
  const worktreePath = worker?.worktreePath?.trim() || null;

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const loadDiff = useCallback(
    async (targetPath: string | null) => {
      if (!targetPath) {
        setDiffBundle(normalizeLoadedDiff(initialDiffFiles ?? null));
        setDiffError(null);
        setDiffLoading(false);
        return;
      }
      if (!onLoadWorkerDiff) {
        setDiffBundle(normalizeLoadedDiff(initialDiffFiles ?? null));
        setDiffError(null);
        setDiffLoading(false);
        return;
      }
      setDiffLoading(true);
      setDiffError(null);
      try {
        const res = await onLoadWorkerDiff(targetPath);
        setDiffBundle(normalizeLoadedDiff(res));
        setSelectedFileIdx(0);
      } catch (err) {
        setDiffError(err instanceof Error ? err.message : String(err || '读取工作区 Diff 失败'));
      } finally {
        setDiffLoading(false);
      }
    },
    [initialDiffFiles, onLoadWorkerDiff],
  );

  // Reset per-worker UI state & fetch diff when inspected worker changes
  useEffect(() => {
    if (!isOpen || !worker) return;
    setActiveTab(initialTab);
    setSelectedFileIdx(0);
    setPendingConfirm(null);
    setRunningAction(null);
    setActionFeedback(null);
    setCopiedPath(null);

    let cancelled = false;
    if (!worktreePath || !onLoadWorkerDiff) {
      setDiffBundle(normalizeLoadedDiff(initialDiffFiles ?? null));
      setDiffError(null);
      setDiffLoading(false);
      return;
    }

    setDiffLoading(true);
    setDiffError(null);
    void onLoadWorkerDiff(worktreePath)
      .then((res) => {
        if (cancelled) return;
        setDiffBundle(normalizeLoadedDiff(res));
        setSelectedFileIdx(0);
      })
      .catch((err) => {
        if (cancelled) return;
        setDiffError(err instanceof Error ? err.message : String(err || '读取工作区 Diff 失败'));
      })
      .finally(() => {
        if (!cancelled) setDiffLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [isOpen, workerKey, worktreePath, initialTab, initialDiffFiles, onLoadWorkerDiff]);

  // Focus panel when drawer opens and restore focus on close
  useEffect(() => {
    if (!isOpen || mode !== 'drawer') return;
    const prevFocus =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const raf = requestAnimationFrame(() => {
      const panel = panelRef.current;
      if (panel && !panel.contains(document.activeElement)) {
        panel.focus({ preventScroll: true });
      }
    });
    return () => {
      cancelAnimationFrame(raf);
      if (prevFocus && prevFocus.isConnected) {
        requestAnimationFrame(() => prevFocus.focus({ preventScroll: true }));
      }
    };
  }, [isOpen, mode]);

  // Escape key closes confirm bar first, then closes drawer
  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      if (pendingConfirm) {
        setPendingConfirm(null);
      } else {
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [isOpen, onClose, pendingConfirm]);

  const handleCopy = useCallback((kind: 'worktree' | 'file', value: string) => {
    void copyTextSafe(value).then((ok) => {
      if (!ok) return;
      setCopiedPath(kind);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedPath(null);
        copyTimerRef.current = null;
      }, 1800);
    });
  }, []);

  const relevantPosts = useMemo(() => {
    if (!worker) return [];
    const targetLower = worker.name.trim().toLowerCase();
    const mentionRegex = new RegExp(`@${worker.name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\b`, 'i');
    return boardPosts.filter((post) => {
      const fromMatches = post.agent.trim().toLowerCase() === targetLower;
      if (onlyAuthoredPosts) return fromMatches;
      return fromMatches || mentionRegex.test(post.text);
    });
  }, [boardPosts, onlyAuthoredPosts, worker]);

  const combinedLogs = useMemo(() => {
    const out: string[] = [];
    if (worker?.logs?.length) out.push(...worker.logs);
    if (logs?.length) out.push(...logs);
    return out;
  }, [logs, worker?.logs]);

  const activeFile = diffBundle.files[selectedFileIdx] ?? diffBundle.files[0] ?? null;
  const activeFileExt = activeFile ? inferFileExt(activeFile.path) : '';

  const effectiveBranch = worker?.branch?.trim() || diffBundle.branch?.trim() || null;
  const effectiveDirtyCount =
    typeof worker?.dirtyCount === 'number'
      ? worker.dirtyCount
      : diffBundle.files.length > 0
      ? diffBundle.files.length
      : null;
  const effectiveIsDirty =
    typeof worker?.isDirty === 'boolean'
      ? worker.isDirty
      : typeof diffBundle.isDirty === 'boolean'
      ? diffBundle.isDirty
      : (effectiveDirtyCount ?? 0) > 0;
  const totalAdd =
    diffBundle.files.length > 0 ? diffBundle.totalAdd : (worker?.add ?? 0);
  const totalDel =
    diffBundle.files.length > 0 ? diffBundle.totalDel : (worker?.del ?? 0);

  const canMerge = Boolean(worktreePath && effectiveBranch && onMergeWorker);
  const canDiscard = Boolean(worktreePath && !worker?.isMainWorktree && onDiscardWorker);

  const handleConfirmMerge = async () => {
    if (!worktreePath || !effectiveBranch || !onMergeWorker || runningAction) return;
    setRunningAction('merge');
    setActionFeedback(null);
    try {
      const res = await onMergeWorker(worktreePath, effectiveBranch);
      const outcome = normalizeActionOutcome(res, `已将分支 ${effectiveBranch} 合并回主干`);
      setActionFeedback({ tone: outcome.ok ? 'ok' : 'danger', text: outcome.message });
      if (outcome.ok) {
        setPendingConfirm(null);
        void loadDiff(worktreePath);
      }
    } catch (err) {
      setActionFeedback({
        tone: 'danger',
        text: err instanceof Error ? err.message : String(err || '合并回主干失败'),
      });
    } finally {
      setRunningAction(null);
    }
  };

  const handleConfirmDiscard = async () => {
    if (!worktreePath || !onDiscardWorker || runningAction) return;
    setRunningAction('discard');
    setActionFeedback(null);
    try {
      const res = await onDiscardWorker(worktreePath);
      const outcome = normalizeActionOutcome(res, '已丢弃改动并清理 Worktree');
      setActionFeedback({ tone: outcome.ok ? 'ok' : 'danger', text: outcome.message });
      if (outcome.ok) {
        setPendingConfirm(null);
      }
    } catch (err) {
      setActionFeedback({
        tone: 'danger',
        text: err instanceof Error ? err.message : String(err || '清理 Worktree 失败'),
      });
    } finally {
      setRunningAction(null);
    }
  };

  const renderPanelContent = (current: SwarmInspectableWorker) => {
    const resolvedEngine = inferEngineId(current.engine, current.model);
    const engineMeta = ENGINE_META[resolvedEngine] ?? ENGINE_META.AGY;
    const stateMeta = normalizeWorkerStateMeta(current.state);
    const baseBranch = current.baseBranch?.trim() || '主干';

    return (
      <>
        <header className="ois-inspector-head">
          <div className="ois-inspector-head-row">
            <div className="ois-inspector-identity">
              <span className="ois-inspector-name">@{current.name}</span>
              {current.role && <span className="ois-inspector-role">{current.role}</span>}
              <span className={`ois-status-pill tone-${stateMeta.tone}`}>{stateMeta.label}</span>
            </div>
            <button
              type="button"
              className="ois-icon-btn"
              aria-label="关闭 Worker 检视器"
              title="关闭 (Esc)"
              onClick={onClose}
            >
              <X size={14} strokeWidth={1.75} trigger="none" />
            </button>
          </div>

          <div className="ois-inspector-badges">
            <span
              className="ois-inspector-badge"
              title={current.model ? `${engineMeta.name} · ${current.model}` : engineMeta.name}
            >
              <EngineLogo engine={resolvedEngine} size={13} />
              <span>{current.model?.trim() || engineMeta.name}</span>
            </span>

            {effectiveBranch && (
              <span className="ois-inspector-badge mono" title={`分支：${effectiveBranch}`}>
                <GitBranch size={12} strokeWidth={1.7} trigger="none" />
                <span>{effectiveBranch}</span>
              </span>
            )}

            {effectiveIsDirty ? (
              <span className="ois-inspector-badge mono tone-warn">
                <span>
                  {effectiveDirtyCount !== null && effectiveDirtyCount > 0
                    ? `未提交 ${effectiveDirtyCount}`
                    : '工作区已修改'}
                </span>
              </span>
            ) : worktreePath ? (
              <span className="ois-inspector-badge mono tone-ok">
                <span>干净</span>
              </span>
            ) : null}

            {(typeof current.ahead === 'number' && current.ahead > 0) ||
            (typeof current.behind === 'number' && current.behind > 0) ? (
              <span
                className="ois-inspector-badge mono"
                title={`领先主干 ${current.ahead ?? 0} 次提交 · 落后 ${current.behind ?? 0} 次提交`}
              >
                {typeof current.ahead === 'number' && current.ahead > 0 && (
                  <span>↑{current.ahead}</span>
                )}
                {typeof current.behind === 'number' && current.behind > 0 && (
                  <span>↓{current.behind}</span>
                )}
              </span>
            ) : null}

            {current.elapsed && (
              <span className="ois-inspector-badge mono">{current.elapsed}</span>
            )}
          </div>

          {worktreePath && (
            <div className="ois-inspector-path-row">
              <FolderGit size={12} strokeWidth={1.7} trigger="none" />
              <span className="ois-inspector-path-text" title={worktreePath}>
                {worktreePath}
              </span>
              <button
                type="button"
                className={`ois-inspector-copy-btn ${
                  copiedPath === 'worktree' ? 'is-copied' : ''
                }`.trim()}
                title="复制 Worktree 路径"
                onClick={() => handleCopy('worktree', worktreePath)}
              >
                {copiedPath === 'worktree' ? (
                  <>
                    <Check size={11} strokeWidth={1.9} trigger="none" />
                    <span>已复制</span>
                  </>
                ) : (
                  <>
                    <Copy size={11} strokeWidth={1.7} trigger="none" />
                    <span>复制路径</span>
                  </>
                )}
              </button>
            </div>
          )}
        </header>

        <div className="ois-inspector-tabs-bar">
          <div className="ois-inspector-tabs" role="tablist" aria-label="Worker 详情视图">
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === 'diff'}
              className={`ois-inspector-tab ${activeTab === 'diff' ? 'is-active' : ''}`.trim()}
              onClick={() => setActiveTab('diff')}
            >
              {activeTab === 'diff' && (
                <SlidingIndicator
                  layoutId={`ois-inspector-tab-${tabGroupId}`}
                  className="ois-sb-filter-pill"
                />
              )}
              <span className="ois-inspector-tab-inner">
                <FileDiff size={12} strokeWidth={1.75} trigger="none" />
                <span className="ois-tabular">专属 Diff ({diffBundle.files.length})</span>
              </span>
            </button>

            <button
              type="button"
              role="tab"
              aria-selected={activeTab === 'logs'}
              className={`ois-inspector-tab ${activeTab === 'logs' ? 'is-active' : ''}`.trim()}
              onClick={() => setActiveTab('logs')}
            >
              {activeTab === 'logs' && (
                <SlidingIndicator
                  layoutId={`ois-inspector-tab-${tabGroupId}`}
                  className="ois-sb-filter-pill"
                />
              )}
              <span className="ois-inspector-tab-inner">
                <MessageSquare size={12} strokeWidth={1.75} trigger="none" />
                <span className="ois-tabular">
                  工作区日志 / 留言
                  {relevantPosts.length + combinedLogs.length > 0
                    ? ` (${relevantPosts.length + combinedLogs.length})`
                    : ''}
                </span>
              </span>
            </button>
          </div>

          <div className="ois-inbox-head-actions">
            {(totalAdd > 0 || totalDel > 0) && (
              <span className="ois-diff-stat">
                <span className="ois-stat-add">+{totalAdd}</span>
                <span className="ois-stat-del">-{totalDel}</span>
              </span>
            )}
            {activeTab === 'diff' && worktreePath && onLoadWorkerDiff && (
              <button
                type="button"
                className="ois-icon-btn"
                disabled={diffLoading}
                aria-label="刷新 Worker Diff"
                title="刷新 Diff"
                onClick={() => {
                  void loadDiff(worktreePath);
                }}
              >
                <RotateCw
                  size={12}
                  strokeWidth={1.75}
                  trigger="none"
                  className={diffLoading ? 'ois-spin' : undefined}
                />
              </button>
            )}
          </div>
        </div>

        <div className="ois-inspector-body">
          {activeTab === 'diff' ? (
            <div className="ois-diff-layout">
              {diffLoading ? (
                <div className="ois-state-box">
                  <LoaderCircle size={18} strokeWidth={1.7} trigger="none" className="ois-spin" />
                  <span>正在加载工作区 Diff…</span>
                </div>
              ) : diffError ? (
                <div className="ois-state-box">
                  <CircleAlert size={18} strokeWidth={1.6} trigger="none" />
                  <span>{diffError}</span>
                  {worktreePath && onLoadWorkerDiff && (
                    <button
                      type="button"
                      className="ois-btn"
                      onClick={() => {
                        void loadDiff(worktreePath);
                      }}
                    >
                      <RotateCw size={11} strokeWidth={1.8} trigger="none" />
                      <span>重试</span>
                    </button>
                  )}
                </div>
              ) : diffBundle.files.length === 0 ? (
                <div className="ois-state-box">
                  <FileDiff size={18} strokeWidth={1.5} trigger="none" />
                  <span>
                    {worktreePath
                      ? '该 Worktree 暂无未提交或分支改动'
                      : '该 Worker 未配置独立 Worktree 路径'}
                  </span>
                </div>
              ) : (
                <>
                  <div className="ois-diff-file-strip" role="listbox" aria-label="改动文件列表">
                    {diffBundle.files.map((file, idx) => {
                      const kindMeta = inferDiffFileKind(file);
                      const isActive = idx === selectedFileIdx;
                      return (
                        <button
                          key={file.path}
                          type="button"
                          role="option"
                          aria-selected={isActive}
                          className={`ois-diff-file-chip ${isActive ? 'is-active' : ''}`.trim()}
                          title={file.path}
                          onClick={() => setSelectedFileIdx(idx)}
                        >
                          <span className={`ois-file-kind tone-${kindMeta.tone}`}>
                            {kindMeta.code}
                          </span>
                          <span>{file.short || basenameOf(file.path)}</span>
                          <span className="ois-diff-stat">
                            {file.add > 0 && <span className="ois-stat-add">+{file.add}</span>}
                            {file.del > 0 && <span className="ois-stat-del">-{file.del}</span>}
                          </span>
                        </button>
                      );
                    })}
                  </div>

                  {activeFile && (
                    <>
                      <div className="ois-diff-active-meta">
                        <span className="ois-diff-active-path" title={activeFile.path}>
                          {activeFile.path}
                        </span>
                        <div className="ois-inbox-head-actions">
                          <span className="ois-diff-stat">
                            <span className="ois-stat-add">+{activeFile.add}</span>
                            <span className="ois-stat-del">-{activeFile.del}</span>
                          </span>
                          <button
                            type="button"
                            className={`ois-inspector-copy-btn ${
                              copiedPath === 'file' ? 'is-copied' : ''
                            }`.trim()}
                            title="复制文件路径"
                            onClick={() => handleCopy('file', activeFile.path)}
                          >
                            {copiedPath === 'file' ? (
                              <Check size={11} strokeWidth={1.9} trigger="none" />
                            ) : (
                              <Copy size={11} strokeWidth={1.7} trigger="none" />
                            )}
                          </button>
                        </div>
                      </div>

                      <div className="ois-diff-code-scroll">
                        <div className="ois-diff-table">
                          {activeFile.lines.length === 0 ? (
                            <div className="ois-state-box">
                              <span>{activeFile.summary || '二进制文件或无可展示行级差异'}</span>
                            </div>
                          ) : (
                            activeFile.lines.map((lineObj, lineIdx) => {
                              const cleanCode = stripLeadingDiffSign(lineObj);
                              const tokens = tokenizeCodeLine(cleanCode, activeFileExt);
                              const sign =
                                lineObj.kind === 'add'
                                  ? '+'
                                  : lineObj.kind === 'del'
                                  ? '-'
                                  : ' ';
                              return (
                                <div
                                  key={`${activeFile.path}-${lineIdx}`}
                                  className={`ois-diff-line kind-${lineObj.kind}`}
                                >
                                  <span className="ois-diff-ln">{lineObj.ln}</span>
                                  <span className="ois-diff-sign">{sign}</span>
                                  <span className="ois-diff-code">
                                    {tokens.map((tok, tokIdx) =>
                                      tok.kind === 'plain' ? (
                                        <React.Fragment key={tokIdx}>{tok.text}</React.Fragment>
                                      ) : (
                                        <span key={tokIdx} className={`ois-tok-${tok.kind}`}>
                                          {tok.text}
                                        </span>
                                      ),
                                    )}
                                  </span>
                                </div>
                              );
                            })
                          )}
                        </div>
                      </div>
                    </>
                  )}
                </>
              )}
            </div>
          ) : (
            <div className="ois-logs-scroll">
              {current.summary && (
                <div className="ois-summary-box">
                  <span className="ois-summary-label">任务摘要</span>
                  <div className="ois-summary-text">{current.summary}</div>
                </div>
              )}

              <section className="ois-inbox-section" aria-label="留言板记录">
                <div className="ois-inbox-sec-head">
                  <span className="ois-inbox-sec-title">
                    <MessageSquare size={12} strokeWidth={1.8} trigger="none" />
                    <span>留言板动态</span>
                    <span className="ois-inbox-sec-count">{relevantPosts.length}</span>
                  </span>
                  <button
                    type="button"
                    className="ois-inbox-quiet-btn"
                    onClick={() => setOnlyAuthoredPosts((v) => !v)}
                  >
                    <span>{onlyAuthoredPosts ? '显示含 @提及' : '仅看其发言'}</span>
                  </button>
                </div>

                {relevantPosts.length === 0 ? (
                  <div className="ois-summary-box">
                    <span className="ois-summary-label">暂无相关留言板消息</span>
                  </div>
                ) : (
                  <div className="ois-inbox-list">
                    {relevantPosts.map((post, idx) => (
                      <article
                        key={post.id ?? `${post.seq ?? idx}-${post.agent}`}
                        className="ois-board-post"
                      >
                        <div className="ois-board-post-head">
                          <span className="ois-board-agent">
                            @{post.agent}
                            {typeof post.seq === 'number' && (
                              <span className="ois-inbox-time"> #{post.seq}</span>
                            )}
                          </span>
                          {post.time && <span className="ois-inbox-time">{post.time}</span>}
                        </div>
                        <div className="ois-board-post-body">
                          {renderRichBoardMessage(post.text)}
                        </div>
                      </article>
                    ))}
                  </div>
                )}
              </section>

              <section className="ois-inbox-section" aria-label="工作区日志">
                <div className="ois-inbox-sec-head">
                  <span className="ois-inbox-sec-title">
                    <Terminal size={12} strokeWidth={1.8} trigger="none" />
                    <span>工作区输出日志</span>
                    <span className="ois-inbox-sec-count">{combinedLogs.length}</span>
                  </span>
                </div>

                {combinedLogs.length === 0 ? (
                  <div className="ois-summary-box">
                    <span className="ois-summary-label">暂无工作区终端日志</span>
                  </div>
                ) : (
                  <div className="ois-log-terminal">
                    {combinedLogs.map((line, idx) => (
                      <div key={idx} className="ois-log-line">
                        <span className="ois-log-ln">{idx + 1}</span>
                        <span className="ois-log-text">{line}</span>
                      </div>
                    ))}
                  </div>
                )}
              </section>
            </div>
          )}
        </div>

        <footer className="ois-inspector-footer">
          {actionFeedback && (
            <div
              role="status"
              className={`ois-inspector-feedback tone-${actionFeedback.tone}`}
            >
              {actionFeedback.tone === 'ok' ? (
                <CircleCheck size={13} strokeWidth={1.8} trigger="none" />
              ) : (
                <CircleAlert size={13} strokeWidth={1.8} trigger="none" />
              )}
              <span>{actionFeedback.text}</span>
            </div>
          )}

          {pendingConfirm === 'merge' && effectiveBranch && (
            <div className="ois-inspector-confirm-bar tone-merge" role="alert">
              <div className="ois-inspector-confirm-copy">
                确认将分支 <strong className="ois-tabular">{effectiveBranch}</strong> 合并回{' '}
                <strong>{baseBranch}</strong>？
              </div>
              <div className="ois-inspector-confirm-btns">
                <button
                  type="button"
                  className="ois-btn tone-primary"
                  disabled={runningAction !== null}
                  onClick={() => {
                    void handleConfirmMerge();
                  }}
                >
                  {runningAction === 'merge' ? (
                    <LoaderCircle size={11} strokeWidth={1.8} trigger="none" className="ois-spin" />
                  ) : (
                    <GitMerge size={11} strokeWidth={1.8} trigger="none" />
                  )}
                  <span>确认合并</span>
                </button>
                <button
                  type="button"
                  className="ois-btn tone-ghost"
                  disabled={runningAction !== null}
                  onClick={() => setPendingConfirm(null)}
                >
                  <span>取消</span>
                </button>
              </div>
            </div>
          )}

          {pendingConfirm === 'discard' && (
            <div className="ois-inspector-confirm-bar tone-danger" role="alert">
              <div className="ois-inspector-confirm-copy">
                <TriangleAlert size={12} strokeWidth={1.8} trigger="none" />{' '}
                将永久丢弃未提交改动并移除该 Worktree，无法撤销。确认继续？
              </div>
              <div className="ois-inspector-confirm-btns">
                <button
                  type="button"
                  className="ois-btn tone-danger-solid"
                  disabled={runningAction !== null}
                  onClick={() => {
                    void handleConfirmDiscard();
                  }}
                >
                  {runningAction === 'discard' ? (
                    <LoaderCircle size={11} strokeWidth={1.8} trigger="none" className="ois-spin" />
                  ) : (
                    <Trash size={11} strokeWidth={1.8} trigger="none" />
                  )}
                  <span>确认丢弃并清理</span>
                </button>
                <button
                  type="button"
                  className="ois-btn tone-ghost"
                  disabled={runningAction !== null}
                  onClick={() => setPendingConfirm(null)}
                >
                  <span>取消</span>
                </button>
              </div>
            </div>
          )}

          <div className="ois-inspector-footer-row">
            <button
              type="button"
              className="ois-btn tone-primary"
              disabled={!canMerge || runningAction !== null}
              title={
                canMerge
                  ? `将 ${effectiveBranch} 合并回 ${baseBranch}`
                  : '需要独立的 Worktree 路径与分支信息'
              }
              onClick={() => {
                setActionFeedback(null);
                setPendingConfirm((prev) => (prev === 'merge' ? null : 'merge'));
              }}
            >
              <GitMerge size={12} strokeWidth={1.75} trigger="none" />
              <span>合并回主干</span>
            </button>

            <button
              type="button"
              className="ois-btn tone-danger"
              disabled={!canDiscard || runningAction !== null}
              title={
                current.isMainWorktree
                  ? '主工作区不支持清理'
                  : canDiscard
                  ? '丢弃工作区改动并移除该 Worktree'
                  : '该 Worker 未关联可清理的独立 Worktree'
              }
              onClick={() => {
                setActionFeedback(null);
                setPendingConfirm((prev) => (prev === 'discard' ? null : 'discard'));
              }}
            >
              <Trash size={12} strokeWidth={1.75} trigger="none" />
              <span>丢弃并清理 Worktree</span>
            </button>
          </div>
        </footer>
      </>
    );
  };

  if (mode === 'inline') {
    if (!isOpen || !worker) return null;
    return (
      <aside
        ref={panelRef}
        aria-label={`Worker 检视器 @${worker.name}`}
        className={`ois-inspector-panel is-inline ${className}`.trim()}
      >
        {renderPanelContent(worker)}
      </aside>
    );
  }

  return (
    <AnimatePresence>
      {isOpen && worker && (
        <m.div
          className="ois-inspector-backdrop"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1, transition: { duration: 0.16 } }}
          exit={{ opacity: 0, transition: FAST_EXIT }}
          onClick={onClose}
        >
          <m.aside
            ref={panelRef}
            role="dialog"
            aria-modal="true"
            aria-label={`Worker 检视器 @${worker.name}`}
            tabIndex={-1}
            className={`ois-inspector-panel ${className}`.trim()}
            initial={{ opacity: 0.6, x: 28 }}
            animate={{ opacity: 1, x: 0, transition: SPRING_SMOOTH }}
            exit={{ opacity: 0, x: 20, transition: FAST_EXIT }}
            onClick={(e) => e.stopPropagation()}
          >
            {renderPanelContent(worker)}
          </m.aside>
        </m.div>
      )}
    </AnimatePresence>
  );
}

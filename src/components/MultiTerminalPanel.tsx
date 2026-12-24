import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronDown,
  ChevronUp,
  CircleAlert,
  Columns2,
  FileCode,
  MessageSquare,
  Pencil,
  Play,
  Plus,
  RotateCw,
  Search,
  Square,
  Terminal,
  X,
} from 'lucide-react';
import { useImeGuard } from '../lib/ime';
import { ipc, watchPty } from '../lib/ipc';
import type { ThemeId } from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { XtermTerminal } from './XtermTerminal';
import '../styles/terminal-rules-orca.css';

export interface TerminalTabItem {
  id: string;
  title: string;
  cwd: string;
  mounted: boolean;
  running: boolean;
  exitedCode: number | null;
  restartNonce: number;
  createdAt: number;
}

export interface TerminalErrorLink {
  id: string;
  path: string;
  line: number;
  column?: number;
  pathWithLine: string;
  displayLabel: string;
  severity: 'error' | 'warn' | 'info';
  excerpt: string;
}

export interface TerminalFindMatch {
  lineNumber: number;
  lineText: string;
  matchStart: number;
  matchLength: number;
}

export interface MultiTerminalPanelProps {
  threadId: string;
  cwd: string;
  label?: string;
  theme: ThemeId;
  active: boolean;
  defaultAutoStart?: boolean;
  onAttachPty?: (sessionKey: string, cwd: string, cols?: number, rows?: number) => Promise<void>;
  onDetachPty?: (sessionKey: string) => Promise<void>;
  onSendPtyCommand?: (sessionKey: string, cmd: string) => Promise<void>;
  onSendErrorToChat?: (snippet: string) => void;
  onOpenFile?: (pathWithLine: string) => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

interface ThreadTerminalState {
  tabs: TerminalTabItem[];
  nextIndex: number;
  primaryTabId: string;
  secondaryTabId: string | null;
  splitMode: boolean;
  focusedPane: 'primary' | 'secondary';
}

const MAX_BUFFER_CHARS = 96_000;
const MAX_ERROR_LINKS = 8;

/** In-memory per-thread tab state so switching threads preserves open shell sessions & titles. */
const threadTerminalCache = new Map<string, ThreadTerminalState>();

/**
 * Strip ANSI/VT100 escape sequences (CSI, OSC, DCS, single-char escapes) and normalize line endings
 * into clean plain text suitable for terminal search, error-link parsing, and chat snippets.
 */
export function stripAnsiCodes(raw: string): string {
  if (!raw) return '';
  return raw
    // OSC sequences: ESC ] ... BEL or ESC \
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, '')
    // CSI sequences: ESC [ ... final byte
    .replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, '')
    // 2-byte ESC sequences & charset selectors
    .replace(/\x1b[@-Z\\-_]|\x1b[()#][0-9A-Za-z]/g, '')
    // Normalize CRLF -> LF, then collapse overwrite-CR segments keeping final visible text
    .replace(/\r\n/g, '\n')
    .replace(/[^\n]*\r(?!\n)/g, '')
    // Remove leftover C0 control chars except \n and \t
    .replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g, '');
}

const KNOWN_SOURCE_EXT_RE =
  /\.(?:ts|tsx|js|jsx|mjs|cjs|rs|py|go|java|kt|swift|c|cc|cpp|h|hpp|cs|rb|php|css|scss|less|html|vue|svelte|json|toml|ya?ml|sh|zsh|bash|md|sql|proto|tf)$/i;

const ERROR_LINE_HINT_RE =
  /\b(?:error|err|failed|failure|fatal|panic|panicked|exception|traceback|cannot find|ts\d{4}|e\d{4})\b/i;

const WARN_LINE_HINT_RE = /\b(?:warn|warning|deprecated)\b/i;

function compactFileLabel(filePath: string, line: number): string {
  const normalized = filePath.replace(/\\/g, '/').replace(/^\.\//, '');
  const parts = normalized.split('/').filter(Boolean);
  const tail = parts.length > 2 ? parts.slice(-2).join('/') : normalized;
  return `${tail}:${line}`;
}

/**
 * Extract clickable `file:line` references from recent terminal output across Rust/Cargo,
 * TypeScript/Vite/ESLint, Go, Python, Swift, and Node stack traces.
 */
export function parseTerminalErrorLinks(plainText: string, limit = MAX_ERROR_LINKS): TerminalErrorLink[] {
  if (!plainText) return [];
  const lines = plainText.split('\n');
  const tailStart = Math.max(0, lines.length - 220);
  const seen = new Set<string>();
  const results: TerminalErrorLink[] = [];

  // Scan bottom-up so newest compiler/test errors appear first
  for (let i = lines.length - 1; i >= tailStart; i--) {
    const lineText = lines[i]?.trim() ?? '';
    if (!lineText) continue;

    // Classify severity from the line itself first; only consult prevLine for
    // continuation markers (e.g. Rust `--> src/foo.rs:12:4` below `error[E0308]`)
    const prevLine = i > 0 ? lines[i - 1] ?? '' : '';
    const severity: 'error' | 'warn' | 'info' = ERROR_LINE_HINT_RE.test(lineText)
      ? 'error'
      : WARN_LINE_HINT_RE.test(lineText)
        ? 'warn'
        : ERROR_LINE_HINT_RE.test(prevLine)
          ? 'error'
          : WARN_LINE_HINT_RE.test(prevLine)
            ? 'warn'
            : 'info';

    const candidates: Array<{ path: string; line: number; col?: number }> = [];

    // Pattern 1: Python `File "path/to/file.py", line 42`
    const pyRe = /File\s+"([^"\n]+)",\s+line\s+(\d+)/g;
    let m: RegExpExecArray | null;
    while ((m = pyRe.exec(lineText)) !== null) {
      candidates.push({ path: m[1], line: Number(m[2]) });
    }

    // Pattern 2: TypeScript / MSBuild `path/file.ts(42,10)`
    const parenRe = /(?:^|[\s([{'"])((?:\.?\.?\/|[A-Za-z]:\\)?[A-Za-z0-9_@./\\-]+\.[A-Za-z0-9]{1,8})\((\d+)(?:,(\d+))?\)/g;
    while ((m = parenRe.exec(lineText)) !== null) {
      candidates.push({
        path: m[1],
        line: Number(m[2]),
        col: m[3] ? Number(m[3]) : undefined,
      });
    }

    // Pattern 3: Standard Unix / Cargo / Vite / Go / Node `path/to/file.ext:42(:10)`
    const colonRe =
      /(?:^|[\s([{'",>])((?:\.?\.?\/|~\/)?[A-Za-z0-9_@./-]+\.[A-Za-z0-9]{1,8}):(\d+)(?::(\d+))?(?=$|[\s)\]}'",;:])/g;
    while ((m = colonRe.exec(lineText)) !== null) {
      const rawPath = m[1];
      // Exclude URLs or protocol prefixes (http://host:3000, file://)
      const beforeIdx = Math.max(0, m.index - 8);
      const prefix = lineText.slice(beforeIdx, m.index + 3);
      if (/:\/\/|https?:|wss?:|localhost/i.test(prefix) || /:\/\/|localhost/i.test(rawPath)) {
        continue;
      }
      if (!KNOWN_SOURCE_EXT_RE.test(rawPath)) continue;
      candidates.push({
        path: rawPath,
        line: Number(m[2]),
        col: m[3] ? Number(m[3]) : undefined,
      });
    }

    for (const c of candidates) {
      if (!Number.isFinite(c.line) || c.line <= 0 || c.line > 500_000) continue;
      const cleanPath = c.path.replace(/^file:\/\//, '').replace(/^\.\//, '');
      const key = `${cleanPath}:${c.line}`;
      if (seen.has(key)) continue;
      seen.add(key);
      results.push({
        id: key,
        path: cleanPath,
        line: c.line,
        column: c.col,
        pathWithLine: key,
        displayLabel: compactFileLabel(cleanPath, c.line),
        severity,
        excerpt: lineText.slice(0, 140),
      });
      if (results.length >= limit) return results;
    }
  }

  return results;
}

/**
 * Extract the highest-signal error block (or recent tail) from a terminal's plain-text output
 * for one-click dispatch into the Chat UI composer.
 */
export function extractTerminalErrorSnippet(plainText: string, maxLines = 32): string {
  const rawLines = plainText.split('\n');
  // Trim trailing blank lines
  while (rawLines.length > 0 && !rawLines[rawLines.length - 1].trim()) {
    rawLines.pop();
  }
  if (rawLines.length === 0) return '';

  // Find last strong error anchor within the recent 180 lines
  const searchFloor = Math.max(0, rawLines.length - 180);
  let anchor = -1;
  for (let i = rawLines.length - 1; i >= searchFloor; i--) {
    if (ERROR_LINE_HINT_RE.test(rawLines[i])) {
      anchor = i;
      break;
    }
  }

  if (anchor >= 0) {
    // Walk slightly upward to capture the start of a multi-line error/panic block
    let start = Math.max(searchFloor, anchor - 8);
    for (let i = anchor; i >= Math.max(searchFloor, anchor - 20); i--) {
      if (ERROR_LINE_HINT_RE.test(rawLines[i])) {
        start = Math.max(searchFloor, i - 2);
      }
    }
    const end = Math.min(rawLines.length, start + maxLines);
    return rawLines.slice(start, end).join('\n').trim();
  }

  return rawLines.slice(-Math.min(24, maxLines)).join('\n').trim();
}

function makeSessionKey(threadId: string, tabId: string): string {
  return `${threadId}:term-${tabId}`;
}

function createInitialThreadState(cwd: string, defaultAutoStart: boolean): ThreadTerminalState {
  const firstTab: TerminalTabItem = {
    id: '1',
    title: '终端 1',
    cwd,
    mounted: defaultAutoStart,
    running: defaultAutoStart,
    exitedCode: null,
    restartNonce: 0,
    createdAt: Date.now(),
  };
  return {
    tabs: [firstTab],
    nextIndex: 2,
    primaryTabId: firstTab.id,
    secondaryTabId: null,
    splitMode: false,
    focusedPane: 'primary',
  };
}

export function MultiTerminalPanel({
  threadId,
  cwd,
  label,
  theme,
  active,
  defaultAutoStart = true,
  onAttachPty,
  onDetachPty,
  onSendPtyCommand,
  onSendErrorToChat,
  onOpenFile,
  onNotify,
}: MultiTerminalPanelProps) {
  const shellRef = useRef<HTMLDivElement>(null);
  const findInputRef = useRef<HTMLInputElement>(null);
  const renameInputRef = useRef<HTMLInputElement>(null);

  const findIme = useImeGuard();
  const renameIme = useImeGuard();

  const [state, setState] = useState<ThreadTerminalState>(() => {
    const cached = threadTerminalCache.get(threadId);
    if (cached) return cached;
    const init = createInitialThreadState(cwd, defaultAutoStart);
    threadTerminalCache.set(threadId, init);
    return init;
  });

  // Sync per-thread terminal tab state when switching threads
  const prevThreadRef = useRef(threadId);
  useEffect(() => {
    if (prevThreadRef.current === threadId) return;
    prevThreadRef.current = threadId;
    const cached = threadTerminalCache.get(threadId);
    if (cached) {
      setState(cached);
    } else {
      const init = createInitialThreadState(cwd, defaultAutoStart);
      threadTerminalCache.set(threadId, init);
      setState(init);
    }
    setRenamingTabId(null);
    setFindOpen(false);
  }, [threadId, cwd, defaultAutoStart]);

  // Keep cache synced on state updates
  useEffect(() => {
    threadTerminalCache.set(threadId, state);
  }, [threadId, state]);

  // Inline rename state
  const [renamingTabId, setRenamingTabId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');

  // In-terminal Find (⌘F) state
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [findCaseSensitive, setFindCaseSensitive] = useState(false);
  const [findCursor, setFindCursor] = useState(0);

  // Per-session plain-text output snapshots (updated in ref + throttled revision tick)
  const outputMapRef = useRef<Map<string, string>>(new Map());
  const [bufferRevision, setBufferRevision] = useState(0);
  const flushTimerRef = useRef<number | null>(null);

  const scheduleBufferRefresh = useCallback(() => {
    if (flushTimerRef.current !== null) return;
    flushTimerRef.current = window.setTimeout(() => {
      flushTimerRef.current = null;
      setBufferRevision((r) => r + 1);
    }, 120);
  }, []);

  useEffect(() => {
    return () => {
      if (flushTimerRef.current !== null) {
        window.clearTimeout(flushTimerRef.current);
        flushTimerRef.current = null;
      }
    };
  }, []);

  const appendPlainBuffer = useCallback(
    (sessionKey: string, chunk: string) => {
      const clean = stripAnsiCodes(chunk);
      if (!clean) return;
      const prev = outputMapRef.current.get(sessionKey) ?? '';
      let next = prev + clean;
      if (next.length > MAX_BUFFER_CHARS) {
        next = next.slice(next.length - MAX_BUFFER_CHARS);
      }
      outputMapRef.current.set(sessionKey, next);
      scheduleBufferRefresh();
    },
    [scheduleBufferRefresh],
  );

  const focusedTabId = useMemo(() => {
    if (state.splitMode && state.focusedPane === 'secondary' && state.secondaryTabId) {
      const exists = state.tabs.some((t) => t.id === state.secondaryTabId);
      if (exists) return state.secondaryTabId;
    }
    return state.primaryTabId;
  }, [state.focusedPane, state.primaryTabId, state.secondaryTabId, state.splitMode, state.tabs]);

  const focusedTab = useMemo(
    () => state.tabs.find((t) => t.id === focusedTabId) ?? state.tabs[0] ?? null,
    [state.tabs, focusedTabId],
  );

  const focusedSessionKey = focusedTab ? makeSessionKey(threadId, focusedTab.id) : '';

  // Stable signature of active tab session keys so `watchPty` only rebinds when tabs are added/removed
  const tabSessionKeysSignature = useMemo(
    () => state.tabs.map((t) => makeSessionKey(threadId, t.id)).join('\0'),
    [state.tabs, threadId],
  );

  // Subscribe to live PTY output, exit & soft-watermark lagged recovery via `watchPty` for every tab in this thread
  useEffect(() => {
    const keys = tabSessionKeysSignature ? tabSessionKeysSignature.split('\0') : [];
    if (keys.length === 0) return;

    let disposed = false;
    const unlisteners: Array<() => void> = [];
    const laggingKeys = new Set<string>();

    const setup = async () => {
      const results = await Promise.allSettled(
        keys.map((sk) =>
          watchPty(sk, {
            onOutput: (data) => {
              if (disposed) return;
              appendPlainBuffer(sk, data);
            },
            onExit: (exitCode) => {
              if (disposed) return;
              setState((prev) => ({
                ...prev,
                tabs: prev.tabs.map((tab) =>
                  makeSessionKey(threadId, tab.id) === sk
                    ? { ...tab, running: false, exitedCode: exitCode ?? 0 }
                    : tab,
                ),
              }));
            },
            onLagged: () => {
              if (disposed || laggingKeys.has(sk)) return;
              laggingKeys.add(sk);
              void ipc
                .ptySnapshot(sk)
                .then((snap) => {
                  if (disposed || !snap) return;
                  const clean = stripAnsiCodes(snap);
                  const bounded =
                    clean.length > MAX_BUFFER_CHARS
                      ? clean.slice(clean.length - MAX_BUFFER_CHARS)
                      : clean;
                  outputMapRef.current.set(sk, bounded);
                  scheduleBufferRefresh();
                })
                .catch(() => {})
                .finally(() => {
                  laggingKeys.delete(sk);
                });
            },
          }),
        ),
      );
      for (const r of results) {
        if (r.status === 'fulfilled') {
          unlisteners.push(r.value);
        }
      }
      if (disposed) {
        unlisteners.forEach((fn) => fn());
      }
    };

    void setup().catch(() => {});
    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
    };
  }, [appendPlainBuffer, scheduleBufferRefresh, tabSessionKeysSignature, threadId]);

  // Hydrate snapshot from Rust PtyManager whenever focused session changes or Find opens
  useEffect(() => {
    if (!focusedSessionKey) return;
    let cancelled = false;
    const hydrate = async () => {
      try {
        const snap = await ipc.ptySnapshot(focusedSessionKey);
        if (cancelled || !snap) return;
        const clean = stripAnsiCodes(snap);
        const bounded =
          clean.length > MAX_BUFFER_CHARS ? clean.slice(clean.length - MAX_BUFFER_CHARS) : clean;
        outputMapRef.current.set(focusedSessionKey, bounded);
        setBufferRevision((r) => r + 1);
      } catch {
        // PTY may not be spawned yet
      }
    };
    void hydrate();
    return () => {
      cancelled = true;
    };
  }, [focusedSessionKey, findOpen]);

  // Backend PTY helpers with clean standalone fallback
  const attachSession = useCallback(
    async (sessionKey: string, targetCwd: string, cols?: number, rows?: number) => {
      const effectiveCwd = targetCwd || cwd || '';
      if (onAttachPty) {
        await onAttachPty(sessionKey, effectiveCwd, cols, rows);
      } else {
        await ipc.ptySpawn({
          sessionKey,
          cwd: effectiveCwd,
          cols,
          rows,
        });
      }
    },
    [cwd, onAttachPty],
  );

  const detachSession = useCallback(
    async (sessionKey: string) => {
      if (onDetachPty) {
        await onDetachPty(sessionKey);
      } else {
        await ipc.ptyKill(sessionKey).catch(() => {});
      }
    },
    [onDetachPty],
  );

  const sendCommandToSession = useCallback(
    async (sessionKey: string, rawInput: string) => {
      if (!sessionKey) return;
      if (onSendPtyCommand) {
        await onSendPtyCommand(sessionKey, rawInput);
      } else {
        await ipc.ptyWrite(sessionKey, rawInput).catch(() => {});
      }
    },
    [onSendPtyCommand],
  );

  // Tab CRUD actions
  const handleCreateTab = useCallback(() => {
    setState((prev) => {
      const id = String(prev.nextIndex);
      const newTab: TerminalTabItem = {
        id,
        title: `终端 ${prev.nextIndex}`,
        cwd,
        mounted: true,
        running: true,
        exitedCode: null,
        restartNonce: 0,
        createdAt: Date.now(),
      };
      const tabs = [...prev.tabs, newTab];
      if (prev.splitMode && prev.focusedPane === 'secondary') {
        return {
          ...prev,
          tabs,
          nextIndex: prev.nextIndex + 1,
          secondaryTabId: id,
          focusedPane: 'secondary',
        };
      }
      return {
        ...prev,
        tabs,
        nextIndex: prev.nextIndex + 1,
        primaryTabId: id,
        focusedPane: 'primary',
      };
    });
  }, [cwd]);

  const handleSelectTab = useCallback((tabId: string) => {
    setState((prev) => {
      if (!prev.splitMode) {
        return { ...prev, primaryTabId: tabId, focusedPane: 'primary' };
      }
      if (prev.primaryTabId === tabId) {
        return { ...prev, focusedPane: 'primary' };
      }
      if (prev.secondaryTabId === tabId) {
        return { ...prev, focusedPane: 'secondary' };
      }
      if (prev.focusedPane === 'secondary') {
        return { ...prev, secondaryTabId: tabId, focusedPane: 'secondary' };
      }
      return { ...prev, primaryTabId: tabId, focusedPane: 'primary' };
    });
  }, []);

  const handleCloseTab = useCallback(
    (tabId: string, e?: React.MouseEvent) => {
      e?.stopPropagation();
      const key = makeSessionKey(threadId, tabId);
      outputMapRef.current.delete(key);
      void detachSession(key);

      setState((prev) => {
        const remaining = prev.tabs.filter((t) => t.id !== tabId);
        if (remaining.length === 0) {
          const freshId = String(prev.nextIndex);
          const standby: TerminalTabItem = {
            id: freshId,
            title: `终端 ${prev.nextIndex}`,
            cwd,
            mounted: false,
            running: false,
            exitedCode: null,
            restartNonce: 0,
            createdAt: Date.now(),
          };
          return {
            tabs: [standby],
            nextIndex: prev.nextIndex + 1,
            primaryTabId: freshId,
            secondaryTabId: null,
            splitMode: false,
            focusedPane: 'primary',
          };
        }

        let nextPrimary = prev.primaryTabId === tabId ? remaining[0].id : prev.primaryTabId;
        let nextSecondary = prev.secondaryTabId === tabId ? null : prev.secondaryTabId;
        let nextSplit = prev.splitMode;

        if (nextSplit) {
          if (!nextSecondary || nextSecondary === nextPrimary) {
            const alt = remaining.find((t) => t.id !== nextPrimary);
            if (alt) {
              nextSecondary = alt.id;
            } else {
              nextSplit = false;
              nextSecondary = null;
            }
          }
        }

        return {
          ...prev,
          tabs: remaining,
          primaryTabId: nextPrimary,
          secondaryTabId: nextSecondary,
          splitMode: nextSplit,
          focusedPane: nextSplit ? prev.focusedPane : 'primary',
        };
      });
    },
    [cwd, detachSession, threadId],
  );

  const handleToggleSplit = useCallback(() => {
    setState((prev) => {
      if (prev.splitMode) {
        const keptId =
          prev.focusedPane === 'secondary' && prev.secondaryTabId
            ? prev.secondaryTabId
            : prev.primaryTabId;
        return {
          ...prev,
          splitMode: false,
          primaryTabId: keptId,
          focusedPane: 'primary',
        };
      }

      // Turning split ON: pick an existing second tab or auto-create a fresh one
      const existingOther = prev.tabs.find((t) => t.id !== prev.primaryTabId);
      if (existingOther) {
        return {
          ...prev,
          splitMode: true,
          secondaryTabId: existingOther.id,
          focusedPane: 'secondary',
        };
      }

      const id = String(prev.nextIndex);
      const secondTab: TerminalTabItem = {
        id,
        title: `终端 ${prev.nextIndex}`,
        cwd,
        mounted: true,
        running: true,
        exitedCode: null,
        restartNonce: 0,
        createdAt: Date.now(),
      };
      return {
        ...prev,
        tabs: [...prev.tabs, secondTab],
        nextIndex: prev.nextIndex + 1,
        splitMode: true,
        secondaryTabId: id,
        focusedPane: 'secondary',
      };
    });
  }, [cwd]);

  const handleStartTab = useCallback((tabId: string) => {
    setState((prev) => ({
      ...prev,
      tabs: prev.tabs.map((t) =>
        t.id === tabId
          ? {
              ...t,
              mounted: true,
              running: true,
              exitedCode: null,
              restartNonce: t.restartNonce + 1,
            }
          : t,
      ),
    }));
  }, []);

  // Tab inline rename
  const startRename = useCallback((tab: TerminalTabItem, e?: React.MouseEvent) => {
    e?.stopPropagation();
    setRenamingTabId(tab.id);
    setRenameDraft(tab.title);
    requestAnimationFrame(() => {
      renameInputRef.current?.focus();
      renameInputRef.current?.select();
    });
  }, []);

  const commitRename = useCallback(() => {
    if (!renamingTabId) return;
    const clean = renameDraft.trim();
    if (clean) {
      setState((prev) => ({
        ...prev,
        tabs: prev.tabs.map((t) => (t.id === renamingTabId ? { ...t, title: clean } : t)),
      }));
    }
    setRenamingTabId(null);
  }, [renameDraft, renamingTabId]);

  // Keyboard shortcut: ⌘F / Ctrl+F opens in-terminal search when panel is active
  useEffect(() => {
    if (!active) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'f') {
        const target = e.target as Node | null;
        const insidePanel = Boolean(shellRef.current && target && shellRef.current.contains(target));
        const isOtherInput =
          target instanceof HTMLElement &&
          !insidePanel &&
          (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable);
        if (isOtherInput) return;
        e.preventDefault();
        setFindOpen(true);
        requestAnimationFrame(() => {
          findInputRef.current?.focus();
          findInputRef.current?.select();
        });
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [active]);

  // Compute Find matches over active pane's live snapshot
  const focusedPlainOutput = useMemo(() => {
    void bufferRevision;
    return outputMapRef.current.get(focusedSessionKey) ?? '';
  }, [bufferRevision, focusedSessionKey]);

  const findMatches = useMemo<TerminalFindMatch[]>(() => {
    const q = findQuery.trim();
    if (!findOpen || !q || !focusedPlainOutput) return [];
    const needle = findCaseSensitive ? q : q.toLowerCase();
    const lines = focusedPlainOutput.split('\n');
    const hits: TerminalFindMatch[] = [];
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];
      const hay = findCaseSensitive ? line : line.toLowerCase();
      let from = 0;
      while (from <= hay.length - needle.length) {
        const idx = hay.indexOf(needle, from);
        if (idx === -1) break;
        hits.push({
          lineNumber: i + 1,
          lineText: line,
          matchStart: idx,
          matchLength: needle.length,
        });
        from = idx + Math.max(1, needle.length);
        if (hits.length >= 500) return hits;
      }
    }
    return hits;
  }, [findCaseSensitive, findOpen, findQuery, focusedPlainOutput]);

  useEffect(() => {
    if (findMatches.length === 0) {
      setFindCursor(0);
    } else if (findCursor >= findMatches.length) {
      setFindCursor(findMatches.length - 1);
    }
  }, [findCursor, findMatches.length]);

  const activeMatch = findMatches.length > 0 ? findMatches[findCursor] ?? findMatches[0] : null;

  const stepFindMatch = useCallback(
    (delta: 1 | -1) => {
      if (findMatches.length === 0) return;
      setFindCursor((prev) => (prev + delta + findMatches.length) % findMatches.length);
    },
    [findMatches.length],
  );

  // Parsed clickable file:line links from focused pane output
  const errorLinks = useMemo(
    () => parseTerminalErrorLinks(focusedPlainOutput),
    [focusedPlainOutput],
  );

  // Send selected terminal text or extracted error block to chat
  const handleSendToChat = useCallback(
    (overrideSnippet?: string) => {
      let snippet = overrideSnippet?.trim() ?? '';
      let sourceKind = '终端输出';

      if (!snippet && typeof window !== 'undefined') {
        const sel = window.getSelection();
        const selectedText = sel?.toString().trim() ?? '';
        const anchorInside =
          sel &&
          sel.anchorNode &&
          shellRef.current &&
          shellRef.current.contains(sel.anchorNode);
        if (selectedText && anchorInside) {
          snippet = selectedText;
          sourceKind = '终端选中片段';
        }
      }

      if (!snippet) {
        snippet = extractTerminalErrorSnippet(focusedPlainOutput);
        if (snippet && ERROR_LINE_HINT_RE.test(snippet)) {
          sourceKind = '终端报错片段';
        }
      }

      if (!snippet) {
        onNotify?.('当前终端暂无可发送的输出内容', 'amber');
        return;
      }

      const tabLabel = focusedTab?.title ?? '终端';
      const formatted = [
        `请帮我分析以下${sourceKind}（\`${tabLabel}\`${label ? ` · ${label}` : ''}）：`,
        '```text',
        snippet,
        '```',
      ].join('\n');

      if (onSendErrorToChat) {
        onSendErrorToChat(formatted);
        onNotify?.(`已将${sourceKind}发送到对话`, 'emerald');
      } else {
        navigator.clipboard?.writeText(formatted).catch(() => {});
        onNotify?.(`已复制${sourceKind}到剪贴板`, 'emerald');
      }
    },
    [focusedPlainOutput, focusedTab?.title, label, onNotify, onSendErrorToChat],
  );

  const handleOpenErrorLink = useCallback(
    (link: TerminalErrorLink) => {
      if (onOpenFile) {
        onOpenFile(link.pathWithLine);
      } else {
        navigator.clipboard?.writeText(link.pathWithLine).catch(() => {});
        onNotify?.(`已复制定位路径 ${link.pathWithLine}`, 'emerald');
      }
    },
    [onNotify, onOpenFile],
  );

  const renderMatchPreviewText = (match: TerminalFindMatch) => {
    const before = match.lineText.slice(0, match.matchStart);
    const hit = match.lineText.slice(match.matchStart, match.matchStart + match.matchLength);
    const after = match.lineText.slice(match.matchStart + match.matchLength);
    return (
      <>
        {before}
        <mark className="mt-find-mark">{hit}</mark>
        {after}
      </>
    );
  };

  // Determine which tabs are visible in Single vs Split mode
  const visibleSecondaryId =
    state.splitMode && state.secondaryTabId && state.secondaryTabId !== state.primaryTabId
      ? state.secondaryTabId
      : null;

  return (
    <div className="mt-shell" ref={shellRef} aria-label="开发终端多标签面板">
      {/* 1. Top Tab Bar & Orca Controls */}
      <div className="mt-topbar">
        <div className="mt-tab-strip" role="tablist" aria-label="终端会话标签页">
          {state.tabs.map((tab) => {
            const isPrimary = tab.id === state.primaryTabId;
            const isSecondary = tab.id === visibleSecondaryId;
            const isFocused = tab.id === focusedTabId;
            const isRenaming = renamingTabId === tab.id;
            const dotClass = tab.running
              ? 'running'
              : tab.exitedCode !== null
                ? tab.exitedCode === 0
                  ? 'exited'
                  : 'exited-err'
                : '';

            return (
              <div
                key={tab.id}
                role="tab"
                tabIndex={0}
                aria-selected={isFocused}
                className={`mt-tab ${isFocused ? 'active' : isPrimary || isSecondary ? 'secondary-pane' : ''}`}
                onClick={() => handleSelectTab(tab.id)}
                onDoubleClick={(e) => startRename(tab, e)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault();
                    handleSelectTab(tab.id);
                  }
                }}
                title={`${tab.title}${tab.cwd ? ` · ${tab.cwd}` : ''}（双击重命名）`}
              >
                <span className={`mt-tab-dot ${dotClass}`} aria-hidden="true" />
                {isRenaming ? (
                  <input
                    ref={renameInputRef}
                    className="mt-tab-rename-input"
                    value={renameDraft}
                    onClick={(e) => e.stopPropagation()}
                    onChange={(e) => setRenameDraft(e.target.value)}
                    onBlur={commitRename}
                    {...renameIme.compositionProps}
                    onKeyDown={(e) => {
                      if (renameIme.handleImeKeyDown(e)) return;
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        commitRename();
                      } else if (e.key === 'Escape') {
                        e.preventDefault();
                        setRenamingTabId(null);
                      }
                    }}
                    aria-label="重命名终端标签"
                  />
                ) : (
                  <span className="mt-tab-title">{tab.title}</span>
                )}

                {state.splitMode && (isPrimary || isSecondary) && !isRenaming && (
                  <span className="mt-tab-pane-tag">{isPrimary ? '左' : '右'}</span>
                )}

                {!isRenaming && isFocused && (
                  <button
                    type="button"
                    className="mt-tab-action"
                    title="重命名终端"
                    aria-label={`重命名 ${tab.title}`}
                    onClick={(e) => startRename(tab, e)}
                  >
                    <Pencil size={11} strokeWidth={1.7} />
                  </button>
                )}

                <button
                  type="button"
                  className="mt-tab-action"
                  title="关闭终端"
                  aria-label={`关闭 ${tab.title}`}
                  onClick={(e) => handleCloseTab(tab.id, e)}
                >
                  <X size={11} strokeWidth={1.8} />
                </button>
              </div>
            );
          })}

          <button
            type="button"
            className="mt-tab-add"
            onClick={handleCreateTab}
            title="新建独立终端会话"
          >
            <Plus size={12} strokeWidth={1.8} />
            <span>新建终端</span>
          </button>
        </div>

        <div className="mt-toolbar-actions">
          <button
            type="button"
            className={`mt-tool-btn ${state.splitMode ? 'active' : ''}`}
            aria-pressed={state.splitMode}
            onClick={handleToggleSplit}
            title={state.splitMode ? '切换回单屏终端' : '左右分屏运行两个终端'}
          >
            {state.splitMode ? (
              <Square size={12} strokeWidth={1.7} />
            ) : (
              <Columns2 size={13} strokeWidth={1.6} />
            )}
            <span className="mt-tool-label-hide-sm">{state.splitMode ? '单屏' : '分屏'}</span>
          </button>

          <button
            type="button"
            className={`mt-tool-btn icon-only ${findOpen ? 'active' : ''}`}
            aria-pressed={findOpen}
            onClick={() => {
              setFindOpen((open) => {
                const next = !open;
                if (next) {
                  requestAnimationFrame(() => {
                    findInputRef.current?.focus();
                    findInputRef.current?.select();
                  });
                }
                return next;
              });
            }}
            title="终端内查找 (⌘F)"
            aria-label="终端内查找"
          >
            <Search size={13} strokeWidth={1.7} />
          </button>

          <button
            type="button"
            className="mt-tool-btn chat-cta"
            onClick={() => handleSendToChat()}
            title="将终端选中文本或最近报错片段发送到对话"
          >
            <MessageSquare size={12} strokeWidth={1.7} />
            <span>发送选中/报错到对话</span>
          </button>
        </div>
      </div>

      {/* 2. Quiet Subbar: Active CWD + Lightweight Dev Helpers */}
      <div className="mt-subbar">
        <div className="mt-subbar-left">
          <Terminal size={12} strokeWidth={1.6} />
          <span className="mt-cwd-badge" title={focusedTab?.cwd || cwd || '本地 Shell'}>
            {label ? `${label} · ` : ''}
            {focusedTab?.cwd || cwd || '~'}
          </span>
        </div>
        {focusedTab?.mounted && (
          <div className="mt-quick-cmds">
            <button
              type="button"
              className="mt-quick-chip"
              onClick={() => void sendCommandToSession(focusedSessionKey, 'git status -sb\r')}
              title="在当前终端运行 git status -sb"
            >
              git status
            </button>
            <button
              type="button"
              className="mt-quick-chip"
              onClick={() => void sendCommandToSession(focusedSessionKey, '\x03')}
              title="发送 Ctrl+C 中断当前进程"
            >
              ^C
            </button>
            <button
              type="button"
              className="mt-quick-chip"
              onClick={() => void sendCommandToSession(focusedSessionKey, 'clear\r')}
              title="清屏"
            >
              clear
            </button>
          </div>
        )}
      </div>

      {/* 3. Collapsible In-Terminal Find Bar (⌘F) */}
      <CollapseRegion open={findOpen} className="mt-find-wrap">
        <div className="mt-find-bar">
          <div className="mt-find-input-box">
            <Search size={12} strokeWidth={1.6} color="var(--ink-muted)" />
            <input
              ref={findInputRef}
              className="mt-find-input"
              value={findQuery}
              onChange={(e) => {
                setFindQuery(e.target.value);
                setFindCursor(0);
              }}
              placeholder={`在「${focusedTab?.title ?? '终端'}」输出快照中查找…`}
              {...findIme.compositionProps}
              onKeyDown={(e) => {
                if (findIme.handleImeKeyDown(e)) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  stepFindMatch(e.shiftKey ? -1 : 1);
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  setFindOpen(false);
                }
              }}
              aria-label="终端输出搜索关键字"
            />
            {findQuery && (
              <span
                className={`mt-find-count ${findMatches.length > 0 ? 'has-matches' : 'no-matches'}`}
              >
                {findMatches.length > 0 ? `${findCursor + 1} / ${findMatches.length}` : '无匹配'}
              </span>
            )}
          </div>

          <button
            type="button"
            className={`mt-tool-btn icon-only ${findCaseSensitive ? 'active' : ''}`}
            aria-pressed={findCaseSensitive}
            onClick={() => setFindCaseSensitive((v) => !v)}
            title="区分大小写"
          >
            <span style={{ fontFamily: 'var(--font-mono)', fontSize: 11, fontWeight: 600 }}>Aa</span>
          </button>

          <button
            type="button"
            className="mt-tool-btn icon-only"
            disabled={findMatches.length === 0}
            onClick={() => stepFindMatch(-1)}
            title="上一个匹配 (⇧↵)"
            aria-label="上一个匹配"
          >
            <ChevronUp size={13} strokeWidth={1.8} />
          </button>

          <button
            type="button"
            className="mt-tool-btn icon-only"
            disabled={findMatches.length === 0}
            onClick={() => stepFindMatch(1)}
            title="下一个匹配 (↵)"
            aria-label="下一个匹配"
          >
            <ChevronDown size={13} strokeWidth={1.8} />
          </button>

          <button
            type="button"
            className="mt-tool-btn icon-only"
            onClick={() => setFindOpen(false)}
            title="关闭查找 (Esc)"
            aria-label="关闭查找"
          >
            <X size={13} strokeWidth={1.8} />
          </button>
        </div>

        {activeMatch && (
          <div className="mt-find-preview">
            <span className="mt-find-line-no">L{activeMatch.lineNumber}</span>
            <span className="mt-find-line-text" title={activeMatch.lineText}>
              {renderMatchPreviewText(activeMatch)}
            </span>
            <button
              type="button"
              className="mt-quick-chip"
              onClick={() => handleSendToChat(activeMatch.lineText)}
              title="将此匹配行发送到对话"
            >
              发送到对话
            </button>
          </div>
        )}
      </CollapseRegion>

      {/* 4. Clickable file:line Error-Link Bar (appears quietly only when links exist) */}
      {errorLinks.length > 0 && (
        <div className="mt-error-bar" aria-label="终端输出文件定位链接">
          <span className="mt-error-bar-label">
            <CircleAlert size={12} strokeWidth={1.7} />
            <span>定位</span>
          </span>
          <div className="mt-error-links">
            {errorLinks.map((link) => (
              <button
                key={link.id}
                type="button"
                className={`mt-error-pill sev-${link.severity}`}
                onClick={() => handleOpenErrorLink(link)}
                title={`${link.pathWithLine}\n${link.excerpt}`}
              >
                <FileCode size={11} strokeWidth={1.7} />
                <span>{link.displayLabel}</span>
              </button>
            ))}
          </div>
        </div>
      )}

      {/* 5. Single or Side-by-Side Split Terminal Panes */}
      <div className={`mt-panes ${visibleSecondaryId ? 'split' : ''}`}>
        {state.tabs.map((tab) => {
          const isPrimary = tab.id === state.primaryTabId;
          const isSecondary = tab.id === visibleSecondaryId;
          const isVisible = isPrimary || isSecondary;
          const paneRole: 'primary' | 'secondary' = isSecondary ? 'secondary' : 'primary';
          const isFocused = isVisible && tab.id === focusedTabId;
          const sessionKey = makeSessionKey(threadId, tab.id);

          return (
            <div
              key={tab.id}
              className={`mt-pane ${isVisible ? '' : 'hidden-pane'} ${isFocused ? 'focused' : ''}`}
              style={
                visibleSecondaryId
                  ? { order: isPrimary ? 1 : isSecondary ? 2 : 3 }
                  : undefined
              }
              onMouseDown={() => {
                if (isVisible && state.focusedPane !== paneRole) {
                  setState((prev) => ({ ...prev, focusedPane: paneRole }));
                }
              }}
            >
              {visibleSecondaryId && (
                <div className="mt-pane-head">
                  <div className="mt-pane-head-left">
                    <span
                      className={`mt-tab-dot ${
                        tab.running
                          ? 'running'
                          : tab.exitedCode !== null
                            ? tab.exitedCode === 0
                              ? 'exited'
                              : 'exited-err'
                            : ''
                      }`}
                    />
                    <span className="mt-pane-title">{tab.title}</span>
                    <span className="mt-pane-status">
                      {isPrimary ? '左窗格' : '右窗格'}
                    </span>
                    {tab.exitedCode !== null && (
                      <span className="mt-pane-status exited">exit {tab.exitedCode}</span>
                    )}
                  </div>
                  <button
                    type="button"
                    className="mt-tab-action"
                    onClick={(e) => handleCloseTab(tab.id, e)}
                    title={`关闭 ${tab.title}`}
                    aria-label={`关闭 ${tab.title}`}
                  >
                    <X size={11} strokeWidth={1.8} />
                  </button>
                </div>
              )}

              <div className="mt-pane-body">
                {!tab.mounted ? (
                  <div className="mt-pane-standby">
                    <Terminal size={24} strokeWidth={1.6} color="var(--ink-secondary)" />
                    <div className="mt-pane-standby-title">{tab.title}（按需休眠）</div>
                    <div className="mt-pane-standby-sub">{tab.cwd || cwd || '默认工作目录'}</div>
                    <button
                      type="button"
                      className="btn primary sm"
                      onClick={() => handleStartTab(tab.id)}
                    >
                      <Play size={13} strokeWidth={1.7} />
                      <span>启动本地 Shell</span>
                    </button>
                  </div>
                ) : (
                  <>
                    <XtermTerminal
                      key={`${sessionKey}#${tab.restartNonce}`}
                      sessionKey={sessionKey}
                      theme={theme}
                      active={active && isVisible && isFocused}
                      onReady={(dims) => {
                        void attachSession(sessionKey, tab.cwd || cwd, dims.cols, dims.rows);
                      }}
                      onExit={(exitCode) => {
                        setState((prev) => ({
                          ...prev,
                          tabs: prev.tabs.map((t) =>
                            t.id === tab.id
                              ? { ...t, running: false, exitedCode: exitCode ?? 0 }
                              : t,
                          ),
                        }));
                      }}
                    />
                    {!tab.running && tab.exitedCode !== null && (
                      <div className="mt-pane-restart-bar">
                        <span>终端进程已退出（code {tab.exitedCode}）</span>
                        <button
                          type="button"
                          className="btn secondary xs"
                          onClick={() => handleStartTab(tab.id)}
                        >
                          <RotateCw size={11} strokeWidth={1.7} />
                          <span>重新启动</span>
                        </button>
                      </div>
                    )}
                  </>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

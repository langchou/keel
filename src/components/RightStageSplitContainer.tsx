import React, {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import {
  PanelBottomClose,
  PanelBottomOpen,
  RotateCcw,
  Terminal,
  X,
} from 'kubai-icons-react/line';
import { isExtensionStageTab, type BuiltinStageTab, type StageTab } from '../types/ipc';
import '../styles/orca-inbox-split.css';

export const DEFAULT_RIGHT_STAGE_SPLIT_RATIO = 0.6;
export const MIN_RIGHT_STAGE_SPLIT_RATIO = 0.2;
export const MAX_RIGHT_STAGE_SPLIT_RATIO = 0.8;

const SESSION_STORAGE_KEY = 'keel.rightStage.threadMemory.v1';
const MAX_LRU_ENTRIES = 120;

export const VALID_STAGE_TABS: ReadonlySet<BuiltinStageTab> = new Set<BuiltinStageTab>([
  'todo',
  'review',
  'file',
  'artifact',
  'subthread',
  'swarm',
  'sidechat',
  'pty',
  'remote',
  'selfmod',
]);

export function isValidStageTab(tab: unknown): tab is StageTab {
  return (
    typeof tab === 'string' &&
    (VALID_STAGE_TABS.has(tab as BuiltinStageTab) || isExtensionStageTab(tab))
  );
}

export interface RightStageThreadLayoutState {
  activeTab: StageTab;
  splitTerminalOpen: boolean;
  /** Primary (top) pane ratio clamped in [0.2, 0.8], default 0.6 (60/40) */
  splitRatio: number;
  activeFilePath: string | null;
}

export interface RightStageThreadMemoryHandle {
  state: RightStageThreadLayoutState;
  activeTab: StageTab;
  splitTerminalOpen: boolean;
  splitRatio: number;
  activeFilePath: string | null;
  updateLayout: (
    patch:
      | Partial<RightStageThreadLayoutState>
      | ((prev: RightStageThreadLayoutState) => Partial<RightStageThreadLayoutState>),
  ) => void;
  setActiveTab: (tab: StageTab) => void;
  setSplitTerminalOpen: (open: boolean | ((prev: boolean) => boolean)) => void;
  toggleSplitTerminal: () => void;
  setSplitRatio: (ratio: number) => void;
  resetSplitRatio: () => void;
  setActiveFilePath: (path: string | null) => void;
  resetThreadLayout: () => void;
}

export function clampSplitRatio(
  ratio: number,
  min = MIN_RIGHT_STAGE_SPLIT_RATIO,
  max = MAX_RIGHT_STAGE_SPLIT_RATIO,
): number {
  if (!Number.isFinite(ratio)) return DEFAULT_RIGHT_STAGE_SPLIT_RATIO;
  const lo = Math.max(0.1, Math.min(0.49, min));
  const hi = Math.min(0.9, Math.max(0.51, max));
  const clamped = Math.max(lo, Math.min(hi, ratio));
  return Math.round(clamped * 10000) / 10000;
}

function sanitizeLayoutState(
  raw: Partial<RightStageThreadLayoutState> | null | undefined,
  fallback: RightStageThreadLayoutState,
): RightStageThreadLayoutState {
  const tabCandidate = raw?.activeTab;
  const activeTab: StageTab = isValidStageTab(tabCandidate)
    ? tabCandidate
    : fallback.activeTab;

  const splitTerminalOpen =
    typeof raw?.splitTerminalOpen === 'boolean'
      ? raw.splitTerminalOpen
      : fallback.splitTerminalOpen;

  const splitRatio =
    typeof raw?.splitRatio === 'number' && Number.isFinite(raw.splitRatio)
      ? clampSplitRatio(raw.splitRatio)
      : fallback.splitRatio;

  const activeFilePath =
    raw?.activeFilePath === null
      ? null
      : typeof raw?.activeFilePath === 'string'
      ? raw.activeFilePath
      : fallback.activeFilePath;

  return {
    activeTab,
    splitTerminalOpen,
    splitRatio,
    activeFilePath,
  };
}

const BASE_DEFAULT_LAYOUT: RightStageThreadLayoutState = Object.freeze({
  activeTab: 'review',
  splitTerminalOpen: false,
  splitRatio: DEFAULT_RIGHT_STAGE_SPLIT_RATIO,
  activeFilePath: null,
});

/* ── Module-level LRU store backed by sessionStorage ── */
const threadMemoryLru = new Map<string, RightStageThreadLayoutState>();
const storeListeners = new Set<() => void>();
let hydratedFromSession = false;

function notifyStoreListeners(): void {
  for (const listener of storeListeners) {
    listener();
  }
}

function subscribeThreadMemory(listener: () => void): () => void {
  storeListeners.add(listener);
  return () => {
    storeListeners.delete(listener);
  };
}

function ensureHydrated(): void {
  if (hydratedFromSession) return;
  hydratedFromSession = true;
  if (typeof window === 'undefined' || !window.sessionStorage) return;
  try {
    const raw = window.sessionStorage.getItem(SESSION_STORAGE_KEY);
    if (!raw) return;
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return;
    for (const entry of parsed) {
      if (!Array.isArray(entry) || entry.length !== 2) continue;
      const [id, stateObj] = entry;
      if (typeof id !== 'string' || !id.trim()) continue;
      if (!stateObj || typeof stateObj !== 'object') continue;
      const clean = sanitizeLayoutState(
        stateObj as Partial<RightStageThreadLayoutState>,
        BASE_DEFAULT_LAYOUT,
      );
      threadMemoryLru.delete(id);
      threadMemoryLru.set(id, clean);
      while (threadMemoryLru.size > MAX_LRU_ENTRIES) {
        const oldestKey = threadMemoryLru.keys().next().value;
        if (oldestKey === undefined) break;
        threadMemoryLru.delete(oldestKey);
      }
    }
  } catch {
    // Ignore malformed or restricted sessionStorage
  }
}

function persistLruToSession(): void {
  if (typeof window === 'undefined' || !window.sessionStorage) return;
  try {
    const serialized = JSON.stringify(Array.from(threadMemoryLru.entries()));
    window.sessionStorage.setItem(SESSION_STORAGE_KEY, serialized);
  } catch {
    // Ignore quota or private-mode errors
  }
}

function touchLruEntry(threadId: string): void {
  const existing = threadMemoryLru.get(threadId);
  if (!existing) return;
  threadMemoryLru.delete(threadId);
  threadMemoryLru.set(threadId, existing);
}

function writeLruEntry(threadId: string, nextState: RightStageThreadLayoutState): void {
  ensureHydrated();
  threadMemoryLru.delete(threadId);
  threadMemoryLru.set(threadId, nextState);
  while (threadMemoryLru.size > MAX_LRU_ENTRIES) {
    const oldestKey = threadMemoryLru.keys().next().value;
    if (oldestKey === undefined) break;
    threadMemoryLru.delete(oldestKey);
  }
  persistLruToSession();
  notifyStoreListeners();
}

/**
 * Imperatively pre-seed a target thread's remembered RightStage tab before cross-thread
 * navigation (e.g. jumping from Global Todo Board to another thread's chat or subtask)
 * so per-thread memory restoration preserves the explicit navigation intent.
 */
export function setRightStageThreadMemoryActiveTab(
  threadId: string | null | undefined,
  tab: StageTab,
): void {
  const normalizedId = (threadId || '').trim();
  if (!normalizedId || !isValidStageTab(tab)) return;
  ensureHydrated();
  const base = threadMemoryLru.get(normalizedId) ?? BASE_DEFAULT_LAYOUT;
  if (base.activeTab === tab && threadMemoryLru.has(normalizedId)) return;
  writeLruEntry(normalizedId, { ...base, activeTab: tab });
}

function layoutsEqual(
  a: RightStageThreadLayoutState,
  b: RightStageThreadLayoutState,
): boolean {
  return (
    a.activeTab === b.activeTab &&
    a.splitTerminalOpen === b.splitTerminalOpen &&
    a.splitRatio === b.splitRatio &&
    a.activeFilePath === b.activeFilePath
  );
}

/**
 * Per-thread RightStage layout memory persisted in an in-memory LRU cache + `sessionStorage`.
 * Switching threads immediately restores each thread's exact tab, split-terminal state,
 * split ratio, and active file path without resetting or flashing.
 */
export function useRightStageThreadMemory(
  threadId: string | null | undefined,
  initialDefaults?: Partial<RightStageThreadLayoutState>,
): RightStageThreadMemoryHandle {
  const normalizedId = (threadId || '__default__').trim() || '__default__';

  const defaultTab = initialDefaults?.activeTab;
  const defaultSplitOpen = initialDefaults?.splitTerminalOpen;
  const defaultSplitRatio = initialDefaults?.splitRatio;
  const defaultFilePath = initialDefaults?.activeFilePath;

  const fallbackLayout = useMemo<RightStageThreadLayoutState>(
    () =>
      sanitizeLayoutState(
        {
          activeTab: defaultTab,
          splitTerminalOpen: defaultSplitOpen,
          splitRatio: defaultSplitRatio,
          activeFilePath: defaultFilePath,
        },
        BASE_DEFAULT_LAYOUT,
      ),
    [defaultTab, defaultSplitOpen, defaultSplitRatio, defaultFilePath],
  );

  const getSnapshot = useCallback((): RightStageThreadLayoutState => {
    ensureHydrated();
    return threadMemoryLru.get(normalizedId) ?? fallbackLayout;
  }, [normalizedId, fallbackLayout]);

  const state = useSyncExternalStore(subscribeThreadMemory, getSnapshot, getSnapshot);

  useEffect(() => {
    ensureHydrated();
    touchLruEntry(normalizedId);
  }, [normalizedId]);

  const updateLayout = useCallback(
    (
      patch:
        | Partial<RightStageThreadLayoutState>
        | ((prev: RightStageThreadLayoutState) => Partial<RightStageThreadLayoutState>),
    ) => {
      ensureHydrated();
      const prev = threadMemoryLru.get(normalizedId) ?? fallbackLayout;
      const resolvedPatch = typeof patch === 'function' ? patch(prev) : patch;
      const merged = sanitizeLayoutState({ ...prev, ...resolvedPatch }, prev);
      if (threadMemoryLru.has(normalizedId) && layoutsEqual(prev, merged)) {
        return;
      }
      writeLruEntry(normalizedId, merged);
    },
    [normalizedId, fallbackLayout],
  );

  const setActiveTab = useCallback(
    (tab: StageTab) => {
      updateLayout({ activeTab: tab });
    },
    [updateLayout],
  );

  const setSplitTerminalOpen = useCallback(
    (open: boolean | ((prev: boolean) => boolean)) => {
      updateLayout((prev) => ({
        splitTerminalOpen: typeof open === 'function' ? open(prev.splitTerminalOpen) : open,
      }));
    },
    [updateLayout],
  );

  const toggleSplitTerminal = useCallback(() => {
    updateLayout((prev) => ({ splitTerminalOpen: !prev.splitTerminalOpen }));
  }, [updateLayout]);

  const setSplitRatio = useCallback(
    (ratio: number) => {
      updateLayout({ splitRatio: clampSplitRatio(ratio) });
    },
    [updateLayout],
  );

  const resetSplitRatio = useCallback(() => {
    updateLayout({ splitRatio: DEFAULT_RIGHT_STAGE_SPLIT_RATIO });
  }, [updateLayout]);

  const setActiveFilePath = useCallback(
    (path: string | null) => {
      updateLayout({ activeFilePath: path });
    },
    [updateLayout],
  );

  const resetThreadLayout = useCallback(() => {
    writeLruEntry(normalizedId, fallbackLayout);
  }, [normalizedId, fallbackLayout]);

  return {
    state,
    activeTab: state.activeTab,
    splitTerminalOpen: state.splitTerminalOpen,
    splitRatio: state.splitRatio,
    activeFilePath: state.activeFilePath,
    updateLayout,
    setActiveTab,
    setSplitTerminalOpen,
    toggleSplitTerminal,
    setSplitRatio,
    resetSplitRatio,
    setActiveFilePath,
    resetThreadLayout,
  };
}

export interface RightStageSplitContainerProps {
  /** Primary top pane (Diff / Files / Swarm / Artifact) */
  primaryPane: React.ReactNode;
  /** Optional bottom pinned Terminal pane */
  terminalPane?: React.ReactNode;
  /** Whether the bottom split terminal pane is visible */
  splitOpen: boolean;
  /** Toggle callback wired to the compact「分屏终端」button and terminal close button */
  onToggleSplit: (nextOpen: boolean) => void;
  /** Controlled top pane ratio in [0.2, 0.8]; defaults to 0.6 (60/40) */
  splitRatio?: number;
  /** Fired whenever the ratio changes via pointer drag, keyboard resize, or double-click reset */
  onSplitRatioChange?: (nextRatio: number) => void;
  /** Ratio restored on double-click reset (default 0.6) */
  defaultRatio?: number;
  minRatio?: number;
  maxRatio?: number;
  /** Optional slot on the left side of the compact split header bar */
  headerLeft?: React.ReactNode;
  /** Optional extra controls rendered beside the「分屏终端」toggle */
  headerRightExtra?: React.ReactNode;
  /** Render the compact header bar containing「分屏终端」toggle (default true) */
  showHeaderBar?: boolean;
  /** Whether to render the「分屏终端」button inside the split header bar (default true; set false when mounted in stage-head) */
  showSplitToggleInHeader?: boolean;
  /** Label shown in the bottom terminal pane bar (default '终端') */
  terminalTitle?: string;
  /** Optional controls rendered on the right of the bottom terminal pane bar */
  terminalHeaderActions?: React.ReactNode;
  /** Keep terminal pane mounted while collapsed to preserve active PTY buffer */
  keepTerminalMounted?: boolean;
  className?: string;
}

function notifyViewportResize(): void {
  if (typeof window === 'undefined') return;
  requestAnimationFrame(() => {
    window.dispatchEvent(new Event('resize'));
  });
}

export function RightStageSplitContainer({
  primaryPane,
  terminalPane,
  splitOpen,
  onToggleSplit,
  splitRatio,
  onSplitRatioChange,
  defaultRatio = DEFAULT_RIGHT_STAGE_SPLIT_RATIO,
  minRatio = MIN_RIGHT_STAGE_SPLIT_RATIO,
  maxRatio = MAX_RIGHT_STAGE_SPLIT_RATIO,
  headerLeft,
  headerRightExtra,
  showHeaderBar = true,
  showSplitToggleInHeader = true,
  terminalTitle = '终端',
  terminalHeaderActions,
  keepTerminalMounted = false,
  className = '',
}: RightStageSplitContainerProps) {
  const safeDefaultRatio = clampSplitRatio(defaultRatio, minRatio, maxRatio);
  const [uncontrolledRatio, setUncontrolledRatio] = useState<number>(safeDefaultRatio);
  const [dragging, setDragging] = useState(false);
  const [liveDragRatio, setLiveDragRatio] = useState<number | null>(null);

  const rootRef = useRef<HTMLDivElement | null>(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const dividerRef = useRef<HTMLDivElement | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
    };
  }, []);

  const isRatioControlled = typeof splitRatio === 'number' && Number.isFinite(splitRatio);
  const committedRatio = clampSplitRatio(
    isRatioControlled ? splitRatio : uncontrolledRatio,
    minRatio,
    maxRatio,
  );
  const displayRatio = liveDragRatio ?? committedRatio;

  const commitRatio = useCallback(
    (nextRaw: number) => {
      const clamped = clampSplitRatio(nextRaw, minRatio, maxRatio);
      if (!isRatioControlled) {
        setUncontrolledRatio(clamped);
      }
      if (rootRef.current) {
        rootRef.current.style.setProperty('--ois-split-ratio', String(clamped));
      }
      onSplitRatioChange?.(clamped);
      notifyViewportResize();
    },
    [isRatioControlled, maxRatio, minRatio, onSplitRatioChange],
  );

  useEffect(() => {
    if (dragging) return;
    if (rootRef.current) {
      rootRef.current.style.setProperty('--ois-split-ratio', String(committedRatio));
    }
  }, [committedRatio, dragging]);

  useEffect(() => {
    notifyViewportResize();
  }, [splitOpen]);

  const handleResetRatio = useCallback(() => {
    setLiveDragRatio(null);
    commitRatio(safeDefaultRatio);
  }, [commitRatio, safeDefaultRatio]);

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !splitOpen) return;
    const root = rootRef.current;
    const body = bodyRef.current;
    const divider = dividerRef.current;
    if (!root || !body || !divider) return;

    e.preventDefault();
    divider.setPointerCapture(e.pointerId);
    root.setAttribute('data-resizing', 'true');
    setDragging(true);

    const bodyRect = body.getBoundingClientRect();
    const usableHeight = Math.max(1, bodyRect.height - 5);
    let rafId = 0;
    let latestRatio: number | null = null;

    const computeRatio = (clientY: number): number => {
      const offsetY = clientY - bodyRect.top;
      return clampSplitRatio(offsetY / usableHeight, minRatio, maxRatio);
    };

    const onMove = (ev: PointerEvent) => {
      latestRatio = computeRatio(ev.clientY);
      if (!rafId) {
        rafId = requestAnimationFrame(() => {
          rafId = 0;
          if (latestRatio !== null) {
            root.style.setProperty('--ois-split-ratio', String(latestRatio));
            setLiveDragRatio(latestRatio);
          }
        });
      }
    };

    const cleanupListeners = (pointerId?: number) => {
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      if (pointerId !== undefined && divider.hasPointerCapture(pointerId)) {
        try {
          divider.releasePointerCapture(pointerId);
        } catch {
          // Ignore capture release errors on unmount
        }
      }
      divider.removeEventListener('pointermove', onMove);
      divider.removeEventListener('pointerup', finish);
      divider.removeEventListener('pointercancel', finish);
      root.removeAttribute('data-resizing');
      dragCleanupRef.current = null;
    };

    const finish = (ev: PointerEvent) => {
      cleanupListeners(ev.pointerId);
      setDragging(false);
      setLiveDragRatio(null);

      if (latestRatio !== null) {
        commitRatio(latestRatio);
      }
    };

    dragCleanupRef.current = () => cleanupListeners(e.pointerId);
    divider.addEventListener('pointermove', onMove);
    divider.addEventListener('pointerup', finish);
    divider.addEventListener('pointercancel', finish);
  };

  const handleSplitterKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!splitOpen) return;
    const step = e.shiftKey ? 0.01 : 0.04;
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      commitRatio(committedRatio - step);
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      commitRatio(committedRatio + step);
    } else if (e.key === 'Home') {
      e.preventDefault();
      commitRatio(minRatio);
    } else if (e.key === 'End') {
      e.preventDefault();
      commitRatio(maxRatio);
    } else if (e.key === 'Enter' || e.key === ' ' || e.key === '0') {
      e.preventDefault();
      handleResetRatio();
    }
  };

  const topPct = Math.round(displayRatio * 100);
  const bottomPct = 100 - topPct;
  const isNonDefaultRatio = Math.abs(displayRatio - safeDefaultRatio) >= 0.015;
  const shouldRenderTerminal = splitOpen || keepTerminalMounted;

  return (
    <div
      ref={rootRef}
      className={`ois-split-root ${splitOpen ? 'is-split-open' : ''} ${className}`.trim()}
      style={{ '--ois-split-ratio': String(displayRatio) } as React.CSSProperties}
    >
      {showHeaderBar && (
        <div className="ois-split-header">
          <div className="ois-split-header-left">{headerLeft}</div>
          <div className="ois-split-header-right">
            {headerRightExtra}
            {showSplitToggleInHeader && (
              <button
                type="button"
                className={`ois-split-toggle-btn ${splitOpen ? 'is-active' : ''}`.trim()}
                aria-pressed={splitOpen}
                title={splitOpen ? '收起底部分屏终端' : '在下方固定打开分屏终端'}
                onClick={() => onToggleSplit(!splitOpen)}
              >
                {splitOpen ? (
                  <PanelBottomClose size={13} strokeWidth={1.7} trigger="none" />
                ) : (
                  <PanelBottomOpen size={13} strokeWidth={1.7} trigger="none" />
                )}
                <span>分屏终端</span>
              </button>
            )}
          </div>
        </div>
      )}

      <div ref={bodyRef} className="ois-split-body">
        <div className="ois-split-primary">{primaryPane}</div>

        {splitOpen && (
          <div
            ref={dividerRef}
            role="separator"
            tabIndex={0}
            aria-orientation="horizontal"
            aria-label="调节主视图与分屏终端高度比例"
            aria-valuemin={Math.round(minRatio * 100)}
            aria-valuemax={Math.round(maxRatio * 100)}
            aria-valuenow={topPct}
            aria-valuetext={`主视图 ${topPct}% / 终端 ${bottomPct}%`}
            title="拖拽调节高度比例 · 双击复位 60/40 · 支持方向键 ↑↓ 微调"
            className={`ois-split-divider ${dragging ? 'is-dragging' : ''}`.trim()}
            onPointerDown={handlePointerDown}
            onDoubleClick={handleResetRatio}
            onKeyDown={handleSplitterKeyDown}
          >
            <span className="ois-split-divider-line" aria-hidden="true" />
            <span className="ois-split-divider-grip" aria-hidden="true" />
          </div>
        )}

        {shouldRenderTerminal && (
          <section
            aria-label={terminalTitle}
            aria-hidden={!splitOpen}
            className={`ois-split-terminal ${!splitOpen ? 'is-hidden' : ''}`.trim()}
          >
            <div className="ois-split-terminal-bar">
              <div className="ois-split-terminal-title">
                <Terminal size={12} strokeWidth={1.75} trigger="none" />
                <span>{terminalTitle}</span>
                <span className="ois-split-ratio-pill">
                  {topPct}/{bottomPct}
                </span>
              </div>
              <div className="ois-split-terminal-actions">
                {terminalHeaderActions}
                {isNonDefaultRatio && (
                  <button
                    type="button"
                    className="ois-icon-btn"
                    aria-label="复位分屏比例为 60/40"
                    title="复位 60/40"
                    onClick={handleResetRatio}
                  >
                    <RotateCcw size={12} strokeWidth={1.7} trigger="none" />
                  </button>
                )}
                <button
                  type="button"
                  className="ois-icon-btn"
                  aria-label="关闭分屏终端"
                  title="收起分屏终端"
                  onClick={() => onToggleSplit(false)}
                >
                  <X size={12} strokeWidth={1.75} trigger="none" />
                </button>
              </div>
            </div>
            <div className="ois-split-terminal-body">
              {terminalPane ?? (
                <div className="ois-state-box">
                  <Terminal size={18} strokeWidth={1.5} trigger="none" />
                  <span>分屏终端已就绪</span>
                </div>
              )}
            </div>
          </section>
        )}
      </div>
    </div>
  );
}

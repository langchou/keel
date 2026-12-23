import React, {
  createContext,
  forwardRef,
  useCallback,
  useContext,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  CircleAlert,
  FileCode,
  LoaderCircle,
  Search,
  Terminal,
  Waypoints,
  Wrench,
} from 'lucide-react';
import type { StreamItem } from '../types/ipc';
import { isLegacyEmptyTurnPlaceholder } from '../lib/assistantSanitize';
import {
  computePrefixOffsets,
  computeScrollAnchorDelta,
  computeVisibleRange,
  measureRowBoxHeight,
  shouldInvalidateWidthCache,
  shouldRemeasureRow,
} from '../lib/virtualStreamLayout';
import { CollapseRegion } from './motion/CollapseRegion';
import { SelectionCiteToolbar } from './SelectionCiteToolbar';
import '../styles/resilience-perf-orca.css';

/* ============================================================================
   Constants & External Follow-Lock Store (Zero Top-Level Re-renders on Scroll)
   ============================================================================ */

export const DEFAULT_VIRTUALIZE_THRESHOLD = 40;
export const DEFAULT_OVERSCAN = 6;
export const DEFAULT_ESTIMATED_ITEM_HEIGHT = 164;
export const DEFAULT_ROW_GAP = 24;
export const DEFAULT_NEAR_BOTTOM_THRESHOLD = 96;
export const DEFAULT_TOOL_LOG_VISIBLE_COUNT = 12;
export const NEW_TURN_TOP_ANCHOR_OFFSET_PX = 24;

export const SMOOTH_SCROLL_GUARD_MS = 1200;

export interface ExternalFollowLockState {
  pinned: boolean;
  /** True while a `VirtualizedStreamList` owns the scroll listener on this container. */
  hasScrollController: boolean;
  /** Target scrollTop of an active smooth programmatic scroll (`null` when idle). */
  smoothTargetTop: number | null;
  /** True when the active smooth scroll is targeting the bottom (dynamic scrollHeight allowed). */
  smoothToBottom: boolean;
  /** Direction of active smooth scroll (`1` downward, `-1` upward, `0` idle). */
  smoothDirection: -1 | 0 | 1;
  /** Deadline timestamp after which an unfinished smooth scroll guard expires. */
  smoothUntilMs: number;
  /** Last observed scrollTop during programmatic tracking (for detecting counter-scroll). */
  lastObservedTop: number;
  /** Last instant (non-smooth) programmatic scrollTop written directly. */
  lastInstantTop: number;
  topAnchorKey: string | null;
  topAnchorTargetTop: number;
  /** Grace deadline (ms) preventing followSignal from clearing a freshly armed top-anchor before LiveStreamView mounts. */
  topAnchorGraceUntilMs: number;
  /** Active height of `.vsl-growth-spacer` in px (`0` when inactive). */
  growthSpacerPx: number;
}

const externalFollowLocks = new WeakMap<HTMLElement, ExternalFollowLockState>();

export function getExternalFollowLock(el: HTMLElement | null): ExternalFollowLockState | null {
  if (!el) return null;
  let state = externalFollowLocks.get(el);
  if (!state) {
    state = {
      pinned: true,
      hasScrollController: false,
      smoothTargetTop: null,
      smoothToBottom: false,
      smoothDirection: 0,
      smoothUntilMs: 0,
      lastObservedTop: -1,
      lastInstantTop: -1,
      topAnchorKey: null,
      topAnchorTargetTop: 0,
      topAnchorGraceUntilMs: 0,
      growthSpacerPx: 0,
    };
    externalFollowLocks.set(el, state);
  }
  return state;
}

export function isExternalFollowPinned(el: HTMLElement | null): boolean {
  const state = getExternalFollowLock(el);
  return state ? state.pinned : true;
}

export function setExternalFollowPinned(el: HTMLElement | null, pinned: boolean): void {
  const state = getExternalFollowLock(el);
  if (!state) return;
  state.pinned = pinned;
  if (!pinned) {
    state.smoothTargetTop = null;
    state.smoothToBottom = false;
    state.smoothDirection = 0;
    state.smoothUntilMs = 0;
    state.lastInstantTop = -1;
    state.topAnchorKey = null;
    state.topAnchorTargetTop = 0;
    state.topAnchorGraceUntilMs = 0;
    if (el && typeof el.scrollTop === 'number') {
      state.lastObservedTop = Math.max(state.lastObservedTop, el.scrollTop);
    }
  }
}

export function beginSmoothProgrammaticScroll(
  state: ExternalFollowLockState,
  currentScrollTop: number,
  targetTop: number,
  nowMs = Date.now(),
  toBottom = false,
): void {
  state.pinned = true;
  state.lastInstantTop = -1;
  state.lastObservedTop = currentScrollTop;
  state.smoothToBottom = toBottom;
  if (Math.abs(targetTop - currentScrollTop) <= 2) {
    state.smoothTargetTop = null;
    state.smoothToBottom = false;
    state.smoothDirection = 0;
    state.smoothUntilMs = 0;
    state.lastInstantTop = targetTop;
    return;
  }
  state.smoothTargetTop = targetTop;
  state.smoothDirection = targetTop > currentScrollTop ? 1 : -1;
  state.smoothUntilMs = nowMs + SMOOTH_SCROLL_GUARD_MS;
}

/**
 * Pure directional evaluator for `scroll` events against the external follow-lock:
 * - Never mistakes intermediate frames of a downward smooth scroll (`smoothDirection === 1`)
 *   for user upward counter-scrolling.
 * - For smooth bottom scrolls (`smoothToBottom`), tolerates dynamic row height growth mid-flight
 *   so passing the stale pre-measurement `maxTop` never triggers a spurious unstick.
 * - Immediately unsticks if the user reverses direction (`nextTop < lastObservedTop - 4`)
 *   or scrolls above an instant-pinned scrollTop.
 * - Deducts `growthSpacerPx` from scrollHeight when checking bottom proximity.
 */
export function evaluateScrollFollowState(params: {
  lock: ExternalFollowLockState;
  nextTop: number;
  scrollHeight: number;
  clientHeight: number;
  nearBottomThreshold: number;
  nowMs?: number;
}): 'keep_pinned' | 'arrived_pinned' | 'unstick' {
  const { lock, nextTop, scrollHeight, clientHeight, nearBottomThreshold } = params;
  const nowMs = params.nowMs ?? Date.now();
  const wasPinned = lock.pinned;
  const prevObservedTop = lock.lastObservedTop;
  const effectiveScrollHeight = Math.max(0, scrollHeight - lock.growthSpacerPx);

  if (lock.smoothTargetTop !== null) {
    const distToBottom = effectiveScrollHeight - nextTop - clientHeight;
    const arrived = lock.smoothToBottom
      ? distToBottom <= nearBottomThreshold
      : Math.abs(nextTop - lock.smoothTargetTop) <= 4;
    if (arrived) {
      lock.smoothTargetTop = null;
      lock.smoothToBottom = false;
      lock.smoothDirection = 0;
      lock.smoothUntilMs = 0;
      lock.lastInstantTop = nextTop;
      lock.lastObservedTop = nextTop;
      lock.pinned = true;
      return 'arrived_pinned';
    }
    if (nowMs <= lock.smoothUntilMs) {
      if (lock.smoothDirection === 1) {
        if (lock.lastObservedTop >= 0 && nextTop < lock.lastObservedTop - 4) {
          lock.smoothTargetTop = null;
          lock.smoothToBottom = false;
          lock.smoothDirection = 0;
          lock.smoothUntilMs = 0;
          lock.lastInstantTop = -1;
          lock.lastObservedTop = nextTop;
          lock.topAnchorKey = null;
          lock.topAnchorGraceUntilMs = 0;
          lock.pinned = false;
          return 'unstick';
        }
        lock.lastObservedTop = Math.max(lock.lastObservedTop, nextTop);
        return 'keep_pinned';
      }
      if (lock.smoothDirection === -1) {
        lock.lastObservedTop = nextTop;
        return 'keep_pinned';
      }
    }
    // Smooth scroll expired: clear guard and fall through to standard bottom check
    lock.smoothTargetTop = null;
    lock.smoothToBottom = false;
    lock.smoothDirection = 0;
    lock.smoothUntilMs = 0;
  }

  const actualMaxTop = Math.max(0, scrollHeight - clientHeight);
  const pinnedBaseline = Math.max(lock.lastInstantTop, prevObservedTop);
  if (lock.pinned && pinnedBaseline >= 0) {
    const expectedTop = Math.min(pinnedBaseline, actualMaxTop);
    if (nextTop < expectedTop - 4) {
      lock.lastInstantTop = -1;
      lock.lastObservedTop = nextTop;
      lock.topAnchorKey = null;
      lock.topAnchorGraceUntilMs = 0;
      lock.pinned = false;
      return 'unstick';
    }
    if (lock.lastInstantTop > actualMaxTop) {
      lock.lastInstantTop = nextTop;
    }
  }

  lock.lastObservedTop = nextTop;

  if (lock.topAnchorKey && lock.pinned) {
    return 'keep_pinned';
  }

  const dist = effectiveScrollHeight - nextTop - clientHeight;
  if (dist <= nearBottomThreshold) {
    // Only re-pin when already pinned OR the user actively scrolled downward toward the bottom.
    // Prevents upward wheel flicks, continuous upward scrollbar drags, or post-unstick spacer
    // shrink clamps inside `nearBottomThreshold` from snapping back to `pinned = true`.
    if (wasPinned || (prevObservedTop >= 0 && nextTop > prevObservedTop)) {
      lock.pinned = true;
      return 'arrived_pinned';
    }
    lock.pinned = false;
    return 'unstick';
  }
  lock.pinned = false;
  return 'unstick';
}

export function recordProgrammaticScrollTop(el: HTMLElement | null, top: number): void {
  const state = getExternalFollowLock(el);
  if (!state) return;
  state.smoothTargetTop = null;
  state.smoothToBottom = false;
  state.smoothDirection = 0;
  state.smoothUntilMs = 0;
  state.lastInstantTop = top;
  state.lastObservedTop = top;
}

export function clearExternalGrowthSpacer(el: HTMLElement | null): void {
  const state = getExternalFollowLock(el);
  if (state) {
    state.growthSpacerPx = 0;
    state.topAnchorKey = null;
    state.topAnchorTargetTop = 0;
    state.topAnchorGraceUntilMs = 0;
    if (!state.smoothToBottom) {
      state.smoothTargetTop = null;
      state.smoothDirection = 0;
      state.smoothUntilMs = 0;
    }
  }
  if (!el) return;
  const spacer = el.querySelector<HTMLElement>('.vsl-growth-spacer');
  if (spacer) {
    spacer.style.height = '0px';
    spacer.dataset.active = 'false';
  }
  if (state && state.pinned) {
    const clampedTop = Math.max(0, el.scrollHeight - el.clientHeight);
    if (state.lastInstantTop > clampedTop) {
      state.lastInstantTop = el.scrollTop;
    }
    if (state.lastObservedTop > clampedTop) {
      state.lastObservedTop = el.scrollTop;
    }
  }
}

export function hasActiveTopAnchor(el: HTMLElement | null): boolean {
  const state = getExternalFollowLock(el);
  return Boolean(state?.topAnchorKey);
}

/* ============================================================================
   Row Grouping Context (Zero-Prop-Churn Adjacent Bubble & Agent Head Control)
   ============================================================================ */

export const STREAM_ROW_FLAG_PREV_SAME_USER = 1 << 0;
export const STREAM_ROW_FLAG_NEXT_SAME_USER = 1 << 1;
export const STREAM_ROW_FLAG_OMIT_AGENT_HEAD = 1 << 2;
export const STREAM_ROW_FLAG_MULTI_SEAT_GROUP = 1 << 3;

const StreamRowMetaContext = createContext<number>(0);

export function useStreamRowMeta(): number {
  return useContext(StreamRowMetaContext);
}

/**
 * Provides the active scroll container ref owned by an enclosing `<VirtualizedStreamList />`.
 * Descendants like `<LiveStreamView />` check this context synchronously during render/effects
 * to distinguish main-feed hosting from standalone mounts (e.g. `ChildThreadStagePanel`) without
 * relying on `useLayoutEffect` ref-attachment ordering in React 19 production builds.
 */
const StreamScrollControllerContext = createContext<React.RefObject<HTMLElement | null> | null>(
  null,
);

export function useStreamScrollControllerRef(): React.RefObject<HTMLElement | null> | null {
  return useContext(StreamScrollControllerContext);
}

/**
 * Compute compact per-row grouping bitmasks in O(N) so consecutive user bubbles tighten
 * inner corners (`6px`) & gap (`4px`) and 1v1 single-engine/single-Bot replies omit
 * redundant `.msg-agent-head` headers while preserving headers on engine switch or group chat.
 */
export function computeStreamRowGroupingFlags<T extends { id: string }>(
  items: readonly T[],
): number[] {
  const len = items.length;
  const flags = new Array<number>(len).fill(0);
  if (len === 0) return flags;

  // Detect multi-seat group chat: >=2 distinct named authors (e.g. `@chief` + `@prd`)
  // or consecutive different seats with explicit author/badge metadata.
  // A plain 1v1 engine switch (no distinct named authors) stays 1v1 so consecutive
  // replies from the new engine still omit redundant headers.
  const distinctNamedAuthors = new Set<string>();
  let consecutiveDifferentNamedSeats = false;
  let lastNamedSeatKey: string | null = null;
  let sawUserBetween = true;

  for (let i = 0; i < len; i += 1) {
    const cur = items[i] as unknown as Partial<StreamItem>;
    if (!cur || typeof cur.type !== 'string') continue;
    if (cur.type === 'user') {
      sawUserBetween = true;
      continue;
    }
    if (cur.type === 'assistant') {
      const authorNorm = (cur.author ?? '').trim();
      const badgeNorm = (cur.badge ?? '').trim();
      if (authorNorm) {
        distinctNamedAuthors.add(authorNorm);
      }
      const hasSeatIdentity = Boolean(authorNorm || badgeNorm);
      const seatKey = hasSeatIdentity ? `${cur.engine ?? ''}|${authorNorm}|${badgeNorm}` : null;
      if (
        !sawUserBetween &&
        seatKey !== null &&
        lastNamedSeatKey !== null &&
        lastNamedSeatKey !== seatKey
      ) {
        consecutiveDifferentNamedSeats = true;
      }
      lastNamedSeatKey = seatKey;
      sawUserBetween = false;
    }
  }

  const isMultiSeatGroup = consecutiveDifferentNamedSeats || distinctNamedAuthors.size >= 2;

  let prevAssistant: { engine?: string; author?: string; badge?: string } | null = null;

  for (let i = 0; i < len; i += 1) {
    const cur = items[i] as unknown as Partial<StreamItem>;
    if (!cur || typeof cur.type !== 'string') continue;
    let f = isMultiSeatGroup ? STREAM_ROW_FLAG_MULTI_SEAT_GROUP : 0;

    if (cur.type === 'user') {
      const prev = i > 0 ? (items[i - 1] as unknown as Partial<StreamItem>) : null;
      const next = i + 1 < len ? (items[i + 1] as unknown as Partial<StreamItem>) : null;
      if (prev?.type === 'user') {
        f |= STREAM_ROW_FLAG_PREV_SAME_USER;
      }
      if (next?.type === 'user') {
        f |= STREAM_ROW_FLAG_NEXT_SAME_USER;
      }
    } else if (cur.type === 'deliverable') {
      // Deliverable card renders its own `Keel` header; reset prevAssistant so the next
      // assistant turn displays its author head instead of visually merging under Keel.
      prevAssistant = null;
    } else if (cur.type === 'assistant') {
      if (!isMultiSeatGroup && prevAssistant !== null) {
        const sameEngine = (prevAssistant.engine ?? '') === (cur.engine ?? '');
        const sameAuthor = (prevAssistant.author ?? '') === (cur.author ?? '');
        const sameBadge = (prevAssistant.badge ?? '') === (cur.badge ?? '');
        if (sameEngine && sameAuthor && sameBadge) {
          f |= STREAM_ROW_FLAG_OMIT_AGENT_HEAD;
        }
      }
      prevAssistant = {
        engine: cur.engine,
        author: cur.author,
        badge: cur.badge,
      };
    }

    flags[i] = f;
  }

  return flags;
}

function prefersReducedMotion(): boolean {
  if (typeof document !== 'undefined' && document.documentElement.dataset.reducedMotion === 'true') {
    return true;
  }
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  }
  return false;
}

/* ============================================================================
   Types & Imperative Handle
   ============================================================================ */

export interface VirtualizedScrollToIndexOptions {
  align?: 'start' | 'center' | 'end' | 'auto';
  behavior?: ScrollBehavior;
}

export interface VirtualizedStreamListHandle {
  scrollToIndex: (index: number, options?: VirtualizedScrollToIndexOptions) => void;
  scrollToBottom: (behavior?: ScrollBehavior) => void;
  isNearBottom: () => boolean;
}

export interface VirtualizedStreamListProps<T extends { id: string } = StreamItem> {
  items: readonly T[];
  renderItem: (item: T, index: number) => React.ReactNode;
  /** Stable key extractor (defaults to `item.id`) */
  getItemKey?: (item: T, index: number) => string;
  /** External scroll container ref (e.g. `feedRef` in App.tsx). If omitted, renders its own scroll container. */
  scrollContainerRef?: React.RefObject<HTMLDivElement | null>;
  /** Switch to dynamic virtualization only when `items.length > virtualizeThreshold` (default 40). */
  virtualizeThreshold?: number;
  /** Number of extra items rendered above and below the viewport (default 6). */
  overscan?: number;
  /** Fallback estimated row height in px before ResizeObserver measures (default 164). */
  estimatedItemHeight?: number;
  /** Optional per-item height estimator before measurement */
  estimateItemHeight?: (item: T, index: number) => number;
  /** Vertical gap between rows in px (default 24, matching Keel `.feed-inner`) */
  rowGap?: number;
  /** Distance from scroll bottom considered "near bottom" for sticky follow (default 96px) */
  nearBottomThreshold?: number;
  /** Automatically stick to bottom when tail items append while user is near bottom (default true) */
  autoFollow?: boolean;
  /** Optional changing key (e.g. live stream text length or threadId) that triggers sticky follow when near bottom */
  followSignal?: string | number;
  /** Optional scope identifier (e.g. threadId) that resets measured height cache when switching conversations */
  cacheScopeKey?: string;
  /** Whether older paginated history items can be loaded */
  hasMore?: boolean;
  /** Count of older messages to display on the top button (「加载更早 N 条消息」) */
  olderCount?: number;
  /** Loading state for the top older-messages button */
  loadingOlder?: boolean;
  /** Callback when user clicks the top load-older button */
  onLoadOlder?: () => void | Promise<void>;
  /** Fired whenever near-bottom status toggles */
  onNearBottomChange?: (nearBottom: boolean) => void;
  /** Optional header rendered above the message stream (e.g., empty state or handoff capsule) */
  header?: React.ReactNode;
  /** Optional footer rendered beneath the message stream (e.g., LiveStreamView, TurnErrorBanner, queued messages) */
  footer?: React.ReactNode;
  className?: string;
  innerClassName?: string;
}

/* ============================================================================
   Height Estimation & Binary Search Helpers
   ============================================================================ */

function defaultEstimateItemHeight<T extends { id: string }>(
  item: T,
  fallback: number,
): number {
  const maybeStream = item as unknown as Partial<StreamItem>;
  if (!maybeStream || typeof maybeStream.type !== 'string') {
    return fallback;
  }
  switch (maybeStream.type) {
    case 'user': {
      const len = maybeStream.text?.length ?? 0;
      const lines = Math.max(1, Math.ceil(len / 56));
      return Math.min(360, 56 + lines * 22);
    }
    case 'assistant': {
      const rawText = maybeStream.text ?? '';
      const textLen =
        !rawText || isLegacyEmptyTurnPlaceholder(rawText) ? 0 : rawText.length;
      const thoughtBonus = maybeStream.thought?.trim() ? 34 : 0;
      const toolsBonus = maybeStream.toolCalls?.length ? 32 : 0;
      const lines = textLen > 0 ? Math.max(1, Math.ceil(textLen / 70)) : 0;
      const baseHeight = textLen > 0 ? 82 : 64;
      return Math.min(720, baseHeight + thoughtBonus + toolsBonus + lines * 22);
    }
    case 'delegation_card':
      return 36;
    case 'deliverable':
      return 168;
    case 'plan_proposal':
    case 'product_decision':
      return 152;
    case 'auto_summary':
      return 136;
    default:
      return fallback;
  }
}

/* ============================================================================
   Strict React.memo Row Boundary (`VirtualizedRow`)
   ============================================================================ */

export interface VirtualizedRowProps<T extends { id: string } = StreamItem> {
  item: T;
  index: number;
  itemKey: string;
  renderItem: (item: T, index: number) => React.ReactNode;
  virtualized: boolean;
  top?: number;
  measureEpoch?: number;
  rowMetaFlags?: number;
  onMeasure?: (itemKey: string, index: number, height: number, immediate?: boolean) => void;
}

function VirtualizedRowInner<T extends { id: string }>({
  item,
  index,
  itemKey,
  renderItem,
  virtualized,
  top,
  measureEpoch = 0,
  rowMetaFlags = 0,
  onMeasure,
}: VirtualizedRowProps<T>) {
  const rowRef = useRef<HTMLDivElement | null>(null);
  const lastHeightRef = useRef<number>(-1);
  const onMeasureRef = useRef(onMeasure);
  onMeasureRef.current = onMeasure;
  const itemKeyRef = useRef(itemKey);
  itemKeyRef.current = itemKey;
  const indexRef = useRef(index);
  indexRef.current = index;

  const isMeasuring = Boolean(virtualized && onMeasure);

  const reportHeight = useCallback(
    (rectHeight: number, borderBoxBlockSize?: number | null, immediate = false) => {
      const cb = onMeasureRef.current;
      if (!cb) return;
      const measured = measureRowBoxHeight(rectHeight, borderBoxBlockSize);
      if (measured <= 0) return;
      if (lastHeightRef.current > 0 && Math.abs(measured - lastHeightRef.current) < 0.5) return;
      lastHeightRef.current = measured;
      cb(itemKeyRef.current, indexRef.current, measured, immediate);
    },
    [],
  );

  // Attach ResizeObserver whenever this row enters virtualized measurement mode or width/scope epoch resets.
  // Crucially includes `isMeasuring` and `measureEpoch` so rows already mounted when crossing
  // `virtualizeThreshold` (e.g. 40 -> 41 messages) are immediately measured & observed.
  useLayoutEffect(() => {
    const el = rowRef.current;
    lastHeightRef.current = -1;
    if (!el || !isMeasuring) return undefined;

    reportHeight(el.getBoundingClientRect().height, undefined, true);

    if (typeof ResizeObserver === 'undefined') return undefined;
    const ro = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (!entry) return;
      const borderSize = entry.borderBoxSize?.[0]?.blockSize;
      // Combine borderBoxSize with live getBoundingClientRect().height so WKWebView/Safari
      // never under-reports expanded tables, async-loaded images, or collapsible regions.
      const rectHeight = el.getBoundingClientRect().height;
      reportHeight(rectHeight, borderSize, false);
    });
    ro.observe(el);
    return () => {
      ro.disconnect();
    };
  }, [itemKey, index, isMeasuring, measureEpoch, reportHeight]);

  // Synchronously re-check height before paint if an already-mounted row's `item` payload mutates
  // (e.g., settled metrics bar, delegation card update, or streaming end) without recreating ResizeObserver.
  useLayoutEffect(() => {
    if (!isMeasuring) return;
    const el = rowRef.current;
    if (!el) return;
    reportHeight(el.getBoundingClientRect().height, undefined, true);
  }, [item, isMeasuring, reportHeight]);

  const rowStyle: React.CSSProperties | undefined = virtualized
    ? {
        position: 'absolute',
        top: top ?? 0,
        left: 0,
        right: 0,
      }
    : undefined;

  const prevSameUser = Boolean(rowMetaFlags & STREAM_ROW_FLAG_PREV_SAME_USER);
  const nextSameUser = Boolean(rowMetaFlags & STREAM_ROW_FLAG_NEXT_SAME_USER);

  return (
    <div
      ref={rowRef}
      className={`vsl-row ${virtualized ? 'virtualized' : 'plain'}`}
      data-vsl-key={itemKey}
      data-vsl-index={index}
      data-prev-same-user={prevSameUser ? 'true' : undefined}
      data-next-same-user={nextSameUser ? 'true' : undefined}
      style={rowStyle}
    >
      <StreamRowMetaContext.Provider value={rowMetaFlags}>
        {renderItem(item, index)}
      </StreamRowMetaContext.Provider>
    </div>
  );
}

export const VirtualizedRow = React.memo(
  VirtualizedRowInner,
  (prev, next) =>
    prev.item === next.item &&
    prev.index === next.index &&
    prev.itemKey === next.itemKey &&
    prev.virtualized === next.virtualized &&
    prev.top === next.top &&
    prev.measureEpoch === next.measureEpoch &&
    prev.rowMetaFlags === next.rowMetaFlags &&
    Boolean(prev.onMeasure) === Boolean(next.onMeasure) &&
    prev.renderItem === next.renderItem,
) as <T extends { id: string } = StreamItem>(
  props: VirtualizedRowProps<T>,
) => React.ReactElement | null;

/* ============================================================================
   VirtualizedStreamList
   ============================================================================ */

function VirtualizedStreamListInner<T extends { id: string } = StreamItem>(
  {
    items,
    renderItem,
    getItemKey,
    scrollContainerRef,
    virtualizeThreshold = DEFAULT_VIRTUALIZE_THRESHOLD,
    overscan = DEFAULT_OVERSCAN,
    estimatedItemHeight = DEFAULT_ESTIMATED_ITEM_HEIGHT,
    estimateItemHeight,
    rowGap = DEFAULT_ROW_GAP,
    nearBottomThreshold = DEFAULT_NEAR_BOTTOM_THRESHOLD,
    autoFollow = true,
    followSignal,
    cacheScopeKey,
    hasMore = false,
    olderCount,
    loadingOlder = false,
    onLoadOlder,
    onNearBottomChange,
    header,
    footer,
    className,
    innerClassName,
  }: VirtualizedStreamListProps<T>,
  ref: React.ForwardedRef<VirtualizedStreamListHandle>,
) {
  const internalScrollRef = useRef<HTMLDivElement | null>(null);
  const trackRef = useRef<HTMLDivElement | null>(null);
  const footerWrapRef = useRef<HTMLDivElement | null>(null);
  const growthSpacerRef = useRef<HTMLDivElement | null>(null);

  const heightCacheRef = useRef<Map<string, number>>(new Map());
  const pendingMeasureRafRef = useRef<number | null>(null);
  const pendingScrollAdjustRef = useRef<number>(0);
  const pendingBottomFollowRef = useRef<boolean>(false);
  const lastTrackWidthRef = useRef<number>(0);
  const prevCacheScopeRef = useRef<string | undefined>(cacheScopeKey);

  const isNearBottomRef = useRef<boolean>(true);
  const touchStartYRef = useRef<number | null>(null);
  const topAnchorGraceTimerRef = useRef<number | null>(null);
  const onNearBottomChangeRef = useRef(onNearBottomChange);
  onNearBottomChangeRef.current = onNearBottomChange;

  const prevSnapshotRef = useRef<{
    count: number;
    firstKey: string | null;
    lastKey: string | null;
    scrollHeight: number;
  }>({
    count: items.length,
    firstKey: items.length > 0 ? (getItemKey ? getItemKey(items[0], 0) : items[0].id) : null,
    lastKey:
      items.length > 0
        ? getItemKey
          ? getItemKey(items[items.length - 1], items.length - 1)
          : items[items.length - 1].id
        : null,
    scrollHeight: 0,
  });

  const [measureVersion, setMeasureVersion] = useState(0);
  const [measureEpoch, setMeasureEpoch] = useState(0);
  const [viewport, setViewport] = useState<{ scrollTop: number; height: number; trackOffsetTop: number }>({
    scrollTop: 0,
    height: 760,
    trackOffsetTop: 0,
  });

  const isVirtualized = items.length > virtualizeThreshold;
  const isVirtualizedRef = useRef<boolean>(isVirtualized);
  isVirtualizedRef.current = isVirtualized;

  const rowGroupingFlags = useMemo(
    () => computeStreamRowGroupingFlags(items),
    [items],
  );

  // Reset cached row heights, growth spacer, and snapshot cleanly when switching conversations
  useLayoutEffect(() => {
    if (prevCacheScopeRef.current === cacheScopeKey) return;
    prevCacheScopeRef.current = cacheScopeKey;
    heightCacheRef.current.clear();
    pendingScrollAdjustRef.current = 0;
    pendingBottomFollowRef.current = false;
    if (topAnchorGraceTimerRef.current !== null) {
      window.clearTimeout(topAnchorGraceTimerRef.current);
      topAnchorGraceTimerRef.current = null;
    }
    const scrollEl = scrollContainerRef ? scrollContainerRef.current : internalScrollRef.current;
    clearExternalGrowthSpacer(scrollEl);
    if (growthSpacerRef.current) {
      growthSpacerRef.current.style.height = '0px';
      growthSpacerRef.current.dataset.active = 'false';
    }
    const lock = getExternalFollowLock(scrollEl);
    if (lock) {
      lock.pinned = true;
      lock.smoothTargetTop = null;
      lock.smoothToBottom = false;
      lock.smoothDirection = 0;
      lock.smoothUntilMs = 0;
      lock.lastObservedTop = -1;
      lock.lastInstantTop = -1;
      lock.topAnchorKey = null;
      lock.topAnchorTargetTop = 0;
      lock.topAnchorGraceUntilMs = 0;
      lock.growthSpacerPx = 0;
    }
    isNearBottomRef.current = true;
    prevSnapshotRef.current = {
      count: items.length,
      firstKey: items.length > 0 ? (getItemKey ? getItemKey(items[0], 0) : items[0].id) : null,
      lastKey:
        items.length > 0
          ? getItemKey
            ? getItemKey(items[items.length - 1], items.length - 1)
            : items[items.length - 1].id
          : null,
      scrollHeight: scrollEl?.scrollHeight ?? 0,
    };
    setMeasureEpoch((e) => e + 1);
    setMeasureVersion((v) => v + 1);
  }, [cacheScopeKey, scrollContainerRef, items, getItemKey]);

  const resolveKey = useCallback(
    (item: T, idx: number) => (getItemKey ? getItemKey(item, idx) : item.id),
    [getItemKey],
  );

  const getScrollElement = useCallback((): HTMLDivElement | null => {
    return scrollContainerRef ? scrollContainerRef.current : internalScrollRef.current;
  }, [scrollContainerRef]);

  const setGrowthSpacerPx = useCallback(
    (px: number) => {
      const safePx = Math.max(0, Math.ceil(px));
      const spacer = growthSpacerRef.current;
      if (spacer) {
        spacer.style.height = `${safePx}px`;
        spacer.dataset.active = safePx > 0 ? 'true' : 'false';
      }
      const lock = getExternalFollowLock(getScrollElement());
      if (lock) {
        lock.growthSpacerPx = safePx;
      }
    },
    [getScrollElement],
  );

  const clearGrowthSpacer = useCallback(() => {
    if (topAnchorGraceTimerRef.current !== null) {
      window.clearTimeout(topAnchorGraceTimerRef.current);
      topAnchorGraceTimerRef.current = null;
    }
    setGrowthSpacerPx(0);
    clearExternalGrowthSpacer(getScrollElement());
  }, [getScrollElement, setGrowthSpacerPx]);

  const computeTrackOffsetTop = useCallback((scrollEl: HTMLDivElement): number => {
    const trackEl = trackRef.current;
    if (!trackEl) return 0;
    const scrollRect = scrollEl.getBoundingClientRect();
    const trackRect = trackEl.getBoundingClientRect();
    return Math.max(0, trackRect.top - scrollRect.top + scrollEl.scrollTop);
  }, []);

  const checkNearBottom = useCallback(
    (scrollEl: HTMLDivElement | null): boolean => {
      if (!scrollEl) return true;
      const lock = getExternalFollowLock(scrollEl);
      const spacerPx = lock?.growthSpacerPx ?? growthSpacerRef.current?.offsetHeight ?? 0;
      const effectiveScrollHeight = Math.max(0, scrollEl.scrollHeight - spacerPx);
      const dist = effectiveScrollHeight - scrollEl.scrollTop - scrollEl.clientHeight;
      return dist <= nearBottomThreshold;
    },
    [nearBottomThreshold],
  );

  const updateNearBottom = useCallback(
    (nextNear: boolean) => {
      const scrollEl = getScrollElement();
      setExternalFollowPinned(scrollEl, nextNear);
      if (isNearBottomRef.current !== nextNear) {
        isNearBottomRef.current = nextNear;
        onNearBottomChangeRef.current?.(nextNear);
      }
    },
    [getScrollElement],
  );

  const unstickFollowImmediately = useCallback(() => {
    const scrollEl = getScrollElement();
    const preTop = scrollEl?.scrollTop ?? -1;
    setExternalFollowPinned(scrollEl, false);
    clearGrowthSpacer();
    const lock = getExternalFollowLock(scrollEl);
    if (lock && preTop >= 0) {
      lock.lastObservedTop = Math.max(lock.lastObservedTop, preTop);
    }
    if (isNearBottomRef.current) {
      isNearBottomRef.current = false;
      onNearBottomChangeRef.current?.(false);
    }
  }, [getScrollElement, clearGrowthSpacer]);

  // Build prefix offset table for O(log N) viewport slicing
  const { offsets, totalHeight, keys } = useMemo(() => {
    return computePrefixOffsets(
      items,
      resolveKey,
      heightCacheRef.current,
      (item, idx) =>
        estimateItemHeight
          ? estimateItemHeight(item, idx)
          : defaultEstimateItemHeight(item, estimatedItemHeight),
      rowGap,
    );
    // measureVersion intentionally invalidates prefix offsets after ResizeObserver updates
  }, [items, resolveKey, estimateItemHeight, estimatedItemHeight, rowGap, measureVersion]);

  const offsetsRef = useRef(offsets);
  offsetsRef.current = offsets;
  const keysRef = useRef(keys);
  keysRef.current = keys;
  const viewportRef = useRef(viewport);
  viewportRef.current = viewport;

  // Prune stale height cache entries if conversations switch or grow huge
  useEffect(() => {
    const cache = heightCacheRef.current;
    if (cache.size <= Math.max(items.length * 2, 240)) return;
    const activeKeys = new Set(keys);
    for (const k of cache.keys()) {
      if (!activeKeys.has(k)) {
        cache.delete(k);
      }
    }
  }, [items.length, keys]);

  // Measure callback: synchronous pre-paint flush for initial/transition measurements (zero-frame overlap),
  // rAF-batched for async ResizeObserver updates (60fps smooth, zero RO loop warnings).
  const handleRowMeasure = useCallback(
    (itemKey: string, index: number, measuredHeight: number, immediate = false) => {
      const cache = heightCacheRef.current;
      const prevHeight = cache.get(itemKey);
      if (!shouldRemeasureRow(prevHeight, measuredHeight)) {
        return;
      }

      const currentOffsets = offsetsRef.current;
      const currentKeys = keysRef.current;
      const effectiveIdx =
        currentKeys[index] === itemKey ? index : currentKeys.indexOf(itemKey);
      const oldSlotHeight =
        prevHeight ??
        (effectiveIdx >= 0 && effectiveIdx + 1 < currentOffsets.length
          ? currentOffsets[effectiveIdx + 1] -
            currentOffsets[effectiveIdx] -
            (effectiveIdx < currentOffsets.length - 2 ? rowGap : 0)
          : estimatedItemHeight);

      cache.set(itemKey, measuredHeight);

      if (effectiveIdx >= 0) {
        const anchorDelta = computeScrollAnchorDelta({
          isVirtualized,
          isNearBottom: isNearBottomRef.current,
          rowTop: currentOffsets[effectiveIdx] ?? 0,
          visibleTop: Math.max(
            0,
            viewportRef.current.scrollTop - viewportRef.current.trackOffsetTop,
          ),
          oldHeight: oldSlotHeight,
          nextHeight: measuredHeight,
        });
        if (anchorDelta !== 0) {
          pendingScrollAdjustRef.current += anchorDelta;
        } else if (
          isVirtualized &&
          autoFollow &&
          isNearBottomRef.current &&
          measuredHeight > oldSlotHeight
        ) {
          pendingBottomFollowRef.current = true;
        }
      }

      if (immediate) {
        if (pendingMeasureRafRef.current !== null) {
          window.cancelAnimationFrame(pendingMeasureRafRef.current);
          pendingMeasureRafRef.current = null;
        }
        setMeasureVersion((v) => v + 1);
        return;
      }

      if (pendingMeasureRafRef.current === null) {
        pendingMeasureRafRef.current = window.requestAnimationFrame(() => {
          pendingMeasureRafRef.current = null;
          setMeasureVersion((v) => v + 1);
        });
      }
    },
    [autoFollow, estimatedItemHeight, isVirtualized, rowGap],
  );

  // Cancel any pending rAF / grace timer on unmount
  useEffect(() => {
    return () => {
      if (pendingMeasureRafRef.current !== null) {
        window.cancelAnimationFrame(pendingMeasureRafRef.current);
      }
      if (topAnchorGraceTimerRef.current !== null) {
        window.clearTimeout(topAnchorGraceTimerRef.current);
        topAnchorGraceTimerRef.current = null;
      }
    };
  }, []);

  // Apply accumulated scroll anchor compensation (or bottom stickiness when images/tables grow while pinned) before paint
  useLayoutEffect(() => {
    const delta = pendingScrollAdjustRef.current;
    const followBottom = pendingBottomFollowRef.current;
    if (delta === 0 && !followBottom) return;
    pendingScrollAdjustRef.current = 0;
    pendingBottomFollowRef.current = false;
    const scrollEl = getScrollElement();
    if (!scrollEl) return;
    if (delta !== 0 && !isNearBottomRef.current) {
      scrollEl.scrollTop += delta;
    } else if (followBottom && isNearBottomRef.current && !hasActiveTopAnchor(scrollEl)) {
      scrollEl.scrollTop = scrollEl.scrollHeight;
      recordProgrammaticScrollTop(scrollEl, scrollEl.scrollTop);
    }
  }, [measureVersion, getScrollElement]);

  // Observe scroll container scroll + immediate upward-scroll unstick (0 top-level re-renders!)
  // Runs in `useEffect` (guaranteed after React 19 `safelyAttachRef` on parent `scrollContainerRef`).
  useEffect(() => {
    const scrollEl = getScrollElement();
    if (!scrollEl) return undefined;

    const controllerLock = getExternalFollowLock(scrollEl);
    if (controllerLock) {
      controllerLock.hasScrollController = true;
    }
    if (prevSnapshotRef.current.scrollHeight === 0) {
      prevSnapshotRef.current.scrollHeight = scrollEl.scrollHeight;
    }

    let rafId: number | null = null;

    // Synchronous O(1) lock sync so `LiveStreamView` and `VirtualizedStreamList` share exact
    // zero-lag pin state even when the user scrolls back to bottom on the final scroll event.
    const syncFollowLockNow = () => {
      const lock = getExternalFollowLock(scrollEl);
      if (!lock) return;
      const result = evaluateScrollFollowState({
        lock,
        nextTop: scrollEl.scrollTop,
        scrollHeight: scrollEl.scrollHeight,
        clientHeight: scrollEl.clientHeight,
        nearBottomThreshold,
      });
      if (result === 'unstick') {
        if (lock.growthSpacerPx > 0 || lock.topAnchorKey) {
          clearGrowthSpacer();
        }
        if (isNearBottomRef.current) {
          isNearBottomRef.current = false;
          onNearBottomChangeRef.current?.(false);
        }
      } else if (result === 'arrived_pinned' || result === 'keep_pinned') {
        if (!isNearBottomRef.current) {
          isNearBottomRef.current = true;
          onNearBottomChangeRef.current?.(true);
        }
      }
    };

    const syncViewport = () => {
      const nextTop = scrollEl.scrollTop;
      const nextHeight = scrollEl.clientHeight || 760;
      const nextOffset = computeTrackOffsetTop(scrollEl);
      const nextWidth = trackRef.current?.clientWidth || scrollEl.clientWidth;

      if (nextWidth > 0) {
        if (shouldInvalidateWidthCache(lastTrackWidthRef.current, nextWidth)) {
          lastTrackWidthRef.current = nextWidth;
          heightCacheRef.current.clear();
          setMeasureEpoch((e) => e + 1);
          setMeasureVersion((v) => v + 1);
        } else if (lastTrackWidthRef.current === 0) {
          lastTrackWidthRef.current = nextWidth;
        }
      }

      // Only trigger viewport React state updates when actually virtualized so non-virtualized
      // scrolling causes zero VirtualizedStreamList and zero App.tsx re-renders!
      if (!isVirtualizedRef.current) {
        viewportRef.current = {
          scrollTop: nextTop,
          height: nextHeight,
          trackOffsetTop: nextOffset,
        };
        return;
      }

      setViewport((prev) => {
        if (
          Math.abs(prev.scrollTop - nextTop) < 1 &&
          Math.abs(prev.height - nextHeight) < 1 &&
          Math.abs(prev.trackOffsetTop - nextOffset) < 1
        ) {
          return prev;
        }
        return { scrollTop: nextTop, height: nextHeight, trackOffsetTop: nextOffset };
      });
    };

    const scheduleSync = () => {
      syncFollowLockNow();
      if (rafId !== null) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        syncViewport();
      });
    };

    const handleWheel = (ev: WheelEvent) => {
      if (ev.deltaY < 0) {
        if (scrollEl.scrollHeight <= scrollEl.clientHeight && scrollEl.scrollTop <= 0) {
          return;
        }
        unstickFollowImmediately();
      }
    };

    const handleTouchStart = (ev: TouchEvent) => {
      touchStartYRef.current = ev.touches[0]?.clientY ?? null;
    };

    const handleTouchMove = (ev: TouchEvent) => {
      const startY = touchStartYRef.current;
      const curY = ev.touches[0]?.clientY;
      if (startY !== null && typeof curY === 'number' && curY - startY > 4) {
        unstickFollowImmediately();
      }
    };

    const handleKeyDown = (ev: KeyboardEvent) => {
      if (ev.key !== 'PageUp' && ev.key !== 'Home') return;
      const target = ev.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.isContentEditable)
      ) {
        return;
      }
      unstickFollowImmediately();
    };

    syncFollowLockNow();
    syncViewport();
    scrollEl.addEventListener('scroll', scheduleSync, { passive: true });
    scrollEl.addEventListener('wheel', handleWheel, { passive: true });
    scrollEl.addEventListener('touchstart', handleTouchStart, { passive: true });
    scrollEl.addEventListener('touchmove', handleTouchMove, { passive: true });
    window.addEventListener('keydown', handleKeyDown);

    const ro =
      typeof ResizeObserver !== 'undefined' ? new ResizeObserver(scheduleSync) : null;
    ro?.observe(scrollEl);
    if (trackRef.current) {
      ro?.observe(trackRef.current);
    }

    return () => {
      if (controllerLock) {
        controllerLock.hasScrollController = false;
      }
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      scrollEl.removeEventListener('scroll', scheduleSync);
      scrollEl.removeEventListener('wheel', handleWheel);
      scrollEl.removeEventListener('touchstart', handleTouchStart);
      scrollEl.removeEventListener('touchmove', handleTouchMove);
      window.removeEventListener('keydown', handleKeyDown);
      ro?.disconnect();
    };
  }, [
    getScrollElement,
    computeTrackOffsetTop,
    nearBottomThreshold,
    unstickFollowImmediately,
    clearGrowthSpacer,
  ]);

  // Preserve exact scroll anchor on prepended older pages, top-anchor new user turns (24px offset),
  // and sticky-follow on appended assistant tail items.
  useLayoutEffect(() => {
    const scrollEl = getScrollElement();
    const prev = prevSnapshotRef.current;
    const curFirstKey = keys[0] ?? null;
    const curLastKey = keys.length > 0 ? keys[keys.length - 1] : null;
    const lastItem = items.length > 0 ? (items[items.length - 1] as unknown as Partial<StreamItem>) : null;

    if (scrollEl) {
      const prevFirstKey = prev.firstKey;
      const prepended =
        items.length > prev.count &&
        prevFirstKey !== null &&
        curFirstKey !== prevFirstKey;

      if (prepended && prevFirstKey !== null) {
        const shiftIdx = keys.indexOf(prevFirstKey);
        if (shiftIdx > 0) {
          if (isVirtualized) {
            const offsetShift = offsets[shiftIdx] ?? 0;
            if (offsetShift > 0) {
              scrollEl.scrollTop += offsetShift;
            }
          } else {
            const heightDelta = scrollEl.scrollHeight - prev.scrollHeight;
            if (heightDelta > 0) {
              scrollEl.scrollTop += heightDelta;
            }
          }
        }
      } else {
        const appended =
          items.length > prev.count &&
          curLastKey !== null &&
          curLastKey !== prev.lastKey;

        if (autoFollow && appended && isNearBottomRef.current) {
          if (lastItem?.type === 'user' && prev.count > 0) {
            // Smoothly top-anchor newly sent user turn at 24px viewport offset with bottom growth room
            const lastIdx = items.length - 1;
            const lastRowEl = trackRef.current?.querySelector<HTMLElement>(
              `[data-vsl-index="${lastIdx}"]`,
            );
            const scrollRect = scrollEl.getBoundingClientRect();
            const rowTop = lastRowEl
              ? lastRowEl.getBoundingClientRect().top - scrollRect.top + scrollEl.scrollTop
              : computeTrackOffsetTop(scrollEl) + (offsets[lastIdx] ?? 0);
            const rowHeight = lastRowEl?.getBoundingClientRect().height ?? 64;
            const footerHeight = footerWrapRef.current?.getBoundingClientRect().height ?? 0;
            const vh = scrollEl.clientHeight || viewportRef.current.height;
            const desiredSpacer = Math.max(
              0,
              Math.ceil(vh - NEW_TURN_TOP_ANCHOR_OFFSET_PX - rowHeight - footerHeight - 24),
            );
            setGrowthSpacerPx(desiredSpacer);
            const maxScrollableTop = Math.max(0, scrollEl.scrollHeight - scrollEl.clientHeight);
            const targetTop = Math.min(
              maxScrollableTop,
              Math.max(0, rowTop - NEW_TURN_TOP_ANCHOR_OFFSET_PX),
            );
            const lock = getExternalFollowLock(scrollEl);
            const useSmooth = !prefersReducedMotion();
            if (lock) {
              lock.topAnchorKey = curLastKey;
              lock.topAnchorTargetTop = targetTop;
              lock.topAnchorGraceUntilMs = Date.now() + 450;
              if (useSmooth) {
                beginSmoothProgrammaticScroll(lock, scrollEl.scrollTop, targetTop, Date.now(), false);
              } else {
                lock.pinned = true;
                recordProgrammaticScrollTop(scrollEl, targetTop);
              }
            }
            // Fallback timer: if no LiveStreamView mounts within 460ms (e.g. `@worker` steer,
            // `@bot` delegation, or instant error/cancel), release spacer cleanly without leaking blank space.
            if (topAnchorGraceTimerRef.current !== null) {
              window.clearTimeout(topAnchorGraceTimerRef.current);
            }
            const armedKey = curLastKey;
            topAnchorGraceTimerRef.current = window.setTimeout(() => {
              topAnchorGraceTimerRef.current = null;
              const liveLock = getExternalFollowLock(getScrollElement());
              if (!liveLock || liveLock.topAnchorKey !== armedKey) return;
              const hasLiveBubble = Boolean(
                footerWrapRef.current?.querySelector('.live-working-msg'),
              );
              if (!hasLiveBubble) {
                clearGrowthSpacer();
              }
            }, 460);
            scrollEl.scrollTo({
              top: targetTop,
              behavior: useSmooth ? 'smooth' : 'auto',
            });
          } else {
            clearGrowthSpacer();
            scrollEl.scrollTop = scrollEl.scrollHeight;
            recordProgrammaticScrollTop(scrollEl, scrollEl.scrollTop);
          }
        }
      }

      prevSnapshotRef.current = {
        count: items.length,
        firstKey: curFirstKey,
        lastKey: curLastKey,
        scrollHeight: scrollEl.scrollHeight,
      };
    } else {
      prevSnapshotRef.current = {
        count: items.length,
        firstKey: curFirstKey,
        lastKey: curLastKey,
        scrollHeight: 0,
      };
    }
  }, [
    items,
    keys,
    offsets,
    isVirtualized,
    autoFollow,
    getScrollElement,
    computeTrackOffsetTop,
    clearGrowthSpacer,
    setGrowthSpacerPx,
  ]);

  // Follow live streaming tail growth when near bottom (respecting active top-anchor while reply fits)
  useEffect(() => {
    if (!autoFollow || followSignal === undefined) return;
    const scrollEl = getScrollElement();
    if (!scrollEl || !isNearBottomRef.current) return;
    const lock = getExternalFollowLock(scrollEl);
    if (lock?.topAnchorKey) {
      const spacerPx = lock.growthSpacerPx;
      const contentBottom = scrollEl.scrollHeight - spacerPx;
      const hasLiveStreamingBubble = Boolean(
        footerWrapRef.current?.querySelector('.live-working-msg'),
      );
      const withinGrace = Date.now() <= lock.topAnchorGraceUntilMs;
      if (
        (hasLiveStreamingBubble || withinGrace) &&
        contentBottom <= lock.topAnchorTargetTop + scrollEl.clientHeight
      ) {
        return;
      }
      // Clear growth spacer once reply exceeds viewport OR after turn ended/errored/cancelled
      clearGrowthSpacer();
    }
    scrollEl.scrollTop = scrollEl.scrollHeight;
    recordProgrammaticScrollTop(scrollEl, scrollEl.scrollTop);
  }, [autoFollow, followSignal, getScrollElement, clearGrowthSpacer]);

  // Imperative handle
  useImperativeHandle(
    ref,
    () => ({
      scrollToIndex(index: number, options?: VirtualizedScrollToIndexOptions) {
        const scrollEl = getScrollElement();
        if (!scrollEl || items.length === 0) return;
        const clamped = Math.max(0, Math.min(items.length - 1, index));
        const align = options?.align ?? 'start';
        const behavior = options?.behavior ?? 'smooth';

        if (!isVirtualized) {
          const targetEl = trackRef.current?.querySelector<HTMLElement>(
            `[data-vsl-index="${clamped}"]`,
          );
          if (targetEl) {
            targetEl.scrollIntoView({
              behavior,
              block: align === 'auto' ? 'nearest' : align,
            });
            return;
          }
        }

        const trackOffset = computeTrackOffsetTop(scrollEl);
        const rowTop = trackOffset + (offsetsRef.current[clamped] ?? 0);
        const rowBottom =
          trackOffset +
          (offsetsRef.current[clamped + 1] ?? rowTop + estimatedItemHeight);
        const rowHeight = Math.max(24, rowBottom - rowTop);
        const vh = scrollEl.clientHeight || viewportRef.current.height;

        let targetTop = rowTop;
        if (align === 'center') {
          targetTop = rowTop - Math.max(0, (vh - rowHeight) / 2);
        } else if (align === 'end') {
          targetTop = rowBottom - vh;
        } else if (align === 'auto') {
          const curTop = scrollEl.scrollTop;
          const curBottom = curTop + vh;
          if (rowTop >= curTop && rowBottom <= curBottom) {
            return;
          }
          targetTop = rowTop < curTop ? rowTop : rowBottom - vh;
        }

        scrollEl.scrollTo({
          top: Math.max(0, targetTop),
          behavior,
        });
      },
      scrollToBottom(behavior: ScrollBehavior = 'smooth') {
        const scrollEl = getScrollElement();
        if (!scrollEl) return;
        const lock = getExternalFollowLock(scrollEl);
        // Preserve freshly anchored new user turn during automatic `auto` pin calls
        // while the incoming reply still fits within the viewport.
        if (behavior === 'auto' && lock?.topAnchorKey) {
          const spacerPx = lock.growthSpacerPx;
          const contentBottom = scrollEl.scrollHeight - spacerPx;
          if (contentBottom <= lock.topAnchorTargetTop + scrollEl.clientHeight) {
            return;
          }
        }
        clearGrowthSpacer();
        const maxTop = Math.max(0, scrollEl.scrollHeight - scrollEl.clientHeight);
        const useSmooth = behavior === 'smooth' && !prefersReducedMotion();
        if (lock) {
          if (useSmooth) {
            beginSmoothProgrammaticScroll(lock, scrollEl.scrollTop, maxTop, Date.now(), true);
          } else {
            lock.pinned = true;
            recordProgrammaticScrollTop(scrollEl, maxTop);
          }
        }
        if (!isNearBottomRef.current) {
          isNearBottomRef.current = true;
          onNearBottomChangeRef.current?.(true);
        }
        scrollEl.scrollTo({
          top: scrollEl.scrollHeight,
          behavior: useSmooth ? 'smooth' : 'auto',
        });
      },
      isNearBottom() {
        const scrollEl = getScrollElement();
        if (!scrollEl) return isNearBottomRef.current;
        const near = checkNearBottom(scrollEl);
        updateNearBottom(near);
        return near;
      },
    }),
    [
      items.length,
      isVirtualized,
      estimatedItemHeight,
      getScrollElement,
      computeTrackOffsetTop,
      checkNearBottom,
      updateNearBottom,
      clearGrowthSpacer,
    ],
  );

  // Compute rendered window when virtualized
  const [startIndex, endIndex] = useMemo(
    () =>
      computeVisibleRange(
        offsets,
        items.length,
        isVirtualized,
        viewport.scrollTop - viewport.trackOffsetTop,
        viewport.height,
        overscan,
      ),
    [isVirtualized, items.length, viewport, offsets, overscan],
  );

  const handleLoadOlderClick = useCallback(() => {
    if (loadingOlder || !onLoadOlder) return;
    const scrollEl = getScrollElement();
    if (scrollEl) {
      prevSnapshotRef.current = {
        ...prevSnapshotRef.current,
        scrollHeight: scrollEl.scrollHeight,
      };
    }
    void onLoadOlder();
  }, [loadingOlder, onLoadOlder, getScrollElement]);

  const olderLabel =
    typeof olderCount === 'number' && olderCount > 0
      ? `加载更早 ${olderCount} 条消息`
      : '加载更早消息';

  const renderedRows: React.ReactNode[] = [];
  if (items.length > 0) {
    for (let i = startIndex; i <= endIndex; i += 1) {
      const item = items[i];
      const key = keys[i];
      renderedRows.push(
        <VirtualizedRow
          key={key}
          item={item}
          index={i}
          itemKey={key}
          renderItem={renderItem}
          virtualized={isVirtualized}
          top={isVirtualized ? offsets[i] : undefined}
          measureEpoch={measureEpoch}
          rowMetaFlags={rowGroupingFlags[i] ?? 0}
          onMeasure={isVirtualized ? handleRowMeasure : undefined}
        />,
      );
    }
  }

  const activeScrollRef = scrollContainerRef ?? internalScrollRef;

  const content = (
    <StreamScrollControllerContext.Provider value={activeScrollRef}>
      <div
        className={['vsl-inner', innerClassName ?? ''].filter(Boolean).join(' ')}
        style={{ '--vsl-row-gap': `${rowGap}px` } as React.CSSProperties}
      >
        {hasMore && onLoadOlder && (
          <div className="vsl-load-older-wrap">
            <button
              type="button"
              className="vsl-load-older-btn"
              disabled={loadingOlder}
              onClick={handleLoadOlderClick}
            >
              {loadingOlder ? (
                <LoaderCircle size={13} strokeWidth={1.7} className="vsl-spin" />
              ) : (
                <ChevronUp size={13} strokeWidth={1.7} />
              )}
              <span>{loadingOlder ? '正在加载更早消息…' : olderLabel}</span>
            </button>
          </div>
        )}

        {header}

        <div
          ref={trackRef}
          className={`vsl-track ${isVirtualized ? 'virtualized' : 'plain'}`}
          style={isVirtualized ? { height: totalHeight } : undefined}
          data-virtualized={isVirtualized ? 'true' : 'false'}
          data-total-items={items.length}
        >
          {renderedRows}
        </div>

        <div ref={footerWrapRef} className="vsl-footer-wrap">
          {footer}
        </div>
        <div
          ref={growthSpacerRef}
          className="vsl-growth-spacer"
          data-active="false"
          aria-hidden="true"
        />
        <SelectionCiteToolbar containerRef={activeScrollRef} />
      </div>
    </StreamScrollControllerContext.Provider>
  );

  if (scrollContainerRef) {
    return (
      <div className={['vsl-host', className ?? ''].filter(Boolean).join(' ')}>
        {content}
      </div>
    );
  }

  return (
    <div
      ref={internalScrollRef}
      className={['vsl-scroll', className ?? ''].filter(Boolean).join(' ')}
    >
      {content}
    </div>
  );
}

export const VirtualizedStreamList = forwardRef(VirtualizedStreamListInner) as <
  T extends { id: string } = StreamItem,
>(
  props: VirtualizedStreamListProps<T> & {
    ref?: React.ForwardedRef<VirtualizedStreamListHandle>;
  },
) => React.ReactElement | null;

/* ============================================================================
   CollapsibleToolLogList Helper (>12 entries collapse older without losing data)
   ============================================================================ */

export interface ToolLogEntryLike {
  id: string;
  toolName?: string;
  target?: string | null;
  text?: string;
  summary?: string | null;
  status?: 'running' | 'done' | 'error' | string;
  kind?: 'tool_call' | 'tool_result' | 'status' | string;
  durationMs?: number | null;
  time?: string | null;
}

export interface CollapsibleToolLogListProps<
  T extends ToolLogEntryLike = ToolLogEntryLike,
> {
  entries: readonly T[];
  /** Number of latest entries kept expanded by default (default 12) */
  visibleCount?: number;
  /** Optional custom row renderer; falls back to Keel single-row tool log UI */
  renderEntry?: (entry: T, index: number) => React.ReactNode;
  /** Initial expanded state for older entries */
  defaultExpanded?: boolean;
  className?: string;
  ariaLabel?: string;
}

function ToolLogGlyph({ toolName }: { toolName: string }) {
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

function formatDurationMs(ms: number): string {
  if (ms >= 1000) return `${(ms / 1000).toFixed(1)}s`;
  return `${Math.round(ms)}ms`;
}

const DefaultToolLogRow = React.memo(function DefaultToolLogRow({
  entry,
}: {
  entry: ToolLogEntryLike;
}) {
  const [open, setOpen] = useState(false);
  const name = entry.toolName || (entry.kind === 'status' ? '状态' : 'tool');
  const detailText = entry.summary?.trim() || '';
  const hasDetail = detailText.length > 0;
  const targetLabel = entry.target || entry.text || null;
  const status = entry.status ?? (entry.kind === 'tool_call' ? 'running' : 'done');

  return (
    <div className={`ctl-item ${status} ${open ? 'open' : ''}`} role="listitem">
      <button
        type="button"
        className={`ctl-row ${hasDetail ? '' : 'static'}`}
        aria-expanded={hasDetail ? open : undefined}
        tabIndex={hasDetail ? undefined : -1}
        onClick={
          hasDetail
            ? () => {
                if (typeof window !== 'undefined' && window.getSelection()?.toString()) return;
                setOpen((v) => !v);
              }
            : undefined
        }
      >
        <span className="ctl-icon" aria-hidden="true">
          <ToolLogGlyph toolName={name} />
        </span>
        <span className="ctl-name" title={name}>
          {name}
        </span>
        {targetLabel && (
          <span className="ctl-target mono" title={targetLabel}>
            {targetLabel}
          </span>
        )}
        <span className="ctl-tail">
          {typeof entry.durationMs === 'number' && entry.durationMs > 0 && (
            <span className="ctl-meta mono">{formatDurationMs(entry.durationMs)}</span>
          )}
          {(!entry.durationMs || entry.durationMs <= 0) && entry.time && (
            <span className="ctl-meta mono">{entry.time}</span>
          )}
          {status === 'running' ? (
            <LoaderCircle
              size={12}
              strokeWidth={1.7}
              className="ctl-state running vsl-spin"
            />
          ) : status === 'error' ? (
            <CircleAlert size={12} strokeWidth={1.7} className="ctl-state error" />
          ) : (
            <Check size={12} strokeWidth={1.8} className="ctl-state done" />
          )}
          {hasDetail && (
            <ChevronRight size={11} strokeWidth={1.6} className="ctl-chev" />
          )}
        </span>
      </button>
      {hasDetail && (
        <CollapseRegion open={open}>
          <div className="ctl-detail mono">{detailText}</div>
        </CollapseRegion>
      )}
    </div>
  );
});

function CollapsibleToolLogListInner<T extends ToolLogEntryLike = ToolLogEntryLike>({
  entries,
  visibleCount = DEFAULT_TOOL_LOG_VISIBLE_COUNT,
  renderEntry,
  defaultExpanded = false,
  className,
  ariaLabel = '工具调用日志',
}: CollapsibleToolLogListProps<T>) {
  const [expanded, setExpanded] = useState(defaultExpanded);

  const safeVisible = Math.max(0, visibleCount);
  const hiddenCount = Math.max(0, entries.length - safeVisible);
  const isCollapsible = hiddenCount > 0;
  const startOffset = isCollapsible && !expanded ? hiddenCount : 0;

  const visibleSlice = useMemo(
    () => (startOffset > 0 ? entries.slice(startOffset) : entries),
    [entries, startOffset],
  );

  if (entries.length === 0) return null;

  return (
    <div
      className={['ctl-list', className ?? ''].filter(Boolean).join(' ')}
      role="list"
      aria-label={ariaLabel}
    >
      {isCollapsible && (
        <button
          type="button"
          className="ctl-toggle-btn"
          aria-expanded={expanded}
          onClick={() => {
            if (typeof window !== 'undefined' && window.getSelection()?.toString()) return;
            setExpanded((prev) => !prev);
          }}
        >
          {expanded ? (
            <ChevronUp size={12} strokeWidth={1.7} />
          ) : (
            <ChevronDown size={12} strokeWidth={1.7} />
          )}
          <span>
            {safeVisible === 0
              ? expanded
                ? `收起 ${hiddenCount} 条工具日志`
                : `展开 ${hiddenCount} 条工具日志`
              : expanded
              ? `收起更早 ${hiddenCount} 条工具日志`
              : `展开更早 ${hiddenCount} 条工具日志`}
          </span>
          {safeVisible > 0 && <span className="ctl-toggle-count mono">共 {entries.length} 条</span>}
        </button>
      )}

      {visibleSlice.map((entry, idx) => {
        const realIndex = startOffset + idx;
        if (renderEntry) {
          return (
            <React.Fragment key={entry.id}>
              {renderEntry(entry, realIndex)}
            </React.Fragment>
          );
        }
        return <DefaultToolLogRow key={entry.id} entry={entry} />;
      })}
    </div>
  );
}

export const CollapsibleToolLogList = React.memo(
  CollapsibleToolLogListInner,
) as <T extends ToolLogEntryLike = ToolLogEntryLike>(
  props: CollapsibleToolLogListProps<T>,
) => React.ReactElement | null;

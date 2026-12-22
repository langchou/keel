import React, { useEffect, useRef, useState } from 'react';
import '../styles/orca-chat-craft.css';

export type SwipeDirection = 'back' | 'forward' | null;

export interface UseHistorySwipeOptions {
  /** Optional container ref to listen on; defaults to `window` when omitted */
  targetRef?: React.RefObject<HTMLElement | null>;
  /** Whether history back navigation (⌘[) is currently available */
  canGoBack: boolean;
  /** Whether history forward navigation (⌘]) is currently available */
  canGoForward: boolean;
  /** Called once when a right-ward two-finger back swipe crosses the commit threshold */
  onBack: () => void;
  /** Called once when a left-ward two-finger forward swipe crosses the commit threshold */
  onForward: () => void;
  /** Enable or disable swipe detection (default: true) */
  enabled?: boolean;
  /** Accumulated horizontal delta in px required to trigger navigation (default: 110) */
  thresholdPx?: number;
  /** Cooldown window in ms after a trigger to absorb macOS inertia & prevent double-fires (default: 550) */
  cooldownMs?: number;
  /** Idle timeout in ms before an uncommitted gesture snaps back (default: 180) */
  settleMs?: number;
  /** Flip swipe direction mapping for non-natural scrolling preferences (default: false) */
  invertDirection?: boolean;
  /** Pill copy for back gesture (default: '返回') */
  backLabel?: string;
  /** Pill copy for forward gesture (default: '前进') */
  forwardLabel?: string;
}

export interface SwipeNavigationState {
  /** Active swipe direction, or null when idle */
  direction: SwipeDirection;
  /** Rubber-band normalized progress in [0, 1] */
  progress: number;
  /** True while a swipe gesture is actively tracking or completing */
  active: boolean;
  /** True when progress has reached the commit threshold */
  armed: boolean;
  /** True during the brief post-trigger feedback pulse */
  triggered: boolean;
  /** Whether the active direction can navigate */
  canNavigate: boolean;
  /** Label shown on the left edge pill */
  backLabel: string;
  /** Label shown on the right edge pill */
  forwardLabel: string;
}

export interface SwipeNavigationHintProps {
  state: SwipeNavigationState;
  className?: string;
}

const DEFAULT_THRESHOLD_PX = 110;
const DEFAULT_COOLDOWN_MS = 550;
const DEFAULT_SETTLE_MS = 180;
const TRIGGER_RELEASE_MS = 220;
const HORIZONTAL_DOMINANCE_RATIO = 1.4;
const MIN_DELTA_X_PX = 1.5;
const RING_RADIUS = 9;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;

const EXCLUDED_ANCESTOR_SELECTOR =
  '.xterm, .xterm-host, pre, code, .diff-split, [aria-modal="true"], .modal-backdrop, input, textarea, [contenteditable="true"], [role="slider"]';

function nowMs(): number {
  return typeof performance !== 'undefined' && typeof performance.now === 'function'
    ? performance.now()
    : Date.now();
}

function normalizeWheelDelta(delta: number, deltaMode: number): number {
  if (deltaMode === 1) return delta * 16;
  if (deltaMode === 2) return delta * 240;
  return delta;
}

function rubberBandProgress(accumPx: number, thresholdPx: number): number {
  if (thresholdPx <= 0 || accumPx <= 0) return 0;
  const raw = Math.min(1, accumPx / thresholdPx);
  return raw < 1 ? Math.pow(raw, 0.84) : 1;
}

/**
 * Strictly determines whether a wheel event target sits inside a horizontally scrollable
 * container, terminal, code block, split diff view, modal, or explicit opt-out region
 * (`[data-no-history-swipe]`) where history swiping must NEVER trigger.
 */
export function shouldIgnoreHistorySwipeTarget(
  target: EventTarget | null,
  boundary?: HTMLElement | null,
): boolean {
  if (typeof Element === 'undefined' || !target) return false;
  let current: Element | null =
    target instanceof Element
      ? target
      : target instanceof Node
        ? target.parentElement
        : null;

  while (current) {
    const optOut = current.getAttribute('data-no-history-swipe');
    if (optOut !== null && optOut !== 'false') {
      return true;
    }

    if (current.matches(EXCLUDED_ANCESTOR_SELECTOR)) {
      return true;
    }

    if (current instanceof HTMLElement && current !== document.body && current !== document.documentElement) {
      const overflowX = window.getComputedStyle(current).overflowX;
      if (
        (overflowX === 'auto' || overflowX === 'scroll' || overflowX === 'overlay') &&
        current.scrollWidth > current.clientWidth + 2
      ) {
        return true;
      }
    }

    if (boundary && current === boundary) {
      break;
    }
    current = current.parentElement;
  }

  return false;
}

function createIdleState(backLabel: string, forwardLabel: string): SwipeNavigationState {
  return {
    direction: null,
    progress: 0,
    active: false,
    armed: false,
    triggered: false,
    canNavigate: false,
    backLabel,
    forwardLabel,
  };
}

/**
 * macOS trackpad two-finger horizontal swipe navigation hook (`⌘[` / `⌘]`).
 *
 * - Filters strictly for horizontal wheel gestures (`|deltaX| > |deltaY| * 1.4`).
 * - Ignores gestures inside horizontally scrollable ancestors, `.xterm`, `pre`, `code`,
 *   `.diff-split`, modals, and `[data-no-history-swipe]`.
 * - Tracks smooth rubber-band progress (`0..1`) and enforces a 550ms cooldown after firing
 *   so macOS trackpad inertia never double-fires a navigation.
 */
export function useHistorySwipe(options: UseHistorySwipeOptions): SwipeNavigationState {
  const {
    targetRef,
    canGoBack,
    canGoForward,
    onBack,
    onForward,
    enabled = true,
    thresholdPx = DEFAULT_THRESHOLD_PX,
    cooldownMs = DEFAULT_COOLDOWN_MS,
    settleMs = DEFAULT_SETTLE_MS,
    invertDirection = false,
    backLabel = '返回',
    forwardLabel = '前进',
  } = options;

  const [state, setState] = useState<SwipeNavigationState>(() =>
    createIdleState(backLabel, forwardLabel),
  );

  // Keep latest callbacks and capability flags in refs to avoid re-binding wheel listener
  const configRef = useRef({
    canGoBack,
    canGoForward,
    onBack,
    onForward,
    thresholdPx,
    cooldownMs,
    settleMs,
    invertDirection,
    backLabel,
    forwardLabel,
  });
  configRef.current = {
    canGoBack,
    canGoForward,
    onBack,
    onForward,
    thresholdPx,
    cooldownMs,
    settleMs,
    invertDirection,
    backLabel,
    forwardLabel,
  };

  useEffect(() => {
    setState((prev) =>
      prev.backLabel === backLabel && prev.forwardLabel === forwardLabel
        ? prev
        : { ...prev, backLabel, forwardLabel },
    );
  }, [backLabel, forwardLabel]);

  useEffect(() => {
    if (!enabled || typeof window === 'undefined') {
      setState((prev) =>
        prev.active || prev.triggered
          ? createIdleState(configRef.current.backLabel, configRef.current.forwardLabel)
          : prev,
      );
      return;
    }

    const listenTarget: EventTarget = targetRef?.current ?? window;
    const boundaryEl: HTMLElement | null = targetRef?.current ?? null;

    let lockedDir: SwipeDirection = null;
    let accumPx = 0;
    let cooldownUntil = 0;
    let settleTimer: number | null = null;
    let releaseTimer: number | null = null;
    let rafId: number | null = null;
    let pendingState: SwipeNavigationState | null = null;
    let lastPublishedProgress = 0;
    let lastPublishedActive = false;
    let lastPublishedDir: SwipeDirection = null;
    let lastPublishedTriggered = false;

    const clearSettleTimer = () => {
      if (settleTimer !== null) {
        window.clearTimeout(settleTimer);
        settleTimer = null;
      }
    };

    const clearReleaseTimer = () => {
      if (releaseTimer !== null) {
        window.clearTimeout(releaseTimer);
        releaseTimer = null;
      }
    };

    const cancelPendingFrame = () => {
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      pendingState = null;
    };

    const publish = (next: SwipeNavigationState, immediate = false) => {
      const structurallyChanged =
        next.active !== lastPublishedActive ||
        next.direction !== lastPublishedDir ||
        next.triggered !== lastPublishedTriggered;
      const progressMoved = Math.abs(next.progress - lastPublishedProgress) >= 0.015;

      if (!immediate && !structurallyChanged && !progressMoved) {
        return;
      }

      const commit = (snapshot: SwipeNavigationState) => {
        lastPublishedActive = snapshot.active;
        lastPublishedDir = snapshot.direction;
        lastPublishedTriggered = snapshot.triggered;
        lastPublishedProgress = snapshot.progress;
        setState(snapshot);
      };

      if (immediate) {
        cancelPendingFrame();
        commit(next);
        return;
      }

      pendingState = next;
      if (rafId === null) {
        rafId = window.requestAnimationFrame(() => {
          rafId = null;
          if (pendingState) {
            const snapshot = pendingState;
            pendingState = null;
            commit(snapshot);
          }
        });
      }
    };

    const resetGesture = (immediate = false) => {
      clearSettleTimer();
      lockedDir = null;
      accumPx = 0;
      if (lastPublishedActive || lastPublishedDir !== null || lastPublishedTriggered) {
        publish(
          createIdleState(configRef.current.backLabel, configRef.current.forwardLabel),
          immediate,
        );
      }
    };

    const scheduleSettle = () => {
      clearSettleTimer();
      settleTimer = window.setTimeout(() => {
        settleTimer = null;
        resetGesture(true);
      }, configRef.current.settleMs);
    };

    const onWheel = (event: Event) => {
      const wheelEvent = event as WheelEvent;
      // Ignore trackpad pinch-zoom gestures
      if (wheelEvent.ctrlKey) return;

      const dx = normalizeWheelDelta(wheelEvent.deltaX, wheelEvent.deltaMode);
      const dy = normalizeWheelDelta(wheelEvent.deltaY, wheelEvent.deltaMode);
      const absX = Math.abs(dx);
      const absY = Math.abs(dy);

      // Vertical or diagonal scrolling cancels any uncommitted horizontal swipe
      if (absX < MIN_DELTA_X_PX || absX <= absY * HORIZONTAL_DOMINANCE_RATIO) {
        if (lockedDir !== null && absY >= absX) {
          resetGesture(true);
        }
        return;
      }

      const now = nowMs();
      if (now < cooldownUntil) {
        return;
      }

      if (shouldIgnoreHistorySwipeTarget(wheelEvent.target, boundaryEl)) {
        if (lockedDir !== null) {
          resetGesture(true);
        }
        return;
      }

      const cfg = configRef.current;
      const effectiveDx = cfg.invertDirection ? -dx : dx;

      if (lockedDir === null) {
        const candidate: SwipeDirection = effectiveDx < 0 ? 'back' : 'forward';
        const allowed = candidate === 'back' ? cfg.canGoBack : cfg.canGoForward;
        if (!allowed) return;
        clearReleaseTimer();
        lockedDir = candidate;
      } else {
        const stillAllowed = lockedDir === 'back' ? cfg.canGoBack : cfg.canGoForward;
        if (!stillAllowed) {
          resetGesture(true);
          return;
        }
      }

      const towardDelta = lockedDir === 'back' ? -effectiveDx : effectiveDx;
      accumPx = Math.max(0, accumPx + towardDelta);

      if (accumPx <= 0) {
        resetGesture(true);
        return;
      }

      const progress = rubberBandProgress(accumPx, cfg.thresholdPx);
      const armed = accumPx >= cfg.thresholdPx;

      if (armed) {
        const fireDir = lockedDir;
        clearSettleTimer();
        clearReleaseTimer();
        lockedDir = null;
        accumPx = 0;
        cooldownUntil = now + cfg.cooldownMs;

        publish(
          {
            direction: fireDir,
            progress: 1,
            active: true,
            armed: true,
            triggered: true,
            canNavigate: true,
            backLabel: cfg.backLabel,
            forwardLabel: cfg.forwardLabel,
          },
          true,
        );

        if (fireDir === 'back') {
          cfg.onBack();
        } else if (fireDir === 'forward') {
          cfg.onForward();
        }

        releaseTimer = window.setTimeout(() => {
          releaseTimer = null;
          publish(
            createIdleState(configRef.current.backLabel, configRef.current.forwardLabel),
            true,
          );
        }, TRIGGER_RELEASE_MS);
        return;
      }

      scheduleSettle();
      publish({
        direction: lockedDir,
        progress,
        active: true,
        armed: false,
        triggered: false,
        canNavigate: true,
        backLabel: cfg.backLabel,
        forwardLabel: cfg.forwardLabel,
      });
    };

    listenTarget.addEventListener('wheel', onWheel, { passive: true });
    return () => {
      listenTarget.removeEventListener('wheel', onWheel);
      clearSettleTimer();
      clearReleaseTimer();
      cancelPendingFrame();
    };
  }, [enabled, targetRef]);

  return state;
}

/**
 * Lightweight edge indicator pill rendered subtly on the left (`返回`) or right (`前进`)
 * viewport edge during an active trackpad two-finger history swipe.
 */
export const SwipeNavigationHint = React.memo(function SwipeNavigationHint({
  state,
  className,
}: SwipeNavigationHintProps): React.ReactElement | null {
  if (!state.direction || (!state.active && !state.triggered)) {
    return null;
  }

  const clampedProgress = Math.max(0, Math.min(1, state.progress));
  if (!state.triggered && clampedProgress < 0.04) {
    return null;
  }

  const isBack = state.direction === 'back';
  const label = isBack ? state.backLabel : state.forwardLabel;
  const shortcut = isBack ? '⌘[' : '⌘]';
  const dashOffset = (RING_CIRCUMFERENCE * (1 - clampedProgress)).toFixed(2);

  const pillClassName = [
    'hsw-edge-pill',
    isBack ? 'dir-back' : 'dir-forward',
    state.armed ? 'armed' : '',
    state.triggered ? 'triggered' : '',
    className ?? '',
  ]
    .filter(Boolean)
    .join(' ');

  const pillStyle = {
    '--swipe-progress': clampedProgress.toFixed(3),
  } as React.CSSProperties;

  const iconRing = React.createElement(
    'span',
    { className: 'hsw-icon-ring', 'aria-hidden': 'true' },
    React.createElement(
      'svg',
      {
        className: 'hsw-ring-svg',
        viewBox: '0 0 22 22',
      },
      React.createElement('circle', {
        className: 'hsw-ring-track',
        cx: 11,
        cy: 11,
        r: RING_RADIUS,
      }),
      React.createElement('circle', {
        className: 'hsw-ring-fill',
        cx: 11,
        cy: 11,
        r: RING_RADIUS,
        strokeDasharray: RING_CIRCUMFERENCE.toFixed(2),
        strokeDashoffset: dashOffset,
      }),
    ),
    React.createElement(
      'span',
      { className: 'hsw-chevron' },
      React.createElement(
        'svg',
        {
          width: 12,
          height: 12,
          viewBox: '0 0 24 24',
          fill: 'none',
          stroke: 'currentColor',
          strokeWidth: 2.1,
          strokeLinecap: 'round',
          strokeLinejoin: 'round',
        },
        React.createElement('path', {
          d: isBack ? 'M15 18l-6-6 6-6' : 'M9 18l6-6-6-6',
        }),
      ),
    ),
  );

  const labelNode = React.createElement('span', { className: 'hsw-label' }, label);
  const kbdNode = React.createElement('span', { className: 'hsw-kbd' }, shortcut);

  const children = isBack
    ? [iconRing, labelNode, kbdNode]
    : [kbdNode, labelNode, iconRing];

  return React.createElement(
    'div',
    {
      role: 'status',
      'aria-live': 'polite',
      'aria-label': `${label}（${shortcut}）`,
      className: pillClassName,
      style: pillStyle,
    },
    ...children,
  );
});

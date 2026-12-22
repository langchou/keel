/**
 * Right-side subthread overview sidebar ("总览") default state and transition helpers.
 *
 * The overview rail is positioned on the outer right edge of `ChildThreadStagePanel`
 * (never on the left between main chat and subtask content) and always defaults to
 * collapsed so opening any subtask detail immediately gives full width to the content.
 */
export const DEFAULT_SUBTHREAD_OVERVIEW_RAIL_OPEN = false;

/** Container inline-size threshold (px) where the right rail docks side-by-side instead of overlaying. */
export const SUBTHREAD_OVERVIEW_RAIL_DOCK_MIN_WIDTH = 720;

export interface SubthreadOverviewRailState {
  scopeKey: string | null;
  open: boolean;
}

export interface SubthreadOverviewRailToggleCopy {
  label: string;
  count: number;
  tooltip: string;
  ariaLabel: string;
}

export type SubthreadOverviewRailAction =
  | { type: 'toggle' }
  | { type: 'open' }
  | { type: 'close' }
  | { type: 'select_item'; containerWidthPx: number | null };

export function createInitialOverviewRailState(
  scopeKey: string | null = null,
): SubthreadOverviewRailState {
  return {
    scopeKey,
    open: DEFAULT_SUBTHREAD_OVERVIEW_RAIL_OPEN,
  };
}

/**
 * Synchronously derive whether the overview rail is effectively open for the current
 * parent conversation scope and child count. Changing parent scope or clearing the
 * child list immediately yields `false` on the very first render frame (zero 1-frame
 * flicker and zero follow-up effect layout pass).
 */
export function resolveEffectiveOverviewRailOpen(
  state: SubthreadOverviewRailState,
  currentScopeKey: string | null,
  childCount: number,
): boolean {
  if (childCount <= 0) return false;
  if (state.scopeKey !== currentScopeKey) return DEFAULT_SUBTHREAD_OVERVIEW_RAIL_OPEN;
  return state.open;
}

/**
 * Reconcile persisted component state after leaving a scope or clearing the child list
 * so returning via `A(open) -> B -> A` or `A(open) -> empty -> A` never resurrects a
 * stale expanded rail. Returns the exact same reference when no cleanup is needed.
 */
export function reconcileOverviewRailStateForScope(
  state: SubthreadOverviewRailState,
  currentScopeKey: string | null,
  childCount: number,
): SubthreadOverviewRailState {
  if (!state.open) return state;
  if (childCount <= 0 || state.scopeKey !== currentScopeKey) {
    return createInitialOverviewRailState(currentScopeKey);
  }
  return state;
}

/**
 * Pure state reducer for the collapsible right-side overview rail.
 */
export function reduceOverviewRailState(
  state: SubthreadOverviewRailState,
  currentScopeKey: string | null,
  childCount: number,
  action: SubthreadOverviewRailAction,
): SubthreadOverviewRailState {
  const effectiveOpen = resolveEffectiveOverviewRailOpen(state, currentScopeKey, childCount);
  let nextOpen = effectiveOpen;

  switch (action.type) {
    case 'toggle':
      nextOpen = childCount > 0 ? !effectiveOpen : false;
      break;
    case 'open':
      nextOpen = childCount > 0;
      break;
    case 'close':
      nextOpen = false;
      break;
    case 'select_item':
      if (
        action.containerWidthPx !== null &&
        action.containerWidthPx < SUBTHREAD_OVERVIEW_RAIL_DOCK_MIN_WIDTH
      ) {
        nextOpen = false;
      }
      break;
  }

  if (state.scopeKey === currentScopeKey && state.open === nextOpen) {
    return state;
  }
  return { scopeKey: currentScopeKey, open: nextOpen };
}

export function getSubthreadOverviewRailToggleCopy(
  open: boolean,
  totalCount: number,
): SubthreadOverviewRailToggleCopy {
  const safeCount = Number.isFinite(totalCount) ? Math.max(0, Math.floor(totalCount)) : 0;
  const actionLabel = open ? '收拢总览侧边栏' : '展开总览侧边栏';
  const tooltip = `${actionLabel}（共 ${safeCount} 个子任务）`;
  return {
    label: '总览',
    count: safeCount,
    tooltip,
    ariaLabel: tooltip,
  };
}

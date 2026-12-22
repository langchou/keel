import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  DEFAULT_SUBTHREAD_OVERVIEW_RAIL_OPEN,
  SUBTHREAD_OVERVIEW_RAIL_DOCK_MIN_WIDTH,
  createInitialOverviewRailState,
  getSubthreadOverviewRailToggleCopy,
  reconcileOverviewRailStateForScope,
  reduceOverviewRailState,
  resolveEffectiveOverviewRailOpen,
} from '../src/lib/subthreadOverviewRail.ts';

const CHILD_PANEL_PATH = new URL('../src/components/ChildThreadStagePanel.tsx', import.meta.url);
const COMPONENTS_CSS_PATH = new URL('../src/styles/components.css', import.meta.url);

test('subthread overview rail defaults to collapsed (expanded = false)', () => {
  assert.equal(DEFAULT_SUBTHREAD_OVERVIEW_RAIL_OPEN, false);
  assert.equal(SUBTHREAD_OVERVIEW_RAIL_DOCK_MIN_WIDTH, 720);

  const initial = createInitialOverviewRailState('parent-a');
  assert.deepEqual(initial, { scopeKey: 'parent-a', open: false });
  assert.equal(resolveEffectiveOverviewRailOpen(initial, 'parent-a', 5), false);
});

test('reduceOverviewRailState handles toggle, open/close, and subpixel width-aware item selection', () => {
  let state = createInitialOverviewRailState('parent-a');
  assert.equal(resolveEffectiveOverviewRailOpen(state, 'parent-a', 5), false);

  state = reduceOverviewRailState(state, 'parent-a', 5, { type: 'toggle' });
  assert.equal(resolveEffectiveOverviewRailOpen(state, 'parent-a', 5), true);

  // Wide docked mode (>= 720px): picking a sibling subtask keeps the right rail open
  const sameDocked = reduceOverviewRailState(state, 'parent-a', 5, {
    type: 'select_item',
    containerWidthPx: 860,
  });
  assert.equal(sameDocked, state);
  assert.equal(resolveEffectiveOverviewRailOpen(sameDocked, 'parent-a', 5), true);

  const exactBreakpoint = reduceOverviewRailState(state, 'parent-a', 5, {
    type: 'select_item',
    containerWidthPx: 720,
  });
  assert.equal(resolveEffectiveOverviewRailOpen(exactBreakpoint, 'parent-a', 5), true);

  // Subpixel narrow overlay drawer mode (719.6px < 720px): picking an item auto-collapses overlay
  state = reduceOverviewRailState(state, 'parent-a', 5, {
    type: 'select_item',
    containerWidthPx: 719.6,
  });
  assert.equal(resolveEffectiveOverviewRailOpen(state, 'parent-a', 5), false);

  state = reduceOverviewRailState(state, 'parent-a', 5, { type: 'open' });
  assert.equal(resolveEffectiveOverviewRailOpen(state, 'parent-a', 5), true);
  state = reduceOverviewRailState(state, 'parent-a', 5, {
    type: 'select_item',
    containerWidthPx: null,
  });
  assert.equal(resolveEffectiveOverviewRailOpen(state, 'parent-a', 5), true);

  state = reduceOverviewRailState(state, 'parent-a', 5, { type: 'close' });
  assert.equal(resolveEffectiveOverviewRailOpen(state, 'parent-a', 5), false);
  const idempotentClose = reduceOverviewRailState(state, 'parent-a', 5, { type: 'close' });
  assert.equal(idempotentClose, state);
});

test('resolveEffectiveOverviewRailOpen synchronously resets on parent switch (including null scope) and empty list without flicker', () => {
  const openInA = reduceOverviewRailState(createInitialOverviewRailState('parent-a'), 'parent-a', 3, {
    type: 'open',
  });
  assert.equal(resolveEffectiveOverviewRailOpen(openInA, 'parent-a', 3), true);

  // Same parent gaining another delegated child -> preserves user-opened state
  assert.equal(resolveEffectiveOverviewRailOpen(openInA, 'parent-a', 4), true);

  // Switching directly to parent B -> synchronously collapsed on frame 1 (no effect flicker)
  assert.equal(resolveEffectiveOverviewRailOpen(openInA, 'parent-b', 2), false);

  // Switching to/from null parentScopeKey -> synchronously collapsed
  assert.equal(resolveEffectiveOverviewRailOpen(openInA, null, 2), false);
  const openInNull = reduceOverviewRailState(createInitialOverviewRailState(null), null, 2, {
    type: 'open',
  });
  assert.equal(resolveEffectiveOverviewRailOpen(openInNull, 'parent-b', 2), false);

  // Empty child list -> always collapsed, and opening while empty stays collapsed
  assert.equal(resolveEffectiveOverviewRailOpen(openInA, 'parent-a', 0), false);
  const openWhileEmpty = reduceOverviewRailState(openInA, 'parent-a', 0, { type: 'toggle' });
  assert.equal(resolveEffectiveOverviewRailOpen(openWhileEmpty, 'parent-a', 0), false);

  // Toggling inside parent B starts cleanly from collapsed -> opens in parent B scope
  const toggledInB = reduceOverviewRailState(openInA, 'parent-b', 2, { type: 'toggle' });
  assert.deepEqual(toggledInB, { scopeKey: 'parent-b', open: true });

  // Round-trip A(open) -> B -> A must never resurrect stale open state
  const afterLeaveToB = reconcileOverviewRailStateForScope(openInA, 'parent-b', 2);
  assert.deepEqual(afterLeaveToB, { scopeKey: 'parent-b', open: false });
  assert.equal(resolveEffectiveOverviewRailOpen(afterLeaveToB, 'parent-a', 3), false);

  // Round-trip A(open) -> empty(0) -> A must never resurrect stale open state
  const afterEmpty = reconcileOverviewRailStateForScope(openInA, null, 0);
  assert.deepEqual(afterEmpty, { scopeKey: null, open: false });
  assert.equal(resolveEffectiveOverviewRailOpen(afterEmpty, 'parent-a', 1), false);

  // Already closed state returns exact same reference (zero extra renders)
  assert.equal(reconcileOverviewRailStateForScope(afterLeaveToB, 'parent-a', 3), afterLeaveToB);
});

test('getSubthreadOverviewRailToggleCopy formats restrained labels, counts, tooltips, and screen-reader labels', () => {
  const closed = getSubthreadOverviewRailToggleCopy(false, 33);
  assert.deepEqual(closed, {
    label: '总览',
    count: 33,
    tooltip: '展开总览侧边栏（共 33 个子任务）',
    ariaLabel: '展开总览侧边栏（共 33 个子任务）',
  });

  const opened = getSubthreadOverviewRailToggleCopy(true, 33);
  assert.deepEqual(opened, {
    label: '总览',
    count: 33,
    tooltip: '收拢总览侧边栏（共 33 个子任务）',
    ariaLabel: '收拢总览侧边栏（共 33 个子任务）',
  });

  assert.equal(getSubthreadOverviewRailToggleCopy(false, -5).count, 0);
  assert.equal(getSubthreadOverviewRailToggleCopy(false, Number.NaN).count, 0);
  assert.equal(getSubthreadOverviewRailToggleCopy(false, 3.9).count, 3);
});

test('ChildThreadStagePanel invariants: right-side rail, sync default-collapsed scope, memoized nav/cards, keyboard/focus a11y', () => {
  const src = fs.readFileSync(CHILD_PANEL_PATH, 'utf8');

  // Synchronous scope-derived collapsed default (no useEffect reset flicker)
  assert.ok(
    src.includes('createInitialOverviewRailState(parentScopeKey)') &&
      src.includes('resolveEffectiveOverviewRailOpen('),
    'overview rail must derive effective open state synchronously from scopeKey',
  );

  // DOM order inside .subthread-body: .subthread-main MUST appear strictly before .subthread-rail
  const bodyIdx = src.indexOf('className={`subthread-body');
  const mainIdx = src.indexOf('<div className="subthread-main">', bodyIdx);
  const railIdx = src.indexOf('className="subthread-rail"', bodyIdx);
  assert.ok(bodyIdx > 0 && mainIdx > bodyIdx && railIdx > mainIdx);

  // Conditional mount + data-side="right"
  assert.ok(src.includes('{overviewRailOpen && ('));
  assert.ok(src.includes('data-side="right"'));

  // Performance: React.memo SubthreadNavList + lazy switcher popover children + stable SubthreadOverviewCard callbacks
  assert.ok(src.includes('const SubthreadNavList = React.memo('));
  assert.ok(src.includes('{switcherOpen && ('));
  assert.ok(
    src.includes('onSelect={onSelectChild}') && src.includes('onOpenInMain={onOpenInMain}'),
    'SubthreadOverviewCard must receive stable callbacks to preserve React.memo',
  );

  // Accessible toggle button in both overview header and detail header + non-dangling aria-controls + aria-current
  const toggleUsages = src.match(/\{renderOverviewRailToggle\(\)\}/g) ?? [];
  assert.equal(toggleUsages.length, 2);
  assert.ok(src.includes('aria-expanded={overviewRailOpen}'));
  assert.ok(src.includes('aria-controls={overviewRailOpen ? overviewRailId : undefined}'));
  assert.ok(src.includes("aria-current={selectedChildId === null ? 'page' : undefined}"));
  assert.ok(src.includes("aria-current={isSelected ? 'page' : undefined}"));
  assert.ok(src.includes('PanelRightOpen') && src.includes('PanelRightClose'));

  // Subpixel width precision & keyboard Escape (with IME guard, non-focus-stealing) + focus management
  assert.ok(src.includes('getBoundingClientRect().width'));
  assert.ok(src.includes('reconcileOverviewRailStateForScope'));
  assert.ok(
    src.includes("e.key !== 'Escape'") &&
      src.includes('e.defaultPrevented') &&
      src.includes('e.isComposing') &&
      src.includes('composerIme.isComposingNow()') &&
      src.includes('closeOverviewRail(false)'),
  );
  assert.ok(src.includes('railCloseBtnRef.current?.focus'));
  assert.ok(src.includes('railToggleBtnRef.current.focus'));

  // Dedicated overview page and rail actions preserved
  assert.ok(src.includes('selectedChild === null ? ('));
  assert.ok(src.includes('className="subthread-overview"'));
  assert.ok(src.includes('<span>委派子任务</span>'));
  assert.ok(src.includes('<span>全部停止</span>'));
  assert.ok(src.includes('title="收拢总览侧边栏"'));
});

test('components.css invariants: right border-left, flex-wrap action bars, active hover specificity, theme-safe scrim', () => {
  const css = fs.readFileSync(COMPONENTS_CSS_PATH, 'utf8');
  const start = css.indexOf('.subthread-body {');
  const end = css.indexOf('/* Shared vertical nav item', start);
  assert.ok(start > 0 && end > start);
  const railCss = css.slice(start, end);

  assert.equal(railCss.includes('border-right:'), false);
  assert.ok(railCss.includes('border-left: 1px solid var(--line-soft);'));
  assert.ok(railCss.includes('right: 0;'));
  assert.ok(railCss.includes('flex: 0 0 240px;'));
  assert.equal(railCss.includes('rgb(var(--fg)'), false);
  assert.ok(
    railCss.includes('.btn.ghost.subthread-rail-toggle.active:hover:not(:disabled)'),
    'active toggle hover rule must beat .btn.ghost:hover:not(:disabled)',
  );

  // Action bars must be shrinkable + max-width: 100% so flex-wrap prevents right-edge button clipping
  const headActionsStart = css.indexOf('.subthread-head-actions {');
  const headActionsBlock = css.slice(headActionsStart, css.indexOf('}', headActionsStart) + 1);
  assert.ok(headActionsBlock.includes('flex: 0 1 auto;'));
  assert.ok(headActionsBlock.includes('max-width: 100%;'));
  assert.ok(headActionsBlock.includes('flex-wrap: wrap;'));
  assert.equal(headActionsBlock.includes('flex-shrink: 0;'), false);

  const overviewActionsStart = css.indexOf('.subthread-overview-actions {');
  const overviewActionsBlock = css.slice(
    overviewActionsStart,
    css.indexOf('}', overviewActionsStart) + 1,
  );
  assert.ok(overviewActionsBlock.includes('flex: 0 1 auto;'));
  assert.ok(overviewActionsBlock.includes('max-width: 100%;'));
  assert.ok(overviewActionsBlock.includes('flex-wrap: wrap;'));
});

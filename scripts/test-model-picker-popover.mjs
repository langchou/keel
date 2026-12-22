import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  DEFAULT_AGENT_COL_WIDTH,
  DEFAULT_POPOVER_GAP,
  DEFAULT_POPOVER_HEIGHT,
  DEFAULT_POPOVER_WIDTH,
  DEFAULT_VIEWPORT_MARGIN,
  MAX_STACKED_AGENT_HEIGHT,
  MIN_AGENT_COL_WIDTH,
  MIN_MODEL_COL_WIDTH,
  STACKED_POPOVER_HEIGHT,
  TWO_COL_MIN_WIDTH,
  computeModelPickerPopoverLayout,
  isSameModelPickerPopoverLayout,
} from '../src/lib/modelPickerPopoverLayout.ts';

function assertInsideViewport(layout, viewport, margin = DEFAULT_VIEWPORT_MARGIN) {
  assert.ok(Number.isFinite(layout.left), 'left must be finite');
  assert.ok(Number.isFinite(layout.top), 'top must be finite');
  assert.ok(Number.isFinite(layout.width), 'width must be finite');
  assert.ok(Number.isFinite(layout.height), 'height must be finite');
  const effectiveHMargin = Math.floor(Math.min(margin, Math.max(0, viewport.width) / 4));
  const effectiveVMargin = Math.floor(Math.min(margin, Math.max(0, viewport.height) / 4));
  assert.ok(layout.left >= effectiveHMargin, `left (${layout.left}) >= ${effectiveHMargin}`);
  assert.ok(
    layout.left + layout.width <= Math.max(0, viewport.width) - effectiveHMargin,
    `right edge (${layout.left + layout.width}) <= ${Math.max(0, viewport.width) - effectiveHMargin}`,
  );
  assert.ok(layout.top >= effectiveVMargin, `top (${layout.top}) >= ${effectiveVMargin}`);
  assert.ok(
    layout.top + layout.height <= Math.max(0, viewport.height) - effectiveVMargin,
    `bottom edge (${layout.top + layout.height}) <= ${Math.max(0, viewport.height) - effectiveVMargin}`,
  );
}

test('wide center pane (right stage closed) preserves exact 516x384 desktop two-column layout right-aligned to trigger', () => {
  const viewport = { width: 1440, height: 900 };
  const anchorRect = { left: 960, right: 1130, top: 825, bottom: 853, width: 170, height: 28 };
  const layout = computeModelPickerPopoverLayout({ anchorRect, viewport });

  assert.equal(layout.layout, 'two-col');
  assert.equal(layout.placement, 'top');
  assert.equal(layout.width, DEFAULT_POPOVER_WIDTH);
  assert.equal(layout.height, DEFAULT_POPOVER_HEIGHT);
  assert.equal(layout.agentColWidth, DEFAULT_AGENT_COL_WIDTH);
  assert.equal(layout.left, anchorRect.right - DEFAULT_POPOVER_WIDTH);
  assert.equal(layout.top, anchorRect.top - DEFAULT_POPOVER_GAP - DEFAULT_POPOVER_HEIGHT);
  assert.equal(layout.origin, 'bottom right');
  assert.equal(layout.anchorHidden, false);
  assertInsideViewport(layout, viewport);
});

test('narrow center pane with right Todos sidebar expanded (screenshot repro) floats unclipped in viewport coordinates', () => {
  // 1440px window: 244px left sidebar + ~540px middle chat pane + ~656px right Todos pane
  const viewport = { width: 1440, height: 900 };
  const anchorRect = { left: 490, right: 665, top: 825, bottom: 853, width: 175, height: 28 };
  const layout = computeModelPickerPopoverLayout({ anchorRect, viewport });

  assert.equal(layout.layout, 'two-col');
  assert.equal(layout.width, 516);
  assert.equal(layout.agentColWidth, 184);
  // Left edge extends cleanly past main-panel left boundary (244px) into viewport space at 149px without clipping
  assert.equal(layout.left, 149);
  assert.equal(layout.left + layout.width, anchorRect.right);
  assert.equal(layout.top, anchorRect.top - DEFAULT_POPOVER_GAP - DEFAULT_POPOVER_HEIGHT);
  assert.equal(layout.origin, 'bottom right');
  assertInsideViewport(layout, viewport);
});

test('narrow center pane with collapsed left sidebar clamps left edge cleanly instead of overflowing past x < 0', () => {
  // Left sidebar collapsed (52px), right Todos panel wide -> trigger right edge at 410px (< 516px)
  const viewport = { width: 1100, height: 800 };
  const anchorRect = { left: 260, right: 410, top: 725, bottom: 753, width: 150, height: 28 };
  const layout = computeModelPickerPopoverLayout({ anchorRect, viewport });

  assert.equal(layout.layout, 'two-col');
  assert.equal(layout.width, 516);
  assert.equal(layout.left, DEFAULT_VIEWPORT_MARGIN);
  assert.equal(layout.origin, 'bottom center');
  assertInsideViewport(layout, viewport);
});

test('start-aligned trigger near viewport right edge clamps right edge within safe margin', () => {
  const viewport = { width: 960, height: 760 };
  const anchorRect = { left: 740, right: 890, top: 690, bottom: 718, width: 150, height: 28 };
  const layout = computeModelPickerPopoverLayout({
    anchorRect,
    viewport,
    preferAlign: 'start',
  });

  assert.equal(layout.layout, 'two-col');
  assert.equal(layout.width, 516);
  assert.equal(layout.left + layout.width, viewport.width - DEFAULT_VIEWPORT_MARGIN);
  assert.equal(layout.origin, 'bottom right');
  assertInsideViewport(layout, viewport);
});

test('compact desktop viewport (444px..539px) converges popover width while preserving readable two-column proportions', () => {
  for (const vw of [520, 480, 444]) {
    const viewport = { width: vw, height: 720 };
    const anchorRect = {
      left: vw - 180,
      right: vw - 36,
      top: 650,
      bottom: 678,
      width: 144,
      height: 28,
    };
    const layout = computeModelPickerPopoverLayout({ anchorRect, viewport });

    assert.equal(layout.layout, 'two-col', `vw=${vw} must remain two-col`);
    assert.equal(layout.width, vw - DEFAULT_VIEWPORT_MARGIN * 2);
    assert.ok(layout.width >= TWO_COL_MIN_WIDTH);
    assert.ok(
      layout.agentColWidth >= MIN_AGENT_COL_WIDTH && layout.agentColWidth <= DEFAULT_AGENT_COL_WIDTH,
      `vw=${vw} agentColWidth=${layout.agentColWidth} within [${MIN_AGENT_COL_WIDTH}, ${DEFAULT_AGENT_COL_WIDTH}]`,
    );
    assert.ok(
      layout.width - layout.agentColWidth >= MIN_MODEL_COL_WIDTH,
      `vw=${vw} modelColWidth=${layout.width - layout.agentColWidth} >= ${MIN_MODEL_COL_WIDTH}`,
    );
    assertInsideViewport(layout, viewport);
  }
});

test('ultra-narrow viewport (< 444px) switches to stacked single-column layout without horizontal overflow', () => {
  for (const vw of [430, 390, 320, 260]) {
    const viewport = { width: vw, height: 680 };
    const anchorRect = {
      left: Math.max(16, vw - 160),
      right: vw - 24,
      top: 610,
      bottom: 638,
      width: 136,
      height: 28,
    };
    const layout = computeModelPickerPopoverLayout({ anchorRect, viewport });

    assert.equal(layout.layout, 'stacked', `vw=${vw} must switch to stacked`);
    assert.equal(layout.width, vw - DEFAULT_VIEWPORT_MARGIN * 2);
    assert.equal(layout.left, DEFAULT_VIEWPORT_MARGIN);
    assert.equal(layout.height, STACKED_POPOVER_HEIGHT);
    assert.ok(
      layout.agentColMaxHeight <= MAX_STACKED_AGENT_HEIGHT &&
        layout.agentColMaxHeight <= Math.floor(layout.height * 0.4),
    );
    assertInsideViewport(layout, viewport);
  }
});

test('short viewport shrinks popover height to stay above trigger without clipping top edge', () => {
  const viewport = { width: 1280, height: 420 };
  const anchorRect = { left: 720, right: 880, top: 345, bottom: 373, width: 160, height: 28 };
  const layout = computeModelPickerPopoverLayout({ anchorRect, viewport });

  assert.equal(layout.placement, 'top');
  assert.equal(layout.top, DEFAULT_VIEWPORT_MARGIN);
  assert.equal(layout.top + layout.height, anchorRect.top - DEFAULT_POPOVER_GAP);
  assert.equal(layout.height, 345 - DEFAULT_POPOVER_GAP - DEFAULT_VIEWPORT_MARGIN);
  assertInsideViewport(layout, viewport);
});

test('trigger near top edge flips placement to bottom with matching top transformOrigin', () => {
  const viewport = { width: 1280, height: 720 };
  const anchorRect = { left: 820, right: 980, top: 56, bottom: 84, width: 160, height: 28 };
  const layout = computeModelPickerPopoverLayout({ anchorRect, viewport });

  assert.equal(layout.placement, 'bottom');
  assert.equal(layout.top, anchorRect.bottom + DEFAULT_POPOVER_GAP);
  assert.equal(layout.height, DEFAULT_POPOVER_HEIGHT);
  assert.ok(layout.origin.startsWith('top '), `expected top origin, got ${layout.origin}`);
  assertInsideViewport(layout, viewport);
});

test('extreme tiny, zero, NaN, and offscreen inputs stay finite, clamped, and report anchorHidden accurately', () => {
  const tinyViewport = { width: 280, height: 240 };
  const midAnchor = { left: 100, right: 220, top: 105, bottom: 133, width: 120, height: 28 };
  const tinyLayout = computeModelPickerPopoverLayout({
    anchorRect: midAnchor,
    viewport: tinyViewport,
  });
  assert.equal(tinyLayout.layout, 'stacked');
  assert.equal(tinyLayout.anchorHidden, false);
  assertInsideViewport(tinyLayout, tinyViewport);

  const offscreen = computeModelPickerPopoverLayout({
    anchorRect: { left: 200, right: 320, top: -60, bottom: -32, width: 120, height: 28 },
    viewport: { width: 1200, height: 800 },
  });
  assert.equal(offscreen.anchorHidden, true);
  assertInsideViewport(offscreen, { width: 1200, height: 800 });

  const collapsed = computeModelPickerPopoverLayout({
    anchorRect: { left: 0, right: 0, top: 0, bottom: 0, width: 0, height: 0 },
    viewport: { width: 1200, height: 800 },
  });
  assert.equal(collapsed.anchorHidden, true);
  assertInsideViewport(collapsed, { width: 1200, height: 800 });

  const malformed = computeModelPickerPopoverLayout({
    anchorRect: {
      left: Number.NaN,
      right: Number.NaN,
      top: Number.NaN,
      bottom: Number.NaN,
      width: -10,
      height: -5,
    },
    viewport: { width: 0, height: 0 },
  });
  assert.equal(malformed.left, 0);
  assert.equal(malformed.top, 0);
  assert.equal(malformed.width, 0);
  assert.equal(malformed.height, 0);
  assert.equal(malformed.anchorHidden, true);
});

test('isSameModelPickerPopoverLayout short-circuits redundant state updates cleanly', () => {
  const a = computeModelPickerPopoverLayout({
    anchorRect: { left: 490, right: 665, top: 825, bottom: 853, width: 175, height: 28 },
    viewport: { width: 1440, height: 900 },
  });
  const b = { ...a };
  assert.equal(isSameModelPickerPopoverLayout(a, b), true);
  assert.equal(isSameModelPickerPopoverLayout(a, { ...a, left: a.left + 1 }), false);
  assert.equal(isSameModelPickerPopoverLayout(null, null), true);
  assert.equal(isSameModelPickerPopoverLayout(a, null), false);
});

test('preferPlacement bottom flips upward near bottom edge, respects custom topSafeMargin, fractional rects, and custom preferredWidth in stacked mode', () => {
  // preferPlacement: 'bottom' flips to 'top' when near bottom edge
  const viewport = { width: 1280, height: 720 };
  const bottomAnchor = { left: 720, right: 880, top: 640, bottom: 668, width: 160, height: 28 };
  const flippedUp = computeModelPickerPopoverLayout({
    anchorRect: bottomAnchor,
    viewport,
    preferPlacement: 'bottom',
  });
  assert.equal(flippedUp.placement, 'top');
  assert.equal(flippedUp.top, bottomAnchor.top - DEFAULT_POPOVER_GAP - DEFAULT_POPOVER_HEIGHT);
  assert.ok(flippedUp.origin.startsWith('bottom '));
  assertInsideViewport(flippedUp, viewport);

  // Custom topSafeMargin prevents overlapping a taller top chrome bar
  const shortViewport = { width: 1280, height: 420 };
  const withTopSafe = computeModelPickerPopoverLayout({
    anchorRect: { left: 720, right: 880, top: 345, bottom: 373, width: 160, height: 28 },
    viewport: shortViewport,
    topSafeMargin: 44,
  });
  assert.equal(withTopSafe.top, 44);
  assert.equal(withTopSafe.height, 345 - DEFAULT_POPOVER_GAP - 44);
  assert.ok(withTopSafe.top + withTopSafe.height <= shortViewport.height - DEFAULT_VIEWPORT_MARGIN);

  // Fractional/subpixel viewport and anchorRect stay strictly within viewport bounds
  const fractionalViewport = { width: 479.6, height: 500.4 };
  const fractionalLayout = computeModelPickerPopoverLayout({
    anchorRect: { left: 310.7, right: 462.3, top: 440.8, bottom: 468.9, width: 151.6, height: 28.1 },
    viewport: fractionalViewport,
  });
  assertInsideViewport(fractionalLayout, fractionalViewport);

  // Custom preferredWidth smaller than availableWidth in stacked mode is respected
  const stackedCustom = computeModelPickerPopoverLayout({
    anchorRect: { left: 220, right: 360, top: 580, bottom: 608, width: 140, height: 28 },
    viewport: { width: 390, height: 680 },
    preferredWidth: 300,
  });
  assert.equal(stackedCustom.layout, 'stacked');
  assert.equal(stackedCustom.width, 300);
  assertInsideViewport(stackedCustom, { width: 390, height: 680 });
});

test('structural invariants: ModelEffortPicker mounts via Portal with fixed viewport clamping & safe dismissal', () => {
  const pickerSrc = fs.readFileSync(
    new URL('../src/components/ModelEffortPicker.tsx', import.meta.url),
    'utf8',
  );
  assert.match(pickerSrc, /createPortal\(popoverNode,\s*document\.body\)/);
  assert.match(
    pickerSrc,
    /rootRef\.current\?\.contains\(target\)\s*\|\|\s*popoverRef\.current\?\.contains\(target\)/,
    'outside click must treat both trigger root and portaled popover as inside',
  );
  assert.match(pickerSrc, /useImeGuard/);
  assert.match(pickerSrc, /searchIme\.reset\(\)/);
  assert.match(pickerSrc, /document\.addEventListener\('keydown',\s*handleBubbleKeyDown\)/);
  assert.match(pickerSrc, /window\.addEventListener\('resize',\s*scheduleMeasure\)/);
  assert.match(pickerSrc, /window\.addEventListener\('scroll',\s*handleScroll,\s*true\)/);
  assert.match(pickerSrc, /popoverRef\.current && target instanceof Node && popoverRef\.current\.contains\(target\)/);

  const appSrc = fs.readFileSync(
    new URL('../src/App.tsx', import.meta.url),
    'utf8',
  );
  assert.match(
    appSrc,
    /const isOverlayBlocking = Boolean\([\s\S]*?agentMenuOpen \|\|/,
    'App.tsx isOverlayBlocking must include agentMenuOpen when model/agent picker is open',
  );
  assert.match(
    appSrc,
    /else if \(e\.key === 'Escape' && !e\.isComposing && e\.keyCode !== 229\)/,
    'App.tsx global Escape handler must ignore active IME composition',
  );

  const mepCss = fs.readFileSync(
    new URL('../src/styles/model-effort.css', import.meta.url),
    'utf8',
  );
  assert.match(mepCss, /\.mep-popover\.mep-popover-portal\s*\{[^}]*position:\s*fixed;/s);
  assert.match(mepCss, /\.mep-popover-portal\.is-stacked\s+\.mep-unified-grid/);
  assert.match(mepCss, /\.mep-manage-btn > svg\s*\{[^}]*flex-shrink:\s*0;/s);
  assert.match(mepCss, /\.mep-search > svg\s*\{[^}]*flex-shrink:\s*0;/s);
  assert.doesNotMatch(
    mepCss,
    /@media\s*\(max-width:\s*680px\)\s*\{[\s\S]*\.mep-popover\.unified-popover/,
    'media query must not override portal-managed unified-popover width/grid',
  );

  const composerCss = fs.readFileSync(
    new URL('../src/styles/composer-orca.css', import.meta.url),
    'utf8',
  );
  assert.doesNotMatch(
    composerCss,
    /\.orca-composer-picker-slot\s+\.mep-popover/,
    'legacy relative right:0 popover overrides in composer-orca.css must be removed',
  );
});

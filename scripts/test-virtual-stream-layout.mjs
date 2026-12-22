import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  computePrefixOffsets,
  computeScrollAnchorDelta,
  computeVisibleRange,
  hasRowOverlap,
  measureRowBoxHeight,
  shouldInvalidateWidthCache,
  shouldRemeasureRow,
} from '../src/lib/virtualStreamLayout.ts';

test('crossing virtualize threshold (40 -> 41) with tall Markdown table row eliminates overlap once measured', () => {
  const rowGap = 24;
  const items = Array.from({ length: 41 }, (_, i) => ({
    id: `m-${i}`,
    estimated: i === 39 ? 180 : 120,
    actual: i === 39 ? 542.4 : i === 40 ? 298.6 : 120,
  }));

  const cache = new Map();
  // Before measurement (estimated): row 39's real height 542.4px would overlap row 40!
  const before = computePrefixOffsets(
    items,
    (it) => it.id,
    cache,
    (it) => it.estimated,
    rowGap,
  );
  assert.equal(
    hasRowOverlap(
      before.offsets,
      items.map((i) => i.actual),
      rowGap,
    ),
    true,
    'unmeasured tall table row proves why missing measurement caused bubble overlap',
  );

  // After VirtualizedRow measures all visible rows upon virtualized false -> true transition:
  for (const it of items) {
    const measured = measureRowBoxHeight(it.actual);
    if (shouldRemeasureRow(cache.get(it.id), measured)) {
      cache.set(it.id, measured);
    }
  }

  const after = computePrefixOffsets(
    items,
    (it) => it.id,
    cache,
    (it) => it.estimated,
    rowGap,
  );
  assert.equal(
    hasRowOverlap(
      after.offsets,
      items.map((i) => i.actual),
      rowGap,
    ),
    false,
    'measured rows must maintain full rowGap with zero overlap',
  );
  assert.ok(after.offsets[40] >= after.offsets[39] + 543 + rowGap);
});

test('async image load and collapsible expansion push subsequent rows down without overlap', () => {
  const rowGap = 24;
  const items = [
    { id: 'a1', h: 310 },
    { id: 'u2', h: 96 }, // user bubble before screenshot image finishes loading
    { id: 'a3', h: 210 },
  ];
  const cache = new Map(items.map((it) => [it.id, measureRowBoxHeight(it.h)]));

  const initial = computePrefixOffsets(items, (it) => it.id, cache, () => 164, rowGap);
  assert.equal(initial.offsets[2], 310 + rowGap + 96 + rowGap);

  // Screenshot loads asynchronously inside u2: height grows 96 -> 348.2px
  const grownHeight = measureRowBoxHeight(348.2, 348.1);
  assert.equal(grownHeight, 349);
  assert.equal(shouldRemeasureRow(cache.get('u2'), grownHeight), true);
  cache.set('u2', grownHeight);

  const grown = computePrefixOffsets(items, (it) => it.id, cache, () => 164, rowGap);
  assert.equal(grown.offsets[2], 310 + rowGap + 349 + rowGap);
  assert.equal(hasRowOverlap(grown.offsets, [310, 348.2, 210], rowGap), false);

  // Thought/tool panel collapses in a1: height shrinks 310 -> 142px
  cache.set('a1', measureRowBoxHeight(142));
  const shrunk = computePrefixOffsets(items, (it) => it.id, cache, () => 164, rowGap);
  assert.equal(shrunk.offsets[1], 142 + rowGap);
  assert.equal(shrunk.offsets[2], 142 + rowGap + 349 + rowGap);
  assert.equal(hasRowOverlap(shrunk.offsets, [142, 348.2, 210], rowGap), false);
});

test('measureRowBoxHeight takes conservative ceil max of DOM rect and borderBoxSize', () => {
  assert.equal(measureRowBoxHeight(143.2, 143.0), 144);
  assert.equal(measureRowBoxHeight(143.0, 145.1), 146);
  assert.equal(measureRowBoxHeight(0, undefined), 0);
  assert.equal(measureRowBoxHeight(Number.NaN, -5), 0);
});

test('container width resize invalidation and above-viewport scroll anchor delta', () => {
  assert.equal(shouldInvalidateWidthCache(740, 740.5), false);
  assert.equal(shouldInvalidateWidthCache(740, 620), true);
  assert.equal(shouldInvalidateWidthCache(0, 740), false);

  // Row above viewport grows while user is scrolled up -> compensate scrollTop by +180
  assert.equal(
    computeScrollAnchorDelta({
      isVirtualized: true,
      isNearBottom: false,
      rowTop: 120,
      visibleTop: 800,
      oldHeight: 160,
      nextHeight: 340,
    }),
    180,
  );
  // Row below viewport top or user pinned near bottom -> zero scrollTop jump
  assert.equal(
    computeScrollAnchorDelta({
      isVirtualized: true,
      isNearBottom: true,
      rowTop: 120,
      visibleTop: 800,
      oldHeight: 160,
      nextHeight: 340,
    }),
    0,
  );
});

test('computeVisibleRange slices O(log N) window cleanly with overscan', () => {
  const items = Array.from({ length: 100 }, (_, i) => ({ id: `k-${i}` }));
  const cache = new Map(items.map((it) => [it.id, 100]));
  const { offsets } = computePrefixOffsets(items, (it) => it.id, cache, () => 100, 20);
  const [start, end] = computeVisibleRange(offsets, items.length, true, 1200, 600, 4);
  assert.ok(start <= 10 && start >= 5);
  assert.ok(end >= 15 && end <= 21);
});

test('VirtualizedRow layout effect tracks isMeasuring & measureEpoch for 40 -> 41 transition', () => {
  const src = fs.readFileSync(
    new URL('../src/components/VirtualizedStreamList.tsx', import.meta.url),
    'utf8',
  );
  assert.match(
    src,
    /\[itemKey,\s*index,\s*isMeasuring,\s*measureEpoch,\s*reportHeight\]/,
    'VirtualizedRow ResizeObserver effect must re-run when entering virtualized mode or resetting epoch',
  );
});

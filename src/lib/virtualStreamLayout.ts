/**
 * Pure layout, height-measurement, and offset-prefix helpers for `<VirtualizedStreamList />`.
 * Extracted from JSX so all virtualization invariants (zero row overlap, subpixel rounding,
 * width-change invalidation, and scroll-anchor compensation) are unit-tested directly.
 */

export const MIN_VIRTUAL_ROW_HEIGHT = 24;
export const ROW_MEASURE_EPSILON_PX = 0.5;
export const WIDTH_INVALIDATE_EPSILON_PX = 2;

/**
 * Compute a safe integer pixel height for a measured row box.
 * Uses `Math.ceil(Math.max(rectHeight, borderBoxBlockSize))` so prefix offsets
 * never underestimate the actual rendered height by a fractional pixel.
 */
export function measureRowBoxHeight(
  rectHeight: number,
  borderBoxBlockSize?: number | null,
): number {
  const rect = Number.isFinite(rectHeight) && rectHeight > 0 ? rectHeight : 0;
  const border =
    typeof borderBoxBlockSize === 'number' &&
    Number.isFinite(borderBoxBlockSize) &&
    borderBoxBlockSize > 0
      ? borderBoxBlockSize
      : 0;
  const best = Math.max(rect, border);
  return best > 0 ? Math.ceil(best) : 0;
}

/**
 * Returns `true` when `nextHeight` is valid and differs enough from `prevHeight`
 * (or has not yet been measured) to warrant updating the offset prefix table.
 */
export function shouldRemeasureRow(
  prevHeight: number | undefined,
  nextHeight: number,
  epsilon: number = ROW_MEASURE_EPSILON_PX,
): boolean {
  if (!Number.isFinite(nextHeight) || nextHeight <= 0) return false;
  if (prevHeight === undefined) return true;
  return Math.abs(nextHeight - prevHeight) >= epsilon;
}

/**
 * Returns `true` when the list container width changed enough that cached
 * offscreen wrapped-text / Markdown-table heights must be invalidated.
 */
export function shouldInvalidateWidthCache(
  prevWidth: number,
  nextWidth: number,
  epsilon: number = WIDTH_INVALIDATE_EPSILON_PX,
): boolean {
  if (!Number.isFinite(prevWidth) || !Number.isFinite(nextWidth)) return false;
  if (prevWidth <= 0 || nextWidth <= 0) return false;
  return Math.abs(nextWidth - prevWidth) >= epsilon;
}

export interface PrefixOffsetLayout {
  offsets: number[];
  totalHeight: number;
  keys: string[];
}

/**
 * Build monotonic prefix offsets (`offsets[i]` = top of row `i`, `offsets[n]` = totalHeight)
 * with guaranteed `rowGap` spacing between adjacent rows.
 */
export function computePrefixOffsets<T>(
  items: readonly T[],
  resolveKey: (item: T, index: number) => string,
  heightCache: ReadonlyMap<string, number>,
  estimateHeight: (item: T, index: number) => number,
  rowGap: number,
): PrefixOffsetLayout {
  const n = items.length;
  const offsets = new Array<number>(n + 1);
  const keys = new Array<string>(n);
  let acc = 0;
  offsets[0] = 0;

  for (let i = 0; i < n; i += 1) {
    const item = items[i];
    const key = resolveKey(item, i);
    keys[i] = key;
    const cached = heightCache.get(key);
    const rawHeight = cached ?? estimateHeight(item, i);
    const safeHeight = Math.max(
      MIN_VIRTUAL_ROW_HEIGHT,
      Number.isFinite(rawHeight) ? Math.ceil(rawHeight) : MIN_VIRTUAL_ROW_HEIGHT,
    );
    acc += safeHeight;
    if (i < n - 1) {
      acc += rowGap;
    }
    offsets[i + 1] = acc;
  }

  return { offsets, totalHeight: acc, keys };
}

/** Find first item index whose bottom edge exceeds `targetTop`. */
export function findStartIndex(offsets: readonly number[], targetTop: number): number {
  const count = offsets.length - 1;
  if (count <= 0) return 0;
  let lo = 0;
  let hi = count - 1;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (offsets[mid + 1] <= targetTop) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  return lo;
}

/** Find last item index whose top edge is below `targetBottom`. */
export function findEndIndex(offsets: readonly number[], targetBottom: number): number {
  const count = offsets.length - 1;
  if (count <= 0) return 0;
  let lo = 0;
  let hi = count - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >>> 1;
    if (offsets[mid] <= targetBottom) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  return lo;
}

export function computeVisibleRange(
  offsets: readonly number[],
  itemCount: number,
  isVirtualized: boolean,
  visibleTop: number,
  viewportHeight: number,
  overscan: number,
): [number, number] {
  if (!isVirtualized || itemCount <= 0) {
    return [0, Math.max(0, itemCount - 1)];
  }
  const safeTop = Math.max(0, visibleTop);
  const visibleBottom = safeTop + Math.max(0, viewportHeight);
  const rawStart = findStartIndex(offsets, safeTop);
  const rawEnd = findEndIndex(offsets, visibleBottom);
  return [
    Math.max(0, rawStart - overscan),
    Math.min(itemCount - 1, rawEnd + overscan),
  ];
}

export function computeScrollAnchorDelta(params: {
  isVirtualized: boolean;
  isNearBottom: boolean;
  rowTop: number;
  visibleTop: number;
  oldHeight: number;
  nextHeight: number;
}): number {
  if (!params.isVirtualized || params.isNearBottom) return 0;
  const delta = params.nextHeight - params.oldHeight;
  if (Math.abs(delta) < 1) return 0;
  return params.rowTop < params.visibleTop ? delta : 0;
}

/**
 * Invariant check: returns `true` if any row's rendered bottom (`offsets[i] + actualHeights[i]`)
 * overlaps the next row's top (`offsets[i + 1]`) or encroaches into the `minGap` spacing.
 */
export function hasRowOverlap(
  offsets: readonly number[],
  actualHeights: readonly number[],
  minGap: number = 0,
): boolean {
  for (let i = 0; i < actualHeights.length - 1; i += 1) {
    const rowBottom = offsets[i] + actualHeights[i];
    const nextTop = offsets[i + 1];
    if (rowBottom + minGap > nextTop) {
      return true;
    }
  }
  return false;
}

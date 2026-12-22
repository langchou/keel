export type PopoverHorizontalAlign = 'start' | 'end';
export type PopoverVerticalPlacement = 'top' | 'bottom';
export type PopoverLayoutMode = 'two-col' | 'stacked';
export type PopoverTransformOrigin =
  | 'top left'
  | 'top center'
  | 'top right'
  | 'bottom left'
  | 'bottom center'
  | 'bottom right';

export interface TriggerRect {
  left: number;
  right: number;
  top: number;
  bottom: number;
  width: number;
  height: number;
}

export interface ViewportSize {
  width: number;
  height: number;
}

export interface ModelPickerPopoverLayoutOptions {
  anchorRect: TriggerRect;
  viewport: ViewportSize;
  /** Preferred horizontal edge alignment against trigger ('end' = align right edges) */
  preferAlign?: PopoverHorizontalAlign;
  /** Preferred vertical side relative to trigger ('top' = open upward above trigger) */
  preferPlacement?: PopoverVerticalPlacement;
  /** Gap in px between trigger edge and popover edge */
  gap?: number;
  /** Minimum horizontal/bottom breathing margin from viewport edges in px */
  viewportMargin?: number;
  /** Minimum top breathing margin from viewport top edge in px */
  topSafeMargin?: number;
  /** Preferred width in px for desktop two-column layout */
  preferredWidth?: number;
  /** Preferred height in px for desktop two-column layout */
  preferredHeight?: number;
  /** Preferred height in px when collapsed into stacked single-column layout */
  stackedPreferredHeight?: number;
  /** Minimum usable height before preferring to flip or overlap trigger on tiny viewports */
  minHeight?: number;
  /** Minimum popover width required to preserve side-by-side two-column layout */
  twoColMinWidth?: number;
  /** Preferred left engine column width on desktop */
  preferredAgentColWidth?: number;
  /** Minimum left engine column width in compact two-column mode */
  minAgentColWidth?: number;
  /** Minimum right model column width in compact two-column mode */
  minModelColWidth?: number;
}

export interface ModelPickerPopoverLayout {
  left: number;
  top: number;
  width: number;
  height: number;
  layout: PopoverLayoutMode;
  placement: PopoverVerticalPlacement;
  origin: PopoverTransformOrigin;
  agentColWidth: number;
  agentColMaxHeight: number;
  /** True when trigger has collapsed (0x0) or scrolled completely out of the viewport */
  anchorHidden: boolean;
}

export const DEFAULT_POPOVER_WIDTH = 516;
export const DEFAULT_POPOVER_HEIGHT = 384;
export const STACKED_POPOVER_HEIGHT = 440;
export const DEFAULT_MIN_POPOVER_HEIGHT = 220;
export const MIN_NON_OVERLAP_HEIGHT = 160;
export const TWO_COL_MIN_WIDTH = 420;
export const DEFAULT_AGENT_COL_WIDTH = 184;
export const MIN_AGENT_COL_WIDTH = 148;
export const MIN_MODEL_COL_WIDTH = 256;
export const DEFAULT_POPOVER_GAP = 10;
export const DEFAULT_VIEWPORT_MARGIN = 12;
export const MAX_STACKED_AGENT_HEIGHT = 170;

function safeNonNegative(value: number, fallback = 0): number {
  if (!Number.isFinite(value)) return fallback;
  return Math.max(0, value);
}

function safeFinite(value: number, fallback = 0): number {
  return Number.isFinite(value) ? value : fallback;
}

function clamp(value: number, min: number, max: number): number {
  if (max < min) return min;
  return Math.min(Math.max(value, min), max);
}

function resolveTransformOrigin(
  placement: PopoverVerticalPlacement,
  anchorCenterX: number,
  left: number,
  width: number,
): PopoverTransformOrigin {
  const vertical: 'top' | 'bottom' = placement === 'top' ? 'bottom' : 'top';
  if (width <= 0) return `${vertical} center`;
  const ratio = (anchorCenterX - left) / width;
  const horizontal: 'left' | 'center' | 'right' =
    ratio <= 0.33 ? 'left' : ratio >= 0.67 ? 'right' : 'center';
  return `${vertical} ${horizontal}`;
}

/**
 * Pure viewport-clamped positioning & responsive column-allocation calculator
 * for the ModelEffortPicker floating portal popover.
 *
 * Guarantees for all finite viewports:
 * - left >= 0 && left + width <= viewport.width
 * - top >= 0 && top + height <= viewport.height
 * - zero parent-container clipping when rendered in a top-level fixed portal
 */
export function computeModelPickerPopoverLayout(
  options: ModelPickerPopoverLayoutOptions,
): ModelPickerPopoverLayout {
  const vw = safeNonNegative(options.viewport.width);
  const vh = safeNonNegative(options.viewport.height);

  const anchorLeft = safeFinite(options.anchorRect.left);
  const anchorWidth = safeNonNegative(options.anchorRect.width);
  const anchorRight = Number.isFinite(options.anchorRect.right)
    ? Math.max(anchorLeft, options.anchorRect.right)
    : anchorLeft + anchorWidth;
  const anchorTop = safeFinite(options.anchorRect.top);
  const anchorHeight = safeNonNegative(options.anchorRect.height);
  const anchorBottom = Number.isFinite(options.anchorRect.bottom)
    ? Math.max(anchorTop, options.anchorRect.bottom)
    : anchorTop + anchorHeight;

  const preferAlign = options.preferAlign ?? 'end';
  const preferPlacement = options.preferPlacement ?? 'top';
  const gap = safeNonNegative(options.gap ?? DEFAULT_POPOVER_GAP, DEFAULT_POPOVER_GAP);
  const rawMargin = safeNonNegative(
    options.viewportMargin ?? DEFAULT_VIEWPORT_MARGIN,
    DEFAULT_VIEWPORT_MARGIN,
  );
  const rawTopMargin = safeNonNegative(
    options.topSafeMargin ?? rawMargin,
    rawMargin,
  );

  const preferredWidth = safeNonNegative(
    options.preferredWidth ?? DEFAULT_POPOVER_WIDTH,
    DEFAULT_POPOVER_WIDTH,
  );
  const preferredHeight = safeNonNegative(
    options.preferredHeight ?? DEFAULT_POPOVER_HEIGHT,
    DEFAULT_POPOVER_HEIGHT,
  );
  const stackedPreferredHeight = safeNonNegative(
    options.stackedPreferredHeight ?? STACKED_POPOVER_HEIGHT,
    STACKED_POPOVER_HEIGHT,
  );
  const minHeight = safeNonNegative(
    options.minHeight ?? DEFAULT_MIN_POPOVER_HEIGHT,
    DEFAULT_MIN_POPOVER_HEIGHT,
  );
  const twoColMinWidth = safeNonNegative(
    options.twoColMinWidth ?? TWO_COL_MIN_WIDTH,
    TWO_COL_MIN_WIDTH,
  );
  const preferredAgentColWidth = safeNonNegative(
    options.preferredAgentColWidth ?? DEFAULT_AGENT_COL_WIDTH,
    DEFAULT_AGENT_COL_WIDTH,
  );
  const minAgentColWidth = safeNonNegative(
    options.minAgentColWidth ?? MIN_AGENT_COL_WIDTH,
    MIN_AGENT_COL_WIDTH,
  );
  const minModelColWidth = safeNonNegative(
    options.minModelColWidth ?? MIN_MODEL_COL_WIDTH,
    MIN_MODEL_COL_WIDTH,
  );

  const anchorCollapsed = anchorWidth <= 0 && anchorHeight <= 0;
  const anchorOffscreen =
    anchorRight <= 0 || anchorLeft >= vw || anchorBottom <= 0 || anchorTop >= vh;
  const anchorHidden = anchorCollapsed || anchorOffscreen;

  // Horizontal bounds & responsive width convergence
  const hMargin = Math.floor(Math.min(rawMargin, vw / 4));
  const availableWidth = Math.floor(Math.max(0, vw - hMargin * 2));
  const layout: PopoverLayoutMode =
    availableWidth >= twoColMinWidth ? 'two-col' : 'stacked';
  const width = Math.floor(Math.min(preferredWidth, availableWidth));

  let agentColWidth = width;
  if (layout === 'two-col') {
    const maxAgentW = Math.max(minAgentColWidth, width - minModelColWidth);
    const ratio = preferredWidth > 0 ? preferredAgentColWidth / preferredWidth : 0.36;
    const rawAgentW =
      width >= preferredWidth ? preferredAgentColWidth : Math.round(width * ratio);
    const upperBound = Math.min(width, preferredAgentColWidth, maxAgentW);
    const lowerBound = Math.min(minAgentColWidth, upperBound);
    agentColWidth = Math.round(clamp(rawAgentW, lowerBound, upperBound));
  }

  const idealLeft = preferAlign === 'end' ? anchorRight - width : anchorLeft;
  const minLeft = hMargin;
  const maxLeft = Math.max(minLeft, Math.floor(vw - hMargin - width));
  const left = Math.round(clamp(idealLeft, minLeft, maxLeft));

  // Vertical placement, flip, height & top clamping
  const topMargin = Math.floor(Math.min(rawTopMargin, vh / 4));
  const bottomMargin = Math.floor(Math.min(rawMargin, vh / 4));
  const maxViewportHeight = Math.floor(Math.max(0, vh - topMargin - bottomMargin));

  const targetPreferredHeight =
    layout === 'stacked' ? stackedPreferredHeight : preferredHeight;
  const effectiveMinHeight = Math.min(minHeight, targetPreferredHeight, maxViewportHeight);

  const spaceAbove = Math.floor(Math.max(0, anchorTop - gap - topMargin));
  const spaceBelow = Math.floor(Math.max(0, vh - anchorBottom - gap - bottomMargin));

  let placement: PopoverVerticalPlacement = preferPlacement;
  if (preferPlacement === 'top') {
    if (spaceAbove < effectiveMinHeight && spaceBelow > spaceAbove) {
      placement = 'bottom';
    }
  } else if (spaceBelow < effectiveMinHeight && spaceAbove > spaceBelow) {
    placement = 'top';
  }

  const availableSideHeight = placement === 'top' ? spaceAbove : spaceBelow;
  let height: number;
  if (availableSideHeight >= MIN_NON_OVERLAP_HEIGHT) {
    height = Math.floor(Math.min(targetPreferredHeight, availableSideHeight, maxViewportHeight));
  } else {
    // Ultra-short viewport fallback: allow usable height clamped strictly within viewport
    const fallbackHeight = Math.max(availableSideHeight, effectiveMinHeight);
    height = Math.floor(Math.min(targetPreferredHeight, fallbackHeight, maxViewportHeight));
  }

  const idealTop =
    placement === 'top' ? anchorTop - gap - height : anchorBottom + gap;
  const maxTop = Math.max(topMargin, Math.floor(vh - bottomMargin - height));
  const top = Math.round(clamp(idealTop, topMargin, maxTop));

  const agentColMaxHeight =
    layout === 'stacked'
      ? Math.floor(Math.min(MAX_STACKED_AGENT_HEIGHT, height * 0.4))
      : height;

  const anchorCenterX = (anchorLeft + anchorRight) / 2;
  const origin = resolveTransformOrigin(placement, anchorCenterX, left, width);

  return {
    left,
    top,
    width,
    height,
    layout,
    placement,
    origin,
    agentColWidth,
    agentColMaxHeight,
    anchorHidden,
  };
}

export function isSameModelPickerPopoverLayout(
  a: ModelPickerPopoverLayout | null,
  b: ModelPickerPopoverLayout | null,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.left === b.left &&
    a.top === b.top &&
    a.width === b.width &&
    a.height === b.height &&
    a.layout === b.layout &&
    a.placement === b.placement &&
    a.origin === b.origin &&
    a.agentColWidth === b.agentColWidth &&
    a.agentColMaxHeight === b.agentColMaxHeight &&
    a.anchorHidden === b.anchorHidden
  );
}

/**
 * Zero-dependency toast queue deduplication, throttling, and capacity capping.
 *
 * Designed as a drop-in backing engine for App.tsx's `notify` + `ToastRack`:
 * - Deduplicates incoming toasts with the same `dedupeKey` (or exact same
 *   `text` + `tone` when `dedupeKey` is omitted) by replacing/refreshing the
 *   existing toast in place while preserving its stable numeric `id` (avoiding
 *   AnimatePresence remount flicker) and resetting its auto-dismiss timer.
 * - Caps concurrent visible toasts at `MAX_VISIBLE_TOASTS` (default 3),
 *   evicting the oldest non-error toast first so warnings/errors stay visible.
 */

export type ToastTone = 'emerald' | 'amber' | 'ok' | 'warn';

export const MAX_VISIBLE_TOASTS = 3;
export const DEFAULT_TOAST_DURATION_MS = 2800;
export const DEFAULT_TOAST_THROTTLE_MS = 120;

export interface ToastItem {
  /** Stable numeric identifier compatible with ToastRack and Framer Motion keys. */
  id: number;
  text: string;
  tone: ToastTone;
  /** Canonical deduplication key (explicit dedupeKey or `${tone}::${text}`). */
  dedupeKey: string;
  /** Timestamp (ms) when this toast first entered the visible queue. */
  createdAt: number;
  /** Timestamp (ms) when this toast was created or last refreshed. */
  updatedAt: number;
  /** How many times this toast has been triggered while visible. */
  count: number;
}

export interface ToastInput {
  text: string;
  tone?: ToastTone;
  dedupeKey?: string;
  /** Optional explicit numeric ID (useful for deterministic tests). */
  id?: number;
  /** Optional timestamp (ms) override (useful for deterministic tests). */
  now?: number;
}

export interface ToastPushOptions {
  dedupeKey?: string;
  durationMs?: number;
}

export interface UpsertToastResult {
  /** Updated visible toast list after deduplication and capacity capping. */
  items: ToastItem[];
  /** The inserted or in-place refreshed toast item. */
  toast: ToastItem;
  /** True when an existing toast matched `dedupeKey` and was refreshed in place. */
  deduped: boolean;
  /** True when text or tone visibly changed (always true for newly inserted toasts). */
  contentChanged: boolean;
  /** IDs of toasts evicted to satisfy `maxVisible`. */
  evictedIds: number[];
}

export type ToastTimerHandle = ReturnType<typeof setTimeout>;

export interface ToastControllerOptions {
  /** Maximum concurrent visible toasts. Defaults to MAX_VISIBLE_TOASTS (3). */
  maxVisible?: number;
  /** Default auto-dismiss duration in ms. Defaults to 2800ms. */
  defaultDurationMs?: number;
  /**
   * Minimum interval (ms) between subscriber re-emissions for identical in-place
   * refreshes (same dedupeKey, text, and tone). Dismiss timers are always reset
   * even inside the throttle window. Defaults to 120ms; set 0 to disable.
   */
  throttleMs?: number;
  /** Optional initial listener invoked whenever the visible list changes. */
  onChange?: (items: ToastItem[]) => void;
  /** Injectable clock for unit tests. Defaults to `Date.now`. */
  now?: () => number;
  /** Injectable timer scheduler for unit tests. */
  setTimer?: (fn: () => void, ms: number) => ToastTimerHandle;
  /** Injectable timer canceller for unit tests. */
  clearTimer?: (handle: ToastTimerHandle) => void;
}

export interface ToastController {
  /** Push a new toast or refresh an existing matching toast in place. */
  push: (text: string, tone?: ToastTone, options?: ToastPushOptions) => ToastItem;
  /** Dismiss a toast by numeric `id` or string `dedupeKey`. */
  dismiss: (idOrDedupeKey: number | string) => void;
  /** Clear all visible toasts and cancel all pending auto-dismiss timers. */
  clear: () => void;
  /** Return the current visible toast list snapshot. */
  getItems: () => ToastItem[];
  /** Subscribe to visible list changes; returns an unsubscribe callback. */
  subscribe: (listener: (items: ToastItem[]) => void) => () => void;
  /** Cancel pending timers and clear state (safe to reuse after StrictMode remount). */
  dispose: () => void;
}

let fallbackToastIdSeq = 1;

function normalizeMaxVisible(maxVisible: number): number {
  if (!Number.isFinite(maxVisible) || maxVisible < 1) {
    return MAX_VISIBLE_TOASTS;
  }
  return Math.floor(maxVisible);
}

/**
 * Returns true when a toast represents a warning or error that should be
 * preserved ahead of routine success/info toasts during capacity eviction.
 */
export function isErrorOrWarnToast(tone: ToastTone): boolean {
  return tone === 'amber' || tone === 'warn';
}

/**
 * Compute the canonical deduplication key for a toast.
 * Explicit `dedupeKey` wins; otherwise exact `tone` + `text` are combined.
 */
export function resolveToastDedupeKey(
  text: string,
  tone: ToastTone,
  dedupeKey?: string,
): string {
  const explicit = dedupeKey?.trim();
  if (explicit) return explicit;
  return `${tone}::${text}`;
}

function allocateToastId(existing: readonly ToastItem[], requestedId?: number): number {
  if (typeof requestedId === 'number' && Number.isFinite(requestedId)) {
    if (requestedId >= fallbackToastIdSeq) {
      fallbackToastIdSeq = Math.floor(requestedId) + 1;
    }
    return requestedId;
  }
  let maxExisting = 0;
  for (const item of existing) {
    if (item.id > maxExisting) maxExisting = item.id;
  }
  const nextId = Math.max(fallbackToastIdSeq, maxExisting + 1);
  fallbackToastIdSeq = nextId + 1;
  return nextId;
}

/**
 * Pick the index of the best eviction victim from `list`:
 * 1. Oldest non-error toast (`!isErrorOrWarnToast(t.tone)`) by `updatedAt`
 *    (ties broken by earliest insertion index).
 * 2. If every candidate is an error/warning toast, oldest overall by `updatedAt`
 *    (ties broken by earliest insertion index).
 *
 * `excludeId` protects an in-place refreshed toast from being evicted if `list`
 * was already oversized before the upsert.
 */
function pickEvictionIndex(list: readonly ToastItem[], excludeId?: number): number {
  let bestNonErrorIdx = -1;
  let bestNonErrorTs = Number.POSITIVE_INFINITY;
  let bestAnyIdx = -1;
  let bestAnyTs = Number.POSITIVE_INFINITY;

  for (let i = 0; i < list.length; i += 1) {
    const item = list[i];
    if (excludeId !== undefined && item.id === excludeId) continue;

    if (item.updatedAt < bestAnyTs) {
      bestAnyTs = item.updatedAt;
      bestAnyIdx = i;
    }
    if (!isErrorOrWarnToast(item.tone) && item.updatedAt < bestNonErrorTs) {
      bestNonErrorTs = item.updatedAt;
      bestNonErrorIdx = i;
    }
  }

  if (bestNonErrorIdx >= 0) return bestNonErrorIdx;
  if (bestAnyIdx >= 0) return bestAnyIdx;
  return 0;
}

/**
 * Pure state transition that inserts or refreshes an incoming toast in place
 * while enforcing `maxVisible` capacity (evicting oldest non-error toast first).
 */
export function upsertToast(
  current: readonly ToastItem[],
  incoming: ToastInput | ToastItem,
  maxVisible: number = MAX_VISIBLE_TOASTS,
): UpsertToastResult {
  const safeMax = normalizeMaxVisible(maxVisible);
  const tone: ToastTone = incoming.tone ?? 'emerald';
  const text = incoming.text;
  const dedupeKey = resolveToastDedupeKey(text, tone, incoming.dedupeKey);
  const now =
    'updatedAt' in incoming && typeof incoming.updatedAt === 'number'
      ? incoming.updatedAt
      : 'now' in incoming && typeof incoming.now === 'number'
      ? incoming.now
      : Date.now();

  const existingIdx = current.findIndex((t) => t.dedupeKey === dedupeKey);
  const evictedIds: number[] = [];

  if (existingIdx >= 0) {
    const prev = current[existingIdx];
    const contentChanged = prev.text !== text || prev.tone !== tone;
    const refreshed: ToastItem = {
      ...prev,
      text,
      tone,
      dedupeKey,
      updatedAt: now,
      count: prev.count + 1,
    };

    const next = current.slice();
    next[existingIdx] = refreshed;

    while (next.length > safeMax) {
      const evictIdx = pickEvictionIndex(next, refreshed.id);
      const [removed] = next.splice(evictIdx, 1);
      if (removed) evictedIds.push(removed.id);
    }

    return {
      items: next,
      toast: refreshed,
      deduped: true,
      contentChanged,
      evictedIds,
    };
  }

  const next = current.slice();
  while (next.length >= safeMax) {
    const evictIdx = pickEvictionIndex(next);
    const [removed] = next.splice(evictIdx, 1);
    if (removed) evictedIds.push(removed.id);
  }

  const id = allocateToastId(current, incoming.id);
  const createdAt =
    'createdAt' in incoming && typeof incoming.createdAt === 'number'
      ? incoming.createdAt
      : now;
  const count =
    'count' in incoming && typeof incoming.count === 'number' && incoming.count >= 1
      ? incoming.count
      : 1;

  const created: ToastItem = {
    id,
    text,
    tone,
    dedupeKey,
    createdAt,
    updatedAt: now,
    count,
  };

  next.push(created);

  return {
    items: next,
    toast: created,
    deduped: false,
    contentChanged: true,
    evictedIds,
  };
}

/**
 * Pure helper returning the merged visible toast array after deduplication
 * and capacity eviction.
 */
export function mergeToastList(
  current: readonly ToastItem[],
  incoming: ToastInput | ToastItem,
  maxVisible: number = MAX_VISIBLE_TOASTS,
): ToastItem[] {
  return upsertToast(current, incoming, maxVisible).items;
}

/**
 * Stateful, unit-testable toast controller that manages deduplication,
 * capacity eviction, timer resets on in-place refresh, and burst throttling.
 */
export function createToastController(
  options: ToastControllerOptions = {},
): ToastController {
  const maxVisible = normalizeMaxVisible(options.maxVisible ?? MAX_VISIBLE_TOASTS);
  const defaultDurationMs =
    typeof options.defaultDurationMs === 'number' && Number.isFinite(options.defaultDurationMs)
      ? options.defaultDurationMs
      : DEFAULT_TOAST_DURATION_MS;
  const throttleMs =
    typeof options.throttleMs === 'number' && Number.isFinite(options.throttleMs) && options.throttleMs >= 0
      ? options.throttleMs
      : DEFAULT_TOAST_THROTTLE_MS;
  const nowFn = options.now ?? (() => Date.now());
  const setTimerFn =
    options.setTimer ??
    ((fn: () => void, ms: number) => globalThis.setTimeout(fn, ms));
  const clearTimerFn =
    options.clearTimer ??
    ((handle: ToastTimerHandle) => globalThis.clearTimeout(handle));

  let items: ToastItem[] = [];
  const timers = new Map<number, ToastTimerHandle>();
  const lastEmitByKey = new Map<string, number>();
  const listeners = new Set<(next: ToastItem[]) => void>();

  if (options.onChange) {
    listeners.add(options.onChange);
  }

  const emit = () => {
    const snapshot = items.slice();
    listeners.forEach((listener) => {
      try {
        listener(snapshot);
      } catch {
        // Isolate subscriber failures so queue timers never break
      }
    });
  };

  const cancelTimer = (id: number) => {
    const handle = timers.get(id);
    if (handle !== undefined) {
      clearTimerFn(handle);
      timers.delete(id);
    }
  };

  const dismiss = (idOrDedupeKey: number | string) => {
    const removed: ToastItem[] = [];
    const next: ToastItem[] = [];
    for (const item of items) {
      const matches =
        typeof idOrDedupeKey === 'number'
          ? item.id === idOrDedupeKey
          : item.dedupeKey === idOrDedupeKey;
      if (matches) {
        removed.push(item);
      } else {
        next.push(item);
      }
    }
    if (removed.length === 0) return;
    for (const item of removed) {
      cancelTimer(item.id);
      lastEmitByKey.delete(item.dedupeKey);
    }
    items = next;
    emit();
  };

  const scheduleDismiss = (id: number, durationMs: number) => {
    cancelTimer(id);
    if (!Number.isFinite(durationMs) || durationMs <= 0) return;
    const handle = setTimerFn(() => {
      timers.delete(id);
      dismiss(id);
    }, durationMs);
    timers.set(id, handle);
  };

  const push = (
    text: string,
    tone: ToastTone = 'emerald',
    pushOptions?: ToastPushOptions,
  ): ToastItem => {
    const now = nowFn();
    const res = upsertToast(
      items,
      { text, tone, dedupeKey: pushOptions?.dedupeKey, now },
      maxVisible,
    );

    if (res.evictedIds.length > 0) {
      for (const evictedId of res.evictedIds) {
        cancelTimer(evictedId);
        const evictedItem = items.find((t) => t.id === evictedId);
        if (evictedItem) {
          lastEmitByKey.delete(evictedItem.dedupeKey);
        }
      }
    }

    items = res.items;

    const durationMs =
      pushOptions?.durationMs !== undefined ? pushOptions.durationMs : defaultDurationMs;
    scheduleDismiss(res.toast.id, durationMs);

    const prevEmitAt = lastEmitByKey.get(res.toast.dedupeKey);
    const shouldThrottleEmit =
      res.deduped &&
      !res.contentChanged &&
      res.evictedIds.length === 0 &&
      throttleMs > 0 &&
      prevEmitAt !== undefined &&
      now - prevEmitAt < throttleMs;

    if (!shouldThrottleEmit) {
      lastEmitByKey.set(res.toast.dedupeKey, now);
      emit();
    }

    return res.toast;
  };

  const clear = () => {
    timers.forEach((handle) => clearTimerFn(handle));
    timers.clear();
    lastEmitByKey.clear();
    if (items.length === 0) return;
    items = [];
    emit();
  };

  const dispose = () => {
    timers.forEach((handle) => clearTimerFn(handle));
    timers.clear();
    lastEmitByKey.clear();
    items = [];
  };

  const subscribe = (listener: (next: ToastItem[]) => void): (() => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const getItems = (): ToastItem[] => items.slice();

  return {
    push,
    dismiss,
    clear,
    getItems,
    subscribe,
    dispose,
  };
}

import { useSyncExternalStore } from 'react';

export interface FrontendErrorEntry {
  id: string;
  timestamp: string;
  source: 'runtime' | 'promise' | 'boundary';
  message: string;
  detail: string;
}

const MAX_ERRORS = 60;
const BENIGN_RESIZE_OBSERVER_LOOP_RE =
  /^ResizeObserver loop (?:completed with undelivered notifications\.?|limit exceeded)$/i;

let entries: FrontendErrorEntry[] = [];
const listeners = new Set<() => void>();
let installed = false;
let seq = 0;

/**
 * WebKit/Chromium emit a spec-defined non-fatal `error` event (with `event.error == null`)
 * whenever a ResizeObserver cannot deliver all notifications within a single animation frame
 * (e.g. during rapid native window resizes or spring height transitions); pending observations
 * are delivered on the next frame. Real JS errors thrown inside ResizeObserver callbacks carry
 * an `Error` instance and a distinct message, so they remain captured.
 */
export function isBenignResizeObserverError(
  message: string,
  error?: unknown,
): boolean {
  if (error != null) return false;
  return BENIGN_RESIZE_OBSERVER_LOOP_RE.test(message.trim());
}

function emitChange(): void {
  listeners.forEach((fn) => {
    try {
      fn();
    } catch {
      // ignore subscriber failure
    }
  });
}

export function pushFrontendError(
  source: FrontendErrorEntry['source'],
  message: string,
  detail = '',
): void {
  const cleanMsg = (message || '未知前端异常').trim();
  const entry: FrontendErrorEntry = {
    id: `fe-${Date.now()}-${++seq}`,
    timestamp: new Date().toISOString(),
    source,
    message: cleanMsg,
    detail: detail.trim(),
  };
  entries = [...entries.slice(-(MAX_ERRORS - 1)), entry];
  emitChange();
}

export function clearFrontendErrors(): void {
  if (entries.length === 0) return;
  entries = [];
  emitChange();
}

export function getFrontendErrorsSnapshot(): FrontendErrorEntry[] {
  return entries;
}

export function subscribeFrontendErrors(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useFrontendErrors(): FrontendErrorEntry[] {
  return useSyncExternalStore(
    subscribeFrontendErrors,
    getFrontendErrorsSnapshot,
    getFrontendErrorsSnapshot,
  );
}

/**
 * Idempotently install global window `error` & `unhandledrejection` listeners
 * so self-modification runtime crashes are surfaced inside Keel's live debug panel.
 */
export function installFrontendErrorCapture(): void {
  if (installed || typeof window === 'undefined') return;
  installed = true;

  window.addEventListener('error', (event) => {
    const err = event.error as Error | undefined;
    const msg = err?.message || event.message || 'Uncaught script error';
    if (isBenignResizeObserverError(msg, err)) {
      return;
    }
    const loc =
      event.filename && event.lineno
        ? `${event.filename}:${event.lineno}:${event.colno ?? 0}`
        : '';
    const detail = err?.stack || loc;
    pushFrontendError('runtime', msg, detail);
  });

  window.addEventListener('unhandledrejection', (event) => {
    const reason = event.reason;
    const msg =
      reason instanceof Error
        ? reason.message
        : typeof reason === 'string'
        ? reason
        : JSON.stringify(reason);
    const detail = reason instanceof Error ? reason.stack ?? '' : '';
    pushFrontendError('promise', msg || 'Unhandled Promise rejection', detail);
  });
}

import { useCallback, useEffect, useMemo, useRef } from 'react';
import type React from 'react';

const POST_COMPOSITION_LATCH_MS = 280;

function nowMs(): number {
  return typeof performance !== 'undefined' && typeof performance.now === 'function'
    ? performance.now()
    : Date.now();
}

function getNativeKeyEvent(e: React.KeyboardEvent | KeyboardEvent): KeyboardEvent {
  return 'nativeEvent' in e ? e.nativeEvent : e;
}

function isActivelyComposingKeyEvent(
  e: React.KeyboardEvent | KeyboardEvent,
  composingActive: boolean,
): boolean {
  if (composingActive) return true;
  const native = getNativeKeyEvent(e);
  if (native.isComposing) return true;
  const keyCode = (native as KeyboardEvent).keyCode || (e as React.KeyboardEvent).keyCode || 0;
  const which = (native as KeyboardEvent).which || (e as React.KeyboardEvent).which || 0;
  if (keyCode === 229 || which === 229) return true;
  if (e.key === 'Process') return true;
  return false;
}

/**
 * Reliable cross-browser / macOS WKWebView CJK IME composition guard.
 *
 * Handles macOS Safari / WKWebView (Tauri) + Apple Pinyin / WeChat WeType / Sogou IME quirks:
 * - `keydown(Enter, keyCode=229, isComposing=true)` during active composition
 * - `compositionend` / `beforeinput(insertFromComposition)` firing BEFORE WKWebView's
 *   trailing ghost `keydown(Enter, keyCode=13, isComposing=false)` (up to ~280ms during slow React renders)
 * - Fast commit via Space / digit (`你好` + `Space` + `Enter`) immediately releases the latch
 *   on `keyup(Space)` so the follow-up physical Enter sends with zero lag!
 */
export function isImeComposingEvent(
  e: React.KeyboardEvent | KeyboardEvent,
  composingActive = false,
  lastCompositionEndTs = 0,
  postLatch = false,
): boolean {
  if (isActivelyComposingKeyEvent(e, composingActive)) return true;
  if (postLatch) return true;
  if (lastCompositionEndTs > 0 && nowMs() - lastCompositionEndTs < POST_COMPOSITION_LATCH_MS) {
    return true;
  }
  return false;
}

export function useImeGuard() {
  const composingRef = useRef(false);
  const postLatchRef = useRef(false);
  const lastEndRef = useRef(0);
  const releaseTimerRef = useRef<number | null>(null);

  const clearReleaseTimer = useCallback(() => {
    if (releaseTimerRef.current !== null) {
      window.clearTimeout(releaseTimerRef.current);
      releaseTimerRef.current = null;
    }
  }, []);

  const clearPostLatchNow = useCallback(() => {
    clearReleaseTimer();
    postLatchRef.current = false;
    lastEndRef.current = 0;
  }, [clearReleaseTimer]);

  const reset = useCallback(() => {
    clearReleaseTimer();
    composingRef.current = false;
    postLatchRef.current = false;
    lastEndRef.current = 0;
  }, [clearReleaseTimer]);

  const markCompositionEnded = useCallback(() => {
    composingRef.current = false;
    lastEndRef.current = nowMs();
    postLatchRef.current = true;
    clearReleaseTimer();
    releaseTimerRef.current = window.setTimeout(() => {
      postLatchRef.current = false;
      releaseTimerRef.current = null;
    }, POST_COMPOSITION_LATCH_MS);
  }, [clearReleaseTimer]);

  useEffect(() => {
    return () => {
      clearReleaseTimer();
    };
  }, [clearReleaseTimer]);

  const onCompositionStart = useCallback(() => {
    clearReleaseTimer();
    composingRef.current = true;
    postLatchRef.current = false;
  }, [clearReleaseTimer]);

  const onCompositionUpdate = useCallback(() => {
    clearReleaseTimer();
    composingRef.current = true;
  }, [clearReleaseTimer]);

  const onBeforeInput = useCallback(
    (e: React.FormEvent<HTMLElement>) => {
      const inputType = (e.nativeEvent as InputEvent | undefined)?.inputType;
      if (inputType === 'insertCompositionText') {
        clearReleaseTimer();
        composingRef.current = true;
      } else if (inputType === 'insertFromComposition') {
        markCompositionEnded();
      }
    },
    [clearReleaseTimer, markCompositionEnded],
  );

  const onCompositionEnd = useCallback(() => {
    markCompositionEnded();
  }, [markCompositionEnded]);

  const onKeyUp = useCallback(
    (e: React.KeyboardEvent<HTMLElement>) => {
      if (e.key === 'Enter') {
        // Release trailing latch on the next macrotask so the NEXT physical Enter sends immediately.
        if (postLatchRef.current || lastEndRef.current > 0) {
          window.setTimeout(() => {
            if (!composingRef.current) {
              clearPostLatchNow();
            }
          }, 0);
        }
        return;
      }
      // User committed candidates with Space / digit / punctuation and released it:
      // clear latch immediately so Space -> Enter sends with zero delay.
      if (!composingRef.current && postLatchRef.current) {
        clearPostLatchNow();
      }
    },
    [clearPostLatchNow],
  );

  const isComposingNow = useCallback((): boolean => {
    return composingRef.current;
  }, []);

  const isComposingOrRecent = useCallback((): boolean => {
    if (composingRef.current || postLatchRef.current) return true;
    return lastEndRef.current > 0 && nowMs() - lastEndRef.current < POST_COMPOSITION_LATCH_MS;
  }, []);

  const isImeEvent = useCallback((e: React.KeyboardEvent | KeyboardEvent): boolean => {
    return isImeComposingEvent(
      e,
      composingRef.current,
      lastEndRef.current,
      postLatchRef.current,
    );
  }, []);

  /**
   * Call at the top of `onKeyDown` before handling Enter / arrow / submit shortcuts.
   * Returns `true` when the keydown belongs to IME composition (caller must return early).
   *
   * - Active composition: does NOT call `preventDefault()` so the IME commits text cleanly.
   * - Trailing ghost `Enter` right after `compositionend`: calls `e.preventDefault()` so
   *   WKWebView neither submits a `<form>` nor inserts a stray newline in a `<textarea>`.
   */
  const handleImeKeyDown = useCallback(
    (e: React.KeyboardEvent | KeyboardEvent): boolean => {
      if (!isImeEvent(e)) return false;
      const activeNow = isActivelyComposingKeyEvent(e, composingRef.current);
      if (e.key === 'Enter' && !activeNow) {
        e.preventDefault();
      }
      return true;
    },
    [isImeEvent],
  );

  return useMemo(
    () => ({
      compositionProps: {
        onCompositionStart,
        onCompositionUpdate,
        onBeforeInput,
        onCompositionEnd,
        onKeyUp,
      },
      isImeEvent,
      handleImeKeyDown,
      isComposingNow,
      isComposingOrRecent,
      reset,
    }),
    [
      onCompositionStart,
      onCompositionUpdate,
      onBeforeInput,
      onCompositionEnd,
      onKeyUp,
      isImeEvent,
      handleImeKeyDown,
      isComposingNow,
      isComposingOrRecent,
      reset,
    ],
  );
}

export interface AutoGrowTextareaOptions {
  minHeight?: number;
  maxHeight?: number;
  /**
   * When `false` (during active CJK IME composition), only expand the textarea if
   * content overflows its current box — never collapse to `height: auto`, avoiding
   * WKWebView IME candidate jitter while preventing line-1 clipping on line wrap.
   */
  allowShrink?: boolean;
}

export function syncAutoGrowTextarea(
  el: HTMLTextAreaElement | null,
  { minHeight = 24, maxHeight = 168, allowShrink = true }: AutoGrowTextareaOptions = {},
): void {
  if (!el) return;
  if (el.offsetHeight === 0 && el.scrollHeight === 0) return;

  const borderDelta = Math.max(0, el.offsetHeight - el.clientHeight);
  const prevScrollTop = el.scrollTop;

  if (allowShrink) {
    el.style.height = 'auto';
    const measured = Math.ceil(el.scrollHeight + borderDelta);
    const nextHeight = Math.min(maxHeight, Math.max(minHeight, measured));
    const needsScroll = measured > maxHeight;
    el.style.height = `${nextHeight}px`;
    el.style.overflowY = needsScroll ? 'auto' : 'hidden';
    if (needsScroll) {
      el.scrollTop = prevScrollTop;
    } else if (el.scrollTop !== 0) {
      el.scrollTop = 0;
    }
    return;
  }

  const measured = Math.ceil(el.scrollHeight + borderDelta);
  const currentHeight = el.offsetHeight || minHeight;
  const targetHeight = Math.min(maxHeight, Math.max(minHeight, measured));
  if (targetHeight > currentHeight) {
    el.style.height = `${targetHeight}px`;
  }
  const needsScroll = measured > maxHeight;
  el.style.overflowY = needsScroll ? 'auto' : 'hidden';
  if (!needsScroll && el.scrollTop !== 0) {
    el.scrollTop = 0;
  }
}

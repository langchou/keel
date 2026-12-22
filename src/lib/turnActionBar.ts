export type TurnActionRole = 'user' | 'assistant';

export const TURN_COPY_FEEDBACK_MS = 1600;
export const TURN_RESTORE_CONFIRM_MS = 3200;

export interface TurnClipboardWriters {
  writePrimary?: ((text: string) => Promise<void>) | null;
  writeFallback?: ((text: string) => Promise<void>) | null;
}

export interface TurnCopyTimerHost {
  setTimeout: (fn: () => void, ms: number) => number;
  clearTimeout: (id: number) => void;
}

export interface TurnCopyRunOptions {
  text: string;
  writers: TurnClipboardWriters;
  onCopiedChange: (copied: boolean) => void;
  onSuccess?: (text: string) => void;
  feedbackMs?: number;
}

export interface TurnCopyController {
  copy: (options: TurnCopyRunOptions) => Promise<boolean>;
  invalidate: () => void;
}

export function canCopyTurnText(text: string): boolean {
  return text.trim().length > 0;
}

export function getTurnCopyLabel(role: TurnActionRole, copied: boolean): string {
  if (copied) return '已复制';
  return role === 'assistant' ? '复制 Markdown' : '复制';
}

export function getRestoreCheckpointMeta(
  checkpointId: string,
  checkpointLabel: string | null | undefined,
  pendingConfirm: boolean,
): { title: string; ariaLabel: string } {
  if (pendingConfirm) {
    return {
      title: '再次点击确认回退',
      ariaLabel: '再次点击确认回退',
    };
  }
  return {
    title: checkpointLabel
      ? `回退代码到此轮前（检查点：${checkpointLabel}）`
      : `回退代码到此轮前（检查点 ${checkpointId.slice(0, 8)}）`,
    ariaLabel: '回退代码到此轮前',
  };
}

export function hasTurnActionFeedback(params: {
  copied: boolean;
  pendingRestoreConfirm: boolean;
  canRestore: boolean;
  disabled: boolean;
}): boolean {
  return params.copied || (params.pendingRestoreConfirm && params.canRestore && !params.disabled);
}

export function nextRestoreConfirmStep(params: {
  confirmRestore: boolean;
  pendingRestoreConfirm: boolean;
}): 'arm' | 'execute' {
  return params.confirmRestore && !params.pendingRestoreConfirm ? 'arm' : 'execute';
}

/**
 * Write turn text to the clipboard, trying the primary writer first and
 * falling back to an optional native writer (e.g. Tauri `write_clipboard_text`).
 * Resolves to `true` only when a write actually succeeds.
 */
export async function copyTurnText(
  text: string,
  writers: TurnClipboardWriters,
): Promise<boolean> {
  if (!canCopyTurnText(text)) {
    return false;
  }
  if (writers.writePrimary) {
    try {
      await writers.writePrimary(text);
      return true;
    } catch {
      // Fall through to fallback writer when WebView blocks async clipboard writes.
    }
  }
  if (writers.writeFallback) {
    try {
      await writers.writeFallback(text);
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

/**
 * Coordinates async clipboard writes with monotonic request invalidation and
 * automatic checkmark feedback reset. Drops late resolutions after `turnId`
 * changes or component unmount without leaking timers.
 */
export function createTurnCopyController(
  timers: TurnCopyTimerHost = {
    setTimeout: (fn, ms) => window.setTimeout(fn, ms),
    clearTimeout: (id) => window.clearTimeout(id),
  },
): TurnCopyController {
  let activeRequestSeq = 0;
  let invalidationEpoch = 0;
  let resetTimerId: number | null = null;

  const clearResetTimer = () => {
    if (resetTimerId !== null) {
      timers.clearTimeout(resetTimerId);
      resetTimerId = null;
    }
  };

  return {
    async copy({
      text,
      writers,
      onCopiedChange,
      onSuccess,
      feedbackMs = TURN_COPY_FEEDBACK_MS,
    }) {
      const requestSeq = ++activeRequestSeq;
      const ok = await copyTurnText(text, writers);
      if (!ok || requestSeq !== activeRequestSeq) {
        return false;
      }
      clearResetTimer();
      const timerEpoch = invalidationEpoch;
      onSuccess?.(text);
      onCopiedChange(true);
      resetTimerId = timers.setTimeout(() => {
        resetTimerId = null;
        if (timerEpoch !== invalidationEpoch) return;
        onCopiedChange(false);
      }, feedbackMs);
      return true;
    },
    invalidate() {
      activeRequestSeq += 1;
      invalidationEpoch += 1;
      clearResetTimer();
    },
  };
}

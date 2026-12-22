import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Check, LoaderCircle } from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';

export const DEFAULT_DISK_BUDGET_MIN_GB = 2;
export const DEFAULT_DISK_BUDGET_MAX_GB = 64;
export const DEFAULT_DISK_BUDGET_PRESETS = [4, 8, 16, 32] as const;
export const DEFAULT_KEYBOARD_SETTLE_MS = 300;
const SAVED_STATUS_DURATION_MS = 1800;
const ERROR_STATUS_DURATION_MS = 2400;

export type DiskBudgetSaveState = 'idle' | 'saving' | 'saved' | 'error';

export interface DiskBudgetSliderProps {
  /** Committed ephemeral disk budget in GB from parent / backend state. */
  valueGb: number;
  /** Minimum allowed budget in GB (inclusive). Defaults to 2. */
  minGb?: number;
  /** Maximum allowed budget in GB (inclusive). Defaults to 64. */
  maxGb?: number;
  /** Step increment for range slider & numeric input. Defaults to 1. */
  stepGb?: number;
  /** Quick preset chips rendered inline (pass `[]` to omit). Defaults to `[4, 8, 16, 32]`. */
  presets?: readonly number[];
  /** Debounce duration (ms) after keyboard arrow adjustments before committing. Defaults to 300ms. */
  keyboardDebounceMs?: number;
  /** External disabled flag. */
  disabled?: boolean;
  /** Accessible label prefix used for the slider and numeric input. */
  ariaLabel?: string;
  /** Optional extra class name appended to the root container. */
  className?: string;
  /**
   * Invoked ONCE when an adjustment settles (pointer/touch release, blur,
   * Enter in numeric input, keyboard settle debounce, or preset click) and
   * the resulting value differs from the last committed value.
   */
  onCommit: (nextGb: number) => Promise<void> | void;
}

/**
 * Pure clamp helper ensuring an integer GB budget within `[minGb, maxGb]`.
 */
export function clampDiskBudgetGb(
  raw: number,
  minGb: number = DEFAULT_DISK_BUDGET_MIN_GB,
  maxGb: number = DEFAULT_DISK_BUDGET_MAX_GB,
  fallbackGb: number = minGb,
): number {
  const safeMin = Number.isFinite(minGb) ? Math.round(minGb) : DEFAULT_DISK_BUDGET_MIN_GB;
  const safeMax = Number.isFinite(maxGb)
    ? Math.max(safeMin, Math.round(maxGb))
    : Math.max(safeMin, DEFAULT_DISK_BUDGET_MAX_GB);

  if (!Number.isFinite(raw)) {
    const safeFallback = Number.isFinite(fallbackGb) ? Math.round(fallbackGb) : safeMin;
    return Math.min(safeMax, Math.max(safeMin, safeFallback));
  }
  return Math.min(safeMax, Math.max(safeMin, Math.round(raw)));
}

/**
 * Parse a direct numeric text input into a clamped GB integer, or return `null`
 * if empty / non-numeric so callers can cleanly restore the last committed value.
 */
export function parseDiskBudgetInput(
  rawText: string,
  minGb: number = DEFAULT_DISK_BUDGET_MIN_GB,
  maxGb: number = DEFAULT_DISK_BUDGET_MAX_GB,
): number | null {
  const trimmed = rawText.trim();
  if (!trimmed) return null;
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed)) return null;
  return clampDiskBudgetGb(parsed, minGb, maxGb);
}

/**
 * Controlled Ephemeral Borrowed Disk Budget slider + numeric input.
 *
 * Prevents IPC & toast storms during mouse/touch/keyboard drags by keeping
 * local `draftGb` state during live interaction and committing at most ONCE
 * when the gesture settles (and skipping commit if unchanged).
 */
export function DiskBudgetSlider({
  valueGb,
  minGb = DEFAULT_DISK_BUDGET_MIN_GB,
  maxGb = DEFAULT_DISK_BUDGET_MAX_GB,
  stepGb = 1,
  presets = DEFAULT_DISK_BUDGET_PRESETS,
  keyboardDebounceMs = DEFAULT_KEYBOARD_SETTLE_MS,
  disabled = false,
  ariaLabel = '借调构建磁盘上限',
  className,
  onCommit,
}: DiskBudgetSliderProps) {
  const safeMin = Number.isFinite(minGb) ? Math.round(minGb) : DEFAULT_DISK_BUDGET_MIN_GB;
  const safeMax = Number.isFinite(maxGb)
    ? Math.max(safeMin, Math.round(maxGb))
    : Math.max(safeMin, DEFAULT_DISK_BUDGET_MAX_GB);
  const safeStep = Number.isFinite(stepGb) && stepGb >= 1 ? Math.round(stepGb) : 1;
  const safeDebounceMs =
    Number.isFinite(keyboardDebounceMs) && keyboardDebounceMs >= 0
      ? keyboardDebounceMs
      : DEFAULT_KEYBOARD_SETTLE_MS;

  const normalizedPropGb = clampDiskBudgetGb(valueGb, safeMin, safeMax, safeMin);

  const [draftGb, setDraftGb] = useState<number>(normalizedPropGb);
  const [numInputText, setNumInputText] = useState<string>(String(normalizedPropGb));
  const [saveState, setSaveState] = useState<DiskBudgetSaveState>('idle');

  const imeGuard = useImeGuard();

  const mountedRef = useRef(true);
  const onCommitRef = useRef(onCommit);
  onCommitRef.current = onCommit;

  const draftGbRef = useRef<number>(normalizedPropGb);
  const lastCommittedGbRef = useRef<number>(normalizedPropGb);
  const prevPropGbRef = useRef<number>(normalizedPropGb);

  const isPointerDraggingRef = useRef<boolean>(false);
  const isEditingNumberRef = useRef<boolean>(false);
  const inFlightTargetRef = useRef<number | null>(null);
  const pendingCommitGbRef = useRef<number | null>(null);

  const keyboardTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const statusTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const globalReleaseCleanupRef = useRef<(() => void) | null>(null);

  const visiblePresets = useMemo(() => {
    const seen = new Set<number>();
    const out: number[] = [];
    for (const gb of presets) {
      const rounded = Math.round(gb);
      if (rounded < safeMin || rounded > safeMax || seen.has(rounded)) continue;
      seen.add(rounded);
      out.push(rounded);
    }
    return out;
  }, [presets, safeMin, safeMax]);

  const clearKeyboardTimer = useCallback(() => {
    if (keyboardTimerRef.current !== null) {
      globalThis.clearTimeout(keyboardTimerRef.current);
      keyboardTimerRef.current = null;
    }
  }, []);

  const clearStatusTimer = useCallback(() => {
    if (statusTimerRef.current !== null) {
      globalThis.clearTimeout(statusTimerRef.current);
      statusTimerRef.current = null;
    }
  }, []);

  const detachGlobalReleaseListeners = useCallback(() => {
    if (globalReleaseCleanupRef.current) {
      globalReleaseCleanupRef.current();
      globalReleaseCleanupRef.current = null;
    }
  }, []);

  // Sync external prop updates (e.g. backend refresh) when the user is not actively
  // dragging, typing, or waiting on a local keyboard settle / in-flight commit.
  useEffect(() => {
    if (prevPropGbRef.current === normalizedPropGb) return;
    prevPropGbRef.current = normalizedPropGb;

    if (inFlightTargetRef.current === null && pendingCommitGbRef.current === null) {
      lastCommittedGbRef.current = normalizedPropGb;
    }

    if (
      !isPointerDraggingRef.current &&
      !isEditingNumberRef.current &&
      keyboardTimerRef.current === null &&
      inFlightTargetRef.current === null &&
      pendingCommitGbRef.current === null
    ) {
      draftGbRef.current = normalizedPropGb;
      setDraftGb(normalizedPropGb);
      setNumInputText(String(normalizedPropGb));
    }
  }, [normalizedPropGb]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      clearKeyboardTimer();
      clearStatusTimer();
      detachGlobalReleaseListeners();
    };
  }, [clearKeyboardTimer, clearStatusTimer, detachGlobalReleaseListeners]);

  const scheduleStatusReset = useCallback(
    (delayMs: number) => {
      clearStatusTimer();
      statusTimerRef.current = globalThis.setTimeout(() => {
        statusTimerRef.current = null;
        if (mountedRef.current) {
          setSaveState('idle');
        }
      }, delayMs);
    },
    [clearStatusTimer],
  );

  const runCommit = useCallback(
    async (targetGb: number) => {
      inFlightTargetRef.current = targetGb;
      clearStatusTimer();
      if (mountedRef.current) {
        setSaveState('saving');
      }

      try {
        await onCommitRef.current(targetGb);
        lastCommittedGbRef.current = targetGb;
        inFlightTargetRef.current = null;

        const queued = pendingCommitGbRef.current;
        pendingCommitGbRef.current = null;

        if (queued !== null && queued !== lastCommittedGbRef.current) {
          void runCommit(queued);
          return;
        }

        if (mountedRef.current) {
          setSaveState('saved');
          scheduleStatusReset(SAVED_STATUS_DURATION_MS);
        }
      } catch {
        inFlightTargetRef.current = null;
        pendingCommitGbRef.current = null;
        const revertGb = lastCommittedGbRef.current;
        draftGbRef.current = revertGb;
        if (mountedRef.current) {
          setDraftGb(revertGb);
          setNumInputText(String(revertGb));
          setSaveState('error');
          scheduleStatusReset(ERROR_STATUS_DURATION_MS);
        }
      }
    },
    [clearStatusTimer, scheduleStatusReset],
  );

  const commitValue = useCallback(
    (candidateGb: number) => {
      clearKeyboardTimer();
      if (disabled) return;

      const clamped = clampDiskBudgetGb(
        candidateGb,
        safeMin,
        safeMax,
        lastCommittedGbRef.current,
      );

      // Skip commit when unchanged against the last committed value (and nothing in flight).
      if (inFlightTargetRef.current === null && clamped === lastCommittedGbRef.current) {
        return;
      }

      // If a commit is currently in flight, coalesce onto the latest target value.
      if (inFlightTargetRef.current !== null) {
        pendingCommitGbRef.current =
          clamped === inFlightTargetRef.current ? null : clamped;
        return;
      }

      void runCommit(clamped);
    },
    [clearKeyboardTimer, disabled, runCommit, safeMax, safeMin],
  );

  const finishPointerDrag = useCallback(() => {
    const wasDragging = isPointerDraggingRef.current;
    isPointerDraggingRef.current = false;
    detachGlobalReleaseListeners();
    if (!wasDragging) return;
    commitValue(draftGbRef.current);
  }, [commitValue, detachGlobalReleaseListeners]);

  const beginPointerDrag = useCallback(() => {
    if (disabled) return;
    clearKeyboardTimer();
    if (isPointerDraggingRef.current) return;
    isPointerDraggingRef.current = true;

    if (typeof window !== 'undefined') {
      const handleGlobalEnd = () => {
        finishPointerDrag();
      };
      window.addEventListener('pointerup', handleGlobalEnd, { once: true });
      window.addEventListener('pointercancel', handleGlobalEnd, { once: true });
      window.addEventListener('mouseup', handleGlobalEnd, { once: true });
      window.addEventListener('touchend', handleGlobalEnd, { once: true });
      window.addEventListener('touchcancel', handleGlobalEnd, { once: true });
      globalReleaseCleanupRef.current = () => {
        window.removeEventListener('pointerup', handleGlobalEnd);
        window.removeEventListener('pointercancel', handleGlobalEnd);
        window.removeEventListener('mouseup', handleGlobalEnd);
        window.removeEventListener('touchend', handleGlobalEnd);
        window.removeEventListener('touchcancel', handleGlobalEnd);
      };
    }
  }, [clearKeyboardTimer, disabled, finishPointerDrag]);

  const handleRangeChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const nextGb = clampDiskBudgetGb(
      Number.parseInt(e.target.value, 10),
      safeMin,
      safeMax,
      draftGbRef.current,
    );
    draftGbRef.current = nextGb;
    setDraftGb(nextGb);
    setNumInputText(String(nextGb));

    if (saveState === 'saved' || saveState === 'error') {
      clearStatusTimer();
      setSaveState('idle');
    }

    // While actively dragging with pointer/mouse/touch: NEVER call onCommit here!
    if (isPointerDraggingRef.current) {
      return;
    }

    // Keyboard arrow / Home / End / PageUp / PageDown adjustment:
    // coalesce rapid ticks with a 300ms settle debounce.
    clearKeyboardTimer();
    keyboardTimerRef.current = globalThis.setTimeout(() => {
      keyboardTimerRef.current = null;
      commitValue(draftGbRef.current);
    }, safeDebounceMs);
  };

  const handleRangeBlur = () => {
    isPointerDraggingRef.current = false;
    detachGlobalReleaseListeners();
    commitValue(draftGbRef.current);
  };

  const handleRangeKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      commitValue(draftGbRef.current);
    } else if (e.key === 'Escape') {
      clearKeyboardTimer();
      const revertGb = lastCommittedGbRef.current;
      draftGbRef.current = revertGb;
      setDraftGb(revertGb);
      setNumInputText(String(revertGb));
    }
  };

  const handleNumericChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const raw = e.target.value;
    setNumInputText(raw);

    // Live-sync the slider thumb when the typed value is already inside bounds,
    // without invoking onCommit until Enter or blur.
    const trimmed = raw.trim();
    if (trimmed !== '') {
      const parsed = Number(trimmed);
      if (Number.isFinite(parsed) && parsed >= safeMin && parsed <= safeMax) {
        const rounded = Math.round(parsed);
        draftGbRef.current = rounded;
        setDraftGb(rounded);
      }
    }
  };

  const commitNumericDraft = useCallback(() => {
    const parsed = parseDiskBudgetInput(numInputText, safeMin, safeMax);
    if (parsed === null) {
      const revertGb = lastCommittedGbRef.current;
      draftGbRef.current = revertGb;
      setDraftGb(revertGb);
      setNumInputText(String(revertGb));
      return;
    }
    draftGbRef.current = parsed;
    setDraftGb(parsed);
    setNumInputText(String(parsed));
    commitValue(parsed);
  }, [commitValue, numInputText, safeMax, safeMin]);

  const handleNumericKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (imeGuard.handleImeKeyDown(e)) return;
    if (e.key === 'Enter') {
      e.preventDefault();
      commitNumericDraft();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      const revertGb = lastCommittedGbRef.current;
      draftGbRef.current = revertGb;
      setDraftGb(revertGb);
      setNumInputText(String(revertGb));
    }
  };

  const handleNumericBlur = () => {
    isEditingNumberRef.current = false;
    commitNumericDraft();
  };

  const handlePresetClick = (gb: number) => {
    if (disabled) return;
    const clamped = clampDiskBudgetGb(gb, safeMin, safeMax, lastCommittedGbRef.current);
    clearKeyboardTimer();
    draftGbRef.current = clamped;
    setDraftGb(clamped);
    setNumInputText(String(clamped));
    commitValue(clamped);
  };

  const rootClassName = ['mesh-budget-controls', 'mesh-slider-row', className]
    .filter(Boolean)
    .join(' ');

  return (
    <div className={rootClassName}>
      <span
        className={`mesh-status-label ${
          saveState === 'saved' ? 'ok' : saveState === 'error' ? 'warn' : ''
        }`}
        role="status"
        aria-live="polite"
        style={{
          minWidth: 56,
          justifyContent: 'flex-end',
          opacity: saveState === 'idle' ? 0 : 1,
          transition: 'opacity var(--dur-fast) var(--ease-fast)',
          fontVariantNumeric: 'tabular-nums',
        }}
      >
        {saveState === 'saving' && (
          <>
            <LoaderCircle size={11} strokeWidth={1.7} className="run-icon" trigger="none" />
            <span>保存中…</span>
          </>
        )}
        {saveState === 'saved' && (
          <>
            <Check size={11} strokeWidth={1.8} trigger="none" />
            <span>已保存</span>
          </>
        )}
        {saveState === 'error' && <span>保存失败</span>}
      </span>

      <input
        type="range"
        min={safeMin}
        max={safeMax}
        step={safeStep}
        value={draftGb}
        disabled={disabled}
        aria-label={`${ariaLabel}滑块`}
        aria-valuemin={safeMin}
        aria-valuemax={safeMax}
        aria-valuenow={draftGb}
        aria-valuetext={`${draftGb} GB`}
        className="mesh-range-slider mesh-range"
        onPointerDown={beginPointerDrag}
        onMouseDown={beginPointerDrag}
        onTouchStart={beginPointerDrag}
        onChange={handleRangeChange}
        onPointerUp={finishPointerDrag}
        onMouseUp={finishPointerDrag}
        onTouchEnd={finishPointerDrag}
        onBlur={handleRangeBlur}
        onKeyDown={handleRangeKeyDown}
      />

      <div className="mesh-budget-input-wrap">
        <input
          type="number"
          min={safeMin}
          max={safeMax}
          step={safeStep}
          value={numInputText}
          disabled={disabled}
          aria-label={`${ariaLabel} GB`}
          className="field-input mono mesh-budget-num mesh-num-input"
          style={{ fontVariantNumeric: 'tabular-nums' }}
          {...imeGuard.compositionProps}
          onFocus={() => {
            isEditingNumberRef.current = true;
          }}
          onChange={handleNumericChange}
          onKeyDown={handleNumericKeyDown}
          onBlur={handleNumericBlur}
        />
        <span
          className="mono mesh-budget-unit"
          style={{ fontVariantNumeric: 'tabular-nums' }}
        >
          GB
        </span>
      </div>

      {visiblePresets.length > 0 && (
        <div className="mesh-budget-presets">
          {visiblePresets.map((gb) => {
            const active = draftGb === gb;
            return (
              <button
                key={gb}
                type="button"
                disabled={disabled}
                aria-pressed={active}
                className={`mesh-chip mono ${active ? 'on' : ''}`}
                style={{ fontVariantNumeric: 'tabular-nums' }}
                onClick={() => handlePresetClick(gb)}
              >
                {gb}G
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

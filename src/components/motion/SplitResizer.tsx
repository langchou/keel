import React, { useEffect, useRef, useState } from 'react';
import { SIDEBAR_WIDTH_STORAGE_KEY, STAGE_WIDTH_STORAGE_KEY } from '../../lib/motion';

export interface SplitResizerProps {
  containerRef: React.RefObject<HTMLElement | null>;
  defaultPercent?: number;
  minPx?: number;
  maxPercent?: number;
  minMainPx?: number;
  hidden?: boolean;
  onReset?: () => void;
  onWidthChange?: (widthCss: string) => void;
}

export function readSavedStageWidth(defaultPercent = 46): string {
  if (typeof window === 'undefined') return `${defaultPercent}%`;
  try {
    const saved = window.localStorage.getItem(STAGE_WIDTH_STORAGE_KEY);
    if (saved && /^\d+(?:\.\d+)?(?:px|%)$/.test(saved)) {
      return saved;
    }
  } catch {
    // ignore storage errors
  }
  return `${defaultPercent}%`;
}

export function SplitResizer({
  containerRef,
  defaultPercent = 46,
  minPx = 340,
  maxPercent = 62,
  minMainPx = 360,
  hidden = false,
  onReset,
  onWidthChange,
}: SplitResizerProps) {
  const [dragging, setDragging] = useState(false);
  const handleRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const saved = readSavedStageWidth(defaultPercent);
    container.style.setProperty('--stage-width', saved);
  }, [containerRef, defaultPercent]);

  if (hidden) return null;

  const handleDoubleClick = () => {
    const container = containerRef.current;
    const resetVal = `${defaultPercent}%`;
    if (container) {
      container.style.setProperty('--stage-width', resetVal);
    }
    try {
      window.localStorage.setItem(STAGE_WIDTH_STORAGE_KEY, resetVal);
    } catch {
      // ignore storage errors
    }
    onWidthChange?.(resetVal);
    onReset?.();
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const container = containerRef.current;
    const handle = handleRef.current;
    if (!container || !handle) return;

    e.preventDefault();
    handle.setPointerCapture(e.pointerId);
    setDragging(true);
    container.setAttribute('data-resizing', 'true');

    const measureTarget = container.querySelector<HTMLElement>('.workspace-body') ?? container;
    const bodyRect = measureTarget.getBoundingClientRect();
    let rafId = 0;
    let latestPx: number | null = null;

    const computeClamped = (clientX: number): number => {
      const raw = bodyRect.right - clientX;
      const lower = Math.min(minPx, bodyRect.width * 0.42);
      const upper = Math.max(lower, Math.min(bodyRect.width * (maxPercent / 100), bodyRect.width - minMainPx));
      return Math.max(lower, Math.min(upper, raw));
    };

    const onMove = (ev: PointerEvent) => {
      latestPx = computeClamped(ev.clientX);
      if (!rafId) {
        rafId = requestAnimationFrame(() => {
          rafId = 0;
          if (latestPx !== null) {
            container.style.setProperty('--stage-width', `${Math.round(latestPx)}px`);
          }
        });
      }
    };

    const finish = (ev: PointerEvent) => {
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      if (handle.hasPointerCapture(ev.pointerId)) {
        try {
          handle.releasePointerCapture(ev.pointerId);
        } catch {
          // ignore
        }
      }
      handle.removeEventListener('pointermove', onMove);
      handle.removeEventListener('pointerup', finish);
      handle.removeEventListener('pointercancel', finish);
      container.removeAttribute('data-resizing');
      setDragging(false);

      if (latestPx !== null) {
        const finalVal = `${Math.round(latestPx)}px`;
        container.style.setProperty('--stage-width', finalVal);
        try {
          window.localStorage.setItem(STAGE_WIDTH_STORAGE_KEY, finalVal);
        } catch {
          // ignore storage errors
        }
        onWidthChange?.(finalVal);
      }
    };

    handle.addEventListener('pointermove', onMove);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('pointercancel', finish);
  };

  return (
    <div
      ref={handleRef}
      role="separator"
      aria-orientation="vertical"
      aria-label="调节分栏宽度"
      title="拖拽调节宽比，双击复位"
      className={`split-resizer ${dragging ? 'dragging' : ''}`}
      onPointerDown={handlePointerDown}
      onDoubleClick={handleDoubleClick}
    >
      <span className="split-resizer-bar" aria-hidden="true" />
    </div>
  );
}

/* ============================================================================
   Draggable Left Sidebar Resizer (`--side-w`, Pointer Capture + rAF)
   ============================================================================ */

export interface SidebarResizerProps {
  containerRef: React.RefObject<HTMLElement | null>;
  defaultPx?: number;
  minPx?: number;
  maxPx?: number;
  hidden?: boolean;
  onWidthChange?: (widthCss: string) => void;
}

export function readSavedSidebarWidth(defaultPx = 244, minPx = 196, maxPx = 420): string {
  if (typeof window === 'undefined') return `${defaultPx}px`;
  try {
    const saved = window.localStorage.getItem(SIDEBAR_WIDTH_STORAGE_KEY);
    if (saved) {
      const m = /^(\d+(?:\.\d+)?)px$/.exec(saved.trim());
      if (m) {
        const val = Math.round(Number(m[1]));
        if (Number.isFinite(val)) {
          return `${Math.max(minPx, Math.min(maxPx, val))}px`;
        }
      }
    }
  } catch {
    // ignore storage errors
  }
  return `${defaultPx}px`;
}

export function SidebarResizer({
  containerRef,
  defaultPx = 244,
  minPx = 196,
  maxPx = 420,
  hidden = false,
  onWidthChange,
}: SidebarResizerProps) {
  const [dragging, setDragging] = useState(false);
  const handleRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const saved = readSavedSidebarWidth(defaultPx, minPx, maxPx);
    container.style.setProperty('--side-w', saved);
  }, [containerRef, defaultPx, minPx, maxPx]);

  if (hidden) return null;

  const commitWidth = (px: number) => {
    const clamped = Math.max(minPx, Math.min(maxPx, Math.round(px)));
    const cssVal = `${clamped}px`;
    const container = containerRef.current;
    if (container) {
      container.style.setProperty('--side-w', cssVal);
    }
    try {
      window.localStorage.setItem(SIDEBAR_WIDTH_STORAGE_KEY, cssVal);
    } catch {
      // ignore storage errors
    }
    onWidthChange?.(cssVal);
  };

  const handleDoubleClick = () => {
    commitWidth(defaultPx);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    const container = containerRef.current;
    const currentRaw = container?.style.getPropertyValue('--side-w') || `${defaultPx}px`;
    const current = Number.parseInt(currentRaw, 10) || defaultPx;
    if (e.key === 'ArrowLeft') {
      e.preventDefault();
      commitWidth(current - 12);
    } else if (e.key === 'ArrowRight') {
      e.preventDefault();
      commitWidth(current + 12);
    } else if (e.key === 'Home') {
      e.preventDefault();
      commitWidth(defaultPx);
    }
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const container = containerRef.current;
    const handle = handleRef.current;
    if (!container || !handle) return;

    e.preventDefault();
    handle.setPointerCapture(e.pointerId);
    setDragging(true);
    container.setAttribute('data-resizing', 'true');

    const rect = container.getBoundingClientRect();
    let rafId = 0;
    let latestPx: number | null = null;

    const computeClamped = (clientX: number): number => {
      const raw = clientX - rect.left;
      const dynamicMax = Math.max(minPx, Math.min(maxPx, Math.floor(rect.width * 0.4)));
      return Math.max(minPx, Math.min(dynamicMax, raw));
    };

    const onMove = (ev: PointerEvent) => {
      latestPx = computeClamped(ev.clientX);
      if (!rafId) {
        rafId = requestAnimationFrame(() => {
          rafId = 0;
          if (latestPx !== null) {
            container.style.setProperty('--side-w', `${Math.round(latestPx)}px`);
          }
        });
      }
    };

    const finish = (ev: PointerEvent) => {
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
      if (handle.hasPointerCapture(ev.pointerId)) {
        try {
          handle.releasePointerCapture(ev.pointerId);
        } catch {
          // ignore
        }
      }
      handle.removeEventListener('pointermove', onMove);
      handle.removeEventListener('pointerup', finish);
      handle.removeEventListener('pointercancel', finish);
      container.removeAttribute('data-resizing');
      setDragging(false);

      if (latestPx !== null) {
        commitWidth(latestPx);
      }
    };

    handle.addEventListener('pointermove', onMove);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('pointercancel', finish);
  };

  return (
    <div
      ref={handleRef}
      role="separator"
      tabIndex={0}
      aria-orientation="vertical"
      aria-label="调节左侧边栏宽度"
      title="拖拽调节侧边栏宽度，双击恢复默认"
      className={`split-resizer sidebar-resizer ${dragging ? 'dragging' : ''}`}
      onPointerDown={handlePointerDown}
      onDoubleClick={handleDoubleClick}
      onKeyDown={handleKeyDown}
    >
      <span className="split-resizer-bar" aria-hidden="true" />
    </div>
  );
}

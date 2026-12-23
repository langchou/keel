import React, { useCallback, useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Check, Copy, Quote } from 'lucide-react';
import {
  COMPOSER_EDITOR_ATTR,
  type ComposerEditorHostElement,
} from '../lib/composerDocument';
import { ipc } from '../lib/ipc';

export const SELECTION_CITE_EVENT = 'keel:cite-to-composer';

export interface SelectionCiteDetail {
  text: string;
  formatted: string;
  codeLang: string | null;
  turnId: string | null;
}

export interface SelectionCiteToolbarProps {
  /** Scroll or feed container whose `.msg-agent .msg-body` regions enable selection citation. */
  containerRef: React.RefObject<HTMLElement | null>;
  /** Optional decoupled callback; if omitted, dispatches `keel:cite-to-composer` and falls back to the active Composer bridge. */
  onCite?: (formatted: string, detail: SelectionCiteDetail) => void;
  /** Minimum trimmed character length required before showing toolbar (default 2). */
  minChars?: number;
}

interface FloatingCiteState {
  text: string;
  codeLang: string | null;
  turnId: string | null;
  x: number;
  y: number;
  placement: 'above' | 'below';
}

const TOOLBAR_ESTIMATED_WIDTH = 178;
const TOOLBAR_ESTIMATED_HEIGHT = 32;
const VIEWPORT_MARGIN = 8;
const COPY_DONE_CLOSE_MS = 850;

/**
 * Format selected assistant text as either a fenced code block (when selected strictly inside
 * a `.md-code-block`, using a fence strictly longer than any internal backtick run)
 * or a clean Markdown blockquote ready for Composer insertion.
 */
export function formatCitationMarkdown(text: string, codeLang?: string | null): string {
  const normalized = text.replace(/\r\n?/g, '\n').trim();
  if (!normalized) return '';
  const lang = (codeLang ?? '').trim();
  if (lang) {
    const cleanLang = lang.toLowerCase() === 'text' ? '' : lang;
    let maxTicks = 0;
    const matches = normalized.match(/`+/g);
    if (matches) {
      for (const m of matches) {
        if (m.length > maxTicks) maxTicks = m.length;
      }
    }
    const fence = '`'.repeat(Math.max(3, maxTicks + 1));
    return `${fence}${cleanLang}\n${normalized}\n${fence}\n`;
  }
  return `${normalized
    .split('\n')
    .map((line) => `> ${line}`)
    .join('\n')}\n`;
}

/**
 * Compute viewport-clamped fixed coordinates centered above the selection rect
 * (flipping below when too close to the top chrome).
 */
export function computeCiteToolbarPosition(
  rect: Pick<DOMRect, 'left' | 'right' | 'top' | 'bottom' | 'width'>,
  viewportWidth: number,
  viewportHeight: number,
  toolbarWidth = TOOLBAR_ESTIMATED_WIDTH,
  toolbarHeight = TOOLBAR_ESTIMATED_HEIGHT,
): { x: number; y: number; placement: 'above' | 'below' } {
  const centerX = rect.left + rect.width / 2;
  const minX = VIEWPORT_MARGIN + toolbarWidth / 2;
  const maxX = Math.max(minX, viewportWidth - VIEWPORT_MARGIN - toolbarWidth / 2);
  const clampedX = Math.min(maxX, Math.max(minX, centerX));

  const aboveY = rect.top - toolbarHeight - 8;
  if (aboveY >= 48) {
    return { x: clampedX, y: aboveY, placement: 'above' };
  }
  const belowY = Math.min(
    Math.max(VIEWPORT_MARGIN, viewportHeight - toolbarHeight - VIEWPORT_MARGIN),
    rect.bottom + 8,
  );
  return { x: clampedX, y: belowY, placement: 'below' };
}

function getElementFromNode(node: Node | null): HTMLElement | null {
  if (!node) return null;
  if (node instanceof HTMLElement) return node;
  return node.parentElement;
}

/**
 * Insert cited Markdown into the active Composer input using strictly one consumer:
 * 1) explicit `onCite` callback (if provided), else
 * 2) cancelable `keel:cite-to-composer` custom event on `window`, else
 * 3) direct bridge append on the active `[data-keel-composer-editor="true"]` element.
 * Returns `true` only when citation insertion actually succeeded.
 */
export function dispatchCitationToComposer(
  detail: SelectionCiteDetail,
  onCite?: (formatted: string, detail: SelectionCiteDetail) => void,
): boolean {
  if (!detail.formatted.trim()) return false;

  if (onCite) {
    onCite(detail.formatted, detail);
    return true;
  }

  let handledByEvent = false;
  if (typeof window !== 'undefined' && typeof CustomEvent !== 'undefined') {
    const ev = new CustomEvent<SelectionCiteDetail>(SELECTION_CITE_EVENT, {
      detail,
      cancelable: true,
    });
    window.dispatchEvent(ev);
    handledByEvent = ev.defaultPrevented;
  }

  if (handledByEvent) {
    return true;
  }
  if (typeof document === 'undefined') {
    return false;
  }

  const editorEl = document.querySelector<ComposerEditorHostElement>(
    `[${COMPOSER_EDITOR_ATTR}="true"]`,
  );
  const bridge = editorEl?.__keelComposerBridge;
  if (!editorEl || !bridge) {
    return false;
  }

  const existing = bridge.getCanonicalText();
  const nextText =
    existing.trim().length > 0
      ? `${existing.trimEnd()}\n\n${detail.formatted}`
      : detail.formatted;
  bridge.selectAll();
  const applied = bridge.replaceSelection(nextText);
  if (applied) {
    editorEl.focus();
  }
  return applied;
}

const INTERACTIVE_SELECTOR = 'button, input, textarea, [contenteditable="true"]';
const SELECTION_NAV_KEYS = new Set([
  'ArrowLeft',
  'ArrowRight',
  'ArrowUp',
  'ArrowDown',
  'Home',
  'End',
  'PageUp',
  'PageDown',
]);

export const SelectionCiteToolbar = React.memo(function SelectionCiteToolbar({
  containerRef,
  onCite,
  minChars = 2,
}: SelectionCiteToolbarProps) {
  const [floating, setFloating] = useState<FloatingCiteState | null>(null);
  const floatingRef = useRef<FloatingCiteState | null>(null);
  floatingRef.current = floating;
  const [copied, setCopied] = useState(false);

  const toolbarRef = useRef<HTMLDivElement | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  const onCiteRef = useRef(onCite);
  onCiteRef.current = onCite;

  const clearCopyTimer = useCallback(() => {
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = null;
    }
  }, []);

  const hideToolbar = useCallback(() => {
    clearCopyTimer();
    setCopied(false);
    if (floatingRef.current !== null) {
      floatingRef.current = null;
      setFloating(null);
    }
  }, [clearCopyTimer]);

  const syncFromSelection = useCallback(() => {
    const container = containerRef.current;
    if (!container || typeof window === 'undefined') {
      hideToolbar();
      return;
    }

    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
      hideToolbar();
      return;
    }

    const rawText = sel.toString();
    const trimmed = rawText.trim();
    if (trimmed.length < minChars) {
      hideToolbar();
      return;
    }

    const range = sel.getRangeAt(0);
    const startEl = getElementFromNode(range.startContainer);
    const endEl = getElementFromNode(range.endContainer);
    if (!startEl || !endEl) {
      hideToolbar();
      return;
    }
    if (!container.contains(startEl)) {
      hideToolbar();
      return;
    }

    // Only activate for selections inside AI assistant reply bodies (`.msg-agent .msg-body`).
    // In WKWebView, triple-clicking the final paragraph/code block frequently lands
    // `range.endContainer` at offset 0 of a sibling inside the SAME `.msg-agent` right after `.msg-body`.
    const startBody = startEl.closest<HTMLElement>('.msg-agent .msg-body');
    const startAgent = startBody?.closest<HTMLElement>('.msg-agent') ?? null;
    let endBody = endEl.closest<HTMLElement>('.msg-agent .msg-body');
    const endAgent = endEl.closest<HTMLElement>('.msg-agent');
    const isEndTripleClickSpill = Boolean(
      startBody &&
        startAgent &&
        !endBody &&
        range.endOffset === 0 &&
        endAgent === startAgent &&
        Boolean(startBody.compareDocumentPosition(endEl) & Node.DOCUMENT_POSITION_FOLLOWING),
    );
    if (isEndTripleClickSpill) {
      endBody = startBody;
    }

    if (!startBody || startBody !== endBody) {
      hideToolbar();
      return;
    }

    // Ignore selections inside interactive controls / code header buttons on either boundary
    if (
      startEl.closest(INTERACTIVE_SELECTOR) ||
      (!isEndTripleClickSpill && endEl.closest(INTERACTIVE_SELECTOR))
    ) {
      hideToolbar();
      return;
    }

    const rect = range.getBoundingClientRect();
    if (rect.width <= 0 && rect.height <= 0) {
      hideToolbar();
      return;
    }

    // Ensure the selection is currently visible inside the scroll container viewport.
    const containerRect = container.getBoundingClientRect();
    if (rect.bottom < containerRect.top || rect.top > containerRect.bottom) {
      hideToolbar();
      return;
    }

    const startCode = startEl.closest<HTMLElement>('.md-code-block');
    const mdContent = startBody.querySelector<HTMLElement>('.md-content');
    const isStartCodeLastBlock = Boolean(
      startCode && mdContent && mdContent.lastElementChild === startCode,
    );
    const endCode =
      isEndTripleClickSpill && isStartCodeLastBlock
        ? startCode
        : endEl.closest<HTMLElement>('.md-code-block');
    const codeLang =
      startCode && startCode === endCode
        ? startCode.dataset.codeLang || 'text'
        : null;
    const turnEl = startBody.closest<HTMLElement>('[data-turn-id]');
    const turnId = turnEl?.dataset.turnId ?? null;

    const pos = computeCiteToolbarPosition(
      rect,
      window.innerWidth,
      window.innerHeight,
    );

    clearCopyTimer();
    setCopied(false);
    const nextState: FloatingCiteState = {
      text: rawText,
      codeLang,
      turnId,
      x: pos.x,
      y: pos.y,
      placement: pos.placement,
    };
    floatingRef.current = nextState;
    setFloating(nextState);
  }, [clearCopyTimer, containerRef, hideToolbar, minChars]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container || typeof document === 'undefined') return undefined;

    let rafId: number | null = null;
    const scheduleSync = () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        syncFromSelection();
      });
    };

    // Listen on `document` so dragging out of the feed container before releasing still opens toolbar
    const handleMouseUp = (ev: MouseEvent) => {
      if (toolbarRef.current?.contains(ev.target as Node)) return;
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
        if (floatingRef.current !== null) hideToolbar();
        return;
      }
      const startEl = getElementFromNode(sel.getRangeAt(0).startContainer);
      if (startEl && container.contains(startEl)) {
        scheduleSync();
      } else if (floatingRef.current !== null) {
        hideToolbar();
      }
    };

    const handleKeyUp = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        if (floatingRef.current !== null) hideToolbar();
        return;
      }
      const target = ev.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.isContentEditable)
      ) {
        return;
      }
      const isShiftNav = ev.shiftKey && SELECTION_NAV_KEYS.has(ev.key);
      const isSelectAll = (ev.metaKey || ev.ctrlKey) && ev.key.toLowerCase() === 'a';
      if (isShiftNav || isSelectAll) {
        scheduleSync();
      }
    };

    // O(1) short-circuit when toolbar is not visible (zero overhead on Composer typing / unrelated drags)
    const handleSelectionChange = () => {
      if (floatingRef.current === null) return;
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || !sel.toString().trim()) {
        hideToolbar();
      }
    };

    const handlePointerDown = (ev: MouseEvent) => {
      if (floatingRef.current === null) return;
      if (toolbarRef.current?.contains(ev.target as Node)) return;
      hideToolbar();
    };

    const handleScroll = () => {
      if (floatingRef.current === null) return;
      hideToolbar();
    };

    const handleKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape' && floatingRef.current !== null) {
        hideToolbar();
      }
    };

    const handleVisibility = () => {
      if (document.hidden && floatingRef.current !== null) hideToolbar();
    };

    document.addEventListener('mouseup', handleMouseUp);
    container.addEventListener('scroll', handleScroll, { passive: true });
    document.addEventListener('keyup', handleKeyUp);
    document.addEventListener('mousedown', handlePointerDown, true);
    document.addEventListener('selectionchange', handleSelectionChange);
    window.addEventListener('keydown', handleKeyDown, true);
    window.addEventListener('blur', hideToolbar);
    window.addEventListener('resize', hideToolbar);
    document.addEventListener('visibilitychange', handleVisibility);

    return () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      clearCopyTimer();
      document.removeEventListener('mouseup', handleMouseUp);
      container.removeEventListener('scroll', handleScroll);
      document.removeEventListener('keyup', handleKeyUp);
      document.removeEventListener('mousedown', handlePointerDown, true);
      document.removeEventListener('selectionchange', handleSelectionChange);
      window.removeEventListener('keydown', handleKeyDown, true);
      window.removeEventListener('blur', hideToolbar);
      window.removeEventListener('resize', hideToolbar);
      document.removeEventListener('visibilitychange', handleVisibility);
    };
  }, [clearCopyTimer, containerRef, hideToolbar, syncFromSelection]);

  const handleCite = useCallback(() => {
    if (!floating) return;
    const formatted = formatCitationMarkdown(floating.text, floating.codeLang);
    if (!formatted) {
      hideToolbar();
      return;
    }
    const ok = dispatchCitationToComposer(
      {
        text: floating.text.trim(),
        formatted,
        codeLang: floating.codeLang,
        turnId: floating.turnId,
      },
      onCiteRef.current,
    );
    if (ok) {
      // Only clear selection if it STILL resides in the conversation feed (e.g. external `onCite`
      // or event handler did not move focus/caret into the Composer editor). Never wipe the
      // newly placed Composer caret after bridge insertion!
      const sel = window.getSelection();
      const container = containerRef.current;
      if (
        sel &&
        sel.rangeCount > 0 &&
        container &&
        container.contains(sel.getRangeAt(0).startContainer)
      ) {
        sel.removeAllRanges();
      }
    }
    hideToolbar();
  }, [containerRef, floating, hideToolbar]);

  const handleCopy = useCallback(() => {
    if (!floating) return;
    const textToCopy = floating.text.trim();
    if (!textToCopy) {
      hideToolbar();
      return;
    }
    void ipc
      .writeClipboardText(textToCopy)
      .catch(() => navigator.clipboard?.writeText(textToCopy))
      .then(() => {
        setCopied(true);
        clearCopyTimer();
        copyTimerRef.current = window.setTimeout(() => {
          copyTimerRef.current = null;
          hideToolbar();
        }, COPY_DONE_CLOSE_MS);
      })
      .catch(() => {
        hideToolbar();
      });
  }, [clearCopyTimer, floating, hideToolbar]);

  if (!floating || typeof document === 'undefined') {
    return null;
  }

  return createPortal(
    <div
      ref={toolbarRef}
      className={`selection-cite-toolbar placement-${floating.placement}`}
      style={{ left: `${floating.x}px`, top: `${floating.y}px` }}
      role="toolbar"
      aria-label="选区快捷操作"
      onMouseDown={(ev) => ev.preventDefault()}
    >
      <button
        type="button"
        className="selection-cite-btn"
        onClick={handleCite}
        title="引用所选正文到输入框"
      >
        <Quote size={12.5} strokeWidth={1.75} />
        <span>引用到输入</span>
      </button>
      <span className="selection-cite-sep" aria-hidden="true" />
      <button
        type="button"
        className={`selection-cite-btn${copied ? ' is-copied' : ''}`}
        onClick={handleCopy}
        title={copied ? '已复制' : '复制所选文本'}
      >
        {copied ? (
          <>
            <Check size={12.5} strokeWidth={1.85} />
            <span>已复制</span>
          </>
        ) : (
          <>
            <Copy size={12.5} strokeWidth={1.75} />
            <span>复制</span>
          </>
        )}
      </button>
    </div>,
    document.body,
  );
});

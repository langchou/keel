import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { AnimatePresence, m } from 'motion/react';
import {
  COMPOSER_EDITOR_ATTR,
  IMG_CHIP_ATTR,
  type ComposerEditorHostElement,
} from '../lib/composerDocument';
import { FAST_EXIT, SPRING_POPOVER } from '../lib/motion';
import { getXtermSelectionText } from './XtermTerminal';

export interface ContextMenuActionItem {
  kind: 'action';
  id: string;
  label: string;
  icon?: React.ReactNode;
  shortcut?: string;
  disabled?: boolean;
  danger?: boolean;
  onSelect: () => void | Promise<void>;
}

export interface ContextMenuSeparator {
  kind: 'separator';
  id: string;
}

export interface ContextMenuLabel {
  kind: 'label';
  id: string;
  text: string;
}

export type ContextMenuEntry =
  | ContextMenuActionItem
  | ContextMenuSeparator
  | ContextMenuLabel;

export interface EditableTargetSnapshot {
  element: HTMLInputElement | HTMLTextAreaElement | HTMLElement;
  isTextControl: boolean;
  isReadOnly: boolean;
  isComposer: boolean;
  selectionStart: number;
  selectionEnd: number;
  selectedText: string;
  hasValue: boolean;
  savedRange: Range | null;
}

export interface TerminalTargetSnapshot {
  sessionKey: string;
  selectedText: string;
}

export interface CodeBlockTargetSnapshot {
  lang: string;
  code: string;
}

export interface StarterTargetSnapshot {
  title: string;
  prompt: string;
}

export interface TurnTargetSnapshot {
  turnId: string;
  role: 'user' | 'assistant';
}

export interface MainContextMenuSnapshot {
  x: number;
  y: number;
  editable: EditableTargetSnapshot | null;
  terminal: TerminalTargetSnapshot | null;
  selectedText: string;
  linkUrl: string | null;
  filePath: string | null;
  codeBlock: CodeBlockTargetSnapshot | null;
  starter: StarterTargetSnapshot | null;
  turn: TurnTargetSnapshot | null;
  hasStarterRefresh: boolean;
}

const NON_TEXT_INPUT_TYPES = new Set([
  'button',
  'checkbox',
  'color',
  'file',
  'hidden',
  'image',
  'radio',
  'range',
  'reset',
  'submit',
]);

function isEditableTextControl(
  el: HTMLElement | null,
): el is HTMLInputElement | HTMLTextAreaElement {
  if (!el) return false;
  if (el.classList.contains('xterm-helper-textarea')) return false;
  if (el instanceof HTMLTextAreaElement) return !el.disabled;
  if (el instanceof HTMLInputElement) {
    if (el.disabled) return false;
    const inputType = (el.type || 'text').toLowerCase();
    return !NON_TEXT_INPUT_TYPES.has(inputType);
  }
  return false;
}

function getSafeSelectionText(): string {
  if (typeof window === 'undefined') return '';
  try {
    return window.getSelection()?.toString() ?? '';
  } catch {
    return '';
  }
}

export function inspectMainContextMenuTarget(
  e: React.MouseEvent<HTMLElement>,
): MainContextMenuSnapshot {
  const rawTarget =
    e.target instanceof HTMLElement
      ? e.target
      : e.target instanceof Node
      ? e.target.parentElement
      : null;

  // 1. Terminal host (must be checked BEFORE generic textarea detection because xterm uses a hidden helper textarea)
  const xtermHost = rawTarget?.closest<HTMLElement>('.xterm-host[data-pty-session]') ?? null;
  const terminal: TerminalTargetSnapshot | null = xtermHost?.dataset.ptySession
    ? {
        sessionKey: xtermHost.dataset.ptySession,
        selectedText: getXtermSelectionText(xtermHost.dataset.ptySession),
      }
    : null;

  // 2. Editable inputs / textareas / contenteditable regions
  let editable: EditableTargetSnapshot | null = null;
  if (!terminal && rawTarget) {
    const textControl = isEditableTextControl(rawTarget)
      ? rawTarget
      : (() => {
          const ancestor = rawTarget.closest<HTMLElement>('textarea, input');
          return isEditableTextControl(ancestor) ? ancestor : null;
        })();

    if (textControl) {
      let selectionStart = 0;
      let selectionEnd = 0;
      try {
        selectionStart = textControl.selectionStart ?? textControl.value.length;
        selectionEnd = textControl.selectionEnd ?? selectionStart;
      } catch {
        selectionStart = textControl.value.length;
        selectionEnd = selectionStart;
      }
      const start = Math.min(selectionStart, selectionEnd);
      const end = Math.max(selectionStart, selectionEnd);
      editable = {
        element: textControl,
        isTextControl: true,
        isReadOnly: textControl.readOnly,
        isComposer:
          textControl.classList.contains('orca-composer-textarea') ||
          Boolean(textControl.closest('.orca-composer, .composer-shell, .composer-card')),
        selectionStart: start,
        selectionEnd: end,
        selectedText: textControl.value.slice(start, end),
        hasValue: textControl.value.length > 0,
        savedRange: null,
      };
    } else {
      const contentEditable = rawTarget.closest<HTMLElement>(
        `[contenteditable="true"], [contenteditable=""], [${COMPOSER_EDITOR_ATTR}="true"]`,
      );
      if (contentEditable && contentEditable.isContentEditable) {
        const composerHost = contentEditable as ComposerEditorHostElement;
        const bridge = composerHost.__keelComposerBridge;
        const sel = window.getSelection();
        const savedRange =
          sel && sel.rangeCount > 0 ? sel.getRangeAt(0).cloneRange() : null;
        const selected = bridge
          ? bridge.getSelectedCanonicalText()
          : sel
          ? sel.toString()
          : '';
        const isComposer =
          Boolean(bridge) ||
          contentEditable.classList.contains('orca-composer-textarea') ||
          Boolean(
            contentEditable.closest('.orca-composer-card, .orca-composer, .composer-shell, .composer-card'),
          );
        const hasValue = bridge
          ? bridge.hasContent()
          : Boolean(
              (contentEditable.textContent && contentEditable.textContent.length > 0) ||
                contentEditable.querySelector(`[${IMG_CHIP_ATTR}]`),
            );
        editable = {
          element: contentEditable,
          isTextControl: false,
          isReadOnly: false,
          isComposer,
          selectionStart: 0,
          selectionEnd: 0,
          selectedText: selected,
          hasValue,
          savedRange,
        };
      }
    }
  }

  // 3. Non-editable selected text
  const selectedText = !editable && !terminal ? getSafeSelectionText() : '';

  // 4. External HTTP(S) link
  const anchor = rawTarget?.closest<HTMLAnchorElement>('a[href]') ?? null;
  const rawHref = anchor?.href?.trim() ?? '';
  const linkUrl = /^https?:\/\//i.test(rawHref) ? rawHref : null;

  // 5. Local file link rendered by MarkdownContent
  const fileEl = rawTarget?.closest<HTMLElement>('[data-file-path]') ?? null;
  const filePath = fileEl?.dataset.filePath?.trim() || null;

  // 6. Markdown code block
  const codeBlockEl = rawTarget?.closest<HTMLElement>('.md-code-block') ?? null;
  let codeBlock: CodeBlockTargetSnapshot | null = null;
  if (codeBlockEl) {
    const codeText = codeBlockEl.querySelector('pre code')?.textContent ?? '';
    if (codeText.length > 0) {
      codeBlock = {
        lang: (codeBlockEl.dataset.codeLang || '').trim(),
        code: codeText,
      };
    }
  }

  // 7. Starter prompt item
  const starterEl = rawTarget?.closest<HTMLElement>('.starter-item[data-starter-prompt]') ?? null;
  const starter: StarterTargetSnapshot | null = starterEl
    ? {
        title: starterEl.dataset.starterTitle || '',
        prompt: starterEl.dataset.starterPrompt || '',
      }
    : null;

  // 8. Conversation message turn (user / assistant)
  const turnEl = rawTarget?.closest<HTMLElement>('[data-turn-id]') ?? null;
  let turn: TurnTargetSnapshot | null = null;
  if (turnEl?.dataset.turnId) {
    if (turnEl.classList.contains('msg-user')) {
      turn = { turnId: turnEl.dataset.turnId, role: 'user' };
    } else if (turnEl.classList.contains('msg-agent')) {
      turn = { turnId: turnEl.dataset.turnId, role: 'assistant' };
    }
  }

  // 9. Empty-state starter list refresh button presence
  const hasStarterRefresh = Boolean(
    typeof document !== 'undefined' &&
      document.querySelector<HTMLButtonElement>('[data-starter-refresh="true"]'),
  );

  return {
    x: e.clientX,
    y: e.clientY,
    editable,
    terminal,
    selectedText,
    linkUrl,
    filePath,
    codeBlock,
    starter,
    turn,
    hasStarterRefresh,
  };
}

/**
 * Safely replaces a text range inside a React-controlled `<input>` or `<textarea>`
 * while preserving native undo history when `execCommand` is supported.
 */
export function replaceEditableSelection(
  snapshot: EditableTargetSnapshot,
  replacement: string,
): boolean {
  if (snapshot.isReadOnly) return false;

  if (snapshot.isTextControl) {
    const el = snapshot.element as HTMLInputElement | HTMLTextAreaElement;
    if (!el.isConnected || el.disabled || el.readOnly) return false;

    const beforeValue = el.value;
    const start = Math.max(0, Math.min(snapshot.selectionStart, beforeValue.length));
    const end = Math.max(start, Math.min(snapshot.selectionEnd, beforeValue.length));
    const expectedValue = `${beforeValue.slice(0, start)}${replacement}${beforeValue.slice(end)}`;

    el.focus({ preventScroll: true });
    try {
      el.setSelectionRange(start, end);
    } catch {
      // Some input types (e.g. number/email) disallow setSelectionRange
    }

    let applied = false;
    try {
      if (replacement === '') {
        applied = document.execCommand('delete', false);
      } else {
        applied = document.execCommand('insertText', false, replacement);
      }
    } catch {
      applied = false;
    }

    if (!applied || el.value !== expectedValue) {
      const proto =
        el instanceof HTMLTextAreaElement
          ? HTMLTextAreaElement.prototype
          : HTMLInputElement.prototype;
      const valueSetter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
      if (valueSetter) {
        valueSetter.call(el, expectedValue);
      } else {
        el.value = expectedValue;
      }
      const tracker = (
        el as unknown as { _valueTracker?: { setValue?: (value: string) => void } }
      )._valueTracker;
      tracker?.setValue?.(beforeValue);
      const nextCaret = start + replacement.length;
      try {
        el.setSelectionRange(nextCaret, nextCaret);
      } catch {
        // ignore
      }
      el.dispatchEvent(new Event('input', { bubbles: true }));
    }
    return true;
  }

  // contentEditable fallback (prefer deterministic atomic composer bridge when available)
  const el = snapshot.element;
  if (!el.isConnected || !el.isContentEditable) return false;
  const bridge = (el as ComposerEditorHostElement).__keelComposerBridge;
  if (bridge) {
    el.focus({ preventScroll: true });
    if (snapshot.savedRange && !bridge.getSelectedCanonicalText()) {
      const sel = window.getSelection();
      if (sel && el.contains(snapshot.savedRange.startContainer)) {
        try {
          sel.removeAllRanges();
          sel.addRange(snapshot.savedRange);
        } catch {
          // ignore detached range
        }
      }
    }
    return bridge.replaceSelection(replacement);
  }
  el.focus({ preventScroll: true });
  const sel = window.getSelection();
  if (sel && snapshot.savedRange) {
    try {
      sel.removeAllRanges();
      sel.addRange(snapshot.savedRange);
    } catch {
      // ignore detached range
    }
  }
  try {
    if (replacement === '') {
      document.execCommand('delete', false);
    } else {
      document.execCommand('insertText', false, replacement);
    }
    return true;
  } catch {
    return false;
  }
}

export function selectAllInEditable(snapshot: EditableTargetSnapshot): void {
  const el = snapshot.element;
  if (!el.isConnected) return;
  el.focus({ preventScroll: true });
  if (snapshot.isTextControl) {
    const input = el as HTMLInputElement | HTMLTextAreaElement;
    input.select();
    return;
  }
  const bridge = (el as ComposerEditorHostElement).__keelComposerBridge;
  if (bridge) {
    bridge.selectAll();
    return;
  }
  const sel = window.getSelection();
  if (!sel) return;
  const range = document.createRange();
  range.selectNodeContents(el);
  sel.removeAllRanges();
  sel.addRange(range);
}

/** Collapse consecutive / leading / trailing separators cleanly. */
function normalizeMenuEntries(entries: readonly ContextMenuEntry[]): ContextMenuEntry[] {
  const out: ContextMenuEntry[] = [];
  for (const entry of entries) {
    if (entry.kind === 'separator') {
      if (out.length === 0) continue;
      if (out[out.length - 1].kind === 'separator') continue;
      if (out[out.length - 1].kind === 'label') continue;
      out.push(entry);
    } else {
      out.push(entry);
    }
  }
  while (out.length > 0 && out[out.length - 1].kind === 'separator') {
    out.pop();
  }
  return out;
}

export interface MainContextMenuProps {
  open: boolean;
  x: number;
  y: number;
  entries: readonly ContextMenuEntry[];
  ariaLabel?: string;
  onClose: () => void;
}

export function MainContextMenu({
  open,
  x,
  y,
  entries,
  ariaLabel = '上下文菜单',
  onClose,
}: MainContextMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const normalizedEntries = useMemo(() => normalizeMenuEntries(entries), [entries]);
  const hasAnyIcon = useMemo(
    () => normalizedEntries.some((entry) => entry.kind === 'action' && Boolean(entry.icon)),
    [normalizedEntries],
  );
  const pointerLockRef = useRef(false);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);

  const enabledIndices = useMemo(() => {
    const list: number[] = [];
    normalizedEntries.forEach((entry, idx) => {
      if (entry.kind === 'action' && !entry.disabled) {
        list.push(idx);
      }
    });
    return list;
  }, [normalizedEntries]);

  const [activeIdx, setActiveIdx] = useState<number>(-1);
  const activeIdxRef = useRef<number>(-1);
  activeIdxRef.current = activeIdx;
  const [pos, setPos] = useState<{ left: number; top: number; origin: string }>({
    left: x,
    top: y,
    origin: 'top left',
  });

  // Reset highlighted item whenever menu opens or relocates
  useEffect(() => {
    pointerLockRef.current = false;
    itemRefs.current.length = normalizedEntries.length;
    if (!open) {
      activeIdxRef.current = -1;
      setActiveIdx(-1);
      return;
    }
    activeIdxRef.current = -1;
    setActiveIdx(-1);
  }, [open, x, y, normalizedEntries.length]);

  // Measure actual unscaled rendered size and clamp strictly inside the viewport
  useLayoutEffect(() => {
    if (!open) return;
    const margin = 8;
    const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
    const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
    const node = menuRef.current;
    const width = node && node.offsetWidth > 0 ? node.offsetWidth : 220;
    const height = node && node.offsetHeight > 0 ? node.offsetHeight : 240;

    let left = x + 2;
    let top = y + 2;
    let horiz: 'left' | 'right' = 'left';
    let vert: 'top' | 'bottom' = 'top';

    if (left + width + margin > vw) {
      left = Math.max(margin, x - width - 2);
      horiz = 'right';
    }
    if (top + height + margin > vh) {
      top = Math.max(margin, y - height - 2);
      vert = 'bottom';
    }
    left = Math.max(margin, Math.min(left, vw - width - margin));
    top = Math.max(margin, Math.min(top, vh - height - margin));

    setPos({ left, top, origin: `${vert} ${horiz}` });
  }, [open, x, y, normalizedEntries.length]);

  // Global dismiss & keyboard navigation while open
  useEffect(() => {
    if (!open) return undefined;

    const handlePointerDown = (ev: MouseEvent) => {
      const target = ev.target as Node | null;
      if (menuRef.current && target && menuRef.current.contains(target)) {
        return;
      }
      onCloseRef.current();
    };

    const handleScroll = (ev: Event) => {
      const target = ev.target as Node | null;
      if (menuRef.current && target && menuRef.current.contains(target)) {
        return;
      }
      onCloseRef.current();
    };

    const handleBlurOrResize = () => {
      onCloseRef.current();
    };

    const handleKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        onCloseRef.current();
        return;
      }

      if (enabledIndices.length === 0) return;

      const selectByKeyboard = (nextIdx: number) => {
        pointerLockRef.current = true;
        activeIdxRef.current = nextIdx;
        setActiveIdx(nextIdx);
        const btn = itemRefs.current[nextIdx];
        if (btn && typeof btn.scrollIntoView === 'function') {
          btn.scrollIntoView({ block: 'nearest' });
        }
      };

      if (ev.key === 'ArrowDown') {
        ev.preventDefault();
        ev.stopPropagation();
        const cur = activeIdxRef.current;
        const posInEnabled = enabledIndices.indexOf(cur);
        const next =
          posInEnabled < 0 || posInEnabled === enabledIndices.length - 1
            ? enabledIndices[0]
            : enabledIndices[posInEnabled + 1];
        selectByKeyboard(next);
        return;
      }

      if (ev.key === 'ArrowUp') {
        ev.preventDefault();
        ev.stopPropagation();
        const cur = activeIdxRef.current;
        const posInEnabled = enabledIndices.indexOf(cur);
        const next =
          posInEnabled <= 0
            ? enabledIndices[enabledIndices.length - 1]
            : enabledIndices[posInEnabled - 1];
        selectByKeyboard(next);
        return;
      }

      if (ev.key === 'Home') {
        ev.preventDefault();
        ev.stopPropagation();
        selectByKeyboard(enabledIndices[0]);
        return;
      }

      if (ev.key === 'End') {
        ev.preventDefault();
        ev.stopPropagation();
        selectByKeyboard(enabledIndices[enabledIndices.length - 1]);
        return;
      }

      if (ev.key === 'Enter' || ev.key === ' ') {
        const cur = activeIdxRef.current;
        if (cur >= 0) {
          const entry = normalizedEntries[cur];
          if (entry && entry.kind === 'action' && !entry.disabled) {
            ev.preventDefault();
            ev.stopPropagation();
            onCloseRef.current();
            void entry.onSelect();
          }
        }
      }
    };

    window.addEventListener('mousedown', handlePointerDown, true);
    window.addEventListener('scroll', handleScroll, true);
    window.addEventListener('resize', handleBlurOrResize);
    window.addEventListener('blur', handleBlurOrResize);
    window.addEventListener('keydown', handleKeyDown, true);

    return () => {
      window.removeEventListener('mousedown', handlePointerDown, true);
      window.removeEventListener('scroll', handleScroll, true);
      window.removeEventListener('resize', handleBlurOrResize);
      window.removeEventListener('blur', handleBlurOrResize);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [open, enabledIndices, normalizedEntries]);

  const offsetY = pos.origin.startsWith('bottom') ? 5 : -5;

  return (
    <AnimatePresence>
      {open && normalizedEntries.length > 0 && (
        <m.div
          ref={menuRef}
          role="menu"
          aria-label={ariaLabel}
          className="keel-ctx-menu"
          style={{
            left: pos.left,
            top: pos.top,
            transformOrigin: pos.origin,
          }}
          initial={{ opacity: 0, scale: 0.96, y: offsetY }}
          animate={{ opacity: 1, scale: 1, y: 0, transition: SPRING_POPOVER }}
          exit={{ opacity: 0, scale: 0.97, y: offsetY * 0.5, transition: FAST_EXIT }}
          onMouseDown={(e) => {
            // Prevent stealing focus or clearing text selection before Copy/Cut/Paste executes
            e.preventDefault();
            e.stopPropagation();
          }}
          onClick={(e) => e.stopPropagation()}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
          onMouseMove={() => {
            pointerLockRef.current = false;
          }}
          onMouseLeave={() => {
            if (!pointerLockRef.current) setActiveIdx(-1);
          }}
        >
          {normalizedEntries.map((entry, idx) => {
            if (entry.kind === 'separator') {
              return <div key={entry.id} className="kcm-sep" role="separator" />;
            }
            if (entry.kind === 'label') {
              return (
                <div key={entry.id} className="kcm-section-label">
                  {entry.text}
                </div>
              );
            }
            const isActive = idx === activeIdx;
            return (
              <button
                key={entry.id}
                ref={(el) => {
                  itemRefs.current[idx] = el;
                }}
                type="button"
                role="menuitem"
                disabled={entry.disabled}
                className={`kcm-item${isActive ? ' is-active' : ''}${
                  entry.danger ? ' is-danger' : ''
                }`}
                onMouseMove={() => {
                  pointerLockRef.current = false;
                  if (!entry.disabled && activeIdxRef.current !== idx) {
                    activeIdxRef.current = idx;
                    setActiveIdx(idx);
                  }
                }}
                onMouseEnter={() => {
                  if (!pointerLockRef.current && !entry.disabled && activeIdxRef.current !== idx) {
                    activeIdxRef.current = idx;
                    setActiveIdx(idx);
                  }
                }}
                onClick={() => {
                  if (entry.disabled) return;
                  onClose();
                  void entry.onSelect();
                }}
              >
                {hasAnyIcon && (
                  <span className="kcm-icon" aria-hidden="true">
                    {entry.icon}
                  </span>
                )}
                <span className="kcm-label">{entry.label}</span>
                {entry.shortcut && <span className="kcm-shortcut">{entry.shortcut}</span>}
              </button>
            );
          })}
        </m.div>
      )}
    </AnimatePresence>
  );
}

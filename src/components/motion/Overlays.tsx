import React, { useEffect, useRef } from 'react';
import { AnimatePresence, m } from 'motion/react';
import { FAST_EXIT, SPRING_POPOVER } from '../../lib/motion';
import { shouldCloseDialogOnEscape } from '../../lib/updaterFlow';

export type PopoverOrigin =
  | 'top left'
  | 'top center'
  | 'top right'
  | 'bottom left'
  | 'bottom center'
  | 'bottom right';

export interface AnchoredPopoverProps {
  open: boolean;
  origin?: PopoverOrigin;
  className?: string;
  style?: React.CSSProperties;
  role?: React.AriaRole;
  ariaLabel?: string;
  popoverRef?: React.Ref<HTMLDivElement>;
  onClick?: React.MouseEventHandler<HTMLDivElement>;
  onMouseDown?: React.MouseEventHandler<HTMLDivElement>;
  onContextMenu?: React.MouseEventHandler<HTMLDivElement>;
  children: React.ReactNode;
}

export function AnchoredPopover({
  open,
  origin = 'top left',
  className,
  style,
  role,
  ariaLabel,
  popoverRef,
  onClick,
  onMouseDown,
  onContextMenu,
  children,
}: AnchoredPopoverProps) {
  const offsetY = origin.startsWith('bottom') ? 6 : -6;

  return (
    <AnimatePresence>
      {open && (
        <m.div
          ref={popoverRef}
          role={role}
          aria-label={ariaLabel}
          className={className}
          style={{ ...style, transformOrigin: origin }}
          initial={{ opacity: 0, scale: 0.96, y: offsetY }}
          animate={{ opacity: 1, scale: 1, y: 0, transition: SPRING_POPOVER }}
          exit={{ opacity: 0, scale: 0.97, y: offsetY * 0.5, transition: FAST_EXIT }}
          onClick={onClick}
          onMouseDown={onMouseDown}
          onContextMenu={onContextMenu}
        >
          {children}
        </m.div>
      )}
    </AnimatePresence>
  );
}

export interface DialogShellProps {
  open: boolean;
  onClose: () => void;
  /** Optional active-IME Escape detector; when true, Escape reaches the input cleanly and never bubbles out. */
  isImeEscape?: (e: KeyboardEvent) => boolean;
  /** Optional Escape interceptor for non-IME dialog actions (e.g. clearing search); DialogShell suppresses bubbling when true. */
  onBeforeEscape?: (e: KeyboardEvent) => boolean;
  width?: number;
  ariaLabel: string;
  className?: string;
  children: React.ReactNode;
}

let nextDialogStackId = 1;
const openDialogStack: number[] = [];

export function DialogShell({
  open,
  onClose,
  isImeEscape,
  onBeforeEscape,
  width,
  ariaLabel,
  className,
  children,
}: DialogShellProps) {
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const isImeEscapeRef = useRef(isImeEscape);
  isImeEscapeRef.current = isImeEscape;
  const onBeforeEscapeRef = useRef(onBeforeEscape);
  onBeforeEscapeRef.current = onBeforeEscape;
  const openRef = useRef(open);
  openRef.current = open;
  const dialogIdRef = useRef<number>(0);
  if (dialogIdRef.current === 0) {
    dialogIdRef.current = nextDialogStackId++;
  }

  useEffect(() => {
    if (!open) return;

    const myId = dialogIdRef.current;
    openDialogStack.push(myId);

    previousFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;

    const raf = requestAnimationFrame(() => {
      const card = dialogRef.current;
      if (card && !card.contains(document.activeElement)) {
        card.focus({ preventScroll: true });
      }
    });

    let imeComposing = false;
    let lastCompositionEndTs = 0;

    const onCompositionStart = () => {
      imeComposing = true;
    };
    const onCompositionEnd = () => {
      imeComposing = false;
      lastCompositionEndTs =
        typeof performance !== 'undefined' && typeof performance.now === 'function'
          ? performance.now()
          : Date.now();
    };
    const onWindowBlur = () => {
      imeComposing = false;
    };

    const isActiveImeEscape = (e: KeyboardEvent): boolean =>
      Boolean(isImeEscapeRef.current?.(e)) ||
      !shouldCloseDialogOnEscape(e, imeComposing, lastCompositionEndTs);

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      // Only the topmost dialog in the stack responds to Escape so nested/stacked modals never close together.
      if (openDialogStack[openDialogStack.length - 1] !== myId) return;
      if (isActiveImeEscape(e)) return;
      e.preventDefault();
      e.stopPropagation();
      e.stopImmediatePropagation();
      if (onBeforeEscapeRef.current?.(e)) return;
      onCloseRef.current();
    };

    const onBubbleKeyDown = (e: KeyboardEvent) => {
      if (openDialogStack[openDialogStack.length - 1] !== myId) return;
      if (e.key === 'Escape' && isActiveImeEscape(e)) {
        // Prevent active IME-cancel Escape from bubbling to global window Escape handlers.
        e.stopPropagation();
      }
    };

    window.addEventListener('compositionstart', onCompositionStart, true);
    window.addEventListener('compositionend', onCompositionEnd, true);
    window.addEventListener('blur', onWindowBlur);
    window.addEventListener('keydown', onKeyDown, true);
    document.addEventListener('keydown', onBubbleKeyDown);
    return () => {
      const idx = openDialogStack.lastIndexOf(myId);
      if (idx >= 0) openDialogStack.splice(idx, 1);
      cancelAnimationFrame(raf);
      window.removeEventListener('compositionstart', onCompositionStart, true);
      window.removeEventListener('compositionend', onCompositionEnd, true);
      window.removeEventListener('blur', onWindowBlur);
      window.removeEventListener('keydown', onKeyDown, true);
      document.removeEventListener('keydown', onBubbleKeyDown);
      const prev = previousFocusRef.current;
      if (prev && prev.isConnected) {
        requestAnimationFrame(() => prev.focus({ preventScroll: true }));
      }
      previousFocusRef.current = null;
    };
  }, [open]);

  return (
    <AnimatePresence>
      {open && (
        <m.div
          className="modal-backdrop"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1, transition: { duration: 0.16 } }}
          exit={{ opacity: 0, pointerEvents: 'none', transition: FAST_EXIT }}
          onClick={() => {
            if (!openRef.current) return;
            onCloseRef.current();
          }}
        >
          <m.div
            ref={dialogRef}
            role="dialog"
            aria-modal="true"
            aria-label={ariaLabel}
            tabIndex={-1}
            className={className ? `modal-card ${className}` : 'modal-card'}
            style={width ? { width } : undefined}
            initial={{ opacity: 0, scale: 0.96, y: 6 }}
            animate={{ opacity: 1, scale: 1, y: 0, transition: SPRING_POPOVER }}
            exit={{ opacity: 0, scale: 0.97, y: 4, transition: FAST_EXIT }}
            onClick={(e) => e.stopPropagation()}
          >
            {children}
          </m.div>
        </m.div>
      )}
    </AnimatePresence>
  );
}

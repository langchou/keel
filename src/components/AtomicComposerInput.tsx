import React, {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
} from 'react';
import {
  applyPlainTextReplacement,
  clampSelectionOutsideChips,
  COMPOSER_EDITOR_ATTR,
  ComposerUndoStack,
  extractSafeClipboardPlainText,
  findNextAtomicChip,
  findPreviousAtomicChip,
  getAtomicChipCanonicalToken,
  getAtomicChipCategory,
  getAtomicChipImageIndex,
  getCanonicalOffsetForDomPoint,
  IMG_CHIP_ATTR,
  isAtomicChipNode,
  isFormattingInputType,
  isSentinelBrNode,
  MENTION_CHIP_ATTR,
  parseComposerSegments,
  renderComposerDom,
  resolveDomPointFromCanonicalOffset,
  serializeComposerDom,
  serializeComposerDomWithSelection,
  type ComposerEditorHostElement,
  type ComposerSelection,
  type DomSelectionPoints,
  type ImageChipMeta,
  type MentionChipCategory,
  type MentionChipMeta,
  type MentionChipParseOptions,
} from '../lib/composerDocument';
import {
  applyImagePlaceholderOps,
  formatImagePlaceholder,
  insertImagePlaceholdersAtSelection,
  removeImagePlaceholderFromText,
  resolveImageIndexList,
  type PendingImagePlaceholderOp,
} from '../lib/imagePlaceholders';
import type { useImeGuard } from '../lib/ime';
import { ipc } from '../lib/ipc';
import type { PromptAttachment } from '../types/ipc';

const EMPTY_ATTACHMENTS: readonly PromptAttachment[] = [];

export interface AtomicComposerInputHandle {
  getElement: () => HTMLDivElement | null;
  getValue: () => string;
  getSelection: () => ComposerSelection;
  setValue: (
    nextValue: string,
    selection?: ComposerSelection,
    opts?: {
      recordHistory?: boolean;
      forceChipIndices?: readonly number[];
      skipFocus?: boolean;
    },
  ) => void;
  insertImageChips: (indices: readonly number[]) => {
    nextText: string;
    nextCaret: number;
    changed: boolean;
  };
  removeImageChip: (imageIndex: number) => {
    nextText: string;
    nextCaret: number;
    removedCount: number;
  };
  applyQueuedImageOps: (
    ops: readonly PendingImagePlaceholderOp[],
    opts?: { skipFocus?: boolean },
  ) => { nextText: string; nextCaret: number; changed: boolean };
  replaceSelection: (replacement: string, opts?: { recordHistory?: boolean }) => boolean;
  resetSession: (text: string, selection?: ComposerSelection) => void;
  focus: () => void;
  selectAll: () => void;
}

export interface AtomicComposerInputProps {
  value: string;
  attachments?: readonly PromptAttachment[];
  /** Known lowercase Bot / Swarm worker handles (without `@`) rendered as atomic `@bot` chips. */
  knownBotHandles?: ReadonlySet<string>;
  /** Optional rich chip metadata (label, tooltip, token estimate, monogram seed). */
  mentionMetaByToken?: ReadonlyMap<string, MentionChipMeta>;
  /** Optional click callback for interactive chips (e.g. click `@file` or `@todo` chip). */
  onMentionChipClick?: (category: MentionChipCategory, rawToken: string) => void;
  disabled?: boolean;
  placeholder?: string;
  ariaLabel?: string;
  className?: string;
  ime: ReturnType<typeof useImeGuard>;
  onChange: (nextValue: string, selection: ComposerSelection) => void;
  onSelectionChange?: (selection: ComposerSelection) => void;
  onPaste?: React.ClipboardEventHandler<HTMLElement>;
  onLongPaste?: (plainText: string) => boolean;
  onDropImageFiles?: (files: File[]) => void;
  /** Runs right after IME guard, before editor chip/undo/newline keys. Return true to consume. */
  onPreKeyDown?: (e: React.KeyboardEvent<HTMLDivElement>) => boolean;
  /** Runs after editor keys when event is not defaultPrevented (e.g. Enter send / Cmd+Enter steer). */
  onPostKeyDown?: (e: React.KeyboardEvent<HTMLDivElement>) => void;
  onKeyUp?: (e: React.KeyboardEvent<HTMLDivElement>) => void;
  onCompositionUpdate?: () => void;
  onCompositionEnd?: (selection: ComposerSelection) => void;
  onBlur?: (selection: ComposerSelection) => void;
}

function getChildIndex(parent: Node, child: Node): number {
  const list = parent.childNodes;
  for (let i = 0; i < list.length; i += 1) {
    if (list[i] === child) return i;
  }
  return -1;
}

function findAncestorChip(root: HTMLElement, node: Node | null): HTMLElement | null {
  let cur: Node | null = node;
  while (cur && cur !== root) {
    if (isAtomicChipNode(cur)) {
      return cur as HTMLElement;
    }
    cur = cur.parentNode;
  }
  return null;
}

function getActiveDomSelectionPoints(el: HTMLElement): DomSelectionPoints | null {
  if (typeof window === 'undefined') return null;
  const sel = window.getSelection();
  if (
    !sel ||
    sel.rangeCount === 0 ||
    !el.contains(sel.anchorNode) ||
    !el.contains(sel.focusNode)
  ) {
    return null;
  }
  const range = sel.getRangeAt(0);
  return {
    startNode: range.startContainer,
    startOffset: range.startOffset,
    endNode: range.endContainer,
    endOffset: range.endOffset,
    collapsed: range.collapsed,
  };
}

function scrollCaretIntoView(el: HTMLElement): void {
  if (el.scrollHeight <= el.clientHeight) return;
  try {
    const sel = window.getSelection();
    if (!sel || sel.rangeCount === 0) return;
    const range = sel.getRangeAt(0);
    let rect = range.getBoundingClientRect();
    const hostRect = el.getBoundingClientRect();

    // WebKit frequently returns a zero-sized rect at element boundaries (before <br> or after chip)
    if (rect.height === 0 && rect.top === 0) {
      const container = range.startContainer;
      const offset = range.startOffset;
      if (container.nodeType === Node.ELEMENT_NODE) {
        const children = container.childNodes;
        const candidate =
          (offset < children.length ? children[offset] : null) ??
          (offset > 0 ? children[offset - 1] : null);
        if (candidate && candidate.nodeType === Node.ELEMENT_NODE) {
          rect = (candidate as HTMLElement).getBoundingClientRect();
        }
      }
      if (rect.height === 0 && rect.top === 0) {
        const count = el.childNodes.length;
        const hasTrailingSentinel = count > 0 && isSentinelBrNode(el.childNodes[count - 1]);
        const endBoundary = hasTrailingSentinel ? count - 1 : count;
        const atVeryEnd =
          (container === el && offset >= endBoundary) ||
          (container.nodeType === Node.TEXT_NODE &&
            container.parentNode === el &&
            container === el.childNodes[endBoundary - 1] &&
            offset >= (container.nodeValue?.length ?? 0));
        if (atVeryEnd) {
          el.scrollTop = el.scrollHeight;
        }
        return;
      }
    }

    if (rect.bottom > hostRect.bottom - 4) {
      el.scrollTop += rect.bottom - hostRect.bottom + 8;
    } else if (rect.top < hostRect.top + 4) {
      el.scrollTop -= hostRect.top - rect.top + 8;
    }
  } catch {
    // Ignore measurement errors in detached frames
  }
}

export const AtomicComposerInput = forwardRef<
  AtomicComposerInputHandle,
  AtomicComposerInputProps
>(function AtomicComposerInput(
  {
    value,
    attachments = EMPTY_ATTACHMENTS,
    knownBotHandles,
    mentionMetaByToken,
    onMentionChipClick,
    disabled = false,
    placeholder = '',
    ariaLabel = '对话输入框',
    className = '',
    ime,
    onChange,
    onSelectionChange,
    onPaste,
    onLongPaste,
    onDropImageFiles,
    onPreKeyDown,
    onPostKeyDown,
    onKeyUp,
    onCompositionUpdate,
    onCompositionEnd,
    onBlur,
  },
  ref,
) {
  const editorRef = useRef<ComposerEditorHostElement | null>(null);
  const lastSyncedValueRef = useRef<string | null>(null);
  const valueRef = useRef<string>(value);
  valueRef.current = value;
  const disabledRef = useRef<boolean>(disabled);
  disabledRef.current = disabled;

  const selectionRef = useRef<ComposerSelection>({
    start: value.length,
    end: value.length,
  });
  const selectedChipElRef = useRef<HTMLElement | null>(null);
  const pendingChipIndicesRef = useRef<Set<number>>(new Set());
  const undoStackRef = useRef<ComposerUndoStack>(
    new ComposerUndoStack({ text: value, start: value.length, end: value.length }),
  );
  const hasAnyChipRef = useRef<boolean>(false);
  const domVersionRef = useRef<number>(0);
  const lastResolvedDomSelRef = useRef<{
    startNode: Node | null;
    startOffset: number;
    endNode: Node | null;
    endOffset: number;
    collapsed: boolean;
    version: number;
  } | null>(null);

  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const onSelectionChangeRef = useRef(onSelectionChange);
  onSelectionChangeRef.current = onSelectionChange;

  const { attachedImageIndices, imageMetaByIndex } = useMemo(() => {
    const resolved = resolveImageIndexList(attachments);
    const indices = new Set<number>();
    const meta = new Map<number, ImageChipMeta>();
    for (let i = 0; i < attachments.length; i += 1) {
      const att = attachments[i];
      const idx = resolved[i];
      if (att.kind !== 'image' || idx === null) continue;
      indices.add(idx);
      meta.set(idx, { name: att.name });
    }
    return { attachedImageIndices: indices, imageMetaByIndex: meta };
  }, [attachments]);

  const attachedImageIndicesRef = useRef<ReadonlySet<number>>(attachedImageIndices);
  attachedImageIndicesRef.current = attachedImageIndices;
  const imageMetaByIndexRef = useRef<ReadonlyMap<number, ImageChipMeta>>(imageMetaByIndex);
  imageMetaByIndexRef.current = imageMetaByIndex;

  const mentionParseOpts = useMemo<MentionChipParseOptions>(
    () => ({
      enableMentions: true,
      knownBotHandles,
      mentionMetaByToken,
    }),
    [knownBotHandles, mentionMetaByToken],
  );
  const mentionParseOptsRef = useRef<MentionChipParseOptions>(mentionParseOpts);
  mentionParseOptsRef.current = mentionParseOpts;
  const onMentionChipClickRef = useRef(onMentionChipClick);
  onMentionChipClickRef.current = onMentionChipClick;

  // Reset IME composition state on unmount (e.g. when AskQuestionsCard docks mid-composition)
  useEffect(() => {
    return () => {
      ime.reset();
    };
  }, [ime]);

  // Prune any pending indices already reflected in `attachments`
  useEffect(() => {
    if (pendingChipIndicesRef.current.size === 0) return;
    for (const idx of Array.from(pendingChipIndicesRef.current)) {
      if (attachedImageIndices.has(idx)) {
        pendingChipIndicesRef.current.delete(idx);
      }
    }
  }, [attachedImageIndices]);

  // Keep rendered chip tooltips synced in-place when attachment filenames commit (zero DOM rebuild)
  useEffect(() => {
    const el = editorRef.current;
    if (!el || !hasAnyChipRef.current || imageMetaByIndex.size === 0) return;
    const chips = el.querySelectorAll<HTMLElement>(`[${IMG_CHIP_ATTR}]`);
    for (let i = 0; i < chips.length; i += 1) {
      const chip = chips[i];
      const idx = getAtomicChipImageIndex(chip);
      if (idx === null) continue;
      const name = imageMetaByIndex.get(idx)?.name;
      const nextTitle = name
        ? `图片 #${idx} · ${name}（退格键整块删除）`
        : `图片 #${idx}（退格键整块删除）`;
      if (chip.title !== nextTitle) {
        chip.title = nextTitle;
      }
    }
  }, [imageMetaByIndex]);

  const getEffectiveChipIndices = useCallback(
    (extra?: readonly number[]): ReadonlySet<number> => {
      if (pendingChipIndicesRef.current.size === 0 && (!extra || extra.length === 0)) {
        return attachedImageIndicesRef.current;
      }
      const merged = new Set<number>(attachedImageIndicesRef.current);
      for (const idx of pendingChipIndicesRef.current) {
        merged.add(idx);
      }
      if (extra) {
        for (const idx of extra) {
          merged.add(idx);
        }
      }
      return merged;
    },
    [],
  );

  const updateChipSelectionVisuals = useCallback(() => {
    const el = editorRef.current;
    if (!el) return;

    const activeChip = selectedChipElRef.current;
    if (activeChip && !el.contains(activeChip)) {
      selectedChipElRef.current = null;
    }

    const currentVirtual = selectedChipElRef.current;
    el.classList.toggle('has-selected-chip', Boolean(currentVirtual));

    if (!hasAnyChipRef.current) return;
    const chips = el.querySelectorAll<HTMLElement>(`[${IMG_CHIP_ATTR}], [${MENTION_CHIP_ATTR}]`);
    if (chips.length === 0) {
      hasAnyChipRef.current = false;
      return;
    }

    if (currentVirtual) {
      for (let i = 0; i < chips.length; i += 1) {
        const active = chips[i] === currentVirtual;
        chips[i].classList.toggle('is-selected', active);
        chips[i].classList.toggle('is-chip-selected', active);
      }
      return;
    }

    const sel = typeof window !== 'undefined' ? window.getSelection() : null;
    const hasNonCollapsedInEditor = Boolean(
      sel &&
        sel.rangeCount > 0 &&
        !sel.isCollapsed &&
        el.contains(sel.anchorNode) &&
        el.contains(sel.focusNode),
    );
    const range = hasNonCollapsedInEditor ? sel!.getRangeAt(0) : null;

    for (let i = 0; i < chips.length; i += 1) {
      const chip = chips[i];
      let highlighted = false;
      if (range) {
        try {
          highlighted = range.intersectsNode(chip);
        } catch {
          highlighted = false;
        }
      }
      chip.classList.toggle('is-selected', highlighted);
      chip.classList.toggle('is-chip-selected', highlighted);
    }
  }, []);

  const clearVirtualChipSelection = useCallback((): boolean => {
    if (!selectedChipElRef.current) return false;
    selectedChipElRef.current = null;
    lastResolvedDomSelRef.current = null;
    updateChipSelectionVisuals();
    return true;
  }, [updateChipSelectionVisuals]);

  // Reset IME and clear virtual chip selection whenever editor transitions to disabled
  useEffect(() => {
    if (!disabled) return;
    ime.reset();
    clearVirtualChipSelection();
  }, [clearVirtualChipSelection, disabled, ime]);

  const getChipCanonicalRange = useCallback(
    (el: HTMLElement, chip: HTMLElement): ComposerSelection => {
      const parent = chip.parentNode;
      if (!parent) {
        const len = serializeComposerDom(el).length;
        return { start: len, end: len };
      }
      const idx = getChildIndex(parent, chip);
      if (idx < 0) {
        const len = serializeComposerDom(el).length;
        return { start: len, end: len };
      }
      const res = serializeComposerDomWithSelection(el, {
        startNode: parent,
        startOffset: idx,
        endNode: parent,
        endOffset: idx + 1,
        collapsed: false,
      });
      return { start: res.start, end: res.end };
    },
    [],
  );

  const recordResolvedDomSelection = useCallback((pts: DomSelectionPoints | null) => {
    if (!pts) {
      lastResolvedDomSelRef.current = null;
      return;
    }
    lastResolvedDomSelRef.current = {
      startNode: pts.startNode as Node,
      startOffset: pts.startOffset,
      endNode: pts.endNode as Node,
      endOffset: pts.endOffset,
      collapsed: Boolean(pts.collapsed),
      version: domVersionRef.current,
    };
  }, []);

  const setDomCaretAtBoundary = useCallback(
    (node: Node, offset: number, opts?: { focus?: boolean }) => {
      const el = editorRef.current;
      if (!el) return;
      if (opts?.focus) {
        el.focus({ preventScroll: true });
      }
      const sel = window.getSelection();
      if (!sel) return;
      try {
        const range = el.ownerDocument.createRange();
        range.setStart(node, offset);
        range.collapse(true);
        sel.removeAllRanges();
        sel.addRange(range);
        recordResolvedDomSelection({
          startNode: node,
          startOffset: offset,
          endNode: node,
          endOffset: offset,
          collapsed: true,
        });
      } catch {
        // Ignore invalid range during rapid unmount
      }
    },
    [recordResolvedDomSelection],
  );

  const restoreDomSelection = useCallback(
    (start: number, end: number, opts?: { focus?: boolean }) => {
      const el = editorRef.current;
      if (!el) return;
      if (opts?.focus) {
        el.focus({ preventScroll: true });
      }
      const sel = window.getSelection();
      if (!sel) return;
      try {
        const startPt = resolveDomPointFromCanonicalOffset(el, start);
        const endPt =
          end === start ? startPt : resolveDomPointFromCanonicalOffset(el, end);
        const range = el.ownerDocument.createRange();
        range.setStart(startPt.node as Node, startPt.offset);
        range.setEnd(endPt.node as Node, endPt.offset);
        sel.removeAllRanges();
        sel.addRange(range);
        recordResolvedDomSelection({
          startNode: startPt.node,
          startOffset: startPt.offset,
          endNode: endPt.node,
          endOffset: endPt.offset,
          collapsed: range.collapsed,
        });
        scrollCaretIntoView(el);
      } catch {
        // Ignore selection errors if detached
      }
    },
    [recordResolvedDomSelection],
  );

  const notifySelectionIfChanged = useCallback((next: ComposerSelection) => {
    const prev = selectionRef.current;
    selectionRef.current = next;
    if (prev.start !== next.start || prev.end !== next.end) {
      onSelectionChangeRef.current?.(next);
    }
  }, []);

  /**
   * Single-pass pure snapshot of live canonical text, selection `[start, end]`, and chip presence.
   * Never mutates `selectionRef.current` so callers like `notifySelectionIfChanged` can diff cleanly.
   */
  const readLiveSnapshot = useCallback((): {
    text: string;
    start: number;
    end: number;
    hasChip: boolean;
  } => {
    const el = editorRef.current;
    if (!el) {
      return {
        text: valueRef.current,
        start: selectionRef.current.start,
        end: selectionRef.current.end,
        hasChip: hasAnyChipRef.current,
      };
    }

    if (selectedChipElRef.current && el.contains(selectedChipElRef.current)) {
      const chip = selectedChipElRef.current;
      const parent = chip.parentNode;
      const idx = parent ? getChildIndex(parent, chip) : -1;
      if (parent && idx >= 0) {
        const res = serializeComposerDomWithSelection(el, {
          startNode: parent,
          startOffset: idx,
          endNode: parent,
          endOffset: idx + 1,
          collapsed: false,
        });
        hasAnyChipRef.current = res.hasChip;
        return res;
      }
    }

    const domPts = getActiveDomSelectionPoints(el);
    if (domPts) {
      const res = serializeComposerDomWithSelection(el, domPts);
      hasAnyChipRef.current = res.hasChip;
      recordResolvedDomSelection(domPts);
      return res;
    }

    const res = serializeComposerDomWithSelection(el, null);
    hasAnyChipRef.current = res.hasChip;
    const clampedStart = Math.max(0, Math.min(res.text.length, selectionRef.current.start));
    const clampedEnd = Math.max(clampedStart, Math.min(res.text.length, selectionRef.current.end));
    return {
      text: res.text,
      start: clampedStart,
      end: clampedEnd,
      hasChip: res.hasChip,
    };
  }, [recordResolvedDomSelection]);

  const readLiveSelection = useCallback((): ComposerSelection => {
    const snap = readLiveSnapshot();
    return { start: snap.start, end: snap.end };
  }, [readLiveSnapshot]);

  const placeCaretBeforeChip = useCallback(
    (chip: HTMLElement) => {
      const el = editorRef.current;
      const parent = chip.parentNode;
      if (!el || !parent) return;
      const idx = getChildIndex(parent, chip);
      if (idx < 0) return;
      const prev = idx > 0 ? parent.childNodes[idx - 1] : null;
      if (prev && prev.nodeType === Node.TEXT_NODE) {
        setDomCaretAtBoundary(prev, (prev.nodeValue ?? '').length);
      } else {
        setDomCaretAtBoundary(parent, idx);
      }
      const pos = getCanonicalOffsetForDomPoint(el, parent, idx, 'start');
      notifySelectionIfChanged({ start: pos, end: pos });
      updateChipSelectionVisuals();
    },
    [notifySelectionIfChanged, setDomCaretAtBoundary, updateChipSelectionVisuals],
  );

  const placeCaretAfterChip = useCallback(
    (chip: HTMLElement) => {
      const el = editorRef.current;
      const parent = chip.parentNode;
      if (!el || !parent) return;
      const idx = getChildIndex(parent, chip);
      if (idx < 0) return;
      const next = idx + 1 < parent.childNodes.length ? parent.childNodes[idx + 1] : null;
      if (next && next.nodeType === Node.TEXT_NODE) {
        setDomCaretAtBoundary(next, 0);
      } else {
        setDomCaretAtBoundary(parent, idx + 1);
      }
      const pos = getCanonicalOffsetForDomPoint(el, parent, idx + 1, 'end');
      notifySelectionIfChanged({ start: pos, end: pos });
      updateChipSelectionVisuals();
    },
    [notifySelectionIfChanged, setDomCaretAtBoundary, updateChipSelectionVisuals],
  );

  const selectChipVirtually = useCallback(
    (chip: HTMLElement, opts?: { focus?: boolean }) => {
      const el = editorRef.current;
      const parent = chip.parentNode;
      if (!el || !parent || !el.contains(chip)) return;
      const idx = getChildIndex(parent, chip);
      if (idx < 0) return;

      selectedChipElRef.current = chip;
      // Place collapsed DOM caret cleanly after chip so focus & IME remain stable in WKWebView,
      // while `.has-selected-chip` hides the caret and `.is-selected` highlights the chip atomically.
      const next = idx + 1 < parent.childNodes.length ? parent.childNodes[idx + 1] : null;
      if (next && next.nodeType === Node.TEXT_NODE) {
        setDomCaretAtBoundary(next, 0, { focus: opts?.focus });
      } else {
        setDomCaretAtBoundary(parent, idx + 1, { focus: opts?.focus });
      }
      // Logical selection spans [chipStart, chipEnd] while DOM caret is collapsed after the chip;
      // clear DOM selection cache so deselecting right after the chip always re-syncs cleanly.
      lastResolvedDomSelRef.current = null;
      const chipRange = getChipCanonicalRange(el, chip);
      notifySelectionIfChanged(chipRange);
      updateChipSelectionVisuals();
    },
    [
      getChipCanonicalRange,
      notifySelectionIfChanged,
      setDomCaretAtBoundary,
      updateChipSelectionVisuals,
    ],
  );

  const selectAllContents = useCallback(() => {
    const el = editorRef.current;
    if (!el || disabledRef.current) return;
    clearVirtualChipSelection();
    el.focus({ preventScroll: true });
    const sel = window.getSelection();
    if (!sel) return;
    const range = el.ownerDocument.createRange();
    range.selectNodeContents(el);
    sel.removeAllRanges();
    sel.addRange(range);
    const snap = serializeComposerDomWithSelection(el, null);
    hasAnyChipRef.current = snap.hasChip;
    recordResolvedDomSelection(getActiveDomSelectionPoints(el));
    notifySelectionIfChanged({ start: 0, end: snap.text.length });
    updateChipSelectionVisuals();
  }, [
    clearVirtualChipSelection,
    notifySelectionIfChanged,
    recordResolvedDomSelection,
    updateChipSelectionVisuals,
  ]);

  const applyProgrammaticValue = useCallback(
    (
      nextText: string,
      nextSelection?: ComposerSelection,
      opts?: {
        recordHistory?: boolean;
        forceChipIndices?: readonly number[];
        skipFocus?: boolean;
        notifyChange?: boolean;
      },
    ) => {
      const el = editorRef.current;
      selectedChipElRef.current = null;

      if (opts?.forceChipIndices) {
        for (const idx of opts.forceChipIndices) {
          if (!attachedImageIndicesRef.current.has(idx)) {
            pendingChipIndicesRef.current.add(idx);
          }
        }
      }
      const chipSet = getEffectiveChipIndices(opts?.forceChipIndices);

      const fallbackCaret = nextText.length;
      const clampedSel = clampSelectionOutsideChips(
        nextText,
        nextSelection?.start ?? fallbackCaret,
        nextSelection?.end ?? nextSelection?.start ?? fallbackCaret,
        chipSet,
        'nearest',
        mentionParseOptsRef.current,
      );

      lastSyncedValueRef.current = nextText;
      valueRef.current = nextText;
      selectionRef.current = clampedSel;

      if (el) {
        domVersionRef.current += 1;
        lastResolvedDomSelRef.current = null;
        hasAnyChipRef.current = renderComposerDom(
          el,
          nextText,
          chipSet,
          imageMetaByIndexRef.current,
          mentionParseOptsRef.current,
        );
        updateChipSelectionVisuals();
        if (!opts?.skipFocus) {
          restoreDomSelection(clampedSel.start, clampedSel.end, { focus: true });
        } else if (typeof document !== 'undefined' && document.activeElement === el) {
          restoreDomSelection(clampedSel.start, clampedSel.end, { focus: false });
        }
      }

      if (opts?.recordHistory !== false) {
        undoStackRef.current.record(
          { text: nextText, start: clampedSel.start, end: clampedSel.end },
          { coalesce: false },
        );
      }

      if (opts?.notifyChange !== false) {
        onChangeRef.current(nextText, clampedSel);
      }
      onSelectionChangeRef.current?.(clampedSel);
    },
    [getEffectiveChipIndices, restoreDomSelection, updateChipSelectionVisuals],
  );

  const syncFromNativeDom = useCallback(
    (opts?: { coalesceUndo?: boolean }) => {
      const el = editorRef.current;
      if (!el) return;

      const domPts = getActiveDomSelectionPoints(el);
      const snap = serializeComposerDomWithSelection(el, domPts);
      const serialized = snap.text;

      if (serialized.length === 0 && el.childNodes.length > 0) {
        // Clear stray browser-inserted empty <br> so placeholder shows crisply
        el.replaceChildren();
      }
      el.dataset.empty = serialized.length === 0 ? 'true' : 'false';
      hasAnyChipRef.current = snap.hasChip;

      const rawStart = domPts
        ? snap.start
        : Math.max(0, Math.min(serialized.length, selectionRef.current.start));
      const rawEnd = domPts
        ? snap.end
        : Math.max(rawStart, Math.min(serialized.length, selectionRef.current.end));
      const chipSet = getEffectiveChipIndices();
      const sel = snap.hasChip
        ? clampSelectionOutsideChips(
            serialized,
            rawStart,
            rawEnd,
            chipSet,
            'nearest',
            mentionParseOptsRef.current,
          )
        : { start: rawStart, end: rawEnd };

      const prevSynced = lastSyncedValueRef.current;
      const prevSel = selectionRef.current;
      if (serialized !== prevSynced) {
        domVersionRef.current += 1;
      }
      lastSyncedValueRef.current = serialized;
      valueRef.current = serialized;
      selectionRef.current = sel;
      recordResolvedDomSelection(domPts);

      undoStackRef.current.record(
        { text: serialized, start: sel.start, end: sel.end },
        { coalesce: opts?.coalesceUndo ?? true },
      );

      if (serialized !== prevSynced) {
        onChangeRef.current(serialized, sel);
      }
      if (prevSel.start !== sel.start || prevSel.end !== sel.end || serialized !== prevSynced) {
        onSelectionChangeRef.current?.(sel);
      }
      updateChipSelectionVisuals();
    },
    [getEffectiveChipIndices, recordResolvedDomSelection, updateChipSelectionVisuals],
  );

  const performUndo = useCallback(() => {
    if (disabledRef.current || ime.isComposingNow()) return;
    const snap = readLiveSnapshot();
    const prev = undoStackRef.current.undo({
      text: snap.text,
      start: snap.start,
      end: snap.end,
    });
    if (!prev) return;
    applyProgrammaticValue(
      prev.text,
      { start: prev.start, end: prev.end },
      { recordHistory: false },
    );
  }, [applyProgrammaticValue, ime, readLiveSnapshot]);

  const performRedo = useCallback(() => {
    if (disabledRef.current || ime.isComposingNow()) return;
    const next = undoStackRef.current.redo();
    if (!next) return;
    applyProgrammaticValue(
      next.text,
      { start: next.start, end: next.end },
      { recordHistory: false },
    );
  }, [applyProgrammaticValue, ime]);

  const readSelectedCanonicalText = useCallback((): string => {
    const el = editorRef.current;
    if (!el) return '';
    if (selectedChipElRef.current && el.contains(selectedChipElRef.current)) {
      return getAtomicChipCanonicalToken(selectedChipElRef.current);
    }
    const domPts = getActiveDomSelectionPoints(el);
    if (!domPts || domPts.collapsed) return '';
    const snap = serializeComposerDomWithSelection(el, domPts);
    if (snap.start === snap.end) return '';
    return snap.text.slice(snap.start, snap.end);
  }, []);

  const replaceCurrentSelectionWithPlainText = useCallback(
    (replacement: string, opts?: { recordHistory?: boolean }): boolean => {
      if (disabledRef.current) return false;
      const snap = readLiveSnapshot();
      const chipSet = getEffectiveChipIndices();
      const { nextText, nextCaret } = applyPlainTextReplacement(
        snap.text,
        snap.start,
        snap.end,
        replacement,
        chipSet,
        mentionParseOptsRef.current,
      );
      applyProgrammaticValue(
        nextText,
        { start: nextCaret, end: nextCaret },
        { recordHistory: opts?.recordHistory ?? true },
      );
      return true;
    },
    [applyProgrammaticValue, getEffectiveChipIndices, readLiveSnapshot],
  );

  /**
   * Shared atomic deletion for Backspace / Delete and macOS Cocoa `deleteContentBackward` /
   * `deleteContentForward` (`Ctrl+H`, `Ctrl+D`, Edit -> Delete).
   * Implements two-step highlight-then-delete for adjacent atomic chips (1st Backspace highlights
   * `.is-chip-selected`, 2nd Backspace deletes atomically in 1 Undo step).
   */
  const tryDeleteAtomicChip = useCallback(
    (direction: 'backward' | 'forward', opts?: { immediate?: boolean }): boolean => {
      const el = editorRef.current;
      if (!el) return false;

      const virtualChip = selectedChipElRef.current;
      if (virtualChip && el.contains(virtualChip)) {
        const snap = readLiveSnapshot();
        const nextText = `${snap.text.slice(0, snap.start)}${snap.text.slice(snap.end)}`;
        applyProgrammaticValue(
          nextText,
          { start: snap.start, end: snap.start },
          { recordHistory: true },
        );
        return true;
      }

      const sel = typeof window !== 'undefined' ? window.getSelection() : null;
      if (!sel || sel.rangeCount === 0 || !el.contains(sel.anchorNode) || !el.contains(sel.focusNode)) {
        return false;
      }

      const range = sel.getRangeAt(0);
      if (!range.collapsed) {
        if (!hasAnyChipRef.current) return false;
        let touchesChip = false;
        const chips = el.querySelectorAll<HTMLElement>(`[${IMG_CHIP_ATTR}], [${MENTION_CHIP_ATTR}]`);
        for (let i = 0; i < chips.length; i += 1) {
          try {
            if (range.intersectsNode(chips[i])) {
              touchesChip = true;
              break;
            }
          } catch {
            // ignore
          }
        }
        if (!touchesChip) return false;
        const snap = readLiveSnapshot();
        const clamped = clampSelectionOutsideChips(
          snap.text,
          snap.start,
          snap.end,
          getEffectiveChipIndices(),
          'nearest',
          mentionParseOptsRef.current,
        );
        const nextText = `${snap.text.slice(0, clamped.start)}${snap.text.slice(clamped.end)}`;
        applyProgrammaticValue(
          nextText,
          { start: clamped.start, end: clamped.start },
          { recordHistory: true },
        );
        return true;
      }

      const adjacentChip =
        direction === 'backward'
          ? findPreviousAtomicChip(el, range.startContainer, range.startOffset)
          : findNextAtomicChip(el, range.startContainer, range.startOffset);
      if (!adjacentChip) return false;

      const chipEl = adjacentChip as HTMLElement;
      // Two-step highlight-then-delete on collapsed Backspace/Delete so users never accidentally delete chips
      if (!opts?.immediate) {
        selectChipVirtually(chipEl, { focus: true });
        return true;
      }

      const parent = chipEl.parentNode;
      const idx = parent ? getChildIndex(parent, chipEl) : -1;
      if (!parent || idx < 0) return false;
      const snap = serializeComposerDomWithSelection(el, {
        startNode: parent,
        startOffset: idx,
        endNode: parent,
        endOffset: idx + 1,
        collapsed: false,
      });
      const nextText = `${snap.text.slice(0, snap.start)}${snap.text.slice(snap.end)}`;
      applyProgrammaticValue(
        nextText,
        { start: snap.start, end: snap.start },
        { recordHistory: true },
      );
      return true;
    },
    [applyProgrammaticValue, getEffectiveChipIndices, readLiveSnapshot, selectChipVirtually],
  );

  // Sync external `value` updates (mount, controlled updates) without ever disrupting active IME
  useLayoutEffect(() => {
    const el = editorRef.current;
    if (!el) return;
    if (ime.isComposingNow()) return;

    if (lastSyncedValueRef.current === value) {
      el.dataset.empty = value.length === 0 ? 'true' : 'false';
      if (
        typeof document !== 'undefined' &&
        document.activeElement !== el &&
        (value.includes('[图片 #') || value.includes('@'))
      ) {
        const chipSet = getEffectiveChipIndices();
        const expectedChips = parseComposerSegments(value, chipSet, mentionParseOptsRef.current).filter(
          (s) => s.kind !== 'text',
        ).length;
        const renderedChips = el.querySelectorAll(`[${IMG_CHIP_ATTR}], [${MENTION_CHIP_ATTR}]`).length;
        if (expectedChips !== renderedChips) {
          domVersionRef.current += 1;
          lastResolvedDomSelRef.current = null;
          hasAnyChipRef.current = renderComposerDom(
            el,
            value,
            chipSet,
            imageMetaByIndexRef.current,
            mentionParseOptsRef.current,
          );
          updateChipSelectionVisuals();
        }
      }
      return;
    }

    const chipSet = getEffectiveChipIndices();
    const clampedSel = clampSelectionOutsideChips(
      value,
      selectionRef.current.start,
      selectionRef.current.end,
      chipSet,
      'nearest',
      mentionParseOptsRef.current,
    );
    selectedChipElRef.current = null;
    domVersionRef.current += 1;
    lastResolvedDomSelRef.current = null;
    hasAnyChipRef.current = renderComposerDom(
      el,
      value,
      chipSet,
      imageMetaByIndexRef.current,
      mentionParseOptsRef.current,
    );
    lastSyncedValueRef.current = value;
    selectionRef.current = clampedSel;
    updateChipSelectionVisuals();

    if (typeof document !== 'undefined' && document.activeElement === el) {
      restoreDomSelection(clampedSel.start, clampedSel.end, { focus: false });
    }
  }, [
    attachedImageIndices,
    getEffectiveChipIndices,
    ime,
    mentionParseOpts,
    restoreDomSelection,
    updateChipSelectionVisuals,
    value,
  ]);

  // Attach bridge for MainContextMenu (canonical copy/cut/paste/selectAll on composer)
  useEffect(() => {
    const el = editorRef.current;
    if (!el) return;
    el.__keelComposerBridge = {
      getCanonicalText: () => serializeComposerDom(el),
      getSelectedCanonicalText: () => readSelectedCanonicalText(),
      hasContent: () => serializeComposerDom(el).length > 0,
      replaceSelection: (replacement: string) =>
        replaceCurrentSelectionWithPlainText(replacement, { recordHistory: true }),
      selectAll: () => {
        selectAllContents();
      },
    };
    return () => {
      delete el.__keelComposerBridge;
    };
  }, [readSelectedCanonicalText, replaceCurrentSelectionWithPlainText, selectAllContents]);

  // Defense-in-depth selectionchange guard: never allow caret inside an atomic chip
  useEffect(() => {
    if (typeof document === 'undefined') return;
    const handleSelectionChange = () => {
      const el = editorRef.current;
      if (!el || document.activeElement !== el) return;
      if (ime.isComposingNow()) return;

      const sel = window.getSelection();
      if (!sel || sel.rangeCount === 0) return;
      if (!el.contains(sel.anchorNode) || !el.contains(sel.focusNode)) return;

      if (sel.isCollapsed) {
        const insideChip = findAncestorChip(el, sel.anchorNode);
        if (insideChip) {
          if (sel.anchorOffset === 0) {
            placeCaretBeforeChip(insideChip);
          } else {
            placeCaretAfterChip(insideChip);
          }
          return;
        }

        // O(1) validation for active virtual chip selection: keep if caret stays right after chip
        const virtualChip = selectedChipElRef.current;
        if (virtualChip) {
          if (!el.contains(virtualChip) || !virtualChip.parentNode) {
            selectedChipElRef.current = null;
          } else {
            const parent = virtualChip.parentNode;
            const idx = getChildIndex(parent, virtualChip);
            const nextSib = idx >= 0 && idx + 1 < parent.childNodes.length ? parent.childNodes[idx + 1] : null;
            const atPostChipBoundary =
              idx >= 0 &&
              ((sel.anchorNode === parent && sel.anchorOffset === idx + 1) ||
                (nextSib !== null &&
                  nextSib.nodeType === Node.TEXT_NODE &&
                  sel.anchorNode === nextSib &&
                  sel.anchorOffset === 0));
            if (atPostChipBoundary) {
              return;
            }
            selectedChipElRef.current = null;
          }
        }
      } else {
        selectedChipElRef.current = null;
      }

      // O(1) fast-path: skip redundant full DOM walk when selection tuple matches last resolved pass
      const range = sel.getRangeAt(0);
      const cached = lastResolvedDomSelRef.current;
      if (
        cached &&
        cached.version === domVersionRef.current &&
        cached.startNode === range.startContainer &&
        cached.startOffset === range.startOffset &&
        cached.endNode === range.endContainer &&
        cached.endOffset === range.endOffset &&
        cached.collapsed === range.collapsed
      ) {
        return;
      }

      const nextSel = readLiveSelection();
      notifySelectionIfChanged(nextSel);
      updateChipSelectionVisuals();
    };

    document.addEventListener('selectionchange', handleSelectionChange);
    return () => {
      document.removeEventListener('selectionchange', handleSelectionChange);
    };
  }, [
    ime,
    notifySelectionIfChanged,
    placeCaretAfterChip,
    placeCaretBeforeChip,
    readLiveSelection,
    updateChipSelectionVisuals,
  ]);

  useImperativeHandle(
    ref,
    () => ({
      getElement: () => editorRef.current,
      getValue: () => {
        const el = editorRef.current;
        if (!el) return valueRef.current;
        return serializeComposerDom(el);
      },
      getSelection: () => readLiveSelection(),
      setValue: (nextValue, selection, opts) => {
        applyProgrammaticValue(nextValue, selection, opts);
      },
      insertImageChips: (indices) => {
        const snap = readLiveSnapshot();
        const { nextText, nextCaret } = insertImagePlaceholdersAtSelection(
          snap.text,
          snap.start,
          snap.end,
          indices,
        );
        const changed = nextText !== snap.text;
        applyProgrammaticValue(
          nextText,
          { start: nextCaret, end: nextCaret },
          {
            recordHistory: changed,
            forceChipIndices: indices,
            skipFocus: false,
          },
        );
        return { nextText, nextCaret, changed };
      },
      removeImageChip: (imageIndex) => {
        pendingChipIndicesRef.current.delete(imageIndex);
        undoStackRef.current.purgeRemovedImageIndex(imageIndex);
        const snap = readLiveSnapshot();
        const { nextText, nextCaret, removedCount } = removeImagePlaceholderFromText(
          snap.text,
          imageIndex,
          snap.start,
        );
        if (removedCount === 0) {
          return { nextText: snap.text, nextCaret: snap.start, removedCount: 0 };
        }
        applyProgrammaticValue(
          nextText,
          { start: nextCaret, end: nextCaret },
          { recordHistory: false, skipFocus: false },
        );
        return { nextText, nextCaret, removedCount };
      },
      applyQueuedImageOps: (ops, opts) => {
        // Track net inserted indices with a Set so same-batch insert+remove never leaks
        const insertedIndicesSet = new Set<number>();
        for (const op of ops) {
          if (op.kind === 'insert') {
            for (const idx of op.indices) {
              insertedIndicesSet.add(idx);
            }
          } else {
            insertedIndicesSet.delete(op.imageIndex);
            pendingChipIndicesRef.current.delete(op.imageIndex);
            undoStackRef.current.purgeRemovedImageIndex(op.imageIndex);
          }
        }
        const insertedIndices = Array.from(insertedIndicesSet);
        const snap = readLiveSnapshot();
        const { nextText, nextCaret, changed } = applyImagePlaceholderOps(
          snap.text,
          snap.start,
          snap.end,
          ops,
        );
        if (changed) {
          applyProgrammaticValue(
            nextText,
            { start: nextCaret, end: nextCaret },
            {
              recordHistory: insertedIndices.length > 0,
              forceChipIndices: insertedIndices,
              skipFocus: opts?.skipFocus,
            },
          );
        }
        return { nextText, nextCaret, changed };
      },
      replaceSelection: (replacement, opts) =>
        replaceCurrentSelectionWithPlainText(replacement, opts),
      resetSession: (text, selection) => {
        ime.reset();
        pendingChipIndicesRef.current.clear();
        selectedChipElRef.current = null;
        const nextSel = selection ?? { start: text.length, end: text.length };
        undoStackRef.current.reset({
          text,
          start: nextSel.start,
          end: nextSel.end,
        });
        applyProgrammaticValue(text, nextSel, {
          recordHistory: false,
          skipFocus: true,
          notifyChange: false,
        });
      },
      focus: () => {
        const el = editorRef.current;
        if (!el || disabledRef.current) return;
        el.focus({ preventScroll: true });
        const sel = window.getSelection();
        if (!sel || sel.rangeCount === 0 || !el.contains(sel.anchorNode)) {
          restoreDomSelection(selectionRef.current.start, selectionRef.current.end, {
            focus: false,
          });
        }
      },
      selectAll: () => {
        selectAllContents();
      },
    }),
    [
      applyProgrammaticValue,
      ime,
      readLiveSelection,
      readLiveSnapshot,
      replaceCurrentSelectionWithPlainText,
      restoreDomSelection,
      selectAllContents,
    ],
  );

  const handleMouseDown = useCallback(
    (e: React.MouseEvent<HTMLDivElement>) => {
      if (disabled) return;
      const el = editorRef.current;
      if (!el) return;

      const targetNode = e.target as Node | null;
      const chip = findAncestorChip(el, targetNode);
      if (!chip) {
        if (clearVirtualChipSelection()) {
          notifySelectionIfChanged(readLiveSelection());
        }
        return;
      }

      const isContextClick = e.button === 2 || (e.button === 0 && e.ctrlKey);
      if (isContextClick) {
        // Prevent WKWebView from mutating selection on right-click / Ctrl+Click before contextmenu fires
        e.preventDefault();
        // Preserve existing multi-character selection if it already covers this chip
        const sel = typeof window !== 'undefined' ? window.getSelection() : null;
        if (
          sel &&
          sel.rangeCount > 0 &&
          !sel.isCollapsed &&
          el.contains(sel.anchorNode) &&
          el.contains(sel.focusNode)
        ) {
          try {
            if (sel.getRangeAt(0).intersectsNode(chip)) {
              return;
            }
          } catch {
            // fall through to single-chip virtual selection
          }
        }
        selectChipVirtually(chip, { focus: true });
        return;
      }

      if (e.button === 0 && !e.shiftKey) {
        // Atomic single-click selection: never allow caret inside the chip
        e.preventDefault();
        if ((e.metaKey || e.ctrlKey) && onMentionChipClickRef.current) {
          const cat = getAtomicChipCategory(chip);
          const tok = getAtomicChipCanonicalToken(chip);
          if (cat && cat !== 'image' && tok) {
            onMentionChipClickRef.current(cat, tok);
            return;
          }
        }
        selectChipVirtually(chip, { focus: true });
      }
    },
    [clearVirtualChipSelection, disabled, notifySelectionIfChanged, readLiveSelection, selectChipVirtually],
  );

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLDivElement>) => {
      if (disabled) return;

      // 1. IME guard ALWAYS runs first (Apple Pinyin / WeChat WeType / Sogou on WKWebView)
      if (ime.handleImeKeyDown(e)) return;

      // 2. Popover controls (@ mentions & / slash commands) take priority over editor keys
      if (onPreKeyDown?.(e)) return;
      if (e.defaultPrevented) return;

      const el = editorRef.current;
      if (!el) return;

      const isMod = e.metaKey || e.ctrlKey;
      const lowerKey = e.key.toLowerCase();

      // 3. Explicit Select All (Cmd/Ctrl+A) so chip-only drafts select cleanly in WKWebView
      if (isMod && !e.altKey && !e.shiftKey && lowerKey === 'a') {
        e.preventDefault();
        selectAllContents();
        return;
      }

      // 4. Explicit Copy / Cut (Cmd/Ctrl+C/X) on virtually selected chip OR chip-only range selections
      //    (WKWebView suppresses native copy/cut events when DOM selection is collapsed or covers only
      //    `-webkit-user-select: none` chips whose `window.getSelection().toString()` is empty)
      if (isMod && !e.altKey && !e.shiftKey && (lowerKey === 'c' || lowerKey === 'x')) {
        const hasVirtualChip = Boolean(selectedChipElRef.current && el.contains(selectedChipElRef.current));
        const nativeSelectionEmptyText =
          hasAnyChipRef.current &&
          typeof window !== 'undefined' &&
          (window.getSelection()?.toString() ?? '') === '';
        if (hasVirtualChip || nativeSelectionEmptyText) {
          const selected = readSelectedCanonicalText();
          if (selected) {
            e.preventDefault();
            void ipc.writeClipboardText(selected).catch(() => {});
            if (lowerKey === 'x') {
              tryDeleteAtomicChip('backward', { immediate: true });
            }
            return;
          }
        }
      }

      // 5. Deterministic Undo / Redo across typing + atomic chips + paste/cut
      if (isMod && !e.altKey && lowerKey === 'z') {
        e.preventDefault();
        if (e.shiftKey) {
          performRedo();
        } else {
          performUndo();
        }
        return;
      }
      if (e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey && lowerKey === 'y') {
        e.preventDefault();
        performRedo();
        return;
      }

      // 6. Block rich-text formatting hotkeys (Cmd/Ctrl + B / I / U)
      if (isMod && !e.altKey && !e.shiftKey && (lowerKey === 'b' || lowerKey === 'i' || lowerKey === 'u')) {
        e.preventDefault();
        return;
      }

      // 7. Escape clears virtual chip selection
      if (e.key === 'Escape' && selectedChipElRef.current) {
        e.preventDefault();
        const chip = selectedChipElRef.current;
        clearVirtualChipSelection();
        placeCaretAfterChip(chip);
        return;
      }

      // 8. Deterministic Shift+Enter newline (prevents WebKit inconsistent <div> wrapping)
      if (e.key === 'Enter' && e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey) {
        e.preventDefault();
        const snap = readLiveSnapshot();
        const insertStart = selectedChipElRef.current ? snap.end : snap.start;
        const insertEnd = selectedChipElRef.current ? snap.end : snap.end;
        clearVirtualChipSelection();
        const nextText = `${snap.text.slice(0, insertStart)}\n${snap.text.slice(insertEnd)}`;
        const nextCaret = insertStart + 1;
        applyProgrammaticValue(
          nextText,
          { start: nextCaret, end: nextCaret },
          { recordHistory: true },
        );
        return;
      }

      // 9. Atomic ArrowLeft / ArrowRight navigation across inline chips
      if ((e.key === 'ArrowLeft' || e.key === 'ArrowRight') && !e.metaKey && !e.ctrlKey && !e.altKey) {
        const virtualChip = selectedChipElRef.current;
        if (virtualChip && el.contains(virtualChip)) {
          e.preventDefault();
          const chipRange = getChipCanonicalRange(el, virtualChip);
          selectedChipElRef.current = null;
          if (e.shiftKey) {
            restoreDomSelection(chipRange.start, chipRange.end, { focus: false });
            notifySelectionIfChanged(chipRange);
            updateChipSelectionVisuals();
          } else if (e.key === 'ArrowLeft') {
            placeCaretBeforeChip(virtualChip);
          } else {
            placeCaretAfterChip(virtualChip);
          }
          return;
        }

        const sel = window.getSelection();
        if (sel && sel.rangeCount > 0 && el.contains(sel.anchorNode) && el.contains(sel.focusNode)) {
          if (sel.isCollapsed && !e.shiftKey) {
            const range = sel.getRangeAt(0);
            if (e.key === 'ArrowLeft') {
              const prevChip = findPreviousAtomicChip(el, range.startContainer, range.startOffset);
              if (prevChip) {
                e.preventDefault();
                placeCaretBeforeChip(prevChip as HTMLElement);
                return;
              }
            } else {
              const nextChip = findNextAtomicChip(el, range.startContainer, range.startOffset);
              if (nextChip) {
                e.preventDefault();
                placeCaretAfterChip(nextChip as HTMLElement);
                return;
              }
            }
          } else if (e.shiftKey && typeof sel.extend === 'function' && sel.focusNode) {
            if (e.key === 'ArrowLeft') {
              const prevChip = findPreviousAtomicChip(el, sel.focusNode, sel.focusOffset);
              if (prevChip && prevChip.parentNode) {
                const idx = getChildIndex(prevChip.parentNode as Node, prevChip as Node);
                if (idx >= 0) {
                  e.preventDefault();
                  sel.extend(prevChip.parentNode as Node, idx);
                  notifySelectionIfChanged(readLiveSelection());
                  updateChipSelectionVisuals();
                  return;
                }
              }
            } else {
              const nextChip = findNextAtomicChip(el, sel.focusNode, sel.focusOffset);
              if (nextChip && nextChip.parentNode) {
                const idx = getChildIndex(nextChip.parentNode as Node, nextChip as Node);
                if (idx >= 0) {
                  e.preventDefault();
                  sel.extend(nextChip.parentNode as Node, idx + 1);
                  notifySelectionIfChanged(readLiveSelection());
                  updateChipSelectionVisuals();
                  return;
                }
              }
            }
          }
        }
      }

      // 10. Atomic single-key Backspace / Delete for selected or adjacent chips
      if ((e.key === 'Backspace' || e.key === 'Delete') && !e.metaKey && !e.ctrlKey && !e.altKey) {
        if (tryDeleteAtomicChip(e.key === 'Backspace' ? 'backward' : 'forward')) {
          e.preventDefault();
          return;
        }
      }

      // 11. Clear virtual chip selection before normal printable typing or Enter
      if (
        selectedChipElRef.current &&
        !isMod &&
        !e.altKey &&
        (e.key.length === 1 || e.key === 'Enter' || e.key === 'ArrowUp' || e.key === 'ArrowDown')
      ) {
        clearVirtualChipSelection();
      }

      // 12. Delegate Enter send / Cmd+Enter steer to Composer
      onPostKeyDown?.(e);
    },
    [
      applyProgrammaticValue,
      clearVirtualChipSelection,
      disabled,
      getChipCanonicalRange,
      ime,
      notifySelectionIfChanged,
      onPostKeyDown,
      onPreKeyDown,
      performRedo,
      performUndo,
      placeCaretAfterChip,
      placeCaretBeforeChip,
      readLiveSelection,
      readLiveSnapshot,
      readSelectedCanonicalText,
      restoreDomSelection,
      selectAllContents,
      tryDeleteAtomicChip,
      updateChipSelectionVisuals,
    ],
  );

  const handleBeforeInput = useCallback(
    (e: React.FormEvent<HTMLDivElement>) => {
      ime.compositionProps.onBeforeInput(e);
      if (disabled) {
        e.preventDefault();
        return;
      }
      const inputType = (e.nativeEvent as InputEvent | undefined)?.inputType;
      if (isFormattingInputType(inputType)) {
        e.preventDefault();
        return;
      }
      if (inputType === 'historyUndo') {
        e.preventDefault();
        performUndo();
        return;
      }
      if (inputType === 'historyRedo') {
        e.preventDefault();
        performRedo();
        return;
      }
      if (
        !ime.isComposingNow() &&
        (inputType === 'deleteContentBackward' || inputType === 'deleteContentForward')
      ) {
        if (tryDeleteAtomicChip(inputType === 'deleteContentBackward' ? 'backward' : 'forward')) {
          e.preventDefault();
          return;
        }
      }
      if (
        inputType &&
        (inputType.startsWith('insertFromPaste') || inputType === 'insertFromDrop')
      ) {
        e.preventDefault();
        const dt = (e.nativeEvent as InputEvent | undefined)?.dataTransfer;
        const plain = extractSafeClipboardPlainText(dt);
        if (plain && !onLongPaste?.(plain)) {
          replaceCurrentSelectionWithPlainText(plain, { recordHistory: true });
        }
        return;
      }
      if (selectedChipElRef.current && inputType && inputType.startsWith('insert')) {
        clearVirtualChipSelection();
      }
    },
    [
      clearVirtualChipSelection,
      disabled,
      ime,
      onLongPaste,
      performRedo,
      performUndo,
      replaceCurrentSelectionWithPlainText,
      tryDeleteAtomicChip,
    ],
  );

  const handleInput = useCallback(() => {
    const el = editorRef.current;
    if (!el || disabled) return;
    if (ime.isComposingNow()) {
      el.dataset.empty = 'false';
      return;
    }
    clearVirtualChipSelection();
    syncFromNativeDom({ coalesceUndo: true });
  }, [clearVirtualChipSelection, disabled, ime, syncFromNativeDom]);

  const handleCompositionStart = useCallback(() => {
    ime.compositionProps.onCompositionStart();
    clearVirtualChipSelection();
    const el = editorRef.current;
    if (el) {
      el.dataset.empty = 'false';
    }
  }, [clearVirtualChipSelection, ime]);

  const handleCompositionUpdate = useCallback(() => {
    ime.compositionProps.onCompositionUpdate();
    const el = editorRef.current;
    if (el) {
      el.dataset.empty = 'false';
    }
    onCompositionUpdate?.();
  }, [ime, onCompositionUpdate]);

  const handleCompositionEnd = useCallback(() => {
    ime.compositionProps.onCompositionEnd();
    syncFromNativeDom({ coalesceUndo: false });
    onCompositionEnd?.(selectionRef.current);
  }, [ime, onCompositionEnd, syncFromNativeDom]);

  const handleKeyUp = useCallback(
    (e: React.KeyboardEvent<HTMLDivElement>) => {
      ime.compositionProps.onKeyUp(e);
      onKeyUp?.(e);
    },
    [ime, onKeyUp],
  );

  const handleCopy = useCallback(
    (e: React.ClipboardEvent<HTMLDivElement>) => {
      const selected = readSelectedCanonicalText();
      if (!selected) return;
      e.preventDefault();
      e.clipboardData.setData('text/plain', selected);
    },
    [readSelectedCanonicalText],
  );

  const handleCut = useCallback(
    (e: React.ClipboardEvent<HTMLDivElement>) => {
      if (disabled) return;
      const selected = readSelectedCanonicalText();
      if (!selected) return;
      e.preventDefault();
      e.clipboardData.setData('text/plain', selected);
      const snap = readLiveSnapshot();
      const clamped = clampSelectionOutsideChips(
        snap.text,
        snap.start,
        snap.end,
        getEffectiveChipIndices(),
        'nearest',
        mentionParseOptsRef.current,
      );
      const nextText = `${snap.text.slice(0, clamped.start)}${snap.text.slice(clamped.end)}`;
      applyProgrammaticValue(
        nextText,
        { start: clamped.start, end: clamped.start },
        { recordHistory: true },
      );
    },
    [
      applyProgrammaticValue,
      disabled,
      getEffectiveChipIndices,
      readLiveSnapshot,
      readSelectedCanonicalText,
    ],
  );

  const handlePaste = useCallback(
    (e: React.ClipboardEvent<HTMLDivElement>) => {
      if (disabled) {
        e.preventDefault();
        return;
      }
      // Let parent intercept image files from clipboard first
      onPaste?.(e);
      if (e.defaultPrevented) return;

      // Always intercept default HTML paste to prevent dirty markup / inline styles / XSS
      e.preventDefault();
      const plainText = extractSafeClipboardPlainText(e.clipboardData);
      if (!plainText) return;

      if (onLongPaste?.(plainText)) {
        return;
      }

      replaceCurrentSelectionWithPlainText(plainText, { recordHistory: true });
    },
    [disabled, onLongPaste, onPaste, replaceCurrentSelectionWithPlainText],
  );

  const handleDrop = useCallback(
    (e: React.DragEvent<HTMLDivElement>) => {
      if (disabled) {
        e.preventDefault();
        return;
      }
      const files = Array.from(e.dataTransfer?.files ?? []);
      const imageFiles = files.filter((f) => f.type.startsWith('image/'));
      if (imageFiles.length > 0) {
        e.preventDefault();
        onDropImageFiles?.(imageFiles);
        return;
      }

      // Always prevent raw HTML / DOM element drops into contenteditable
      e.preventDefault();
      const plainText = extractSafeClipboardPlainText(e.dataTransfer);
      if (!plainText) return;
      if (onLongPaste?.(plainText)) return;
      replaceCurrentSelectionWithPlainText(plainText, { recordHistory: true });
    },
    [disabled, onDropImageFiles, onLongPaste, replaceCurrentSelectionWithPlainText],
  );

  const handleBlur = useCallback(() => {
    const el = editorRef.current;
    let sel = readLiveSelection();
    if (el && selectedChipElRef.current && el.contains(selectedChipElRef.current)) {
      const chipRange = getChipCanonicalRange(el, selectedChipElRef.current);
      // Collapse virtual chip selection to after the chip on blur so toolbar actions
      // (e.g. clicking "插入 [图片 #2]" or "+ -> 召唤 Bot") append beside chip #1 instead of overwriting it.
      sel = { start: chipRange.end, end: chipRange.end };
    }
    selectionRef.current = sel;
    clearVirtualChipSelection();
    onBlur?.(sel);
  }, [clearVirtualChipSelection, getChipCanonicalRange, onBlur, readLiveSelection]);

  return (
    <div
      ref={editorRef}
      role="textbox"
      aria-multiline="true"
      aria-label={ariaLabel}
      aria-disabled={disabled || undefined}
      tabIndex={disabled ? -1 : 0}
      contentEditable={!disabled}
      suppressContentEditableWarning
      spellCheck={false}
      {...{ [COMPOSER_EDITOR_ATTR]: 'true' }}
      data-placeholder={placeholder}
      className={`${className} orca-composer-editor${disabled ? ' is-disabled' : ''}`.trim()}
      onMouseDown={handleMouseDown}
      onKeyDown={handleKeyDown}
      onKeyUp={handleKeyUp}
      onBeforeInput={handleBeforeInput}
      onInput={handleInput}
      onCompositionStart={handleCompositionStart}
      onCompositionUpdate={handleCompositionUpdate}
      onCompositionEnd={handleCompositionEnd}
      onCopy={handleCopy}
      onCut={handleCut}
      onPaste={handlePaste}
      onDrop={handleDrop}
      onBlur={handleBlur}
    />
  );
});

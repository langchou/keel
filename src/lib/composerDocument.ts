import {
  formatImagePlaceholder,
  isValidImageIndex,
  removeImagePlaceholderFromText,
} from './imagePlaceholders.ts';
import { deriveEntityMonogram, resolveEntityTone } from './entityMonogram.ts';

export const IMG_CHIP_ATTR = 'data-img-chip';
export const MENTION_CHIP_ATTR = 'data-keel-mention';
export const MENTION_CAT_ATTR = 'data-mention-cat';
export const SENTINEL_BR_ATTR = 'data-keel-sentinel';
export const COMPOSER_EDITOR_ATTR = 'data-keel-composer-editor';

const SVG_NS = 'http://www.w3.org/2000/svg';
const PLACEHOLDER_PREFIX = '[图片 #';
const DEFAULT_MAX_UNDO_ENTRIES = 100;
const DEFAULT_UNDO_COALESCE_MS = 650;

export type MentionChipCategory =
  | 'file'
  | 'folder'
  | 'diff'
  | 'commit'
  | 'terminal'
  | 'bot'
  | 'todo'
  | 'symbol';

export type ComposerSegment =
  | { kind: 'text'; text: string; start: number; end: number }
  | { kind: 'imageChip'; imageIndex: number; raw: string; start: number; end: number }
  | {
      kind: 'mentionChip';
      category: MentionChipCategory;
      raw: string;
      value: string;
      displayLabel: string;
      lineRange?: string;
      start: number;
      end: number;
    };

export interface MentionChipMeta {
  label?: string;
  tooltip?: string;
  tokenEstimate?: string;
  seed?: string;
  isSupervisor?: boolean;
}

export interface MentionChipParseOptions {
  enableMentions?: boolean;
  /** Lowercase known Bot / Swarm worker handles without leading `@`. */
  knownBotHandles?: ReadonlySet<string>;
  /** Optional rich label/tooltip/token metadata keyed by raw token or lowercase bot handle. */
  mentionMetaByToken?: ReadonlyMap<string, MentionChipMeta>;
}

export interface ComposerSelection {
  start: number;
  end: number;
}

export interface ComposerHistorySnapshot {
  text: string;
  start: number;
  end: number;
}

export interface ImageChipMeta {
  name?: string;
}

export interface ComposerEditorBridge {
  getCanonicalText: () => string;
  getSelectedCanonicalText: () => string;
  hasContent: () => boolean;
  replaceSelection: (replacement: string) => boolean;
  selectAll: () => void;
}

export interface ComposerEditorHostElement extends HTMLDivElement {
  __keelComposerBridge?: ComposerEditorBridge;
}

/**
 * Normalize clipboard plain text for insertion into the plain-text composer:
 * - Converts CRLF / CR line endings to LF (`\n`)
 * - Normalizes non-breaking spaces (`\u00A0`) to regular ASCII spaces
 * - Strips null bytes (`\0`) and zero-width spaces (`\u200B`)
 * - Never parses or executes HTML markup (XSS-safe by construction)
 */
export function sanitizePastedPlainText(raw: string): string {
  if (!raw) return '';
  return raw
    .replace(/\r\n?/g, '\n')
    .replace(/\u00a0/g, ' ')
    .replace(/[\u0000\u200b]/g, '');
}

/**
 * Extract ONLY `text/plain` from a clipboard payload, ignoring `text/html` entirely
 * so rich formatting, inline styles, scripts, and images can never leak into the DOM.
 */
export function extractSafeClipboardPlainText(
  clipboardData: { getData: (type: string) => string } | null | undefined,
): string {
  if (!clipboardData) return '';
  try {
    return sanitizePastedPlainText(clipboardData.getData('text/plain') ?? '');
  } catch {
    return '';
  }
}

/**
 * Identify `beforeinput` `inputType` values that would inject rich HTML formatting
 * (e.g. Cmd+B / Cmd+I / Cmd+U / lists / links) inside a `contenteditable` surface.
 */
export function isFormattingInputType(inputType: string | null | undefined): boolean {
  if (!inputType) return false;
  if (inputType.startsWith('format')) return true;
  return (
    inputType === 'insertOrderedList' ||
    inputType === 'insertUnorderedList' ||
    inputType === 'insertHorizontalRule' ||
    inputType === 'insertLink'
  );
}

function middleTruncateChipLabel(text: string, maxLen = 36): string {
  if (!text || text.length <= maxLen) return text;
  if (maxLen <= 5) return `${text.slice(0, Math.max(1, maxLen - 1))}…`;
  const keepEnd = Math.max(6, Math.floor((maxLen - 1) * 0.58));
  const keepStart = Math.max(3, maxLen - 1 - keepEnd);
  return `${text.slice(0, keepStart)}…${text.slice(text.length - keepEnd)}`;
}

function basenameOfPath(raw: string): string {
  const clean = raw.replace(/\\/g, '/').replace(/\/+$/, '');
  const idx = clean.lastIndexOf('/');
  return idx >= 0 ? clean.slice(idx + 1) : clean;
}

function isMentionTokenDelimiter(ch: string): boolean {
  return /[\s,，。;；)）\]】}》」?？!！、]/.test(ch);
}

function parseOptionalLineRangeTail(raw: string): { path: string; lineRange?: string } {
  const colonIdx = raw.lastIndexOf(':');
  if (colonIdx <= 1) return { path: raw };
  const tail = raw.slice(colonIdx + 1);
  if (/^L?\d+(?:-L?\d+)?$/i.test(tail)) {
    const normalized = tail
      .split('-')
      .map((part) => (part.toUpperCase().startsWith('L') ? `L${part.slice(1)}` : `L${part}`))
      .join('-');
    return { path: raw.slice(0, colonIdx), lineRange: normalized };
  }
  return { path: raw };
}

function readMentionPathArg(
  text: string,
  startIdx: number,
): { value: string; lineRange?: string; endIdx: number } | null {
  const len = text.length;
  if (startIdx >= len) return null;

  if (text[startIdx] === '"') {
    let i = startIdx + 1;
    let unescaped = '';
    let closedAt = -1;
    while (i < len) {
      const ch = text[i];
      if (ch === '\\' && i + 1 < len) {
        unescaped += text[i + 1];
        i += 2;
        continue;
      }
      if (ch === '"') {
        closedAt = i + 1;
        break;
      }
      if (ch === '\n') return null;
      unescaped += ch;
      i += 1;
    }
    if (closedAt < 0 || !unescaped.trim()) return null;
    let endIdx = closedAt;
    let lineRange: string | undefined;
    if (endIdx < len && text[endIdx] === ':') {
      let j = endIdx + 1;
      while (j < len && !isMentionTokenDelimiter(text[j])) {
        j += 1;
      }
      const rangeCand = text.slice(endIdx + 1, j);
      if (/^L?\d+(?:-L?\d+)?$/i.test(rangeCand)) {
        lineRange = rangeCand
          .split('-')
          .map((p) => (p.toUpperCase().startsWith('L') ? `L${p.slice(1)}` : `L${p}`))
          .join('-');
        endIdx = j;
      }
    }
    if (!lineRange) {
      const split = parseOptionalLineRangeTail(unescaped);
      if (split.lineRange) {
        return { value: split.path, lineRange: split.lineRange, endIdx };
      }
    }
    return { value: unescaped, lineRange, endIdx };
  }

  let endIdx = startIdx;
  while (endIdx < len && !isMentionTokenDelimiter(text[endIdx])) {
    endIdx += 1;
  }
  if (endIdx === startIdx) return null;
  const raw = text.slice(startIdx, endIdx);
  const split = parseOptionalLineRangeTail(raw);
  if (!split.path.trim()) return null;
  return { value: split.path, lineRange: split.lineRange, endIdx };
}

function tryMatchMentionChipAt(
  text: string,
  atIdx: number,
  sortedBotHandles: readonly string[],
): Extract<ComposerSegment, { kind: 'mentionChip' }> | null {
  const len = text.length;
  if (atIdx > 0 && /[a-zA-Z0-9._+-]/.test(text[atIdx - 1])) {
    return null;
  }
  const afterAt = atIdx + 1;
  if (afterAt >= len) return null;

  // 1. `@#<seq>` shorthand for `@todo:<seq>`
  if (text[afterAt] === '#') {
    let j = afterAt + 1;
    while (j < len && text[j] >= '0' && text[j] <= '9') j += 1;
    if (j > afterAt + 1 && (j >= len || isMentionTokenDelimiter(text[j]))) {
      const seq = text.slice(afterAt + 1, j);
      return {
        kind: 'mentionChip',
        category: 'todo',
        raw: text.slice(atIdx, j),
        value: seq,
        displayLabel: `#${seq}`,
        start: atIdx,
        end: j,
      };
    }
    return null;
  }

  // 2. Context keyword mentions (`@file:`, `@folder:`, `@diff`, `@commit`, `@terminal`, `@todo:`, `@sym:`)
  let kwEnd = afterAt;
  while (kwEnd < len && /[a-zA-Z]/.test(text[kwEnd])) kwEnd += 1;
  const kwLower = text.slice(afterAt, kwEnd).toLowerCase();
  const hasColon = kwEnd < len && text[kwEnd] === ':';
  const boundaryAfterKw = kwEnd >= len || isMentionTokenDelimiter(text[kwEnd]);

  if (kwLower === 'file' && hasColon) {
    const arg = readMentionPathArg(text, kwEnd + 1);
    if (arg) {
      const labelBase = middleTruncateChipLabel(basenameOfPath(arg.value) || arg.value, 36);
      return {
        kind: 'mentionChip',
        category: 'file',
        raw: text.slice(atIdx, arg.endIdx),
        value: arg.value,
        displayLabel: labelBase,
        lineRange: arg.lineRange,
        start: atIdx,
        end: arg.endIdx,
      };
    }
    return null;
  }

  if ((kwLower === 'folder' || kwLower === 'dir') && hasColon) {
    const arg = readMentionPathArg(text, kwEnd + 1);
    if (arg) {
      const clean = arg.value.replace(/\/+$/, '');
      const labelBase = middleTruncateChipLabel(`${basenameOfPath(clean) || clean}/`, 36);
      return {
        kind: 'mentionChip',
        category: 'folder',
        raw: text.slice(atIdx, arg.endIdx),
        value: clean,
        displayLabel: labelBase,
        start: atIdx,
        end: arg.endIdx,
      };
    }
    return null;
  }

  if (kwLower === 'diff') {
    if (hasColon) {
      const arg = readMentionPathArg(text, kwEnd + 1);
      if (arg) {
        const isStaged = arg.value.toLowerCase() === 'staged' || arg.value.toLowerCase() === 'cached';
        return {
          kind: 'mentionChip',
          category: 'diff',
          raw: text.slice(atIdx, arg.endIdx),
          value: arg.value,
          displayLabel: isStaged
            ? '暂存变更'
            : middleTruncateChipLabel(basenameOfPath(arg.value) || arg.value, 32),
          start: atIdx,
          end: arg.endIdx,
        };
      }
      return null;
    }
    if (boundaryAfterKw) {
      return {
        kind: 'mentionChip',
        category: 'diff',
        raw: text.slice(atIdx, kwEnd),
        value: 'working-tree',
        displayLabel: '未提交变更',
        start: atIdx,
        end: kwEnd,
      };
    }
  }

  if (kwLower === 'commit') {
    if (hasColon) {
      let j = kwEnd + 1;
      while (j < len && !isMentionTokenDelimiter(text[j])) j += 1;
      if (j > kwEnd + 1) {
        const ref = text.slice(kwEnd + 1, j);
        return {
          kind: 'mentionChip',
          category: 'commit',
          raw: text.slice(atIdx, j),
          value: ref,
          displayLabel: ref.length > 10 ? ref.slice(0, 7) : ref,
          start: atIdx,
          end: j,
        };
      }
      return null;
    }
    if (boundaryAfterKw) {
      return {
        kind: 'mentionChip',
        category: 'commit',
        raw: text.slice(atIdx, kwEnd),
        value: 'HEAD',
        displayLabel: 'HEAD',
        start: atIdx,
        end: kwEnd,
      };
    }
  }

  if (kwLower === 'terminal' || kwLower === 'term' || kwLower === 'pty') {
    if (hasColon) {
      let j = kwEnd + 1;
      while (j < len && !isMentionTokenDelimiter(text[j])) j += 1;
      if (j > kwEnd + 1) {
        const termId = text.slice(kwEnd + 1, j);
        return {
          kind: 'mentionChip',
          category: 'terminal',
          raw: text.slice(atIdx, j),
          value: termId,
          displayLabel: `Shell ${termId}`,
          start: atIdx,
          end: j,
        };
      }
      return null;
    }
    if (boundaryAfterKw) {
      return {
        kind: 'mentionChip',
        category: 'terminal',
        raw: text.slice(atIdx, kwEnd),
        value: 'recent',
        displayLabel: '终端输出',
        start: atIdx,
        end: kwEnd,
      };
    }
  }

  if (kwLower === 'todo' && hasColon) {
    let j = kwEnd + 1;
    if (j < len && text[j] === '#') j += 1;
    const digitsStart = j;
    while (j < len && text[j] >= '0' && text[j] <= '9') j += 1;
    if (j > digitsStart && (j >= len || isMentionTokenDelimiter(text[j]))) {
      const seq = text.slice(digitsStart, j);
      return {
        kind: 'mentionChip',
        category: 'todo',
        raw: text.slice(atIdx, j),
        value: seq,
        displayLabel: `#${seq}`,
        start: atIdx,
        end: j,
      };
    }
    return null;
  }

  if ((kwLower === 'sym' || kwLower === 'symbol') && hasColon) {
    let j = kwEnd + 1;
    while (j < len && !isMentionTokenDelimiter(text[j])) j += 1;
    if (j > kwEnd + 1) {
      const sym = text.slice(kwEnd + 1, j);
      return {
        kind: 'mentionChip',
        category: 'symbol',
        raw: text.slice(atIdx, j),
        value: sym,
        displayLabel: middleTruncateChipLabel(sym, 32),
        start: atIdx,
        end: j,
      };
    }
    return null;
  }

  // 3. Known `@bot` / `@worker` handles (longest-first matching, strict O(1) bounded window slice)
  if (sortedBotHandles.length > 0) {
    const maxHandleLen = sortedBotHandles[0].length;
    const windowLower = text.slice(afterAt, afterAt + maxHandleLen).toLowerCase();
    for (let k = 0; k < sortedBotHandles.length; k += 1) {
      const handleKey = sortedBotHandles[k];
      if (!windowLower.startsWith(handleKey)) continue;
      const endIdx = afterAt + handleKey.length;
      if (endIdx < len) {
        const next = text[endIdx];
        if (/^[a-z0-9._-]+$/i.test(handleKey)) {
          if (/[a-zA-Z0-9_-]/.test(next)) continue;
        } else if (!isMentionTokenDelimiter(next)) {
          continue;
        }
      }
      const raw = text.slice(atIdx, endIdx);
      return {
        kind: 'mentionChip',
        category: 'bot',
        raw,
        value: handleKey,
        displayLabel: raw,
        start: atIdx,
        end: endIdx,
      };
    }
  }

  return null;
}

/**
 * Strict O(N) parser splitting canonical composer text into plain-text runs,
 * atomic `[图片 #N]` chip segments, and (when enabled) atomic `@` mention chips
 * while skipping inline backtick code spans and fenced triple-backtick code blocks verbatim.
 *
 * Invariant: `serializeComposerSegments(parseComposerSegments(text, set, opts)) === text`.
 */
export function parseComposerSegments(
  text: string,
  attachedImageIndices?: ReadonlySet<number>,
  mentionOpts?: MentionChipParseOptions,
): ComposerSegment[] {
  if (!text) return [];

  const wantImages =
    (!attachedImageIndices || attachedImageIndices.size > 0) &&
    text.includes(PLACEHOLDER_PREFIX);
  const wantMentions = Boolean(mentionOpts?.enableMentions) && text.includes('@');

  // O(1) fast-path when neither image chips nor mention chips can occur
  if (!wantImages && !wantMentions) {
    return [{ kind: 'text', text, start: 0, end: text.length }];
  }

  const sortedBotHandles =
    wantMentions && mentionOpts?.knownBotHandles && mentionOpts.knownBotHandles.size > 0
      ? Array.from(mentionOpts.knownBotHandles)
          .map((h) => h.trim().replace(/^@+/, '').toLowerCase())
          .filter(Boolean)
          .sort((a, b) => b.length - a.length)
      : [];

  const segments: ComposerSegment[] = [];
  const len = text.length;
  let cursor = 0;
  let i = 0;
  // Monotonic newline cache so single-line backtick scans stay strictly O(N)
  let nextNl = -2;

  const flushText = (endIdx: number) => {
    if (endIdx <= cursor) return;
    const chunk = text.slice(cursor, endIdx);
    const prev = segments[segments.length - 1];
    if (prev && prev.kind === 'text' && prev.end === cursor) {
      prev.text += chunk;
      prev.end = endIdx;
    } else {
      segments.push({ kind: 'text', text: chunk, start: cursor, end: endIdx });
    }
    cursor = endIdx;
  };

  while (i < len) {
    const ch = text[i];

    // 1. Skip fenced ```...``` and inline `...` code spans verbatim
    if (ch === '`') {
      if (text.startsWith('```', i)) {
        const closeIdx = text.indexOf('```', i + 3);
        if (closeIdx !== -1) {
          i = closeIdx + 3;
          continue;
        }
      }
      const closeTick = text.indexOf('`', i + 1);
      if (closeTick !== -1) {
        if (nextNl !== -1 && nextNl <= i) {
          nextNl = text.indexOf('\n', i + 1);
        }
        if (nextNl === -1 || closeTick < nextNl) {
          i = closeTick + 1;
          continue;
        }
      }
      i += 1;
      continue;
    }

    // 2. Match canonical `[图片 #N]` token (positive u32 integer, no leading zero)
    if (wantImages && ch === '[' && text.startsWith(PLACEHOLDER_PREFIX, i)) {
      const digitsStart = i + PLACEHOLDER_PREFIX.length;
      if (digitsStart < len && text[digitsStart] >= '1' && text[digitsStart] <= '9') {
        let j = digitsStart;
        while (j < len && text[j] >= '0' && text[j] <= '9') {
          j += 1;
        }
        if (j < len && text[j] === ']') {
          const parsed = Number.parseInt(text.slice(digitsStart, j), 10);
          const tokenEnd = j + 1;
          if (
            isValidImageIndex(parsed) &&
            (!attachedImageIndices || attachedImageIndices.has(parsed))
          ) {
            flushText(i);
            segments.push({
              kind: 'imageChip',
              imageIndex: parsed,
              raw: text.slice(i, tokenEnd),
              start: i,
              end: tokenEnd,
            });
            cursor = tokenEnd;
            i = tokenEnd;
            continue;
          }
        }
      }
    }

    // 3. Match canonical `@` context/Bot mention chips when enabled
    if (wantMentions && ch === '@') {
      const mentionSeg = tryMatchMentionChipAt(text, i, sortedBotHandles);
      if (mentionSeg) {
        flushText(i);
        segments.push(mentionSeg);
        cursor = mentionSeg.end;
        i = mentionSeg.end;
        continue;
      }
    }

    i += 1;
  }

  flushText(len);
  return segments;
}

/**
 * Deterministic canonical serialization: every atomic image or mention chip always
 * serializes back to its exact canonical token.
 */
export function serializeComposerSegments(segments: readonly ComposerSegment[]): string {
  if (segments.length === 0) return '';
  let out = '';
  for (let i = 0; i < segments.length; i += 1) {
    const seg = segments[i];
    if (seg.kind === 'imageChip') {
      out += formatImagePlaceholder(seg.imageIndex);
    } else if (seg.kind === 'mentionChip') {
      out += seg.raw;
    } else {
      out += seg.text;
    }
  }
  return out;
}

/**
 * Clamp a canonical selection range so neither endpoint ever lands strictly inside
 * an atomic chip span `(seg.start, seg.end)`.
 */
export function clampSelectionOutsideChips(
  text: string,
  start: number,
  end: number,
  attachedImageIndices?: ReadonlySet<number>,
  bias: 'left' | 'right' | 'nearest' = 'nearest',
  mentionOpts?: MentionChipParseOptions,
): ComposerSelection {
  const len = text.length;
  let safeStart = Math.max(0, Math.min(len, Math.min(start, end)));
  let safeEnd = Math.max(safeStart, Math.min(len, Math.max(start, end)));
  const mightHaveImages =
    (!attachedImageIndices || attachedImageIndices.size > 0) &&
    text.includes(PLACEHOLDER_PREFIX);
  const mightHaveMentions = Boolean(mentionOpts?.enableMentions) && text.includes('@');
  if (len === 0 || (!mightHaveImages && !mightHaveMentions)) {
    return { start: safeStart, end: safeEnd };
  }

  const segments = parseComposerSegments(text, attachedImageIndices, mentionOpts);
  const snapPoint = (pos: number, pointBias: 'left' | 'right' | 'nearest'): number => {
    for (let i = 0; i < segments.length; i += 1) {
      const seg = segments[i];
      if (seg.kind === 'text') continue;
      if (pos > seg.start && pos < seg.end) {
        if (pointBias === 'left') return seg.start;
        if (pointBias === 'right') return seg.end;
        return pos - seg.start < seg.end - pos ? seg.start : seg.end;
      }
    }
    return pos;
  };

  if (safeStart === safeEnd) {
    const snapped = snapPoint(safeStart, bias);
    return { start: snapped, end: snapped };
  }

  // Non-collapsed selection intersecting a chip expands to cover the whole chip atomically
  safeStart = snapPoint(safeStart, 'left');
  safeEnd = snapPoint(safeEnd, 'right');
  return { start: safeStart, end: safeEnd };
}

/**
 * Apply sanitized plain-text replacement at canonical `[start, end]`, expanding any
 * partial chip intersection cleanly to whole-chip boundaries.
 */
export function applyPlainTextReplacement(
  text: string,
  start: number,
  end: number,
  rawPlainText: string,
  attachedImageIndices?: ReadonlySet<number>,
  mentionOpts?: MentionChipParseOptions,
): { nextText: string; nextCaret: number; sanitized: string } {
  const sanitized = sanitizePastedPlainText(rawPlainText);
  const clamped = clampSelectionOutsideChips(
    text,
    start,
    end,
    attachedImageIndices,
    'nearest',
    mentionOpts,
  );
  const nextText = `${text.slice(0, clamped.start)}${sanitized}${text.slice(clamped.end)}`;
  return {
    nextText,
    nextCaret: clamped.start + sanitized.length,
    sanitized,
  };
}

/**
 * Bounded, deterministic Undo/Redo stack for plain-text + atomic chip editing.
 * Coalesces rapid continuous typing while keeping chip insert/delete, paste, cut,
 * newlines, and mentions as crisp discrete undo boundaries.
 */
export class ComposerUndoStack {
  private past: ComposerHistorySnapshot[] = [];
  private future: ComposerHistorySnapshot[] = [];
  private current: ComposerHistorySnapshot;
  private lastRecordTs = 0;
  private readonly maxEntries: number;
  private readonly coalesceMs: number;

  constructor(
    initial: ComposerHistorySnapshot = { text: '', start: 0, end: 0 },
    opts?: { maxEntries?: number; coalesceMs?: number },
  ) {
    this.current = { ...initial };
    this.maxEntries = opts?.maxEntries ?? DEFAULT_MAX_UNDO_ENTRIES;
    this.coalesceMs = opts?.coalesceMs ?? DEFAULT_UNDO_COALESCE_MS;
  }

  reset(snapshot: ComposerHistorySnapshot): void {
    this.past = [];
    this.future = [];
    this.current = { ...snapshot };
    this.lastRecordTs = 0;
  }

  getCurrent(): ComposerHistorySnapshot {
    return { ...this.current };
  }

  canUndo(): boolean {
    return this.past.length > 0;
  }

  canRedo(): boolean {
    return this.future.length > 0;
  }

  /**
   * Record a new state transition.
   * When `coalesce` is true and the previous record occurred within `coalesceMs`
   * (e.g. continuous typing), updates `current` without pushing an intermediate step.
   */
  record(
    next: ComposerHistorySnapshot,
    opts?: { coalesce?: boolean; now?: number },
  ): void {
    if (next.text === this.current.text) {
      this.current = { ...next };
      return;
    }

    const now = opts?.now ?? Date.now();
    const canCoalesce =
      Boolean(opts?.coalesce) &&
      this.past.length > 0 &&
      this.future.length === 0 &&
      this.lastRecordTs > 0 &&
      now - this.lastRecordTs <= this.coalesceMs;

    if (!canCoalesce) {
      this.past.push({ ...this.current });
      if (this.past.length > this.maxEntries) {
        this.past.splice(0, this.past.length - this.maxEntries);
      }
    }

    this.future = [];
    this.current = { ...next };
    this.lastRecordTs = opts?.coalesce ? now : 0;
  }

  undo(liveSnapshot?: ComposerHistorySnapshot): ComposerHistorySnapshot | null {
    if (liveSnapshot && liveSnapshot.text !== this.current.text) {
      this.past.push({ ...this.current });
      if (this.past.length > this.maxEntries) {
        this.past.splice(0, this.past.length - this.maxEntries);
      }
      this.current = { ...liveSnapshot };
    }
    const prev = this.past.pop();
    if (!prev) return null;
    this.future.push({ ...this.current });
    if (this.future.length > this.maxEntries) {
      this.future.splice(0, this.future.length - this.maxEntries);
    }
    this.current = { ...prev };
    this.lastRecordTs = 0;
    return { ...prev };
  }

  redo(): ComposerHistorySnapshot | null {
    const next = this.future.pop();
    if (!next) return null;
    this.past.push({ ...this.current });
    if (this.past.length > this.maxEntries) {
      this.past.splice(0, this.past.length - this.maxEntries);
    }
    this.current = { ...next };
    this.lastRecordTs = 0;
    return { ...next };
  }

  /**
   * Strip a permanently deleted attachment's `[图片 #N]` references from history snapshots
   * so Undo/Redo never resurrects a ghost chip pointing to a deleted image attachment.
   */
  purgeRemovedImageIndex(imageIndex: number): void {
    if (!isValidImageIndex(imageIndex)) return;
    const cleanSnap = (snap: ComposerHistorySnapshot): ComposerHistorySnapshot => {
      const { nextText, nextCaret, removedCount } = removeImagePlaceholderFromText(
        snap.text,
        imageIndex,
        snap.start,
      );
      if (removedCount === 0) return snap;
      return { text: nextText, start: nextCaret, end: nextCaret };
    };

    const dedupeConsecutive = (list: ComposerHistorySnapshot[]): ComposerHistorySnapshot[] => {
      const out: ComposerHistorySnapshot[] = [];
      for (let i = 0; i < list.length; i += 1) {
        const cleaned = cleanSnap(list[i]);
        if (out.length === 0 || out[out.length - 1].text !== cleaned.text) {
          out.push(cleaned);
        }
      }
      return out;
    };

    this.current = cleanSnap(this.current);
    this.past = dedupeConsecutive(this.past);
    while (this.past.length > 0 && this.past[this.past.length - 1].text === this.current.text) {
      this.past.pop();
    }
    this.future = dedupeConsecutive(this.future);
    while (this.future.length > 0 && this.future[this.future.length - 1].text === this.current.text) {
      this.future.pop();
    }
  }
}

/* ============================================================================
   DOM Helpers (works with real browser DOM & minimal test DOM mocks)
   ============================================================================ */

export interface DomLikeNode {
  nodeType: number;
  nodeName?: string;
  nodeValue?: string | null;
  childNodes: ArrayLike<DomLikeNode>;
  parentNode?: DomLikeNode | null;
  getAttribute?: (name: string) => string | null;
}

export interface DomSelectionPoints {
  startNode: DomLikeNode;
  startOffset: number;
  endNode: DomLikeNode;
  endOffset: number;
  collapsed?: boolean;
}

export interface SerializedDomWithSelection {
  text: string;
  start: number;
  end: number;
  hasChip: boolean;
}

const NODE_TYPE_ELEMENT = 1;
const NODE_TYPE_TEXT = 3;

const BLOCK_TAG_NAMES = new Set(['DIV', 'P', 'LI', 'BLOCKQUOTE', 'PRE', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6']);

export function isAtomicChipNode(node: DomLikeNode | Node | null | undefined): boolean {
  if (!node || node.nodeType !== NODE_TYPE_ELEMENT) return false;
  const el = node as DomLikeNode;
  const imgRaw = el.getAttribute?.(IMG_CHIP_ATTR);
  if (imgRaw !== null && imgRaw !== undefined && imgRaw.length > 0) return true;
  const mentionRaw = el.getAttribute?.(MENTION_CHIP_ATTR);
  return mentionRaw !== null && mentionRaw !== undefined && mentionRaw.length > 0;
}

export function getAtomicChipImageIndex(node: DomLikeNode | Node | null | undefined): number | null {
  if (!node || node.nodeType !== NODE_TYPE_ELEMENT) return null;
  const raw = (node as DomLikeNode).getAttribute?.(IMG_CHIP_ATTR);
  if (!raw || !/^[1-9]\d*$/.test(raw)) return null;
  const parsed = Number.parseInt(raw, 10);
  return isValidImageIndex(parsed) ? parsed : null;
}

export function getAtomicChipCanonicalToken(node: DomLikeNode | Node | null | undefined): string {
  if (!isAtomicChipNode(node)) return '';
  const imgIdx = getAtomicChipImageIndex(node);
  if (imgIdx !== null) return formatImagePlaceholder(imgIdx);
  return (node as DomLikeNode).getAttribute?.(MENTION_CHIP_ATTR) ?? '';
}

export function getAtomicChipCategory(
  node: DomLikeNode | Node | null | undefined,
): MentionChipCategory | 'image' | null {
  if (!isAtomicChipNode(node)) return null;
  if (getAtomicChipImageIndex(node) !== null) return 'image';
  const cat = (node as DomLikeNode).getAttribute?.(MENTION_CAT_ATTR);
  return (cat as MentionChipCategory) || null;
}

export function isSentinelBrNode(node: DomLikeNode | Node | null | undefined): boolean {
  if (!node || node.nodeType !== NODE_TYPE_ELEMENT) return false;
  const el = node as DomLikeNode;
  return el.nodeName?.toUpperCase() === 'BR' && el.getAttribute?.(SENTINEL_BR_ATTR) === 'true';
}

function isBrNode(node: DomLikeNode | null | undefined): boolean {
  return Boolean(node && node.nodeType === NODE_TYPE_ELEMENT && node.nodeName?.toUpperCase() === 'BR');
}

function isBlockElement(node: DomLikeNode | null | undefined): boolean {
  if (!node || node.nodeType !== NODE_TYPE_ELEMENT) return false;
  if (isAtomicChipNode(node)) return false;
  return BLOCK_TAG_NAMES.has((node.nodeName ?? '').toUpperCase());
}

function normalizeDomTextChunk(raw: string): string {
  if (!raw) return '';
  return raw.replace(/\u00a0/g, ' ').replace(/\u200b/g, '');
}

/**
 * Single-pass DOM walker resolving canonical text, `hasChip` flag, and up to two
 * DOM selection endpoints (`start` and `end`) in one traversal with configurable
 * chip-descendant bias (`'start'` for range start, `'end'` for range end) so
 * drag-selections intersecting any chip atomically cover the whole chip.
 */
interface DualWalkState {
  out: string;
  hasChip: boolean;
  startNode: DomLikeNode | null;
  startOffset: number;
  startChipBias: 'start' | 'end';
  resolvedStart: number | null;
  endNode: DomLikeNode | null;
  endOffset: number;
  endChipBias: 'start' | 'end';
  resolvedEnd: number | null;
}

function isTrailingBogusBr(children: ArrayLike<DomLikeNode>, index: number): boolean {
  const node = children[index];
  if (!isBrNode(node)) return false;
  if (isSentinelBrNode(node)) return true;

  for (let k = index + 1; k < children.length; k += 1) {
    const next = children[k];
    if (next.nodeType === NODE_TYPE_TEXT) {
      if (normalizeDomTextChunk(next.nodeValue ?? '').length > 0) {
        return false;
      }
      continue;
    }
    return false;
  }

  return true;
}

function isDescendantOf(node: DomLikeNode | null | undefined, ancestor: DomLikeNode): boolean {
  let cur: DomLikeNode | null | undefined = node?.parentNode;
  while (cur) {
    if (cur === ancestor) return true;
    cur = cur.parentNode;
  }
  return false;
}

function resolvePointInsideChip(
  targetNode: DomLikeNode | null,
  targetOffset: number,
  chip: DomLikeNode,
  chipStart: number,
  chipEnd: number,
  bias: 'start' | 'end',
): number | null {
  if (!targetNode) return null;
  if (targetNode === chip) {
    if (targetOffset <= 0) return chipStart;
    if (targetOffset >= chip.childNodes.length) return chipEnd;
    return bias === 'start' ? chipStart : chipEnd;
  }
  if (isDescendantOf(targetNode, chip)) {
    return bias === 'start' ? chipStart : chipEnd;
  }
  return null;
}

function walkContainer(container: DomLikeNode, state: DualWalkState, isRoot: boolean): void {
  const children = container.childNodes;
  const count = children.length;

  const maybeResolveBoundaries = (boundaryIdx: number) => {
    if (
      state.resolvedStart === null &&
      state.startNode === container &&
      state.startOffset === boundaryIdx
    ) {
      state.resolvedStart = state.out.length;
    }
    if (
      state.resolvedEnd === null &&
      state.endNode === container &&
      state.endOffset === boundaryIdx
    ) {
      state.resolvedEnd = state.out.length;
    }
  };

  for (let i = 0; i < count; i += 1) {
    maybeResolveBoundaries(i);
    const child = children[i];

    if (child.nodeType === NODE_TYPE_TEXT) {
      const raw = child.nodeValue ?? '';
      if (state.resolvedStart === null && state.startNode === child) {
        const clamped = Math.max(0, Math.min(raw.length, state.startOffset));
        state.resolvedStart = state.out.length + normalizeDomTextChunk(raw.slice(0, clamped)).length;
      }
      if (state.resolvedEnd === null && state.endNode === child) {
        const clamped = Math.max(0, Math.min(raw.length, state.endOffset));
        state.resolvedEnd = state.out.length + normalizeDomTextChunk(raw.slice(0, clamped)).length;
      }
      state.out += normalizeDomTextChunk(raw);
      continue;
    }

    if (child.nodeType !== NODE_TYPE_ELEMENT) {
      continue;
    }

    if (isAtomicChipNode(child)) {
      state.hasChip = true;
      const token = getAtomicChipCanonicalToken(child);
      const chipStart = state.out.length;
      const chipEnd = chipStart + token.length;
      if (state.resolvedStart === null) {
        state.resolvedStart = resolvePointInsideChip(
          state.startNode,
          state.startOffset,
          child,
          chipStart,
          chipEnd,
          state.startChipBias,
        );
      }
      if (state.resolvedEnd === null) {
        state.resolvedEnd = resolvePointInsideChip(
          state.endNode,
          state.endOffset,
          child,
          chipStart,
          chipEnd,
          state.endChipBias,
        );
      }
      state.out += token;
      continue;
    }

    if (isBrNode(child)) {
      if (state.resolvedStart === null && state.startNode === child) {
        state.resolvedStart = state.out.length;
      }
      if (state.resolvedEnd === null && state.endNode === child) {
        state.resolvedEnd = state.out.length;
      }
      if (!isTrailingBogusBr(children, i)) {
        state.out += '\n';
      }
      continue;
    }

    if (isBlockElement(child)) {
      const hasPrecedingContent = i > 0 && state.out.length > 0 && !state.out.endsWith('\n');
      const prevSibling = i > 0 ? children[i - 1] : null;
      const prevWasEmptyBlock = Boolean(prevSibling && isBlockElement(prevSibling));
      if (hasPrecedingContent || (i > 0 && prevWasEmptyBlock)) {
        state.out += '\n';
      }
      walkContainer(child, state, false);
      continue;
    }

    walkContainer(child, state, false);
  }

  maybeResolveBoundaries(count);

  if (isRoot) {
    if (
      state.resolvedStart === null &&
      state.startNode === container &&
      state.startOffset > count
    ) {
      state.resolvedStart = state.out.length;
    }
    if (
      state.resolvedEnd === null &&
      state.endNode === container &&
      state.endOffset > count
    ) {
      state.resolvedEnd = state.out.length;
    }
  }
}

/**
 * Single-pass serialization of the composer DOM together with canonical `[start, end]`
 * selection offsets and `hasChip` presence (eliminates redundant per-keystroke DOM walks).
 */
export function serializeComposerDomWithSelection(
  root: DomLikeNode,
  selectionPoints?: DomSelectionPoints | null,
): SerializedDomWithSelection {
  const collapsed = Boolean(
    selectionPoints &&
      (selectionPoints.collapsed ??
        (selectionPoints.startNode === selectionPoints.endNode &&
          selectionPoints.startOffset === selectionPoints.endOffset)),
  );
  const state: DualWalkState = {
    out: '',
    hasChip: false,
    startNode: selectionPoints?.startNode ?? null,
    startOffset: selectionPoints?.startOffset ?? 0,
    startChipBias: collapsed ? 'end' : 'start',
    resolvedStart: null,
    endNode: selectionPoints && !collapsed ? selectionPoints.endNode : null,
    endOffset: selectionPoints && !collapsed ? selectionPoints.endOffset : 0,
    endChipBias: 'end',
    resolvedEnd: null,
  };
  walkContainer(root, state, true);

  if (!selectionPoints) {
    const len = state.out.length;
    return { text: state.out, start: len, end: len, hasChip: state.hasChip };
  }

  const rawStart = state.resolvedStart ?? state.out.length;
  const rawEnd = collapsed ? rawStart : state.resolvedEnd ?? state.out.length;
  return {
    text: state.out,
    start: Math.min(rawStart, rawEnd),
    end: Math.max(rawStart, rawEnd),
    hasChip: state.hasChip,
  };
}

/**
 * Deterministically serialize the `contenteditable` composer DOM into canonical
 * draft text with `[图片 #N]` placeholders, normalized spaces, and accurate newlines.
 */
export function serializeComposerDom(root: DomLikeNode): string {
  return serializeComposerDomWithSelection(root, null).text;
}

/**
 * Map a single DOM `(container, offset)` point inside `root` to its exact canonical
 * character offset in `serializeComposerDom(root)`.
 */
export function getCanonicalOffsetForDomPoint(
  root: DomLikeNode,
  targetNode: DomLikeNode,
  targetOffset: number,
  chipBias: 'start' | 'end' = 'end',
): number {
  const state: DualWalkState = {
    out: '',
    hasChip: false,
    startNode: targetNode,
    startOffset: targetOffset,
    startChipBias: chipBias,
    resolvedStart: null,
    endNode: null,
    endOffset: 0,
    endChipBias: 'end',
    resolvedEnd: null,
  };
  walkContainer(root, state, true);
  return state.resolvedStart ?? state.out.length;
}

/**
 * Map a canonical character offset inside `serializeComposerDom(root)` back to a concrete
 * DOM `(node, offset)` point outside any atomic chip.
 */
export function resolveDomPointFromCanonicalOffset(
  root: DomLikeNode,
  targetOffset: number,
): { node: DomLikeNode; offset: number } {
  const clampedTarget = Math.max(0, targetOffset);
  let consumed = 0;
  let endsWithNewline = false;

  const locateIn = (container: DomLikeNode): { node: DomLikeNode; offset: number } | null => {
    const children = container.childNodes;
    const count = children.length;

    for (let i = 0; i < count; i += 1) {
      const child = children[i];

      if (child.nodeType === NODE_TYPE_TEXT) {
        const raw = child.nodeValue ?? '';
        const norm = normalizeDomTextChunk(raw);
        if (clampedTarget <= consumed + norm.length) {
          const wanted = clampedTarget - consumed;
          if (raw.length === norm.length) {
            return { node: child, offset: wanted };
          }
          let normCount = 0;
          let rawIdx = 0;
          while (rawIdx < raw.length && normCount < wanted) {
            if (raw[rawIdx] !== '\u200b') {
              normCount += 1;
            }
            rawIdx += 1;
          }
          return { node: child, offset: rawIdx };
        }
        consumed += norm.length;
        if (norm.length > 0) {
          endsWithNewline = norm.endsWith('\n');
        }
        continue;
      }

      if (child.nodeType !== NODE_TYPE_ELEMENT) {
        continue;
      }

      if (isAtomicChipNode(child)) {
        const tokenLen = getAtomicChipCanonicalToken(child).length;
        if (clampedTarget <= consumed) {
          return { node: container, offset: i };
        }
        if (clampedTarget < consumed + tokenLen) {
          return clampedTarget - consumed < consumed + tokenLen - clampedTarget
            ? { node: container, offset: i }
            : { node: container, offset: i + 1 };
        }
        consumed += tokenLen;
        if (tokenLen > 0) {
          endsWithNewline = false;
        }
        if (clampedTarget === consumed) {
          const next = i + 1 < count ? children[i + 1] : null;
          if (next && next.nodeType === NODE_TYPE_TEXT) {
            return { node: next, offset: 0 };
          }
          return { node: container, offset: i + 1 };
        }
        continue;
      }

      if (isBrNode(child)) {
        if (isTrailingBogusBr(children, i)) {
          if (clampedTarget <= consumed) {
            return { node: container, offset: i };
          }
          continue;
        }
        if (clampedTarget <= consumed) {
          return { node: container, offset: i };
        }
        consumed += 1;
        endsWithNewline = true;
        if (clampedTarget === consumed) {
          const next = i + 1 < count ? children[i + 1] : null;
          if (next && next.nodeType === NODE_TYPE_TEXT) {
            return { node: next, offset: 0 };
          }
          return { node: container, offset: i + 1 };
        }
        continue;
      }

      if (isBlockElement(child)) {
        const prevSibling = i > 0 ? children[i - 1] : null;
        const hasPrecedingContent = i > 0 && consumed > 0 && !endsWithNewline;
        const prevWasBlock = Boolean(i > 0 && prevSibling && isBlockElement(prevSibling));
        if (hasPrecedingContent || prevWasBlock) {
          if (clampedTarget <= consumed) {
            return { node: container, offset: i };
          }
          consumed += 1;
          endsWithNewline = true;
        }
        const inner = locateIn(child);
        if (inner) return inner;
        continue;
      }

      const inner = locateIn(child);
      if (inner) return inner;
    }

    return null;
  };

  const found = locateIn(root);
  if (found) return found;

  const count = root.childNodes.length;
  if (count > 0 && isSentinelBrNode(root.childNodes[count - 1])) {
    return { node: root, offset: count - 1 };
  }
  return { node: root, offset: count };
}

/**
 * Find an atomic chip immediately preceding a collapsed DOM caret `(container, offset)`
 * within the same line/block, ignoring empty text nodes.
 */
export function findPreviousAtomicChip(
  root: DomLikeNode,
  container: DomLikeNode,
  offset: number,
): DomLikeNode | null {
  let curNode: DomLikeNode = container;
  let curOffset = offset;

  if (curNode.nodeType === NODE_TYPE_TEXT) {
    const beforeText = normalizeDomTextChunk((curNode.nodeValue ?? '').slice(0, curOffset));
    if (beforeText.length > 0) return null;
    const parent = curNode.parentNode;
    if (!parent) return null;
    curOffset = childIndexOf(parent, curNode);
    if (curOffset < 0) return null;
    curNode = parent;
  }

  while (curNode) {
    for (let idx = curOffset - 1; idx >= 0; idx -= 1) {
      const prev = curNode.childNodes[idx];
      if (prev.nodeType === NODE_TYPE_TEXT) {
        if (normalizeDomTextChunk(prev.nodeValue ?? '').length === 0) continue;
        return null;
      }
      if (isAtomicChipNode(prev)) return prev;
      return null;
    }
    // Never cross the root or a block wrapper boundary (line start)
    if (curNode === root || isBlockElement(curNode)) break;
    const parent = curNode.parentNode;
    if (!parent) break;
    curOffset = childIndexOf(parent, curNode);
    if (curOffset < 0) break;
    curNode = parent;
  }

  return null;
}

/**
 * Find an atomic chip immediately following a collapsed DOM caret `(container, offset)`
 * within the same line/block, ignoring empty text nodes.
 */
export function findNextAtomicChip(
  root: DomLikeNode,
  container: DomLikeNode,
  offset: number,
): DomLikeNode | null {
  let curNode: DomLikeNode = container;
  let curOffset = offset;

  if (curNode.nodeType === NODE_TYPE_TEXT) {
    const raw = curNode.nodeValue ?? '';
    const afterText = normalizeDomTextChunk(raw.slice(curOffset));
    if (afterText.length > 0) return null;
    const parent = curNode.parentNode;
    if (!parent) return null;
    const idx = childIndexOf(parent, curNode);
    if (idx < 0) return null;
    curNode = parent;
    curOffset = idx + 1;
  }

  while (curNode) {
    const count = curNode.childNodes.length;
    for (let idx = curOffset; idx < count; idx += 1) {
      const next = curNode.childNodes[idx];
      if (next.nodeType === NODE_TYPE_TEXT) {
        if (normalizeDomTextChunk(next.nodeValue ?? '').length === 0) continue;
        return null;
      }
      if (isAtomicChipNode(next)) return next;
      return null;
    }
    // Never cross the root or a block wrapper boundary (line end)
    if (curNode === root || isBlockElement(curNode)) break;
    const parent = curNode.parentNode;
    if (!parent) break;
    const idx = childIndexOf(parent, curNode);
    if (idx < 0) break;
    curNode = parent;
    curOffset = idx + 1;
  }

  return null;
}

function childIndexOf(parent: DomLikeNode, child: DomLikeNode): number {
  const list = parent.childNodes;
  for (let i = 0; i < list.length; i += 1) {
    if (list[i] === child) return i;
  }
  return -1;
}

/**
 * Build a non-editable atomic inline image chip element using pure DOM APIs (zero `innerHTML`).
 */
export function createImageChipElement(
  doc: Document,
  imageIndex: number,
  meta?: ImageChipMeta,
): HTMLSpanElement {
  const safeIndex = isValidImageIndex(imageIndex) ? imageIndex : 1;
  const canonical = formatImagePlaceholder(safeIndex);

  const chip = doc.createElement('span');
  chip.className = 'orca-img-chip';
  chip.setAttribute('contenteditable', 'false');
  chip.setAttribute(IMG_CHIP_ATTR, String(safeIndex));
  chip.setAttribute('draggable', 'false');
  chip.setAttribute('aria-label', canonical);
  chip.title = meta?.name
    ? `图片 #${safeIndex} · ${meta.name}（退格键整块删除）`
    : `图片 #${safeIndex}（退格键整块删除）`;

  // Compact static SVG image-frame glyph (zero innerHTML, XSS-safe)
  const iconWrap = doc.createElement('span');
  iconWrap.className = 'orca-img-chip-icon';
  iconWrap.setAttribute('aria-hidden', 'true');

  const svg = doc.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('width', '11');
  svg.setAttribute('height', '11');
  svg.setAttribute('viewBox', '0 0 16 16');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-width', '1.6');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('stroke-linejoin', 'round');

  const rect = doc.createElementNS(SVG_NS, 'rect');
  rect.setAttribute('x', '2');
  rect.setAttribute('y', '2.5');
  rect.setAttribute('width', '12');
  rect.setAttribute('height', '11');
  rect.setAttribute('rx', '2');

  const sun = doc.createElementNS(SVG_NS, 'circle');
  sun.setAttribute('cx', '6');
  sun.setAttribute('cy', '6.25');
  sun.setAttribute('r', '1.1');
  sun.setAttribute('fill', 'currentColor');
  sun.setAttribute('stroke', 'none');

  const ridge = doc.createElementNS(SVG_NS, 'path');
  ridge.setAttribute('d', 'M3.5 11.5L6.6 8.4L8.9 10.6L10.6 9.1L12.8 11.5');

  svg.appendChild(rect);
  svg.appendChild(sun);
  svg.appendChild(ridge);
  iconWrap.appendChild(svg);

  const label = doc.createElement('span');
  label.className = 'orca-img-chip-label';
  label.textContent = '图片';

  const idxSpan = doc.createElement('span');
  idxSpan.className = 'orca-img-chip-idx';
  idxSpan.textContent = `#${safeIndex}`;

  chip.appendChild(iconWrap);
  chip.appendChild(label);
  chip.appendChild(idxSpan);
  return chip;
}

function buildLucideSvgGlyph(doc: Document, category: Exclude<MentionChipCategory, 'bot'>): SVGSVGElement {
  const svg = doc.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('width', '12');
  svg.setAttribute('height', '12');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-width', '1.8');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('stroke-linejoin', 'round');

  const addPath = (d: string) => {
    const p = doc.createElementNS(SVG_NS, 'path');
    p.setAttribute('d', d);
    svg.appendChild(p);
  };
  const addCircle = (cx: string, cy: string, r: string) => {
    const c = doc.createElementNS(SVG_NS, 'circle');
    c.setAttribute('cx', cx);
    c.setAttribute('cy', cy);
    c.setAttribute('r', r);
    svg.appendChild(c);
  };

  switch (category) {
    case 'file':
      addPath('M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z');
      addPath('M14 2v4a2 2 0 0 0 2 2h4');
      addPath('m10 13-2 2 2 2');
      addPath('m14 17 2-2-2-2');
      break;
    case 'folder':
      addPath('M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z');
      break;
    case 'diff':
      addPath('M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z');
      addPath('M9 10h6');
      addPath('M12 13V7');
      addPath('M9 17h6');
      break;
    case 'commit':
      addCircle('12', '12', '3');
      addPath('M3 12h6');
      addPath('M15 12h6');
      break;
    case 'terminal':
      addPath('m4 17 6-6-6-6');
      addPath('M12 19h8');
      break;
    case 'todo':
      addPath('m9 11 3 3L22 4');
      addPath('M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11');
      break;
    case 'symbol':
      addPath('m18 16 4-4-4-4');
      addPath('m6 8-4 4 4 4');
      addPath('m14.5 4-5 16');
      break;
  }

  return svg;
}

/**
 * Build a non-editable atomic inline `@` mention chip element using strictly pure DOM APIs
 * (zero `innerHTML`, 100% XSS-safe). Uses `<EntityMonogram />`-parity geometry for `@bot`
 * and static Lucide vector paths for context categories.
 */
export function createMentionChipElement(
  doc: Document,
  seg: Extract<ComposerSegment, { kind: 'mentionChip' }>,
  meta?: MentionChipMeta,
): HTMLSpanElement {
  const chip = doc.createElement('span');
  chip.className = `orca-mention-chip cat-${seg.category}`;
  chip.setAttribute('contenteditable', 'false');
  chip.setAttribute(MENTION_CHIP_ATTR, seg.raw);
  chip.setAttribute(MENTION_CAT_ATTR, seg.category);
  chip.setAttribute('draggable', 'false');
  chip.setAttribute('aria-label', seg.raw);

  const tooltipParts: string[] = [];
  if (meta?.tooltip) {
    tooltipParts.push(meta.tooltip);
  } else {
    tooltipParts.push(seg.raw);
  }
  if (meta?.tokenEstimate) {
    tooltipParts.push(meta.tokenEstimate);
  }
  tooltipParts.push('按 2 次退格键整块删除');
  chip.title = tooltipParts.join(' · ');

  if (seg.category === 'bot') {
    const mono = doc.createElement('span');
    const seed = meta?.seed || seg.value || seg.raw;
    const tone = meta?.isSupervisor ? 'supervisor' : resolveEntityTone(seed);
    mono.className = `orca-mention-monogram em-badge${meta?.isSupervisor ? ' is-supervisor' : ''}`;
    mono.setAttribute('data-tone', tone);
    mono.setAttribute('aria-hidden', 'true');
    const glyph = deriveEntityMonogram(meta?.label || seg.raw, seed);
    mono.textContent = glyph;
    chip.appendChild(mono);
  } else {
    const iconWrap = doc.createElement('span');
    iconWrap.className = 'orca-mention-chip-icon';
    iconWrap.setAttribute('aria-hidden', 'true');
    iconWrap.appendChild(buildLucideSvgGlyph(doc, seg.category));
    chip.appendChild(iconWrap);
  }

  const label = doc.createElement('span');
  label.className = 'orca-mention-chip-label';
  label.textContent = meta?.label || seg.displayLabel;
  chip.appendChild(label);

  if (seg.lineRange) {
    const rangeSpan = doc.createElement('span');
    rangeSpan.className = 'orca-mention-chip-range';
    rangeSpan.textContent = `:${seg.lineRange}`;
    chip.appendChild(rangeSpan);
  }

  return chip;
}

/**
 * Render canonical draft text into a flat `contenteditable` DOM tree of text nodes,
 * atomic non-editable image/mention chips, and `<br>` line breaks (with a trailing sentinel `<br>`
 * whenever the draft ends on `\n` so the empty last line remains visible & focusable).
 *
 * Uses strictly `createTextNode` / `createElement` — zero `innerHTML`, 100% XSS-safe.
 */
export function renderComposerDom(
  root: HTMLElement,
  text: string,
  attachedImageIndices?: ReadonlySet<number>,
  imageMetaByIndex?: ReadonlyMap<number, ImageChipMeta>,
  mentionOpts?: MentionChipParseOptions,
): boolean {
  const doc = root.ownerDocument;
  const fragment = doc.createDocumentFragment();
  const segments = parseComposerSegments(text, attachedImageIndices, mentionOpts);
  let hasChip = false;

  for (let i = 0; i < segments.length; i += 1) {
    const seg = segments[i];
    if (seg.kind === 'imageChip') {
      hasChip = true;
      fragment.appendChild(
        createImageChipElement(doc, seg.imageIndex, imageMetaByIndex?.get(seg.imageIndex)),
      );
      continue;
    }
    if (seg.kind === 'mentionChip') {
      hasChip = true;
      const meta =
        mentionOpts?.mentionMetaByToken?.get(seg.raw) ??
        mentionOpts?.mentionMetaByToken?.get(seg.value.toLowerCase());
      fragment.appendChild(createMentionChipElement(doc, seg, meta));
      continue;
    }

    const lines = seg.text.split('\n');
    for (let li = 0; li < lines.length; li += 1) {
      if (li > 0) {
        fragment.appendChild(doc.createElement('br'));
      }
      if (lines[li].length > 0) {
        fragment.appendChild(doc.createTextNode(lines[li]));
      }
    }
  }

  if (text.endsWith('\n')) {
    const sentinel = doc.createElement('br');
    sentinel.setAttribute(SENTINEL_BR_ATTR, 'true');
    fragment.appendChild(sentinel);
  }

  root.replaceChildren(fragment);
  root.dataset.empty = text.length === 0 ? 'true' : 'false';
  return hasChip;
}

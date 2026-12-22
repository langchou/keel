import type { PromptAttachment } from '../types/ipc';

export const MAX_IMAGE_INDEX = 0xffff_ffff;

export type UserTextToken =
  | { kind: 'text'; raw: string }
  | { kind: 'code'; raw: string; value: string }
  | { kind: 'mention'; raw: string }
  | { kind: 'imageRef'; raw: string; imageIndex: number };

export function isValidImageIndex(value: unknown): value is number {
  return (
    typeof value === 'number' &&
    Number.isInteger(value) &&
    value >= 1 &&
    value <= MAX_IMAGE_INDEX
  );
}

export function formatImagePlaceholder(index: number): string {
  return `[图片 #${index}]`;
}

/**
 * Resolve stable 1-based image numbers by array position (exact mirror of Rust
 * `resolve_image_attachment_indices`):
 * 1. Preserve unique valid explicit `imageIndex` values first.
 * 2. Fill any legacy/unnumbered (or colliding) image attachments with the lowest unused positive integer.
 */
export function resolveImageIndexList(
  attachments: readonly PromptAttachment[],
): Array<number | null> {
  const claimed = new Set<number>();
  const resolved: Array<number | null> = new Array(attachments.length).fill(null);

  for (let i = 0; i < attachments.length; i += 1) {
    const att = attachments[i];
    if (att.kind !== 'image') continue;
    if (isValidImageIndex(att.imageIndex) && !claimed.has(att.imageIndex)) {
      claimed.add(att.imageIndex);
      resolved[i] = att.imageIndex;
    }
  }

  let nextIdx = 1;
  for (let i = 0; i < attachments.length; i += 1) {
    const att = attachments[i];
    if (att.kind !== 'image' || resolved[i] !== null) continue;
    while (claimed.has(nextIdx)) {
      nextIdx = nextIdx < MAX_IMAGE_INDEX ? nextIdx + 1 : 1;
    }
    claimed.add(nextIdx);
    resolved[i] = nextIdx;
    nextIdx = nextIdx < MAX_IMAGE_INDEX ? nextIdx + 1 : 1;
  }

  return resolved;
}

function allocNextUnusedImageIndex(used: Set<number>, hint: number): number {
  let candidate = hint >= 1 && hint < MAX_IMAGE_INDEX ? hint + 1 : 1;
  while (used.has(candidate)) {
    candidate = candidate < MAX_IMAGE_INDEX ? candidate + 1 : 1;
  }
  used.add(candidate);
  return candidate;
}

export function normalizeAttachmentsWithImageIndices(
  attachments: readonly PromptAttachment[],
  prevSeq = 0,
): { attachments: PromptAttachment[]; nextSeq: number } {
  if (attachments.length === 0) {
    return { attachments: [], nextSeq: 0 };
  }
  const resolvedList = resolveImageIndexList(attachments);
  let hasImages = false;
  let maxAssigned = 0;
  let changed = false;

  const normalized = attachments.map((att, i) => {
    if (att.kind !== 'image') {
      return att;
    }
    hasImages = true;
    const resolvedIdx = resolvedList[i]!;
    if (resolvedIdx > maxAssigned) {
      maxAssigned = resolvedIdx;
    }
    if (att.imageIndex === resolvedIdx) {
      return att;
    }
    changed = true;
    return { ...att, imageIndex: resolvedIdx };
  });

  const safePrevSeq =
    Number.isInteger(prevSeq) && prevSeq >= 0 && prevSeq <= MAX_IMAGE_INDEX ? prevSeq : 0;
  const nextSeq = hasImages ? Math.max(safePrevSeq, maxAssigned) : 0;
  return {
    attachments: changed ? normalized : (attachments as PromptAttachment[]),
    nextSeq,
  };
}

export interface AssignImageIndicesResult {
  nextAttachments: PromptAttachment[];
  added: PromptAttachment[];
  addedImages: Array<PromptAttachment & { imageIndex: number }>;
  nextSeq: number;
}

/**
 * Append incoming attachments to an existing draft list while deduplicating by path
 * and assigning monotonic 1-based `imageIndex` numbers to newly added images.
 */
export function assignImageIndices(
  prevAttachments: readonly PromptAttachment[],
  incoming: readonly PromptAttachment[],
  prevSeq = 0,
): AssignImageIndicesResult {
  const { attachments: normalizedPrev, nextSeq: baseSeq } =
    normalizeAttachmentsWithImageIndices(prevAttachments, prevSeq);

  const seenPaths = new Set(normalizedPrev.map((a) => a.path));
  const usedIndices = new Set<number>();
  for (const att of normalizedPrev) {
    if (att.kind === 'image' && isValidImageIndex(att.imageIndex)) {
      usedIndices.add(att.imageIndex);
    }
  }
  let seq = baseSeq;
  const added: PromptAttachment[] = [];
  const addedImages: Array<PromptAttachment & { imageIndex: number }> = [];

  for (const att of incoming) {
    if (!att.path || seenPaths.has(att.path)) continue;
    seenPaths.add(att.path);
    if (att.kind === 'image') {
      seq = allocNextUnusedImageIndex(usedIndices, seq);
      const numbered: PromptAttachment & { imageIndex: number } = {
        ...att,
        imageIndex: seq,
      };
      added.push(numbered);
      addedImages.push(numbered);
    } else {
      added.push(att);
    }
  }

  if (added.length === 0) {
    return {
      nextAttachments: normalizedPrev,
      added,
      addedImages,
      nextSeq: baseSeq,
    };
  }

  const nextAttachments = [...normalizedPrev, ...added];
  const hasImages = nextAttachments.some((a) => a.kind === 'image');
  return {
    nextAttachments,
    added,
    addedImages,
    nextSeq: hasImages ? seq : 0,
  };
}

export interface RemoveAttachmentResult {
  nextAttachments: PromptAttachment[];
  removedAttachment: PromptAttachment | null;
  removedImageIndex: number | null;
  nextSeq: number;
}

/**
 * Remove an attachment by ID without renumbering remaining images.
 * Resets `nextSeq` to `0` once no image attachments remain in the draft.
 */
export function removeAttachmentAndSyncSeq(
  prevAttachments: readonly PromptAttachment[],
  attId: string,
  prevSeq = 0,
): RemoveAttachmentResult {
  const resolvedList = resolveImageIndexList(prevAttachments);
  let removedAttachment: PromptAttachment | null = null;
  let removedImageIndex: number | null = null;
  const nextAttachments: PromptAttachment[] = [];
  let maxRemainingImageIdx = 0;
  let remainingImages = 0;

  for (let i = 0; i < prevAttachments.length; i += 1) {
    const att = prevAttachments[i];
    if (att.id === attId && !removedAttachment) {
      removedAttachment = att;
      if (att.kind === 'image') {
        removedImageIndex = resolvedList[i];
      }
      continue;
    }
    if (att.kind === 'image') {
      remainingImages += 1;
      const resolvedIdx = resolvedList[i]!;
      if (resolvedIdx > maxRemainingImageIdx) {
        maxRemainingImageIdx = resolvedIdx;
      }
      nextAttachments.push(
        att.imageIndex === resolvedIdx ? att : { ...att, imageIndex: resolvedIdx },
      );
    } else {
      nextAttachments.push(att);
    }
  }

  const safePrevSeq =
    Number.isInteger(prevSeq) && prevSeq >= 0 && prevSeq <= MAX_IMAGE_INDEX ? prevSeq : 0;
  const nextSeq =
    remainingImages > 0 ? Math.max(safePrevSeq, maxRemainingImageIdx) : 0;

  return {
    nextAttachments,
    removedAttachment,
    removedImageIndex,
    nextSeq,
  };
}

/**
 * Insert one or more `[图片 #N]` placeholders at the given textarea selection range,
 * adding single spaces only where needed so tokens never stick to adjacent text,
 * and positioning the caret immediately after the inserted placeholder.
 */
export function insertImagePlaceholdersAtSelection(
  text: string,
  selectionStart: number,
  selectionEnd: number,
  indices: readonly number[],
): { nextText: string; nextCaret: number } {
  const validIndices = indices.filter(isValidImageIndex);
  const clampedStart = Math.max(0, Math.min(text.length, selectionStart));
  const clampedEnd = Math.max(clampedStart, Math.min(text.length, selectionEnd));

  if (validIndices.length === 0) {
    return { nextText: text, nextCaret: clampedEnd };
  }

  const tokensText = validIndices.map(formatImagePlaceholder).join(' ');
  const before = text.slice(0, clampedStart);
  const after = text.slice(clampedEnd);

  const needsLeadingSpace = before.length > 0 && !/\s$/.test(before);
  const needsTrailingSpace = after.length === 0 || !/^\s/.test(after);
  const inserted = `${needsLeadingSpace ? ' ' : ''}${tokensText}${needsTrailingSpace ? ' ' : ''}`;
  const nextText = `${before}${inserted}${after}`;
  const nextCaret = before.length + inserted.length;

  return { nextText, nextCaret };
}

function isHorizontalSpace(ch: string): boolean {
  return ch === ' ' || ch === '\t';
}

function isAsciiAlnum(ch: string): boolean {
  if (!ch) return false;
  const code = ch.charCodeAt(0);
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122)
  );
}

/**
 * Remove all `[图片 #k]` placeholders matching `imageIndex` from a draft in strict O(N) time
 * (zero regex backtracking) while keeping surrounding spacing and newlines tidy, and adjust
 * the caret position accordingly.
 */
export function removeImagePlaceholderFromText(
  text: string,
  imageIndex: number,
  caretPos?: number,
): { nextText: string; nextCaret: number; removedCount: number } {
  const initialCaret =
    typeof caretPos === 'number' && Number.isFinite(caretPos)
      ? Math.max(0, Math.min(text.length, caretPos))
      : text.length;

  if (!isValidImageIndex(imageIndex)) {
    return { nextText: text, nextCaret: initialCaret, removedCount: 0 };
  }

  const token = formatImagePlaceholder(imageIndex);
  let firstHit = text.indexOf(token);
  if (firstHit === -1) {
    return { nextText: text, nextCaret: initialCaret, removedCount: 0 };
  }

  let out = '';
  let lastIndex = 0;
  let caretDelta = 0;
  let removedCount = 0;
  let hit = firstHit;

  while (hit !== -1) {
    removedCount += 1;

    // Expand left over horizontal whitespace only (stopping at lastIndex / newline)
    let runStart = hit;
    while (runStart > lastIndex && isHorizontalSpace(text[runStart - 1])) {
      runStart -= 1;
    }
    const leadingWsLen = hit - runStart;

    // Consume this token and any consecutive same-index tokens separated only by horizontal whitespace
    let pos = hit + token.length;
    while (pos < text.length) {
      let wsEnd = pos;
      while (wsEnd < text.length && isHorizontalSpace(text[wsEnd])) {
        wsEnd += 1;
      }
      if (text.startsWith(token, wsEnd)) {
        pos = wsEnd + token.length;
      } else {
        break;
      }
    }

    // Expand right over trailing horizontal whitespace
    let runEnd = pos;
    while (runEnd < text.length && isHorizontalSpace(text[runEnd])) {
      runEnd += 1;
    }
    const trailingWsLen = runEnd - pos;

    const beforeChar = runStart > 0 ? text[runStart - 1] : '';
    const afterChar = runEnd < text.length ? text[runEnd] : '';
    const atLineStart = !beforeChar || beforeChar === '\n';
    const atLineEnd = !afterChar || afterChar === '\n';

    let replacement = '';
    if (!atLineStart && !atLineEnd) {
      if (leadingWsLen > 0 && trailingWsLen > 0) {
        replacement = ' ';
      } else if (
        (leadingWsLen > 0 || trailingWsLen > 0) &&
        isAsciiAlnum(beforeChar) &&
        isAsciiAlnum(afterChar)
      ) {
        replacement = ' ';
      }
    }

    out += text.slice(lastIndex, runStart);
    out += replacement;
    lastIndex = runEnd;

    if (initialCaret >= runEnd) {
      caretDelta += replacement.length - (runEnd - runStart);
    } else if (initialCaret > runStart) {
      caretDelta += replacement.length - (initialCaret - runStart);
    }

    hit = text.indexOf(token, runEnd);
  }

  out += text.slice(lastIndex);
  const nextCaret = Math.max(0, Math.min(out.length, initialCaret + caretDelta));
  return { nextText: out, nextCaret, removedCount };
}

export type PendingImagePlaceholderOp =
  | { kind: 'insert'; indices: number[] }
  | { kind: 'remove'; imageIndex: number };

/**
 * Sequentially apply queued insert/remove placeholder operations against a text snapshot
 * and selection range without relying on intermediate DOM selection reads.
 */
export function applyImagePlaceholderOps(
  text: string,
  selectionStart: number,
  selectionEnd: number,
  ops: readonly PendingImagePlaceholderOp[],
): { nextText: string; nextCaret: number; changed: boolean } {
  let curText = text;
  let curStart = Math.max(0, Math.min(text.length, selectionStart));
  let curEnd = Math.max(curStart, Math.min(text.length, selectionEnd));
  let changed = false;

  for (const op of ops) {
    if (op.kind === 'insert') {
      const { nextText, nextCaret } = insertImagePlaceholdersAtSelection(
        curText,
        curStart,
        curEnd,
        op.indices,
      );
      if (nextText !== curText) {
        curText = nextText;
        changed = true;
      }
      curStart = nextCaret;
      curEnd = nextCaret;
    } else {
      const { nextText, nextCaret, removedCount } = removeImagePlaceholderFromText(
        curText,
        op.imageIndex,
        curStart,
      );
      if (removedCount > 0) {
        curText = nextText;
        curStart = nextCaret;
        curEnd = nextCaret;
        changed = true;
      }
    }
  }

  return { nextText: curText, nextCaret: curEnd, changed };
}

/**
 * Tokenize user message text into plain text, inline backtick code, `@mentions`,
 * and `[图片 #N]` placeholders without altering the underlying text (lossless copy).
 */
export function tokenizeUserTextWithImageRefs(text: string): UserTextToken[] {
  if (!text) return [];

  const tokenRe =
    /(`[^`]+`|\[图片 #([1-9]\d*)\]|@[a-zA-Z0-9\u4e00-\u9fa5][\w\u4e00-\u9fa5.-]*)/g;
  const tokens: UserTextToken[] = [];
  let cursor = 0;
  let match: RegExpExecArray | null;

  const pushText = (chunk: string) => {
    if (!chunk) return;
    const prev = tokens[tokens.length - 1];
    if (prev && prev.kind === 'text') {
      prev.raw += chunk;
    } else {
      tokens.push({ kind: 'text', raw: chunk });
    }
  };

  while ((match = tokenRe.exec(text)) !== null) {
    const raw = match[0];
    const start = match.index;

    if (start > cursor) {
      pushText(text.slice(cursor, start));
    }

    if (raw.startsWith('`') && raw.endsWith('`') && raw.length >= 2) {
      tokens.push({ kind: 'code', raw, value: raw.slice(1, -1) });
    } else if (match[2]) {
      const parsedIdx = Number.parseInt(match[2], 10);
      if (isValidImageIndex(parsedIdx)) {
        tokens.push({
          kind: 'imageRef',
          raw,
          imageIndex: parsedIdx,
        });
      } else {
        pushText(raw);
      }
    } else if (raw.startsWith('@')) {
      const prevChar = start > 0 ? text[start - 1] : '';
      if (prevChar && /[a-zA-Z0-9._+-]/.test(prevChar)) {
        pushText(raw);
      } else {
        tokens.push({ kind: 'mention', raw });
      }
    } else {
      pushText(raw);
    }

    cursor = start + raw.length;
  }

  if (cursor < text.length) {
    pushText(text.slice(cursor));
  }

  return tokens;
}

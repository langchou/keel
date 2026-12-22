/**
 * Zero-dependency, single-pass, Markdown-fence-aware assistant text sanitizer.
 *
 * 1:1 mirror of `src-tauri/src/acp/sanitize.rs`:
 * - `StreamingAssistantSanitizer`: incremental O(Δ)-per-chunk state machine used by `streamStore.ts`
 *   so live 60Hz/120Hz streaming stays strictly O(N) total with zero O(N²) rescans and zero first-frame flash.
 * - `sanitizeAssistantDisplayText`: deterministic full-text sanitizer used by `StreamItemRow.tsx`
 *   and `hydrateThreadLiveStream()` so already-persisted historical DB rows render cleanly.
 * - `isLeakedSystemWakeUserText`: hardened guard for legacy `StreamItem::User` wake bubbles.
 */

const OPEN_USER_REQUEST = '<USER_REQUEST>';
const CLOSE_USER_REQUEST = '</USER_REQUEST>';
const OPEN_ADDITIONAL_METADATA = '<ADDITIONAL_METADATA>';
const CLOSE_ADDITIONAL_METADATA = '</ADDITIONAL_METADATA>';
const OPEN_USER_SETTINGS_CHANGE = '<USER_SETTINGS_CHANGE>';
const CLOSE_USER_SETTINGS_CHANGE = '</USER_SETTINGS_CHANGE>';

const BOT_ENVELOPE_PREFIX = '[Keel Bot Standalone Conversation:';
const WAKE_HEADER_PREFIX = '[系统唤醒 · ';
const USER_REQUEST_SECTION_HEADER = '[User Request]';

const WAKE_INTRO_LINE = '以下受委派的子任务线程有新进展，请审阅并决定下一步行动：';
const WAKE_FOOTER_WAIT =
  '如需继续等待其余子任务，简要记录进展并直接结束本轮即可（无需轮询）。';
const WAKE_FOOTER_QUESTION_WAIT =
  '处理完上述提问后可直接结束本轮，其余运行中的子任务完成后会自动再次唤醒你。';
const WAKE_FOOTER_ALL_DONE =
  '所有子任务均已收敛完成。请直接向用户汇总整体交付结果、改动要点与验证结论。';
const WAKE_FOOTER_DECISION_PREFIX =
  '请根据主人的拍板结论继续推进任务，或调用 `bot_todo(update)`';
const WAKE_FOOTER_COMMENT_PREFIX =
  '请结合当前上下文处理此评论；如需更新事项状态或补充记录请调用 `bot_todo(update)`';
const WAKE_FOOTER_REPLY_CHILD_PREFIX = '→ 请调用 `reply_child(';
const WAKE_REMAINING_PREFIX = '当前仍有 ';
const WAKE_REMAINING_NEEDLE = '个子任务未完结：';

const MAX_LOOKAHEAD_LINE_CHARS = 256;
const MAX_INLINE_PAYLOAD_HOLD_CHARS = 256;
const MAX_TRAILING_WS_HOLD_CHARS = 64;
const MAX_SUPPRESSED_LINE_CHARS = 8192;

const XML_TAGS = [
  OPEN_USER_REQUEST,
  CLOSE_USER_REQUEST,
  OPEN_ADDITIONAL_METADATA,
  CLOSE_ADDITIONAL_METADATA,
  OPEN_USER_SETTINGS_CHANGE,
  CLOSE_USER_SETTINGS_CHANGE,
] as const;

const EXACT_LINE_MARKERS = [
  'user',
  USER_REQUEST_SECTION_HEADER,
  CLOSE_USER_REQUEST,
  CLOSE_ADDITIONAL_METADATA,
  CLOSE_USER_SETTINGS_CHANGE,
  WAKE_INTRO_LINE,
  WAKE_FOOTER_WAIT,
  WAKE_FOOTER_QUESTION_WAIT,
  WAKE_FOOTER_ALL_DONE,
] as const;

const PREFIX_LINE_MARKERS = [
  '```',
  '~~~',
  BOT_ENVELOPE_PREFIX,
  WAKE_HEADER_PREFIX,
  WAKE_FOOTER_DECISION_PREFIX,
  WAKE_FOOTER_COMMENT_PREFIX,
  WAKE_REMAINING_PREFIX,
] as const;

const KNOWN_USER_REQUEST_PAYLOADS = [
  BOT_ENVELOPE_PREFIX,
  WAKE_HEADER_PREFIX,
  USER_REQUEST_SECTION_HEADER,
  '[Attached Local Paths',
] as const;

const KNOWN_METADATA_PAYLOADS = [
  'The current local time is:',
  'The user has uploaded ',
] as const;

const KNOWN_SETTINGS_PAYLOADS = ['The user changed setting '] as const;

const REPLY_CHILD_CONTINUATION_PREFIXES = [
  '### @',
  '待回复问题',
  '候选选项：',
  '结果摘要：',
  WAKE_FOOTER_REPLY_CHILD_PREFIX,
  WAKE_REMAINING_PREFIX,
  WAKE_FOOTER_WAIT,
  WAKE_FOOTER_QUESTION_WAIT,
  WAKE_FOOTER_ALL_DONE,
  WAKE_FOOTER_DECISION_PREFIX,
  WAKE_FOOTER_COMMENT_PREFIX,
  CLOSE_USER_REQUEST,
] as const;

interface FenceState {
  ch: string;
  len: number;
}

type PendingKind = 'bare_user' | 'user_request_header' | 'remaining_children';

type SanitizerMode =
  | { tag: 'normal'; openFence: FenceState | null }
  | { tag: 'pending'; kind: PendingKind; held: string }
  | { tag: 'suppress_tag'; closeTag: string; innerFence: FenceState | null }
  | { tag: 'suppress_bot'; innerFence: FenceState | null }
  | { tag: 'suppress_wake'; innerFence: FenceState | null }
  | { tag: 'suppress_wake_maybe_done' };

function mightContainLeakedMarkers(raw: string): boolean {
  return (
    raw.includes(OPEN_USER_REQUEST) ||
    raw.includes(CLOSE_USER_REQUEST) ||
    raw.includes(OPEN_ADDITIONAL_METADATA) ||
    raw.includes(CLOSE_ADDITIONAL_METADATA) ||
    raw.includes(OPEN_USER_SETTINGS_CHANGE) ||
    raw.includes(CLOSE_USER_SETTINGS_CHANGE) ||
    raw.includes(WAKE_HEADER_PREFIX) ||
    raw.includes(BOT_ENVELOPE_PREFIX) ||
    raw.includes(WAKE_INTRO_LINE) ||
    raw.includes(WAKE_FOOTER_WAIT) ||
    raw.includes(WAKE_FOOTER_QUESTION_WAIT) ||
    raw.includes(WAKE_FOOTER_ALL_DONE) ||
    raw.includes(WAKE_FOOTER_DECISION_PREFIX) ||
    raw.includes(WAKE_FOOTER_COMMENT_PREFIX)
  );
}

function isHorizWsOnly(s: string): boolean {
  for (let i = 0; i < s.length; i += 1) {
    const c = s[i];
    if (c !== ' ' && c !== '\t') return false;
  }
  return true;
}

function trimLeadingHorizWs(s: string): string {
  let i = 0;
  while (i < s.length && (s[i] === ' ' || s[i] === '\t')) i += 1;
  return i === 0 ? s : s.slice(i);
}

function trimTrailingHorizWs(s: string): string {
  let end = s.length;
  while (end > 0 && (s[end - 1] === ' ' || s[end - 1] === '\t')) end -= 1;
  return end === s.length ? s : s.slice(0, end);
}

function openingXmlTagToClose(trimmed: string): string | null {
  if (trimmed === OPEN_USER_REQUEST) return CLOSE_USER_REQUEST;
  if (trimmed === OPEN_ADDITIONAL_METADATA) return CLOSE_ADDITIONAL_METADATA;
  if (trimmed === OPEN_USER_SETTINGS_CHANGE) return CLOSE_USER_SETTINGS_CHANGE;
  return null;
}

function openingXmlTagPrefixPair(trimmed: string): readonly [string, string] | null {
  if (trimmed.startsWith(OPEN_USER_REQUEST)) {
    return [OPEN_USER_REQUEST, CLOSE_USER_REQUEST];
  }
  if (trimmed.startsWith(OPEN_ADDITIONAL_METADATA)) {
    return [OPEN_ADDITIONAL_METADATA, CLOSE_ADDITIONAL_METADATA];
  }
  if (trimmed.startsWith(OPEN_USER_SETTINGS_CHANGE)) {
    return [OPEN_USER_SETTINGS_CHANGE, CLOSE_USER_SETTINGS_CHANGE];
  }
  return null;
}

function knownPayloadsForOpenTag(openTag: string): readonly string[] {
  if (openTag === OPEN_USER_REQUEST) return KNOWN_USER_REQUEST_PAYLOADS;
  if (openTag === OPEN_ADDITIONAL_METADATA) return KNOWN_METADATA_PAYLOADS;
  if (openTag === OPEN_USER_SETTINGS_CHANGE) return KNOWN_SETTINGS_PAYLOADS;
  return [];
}

function isKnownPayloadForTag(openTag: string, payloadTrimmed: string): boolean {
  const list = knownPayloadsForOpenTag(openTag);
  for (let i = 0; i < list.length; i += 1) {
    if (payloadTrimmed.startsWith(list[i])) return true;
  }
  return false;
}

function couldBeKnownPayloadForTag(openTag: string, payloadTrimmed: string): boolean {
  if (!payloadTrimmed) return true;
  const list = knownPayloadsForOpenTag(openTag);
  for (let i = 0; i < list.length; i += 1) {
    const p = list[i];
    if (p.startsWith(payloadTrimmed) || payloadTrimmed.startsWith(p)) return true;
  }
  return false;
}

function isOpeningXmlEnvelopeLine(trimmed: string, openTag: string): boolean {
  if (trimmed === openTag) return true;
  if (trimmed.startsWith(openTag)) {
    const payload = trimLeadingHorizWs(trimmed.slice(openTag.length));
    return isKnownPayloadForTag(openTag, payload);
  }
  return false;
}

function isKnownInlineEnvelopeHold(trimmedHeld: string): string | null {
  const exact = openingXmlTagToClose(trimmedHeld);
  if (exact) return exact;
  const pair = openingXmlTagPrefixPair(trimmedHeld);
  if (pair) {
    const [openTag, closeTag] = pair;
    const payload = trimLeadingHorizWs(trimmedHeld.slice(openTag.length));
    if (isKnownPayloadForTag(openTag, payload)) {
      return closeTag;
    }
  }
  return null;
}

function isClosingXmlTag(trimmed: string): boolean {
  return (
    trimmed === CLOSE_USER_REQUEST ||
    trimmed === CLOSE_ADDITIONAL_METADATA ||
    trimmed === CLOSE_USER_SETTINGS_CHANGE
  );
}

function isOrphanXmlTag(trimmed: string): boolean {
  return isClosingXmlTag(trimmed) || openingXmlTagToClose(trimmed) !== null;
}

function isXmlTagPrefix(s: string): boolean {
  for (let i = 0; i < XML_TAGS.length; i += 1) {
    if (XML_TAGS[i].startsWith(s)) return true;
  }
  return false;
}

function findUnquotedCloseTagTail(line: string, closeTag: string): string | null {
  if (!line.includes(closeTag)) return null;
  let inlineTicks = 0;
  let i = 0;
  while (i < line.length) {
    const ch = line[i];
    if (inlineTicks === 0 && ch === '\\') {
      i += 2;
      continue;
    }
    if (ch === '`') {
      const start = i;
      while (i < line.length && line[i] === '`') i += 1;
      const run = i - start;
      if (inlineTicks === 0) inlineTicks = run;
      else if (inlineTicks === run) inlineTicks = 0;
      continue;
    }
    if (inlineTicks === 0 && line.startsWith(closeTag, i)) {
      const after = line.slice(i + closeTag.length);
      const afterTrimmed = trimLeadingHorizWs(after);
      if (
        afterTrimmed.length === 0 ||
        openingXmlTagPrefixPair(afterTrimmed) !== null ||
        isClosingXmlTag(afterTrimmed)
      ) {
        return after;
      }
    }
    i += 1;
  }
  return null;
}

function isWakeHeaderLine(trimmed: string): boolean {
  if (!trimmed.startsWith(WAKE_HEADER_PREFIX) || !trimmed.endsWith(']')) return false;
  if (trimmed.length <= WAKE_HEADER_PREFIX.length + 1) return false;
  return !trimmed.slice(WAKE_HEADER_PREFIX.length, -1).includes(']');
}

function isDefinitiveWakeFooterLine(trimmed: string): boolean {
  return (
    trimmed === WAKE_FOOTER_WAIT ||
    trimmed === WAKE_FOOTER_QUESTION_WAIT ||
    trimmed === WAKE_FOOTER_ALL_DONE ||
    trimmed.startsWith(WAKE_FOOTER_DECISION_PREFIX) ||
    trimmed.startsWith(WAKE_FOOTER_COMMENT_PREFIX)
  );
}

function isRemainingChildrenLine(trimmed: string): boolean {
  return trimmed.startsWith(WAKE_REMAINING_PREFIX) && trimmed.includes(WAKE_REMAINING_NEEDLE);
}

function isCloseUserRequestTailLine(trimmed: string): boolean {
  if (!trimmed.startsWith(CLOSE_USER_REQUEST)) return false;
  const rest = trimLeadingHorizWs(trimmed.slice(CLOSE_USER_REQUEST.length));
  return (
    rest.length === 0 ||
    openingXmlTagPrefixPair(rest) !== null ||
    isClosingXmlTag(rest)
  );
}

function isWakeContinuationAfterReplyChild(trimmed: string): boolean {
  return (
    trimmed.startsWith('### @') ||
    trimmed.startsWith('待回复问题') ||
    trimmed.startsWith('候选选项：') ||
    trimmed.startsWith('结果摘要：') ||
    trimmed.startsWith(WAKE_FOOTER_REPLY_CHILD_PREFIX) ||
    isRemainingChildrenLine(trimmed) ||
    isDefinitiveWakeFooterLine(trimmed) ||
    isCloseUserRequestTailLine(trimmed)
  );
}

function isConfirmedWakeHeaderPrefix(trimmed: string): boolean {
  return (
    trimmed.startsWith(WAKE_HEADER_PREFIX) &&
    (!trimmed.slice(WAKE_HEADER_PREFIX.length).includes(']') ||
      isWakeHeaderLine(trimTrailingHorizWs(trimmed)))
  );
}

function isConfirmedSensitiveLinePrefix(trimmed: string): boolean {
  return (
    trimmed.startsWith(BOT_ENVELOPE_PREFIX) ||
    isConfirmedWakeHeaderPrefix(trimmed) ||
    isDefinitiveWakeFooterLine(trimmed) ||
    isRemainingChildrenLine(trimmed) ||
    isOpeningXmlEnvelopeLine(trimmed, OPEN_USER_REQUEST) ||
    isOpeningXmlEnvelopeLine(trimmed, OPEN_ADDITIONAL_METADATA) ||
    isOpeningXmlEnvelopeLine(trimmed, OPEN_USER_SETTINGS_CHANGE)
  );
}

function isConfirmedWakeContinuationPrefix(trimmed: string): boolean {
  if (
    trimmed.startsWith('### @') ||
    trimmed.startsWith('待回复问题') ||
    trimmed.startsWith('候选选项：') ||
    trimmed.startsWith('结果摘要：') ||
    trimmed.startsWith(WAKE_FOOTER_REPLY_CHILD_PREFIX) ||
    isRemainingChildrenLine(trimmed) ||
    trimmed.startsWith(WAKE_FOOTER_DECISION_PREFIX) ||
    trimmed.startsWith(WAKE_FOOTER_COMMENT_PREFIX)
  ) {
    return true;
  }
  if (trimmed.startsWith(CLOSE_USER_REQUEST)) {
    const rest = trimLeadingHorizWs(trimmed.slice(CLOSE_USER_REQUEST.length));
    return (
      rest.length > 0 &&
      (openingXmlTagPrefixPair(rest) !== null || isClosingXmlTag(rest))
    );
  }
  return false;
}

function capConfirmedLineBuf(buf: string): string {
  if (buf.length <= MAX_SUPPRESSED_LINE_CHARS) return buf;
  let working = buf;
  const trimmed = trimLeadingHorizWs(working);
  if (working.length - trimmed.length > 16) {
    working = trimmed;
  }
  if (working.length <= MAX_SUPPRESSED_LINE_CHARS) return working;
  return working.slice(0, 256) + working.slice(-128);
}

function capConfirmedInlineHold(buf: string): string {
  if (buf.length <= MAX_INLINE_PAYLOAD_HOLD_CHARS) return buf;
  return buf.slice(0, 128) + buf.slice(-64);
}

function couldContinueWakeAfterReplyChild(trimmed: string): boolean {
  for (let i = 0; i < REPLY_CHILD_CONTINUATION_PREFIXES.length; i += 1) {
    const p = REPLY_CHILD_CONTINUATION_PREFIXES[i];
    if (p.startsWith(trimmed) || trimmed.startsWith(p)) return true;
  }
  return false;
}

function couldMatchExactLine(trimmed: string, exact: string): boolean {
  return (
    exact.startsWith(trimmed) ||
    (trimmed.startsWith(exact) && isHorizWsOnly(trimmed.slice(exact.length)))
  );
}

function couldStartSensitiveOrFenceLine(trimmed: string): boolean {
  for (let i = 0; i < EXACT_LINE_MARKERS.length; i += 1) {
    if (couldMatchExactLine(trimmed, EXACT_LINE_MARKERS[i])) return true;
  }
  for (let i = 0; i < PREFIX_LINE_MARKERS.length; i += 1) {
    const p = PREFIX_LINE_MARKERS[i];
    if (p.startsWith(trimmed) || trimmed.startsWith(p)) return true;
  }
  for (const openTag of [
    OPEN_USER_REQUEST,
    OPEN_ADDITIONAL_METADATA,
    OPEN_USER_SETTINGS_CHANGE,
  ]) {
    if (openTag.startsWith(trimmed)) return true;
    if (trimmed.startsWith(openTag)) {
      const payload = trimLeadingHorizWs(trimmed.slice(openTag.length));
      if (!payload || couldBeKnownPayloadForTag(openTag, payload)) return true;
    }
  }
  return false;
}

function couldTriggerAfterBareUser(trimmed: string): boolean {
  if (couldMatchExactLine(trimmed, USER_REQUEST_SECTION_HEADER)) return true;
  if (OPEN_USER_REQUEST.startsWith(trimmed)) return true;
  if (trimmed.startsWith(OPEN_USER_REQUEST)) {
    const payload = trimLeadingHorizWs(trimmed.slice(OPEN_USER_REQUEST.length));
    if (!payload || couldBeKnownPayloadForTag(OPEN_USER_REQUEST, payload)) return true;
  }
  for (const prefix of [BOT_ENVELOPE_PREFIX, WAKE_HEADER_PREFIX]) {
    if (prefix.startsWith(trimmed) || trimmed.startsWith(prefix)) return true;
  }
  return false;
}

function couldTriggerAfterUserRequestHeader(trimmed: string): boolean {
  if (WAKE_HEADER_PREFIX.startsWith(trimmed) || trimmed.startsWith(WAKE_HEADER_PREFIX)) {
    return true;
  }
  return couldMatchExactLine(trimmed, WAKE_INTRO_LINE);
}

function couldTriggerAfterRemainingChildren(trimmed: string): boolean {
  return (
    couldMatchExactLine(trimmed, WAKE_FOOTER_WAIT) ||
    couldMatchExactLine(trimmed, WAKE_FOOTER_QUESTION_WAIT)
  );
}

function parseOpeningFenceLine(line: string): FenceState | null {
  let i = 0;
  while (i < line.length && i < 3 && line[i] === ' ') i += 1;
  if (i >= line.length) return null;
  const ch = line[i];
  if (ch !== '`' && ch !== '~') return null;
  const start = i;
  while (i < line.length && line[i] === ch) i += 1;
  const len = i - start;
  if (len < 3) return null;
  if (ch === '`' && line.slice(i).includes('`')) return null;
  return { ch, len };
}

function isClosingFenceLine(line: string, fence: FenceState): boolean {
  let i = 0;
  while (i < line.length && i < 3 && line[i] === ' ') i += 1;
  const start = i;
  while (i < line.length && line[i] === fence.ch) i += 1;
  if (i - start < fence.len) return false;
  return isHorizWsOnly(line.slice(i));
}

function couldBeClosingFencePrefix(partial: string, fence: FenceState): boolean {
  let i = 0;
  while (i < partial.length && i < 3 && partial[i] === ' ') i += 1;
  if (i === partial.length) return true;
  const start = i;
  while (i < partial.length && partial[i] === fence.ch) i += 1;
  const run = i - start;
  if (run === 0) return false;
  if (i === partial.length) return true;
  if (run < fence.len) return false;
  return isHorizWsOnly(partial.slice(i));
}

function countNewlines(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i += 1) {
    if (s[i] === '\n') n += 1;
  }
  return n;
}

export function trimEdgeBlankLines(s: string): string {
  const lines = s.split('\n');
  let start = 0;
  while (start < lines.length && lines[start].trim() === '') start += 1;
  let end = lines.length;
  while (end > start && lines[end - 1].trim() === '') end -= 1;
  return lines.slice(start, end).join('\n');
}

/**
 * Incremental O(Δ)-per-chunk sanitizer mirrored 1:1 with `src-tauri/src/acp/sanitize.rs`.
 */
export class StreamingAssistantSanitizer {
  private mode: SanitizerMode = { tag: 'normal', openFence: null };
  private lineBuf = '';
  private linePassThrough = false;
  private inlineTagHold = '';
  private inlineCodeTicks = 0;
  private pendingTicks = 0;
  private prevBackslash = false;
  private lastWasCr = false;
  private _strippedAny = false;
  private emittedAny = false;
  private deferredNl = '';

  get strippedAny(): boolean {
    return this._strippedAny;
  }

  push(chunk: string): string {
    if (!chunk) return '';
    let slice = chunk;
    if (this.lastWasCr) {
      this.lastWasCr = false;
      if (slice.startsWith('\n')) {
        slice = slice.slice(1);
        if (!slice) return '';
      }
    }
    if (slice.endsWith('\r')) {
      this.lastWasCr = true;
    }
    const input = slice.includes('\r')
      ? slice.replaceAll('\r\n', '\n').replaceAll('\r', '\n')
      : slice;

    let out = '';
    let pos = 0;
    while (pos < input.length) {
      const nlIdx = input.indexOf('\n', pos);
      if (nlIdx >= 0) {
        const beforeNl = input.slice(pos, nlIdx);
        pos = nlIdx + 1;
        if (this.linePassThrough) {
          out += this.feedPassThroughSegment(beforeNl);
          out += this.finishPassThroughLine();
        } else {
          this.lineBuf += beforeNl;
          const line = this.lineBuf;
          this.lineBuf = '';
          out += this.processCompleteLine(line, true);
        }
      } else {
        const tail = input.slice(pos);
        if (this.linePassThrough) {
          out += this.feedPassThroughSegment(tail);
        } else {
          this.lineBuf += tail;
          out += this.tryCommitPartialLine();
        }
        break;
      }
    }
    return out;
  }

  finish(): string {
    let out = '';
    this.lastWasCr = false;

    if (this.linePassThrough) {
      this.pendingTicks = 0;
      this.prevBackslash = false;
      if (this.inlineTagHold) {
        const held = this.inlineTagHold;
        this.inlineTagHold = '';
        const trimmedHeld = held.trim();
        if (isOrphanXmlTag(trimmedHeld) || isKnownInlineEnvelopeHold(trimmedHeld) !== null) {
          this._strippedAny = true;
        } else {
          if (trimmedHeld) this.emittedAny = true;
          out += held;
        }
      }
      this.linePassThrough = false;
      this.inlineCodeTicks = 0;
    } else if (this.lineBuf) {
      const tail = this.lineBuf;
      this.lineBuf = '';
      out += this.processCompleteLine(tail, false);
    }

    if (this.mode.tag === 'pending') {
      const held = this.mode.held;
      this.mode = { tag: 'normal', openFence: null };
      out += this.flushDeferredNl();
      if (held.trim()) this.emittedAny = true;
      out += held;
    }

    if (!this._strippedAny && this.deferredNl) {
      out += this.deferredNl;
      this.deferredNl = '';
    } else {
      this.deferredNl = '';
    }

    return out;
  }

  private flushDeferredNl(): string {
    if (!this.deferredNl) return '';
    const s = this.deferredNl;
    this.deferredNl = '';
    return s;
  }

  private pushDeferredNl(nlChunk: string): void {
    const currentNls = countNewlines(this.deferredNl);
    if (currentNls >= 2 && this._strippedAny) return;
    if (this.deferredNl.length + nlChunk.length > MAX_TRAILING_WS_HOLD_CHARS) {
      const total = Math.min(2, currentNls + countNewlines(nlChunk));
      this.deferredNl = '\n'.repeat(total);
      return;
    }
    this.deferredNl += nlChunk;
  }

  private tryCommitPartialLine(): string {
    let out = '';
    const m = this.mode;
    if (m.tag === 'suppress_tag' || m.tag === 'suppress_bot' || m.tag === 'suppress_wake') {
      if (this.lineBuf.length > MAX_SUPPRESSED_LINE_CHARS) {
        this.lineBuf = this.lineBuf.slice(-128);
      }
      return out;
    }
    if (m.tag === 'suppress_wake_maybe_done') {
      const trimmed = trimLeadingHorizWs(this.lineBuf);
      if (!trimmed) {
        if (this.lineBuf.length > MAX_LOOKAHEAD_LINE_CHARS) this.lineBuf = '';
        return out;
      }
      if (isConfirmedWakeContinuationPrefix(trimmed)) {
        this.lineBuf = capConfirmedLineBuf(this.lineBuf);
        return out;
      }
      if (
        this.lineBuf.length <= MAX_LOOKAHEAD_LINE_CHARS &&
        couldContinueWakeAfterReplyChild(trimmed)
      ) {
        return out;
      }
      this.mode = { tag: 'normal', openFence: null };
    } else if (m.tag === 'normal' && m.openFence) {
      if (
        this.lineBuf.length > MAX_LOOKAHEAD_LINE_CHARS ||
        !couldBeClosingFencePrefix(this.lineBuf, m.openFence)
      ) {
        out += this.flushDeferredNl();
        const partial = this.lineBuf;
        this.lineBuf = '';
        if (partial.trim()) this.emittedAny = true;
        out += partial;
        this.linePassThrough = true;
      }
      return out;
    } else if (m.tag === 'pending') {
      const trimmed = trimLeadingHorizWs(this.lineBuf);
      if (!trimmed && this.lineBuf.length <= MAX_LOOKAHEAD_LINE_CHARS) {
        return out;
      }
      const confirmedTrigger =
        m.kind === 'bare_user'
          ? isOpeningXmlEnvelopeLine(trimmed, OPEN_USER_REQUEST) ||
            trimmed.startsWith(BOT_ENVELOPE_PREFIX) ||
            isConfirmedWakeHeaderPrefix(trimmed)
          : m.kind === 'user_request_header'
            ? isConfirmedWakeHeaderPrefix(trimmed)
            : false;
      if (confirmedTrigger) {
        this.lineBuf = capConfirmedLineBuf(this.lineBuf);
        return out;
      }
      const canTrigger =
        this.lineBuf.length <= MAX_LOOKAHEAD_LINE_CHARS &&
        (m.kind === 'bare_user'
          ? couldTriggerAfterBareUser(trimmed)
          : m.kind === 'user_request_header'
            ? couldTriggerAfterUserRequestHeader(trimmed)
            : couldTriggerAfterRemainingChildren(trimmed));
      if (canTrigger) {
        return out;
      }
      const held = m.held;
      this.mode = { tag: 'normal', openFence: null };
      out += this.flushDeferredNl();
      if (held.trim()) this.emittedAny = true;
      out += held;
    }

    // Now definitely in `{ tag: 'normal', openFence: null }`.
    const trimmed = trimLeadingHorizWs(this.lineBuf);
    if (!trimmed) {
      if (this.lineBuf.length > 16) {
        out += this.flushDeferredNl();
        const partial = this.lineBuf;
        this.lineBuf = '';
        this.linePassThrough = true;
        this.inlineCodeTicks = 0;
        this.pendingTicks = 0;
        this.prevBackslash = false;
        out += this.feedPassThroughSegment(partial);
      }
      return out;
    }

    if (isConfirmedSensitiveLinePrefix(trimmed)) {
      this.lineBuf = capConfirmedLineBuf(this.lineBuf);
      return out;
    }

    if (
      this.lineBuf.length <= MAX_LOOKAHEAD_LINE_CHARS &&
      couldStartSensitiveOrFenceLine(trimmed)
    ) {
      return out;
    }

    out += this.flushDeferredNl();
    const partial = this.lineBuf;
    this.lineBuf = '';
    this.linePassThrough = true;
    this.inlineCodeTicks = 0;
    this.pendingTicks = 0;
    this.prevBackslash = false;
    out += this.feedPassThroughSegment(partial);
    return out;
  }

  private feedPassThroughSegment(seg: string): string {
    if (!seg) return '';
    if (this.mode.tag === 'normal' && this.mode.openFence) {
      if (seg.trim()) this.emittedAny = true;
      return seg;
    }
    if (
      this.inlineCodeTicks === 0 &&
      this.pendingTicks === 0 &&
      !this.prevBackslash &&
      !this.inlineTagHold &&
      !seg.includes('`') &&
      !seg.includes('<') &&
      !seg.includes('\\')
    ) {
      if (seg.trim()) this.emittedAny = true;
      return seg;
    }

    let out = '';
    for (let i = 0; i < seg.length; i += 1) {
      const ch = seg[i];

      if (this.inlineTagHold) {
        const gtIdx = this.inlineTagHold.indexOf('>');
        this.inlineTagHold += ch;

        if (gtIdx >= 0) {
          const openPart = this.inlineTagHold.slice(0, gtIdx + 1);
          const closeTag = openingXmlTagToClose(openPart);
          if (closeTag) {
            const afterOpen = this.inlineTagHold.slice(gtIdx + 1);
            if (isHorizWsOnly(afterOpen) && afterOpen.length <= MAX_TRAILING_WS_HOLD_CHARS) {
              continue;
            }
            const payloadTrimmed = trimLeadingHorizWs(afterOpen);
            if (isKnownPayloadForTag(openPart, payloadTrimmed)) {
              if (afterOpen.endsWith(closeTag)) {
                this.inlineTagHold = '';
                this._strippedAny = true;
              } else if (this.inlineTagHold.length > MAX_INLINE_PAYLOAD_HOLD_CHARS) {
                this.inlineTagHold = capConfirmedInlineHold(this.inlineTagHold);
              }
              continue;
            }
            if (
              ch !== '`' &&
              this.inlineTagHold.length <= MAX_INLINE_PAYLOAD_HOLD_CHARS &&
              couldBeKnownPayloadForTag(openPart, payloadTrimmed)
            ) {
              continue;
            }
            const flushed = this.inlineTagHold;
            this.inlineTagHold = '';
            out += this.flushInlineHoldAsProse(flushed, ch);
            continue;
          }

          const afterLen = this.inlineTagHold.length - (gtIdx + 1);
          if ((ch === ' ' || ch === '\t') && afterLen <= MAX_TRAILING_WS_HOLD_CHARS) {
            continue;
          }
          const flushed = this.inlineTagHold;
          this.inlineTagHold = '';
          out += this.flushInlineHoldAsProse(flushed, ch);
          continue;
        }

        if (ch === '>') {
          const tag = this.inlineTagHold;
          if (openingXmlTagToClose(tag) !== null || isClosingXmlTag(tag)) {
            continue;
          }
          this.inlineTagHold = '';
          this.emittedAny = true;
          out += tag;
          continue;
        }

        if (!isXmlTagPrefix(this.inlineTagHold)) {
          const flushed = this.inlineTagHold;
          this.inlineTagHold = '';
          out += this.flushInlineHoldAsProse(flushed, ch);
        }
        continue;
      }

      if (this.prevBackslash) {
        this.prevBackslash = false;
        if (ch !== ' ' && ch !== '\t') this.emittedAny = true;
        out += ch;
        continue;
      }

      if (ch === '`') {
        this.pendingTicks += 1;
        this.emittedAny = true;
        out += '`';
        continue;
      }

      if (this.pendingTicks > 0) {
        const run = this.pendingTicks;
        this.pendingTicks = 0;
        if (this.inlineCodeTicks === 0) this.inlineCodeTicks = run;
        else if (this.inlineCodeTicks === run) this.inlineCodeTicks = 0;
      }

      if (ch === '\\' && this.inlineCodeTicks === 0) {
        this.prevBackslash = true;
        this.emittedAny = true;
        out += '\\';
        continue;
      }

      if (ch === '<' && this.inlineCodeTicks === 0) {
        this.inlineTagHold = '<';
        continue;
      }

      if (ch !== ' ' && ch !== '\t') this.emittedAny = true;
      out += ch;
    }
    return out;
  }

  private flushInlineHoldAsProse(flushed: string, lastCh: string): string {
    this.emittedAny = true;
    if (lastCh === '<') {
      this.inlineTagHold = '<';
      return flushed.slice(0, -1);
    }
    if (lastCh === '`') {
      this.pendingTicks = 1;
    } else if (lastCh === '\\') {
      this.prevBackslash = true;
    }
    return flushed;
  }

  private finishPassThroughLine(): string {
    let out = '';
    this.pendingTicks = 0;
    this.inlineCodeTicks = 0;
    this.prevBackslash = false;
    this.linePassThrough = false;

    if (this.inlineTagHold) {
      const held = this.inlineTagHold;
      this.inlineTagHold = '';
      const trimmedHeld = held.trim();
      const closeTag = isKnownInlineEnvelopeHold(trimmedHeld);
      if (closeTag) {
        this._strippedAny = true;
        this.mode = { tag: 'suppress_tag', closeTag, innerFence: null };
        this.pushDeferredNl('\n');
        return out;
      }
      if (isClosingXmlTag(trimmedHeld)) {
        this._strippedAny = true;
        this.pushDeferredNl('\n');
        return out;
      }
      if (trimmedHeld) this.emittedAny = true;
      out += held;
    }

    if (this.mode.tag === 'normal' && this.mode.openFence) {
      out += '\n';
    } else {
      this.pushDeferredNl('\n');
    }
    return out;
  }

  private processCompleteLine(initialLine: string, hasNl: boolean): string {
    let out = '';
    let curLine = initialLine;

    while (true) {
      const trimmed = curLine.trim();
      const m = this.mode;

      if (m.tag === 'suppress_tag') {
        if (m.innerFence) {
          if (isClosingFenceLine(curLine, m.innerFence)) {
            m.innerFence = null;
          }
          return out;
        }
        const innerFence = parseOpeningFenceLine(curLine);
        if (innerFence) {
          m.innerFence = innerFence;
          return out;
        }
        if (trimmed === m.closeTag) {
          this.mode = { tag: 'normal', openFence: null };
          return out;
        }
        const afterClose = findUnquotedCloseTagTail(curLine, m.closeTag);
        if (afterClose !== null) {
          this.mode = { tag: 'normal', openFence: null };
          if (afterClose.trim()) {
            curLine = afterClose;
            continue;
          }
        }
        return out;
      }

      if (m.tag === 'suppress_bot' || m.tag === 'suppress_wake') {
        if (m.innerFence) {
          if (isClosingFenceLine(curLine, m.innerFence)) {
            m.innerFence = null;
          }
          return out;
        }
        const innerFence = parseOpeningFenceLine(curLine);
        if (innerFence) {
          m.innerFence = innerFence;
          return out;
        }
        if (trimmed === CLOSE_USER_REQUEST) {
          this.mode = { tag: 'normal', openFence: null };
        } else {
          const afterClose = findUnquotedCloseTagTail(curLine, CLOSE_USER_REQUEST);
          if (afterClose !== null) {
            this.mode = { tag: 'normal', openFence: null };
            if (afterClose.trim()) {
              curLine = afterClose;
              continue;
            }
          } else if (isDefinitiveWakeFooterLine(trimmed)) {
            this.mode = { tag: 'normal', openFence: null };
          } else if (trimmed.startsWith(WAKE_FOOTER_REPLY_CHILD_PREFIX)) {
            this.mode = { tag: 'suppress_wake_maybe_done' };
          }
        }
        return out;
      }

      if (m.tag === 'suppress_wake_maybe_done') {
        if (!trimmed) return out;
        if (isWakeContinuationAfterReplyChild(trimmed)) {
          this.mode = { tag: 'suppress_wake', innerFence: null };
          continue;
        }
        this.mode = { tag: 'normal', openFence: null };
        continue;
      }

      if (m.tag === 'pending') {
        const { kind, held } = m;
        this.mode = { tag: 'normal', openFence: null };
        const triggers =
          kind === 'bare_user'
            ? isOpeningXmlEnvelopeLine(trimmed, OPEN_USER_REQUEST) ||
              trimmed.startsWith(BOT_ENVELOPE_PREFIX) ||
              isWakeHeaderLine(trimmed) ||
              trimmed === USER_REQUEST_SECTION_HEADER
            : kind === 'user_request_header'
              ? isWakeHeaderLine(trimmed) || trimmed === WAKE_INTRO_LINE
              : trimmed === WAKE_FOOTER_WAIT || trimmed === WAKE_FOOTER_QUESTION_WAIT;

        if (triggers) {
          if (kind === 'bare_user' && trimmed === USER_REQUEST_SECTION_HEADER) {
            this.mode = {
              tag: 'pending',
              kind: 'user_request_header',
              held: `${held}${curLine}${hasNl ? '\n' : ''}`,
            };
            return out;
          }
          this._strippedAny = true;
          if (kind === 'remaining_children') return out;
          continue;
        }
        out += this.flushDeferredNl();
        if (held.trim()) this.emittedAny = true;
        out += held;
        continue;
      }

      if (m.openFence) {
        out += this.flushDeferredNl();
        if (trimmed) this.emittedAny = true;
        out += curLine;
        if (hasNl) out += '\n';
        if (isClosingFenceLine(curLine, m.openFence)) {
          this.mode = { tag: 'normal', openFence: null };
        }
        return out;
      }

      // --- Normal (outside code fence) ---
      if (!trimmed && hasNl) {
        if (this.emittedAny || !this._strippedAny) {
          this.pushDeferredNl(`${curLine}\n`);
        }
        return out;
      }

      const fence = parseOpeningFenceLine(curLine);
      if (fence) {
        out += this.flushDeferredNl();
        out += curLine;
        if (hasNl) out += '\n';
        this.emittedAny = true;
        this.mode = { tag: 'normal', openFence: fence };
        return out;
      }

      const standaloneClose = openingXmlTagToClose(trimmed);
      if (standaloneClose) {
        this._strippedAny = true;
        this.mode = { tag: 'suppress_tag', closeTag: standaloneClose, innerFence: null };
        return out;
      }

      const prefixPair = openingXmlTagPrefixPair(trimmed);
      if (prefixPair) {
        const [openTag, closeTag] = prefixPair;
        const afterOpen = trimmed.slice(openTag.length);
        const payloadTrimmed = trimLeadingHorizWs(afterOpen);
        if (isKnownPayloadForTag(openTag, payloadTrimmed)) {
          this._strippedAny = true;
          const afterClose = findUnquotedCloseTagTail(afterOpen, closeTag);
          if (afterClose !== null) {
            if (afterClose.trim()) {
              curLine = afterClose;
              continue;
            }
            return out;
          }
          this.mode = { tag: 'suppress_tag', closeTag, innerFence: null };
          return out;
        }
      }

      if (isClosingXmlTag(trimmed)) {
        this._strippedAny = true;
        return out;
      }

      if (trimmed.startsWith(BOT_ENVELOPE_PREFIX)) {
        this._strippedAny = true;
        this.mode = { tag: 'suppress_bot', innerFence: null };
        return out;
      }

      if (isWakeHeaderLine(trimmed) || trimmed === WAKE_INTRO_LINE) {
        this._strippedAny = true;
        this.mode = { tag: 'suppress_wake', innerFence: null };
        return out;
      }

      if (isDefinitiveWakeFooterLine(trimmed)) {
        this._strippedAny = true;
        const afterClose = findUnquotedCloseTagTail(curLine, CLOSE_USER_REQUEST);
        if (afterClose !== null && afterClose.trim()) {
          curLine = afterClose;
          continue;
        }
        return out;
      }

      if (hasNl) {
        if (trimmed === 'user') {
          this.mode = { tag: 'pending', kind: 'bare_user', held: `${curLine}\n` };
          return out;
        }
        if (trimmed === USER_REQUEST_SECTION_HEADER) {
          this.mode = { tag: 'pending', kind: 'user_request_header', held: `${curLine}\n` };
          return out;
        }
        if (isRemainingChildrenLine(trimmed)) {
          this.mode = { tag: 'pending', kind: 'remaining_children', held: `${curLine}\n` };
          return out;
        }
      }

      out += this.flushDeferredNl();
      this.linePassThrough = true;
      this.inlineCodeTicks = 0;
      this.pendingTicks = 0;
      this.prevBackslash = false;
      out += this.feedPassThroughSegment(curLine);
      if (hasNl) {
        out += this.finishPassThroughLine();
      } else {
        this.pendingTicks = 0;
        this.inlineCodeTicks = 0;
        this.prevBackslash = false;
        this.linePassThrough = false;
        if (this.inlineTagHold) {
          const held = this.inlineTagHold;
          this.inlineTagHold = '';
          const trimmedHeld = held.trim();
          if (isOrphanXmlTag(trimmedHeld) || isKnownInlineEnvelopeHold(trimmedHeld) !== null) {
            this._strippedAny = true;
          } else {
            if (trimmedHeld) this.emittedAny = true;
            out += held;
          }
        }
      }
      return out;
    }
  }
}

/**
 * Defense-in-depth guard for legacy `StreamItem::User` bubbles: returns true if the text is a
 * raw internal system wake / injected bot envelope that must never render as a user chat bubble.
 */
export function isLeakedSystemWakeUserText(raw: string): boolean {
  const normalized = raw.includes('\r')
    ? raw.replaceAll('\r\n', '\n').replaceAll('\r', '\n')
    : raw;
  const trimmed = normalized.trimStart();
  if (trimmed.startsWith(WAKE_HEADER_PREFIX)) return true;
  if (trimmed.startsWith(`${OPEN_USER_REQUEST}\n${WAKE_HEADER_PREFIX}`)) return true;
  if (trimmed.startsWith(`user\n${OPEN_USER_REQUEST}\n${WAKE_HEADER_PREFIX}`)) return true;
  if (trimmed.startsWith(`${OPEN_USER_REQUEST}\n${BOT_ENVELOPE_PREFIX}`)) return true;
  if (trimmed.startsWith(`user\n${OPEN_USER_REQUEST}\n${BOT_ENVELOPE_PREFIX}`)) return true;
  if (trimmed.startsWith(BOT_ENVELOPE_PREFIX) && trimmed.includes(`\n${WAKE_HEADER_PREFIX}`)) {
    return true;
  }
  return false;
}

const LEGACY_EMPTY_TURN_PLACEHOLDER_FULL = '（本轮未返回文本内容）';
const LEGACY_EMPTY_TURN_PLACEHOLDER_ASCII = '(本轮未返回文本内容)';

function isTrimWhitespaceCode(code: number): boolean {
  return (
    code === 0x20 ||
    (code >= 0x09 && code <= 0x0d) ||
    code === 0x00a0 ||
    code === 0x1680 ||
    (code >= 0x2000 && code <= 0x200a) ||
    code === 0x2028 ||
    code === 0x2029 ||
    code === 0x202f ||
    code === 0x205f ||
    code === 0x3000 ||
    code === 0xfeff
  );
}

function hasNonWhitespaceChar(s: string): boolean {
  for (let i = 0; i < s.length; i += 1) {
    if (!isTrimWhitespaceCode(s.charCodeAt(i))) return true;
  }
  return false;
}

/**
 * Returns `true` iff the entire trimmed assistant text is the deprecated empty-turn fallback
 * placeholder literal (`（本轮未返回文本内容）` / `(本轮未返回文本内容)`).
 * O(1) zero-allocation reject for normal messages; normal prose merely discussing or quoting
 * the phrase is strictly preserved.
 */
export function isLegacyEmptyTurnPlaceholder(raw: string): boolean {
  if (!raw) return false;
  let start = 0;
  let end = raw.length;
  while (start < end && isTrimWhitespaceCode(raw.charCodeAt(start))) start += 1;
  while (end > start && isTrimWhitespaceCode(raw.charCodeAt(end - 1))) end -= 1;
  if (end - start !== LEGACY_EMPTY_TURN_PLACEHOLDER_FULL.length) return false;
  const trimmed = start === 0 && end === raw.length ? raw : raw.slice(start, end);
  return (
    trimmed === LEGACY_EMPTY_TURN_PLACEHOLDER_FULL ||
    trimmed === LEGACY_EMPTY_TURN_PLACEHOLDER_ASCII
  );
}

/**
 * Full-text display sanitizer for persisted assistant messages and snapshot hydration.
 * Ultra-fast O(N) zero-allocation passthrough when no sensitive markers are present.
 */
export function sanitizeAssistantDisplayText(raw: string): string {
  if (!raw) return raw;
  if (isLegacyEmptyTurnPlaceholder(raw)) return '';
  if (!mightContainLeakedMarkers(raw)) {
    return raw;
  }
  const s = new StreamingAssistantSanitizer();
  const out = s.push(raw) + s.finish();
  const cleaned = s.strippedAny ? trimEdgeBlankLines(out) : out;
  return isLegacyEmptyTurnPlaceholder(cleaned) ? '' : cleaned;
}

export interface AssistantVisibilityInput {
  author?: string | null;
  text?: string | null;
  thought?: string | null;
  toolCalls?: readonly unknown[] | null;
  artifactId?: string | null;
  artifactIds?: readonly string[] | null;
  memoryRefs?: readonly string[] | null;
  memoryWrite?: { undone?: boolean } | null;
}

export interface AssistantVisibilityContext {
  artifacts?: readonly { id: string }[] | null;
  globalAgents?: readonly {
    handle: string;
    memoryScope?: string;
    globalMemoryEnabled?: boolean;
    memoryItems: readonly { id: string }[];
  }[] | null;
  repoFirewall?: boolean;
}

function hasVisibleArtifacts(
  item: AssistantVisibilityInput,
  ctx?: AssistantVisibilityContext,
): boolean {
  const ids = item.artifactIds ?? (item.artifactId ? [item.artifactId] : []);
  if (ids.length === 0) return false;
  if (!ctx?.artifacts) {
    return ids.some((id) => Boolean(id && id.trim().length > 0));
  }
  if (ctx.artifacts.length === 0) return false;
  for (let i = 0; i < ids.length; i += 1) {
    const id = ids[i];
    if (ctx.artifacts.some((a) => a.id === id)) return true;
  }
  return false;
}

function hasVisibleMemory(
  item: AssistantVisibilityInput,
  ctx?: AssistantVisibilityContext,
): boolean {
  const hasRawRefs = Boolean(item.memoryRefs && item.memoryRefs.length > 0);
  const hasRawWrite = Boolean(item.memoryWrite && !item.memoryWrite.undone);
  if (!hasRawRefs && !hasRawWrite) return false;
  if (!ctx) return true;
  if (ctx.repoFirewall) return false;
  if (!ctx.globalAgents) return true;
  const agent = ctx.globalAgents.find((g) => g.handle === item.author);
  if (!agent) return false;
  const agentScope = agent.memoryScope ?? (agent.globalMemoryEnabled ? 'global' : 'project');
  if (hasRawWrite && agentScope !== 'off') return true;
  if (hasRawRefs && agentScope === 'global' && item.memoryRefs) {
    for (let i = 0; i < item.memoryRefs.length; i += 1) {
      const refId = item.memoryRefs[i];
      if (agent.memoryItems.some((m) => m.id === refId)) return true;
    }
  }
  return false;
}

/**
 * Returns `true` iff an assistant turn has at least one visible body section (non-empty sanitized
 * reply text, chain-of-thought, tool call summary, linked artifact, or active memory note).
 * Checks O(1) fields first and avoids allocating trimmed copies on large clean replies.
 * When `ctx` is passed, mirrors `StreamItemRow`'s exact runtime artifact/memory visibility rules
 * so virtualized/plain feeds never render zero-height rows with phantom gaps.
 */
export function hasVisibleAssistantContent(
  item: AssistantVisibilityInput,
  ctx?: AssistantVisibilityContext,
): boolean {
  if (item.toolCalls && item.toolCalls.length > 0) {
    return true;
  }
  if (item.thought && hasNonWhitespaceChar(item.thought)) {
    return true;
  }
  if (item.text) {
    if (!isLegacyEmptyTurnPlaceholder(item.text)) {
      if (!mightContainLeakedMarkers(item.text)) {
        if (hasNonWhitespaceChar(item.text)) return true;
      } else if (hasNonWhitespaceChar(sanitizeAssistantDisplayText(item.text))) {
        return true;
      }
    }
  }
  if (hasVisibleArtifacts(item, ctx)) {
    return true;
  }
  if (hasVisibleMemory(item, ctx)) {
    return true;
  }
  return false;
}

/**
 * Filter out truly empty / legacy-placeholder-only ghost assistant rows before list virtualization
 * so neither plain flex gaps nor virtualized height estimates reserve blank slots.
 * Strict single-pass scan; returns the original array reference when all items are visible.
 */
export function filterVisibleStreamItems<T extends { type: string }>(
  stream: readonly T[],
  ctx?: AssistantVisibilityContext,
): readonly T[] {
  let out: T[] | null = null;
  for (let i = 0; i < stream.length; i += 1) {
    const item = stream[i];
    const visible =
      item.type !== 'assistant' ||
      hasVisibleAssistantContent(item as unknown as AssistantVisibilityInput, ctx);
    if (!visible) {
      if (out === null) {
        out = stream.slice(0, i);
      }
    } else if (out !== null) {
      out.push(item);
    }
  }
  return out ?? stream;
}

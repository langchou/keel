/**
 * Plain-text concise summary extractor for OS desktop notifications, in-app toasts,
 * and Inbox / Bot summary previews.
 *
 * Strips Markdown syntax (headings, lists, code fences, links, emphasis, tables, HTML)
 * and extracts a single crisp lead sentence/line instead of dumping raw Markdown walls.
 */

export interface NotificationSummaryOptions {
  /** Maximum characters to emit (default 64). */
  maxChars?: number;
  /** Fallback text when the input is empty or contains only non-prose blocks (e.g. bare code). */
  fallback?: string;
}

const FENCED_CODE_RE = /(?:^|\n)[ \t]*(?:`{3,}|~{3,})[^\n]*\n[\s\S]*?(?:\n[ \t]*(?:`{3,}|~{3,})[ \t]*(?=\n|$)|$)/g;
const HTML_COMMENT_RE = /<!--[\s\S]*?-->/g;
const HTML_TAG_RE = /<\/?[a-zA-Z][^>\n]*>/g;
const HEADING_PREFIX_RE = /^[ \t]{0,3}#{1,6}[ \t]+/;
const LIST_PREFIX_RE = /^[ \t]*(?:[-*+]|\d+[.)])[ \t]+(?:\[[ xX]\][ \t]+)?/;
const BLOCKQUOTE_PREFIX_RE = /^(?:[ \t]*>[ \t]?)+/;
const HR_LINE_RE = /^[ \t]{0,3}(?:(?:\*[ \t]*){3,}|(?:-[ \t]*){3,}|(?:_[ \t]*){3,})$/;
const TABLE_SEP_LINE_RE = /^[ \t]*\|?(?:[ \t]*:?-{2,}:?[ \t]*\|)+[ \t]*:?-{2,}:?[ \t]*\|?[ \t]*$/;

/**
 * Remove inline Markdown formatting while preserving readable labels, filenames,
 * snake_case identifiers, version numbers, and Chinese/English punctuation.
 */
export function stripMarkdownInline(raw: string): string {
  if (!raw) return '';
  let text = raw
    .replace(HTML_COMMENT_RE, ' ')
    // Images: `![alt](url)` -> `alt`
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    // Inline links: `[label](url)` -> `label` (also handles unclosed trailing `(url...`)
    .replace(/\[([^\]]+)\]\([^)\n]*\)?/g, '$1')
    // Reference links: `[label][ref]` -> `label`
    .replace(/\[([^\]]+)\]\[[^\]]*\]/g, '$1')
    // Inline code spans: `` `code` `` -> `code`
    .replace(/`+([^`\n]+?)`+/g, '$1')
    // Stray dangling backticks
    .replace(/`+/g, '')
    // Bold & italic with asterisks
    .replace(/\*\*\*([^*\n]+?)\*\*\*/g, '$1')
    .replace(/\*\*([^*\n]+?)\*\*/g, '$1')
    .replace(/(^|[\s(（【「《,，、:：;；])\*([^*\n]+?)\*(?=$|[\s)）】」》,，。！？!?;；.])/g, '$1$2')
    // Bold & italic with underscores (word-boundary guarded so snake_case stays intact)
    .replace(/(^|[^\w])__([^_\n]+?)__(?=$|[^\w])/g, '$1$2')
    .replace(/(^|[^\w])_([^_\n]+?)_(?=$|[^\w])/g, '$1$2')
    // Strikethrough
    .replace(/~~([^~\n]+?)~~/g, '$1')
    // Block/inline math `$...$` -> inner
    .replace(/\$\$([^$\n]+?)\$\$/g, '$1')
    .replace(/(^|[\s(（])\$([^$\n]+?)\$(?=$|[\s)）,，。！？!?])/g, '$1$2')
    // HTML tags
    .replace(HTML_TAG_RE, ' ')
    // Markdown backslash escapes (`\*`, `\_`, `\[`, etc.)
    .replace(/\\([\\`*_{}[\]()#+\-.!|>~])/g, '$1')
    // Remove leftover bare emphasis/heading markers if unclosed
    .replace(/\*{2,}/g, '')
    .replace(/~~/g, '');

  // Collapse whitespace
  text = text.replace(/\s+/g, ' ').trim();
  return text;
}

function safeTruncate(text: string, maxChars: number): string {
  const chars = Array.from(text);
  if (chars.length <= maxChars) return text;
  if (maxChars <= 1) return chars.slice(0, Math.max(0, maxChars)).join('');

  // Prefer ending cleanly at the end of the first full sentence within budget
  const windowStr = chars.slice(0, maxChars).join('');
  const minSentencePos = Math.min(12, Math.floor(maxChars * 0.3));
  for (let i = minSentencePos; i < windowStr.length; i += 1) {
    const ch = windowStr[i];
    if (ch === '。' || ch === '！' || ch === '？') {
      return windowStr.slice(0, i + 1).trim();
    }
    if ((ch === '.' || ch === '!' || ch === '?') && (i + 1 === windowStr.length || /\s/.test(windowStr[i + 1]))) {
      // Avoid splitting version numbers like `v0.4.11` or filenames like `Sidebar.tsx`
      const prev = windowStr[i - 1] ?? '';
      const next = windowStr[i + 1] ?? '';
      if (!(ch === '.' && /[0-9A-Za-z]/.test(prev) && /[0-9A-Za-z]/.test(next))) {
        return windowStr.slice(0, i + 1).trim();
      }
    }
  }

  let cut = chars.slice(0, maxChars - 1).join('').trimEnd();
  // Avoid cutting right in the middle of a trailing ASCII word if a clean break is nearby
  if (/[A-Za-z0-9]$/.test(cut) && /^[A-Za-z0-9]/.test(chars[maxChars - 1] ?? '')) {
    const lastBreak = Math.max(cut.lastIndexOf(' '), cut.lastIndexOf('，'), cut.lastIndexOf('、'));
    if (lastBreak >= Math.floor(cut.length * 0.65)) {
      cut = cut.slice(0, lastBreak).trimEnd();
    }
  }
  cut = cut.replace(/[，、,;；:：(\[（【《「-]+$/, '').trimEnd();
  return cut ? `${cut}…` : `${chars.slice(0, maxChars - 1).join('')}…`;
}

function cleanLine(rawLine: string): {
  text: string;
  isHeading: boolean;
  isListOrQuote: boolean;
} {
  let line = rawLine.trim();
  if (!line || HR_LINE_RE.test(line) || TABLE_SEP_LINE_RE.test(line)) {
    return { text: '', isHeading: false, isListOrQuote: false };
  }

  let isHeading = false;
  let isListOrQuote = false;

  if (BLOCKQUOTE_PREFIX_RE.test(line)) {
    isListOrQuote = true;
    line = line.replace(BLOCKQUOTE_PREFIX_RE, '').trim();
  }
  if (HEADING_PREFIX_RE.test(line)) {
    isHeading = true;
    line = line.replace(HEADING_PREFIX_RE, '').trim();
  } else if (LIST_PREFIX_RE.test(line)) {
    isListOrQuote = true;
    line = line.replace(LIST_PREFIX_RE, '').trim();
  }

  // Table row: `| col1 | col2 |` -> `col1 · col2`
  if (line.startsWith('|') || (line.includes(' | ') && line.endsWith('|'))) {
    const cells = line
      .replace(/^\|/, '')
      .replace(/\|$/, '')
      .split('|')
      .map((c) => stripMarkdownInline(c))
      .filter(Boolean);
    return {
      text: cells.join(' · '),
      isHeading: false,
      isListOrQuote: true,
    };
  }

  // Strip trailing ATX heading hashes (`### Title ###`)
  if (isHeading) {
    line = line.replace(/[ \t]+#+[ \t]*$/, '').trim();
  }

  return {
    text: stripMarkdownInline(line),
    isHeading,
    isListOrQuote,
  };
}

/**
 * Convert an arbitrary assistant/bot Markdown reply into a concise, single-line plain-text
 * notification preview (zero raw Markdown markers, focused on the opening takeaway).
 */
export function summarizeNotificationText(
  raw: string | null | undefined,
  options?: NotificationSummaryOptions,
): string {
  const maxChars = options?.maxChars ?? 64;
  const fallback = options?.fallback ?? '';

  if (!raw || !raw.trim()) {
    return fallback;
  }

  const normalized = raw.replace(/\r\n?/g, '\n').replace(HTML_COMMENT_RE, '');
  const hadCodeFence = /(?:^|\n)[ \t]*(?:`{3,}|~{3,})/.test(normalized);
  const withoutCode = normalized.replace(FENCED_CODE_RE, '\n');

  const lines = withoutCode.split('\n');
  let leadHeading: string | null = null;
  const leadParagraph: string[] = [];

  for (let i = 0; i < lines.length; i += 1) {
    const rawLine = lines[i];
    if (!rawLine.trim()) {
      // Stop once we have a complete lead paragraph so lower sections never bleed in
      if (leadParagraph.length > 0) break;
      continue;
    }

    const parsed = cleanLine(rawLine);
    if (!parsed.text) {
      if (leadParagraph.length > 0) break;
      continue;
    }

    if (parsed.isHeading) {
      if (leadParagraph.length > 0) {
        // Reached the next section heading after our opening paragraph -> stop
        break;
      }
      if (!leadHeading) {
        leadHeading = parsed.text;
        continue;
      }
      // Second consecutive heading without body: keep the first heading
      break;
    }

    if (parsed.isListOrQuote) {
      if (leadParagraph.length > 0) {
        // Stop before enumerating follow-up bullet points
        break;
      }
      leadParagraph.push(parsed.text);
      break;
    }

    leadParagraph.push(parsed.text);
    // Once we already have enough characters for a full summary, stop scanning
    if (Array.from(leadParagraph.join(' ')).length >= maxChars * 1.5) {
      break;
    }
  }

  let candidate = '';
  const bodyLine = leadParagraph.join(' ').trim();
  if (leadHeading && bodyLine) {
    const headingChars = Array.from(leadHeading).length;
    if (headingChars <= 20 && !bodyLine.startsWith(leadHeading)) {
      const bodyHasEarlyColon = /^[^，。！？,.!?]{1,14}[：:]/.test(bodyLine);
      const sep = /[：:]$/.test(leadHeading) ? '' : bodyHasEarlyColon ? ' · ' : '：';
      candidate = `${leadHeading}${sep}${bodyLine}`;
    } else {
      candidate = bodyLine;
    }
  } else {
    candidate = bodyLine || leadHeading || '';
  }

  if (!candidate) {
    if (fallback) return fallback;
    return hadCodeFence ? '已生成代码内容，点击查看详情' : '';
  }

  return safeTruncate(candidate, maxChars);
}

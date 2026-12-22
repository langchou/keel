import hljs from 'highlight.js/lib/core';
import bash from 'highlight.js/lib/languages/bash';
import c from 'highlight.js/lib/languages/c';
import cpp from 'highlight.js/lib/languages/cpp';
import css from 'highlight.js/lib/languages/css';
import diff from 'highlight.js/lib/languages/diff';
import dockerfile from 'highlight.js/lib/languages/dockerfile';
import go from 'highlight.js/lib/languages/go';
import ini from 'highlight.js/lib/languages/ini';
import javascript from 'highlight.js/lib/languages/javascript';
import json from 'highlight.js/lib/languages/json';
import markdown from 'highlight.js/lib/languages/markdown';
import plaintext from 'highlight.js/lib/languages/plaintext';
import python from 'highlight.js/lib/languages/python';
import rust from 'highlight.js/lib/languages/rust';
import sql from 'highlight.js/lib/languages/sql';
import swift from 'highlight.js/lib/languages/swift';
import typescript from 'highlight.js/lib/languages/typescript';
import xml from 'highlight.js/lib/languages/xml';
import yaml from 'highlight.js/lib/languages/yaml';

hljs.registerLanguage('bash', bash);
hljs.registerLanguage('c', c);
hljs.registerLanguage('cpp', cpp);
hljs.registerLanguage('css', css);
hljs.registerLanguage('diff', diff);
hljs.registerLanguage('dockerfile', dockerfile);
hljs.registerLanguage('go', go);
hljs.registerLanguage('ini', ini);
hljs.registerLanguage('javascript', javascript);
hljs.registerLanguage('json', json);
hljs.registerLanguage('markdown', markdown);
hljs.registerLanguage('plaintext', plaintext);
hljs.registerLanguage('python', python);
hljs.registerLanguage('rust', rust);
hljs.registerLanguage('sql', sql);
hljs.registerLanguage('swift', swift);
hljs.registerLanguage('typescript', typescript);
hljs.registerLanguage('xml', xml);
hljs.registerLanguage('yaml', yaml);

const LANG_ALIASES: Record<string, string> = {
  sh: 'bash',
  zsh: 'bash',
  shell: 'bash',
  console: 'bash',
  shellsession: 'bash',
  rs: 'rust',
  ts: 'typescript',
  tsx: 'typescript',
  js: 'javascript',
  jsx: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  py: 'python',
  yml: 'yaml',
  toml: 'ini',
  html: 'xml',
  svg: 'xml',
  htm: 'xml',
  md: 'markdown',
  docker: 'dockerfile',
  'c++': 'cpp',
  cc: 'cpp',
  cxx: 'cpp',
  hpp: 'cpp',
  h: 'c',
  text: 'plaintext',
  txt: 'plaintext',
  plain: 'plaintext',
};

const MAX_HIGHLIGHT_CHARS = 48_000;

export function resolveHighlightLanguage(rawLang: string | undefined): string | null {
  const clean = (rawLang ?? '').trim().toLowerCase().split(/[\s{]/)[0] ?? '';
  if (!clean) return null;
  const mapped = LANG_ALIASES[clean] ?? clean;
  if (mapped === 'plaintext') return null;
  return hljs.getLanguage(mapped) ? mapped : null;
}

export function highlightCodeHtml(code: string, rawLang: string | undefined): string | null {
  if (!code || code.length > MAX_HIGHLIGHT_CHARS) return null;
  const lang = resolveHighlightLanguage(rawLang);
  if (!lang) return null;
  try {
    return hljs.highlight(code, { language: lang, ignoreIllegals: true }).value;
  } catch {
    return null;
  }
}

export const STREAMING_FILE_HREF = 'file://__keel_streaming__';
export const STREAMING_EXT_HREF = 'https://__keel_streaming__';
export const STREAMING_TODO_HREF = 'keel://todo/__keel_streaming__';
export const STREAMING_PENDING_HREF = '#keel-streaming-link';

export function isStreamingPlaceholderHref(href: string): boolean {
  return (
    href === STREAMING_FILE_HREF ||
    href === STREAMING_EXT_HREF ||
    href === STREAMING_TODO_HREF ||
    href === STREAMING_PENDING_HREF
  );
}

const TODO_LINK_REF_RE = /^#?[a-zA-Z0-9_-]{1,64}$/;

/**
 * Strictly parses inline Bot Todo links (`keel://todo/<ref>` or `todo://<ref>`).
 * Returns normalized `<ref>` (leading `#` stripped) or `null` if invalid/unsafe.
 * Never parses bare `#7` text outside explicit Markdown links.
 */
export function parseTodoLinkRef(href: string): string | null {
  if (!href || typeof href !== 'string') return null;
  const trimmed = href.trim();
  const match = /^(?:keel:\/\/todo\/|todo:\/\/)(.+)$/i.exec(trimmed);
  if (!match) return null;
  let rawRef = match[1].trim();
  try {
    rawRef = decodeURIComponent(rawRef).trim();
  } catch {
    // keep rawRef
  }
  if (!TODO_LINK_REF_RE.test(rawRef)) return null;
  const normalized = rawRef.replace(/^#/, '');
  return normalized.length > 0 ? normalized : null;
}

interface OpenEmphasis {
  ch: '*' | '_' | '~';
  count: number;
  start: number;
  contentStart: number;
  couldBothOpenClose: boolean;
}

interface OpenBracket {
  isImage: boolean;
  start: number;
  emphDepth: number;
}

interface OpenLink {
  isImage: boolean;
  bracketStart: number;
  parenStart: number;
  parenDepth: number;
}

const UNICODE_PUNCT_RE = /[\p{P}\p{S}]/u;

function isWsChar(ch: string): boolean {
  return !ch || /\s/.test(ch);
}

function isPunctChar(ch: string): boolean {
  return Boolean(ch) && !isWsChar(ch) && UNICODE_PUNCT_RE.test(ch);
}

/**
 * Find the offset right after the last unescaped table cell separator `|`
 * outside inline code spans so cell-local formatting never bleeds across cells.
 */
function findTableCellScanStart(line: string): number {
  let lastPipeEnd = 0;
  let openBackticks = 0;
  let i = 0;
  while (i < line.length) {
    const ch = line[i];
    if (openBackticks > 0) {
      if (ch === '`') {
        let run = 1;
        while (i + run < line.length && line[i + run] === '`') run += 1;
        if (run === openBackticks) openBackticks = 0;
        i += run;
        continue;
      }
      i += 1;
      continue;
    }
    if (ch === '\\' && i + 1 < line.length) {
      i += 2;
      continue;
    }
    if (ch === '`') {
      let run = 1;
      while (i + run < line.length && line[i + run] === '`') run += 1;
      openBackticks = run;
      i += run;
      continue;
    }
    if (ch === '|') {
      lastPipeEnd = i + 1;
    }
    i += 1;
  }
  return lastPipeEnd;
}

/**
 * Complete or hide unfinished inline Markdown constructs inside the active trailing
 * block while streaming so raw syntax (`**`, `*`, `~~`, `` ` ``, `[text](url`, `![alt`)
 * never flashes before its closing delimiter arrives.
 */
function completeStreamingInlineSegment(tail: string): string {
  if (!tail) return tail;

  // 1. Strip dangling block-start markers on the final incomplete line
  //    (e.g. bare `###`, `-`, `- `, `--`, `*`, `**`, `` ` ``, `~~`, `![` before content arrives,
  //    also preventing `paragraph\n-` / `paragraph\n- ` from flashing as a Setext H2 heading).
  let working = tail;
  const lastNl = working.lastIndexOf('\n');
  const lastLine = lastNl >= 0 ? working.slice(lastNl + 1) : working;
  if (/^[ \t]{0,3}(?:#{1,6}|-{1,2}[ \t]*|=[ \t]*|`{1,2}|~{1,2}|\*{1,3}|_{1,3}|!\[)$/.test(lastLine)) {
    working = lastNl >= 0 ? working.slice(0, lastNl + 1) : '';
    if (!working) return '';
  }

  // 2. Skip the active block's leading structural prefix (blockquote / heading / list / table cell).
  let scanStart = 0;
  const trimmedHead = working.trimStart();
  if (trimmedHead.startsWith('|') && !working.includes('\n')) {
    scanStart = findTableCellScanStart(working);
  } else {
    const rest = working;
    const bqMatch = /^(?:[ \t]*>[ \t]?)+/.exec(rest);
    if (bqMatch) scanStart += bqMatch[0].length;
    const afterBq = rest.slice(scanStart);
    const headingMatch = /^[ \t]{0,3}#{1,6}[ \t]+/.exec(afterBq);
    if (headingMatch) {
      scanStart += headingMatch[0].length;
    } else {
      const listMatch = /^[ \t]*(?:[-*+]|\d+[.)])[ \t]+(?:\[[ xX]\][ \t]+)?/.exec(afterBq);
      if (listMatch) scanStart += listMatch[0].length;
    }
  }

  let openCode: { start: number; count: number } | null = null;
  let openLink: OpenLink | null = null;
  let danglingSingleTildeStart: number | null = null;
  let trailingPendingImageStart: number | null = null;
  const bracketStack: OpenBracket[] = [];
  const emphStack: OpenEmphasis[] = [];

  let i = scanStart;
  while (i < working.length) {
    const ch = working[i];

    // Inside inline code span: only a matching-length backtick run closes it.
    if (openCode) {
      if (ch === '`') {
        let run = 1;
        while (i + run < working.length && working[i + run] === '`') run += 1;
        if (run === openCode.count) {
          openCode = null;
        }
        i += run;
        continue;
      }
      i += 1;
      continue;
    }

    // Inside `[label](url...` or `![alt](url...`: track balanced parentheses.
    if (openLink) {
      if (ch === '\\' && i + 1 < working.length) {
        i += 2;
        continue;
      }
      if (ch === '(') {
        openLink.parenDepth += 1;
      } else if (ch === ')') {
        openLink.parenDepth -= 1;
        if (openLink.parenDepth === 0) {
          openLink = null;
        }
      } else if (ch === '\n') {
        openLink = null;
      }
      i += 1;
      continue;
    }

    // Skip blockquote/list markers at start of continuation lines inside the active block.
    if (ch === '\n') {
      i += 1;
      const bqMatch = /^(?:[ \t]*>[ \t]?)+/.exec(working.slice(i));
      if (bqMatch) i += bqMatch[0].length;
      continue;
    }

    // Backslash escape
    if (ch === '\\' && i + 1 < working.length) {
      i += 2;
      continue;
    }

    // Inline code opener
    if (ch === '`') {
      let run = 1;
      while (i + run < working.length && working[i + run] === '`') run += 1;
      openCode = { start: i, count: run };
      i += run;
      continue;
    }

    // Image / Link bracket tracking
    if (ch === '!' && working[i + 1] === '[') {
      bracketStack.push({ isImage: true, start: i, emphDepth: emphStack.length });
      i += 2;
      continue;
    }
    if (ch === '[') {
      bracketStack.push({ isImage: false, start: i, emphDepth: emphStack.length });
      i += 1;
      continue;
    }
    if (ch === ']') {
      const topBracket = bracketStack.pop();
      if (topBracket && working[i + 1] === '(') {
        if (emphStack.length > topBracket.emphDepth) {
          emphStack.length = topBracket.emphDepth;
        }
        openLink = {
          isImage: topBracket.isImage,
          bracketStart: topBracket.start,
          parenStart: i + 1,
          parenDepth: 1,
        };
        i += 2;
        continue;
      }
      if (topBracket?.isImage && i + 1 === working.length) {
        trailingPendingImageStart = topBracket.start;
      }
      i += 1;
      continue;
    }

    // Strikethrough (`~~`)
    if (ch === '~') {
      let run = 1;
      while (i + run < working.length && working[i + run] === '~') run += 1;
      const atEnd = i + run === working.length;
      const prevChar = i > scanStart ? working[i - 1] : '';
      const nextChar = i + run < working.length ? working[i + run] : '';
      const prevWs = isWsChar(prevChar);
      const nextWs = isWsChar(nextChar);

      if (run === 2) {
        let matchIdx = -1;
        for (let k = emphStack.length - 1; k >= 0; k -= 1) {
          if (emphStack[k].ch === '~' && i > emphStack[k].contentStart) {
            matchIdx = k;
            break;
          }
        }
        if (matchIdx >= 0 && !prevWs) {
          emphStack.splice(matchIdx);
        } else if (atEnd || !nextWs) {
          emphStack.push({
            ch: '~',
            count: 2,
            start: i,
            contentStart: i + 2,
            couldBothOpenClose: !prevWs && !nextWs,
          });
        }
      } else if (run === 1 && atEnd) {
        // Half-closed `~~text~` or dangling `text ~`
        let matchIdx = -1;
        for (let k = emphStack.length - 1; k >= 0; k -= 1) {
          if (emphStack[k].ch === '~' && i > emphStack[k].contentStart) {
            matchIdx = k;
            break;
          }
        }
        if (matchIdx >= 0 && !prevWs) {
          emphStack.length = matchIdx + 1;
          emphStack[matchIdx].count = Math.max(0, emphStack[matchIdx].count - 1);
          if (emphStack[matchIdx].count === 0) emphStack.pop();
        } else if (prevWs) {
          danglingSingleTildeStart = i;
        }
      }
      i += run;
      continue;
    }

    // Bold / Italic (`*` and `_`)
    if (ch === '*' || ch === '_') {
      let run = 1;
      while (i + run < working.length && working[i + run] === ch) run += 1;
      if (run > 3) {
        i += run;
        continue;
      }

      const atEnd = i + run === working.length;
      const prevChar = i > scanStart ? working[i - 1] : '';
      const nextChar = i + run < working.length ? working[i + run] : '';
      const prevWs = isWsChar(prevChar);
      const nextWs = isWsChar(nextChar);
      const prevPunct = isPunctChar(prevChar);
      const nextPunct = isPunctChar(nextChar);

      const leftFlanking = !nextWs && (!nextPunct || prevWs || prevPunct);
      const rightFlanking = !prevWs && (!prevPunct || nextWs || nextPunct);

      if (!atEnd) {
        const canOpen =
          ch === '*'
            ? leftFlanking
            : leftFlanking && (!rightFlanking || prevPunct);
        const canClose =
          ch === '*'
            ? rightFlanking
            : rightFlanking && (!leftFlanking || nextPunct);

        let remaining = run;
        if (canClose) {
          while (remaining > 0) {
            let matchIdx = -1;
            for (let k = emphStack.length - 1; k >= 0; k -= 1) {
              const op = emphStack[k];
              if (op.ch !== ch || i <= op.contentStart) continue;
              // CommonMark rules 9/10: avoid false cross-closing on intraword runs like `**a*b*c**`
              if (
                (op.couldBothOpenClose || (canOpen && canClose)) &&
                op.count !== remaining &&
                (op.count + run) % 3 === 0 &&
                (op.count % 3 !== 0 || run % 3 !== 0)
              ) {
                continue;
              }
              matchIdx = k;
              break;
            }
            if (matchIdx < 0) break;
            const op = emphStack[matchIdx];
            if (op.count === remaining) {
              emphStack.splice(matchIdx);
              remaining = 0;
            } else if (op.count < remaining) {
              remaining -= op.count;
              emphStack.splice(matchIdx);
            } else {
              op.count -= remaining;
              emphStack.length = matchIdx + 1;
              remaining = 0;
            }
          }
        }

        if (remaining > 0 && canOpen) {
          emphStack.push({
            ch,
            count: remaining,
            start: i + (run - remaining),
            contentStart: i + run,
            couldBothOpenClose: canOpen && canClose,
          });
        }
      } else {
        // Delimiter run at the very end of the streaming text:
        // either closing / half-closing an open emphasis or a freshly opened dangling delimiter.
        let remaining = run;
        if (!prevWs) {
          while (remaining > 0) {
            let matchIdx = -1;
            for (let k = emphStack.length - 1; k >= 0; k -= 1) {
              const op = emphStack[k];
              if (op.ch === ch && i > op.contentStart) {
                matchIdx = k;
                break;
              }
            }
            if (matchIdx < 0) break;
            const op = emphStack[matchIdx];
            if (op.count === remaining) {
              emphStack.splice(matchIdx);
              remaining = 0;
            } else if (op.count < remaining) {
              remaining -= op.count;
              emphStack.splice(matchIdx);
            } else {
              op.count -= remaining;
              emphStack.length = matchIdx + 1;
              remaining = 0;
            }
          }
        }

        if (remaining > 0) {
          // For `_`, never strip/open after word chars (e.g. `sync_permission_`).
          const allowTrailingOpener = ch === '*' || prevWs || prevPunct;
          if (allowTrailingOpener) {
            emphStack.push({
              ch,
              count: remaining,
              start: i + (run - remaining),
              contentStart: i + run,
              couldBothOpenClose: false,
            });
          }
        }
      }

      i += run;
      continue;
    }

    i += 1;
  }

  // 3. Apply closures / empty-opener stripping from innermost to outermost.
  let result = working;

  if (danglingSingleTildeStart != null && result.length === danglingSingleTildeStart + 1) {
    result = result.slice(0, danglingSingleTildeStart);
  }

  if (openLink) {
    if (openLink.isImage) {
      result = result.slice(0, openLink.bracketStart);
      while (emphStack.length > 0 && emphStack[emphStack.length - 1].start >= openLink.bracketStart) {
        emphStack.pop();
      }
    } else {
      const partialUrl = result.slice(openLink.parenStart + 1).trim();
      const placeholder = /^file:/i.test(partialUrl)
        ? STREAMING_FILE_HREF
        : /^(?:keel:\/\/todo\/|todo:\/\/)/i.test(partialUrl)
        ? STREAMING_TODO_HREF
        : /^https?:/i.test(partialUrl)
        ? STREAMING_EXT_HREF
        : STREAMING_PENDING_HREF;
      result = `${result.slice(0, openLink.parenStart)}(${placeholder})`;
    }
  } else if (!openCode) {
    // Strip incomplete image `![alt...` or `![alt]` (waiting for `(`) so raw syntax doesn't flicker.
    const unclosedImg = [...bracketStack].reverse().find((b) => b.isImage);
    const pendingImgStart = unclosedImg?.start ?? trailingPendingImageStart;
    if (pendingImgStart != null) {
      result = result.slice(0, pendingImgStart);
      while (emphStack.length > 0 && emphStack[emphStack.length - 1].start >= pendingImgStart) {
        emphStack.pop();
      }
    }
  }

  if (openCode) {
    const codeBody = result.slice(openCode.start + openCode.count);
    if (codeBody.length === 0) {
      result = result.slice(0, openCode.start);
    } else {
      let trailingTicks = 0;
      while (
        trailingTicks < openCode.count - 1 &&
        codeBody[codeBody.length - 1 - trailingTicks] === '`'
      ) {
        trailingTicks += 1;
      }
      result += '`'.repeat(openCode.count - trailingTicks);
    }
  }

  // Strip any trailing emphasis openers that have no visible content yet (e.g. `这是 **`, `这是 **`).
  while (emphStack.length > 0) {
    const top = emphStack[emphStack.length - 1];
    if (top.start >= result.length) {
      emphStack.pop();
      continue;
    }
    if (result.slice(top.contentStart).trim().length === 0) {
      result = result.slice(0, top.start);
      emphStack.pop();
      continue;
    }
    break;
  }

  // Close remaining unclosed emphasis delimiters BEFORE trailing whitespace so CommonMark
  // right-flanking rules always hold (e.g. `**hello ` -> `**hello** `).
  if (emphStack.length > 0) {
    let closer = '';
    for (let k = emphStack.length - 1; k >= 0; k -= 1) {
      closer += emphStack[k].ch.repeat(emphStack[k].count);
    }
    const wsMatch = /([ \t\n]+)$/.exec(result);
    if (wsMatch) {
      const splitAt = result.length - wsMatch[1].length;
      result = `${result.slice(0, splitAt)}${closer}${wsMatch[1]}`;
    } else {
      result += closer;
    }
  }

  return result;
}

/**
 * Normalize line endings and safely close dangling Markdown blocks & inline delimiters
 * while streaming so incomplete AI output renders smoothly without raw token flicker.
 */
export function preprocessMarkdownSource(source: string, streaming: boolean): string {
  const normalized = source.replace(/\r\n?/g, '\n');
  if (!streaming) return normalized;

  const lines = normalized.split('\n');
  let openFence: { char: string; len: number; indent: string } | null = null;
  let openBlockMath: { startOffset: number; bodyHasText: boolean } | null = null;
  let activeBlockStart = 0;
  let offset = 0;

  for (let idx = 0; idx < lines.length; idx += 1) {
    const line = lines[idx];
    const nextOffset = offset + line.length + (idx < lines.length - 1 ? 1 : 0);

    if (openFence) {
      const trimmed = line.trim();
      if (
        trimmed.length >= openFence.len &&
        trimmed.split('').every((ch) => ch === openFence!.char)
      ) {
        openFence = null;
        activeBlockStart = nextOffset;
      }
      offset = nextOffset;
      continue;
    }

    if (openBlockMath) {
      if (/^[ \t]*\$\$[ \t]*$/.test(line)) {
        openBlockMath = null;
        activeBlockStart = nextOffset;
      } else if (line.trim().length > 0) {
        openBlockMath.bodyHasText = true;
      }
      offset = nextOffset;
      continue;
    }

    // Fenced code block opener
    const fenceMatch = line.match(/^(\s*)(`{3,}|~{3,})([^\n]*)$/);
    if (fenceMatch) {
      const fenceChar = fenceMatch[2][0];
      const rest = fenceMatch[3];
      // Backtick info strings cannot contain backticks in CommonMark
      if (!(fenceChar === '`' && rest.includes('`'))) {
        openFence = { char: fenceChar, len: fenceMatch[2].length, indent: fenceMatch[1] };
        offset = nextOffset;
        continue;
      }
    }

    // Single-line closed block math: `$$...$$`
    if (/^[ \t]*\$\$[^\n$]+\$\$[ \t]*$/.test(line)) {
      activeBlockStart = nextOffset;
      offset = nextOffset;
      continue;
    }

    // Unclosed block math opener: `$$` or `$$expr`
    const mathMatch = /^[ \t]*\$\$[ \t]*(.*)$/.exec(line);
    if (mathMatch) {
      openBlockMath = {
        startOffset: offset,
        bodyHasText: mathMatch[1].trim().length > 0,
      };
      offset = nextOffset;
      continue;
    }

    // Blank line (an actual empty line before the final trailing newline) or horizontal rule
    // starts a fresh inline block after it. A single trailing `\n` at EOF is still inside the
    // current paragraph (e.g. `**line 1\n` -> `**line 1**\n`).
    if (
      (idx < lines.length - 1 && /^[ \t]*$/.test(line)) ||
      /^[ \t]{0,3}(?:(?:\*[ \t]*){3,}|(?:-[ \t]*){3,}|(?:_[ \t]*){3,})$/.test(line)
    ) {
      activeBlockStart = nextOffset;
      offset = nextOffset;
      continue;
    }

    // Heading starts a single-line block
    if (/^[ \t]{0,3}#{1,6}(?:[ \t]|$)/.test(line)) {
      activeBlockStart = idx < lines.length - 1 ? nextOffset : offset;
      offset = nextOffset;
      continue;
    }

    // List item or table row starts its own inline scope
    if (/^[ \t]*(?:[-*+]|\d+[.)])[ \t]+/.test(line) || /^[ \t]*\|/.test(line)) {
      activeBlockStart = offset;
      offset = nextOffset;
      continue;
    }

    offset = nextOffset;
  }

  if (openFence) {
    return `${normalized}\n${openFence.indent}${openFence.char.repeat(openFence.len)}`;
  }

  if (openBlockMath) {
    if (!openBlockMath.bodyHasText) {
      return normalized.slice(0, openBlockMath.startOffset);
    }
    const mathSlice = normalized.slice(openBlockMath.startOffset);
    if (!mathSlice.includes('\n')) {
      return mathSlice.endsWith('$') ? `${normalized}$` : `${normalized}$$`;
    }
    const trailingLine = lines[lines.length - 1]?.trim() ?? '';
    return trailingLine === '$' ? `${normalized}$` : `${normalized}\n$$`;
  }

  if (activeBlockStart >= normalized.length) {
    return normalized;
  }

  const completedTail = completeStreamingInlineSegment(normalized.slice(activeBlockStart));
  return `${normalized.slice(0, activeBlockStart)}${completedTail}`;
}

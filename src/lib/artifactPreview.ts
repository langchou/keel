export const MAX_ARTIFACT_PREVIEW_BYTES = 16 * 1024 * 1024;

export const ARTIFACT_SVG_PREVIEW_CSP =
  "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; object-src 'none'; base-uri 'none'; form-action 'none';";

const HTML_ESCAPE_MAP: Record<string, string> = {
  '&': '&amp;',
  '<': '&lt;',
  '>': '&gt;',
  '"': '&quot;',
  '\'': '&#39;',
};

export function escapeHtmlText(input: string): string {
  return input.replace(/[&<>"']/g, (ch) => HTML_ESCAPE_MAP[ch]);
}

function isAsciiWhitespaceCode(code: number): boolean {
  return code === 0x20 || code === 0x09 || code === 0x0a || code === 0x0d || code === 0x0c;
}

function isAsciiLetterCode(code: number): boolean {
  return (code >= 0x41 && code <= 0x5a) || (code >= 0x61 && code <= 0x7a);
}

function startsWithAsciiIgnoreCase(source: string, offset: number, literalLower: string): boolean {
  const len = literalLower.length;
  if (offset + len > source.length) return false;
  for (let i = 0; i < len; i += 1) {
    let ch = source.charCodeAt(offset + i);
    if (ch >= 0x41 && ch <= 0x5a) ch += 32;
    if (ch !== literalLower.charCodeAt(i)) return false;
  }
  return true;
}

function skipAsciiWhitespace(source: string, offset: number): number {
  let i = offset;
  while (i < source.length && isAsciiWhitespaceCode(source.charCodeAt(i))) {
    i += 1;
  }
  return i;
}

function isSvgOpenTagAt(source: string, offset: number): boolean {
  if (!startsWithAsciiIgnoreCase(source, offset, '<svg')) return false;
  const nextPos = offset + 4;
  if (nextPos >= source.length) return false;
  const next = source.charCodeAt(nextPos);
  if (isAsciiWhitespaceCode(next) || next === 0x3e /* '>' */) return true;
  if (next === 0x2f /* '/' */ && nextPos + 1 < source.length) {
    return source.charCodeAt(nextPos + 1) === 0x3e /* '>' */;
  }
  return false;
}

function isSvgCloseTagAt(source: string, offset: number): number {
  if (!startsWithAsciiIgnoreCase(source, offset, '</svg')) return -1;
  let i = offset + 5;
  if (i >= source.length) return -1;
  const next = source.charCodeAt(i);
  if (next !== 0x3e && !isAsciiWhitespaceCode(next)) return -1;
  i = skipAsciiWhitespace(source, i);
  if (i < source.length && source.charCodeAt(i) === 0x3e) {
    return i + 1;
  }
  return -1;
}

/**
 * Scans from an opening `<` tag position to its closing `>` while respecting quoted
 * attribute values. Returns `{ endIndex, selfClosing }` or `null` if unclosed.
 */
function scanTagEnd(
  source: string,
  tagStart: number,
): { endIndex: number; selfClosing: boolean } | null {
  let i = tagStart + 1;
  let quote = 0;
  let lastNonWsBeforeGt = 0;
  while (i < source.length) {
    const ch = source.charCodeAt(i);
    if (quote !== 0) {
      if (ch === quote) quote = 0;
    } else if (ch === 0x22 /* '"' */ || ch === 0x27 /* '\'' */) {
      quote = ch;
      lastNonWsBeforeGt = ch;
    } else if (ch === 0x3e /* '>' */) {
      return {
        endIndex: i + 1,
        selfClosing: lastNonWsBeforeGt === 0x2f /* '/' */,
      };
    } else if (!isAsciiWhitespaceCode(ch)) {
      lastNonWsBeforeGt = ch;
    }
    i += 1;
  }
  return null;
}

/**
 * Scans the extracted SVG slice for any `<meta` start tag (e.g. `<meta http-equiv="refresh">`
 * or `<meta/http-equiv=...>`) that could escape SVG foreign content or exploit HTML5-vs-XML
 * parser differentials (`<foreignObject><![CDATA[ ><meta ...> ]]>`, `<?x ><meta ...> ?>`)
 * to redirect a `sandbox=""` iframe. Allows valid SVG `<metadata>` tags.
 */
function containsForbiddenMetaTag(source: string, start: number, end: number): boolean {
  let i = start;
  while (i < end) {
    const lt = source.indexOf('<', i);
    if (lt < 0 || lt >= end) return false;
    if (startsWithAsciiIgnoreCase(source, lt, '<meta')) {
      const nextPos = lt + 5;
      if (nextPos >= end) return true;
      const next = source.charCodeAt(nextPos);
      if (isAsciiWhitespaceCode(next) || next === 0x2f /* '/' */ || next === 0x3e /* '>' */) {
        return true;
      }
    }
    i = lt + 1;
  }
  return false;
}

/**
 * Linear-time O(n) SVG validator & prolog stripper matching the Rust backend `extract_svg_markup`.
 *
 * Guarantees:
 * - Zero regex backtracking (immune to ReDoS) and zero full-string copy on rejection.
 * - Handles leading UTF-8 BOM, `<?xml ...?>`, `<!-- ... -->`, and `<!DOCTYPE ... [ ... ]>`.
 * - Rejects malformed tags like `<svg/onload=...>`.
 * - Verifies balanced `<svg>` nesting and rejects any non-whitespace/non-comment trailing content
 *   after the closing root `</svg>` (preventing trailing HTML or `<meta http-equiv="refresh">` escapes).
 */
export function extractSvgMarkup(source: string): string | null {
  if (!source) return null;
  let i = source.charCodeAt(0) === 0xfeff ? 1 : 0;

  for (let prologSteps = 0; prologSteps < 32; prologSteps += 1) {
    i = skipAsciiWhitespace(source, i);
    if (i >= source.length) return null;

    if (startsWithAsciiIgnoreCase(source, i, '<?xml')) {
      const next = i + 5 < source.length ? source.charCodeAt(i + 5) : 0;
      if (!isAsciiWhitespaceCode(next) && next !== 0x3f /* '?' */) return null;
      const end = source.indexOf('?>', i + 5);
      if (end < 0) return null;
      i = end + 2;
      continue;
    }

    if (source.startsWith('<!--', i)) {
      const end = source.indexOf('-->', i + 4);
      if (end < 0) return null;
      i = end + 3;
      continue;
    }

    if (startsWithAsciiIgnoreCase(source, i, '<!doctype')) {
      const next = i + 9 < source.length ? source.charCodeAt(i + 9) : 0;
      if (!isAsciiWhitespaceCode(next)) return null;
      let j = i + 9;
      let bracketDepth = 0;
      let quote = 0;
      let closedAt = -1;
      while (j < source.length) {
        const ch = source.charCodeAt(j);
        if (quote !== 0) {
          if (ch === quote) quote = 0;
        } else if (ch === 0x22 || ch === 0x27) {
          quote = ch;
        } else if (ch === 0x5b /* '[' */) {
          bracketDepth += 1;
        } else if (ch === 0x5d /* ']' */ && bracketDepth > 0) {
          bracketDepth -= 1;
        } else if (ch === 0x3e /* '>' */ && bracketDepth === 0) {
          closedAt = j;
          break;
        }
        j += 1;
      }
      if (closedAt < 0) return null;
      i = closedAt + 1;
      continue;
    }

    break;
  }

  i = skipAsciiWhitespace(source, i);
  if (!isSvgOpenTagAt(source, i)) return null;

  const svgStart = i;
  let depth = 0;
  let svgEnd = -1;

  while (i < source.length) {
    const lt = source.indexOf('<', i);
    if (lt < 0) break;
    i = lt;

    if (source.startsWith('<![CDATA[', i)) {
      const end = source.indexOf(']]>', i + 9);
      if (end < 0) return null;
      i = end + 3;
      continue;
    }

    if (source.startsWith('<!--', i)) {
      const end = source.indexOf('-->', i + 4);
      if (end < 0) return null;
      i = end + 3;
      continue;
    }

    if (source.startsWith('<?', i)) {
      const end = source.indexOf('?>', i + 2);
      if (end < 0) return null;
      i = end + 2;
      continue;
    }

    if (isSvgOpenTagAt(source, i)) {
      const scanned = scanTagEnd(source, i);
      if (!scanned) return null;
      i = scanned.endIndex;
      if (scanned.selfClosing) {
        if (depth === 0) {
          svgEnd = i;
          break;
        }
      } else {
        depth += 1;
      }
      continue;
    }

    const closeEnd = isSvgCloseTagAt(source, i);
    if (closeEnd >= 0) {
      if (depth <= 0) return null;
      depth -= 1;
      i = closeEnd;
      if (depth === 0) {
        svgEnd = i;
        break;
      }
      continue;
    }

    const next = i + 1 < source.length ? source.charCodeAt(i + 1) : 0;
    if (isAsciiLetterCode(next) || next === 0x2f /* '/' */) {
      const scanned = scanTagEnd(source, i);
      if (!scanned) return null;
      i = scanned.endIndex;
      continue;
    }

    i += 1;
  }

  if (svgEnd < 0 || depth !== 0) return null;

  // Verify only whitespace or XML comments follow the root `</svg>`
  let tail = svgEnd;
  while (tail < source.length) {
    tail = skipAsciiWhitespace(source, tail);
    if (tail >= source.length) break;
    if (source.startsWith('<!--', tail)) {
      const end = source.indexOf('-->', tail + 4);
      if (end < 0) return null;
      tail = end + 3;
      continue;
    }
    return null;
  }

  if (containsForbiddenMetaTag(source, svgStart, svgEnd)) {
    return null;
  }

  return source.slice(svgStart, svgEnd);
}

export function isSvgArtifactSource(source: string): boolean {
  return extractSvgMarkup(source) !== null;
}

export function isFullHtmlDocument(source: string): boolean {
  let i = source.charCodeAt(0) === 0xfeff ? 1 : 0;
  for (let steps = 0; steps < 32; steps += 1) {
    i = skipAsciiWhitespace(source, i);
    if (source.startsWith('<!--', i)) {
      const end = source.indexOf('-->', i + 4);
      if (end < 0) return false;
      i = end + 3;
      continue;
    }
    break;
  }
  i = skipAsciiWhitespace(source, i);
  if (startsWithAsciiIgnoreCase(source, i, '<!doctype')) {
    const afterDoctype = i + 9;
    const wsEnd = skipAsciiWhitespace(source, afterDoctype);
    if (wsEnd > afterDoctype && startsWithAsciiIgnoreCase(source, wsEnd, 'html')) {
      const nextPos = wsEnd + 4;
      if (nextPos >= source.length) return true;
      const next = source.charCodeAt(nextPos);
      if (next === 0x3e || isAsciiWhitespaceCode(next)) return true;
    }
  }
  if (startsWithAsciiIgnoreCase(source, i, '<html')) {
    const nextPos = i + 5;
    if (nextPos < source.length) {
      const next = source.charCodeAt(nextPos);
      return next === 0x3e || isAsciiWhitespaceCode(next);
    }
  }
  return false;
}

export function buildSandboxedHtmlDoc(source: string, isLightTheme: boolean, title?: string): string {
  const clean = source.charCodeAt(0) === 0xfeff ? source.slice(1) : source;
  const trimmed = clean.trim();
  if (isFullHtmlDocument(trimmed)) {
    return trimmed;
  }
  const safeTitle = escapeHtmlText(title?.trim() || 'Keel Artifact');
  return `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1" /><meta name="referrer" content="no-referrer" /><title>${safeTitle}</title><style>
    *,*::before,*::after{box-sizing:border-box}
    body{margin:0;padding:16px;font-family:system-ui,-apple-system,sans-serif;background:${
      isLightTheme ? '#FFFFFF' : '#14141A'
    };color:${isLightTheme ? '#171717' : '#F2F3F5'};font-size:13px;line-height:1.55}
    a{color:${isLightTheme ? '#0068D6' : '#7480F5'}}
  </style></head><body>${clean}</body></html>`;
}

export function buildSandboxedSvgDoc(
  source: string,
  isLightTheme: boolean,
  title?: string,
): string | null {
  const svgMarkup = extractSvgMarkup(source);
  if (!svgMarkup) return null;
  const safeTitle = escapeHtmlText(title?.trim() || 'Keel Artifact');
  const bg = isLightTheme ? '#FFFFFF' : '#14141A';
  const fg = isLightTheme ? '#171717' : '#F2F3F5';
  return [
    '<!doctype html>',
    '<html lang="zh-CN">',
    '<head>',
    '<meta charset="utf-8" />',
    '<meta name="viewport" content="width=device-width, initial-scale=1" />',
    '<meta name="referrer" content="no-referrer" />',
    `<meta http-equiv="Content-Security-Policy" content="${ARTIFACT_SVG_PREVIEW_CSP}" />`,
    `<title>${safeTitle}</title>`,
    `<style>*,*::before,*::after{box-sizing:border-box}html,body{margin:0;min-height:100%;background:${bg};color:${fg}}.keel-svg-stage{min-height:100vh;padding:24px;display:flex;align-items:center;justify-content:center}.keel-svg-stage>svg{max-width:100%;height:auto;display:block}</style>`,
    '</head>',
    '<body>',
    `<main class="keel-svg-stage">${svgMarkup}</main>`,
    '</body>',
    '</html>',
  ].join('\n');
}

/**
 * Builds an isolated static outer shell HTML document for opening an Artifact in a browser tab
 * (non-Tauri fallback) so that `blob:` URLs never run untrusted scripts on Keel's origin,
 * and SVG previews cannot trigger scripts or `<meta http-equiv="refresh">` top-level redirects.
 */
function exceedsUtf8ByteLimit(source: string, maxBytes: number): boolean {
  if (source.length > maxBytes) return true;
  if (source.length * 3 <= maxBytes) return false;
  let bytes = 0;
  for (let i = 0; i < source.length; i += 1) {
    const code = source.charCodeAt(i);
    if (code < 0x80) {
      bytes += 1;
    } else if (code < 0x800) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < source.length) {
      const next = source.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        i += 1;
      } else {
        bytes += 3;
      }
    } else {
      bytes += 3;
    }
    if (bytes > maxBytes) return true;
  }
  return false;
}

export function buildBrowserPreviewShellDoc(params: {
  title: string;
  format: 'html' | 'svg';
  source: string;
  isLightTheme: boolean;
}): string {
  if (exceedsUtf8ByteLimit(params.source, MAX_ARTIFACT_PREVIEW_BYTES)) {
    throw new Error(
      `Artifact 体积超过外部预览上限（最大 ${MAX_ARTIFACT_PREVIEW_BYTES / (1024 * 1024)} MB）`,
    );
  }
  const trimmed = (
    params.source.charCodeAt(0) === 0xfeff ? params.source.slice(1) : params.source
  ).trim();
  if (!trimmed) {
    throw new Error('Artifact 内容为空，无法在浏览器打开');
  }

  const safeTitle = escapeHtmlText(params.title.trim() || 'Keel Artifact');
  const bg = params.isLightTheme ? '#FFFFFF' : '#14141A';

  let innerDoc: string;
  let sandboxAttr: string;
  if (params.format === 'svg') {
    const svgDoc = buildSandboxedSvgDoc(params.source, params.isLightTheme, params.title);
    if (!svgDoc) {
      throw new Error('仅支持有效的 SVG 内容');
    }
    innerDoc = svgDoc;
    sandboxAttr = '';
  } else {
    innerDoc = buildSandboxedHtmlDoc(params.source, params.isLightTheme, params.title);
    sandboxAttr = 'allow-scripts';
  }

  const escapedSrcDoc = escapeHtmlText(innerDoc);
  return [
    '<!doctype html>',
    '<html lang="zh-CN">',
    '<head>',
    '<meta charset="utf-8" />',
    '<meta name="viewport" content="width=device-width, initial-scale=1" />',
    '<meta name="referrer" content="no-referrer" />',
    `<title>${safeTitle}</title>`,
    `<style>html,body{margin:0;padding:0;width:100%;height:100%;overflow:hidden;background:${bg}}iframe{position:fixed;inset:0;width:100%;height:100%;border:0;display:block;background:${bg}}</style>`,
    '</head>',
    '<body>',
    `<iframe title="${safeTitle}" sandbox="${sandboxAttr}" referrerpolicy="no-referrer" srcdoc="${escapedSrcDoc}"></iframe>`,
    '</body>',
    '</html>',
  ].join('\n');
}

export const ARTIFACT_DESKTOP_BASE_WIDTH = 1280;
export const ARTIFACT_MOBILE_BASE_WIDTH = 390;
export const ARTIFACT_MAX_INTRINSIC_WIDTH = 2560;
export const ARTIFACT_MIN_SCALE = 0.25;
export const ARTIFACT_SNAP_TO_ONE_THRESHOLD = 0.995;

const ARTIFACT_MIN_INTRINSIC_WIDTH = 320;
const ARTIFACT_MOBILE_STAGE_PADDING_PX = 32;
const BRIDGE_NONCE_RE = /^[a-zA-Z0-9_-]{8,64}$/;
const SVG_PIXEL_WIDTH_RE = /^\+?(\d+(?:\.\d+)?|\.\d+)(?:px)?$/i;

export type ArtifactScaleMode = 'fit' | 'actual';
export type ArtifactViewportDevice = 'desktop' | 'mobile';

export interface ArtifactViewportScaleInput {
  containerWidth: number;
  containerHeight: number;
  scaleMode: ArtifactScaleMode;
  device: ArtifactViewportDevice;
  /**
   * Target logical design width in CSS pixels:
   * - HTML previews start at 1280 and latch monotonically in [1280, 2560] from sandbox metrics;
   * - SVGs without viewBox use their explicit pixel width clamped to [320, 2560] (or 1280);
   * - SVGs with viewBox pass null to stay on crisp 1:1 native vector scaling.
   */
  intrinsicWidth: number | null;
}

export interface ArtifactViewportScaleResult {
  scale: number;
  scalePercent: number;
  isScaled: boolean;
  logicalWidthPx: number | null;
  logicalHeightPx: number | null;
  needsHorizontalScrollFallback: boolean;
}

export type ArtifactStageBridgeEvent =
  | { type: 'metrics'; scrollWidth: number }
  | { type: 'escape' };

const UNSCALED_VIEWPORT_RESULT: ArtifactViewportScaleResult = {
  scale: 1,
  scalePercent: 100,
  isScaled: false,
  logicalWidthPx: null,
  logicalHeightPx: null,
  needsHorizontalScrollFallback: false,
};

/**
 * Computes reverse-height-compensated proportional viewport scaling so wide desktop
 * artifacts fit narrow right-stage panes with zero horizontal clipping, zero bottom
 * dead space, and intact native scrolling (`sticky`, `fixed`, `100vh`).
 */
export function computeArtifactViewportScale(
  input: ArtifactViewportScaleInput,
): ArtifactViewportScaleResult {
  const { containerWidth, containerHeight, scaleMode, device, intrinsicWidth } = input;

  if (
    !Number.isFinite(containerWidth) ||
    !Number.isFinite(containerHeight) ||
    containerWidth <= 0 ||
    containerHeight <= 0
  ) {
    return { ...UNSCALED_VIEWPORT_RESULT };
  }

  if (device === 'mobile') {
    const availWidth = Math.max(1, containerWidth - ARTIFACT_MOBILE_STAGE_PADDING_PX);
    const availHeight = Math.max(360, containerHeight - ARTIFACT_MOBILE_STAGE_PADDING_PX);

    if (scaleMode === 'actual' || availWidth >= ARTIFACT_MOBILE_BASE_WIDTH) {
      return {
        scale: 1,
        scalePercent: 100,
        isScaled: false,
        logicalWidthPx: ARTIFACT_MOBILE_BASE_WIDTH,
        logicalHeightPx: null,
        needsHorizontalScrollFallback: availWidth < ARTIFACT_MOBILE_BASE_WIDTH,
      };
    }

    const rawScale = availWidth / ARTIFACT_MOBILE_BASE_WIDTH;
    const scale = Math.max(ARTIFACT_MIN_SCALE, rawScale);
    return {
      scale,
      scalePercent: Math.round(scale * 100),
      isScaled: true,
      logicalWidthPx: ARTIFACT_MOBILE_BASE_WIDTH,
      logicalHeightPx: Math.ceil(availHeight / scale),
      needsHorizontalScrollFallback: rawScale < ARTIFACT_MIN_SCALE,
    };
  }

  if (scaleMode === 'actual' || intrinsicWidth === null) {
    return { ...UNSCALED_VIEWPORT_RESULT };
  }

  const safeIntrinsic = Number.isFinite(intrinsicWidth)
    ? intrinsicWidth
    : ARTIFACT_DESKTOP_BASE_WIDTH;
  const targetWidth = Math.min(
    ARTIFACT_MAX_INTRINSIC_WIDTH,
    Math.max(ARTIFACT_MIN_INTRINSIC_WIDTH, Math.ceil(safeIntrinsic)),
  );

  const rawScale = containerWidth / targetWidth;
  if (containerWidth >= targetWidth || rawScale >= ARTIFACT_SNAP_TO_ONE_THRESHOLD) {
    return { ...UNSCALED_VIEWPORT_RESULT };
  }

  const scale = Math.max(ARTIFACT_MIN_SCALE, rawScale);
  const needsHorizontalScrollFallback = rawScale < ARTIFACT_MIN_SCALE;
  const logicalWidthPx = needsHorizontalScrollFallback
    ? targetWidth
    : Math.round(containerWidth / scale);
  const logicalHeightPx = Math.ceil(containerHeight / scale);

  return {
    scale,
    scalePercent: Math.round(scale * 100),
    isScaled: true,
    logicalWidthPx,
    logicalHeightPx,
    needsHorizontalScrollFallback,
  };
}

/**
 * Linear-time O(n) root `<svg>` attribute scanner:
 * - Returns `null` when root `<svg>` declares a non-empty `viewBox` (native vector scaling);
 * - Otherwise parses a positive finite pixel `width` clamped to `[320, 2560]`, falling back to `1280`;
 * - Returns `null` if `source` is not a valid SVG document.
 */
export function detectSvgIntrinsicWidth(source: string): number | null {
  const svgMarkup = extractSvgMarkup(source);
  if (!svgMarkup) return null;

  const openTag = scanTagEnd(svgMarkup, 0);
  if (!openTag) return null;

  const attrsEnd = openTag.endIndex - (openTag.selfClosing ? 2 : 1);
  let i = 4; // skip "<svg"
  let hasViewBox = false;
  let widthAttr: string | null = null;

  while (i < attrsEnd) {
    i = skipAsciiWhitespace(svgMarkup, i);
    if (i >= attrsEnd) break;

    const nameStart = i;
    while (i < attrsEnd) {
      const ch = svgMarkup.charCodeAt(i);
      if (isAsciiWhitespaceCode(ch) || ch === 0x3d /* '=' */ || ch === 0x2f /* '/' */) {
        break;
      }
      i += 1;
    }

    if (i === nameStart) {
      i += 1;
      continue;
    }

    const attrName = svgMarkup.slice(nameStart, i).toLowerCase();
    i = skipAsciiWhitespace(svgMarkup, i);

    let attrValue = '';
    if (i < attrsEnd && svgMarkup.charCodeAt(i) === 0x3d /* '=' */) {
      i = skipAsciiWhitespace(svgMarkup, i + 1);
      if (i < attrsEnd) {
        const quote = svgMarkup.charCodeAt(i);
        if (quote === 0x22 /* '"' */ || quote === 0x27 /* '\'' */) {
          const valStart = i + 1;
          const valEnd = svgMarkup.indexOf(String.fromCharCode(quote), valStart);
          if (valEnd >= 0 && valEnd < attrsEnd) {
            attrValue = svgMarkup.slice(valStart, valEnd);
            i = valEnd + 1;
          } else {
            attrValue = svgMarkup.slice(valStart, attrsEnd);
            i = attrsEnd;
          }
        } else {
          const valStart = i;
          while (i < attrsEnd) {
            const ch = svgMarkup.charCodeAt(i);
            if (isAsciiWhitespaceCode(ch) || ch === 0x2f /* '/' */) break;
            i += 1;
          }
          attrValue = svgMarkup.slice(valStart, i);
        }
      }
    }

    if (attrName === 'viewbox' && attrValue.trim().length > 0) {
      hasViewBox = true;
    } else if (attrName === 'width' && widthAttr === null) {
      widthAttr = attrValue.trim();
    }
  }

  if (hasViewBox) return null;

  if (widthAttr) {
    const match = SVG_PIXEL_WIDTH_RE.exec(widthAttr);
    if (match) {
      const parsed = Number(match[1]);
      if (Number.isFinite(parsed) && parsed > 0) {
        return Math.min(
          ARTIFACT_MAX_INTRINSIC_WIDTH,
          Math.max(ARTIFACT_MIN_INTRINSIC_WIDTH, Math.ceil(parsed)),
        );
      }
    }
  }

  return ARTIFACT_DESKTOP_BASE_WIDTH;
}

function isSafeTrailingAfterBodyClose(source: string, tailStart: number): boolean {
  let i = tailStart;
  let seenHtmlClose = false;

  while (i < source.length) {
    i = skipAsciiWhitespace(source, i);
    if (i >= source.length) return true;

    if (source.startsWith('<!--', i)) {
      const commentEnd = source.indexOf('-->', i + 4);
      if (commentEnd < 0) return false;
      i = commentEnd + 3;
      continue;
    }

    if (!seenHtmlClose && startsWithAsciiIgnoreCase(source, i, '</html')) {
      let j = i + 6;
      if (j < source.length) {
        const next = source.charCodeAt(j);
        if (next === 0x3e /* '>' */ || isAsciiWhitespaceCode(next)) {
          j = skipAsciiWhitespace(source, j);
          if (j < source.length && source.charCodeAt(j) === 0x3e /* '>' */) {
            seenHtmlClose = true;
            i = j + 1;
            continue;
          }
        }
      }
      return false;
    }

    return false;
  }

  return true;
}

function findSafeBodyCloseInsertOffset(htmlDoc: string): number {
  let searchFrom = htmlDoc.length - 1;
  while (searchFrom >= 0) {
    const lt = htmlDoc.lastIndexOf('<', searchFrom);
    if (lt < 0) return -1;
    if (startsWithAsciiIgnoreCase(htmlDoc, lt, '</body')) {
      let j = lt + 6;
      if (j < htmlDoc.length) {
        const next = htmlDoc.charCodeAt(j);
        if (next === 0x3e /* '>' */ || isAsciiWhitespaceCode(next)) {
          j = skipAsciiWhitespace(htmlDoc, j);
          if (j < htmlDoc.length && htmlDoc.charCodeAt(j) === 0x3e /* '>' */) {
            const closeEnd = j + 1;
            if (isSafeTrailingAfterBodyClose(htmlDoc, closeEnd)) {
              return lt;
            }
            return -1;
          }
        }
      }
    }
    searchFrom = lt - 1;
  }
  return -1;
}

/**
 * Injects a minimal read-only bridge script into an HTML `srcDoc` strictly for in-app
 * sandboxed (`sandbox="allow-scripts"`) preview iframes:
 * - Measures document `scrollWidth` (plus explicit numeric `<meta name="viewport" content="width=...">`)
 *   via rAF-throttled `ResizeObserver`, posting metrics to parent with `bridgeNonce`;
 * - Forwards non-prevented, non-IME `Escape` keydown events (respecting 280ms post-composition latch)
 *   to parent so fullscreen exits smoothly even when focus is inside the sandboxed iframe.
 *
 * Never called on exported files or external browser shells (`buildSandboxedHtmlDoc` stays untouched).
 */
export function injectArtifactStageBridge(htmlDoc: string, bridgeNonce: string): string {
  if (!BRIDGE_NONCE_RE.test(bridgeNonce)) {
    throw new Error('Invalid artifact stage bridge nonce');
  }

  const bridgeTag =
    `<script data-keel-artifact-bridge="1">(function(){` +
    `var N="${bridgeNonce}",lastW=0,lastCw=0,raf=0,comp=false,lastCompEnd=0;` +
    `function now(){return window.performance&&window.performance.now?window.performance.now():Date.now();}` +
    `function metaWidth(){var maxW=0;try{var ms=document.querySelectorAll('meta[name]');for(var i=0;i<ms.length;i++){if((ms[i].getAttribute('name')||'').toLowerCase()!=='viewport')continue;var c=ms[i].getAttribute('content')||'';var m=/(?:^|[,\\s;])width\\s*=\\s*(\\d+(?:\\.\\d+)?)(?:\\s*px)?(?=$|[,\\s;])/i.exec(c);if(m){var v=Math.ceil(parseFloat(m[1]));if(isFinite(v)&&v>maxW)maxW=v;}}}catch(_){}return maxW;}` +
    `function measure(){var de=document.documentElement,bd=document.body;var cw=de?de.clientWidth:(window.innerWidth||0);var sw=Math.max(de?de.scrollWidth:0,bd?bd.scrollWidth:0);var overflowW=(cw>0&&sw>cw+1)?sw:0;return Math.max(overflowW,metaWidth());}` +
    `function postMetrics(){raf=0;try{var de=document.documentElement;var cw=de?de.clientWidth:(window.innerWidth||0);if(Math.abs(cw-lastCw)>=2){lastCw=cw;lastW=0;}var w=measure();if(!isFinite(w)||w<=0||Math.abs(w-lastW)<2)return;lastW=w;if(window.parent&&window.parent!==window){window.parent.postMessage({type:'keel:artifact-metrics',nonce:N,scrollWidth:w},'*');}}catch(_){}}` +
    `function sched(){if(raf)return;if(window.requestAnimationFrame){raf=window.requestAnimationFrame(postMetrics);}else{postMetrics();}}` +
    `sched();` +
    `if(document.readyState==='loading'){document.addEventListener('DOMContentLoaded',sched,{once:true});}` +
    `window.addEventListener('load',sched,{once:true});` +
    `var ro=null;if(typeof ResizeObserver==='function'&&document.documentElement){try{ro=new ResizeObserver(sched);ro.observe(document.documentElement);}catch(_){ro=null;}}` +
    `window.addEventListener('pagehide',function(){if(raf&&window.cancelAnimationFrame){window.cancelAnimationFrame(raf);raf=0;}if(ro){try{ro.disconnect();}catch(_){}}},{once:true});` +
    `window.addEventListener('compositionstart',function(){comp=true;},true);` +
    `window.addEventListener('compositionupdate',function(){comp=true;},true);` +
    `window.addEventListener('compositionend',function(){comp=false;lastCompEnd=now();},true);` +
    `window.addEventListener('beforeinput',function(e){if(!e)return;if(e.inputType==='insertCompositionText'){comp=true;}else if(e.inputType==='insertFromComposition'){comp=false;lastCompEnd=now();}},true);` +
    `window.addEventListener('blur',function(){comp=false;},true);` +
    `window.addEventListener('keydown',function(e){if(!e||e.key!=='Escape'||e.defaultPrevented)return;if(comp||e.isComposing||e.keyCode===229||e.which===229||e.key==='Process')return;if(lastCompEnd>0&&now()-lastCompEnd<280)return;try{if(window.parent&&window.parent!==window){window.parent.postMessage({type:'keel:artifact-escape',nonce:N},'*');}}catch(_){}},false);` +
    `})();</script>`;

  const insertAt = findSafeBodyCloseInsertOffset(htmlDoc);
  if (insertAt >= 0) {
    return `${htmlDoc.slice(0, insertAt)}${bridgeTag}${htmlDoc.slice(insertAt)}`;
  }
  return `${htmlDoc}${bridgeTag}`;
}

/**
 * Strictly validates and clamps bridge `postMessage` payloads from sandboxed preview iframes.
 * Rejects mismatched nonces, non-finite/non-positive numbers, and unknown message types.
 */
export function parseArtifactStageBridgeMessage(
  data: unknown,
  expectedNonce: string,
): ArtifactStageBridgeEvent | null {
  if (!expectedNonce || !BRIDGE_NONCE_RE.test(expectedNonce)) return null;
  if (!data || typeof data !== 'object') return null;

  const payload = data as Record<string, unknown>;
  if (payload.nonce !== expectedNonce) return null;

  if (payload.type === 'keel:artifact-escape') {
    return { type: 'escape' };
  }

  if (payload.type === 'keel:artifact-metrics') {
    const raw = payload.scrollWidth;
    if (typeof raw !== 'number' || !Number.isFinite(raw) || raw <= 0) {
      return null;
    }
    const clamped = Math.min(
      ARTIFACT_MAX_INTRINSIC_WIDTH,
      Math.max(ARTIFACT_DESKTOP_BASE_WIDTH, Math.ceil(raw)),
    );
    return { type: 'metrics', scrollWidth: clamped };
  }

  return null;
}

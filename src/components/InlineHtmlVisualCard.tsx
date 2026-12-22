import React, { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import {
  AppWindow,
  Check,
  Code,
  Copy,
  Eye,
  Maximize,
  RotateCw,
  TriangleAlert,
  X,
} from 'kubai-icons-react/line';
import type { ThemeId } from '../types/ipc';
import { DialogShell } from './motion/Overlays';
import '../styles/orca-chat-craft.css';

export type VisualThemeKind = 'light' | 'dark' | ThemeId;

export interface InlineHtmlVisualCardProps {
  /** Raw HTML/CSS/inline-JS source to render inside the sandboxed visual frame */
  html: string;
  /** Optional display title; automatically inferred from <title>/<!-- title: -->/<h1> if omitted */
  title?: string;
  /** Optional Markdown fence language tag (e.g. keel-visual, html-visual) */
  lang?: string;
  /** Optional explicit theme ('light' | 'dark' | ThemeId); auto-follows <html data-theme> when omitted */
  theme?: VisualThemeKind;
  /** True while the parent message is still streaming; defers iframe script execution cleanly */
  streaming?: boolean;
  /** Optional initial frame height in pixels (clamped to 120..720, default 240) */
  initialHeight?: number;
  /** Optional callback fired whenever the sandboxed visual reports a runtime JS error */
  onVisualError?: (message: string) => void;
  className?: string;
}

const MIN_VISUAL_HEIGHT = 120;
const MAX_VISUAL_HEIGHT = 720;
const DEFAULT_VISUAL_HEIGHT = 240;
const MAX_RECORDED_ERRORS = 12;

const INLINE_VISUAL_LANGUAGES = new Set([
  'keel-visual',
  'html-visual',
  'interactive-html',
  'visual-html',
]);

const HARD_VISUAL_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:;";

interface VisualPalette {
  themeId: ThemeId;
  colorScheme: 'light' | 'dark';
  surfaceCanvas: string;
  surfacePanel: string;
  surfaceElevated: string;
  surfaceRecessed: string;
  inkPrimary: string;
  inkSecondary: string;
  inkMuted: string;
  onInk: string;
  lineSoft: string;
  lineMid: string;
  lineStrong: string;
  hover: string;
  selected: string;
  accentSignal: string;
  accentBg: string;
  accentBorder: string;
  ok: string;
  okInk: string;
  okBg: string;
  okBorder: string;
  warn: string;
  warnInk: string;
  warnBg: string;
  warnBorder: string;
  danger: string;
  dangerInk: string;
  dangerBg: string;
  dangerBorder: string;
}

const VISUAL_PALETTES: Record<ThemeId, VisualPalette> = {
  geist: {
    themeId: 'geist',
    colorScheme: 'light',
    surfaceCanvas: '#F5F6F8',
    surfacePanel: '#FFFFFF',
    surfaceElevated: '#FFFFFF',
    surfaceRecessed: '#F3F4F6',
    inkPrimary: '#111318',
    inkSecondary: '#4B5162',
    inkMuted: '#767D8E',
    onInk: '#FFFFFF',
    lineSoft: 'rgba(17, 24, 39, 0.07)',
    lineMid: 'rgba(17, 24, 39, 0.115)',
    lineStrong: 'rgba(17, 24, 39, 0.22)',
    hover: 'rgba(17, 24, 39, 0.042)',
    selected: 'rgba(17, 24, 39, 0.068)',
    accentSignal: '#2563EB',
    accentBg: 'rgba(37, 99, 235, 0.08)',
    accentBorder: 'rgba(37, 99, 235, 0.24)',
    ok: '#16A34A',
    okInk: '#15803D',
    okBg: 'rgba(22, 163, 74, 0.09)',
    okBorder: 'rgba(22, 163, 74, 0.24)',
    warn: '#D97706',
    warnInk: '#B45309',
    warnBg: 'rgba(217, 119, 6, 0.09)',
    warnBorder: 'rgba(217, 119, 6, 0.26)',
    danger: '#DC2626',
    dangerInk: '#B91C1C',
    dangerBg: 'rgba(220, 38, 38, 0.08)',
    dangerBorder: 'rgba(220, 38, 38, 0.24)',
  },
  linear: {
    themeId: 'linear',
    colorScheme: 'dark',
    surfaceCanvas: '#0E0F12',
    surfacePanel: '#141519',
    surfaceElevated: '#1C1E24',
    surfaceRecessed: '#191B20',
    inkPrimary: '#F2F3F5',
    inkSecondary: '#A6ACBA',
    inkMuted: '#767C8B',
    onInk: '#0D0E11',
    lineSoft: 'rgba(255, 255, 255, 0.068)',
    lineMid: 'rgba(255, 255, 255, 0.115)',
    lineStrong: 'rgba(255, 255, 255, 0.22)',
    hover: 'rgba(255, 255, 255, 0.05)',
    selected: 'rgba(255, 255, 255, 0.082)',
    accentSignal: '#5E8BFF',
    accentBg: 'rgba(94, 139, 255, 0.13)',
    accentBorder: 'rgba(94, 139, 255, 0.30)',
    ok: '#34D399',
    okInk: '#6EE7B7',
    okBg: 'rgba(52, 211, 153, 0.12)',
    okBorder: 'rgba(52, 211, 153, 0.26)',
    warn: '#F59E0B',
    warnInk: '#FCD34D',
    warnBg: 'rgba(245, 158, 11, 0.12)',
    warnBorder: 'rgba(245, 158, 11, 0.28)',
    danger: '#F87171',
    dangerInk: '#FCA5A5',
    dangerBg: 'rgba(248, 113, 113, 0.12)',
    dangerBorder: 'rgba(248, 113, 113, 0.28)',
  },
  vesper: {
    themeId: 'vesper',
    colorScheme: 'dark',
    surfaceCanvas: '#100F0E',
    surfacePanel: '#161514',
    surfaceElevated: '#201E1C',
    surfaceRecessed: '#1B1A18',
    inkPrimary: '#F0ECE6',
    inkSecondary: '#ABA49C',
    inkMuted: '#7F7972',
    onInk: '#0E0D0C',
    lineSoft: 'rgba(255, 245, 235, 0.07)',
    lineMid: 'rgba(255, 245, 235, 0.12)',
    lineStrong: 'rgba(255, 245, 235, 0.22)',
    hover: 'rgba(255, 245, 235, 0.05)',
    selected: 'rgba(255, 245, 235, 0.085)',
    accentSignal: '#F3B178',
    accentBg: 'rgba(243, 177, 120, 0.12)',
    accentBorder: 'rgba(243, 177, 120, 0.30)',
    ok: '#59C99B',
    okInk: '#8CE5BE',
    okBg: 'rgba(89, 201, 155, 0.12)',
    okBorder: 'rgba(89, 201, 155, 0.26)',
    warn: '#FFC799',
    warnInk: '#FFD8B6',
    warnBg: 'rgba(255, 199, 153, 0.12)',
    warnBorder: 'rgba(255, 199, 153, 0.28)',
    danger: '#F07178',
    dangerInk: '#FFA4AA',
    dangerBg: 'rgba(240, 113, 120, 0.12)',
    dangerBorder: 'rgba(240, 113, 120, 0.28)',
  },
  flexoki: {
    themeId: 'flexoki',
    colorScheme: 'dark',
    surfaceCanvas: '#100F0F',
    surfacePanel: '#171615',
    surfaceElevated: '#21201E',
    surfaceRecessed: '#1C1B19',
    inkPrimary: '#E0DFD6',
    inkSecondary: '#A2A096',
    inkMuted: '#7C7A74',
    onInk: '#100F0F',
    lineSoft: 'rgba(230, 228, 217, 0.075)',
    lineMid: 'rgba(230, 228, 217, 0.125)',
    lineStrong: 'rgba(230, 228, 217, 0.24)',
    hover: 'rgba(230, 228, 217, 0.05)',
    selected: 'rgba(230, 228, 217, 0.085)',
    accentSignal: '#43B8AD',
    accentBg: 'rgba(67, 184, 173, 0.13)',
    accentBorder: 'rgba(67, 184, 173, 0.30)',
    ok: '#879A39',
    okInk: '#AFC45E',
    okBg: 'rgba(135, 154, 57, 0.13)',
    okBorder: 'rgba(135, 154, 57, 0.28)',
    warn: '#D0A215',
    warnInk: '#E5BC4A',
    warnBg: 'rgba(208, 162, 21, 0.13)',
    warnBorder: 'rgba(208, 162, 21, 0.28)',
    danger: '#D14D41',
    dangerInk: '#EB8178',
    dangerBg: 'rgba(209, 77, 65, 0.13)',
    dangerBorder: 'rgba(209, 77, 65, 0.28)',
  },
};

function resolvePalette(themeKind: VisualThemeKind): VisualPalette {
  if (themeKind === 'light') return VISUAL_PALETTES.geist;
  if (themeKind === 'dark') return VISUAL_PALETTES.linear;
  return VISUAL_PALETTES[themeKind] ?? VISUAL_PALETTES.geist;
}

function clampVisualHeight(raw: number): number {
  if (!Number.isFinite(raw)) return DEFAULT_VISUAL_HEIGHT;
  return Math.max(MIN_VISUAL_HEIGHT, Math.min(MAX_VISUAL_HEIGHT, Math.ceil(raw)));
}

function readDocumentTheme(): ThemeId {
  if (typeof document === 'undefined') return 'geist';
  const raw = document.documentElement.dataset.theme;
  if (raw === 'geist' || raw === 'linear' || raw === 'vesper' || raw === 'flexoki') {
    return raw;
  }
  return 'geist';
}

function useLiveDocumentTheme(explicitTheme?: VisualThemeKind): VisualThemeKind {
  const [docTheme, setDocTheme] = useState<ThemeId>(() => readDocumentTheme());

  useEffect(() => {
    if (explicitTheme || typeof document === 'undefined') return;
    setDocTheme(readDocumentTheme());
    const observer = new MutationObserver(() => {
      setDocTheme(readDocumentTheme());
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme'],
    });
    return () => observer.disconnect();
  }, [explicitTheme]);

  return explicitTheme ?? docTheme;
}

/**
 * Returns true when a fenced Markdown code block language requests an inline
 * sandboxed interactive HTML visual card.
 */
export function isInlineVisualLanguage(lang?: string | null): boolean {
  if (!lang) return false;
  const firstToken = lang.trim().toLowerCase().split(/\s+/)[0] ?? '';
  return INLINE_VISUAL_LANGUAGES.has(firstToken);
}

function stripUnsafeHeadDirectives(headHtml: string): string {
  return headHtml
    .replace(/<meta\b[^>]*http-equiv\s*=\s*["']?\s*(?:content-security-policy|refresh)\s*["']?[^>]*>/gi, '')
    .replace(/<base\b[^>]*>/gi, '');
}

function extractDocumentParts(rawHtml: string): { headExtra: string; bodyHtml: string } {
  const trimmed = rawHtml.trim();
  const hasFullHtml = /<html[\s>]/i.test(trimmed) || /<!doctype\s+html/i.test(trimmed);
  if (!hasFullHtml) {
    return { headExtra: '', bodyHtml: stripUnsafeHeadDirectives(rawHtml) };
  }

  const headMatch = trimmed.match(/<head\b[^>]*>([\s\S]*?)<\/head>/i);
  const bodyMatch = trimmed.match(/<body\b[^>]*>([\s\S]*?)<\/body>/i);

  const headExtra = headMatch ? stripUnsafeHeadDirectives(headMatch[1]) : '';
  if (bodyMatch) {
    return { headExtra, bodyHtml: bodyMatch[1] };
  }

  // Fallback when <!doctype>/<html> exists without explicit <body> tags
  const stripped = trimmed
    .replace(/<!doctype[^>]*>/i, '')
    .replace(/<\/?html\b[^>]*>/gi, '')
    .replace(/<head\b[^>]*>[\s\S]*?<\/head>/gi, '');
  return { headExtra, bodyHtml: stripUnsafeHeadDirectives(stripped) };
}

function inferVisualTitle(rawHtml: string, explicitTitle?: string): string {
  if (explicitTitle && explicitTitle.trim()) return explicitTitle.trim();

  const commentTitle = rawHtml.match(/<!--\s*title\s*:\s*([^-\n][^>]*?)\s*-->/i);
  if (commentTitle?.[1]?.trim()) return commentTitle[1].trim().slice(0, 48);

  const titleTag = rawHtml.match(/<title\b[^>]*>([\s\S]*?)<\/title>/i);
  if (titleTag?.[1]) {
    const clean = titleTag[1].replace(/\s+/g, ' ').trim();
    if (clean) return clean.slice(0, 48);
  }

  const headingTag = rawHtml.match(/<h[12]\b[^>]*>([\s\S]*?)<\/h[12]>/i);
  if (headingTag?.[1]) {
    const clean = headingTag[1].replace(/<[^>]+>/g, '').replace(/\s+/g, ' ').trim();
    if (clean) return clean.slice(0, 48);
  }

  return '交互式视图';
}

/**
 * Wraps arbitrary user/agent HTML inside a strict offline-sandboxed HTML document:
 * - Hard CSP blocking external network requests / exfiltration
 * - Native Keel CSS custom properties synchronized to the active light/dark theme
 * - ResizeObserver + window.onerror / unhandledrejection bridge posting validated
 *   `keel-visual-resize` and `keel-visual-error` messages to `window.parent`
 */
export function buildSandboxedVisualSrcDoc(
  rawHtml: string,
  themeKind: VisualThemeKind,
  instanceId: string,
): string {
  const palette = resolvePalette(themeKind);
  const { headExtra, bodyHtml } = extractDocumentParts(rawHtml);
  const safeInstanceIdLiteral = JSON.stringify(String(instanceId)).replace(/</g, '\\u003c');

  const injectedStyles = `
    :root {
      color-scheme: ${palette.colorScheme};
      --font-sans: "Geist", -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", "Hiragino Sans GB", "Segoe UI", system-ui, sans-serif;
      --font-mono: "JetBrains Mono", "SF Mono", "Menlo", ui-monospace, monospace;
      --surface-canvas: ${palette.surfaceCanvas};
      --surface-panel: ${palette.surfacePanel};
      --surface-elevated: ${palette.surfaceElevated};
      --surface-recessed: ${palette.surfaceRecessed};
      --ink-primary: ${palette.inkPrimary};
      --ink-secondary: ${palette.inkSecondary};
      --ink-muted: ${palette.inkMuted};
      --on-ink: ${palette.onInk};
      --line-soft: ${palette.lineSoft};
      --line-mid: ${palette.lineMid};
      --line-strong: ${palette.lineStrong};
      --hover: ${palette.hover};
      --selected: ${palette.selected};
      --accent-signal: ${palette.accentSignal};
      --accent-ink: ${palette.accentSignal};
      --accent-bg: ${palette.accentBg};
      --accent-border: ${palette.accentBorder};
      --ok: ${palette.ok};
      --ok-ink: ${palette.okInk};
      --ok-bg: ${palette.okBg};
      --ok-border: ${palette.okBorder};
      --warn: ${palette.warn};
      --warn-ink: ${palette.warnInk};
      --warn-bg: ${palette.warnBg};
      --warn-border: ${palette.warnBorder};
      --danger: ${palette.danger};
      --danger-ink: ${palette.dangerInk};
      --danger-bg: ${palette.dangerBg};
      --danger-border: ${palette.dangerBorder};
      --r-panel: 10px;
      --r-surface: 12px;
      --r-ctl: 8px;
      --r-sm: 6px;
      --r-pill: 999px;
      --bg: var(--surface-panel);
      --bg-muted: var(--surface-recessed);
      --text: var(--ink-primary);
      --text-secondary: var(--ink-secondary);
      --text-muted: var(--ink-muted);
      --border: var(--line-mid);
      --accent: var(--accent-signal);
    }
    *, *::before, *::after { box-sizing: border-box; }
    html {
      margin: 0;
      padding: 0;
      height: auto;
      background: var(--surface-panel);
      color: var(--ink-primary);
      font-family: var(--font-sans);
      font-size: 13.5px;
      line-height: 1.55;
      -webkit-font-smoothing: antialiased;
    }
    body {
      margin: 0;
      padding: 16px;
      min-height: 0;
      height: auto;
      background: var(--surface-panel);
      color: var(--ink-primary);
      font-family: var(--font-sans);
      overflow-x: auto;
    }
    #__keel_visual_root__ {
      display: flow-root;
      width: 100%;
      min-width: 0;
    }
    table {
      width: 100%;
      border-collapse: collapse;
      font-variant-numeric: tabular-nums;
    }
    th, td {
      border-bottom: 1px solid var(--line-soft);
      padding: 7px 10px;
      text-align: left;
    }
    th {
      font-size: 12px;
      font-weight: 600;
      color: var(--ink-secondary);
      background: var(--surface-recessed);
    }
    button, input, select, textarea {
      font-family: inherit;
      color: inherit;
    }
    button {
      background: var(--surface-recessed);
      border: 1px solid var(--line-mid);
      border-radius: var(--r-sm);
      padding: 5px 10px;
      cursor: pointer;
    }
    button:hover {
      background: var(--hover);
      border-color: var(--line-strong);
    }
    code, pre {
      font-family: var(--font-mono);
    }
  `.trim();

  const bridgeScript = `
(function () {
  var INSTANCE_ID = ${safeInstanceIdLiteral};
  var lastHeight = -1;
  var rafId = 0;
  var lastErrKey = '';
  var lastErrAt = 0;

  function post(payload) {
    try {
      window.parent.postMessage(payload, '*');
    } catch (_) {
      // Ignore postMessage failures when detached
    }
  }

  function reportError(rawMsg) {
    var msg = String(rawMsg || '未知脚本错误').trim() || '未知脚本错误';
    var now = Date.now();
    if (msg === lastErrKey && now - lastErrAt < 250) return;
    lastErrKey = msg;
    lastErrAt = now;
    post({ type: 'keel-visual-error', id: INSTANCE_ID, message: msg });
  }

  window.onerror = function (message, _source, lineno, colno, error) {
    var base = (error && error.message) ? error.message : String(message || '脚本执行异常');
    var loc = lineno ? ' (L' + lineno + (colno ? ':' + colno : '') + ')' : '';
    reportError(base + loc);
    return false;
  };

  window.addEventListener('error', function (event) {
    if (!event) return;
    var base = (event.error && event.error.message) || event.message;
    if (!base) return;
    var loc = event.lineno ? ' (L' + event.lineno + (event.colno ? ':' + event.colno : '') + ')' : '';
    reportError(base + loc);
  });

  window.addEventListener('unhandledrejection', function (event) {
    var reason = event ? event.reason : null;
    var msg = reason instanceof Error
      ? reason.message
      : (typeof reason === 'string' ? reason : '未处理的 Promise 异常');
    reportError(msg);
  });

  function measureHeight() {
    var root = document.getElementById('__keel_visual_root__');
    var body = document.body;
    if (!body) return;
    var bodyStyle = window.getComputedStyle(body);
    var padTop = parseFloat(bodyStyle.paddingTop) || 0;
    var padBottom = parseFloat(bodyStyle.paddingBottom) || 0;
    var contentHeight = root
      ? Math.max(root.getBoundingClientRect().height, root.scrollHeight, root.offsetHeight)
      : Math.max(body.scrollHeight, body.offsetHeight);
    var total = Math.ceil(contentHeight + padTop + padBottom);
    if (!Number.isFinite(total) || total <= 0) return;
    if (lastHeight >= 0 && Math.abs(total - lastHeight) < 2) return;
    lastHeight = total;
    post({ type: 'keel-visual-resize', id: INSTANCE_ID, height: total });
  }

  function scheduleMeasure() {
    if (rafId) cancelAnimationFrame(rafId);
    rafId = requestAnimationFrame(function () {
      rafId = 0;
      measureHeight();
    });
  }

  function startObservers() {
    scheduleMeasure();
    var root = document.getElementById('__keel_visual_root__') || document.body;
    if (typeof ResizeObserver === 'function' && root) {
      var ro = new ResizeObserver(scheduleMeasure);
      ro.observe(root);
    }
    if (typeof MutationObserver === 'function' && root) {
      var mo = new MutationObserver(scheduleMeasure);
      mo.observe(root, { childList: true, subtree: true, attributes: true, characterData: true });
    }
    window.addEventListener('load', scheduleMeasure);
    setTimeout(scheduleMeasure, 80);
    setTimeout(scheduleMeasure, 260);
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', startObservers, { once: true });
  } else {
    startObservers();
  }
})();
`.trim();

  return [
    '<!DOCTYPE html>',
    `<html lang="zh-CN" data-theme="${palette.themeId}">`,
    '<head>',
    '<meta charset="utf-8" />',
    '<meta name="viewport" content="width=device-width, initial-scale=1" />',
    '<meta name="referrer" content="no-referrer" />',
    `<meta http-equiv="Content-Security-Policy" content="${HARD_VISUAL_CSP}" />`,
    `<style data-keel-visual-tokens="true">${injectedStyles}</style>`,
    `<script data-keel-visual-bridge="true">${bridgeScript}</script>`,
    headExtra,
    '</head>',
    '<body>',
    `<div id="__keel_visual_root__">${bodyHtml}</div>`,
    '</body>',
    '</html>',
  ].join('\n');
}

interface VisualMessagePayload {
  type?: unknown;
  id?: unknown;
  height?: unknown;
  message?: unknown;
}

export const InlineHtmlVisualCard = React.memo(function InlineHtmlVisualCard({
  html,
  title,
  lang,
  theme,
  streaming = false,
  initialHeight = DEFAULT_VISUAL_HEIGHT,
  onVisualError,
  className,
}: InlineHtmlVisualCardProps) {
  const reactId = useId();
  const baseInstanceId = useMemo(
    () => `keel-visual-${reactId.replace(/[^a-zA-Z0-9_-]/g, '')}`,
    [reactId],
  );
  const resolvedTheme = useLiveDocumentTheme(theme);

  const [mode, setMode] = useState<'preview' | 'source'>('preview');
  const [modalOpen, setModalOpen] = useState(false);
  const [modalMode, setModalMode] = useState<'preview' | 'source'>('preview');
  const [frameHeight, setFrameHeight] = useState<number>(() => clampVisualHeight(initialHeight));
  const [copied, setCopied] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [runtimeErrors, setRuntimeErrors] = useState<string[]>([]);
  const [errorsExpanded, setErrorsExpanded] = useState(false);

  const inlineIframeRef = useRef<HTMLIFrameElement | null>(null);
  const modalIframeRef = useRef<HTMLIFrameElement | null>(null);
  const onVisualErrorRef = useRef(onVisualError);
  onVisualErrorRef.current = onVisualError;
  const copyTimerRef = useRef<number | null>(null);

  const inlineInstanceId = `${baseInstanceId}-inline-${reloadNonce}`;
  const modalInstanceId = `${baseInstanceId}-modal-${reloadNonce}`;

  const displayTitle = useMemo(() => inferVisualTitle(html, title), [html, title]);
  const lineCount = useMemo(
    () => (html ? html.replace(/\r\n?/g, '\n').split('\n').length : 0),
    [html],
  );

  const inlineSrcDoc = useMemo(
    () =>
      streaming ? '' : buildSandboxedVisualSrcDoc(html, resolvedTheme, inlineInstanceId),
    [html, resolvedTheme, inlineInstanceId, streaming],
  );

  const modalSrcDoc = useMemo(
    () =>
      modalOpen && !streaming
        ? buildSandboxedVisualSrcDoc(html, resolvedTheme, modalInstanceId)
        : '',
    [html, resolvedTheme, modalInstanceId, modalOpen, streaming],
  );

  // Clear stale runtime errors whenever source, theme, or manual reload changes
  useEffect(() => {
    setRuntimeErrors([]);
    setErrorsExpanded(false);
  }, [html, resolvedTheme, reloadNonce]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  // Strictly validate event.source and instanceId for both inline and fullscreen iframes
  useEffect(() => {
    const handleMessage = (event: MessageEvent<VisualMessagePayload>) => {
      const data = event.data;
      if (!data || typeof data !== 'object') return;

      const inlineWin = inlineIframeRef.current?.contentWindow ?? null;
      const modalWin = modalIframeRef.current?.contentWindow ?? null;

      const isFromInline =
        inlineWin !== null && event.source === inlineWin && data.id === inlineInstanceId;
      const isFromModal =
        modalWin !== null && event.source === modalWin && data.id === modalInstanceId;

      if (!isFromInline && !isFromModal) return;

      if (data.type === 'keel-visual-resize' && isFromInline) {
        if (typeof data.height === 'number' && Number.isFinite(data.height)) {
          setFrameHeight(clampVisualHeight(data.height));
        }
        return;
      }

      if (data.type === 'keel-visual-error' && typeof data.message === 'string') {
        const cleanMsg = data.message.trim();
        if (!cleanMsg) return;
        setRuntimeErrors((prev) => {
          if (prev[prev.length - 1] === cleanMsg) return prev;
          const next = [...prev, cleanMsg];
          return next.length > MAX_RECORDED_ERRORS
            ? next.slice(next.length - MAX_RECORDED_ERRORS)
            : next;
        });
        onVisualErrorRef.current?.(cleanMsg);
      }
    };

    window.addEventListener('message', handleMessage);
    return () => window.removeEventListener('message', handleMessage);
  }, [inlineInstanceId, modalInstanceId]);

  const handleCopySource = useCallback(() => {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(html).catch(() => {});
    }
    setCopied(true);
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => {
      setCopied(false);
      copyTimerRef.current = null;
    }, 1600);
  }, [html]);

  const handleReload = useCallback(() => {
    setReloadNonce((n) => n + 1);
  }, []);

  const handleOpenFullscreen = useCallback(() => {
    setModalMode(mode);
    setModalOpen(true);
  }, [mode]);

  const hasErrors = runtimeErrors.length > 0;

  return (
    <>
      <section
        className={`ihv-card ${hasErrors ? 'has-error' : ''} ${className ?? ''}`.trim()}
        aria-label={`交互视图：${displayTitle}`}
        data-visual-lang={lang || 'keel-visual'}
      >
        <header className="ihv-head">
          <div className="ihv-head-left">
            <span className="ihv-icon" aria-hidden="true">
              <AppWindow size={12} strokeWidth={1.65} trigger="none" />
            </span>
            <span className="ihv-title" title={displayTitle}>
              {displayTitle}
            </span>
            <span className="ihv-badge">交互视图</span>
            {hasErrors && (
              <button
                type="button"
                className="ihv-error-pill"
                onClick={() => setErrorsExpanded((v) => !v)}
                aria-expanded={errorsExpanded}
                title={runtimeErrors[runtimeErrors.length - 1]}
              >
                <TriangleAlert size={11} strokeWidth={1.8} trigger="none" />
                <span>
                  {runtimeErrors.length > 1
                    ? `脚本异常 (${runtimeErrors.length})`
                    : '脚本异常'}
                </span>
              </button>
            )}
          </div>

          <div className="ihv-head-right">
            <div className="ihv-seg" role="tablist" aria-label="视图模式">
              <button
                type="button"
                role="tab"
                aria-selected={mode === 'preview'}
                className={`ihv-seg-btn ${mode === 'preview' ? 'active' : ''}`}
                onClick={() => setMode('preview')}
              >
                <Eye size={11} strokeWidth={1.65} trigger="none" />
                <span>预览</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={mode === 'source'}
                className={`ihv-seg-btn ${mode === 'source' ? 'active' : ''}`}
                onClick={() => setMode('source')}
              >
                <Code size={11} strokeWidth={1.65} trigger="none" />
                <span>源码</span>
              </button>
            </div>

            {mode === 'preview' && !streaming && (
              <button
                type="button"
                className="ihv-act-btn icon-only"
                onClick={handleReload}
                title="重新渲染视图"
                aria-label="重新渲染视图"
              >
                <RotateCw size={12} strokeWidth={1.65} trigger="none" />
              </button>
            )}

            <button
              type="button"
              className={`ihv-act-btn ${copied ? 'copied' : ''}`}
              onClick={handleCopySource}
              title="复制源码"
              aria-label="复制源码"
            >
              {copied ? (
                <>
                  <Check size={12} strokeWidth={1.75} trigger="none" />
                  <span>已复制</span>
                </>
              ) : (
                <>
                  <Copy size={12} strokeWidth={1.6} trigger="none" />
                  <span>复制源码</span>
                </>
              )}
            </button>

            <button
              type="button"
              className="ihv-act-btn icon-only"
              onClick={handleOpenFullscreen}
              title="全屏展开"
              aria-label="全屏展开交互视图"
            >
              <Maximize size={12} strokeWidth={1.65} trigger="none" />
            </button>
          </div>
        </header>

        {hasErrors && errorsExpanded && (
          <div className="ihv-error-drawer" role="alert">
            <div className="ihv-error-drawer-head">
              <span>沙箱脚本运行异常（已隔离，不影响主界面）</span>
              <button
                type="button"
                className="ihv-act-btn"
                onClick={handleReload}
              >
                <RotateCw size={11} strokeWidth={1.7} trigger="none" />
                <span>重试</span>
              </button>
            </div>
            <ul className="ihv-error-list">
              {runtimeErrors.map((msg, idx) => (
                <li key={`${idx}-${msg}`} className="ihv-error-item">
                  {msg}
                </li>
              ))}
            </ul>
          </div>
        )}

        {mode === 'preview' ? (
          <div className="ihv-stage" data-no-history-swipe="true">
            {streaming ? (
              <div className="ihv-streaming-box">
                <span className="ihv-streaming-title">正在生成交互视图…</span>
                <span className="ihv-streaming-meta">
                  已接收 {lineCount} 行 · 完成后将在安全沙箱中自动渲染
                </span>
              </div>
            ) : (
              <iframe
                key={inlineInstanceId}
                ref={inlineIframeRef}
                className="ihv-iframe"
                title={displayTitle}
                sandbox="allow-scripts"
                srcDoc={inlineSrcDoc}
                style={{ height: `${frameHeight}px` }}
                referrerPolicy="no-referrer"
              />
            )}
          </div>
        ) : (
          <div className="ihv-source-wrap" data-no-history-swipe="true">
            <pre className="ihv-source-pre">
              <code>{html}</code>
            </pre>
          </div>
        )}
      </section>

      <DialogShell
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        width={980}
        ariaLabel={`全屏交互视图：${displayTitle}`}
        className="ihv-modal-card"
      >
        <div className="ihv-head">
          <div className="ihv-head-left">
            <span className="ihv-icon" aria-hidden="true">
              <AppWindow size={12} strokeWidth={1.65} trigger="none" />
            </span>
            <span className="ihv-title" title={displayTitle}>
              {displayTitle}
            </span>
            <span className="ihv-badge">交互视图</span>
            {hasErrors && (
              <span className="ihv-error-pill" title={runtimeErrors[runtimeErrors.length - 1]}>
                <TriangleAlert size={11} strokeWidth={1.8} trigger="none" />
                <span>
                  {runtimeErrors.length > 1
                    ? `脚本异常 (${runtimeErrors.length})`
                    : '脚本异常'}
                </span>
              </span>
            )}
          </div>

          <div className="ihv-head-right">
            <div className="ihv-seg" role="tablist" aria-label="全屏视图模式">
              <button
                type="button"
                role="tab"
                aria-selected={modalMode === 'preview'}
                className={`ihv-seg-btn ${modalMode === 'preview' ? 'active' : ''}`}
                onClick={() => setModalMode('preview')}
              >
                <Eye size={11} strokeWidth={1.65} trigger="none" />
                <span>预览</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={modalMode === 'source'}
                className={`ihv-seg-btn ${modalMode === 'source' ? 'active' : ''}`}
                onClick={() => setModalMode('source')}
              >
                <Code size={11} strokeWidth={1.65} trigger="none" />
                <span>源码</span>
              </button>
            </div>

            {modalMode === 'preview' && !streaming && (
              <button
                type="button"
                className="ihv-act-btn icon-only"
                onClick={handleReload}
                title="重新渲染视图"
                aria-label="重新渲染视图"
              >
                <RotateCw size={12} strokeWidth={1.65} trigger="none" />
              </button>
            )}

            <button
              type="button"
              className={`ihv-act-btn ${copied ? 'copied' : ''}`}
              onClick={handleCopySource}
              title="复制源码"
              aria-label="复制源码"
            >
              {copied ? (
                <>
                  <Check size={12} strokeWidth={1.75} trigger="none" />
                  <span>已复制</span>
                </>
              ) : (
                <>
                  <Copy size={12} strokeWidth={1.6} trigger="none" />
                  <span>复制源码</span>
                </>
              )}
            </button>

            <button
              type="button"
              className="ihv-act-btn icon-only"
              onClick={() => setModalOpen(false)}
              title="关闭全屏"
              aria-label="关闭全屏交互视图"
            >
              <X size={13} strokeWidth={1.7} trigger="none" />
            </button>
          </div>
        </div>

        {hasErrors && (
          <div className="ihv-error-drawer" role="alert">
            <div className="ihv-error-drawer-head">
              <span>沙箱脚本运行异常</span>
            </div>
            <ul className="ihv-error-list">
              {runtimeErrors.map((msg, idx) => (
                <li key={`m-${idx}-${msg}`} className="ihv-error-item">
                  {msg}
                </li>
              ))}
            </ul>
          </div>
        )}

        <div className="ihv-modal-stage" data-no-history-swipe="true">
          {modalMode === 'preview' ? (
            streaming ? (
              <div className="ihv-streaming-box">
                <span className="ihv-streaming-title">正在生成交互视图…</span>
                <span className="ihv-streaming-meta">已接收 {lineCount} 行</span>
              </div>
            ) : (
              <iframe
                key={modalInstanceId}
                ref={modalIframeRef}
                className="ihv-modal-iframe"
                title={`${displayTitle}（全屏）`}
                sandbox="allow-scripts"
                srcDoc={modalSrcDoc}
                referrerPolicy="no-referrer"
              />
            )
          ) : (
            <div className="ihv-modal-source">
              <pre className="ihv-source-pre">
                <code>{html}</code>
              </pre>
            </div>
          )}
        </div>
      </DialogShell>
    </>
  );
});

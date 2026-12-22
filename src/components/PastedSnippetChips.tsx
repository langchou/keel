import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlignLeft,
  Braces,
  Check,
  Code,
  Copy,
  CornerDownLeft,
  FileText,
  Terminal,
  Trash,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import { DialogShell } from './motion/Overlays';
import '../styles/orca-chat-craft.css';

export type PastedSnippetKind = 'code' | 'json' | 'log' | 'markdown' | 'text';

export interface PastedSnippetItem {
  id: string;
  /** 1-based sequence index displayed in chip label (e.g. 粘贴片段 #1) */
  index: number;
  /** Human-readable chip title (e.g. 粘贴片段 #1) */
  label: string;
  /** Raw pasted text (normalized to LF newlines) */
  content: string;
  /** Auto-detected snippet category */
  kind: PastedSnippetKind;
  /** Optional language tag hint for fenced prompt expansion */
  language?: string;
  /** Line count */
  lineCount: number;
  /** UTF-8 byte length */
  byteSize: number;
  /** Single-line excerpt for tooltip preview */
  previewLine: string;
  /** Creation timestamp (epoch ms) */
  createdAt: number;
}

export interface PastedSnippetChipsProps {
  snippets: readonly PastedSnippetItem[];
  onRemove: (id: string) => void;
  /** 1-click expand collapsed snippet back into the Composer textarea */
  onExpandToDraft: (snippet: PastedSnippetItem) => void;
  /** Optional update callback when the user edits a snippet inside the DialogShell editor */
  onUpdate?: (id: string, nextContent: string) => void;
  /** Optional bulk clear callback shown when multiple snippets exist */
  onClearAll?: () => void;
  disabled?: boolean;
  className?: string;
}

const DEFAULT_COLLAPSE_MIN_LINES = 12;
const DEFAULT_COLLAPSE_MIN_CHARS = 800;

export const SNIPPET_KIND_LABELS: Record<PastedSnippetKind, string> = {
  code: '代码',
  json: 'JSON',
  log: '日志堆栈',
  markdown: 'Markdown',
  text: '文本',
};

const DEFAULT_FENCE_LANGUAGE: Record<PastedSnippetKind, string> = {
  code: '',
  json: 'json',
  log: 'log',
  markdown: 'markdown',
  text: 'text',
};

let snippetIdSeq = 0;

function normalizeNewlines(text: string): string {
  return text.replace(/\r\n?/g, '\n');
}

function countLines(normalized: string): number {
  if (!normalized) return 0;
  return normalized.split('\n').length;
}

function measureUtf8Bytes(text: string): number {
  if (typeof TextEncoder !== 'undefined') {
    return new TextEncoder().encode(text).length;
  }
  return text.length;
}

export function formatSnippetByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function extractPreviewLine(normalized: string): string {
  const firstNonEmpty = normalized
    .split('\n')
    .map((line) => line.trim())
    .find((line) => line.length > 0);
  if (!firstNonEmpty) return '';
  return firstNonEmpty.length > 84 ? `${firstNonEmpty.slice(0, 84)}…` : firstNonEmpty;
}

function inferCodeLanguage(text: string): string | undefined {
  const sample = text.slice(0, 4000);
  if (/^#!\/.*(?:bash|sh|zsh)/m.test(sample)) return 'bash';
  if (/\b(?:pub\s+fn|fn\s+\w+\s*\(|impl\s+\w+|use\s+[\w:]+;|let\s+mut\s+)/.test(sample)) {
    return 'rust';
  }
  if (
    /\b(?:interface\s+\w+|type\s+\w+\s*=|:\s*(?:string|number|boolean|Record<|Promise<))/.test(
      sample,
    )
  ) {
    return 'ts';
  }
  if (/\b(?:import\s+.+\s+from\s+['"]|export\s+(?:default\s+)?(?:function|const|class)|=>\s*\{)/.test(sample)) {
    return 'js';
  }
  if (/^\s*(?:def\s+\w+\s*\(|from\s+[\w.]+\s+import\s+|async\s+def\s+)/m.test(sample)) {
    return 'python';
  }
  if (/^\s*package\s+\w+/m.test(sample) && /\bfunc\s+(?:\([^)]+\)\s*)?\w+\s*\(/.test(sample)) {
    return 'go';
  }
  if (/^\s*SELECT\b[\s\S]*\bFROM\b/im.test(sample)) return 'sql';
  if (/^\s*<!DOCTYPE\s+html|<html\b|<div\b[^>]*>/im.test(sample)) return 'html';
  if (/^\s*[\w.#:-]+\s*\{[\s\S]*?:\s*[^;]+;/m.test(sample)) return 'css';
  return undefined;
}

/**
 * Classifies pasted text into one of 5 semantic categories for compact Composer chips.
 */
export function detectSnippetKind(rawText: string): {
  kind: PastedSnippetKind;
  language?: string;
} {
  const normalized = normalizeNewlines(rawText);
  const trimmed = normalized.trim();
  if (!trimmed) return { kind: 'text' };

  // 1. JSON (strict parse for bounded payload size)
  if (
    trimmed.length <= 512_000 &&
    ((trimmed.startsWith('{') && trimmed.endsWith('}')) ||
      (trimmed.startsWith('[') && trimmed.endsWith(']')))
  ) {
    try {
      JSON.parse(trimmed);
      return { kind: 'json', language: 'json' };
    } catch {
      // Fall through to log/code heuristics
    }
  }

  const sample = normalized.slice(0, 12_000);
  const lines = sample.split('\n');

  // 2. Stack traces & structured runtime logs
  const stackSignals = [
    /^\s*at\s+[\w.$<>[\]/:-]+\s*\([^)]*:\d+(?::\d+)?\)/m,
    /Traceback \(most recent call last\):/,
    /^\s*File "[^"]+", line \d+/m,
    /\bpanicked at\b/i,
    /\bstack backtrace:/i,
    /^\s*\d+:\s+0x[0-9a-f]+/im,
    /^goroutine \d+ \[/m,
    /^Caused by:/m,
    /^Exception in thread /m,
    /\b(?:TypeError|ReferenceError|SyntaxError|RangeError|AssertionError|FatalError|UnhandledPromiseRejection):/,
  ];
  const stackMatches = stackSignals.reduce((acc, re) => acc + (re.test(sample) ? 1 : 0), 0);
  const logLineCount = lines.filter((line) =>
    /^(?:\[?\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}|\d{2}:\d{2}:\d{2}[.,]\d{3}|\[?(?:INFO|WARN|WARNING|ERROR|DEBUG|TRACE|FATAL|PANIC)\]?[\s:|])/.test(
      line.trim(),
    ),
  ).length;

  if (stackMatches >= 2 || (stackMatches >= 1 && logLineCount >= 2) || logLineCount >= 4) {
    return { kind: 'log', language: 'log' };
  }

  // 3. Code detection
  const codeSignals = [
    /^#!\/.*$/m,
    /^\s*(?:import|export)\s+[\w*{}\s,]+\s+from\s+['"][^'"]+['"]/m,
    /^\s*(?:export\s+)?(?:async\s+)?(?:function|class|interface|type|const|let|var)\s+\w+/m,
    /^\s*(?:pub\s+)?(?:async\s+)?(?:fn|struct|enum|trait|impl|mod)\s+\w+/m,
    /^\s*(?:async\s+)?def\s+\w+\s*\(/m,
    /^\s*func\s+(?:\([^)]+\)\s*)?\w+\s*\(/m,
    /^\s*#include\s*[<"][^>"]+[>"]/m,
    /^\s*<\/?(?:div|section|main|script|style|html|svg|template)\b/im,
    /=>\s*\{/,
    /\breturn\s+[^;\n]+;\s*$/m,
  ];
  const codeMatches = codeSignals.reduce((acc, re) => acc + (re.test(sample) ? 1 : 0), 0);
  const semiOrBraceLines = lines.filter((line) => /[;{}]\s*$/.test(line.trim())).length;

  if (codeMatches >= 2 || (codeMatches >= 1 && semiOrBraceLines >= 4)) {
    return { kind: 'code', language: inferCodeLanguage(sample) };
  }

  // 4. Markdown detection
  const mdSignals = [
    /^#{1,6}\s+\S/m,
    /^```[\w-]*\s*$/m,
    /^\|.+\|\s*$/m,
    /\[[^\]]+\]\([^)]+\)/,
    /^\s*[-*+]\s+(?:\[[ xX]\]\s+)?\S/m,
    /^>\s+\S/m,
  ];
  const mdMatches = mdSignals.reduce((acc, re) => acc + (re.test(sample) ? 1 : 0), 0);
  if (mdMatches >= 2) {
    return { kind: 'markdown', language: 'markdown' };
  }

  // Secondary check for single-language code snippets (e.g. SQL / CSS / config code)
  const inferredLang = inferCodeLanguage(sample);
  if (inferredLang && semiOrBraceLines >= 3) {
    return { kind: 'code', language: inferredLang };
  }

  return { kind: 'text' };
}

/**
 * Determines whether a pasted text payload should auto-collapse into a compact chip.
 * Default threshold: `>= 12` lines OR `>= 800` characters (ignoring whitespace-only pastes).
 */
export function shouldCollapsePaste(
  text: string,
  minLines = DEFAULT_COLLAPSE_MIN_LINES,
  minChars = DEFAULT_COLLAPSE_MIN_CHARS,
): boolean {
  if (!text || text.trim().length === 0) return false;
  const normalized = normalizeNewlines(text);
  const lines = countLines(normalized);
  return lines >= minLines || normalized.length >= minChars;
}

/**
 * Builds a structured PastedSnippetItem from raw clipboard text and 1-based sequence index.
 */
export function createPastedSnippet(text: string, index: number): PastedSnippetItem {
  const normalized = normalizeNewlines(text);
  const seqIndex = Number.isFinite(index) && index >= 1 ? Math.floor(index) : 1;
  const detected = detectSnippetKind(normalized);
  const lineCount = countLines(normalized);
  const byteSize = measureUtf8Bytes(normalized);
  snippetIdSeq += 1;

  return {
    id: `paste-snippet-${Date.now()}-${snippetIdSeq}`,
    index: seqIndex,
    label: `粘贴片段 #${seqIndex}`,
    content: normalized,
    kind: detected.kind,
    language: detected.language,
    lineCount,
    byteSize,
    previewLine: extractPreviewLine(normalized),
    createdAt: Date.now(),
  };
}

function chooseSafeFence(content: string): string {
  const matches = content.match(/`{3,}/g);
  if (!matches) return '```';
  const maxRun = matches.reduce((max, run) => Math.max(max, run.length), 3);
  return '`'.repeat(maxRun + 1);
}

/**
 * Losslessly appends collapsed snippet chips to the user's draft prompt as clearly
 * labeled, fence-collision-safe Markdown blocks right before message submission.
 */
export function expandSnippetsIntoPrompt(
  draftText: string,
  snippets: readonly PastedSnippetItem[],
): string {
  if (!snippets || snippets.length === 0) return draftText;

  const formattedBlocks = snippets.map((snippet) => {
    const kindLabel = SNIPPET_KIND_LABELS[snippet.kind] ?? SNIPPET_KIND_LABELS.text;
    const sizeLabel = formatSnippetByteSize(snippet.byteSize);
    const fence = chooseSafeFence(snippet.content);
    const fenceLang = snippet.language ?? DEFAULT_FENCE_LANGUAGE[snippet.kind] ?? '';
    const header = `[${snippet.label} · ${kindLabel} · ${snippet.lineCount} 行 · ${sizeLabel}]`;
    return `${header}\n${fence}${fenceLang}\n${snippet.content}\n${fence}`;
  });

  const trimmedDraft = draftText.trim();
  if (!trimmedDraft) {
    return formattedBlocks.join('\n\n');
  }
  return `${trimmedDraft}\n\n${formattedBlocks.join('\n\n')}`;
}

function SnippetKindIcon({ kind, size = 12 }: { kind: PastedSnippetKind; size?: number }) {
  switch (kind) {
    case 'json':
      return <Braces size={size} strokeWidth={1.7} trigger="none" />;
    case 'log':
      return <Terminal size={size} strokeWidth={1.7} trigger="none" />;
    case 'code':
      return <Code size={size} strokeWidth={1.7} trigger="none" />;
    case 'markdown':
      return <FileText size={size} strokeWidth={1.7} trigger="none" />;
    case 'text':
    default:
      return <AlignLeft size={size} strokeWidth={1.7} trigger="none" />;
  }
}

export const PastedSnippetChips = React.memo(function PastedSnippetChips({
  snippets,
  onRemove,
  onExpandToDraft,
  onUpdate,
  onClearAll,
  disabled = false,
  className,
}: PastedSnippetChipsProps) {
  const ime = useImeGuard();
  const [activeId, setActiveId] = useState<string | null>(null);
  const [editorDraft, setEditorDraft] = useState('');
  const [copiedModal, setCopiedModal] = useState(false);
  const copyTimerRef = useRef<number | null>(null);

  const activeSnippet = useMemo(
    () => (activeId ? snippets.find((item) => item.id === activeId) ?? null : null),
    [activeId, snippets],
  );

  // Sync editor draft whenever opening a snippet or its upstream content updates
  useEffect(() => {
    if (activeSnippet) {
      setEditorDraft(activeSnippet.content);
      setCopiedModal(false);
    } else if (activeId !== null) {
      setActiveId(null);
    }
  }, [activeSnippet, activeId]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const canEdit = Boolean(onUpdate) && !disabled;
  const isDirty = Boolean(activeSnippet && editorDraft !== activeSnippet.content);

  const liveModalStats = useMemo(() => {
    if (!activeSnippet) return null;
    if (!isDirty) {
      return {
        kind: activeSnippet.kind,
        lineCount: activeSnippet.lineCount,
        byteSize: activeSnippet.byteSize,
      };
    }
    const normalized = normalizeNewlines(editorDraft);
    const detected = detectSnippetKind(normalized);
    return {
      kind: detected.kind,
      lineCount: countLines(normalized),
      byteSize: measureUtf8Bytes(normalized),
    };
  }, [activeSnippet, editorDraft, isDirty]);

  const handleCloseModal = useCallback(() => {
    setActiveId(null);
  }, []);

  const handleSaveEdit = useCallback(() => {
    if (!activeSnippet || !onUpdate || !isDirty) return;
    onUpdate(activeSnippet.id, normalizeNewlines(editorDraft));
    setActiveId(null);
  }, [activeSnippet, editorDraft, isDirty, onUpdate]);

  const handleExpandFromModal = useCallback(() => {
    if (!activeSnippet) return;
    if (canEdit && isDirty) {
      const normalized = normalizeNewlines(editorDraft);
      const detected = detectSnippetKind(normalized);
      onExpandToDraft({
        ...activeSnippet,
        content: normalized,
        kind: detected.kind,
        language: detected.language,
        lineCount: countLines(normalized),
        byteSize: measureUtf8Bytes(normalized),
        previewLine: extractPreviewLine(normalized),
      });
    } else {
      onExpandToDraft(activeSnippet);
    }
    setActiveId(null);
  }, [activeSnippet, canEdit, editorDraft, isDirty, onExpandToDraft]);

  const handleRemoveFromModal = useCallback(() => {
    if (!activeSnippet) return;
    const idToRemove = activeSnippet.id;
    setActiveId(null);
    onRemove(idToRemove);
  }, [activeSnippet, onRemove]);

  const handleCopyModal = useCallback(() => {
    if (!activeSnippet) return;
    const textToCopy = canEdit ? editorDraft : activeSnippet.content;
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(textToCopy).catch(() => {});
    }
    setCopiedModal(true);
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => {
      setCopiedModal(false);
      copyTimerRef.current = null;
    }, 1600);
  }, [activeSnippet, canEdit, editorDraft]);

  const handleEditorKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      if (ime.handleImeKeyDown(e)) return;
      if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && canEdit && isDirty) {
        e.preventDefault();
        handleSaveEdit();
      }
    },
    [canEdit, handleSaveEdit, ime, isDirty],
  );

  if (snippets.length === 0) return null;

  return (
    <>
      <div
        className={`psc-strip ${className ?? ''}`.trim()}
        aria-label="已折叠的长粘贴片段"
      >
        {snippets.map((snippet) => {
          const kindLabel = SNIPPET_KIND_LABELS[snippet.kind];
          const sizeLabel = formatSnippetByteSize(snippet.byteSize);
          const tooltip = snippet.previewLine
            ? `${snippet.label}（${kindLabel}，点击预览或编辑）\n${snippet.previewLine}`
            : `${snippet.label}（${kindLabel}，点击预览或编辑）`;

          return (
            <div key={snippet.id} className="psc-chip" title={tooltip}>
              <button
                type="button"
                className="psc-chip-trigger"
                onClick={() => setActiveId(snippet.id)}
                aria-label={`预览 ${snippet.label}，${kindLabel}，${snippet.lineCount} 行，${sizeLabel}`}
              >
                <span className={`psc-chip-icon kind-${snippet.kind}`} aria-hidden="true">
                  <SnippetKindIcon kind={snippet.kind} size={12} />
                </span>
                <span className="psc-chip-label">{snippet.label}</span>
                <span className="psc-chip-sep" aria-hidden="true">
                  ·
                </span>
                <span className="psc-chip-kind">{kindLabel}</span>
                <span className="psc-chip-sep" aria-hidden="true">
                  ·
                </span>
                <span className="psc-chip-metrics">
                  {snippet.lineCount} 行 · {sizeLabel}
                </span>
              </button>

              <div className="psc-chip-actions">
                <button
                  type="button"
                  className="psc-chip-btn"
                  disabled={disabled}
                  title="展开到输入框"
                  aria-label={`将 ${snippet.label} 展开到输入框`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onExpandToDraft(snippet);
                  }}
                >
                  <CornerDownLeft size={11} strokeWidth={1.7} trigger="none" />
                </button>
                <button
                  type="button"
                  className="psc-chip-btn danger"
                  disabled={disabled}
                  title="移除片段"
                  aria-label={`移除 ${snippet.label}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onRemove(snippet.id);
                  }}
                >
                  <X size={11} strokeWidth={1.75} trigger="none" />
                </button>
              </div>
            </div>
          );
        })}

        {snippets.length > 1 && onClearAll && (
          <button
            type="button"
            className="psc-clear-all"
            disabled={disabled}
            onClick={onClearAll}
            title="清空全部粘贴片段"
          >
            清空全部
          </button>
        )}
      </div>

      <DialogShell
        open={activeSnippet !== null}
        onClose={handleCloseModal}
        width={760}
        ariaLabel={activeSnippet ? `预览 ${activeSnippet.label}` : '粘贴片段预览'}
        className="psc-modal-card"
      >
        {activeSnippet && liveModalStats && (
          <>
            <div className="psc-modal-head">
              <div className="psc-modal-title-group">
                <span
                  className={`psc-chip-icon kind-${liveModalStats.kind}`}
                  aria-hidden="true"
                >
                  <SnippetKindIcon kind={liveModalStats.kind} size={14} />
                </span>
                <span className="psc-modal-title">{activeSnippet.label}</span>
                <span className={`psc-kind-pill kind-${liveModalStats.kind}`}>
                  {SNIPPET_KIND_LABELS[liveModalStats.kind]}
                </span>
                <span className="psc-modal-stats">
                  {liveModalStats.lineCount} 行 · {formatSnippetByteSize(liveModalStats.byteSize)}
                </span>
                {isDirty && <span className="psc-dirty-pill">未保存</span>}
              </div>

              <button
                type="button"
                className="psc-chip-btn"
                onClick={handleCloseModal}
                aria-label="关闭片段预览"
                title="关闭"
              >
                <X size={14} strokeWidth={1.7} trigger="none" />
              </button>
            </div>

            <div className="psc-modal-body" data-no-history-swipe="true">
              {canEdit ? (
                <textarea
                  className="psc-editor"
                  value={editorDraft}
                  onChange={(e) => setEditorDraft(e.target.value)}
                  onKeyDown={handleEditorKeyDown}
                  {...ime.compositionProps}
                  spellCheck={false}
                  aria-label={`${activeSnippet.label} 内容编辑器`}
                />
              ) : (
                <pre className="psc-readonly-pre">
                  <code>{activeSnippet.content}</code>
                </pre>
              )}
            </div>

            <div className="psc-modal-foot">
              <div className="psc-foot-left">
                <button
                  type="button"
                  className="psc-btn danger-ghost"
                  disabled={disabled}
                  onClick={handleRemoveFromModal}
                >
                  <Trash size={12} strokeWidth={1.65} trigger="none" />
                  <span>移除片段</span>
                </button>
                <button
                  type="button"
                  className="psc-btn ghost"
                  onClick={handleCopyModal}
                >
                  {copiedModal ? (
                    <>
                      <Check size={12} strokeWidth={1.75} trigger="none" />
                      <span>已复制</span>
                    </>
                  ) : (
                    <>
                      <Copy size={12} strokeWidth={1.6} trigger="none" />
                      <span>复制内容</span>
                    </>
                  )}
                </button>
              </div>

              <div className="psc-foot-right">
                <button
                  type="button"
                  className="psc-btn"
                  disabled={disabled}
                  onClick={handleExpandFromModal}
                >
                  <CornerDownLeft size={12} strokeWidth={1.7} trigger="none" />
                  <span>展开到输入框</span>
                </button>

                {canEdit && (
                  <button
                    type="button"
                    className="psc-btn primary"
                    disabled={!isDirty}
                    onClick={handleSaveEdit}
                    title="保存修改（⌘Enter）"
                  >
                    <Check size={12} strokeWidth={1.8} trigger="none" />
                    <span>保存修改</span>
                  </button>
                )}
              </div>
            </div>
          </>
        )}
      </DialogShell>
    </>
  );
});

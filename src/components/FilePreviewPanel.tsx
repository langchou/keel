import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AtSign,
  Braces,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  CircleAlert,
  CircleCheck,
  Code,
  Copy,
  Eye,
  FileCode,
  FileSpreadsheet,
  FileText,
  Folder,
  FolderOpen,
  Globe,
  Image,
  LoaderCircle,
  PanelRightClose,
  PanelRightOpen,
  Pencil,
  RotateCw,
  Save,
  Search,
  Table,
  X,
} from 'kubai-icons-react/line';
import { ipc } from '../lib/ipc';
import type { LocalFilePreviewResponse } from '../types/ipc';
import { MarkdownContent } from './MarkdownContent';
import { FileSymbolOutlineBar } from './WorkspaceCodeSearchPanel';

export interface OpenFilePreviewItem {
  id: string;
  requestPath: string;
  loading: boolean;
  error?: string | null;
  data?: LocalFilePreviewResponse | null;
}

export interface WorkspaceTreeNode {
  name: string;
  path: string;
  relativePath: string;
  isDirectory: boolean;
  size: number;
  depth: number;
}

export interface FilePreviewPanelProps {
  files: OpenFilePreviewItem[];
  activeFileId: string | null;
  repoPath?: string;
  onSelectFile: (id: string) => void;
  onCloseFile: (id: string) => void;
  onReloadFile: (item: OpenFilePreviewItem) => void;
  onOpenFile: (localPath: string) => void;
  onNotify: (text: string, tone?: 'emerald' | 'amber') => void;
  onListTree?: (rootPath: string) => Promise<{
    rootPath: string;
    nodes: Array<{
      name: string;
      path: string;
      relativePath: string;
      isDirectory: boolean;
      size: number;
      depth: number;
    }>;
    truncated: boolean;
  }>;
  onWriteFile?: (path: string, content: string, repoRoot?: string) => Promise<number>;
  onReferenceInChat?: (mentionText: string) => void;
  /** Incremented by workspace file watcher to refresh tree & non-dirty open file */
  treeRefreshNonce?: number;
}

type RichFormatKind = 'markdown' | 'html' | 'svg' | 'csv' | 'tsv' | 'json' | null;
type SyntaxTokenKind =
  | 'plain'
  | 'keyword'
  | 'string'
  | 'comment'
  | 'number'
  | 'type'
  | 'property'
  | 'tag';

interface SyntaxToken {
  type: SyntaxTokenKind;
  text: string;
}

interface FindMatch {
  lineIndex: number;
  start: number;
  end: number;
  matchIndex: number;
}

interface TreeBranchNode {
  node: WorkspaceTreeNode;
  children: TreeBranchNode[];
}

interface BreadcrumbSegment {
  label: string;
  fullPath: string;
  isLast: boolean;
}

const MAX_EDIT_WRITE_BYTES = 2 * 1024 * 1024;
const MAX_FIND_MATCHES = 4000;
const MAX_CSV_PREVIEW_ROWS = 200;
const MAX_HIGHLIGHT_LINE_LENGTH = 4000;
const MAX_HIGHLIGHT_LINES = 6000;

/* ── Scoped Fallback CSS in @layer layout (yields cleanly to @layer components) ── */
const FP_FALLBACK_CSS = `
@layer layout {
  :root,
  [data-theme="geist"] {
    --fp-tok-kw: #7C3AED;
    --fp-tok-str: #047857;
    --fp-tok-com: #767D8E;
    --fp-tok-num: #C2410C;
    --fp-tok-type: #0369A1;
    --fp-tok-prop: #1D4ED8;
    --fp-tok-tag: #BE123C;
    --fp-find-bg: rgba(245, 158, 11, 0.24);
    --fp-find-active-bg: rgba(245, 158, 11, 0.56);
    --fp-find-active-ring: rgba(217, 119, 6, 0.85);
    --fp-checker-a: rgba(17, 24, 39, 0.035);
  }

  [data-theme="linear"] {
    --fp-tok-kw: #C4B5FD;
    --fp-tok-str: #6EE7B7;
    --fp-tok-com: #767C8B;
    --fp-tok-num: #FDBA74;
    --fp-tok-type: #7DD3FC;
    --fp-tok-prop: #93C5FD;
    --fp-tok-tag: #FDA4AF;
    --fp-find-bg: rgba(245, 158, 11, 0.26);
    --fp-find-active-bg: rgba(245, 158, 11, 0.55);
    --fp-find-active-ring: #FCD34D;
    --fp-checker-a: rgba(255, 255, 255, 0.04);
  }

  [data-theme="vesper"] {
    --fp-tok-kw: #D2A8FF;
    --fp-tok-str: #8CE5BE;
    --fp-tok-com: #7F7972;
    --fp-tok-num: #FFC799;
    --fp-tok-type: #99D1FF;
    --fp-tok-prop: #F3B178;
    --fp-tok-tag: #FFA4AA;
    --fp-find-bg: rgba(243, 177, 120, 0.24);
    --fp-find-active-bg: rgba(243, 177, 120, 0.52);
    --fp-find-active-ring: #FFD8B6;
    --fp-checker-a: rgba(255, 245, 235, 0.04);
  }

  .fp-workspace-layout {
    display: flex;
    flex: 1;
    min-height: 0;
    min-width: 0;
    overflow: hidden;
  }

  .fp-tree-pane {
    width: 214px;
    min-width: 176px;
    max-width: 248px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    border-left: 1px solid var(--line-soft);
    background: var(--surface-recessed);
    min-height: 0;
  }

  .fp-tree-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    padding: 8px 8px 6px 10px;
    border-bottom: 1px solid var(--line-soft);
    flex-shrink: 0;
  }

  .fp-tree-title {
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.02em;
    color: var(--ink-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fp-tree-search-wrap {
    position: relative;
    display: flex;
    align-items: center;
    padding: 6px 8px;
    border-bottom: 1px solid var(--line-soft);
    flex-shrink: 0;
  }

  .fp-tree-search-icon {
    position: absolute;
    left: 15px;
    color: var(--ink-muted);
    pointer-events: none;
    display: inline-flex;
  }

  .fp-tree-search {
    width: 100%;
    height: 26px;
    padding: 0 24px 0 25px;
    border: 1px solid var(--line-soft);
    border-radius: var(--r-sm);
    background: var(--surface-panel);
    color: var(--ink-primary);
    font-size: 11.5px;
    outline: none;
    transition: border-color 120ms var(--ease-fast), box-shadow 120ms var(--ease-fast);
  }

  .fp-tree-search:focus {
    border-color: var(--accent-border);
    box-shadow: 0 0 0 2px var(--accent-bg);
  }

  .fp-tree-search::placeholder {
    color: var(--ink-muted);
  }

  .fp-tree-search-clear {
    position: absolute;
    right: 12px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 16px;
    height: 16px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--ink-muted);
    cursor: pointer;
    padding: 0;
  }

  .fp-tree-search-clear:hover {
    background: var(--hover);
    color: var(--ink-primary);
  }

  .fp-tree-scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: 5px 4px 12px;
    overscroll-behavior: contain;
  }

  .fp-tree-row {
    display: flex;
    align-items: center;
    gap: 5px;
    width: 100%;
    min-height: 25px;
    padding: 3px 8px;
    border: none;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--ink-secondary);
    font-size: 12px;
    text-align: left;
    cursor: pointer;
    transition: background 100ms var(--ease-fast), color 100ms var(--ease-fast);
  }

  .fp-tree-row:hover {
    background: var(--hover);
    color: var(--ink-primary);
  }

  .fp-tree-row.active {
    background: var(--accent-bg);
    color: var(--accent-ink);
    font-weight: 500;
  }

  .fp-tree-row.search-hit {
    flex-direction: column;
    align-items: flex-start;
    gap: 1px;
    padding: 5px 8px;
  }

  .fp-tree-hit-top {
    display: flex;
    align-items: center;
    gap: 5px;
    width: 100%;
    min-width: 0;
  }

  .fp-tree-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fp-tree-sub {
    font-size: 10.5px;
    color: var(--ink-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    width: 100%;
    padding-left: 17px;
  }

  .fp-tree-caret {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 12px;
    flex-shrink: 0;
    color: var(--ink-muted);
  }

  .fp-tree-foot {
    padding: 5px 10px;
    border-top: 1px solid var(--line-soft);
    font-size: 10.5px;
    color: var(--ink-muted);
    flex-shrink: 0;
  }

  .fp-main-pane {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--surface-panel);
  }

  .fp-empty-toolbar {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 8px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--line-soft);
    flex-shrink: 0;
  }

  .fp-breadcrumbs {
    display: flex;
    align-items: center;
    gap: 2px;
    overflow-x: auto;
    scrollbar-width: none;
    min-width: 0;
  }

  .fp-breadcrumbs::-webkit-scrollbar {
    display: none;
  }

  .fp-crumb-btn {
    border: none;
    background: transparent;
    color: var(--ink-muted);
    font-family: var(--font-mono);
    font-size: 11px;
    padding: 1px 4px;
    border-radius: 4px;
    cursor: pointer;
    white-space: nowrap;
    transition: background 100ms var(--ease-fast), color 100ms var(--ease-fast);
  }

  .fp-crumb-btn:hover {
    background: var(--hover);
    color: var(--ink-primary);
  }

  .fp-crumb-current {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--ink-secondary);
    padding: 1px 4px;
    white-space: nowrap;
  }

  .fp-crumb-sep {
    color: var(--ink-muted);
    opacity: 0.45;
    display: inline-flex;
    flex-shrink: 0;
  }

  .fp-action-pill {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 24px;
    padding: 0 8px;
    border: 1px solid var(--line-soft);
    border-radius: var(--r-sm);
    background: var(--surface-recessed);
    color: var(--ink-secondary);
    font-size: 11.5px;
    font-weight: 500;
    cursor: pointer;
    white-space: nowrap;
    transition: background 110ms var(--ease-fast), color 110ms var(--ease-fast), border-color 110ms var(--ease-fast);
  }

  .fp-action-pill:hover:not(:disabled) {
    background: var(--hover);
    color: var(--ink-primary);
    border-color: var(--line-mid);
  }

  .fp-action-pill.primary {
    background: var(--accent-signal);
    border-color: var(--accent-signal);
    color: #FFFFFF;
  }

  .fp-action-pill.primary:hover:not(:disabled) {
    filter: brightness(1.06);
    color: #FFFFFF;
  }

  .fp-action-pill:disabled {
    opacity: 0.48;
    cursor: not-allowed;
  }

  .fp-dirty-dot {
    display: inline-block;
    width: 7px;
    height: 7px;
    border-radius: var(--r-pill);
    background: var(--warn);
    flex-shrink: 0;
  }

  .fp-find-bar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 12px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface-recessed);
    flex-shrink: 0;
  }

  .fp-find-input-wrap {
    position: relative;
    display: flex;
    align-items: center;
    flex: 1;
    max-width: 280px;
  }

  .fp-find-input {
    width: 100%;
    height: 26px;
    padding: 0 8px 0 26px;
    border: 1px solid var(--line-mid);
    border-radius: var(--r-sm);
    background: var(--surface-panel);
    color: var(--ink-primary);
    font-size: 12px;
    outline: none;
  }

  .fp-find-input:focus {
    border-color: var(--accent-border);
    box-shadow: 0 0 0 2px var(--accent-bg);
  }

  .fp-find-count {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--ink-muted);
    min-width: 48px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }

  .fp-find-count.empty {
    color: var(--warn-ink);
  }

  .fp-find-mark {
    background: var(--fp-find-bg);
    color: inherit;
    border-radius: 2px;
    padding: 0;
  }

  .fp-find-mark.active {
    background: var(--fp-find-active-bg);
    box-shadow: 0 0 0 1px var(--fp-find-active-ring);
  }

  .fp-tok-keyword { color: var(--fp-tok-kw); font-weight: 500; }
  .fp-tok-string { color: var(--fp-tok-str); }
  .fp-tok-comment { color: var(--fp-tok-com); font-style: italic; }
  .fp-tok-number { color: var(--fp-tok-num); }
  .fp-tok-type { color: var(--fp-tok-type); }
  .fp-tok-property { color: var(--fp-tok-prop); }
  .fp-tok-tag { color: var(--fp-tok-tag); }

  .fp-line-btn {
    border: none;
    background: transparent;
    font: inherit;
    cursor: pointer;
    text-align: right;
  }

  .fp-line-btn:hover {
    color: var(--ink-primary);
    opacity: 1;
  }

  /* ── Rich Preview: HTML Sandbox ── */
  .fp-html-wrap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 320px;
  }

  .fp-rich-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 14px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface-recessed);
    font-size: 11px;
    color: var(--ink-muted);
    flex-shrink: 0;
  }

  .fp-html-frame {
    flex: 1;
    width: 100%;
    min-height: 360px;
    border: none;
    background: #FFFFFF;
  }

  /* ── Rich Preview: SVG ── */
  .fp-svg-stage {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 28px 24px;
    min-height: 100%;
    gap: 12px;
    background-image:
      linear-gradient(45deg, var(--fp-checker-a) 25%, transparent 25%),
      linear-gradient(-45deg, var(--fp-checker-a) 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, var(--fp-checker-a) 75%),
      linear-gradient(-45deg, transparent 75%, var(--fp-checker-a) 75%);
    background-size: 16px 16px;
    background-position: 0 0, 0 8px, 8px -8px, -8px 0;
  }

  .fp-svg-img {
    max-width: 100%;
    max-height: 68vh;
    object-fit: contain;
    border-radius: var(--r-ctl);
    border: 1px solid var(--line-soft);
    background: transparent;
    padding: 12px;
  }

  /* ── Rich Preview: CSV / TSV Table ── */
  .fp-csv-wrap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }

  .fp-csv-scroll {
    flex: 1;
    overflow: auto;
    min-height: 0;
  }

  .fp-csv-table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }

  .fp-csv-th {
    position: sticky;
    top: 0;
    z-index: 2;
    text-align: left;
    padding: 7px 11px;
    background: var(--surface-recessed);
    border-bottom: 1px solid var(--line-mid);
    border-right: 1px solid var(--line-soft);
    color: var(--ink-primary);
    font-weight: 600;
    white-space: nowrap;
  }

  .fp-csv-td {
    padding: 6px 11px;
    border-bottom: 1px solid var(--line-soft);
    border-right: 1px solid var(--line-soft);
    color: var(--ink-secondary);
    max-width: 320px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fp-csv-table tbody tr:hover td {
    background: var(--hover);
    color: var(--ink-primary);
  }

  .fp-csv-rn {
    width: 42px;
    text-align: right;
    color: var(--ink-muted);
    font-family: var(--font-mono);
    font-size: 11px;
    user-select: none;
    background: var(--surface-recessed);
  }

  /* ── Rich Preview: JSON Viewer ── */
  .fp-json-wrap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }

  .fp-json-badge {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 8px;
    border-radius: var(--r-pill);
    font-size: 11px;
    font-weight: 500;
  }

  .fp-json-badge.ok {
    background: var(--ok-bg);
    color: var(--ok-ink);
    border: 1px solid var(--ok-border);
  }

  .fp-json-badge.err {
    background: var(--danger-bg);
    color: var(--danger-ink);
    border: 1px solid var(--danger-border);
  }

  .fp-json-tree {
    flex: 1;
    overflow: auto;
    padding: 12px 16px 24px;
    font-family: var(--font-mono);
    font-size: 12px;
    line-height: 1.65;
  }

  .fp-json-row {
    display: flex;
    align-items: flex-start;
    gap: 4px;
    white-space: pre-wrap;
    word-break: break-word;
  }

  .fp-json-toggle {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 16px;
    height: 19px;
    padding: 0;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: var(--ink-muted);
    cursor: pointer;
    flex-shrink: 0;
  }

  .fp-json-toggle:hover {
    background: var(--hover);
    color: var(--ink-primary);
  }

  .fp-json-summary {
    color: var(--ink-muted);
    font-size: 11px;
    cursor: pointer;
    padding: 0 4px;
    border-radius: 4px;
  }

  .fp-json-summary:hover {
    background: var(--hover);
    color: var(--ink-primary);
  }

  .fp-json-error-box {
    margin: 12px 16px;
    padding: 10px 12px;
    border-radius: var(--r-ctl);
    background: var(--danger-bg);
    border: 1px solid var(--danger-border);
    color: var(--danger-ink);
    font-size: 12px;
    font-family: var(--font-mono);
  }

  /* ── Inline Edit Mode ── */
  .fp-edit-wrap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 300px;
    padding: 10px 12px 12px;
    gap: 8px;
  }

  .fp-edit-textarea {
    flex: 1;
    width: 100%;
    min-height: 280px;
    resize: none;
    padding: 12px 14px;
    border: 1px solid var(--line-mid);
    border-radius: var(--r-ctl);
    background: var(--surface-recessed);
    color: var(--ink-primary);
    font-family: var(--font-mono);
    font-size: 12.5px;
    line-height: 1.62;
    tab-size: 2;
    outline: none;
    transition: border-color 120ms var(--ease-fast), box-shadow 120ms var(--ease-fast);
  }

  .fp-edit-textarea:focus {
    border-color: var(--accent-border);
    box-shadow: 0 0 0 2px var(--accent-bg);
    background: var(--surface-panel);
  }

  .fp-footer-left {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11px;
    color: var(--ink-muted);
    min-width: 0;
  }

  .fp-footer-right {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
}
`;

function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function formatRelativePath(fullPath: string, repoPath?: string): string {
  if (!repoPath) return fullPath;
  const normRepo = repoPath.replace(/[/\\]+$/, '');
  const normFull = fullPath.replace(/\\/g, '/');
  const normRepoSlash = normRepo.replace(/\\/g, '/');
  if (normFull === normRepoSlash) return '.';
  if (normFull.startsWith(`${normRepoSlash}/`)) {
    return normFull.slice(normRepoSlash.length + 1);
  }
  return fullPath;
}

function parentDirOf(fullPath: string): string | null {
  const cleaned = fullPath.replace(/\/+$/, '');
  const idx = cleaned.lastIndexOf('/');
  if (idx <= 0) return null;
  return cleaned.slice(0, idx);
}

function basenameOf(fullPath: string): string {
  const cleaned = fullPath.replace(/[/\\]+$/, '');
  const parts = cleaned.split(/[/\\]/).filter(Boolean);
  return parts[parts.length - 1] || fullPath;
}

function resolveExtension(name: string, ext?: string): string {
  if (ext && ext.trim()) return ext.trim().toLowerCase().replace(/^\./, '');
  const dotIdx = name.lastIndexOf('.');
  if (dotIdx <= 0 || dotIdx === name.length - 1) return '';
  return name.slice(dotIdx + 1).toLowerCase();
}

function detectRichFormat(data: LocalFilePreviewResponse | null): RichFormatKind {
  if (!data) return null;
  const ext = resolveExtension(data.name, data.ext);
  if (data.kind === 'markdown' || ext === 'md' || ext === 'markdown' || ext === 'mdx') {
    return 'markdown';
  }
  if (ext === 'svg' && data.content) {
    return 'svg';
  }
  if (data.kind !== 'code' || !data.content) return null;
  if (ext === 'html' || ext === 'htm') return 'html';
  if (ext === 'csv') return 'csv';
  if (ext === 'tsv') return 'tsv';
  if (ext === 'json') return 'json';
  return null;
}

function buildBreadcrumbs(fullPath: string, repoPath?: string): BreadcrumbSegment[] {
  const cleanedFull = fullPath.replace(/^file:\/\//i, '').split('#')[0];
  if (!cleanedFull) return [];
  if (cleanedFull === '/') {
    return [{ label: '/', fullPath: '/', isLast: true }];
  }
  const normalizedFull = cleanedFull.replace(/\/+$/, '');
  if (!normalizedFull) return [];

  if (repoPath) {
    const normRepo = repoPath.replace(/\/+$/, '');
    if (normalizedFull === normRepo) {
      return [{ label: basenameOf(normRepo), fullPath: normRepo, isLast: true }];
    }
    if (normalizedFull.startsWith(`${normRepo}/`)) {
      const rel = normalizedFull.slice(normRepo.length + 1);
      const parts = rel.split('/').filter(Boolean);
      const crumbs: BreadcrumbSegment[] = [
        { label: basenameOf(normRepo), fullPath: normRepo, isLast: parts.length === 0 },
      ];
      let acc = normRepo;
      parts.forEach((seg, idx) => {
        acc = `${acc}/${seg}`;
        crumbs.push({
          label: seg,
          fullPath: acc,
          isLast: idx === parts.length - 1,
        });
      });
      return crumbs;
    }
  }

  const isUnixAbs = normalizedFull.startsWith('/');
  const parts = normalizedFull.split('/').filter(Boolean);
  const crumbs: BreadcrumbSegment[] = [];
  let acc = isUnixAbs ? '' : '';
  parts.forEach((seg, idx) => {
    acc = isUnixAbs ? `${acc}/${seg}` : acc ? `${acc}/${seg}` : seg;
    crumbs.push({
      label: seg,
      fullPath: acc,
      isLast: idx === parts.length - 1,
    });
  });
  return crumbs;
}

/* ── SVG Data URI Helpers ── */
function toSvgDataUri(content: string): string {
  const trimmed = content.trim();
  if (trimmed.startsWith('data:image/svg+xml')) {
    return trimmed;
  }
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(trimmed)}`;
}

function extractSvgSourceText(content: string): string {
  const trimmed = content.trim();
  if (!trimmed.startsWith('data:image/svg+xml')) return content;
  const commaIdx = trimmed.indexOf(',');
  if (commaIdx < 0) return content;
  const meta = trimmed.slice(0, commaIdx);
  const payload = trimmed.slice(commaIdx + 1);
  try {
    if (meta.includes(';base64')) {
      return atob(payload);
    }
    return decodeURIComponent(payload);
  } catch {
    return content;
  }
}

/* ── RFC-4180 CSV / TSV Parser ── */
interface ParsedDelimitedTable {
  headers: string[];
  rows: string[][];
  totalDataRows: number;
  columnCount: number;
  truncatedRows: boolean;
}

function parseDelimitedTable(
  text: string,
  delimiter: ',' | '\t',
  maxDataRows = MAX_CSV_PREVIEW_ROWS,
): ParsedDelimitedTable {
  const allRows: string[][] = [];
  let row: string[] = [];
  let cell = '';
  let inQuotes = false;

  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (inQuotes) {
      if (ch === '"') {
        if (text[i + 1] === '"') {
          cell += '"';
          i += 1;
        } else {
          inQuotes = false;
        }
      } else {
        cell += ch;
      }
      continue;
    }

    if (ch === '"' && cell.length === 0) {
      inQuotes = true;
    } else if (ch === delimiter) {
      row.push(cell);
      cell = '';
    } else if (ch === '\r') {
      if (text[i + 1] === '\n') i += 1;
      row.push(cell);
      allRows.push(row);
      row = [];
      cell = '';
    } else if (ch === '\n') {
      row.push(cell);
      allRows.push(row);
      row = [];
      cell = '';
    } else {
      cell += ch;
    }
  }

  if (cell.length > 0 || row.length > 0) {
    row.push(cell);
    allRows.push(row);
  }

  // Strip trailing completely empty line
  while (
    allRows.length > 0 &&
    allRows[allRows.length - 1].length === 1 &&
    allRows[allRows.length - 1][0] === ''
  ) {
    allRows.pop();
  }

  if (allRows.length === 0) {
    return { headers: [], rows: [], totalDataRows: 0, columnCount: 0, truncatedRows: false };
  }

  const headers = allRows[0];
  const dataRows = allRows.slice(1);
  const columnCount = allRows.reduce((max, r) => Math.max(max, r.length), headers.length);
  const truncatedRows = dataRows.length > maxDataRows;

  return {
    headers,
    rows: truncatedRows ? dataRows.slice(0, maxDataRows) : dataRows,
    totalDataRows: dataRows.length,
    columnCount,
    truncatedRows,
  };
}

/* ── Zero-Dep Syntax Highlighting Engine ── */
type LangFamily =
  | 'js'
  | 'rs'
  | 'py'
  | 'swift'
  | 'json'
  | 'css'
  | 'html'
  | 'sh'
  | 'toml'
  | 'yaml'
  | 'plain';

function resolveLangFamily(ext: string): LangFamily {
  switch (ext) {
    case 'ts':
    case 'tsx':
    case 'js':
    case 'jsx':
    case 'mjs':
    case 'cjs':
      return 'js';
    case 'rs':
      return 'rs';
    case 'py':
      return 'py';
    case 'swift':
      return 'swift';
    case 'json':
      return 'json';
    case 'css':
    case 'scss':
      return 'css';
    case 'html':
    case 'htm':
    case 'svg':
    case 'xml':
      return 'html';
    case 'sh':
    case 'bash':
    case 'zsh':
      return 'sh';
    case 'toml':
      return 'toml';
    case 'yaml':
    case 'yml':
      return 'yaml';
    default:
      return 'plain';
  }
}

const JS_KEYWORDS = new Set([
  'async', 'await', 'break', 'case', 'catch', 'class', 'const', 'continue', 'debugger',
  'default', 'delete', 'do', 'else', 'enum', 'export', 'extends', 'false', 'finally',
  'for', 'from', 'function', 'if', 'implements', 'import', 'in', 'instanceof', 'interface',
  'let', 'new', 'null', 'of', 'private', 'protected', 'public', 'readonly', 'return',
  'static', 'super', 'switch', 'this', 'throw', 'true', 'try', 'type', 'typeof',
  'undefined', 'var', 'void', 'while', 'yield', 'as', 'satisfies', 'keyof',
]);

const JS_TYPES = new Set([
  'string', 'number', 'boolean', 'unknown', 'never', 'any', 'bigint', 'symbol', 'object',
  'Promise', 'Array', 'Record', 'Partial', 'Required', 'Omit', 'Pick', 'Map', 'Set', 'Date', 'Error',
]);

const RUST_KEYWORDS = new Set([
  'as', 'async', 'await', 'break', 'const', 'continue', 'crate', 'dyn', 'else', 'enum',
  'extern', 'false', 'fn', 'for', 'if', 'impl', 'in', 'let', 'loop', 'match', 'mod',
  'move', 'mut', 'pub', 'ref', 'return', 'self', 'Self', 'static', 'struct', 'super',
  'trait', 'true', 'type', 'unsafe', 'use', 'where', 'while',
]);

const RUST_TYPES = new Set([
  'bool', 'char', 'str', 'u8', 'u16', 'u32', 'u64', 'u128', 'usize', 'i8', 'i16', 'i32',
  'i64', 'i128', 'isize', 'f32', 'f64', 'String', 'Vec', 'Option', 'Result', 'Box', 'Arc',
  'Path', 'PathBuf', 'HashMap', 'HashSet', 'BTreeMap', 'Some', 'None', 'Ok', 'Err',
]);

const PY_KEYWORDS = new Set([
  'and', 'as', 'assert', 'async', 'await', 'break', 'class', 'continue', 'def', 'del',
  'elif', 'else', 'except', 'False', 'finally', 'for', 'from', 'global', 'if', 'import',
  'in', 'is', 'lambda', 'None', 'nonlocal', 'not', 'or', 'pass', 'raise', 'return',
  'True', 'try', 'while', 'with', 'yield', 'match', 'case',
]);

const PY_TYPES = new Set([
  'int', 'float', 'str', 'bool', 'list', 'dict', 'set', 'tuple', 'bytes', 'object',
  'Any', 'Optional', 'List', 'Dict', 'Set', 'Tuple', 'Union', 'Callable', 'Self',
]);

const SWIFT_KEYWORDS = new Set([
  'actor', 'as', 'associatedtype', 'async', 'await', 'break', 'case', 'catch', 'class',
  'continue', 'default', 'defer', 'do', 'else', 'enum', 'extension', 'fallthrough', 'false',
  'fileprivate', 'for', 'func', 'guard', 'if', 'import', 'in', 'init', 'inout', 'internal',
  'is', 'let', 'mutating', 'nil', 'nonisolated', 'open', 'operator', 'override', 'private',
  'protocol', 'public', 'repeat', 'rethrows', 'return', 'self', 'Self', 'some', 'static',
  'struct', 'subscript', 'super', 'switch', 'throw', 'throws', 'true', 'try', 'typealias',
  'var', 'where', 'while',
]);

const SWIFT_TYPES = new Set([
  'Int', 'UInt', 'Double', 'Float', 'Bool', 'String', 'Character', 'Array', 'Dictionary',
  'Set', 'Optional', 'Result', 'Void', 'Any', 'AnyObject', 'View', 'State', 'Binding',
  'Published', 'ObservableObject', 'Task', 'URL', 'Data', 'UUID', 'Date',
]);

const SH_KEYWORDS = new Set([
  'if', 'then', 'else', 'elif', 'fi', 'for', 'in', 'do', 'done', 'while', 'until', 'case',
  'esac', 'function', 'return', 'local', 'export', 'readonly', 'unset', 'set', 'shift',
  'exit', 'break', 'continue', 'true', 'false',
]);

const CSS_KEYWORDS = new Set([
  'important', 'auto', 'none', 'inherit', 'initial', 'unset', 'flex', 'grid', 'block',
  'inline', 'inline-flex', 'relative', 'absolute', 'fixed', 'sticky', 'hidden', 'solid',
  'transparent', 'currentColor', 'var', 'calc', 'clamp', 'min', 'max', 'rgba', 'rgb',
]);

function pushToken(out: SyntaxToken[], type: SyntaxTokenKind, text: string) {
  if (!text) return;
  const last = out[out.length - 1];
  if (last && last.type === type) {
    last.text += text;
  } else {
    out.push({ type, text });
  }
}

function isIdentStart(ch: string): boolean {
  return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || ch === '_' || ch === '$';
}

function isIdentChar(ch: string): boolean {
  return isIdentStart(ch) || (ch >= '0' && ch <= '9');
}

function isDigit(ch: string): boolean {
  return ch >= '0' && ch <= '9';
}

function readQuotedString(line: string, start: number, quote: string): number {
  let i = start + 1;
  while (i < line.length) {
    const ch = line[i];
    if (ch === '\\') {
      i += 2;
      continue;
    }
    if (ch === quote) {
      return i + 1;
    }
    i += 1;
  }
  return line.length;
}

function readNumberLiteral(line: string, start: number): number {
  let i = start;
  if (line[i] === '0' && (line[i + 1] === 'x' || line[i + 1] === 'X' || line[i + 1] === 'b' || line[i + 1] === 'B')) {
    i += 2;
    while (i < line.length && /[0-9a-fA-F_]/.test(line[i])) i += 1;
    return i;
  }
  while (i < line.length && /[0-9_]/.test(line[i])) i += 1;
  if (line[i] === '.' && line[i + 1] && isDigit(line[i + 1])) {
    i += 1;
    while (i < line.length && /[0-9_]/.test(line[i])) i += 1;
  }
  if ((line[i] === 'e' || line[i] === 'E') && line[i + 1] && /[0-9+-]/.test(line[i + 1])) {
    i += 1;
    if (line[i] === '+' || line[i] === '-') i += 1;
    while (i < line.length && /[0-9_]/.test(line[i])) i += 1;
  }
  return i;
}

function tokenizeJsonLine(line: string): SyntaxToken[] {
  const out: SyntaxToken[] = [];
  let i = 0;
  while (i < line.length) {
    const ch = line[i];
    if (ch === '"') {
      const end = readQuotedString(line, i, '"');
      let probe = end;
      while (probe < line.length && (line[probe] === ' ' || line[probe] === '\t')) probe += 1;
      const isKey = line[probe] === ':';
      pushToken(out, isKey ? 'property' : 'string', line.slice(i, end));
      i = end;
      continue;
    }
    if (isDigit(ch) || (ch === '-' && line[i + 1] && isDigit(line[i + 1]))) {
      const start = i;
      if (ch === '-') i += 1;
      const end = readNumberLiteral(line, i);
      pushToken(out, 'number', line.slice(start, end));
      i = end;
      continue;
    }
    if (isIdentStart(ch)) {
      let end = i + 1;
      while (end < line.length && isIdentChar(line[end])) end += 1;
      const word = line.slice(i, end);
      pushToken(
        out,
        word === 'true' || word === 'false' || word === 'null' ? 'keyword' : 'plain',
        word,
      );
      i = end;
      continue;
    }
    pushToken(out, 'plain', ch);
    i += 1;
  }
  return out;
}

function tokenizeHtmlLine(
  line: string,
  state: { inComment: boolean },
): SyntaxToken[] {
  const out: SyntaxToken[] = [];
  let i = 0;
  while (i < line.length) {
    if (state.inComment) {
      const closeIdx = line.indexOf('-->', i);
      if (closeIdx === -1) {
        pushToken(out, 'comment', line.slice(i));
        return out;
      }
      pushToken(out, 'comment', line.slice(i, closeIdx + 3));
      state.inComment = false;
      i = closeIdx + 3;
      continue;
    }
    if (line.startsWith('<!--', i)) {
      const closeIdx = line.indexOf('-->', i + 4);
      if (closeIdx === -1) {
        pushToken(out, 'comment', line.slice(i));
        state.inComment = true;
        return out;
      }
      pushToken(out, 'comment', line.slice(i, closeIdx + 3));
      i = closeIdx + 3;
      continue;
    }
    if (line[i] === '<') {
      const tagStart = i;
      i += 1;
      if (line[i] === '/' || line[i] === '!' || line[i] === '?') i += 1;
      const nameStart = i;
      while (i < line.length && /[A-Za-z0-9:_-]/.test(line[i])) i += 1;
      pushToken(out, 'tag', line.slice(tagStart, i));
      if (nameStart === i) continue;

      // Scan attributes until '>'
      while (i < line.length) {
        if (line[i] === '>' || (line[i] === '/' && line[i + 1] === '>')) {
          const end = line[i] === '/' ? i + 2 : i + 1;
          pushToken(out, 'tag', line.slice(i, end));
          i = end;
          break;
        }
        if (line[i] === '"' || line[i] === "'") {
          const end = readQuotedString(line, i, line[i]);
          pushToken(out, 'string', line.slice(i, end));
          i = end;
          continue;
        }
        if (/[A-Za-z_:@-]/.test(line[i])) {
          const attrStart = i;
          while (i < line.length && /[A-Za-z0-9_:@.-]/.test(line[i])) i += 1;
          pushToken(out, 'property', line.slice(attrStart, i));
          continue;
        }
        pushToken(out, 'plain', line[i]);
        i += 1;
      }
      continue;
    }
    pushToken(out, 'plain', line[i]);
    i += 1;
  }
  return out;
}

function tokenizeCssLine(
  line: string,
  state: { inComment: boolean },
): SyntaxToken[] {
  const out: SyntaxToken[] = [];
  let i = 0;
  while (i < line.length) {
    if (state.inComment) {
      const closeIdx = line.indexOf('*/', i);
      if (closeIdx === -1) {
        pushToken(out, 'comment', line.slice(i));
        return out;
      }
      pushToken(out, 'comment', line.slice(i, closeIdx + 2));
      state.inComment = false;
      i = closeIdx + 2;
      continue;
    }
    if (line.startsWith('/*', i)) {
      const closeIdx = line.indexOf('*/', i + 2);
      if (closeIdx === -1) {
        pushToken(out, 'comment', line.slice(i));
        state.inComment = true;
        return out;
      }
      pushToken(out, 'comment', line.slice(i, closeIdx + 2));
      i = closeIdx + 2;
      continue;
    }
    if (line.startsWith('//', i)) {
      pushToken(out, 'comment', line.slice(i));
      return out;
    }
    const ch = line[i];
    if (ch === '"' || ch === "'") {
      const end = readQuotedString(line, i, ch);
      pushToken(out, 'string', line.slice(i, end));
      i = end;
      continue;
    }
    if (ch === '@') {
      let end = i + 1;
      while (end < line.length && /[A-Za-z0-9_-]/.test(line[end])) end += 1;
      pushToken(out, 'keyword', line.slice(i, end));
      i = end;
      continue;
    }
    if (ch === '#' && line[i + 1] && /[0-9a-fA-F]/.test(line[i + 1])) {
      let end = i + 1;
      while (end < line.length && /[0-9a-fA-F]/.test(line[end])) end += 1;
      pushToken(out, 'number', line.slice(i, end));
      i = end;
      continue;
    }
    if (isDigit(ch)) {
      let end = readNumberLiteral(line, i);
      while (end < line.length && /[a-zA-Z%]/.test(line[end])) end += 1;
      pushToken(out, 'number', line.slice(i, end));
      i = end;
      continue;
    }
    if (/[A-Za-z_-]/.test(ch)) {
      let end = i + 1;
      while (end < line.length && /[A-Za-z0-9_-]/.test(line[end])) end += 1;
      const word = line.slice(i, end);
      let probe = end;
      while (probe < line.length && line[probe] === ' ') probe += 1;
      if (line[probe] === ':' && line[probe + 1] !== ':') {
        pushToken(out, 'property', word);
      } else if (word.startsWith('--')) {
        pushToken(out, 'type', word);
      } else if (CSS_KEYWORDS.has(word)) {
        pushToken(out, 'keyword', word);
      } else {
        pushToken(out, 'plain', word);
      }
      i = end;
      continue;
    }
    pushToken(out, 'plain', ch);
    i += 1;
  }
  return out;
}

function tokenizeTomlOrYamlLine(line: string, family: 'toml' | 'yaml'): SyntaxToken[] {
  const out: SyntaxToken[] = [];
  const trimmed = line.trimStart();
  const leadingSpaces = line.length - trimmed.length;
  if (leadingSpaces > 0) pushToken(out, 'plain', line.slice(0, leadingSpaces));

  if (trimmed.startsWith('#')) {
    pushToken(out, 'comment', trimmed);
    return out;
  }

  if (family === 'toml' && trimmed.startsWith('[')) {
    const close = trimmed.indexOf(']');
    if (close !== -1) {
      const endBracket = trimmed[close + 1] === ']' ? close + 2 : close + 1;
      pushToken(out, 'type', trimmed.slice(0, endBracket));
      if (endBracket < trimmed.length) {
        pushToken(out, 'plain', trimmed.slice(endBracket));
      }
      return out;
    }
  }

  let i = leadingSpaces;
  const sepChar = family === 'toml' ? '=' : ':';
  // Detect leading key before '=' or ':'
  const keyMatch =
    family === 'yaml'
      ? /^(- )?([A-Za-z0-9_.-]+)(\s*:)/.exec(trimmed)
      : /^([A-Za-z0-9_.-]+)(\s*=)/.exec(trimmed);
  if (keyMatch) {
    if (family === 'yaml') {
      if (keyMatch[1]) {
        pushToken(out, 'keyword', keyMatch[1]);
        i += keyMatch[1].length;
      }
      pushToken(out, 'property', keyMatch[2]);
      i += keyMatch[2].length;
      pushToken(out, 'plain', keyMatch[3]);
      i += keyMatch[3].length;
    } else {
      pushToken(out, 'property', keyMatch[1]);
      i += keyMatch[1].length;
      pushToken(out, 'plain', keyMatch[2]);
      i += keyMatch[2].length;
    }
  }

  while (i < line.length) {
    const ch = line[i];
    if (ch === '#') {
      pushToken(out, 'comment', line.slice(i));
      return out;
    }
    if (ch === '"' || ch === "'") {
      const end = readQuotedString(line, i, ch);
      pushToken(out, 'string', line.slice(i, end));
      i = end;
      continue;
    }
    if (isDigit(ch) || (ch === '-' && line[i + 1] && isDigit(line[i + 1]))) {
      const start = i;
      if (ch === '-') i += 1;
      const end = readNumberLiteral(line, i);
      pushToken(out, 'number', line.slice(start, end));
      i = end;
      continue;
    }
    if (isIdentStart(ch)) {
      let end = i + 1;
      while (end < line.length && isIdentChar(line[end])) end += 1;
      const word = line.slice(i, end);
      if (word === 'true' || word === 'false' || word === 'null' || word === 'yes' || word === 'no') {
        pushToken(out, 'keyword', word);
      } else if (line[end] === sepChar) {
        pushToken(out, 'property', word);
      } else {
        pushToken(out, 'plain', word);
      }
      i = end;
      continue;
    }
    pushToken(out, 'plain', ch);
    i += 1;
  }
  return out;
}

function tokenizeCodeLine(
  line: string,
  family: LangFamily,
  state: { inComment: boolean },
): SyntaxToken[] {
  if (family === 'plain') return [{ type: 'plain', text: line }];
  if (family === 'json') return tokenizeJsonLine(line);
  if (family === 'html') return tokenizeHtmlLine(line, state);
  if (family === 'css') return tokenizeCssLine(line, state);
  if (family === 'toml' || family === 'yaml') return tokenizeTomlOrYamlLine(line, family);

  const hashComments = family === 'py' || family === 'sh';
  const slashComments = family === 'js' || family === 'rs' || family === 'swift';
  const kwSet =
    family === 'js'
      ? JS_KEYWORDS
      : family === 'rs'
        ? RUST_KEYWORDS
        : family === 'py'
          ? PY_KEYWORDS
          : family === 'swift'
            ? SWIFT_KEYWORDS
            : SH_KEYWORDS;
  const typeSet =
    family === 'js'
      ? JS_TYPES
      : family === 'rs'
        ? RUST_TYPES
        : family === 'py'
          ? PY_TYPES
          : family === 'swift'
            ? SWIFT_TYPES
            : null;

  const out: SyntaxToken[] = [];
  let i = 0;

  while (i < line.length) {
    if (slashComments && state.inComment) {
      const closeIdx = line.indexOf('*/', i);
      if (closeIdx === -1) {
        pushToken(out, 'comment', line.slice(i));
        return out;
      }
      pushToken(out, 'comment', line.slice(i, closeIdx + 2));
      state.inComment = false;
      i = closeIdx + 2;
      continue;
    }

    if (slashComments && line.startsWith('/*', i)) {
      const closeIdx = line.indexOf('*/', i + 2);
      if (closeIdx === -1) {
        pushToken(out, 'comment', line.slice(i));
        state.inComment = true;
        return out;
      }
      pushToken(out, 'comment', line.slice(i, closeIdx + 2));
      i = closeIdx + 2;
      continue;
    }

    if (slashComments && line.startsWith('//', i)) {
      pushToken(out, 'comment', line.slice(i));
      return out;
    }

    if (hashComments && line[i] === '#') {
      pushToken(out, 'comment', line.slice(i));
      return out;
    }

    const ch = line[i];

    // Rust attributes #[...] or #![...]
    if (family === 'rs' && ch === '#' && (line[i + 1] === '[' || (line[i + 1] === '!' && line[i + 2] === '['))) {
      const close = line.indexOf(']', i);
      const end = close === -1 ? line.length : close + 1;
      pushToken(out, 'type', line.slice(i, end));
      i = end;
      continue;
    }

    // Decorators / attributes (@Component, @MainActor, @property)
    if ((family === 'js' || family === 'py' || family === 'swift') && ch === '@' && line[i + 1] && isIdentStart(line[i + 1])) {
      let end = i + 2;
      while (end < line.length && isIdentChar(line[end])) end += 1;
      pushToken(out, 'type', line.slice(i, end));
      i = end;
      continue;
    }

    // Shell variables $VAR / ${VAR}
    if (family === 'sh' && ch === '$') {
      let end = i + 1;
      if (line[end] === '{') {
        const close = line.indexOf('}', end);
        end = close === -1 ? line.length : close + 1;
      } else {
        while (end < line.length && /[A-Za-z0-9_?@#*]/.test(line[end])) end += 1;
      }
      pushToken(out, 'property', line.slice(i, end));
      i = end;
      continue;
    }

    // Strings
    if (ch === '"' || ch === "'" || (ch === '`' && (family === 'js' || family === 'sh'))) {
      // Avoid breaking Rust lifetimes like `'a` or `'static`
      if (family === 'rs' && ch === "'") {
        const next = line[i + 1];
        if (next && isIdentStart(next) && line[i + 2] !== "'") {
          let end = i + 2;
          while (end < line.length && isIdentChar(line[end])) end += 1;
          pushToken(out, 'type', line.slice(i, end));
          i = end;
          continue;
        }
      }
      const end = readQuotedString(line, i, ch);
      pushToken(out, 'string', line.slice(i, end));
      i = end;
      continue;
    }

    // Numbers
    if (isDigit(ch)) {
      const end = readNumberLiteral(line, i);
      pushToken(out, 'number', line.slice(i, end));
      i = end;
      continue;
    }

    // Identifiers, keywords, types, Rust macros
    if (isIdentStart(ch)) {
      let end = i + 1;
      while (end < line.length && isIdentChar(line[end])) end += 1;
      const word = line.slice(i, end);
      if (family === 'rs' && line[end] === '!') {
        pushToken(out, 'type', `${word}!`);
        i = end + 1;
        continue;
      }
      if (kwSet.has(word)) {
        pushToken(out, 'keyword', word);
      } else if (typeSet?.has(word)) {
        pushToken(out, 'type', word);
      } else if (
        (family === 'js' || family === 'rs' || family === 'py' || family === 'swift') &&
        word.length > 1 &&
        word[0] >= 'A' &&
        word[0] <= 'Z' &&
        /[a-z]/.test(word)
      ) {
        pushToken(out, 'type', word);
      } else {
        pushToken(out, 'plain', word);
      }
      i = end;
      continue;
    }

    pushToken(out, 'plain', ch);
    i += 1;
  }

  return out;
}

function tokenizeAllLines(lines: string[], ext: string): SyntaxToken[][] {
  const family = resolveLangFamily(ext);
  if (family === 'plain' || lines.length > MAX_HIGHLIGHT_LINES) {
    return lines.map((line) => [{ type: 'plain', text: line }]);
  }
  const state = { inComment: false };
  return lines.map((line) => {
    if (line.length > MAX_HIGHLIGHT_LINE_LENGTH) {
      return [{ type: 'plain', text: line }];
    }
    return tokenizeCodeLine(line, family, state);
  });
}

function renderHighlightedLine(
  tokens: SyntaxToken[],
  lineMatches: FindMatch[] | undefined,
  activeMatchIndex: number,
): React.ReactNode {
  if (!lineMatches || lineMatches.length === 0) {
    if (tokens.length === 0 || (tokens.length === 1 && tokens[0].text === '')) {
      return ' ';
    }
    return tokens.map((tok, idx) =>
      tok.type === 'plain' ? (
        <React.Fragment key={idx}>{tok.text}</React.Fragment>
      ) : (
        <span key={idx} className={`fp-tok-${tok.type}`}>
          {tok.text}
        </span>
      ),
    );
  }

  const pieces: React.ReactNode[] = [];
  let cursor = 0;
  let mIdx = 0;

  tokens.forEach((tok, tokIdx) => {
    const tokStart = cursor;
    const tokEnd = tokStart + tok.text.length;
    cursor = tokEnd;

    let pos = tokStart;
    while (pos < tokEnd) {
      while (mIdx < lineMatches.length && lineMatches[mIdx].end <= pos) {
        mIdx += 1;
      }
      const match = lineMatches[mIdx];
      if (!match || match.start >= tokEnd) {
        const chunk = tok.text.slice(pos - tokStart);
        pieces.push(
          tok.type === 'plain' ? (
            <React.Fragment key={`${tokIdx}-${pos}`}>{chunk}</React.Fragment>
          ) : (
            <span key={`${tokIdx}-${pos}`} className={`fp-tok-${tok.type}`}>
              {chunk}
            </span>
          ),
        );
        break;
      }

      if (match.start > pos) {
        const before = tok.text.slice(pos - tokStart, match.start - tokStart);
        pieces.push(
          tok.type === 'plain' ? (
            <React.Fragment key={`${tokIdx}-${pos}-pre`}>{before}</React.Fragment>
          ) : (
            <span key={`${tokIdx}-${pos}-pre`} className={`fp-tok-${tok.type}`}>
              {before}
            </span>
          ),
        );
        pos = match.start;
      }

      const segEnd = Math.min(tokEnd, match.end);
      const hitText = tok.text.slice(pos - tokStart, segEnd - tokStart);
      const isActive = match.matchIndex === activeMatchIndex;
      pieces.push(
        <mark
          key={`${tokIdx}-${pos}-hit-${match.matchIndex}`}
          className={`fp-find-mark ${isActive ? 'active' : ''}`}
          data-find-active={isActive && pos === match.start ? 'true' : undefined}
        >
          {tok.type === 'plain' ? hitText : <span className={`fp-tok-${tok.type}`}>{hitText}</span>}
        </mark>,
      );
      pos = segEnd;
    }
  });

  return pieces.length > 0 ? pieces : ' ';
}

/* ── Collapsible JSON Tree Viewer ── */
function JsonNodeRow({
  label,
  value,
  depth,
  expandSignal,
}: {
  label?: string;
  value: unknown;
  depth: number;
  expandSignal: { mode: 'default' | 'all' | 'collapse'; rev: number };
}) {
  const isArray = Array.isArray(value);
  const isObject = value !== null && typeof value === 'object' && !isArray;
  const isBranch = isArray || isObject;

  const [open, setOpen] = useState(() => depth < 2);
  const [visibleLimit, setVisibleLimit] = useState(200);

  useEffect(() => {
    if (expandSignal.rev === 0) return;
    if (expandSignal.mode === 'all') setOpen(true);
    else if (expandSignal.mode === 'collapse') setOpen(depth === 0);
    else setOpen(depth < 2);
  }, [expandSignal, depth]);

  const indentStyle = { paddingLeft: depth > 0 ? `${depth * 14}px` : undefined };

  if (!isBranch) {
    let valNode: React.ReactNode;
    if (typeof value === 'string') {
      valNode = <span className="fp-tok-string">{JSON.stringify(value)}</span>;
    } else if (typeof value === 'number') {
      valNode = <span className="fp-tok-number">{String(value)}</span>;
    } else if (typeof value === 'boolean' || value === null) {
      valNode = <span className="fp-tok-keyword">{String(value)}</span>;
    } else {
      valNode = <span>{String(value)}</span>;
    }

    return (
      <div className="fp-json-row" style={indentStyle}>
        <span style={{ width: 16, flexShrink: 0 }} />
        <span>
          {label !== undefined && (
            <>
              <span className="fp-tok-property">{JSON.stringify(label)}</span>
              <span>: </span>
            </>
          )}
          {valNode}
        </span>
      </div>
    );
  }

  const entries: Array<[string, unknown]> = isArray
    ? (value as unknown[]).map((item, idx) => [String(idx), item])
    : Object.entries(value as Record<string, unknown>);
  const count = entries.length;
  const openChar = isArray ? '[' : '{';
  const closeChar = isArray ? ']' : '}';

  if (count === 0) {
    return (
      <div className="fp-json-row" style={indentStyle}>
        <span style={{ width: 16, flexShrink: 0 }} />
        <span>
          {label !== undefined && (
            <>
              <span className="fp-tok-property">{JSON.stringify(label)}</span>
              <span>: </span>
            </>
          )}
          <span>{openChar}{closeChar}</span>
        </span>
      </div>
    );
  }

  const shownEntries = entries.slice(0, visibleLimit);
  const remaining = entries.length - shownEntries.length;

  return (
    <div>
      <div className="fp-json-row" style={indentStyle}>
        <button
          type="button"
          className="fp-json-toggle"
          aria-label={open ? '折叠节点' : '展开节点'}
          onClick={() => setOpen((v) => !v)}
        >
          {open ? (
            <ChevronDown size={11} strokeWidth={1.8} trigger="none" />
          ) : (
            <ChevronRight size={11} strokeWidth={1.8} trigger="none" />
          )}
        </button>
        <span>
          {label !== undefined && (
            <>
              <span className="fp-tok-property">{JSON.stringify(label)}</span>
              <span>: </span>
            </>
          )}
          <span>{openChar}</span>
          {!open && (
            <span
              className="fp-json-summary"
              onClick={() => setOpen(true)}
            >
              {isArray ? ` ${count} 项 ` : ` ${count} 键 `}
            </span>
          )}
          {!open && <span>{closeChar}</span>}
        </span>
      </div>

      {open && (
        <div>
          {shownEntries.map(([k, v]) => (
            <JsonNodeRow
              key={k}
              label={isArray ? undefined : k}
              value={v}
              depth={depth + 1}
              expandSignal={expandSignal}
            />
          ))}
          {remaining > 0 && (
            <div className="fp-json-row" style={{ paddingLeft: `${(depth + 1) * 14 + 20}px` }}>
              <button
                type="button"
                className="fp-action-pill"
                onClick={() => setVisibleLimit((cur) => cur + 200)}
              >
                展开剩余 {remaining} 项
              </button>
            </div>
          )}
          <div className="fp-json-row" style={indentStyle}>
            <span style={{ width: 16, flexShrink: 0 }} />
            <span>{closeChar}</span>
          </div>
        </div>
      )}
    </div>
  );
}

/* ── Workspace Tree Helpers ── */
function buildTreeHierarchy(nodes: WorkspaceTreeNode[]): TreeBranchNode[] {
  const byRel = new Map<string, TreeBranchNode>();
  const roots: TreeBranchNode[] = [];

  for (const node of nodes) {
    byRel.set(node.relativePath, { node, children: [] });
  }

  for (const node of nodes) {
    const branch = byRel.get(node.relativePath)!;
    const slashIdx = node.relativePath.lastIndexOf('/');
    const parentRel = slashIdx > 0 ? node.relativePath.slice(0, slashIdx) : '';
    const parent = parentRel ? byRel.get(parentRel) : undefined;
    if (parent) {
      parent.children.push(branch);
    } else {
      roots.push(branch);
    }
  }

  const sortBranches = (list: TreeBranchNode[]) => {
    list.sort((a, b) => {
      if (a.node.isDirectory !== b.node.isDirectory) {
        return a.node.isDirectory ? -1 : 1;
      }
      return a.node.name.toLowerCase().localeCompare(b.node.name.toLowerCase());
    });
    for (const item of list) {
      if (item.children.length > 0) sortBranches(item.children);
    }
  };
  sortBranches(roots);
  return roots;
}

function renderFileGlyph(name: string, isDirectory: boolean, isOpen = false) {
  if (isDirectory) {
    return isOpen ? (
      <FolderOpen size={13} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
    ) : (
      <Folder size={13} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
    );
  }
  const ext = resolveExtension(name);
  if (ext === 'json') return <Braces size={12.5} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
  if (ext === 'csv' || ext === 'tsv') {
    return <FileSpreadsheet size={12.5} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
  }
  if (ext === 'html' || ext === 'htm') {
    return <Globe size={12.5} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
  }
  if (['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'svg'].includes(ext)) {
    return <Image size={12.5} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
  }
  if (['ts', 'tsx', 'js', 'jsx', 'rs', 'py', 'swift', 'css', 'sh', 'toml', 'yaml', 'yml'].includes(ext)) {
    return <FileCode size={12.5} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
  }
  return <FileText size={12.5} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
}

export function FilePreviewPanel({
  files,
  activeFileId,
  repoPath,
  onSelectFile,
  onCloseFile,
  onReloadFile,
  onOpenFile,
  onNotify,
  onListTree,
  onWriteFile,
  onReferenceInChat,
  treeRefreshNonce = 0,
}: FilePreviewPanelProps) {
  const hasTreeSupport = Boolean(repoPath && onListTree);

  const [viewMode, setViewMode] = useState<'preview' | 'source'>('preview');
  const [copiedKey, setCopiedKey] = useState<'path' | 'content' | null>(null);

  // Collapsible Workspace File Tree state (docked on right, collapsed by default for unobstructed reading)
  const [treeOpen, setTreeOpen] = useState<boolean>(false);
  const [treeLoading, setTreeLoading] = useState(false);
  const [treeError, setTreeError] = useState<string | null>(null);
  const [treeNodes, setTreeNodes] = useState<WorkspaceTreeNode[]>([]);
  const [treeTruncated, setTreeTruncated] = useState(false);
  const [treeFilter, setTreeFilter] = useState('');
  const [treeRefreshSeq, setTreeRefreshSeq] = useState(0);
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(() => new Set());

  // In-file Find (⌘F) state
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [findCursor, setFindCursor] = useState(0);

  // Interactive line selection (for `#L10-L20` `@引用到对话`)
  const [selectedLines, setSelectedLines] = useState<{ start: number; end: number } | null>(null);

  // Inline Edit & Save mode state
  const [isEditing, setIsEditing] = useState(false);
  const [draftContent, setDraftContent] = useState('');
  const [saving, setSaving] = useState(false);

  // JSON expand/collapse toolbar signal
  const [jsonExpandSignal, setJsonExpandSignal] = useState<{
    mode: 'default' | 'all' | 'collapse';
    rev: number;
  }>({ mode: 'default', rev: 0 });

  const shellRef = useRef<HTMLDivElement | null>(null);
  const codeContainerRef = useRef<HTMLDivElement | null>(null);
  const findInputRef = useRef<HTMLInputElement | null>(null);
  const editorRef = useRef<HTMLTextAreaElement | null>(null);

  const activeItem = useMemo(
    () => files.find((f) => f.id === activeFileId) ?? files[files.length - 1] ?? null,
    [files, activeFileId],
  );

  const data = activeItem?.data ?? null;
  const fileExt = useMemo(
    () => (data ? resolveExtension(data.name, data.ext) : ''),
    [data?.name, data?.ext],
  );
  const richFormat = useMemo(() => detectRichFormat(data), [data]);
  const isTextLike = Boolean(
    data &&
      (data.kind === 'code' ||
        data.kind === 'markdown' ||
        (richFormat === 'svg' && Boolean(data.content))),
  );
  const showSource = !richFormat || viewMode === 'source';
  const canEdit = Boolean(
    onWriteFile &&
      data &&
      (data.kind === 'code' || data.kind === 'markdown') &&
      !data.truncated,
  );
  const isDirty = isEditing && draftContent !== (data?.content ?? '');

  // Collapse file tree cleanly if workspace tree support disappears
  useEffect(() => {
    if (!hasTreeSupport) {
      setTreeOpen(false);
    }
  }, [hasTreeSupport]);

  // Refresh workspace tree cleanly when live file watcher detects changes
  useEffect(() => {
    if (treeRefreshNonce > 0) {
      setTreeRefreshSeq((n) => n + 1);
    }
  }, [treeRefreshNonce]);

  // Auto-load workspace tree when repoPath & onListTree are present
  useEffect(() => {
    if (!repoPath || !onListTree) {
      setTreeNodes([]);
      setTreeTruncated(false);
      setTreeError(null);
      return;
    }
    let cancelled = false;
    setTreeLoading(true);
    setTreeError(null);
    onListTree(repoPath)
      .then((res) => {
        if (cancelled) return;
        setTreeNodes(Array.isArray(res.nodes) ? res.nodes : []);
        setTreeTruncated(Boolean(res.truncated));
      })
      .catch((err) => {
        if (cancelled) return;
        setTreeError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) setTreeLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [repoPath, onListTree, treeRefreshSeq]);

  // Reset per-file transient UI states when switching active file
  useEffect(() => {
    const hasLineTarget = activeItem?.data?.startLine != null;
    setViewMode(hasLineTarget ? 'source' : 'preview');
    setIsEditing(false);
    setDraftContent(activeItem?.data?.content ?? '');
    setSelectedLines(null);
    setFindCursor(0);
    setJsonExpandSignal({ mode: 'default', rev: 0 });
  }, [activeItem?.id]);

  // If a `#L10-L20` link finishes loading asynchronously, jump straight to source view
  useEffect(() => {
    if (data?.startLine != null) {
      setViewMode('source');
    }
  }, [activeItem?.id, data?.path, data?.startLine]);

  // Auto-expand ancestor folders of the active file in the workspace tree
  useEffect(() => {
    if (!repoPath || !data?.path) return;
    const rel = formatRelativePath(data.path, repoPath);
    if (!rel || rel === '.' || rel.startsWith('/')) return;
    const segs = rel.split('/');
    if (segs.length <= 1) return;
    setExpandedDirs((prev) => {
      const next = new Set(prev);
      let acc = '';
      for (let i = 0; i < segs.length - 1; i += 1) {
        acc = acc ? `${acc}/${segs[i]}` : segs[i];
        next.add(acc);
      }
      return next;
    });
  }, [repoPath, data?.path]);

  // Raw source text (decodes SVG data URI if needed)
  const sourceText = useMemo(() => {
    if (!data?.content) return '';
    if (richFormat === 'svg') return extractSvgSourceText(data.content);
    return data.content;
  }, [data?.content, richFormat]);

  const codeLines = useMemo(() => {
    if (!sourceText) return [];
    return sourceText.replace(/\r\n/g, '\n').split('\n');
  }, [sourceText]);

  const tokenizedLines = useMemo(
    () => tokenizeAllLines(codeLines, fileExt),
    [codeLines, fileExt],
  );

  // In-file Find matches (case-insensitive)
  const findMatches = useMemo<FindMatch[]>(() => {
    const q = findQuery.trim().toLowerCase();
    if (!findOpen || !q || codeLines.length === 0) return [];
    const results: FindMatch[] = [];
    for (let li = 0; li < codeLines.length; li += 1) {
      const lower = codeLines[li].toLowerCase();
      let from = 0;
      while (from <= lower.length - q.length) {
        const idx = lower.indexOf(q, from);
        if (idx === -1) break;
        results.push({
          lineIndex: li,
          start: idx,
          end: idx + q.length,
          matchIndex: results.length,
        });
        if (results.length >= MAX_FIND_MATCHES) return results;
        from = idx + Math.max(1, q.length);
      }
    }
    return results;
  }, [findOpen, findQuery, codeLines]);

  const matchesByLine = useMemo(() => {
    const map = new Map<number, FindMatch[]>();
    for (const m of findMatches) {
      const list = map.get(m.lineIndex);
      if (list) list.push(m);
      else map.set(m.lineIndex, [m]);
    }
    return map;
  }, [findMatches]);

  const safeFindCursor = findMatches.length > 0 ? findCursor % findMatches.length : 0;

  useEffect(() => {
    if (findMatches.length === 0) {
      setFindCursor(0);
    } else if (findCursor >= findMatches.length) {
      setFindCursor(0);
    }
  }, [findMatches.length, findCursor]);

  // Smoothly scroll highlighted `#L10-L20` line into view
  useEffect(() => {
    const startLine = data?.startLine;
    if (!startLine || !showSource || isEditing) return;
    const container = codeContainerRef.current;
    if (!container) return;
    const raf = requestAnimationFrame(() => {
      const target = container.querySelector<HTMLElement>(`[data-line="${startLine}"]`);
      if (target) {
        target.scrollIntoView({ block: 'center', behavior: 'smooth' });
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [data?.path, data?.startLine, data?.endLine, showSource, isEditing]);

  // Scroll active Find match into view
  useEffect(() => {
    if (!findOpen || findMatches.length === 0 || !showSource || isEditing) return;
    const container = codeContainerRef.current;
    if (!container) return;
    const raf = requestAnimationFrame(() => {
      const activeMark = container.querySelector<HTMLElement>('[data-find-active="true"]');
      if (activeMark) {
        activeMark.scrollIntoView({ block: 'center', behavior: 'smooth' });
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [findOpen, safeFindCursor, findMatches.length, showSource, isEditing]);

  // Parsed rich previews
  const parsedCsv = useMemo(() => {
    if (richFormat !== 'csv' && richFormat !== 'tsv') return null;
    return parseDelimitedTable(sourceText, richFormat === 'tsv' ? '\t' : ',', MAX_CSV_PREVIEW_ROWS);
  }, [richFormat, sourceText]);

  const parsedJson = useMemo(() => {
    if (richFormat !== 'json') return null;
    try {
      const value = JSON.parse(sourceText);
      const summary = Array.isArray(value)
        ? `数组 · ${value.length} 项`
        : value !== null && typeof value === 'object'
          ? `对象 · ${Object.keys(value as Record<string, unknown>).length} 键`
          : typeof value;
      return { valid: true as const, value, summary };
    } catch (err) {
      return {
        valid: false as const,
        error: err instanceof Error ? err.message : String(err),
      };
    }
  }, [richFormat, sourceText]);

  const svgDataUri = useMemo(() => {
    if (richFormat !== 'svg' || !data?.content) return null;
    return toSvgDataUri(data.content);
  }, [richFormat, data?.content]);

  // Workspace tree hierarchy & instant filename filter
  const treeHierarchy = useMemo(() => buildTreeHierarchy(treeNodes), [treeNodes]);

  const filteredTreeFiles = useMemo(() => {
    const q = treeFilter.trim().toLowerCase();
    if (!q) return [];
    const terms = q.split(/\s+/).filter(Boolean);
    const hits: Array<{ node: WorkspaceTreeNode; score: number }> = [];
    for (const node of treeNodes) {
      if (node.isDirectory) continue;
      const nameLower = node.name.toLowerCase();
      const relLower = node.relativePath.toLowerCase();
      let matched = true;
      let score = 0;
      for (const term of terms) {
        const nameIdx = nameLower.indexOf(term);
        const relIdx = relLower.indexOf(term);
        if (nameIdx !== -1) {
          score += nameLower === term ? 1000 : nameIdx === 0 ? 700 : 450 - nameIdx * 2;
        } else if (relIdx !== -1) {
          score += 220 - relIdx;
        } else {
          matched = false;
          break;
        }
      }
      if (matched) {
        hits.push({ node, score: score - node.depth * 4 });
      }
    }
    hits.sort((a, b) => b.score - a.score || a.node.relativePath.length - b.node.relativePath.length);
    return hits.slice(0, 120).map((h) => h.node);
  }, [treeNodes, treeFilter]);

  const openFindBar = useCallback(() => {
    if (!isTextLike) return;
    if (richFormat && viewMode === 'preview') {
      setViewMode('source');
    }
    setFindOpen(true);
    requestAnimationFrame(() => {
      findInputRef.current?.focus();
      findInputRef.current?.select();
    });
  }, [isTextLike, richFormat, viewMode]);

  const stepFind = useCallback(
    (delta: number) => {
      if (findMatches.length === 0) return;
      setFindCursor((cur) => (cur + delta + findMatches.length) % findMatches.length);
    },
    [findMatches.length],
  );

  const handleSaveEdit = useCallback(async () => {
    if (!onWriteFile || !data || !activeItem || saving) return;
    const byteLen = new TextEncoder().encode(draftContent).length;
    if (byteLen > MAX_EDIT_WRITE_BYTES) {
      onNotify(`文件超过 2 MiB 安全写入上限（当前 ${formatByteSize(byteLen)}）`, 'amber');
      return;
    }
    setSaving(true);
    try {
      const written = await onWriteFile(data.path, draftContent, repoPath);
      onNotify(`已保存 ${data.name}（${formatByteSize(written)}）`, 'emerald');
      setIsEditing(false);
      onReloadFile(activeItem);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify(`保存失败：${msg}`, 'amber');
    } finally {
      setSaving(false);
    }
  }, [onWriteFile, data, activeItem, saving, draftContent, repoPath, onNotify, onReloadFile]);

  const handleStartEdit = useCallback(() => {
    if (!canEdit || !data) return;
    setDraftContent(data.content ?? '');
    setFindOpen(false);
    setIsEditing(true);
    requestAnimationFrame(() => {
      editorRef.current?.focus();
    });
  }, [canEdit, data]);

  const handleCancelEdit = useCallback(() => {
    setIsEditing(false);
    setDraftContent(data?.content ?? '');
  }, [data?.content]);

  // Global keyboard shortcuts: ⌘F (in-file find) & ⌘S (save in edit mode)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (!mod || e.altKey) return;
      const key = e.key.toLowerCase();

      if (key === 's' && isEditing) {
        e.preventDefault();
        void handleSaveEdit();
        return;
      }

      if (key === 'f' && isTextLike && !isEditing) {
        const target = e.target as HTMLElement | null;
        const insidePanel = Boolean(target && shellRef.current?.contains(target));
        const inExternalInput =
          !insidePanel &&
          target &&
          (target.tagName === 'INPUT' ||
            target.tagName === 'TEXTAREA' ||
            target.isContentEditable);
        if (inExternalInput) return;
        e.preventDefault();
        openFindBar();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [isEditing, isTextLike, handleSaveEdit, openFindBar]);

  const handleCopy = (kind: 'path' | 'content') => {
    const val =
      kind === 'path'
        ? data?.path ?? activeItem?.requestPath ?? ''
        : isEditing
          ? draftContent
          : sourceText;
    if (!val) return;
    navigator.clipboard?.writeText(val).catch(() => {});
    setCopiedKey(kind);
    onNotify(kind === 'path' ? '已复制文件路径' : '已复制文件内容', 'emerald');
    window.setTimeout(() => setCopiedKey((cur) => (cur === kind ? null : cur)), 1400);
  };

  // Active line range: manual selection overrides initial `#L10-L20` link range
  const activeStartLine = selectedLines?.start ?? data?.startLine ?? null;
  const activeEndLine = selectedLines?.end ?? data?.endLine ?? activeStartLine;

  const handleLineNumberClick = (ln: number, shiftKey: boolean) => {
    setSelectedLines((prev) => {
      if (shiftKey && prev) {
        const start = Math.min(prev.start, ln);
        const end = Math.max(prev.start, ln);
        return { start, end };
      }
      if (prev && prev.start === ln && prev.end === ln) {
        return null;
      }
      return { start: ln, end: ln };
    });
  };

  const handleReferenceInChat = () => {
    if (!onReferenceInChat || !activeItem) return;
    const rawPath = data?.path || activeItem.requestPath.replace(/^file:\/\//i, '').split('#')[0];
    const relPath = formatRelativePath(rawPath, repoPath);
    const mention =
      activeStartLine != null
        ? activeEndLine != null && activeEndLine > activeStartLine
          ? `@${relPath}#L${activeStartLine}-L${activeEndLine}`
          : `@${relPath}#L${activeStartLine}`
        : `@${relPath}`;
    onReferenceInChat(mention);
    onNotify(`已引用到对话：${mention}`, 'emerald');
  };

  const toggleDirExpanded = (relPath: string) => {
    setExpandedDirs((prev) => {
      const next = new Set(prev);
      if (next.has(relPath)) next.delete(relPath);
      else next.add(relPath);
      return next;
    });
  };

  const renderTreeBranches = (branches: TreeBranchNode[], depth = 0): React.ReactNode =>
    branches.map((branch) => {
      const { node, children } = branch;
      const expanded = expandedDirs.has(node.relativePath);
      const isActive = Boolean(data?.path && node.path === data.path);
      const indentPx = 8 + depth * 13;

      if (node.isDirectory) {
        return (
          <React.Fragment key={node.relativePath}>
            <button
              type="button"
              className={`fp-tree-row ${isActive ? 'active' : ''}`}
              style={{ paddingLeft: `${indentPx}px` }}
              title={node.relativePath}
              onClick={() => toggleDirExpanded(node.relativePath)}
              onDoubleClick={() => onOpenFile(node.path)}
            >
              <span className="fp-tree-caret">
                {expanded ? (
                  <ChevronDown size={11} strokeWidth={1.7} trigger="none" />
                ) : (
                  <ChevronRight size={11} strokeWidth={1.7} trigger="none" />
                )}
              </span>
              {renderFileGlyph(node.name, true, expanded)}
              <span className="fp-tree-name">{node.name}</span>
            </button>
            {expanded && children.length > 0 && renderTreeBranches(children, depth + 1)}
          </React.Fragment>
        );
      }

      return (
        <button
          key={node.relativePath}
          type="button"
          className={`fp-tree-row ${isActive ? 'active' : ''}`}
          style={{ paddingLeft: `${indentPx + 14}px` }}
          title={`${node.relativePath} (${formatByteSize(node.size)})`}
          onClick={() => onOpenFile(node.path)}
        >
          {renderFileGlyph(node.name, false)}
          <span className="fp-tree-name">{node.name}</span>
        </button>
      );
    });

  const treeSidebar = hasTreeSupport && treeOpen && (
    <aside className="fp-tree-pane" aria-label="工作区文件树">
      <div className="fp-tree-head">
        <span className="fp-tree-title" title={repoPath}>
          {repoPath ? basenameOf(repoPath) : '工作区文件'}
        </span>
        <div style={{ display: 'flex', alignItems: 'center', gap: 2 }}>
          <button
            type="button"
            className="icon-btn xs"
            title="刷新文件树"
            aria-label="刷新文件树"
            onClick={() => setTreeRefreshSeq((n) => n + 1)}
          >
            <RotateCw
              size={11}
              strokeWidth={1.6}
              className={treeLoading ? 'run-icon' : ''}
              trigger="none"
            />
          </button>
          <button
            type="button"
            className="icon-btn xs"
            title="收起文件树"
            aria-label="收起文件树"
            onClick={() => setTreeOpen(false)}
          >
            <PanelRightClose size={12} strokeWidth={1.6} trigger="none" />
          </button>
        </div>
      </div>

      <div className="fp-tree-search-wrap">
        <span className="fp-tree-search-icon">
          <Search size={11.5} strokeWidth={1.7} trigger="none" />
        </span>
        <input
          type="text"
          className="fp-tree-search"
          value={treeFilter}
          onChange={(e) => setTreeFilter(e.target.value)}
          placeholder="筛选文件名…"
          aria-label="筛选工作区文件"
        />
        {treeFilter && (
          <button
            type="button"
            className="fp-tree-search-clear"
            aria-label="清空筛选"
            onClick={() => setTreeFilter('')}
          >
            <X size={10} strokeWidth={1.8} trigger="none" />
          </button>
        )}
      </div>

      <div className="fp-tree-scroll">
        {treeLoading && treeNodes.length === 0 ? (
          <div className="stage-empty-state" style={{ padding: '24px 12px' }}>
            <LoaderCircle className="run-icon" size={16} strokeWidth={1.6} trigger="none" />
            <div className="stage-empty-sub">正在扫描工作区…</div>
          </div>
        ) : treeError ? (
          <div className="stage-empty-state" style={{ padding: '20px 12px' }}>
            <div className="stage-empty-sub" style={{ color: 'var(--warn-ink)' }}>
              {treeError}
            </div>
            <button
              type="button"
              className="fp-action-pill"
              onClick={() => setTreeRefreshSeq((n) => n + 1)}
            >
              重试
            </button>
          </div>
        ) : treeFilter.trim() ? (
          filteredTreeFiles.length === 0 ? (
            <div className="stage-empty-sub" style={{ padding: '18px 10px', textAlign: 'center' }}>
              未找到匹配文件
            </div>
          ) : (
            filteredTreeFiles.map((node) => {
              const isActive = Boolean(data?.path && node.path === data.path);
              const dirPart = node.relativePath.includes('/')
                ? node.relativePath.slice(0, node.relativePath.lastIndexOf('/'))
                : '.';
              return (
                <button
                  key={node.relativePath}
                  type="button"
                  className={`fp-tree-row search-hit ${isActive ? 'active' : ''}`}
                  title={node.relativePath}
                  onClick={() => onOpenFile(node.path)}
                >
                  <span className="fp-tree-hit-top">
                    {renderFileGlyph(node.name, false)}
                    <span className="fp-tree-name">{node.name}</span>
                  </span>
                  <span className="fp-tree-sub mono">{dirPart}</span>
                </button>
              );
            })
          )
        ) : treeHierarchy.length === 0 ? (
          <div className="stage-empty-sub" style={{ padding: '18px 10px', textAlign: 'center' }}>
            工作区暂无可展示文件
          </div>
        ) : (
          renderTreeBranches(treeHierarchy)
        )}
      </div>

      {treeTruncated && (
        <div className="fp-tree-foot">仅展示前 {treeNodes.length} 项</div>
      )}
    </aside>
  );

  // Empty state (no open file yet) — still preserves tree explorer if enabled!
  if (!activeItem) {
    return (
      <div className="file-preview-shell" ref={shellRef} tabIndex={-1}>
        <style>{FP_FALLBACK_CSS}</style>
        <div className="fp-workspace-layout">
          <div className="fp-main-pane">
            {hasTreeSupport && !treeOpen && (
              <div className="fp-empty-toolbar">
                <button
                  type="button"
                  className="fp-action-pill"
                  onClick={() => setTreeOpen(true)}
                >
                  <PanelRightOpen size={12} strokeWidth={1.6} trigger="none" />
                  <span>工作区文件树</span>
                </button>
              </div>
            )}
            <div className="stage-empty-state">
              <FileText size={26} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
              <div className="stage-empty-title">暂无打开的文件</div>
              <div className="stage-empty-sub">
                {hasTreeSupport
                  ? '点击右上角「工作区文件树」选择文件，或点击对话中的文件链接直接查看与编辑。'
                  : '点击对话中的文件链接或附件，即可直接在右侧栏查看。'}
              </div>
            </div>
          </div>
          {treeSidebar}
        </div>
      </div>
    );
  }

  const displayName =
    data?.name ||
    activeItem.requestPath.replace(/^file:\/\//i, '').split('#')[0].split('/').filter(Boolean).pop() ||
    activeItem.requestPath;
  const fullTargetPath =
    data?.path || activeItem.requestPath.replace(/^file:\/\//i, '').split('#')[0];
  const displayPath = formatRelativePath(fullTargetPath, repoPath);
  const breadcrumbs = buildBreadcrumbs(fullTargetPath, repoPath);
  const lineRangeBadge =
    activeStartLine != null
      ? activeEndLine != null && activeEndLine > activeStartLine
        ? `L${activeStartLine}–L${activeEndLine}`
        : `L${activeStartLine}`
      : null;

  const richLabel =
    richFormat === 'markdown'
      ? 'Markdown'
      : richFormat === 'html'
        ? 'HTML'
        : richFormat === 'svg'
          ? 'SVG'
          : richFormat === 'csv'
            ? 'CSV'
            : richFormat === 'tsv'
              ? 'TSV'
              : richFormat === 'json'
                ? 'JSON'
                : fileExt
                  ? fileExt.toUpperCase()
                  : null;

  return (
    <div className="file-preview-shell" ref={shellRef} tabIndex={-1}>
      <style>{FP_FALLBACK_CSS}</style>

      {files.length > 1 && (
        <div className="file-preview-tabs" role="tablist" aria-label="已打开的文件">
          {files.map((item) => {
            const active = item.id === activeItem.id;
            const tabName =
              item.data?.name ||
              item.requestPath.replace(/^file:\/\//i, '').split('#')[0].split('/').filter(Boolean).pop() ||
              item.requestPath;
            return (
              <button
                key={item.id}
                type="button"
                role="tab"
                aria-selected={active}
                className={`file-preview-tab ${active ? 'active' : ''}`}
                title={item.data?.path || item.requestPath}
                onClick={() => onSelectFile(item.id)}
              >
                {item.data?.kind === 'directory' ? (
                  <Folder size={12} strokeWidth={1.6} trigger="none" />
                ) : item.data?.kind === 'image' ? (
                  <Image size={12} strokeWidth={1.6} trigger="none" />
                ) : (
                  <FileText size={12} strokeWidth={1.6} trigger="none" />
                )}
                <span className="file-preview-tab-name">{tabName}</span>
                {active && isDirty && <span className="fp-dirty-dot" title="有未保存更改" />}
                <span
                  className="file-preview-tab-close"
                  role="button"
                  aria-label={`关闭 ${tabName}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onCloseFile(item.id);
                  }}
                >
                  <X size={10} strokeWidth={1.6} trigger="none" />
                </span>
              </button>
            );
          })}
        </div>
      )}

      <div className="fp-workspace-layout">
        <div className="fp-main-pane">
          <div className="file-preview-head">
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0, flex: 1 }}>
              <div className="file-preview-meta">
                <div className="file-preview-title-row">
                  {data?.kind === 'directory' ? (
                    <Folder size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                  ) : data?.kind === 'image' || richFormat === 'svg' ? (
                    <Image size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                  ) : richFormat === 'csv' || richFormat === 'tsv' ? (
                    <Table size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                  ) : richFormat === 'json' ? (
                    <Braces size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                  ) : (
                    <FileCode size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                  )}
                  <span className="file-preview-name" title={data?.path || activeItem.requestPath}>
                    {displayName}
                  </span>
                  {isDirty && (
                    <span className="fp-dirty-dot" title="有未保存更改" aria-label="未保存" />
                  )}
                  {lineRangeBadge && (
                    <span className="file-preview-badge mono">{lineRangeBadge}</span>
                  )}
                  {data && data.kind !== 'directory' && (
                    <span className="file-preview-stat mono">
                      {data.lineCount > 0 ? `${data.lineCount} 行 · ` : ''}
                      {formatByteSize(data.size)}
                    </span>
                  )}
                </div>

                {/* Clickable Path Breadcrumbs */}
                <div
                  className="file-preview-path fp-breadcrumbs"
                  title={data?.path || activeItem.requestPath}
                >
                  {breadcrumbs.length > 0 ? (
                    breadcrumbs.map((crumb, idx) => (
                      <React.Fragment key={`${crumb.fullPath}-${idx}`}>
                        {idx > 0 && (
                          <span className="fp-crumb-sep" aria-hidden="true">
                            <ChevronRight size={10} strokeWidth={1.7} trigger="none" />
                          </span>
                        )}
                        {crumb.isLast ? (
                          <span className="fp-crumb-current">{crumb.label}</span>
                        ) : (
                          <button
                            type="button"
                            className="fp-crumb-btn"
                            title={`打开目录 ${crumb.fullPath}`}
                            onClick={() => onOpenFile(crumb.fullPath)}
                          >
                            {crumb.label}
                          </button>
                        )}
                      </React.Fragment>
                    ))
                  ) : (
                    <span className="mono">{displayPath}</span>
                  )}
                </div>
              </div>
            </div>

            <div className="file-preview-actions">
              {richFormat && !isEditing && (
                <div
                  className="slide-track recessed compact"
                  role="tablist"
                  aria-label={`${richLabel ?? '文件'} 视图模式`}
                >
                  <button
                    type="button"
                    role="tab"
                    aria-selected={viewMode === 'preview'}
                    className={`slide-item ${viewMode === 'preview' ? 'active' : ''}`}
                    onClick={() => setViewMode('preview')}
                  >
                    <Eye size={12} strokeWidth={1.6} trigger="none" />
                    <span>预览</span>
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={viewMode === 'source'}
                    className={`slide-item ${viewMode === 'source' ? 'active' : ''}`}
                    onClick={() => setViewMode('source')}
                  >
                    <Code size={12} strokeWidth={1.6} trigger="none" />
                    <span>源码</span>
                  </button>
                </div>
              )}

              {isTextLike && !isEditing && (
                <button
                  type="button"
                  className={`icon-btn sm ${findOpen ? 'active' : ''}`}
                  title="在文件中查找 (⌘F)"
                  aria-label="在文件中查找"
                  onClick={() => {
                    if (findOpen) {
                      setFindOpen(false);
                    } else {
                      openFindBar();
                    }
                  }}
                >
                  <Search size={13} strokeWidth={1.6} trigger="none" />
                </button>
              )}

              {canEdit && !isEditing && (
                <button
                  type="button"
                  className="fp-action-pill"
                  title="编辑文件"
                  onClick={handleStartEdit}
                >
                  <Pencil size={11.5} strokeWidth={1.6} trigger="none" />
                  <span>编辑</span>
                </button>
              )}

              {isEditing && (
                <>
                  <button
                    type="button"
                    className="fp-action-pill"
                    disabled={saving}
                    onClick={handleCancelEdit}
                  >
                    <span>取消</span>
                  </button>
                  <button
                    type="button"
                    className="fp-action-pill primary"
                    disabled={saving || !isDirty}
                    title="保存更改 (⌘S)"
                    onClick={() => void handleSaveEdit()}
                  >
                    {saving ? (
                      <LoaderCircle className="run-icon" size={11.5} strokeWidth={1.7} trigger="none" />
                    ) : (
                      <Save size={11.5} strokeWidth={1.7} trigger="none" />
                    )}
                    <span>{saving ? '保存中' : '保存'}</span>
                  </button>
                </>
              )}

              {onReferenceInChat && !isEditing && (
                <button
                  type="button"
                  className="fp-action-pill fp-ref-btn"
                  title="将当前文件或选中行范围引用到对话输入框"
                  onClick={handleReferenceInChat}
                >
                  <AtSign size={11.5} strokeWidth={1.7} trigger="none" />
                  <span>引用到对话</span>
                </button>
              )}

              <button
                type="button"
                className="icon-btn sm"
                title="复制路径"
                aria-label="复制路径"
                onClick={() => handleCopy('path')}
              >
                {copiedKey === 'path' ? (
                  <Check size={13} strokeWidth={1.7} color="var(--ok-ink)" trigger="none" />
                ) : (
                  <Copy size={13} strokeWidth={1.6} trigger="none" />
                )}
              </button>

              <button
                type="button"
                className="icon-btn sm"
                title="刷新文件"
                aria-label="刷新文件"
                onClick={() => onReloadFile(activeItem)}
              >
                <RotateCw
                  size={13}
                  strokeWidth={1.6}
                  className={activeItem.loading ? 'run-icon' : ''}
                  trigger="none"
                />
              </button>

              {hasTreeSupport && (
                <button
                  type="button"
                  className={`icon-btn sm ${treeOpen ? 'active' : ''}`}
                  title={treeOpen ? '收起工作区文件树' : '展开工作区文件树'}
                  aria-label={treeOpen ? '收起工作区文件树' : '展开工作区文件树'}
                  onClick={() => setTreeOpen((v) => !v)}
                >
                  {treeOpen ? (
                    <PanelRightClose size={13.5} strokeWidth={1.6} trigger="none" />
                  ) : (
                    <PanelRightOpen size={13.5} strokeWidth={1.6} trigger="none" />
                  )}
                </button>
              )}
            </div>
          </div>

          {/* File Symbol Outline Bar (functions / structs / interfaces / headings) */}
          {isTextLike && !isEditing && data?.path && (
            <FileSymbolOutlineBar
              filePath={data.path}
              repoRoot={repoPath || null}
              activeLine={activeStartLine}
              onLoadSymbols={(targetPath, root) => ipc.workspaceFileSymbols(targetPath, root)}
              onJumpToLine={(line) => {
                if (richFormat && viewMode === 'preview') {
                  setViewMode('source');
                }
                setSelectedLines({ start: line, end: line });
                requestAnimationFrame(() => {
                  const container = codeContainerRef.current;
                  const target = container?.querySelector<HTMLElement>(`[data-line="${line}"]`);
                  target?.scrollIntoView({ block: 'center', behavior: 'smooth' });
                });
              }}
            />
          )}

          {/* In-File Find Bar (⌘F) */}
          {findOpen && isTextLike && !isEditing && (
            <div className="fp-find-bar" role="search" aria-label="文件内查找">
              <div className="fp-find-input-wrap">
                <span
                  style={{
                    position: 'absolute',
                    left: 8,
                    color: 'var(--ink-muted)',
                    display: 'inline-flex',
                    pointerEvents: 'none',
                  }}
                >
                  <Search size={12} strokeWidth={1.7} trigger="none" />
                </span>
                <input
                  ref={findInputRef}
                  type="text"
                  className="fp-find-input"
                  value={findQuery}
                  onChange={(e) => {
                    setFindQuery(e.target.value);
                    setFindCursor(0);
                    if (richFormat && viewMode === 'preview') {
                      setViewMode('source');
                    }
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault();
                      stepFind(e.shiftKey ? -1 : 1);
                    } else if (e.key === 'Escape') {
                      e.preventDefault();
                      setFindOpen(false);
                    }
                  }}
                  placeholder="在文件中查找… (Enter 下一个)"
                />
              </div>
              <span
                className={`fp-find-count ${
                  findQuery.trim() && findMatches.length === 0 ? 'empty' : ''
                }`}
              >
                {findQuery.trim()
                  ? findMatches.length > 0
                    ? `${safeFindCursor + 1} / ${findMatches.length}`
                    : '0 / 0'
                  : '0 / 0'}
              </span>
              <button
                type="button"
                className="icon-btn xs"
                title="上一个匹配 (Shift+Enter)"
                aria-label="上一个匹配"
                disabled={findMatches.length === 0}
                onClick={() => stepFind(-1)}
              >
                <ChevronUp size={13} strokeWidth={1.7} trigger="none" />
              </button>
              <button
                type="button"
                className="icon-btn xs"
                title="下一个匹配 (Enter)"
                aria-label="下一个匹配"
                disabled={findMatches.length === 0}
                onClick={() => stepFind(1)}
              >
                <ChevronDown size={13} strokeWidth={1.7} trigger="none" />
              </button>
              <button
                type="button"
                className="icon-btn xs"
                title="关闭查找 (Esc)"
                aria-label="关闭查找"
                onClick={() => setFindOpen(false)}
              >
                <X size={12} strokeWidth={1.7} trigger="none" />
              </button>
            </div>
          )}

          {data?.truncated && (
            <div className="file-preview-notice">
              {data.kind === 'directory'
                ? `目录条目较多，仅展示前 ${data.entries.length} 项。`
                : '文件较大，当前仅预览前 512 KB 内容（大文件不支持在线编辑）。'}
            </div>
          )}

          <div className="file-preview-body" ref={codeContainerRef}>
            {activeItem.loading && !data ? (
              <div className="stage-empty-state">
                <LoaderCircle className="run-icon" size={20} strokeWidth={1.6} trigger="none" />
                <div className="stage-empty-sub">正在读取文件…</div>
              </div>
            ) : activeItem.error ? (
              <div className="stage-empty-state">
                <FileText size={24} strokeWidth={1.6} color="var(--warn-ink)" trigger="none" />
                <div className="stage-empty-title">无法打开该文件</div>
                <div className="stage-empty-sub">{activeItem.error}</div>
                <button
                  type="button"
                  className="btn secondary sm"
                  onClick={() => onReloadFile(activeItem)}
                >
                  重试
                </button>
              </div>
            ) : !data ? null : data.kind === 'directory' ? (
              <div className="file-preview-dir-list">
                {parentDirOf(data.path) && (
                  <button
                    type="button"
                    className="file-preview-dir-row"
                    onClick={() => onOpenFile(parentDirOf(data.path)!)}
                  >
                    <Folder size={14} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                    <span className="file-preview-dir-name mono">..</span>
                    <span className="file-preview-dir-size">上级目录</span>
                  </button>
                )}
                {data.entries.length === 0 ? (
                  <div className="stage-empty-sub" style={{ padding: '24px 16px' }}>
                    该目录为空。
                  </div>
                ) : (
                  data.entries.map((entry) => (
                    <button
                      key={entry.path}
                      type="button"
                      className="file-preview-dir-row"
                      onClick={() => onOpenFile(entry.path)}
                    >
                      {renderFileGlyph(entry.name, entry.isDirectory)}
                      <span className="file-preview-dir-name">{entry.name}</span>
                      <span className="file-preview-dir-size mono">
                        {entry.isDirectory ? '目录' : formatByteSize(entry.size)}
                      </span>
                    </button>
                  ))
                )}
              </div>
            ) : data.kind === 'image' && richFormat !== 'svg' && data.content ? (
              <div className="file-preview-image-wrap">
                <img src={data.content} alt={data.name} className="file-preview-image" />
              </div>
            ) : data.kind === 'binary' ? (
              <div className="stage-empty-state">
                <FileCode size={24} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                <div className="stage-empty-title">二进制文件</div>
                <div className="stage-empty-sub">
                  {data.name}（{formatByteSize(data.size)}）不支持纯文本预览。
                </div>
              </div>
            ) : isEditing ? (
              <div className="fp-edit-wrap">
                <textarea
                  ref={editorRef}
                  className="fp-edit-textarea"
                  value={draftContent}
                  spellCheck={false}
                  aria-label={`编辑 ${data.name}`}
                  onChange={(e) => setDraftContent(e.target.value)}
                  onKeyDown={(e) => {
                    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') {
                      e.preventDefault();
                      void handleSaveEdit();
                      return;
                    }
                    if (e.key === 'Tab') {
                      e.preventDefault();
                      const el = e.currentTarget;
                      const start = el.selectionStart;
                      const end = el.selectionEnd;
                      const nextVal = `${draftContent.slice(0, start)}  ${draftContent.slice(end)}`;
                      setDraftContent(nextVal);
                      requestAnimationFrame(() => {
                        el.selectionStart = el.selectionEnd = start + 2;
                      });
                    }
                  }}
                />
              </div>
            ) : richFormat === 'markdown' && viewMode === 'preview' ? (
              <div className="file-preview-markdown">
                <MarkdownContent text={sourceText} onOpenFile={onOpenFile} />
              </div>
            ) : richFormat === 'html' && viewMode === 'preview' ? (
              <div className="fp-html-wrap">
                <div className="fp-rich-bar">
                  <span>HTML 实时预览 · 沙盒隔离（allow-scripts）</span>
                  <span className="mono">{formatByteSize(data.size)}</span>
                </div>
                <iframe
                  title={`${data.name} HTML 预览`}
                  srcDoc={sourceText}
                  sandbox="allow-scripts"
                  className="fp-html-frame"
                />
              </div>
            ) : richFormat === 'svg' && viewMode === 'preview' && svgDataUri ? (
              <div className="fp-svg-stage">
                <img src={svgDataUri} alt={data.name} className="fp-svg-img" />
                <div className="file-preview-stat mono">
                  SVG 矢量预览 · {formatByteSize(data.size)}
                </div>
              </div>
            ) : (richFormat === 'csv' || richFormat === 'tsv') && viewMode === 'preview' && parsedCsv ? (
              <div className="fp-csv-wrap">
                <div className="fp-rich-bar">
                  <span>
                    {richFormat.toUpperCase()} 数据表 · 共 {parsedCsv.totalDataRows} 行 ·{' '}
                    {parsedCsv.columnCount} 列
                  </span>
                  {parsedCsv.truncatedRows && (
                    <span style={{ color: 'var(--warn-ink)' }}>
                      仅展示前 {MAX_CSV_PREVIEW_ROWS} 行
                    </span>
                  )}
                </div>
                {parsedCsv.headers.length === 0 ? (
                  <div className="stage-empty-state">
                    <div className="stage-empty-sub">表格内容为空</div>
                  </div>
                ) : (
                  <div className="fp-csv-scroll">
                    <table className="fp-csv-table">
                      <thead>
                        <tr>
                          <th className="fp-csv-th fp-csv-rn">#</th>
                          {Array.from({ length: parsedCsv.columnCount }).map((_, ci) => (
                            <th
                              key={ci}
                              className="fp-csv-th"
                              title={parsedCsv.headers[ci] ?? ''}
                            >
                              {parsedCsv.headers[ci] || `列 ${ci + 1}`}
                            </th>
                          ))}
                        </tr>
                      </thead>
                      <tbody>
                        {parsedCsv.rows.map((row, ri) => (
                          <tr key={ri}>
                            <td className="fp-csv-td fp-csv-rn">{ri + 1}</td>
                            {Array.from({ length: parsedCsv.columnCount }).map((_, ci) => {
                              const cellVal = row[ci] ?? '';
                              return (
                                <td key={ci} className="fp-csv-td" title={cellVal}>
                                  {cellVal}
                                </td>
                              );
                            })}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </div>
            ) : richFormat === 'json' && viewMode === 'preview' && parsedJson ? (
              <div className="fp-json-wrap">
                <div className="fp-rich-bar">
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                    {parsedJson.valid ? (
                      <span className="fp-json-badge ok">
                        <CircleCheck size={12} strokeWidth={1.7} trigger="none" />
                        <span>合法 JSON</span>
                      </span>
                    ) : (
                      <span className="fp-json-badge err">
                        <CircleAlert size={12} strokeWidth={1.7} trigger="none" />
                        <span>JSON 语法错误</span>
                      </span>
                    )}
                    {parsedJson.valid && (
                      <span className="mono">{parsedJson.summary}</span>
                    )}
                  </div>
                  {parsedJson.valid && (
                    <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
                      <button
                        type="button"
                        className="fp-action-pill"
                        onClick={() =>
                          setJsonExpandSignal((s) => ({ mode: 'all', rev: s.rev + 1 }))
                        }
                      >
                        展开全部
                      </button>
                      <button
                        type="button"
                        className="fp-action-pill"
                        onClick={() =>
                          setJsonExpandSignal((s) => ({ mode: 'collapse', rev: s.rev + 1 }))
                        }
                      >
                        折叠
                      </button>
                    </div>
                  )}
                </div>
                {parsedJson.valid ? (
                  <div className="fp-json-tree">
                    <JsonNodeRow
                      value={parsedJson.value}
                      depth={0}
                      expandSignal={jsonExpandSignal}
                    />
                  </div>
                ) : (
                  <div>
                    <div className="fp-json-error-box">{parsedJson.error}</div>
                    <div className="file-preview-code" role="region" aria-label={`${data.name} 源码`}>
                      {codeLines.map((line, idx) => {
                        const ln = idx + 1;
                        return (
                          <div key={ln} data-line={ln} className="file-code-line">
                            <span className="file-code-ln">{ln}</span>
                            <span className="file-code-text">
                              {renderHighlightedLine(
                                tokenizedLines[idx] ?? [{ type: 'plain', text: line }],
                                matchesByLine.get(idx),
                                safeFindCursor,
                              )}
                            </span>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            ) : (
              <div className="file-preview-code" role="region" aria-label={`${data.name} 源码`}>
                {codeLines.map((line, idx) => {
                  const ln = idx + 1;
                  const isHighlighted =
                    activeStartLine != null &&
                    activeEndLine != null &&
                    ln >= activeStartLine &&
                    ln <= activeEndLine;
                  return (
                    <div
                      key={ln}
                      data-line={ln}
                      className={`file-code-line ${isHighlighted ? 'hl' : ''}`}
                    >
                      <button
                        type="button"
                        className="file-code-ln fp-line-btn"
                        title="点击选中行，Shift+点击选择行范围"
                        onClick={(e) => handleLineNumberClick(ln, e.shiftKey)}
                      >
                        {ln}
                      </button>
                      <span className="file-code-text">
                        {renderHighlightedLine(
                          tokenizedLines[idx] ?? [{ type: 'plain', text: line }],
                          matchesByLine.get(idx),
                          safeFindCursor,
                        )}
                      </span>
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {isTextLike && (
            <div
              className="file-preview-copy-bar"
              style={{ justifyContent: 'space-between', gap: 8 }}
            >
              <div className="fp-footer-left">
                {richLabel && <span className="mono">{richLabel}</span>}
                {isEditing ? (
                  <span>
                    {isDirty ? '有未保存更改 · ' : ''}
                    {draftContent.split('\n').length} 行 · ⌘S 保存
                  </span>
                ) : showSource ? (
                  <span>点击行号可选中行范围（Shift 多选）</span>
                ) : null}
              </div>

              <div className="fp-footer-right">
                {onReferenceInChat && (
                  <button
                    type="button"
                    className="btn ghost xs"
                    onClick={handleReferenceInChat}
                  >
                    <AtSign size={12} strokeWidth={1.6} trigger="none" />
                    <span>
                      {lineRangeBadge ? `引用 ${lineRangeBadge}` : '引用到对话'}
                    </span>
                  </button>
                )}
                <button
                  type="button"
                  className="btn ghost xs"
                  onClick={() => handleCopy('content')}
                >
                  {copiedKey === 'content' ? (
                    <Check size={12} strokeWidth={1.7} color="var(--ok-ink)" trigger="none" />
                  ) : (
                    <Copy size={12} strokeWidth={1.6} trigger="none" />
                  )}
                  <span>{copiedKey === 'content' ? '已复制全文' : '复制内容'}</span>
                </button>
              </div>
            </div>
          )}
        </div>

        {treeSidebar}
      </div>
    </div>
  );
}

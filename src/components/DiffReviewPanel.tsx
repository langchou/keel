import React, { useEffect, useId, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  CircleCheck,
  Columns2,
  Copy,
  FileDiff,
  Files,
  Folder,
  FolderOpen,
  GitCommit,
  ListTree,
  LoaderCircle,
  Minus,
  Plus,
  RotateCcw,
  RotateCw,
  Rows,
  Search,
  Send,
  Sparkles,
  X,
} from 'kubai-icons-react/line';
import { GLOBAL_SPACE_ID } from '../data/seed';
import { useImeGuard } from '../lib/ime';
import type { DiffFile, DiffLine, InlineNote, ProjectRun } from '../types/ipc';
import { SlidingIndicator } from './motion/SlidingIndicator';
import '../styles/git-diff-orca.css';

export type DiffScope = 'all' | 'unstaged' | 'staged' | 'branch';
export type DiffViewMode = 'unified' | 'split';

export interface DiffHunkMeta {
  header?: string;
  oldStart?: number;
  oldCount?: number;
  newStart?: number;
  newCount?: number;
  patch?: string;
}

type DiffFileWithMeta = DiffFile & {
  untracked?: boolean;
  isUntracked?: boolean;
  staged?: boolean;
  isStaged?: boolean;
  status?: string;
  hunks?: DiffHunkMeta[];
};

export interface DiffReviewPanelProps {
  proj: ProjectRun;
  activeFile?: DiffFile | null;
  pendingNotes: InlineNote[];
  refreshingDiff: boolean;
  onSelectFileIdx: (idx: number) => void;
  onRefreshGitDiff: () => Promise<void>;
  onAddInlineNote: (fileIdx: number, line: number, text: string) => Promise<void>;
  onRemoveInlineNote: (noteId: string) => void;
  onDispatchFeedback: () => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;

  /* ── Optional Overrides (Backwards-Compatible Aliases) ── */
  files?: DiffFile[];
  activeFileIdx?: number;
  notes?: InlineNote[];
  onSelectFile?: (idx: number) => void;
  onAddNote?: (fileIdx: number, line: number, text: string) => Promise<void>;
  onDispatchNotes?: () => Promise<void>;

  /* ── A + B + G Git Diff & Staging Extensions ── */
  diffScope?: DiffScope;
  onChangeDiffScope?: (scope: DiffScope) => void | Promise<void>;
  branchName?: string | null;
  baseBranch?: string | null;
  stagedPaths?: string[];
  untrackedPaths?: string[];
  onStageFile?: (path: string) => Promise<void>;
  onUnstageFile?: (path: string) => Promise<void>;
  onDiscardFile?: (path: string, untracked?: boolean) => Promise<void>;
  onStageHunk?: (patch: string) => Promise<void>;
  onUnstageHunk?: (patch: string) => Promise<void>;
  onDiscardHunk?: (patch: string) => Promise<void>;
  onOpenCommitPopover?: () => void;
  /** Optional trigger for independent AI self-review directly from the compact diff bar */
  onRunAiReview?: () => void;
  runningAiReview?: boolean;
  /** Optional jump target (e.g., from AI review finding or PR review comment) */
  highlightTarget?: { path: string; line: number; nonce: number } | null;
  /** Optional monorepo diff truncation notice from backend */
  truncationNotice?: string | null;
  /** Optional compact triggers injected into the unified top Diff toolbar (e.g., AI Review & PR) */
  extraToolbarActions?: React.ReactNode;
}

type FileBadgeTone = 'add' | 'del' | 'ren' | 'mod' | 'untracked';

interface ParsedHunkLine {
  lineObj: DiffLine;
  rawIndex: number;
  oldLn: number | null;
  newLn: number | null;
  displayCode: string;
}

interface ParsedHunk {
  id: string;
  header: string;
  contextLabel: string;
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  addCount: number;
  delCount: number;
  lines: ParsedHunkLine[];
  patch: string;
}

interface SplitDiffRow {
  key: string;
  left: ParsedHunkLine | null;
  right: ParsedHunkLine | null;
}

/* ── Scope Definitions ── */
const DIFF_SCOPE_ITEMS: Array<{ id: DiffScope; label: string; title: string }> = [
  { id: 'all', label: '全部', title: 'All — 相对 HEAD 的全部工作区改动（含新文件）' },
  { id: 'unstaged', label: '未暂存', title: 'Unstaged — 尚未暂存的工作区改动与新文件' },
  { id: 'staged', label: '已暂存', title: 'Staged — 暂存区即将提交的改动' },
  { id: 'branch', label: '分支', title: 'Branch — 当前分支相对基准分支的累积改动' },
];

/* ── Path & File Badge Helpers ── */
function splitFilePath(rawPath: string): { dir: string; name: string } {
  const normalized = rawPath.replace(/\\/g, '/');
  const slashIdx = normalized.lastIndexOf('/');
  if (slashIdx === -1) return { dir: '', name: normalized };
  return {
    dir: normalized.slice(0, slashIdx),
    name: normalized.slice(slashIdx + 1),
  };
}

function getFileExtension(path: string): string {
  const base = splitFilePath(path).name;
  const dot = base.lastIndexOf('.');
  if (dot <= 0 || dot === base.length - 1) return '';
  return base.slice(dot + 1).toLowerCase();
}

function detectUntracked(file: DiffFile, untrackedSet: Set<string>): boolean {
  const ext = file as DiffFileWithMeta;
  if (ext.untracked === true || ext.isUntracked === true) return true;
  if (typeof ext.status === 'string' && /^(untracked|\?\?|u)$/i.test(ext.status.trim())) {
    return true;
  }
  if (untrackedSet.has(file.path)) return true;
  const s = file.summary.trim().toLowerCase();
  return s.includes('未跟踪') || s.includes('untracked');
}

function detectStaged(
  file: DiffFile,
  stagedSet: Set<string>,
  scope: DiffScope,
): boolean {
  if (scope === 'staged') return true;
  const ext = file as DiffFileWithMeta;
  if (ext.staged === true || ext.isStaged === true) return true;
  if (typeof ext.status === 'string' && ext.status.toLowerCase() === 'staged') return true;
  return stagedSet.has(file.path);
}

function inferFileBadge(
  file: DiffFile,
  isUntracked: boolean,
): { code: string; label: string; tone: FileBadgeTone } {
  if (isUntracked) return { code: 'U', label: 'Untracked 新文件', tone: 'untracked' };
  const s = file.summary.trim();
  if (s.startsWith('新增')) return { code: 'A', label: '新增', tone: 'add' };
  if (s.startsWith('删除')) return { code: 'D', label: '删除', tone: 'del' };
  if (s.startsWith('重命名')) return { code: 'R', label: '重命名', tone: 'ren' };
  if (
    file.add > 0 &&
    file.del === 0 &&
    file.lines.length > 0 &&
    file.lines.every((l) => l.kind === 'add')
  ) {
    return { code: 'A', label: '新增', tone: 'add' };
  }
  if (
    file.del > 0 &&
    file.add === 0 &&
    file.lines.length > 0 &&
    file.lines.every((l) => l.kind === 'del')
  ) {
    return { code: 'D', label: '删除', tone: 'del' };
  }
  return { code: 'M', label: '修改', tone: 'mod' };
}

function stripDiffLineSign(lineObj: DiffLine): string {
  if (lineObj.kind === 'add' && lineObj.code.startsWith('+')) {
    return lineObj.code.slice(1);
  }
  if (lineObj.kind === 'del' && lineObj.code.startsWith('-')) {
    return lineObj.code.slice(1);
  }
  return lineObj.code;
}

/* ── Zero-Dep Lightweight Syntax Tokenizer (aligned with FilePreviewPanel palette) ── */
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

type LangFamily =
  | 'js'
  | 'rs'
  | 'py'
  | 'swift'
  | 'go'
  | 'json'
  | 'css'
  | 'html'
  | 'sh'
  | 'toml'
  | 'yaml'
  | 'plain';

const MAX_HIGHLIGHT_LINE_LENGTH = 4000;
const MAX_HIGHLIGHT_LINES = 5000;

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
    case 'go':
      return 'go';
    case 'json':
    case 'jsonc':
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

const GO_KEYWORDS = new Set([
  'break', 'case', 'chan', 'const', 'continue', 'default', 'defer', 'else', 'fallthrough',
  'for', 'func', 'go', 'goto', 'if', 'import', 'interface', 'map', 'package', 'range',
  'return', 'select', 'struct', 'switch', 'type', 'var', 'true', 'false', 'nil', 'iota',
]);

const GO_TYPES = new Set([
  'bool', 'byte', 'complex64', 'complex128', 'error', 'float32', 'float64', 'int', 'int8',
  'int16', 'int32', 'int64', 'rune', 'string', 'uint', 'uint8', 'uint16', 'uint32', 'uint64',
  'uintptr', 'any', 'comparable',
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
    if (ch === quote) return i + 1;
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
      pushToken(out, line[probe] === ':' ? 'property' : 'string', line.slice(i, end));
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

function tokenizeHtmlLine(line: string): SyntaxToken[] {
  const out: SyntaxToken[] = [];
  let i = 0;
  while (i < line.length) {
    if (line.startsWith('<!--', i)) {
      const closeIdx = line.indexOf('-->', i + 4);
      const end = closeIdx === -1 ? line.length : closeIdx + 3;
      pushToken(out, 'comment', line.slice(i, end));
      i = end;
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

function tokenizeCssLine(line: string): SyntaxToken[] {
  const out: SyntaxToken[] = [];
  let i = 0;
  while (i < line.length) {
    if (line.startsWith('/*', i)) {
      const closeIdx = line.indexOf('*/', i + 2);
      const end = closeIdx === -1 ? line.length : closeIdx + 2;
      pushToken(out, 'comment', line.slice(i, end));
      i = end;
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
      if (endBracket < trimmed.length) pushToken(out, 'plain', trimmed.slice(endBracket));
      return out;
    }
  }
  let i = leadingSpaces;
  const sepChar = family === 'toml' ? '=' : ':';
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

function tokenizeDiffLine(line: string, family: LangFamily): SyntaxToken[] {
  if (!line || family === 'plain' || line.length > MAX_HIGHLIGHT_LINE_LENGTH) {
    return [{ type: 'plain', text: line }];
  }
  if (family === 'json') return tokenizeJsonLine(line);
  if (family === 'html') return tokenizeHtmlLine(line);
  if (family === 'css') return tokenizeCssLine(line);
  if (family === 'toml' || family === 'yaml') return tokenizeTomlOrYamlLine(line, family);

  const hashComments = family === 'py' || family === 'sh';
  const slashComments = family === 'js' || family === 'rs' || family === 'swift' || family === 'go';
  const kwSet =
    family === 'js'
      ? JS_KEYWORDS
      : family === 'rs'
        ? RUST_KEYWORDS
        : family === 'py'
          ? PY_KEYWORDS
          : family === 'swift'
            ? SWIFT_KEYWORDS
            : family === 'go'
              ? GO_KEYWORDS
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
            : family === 'go'
              ? GO_TYPES
              : null;

  const out: SyntaxToken[] = [];
  let i = 0;

  while (i < line.length) {
    if (slashComments && line.startsWith('/*', i)) {
      const closeIdx = line.indexOf('*/', i + 2);
      const end = closeIdx === -1 ? line.length : closeIdx + 2;
      pushToken(out, 'comment', line.slice(i, end));
      i = end;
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

    if (family === 'rs' && ch === '#' && (line[i + 1] === '[' || (line[i + 1] === '!' && line[i + 2] === '['))) {
      const close = line.indexOf(']', i);
      const end = close === -1 ? line.length : close + 1;
      pushToken(out, 'type', line.slice(i, end));
      i = end;
      continue;
    }

    if ((family === 'js' || family === 'py' || family === 'swift') && ch === '@' && line[i + 1] && isIdentStart(line[i + 1])) {
      let end = i + 2;
      while (end < line.length && isIdentChar(line[end])) end += 1;
      pushToken(out, 'type', line.slice(i, end));
      i = end;
      continue;
    }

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

    if (ch === '"' || ch === "'" || (ch === '`' && (family === 'js' || family === 'sh' || family === 'go'))) {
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

    if (isDigit(ch)) {
      const end = readNumberLiteral(line, i);
      pushToken(out, 'number', line.slice(i, end));
      i = end;
      continue;
    }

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
        (family === 'js' || family === 'rs' || family === 'py' || family === 'swift' || family === 'go') &&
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

function renderSyntaxTokens(tokens: SyntaxToken[]): React.ReactNode {
  if (tokens.length === 0 || (tokens.length === 1 && tokens[0].text === '')) {
    return ' ';
  }
  return tokens.map((tok, idx) =>
    tok.type === 'plain' ? (
      <React.Fragment key={idx}>{tok.text}</React.Fragment>
    ) : (
      <span key={idx} className={`gdo-tok-${tok.type}`}>
        {tok.text}
      </span>
    ),
  );
}

/* ── Hunk Grouping & Valid Unified Patch Reconstruction ── */
const HUNK_HEADER_RE = /^@@\s+-(\d+)(?:,(\d+))?\s+\+(\d+)(?:,(\d+))?\s+@@(.*)$/;

function buildHunkPatch(
  filePath: string,
  oldStart: number,
  oldCount: number,
  newStart: number,
  newCount: number,
  lines: ParsedHunkLine[],
  isPureAdd: boolean,
  isPureDel: boolean,
): string {
  const safePath = filePath.replace(/^\/+/, '');
  const minusHeader = isPureAdd ? '--- /dev/null' : `--- a/${safePath}`;
  const plusHeader = isPureDel ? '+++ /dev/null' : `+++ b/${safePath}`;
  const rangeHeader = `@@ -${isPureAdd ? 0 : oldStart},${oldCount} +${isPureDel ? 0 : newStart},${newCount} @@`;
  const body = lines.map((entry) => {
    if (entry.lineObj.kind === 'add') return `+${entry.displayCode}`;
    if (entry.lineObj.kind === 'del') return `-${entry.displayCode}`;
    return ` ${entry.displayCode}`;
  });
  return [
    `diff --git a/${safePath} b/${safePath}`,
    minusHeader,
    plusHeader,
    rangeHeader,
    ...body,
    '',
  ].join('\n');
}

function groupLinesIntoHunks(file: DiffFile, isUntracked: boolean): ParsedHunk[] {
  const extFile = file as DiffFileWithMeta;
  const rawLines = file.lines ?? [];
  if (rawLines.length === 0) return [];

  const isPureAdd =
    isUntracked ||
    (file.add > 0 && file.del === 0 && rawLines.every((l) => l.kind === 'add'));
  const isPureDel =
    file.del > 0 && file.add === 0 && rawLines.every((l) => l.kind === 'del');

  interface DraftGroup {
    explicitHeader?: string;
    explicitCtx?: string;
    explicitOldStart?: number;
    explicitNewStart?: number;
    entries: Array<{ lineObj: DiffLine; rawIndex: number }>;
  }

  const groups: DraftGroup[] = [];
  let current: DraftGroup | null = null;
  let lastNewLn: number | null = null;
  let lastOldLn: number | null = null;

  for (let i = 0; i < rawLines.length; i += 1) {
    const lineObj = rawLines[i];
    const headerMatch = lineObj.kind === 'ctx' ? HUNK_HEADER_RE.exec(lineObj.code.trim()) : null;

    if (headerMatch) {
      if (current && current.entries.length > 0) {
        groups.push(current);
      }
      current = {
        explicitHeader: lineObj.code.trim(),
        explicitOldStart: Number(headerMatch[1]),
        explicitNewStart: Number(headerMatch[3]),
        explicitCtx: (headerMatch[5] ?? '').trim(),
        entries: [],
      };
      lastOldLn = null;
      lastNewLn = null;
      continue;
    }

    // Detect discontinuity between hunks when diff.rs omits explicit `@@` lines
    const isGap =
      current !== null &&
      current.entries.length > 0 &&
      ((lineObj.kind !== 'del' && lastNewLn !== null && lineObj.ln > lastNewLn + 1) ||
        (lineObj.kind === 'del' && lastOldLn !== null && lineObj.ln > lastOldLn + 1));

    if (!current || isGap) {
      if (current && current.entries.length > 0) {
        groups.push(current);
      }
      current = { entries: [] };
      lastOldLn = null;
      lastNewLn = null;
    }

    current.entries.push({ lineObj, rawIndex: i });
    if (lineObj.kind === 'del') {
      lastOldLn = lineObj.ln;
    } else if (lineObj.kind === 'add') {
      lastNewLn = lineObj.ln;
    } else {
      lastNewLn = lineObj.ln;
      if (lastOldLn !== null) lastOldLn += 1;
    }
  }

  if (current && current.entries.length > 0) {
    groups.push(current);
  }

  const metaHunks = Array.isArray(extFile.hunks) ? extFile.hunks : [];

  return groups.map((group, idx) => {
    const meta = metaHunks[idx];
    const firstDel = group.entries.find((e) => e.lineObj.kind === 'del');
    const firstNew = group.entries.find((e) => e.lineObj.kind !== 'del');

    // Estimate oldStart / newStart accurately
    let oldCount = 0;
    let newCount = 0;
    let addCount = 0;
    let delCount = 0;

    for (const { lineObj } of group.entries) {
      if (lineObj.kind === 'add') {
        newCount += 1;
        addCount += 1;
      } else if (lineObj.kind === 'del') {
        oldCount += 1;
        delCount += 1;
      } else {
        oldCount += 1;
        newCount += 1;
      }
    }

    const firstNewIdx = group.entries.findIndex((e) => e.lineObj.kind !== 'del');
    const firstDelIdx = group.entries.findIndex((e) => e.lineObj.kind === 'del');

    const inferredNewStart =
      group.explicitNewStart ??
      meta?.newStart ??
      (firstNew ? Math.max(1, firstNew.lineObj.ln) : firstDel ? Math.max(1, firstDel.lineObj.ln) : 1);

    let inferredOldStart = group.explicitOldStart ?? meta?.oldStart;
    if (inferredOldStart === undefined) {
      if (firstDel) {
        // Count preceding ctx lines before firstDel
        let ctxBeforeDel = 0;
        for (let k = 0; k < firstDelIdx; k += 1) {
          if (group.entries[k].lineObj.kind === 'ctx') ctxBeforeDel += 1;
        }
        inferredOldStart = Math.max(1, firstDel.lineObj.ln - ctxBeforeDel);
      } else if (firstNew) {
        inferredOldStart = Math.max(1, firstNew.lineObj.ln - Math.max(0, firstNewIdx));
      } else {
        inferredOldStart = 1;
      }
    }

    if (isPureAdd) {
      inferredOldStart = 0;
      oldCount = 0;
    }

    let curOld = isPureAdd ? 0 : inferredOldStart;
    let curNew = isPureDel ? 0 : inferredNewStart;

    const lines: ParsedHunkLine[] = group.entries.map(({ lineObj, rawIndex }) => {
      const displayCode = stripDiffLineSign(lineObj);
      if (lineObj.kind === 'del') {
        const oldLn = lineObj.ln || curOld;
        curOld = oldLn + 1;
        return { lineObj, rawIndex, oldLn, newLn: null, displayCode };
      }
      if (lineObj.kind === 'add') {
        const newLn = lineObj.ln || curNew;
        curNew = newLn + 1;
        return { lineObj, rawIndex, oldLn: null, newLn, displayCode };
      }
      const newLn = lineObj.ln || curNew;
      const oldLn = curOld || newLn;
      curOld = oldLn + 1;
      curNew = newLn + 1;
      return { lineObj, rawIndex, oldLn, newLn, displayCode };
    });

    const header =
      meta?.header ||
      group.explicitHeader ||
      `@@ -${inferredOldStart},${oldCount} +${inferredNewStart},${newCount} @@`;

    const patch =
      meta?.patch ||
      buildHunkPatch(
        file.path,
        inferredOldStart,
        oldCount,
        inferredNewStart,
        newCount,
        lines,
        isPureAdd,
        isPureDel,
      );

    return {
      id: `hunk-${idx}-${inferredOldStart}-${inferredNewStart}`,
      header,
      contextLabel: group.explicitCtx ?? '',
      oldStart: inferredOldStart,
      oldCount,
      newStart: inferredNewStart,
      newCount,
      addCount,
      delCount,
      lines,
      patch,
    };
  });
}

function buildSplitRows(lines: ParsedHunkLine[]): SplitDiffRow[] {
  const rows: SplitDiffRow[] = [];
  let i = 0;
  while (i < lines.length) {
    const item = lines[i];
    if (item.lineObj.kind === 'ctx') {
      rows.push({
        key: `ctx-${item.rawIndex}`,
        left: item,
        right: item,
      });
      i += 1;
      continue;
    }

    const dels: ParsedHunkLine[] = [];
    const adds: ParsedHunkLine[] = [];
    while (i < lines.length && lines[i].lineObj.kind === 'del') {
      dels.push(lines[i]);
      i += 1;
    }
    while (i < lines.length && lines[i].lineObj.kind === 'add') {
      adds.push(lines[i]);
      i += 1;
    }
    const maxLen = Math.max(dels.length, adds.length);
    for (let k = 0; k < maxLen; k += 1) {
      const l = dels[k] ?? null;
      const r = adds[k] ?? null;
      rows.push({
        key: `pair-${l?.rawIndex ?? 'x'}-${r?.rawIndex ?? 'y'}-${k}`,
        left: l,
        right: r,
      });
    }
  }
  return rows;
}

export function DiffReviewPanel({
  proj,
  activeFile: activeFileProp,
  pendingNotes,
  refreshingDiff,
  onSelectFileIdx,
  onRefreshGitDiff,
  onAddInlineNote,
  onRemoveInlineNote,
  onDispatchFeedback,
  onNotify,
  files: filesOverride,
  activeFileIdx: activeFileIdxOverride,
  notes: notesOverride,
  onSelectFile,
  onAddNote,
  onDispatchNotes,
  diffScope,
  onChangeDiffScope,
  branchName,
  baseBranch,
  stagedPaths,
  untrackedPaths,
  onStageFile,
  onUnstageFile,
  onDiscardFile,
  onStageHunk,
  onUnstageHunk,
  onDiscardHunk,
  onOpenCommitPopover,
  onRunAiReview,
  runningAiReview = false,
  highlightTarget = null,
  truncationNotice = null,
  extraToolbarActions,
}: DiffReviewPanelProps) {
  const scopeSegId = useId();
  const noteIme = useImeGuard();
  const workbenchRef = useRef<HTMLDivElement | null>(null);

  const [filesOpen, setFilesOpen] = useState(true);
  const [groupByDir, setGroupByDir] = useState(false);
  const [collapsedDirs, setCollapsedDirs] = useState<Record<string, boolean>>({});
  const [filterQuery, setFilterQuery] = useState('');
  const [copiedPath, setCopiedPath] = useState(false);
  const [editingLine, setEditingLine] = useState<{ fileIdx: number; line: number } | null>(null);
  const [inlineDraft, setInlineDraft] = useState('');

  // Scope & View mode state (controlled when `diffScope` is passed, else local)
  const [localScope, setLocalScope] = useState<DiffScope>('all');
  const effectiveScope: DiffScope = diffScope ?? localScope;
  const [viewMode, setViewMode] = useState<DiffViewMode>('unified');

  // Inline 2-step confirmation & busy keys for file / hunk Git mutations
  const [confirmDiscardFile, setConfirmDiscardFile] = useState<string | null>(null);
  const [confirmDiscardHunkId, setConfirmDiscardHunkId] = useState<string | null>(null);
  const [busyActionKey, setBusyActionKey] = useState<string | null>(null);

  const activeRowRef = useRef<HTMLButtonElement | null>(null);
  const viewerPaneRef = useRef<HTMLDivElement | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  const allFiles = filesOverride ?? proj.files;
  const allNotes = notesOverride ?? proj.notes;
  const fileCount = allFiles.length;
  const rawActiveIdx = activeFileIdxOverride ?? proj.activeFileIdx;
  const activeIdx = Math.min(Math.max(rawActiveIdx, 0), Math.max(fileCount - 1, 0));
  const activeFile = activeFileProp ?? allFiles[activeIdx] ?? null;

  const selectFile = onSelectFile ?? onSelectFileIdx;
  const addNote = onAddNote ?? onAddInlineNote;
  const dispatchFeedback = onDispatchNotes ?? onDispatchFeedback;

  const isGitWorkspace = proj.repo !== GLOBAL_SPACE_ID;
  const effectiveBranch = branchName ?? proj.branchName ?? null;

  const stagedSet = useMemo(() => new Set(stagedPaths ?? []), [stagedPaths]);
  const untrackedSet = useMemo(() => new Set(untrackedPaths ?? []), [untrackedPaths]);

  useEffect(() => {
    setEditingLine(null);
    setInlineDraft('');
    setConfirmDiscardFile(null);
    setConfirmDiscardHunkId(null);
  }, [proj.id, activeIdx, effectiveScope]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  useEffect(() => {
    if (filesOpen && activeRowRef.current) {
      activeRowRef.current.scrollIntoView({ block: 'nearest' });
    }
  }, [activeIdx, filesOpen, groupByDir]);

  useEffect(() => {
    if (viewerPaneRef.current) {
      viewerPaneRef.current.scrollTop = 0;
    }
  }, [activeIdx, proj.id, effectiveScope]);

  const totals = useMemo(() => {
    let add = 0;
    let del = 0;
    for (const f of allFiles) {
      add += f.add;
      del += f.del;
    }
    return { add, del };
  }, [allFiles]);

  const pendingNotesByFile = useMemo(() => {
    const counts = new Map<number, number>();
    for (const n of allNotes) {
      if (!n.dispatched) {
        counts.set(n.fileIdx, (counts.get(n.fileIdx) ?? 0) + 1);
      }
    }
    return counts;
  }, [allNotes]);

  const enrichedFiles = useMemo(
    () =>
      allFiles.map((file, idx) => {
        const { dir, name } = splitFilePath(file.path);
        const isUntracked = detectUntracked(file, untrackedSet);
        const isStaged = detectStaged(file, stagedSet, effectiveScope);
        const badge = inferFileBadge(file, isUntracked);
        const noteCount = pendingNotesByFile.get(idx) ?? 0;
        return { file, idx, dir, name, badge, noteCount, isUntracked, isStaged };
      }),
    [allFiles, pendingNotesByFile, untrackedSet, stagedSet, effectiveScope],
  );

  const hasNestedDirs = useMemo(
    () => enrichedFiles.some((item) => item.dir.length > 0),
    [enrichedFiles],
  );

  const filteredFiles = useMemo(() => {
    const q = filterQuery.trim().toLowerCase();
    if (!q) return enrichedFiles;
    return enrichedFiles.filter(
      (item) =>
        item.file.path.toLowerCase().includes(q) ||
        item.name.toLowerCase().includes(q),
    );
  }, [enrichedFiles, filterQuery]);

  const groupedDirectories = useMemo(() => {
    const order: string[] = [];
    const map = new Map<string, typeof filteredFiles>();
    for (const item of filteredFiles) {
      const key = item.dir;
      if (!map.has(key)) {
        order.push(key);
        map.set(key, []);
      }
      map.get(key)!.push(item);
    }
    return order.map((dir) => ({ dir, items: map.get(dir)! }));
  }, [filteredFiles]);

  const activeIsUntracked = activeFile ? detectUntracked(activeFile, untrackedSet) : false;
  const activeIsStaged = activeFile ? detectStaged(activeFile, stagedSet, effectiveScope) : false;
  const activeMeta = activeFile ? splitFilePath(activeFile.path) : { dir: '', name: '' };
  const activeBadge = activeFile ? inferFileBadge(activeFile, activeIsUntracked) : null;
  const showFileList = fileCount > 1 && filesOpen;
  const showFilter = fileCount > 6;

  const langFamily = useMemo(
    () => (activeFile ? resolveLangFamily(getFileExtension(activeFile.path)) : 'plain'),
    [activeFile],
  );

  const parsedHunks = useMemo(
    () => (activeFile ? groupLinesIntoHunks(activeFile, activeIsUntracked) : []),
    [activeFile, activeIsUntracked],
  );

  const shouldHighlight = useMemo(() => {
    if (!activeFile || langFamily === 'plain') return false;
    return activeFile.lines.length <= MAX_HIGHLIGHT_LINES;
  }, [activeFile, langFamily]);

  const tokenCache = useMemo(() => {
    const map = new Map<number, SyntaxToken[]>();
    if (!shouldHighlight) return map;
    for (const hunk of parsedHunks) {
      for (const entry of hunk.lines) {
        map.set(entry.rawIndex, tokenizeDiffLine(entry.displayCode, langFamily));
      }
    }
    return map;
  }, [parsedHunks, shouldHighlight, langFamily]);

  // Canonical anchor per line number (prefers add/ctx over del so notes never duplicate when -N and +N coexist)
  const canonicalRawIndexByLine = useMemo(() => {
    const map = new Map<number, { rawIndex: number; isDel: boolean }>();
    for (const hunk of parsedHunks) {
      for (const entry of hunk.lines) {
        const ln = entry.lineObj.ln;
        const isDel = entry.lineObj.kind === 'del';
        const prev = map.get(ln);
        if (!prev || (prev.isDel && !isDel) || prev.isDel === isDel) {
          map.set(ln, { rawIndex: entry.rawIndex, isDel });
        }
      }
    }
    const out = new Map<number, number>();
    map.forEach((v, k) => out.set(k, v.rawIndex));
    return out;
  }, [parsedHunks]);

  const renderCodeContent = (entry: ParsedHunkLine): React.ReactNode => {
    if (!shouldHighlight) {
      return entry.displayCode || ' ';
    }
    const tokens = tokenCache.get(entry.rawIndex);
    return tokens ? renderSyntaxTokens(tokens) : entry.displayCode || ' ';
  };

  const handleScopeChange = (nextScope: DiffScope) => {
    if (nextScope === effectiveScope) return;
    setLocalScope(nextScope);
    setConfirmDiscardFile(null);
    setConfirmDiscardHunkId(null);
    void onChangeDiffScope?.(nextScope);
  };

  const runGitMutation = async (key: string, fn: () => Promise<void>, errorPrefix: string) => {
    if (busyActionKey) return;
    setBusyActionKey(key);
    try {
      await fn();
    } catch (err) {
      onNotify?.(`${errorPrefix}：${err instanceof Error ? err.message : String(err)}`, 'amber');
    } finally {
      setBusyActionKey(null);
    }
  };

  const handleCopyPath = async () => {
    if (!activeFile) return;
    try {
      await navigator.clipboard.writeText(activeFile.path);
      setCopiedPath(true);
      onNotify?.(`已复制路径 ${activeFile.path}`);
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => setCopiedPath(false), 1400);
    } catch {
      onNotify?.('复制路径失败', 'amber');
    }
  };

  const handleListKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (filteredFiles.length === 0) return;
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    e.preventDefault();
    const curPos = filteredFiles.findIndex((item) => item.idx === activeIdx);
    const nextPos =
      e.key === 'ArrowDown'
        ? curPos < 0
          ? 0
          : Math.min(curPos + 1, filteredFiles.length - 1)
        : curPos < 0
          ? filteredFiles.length - 1
          : Math.max(curPos - 1, 0);
    selectFile(filteredFiles[nextPos].idx);
  };

  const submitInlineNote = async (line: number) => {
    if (!inlineDraft.trim()) return;
    await addNote(activeIdx, line, inlineDraft.trim());
    setEditingLine(null);
    setInlineDraft('');
  };

  const renderInlineNotesAndEditor = (lineNumbers: number[]) => {
    const uniqLines = Array.from(new Set(lineNumbers.filter((n) => n > 0)));
    const matchingNotes = allNotes.filter(
      (n) => n.fileIdx === activeIdx && uniqLines.includes(n.line),
    );
    const activeEdLine =
      editingLine && editingLine.fileIdx === activeIdx && uniqLines.includes(editingLine.line)
        ? editingLine.line
        : null;

    if (matchingNotes.length === 0 && activeEdLine === null) return null;

    return (
      <>
        {matchingNotes.map((n) => (
          <div className={`diff-note ${n.dispatched ? 'done' : ''}`} key={n.id}>
            <div className="diff-note-head">
              <span className="diff-note-line">L{n.line}</span>
              {n.dispatched ? (
                <CircleCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />
              ) : (
                <button
                  type="button"
                  className="icon-btn sm"
                  aria-label="移除意见"
                  onClick={() => onRemoveInlineNote(n.id)}
                >
                  <X size={12} strokeWidth={1.6} />
                </button>
              )}
            </div>
            <div className="diff-note-body">{n.text}</div>
          </div>
        ))}

        {activeEdLine !== null && (
          <div className="inline-box">
            <textarea
              autoFocus
              value={inlineDraft}
              {...noteIme.compositionProps}
              onKeyDown={(e) => {
                if (noteIme.handleImeKeyDown(e)) return;
                if (e.key === 'Escape') {
                  e.preventDefault();
                  setEditingLine(null);
                } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  void submitInlineNote(activeEdLine);
                }
              }}
              onChange={(e) => setInlineDraft(e.target.value)}
              placeholder={`L${activeEdLine} 怎么改？（⌘↵ 添加，Esc 取消）`}
            />
            <div className="inline-box-actions">
              <button
                type="button"
                className="btn secondary sm"
                onClick={() => setEditingLine(null)}
              >
                取消
              </button>
              <button
                type="button"
                className="btn primary sm"
                disabled={!inlineDraft.trim()}
                onClick={() => void submitInlineNote(activeEdLine)}
              >
                <Check size={14} strokeWidth={1.6} />
                <span>添加</span>
              </button>
            </div>
          </div>
        )}
      </>
    );
  };

  const renderFileRow = (
    item: (typeof enrichedFiles)[number],
    opts: { hideDir?: boolean; indented?: boolean } = {},
  ) => {
    const isActive = item.idx === activeIdx;
    return (
      <button
        key={`${item.file.path}-${item.idx}`}
        ref={isActive ? activeRowRef : undefined}
        type="button"
        role="tab"
        aria-selected={isActive}
        title={item.isUntracked ? `${item.file.path}（Untracked 新文件）` : item.file.path}
        className={`diff-file-row ${isActive ? 'active' : ''} ${opts.indented ? 'indented' : ''}`}
        onClick={() => selectFile(item.idx)}
      >
        <span className={`diff-status-badge ${item.badge.tone}`} aria-label={item.badge.label}>
          {item.badge.code}
        </span>
        <span className="diff-file-ident">
          <span className="diff-file-name">{item.name}</span>
          {!opts.hideDir && item.dir && <span className="diff-file-dir">{item.dir}</span>}
        </span>
        <span className="diff-file-right">
          {item.noteCount > 0 && <span className="tab-count warn">{item.noteCount}</span>}
          <span className="diff-row-stat">
            {item.file.add > 0 && <span className="add">+{item.file.add}</span>}
            {item.file.del > 0 && <span className="del">−{item.file.del}</span>}
            {item.file.add === 0 && item.file.del === 0 && <span className="zero">0</span>}
          </span>
        </span>
      </button>
    );
  };

  const canMutateFiles = isGitWorkspace && effectiveScope !== 'branch';
  const showStageFileBtn = Boolean(
    canMutateFiles && onStageFile && (effectiveScope === 'unstaged' || effectiveScope === 'all'),
  );
  const showUnstageFileBtn = Boolean(
    canMutateFiles &&
      onUnstageFile &&
      (effectiveScope === 'staged' || (effectiveScope === 'all' && activeIsStaged)),
  );
  const showDiscardFileBtn = Boolean(
    canMutateFiles && onDiscardFile && effectiveScope !== 'staged',
  );

  const showStageHunkBtn = Boolean(
    canMutateFiles && onStageHunk && effectiveScope !== 'staged' && !activeIsUntracked,
  );
  const showUnstageHunkBtn = Boolean(
    canMutateFiles && onUnstageHunk && effectiveScope === 'staged',
  );
  const showDiscardHunkBtn = Boolean(
    canMutateFiles && onDiscardHunk && effectiveScope !== 'staged' && !activeIsUntracked,
  );

  useEffect(() => {
    if (!highlightTarget || !highlightTarget.line) return;
    const raf = requestAnimationFrame(() => {
      const root = workbenchRef.current;
      if (!root) return;
      const targetEl = root.querySelector<HTMLElement>(
        `[data-diff-line="${highlightTarget.line}"]`,
      );
      targetEl?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    });
    return () => cancelAnimationFrame(raf);
  }, [highlightTarget?.path, highlightTarget?.line, highlightTarget?.nonce]);

  return (
    <div className="diff-workbench" ref={workbenchRef}>
      {truncationNotice && (
        <div
          className="prb-error"
          role="status"
          style={{ padding: '6px 12px', borderBottom: '1px solid var(--line-soft)' }}
        >
          <span>{truncationNotice}</span>
        </div>
      )}
      {/* Unified Single-Row Diff Toolbar (Files + Scope + Stats + AI/PR + View Mode + Commit) */}
      <div className="diff-nav-bar diff-unified-bar">
        <div className="diff-nav-left">
          {fileCount > 1 ? (
            <>
              <button
                type="button"
                className={`diff-files-toggle ${filesOpen ? 'open' : ''}`}
                aria-expanded={filesOpen}
                title={filesOpen ? '收起改动文件列表' : '展开改动文件列表'}
                onClick={() => setFilesOpen((v) => !v)}
              >
                <Files size={13} strokeWidth={1.6} trigger="none" />
                <span className="diff-files-count">
                  <span className="num">{fileCount}</span> 文件
                </span>
                <ChevronDown
                  size={12}
                  strokeWidth={1.6}
                  className={`diff-toggle-chev ${filesOpen ? 'open' : ''}`}
                  trigger="none"
                />
              </button>

              <div className="diff-stepper" role="group" aria-label="切换改动文件">
                <button
                  type="button"
                  className="icon-btn xs"
                  disabled={activeIdx <= 0}
                  title="上一个文件"
                  aria-label="上一个文件"
                  onClick={() => selectFile(Math.max(0, activeIdx - 1))}
                >
                  <ChevronLeft size={13} strokeWidth={1.6} trigger="none" />
                </button>
                <span className="diff-step-pos">
                  {activeIdx + 1}/{fileCount}
                </span>
                <button
                  type="button"
                  className="icon-btn xs"
                  disabled={activeIdx >= fileCount - 1}
                  title="下一个文件"
                  aria-label="下一个文件"
                  onClick={() => selectFile(Math.min(fileCount - 1, activeIdx + 1))}
                >
                  <ChevronRight size={13} strokeWidth={1.6} trigger="none" />
                </button>
              </div>
            </>
          ) : (
            <span className="diff-single-label">
              <Files size={13} strokeWidth={1.6} trigger="none" />
              <span>{fileCount === 1 ? '1 文件' : '无改动'}</span>
            </span>
          )}

          <span className="diff-bar-sep" aria-hidden="true" />

          <div className="gdo-seg" role="tablist" aria-label="Diff 范围">
            {DIFF_SCOPE_ITEMS.map((item) => {
              const isActive = effectiveScope === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  role="tab"
                  aria-selected={isActive}
                  disabled={!isGitWorkspace && item.id !== 'all'}
                  title={
                    item.id === 'branch' && baseBranch
                      ? `分支改动 — 相对 ${baseBranch}`
                      : item.title
                  }
                  className={`gdo-seg-btn ${isActive ? 'active' : ''}`}
                  onClick={() => handleScopeChange(item.id)}
                >
                  {isActive && <SlidingIndicator layoutId={`gdo-scope-${scopeSegId}`} />}
                  <span>{item.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div className="diff-nav-right">
          {(totals.add > 0 || totals.del > 0) && (
            <span
              className="diffstat diff-total-stat"
              title={fileCount > 1 ? `全部 ${fileCount} 个文件合计变更` : '当前文件变更'}
            >
              <span className="add">+{totals.add}</span>
              <span className="del">−{totals.del}</span>
            </span>
          )}

          {extraToolbarActions ?? (
            onRunAiReview && isGitWorkspace && fileCount > 0 && (
              <button
                type="button"
                className="icon-btn sm action-icon"
                disabled={runningAiReview}
                title={runningAiReview ? 'AI 自审中…' : '独立 AI 自审当前改动'}
                aria-label={runningAiReview ? 'AI 自审中' : '独立 AI 自审当前改动'}
                onClick={onRunAiReview}
              >
                {runningAiReview ? (
                  <LoaderCircle size={13} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                ) : (
                  <Sparkles size={13} strokeWidth={1.6} trigger="none" />
                )}
              </button>
            )
          )}

          <button
            type="button"
            className={`icon-btn sm action-icon ${viewMode === 'split' ? 'active' : ''}`}
            aria-pressed={viewMode === 'split'}
            title={
              viewMode === 'unified'
                ? '当前单栏 (Unified)，点击切换双栏对比 (Split)'
                : '当前双栏 (Split)，点击切换单栏对比 (Unified)'
            }
            aria-label={viewMode === 'unified' ? '切换为双栏对比视图' : '切换为单栏对比视图'}
            onClick={() => setViewMode((v) => (v === 'unified' ? 'split' : 'unified'))}
          >
            {viewMode === 'split' ? (
              <Columns2 size={14} strokeWidth={1.6} trigger="none" />
            ) : (
              <Rows size={14} strokeWidth={1.6} trigger="none" />
            )}
          </button>

          {onOpenCommitPopover && isGitWorkspace && (
            <button
              type="button"
              className="gdo-commit-trigger"
              title={
                effectiveBranch
                  ? `提交、分支与 Worktree 管理（当前分支 ${effectiveBranch}）`
                  : '打开提交、分支与 Worktree 管理'
              }
              onClick={onOpenCommitPopover}
            >
              <GitCommit size={13} strokeWidth={1.6} trigger="none" />
              <span>提交</span>
            </button>
          )}

          {showFileList && hasNestedDirs && (
            <button
              type="button"
              className={`icon-btn sm action-icon ${groupByDir ? 'active' : ''}`}
              aria-pressed={groupByDir}
              title={groupByDir ? '切换为紧凑平铺列表' : '按目录分组展示'}
              aria-label={groupByDir ? '切换为紧凑平铺列表' : '按目录分组展示'}
              onClick={() => setGroupByDir((v) => !v)}
            >
              <ListTree size={14} strokeWidth={1.6} trigger="none" />
            </button>
          )}

          {isGitWorkspace && (
            <button
              type="button"
              className="icon-btn sm action-icon"
              disabled={refreshingDiff}
              title="刷新 Git 改动"
              aria-label="刷新 Git 改动"
              onClick={() => void onRefreshGitDiff()}
            >
              <RotateCw
                size={14}
                strokeWidth={1.6}
                className={refreshingDiff ? 'run-icon' : undefined}
              />
            </button>
          )}
        </div>
      </div>

      {/* Main Split: File List + Diff Viewer */}
      {!activeFile ? (
        <div className="gdo-scope-empty">
          <FileDiff size={24} strokeWidth={1.5} color="var(--ink-muted)" trigger="none" />
          <div className="gdo-scope-empty-title">
            {effectiveScope === 'staged'
              ? '暂存区暂无文件'
              : effectiveScope === 'unstaged'
                ? '工作区暂无未暂存改动'
                : effectiveScope === 'branch'
                  ? `相对 ${baseBranch ?? 'main'} 暂无分支差异`
                  : '当前范围暂无改动文件'}
          </div>
          <div className="gdo-scope-empty-sub">
            {effectiveScope !== 'all'
              ? '可切换回「全部」查看工作区所有变更，或刷新 Git 状态。'
              : '修改或新增代码文件后，点击右上角刷新即可查看实时 Diff。'}
          </div>
          {effectiveScope !== 'all' && (
            <button
              type="button"
              className="btn secondary sm"
              onClick={() => handleScopeChange('all')}
            >
              切换到全部改动
            </button>
          )}
        </div>
      ) : (
        <div className={`diff-split ${showFileList ? 'has-list' : 'list-collapsed'}`}>
          {showFileList && (
            <div className="diff-file-pane" aria-label="改动文件列表">
              {showFilter && (
                <div className="diff-file-filter">
                  <Search size={12} strokeWidth={1.6} className="diff-filter-icon" trigger="none" />
                  <input
                    type="text"
                    className="diff-filter-input"
                    value={filterQuery}
                    onChange={(e) => setFilterQuery(e.target.value)}
                    placeholder={`筛选 ${fileCount} 个文件…`}
                    aria-label="筛选改动文件"
                  />
                  {filterQuery && (
                    <button
                      type="button"
                      className="diff-filter-clear"
                      aria-label="清空筛选"
                      onClick={() => setFilterQuery('')}
                    >
                      <X size={11} strokeWidth={1.6} trigger="none" />
                    </button>
                  )}
                </div>
              )}

              <div
                className="diff-file-list"
                role="tablist"
                aria-orientation="vertical"
                aria-label="改动文件"
                onKeyDown={handleListKeyDown}
              >
                {filteredFiles.length === 0 ? (
                  <div className="diff-filter-empty">
                    <span>未找到匹配「{filterQuery}」的文件</span>
                    <button
                      type="button"
                      className="link-btn"
                      onClick={() => setFilterQuery('')}
                    >
                      清空筛选
                    </button>
                  </div>
                ) : groupByDir ? (
                  groupedDirectories.map(({ dir, items }) => {
                    const isRoot = dir === '';
                    const isCollapsed = Boolean(collapsedDirs[dir]);
                    if (isRoot) {
                      return (
                        <div className="diff-dir-group" key="__root__">
                          {items.map((item) => renderFileRow(item, { hideDir: true }))}
                        </div>
                      );
                    }
                    return (
                      <div className="diff-dir-group" key={dir}>
                        <button
                          type="button"
                          className="diff-dir-head"
                          aria-expanded={!isCollapsed}
                          title={dir}
                          onClick={() =>
                            setCollapsedDirs((prev) => ({ ...prev, [dir]: !prev[dir] }))
                          }
                        >
                          {isCollapsed ? (
                            <ChevronRight size={11} strokeWidth={1.6} trigger="none" />
                          ) : (
                            <ChevronDown size={11} strokeWidth={1.6} trigger="none" />
                          )}
                          {isCollapsed ? (
                            <Folder size={12} strokeWidth={1.6} trigger="none" />
                          ) : (
                            <FolderOpen size={12} strokeWidth={1.6} trigger="none" />
                          )}
                          <span className="diff-dir-path">{dir}</span>
                          <span className="diff-dir-count">{items.length}</span>
                        </button>
                        {!isCollapsed &&
                          items.map((item) =>
                            renderFileRow(item, { hideDir: true, indented: true }),
                          )}
                      </div>
                    );
                  })
                ) : (
                  filteredFiles.map((item) => renderFileRow(item))
                )}
              </div>
            </div>
          )}

          <div className="diff-viewer-pane" ref={viewerPaneRef}>
            <div className="diff-surface">
              {/* Sticky File Header with Untracked Badge & Per-File Git Actions */}
              <div className="diff-file-head">
                <div className="diff-file-head-path" title={activeFile.path}>
                  {activeBadge && (
                    <span
                      className={`diff-status-badge ${activeBadge.tone}`}
                      aria-label={activeBadge.label}
                    >
                      {activeBadge.code}
                    </span>
                  )}
                  <span className="diff-path-crumb">
                    {activeMeta.dir && <span className="diff-path-dir">{activeMeta.dir}/</span>}
                    <span className="diff-path-base">{activeMeta.name}</span>
                  </span>
                  {activeIsUntracked && (
                    <span className="gdo-untracked-pill" title="Git 尚未跟踪的新建文件">
                      Untracked 新文件
                    </span>
                  )}
                  {!activeIsUntracked && activeIsStaged && (
                    <span className="gdo-staged-pill">已暂存</span>
                  )}
                </div>

                <div className="diff-file-head-actions">
                  <span className="diffstat">
                    <span className="add">+{activeFile.add}</span>
                    <span className="del">−{activeFile.del}</span>
                  </span>

                  {(showStageFileBtn || showUnstageFileBtn || showDiscardFileBtn) && (
                    <div className="gdo-action-group">
                      {showStageFileBtn && onStageFile && (
                        <button
                          type="button"
                          className="gdo-mini-btn ok"
                          disabled={busyActionKey !== null}
                          title={`暂存 ${activeFile.path}`}
                          onClick={() =>
                            void runGitMutation(
                              `stage-file:${activeFile.path}`,
                              () => onStageFile(activeFile.path),
                              '暂存文件失败',
                            )
                          }
                        >
                          {busyActionKey === `stage-file:${activeFile.path}` ? (
                            <LoaderCircle size={11} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                          ) : (
                            <Plus size={11} strokeWidth={1.8} trigger="none" />
                          )}
                          <span>暂存</span>
                        </button>
                      )}

                      {showUnstageFileBtn && onUnstageFile && (
                        <button
                          type="button"
                          className="gdo-mini-btn"
                          disabled={busyActionKey !== null}
                          title={`取消暂存 ${activeFile.path}`}
                          onClick={() =>
                            void runGitMutation(
                              `unstage-file:${activeFile.path}`,
                              () => onUnstageFile(activeFile.path),
                              '取消暂存失败',
                            )
                          }
                        >
                          {busyActionKey === `unstage-file:${activeFile.path}` ? (
                            <LoaderCircle size={11} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                          ) : (
                            <Minus size={11} strokeWidth={1.8} trigger="none" />
                          )}
                          <span>取消暂存</span>
                        </button>
                      )}

                      {showDiscardFileBtn && onDiscardFile && (
                        confirmDiscardFile === activeFile.path ? (
                          <span className="gdo-inline-confirm" role="alert">
                            <span className="gdo-inline-confirm-text">
                              {activeIsUntracked ? '删除新文件？' : '放弃改动？'}
                            </span>
                            <button
                              type="button"
                              className="gdo-mini-btn danger-solid"
                              disabled={busyActionKey !== null}
                              onClick={() => {
                                const path = activeFile.path;
                                const untracked = activeIsUntracked;
                                setConfirmDiscardFile(null);
                                void runGitMutation(
                                  `discard-file:${path}`,
                                  () => onDiscardFile(path, untracked),
                                  '放弃改动失败',
                                );
                              }}
                            >
                              确认
                            </button>
                            <button
                              type="button"
                              className="gdo-mini-btn"
                              onClick={() => setConfirmDiscardFile(null)}
                            >
                              取消
                            </button>
                          </span>
                        ) : (
                          <button
                            type="button"
                            className="gdo-mini-btn danger"
                            disabled={busyActionKey !== null}
                            title={
                              activeIsUntracked
                                ? `删除未跟踪文件 ${activeFile.path}`
                                : `放弃 ${activeFile.path} 的未暂存改动`
                            }
                            onClick={() => {
                              setConfirmDiscardHunkId(null);
                              setConfirmDiscardFile(activeFile.path);
                            }}
                          >
                            {busyActionKey === `discard-file:${activeFile.path}` ? (
                              <LoaderCircle size={11} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                            ) : (
                              <RotateCcw size={11} strokeWidth={1.7} trigger="none" />
                            )}
                            <span>放弃改动</span>
                          </button>
                        )
                      )}
                    </div>
                  )}

                  <button
                    type="button"
                    className="icon-btn xs"
                    title="复制相对路径"
                    aria-label="复制相对路径"
                    onClick={() => void handleCopyPath()}
                  >
                    {copiedPath ? (
                      <Check size={12} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />
                    ) : (
                      <Copy size={12} strokeWidth={1.6} trigger="none" />
                    )}
                  </button>
                </div>
              </div>

              {/* Hunked Diff Body (Unified or Split Side-by-Side) */}
              <div className="diff-scroll-x">
                {parsedHunks.length === 0 ? (
                  <div className="gdo-scope-empty" style={{ minHeight: 110 }}>
                    <span className="gdo-scope-empty-sub">
                      该文件无可显示的文本行差异（可能为空文件、权限变更或二进制文件）。
                    </span>
                  </div>
                ) : (
                  parsedHunks.map((hunk) => {
                    const showHunkHeader =
                      parsedHunks.length > 1 ||
                      showStageHunkBtn ||
                      showUnstageHunkBtn ||
                      showDiscardHunkBtn ||
                      Boolean(hunk.contextLabel);

                    return (
                      <div className="gdo-hunk-block" key={hunk.id}>
                        {showHunkHeader && (
                          <div className="gdo-hunk-head">
                            <div className="gdo-hunk-meta">
                              <span className="gdo-hunk-range">{hunk.header}</span>
                              {hunk.contextLabel && (
                                <span className="gdo-hunk-ctx">{hunk.contextLabel}</span>
                              )}
                              <span className="gdo-hunk-stat">
                                {hunk.addCount > 0 && <span className="add">+{hunk.addCount}</span>}
                                {hunk.delCount > 0 && <span className="del">−{hunk.delCount}</span>}
                              </span>
                            </div>

                            {(showStageHunkBtn || showUnstageHunkBtn || showDiscardHunkBtn) && (
                              <div className="gdo-action-group">
                                {showStageHunkBtn && onStageHunk && (
                                  <button
                                    type="button"
                                    className="gdo-mini-btn ok"
                                    disabled={busyActionKey !== null}
                                    title="仅暂存此 Hunk 块"
                                    onClick={() =>
                                      void runGitMutation(
                                        `stage-hunk:${hunk.id}`,
                                        () => onStageHunk(hunk.patch),
                                        '暂存 Hunk 失败',
                                      )
                                    }
                                  >
                                    {busyActionKey === `stage-hunk:${hunk.id}` ? (
                                      <LoaderCircle size={10} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                                    ) : (
                                      <Plus size={10} strokeWidth={1.8} trigger="none" />
                                    )}
                                    <span>暂存</span>
                                  </button>
                                )}

                                {showUnstageHunkBtn && onUnstageHunk && (
                                  <button
                                    type="button"
                                    className="gdo-mini-btn"
                                    disabled={busyActionKey !== null}
                                    title="仅取消暂存此 Hunk 块"
                                    onClick={() =>
                                      void runGitMutation(
                                        `unstage-hunk:${hunk.id}`,
                                        () => onUnstageHunk(hunk.patch),
                                        '取消暂存 Hunk 失败',
                                      )
                                    }
                                  >
                                    {busyActionKey === `unstage-hunk:${hunk.id}` ? (
                                      <LoaderCircle size={10} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                                    ) : (
                                      <Minus size={10} strokeWidth={1.8} trigger="none" />
                                    )}
                                    <span>取消暂存</span>
                                  </button>
                                )}

                                {showDiscardHunkBtn && onDiscardHunk && (
                                  confirmDiscardHunkId === hunk.id ? (
                                    <span className="gdo-inline-confirm" role="alert">
                                      <span className="gdo-inline-confirm-text">放弃此块？</span>
                                      <button
                                        type="button"
                                        className="gdo-mini-btn danger-solid"
                                        disabled={busyActionKey !== null}
                                        onClick={() => {
                                          setConfirmDiscardHunkId(null);
                                          void runGitMutation(
                                            `discard-hunk:${hunk.id}`,
                                            () => onDiscardHunk(hunk.patch),
                                            '放弃 Hunk 失败',
                                          );
                                        }}
                                      >
                                        确认
                                      </button>
                                      <button
                                        type="button"
                                        className="gdo-mini-btn"
                                        onClick={() => setConfirmDiscardHunkId(null)}
                                      >
                                        取消
                                      </button>
                                    </span>
                                  ) : (
                                    <button
                                      type="button"
                                      className="gdo-mini-btn danger"
                                      disabled={busyActionKey !== null}
                                      title="放弃此 Hunk 块的未暂存改动"
                                      onClick={() => {
                                        setConfirmDiscardFile(null);
                                        setConfirmDiscardHunkId(hunk.id);
                                      }}
                                    >
                                      {busyActionKey === `discard-hunk:${hunk.id}` ? (
                                        <LoaderCircle size={10} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                                      ) : (
                                        <RotateCcw size={10} strokeWidth={1.7} trigger="none" />
                                      )}
                                      <span>放弃改动</span>
                                    </button>
                                  )
                                )}
                              </div>
                            )}
                          </div>
                        )}

                        {viewMode === 'unified' ? (
                          <div className="diff-lines">
                            {hunk.lines.map((entry) => {
                              const { lineObj } = entry;
                              const sign =
                                lineObj.kind === 'add'
                                  ? '+'
                                  : lineObj.kind === 'del'
                                    ? '−'
                                    : ' ';
                              return (
                                <React.Fragment key={`${hunk.id}-${entry.rawIndex}`}>
                                  <div
                                    data-diff-line={entry.newLn ?? lineObj.ln}
                                    className={`gdo-u-line ${
                                      lineObj.kind === 'add'
                                        ? 'add'
                                        : lineObj.kind === 'del'
                                          ? 'del'
                                          : ''
                                    }`}
                                  >
                                    <span className="diff-ln">{lineObj.ln}</span>
                                    <button
                                      type="button"
                                      className="diff-plus"
                                      title={`L${lineObj.ln} 留修改意见`}
                                      aria-label={`在第 ${lineObj.ln} 行留修改意见`}
                                      onClick={() => {
                                        setEditingLine({ fileIdx: activeIdx, line: lineObj.ln });
                                        setInlineDraft('');
                                      }}
                                    >
                                      <Plus size={11} strokeWidth={1.6} trigger="none" />
                                    </button>
                                    <span className="gdo-sign" aria-hidden="true">
                                      {sign}
                                    </span>
                                    <span className="gdo-code">{renderCodeContent(entry)}</span>
                                  </div>

                                  {canonicalRawIndexByLine.get(lineObj.ln) === entry.rawIndex &&
                                    renderInlineNotesAndEditor([lineObj.ln])}
                                </React.Fragment>
                              );
                            })}
                          </div>
                        ) : (
                          <div className="gdo-split-table">
                            {buildSplitRows(hunk.lines).map((row) => {
                              const rowLines: number[] = [];
                              if (
                                row.right &&
                                canonicalRawIndexByLine.get(row.right.lineObj.ln) ===
                                  row.right.rawIndex
                              ) {
                                rowLines.push(row.right.lineObj.ln);
                              }
                              if (
                                row.left &&
                                row.left !== row.right &&
                                canonicalRawIndexByLine.get(row.left.lineObj.ln) ===
                                  row.left.rawIndex
                              ) {
                                rowLines.push(row.left.lineObj.ln);
                              }

                              return (
                                <React.Fragment key={`${hunk.id}-${row.key}`}>
                                  <div className="gdo-split-row">
                                    {/* Left (Old) Column */}
                                    <div
                                      className={`gdo-split-cell left ${
                                        !row.left
                                          ? 'empty'
                                          : row.left.lineObj.kind === 'del'
                                            ? 'del'
                                            : ''
                                      }`}
                                    >
                                      <span className="gdo-split-ln">
                                        {row.left ? row.left.oldLn ?? row.left.lineObj.ln : ''}
                                      </span>
                                      {row.left && !row.right ? (
                                        <button
                                          type="button"
                                          className="diff-plus"
                                          title={`L${row.left.lineObj.ln} 留修改意见`}
                                          aria-label={`在第 ${row.left.lineObj.ln} 行留修改意见`}
                                          onClick={() => {
                                            setEditingLine({
                                              fileIdx: activeIdx,
                                              line: row.left!.lineObj.ln,
                                            });
                                            setInlineDraft('');
                                          }}
                                        >
                                          <Plus size={10} strokeWidth={1.6} trigger="none" />
                                        </button>
                                      ) : (
                                        <span aria-hidden="true" />
                                      )}
                                      <span className="gdo-sign" aria-hidden="true">
                                        {row.left?.lineObj.kind === 'del' ? '−' : ''}
                                      </span>
                                      <span className="gdo-code">
                                        {row.left ? renderCodeContent(row.left) : ''}
                                      </span>
                                    </div>

                                    {/* Right (New) Column */}
                                    <div
                                      className={`gdo-split-cell right ${
                                        !row.right
                                          ? 'empty'
                                          : row.right.lineObj.kind === 'add'
                                            ? 'add'
                                            : ''
                                      }`}
                                    >
                                      <span className="gdo-split-ln">
                                        {row.right ? row.right.newLn ?? row.right.lineObj.ln : ''}
                                      </span>
                                      {row.right ? (
                                        <button
                                          type="button"
                                          className="diff-plus"
                                          title={`L${row.right.lineObj.ln} 留修改意见`}
                                          aria-label={`在第 ${row.right.lineObj.ln} 行留修改意见`}
                                          onClick={() => {
                                            setEditingLine({
                                              fileIdx: activeIdx,
                                              line: row.right!.lineObj.ln,
                                            });
                                            setInlineDraft('');
                                          }}
                                        >
                                          <Plus size={10} strokeWidth={1.6} trigger="none" />
                                        </button>
                                      ) : (
                                        <span aria-hidden="true" />
                                      )}
                                      <span className="gdo-sign" aria-hidden="true">
                                        {row.right?.lineObj.kind === 'add' ? '+' : ''}
                                      </span>
                                      <span className="gdo-code">
                                        {row.right ? renderCodeContent(row.right) : ''}
                                      </span>
                                    </div>
                                  </div>

                                  {renderInlineNotesAndEditor(rowLines)}
                                </React.Fragment>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
            </div>

            {pendingNotes.length > 0 && (
              <div className="diff-feedback-bar">
                <span className="tag warn">
                  <span className="num">{pendingNotes.length}</span> 条意见
                </span>
                <button
                  type="button"
                  className="btn primary sm"
                  onClick={() => void dispatchFeedback()}
                >
                  <Send size={14} strokeWidth={1.6} />
                  <span>发给智能体修复</span>
                </button>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

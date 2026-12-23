import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Blocks,
  Bot,
  CheckSquare,
  Code2,
  Command,
  Compass,
  Eraser,
  FileCode,
  FileDiff,
  Folder,
  Forward,
  GitCommit,
  GitFork,
  History,
  MessageSquare,
  Plus,
  RotateCcw,
  Search,
  Shrink,
  Sliders,
  Sparkles,
  Terminal,
  Users,
} from 'lucide-react';
import {
  filterMentionableBots,
  formatMentionPathToken,
  isLineReferenceQuery,
  isPositionInsideCodeSpan,
  parseInlineFileSymbolQuery,
  rankWorkspaceFileCandidates,
  type MentionCommitCandidate,
  type MentionTerminalCandidate,
} from '../lib/contextMentions';
import {
  buildSlashCatalog,
  detectSlashArgTrigger,
  isPathWord,
  KEEL_BUILTIN_SLASH_COMMANDS,
  resolveSlashSelectionBehavior,
  SLASH_MENU_GROUP_TITLES,
  type AcpAvailableCommand,
  type ComposerSlashItem,
  type LocalSkillCandidate,
  type SlashArgTriggerMatch,
  type SlashMenuGroup,
} from '../lib/slashCommands';
import type {
  AcpConfigOption,
  BotTodoRecord,
  CodeSymbolItem,
  DiffFile,
  EngineId,
  GlobalAgent,
  SharedBotRecord,
  WorkerNode,
  WorkspaceTreeNode,
} from '../types/ipc';
import { EntityMonogram } from './EntityMonogram';
import { AnchoredPopover } from './motion/Overlays';
import '../styles/composer-chat-orca.css';

export {
  KEEL_BUILTIN_SLASH_COMMANDS,
  type AcpAvailableCommand,
  type ComposerSlashItem,
  type LocalSkillCandidate,
  type MentionCommitCandidate,
  type MentionTerminalCandidate,
};

/* ============================================================================
   Public Types
   ============================================================================ */

export type ComposerMentionCategory =
  | 'bot'
  | 'file'
  | 'folder'
  | 'diff'
  | 'commit'
  | 'terminal'
  | 'todo'
  | 'symbol';

/** Top-level category filter chips (`git` combines Diff + Commit cleanly) */
export type MentionCategoryTab = 'all' | 'file' | 'git' | 'terminal' | 'bot' | 'todo';

export interface ComposerMentionItem {
  id: string;
  category: ComposerMentionCategory;
  /** Canonical token inserted into draft (e.g. `@dev-lead`, `@file:src/App.tsx`, `@diff`) */
  token: string;
  /** Primary display title */
  label: string;
  /** Secondary path, git message, terminal preview, or bot subtitle */
  description?: string;
  /** Compact right-aligned badge/stat hint (e.g. `+42 -18`, `a1b2c3d`, `待办`) */
  hint?: string;
  /** Engine for Bot / Swarm items */
  engine?: EngineId;
  /** Monogram seed / supervisor flag for `@bot` */
  seed?: string;
  isSupervisor?: boolean;
  /** Raw payload value (relative path, sha, handle, seq, etc.) */
  value?: string;
  /** When true (e.g. remote bot blocked by `firewall: true`), cannot be inserted */
  disabled?: boolean;
  disabledReason?: string;
  /** Optional arbitrary metadata for caller */
  meta?: Record<string, unknown>;
}

export interface ComposerTriggerMatch {
  mode: '@' | '/';
  start: number;
  end: number;
  query: string;
}

export interface SlashArgCandidate {
  id: string;
  label: string;
  description?: string;
  badge?: string;
  /** Text inserted in place of current argument query */
  insertValue: string;
  /** Optional direct action callback (e.g. direct model switch from `/model `) */
  directAction?: () => void;
}

const MENTION_TAB_ORDER: MentionCategoryTab[] = ['all', 'file', 'git', 'terminal', 'bot', 'todo'];

const MENTION_TAB_LABELS: Record<MentionCategoryTab, string> = {
  all: '全部',
  file: '文件',
  git: 'Git',
  terminal: '终端',
  bot: 'Bot',
  todo: '事项',
};

const MENTION_CATEGORY_META: Record<
  ComposerMentionCategory,
  { label: string; groupTitle: string; prefix: string; tab: MentionCategoryTab }
> = {
  bot: { label: 'Bot', groupTitle: 'Bot 与协同成员', prefix: 'bot', tab: 'bot' },
  diff: { label: 'Diff', groupTitle: 'Git 变更 (@diff)', prefix: 'diff', tab: 'git' },
  commit: { label: '提交', groupTitle: '最近提交 (@commit)', prefix: 'commit', tab: 'git' },
  file: { label: '文件', groupTitle: '工作区文件 (@file)', prefix: 'file', tab: 'file' },
  folder: { label: '目录', groupTitle: '工作区目录 (@folder)', prefix: 'folder', tab: 'file' },
  terminal: { label: '终端', groupTitle: '终端输出 (@terminal)', prefix: 'terminal', tab: 'terminal' },
  todo: { label: '事项', groupTitle: '本地事项 (@todo)', prefix: 'todo', tab: 'todo' },
  symbol: { label: '符号', groupTitle: '代码符号 (@sym)', prefix: 'sym', tab: 'file' },
};

const CATEGORY_PREFIX_ALIAS: Record<string, MentionCategoryTab | 'folder' | 'commit' | 'diff' | 'symbol'> = {
  bot: 'bot',
  agent: 'bot',
  file: 'file',
  f: 'file',
  folder: 'folder',
  dir: 'folder',
  diff: 'diff',
  git: 'git',
  commit: 'commit',
  log: 'commit',
  terminal: 'terminal',
  term: 'terminal',
  pty: 'terminal',
  todo: 'todo',
  task: 'todo',
  sym: 'symbol',
  symbol: 'symbol',
};

const TODO_STATUS_LABELS: Record<string, string> = {
  todo: '待办',
  in_progress: '进行中',
  waiting: '等待中',
  done: '已完成',
  cancelled: '已取消',
};

/* ============================================================================
   Trigger Detection, Fuzzy Scoring & Text Replacement Helpers
   ============================================================================ */

/**
 * Detects an active `@` context mention or `/` slash command token at `caretPos`.
 * - `/` triggers ONLY at start of draft (ignoring leading whitespace) and excludes paths (`/src/a.ts`).
 * - `@` triggers at index 0 or after whitespace / punctuation / CJK, excluding emails, code spans,
 *   and completed line references (`@App.tsx:10-30`).
 */
export function detectComposerTrigger(
  draft: string,
  caretPos: number = draft.length,
): ComposerTriggerMatch | null {
  const safeCaret = Math.max(0, Math.min(draft.length, caretPos));
  if (isPositionInsideCodeSpan(draft, safeCaret)) {
    return null;
  }

  const before = draft.slice(0, safeCaret);

  // 1. Slash command at start of draft (or first non-whitespace token)
  if (!before.includes('\n')) {
    const slashMatch = /^(\s*)(\/[^\s]*)$/.exec(before);
    if (slashMatch) {
      const rawToken = slashMatch[2];
      if (isPathWord(rawToken)) {
        return null;
      }
      const start = slashMatch[1].length;
      return {
        mode: '/',
        start,
        end: safeCaret,
        query: rawToken.slice(1),
      };
    }
  }

  // 2. Context mention `@query` (supports CJK left boundary, excludes emails/SSH/npm versions)
  const mentionMatch = /(^|[^a-zA-Z0-9._+-])(@[^\s@]*)$/.exec(before);
  if (mentionMatch) {
    const token = mentionMatch[2];
    const query = token.slice(1);
    if (isLineReferenceQuery(query)) {
      return null;
    }
    const start = safeCaret - token.length;
    return {
      mode: '@',
      start,
      end: safeCaret,
      query,
    };
  }

  return null;
}

export function fuzzyScore(query: string, target: string): number {
  const q = query.trim().toLowerCase();
  if (!q) return 1;
  const t = target.toLowerCase();
  if (!t) return -1;

  if (t === q) return 1000;
  if (t.startsWith(q)) return 850 - Math.min(t.length - q.length, 40) * 0.5;

  const idx = t.indexOf(q);
  if (idx >= 0) {
    const boundaryBonus = idx === 0 || /[\s/_.:@-]/.test(t[idx - 1]) ? 120 : 0;
    return 560 + boundaryBonus - idx * 2 - Math.min(t.length - q.length, 80) * 0.25;
  }

  let qi = 0;
  let score = 0;
  let consecutive = 0;
  let lastMatchIdx = -2;

  for (let ti = 0; ti < t.length && qi < q.length; ti += 1) {
    if (t[ti] === q[qi]) {
      const isBoundary = ti === 0 || /[\s/_.:@-]/.test(t[ti - 1]);
      if (ti === lastMatchIdx + 1) {
        consecutive += 1;
        score += 18 + consecutive * 6;
      } else {
        consecutive = 0;
        score += isBoundary ? 24 : 8;
      }
      lastMatchIdx = ti;
      qi += 1;
    }
  }

  if (qi < q.length) return -1;
  return Math.max(1, score - Math.min(t.length - q.length, 100) * 0.2);
}

export function applyComposerMentionSelection(
  draft: string,
  trigger: ComposerTriggerMatch | null,
  replacement: string,
  opts?: { appendSpace?: boolean },
): { nextDraft: string; nextCaret: number } {
  const appendSpace = opts?.appendSpace ?? true;
  if (!trigger) {
    const suffix = appendSpace && !replacement.endsWith(' ') ? `${replacement} ` : replacement;
    const prefix = draft && !/\s$/.test(draft) ? `${draft} ` : draft;
    const nextDraft = `${prefix}${suffix}`;
    return { nextDraft, nextCaret: nextDraft.length };
  }

  const head = draft.slice(0, trigger.start);
  const tail = draft.slice(trigger.end);
  const needsSpace =
    appendSpace &&
    !replacement.endsWith(' ') &&
    (tail.length === 0 || !/^\s/.test(tail));
  const inserted = needsSpace ? `${replacement} ` : replacement;
  const nextDraft = `${head}${inserted}${tail}`;
  return {
    nextDraft,
    nextCaret: head.length + inserted.length,
  };
}

function parseExplicitPrefix(rawQuery: string): {
  explicitFilter: MentionCategoryTab | 'folder' | 'commit' | 'diff' | 'symbol' | null;
  searchTerm: string;
  isEmptyLockedPrefix: boolean;
} {
  const trimmed = rawQuery.trim();
  if (trimmed.startsWith('#')) {
    return {
      explicitFilter: 'todo',
      searchTerm: trimmed.slice(1),
      isEmptyLockedPrefix: trimmed.length === 1,
    };
  }
  const colonIdx = trimmed.indexOf(':');
  if (colonIdx > 0) {
    const prefix = trimmed.slice(0, colonIdx).toLowerCase();
    const mapped = CATEGORY_PREFIX_ALIAS[prefix];
    if (mapped) {
      const rest = trimmed.slice(colonIdx + 1);
      return {
        explicitFilter: mapped,
        searchTerm: rest,
        isEmptyLockedPrefix: rest.length === 0,
      };
    }
  }
  return { explicitFilter: null, searchTerm: trimmed, isEmptyLockedPrefix: false };
}

function deriveFoldersFromFiles(files: readonly string[]): string[] {
  const set = new Set<string>();
  for (const raw of files) {
    const normalized = raw.replace(/\\/g, '/').replace(/^\/+/, '');
    const parts = normalized.split('/');
    if (parts.length <= 1) continue;
    let acc = '';
    for (let i = 0; i < parts.length - 1; i += 1) {
      acc = acc ? `${acc}/${parts[i]}` : parts[i];
      if (acc) set.add(acc);
    }
  }
  return Array.from(set).sort((a, b) => a.localeCompare(b));
}

function fileBasename(pathStr: string): string {
  const clean = pathStr.replace(/\\/g, '/').replace(/\/+$/, '');
  const idx = clean.lastIndexOf('/');
  return idx >= 0 ? clean.slice(idx + 1) : clean;
}

/* ============================================================================
   Candidate Builders
   ============================================================================ */

export interface BuildMentionCandidatesInput {
  bots?: readonly SharedBotRecord[];
  /** Kept in type for backwards compatibility, intentionally NOT rendered in cleaned `@Bot` menu. */
  globalAgents?: readonly GlobalAgent[];
  workers?: readonly WorkerNode[];
  activeStandaloneBotId?: string | null;
  activeStandaloneBotHandle?: string | null;
  repoFirewall?: boolean;
  localNodeId?: string | null;
  files?: readonly string[];
  /** Backend `workspace_search_files` results (25k files / depth 12) */
  searchFileNodes?: readonly WorkspaceTreeNode[];
  openRightStagePaths?: ReadonlySet<string>;
  recentLruPaths?: ReadonlySet<string>;
  folders?: readonly string[];
  diffFiles?: readonly DiffFile[];
  diffSummary?: string | null;
  commits?: readonly MentionCommitCandidate[];
  terminals?: readonly MentionTerminalCandidate[];
  recentTerminalSnippet?: string | null;
  todos?: readonly BotTodoRecord[];
  symbolResults?: readonly { filePath: string; symbol: CodeSymbolItem }[];
  extraMentions?: readonly ComposerMentionItem[];
  fileSearchQuery?: string;
}

export function buildComposerMentionCandidates(
  input: BuildMentionCandidatesInput,
): ComposerMentionItem[] {
  const items: ComposerMentionItem[] = [];
  const seenBotHandles = new Set<string>();

  // 1. Cleaned `@Bot` list: shared_bots (excluding active 1v1 Bot self & legacy globalAgents) + Swarm workers
  const cleanedBots = filterMentionableBots(input.bots ?? [], {
    activeStandaloneBotId: input.activeStandaloneBotId,
    activeStandaloneBotHandle: input.activeStandaloneBotHandle,
    repoFirewall: input.repoFirewall,
    localNodeId: input.localNodeId,
  });

  for (const entry of cleanedBots) {
    const { bot, handle, blockedByFirewall, blockedReason } = entry;
    seenBotHandles.add(handle.toLowerCase());
    items.push({
      id: `bot:${bot.id}`,
      category: 'bot',
      token: handle,
      label: handle,
      description: blockedByFirewall
        ? `${bot.name} · ${blockedReason}`
        : bot.hostNodeName
        ? `${bot.name} · ${bot.hostNodeName}`
        : bot.name,
      hint: blockedByFirewall ? '防火墙已拦截' : bot.status === 'running' ? '运行中' : undefined,
      engine: bot.engine,
      seed: bot.id || bot.handle,
      isSupervisor: Boolean(bot.isSupervisor),
      value: handle,
      disabled: blockedByFirewall,
      disabledReason: blockedReason,
      meta: { botId: bot.id, hostNodeId: bot.hostNodeId },
    });
  }

  for (const worker of input.workers ?? []) {
    const cleanSlug = worker.slug.replace(/^@+/, '');
    if (!cleanSlug) continue;
    const handle = `@${cleanSlug}`;
    if (seenBotHandles.has(handle.toLowerCase())) continue;
    seenBotHandles.add(handle.toLowerCase());
    items.push({
      id: `worker:${worker.id}`,
      category: 'bot',
      token: handle,
      label: handle,
      description: worker.group ? `${worker.group} · Swarm 成员` : `Swarm 成员 · ${handle}`,
      hint: worker.status === 'run' ? '运行中' : 'Swarm',
      engine: worker.engine,
      seed: worker.id || cleanSlug,
      value: handle,
      meta: { workerId: worker.id, workerSlug: cleanSlug },
    });
  }

  // 2. `@diff` — Working tree, Staged, and per-file diffs
  const diffFiles = input.diffFiles ?? [];
  const diffPathMap = new Map<string, DiffFile>();
  for (const df of diffFiles) {
    diffPathMap.set(df.path.replace(/\\/g, '/').replace(/^\.\//, ''), df);
  }
  const totalAdd = diffFiles.reduce((sum, f) => sum + (f.add || 0), 0);
  const totalDel = diffFiles.reduce((sum, f) => sum + (f.del || 0), 0);
  const diffHint = diffFiles.length > 0 ? `+${totalAdd} -${totalDel}` : 'Diff';

  items.push({
    id: 'diff:working-tree',
    category: 'diff',
    token: '@diff',
    label: '@diff',
    description:
      input.diffSummary?.trim() ||
      (diffFiles.length > 0
        ? `当前工作区 ${diffFiles.length} 个未提交变更文件`
        : '引用当前工作区未提交 Git Diff'),
    hint: diffHint,
    value: 'working-tree',
  });

  items.push({
    id: 'diff:staged',
    category: 'diff',
    token: '@diff:staged',
    label: '@diff:staged',
    description: '引用已暂存（git diff --cached）的变更快照',
    hint: '暂存区',
    value: 'staged',
  });

  for (const df of diffFiles.slice(0, 12)) {
    items.push({
      id: `diff:${df.path}`,
      category: 'diff',
      token: formatMentionPathToken('diff', df.path),
      label: df.short || fileBasename(df.path),
      description: df.path,
      hint: `+${df.add} -${df.del}`,
      value: df.path,
    });
  }

  // 3. `@file` & `@folder` — Ranked via 4-tier context-aware scoring
  const combinedNodes: Array<
    Pick<WorkspaceTreeNode, 'relativePath' | 'name' | 'depth' | 'isDirectory' | 'size'>
  > = [];
  const seenRelPaths = new Set<string>();

  for (const node of input.searchFileNodes ?? []) {
    const rel = (node.relativePath || node.name).replace(/\\/g, '/').replace(/^\/+/, '');
    if (!rel || seenRelPaths.has(rel)) continue;
    seenRelPaths.add(rel);
    combinedNodes.push({
      relativePath: rel,
      name: node.name || fileBasename(rel),
      depth: node.depth,
      isDirectory: node.isDirectory,
      size: node.size,
    });
  }

  for (const f of input.files ?? []) {
    const rel = f.replace(/\\/g, '/').replace(/^\/+/, '');
    if (!rel || seenRelPaths.has(rel)) continue;
    seenRelPaths.add(rel);
    combinedNodes.push({
      relativePath: rel,
      name: fileBasename(rel),
      depth: Math.max(0, rel.split('/').length - 1),
      isDirectory: false,
      size: 0,
    });
  }

  // Also include git modified files even if not in initial shallow snapshot
  for (const df of diffFiles) {
    const rel = df.path.replace(/\\/g, '/').replace(/^\.\//, '').replace(/^\/+/, '');
    if (!rel || seenRelPaths.has(rel)) continue;
    seenRelPaths.add(rel);
    combinedNodes.push({
      relativePath: rel,
      name: fileBasename(rel),
      depth: Math.max(0, rel.split('/').length - 1),
      isDirectory: false,
      size: 0,
    });
  }

  const rankedFiles = rankWorkspaceFileCandidates({
    entries: combinedNodes.filter((n) => !n.isDirectory),
    query: input.fileSearchQuery ?? '',
    openRightStagePaths: input.openRightStagePaths,
    gitModifiedPaths: new Set(diffPathMap.keys()),
    recentLruPaths: input.recentLruPaths,
    limit: 60,
  });

  for (const rf of rankedFiles) {
    const df = diffPathMap.get(rf.relativePath);
    const statHint = df
      ? `+${df.add} -${df.del}`
      : rf.isOpenInRightStage
      ? '已打开'
      : rf.isRecent
      ? '最近'
      : undefined;
    items.push({
      id: `file:${rf.relativePath}`,
      category: 'file',
      token: formatMentionPathToken('file', rf.relativePath),
      label: rf.name,
      description: rf.relativePath,
      hint: statHint,
      value: rf.relativePath,
      meta: { rankScore: rf.score, isDirty: rf.isGitModified, isOpen: rf.isOpenInRightStage },
    });
  }

  // Directories (explicit + derived from ranked/cached file paths)
  const allFileRelStrings = Array.from(seenRelPaths);
  const folderList =
    input.folders && input.folders.length > 0
      ? Array.from(new Set(input.folders.map((d) => d.replace(/\\/g, '/').replace(/\/+$/, ''))))
      : deriveFoldersFromFiles(allFileRelStrings);

  for (const dir of folderList.slice(0, 48)) {
    items.push({
      id: `folder:${dir}`,
      category: 'folder',
      token: formatMentionPathToken('folder', dir),
      label: `${fileBasename(dir) || dir}/`,
      description: `${dir}/`,
      hint: 'Tab 展开',
      value: dir,
    });
  }

  // 4. `@commit` — Lazy-loaded recent 20 commits
  const commits = input.commits ?? [];
  if (commits.length === 0) {
    items.push({
      id: 'commit:head',
      category: 'commit',
      token: '@commit',
      label: '@commit',
      description: '引用最近一次 Git 提交快照 (HEAD)',
      hint: 'HEAD',
      value: 'HEAD',
    });
  } else {
    for (const c of commits.slice(0, 20)) {
      const short = c.shortSha || c.sha.slice(0, 7);
      items.push({
        id: `commit:${c.sha}`,
        category: 'commit',
        token: `@commit:${short}`,
        label: c.message,
        description: [short, c.author, c.date].filter(Boolean).join(' · '),
        hint: short,
        value: c.sha,
      });
    }
  }

  // 5. `@terminal` — Active PTY sessions with tail preview
  const terminals = input.terminals ?? [];
  if (terminals.length === 0) {
    items.push({
      id: 'terminal:recent',
      category: 'terminal',
      token: '@terminal',
      label: '@terminal',
      description:
        input.recentTerminalSnippet?.trim() || '引用当前工作区最近终端输出（<= 200 行）',
      hint: 'PTY',
      value: 'recent',
    });
  } else {
    for (const t of terminals) {
      items.push({
        id: `terminal:${t.id}`,
        category: 'terminal',
        token: `@terminal:${t.id}`,
        label: t.label || `终端 ${t.id}`,
        description: t.preview?.trim() || t.cwd || '引用此终端最近输出',
        hint: 'Shell',
        value: t.id,
      });
    }
  }

  // 6. `@todo` — Local bot_todos (`#seq`)
  for (const todo of (input.todos ?? []).slice(0, 24)) {
    const statusLabel = TODO_STATUS_LABELS[todo.status] ?? todo.status;
    items.push({
      id: `todo:${todo.id}`,
      category: 'todo',
      token: `@todo:${todo.seq}`,
      label: `#${todo.seq} ${todo.title}`,
      description: todo.resolutionSummary?.trim() || todo.acceptanceCriteria?.trim() || todo.botName,
      hint: statusLabel,
      value: String(todo.seq),
      meta: { todoSeq: todo.seq, todoId: todo.id },
    });
  }

  // 7. `@sym:` / `@file#sym` — Code symbols converted into exact `@file:<path>:L<line>` range chips
  for (const entry of input.symbolResults ?? []) {
    const { filePath, symbol } = entry;
    const lineRange = `L${symbol.line}`;
    items.push({
      id: `sym:${filePath}:${symbol.line}:${symbol.name}`,
      category: 'symbol',
      token: formatMentionPathToken('file', filePath, lineRange),
      label: symbol.name,
      description: symbol.detail ? `${filePath}:${lineRange} · ${symbol.detail}` : `${filePath}:${lineRange}`,
      hint: symbol.kind,
      value: `${filePath}:${lineRange}`,
      meta: { filePath, line: symbol.line },
    });
  }

  if (input.extraMentions?.length) {
    items.push(...input.extraMentions);
  }

  return items;
}

export function buildComposerSlashCandidates(
  acpCommands?: readonly AcpAvailableCommand[],
  opts?: {
    includeBuiltins?: boolean;
    hasGitRepo?: boolean;
    swarmInstalled?: boolean;
    localSkills?: readonly LocalSkillCandidate[];
    extraCommands?: readonly ComposerSlashItem[];
  },
): ComposerSlashItem[] {
  return buildSlashCatalog(acpCommands, opts);
}

/* ============================================================================
   Controller Hook (Plugs directly into Composer.tsx)
   ============================================================================ */

export interface UseComposerMentionsOptions extends BuildMentionCandidatesInput {
  draft: string;
  caretPos?: number;
  forcedMode?: '@' | '/' | null;
  onForcedModeClose?: () => void;
  acpCommands?: readonly AcpAvailableCommand[];
  includeBuiltins?: boolean;
  hasGitRepo?: boolean;
  swarmInstalled?: boolean;
  localSkills?: readonly LocalSkillCandidate[];
  extraCommands?: readonly ComposerSlashItem[];
  /** Current engine configOptions for secondary `/model ` argument completion */
  configOptions?: readonly AcpConfigOption[];
  maxMentionItems?: number;
  /** Called with debounced query when searching files (`workspace_search_files`) */
  onSearchFilesQuery?: (query: string) => void;
  /** Called when `@sym:` or `@file#sym` requests symbols for a target file */
  onSearchSymbols?: (targetFilePath: string | null, query: string) => void;
  /** Lazy-load recent 20 Git commits when user opens Git tab or types `@commit` / `@git` */
  onRequestCommits?: () => void;
  /** Refresh active PTY terminal previews when user opens Terminal tab or types `@terminal` */
  onRequestTerminals?: () => void;
  /** Drill down into directory in-place (Tab or `/` on active folder item) without closing popover */
  onDrillDownFolder?: (folderPath: string, trigger: ComposerTriggerMatch | null) => void;
  /** Reset locked prefix (`@git:` -> `@`) on Backspace */
  onResetMentionPrefix?: (trigger: ComposerTriggerMatch | null) => void;
  onSelectMention: (item: ComposerMentionItem, trigger: ComposerTriggerMatch | null) => void;
  onSelectSlash: (
    item: ComposerSlashItem,
    trigger: ComposerTriggerMatch | null,
    viaKey: 'Enter' | 'Tab' | 'Click',
  ) => void;
  onSelectSlashArg?: (
    candidate: SlashArgCandidate,
    argTrigger: SlashArgTriggerMatch,
  ) => void;
}

export interface ComposerMentionsController {
  open: boolean;
  mode: '@' | '/' | 'slash_arg';
  query: string;
  trigger: ComposerTriggerMatch | null;
  slashArgTrigger: SlashArgTriggerMatch | null;
  categoryTab: MentionCategoryTab;
  setCategoryTab: (tab: MentionCategoryTab) => void;
  tabCounts: Record<Exclude<MentionCategoryTab, 'all'>, number>;
  mentionItems: ComposerMentionItem[];
  slashItems: ComposerSlashItem[];
  slashArgItems: SlashArgCandidate[];
  activeIndex: number;
  setActiveIndex: (idx: number) => void;
  selectIndex: (idx: number, viaKey?: 'Enter' | 'Tab' | 'Click') => void;
  selectCurrent: (viaKey?: 'Enter' | 'Tab' | 'Click') => boolean;
  dismiss: () => void;
  handleKeyDown: (e: React.KeyboardEvent<HTMLElement>) => boolean;
}

export function useComposerMentionsController(
  options: UseComposerMentionsOptions,
): ComposerMentionsController {
  const {
    draft,
    caretPos,
    forcedMode = null,
    onForcedModeClose,
    bots,
    globalAgents,
    workers,
    activeStandaloneBotId,
    activeStandaloneBotHandle,
    repoFirewall,
    localNodeId,
    files,
    searchFileNodes,
    openRightStagePaths,
    recentLruPaths,
    folders,
    diffFiles,
    diffSummary,
    commits,
    terminals,
    recentTerminalSnippet,
    todos,
    symbolResults,
    extraMentions,
    acpCommands,
    includeBuiltins = true,
    hasGitRepo = true,
    swarmInstalled = true,
    localSkills,
    extraCommands,
    configOptions = [],
    maxMentionItems = 36,
    onSearchFilesQuery,
    onSearchSymbols,
    onRequestCommits,
    onRequestTerminals,
    onDrillDownFolder,
    onResetMentionPrefix,
    onSelectMention,
    onSelectSlash,
    onSelectSlashArg,
  } = options;

  const effectiveCaret = caretPos ?? draft.length;
  const trigger = useMemo(
    () => detectComposerTrigger(draft, effectiveCaret),
    [draft, effectiveCaret],
  );
  const slashArgTrigger = useMemo(
    () => (trigger ? null : detectSlashArgTrigger(draft, effectiveCaret)),
    [draft, effectiveCaret, trigger],
  );

  const [dismissedSignature, setDismissedSignature] = useState<string | null>(null);
  const [categoryTab, setCategoryTab] = useState<MentionCategoryTab>('all');
  const [activeIndex, setActiveIndex] = useState(0);
  const [userNavigatedList, setUserNavigatedList] = useState(false);

  const triggerSig = trigger
    ? `${trigger.mode}:${trigger.start}:${trigger.query}`
    : slashArgTrigger
    ? `arg:${slashArgTrigger.command}:${slashArgTrigger.query}`
    : null;

  useEffect(() => {
    if (dismissedSignature && dismissedSignature !== triggerSig) {
      setDismissedSignature(null);
    }
  }, [dismissedSignature, triggerSig]);

  const effectiveMode: '@' | '/' | 'slash_arg' | null =
    forcedMode ??
    (trigger && dismissedSignature !== triggerSig
      ? trigger.mode
      : slashArgTrigger && dismissedSignature !== triggerSig
      ? 'slash_arg'
      : null);

  const open = effectiveMode !== null;
  const mode: '@' | '/' | 'slash_arg' = effectiveMode ?? '@';
  const query =
    mode === 'slash_arg'
      ? slashArgTrigger?.query ?? ''
      : trigger && trigger.mode === mode
      ? trigger.query
      : '';

  const parsedPrefix = useMemo(() => parseExplicitPrefix(query), [query]);
  const inlineFileSym = useMemo(
    () => (mode === '@' ? parseInlineFileSymbolQuery(query) : null),
    [mode, query],
  );

  // Lazy-load commits & terminals strictly on boolean context transitions (never per-keystroke!)
  const lowerQuery = query.toLowerCase();
  const wantsCommits =
    open &&
    mode === '@' &&
    (categoryTab === 'git' ||
      parsedPrefix.explicitFilter === 'git' ||
      parsedPrefix.explicitFilter === 'commit' ||
      lowerQuery.startsWith('commit') ||
      lowerQuery.startsWith('git'));
  const wantsTerminals =
    open &&
    mode === '@' &&
    (categoryTab === 'terminal' ||
      parsedPrefix.explicitFilter === 'terminal' ||
      lowerQuery.startsWith('term') ||
      lowerQuery.startsWith('pty'));

  useEffect(() => {
    if (wantsCommits) {
      onRequestCommits?.();
    }
  }, [wantsCommits, onRequestCommits]);

  useEffect(() => {
    if (wantsTerminals) {
      onRequestTerminals?.();
    }
  }, [wantsTerminals, onRequestTerminals]);

  // 100ms debounced backend `workspace_search_files` trigger (25k files / depth 12)
  useEffect(() => {
    if (!open || mode !== '@' || !onSearchFilesQuery) return undefined;
    if (
      parsedPrefix.explicitFilter === 'bot' ||
      parsedPrefix.explicitFilter === 'commit' ||
      parsedPrefix.explicitFilter === 'terminal' ||
      parsedPrefix.explicitFilter === 'todo' ||
      parsedPrefix.explicitFilter === 'symbol' ||
      inlineFileSym
    ) {
      return undefined;
    }
    const q = parsedPrefix.searchTerm.trim();
    const timer = window.setTimeout(() => {
      onSearchFilesQuery(q);
    }, 100);
    return () => window.clearTimeout(timer);
  }, [open, mode, parsedPrefix.explicitFilter, parsedPrefix.searchTerm, inlineFileSym, onSearchFilesQuery]);

  // Symbol search trigger for `@sym:<q>` or `@file#sym`
  useEffect(() => {
    if (!open || mode !== '@' || !onSearchSymbols) return undefined;
    if (inlineFileSym) {
      const timer = window.setTimeout(() => {
        onSearchSymbols(inlineFileSym.filePath, inlineFileSym.symbolQuery);
      }, 100);
      return () => window.clearTimeout(timer);
    }
    if (parsedPrefix.explicitFilter === 'symbol') {
      const timer = window.setTimeout(() => {
        onSearchSymbols(null, parsedPrefix.searchTerm);
      }, 100);
      return () => window.clearTimeout(timer);
    }
    return undefined;
  }, [open, mode, inlineFileSym, parsedPrefix.explicitFilter, parsedPrefix.searchTerm, onSearchSymbols]);

  const allMentions = useMemo(
    () =>
      buildComposerMentionCandidates({
        bots,
        globalAgents,
        workers,
        activeStandaloneBotId,
        activeStandaloneBotHandle,
        repoFirewall,
        localNodeId,
        files,
        searchFileNodes,
        openRightStagePaths,
        recentLruPaths,
        folders,
        diffFiles,
        diffSummary,
        commits,
        terminals,
        recentTerminalSnippet,
        todos,
        symbolResults,
        extraMentions,
        fileSearchQuery:
          mode === '@' &&
          (!parsedPrefix.explicitFilter ||
            parsedPrefix.explicitFilter === 'file' ||
            parsedPrefix.explicitFilter === 'folder')
            ? parsedPrefix.searchTerm
            : '',
      }),
    [
      bots,
      globalAgents,
      workers,
      activeStandaloneBotId,
      activeStandaloneBotHandle,
      repoFirewall,
      localNodeId,
      files,
      searchFileNodes,
      openRightStagePaths,
      recentLruPaths,
      folders,
      diffFiles,
      diffSummary,
      commits,
      terminals,
      recentTerminalSnippet,
      todos,
      symbolResults,
      extraMentions,
      mode,
      parsedPrefix.explicitFilter,
      parsedPrefix.searchTerm,
    ],
  );

  const allSlashCommands = useMemo(
    () =>
      buildSlashCatalog(acpCommands, {
        includeBuiltins,
        hasGitRepo,
        swarmInstalled,
        localSkills,
        extraCommands,
      }),
    [acpCommands, includeBuiltins, hasGitRepo, swarmInstalled, localSkills, extraCommands],
  );

  const tabCounts = useMemo(() => {
    const counts: Record<Exclude<MentionCategoryTab, 'all'>, number> = {
      file: 0,
      git: 0,
      terminal: 0,
      bot: 0,
      todo: 0,
    };
    for (const item of allMentions) {
      if (item.category === 'symbol') continue;
      const tab = MENTION_CATEGORY_META[item.category].tab;
      if (tab !== 'all') {
        counts[tab] += 1;
      }
    }
    return counts;
  }, [allMentions]);

  const mentionItems = useMemo(() => {
    if (mode !== '@') return [];

    // Inline `@file#symbol` or `@sym:<query>`
    if (inlineFileSym || parsedPrefix.explicitFilter === 'symbol') {
      const symQuery = inlineFileSym ? inlineFileSym.symbolQuery : parsedPrefix.searchTerm;
      const syms = allMentions.filter((item) => item.category === 'symbol');
      if (!symQuery.trim()) return syms.slice(0, maxMentionItems);
      return syms
        .map((item) => ({
          item,
          score: Math.max(fuzzyScore(symQuery, item.label), fuzzyScore(symQuery, item.description ?? '')),
        }))
        .filter((e) => e.score >= 0)
        .sort((a, b) => b.score - a.score)
        .slice(0, maxMentionItems)
        .map((e) => e.item);
    }

    const { explicitFilter, searchTerm } = parsedPrefix;
    const activeFilter = explicitFilter ?? (categoryTab === 'all' ? null : categoryTab);

    // Check if user drilled down into a folder prefix (`@src/components/` or `@file:src/components/`)
    const drillDirPrefix =
      searchTerm.endsWith('/') && (!activeFilter || activeFilter === 'file' || activeFilter === 'folder')
        ? searchTerm.replace(/^\/+/, '')
        : null;

    const matchesFilter = (item: ComposerMentionItem): boolean => {
      if (item.category === 'symbol') return false;
      if (!activeFilter) return true;
      if (activeFilter === 'folder') return item.category === 'folder';
      if (activeFilter === 'commit') return item.category === 'commit';
      if (activeFilter === 'diff') return item.category === 'diff';
      if (activeFilter === 'file') return item.category === 'file' || item.category === 'folder';
      if (activeFilter === 'git') return item.category === 'diff' || item.category === 'commit';
      return item.category === activeFilter;
    };

    if (drillDirPrefix) {
      // Show direct children (subfolders + files) under `drillDirPrefix`
      const directFolders: ComposerMentionItem[] = [];
      const directFiles: ComposerMentionItem[] = [];
      const prefixLower = drillDirPrefix.toLowerCase();
      for (const item of allMentions) {
        if (item.category === 'folder' && item.value) {
          const v = item.value.toLowerCase();
          if (v.startsWith(prefixLower) && v.length > prefixLower.length) {
            const rest = item.value.slice(drillDirPrefix.length);
            if (!rest.includes('/')) {
              directFolders.push(item);
            }
          }
        } else if (item.category === 'file' && item.value) {
          const v = item.value.toLowerCase();
          if (v.startsWith(prefixLower)) {
            directFiles.push(item);
          }
        }
      }
      return [...directFolders, ...directFiles].slice(0, maxMentionItems);
    }

    const scored: Array<{ item: ComposerMentionItem; score: number }> = [];
    for (const item of allMentions) {
      if (!matchesFilter(item)) continue;
      if (!searchTerm) {
        const rankBonus = typeof item.meta?.rankScore === 'number' ? item.meta.rankScore : 0;
        scored.push({ item, score: 1 + rankBonus });
        continue;
      }
      const catMeta = MENTION_CATEGORY_META[item.category];
      const baseMatch = Math.max(
        fuzzyScore(searchTerm, item.label),
        fuzzyScore(searchTerm, item.token),
        fuzzyScore(searchTerm, item.description ?? ''),
        fuzzyScore(searchTerm, catMeta.prefix),
        fuzzyScore(searchTerm, catMeta.label),
      );
      if (baseMatch >= 0) {
        const ctxBoost =
          item.category === 'file' && typeof item.meta?.rankScore === 'number'
            ? Math.min(320, Math.max(0, (item.meta.rankScore as number) * 0.2))
            : 0;
        scored.push({ item, score: baseMatch + ctxBoost });
      }
    }

    if (searchTerm) {
      scored.sort((a, b) => b.score - a.score);
      return scored.slice(0, maxMentionItems).map((entry) => entry.item);
    }

    if (activeFilter) {
      return scored.slice(0, maxMentionItems).map((entry) => entry.item);
    }

    // Empty-query first screen (Spec 3.2):
    // 1) Top Bots (<=4) -> 2) Git Diff & dirty files (<=5) -> 3) Recent / open / active files (<=6) -> 4) Terminal/Todo/Folder
    const grouped: ComposerMentionItem[] = [];
    const pick = (cat: ComposerMentionCategory, limit: number) => {
      grouped.push(
        ...scored
          .filter((s) => s.item.category === cat)
          .slice(0, limit)
          .map((s) => s.item),
      );
    };
    pick('bot', 4);
    pick('diff', 5);
    pick('file', 6);
    pick('folder', 3);
    pick('terminal', 2);
    pick('todo', 3);
    return grouped.slice(0, maxMentionItems);
  }, [mode, allMentions, parsedPrefix, inlineFileSym, categoryTab, maxMentionItems]);

  const slashItems = useMemo(() => {
    if (mode !== '/') return [];
    const q = query.trim();
    if (!q) {
      return allSlashCommands.filter((cmd) => !cmd.hiddenWhenEmpty);
    }
    return allSlashCommands
      .map((cmd) => {
        const aliasBest = (cmd.aliases ?? []).reduce(
          (max, a) => Math.max(max, fuzzyScore(q, a) * 1.15),
          -1,
        );
        const score = Math.max(
          fuzzyScore(q, cmd.name) * 1.25,
          fuzzyScore(q, `/${cmd.name}`),
          aliasBest,
          fuzzyScore(q, cmd.description),
          fuzzyScore(q, cmd.inputHint ?? ''),
        );
        return { cmd, score };
      })
      .filter((entry) => entry.score >= 0)
      .sort((a, b) => b.score - a.score)
      .map((entry) => entry.cmd);
  }, [mode, query, allSlashCommands]);

  const slashArgItems = useMemo<SlashArgCandidate[]>(() => {
    if (mode !== 'slash_arg' || !slashArgTrigger) return [];
    const q = slashArgTrigger.query.trim().toLowerCase();

    if (slashArgTrigger.command === 'model') {
      const candidates: SlashArgCandidate[] = [];
      for (const opt of configOptions) {
        const cat = opt.category.toLowerCase();
        const id = opt.id.toLowerCase();
        const isModel = cat === 'model' || id === 'model' || id === '__legacy_model__';
        const isEffort =
          cat === 'effort' ||
          cat === 'thought_level' ||
          cat === 'reasoning_effort' ||
          id === 'effort' ||
          id === 'thought_level';
        if (!isModel && !isEffort) continue;
        for (const ch of opt.options) {
          if (
            q &&
            !ch.name.toLowerCase().includes(q) &&
            !ch.value.toLowerCase().includes(q) &&
            !(ch.description?.toLowerCase().includes(q) ?? false)
          ) {
            continue;
          }
          candidates.push({
            id: `${opt.id}:${ch.value}`,
            label: ch.name || ch.value,
            description: ch.description || (isEffort ? '思考强度档位' : ch.value),
            badge: ch.value === opt.currentValue ? '当前' : isEffort ? '思考' : '模型',
            insertValue: ch.value,
          });
        }
      }
      return candidates.slice(0, 14);
    }

    if (slashArgTrigger.command === 'handoff') {
      const cleanedBots = filterMentionableBots(bots ?? [], {
        activeStandaloneBotId,
        activeStandaloneBotHandle,
        repoFirewall,
        localNodeId,
      }).filter((b) => !b.blockedByFirewall);
      return cleanedBots
        .filter(
          (b) =>
            !q ||
            b.handle.toLowerCase().includes(q) ||
            b.bot.name.toLowerCase().includes(q),
        )
        .slice(0, 12)
        .map((b) => ({
          id: `handoff-bot:${b.bot.id}`,
          label: b.handle,
          description: b.bot.name,
          badge: 'Bot',
          insertValue: `${b.handle} `,
        }));
    }

    return [];
  }, [
    mode,
    slashArgTrigger,
    configOptions,
    bots,
    activeStandaloneBotId,
    activeStandaloneBotHandle,
    repoFirewall,
    localNodeId,
  ]);

  const visibleCount =
    mode === '@'
      ? mentionItems.length
      : mode === '/'
      ? slashItems.length
      : slashArgItems.length;

  useEffect(() => {
    setActiveIndex(0);
    setUserNavigatedList(false);
  }, [mode, query, categoryTab, open]);

  useEffect(() => {
    if (visibleCount === 0) {
      if (activeIndex !== 0) setActiveIndex(0);
    } else if (activeIndex >= visibleCount) {
      setActiveIndex(visibleCount - 1);
    }
  }, [visibleCount, activeIndex]);

  const dismiss = useCallback(() => {
    if (triggerSig) setDismissedSignature(triggerSig);
    onForcedModeClose?.();
  }, [triggerSig, onForcedModeClose]);

  const selectIndex = useCallback(
    (idx: number, viaKey: 'Enter' | 'Tab' | 'Click' = 'Enter') => {
      if (mode === '@') {
        const chosen = mentionItems[idx];
        if (!chosen || chosen.disabled) return;
        if (chosen.category === 'folder' && viaKey === 'Tab' && chosen.value && onDrillDownFolder) {
          onDrillDownFolder(chosen.value, trigger);
          return;
        }
        onSelectMention(chosen, trigger);
        onForcedModeClose?.();
      } else if (mode === '/') {
        const chosen = slashItems[idx];
        if (!chosen) return;
        onSelectSlash(chosen, trigger, viaKey);
        if (resolveSlashSelectionBehavior(chosen, viaKey) === 'execute_now') {
          onForcedModeClose?.();
        }
      } else if (mode === 'slash_arg' && slashArgTrigger) {
        const chosen = slashArgItems[idx];
        if (!chosen) return;
        onSelectSlashArg?.(chosen, slashArgTrigger);
      }
    },
    [
      mode,
      mentionItems,
      slashItems,
      slashArgItems,
      trigger,
      slashArgTrigger,
      onDrillDownFolder,
      onSelectMention,
      onSelectSlash,
      onSelectSlashArg,
      onForcedModeClose,
    ],
  );

  const selectCurrent = useCallback(
    (viaKey: 'Enter' | 'Tab' | 'Click' = 'Enter'): boolean => {
      if (!open || visibleCount === 0) return false;
      selectIndex(Math.min(activeIndex, visibleCount - 1), viaKey);
      return true;
    },
    [open, visibleCount, activeIndex, selectIndex],
  );

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLElement>): boolean => {
      if (!open) return false;
      const native = e.nativeEvent as KeyboardEvent;
      if (native.isComposing || native.keyCode === 229 || e.key === 'Process') {
        return false;
      }

      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        dismiss();
        return true;
      }

      // `@` empty-prefix Backspace resets `@git:` back to `@` (`all`) without deleting `@`
      if (
        mode === '@' &&
        e.key === 'Backspace' &&
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey &&
        parsedPrefix.isEmptyLockedPrefix &&
        onResetMentionPrefix
      ) {
        e.preventDefault();
        e.stopPropagation();
        setCategoryTab('all');
        onResetMentionPrefix(trigger);
        return true;
      }

      // `@` empty query + not navigated into list -> Tab / Shift+Tab cycles category chips
      if (
        mode === '@' &&
        e.key === 'Tab' &&
        !query.trim() &&
        !userNavigatedList
      ) {
        e.preventDefault();
        e.stopPropagation();
        const curIdx = MENTION_TAB_ORDER.indexOf(categoryTab);
        const delta = e.shiftKey ? -1 : 1;
        const nextTab =
          MENTION_TAB_ORDER[(curIdx + delta + MENTION_TAB_ORDER.length) % MENTION_TAB_ORDER.length];
        setCategoryTab(nextTab);
        return true;
      }

      // `/` key on active folder item drills down in-place without closing popover
      if (
        mode === '@' &&
        e.key === '/' &&
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey &&
        visibleCount > 0 &&
        onDrillDownFolder
      ) {
        const activeItem = mentionItems[Math.min(activeIndex, visibleCount - 1)];
        if (activeItem?.category === 'folder' && activeItem.value) {
          e.preventDefault();
          e.stopPropagation();
          onDrillDownFolder(activeItem.value, trigger);
          return true;
        }
      }

      if (visibleCount === 0) return false;

      if (e.key === 'ArrowDown') {
        e.preventDefault();
        e.stopPropagation();
        setUserNavigatedList(true);
        setActiveIndex((prev) => (prev + 1) % visibleCount);
        return true;
      }

      if (e.key === 'ArrowUp') {
        e.preventDefault();
        e.stopPropagation();
        setUserNavigatedList(true);
        setActiveIndex((prev) => (prev - 1 + visibleCount) % visibleCount);
        return true;
      }

      if (e.key === 'Tab') {
        e.preventDefault();
        e.stopPropagation();
        selectCurrent('Tab');
        return true;
      }

      if (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey) {
        e.preventDefault();
        e.stopPropagation();
        selectCurrent('Enter');
        return true;
      }

      return false;
    },
    [
      open,
      mode,
      query,
      userNavigatedList,
      categoryTab,
      parsedPrefix.isEmptyLockedPrefix,
      visibleCount,
      mentionItems,
      activeIndex,
      trigger,
      dismiss,
      onResetMentionPrefix,
      onDrillDownFolder,
      selectCurrent,
    ],
  );

  return {
    open,
    mode,
    query,
    trigger,
    slashArgTrigger,
    categoryTab,
    setCategoryTab,
    tabCounts,
    mentionItems,
    slashItems,
    slashArgItems,
    activeIndex,
    setActiveIndex,
    selectIndex,
    selectCurrent,
    dismiss,
    handleKeyDown,
  };
}

/* ============================================================================
   Static Icon Helpers (100% static lucide-react + EntityMonogram, 0 Emoji)
   ============================================================================ */

function MentionItemIcon({ item }: { item: ComposerMentionItem }) {
  if (item.category === 'bot') {
    return (
      <EntityMonogram
        seed={item.seed || item.value || item.label}
        label={item.label}
        size={14}
        isSupervisor={item.isSupervisor}
      />
    );
  }
  switch (item.category) {
    case 'file':
      return <FileCode size={14} strokeWidth={1.75} />;
    case 'folder':
      return <Folder size={14} strokeWidth={1.75} />;
    case 'diff':
      return <FileDiff size={14} strokeWidth={1.75} />;
    case 'commit':
      return <GitCommit size={14} strokeWidth={1.75} />;
    case 'terminal':
      return <Terminal size={14} strokeWidth={1.75} />;
    case 'todo':
      return <CheckSquare size={14} strokeWidth={1.75} />;
    case 'symbol':
      return <Code2 size={14} strokeWidth={1.75} />;
    default:
      return <Bot size={14} strokeWidth={1.75} />;
  }
}

function SlashItemIcon({ item }: { item: ComposerSlashItem }) {
  if (item.source === 'acp') {
    return <Sparkles size={14} strokeWidth={1.75} />;
  }
  if (item.source === 'skill') {
    return <Blocks size={14} strokeWidth={1.75} />;
  }
  switch (item.name.toLowerCase()) {
    case 'btw':
    case 'side':
      return <MessageSquare size={14} strokeWidth={1.75} />;
    case 'plan':
      return <Compass size={14} strokeWidth={1.75} />;
    case 'compact':
      return <Shrink size={14} strokeWidth={1.75} />;
    case 'clear':
      return <Eraser size={14} strokeWidth={1.75} />;
    case 'model':
    case 'models':
      return <Sliders size={14} strokeWidth={1.75} />;
    case 'fork':
      return <GitFork size={14} strokeWidth={1.75} />;
    case 'rewind':
      return <History size={14} strokeWidth={1.75} />;
    case 'new':
      return <Plus size={14} strokeWidth={1.75} />;
    case 'retry':
      return <RotateCcw size={14} strokeWidth={1.75} />;
    case 'review':
      return <Search size={14} strokeWidth={1.75} />;
    case 'handoff':
      return <Forward size={14} strokeWidth={1.75} />;
    case 'swarm':
    case 'group':
      return <Users size={14} strokeWidth={1.75} />;
    default:
      return <Command size={14} strokeWidth={1.75} />;
  }
}

/* ============================================================================
   ComposerMentionsPopover Component (Slim Seam Drawer, 30px Single-Line Rows)
   ============================================================================ */

export interface ComposerMentionsPopoverProps {
  open: boolean;
  mode: '@' | '/' | 'slash_arg';
  query?: string;
  mentionItems?: readonly ComposerMentionItem[];
  slashItems?: readonly ComposerSlashItem[];
  slashArgItems?: readonly SlashArgCandidate[];
  slashArgCommand?: 'model' | 'handoff' | null;
  activeIndex: number;
  onActiveIndexChange?: (index: number) => void;
  onSelectMention?: (item: ComposerMentionItem) => void;
  onSelectSlash?: (item: ComposerSlashItem) => void;
  onSelectSlashArg?: (item: SlashArgCandidate) => void;
  onClose?: () => void;
  categoryTab?: MentionCategoryTab;
  onCategoryTabChange?: (tab: MentionCategoryTab) => void;
  tabCounts?: Partial<Record<Exclude<MentionCategoryTab, 'all'>, number>>;
  className?: string;
}

export function ComposerMentionsPopover({
  open,
  mode,
  query = '',
  mentionItems = [],
  slashItems = [],
  slashArgItems = [],
  slashArgCommand = null,
  activeIndex,
  onActiveIndexChange,
  onSelectMention,
  onSelectSlash,
  onSelectSlashArg,
  categoryTab = 'all',
  onCategoryTabChange,
  tabCounts,
  className,
}: ComposerMentionsPopoverProps) {
  const listRef = useRef<HTMLDivElement | null>(null);
  // Pointer Highlight Lock: prevents stationary cursor from hijacking keyboard navigation
  const lastPointerPosRef = useRef<{ x: number; y: number } | null>(null);

  useEffect(() => {
    if (!open || !listRef.current) return;
    const activeEl = listRef.current.querySelector<HTMLElement>('[data-cmp-active="true"]');
    activeEl?.scrollIntoView({ block: 'nearest' });
  }, [open, activeIndex, mode, query]);

  const handleRowPointerMove = useCallback(
    (e: React.MouseEvent, flatIndex: number) => {
      const prev = lastPointerPosRef.current;
      if (prev && prev.x === e.clientX && prev.y === e.clientY) {
        return;
      }
      lastPointerPosRef.current = { x: e.clientX, y: e.clientY };
      if (flatIndex !== activeIndex) {
        onActiveIndexChange?.(flatIndex);
      }
    },
    [activeIndex, onActiveIndexChange],
  );

  const groupedMentions = useMemo(() => {
    if (mode !== '@') return [];
    const hasSearch = query.trim().length > 0 || categoryTab !== 'all';
    if (hasSearch) {
      return [
        {
          key: 'flat',
          title: null as string | null,
          entries: mentionItems.map((item, flatIndex) => ({ item, flatIndex })),
        },
      ];
    }

    const groups: Array<{
      key: string;
      title: string | null;
      entries: Array<{ item: ComposerMentionItem; flatIndex: number }>;
    }> = [];

    mentionItems.forEach((item, flatIndex) => {
      const last = groups[groups.length - 1];
      if (last && last.key === item.category) {
        last.entries.push({ item, flatIndex });
      } else {
        groups.push({
          key: item.category,
          title: MENTION_CATEGORY_META[item.category].groupTitle,
          entries: [{ item, flatIndex }],
        });
      }
    });
    return groups;
  }, [mode, query, categoryTab, mentionItems]);

  const groupedSlash = useMemo(() => {
    if (mode !== '/') return [];
    const hasSearch = query.trim().length > 0;
    if (hasSearch) {
      return [
        {
          key: 'flat',
          title: null as string | null,
          entries: slashItems.map((item, flatIndex) => ({ item, flatIndex })),
        },
      ];
    }

    const groups: Array<{
      key: SlashMenuGroup;
      title: string;
      entries: Array<{ item: ComposerSlashItem; flatIndex: number }>;
    }> = [];

    slashItems.forEach((item, flatIndex) => {
      const last = groups[groups.length - 1];
      if (last && last.key === item.group) {
        last.entries.push({ item, flatIndex });
      } else {
        groups.push({
          key: item.group,
          title: SLASH_MENU_GROUP_TITLES[item.group],
          entries: [{ item, flatIndex }],
        });
      }
    });
    return groups;
  }, [mode, query, slashItems]);

  return (
    <AnchoredPopover
      open={open}
      origin="bottom left"
      className={className ? `cmp-popover cmp-slim ${className}` : 'cmp-popover cmp-slim'}
      role="listbox"
      ariaLabel={
        mode === '@'
          ? '引用上下文与召唤 Bot'
          : mode === 'slash_arg'
          ? '命令参数候选'
          : '斜杠命令'
      }
      onClick={(e) => e.stopPropagation()}
    >
      {/* Compact Category Filter Strip for `@` only */}
      {mode === '@' && onCategoryTabChange && (
        <div className="cmp-cat-strip" role="tablist" aria-label="上下文分类筛选">
          {MENTION_TAB_ORDER.map((tab) => {
            const count = tab === 'all' ? undefined : tabCounts?.[tab];
            return (
              <button
                key={tab}
                type="button"
                role="tab"
                aria-selected={categoryTab === tab}
                className={`cmp-cat-chip ${categoryTab === tab ? 'active' : ''}`}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => onCategoryTabChange(tab)}
              >
                <span>{MENTION_TAB_LABELS[tab]}</span>
                {typeof count === 'number' && count > 0 && (
                  <span className="cmp-cat-chip-count">{count}</span>
                )}
              </button>
            );
          })}
        </div>
      )}

      {/* Results List (max-height: 288px, 30px single-line rows) */}
      <div ref={listRef} className="cmp-list">
        {mode === '@' ? (
          mentionItems.length === 0 ? (
            <div className="cmp-empty">
              未匹配到 <span className="kbd">@{query}</span>，支持 @file、@folder、@diff、@commit、@terminal、@todo、@sym: 或 @Bot
            </div>
          ) : (
            groupedMentions.map((group) => (
              <React.Fragment key={group.key}>
                {group.title && <div className="cmp-group-label">{group.title}</div>}
                {group.entries.map(({ item, flatIndex }) => {
                  const isActive = flatIndex === activeIndex;
                  const isPathLike =
                    item.category === 'file' ||
                    item.category === 'folder' ||
                    item.category === 'diff' ||
                    item.category === 'symbol';
                  return (
                    <button
                      key={item.id}
                      type="button"
                      role="option"
                      aria-selected={isActive}
                      aria-disabled={item.disabled || undefined}
                      disabled={item.disabled}
                      data-cmp-active={isActive ? 'true' : undefined}
                      className={`cmp-row cmp-row-single ${isActive ? 'active' : ''} ${
                        item.disabled ? 'is-disabled' : ''
                      }`}
                      title={item.disabledReason || item.description || item.token}
                      onMouseDown={(e) => e.preventDefault()}
                      onMouseMove={(e) => handleRowPointerMove(e, flatIndex)}
                      onClick={() => {
                        if (!item.disabled) onSelectMention?.(item);
                      }}
                    >
                      <span className="cmp-row-bare-icon" aria-hidden="true">
                        <MentionItemIcon item={item} />
                      </span>
                      <span className={`cmp-row-title ${isPathLike ? 'mono' : ''}`}>
                        {item.label}
                      </span>
                      {item.description && (
                        <span className={`cmp-row-inline-sub ${isPathLike ? 'mono' : ''}`}>
                          {item.description}
                        </span>
                      )}
                      {item.hint && (
                        <span className={`cmp-row-badge ${item.disabled ? 'warn' : ''}`}>
                          {item.hint}
                        </span>
                      )}
                    </button>
                  );
                })}
              </React.Fragment>
            ))
          )
        ) : mode === 'slash_arg' ? (
          slashArgItems.length === 0 ? (
            <div className="cmp-empty">
              {slashArgCommand === 'model'
                ? '未匹配到模型或思考档位，按回车打开模型选择器'
                : '继续输入交接目标或按回车打开交接面板'}
            </div>
          ) : (
            <>
              <div className="cmp-group-label">
                {slashArgCommand === 'model' ? '选择模型或思考档位' : '选择交接目标 Bot'}
              </div>
              {slashArgItems.map((cand, flatIndex) => {
                const isActive = flatIndex === activeIndex;
                return (
                  <button
                    key={cand.id}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    data-cmp-active={isActive ? 'true' : undefined}
                    className={`cmp-row cmp-row-single ${isActive ? 'active' : ''}`}
                    onMouseDown={(e) => e.preventDefault()}
                    onMouseMove={(e) => handleRowPointerMove(e, flatIndex)}
                    onClick={() => onSelectSlashArg?.(cand)}
                  >
                    <span className="cmp-row-bare-icon" aria-hidden="true">
                      {slashArgCommand === 'model' ? (
                        <Sliders size={14} strokeWidth={1.75} />
                      ) : (
                        <Forward size={14} strokeWidth={1.75} />
                      )}
                    </span>
                    <span className="cmp-row-title mono">{cand.label}</span>
                    {cand.description && (
                      <span className="cmp-row-inline-sub">{cand.description}</span>
                    )}
                    {cand.badge && <span className="cmp-row-badge">{cand.badge}</span>}
                  </button>
                );
              })}
            </>
          )
        ) : slashItems.length === 0 ? (
          <div className="cmp-empty">
            未找到匹配 <span className="kbd">/{query}</span> 的命令
          </div>
        ) : (
          groupedSlash.map((group) => (
            <React.Fragment key={group.key}>
              {group.title && <div className="cmp-group-label">{group.title}</div>}
              {group.entries.map(({ item, flatIndex }) => {
                const isActive = flatIndex === activeIndex;
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    data-cmp-active={isActive ? 'true' : undefined}
                    className={`cmp-row cmp-row-single ${isActive ? 'active' : ''}`}
                    title={`/${item.name}${item.inputHint ? ` ${item.inputHint}` : ''} — ${item.description}`}
                    onMouseDown={(e) => e.preventDefault()}
                    onMouseMove={(e) => handleRowPointerMove(e, flatIndex)}
                    onClick={() => onSelectSlash?.(item)}
                  >
                    <span className="cmp-row-bare-icon" aria-hidden="true">
                      <SlashItemIcon item={item} />
                    </span>
                    <span className="cmp-row-title mono">/{item.name}</span>
                    {item.inputHint && (
                      <span className="cmp-row-arg">{item.inputHint}</span>
                    )}
                    <span className="cmp-row-inline-sub">{item.description}</span>
                    {item.badge && (
                      <span className={`cmp-row-badge ${item.source === 'acp' ? 'acp' : ''}`}>
                        {item.badge}
                      </span>
                    )}
                  </button>
                );
              })}
            </React.Fragment>
          ))
        )}
      </div>
    </AnchoredPopover>
  );
}

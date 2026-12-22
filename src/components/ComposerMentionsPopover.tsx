import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Bot,
  Command,
  FileCode,
  FileDiff,
  Folder,
  Forward,
  GitCommit,
  GitFork,
  History,
  Shrink,
  Search,
  Sparkles,
  Terminal,
  Users,
} from 'kubai-icons-react/line';
import type {
  DiffFile,
  EngineId,
  GlobalAgent,
  SharedBotRecord,
  WorkerNode,
} from '../types/ipc';
import { AnchoredPopover } from './motion/Overlays';
import { EngineLogo } from './VendorLogo';
import '../styles/composer-chat-orca.css';

/* ============================================================================
   Public Types
   ============================================================================ */

export type ComposerMentionCategory =
  | 'bot'
  | 'file'
  | 'folder'
  | 'diff'
  | 'commit'
  | 'terminal';

export interface ComposerMentionItem {
  id: string;
  category: ComposerMentionCategory;
  /** Token inserted into draft or chip, e.g. "@reviewer", "@file:src/App.tsx", "@diff" */
  token: string;
  /** Primary display title */
  label: string;
  /** Secondary path, git message, terminal preview, or bot subtitle */
  description?: string;
  /** Compact right-aligned badge/hint */
  hint?: string;
  /** Engine logo for bots / specialist agents */
  engine?: EngineId;
  /** Raw payload value (path, sha, handle, sessionKey, etc.) */
  value?: string;
  /** Optional arbitrary metadata for caller */
  meta?: Record<string, unknown>;
}

export interface ComposerSlashItem {
  id: string;
  /** Canonical command name without leading slash (e.g. "compact", "review") */
  name: string;
  /** Concise description shown under command */
  description: string;
  /** Optional argument hint shown inline (e.g. "[保留重点]") */
  inputHint?: string;
  /** Dynamic ACP command from `available_commands_update` or Keel built-in */
  source: 'acp' | 'builtin';
  /** Optional right-side badge override */
  badge?: string;
  /** Optional replacement text override (defaults to `/${name} `) */
  insertText?: string;
}

/** Shape compatible with ACP `available_commands_update` protocol entries */
export interface AcpAvailableCommand {
  name: string;
  description?: string;
  input?: { hint?: string } | null;
  inputHint?: string | null;
}

export interface MentionCommitCandidate {
  sha: string;
  shortSha?: string;
  message: string;
  author?: string;
  date?: string;
}

export interface MentionTerminalCandidate {
  id: string;
  label: string;
  cwd?: string;
  preview?: string;
}

export interface ComposerTriggerMatch {
  mode: '@' | '/';
  start: number;
  end: number;
  query: string;
}

/* ============================================================================
   Built-in Keel Slash Commands & Mention Category Metadata
   ============================================================================ */

export const KEEL_BUILTIN_SLASH_COMMANDS: ReadonlyArray<ComposerSlashItem> = [
  {
    id: 'builtin:compact',
    name: 'compact',
    description: '压缩当前对话历史并保留关键事实，释放上下文窗口',
    inputHint: '[保留重点]',
    source: 'builtin',
  },
  {
    id: 'builtin:checkpoint',
    name: 'checkpoint',
    description: '为当前工作区创建或管理可回退的代码检查点',
    inputHint: '[检查点说明]',
    source: 'builtin',
  },
  {
    id: 'builtin:review',
    name: 'review',
    description: '对当前工作区 Git 变更或指定范围进行代码审查',
    inputHint: '[路径或分支]',
    source: 'builtin',
  },
  {
    id: 'builtin:commit',
    name: 'commit',
    description: '总结当前 Git 改动并生成规范 Commit 提交',
    inputHint: '[提交说明]',
    source: 'builtin',
  },
  {
    id: 'builtin:delegate',
    name: 'delegate',
    description: '委派后台子智能体独立执行并在完成后自动汇总',
    inputHint: '<任务目标>',
    source: 'builtin',
  },
  {
    id: 'builtin:handoff',
    name: 'handoff',
    description: '将当前上下文整理并交接到全新线程 / 独立工作树',
    inputHint: '[交接目标]',
    source: 'builtin',
  },
  {
    id: 'builtin:swarm',
    name: 'swarm',
    description: '启动多智能体协同团队并行拆分并交付复杂任务',
    inputHint: '<协同目标>',
    source: 'builtin',
  },
];

const MENTION_CATEGORY_META: Record<
  ComposerMentionCategory,
  { label: string; groupTitle: string; prefix: string }
> = {
  bot: { label: 'Bot', groupTitle: 'Bot 与专业智能体', prefix: 'bot' },
  file: { label: '文件', groupTitle: '工作区文件 (@file)', prefix: 'file' },
  folder: { label: '目录', groupTitle: '工作区目录 (@folder)', prefix: 'folder' },
  diff: { label: 'Diff', groupTitle: 'Git 变更 (@diff)', prefix: 'diff' },
  commit: { label: '提交', groupTitle: '最近提交 (@commit)', prefix: 'commit' },
  terminal: { label: '终端', groupTitle: '终端输出 (@terminal)', prefix: 'terminal' },
};

const MENTION_CATEGORY_ORDER: ComposerMentionCategory[] = [
  'bot',
  'diff',
  'file',
  'folder',
  'commit',
  'terminal',
];

const CATEGORY_PREFIX_ALIAS: Record<string, ComposerMentionCategory> = {
  bot: 'bot',
  agent: 'bot',
  file: 'file',
  f: 'file',
  folder: 'folder',
  dir: 'folder',
  diff: 'diff',
  git: 'diff',
  commit: 'commit',
  log: 'commit',
  terminal: 'terminal',
  term: 'terminal',
  pty: 'terminal',
};

/* ============================================================================
   Trigger Detection, Fuzzy Scoring & Text Replacement Helpers
   ============================================================================ */

/**
 * Detects an active `@` context mention or `/` slash command token at `caretPos`.
 * - `/` triggers only at the start of the draft or start of the current line.
 * - `@` triggers at index 0 or after whitespace / opening punctuation.
 */
export function detectComposerTrigger(
  draft: string,
  caretPos: number = draft.length,
): ComposerTriggerMatch | null {
  const safeCaret = Math.max(0, Math.min(draft.length, caretPos));
  const before = draft.slice(0, safeCaret);

  // 1. Slash command at start of draft or start of line: `/query` (no whitespace inside)
  const lastNewline = before.lastIndexOf('\n');
  const lineStart = lastNewline + 1;
  const lineBeforeCaret = before.slice(lineStart);
  const slashMatch = /^(\s*)(\/[^\s]*)$/.exec(lineBeforeCaret);
  if (slashMatch) {
    const start = lineStart + slashMatch[1].length;
    const query = slashMatch[2].slice(1);
    return {
      mode: '/',
      start,
      end: safeCaret,
      query,
    };
  }

  // 2. Context mention `@query` anywhere not preceded by an email local-part char
  const mentionMatch = /(^|[^a-zA-Z0-9._+-])(@[^\s@]*)$/.exec(before);
  if (mentionMatch) {
    const token = mentionMatch[2];
    const start = safeCaret - token.length;
    const query = token.slice(1);
    return {
      mode: '@',
      start,
      end: safeCaret,
      query,
    };
  }

  return null;
}

/**
 * Lightweight case-insensitive fuzzy scorer.
 * Returns -1 when `query` is not a subsequence of `target`; higher score = stronger match.
 */
export function fuzzyScore(query: string, target: string): number {
  const q = query.trim().toLowerCase();
  if (!q) return 1;
  const t = target.toLowerCase();
  if (!t) return -1;

  if (t === q) return 1000;
  if (t.startsWith(q)) return 800 - (t.length - q.length) * 0.5;

  const idx = t.indexOf(q);
  if (idx >= 0) {
    const boundaryBonus = idx === 0 || /[\s/_.:@-]/.test(t[idx - 1]) ? 120 : 0;
    return 520 + boundaryBonus - idx * 2 - (t.length - q.length) * 0.25;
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
  return Math.max(1, score - (t.length - q.length) * 0.2);
}

/**
 * Replaces the detected `@query` or `/query` slice in `draft` with `replacement`.
 */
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

function normalizeSlashName(raw: string): string {
  return raw.trim().replace(/^\/+/, '');
}

function parseCategoryQuery(rawQuery: string): {
  explicitCategory: ComposerMentionCategory | null;
  searchTerm: string;
} {
  const trimmed = rawQuery.trim();
  const colonIdx = trimmed.indexOf(':');
  if (colonIdx > 0) {
    const prefix = trimmed.slice(0, colonIdx).toLowerCase();
    const mapped = CATEGORY_PREFIX_ALIAS[prefix];
    if (mapped) {
      return {
        explicitCategory: mapped,
        searchTerm: trimmed.slice(colonIdx + 1),
      };
    }
  }
  return { explicitCategory: null, searchTerm: trimmed };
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
  globalAgents?: readonly GlobalAgent[];
  workers?: readonly WorkerNode[];
  files?: readonly string[];
  folders?: readonly string[];
  diffFiles?: readonly DiffFile[];
  diffSummary?: string | null;
  commits?: readonly MentionCommitCandidate[];
  terminals?: readonly MentionTerminalCandidate[];
  recentTerminalSnippet?: string | null;
  extraMentions?: readonly ComposerMentionItem[];
}

export function buildComposerMentionCandidates(
  input: BuildMentionCandidatesInput,
): ComposerMentionItem[] {
  const items: ComposerMentionItem[] = [];
  const seenBotHandles = new Set<string>();

  // 1. @bot — Shared Bots + Global Specialist Agents + Active Swarm Workers
  for (const bot of input.bots ?? []) {
    const handle = bot.handle.startsWith('@') ? bot.handle : `@${bot.handle}`;
    seenBotHandles.add(handle.toLowerCase());
    items.push({
      id: `bot:${bot.id}`,
      category: 'bot',
      token: handle,
      label: handle,
      description: bot.hostNodeName ? `${bot.name} · ${bot.hostNodeName}` : bot.name,
      hint: bot.status === 'running' ? '运行中' : 'Bot',
      engine: bot.engine,
      value: handle,
      meta: { botId: bot.id, hostNodeId: bot.hostNodeId },
    });
  }
  for (const agent of input.globalAgents ?? []) {
    const handle = agent.handle.startsWith('@') ? agent.handle : `@${agent.handle}`;
    if (seenBotHandles.has(handle.toLowerCase())) continue;
    seenBotHandles.add(handle.toLowerCase());
    items.push({
      id: `agent:${agent.id}`,
      category: 'bot',
      token: handle,
      label: handle,
      description: agent.role ? `${agent.name} · ${agent.role}` : agent.name,
      hint: '专家',
      engine: agent.engine,
      value: handle,
      meta: { agentId: agent.id },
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
      value: handle,
      meta: { workerId: worker.id, workerSlug: cleanSlug },
    });
  }

  // 2. @diff — Current Git Diff (summary + per-file diffs if available)
  const diffFiles = input.diffFiles ?? [];
  const totalAdd = diffFiles.reduce((sum, f) => sum + (f.add || 0), 0);
  const totalDel = diffFiles.reduce((sum, f) => sum + (f.del || 0), 0);
  const diffHint =
    diffFiles.length > 0 ? `+${totalAdd} -${totalDel}` : 'Git Diff';
  const diffDesc =
    input.diffSummary?.trim() ||
    (diffFiles.length > 0
      ? `当前工作区 ${diffFiles.length} 个变更文件的完整 Git Diff`
      : '引用当前工作区未提交的 Git Diff');

  items.push({
    id: 'diff:working-tree',
    category: 'diff',
    token: '@diff',
    label: '@diff',
    description: diffDesc,
    hint: diffHint,
    value: 'working-tree',
  });

  for (const df of diffFiles.slice(0, 12)) {
    items.push({
      id: `diff:${df.path}`,
      category: 'diff',
      token: `@diff:${df.path}`,
      label: df.short || fileBasename(df.path),
      description: df.path,
      hint: `+${df.add} -${df.del}`,
      value: df.path,
    });
  }

  // 3. @file — Workspace files
  const files = input.files ?? [];
  if (files.length === 0) {
    items.push({
      id: 'file:quick',
      category: 'file',
      token: '@file:',
      label: '@file',
      description: '输入文件路径引用工作区代码文件',
      hint: '文件',
      value: '',
    });
  } else {
    for (const f of files) {
      const clean = f.replace(/\\/g, '/');
      items.push({
        id: `file:${clean}`,
        category: 'file',
        token: `@file:${clean}`,
        label: fileBasename(clean),
        description: clean,
        hint: '文件',
        value: clean,
      });
    }
  }

  // 4. @folder — Explicit folders or derived parent directories
  const folderList =
    input.folders && input.folders.length > 0
      ? Array.from(new Set(input.folders.map((d) => d.replace(/\\/g, '/').replace(/\/+$/, ''))))
      : deriveFoldersFromFiles(files);

  if (folderList.length === 0) {
    items.push({
      id: 'folder:quick',
      category: 'folder',
      token: '@folder:',
      label: '@folder',
      description: '输入目录路径供智能体按需检索',
      hint: '目录',
      value: '',
    });
  } else {
    for (const dir of folderList) {
      items.push({
        id: `folder:${dir}`,
        category: 'folder',
        token: `@folder:${dir}`,
        label: fileBasename(dir) || dir,
        description: `${dir}/`,
        hint: '目录',
        value: dir,
      });
    }
  }

  // 5. @commit — Recent Git commits
  const commits = input.commits ?? [];
  if (commits.length === 0) {
    items.push({
      id: 'commit:head',
      category: 'commit',
      token: '@commit',
      label: '@commit',
      description: '引用最近一次 Git 提交上下文 (HEAD)',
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

  // 6. @terminal — Recent terminal output / active PTY sessions
  const terminals = input.terminals ?? [];
  if (terminals.length === 0) {
    items.push({
      id: 'terminal:recent',
      category: 'terminal',
      token: '@terminal',
      label: '@terminal',
      description:
        input.recentTerminalSnippet?.trim() || '附加当前工作区最近的终端输出上下文',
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
        hint: '终端',
        value: t.id,
      });
    }
  }

  // 7. Extra custom mentions
  if (input.extraMentions?.length) {
    items.push(...input.extraMentions);
  }

  return items;
}

export function buildComposerSlashCandidates(
  acpCommands?: readonly AcpAvailableCommand[],
  opts?: {
    includeBuiltins?: boolean;
    swarmInstalled?: boolean;
    extraCommands?: readonly ComposerSlashItem[];
  },
): ComposerSlashItem[] {
  const map = new Map<string, ComposerSlashItem>();

  // 1. Dynamic ACP `available_commands_update` first (takes precedence)
  for (const cmd of acpCommands ?? []) {
    const name = normalizeSlashName(cmd.name);
    if (!name) continue;
    const key = name.toLowerCase();
    const hint = cmd.inputHint ?? cmd.input?.hint ?? undefined;
    map.set(key, {
      id: `acp:${name}`,
      name,
      description: cmd.description?.trim() || `由当前 ACP 引擎提供的 /${name} 命令`,
      inputHint: hint || undefined,
      source: 'acp',
      badge: 'ACP',
    });
  }

  // 2. Keel built-in slash commands
  if (opts?.includeBuiltins !== false) {
    for (const builtin of KEEL_BUILTIN_SLASH_COMMANDS) {
      if (builtin.name === 'swarm' && opts?.swarmInstalled === false) continue;
      const key = builtin.name.toLowerCase();
      if (!map.has(key)) {
        map.set(key, builtin);
      }
    }
  }

  // 3. Extra custom commands
  for (const extra of opts?.extraCommands ?? []) {
    const name = normalizeSlashName(extra.name);
    if (!name) continue;
    const key = name.toLowerCase();
    if (!map.has(key)) {
      map.set(key, { ...extra, name });
    }
  }

  return Array.from(map.values());
}

/* ============================================================================
   Controller Hook (Plugs directly into Composer.tsx)
   ============================================================================ */

export interface UseComposerMentionsOptions extends BuildMentionCandidatesInput {
  draft: string;
  caretPos?: number;
  /** Force popover open even without `@` / `/` in draft (e.g. clicking `+` -> Summon) */
  forcedMode?: '@' | '/' | null;
  onForcedModeClose?: () => void;
  acpCommands?: readonly AcpAvailableCommand[];
  includeBuiltins?: boolean;
  swarmInstalled?: boolean;
  extraCommands?: readonly ComposerSlashItem[];
  maxMentionItems?: number;
  onSelectMention: (item: ComposerMentionItem, trigger: ComposerTriggerMatch | null) => void;
  onSelectSlash: (item: ComposerSlashItem, trigger: ComposerTriggerMatch | null) => void;
}

export interface ComposerMentionsController {
  open: boolean;
  mode: '@' | '/';
  query: string;
  trigger: ComposerTriggerMatch | null;
  categoryFilter: 'all' | ComposerMentionCategory;
  setCategoryFilter: (cat: 'all' | ComposerMentionCategory) => void;
  categoryCounts: Record<ComposerMentionCategory, number>;
  mentionItems: ComposerMentionItem[];
  slashItems: ComposerSlashItem[];
  activeIndex: number;
  setActiveIndex: (idx: number) => void;
  selectIndex: (idx: number) => void;
  selectCurrent: () => boolean;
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
    files,
    folders,
    diffFiles,
    diffSummary,
    commits,
    terminals,
    recentTerminalSnippet,
    extraMentions,
    acpCommands,
    includeBuiltins = true,
    swarmInstalled = true,
    extraCommands,
    maxMentionItems = 36,
    onSelectMention,
    onSelectSlash,
  } = options;

  const trigger = useMemo(
    () => detectComposerTrigger(draft, caretPos ?? draft.length),
    [draft, caretPos],
  );

  const [dismissedSignature, setDismissedSignature] = useState<string | null>(null);
  const [categoryFilter, setCategoryFilter] = useState<'all' | ComposerMentionCategory>('all');
  const [activeIndex, setActiveIndex] = useState(0);

  const triggerSig = trigger ? `${trigger.mode}:${trigger.start}:${trigger.query}` : null;

  // Reset dismissal once draft/trigger changes away from dismissed state
  useEffect(() => {
    if (dismissedSignature && dismissedSignature !== triggerSig) {
      setDismissedSignature(null);
    }
  }, [dismissedSignature, triggerSig]);

  const effectiveMode: '@' | '/' | null =
    forcedMode ?? (trigger && dismissedSignature !== triggerSig ? trigger.mode : null);
  const open = effectiveMode !== null;
  const mode: '@' | '/' = effectiveMode ?? '@';
  const query = trigger && trigger.mode === mode ? trigger.query : '';

  const allMentions = useMemo(
    () =>
      buildComposerMentionCandidates({
        bots,
        globalAgents,
        workers,
        files,
        folders,
        diffFiles,
        diffSummary,
        commits,
        terminals,
        recentTerminalSnippet,
        extraMentions,
      }),
    [
      bots,
      globalAgents,
      workers,
      files,
      folders,
      diffFiles,
      diffSummary,
      commits,
      terminals,
      recentTerminalSnippet,
      extraMentions,
    ],
  );

  const allSlashCommands = useMemo(
    () =>
      buildComposerSlashCandidates(acpCommands, {
        includeBuiltins,
        swarmInstalled,
        extraCommands,
      }),
    [acpCommands, includeBuiltins, swarmInstalled, extraCommands],
  );

  const categoryCounts = useMemo(() => {
    const counts: Record<ComposerMentionCategory, number> = {
      bot: 0,
      file: 0,
      folder: 0,
      diff: 0,
      commit: 0,
      terminal: 0,
    };
    for (const item of allMentions) {
      counts[item.category] += 1;
    }
    return counts;
  }, [allMentions]);

  const mentionItems = useMemo(() => {
    if (mode !== '@') return [];
    const { explicitCategory, searchTerm } = parseCategoryQuery(query);
    const activeCat = explicitCategory ?? (categoryFilter === 'all' ? null : categoryFilter);

    const scored: Array<{ item: ComposerMentionItem; score: number }> = [];
    for (const item of allMentions) {
      if (activeCat && item.category !== activeCat) continue;
      if (!searchTerm) {
        scored.push({ item, score: 1 });
        continue;
      }

      const catMeta = MENTION_CATEGORY_META[item.category];
      const best = Math.max(
        fuzzyScore(searchTerm, item.label),
        fuzzyScore(searchTerm, item.token),
        fuzzyScore(searchTerm, item.description ?? ''),
        fuzzyScore(searchTerm, catMeta.prefix),
        fuzzyScore(searchTerm, catMeta.label),
      );
      if (best >= 0) {
        scored.push({ item, score: best });
      }
    }

    if (searchTerm) {
      scored.sort((a, b) => b.score - a.score);
      return scored.slice(0, maxMentionItems).map((entry) => entry.item);
    }

    // When query is empty, preserve calm grouped category order while capping per category
    if (activeCat) {
      return scored.slice(0, maxMentionItems).map((entry) => entry.item);
    }

    const grouped: ComposerMentionItem[] = [];
    const perCatLimit: Record<ComposerMentionCategory, number> = {
      bot: 6,
      diff: 4,
      file: 8,
      folder: 4,
      commit: 5,
      terminal: 4,
    };
    for (const cat of MENTION_CATEGORY_ORDER) {
      const catItems = scored
        .filter((s) => s.item.category === cat)
        .slice(0, perCatLimit[cat])
        .map((s) => s.item);
      grouped.push(...catItems);
    }
    return grouped.slice(0, maxMentionItems);
  }, [mode, query, categoryFilter, allMentions, maxMentionItems]);

  const slashItems = useMemo(() => {
    if (mode !== '/') return [];
    const q = query.trim();
    if (!q) return allSlashCommands;
    return allSlashCommands
      .map((cmd) => ({
        cmd,
        score: Math.max(
          fuzzyScore(q, cmd.name) * 1.2,
          fuzzyScore(q, `/${cmd.name}`),
          fuzzyScore(q, cmd.description),
          fuzzyScore(q, cmd.inputHint ?? ''),
        ),
      }))
      .filter((entry) => entry.score >= 0)
      .sort((a, b) => b.score - a.score)
      .map((entry) => entry.cmd);
  }, [mode, query, allSlashCommands]);

  const visibleCount = mode === '@' ? mentionItems.length : slashItems.length;

  useEffect(() => {
    setActiveIndex(0);
  }, [mode, query, categoryFilter, open]);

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
    (idx: number) => {
      if (mode === '@') {
        const chosen = mentionItems[idx];
        if (!chosen) return;
        onSelectMention(chosen, trigger);
        onForcedModeClose?.();
      } else {
        const chosen = slashItems[idx];
        if (!chosen) return;
        onSelectSlash(chosen, trigger);
        onForcedModeClose?.();
      }
    },
    [mode, mentionItems, slashItems, trigger, onSelectMention, onSelectSlash, onForcedModeClose],
  );

  const selectCurrent = useCallback((): boolean => {
    if (!open || visibleCount === 0) return false;
    selectIndex(Math.min(activeIndex, visibleCount - 1));
    return true;
  }, [open, visibleCount, activeIndex, selectIndex]);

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

      if (visibleCount === 0) return false;

      if (e.key === 'ArrowDown') {
        e.preventDefault();
        e.stopPropagation();
        setActiveIndex((prev) => (prev + 1) % visibleCount);
        return true;
      }

      if (e.key === 'ArrowUp') {
        e.preventDefault();
        e.stopPropagation();
        setActiveIndex((prev) => (prev - 1 + visibleCount) % visibleCount);
        return true;
      }

      if (e.key === 'Tab' || (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey)) {
        e.preventDefault();
        e.stopPropagation();
        selectCurrent();
        return true;
      }

      return false;
    },
    [open, visibleCount, dismiss, selectCurrent],
  );

  return {
    open,
    mode,
    query,
    trigger,
    categoryFilter,
    setCategoryFilter,
    categoryCounts,
    mentionItems,
    slashItems,
    activeIndex,
    setActiveIndex,
    selectIndex,
    selectCurrent,
    dismiss,
    handleKeyDown,
  };
}

/* ============================================================================
   Icon Helpers
   ============================================================================ */

function MentionItemIcon({ item }: { item: ComposerMentionItem }) {
  if (item.category === 'bot' && item.engine) {
    return <EngineLogo engine={item.engine} size={14} />;
  }
  switch (item.category) {
    case 'bot':
      return <Bot size={14} strokeWidth={1.6} trigger="none" />;
    case 'file':
      return <FileCode size={14} strokeWidth={1.6} trigger="none" />;
    case 'folder':
      return <Folder size={14} strokeWidth={1.6} trigger="none" />;
    case 'diff':
      return <FileDiff size={14} strokeWidth={1.6} trigger="none" />;
    case 'commit':
      return <GitCommit size={14} strokeWidth={1.6} trigger="none" />;
    case 'terminal':
      return <Terminal size={14} strokeWidth={1.6} trigger="none" />;
  }
}

function SlashItemIcon({ item }: { item: ComposerSlashItem }) {
  if (item.source === 'acp') {
    return <Sparkles size={14} strokeWidth={1.6} trigger="none" />;
  }
  switch (item.name.toLowerCase()) {
    case 'compact':
      return <Shrink size={14} strokeWidth={1.6} trigger="none" />;
    case 'checkpoint':
      return <History size={14} strokeWidth={1.6} trigger="none" />;
    case 'review':
      return <Search size={14} strokeWidth={1.6} trigger="none" />;
    case 'commit':
      return <GitCommit size={14} strokeWidth={1.6} trigger="none" />;
    case 'delegate':
      return <GitFork size={14} strokeWidth={1.6} trigger="none" />;
    case 'handoff':
      return <Forward size={14} strokeWidth={1.6} trigger="none" />;
    case 'swarm':
      return <Users size={14} strokeWidth={1.6} trigger="none" />;
    default:
      return <Command size={14} strokeWidth={1.6} trigger="none" />;
  }
}

/* ============================================================================
   ComposerMentionsPopover Component
   ============================================================================ */

export interface ComposerMentionsPopoverProps {
  open: boolean;
  mode: '@' | '/';
  query?: string;
  mentionItems?: readonly ComposerMentionItem[];
  slashItems?: readonly ComposerSlashItem[];
  activeIndex: number;
  onActiveIndexChange?: (index: number) => void;
  onSelectMention?: (item: ComposerMentionItem) => void;
  onSelectSlash?: (item: ComposerSlashItem) => void;
  onClose?: () => void;
  categoryFilter?: 'all' | ComposerMentionCategory;
  onCategoryFilterChange?: (cat: 'all' | ComposerMentionCategory) => void;
  categoryCounts?: Partial<Record<ComposerMentionCategory, number>>;
  onManageAgents?: () => void;
  className?: string;
}

export function ComposerMentionsPopover({
  open,
  mode,
  query = '',
  mentionItems = [],
  slashItems = [],
  activeIndex,
  onActiveIndexChange,
  onSelectMention,
  onSelectSlash,
  onClose,
  categoryFilter = 'all',
  onCategoryFilterChange,
  categoryCounts,
  onManageAgents,
  className,
}: ComposerMentionsPopoverProps) {
  const listRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open || !listRef.current) return;
    const activeEl = listRef.current.querySelector<HTMLElement>('[data-cmp-active="true"]');
    activeEl?.scrollIntoView({ block: 'nearest' });
  }, [open, activeIndex, mode, query]);

  const totalCount = mode === '@' ? mentionItems.length : slashItems.length;

  // Group @ mentions by category only when not actively filtering by a typed query
  const groupedMentions = useMemo(() => {
    if (mode !== '@') return [];
    const hasSearch = query.trim().length > 0 || categoryFilter !== 'all';
    if (hasSearch) {
      return [
        {
          key: 'flat',
          title: null as string | null,
          entries: mentionItems.map((item, flatIndex) => ({ item, flatIndex })),
        },
      ];
    }

    // Group contiguous categories while strictly preserving `mentionItems` keyboard index order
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
  }, [mode, query, categoryFilter, mentionItems]);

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

    // Group contiguous source blocks while strictly preserving `slashItems` index order
    const hasAcp = slashItems.some((c) => c.source === 'acp');
    const groups: Array<{
      key: string;
      title: string | null;
      entries: Array<{ item: ComposerSlashItem; flatIndex: number }>;
    }> = [];

    slashItems.forEach((item, flatIndex) => {
      const groupKey = item.source;
      const last = groups[groups.length - 1];
      if (last && last.key === groupKey) {
        last.entries.push({ item, flatIndex });
      } else {
        groups.push({
          key: groupKey,
          title:
            groupKey === 'acp'
              ? '当前引擎 ACP 命令'
              : hasAcp
              ? 'Keel 内置命令'
              : '快捷斜杠命令',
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
      className={className ? `cmp-popover ${className}` : 'cmp-popover'}
      role="listbox"
      ariaLabel={mode === '@' ? '引用上下文与召唤 Bot' : '斜杠命令'}
      onClick={(e) => e.stopPropagation()}
    >
      {/* Header */}
      <div className="cmp-header">
        <div className="cmp-header-left">
          <span className="cmp-mode-badge" aria-hidden="true">
            {mode}
          </span>
          <span className="cmp-header-title">
            {mode === '@' ? '引用上下文 / 召唤 Bot' : '斜杠命令'}
          </span>
          {query.trim() && (
            <span className="cmp-query-pill" title={`${mode}${query}`}>
              {mode}
              {query}
            </span>
          )}
        </div>
        <div className="cmp-header-actions">
          <span className="cmp-count">{totalCount} 项</span>
          {mode === '@' && onManageAgents && (
            <button
              type="button"
              className="link-btn"
              onClick={() => {
                onClose?.();
                onManageAgents();
              }}
            >
              管理 Bot
            </button>
          )}
        </div>
      </div>

      {/* Category Filter Strip for @ Context Mentions */}
      {mode === '@' && onCategoryFilterChange && (
        <div className="cmp-cat-strip" role="tablist" aria-label="上下文分类筛选">
          <button
            type="button"
            role="tab"
            aria-selected={categoryFilter === 'all'}
            className={`cmp-cat-chip ${categoryFilter === 'all' ? 'active' : ''}`}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => onCategoryFilterChange('all')}
          >
            <span>全部</span>
          </button>
          {MENTION_CATEGORY_ORDER.map((cat) => {
            const count = categoryCounts?.[cat];
            return (
              <button
                key={cat}
                type="button"
                role="tab"
                aria-selected={categoryFilter === cat}
                className={`cmp-cat-chip ${categoryFilter === cat ? 'active' : ''}`}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => onCategoryFilterChange(cat)}
              >
                <span>{MENTION_CATEGORY_META[cat].label}</span>
                {typeof count === 'number' && count > 0 && (
                  <span className="cmp-cat-chip-count">{count}</span>
                )}
              </button>
            );
          })}
        </div>
      )}

      {/* Results List */}
      <div ref={listRef} className="cmp-list">
        {mode === '@' ? (
          mentionItems.length === 0 ? (
            <div className="cmp-empty">
              未匹配到与 <span className="kbd">@{query}</span> 相关的上下文，可尝试 @file、@folder、@diff、@commit、@terminal 或 @bot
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
                    item.category === 'diff';
                  return (
                    <button
                      key={item.id}
                      type="button"
                      role="option"
                      aria-selected={isActive}
                      data-cmp-active={isActive ? 'true' : undefined}
                      className={`cmp-row ${isActive ? 'active' : ''}`}
                      onMouseDown={(e) => e.preventDefault()}
                      onMouseEnter={() => onActiveIndexChange?.(flatIndex)}
                      onClick={() => onSelectMention?.(item)}
                    >
                      <span className="cmp-row-icon">
                        <MentionItemIcon item={item} />
                      </span>
                      <span className="cmp-row-copy">
                        <span className="cmp-row-head">
                          <span className={`cmp-row-title ${isPathLike ? 'mono' : ''}`}>
                            {item.label}
                          </span>
                        </span>
                        {item.description && (
                          <span className={`cmp-row-sub ${isPathLike ? 'mono' : ''}`}>
                            {item.description}
                          </span>
                        )}
                      </span>
                      {item.hint && <span className="cmp-row-badge">{item.hint}</span>}
                    </button>
                  );
                })}
              </React.Fragment>
            ))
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
                const badgeText = item.badge ?? (item.source === 'acp' ? 'ACP' : '内置');
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="option"
                    aria-selected={isActive}
                    data-cmp-active={isActive ? 'true' : undefined}
                    className={`cmp-row ${isActive ? 'active' : ''}`}
                    onMouseDown={(e) => e.preventDefault()}
                    onMouseEnter={() => onActiveIndexChange?.(flatIndex)}
                    onClick={() => onSelectSlash?.(item)}
                  >
                    <span className="cmp-row-icon">
                      <SlashItemIcon item={item} />
                    </span>
                    <span className="cmp-row-copy">
                      <span className="cmp-row-head">
                        <span className="cmp-row-title mono">/{item.name}</span>
                        {item.inputHint && (
                          <span className="cmp-row-arg">{item.inputHint}</span>
                        )}
                      </span>
                      <span className="cmp-row-sub">{item.description}</span>
                    </span>
                    <span
                      className={`cmp-row-badge ${item.source === 'acp' ? 'acp' : ''}`}
                    >
                      {badgeText}
                    </span>
                  </button>
                );
              })}
            </React.Fragment>
          ))
        )}
      </div>

      {/* Footer Keyboard Hints */}
      <div className="cmp-footer">
        <div className="cmp-footer-hints">
          <span className="cmp-hint-item">
            <kbd className="cmp-kbd">↑</kbd>
            <kbd className="cmp-kbd">↓</kbd>
            <span>选择</span>
          </span>
          <span className="cmp-hint-item">
            <kbd className="cmp-kbd">Tab</kbd>
            <span>/</span>
            <kbd className="cmp-kbd">↵</kbd>
            <span>插入</span>
          </span>
          <span className="cmp-hint-item">
            <kbd className="cmp-kbd">Esc</kbd>
            <span>关闭</span>
          </span>
        </div>
        {mode === '@' && (
          <span>支持 @file @folder @diff @commit @terminal @bot</span>
        )}
      </div>
    </AnchoredPopover>
  );
}

/**
 * Pure `@` context-mention utilities:
 * - Space-safe quoting & unquoting (`@file:"src/My File.tsx":L10-L25`)
 * - 4-tier context-aware workspace file ranking (`RightStage open > Git dirty > LRU > shallow`)
 * - `@Bot` cleaning (drops legacy `globalAgents` duplicates & active 1v1 Bot self) + `firewall: true` hard block
 * - Git reflog lazy commit parser (up to 20 unique recent commits)
 * - Token budget estimation for inline snapshots & pasted snippets
 * - Draft Stash (`⌘/Ctrl+Shift+S`) persistence helper
 *
 * Strictly zero React/DOM dependencies for direct Node testing (`scripts/test-composer-mentions.mjs`).
 */
import type {
  BotTodoRecord,
  DiffFile,
  SharedBotRecord,
  WorkspaceTreeNode,
} from '../types/ipc';
import type { PastedSnippetItem } from '../components/PastedSnippetChips';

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
  byteSize?: number;
}

export interface ContextMentionTrigger {
  mode: '@' | '/';
  start: number;
  end: number;
  query: string;
}

/* ============================================================================
   1. Path Quoting, Truncation & Trigger Guard Helpers
   ============================================================================ */

export function formatMentionPathToken(
  prefix: 'file' | 'folder' | 'diff',
  rawPath: string,
  lineRange?: string | null,
): string {
  const clean = rawPath.replace(/\\/g, '/').trim();
  const normalized = prefix === 'folder' ? clean.replace(/\/+$/, '') : clean;
  const needsQuotes = /[\s"(),;!?，。；！？]/.test(normalized);
  const pathPart = needsQuotes
    ? `"${normalized.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`
    : normalized;
  const suffix =
    prefix === 'file' && lineRange && lineRange.trim()
      ? `:${lineRange.trim().replace(/^:+/, '')}`
      : '';
  return `@${prefix}:${pathPart}${suffix}`;
}

export function unquoteMentionPath(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"')) {
    return trimmed.slice(1, -1).replace(/\\(["\\])/g, '$1');
  }
  return trimmed;
}

export function middleTruncate(text: string, maxLen = 36): string {
  if (!text || text.length <= maxLen) return text;
  if (maxLen <= 5) return `${text.slice(0, Math.max(1, maxLen - 1))}…`;
  const keepEnd = Math.max(6, Math.floor((maxLen - 1) * 0.58));
  const keepStart = Math.max(3, maxLen - 1 - keepEnd);
  return `${text.slice(0, keepStart)}…${text.slice(text.length - keepEnd)}`;
}

/**
 * Returns true when `caretPos` sits inside an inline backtick span (`` `...` ``) or
 * fenced triple-backtick code block so `@` / `/` menus never interrupt code editing.
 */
export function isPositionInsideCodeSpan(text: string, caretPos: number): boolean {
  const limit = Math.max(0, Math.min(text.length, caretPos));
  let i = 0;
  let inFence = false;
  let inInline = false;

  while (i < limit) {
    if (text[i] === '`') {
      if (!inInline && text.startsWith('```', i)) {
        inFence = !inFence;
        i += 3;
        continue;
      }
      if (!inFence) {
        inInline = !inInline;
        i += 1;
        continue;
      }
    }
    if (text[i] === '\n' && inInline) {
      inInline = false;
    }
    i += 1;
  }

  return inFence || inInline;
}

/**
 * Returns true when an `@` query already ends with a completed line reference
 * such as `file:src/App.tsx:10-30` or `App.tsx:L12` so the file picker auto-dismisses.
 */
export function isLineReferenceQuery(query: string): boolean {
  const clean = query.trim();
  if (!clean) return false;
  // Exclude `@sym:` and `@todo:` prefixes
  if (/^(?:sym|symbol|todo|commit|terminal|term|pty):/i.test(clean)) return false;
  return /:(?:L?\d+(?:-L?\d*)?)$/i.test(clean) && !/^(?:file|folder|dir|diff):$/i.test(clean);
}

/**
 * Detects `@<filePath>#<symQuery>` inline symbol trigger (e.g. `@src/App.tsx#sendPrompt` or `@file:src/App.tsx#send`).
 */
export function parseInlineFileSymbolQuery(
  query: string,
): { filePath: string; symbolQuery: string } | null {
  const trimmed = query.trim();
  const hashIdx = trimmed.indexOf('#');
  if (hashIdx <= 0) return null;
  let filePart = trimmed.slice(0, hashIdx);
  if (/^file:/i.test(filePart)) {
    filePart = filePart.slice(5);
  }
  filePart = unquoteMentionPath(filePart);
  if (!filePart || /^(?:todo|diff|commit|terminal|bot|sym)$/i.test(filePart)) return null;
  return {
    filePath: filePart,
    symbolQuery: trimmed.slice(hashIdx + 1),
  };
}

/* ============================================================================
   2. 4-Tier Context-Aware Workspace File Ranking + LRU(16)
   ============================================================================ */

export function fuzzyPathScore(query: string, basename: string, relativePath: string): number {
  const q = query.trim().toLowerCase();
  if (!q) return 1;

  const base = basename.toLowerCase();
  const rel = relativePath.toLowerCase();

  if (base === q || rel === q) return 1000;
  if (base.startsWith(q)) return 860 - Math.min(base.length - q.length, 40) * 0.5;
  if (rel.startsWith(q)) return 820 - Math.min(rel.length - q.length, 60) * 0.3;

  const baseIdx = base.indexOf(q);
  if (baseIdx >= 0) {
    const boundary = baseIdx === 0 || /[\s/_.:-]/.test(base[baseIdx - 1]) ? 120 : 0;
    return 620 + boundary - baseIdx * 2;
  }

  const relIdx = rel.indexOf(q);
  if (relIdx >= 0) {
    const boundary = relIdx === 0 || /[\s/_.:-]/.test(rel[relIdx - 1]) ? 100 : 0;
    return 540 + boundary - Math.min(relIdx, 80);
  }

  // Subsequence match on relative path
  let qi = 0;
  let score = 0;
  let consecutive = 0;
  let lastIdx = -2;
  for (let ti = 0; ti < rel.length && qi < q.length; ti += 1) {
    if (rel[ti] === q[qi]) {
      const isBoundary = ti === 0 || /[\s/_.:-]/.test(rel[ti - 1]);
      if (ti === lastIdx + 1) {
        consecutive += 1;
        score += 18 + consecutive * 6;
      } else {
        consecutive = 0;
        score += isBoundary ? 24 : 8;
      }
      lastIdx = ti;
      qi += 1;
    }
  }
  if (qi < q.length) return -1;
  return Math.max(1, score - Math.min(rel.length - q.length, 100) * 0.2);
}

export interface RankWorkspaceFilesInput {
  entries: ReadonlyArray<Pick<WorkspaceTreeNode, 'relativePath' | 'name' | 'depth' | 'isDirectory' | 'size'>>;
  query: string;
  openRightStagePaths?: ReadonlySet<string>;
  gitModifiedPaths?: ReadonlySet<string>;
  recentLruPaths?: ReadonlySet<string>;
  limit?: number;
}

export interface RankedWorkspaceFile {
  relativePath: string;
  name: string;
  depth: number;
  isDirectory: boolean;
  size: number;
  score: number;
  isOpenInRightStage: boolean;
  isGitModified: boolean;
  isRecent: boolean;
}

function normalizeRelPath(p: string): string {
  return p.replace(/\\/g, '/').replace(/^\.\//, '').replace(/^\/+/, '');
}

/**
 * Deterministic 4-tier context-aware ranking formula (Spec 3.2):
 *   FinalScore = FuzzyPathScore(query, basename, relPath)
 *              + (isOpenInRightStage ? 260 : 0)
 *              + (isGitModified      ? 200 : 0)
 *              + (isRecentLru        ? 140 : 0)
 *              - min(pathDepth * 3, 30)
 */
export function rankWorkspaceFileCandidates(input: RankWorkspaceFilesInput): RankedWorkspaceFile[] {
  const openSet = new Set(Array.from(input.openRightStagePaths ?? [], normalizeRelPath));
  const dirtySet = new Set(Array.from(input.gitModifiedPaths ?? [], normalizeRelPath));
  const lruSet = new Set(Array.from(input.recentLruPaths ?? [], normalizeRelPath));
  const query = input.query.trim();
  const limit = input.limit ?? 40;

  const ranked: RankedWorkspaceFile[] = [];
  for (const entry of input.entries) {
    const rel = normalizeRelPath(entry.relativePath || entry.name);
    if (!rel) continue;
    const base = entry.name || rel.slice(rel.lastIndexOf('/') + 1);
    const depth =
      typeof entry.depth === 'number' && Number.isFinite(entry.depth)
        ? entry.depth
        : Math.max(0, rel.split('/').length - 1);

    const fuzzy = query ? fuzzyPathScore(query, base, rel) : 1;
    if (query && fuzzy < 0) continue;

    const isOpen = openSet.has(rel);
    const isDirty = dirtySet.has(rel);
    const isRecent = lruSet.has(rel);
    const score =
      fuzzy +
      (isOpen ? 260 : 0) +
      (isDirty ? 200 : 0) +
      (isRecent ? 140 : 0) -
      Math.min(depth * 3, 30);

    ranked.push({
      relativePath: rel,
      name: base,
      depth,
      isDirectory: Boolean(entry.isDirectory),
      size: entry.size ?? 0,
      score,
      isOpenInRightStage: isOpen,
      isGitModified: isDirty,
      isRecent,
    });
  }

  ranked.sort((a, b) => {
    if (b.score !== a.score) return b.score - a.score;
    return a.relativePath.localeCompare(b.relativePath);
  });

  return ranked.slice(0, limit);
}

/**
 * Lightweight bounded LRU(16) tracking recently opened or referenced relative file paths per repo.
 */
export class WorkspaceFileLru {
  private readonly capacity: number;
  private readonly map = new Map<string, string[]>();

  constructor(capacity = 16) {
    this.capacity = Math.max(1, capacity);
  }

  touch(repoKey: string, relPath: string): void {
    const cleanRepo = repoKey.trim();
    const cleanPath = normalizeRelPath(relPath);
    if (!cleanRepo || !cleanPath) return;
    const prev = this.map.get(cleanRepo) ?? [];
    const next = [cleanPath, ...prev.filter((p) => p !== cleanPath)].slice(0, this.capacity);
    this.map.set(cleanRepo, next);
  }

  getSet(repoKey: string): ReadonlySet<string> {
    const cleanRepo = repoKey.trim();
    return new Set(this.map.get(cleanRepo) ?? []);
  }

  getList(repoKey: string): readonly string[] {
    const cleanRepo = repoKey.trim();
    return this.map.get(cleanRepo) ?? [];
  }
}

/* ============================================================================
   3. `@Bot` Cleaning & `firewall: true` Remote Bot Guard
   ============================================================================ */

export function isRemoteHostBot(
  bot: Pick<SharedBotRecord, 'hostNodeId'>,
  localNodeId?: string | null,
): boolean {
  const host = (bot.hostNodeId ?? '').trim();
  if (!host || host === 'local') return false;
  if (localNodeId && host === localNodeId.trim()) return false;
  return true;
}

export function isBotBlockedByFirewall(
  bot: Pick<SharedBotRecord, 'hostNodeId'>,
  repoFirewall: boolean,
  localNodeId?: string | null,
): boolean {
  return Boolean(repoFirewall && isRemoteHostBot(bot, localNodeId));
}

export interface CleanedMentionBot {
  bot: SharedBotRecord;
  handle: string;
  blockedByFirewall: boolean;
  blockedReason?: string;
}

/**
 * Cleans `@Bot` mention candidates:
 * - Strictly excludes legacy `globalAgents` duplicates (callers pass `shared_bots` only)
 * - Excludes the active 1v1 standalone Bot itself so you never `@` the Bot you're already talking to
 * - Marks remote-node Bots as disabled when `repoFirewall === true`
 */
export function filterMentionableBots(
  bots: readonly SharedBotRecord[],
  opts?: {
    activeStandaloneBotId?: string | null;
    activeStandaloneBotHandle?: string | null;
    repoFirewall?: boolean;
    localNodeId?: string | null;
  },
): CleanedMentionBot[] {
  const selfId = opts?.activeStandaloneBotId?.trim() || null;
  const selfHandle = opts?.activeStandaloneBotHandle
    ?.trim()
    .replace(/^@+/, '')
    .toLowerCase();
  const repoFirewall = Boolean(opts?.repoFirewall);
  const localNodeId = opts?.localNodeId ?? null;

  const seen = new Set<string>();
  const out: CleanedMentionBot[] = [];

  for (const bot of bots) {
    const cleanKey = bot.handle.trim().replace(/^@+/, '').toLowerCase();
    if (!cleanKey || seen.has(cleanKey)) continue;
    if (selfId && bot.id === selfId) continue;
    if (selfHandle && cleanKey === selfHandle) continue;
    seen.add(cleanKey);

    const blocked = isBotBlockedByFirewall(bot, repoFirewall, localNodeId);
    out.push({
      bot,
      handle: `@${bot.handle.trim().replace(/^@+/, '')}`,
      blockedByFirewall: blocked,
      blockedReason: blocked ? '防火墙已拦截远端路由' : undefined,
    });
  }

  return out;
}

/**
 * Pre-send firewall check: returns any remote-node Bots referenced in `draft` when
 * `repoFirewall === true` so the caller can abort send WITHOUT clearing draft or attachments.
 */
export function findBlockedRemoteBotMentions(
  draft: string,
  bots: readonly SharedBotRecord[],
  repoFirewall: boolean,
  localNodeId?: string | null,
): SharedBotRecord[] {
  if (!repoFirewall || !draft || !draft.includes('@')) return [];

  const remoteBots = bots
    .filter((b) => isRemoteHostBot(b, localNodeId))
    .map((b) => ({
      bot: b,
      key: b.handle.trim().replace(/^@+/, '').toLowerCase(),
    }))
    .filter((x) => x.key.length > 0)
    .sort((a, b) => b.key.length - a.key.length);

  if (remoteBots.length === 0) return [];

  const lower = draft.toLowerCase();
  const maxHandleLen = remoteBots[0].key.length;
  const blocked: SharedBotRecord[] = [];
  const seenIds = new Set<string>();
  const len = draft.length;

  // Strict O(N) single-pass forward scan skipping ONLY closed fenced code blocks and closed
  // single-line inline code spans (matching `composerDocument.ts` & `mentionRouting.ts`).
  let cachedNlPos = -2;
  let cachedTickLineEnd = -1;
  let nextSingleTickOnLine = -1;

  for (let i = 0; i < len; ) {
    const ch = draft[i];

    if (ch === '`') {
      let ticks = 1;
      while (i + ticks < len && draft[i + ticks] === '`') ticks += 1;
      if (ticks >= 3) {
        const fence = draft.slice(i, i + ticks);
        const closeIdx = draft.indexOf(fence, i + ticks);
        if (closeIdx !== -1) {
          i = closeIdx + ticks;
          continue;
        }
        // Unclosed fence: treat literally so trailing `@remote-bot` is STILL caught by firewall guard
        i += ticks;
        continue;
      }

      // Compute line boundary lazily (strictly monotonic -> O(N) total)
      if (cachedNlPos < i) {
        const nl = draft.indexOf('\n', i);
        cachedNlPos = nl === -1 ? len : nl;
      }
      if (ticks === 1) {
        if (cachedTickLineEnd !== cachedNlPos) {
          cachedTickLineEnd = cachedNlPos;
          nextSingleTickOnLine = -1;
        }
        if (nextSingleTickOnLine < i + 1) {
          const found = draft.indexOf('`', i + 1);
          nextSingleTickOnLine = found !== -1 && found < cachedNlPos ? found : cachedNlPos;
        }
        if (nextSingleTickOnLine < cachedNlPos) {
          i = nextSingleTickOnLine + 1;
          continue;
        }
      } else {
        const fence = draft.slice(i, i + ticks);
        const closeIdx = draft.indexOf(fence, i + ticks);
        if (closeIdx !== -1 && closeIdx < cachedNlPos) {
          i = closeIdx + ticks;
          continue;
        }
      }
      i += ticks;
      continue;
    }

    if (ch === '@') {
      if (i === 0 || !/[a-zA-Z0-9._+-]/.test(draft[i - 1])) {
        const windowLower = lower.slice(i + 1, i + 1 + maxHandleLen);
        let matched = false;
        for (const entry of remoteBots) {
          const end = i + 1 + entry.key.length;
          if (end > len) continue;
          if (!windowLower.startsWith(entry.key)) continue;
          const next = end < len ? draft[end] : '';
          const validBoundary = !next || !/[a-zA-Z0-9_-]/.test(next);
          if (validBoundary) {
            if (!seenIds.has(entry.bot.id)) {
              seenIds.add(entry.bot.id);
              blocked.push(entry.bot);
            }
            i = end;
            matched = true;
            break;
          }
        }
        if (matched) continue;
      }
    }

    i += 1;
  }

  return blocked;
}

/**
 * Strict O(N) helper stripping closed fenced code blocks and closed single-line inline backtick
 * spans (replacing them with spaces to preserve token boundaries) before token volume estimation.
 */
function stripCodeSpansForEstimation(input: string): string {
  if (!input.includes('`')) return input;
  const len = input.length;
  const out: string[] = [];
  let segStart = 0;
  let cachedNlPos = -2;

  for (let i = 0; i < len; ) {
    if (input[i] !== '`') {
      i += 1;
      continue;
    }
    let ticks = 1;
    while (i + ticks < len && input[i + ticks] === '`') ticks += 1;
    const fence = input.slice(i, i + ticks);
    if (ticks >= 3) {
      const closeIdx = input.indexOf(fence, i + ticks);
      if (closeIdx !== -1) {
        if (i > segStart) out.push(input.slice(segStart, i));
        out.push(' ');
        i = closeIdx + ticks;
        segStart = i;
        continue;
      }
      i += ticks;
      continue;
    }
    if (cachedNlPos < i) {
      const nl = input.indexOf('\n', i);
      cachedNlPos = nl === -1 ? len : nl;
    }
    const closeIdx = input.indexOf(fence, i + ticks);
    if (closeIdx !== -1 && closeIdx < cachedNlPos) {
      if (i > segStart) out.push(input.slice(segStart, i));
      out.push(' ');
      i = closeIdx + ticks;
      segStart = i;
      continue;
    }
    i += ticks;
  }

  if (segStart < len) {
    out.push(input.slice(segStart));
  }
  return out.join('');
}

/* ============================================================================
   4. Lazy Git Reflog Commit Parser (Up to 20 Unique Recent Commits)
   ============================================================================ */

export function parseGitReflogCommits(
  reflogText: string,
  limit = 20,
): MentionCommitCandidate[] {
  if (!reflogText || !reflogText.trim()) return [];
  const lines = reflogText.split(/\r?\n/);
  const seen = new Set<string>();
  const out: MentionCommitCandidate[] = [];

  for (let i = lines.length - 1; i >= 0 && out.length < limit; i -= 1) {
    const line = lines[i].trim();
    if (!line) continue;
    const tabIdx = line.indexOf('\t');
    if (tabIdx < 0) continue;
    const header = line.slice(0, tabIdx);
    const rawMsg = line.slice(tabIdx + 1).trim();
    const match = /^([0-9a-f]{7,40})\s+([0-9a-f]{7,40})\s+(.+?)\s+<[^>]*>\s+(\d+)\s+[+-]\d{4}$/i.exec(
      header,
    );
    if (!match) continue;
    const newSha = match[2];
    if (/^0+$/.test(newSha)) continue;
    const shortSha = newSha.slice(0, 7);
    if (seen.has(shortSha)) continue;
    seen.add(shortSha);

    const author = match[3].trim();
    const epochSec = Number.parseInt(match[4], 10);
    const date = Number.isFinite(epochSec)
      ? new Date(epochSec * 1000).toISOString().slice(0, 10)
      : undefined;
    // Strip standard reflog prefix like `commit: `, `commit (initial): `, `merge ...: `
    const message = rawMsg
      .replace(/^(?:commit(?:\s*\([^)]*\))?|pull[^:]*|merge[^:]*|checkout|reset|rebase[^:]*):\s*/i, '')
      .trim() || rawMsg;

    out.push({
      sha: newSha,
      shortSha,
      message,
      author,
      date,
    });
  }

  return out;
}

/* ============================================================================
   5. Token Volume Estimator for Snapshot Mentions & Pasted Snippets
   ============================================================================ */

export interface ContextTokenEstimate {
  totalTokens: number;
  totalBytes: number;
  snapshotCount: number;
  isLarge: boolean;
  label: string;
}

const DEFAULT_SNAPSHOT_ESTIMATE_BYTES = {
  diff: 8 * 1024,
  commit: 6 * 1024,
  terminal: 4 * 1024,
  fileRange: 2 * 1024,
  todo: 1024,
};

export function estimateContextMentionTokens(input: {
  draft: string;
  diffFiles?: readonly DiffFile[];
  terminals?: readonly MentionTerminalCandidate[];
  todos?: readonly BotTodoRecord[];
  pastedSnippets?: readonly PastedSnippetItem[];
  remainingContextTokens?: number | null;
}): ContextTokenEstimate {
  let totalBytes = 0;
  let snapshotCount = 0;

  const rawText = input.draft || '';
  const text = rawText.includes('@') ? stripCodeSpansForEstimation(rawText) : '';
  if (text.includes('@')) {
    // 1. @diff / @diff:staged / @diff:<path>
    const diffMatches = text.match(/(?:^|[^a-zA-Z0-9._+-])@diff(?::(?:"[^"]+"|[^\s,，。;；)）\]】}]+))?/gi);
    if (diffMatches) {
      const diffLineCount = (input.diffFiles ?? []).reduce(
        (sum, f) => sum + (f.add || 0) + (f.del || 0),
        0,
      );
      const estimatedDiffBytes =
        diffLineCount > 0
          ? Math.min(32 * 1024, diffLineCount * 68)
          : DEFAULT_SNAPSHOT_ESTIMATE_BYTES.diff;
      totalBytes += Math.min(32 * 1024, estimatedDiffBytes * diffMatches.length);
      snapshotCount += diffMatches.length;
    }

    // 2. @commit / @commit:<sha>
    const commitMatches = text.match(/(?:^|[^a-zA-Z0-9._+-])@commit(?::[^\s,，。;；)）\]】}]+)?/gi);
    if (commitMatches) {
      totalBytes += Math.min(24 * 1024, DEFAULT_SNAPSHOT_ESTIMATE_BYTES.commit) * commitMatches.length;
      snapshotCount += commitMatches.length;
    }

    // 3. @terminal / @terminal:<id>
    const termMatches = text.match(/(?:^|[^a-zA-Z0-9._+-])@(?:terminal|term|pty)(?::[^\s,，。;；)）\]】}]+)?/gi);
    if (termMatches) {
      const avgTermBytes =
        input.terminals && input.terminals.length > 0 && input.terminals[0].byteSize
          ? Math.min(16 * 1024, input.terminals[0].byteSize)
          : DEFAULT_SNAPSHOT_ESTIMATE_BYTES.terminal;
      totalBytes += avgTermBytes * termMatches.length;
      snapshotCount += termMatches.length;
    }

    // 4. Numbered @file:<path>:L1-L2 ONLY (unnumbered @file is 0-byte path attachment!)
    const fileRangeRe =
      /(?:^|[^a-zA-Z0-9._+-])@file:(?:"[^"]+"|[^\s,，。;；)）\]】}]+?):L?(\d+)(?:-L?(\d+))?/gi;
    let m: RegExpExecArray | null;
    while ((m = fileRangeRe.exec(text)) !== null) {
      const s = Number.parseInt(m[1], 10);
      const e = m[2] ? Number.parseInt(m[2], 10) : s;
      const lines = Math.max(1, Math.min(500, Math.abs(e - s) + 1));
      totalBytes += Math.min(16 * 1024, lines * 64);
      snapshotCount += 1;
    }

    // 5. @todo:<seq> / @#<seq>
    const todoMatches = text.match(/(?:^|[^a-zA-Z0-9._+-])@(?:todo:#?\d+|#\d+)/gi);
    if (todoMatches) {
      totalBytes += DEFAULT_SNAPSHOT_ESTIMATE_BYTES.todo * todoMatches.length;
      snapshotCount += todoMatches.length;
    }
  }

  for (const snippet of input.pastedSnippets ?? []) {
    totalBytes += snippet.byteSize || snippet.content.length;
    snapshotCount += 1;
  }

  const totalTokens = totalBytes > 0 ? Math.ceil(totalBytes / 3.8) : 0;
  const remaining = input.remainingContextTokens;
  const isLarge =
    totalTokens > 24_000 ||
    (typeof remaining === 'number' && remaining > 0 && totalTokens > remaining * 0.5);

  const compactTok =
    totalTokens >= 1000
      ? `~${(totalTokens / 1000).toFixed(1)}k tok`
      : totalTokens > 0
      ? `~${totalTokens} tok`
      : '';

  const label = isLarge
    ? `上下文较大 (${compactTok}) · 超限部分将自动截断保留摘要`
    : compactTok;

  return {
    totalTokens,
    totalBytes,
    snapshotCount,
    isLarge,
    label,
  };
}

/* ============================================================================
   6. Draft Stash (`⌘/Ctrl+Shift+S`) Storage Helper
   ============================================================================ */

export interface StashedComposerDraft {
  text: string;
  snippets: PastedSnippetItem[];
  stashedAt: number;
}

const STASH_STORAGE_KEY = 'keel:composer:stash:v1';
const memoryStash = new Map<string, StashedComposerDraft>();

function readStashStore(): Record<string, StashedComposerDraft> {
  if (typeof window === 'undefined') {
    return Object.fromEntries(memoryStash.entries());
  }
  try {
    const raw = window.localStorage.getItem(STASH_STORAGE_KEY);
    if (!raw) return Object.fromEntries(memoryStash.entries());
    const parsed = JSON.parse(raw) as unknown;
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
      return parsed as Record<string, StashedComposerDraft>;
    }
  } catch {
    // ignore storage errors
  }
  return Object.fromEntries(memoryStash.entries());
}

function writeStashStore(map: Record<string, StashedComposerDraft>): void {
  memoryStash.clear();
  for (const [k, v] of Object.entries(map)) {
    memoryStash.set(k, v);
  }
  if (typeof window === 'undefined') return;
  try {
    if (Object.keys(map).length === 0) {
      window.localStorage.removeItem(STASH_STORAGE_KEY);
    } else {
      window.localStorage.setItem(STASH_STORAGE_KEY, JSON.stringify(map));
    }
  } catch {
    // ignore quota errors
  }
}

export function getStashedComposerDraft(key: string): StashedComposerDraft | null {
  const clean = key.trim();
  if (!clean) return null;
  const store = readStashStore();
  return store[clean] ?? null;
}

export function setStashedComposerDraft(
  key: string,
  entry: StashedComposerDraft | null,
): void {
  const clean = key.trim();
  if (!clean) return;
  const store = readStashStore();
  if (!entry || (!entry.text && entry.snippets.length === 0)) {
    delete store[clean];
  } else {
    store[clean] = entry;
  }
  writeStashStore(store);
}

/* ============================================================================
   7. SelectionCite CustomEvent Contract (Wave 3A -> Composer bridge)
   ============================================================================ */

export const SELECTION_CITE_EVENTS = [
  'keel:selection-cite',
  'keel:cite-to-composer',
] as const;

export interface SelectionCiteDetail {
  text?: string;
  formatted?: string;
  codeLang?: string | null;
  turnId?: string | null;
  quote?: string;
  filePath?: string;
  startLine?: number;
  endLine?: number;
  sourceLabel?: string;
}

export function formatSelectionCiteInsertion(detail: SelectionCiteDetail): string {
  const filePath = detail.filePath?.trim();
  if (filePath) {
    const lineRange =
      detail.startLine && detail.startLine >= 1
        ? detail.endLine && detail.endLine > detail.startLine
          ? `L${detail.startLine}-L${detail.endLine}`
          : `L${detail.startLine}`
        : undefined;
    const token = formatMentionPathToken('file', filePath, lineRange);
    const note = (detail.text ?? detail.quote ?? '').trim();
    return note ? `${token}\n> ${note.replace(/\r?\n/g, '\n> ')}\n` : `${token} `;
  }
  if (typeof detail.formatted === 'string' && detail.formatted.trim().length > 0) {
    return detail.formatted;
  }
  const rawQuote = (detail.text ?? detail.quote ?? '').trim();
  if (!rawQuote) return '';
  const quoted = rawQuote
    .split(/\r?\n/)
    .map((line) => `> ${line}`)
    .join('\n');
  return `${quoted}\n\n`;
}

import { extractBotPurpose } from '../data/botTemplates.ts';
import type { ProjectRun, SharedBotRecord } from '../types/ipc';

export type SidebarBotStatusFilter = 'all' | 'running' | 'attention';

export const SIDEBAR_GLOBAL_SPACE_ID = 'global';
export const SIDEBAR_BOT_CHATS_COLLAPSED_KEY = 'keel.sidebar.collapsedBotChats.v1';
export const SIDEBAR_BOTS_SECTION_COLLAPSED_KEY = 'keel.sidebar.botsSectionCollapsed.v1';
export const SIDEBAR_FREE_SPACE_COLLAPSED_KEY = 'keel.sidebar.freeSpaceCollapsed.v1';
export const SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY = 'keel.sidebar.projectsSectionCollapsed.v1';

export interface SidebarStorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function resolveDefaultStorage(): SidebarStorageLike | null {
  try {
    return typeof window !== 'undefined' ? window.localStorage : null;
  } catch {
    return null;
  }
}

export function readStoredBooleanFlag(
  key: string,
  storage: SidebarStorageLike | null = resolveDefaultStorage(),
): boolean {
  if (!storage) return false;
  try {
    return storage.getItem(key) === '1';
  } catch {
    return false;
  }
}

export function writeStoredBooleanFlag(
  key: string,
  value: boolean,
  storage: SidebarStorageLike | null = resolveDefaultStorage(),
): void {
  if (!storage) return;
  try {
    storage.setItem(key, value ? '1' : '0');
  } catch {
    // Ignore storage quota or private-mode errors
  }
}

export function readStoredBooleanMap(
  key: string,
  storage: SidebarStorageLike | null = resolveDefaultStorage(),
): Record<string, boolean> {
  if (!storage) return {};
  try {
    const raw = storage.getItem(key);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return {};
    }
    const result: Record<string, boolean> = {};
    for (const [entryKey, entryVal] of Object.entries(parsed as Record<string, unknown>)) {
      if (typeof entryVal === 'boolean') {
        result[entryKey] = entryVal;
      }
    }
    return result;
  } catch {
    return {};
  }
}

export function writeStoredBooleanMap(
  key: string,
  map: Record<string, boolean>,
  storage: SidebarStorageLike | null = resolveDefaultStorage(),
): void {
  if (!storage) return;
  try {
    storage.setItem(key, JSON.stringify(map));
  } catch {
    // Ignore storage quota or private-mode errors
  }
}

export interface ChildStatsSummary {
  total: number;
  active: number;
  waiting: number;
}

export interface SidebarBotEntry {
  bot: SharedBotRecord;
  homeThread: ProjectRun | null;
  showHomeRow: boolean;
  extraThreads: readonly ProjectRun[];
}

export interface SidebarQueryBotEntry extends SidebarBotEntry {
  botSelfMatchesQuery: boolean;
  homeMatchesQuery: boolean;
}

export interface GroupedSidebarBotThreads {
  botHomeThreadById: Map<string, ProjectRun>;
  botExtraThreadsById: Map<string, ProjectRun[]>;
  allBotThreadIds: Set<string>;
  botHomeThreadIds: Set<string>;
}

export interface BuildQueryFilteredBotEntriesParams {
  bots: readonly SharedBotRecord[];
  botHomeThreadById: ReadonlyMap<string, ProjectRun>;
  botExtraThreadsById: ReadonlyMap<string, readonly ProjectRun[]>;
  normalizedQuery: string;
  isArchived: (threadId: string) => boolean;
  matchesThreadQuery: (p: ProjectRun) => boolean;
  resolveEngineName: (engine: SharedBotRecord['engine']) => string;
}

export interface FilterBotEntriesByStatusParams {
  entries: readonly SidebarQueryBotEntry[];
  hasQuery: boolean;
  statusFilter: SidebarBotStatusFilter;
  matchesStatusFilter: (p: ProjectRun) => boolean;
  runningBotIds?: ReadonlySet<string>;
  runningThreadIds?: ReadonlySet<string>;
  decisionBotIds?: ReadonlySet<string>;
  decisionThreadIds?: ReadonlySet<string>;
}

export interface BuildSidebarBotEntriesParams extends BuildQueryFilteredBotEntriesParams {
  statusFilter: SidebarBotStatusFilter;
  matchesStatusFilter: (p: ProjectRun) => boolean;
  runningBotIds?: ReadonlySet<string>;
  runningThreadIds?: ReadonlySet<string>;
  decisionBotIds?: ReadonlySet<string>;
  decisionThreadIds?: ReadonlySet<string>;
}

const EMPTY_THREADS: readonly ProjectRun[] = Object.freeze([]);

export function normalizeBotHandleKey(handle?: string | null): string {
  return (handle ?? '').trim().replace(/^@+/, '').toLowerCase();
}

export function buildRegisteredBotHandleSignature(bots: readonly SharedBotRecord[]): string {
  const unique = new Set<string>();
  for (const bot of bots) {
    const hk = normalizeBotHandleKey(bot.handle);
    if (hk) unique.add(hk);
  }
  if (unique.size === 0) return '';
  return Array.from(unique).sort().join('\0');
}

export function parseRegisteredBotHandleSignature(signature: string): Set<string> {
  return signature ? new Set(signature.split('\0')) : new Set();
}

export function buildRegisteredBotHandleKeys(bots: readonly SharedBotRecord[]): Set<string> {
  return parseRegisteredBotHandleSignature(buildRegisteredBotHandleSignature(bots));
}

function isHiddenInternalThreadId(id: string): boolean {
  return id.includes('::swarm::') || id.startsWith('side:');
}

function isBotOwnedExtraCandidate(p: ProjectRun): boolean {
  if (isHiddenInternalThreadId(p.id)) return false;
  return (
    p.threadSource === 'bot' ||
    p.id.startsWith('bot-chat-') ||
    p.id.startsWith('bot-thread-')
  );
}

function isBotOwnedSubagentCandidate(p: ProjectRun): boolean {
  return !isHiddenInternalThreadId(p.id) && p.threadSource === 'subagent';
}

export function isBotOwnedThread(
  p: ProjectRun,
  registeredBotHandleKeys: ReadonlySet<string>,
  botHomeThreadIds?: ReadonlySet<string>,
): boolean {
  if (botHomeThreadIds?.has(p.id)) return true;
  if (!isBotOwnedExtraCandidate(p) && !isBotOwnedSubagentCandidate(p)) return false;
  const hk = normalizeBotHandleKey(p.delegatedAgentHandle);
  return Boolean(hk && registeredBotHandleKeys.has(hk));
}

export function isDelegatedProjectSession(
  p: ProjectRun,
  globalSpaceId = SIDEBAR_GLOBAL_SPACE_ID,
): boolean {
  return (
    p.threadSource === 'subagent' &&
    Boolean(p.repo) &&
    p.repo !== globalSpaceId &&
    !isHiddenInternalThreadId(p.id)
  );
}

export function isDelegatedBotSession(
  p: ProjectRun,
  registeredBotHandleKeys?: ReadonlySet<string>,
): boolean {
  if (p.threadSource !== 'subagent' || isHiddenInternalThreadId(p.id)) {
    return false;
  }
  if (!registeredBotHandleKeys || registeredBotHandleKeys.size === 0) {
    return false;
  }
  const hk = normalizeBotHandleKey(p.delegatedAgentHandle);
  return Boolean(hk && registeredBotHandleKeys.has(hk));
}

export function isVisibleSidebarThread(
  p: ProjectRun,
  registeredBotHandleKeys?: ReadonlySet<string>,
  globalSpaceId = SIDEBAR_GLOBAL_SPACE_ID,
): boolean {
  if (isHiddenInternalThreadId(p.id)) {
    return false;
  }
  if (p.threadSource === 'subagent') {
    return (
      isDelegatedProjectSession(p, globalSpaceId) ||
      isDelegatedBotSession(p, registeredBotHandleKeys)
    );
  }
  return true;
}

export function isSettledDelegatedStatus(status?: string | null): boolean {
  const s = (status ?? '').trim().toLowerCase();
  return (
    s === 'done' ||
    s === 'completed' ||
    s === 'failed' ||
    s === 'error' ||
    s === 'cancelled' ||
    s === 'canceled'
  );
}

export interface SidebarThreadAttentionOptions {
  decisionThreadIds?: ReadonlySet<string>;
  childStatsByParent?: Readonly<Record<string, ChildStatsSummary>>;
  failedThreadIds?: ReadonlySet<string>;
  unresolvedDecisionThreadIds?: ReadonlySet<string>;
}

export function hasUnresolvedProductDecision(
  p: Pick<Partial<ProjectRun>, 'stream'>,
): boolean {
  return Boolean(
    p.stream?.some((item) => item.type === 'product_decision' && !item.resolved),
  );
}

function hasUnresolvedDecisionFast(
  p: Pick<Partial<ProjectRun>, 'id' | 'stream'>,
  unresolvedDecisionThreadIds?: ReadonlySet<string>,
): boolean {
  if (unresolvedDecisionThreadIds !== undefined) {
    return Boolean(p.id && unresolvedDecisionThreadIds.has(p.id));
  }
  return hasUnresolvedProductDecision(p);
}

export function isSidebarThreadFailed(
  p: Pick<ProjectRun, 'threadSource' | 'delegatedStatus' | 'projectState'> &
    Pick<Partial<ProjectRun>, 'id' | 'testsLabel' | 'stream' | 'pendingQuestion'>,
  failedThreadIds?: ReadonlySet<string>,
  unresolvedDecisionThreadIds?: ReadonlySet<string>,
): boolean {
  if (p.projectState === 'running') {
    return false;
  }
  const ds = (p.delegatedStatus ?? '').trim().toLowerCase();
  if (p.threadSource === 'subagent' && (ds === 'failed' || ds === 'error')) {
    return true;
  }
  if (
    p.threadSource === 'handoff' &&
    !p.pendingQuestion &&
    !hasUnresolvedDecisionFast(p, unresolvedDecisionThreadIds) &&
    (p.testsLabel === '执行失败' || (p.projectState === 'decision' && p.testsLabel === '需关注'))
  ) {
    return true;
  }
  return Boolean(p.id && failedThreadIds?.has(p.id));
}

export function isSidebarThreadWaitingReply(
  p: Pick<ProjectRun, 'threadSource' | 'delegatedStatus'>,
): boolean {
  return (
    p.threadSource === 'subagent' &&
    (p.delegatedStatus ?? '').trim().toLowerCase() === 'waiting_reply'
  );
}

/**
 * Single authoritative predicate for whether a sidebar thread belongs in「待处理」(`attention`).
 *
 * Strictly includes only sessions requiring user intervention:
 * - pending permission approvals, blocking questions, or unresolved decisions (`decisionThreadIds` / `product_decision` / `pendingQuestion`)
 * - delegated subagents blocked in `waiting_reply` (`ask_parent`), or parents with waiting children
 * - non-failed, non-settled threads explicitly in `projectState === 'decision'`
 *
 * Settled failed/timed-out/cancelled/done subagents (`failed` / `error` / `done` / `cancelled` or `failedThreadIds`)
 * and merely unread completed threads are excluded from「待处理」unless they carry an explicit pending interaction.
 */
export function isSidebarThreadAttention(
  p: Pick<ProjectRun, 'id' | 'threadSource' | 'delegatedStatus' | 'projectState'> &
    Pick<Partial<ProjectRun>, 'testsLabel' | 'stream' | 'pendingQuestion'>,
  options?: SidebarThreadAttentionOptions,
): boolean {
  if ((options?.childStatsByParent?.[p.id]?.waiting ?? 0) > 0) {
    return true;
  }
  if (isSidebarThreadWaitingReply(p)) {
    return true;
  }
  if (options?.decisionThreadIds?.has(p.id)) {
    return true;
  }
  if (p.pendingQuestion || hasUnresolvedDecisionFast(p, options?.unresolvedDecisionThreadIds)) {
    return true;
  }
  if (
    isSidebarThreadFailed(p, options?.failedThreadIds, options?.unresolvedDecisionThreadIds) ||
    (p.threadSource === 'subagent' && isSettledDelegatedStatus(p.delegatedStatus))
  ) {
    return false;
  }
  return p.projectState === 'decision';
}

/**
 * Reconcile stale running or historical `decision` flags on settled delegated subagents and
 * legacy failed handoff threads (e.g. after bootstrap/reconnect or a dropped `orchestration:child_update`)
 * against settled `delegatedStatus` or the parent thread's authoritative `DelegationCard`.
 * Preserves `projectState: 'decision'` whenever a thread carries an explicit `pendingQuestion`
 * or an unresolved `product_decision` card.
 * Returns the exact input array reference untouched when nothing requires reconciliation.
 */
export function reconcileSettledSubagents(
  projects: readonly ProjectRun[],
  activeBusyIds?: ReadonlySet<string>,
): ProjectRun[] {
  let hasCandidate = false;
  let needsCardLookup = false;

  for (const p of projects) {
    if (p.threadSource === 'subagent' && !activeBusyIds?.has(p.id)) {
      const settled = isSettledDelegatedStatus(p.delegatedStatus);
      if (settled && (p.projectState === 'running' || p.projectState === 'decision')) {
        hasCandidate = true;
      } else if (p.delegatedStatus === 'running' || p.projectState === 'running') {
        hasCandidate = true;
        needsCardLookup = true;
      }
    } else if (
      p.threadSource === 'handoff' &&
      p.projectState === 'decision' &&
      (p.testsLabel === '需关注' || p.testsLabel === '执行失败')
    ) {
      hasCandidate = true;
    }
  }
  if (!hasCandidate) {
    return projects as ProjectRun[];
  }

  const cardStatusByChildId = new Map<string, string>();
  if (needsCardLookup) {
    for (const p of projects) {
      if (!p.stream?.length) continue;
      for (let i = p.stream.length - 1; i >= 0; i -= 1) {
        const item = p.stream[i];
        if (
          item.type === 'delegation_card' &&
          item.childThreadId &&
          !cardStatusByChildId.has(item.childThreadId)
        ) {
          cardStatusByChildId.set(item.childThreadId, item.status);
        }
      }
    }
  }

  let changed = false;
  const next = projects.map((p) => {
    if (
      p.threadSource === 'handoff' &&
      p.projectState === 'decision' &&
      (p.testsLabel === '需关注' || p.testsLabel === '执行失败') &&
      !p.pendingQuestion &&
      !hasUnresolvedProductDecision(p)
    ) {
      changed = true;
      return {
        ...p,
        projectState: 'ready' as const,
        testsLabel: '执行失败',
      };
    }
    if (p.threadSource !== 'subagent' || activeBusyIds?.has(p.id)) {
      return p;
    }
    if (isSettledDelegatedStatus(p.delegatedStatus)) {
      if (p.projectState === 'running') {
        changed = true;
        return {
          ...p,
          projectState: 'ready' as const,
        };
      }
      if (
        p.projectState === 'decision' &&
        !p.pendingQuestion &&
        !hasUnresolvedProductDecision(p)
      ) {
        changed = true;
        const ds = (p.delegatedStatus ?? '').trim().toLowerCase();
        const isFailed = ds === 'failed' || ds === 'error';
        return {
          ...p,
          projectState: 'ready' as const,
          ...(isFailed && p.testsLabel === '需关注' ? { testsLabel: '执行失败' } : {}),
        };
      }
      return p;
    }
    if (p.delegatedStatus === 'running' || p.projectState === 'running') {
      const cardStatus = cardStatusByChildId.get(p.id);
      if (cardStatus && isSettledDelegatedStatus(cardStatus)) {
        changed = true;
        const normalizedStatus =
          cardStatus.trim().toLowerCase() === 'completed'
            ? 'done'
            : cardStatus.trim().toLowerCase() === 'error'
            ? 'failed'
            : cardStatus.trim().toLowerCase();
        return {
          ...p,
          delegatedStatus: normalizedStatus,
          projectState: 'ready' as const,
        };
      }
    }
    return p;
  });

  return changed ? next : (projects as ProjectRun[]);
}

const TECHNICAL_SLUG_RE = /^[a-z0-9]+(?:[-_.][a-z0-9]+)+$/i;
const GENERATED_TASK_SLUG_RE = /^(?:sub|task|worker)[-_]?[a-z0-9]+$/i;

export function isTechnicalThreadSlug(slug?: string | null): boolean {
  const clean = (slug ?? '').trim();
  if (!clean) return true;
  return TECHNICAL_SLUG_RE.test(clean) || GENERATED_TASK_SLUG_RE.test(clean);
}

/**
 * Prefer human-readable `delegatedRole` for delegated subagents whose `slug` is an ASCII
 * branch/worktree identifier (e.g. `fix-ci-speedup-stability`), while preserving user renames,
 * AI-summarized titles, already-readable slugs, and avoiding redundant repetition of the owner Bot.
 */
export function resolveSidebarThreadDisplayTitle(
  p: Pick<
    ProjectRun,
    'slug' | 'titleSource' | 'threadSource' | 'delegatedRole' | 'delegatedAgentHandle'
  >,
  ownerBot?: Pick<SharedBotRecord, 'name' | 'handle'> | null,
): string {
  const rawSlug = p.slug.trim();
  if (p.threadSource !== 'subagent') {
    return rawSlug || p.slug;
  }
  if (p.titleSource === 'user' || p.titleSource === 'ai_summary') {
    return rawSlug || p.slug;
  }
  const rawRole = (p.delegatedRole ?? '').trim();
  if (rawRole) {
    const roleKey = normalizeBotHandleKey(rawRole);
    const slugKey = normalizeBotHandleKey(rawSlug);
    const ownerHandleKey = ownerBot ? normalizeBotHandleKey(ownerBot.handle) : '';
    const ownerNameLower = ownerBot ? ownerBot.name.trim().toLowerCase() : '';
    const isRedundantWithOwner =
      Boolean(ownerBot) &&
      ((Boolean(ownerHandleKey) && roleKey === ownerHandleKey) ||
        (Boolean(ownerNameLower) && rawRole.toLowerCase() === ownerNameLower));
    const isRedundantWithSlug = Boolean(slugKey) && roleKey === slugKey;

    if (!isRedundantWithOwner && !isRedundantWithSlug && (isTechnicalThreadSlug(rawSlug) || !rawSlug)) {
      return rawRole;
    }
  }
  return rawSlug || rawRole || p.slug;
}

export function isSidebarThreadRunning(
  p: ProjectRun,
  runningThreadIds?: ReadonlySet<string>,
  childStatsByParent?: Readonly<Record<string, ChildStatsSummary>>,
): boolean {
  if (p.threadSource === 'subagent') {
    if (isSidebarThreadWaitingReply(p)) {
      return false;
    }
    if (isSettledDelegatedStatus(p.delegatedStatus)) {
      // Settled subagents (`done`/`failed`/`cancelled`) must never stay stuck spinning from
      // stale stream/queue flags; only an explicit active re-run (`projectState === 'running'`)
      // or active nested children marks them running.
      return (
        p.projectState === 'running' ||
        (childStatsByParent?.[p.id]?.active ?? 0) > 0
      );
    }
  }
  return (
    p.projectState === 'running' ||
    (p.threadSource === 'subagent' && p.delegatedStatus === 'running') ||
    Boolean(runningThreadIds?.has(p.id)) ||
    (childStatsByParent?.[p.id]?.active ?? 0) > 0
  );
}

/**
 * Single authoritative running-Bot resolver shared by `App.tsx` (HomeView / UnifiedBotsView)
 * and `Sidebar.tsx`. Uses the exact same thread-ownership gate as `groupSidebarBotThreads`
 * and the exact same `isSidebarThreadRunning` semantics so a Bot marked "工作中" always
 * has a matching active thread when expanded.
 */
export function computeRunningBotIds(params: {
  bots: readonly SharedBotRecord[];
  projects: readonly ProjectRun[];
  runningThreadIds?: ReadonlySet<string>;
  childStatsByParent?: Readonly<Record<string, ChildStatsSummary>>;
  isArchived?: (threadId: string) => boolean;
}): Set<string> {
  const { bots, projects, runningThreadIds, childStatsByParent, isArchived } = params;
  const ids = new Set<string>();
  const byHandle = new Map<string, SharedBotRecord>();
  const byThreadId = new Map<string, SharedBotRecord>();

  for (const bot of bots) {
    const hk = normalizeBotHandleKey(bot.handle);
    if (hk) byHandle.set(hk, bot);
    if (bot.threadId) {
      byThreadId.set(bot.threadId, bot);
    }
    if (
      bot.status.toLowerCase() === 'running' ||
      (bot.threadId && !isArchived?.(bot.threadId) && runningThreadIds?.has(bot.threadId))
    ) {
      ids.add(bot.id);
    }
  }

  for (const p of projects) {
    if (isHiddenInternalThreadId(p.id)) continue;
    if (isArchived?.(p.id)) continue;
    if (!isSidebarThreadRunning(p, runningThreadIds, childStatsByParent)) continue;

    const directBot = byThreadId.get(p.id);
    if (directBot) {
      ids.add(directBot.id);
      continue;
    }

    if (isBotOwnedExtraCandidate(p) || isBotOwnedSubagentCandidate(p)) {
      const hk = normalizeBotHandleKey(p.delegatedAgentHandle);
      const ownerBot = hk ? byHandle.get(hk) : undefined;
      if (ownerBot) {
        ids.add(ownerBot.id);
      }
    }
  }

  return ids;
}

/**
 * Group Bot home threads and standalone Bot chats while stripping ephemeral `subagent`
 * threads out of the left sidebar Bot subtree (subagents live in RightStage `子任务` tab).
 *
 * Routing contract:
 * - Registered-Bot delegated subagents (`threadSource === 'subagent'` with matching handle)
 *   are still recorded in `allBotThreadIds` so they never spill into `项目 -> <repo>` or
 *   `自由空间`, while staying out of `botExtraThreadsById` to keep the Bot sidebar clean.
 * - Standalone extra Bot topics (`threadSource === 'bot'` / `bot-chat-*` / `bot-thread-*`)
 *   appear under their owning Bot in `botExtraThreadsById`.
 * - Unassigned or unregistered-handle delegated subagents stay out of `allBotThreadIds`,
 *   so repo-bound ones remain under `项目 -> <repo>`.
 */
export function groupSidebarBotThreads(params: {
  bots: readonly SharedBotRecord[];
  visibleProjects: readonly ProjectRun[];
  sortThreads?: (list: ProjectRun[]) => ProjectRun[];
}): GroupedSidebarBotThreads {
  const { bots, visibleProjects, sortThreads } = params;
  const allIds = new Set<string>();
  const homeIds = new Set<string>();
  const homeMap = new Map<string, ProjectRun>();
  const extraMap = new Map<string, ProjectRun[]>();
  const byHandle = new Map<string, SharedBotRecord>();
  const byThreadId = new Map<string, SharedBotRecord>();

  for (const bot of bots) {
    extraMap.set(bot.id, []);
    if (bot.threadId) {
      allIds.add(bot.threadId);
      homeIds.add(bot.threadId);
      byThreadId.set(bot.threadId, bot);
    }
    const hk = normalizeBotHandleKey(bot.handle);
    if (hk) byHandle.set(hk, bot);
  }

  for (const p of visibleProjects) {
    const directByHomeId = byThreadId.get(p.id);
    if (directByHomeId) {
      homeMap.set(directByHomeId.id, p);
      allIds.add(p.id);
      continue;
    }

    if (isBotOwnedSubagentCandidate(p)) {
      const hk = normalizeBotHandleKey(p.delegatedAgentHandle);
      const ownerBot = hk ? byHandle.get(hk) : undefined;
      if (ownerBot) {
        allIds.add(p.id);
      }
      continue;
    }

    if (isBotOwnedExtraCandidate(p)) {
      const hk = normalizeBotHandleKey(p.delegatedAgentHandle);
      const ownerBot = hk ? byHandle.get(hk) : undefined;
      if (ownerBot) {
        allIds.add(p.id);
        extraMap.get(ownerBot.id)?.push(p);
      }
    }
  }

  if (sortThreads) {
    for (const [botId, list] of extraMap.entries()) {
      if (list.length > 1) {
        extraMap.set(botId, sortThreads(list));
      }
    }
  }

  return {
    botHomeThreadById: homeMap,
    botExtraThreadsById: extraMap,
    allBotThreadIds: allIds,
    botHomeThreadIds: homeIds,
  };
}

export function computeSidebarStatusCounts(params: {
  bots: readonly SharedBotRecord[];
  botHomeThreadById: ReadonlyMap<string, ProjectRun>;
  botExtraThreadsById: ReadonlyMap<string, readonly ProjectRun[]>;
  globalChats: readonly ProjectRun[];
  visibleProjects: readonly ProjectRun[];
  repoIds: { has(key: string): boolean };
  allBotThreadIds: ReadonlySet<string>;
  isVisible: (p: ProjectRun) => boolean;
  isArchived: (threadId: string) => boolean;
  isSessionRunning: (p: ProjectRun) => boolean;
  isSessionAttention: (p: ProjectRun) => boolean;
  decisionBotIds?: ReadonlySet<string>;
  decisionThreadIds?: ReadonlySet<string>;
}): { all: number; running: number; attention: number } {
  const {
    bots,
    botHomeThreadById,
    botExtraThreadsById,
    globalChats,
    visibleProjects,
    repoIds,
    allBotThreadIds,
    isVisible,
    isArchived,
    isSessionRunning,
    isSessionAttention,
    decisionBotIds,
    decisionThreadIds,
  } = params;

  const seenIds = new Set<string>();
  let all = 0;
  let running = 0;
  let attention = 0;

  const tallyIfNew = (p: ProjectRun): boolean => {
    if (seenIds.has(p.id)) return false;
    seenIds.add(p.id);
    all += 1;
    if (isSessionRunning(p)) running += 1;
    const isAtt = isSessionAttention(p);
    if (isAtt) attention += 1;
    return isAtt;
  };

  for (const bot of bots) {
    const homeThread = botHomeThreadById.get(bot.id);
    if (homeThread && !isArchived(homeThread.id)) {
      tallyIfNew(homeThread);
    }
    const extras = botExtraThreadsById.get(bot.id) ?? EMPTY_THREADS;
    let hasAttentionExtra = false;
    for (const bt of extras) {
      if (!isArchived(bt.id)) {
        if (tallyIfNew(bt)) {
          hasAttentionExtra = true;
        }
      }
    }
    if (!homeThread && !hasAttentionExtra) {
      const homeIdMatchesDecision = Boolean(
        bot.threadId && !isArchived(bot.threadId) && decisionThreadIds?.has(bot.threadId),
      );
      if (homeIdMatchesDecision || Boolean(decisionBotIds?.has(bot.id))) {
        attention += 1;
      }
    }
  }

  for (const p of globalChats) {
    if (
      !isVisible(p) ||
      p.threadSource === 'subagent' ||
      allBotThreadIds.has(p.id) ||
      isArchived(p.id)
    ) {
      continue;
    }
    tallyIfNew(p);
  }

  for (const p of visibleProjects) {
    if (!repoIds.has(p.repo) || allBotThreadIds.has(p.id) || isArchived(p.id)) continue;
    tallyIfNew(p);
  }

  return { all, running, attention };
}

function resolveActiveExtraThreads(
  rawExtra: readonly ProjectRun[] | undefined,
  hasQuery: boolean,
  isArchived: (threadId: string) => boolean,
): readonly ProjectRun[] {
  if (!rawExtra || rawExtra.length === 0) return EMPTY_THREADS;
  if (hasQuery) return rawExtra;
  let hasArchived = false;
  for (let i = 0; i < rawExtra.length; i += 1) {
    if (isArchived(rawExtra[i].id)) {
      hasArchived = true;
      break;
    }
  }
  return hasArchived ? rawExtra.filter((bt) => !isArchived(bt.id)) : rawExtra;
}

/**
 * Tier-1 query filter for the inline sidebar Bot list without any arbitrary row cap.
 * Every local/remote Bot is retained when unfiltered so scrolling `.sb-scroll`
 * can reach all Bots cleanly and header counts match accessible rows.
 */
export function buildQueryFilteredBotEntries({
  bots,
  botHomeThreadById,
  botExtraThreadsById,
  normalizedQuery,
  isArchived,
  matchesThreadQuery,
  resolveEngineName,
}: BuildQueryFilteredBotEntriesParams): SidebarQueryBotEntry[] {
  const hasQuery = normalizedQuery.length > 0;
  const entries: SidebarQueryBotEntry[] = [];

  for (const bot of bots) {
    const homeThread = botHomeThreadById.get(bot.id) ?? null;
    const allActiveExtra = resolveActiveExtraThreads(
      botExtraThreadsById.get(bot.id),
      hasQuery,
      isArchived,
    );

    let botSelfMatchesQuery = true;
    let homeMatchesQuery = true;
    let queryMatchedExtra = allActiveExtra;

    if (hasQuery) {
      const engineName = resolveEngineName(bot.engine);
      botSelfMatchesQuery =
        bot.name.toLowerCase().includes(normalizedQuery) ||
        bot.handle.toLowerCase().includes(normalizedQuery) ||
        bot.hostNodeName.toLowerCase().includes(normalizedQuery) ||
        extractBotPurpose(bot.description).toLowerCase().includes(normalizedQuery) ||
        bot.scopeSummary.toLowerCase().includes(normalizedQuery) ||
        engineName.toLowerCase().includes(normalizedQuery);
      homeMatchesQuery =
        botSelfMatchesQuery ||
        '主聊天'.includes(normalizedQuery) ||
        (homeThread ? matchesThreadQuery(homeThread) : false);
      queryMatchedExtra =
        botSelfMatchesQuery || allActiveExtra.length === 0
          ? allActiveExtra
          : allActiveExtra.filter(matchesThreadQuery);
      if (!botSelfMatchesQuery && !homeMatchesQuery && queryMatchedExtra.length === 0) {
        continue;
      }
    }

    entries.push({
      bot,
      homeThread,
      showHomeRow:
        queryMatchedExtra.length > 0 && (!hasQuery || botSelfMatchesQuery || homeMatchesQuery),
      extraThreads: queryMatchedExtra,
      botSelfMatchesQuery,
      homeMatchesQuery,
    });
  }

  return entries;
}

/**
 * Tier-2 status filter. Returns the exact input array reference untouched in O(1)
 * when `statusFilter === 'all'`, avoiding churn during high-frequency runtime updates.
 */
export function filterBotEntriesByStatus({
  entries,
  hasQuery,
  statusFilter,
  matchesStatusFilter,
  runningBotIds,
  runningThreadIds,
  decisionBotIds,
  decisionThreadIds,
}: FilterBotEntriesByStatusParams): readonly SidebarBotEntry[] {
  if (statusFilter === 'all') {
    return entries;
  }

  const filtered: SidebarBotEntry[] = [];
  for (const entry of entries) {
    const { bot, homeThread, extraThreads, botSelfMatchesQuery, homeMatchesQuery } = entry;
    const statusMatchedExtra =
      extraThreads.length === 0 ? EMPTY_THREADS : extraThreads.filter(matchesStatusFilter);
    const homeDirectMatchesStatus =
      (homeThread ? matchesStatusFilter(homeThread) : false) ||
      (statusFilter === 'running' &&
        Boolean(bot.threadId && runningThreadIds?.has(bot.threadId))) ||
      (statusFilter === 'attention' &&
        Boolean(bot.threadId && decisionThreadIds?.has(bot.threadId)));
    const botLevelRunning =
      statusFilter === 'running' &&
      (Boolean(runningBotIds?.has(bot.id)) || bot.status.toLowerCase() === 'running');
    const botLevelAttention =
      statusFilter === 'attention' && Boolean(decisionBotIds?.has(bot.id));
    const homeMatchesStatus =
      homeMatchesQuery &&
      (homeDirectMatchesStatus ||
        ((botLevelRunning || botLevelAttention) &&
          (!hasQuery || botSelfMatchesQuery) &&
          statusMatchedExtra.length === 0));

    if (!homeMatchesStatus && statusMatchedExtra.length === 0) {
      continue;
    }

    filtered.push({
      bot,
      homeThread,
      showHomeRow: homeMatchesStatus && statusMatchedExtra.length > 0,
      extraThreads: statusMatchedExtra,
    });
  }

  return filtered;
}

export function buildSidebarBotEntries(
  params: BuildSidebarBotEntriesParams,
): readonly SidebarBotEntry[] {
  const queryEntries = buildQueryFilteredBotEntries(params);
  return filterBotEntriesByStatus({
    entries: queryEntries,
    hasQuery: params.normalizedQuery.length > 0,
    statusFilter: params.statusFilter,
    matchesStatusFilter: params.matchesStatusFilter,
    runningBotIds: params.runningBotIds,
    runningThreadIds: params.runningThreadIds,
    decisionBotIds: params.decisionBotIds,
    decisionThreadIds: params.decisionThreadIds,
  });
}

export function resolveSidebarHeaderRunningCount(params: {
  visibleBots: readonly SharedBotRecord[];
  statusFilter: SidebarBotStatusFilter;
  effectiveRunningBotIds: ReadonlySet<string>;
}): number {
  const { visibleBots, statusFilter, effectiveRunningBotIds } = params;
  if (statusFilter === 'attention' || effectiveRunningBotIds.size === 0 || visibleBots.length === 0) {
    return 0;
  }
  let count = 0;
  for (const bot of visibleBots) {
    if (effectiveRunningBotIds.has(bot.id)) {
      count += 1;
    }
  }
  return count;
}

export function resolveSidebarBotHeaderCount(params: {
  hasQuery: boolean;
  statusFilter: SidebarBotStatusFilter;
  visibleCount: number;
  totalCount: number;
  hasAuthoritativeList: boolean;
  fallbackOnlineCount: number;
}): number {
  const {
    hasQuery,
    statusFilter,
    visibleCount,
    totalCount,
    hasAuthoritativeList,
    fallbackOnlineCount,
  } = params;
  if (hasQuery || statusFilter !== 'all') {
    return visibleCount;
  }
  if (hasAuthoritativeList) {
    return totalCount;
  }
  return totalCount > 0 ? totalCount : fallbackOnlineCount;
}

export type SidebarBotsPaneMode = 'collapsed' | 'expanded-fill' | 'expanded-wide' | 'balanced';

/**
 * Compute dynamic flex sizing mode for the Bot pane based on whether lower sidebar
 * sections (自由空间 / 项目 / 已归档) are collapsed:
 * - `collapsed`: Bot list collapsed or empty -> compact header height (`flex: 0 1 auto` with exit-animation cap)
 * - `expanded-fill`: All visible lower sections collapsed (or none rendered) -> Bot pane drops
 *   height cap and expands to fill all freed vertical space with smooth scrolling
 * - `expanded-wide`: Both 自由空间 & 项目 exist and exactly one is collapsed -> Bot pane widens
 * - `balanced`: Lower sections expanded -> both panes share vertical space and scroll independently
 */
export function resolveSidebarBotsPaneMode(params: {
  botsListOpen: boolean;
  hasBots: boolean;
  hasFreeSpaceSection: boolean;
  hasProjectsSection: boolean;
  hasArchivedSection: boolean;
  freeSpaceOpen: boolean;
  projectsOpen: boolean;
  archivedOpen: boolean;
  hasLowerEmptyState: boolean;
}): { mode: SidebarBotsPaneMode; lowerAllCollapsed: boolean; hasAnyLowerSection: boolean } {
  const {
    botsListOpen,
    hasBots,
    hasFreeSpaceSection,
    hasProjectsSection,
    hasArchivedSection,
    freeSpaceOpen,
    projectsOpen,
    archivedOpen,
    hasLowerEmptyState,
  } = params;

  const hasAnyLowerSection =
    hasFreeSpaceSection || hasProjectsSection || hasArchivedSection || hasLowerEmptyState;
  const expandedLowerCount =
    Number(hasFreeSpaceSection && freeSpaceOpen) +
    Number(hasProjectsSection && projectsOpen) +
    Number(hasArchivedSection && archivedOpen) +
    Number(hasLowerEmptyState);
  const lowerAllCollapsed = hasAnyLowerSection && expandedLowerCount === 0;

  const collapsedPrimaryCount =
    Number(hasFreeSpaceSection && !freeSpaceOpen) +
    Number(hasProjectsSection && !projectsOpen);

  if (!hasBots || !botsListOpen) {
    return { mode: 'collapsed', lowerAllCollapsed, hasAnyLowerSection };
  }
  if (!hasAnyLowerSection || lowerAllCollapsed) {
    return { mode: 'expanded-fill', lowerAllCollapsed, hasAnyLowerSection };
  }
  if (collapsedPrimaryCount > 0 && expandedLowerCount === 1 && !hasLowerEmptyState) {
    return { mode: 'expanded-wide', lowerAllCollapsed, hasAnyLowerSection };
  }
  return { mode: 'balanced', lowerAllCollapsed, hasAnyLowerSection };
}

/**
 * Deterministic startup thread resolver for `App.tsx` bootstrap hydration.
 *
 * When the initial top-level candidate is missing or archived (e.g. a legacy `@keel`
 * conversation silently archived during migration), gracefully falls back in order:
 * 1. Default supervisor Bot (`isSupervisor === true`, non-native) home chat if present & unarchived;
 * 2. First unarchived top-level thread (excluding subagent / swarm / side internal threads);
 * 3. `null` so the caller lands on `'draft-welcome'`.
 */
export function resolveStartupActiveThread(params: {
  projects: readonly ProjectRun[];
  threadFlags: Readonly<Record<string, { archived?: boolean } | undefined>>;
  bots: readonly SharedBotRecord[];
  currentThreadId?: string | null;
  preserveCurrentThread?: boolean;
}): ProjectRun | null {
  const { projects, threadFlags, bots, currentThreadId, preserveCurrentThread } = params;
  if (projects.length === 0) return null;

  if (preserveCurrentThread && currentThreadId && currentThreadId !== 'draft-welcome') {
    const existingCurrent = projects.find((p) => p.id === currentThreadId);
    if (existingCurrent) {
      return existingCurrent;
    }
  }

  const isTopLevelCandidate = (p: ProjectRun) =>
    p.threadSource !== 'subagent' &&
    !p.id.includes('::swarm::') &&
    !p.id.startsWith('side:');

  const isArchived = (id: string) => Boolean(threadFlags[id]?.archived);

  const firstCandidate = projects.find(isTopLevelCandidate);
  if (firstCandidate && !isArchived(firstCandidate.id)) {
    return firstCandidate;
  }

  const supervisorBot = bots.find((b) => Boolean(b.isSupervisor) && !b.isNative);
  if (supervisorBot?.threadId && !isArchived(supervisorBot.threadId)) {
    const supervisorThread = projects.find(
      (p) => p.id === supervisorBot.threadId && isTopLevelCandidate(p),
    );
    if (supervisorThread) {
      return supervisorThread;
    }
  }

  const firstUnarchived = projects.find((p) => isTopLevelCandidate(p) && !isArchived(p.id));
  return firstUnarchived ?? null;
}

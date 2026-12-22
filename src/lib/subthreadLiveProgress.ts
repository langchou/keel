import type { AcpLiveTurnSnapshot, AcpPlanEntry, BotTodoRecord } from '../types/ipc';

export interface HydratableLiveStreamState {
  sessionId: string;
  isPendingSession: boolean;
  text: string;
  thought: string;
  totalToolCalls: number;
  toolLogLength: number;
}

/**
 * Decide whether an incoming backend `AcpLiveTurnSnapshot` carries newer or richer
 * mid-run progress than the local JS `streamStore` state (e.g. after window reload,
 * opening a background subagent mid-run, or upgrading an optimistic `__pending__` turn).
 */
export function shouldHydrateLiveSnapshot(
  current: HydratableLiveStreamState | undefined,
  incoming: AcpLiveTurnSnapshot,
): boolean {
  if (!current) return true;
  if (current.isPendingSession) return true;
  if (current.sessionId !== incoming.sessionId && incoming.sessionId) return true;
  if (incoming.totalToolCalls > current.totalToolCalls) return true;
  if (incoming.recentToolEvents.length > current.toolLogLength) return true;
  if (incoming.text.length > current.text.length) return true;
  if (incoming.thought.length > current.thought.length) return true;
  return false;
}

/**
 * Extract a calm, readable 2-3 line reasoning summary from live thinking text
 * without dumping huge chain-of-thought walls into the subagent progress card.
 */
export function extractLiveThoughtSummary(thought: string, maxChars = 180): string | null {
  const clean = thought.replace(/\r\n/g, '\n').trim();
  if (!clean) return null;
  const lines = clean
    .split('\n')
    .map((l) => l.replace(/^#{1,4}\s+/, '').replace(/^\*\*|\*\*$/g, '').trim())
    .filter((l) => l.length >= 2);
  if (lines.length === 0) return null;
  const tail = lines.slice(-2).join(' · ');
  if (tail.length <= maxChars) return tail;
  return `${tail.slice(0, maxChars - 1).trimEnd()}…`;
}

/**
 * Summarize `AcpPlanEntry[]` (`update_steps`) progress for headers and compact badges.
 */
export function summarizePlanSteps(entries?: AcpPlanEntry[] | null): {
  total: number;
  done: number;
  activeTitle: string | null;
  progressLabel: string | null;
} {
  if (!entries || entries.length === 0) {
    return { total: 0, done: 0, activeTitle: null, progressLabel: null };
  }
  let done = 0;
  let activeTitle: string | null = null;
  for (const entry of entries) {
    const s = (entry.status || '').trim().toLowerCase();
    if (s === 'completed' || s === 'done') {
      done += 1;
    } else if (
      !activeTitle &&
      (s === 'in_progress' || s === 'in-progress' || s === 'running' || s === 'working' || s === 'active')
    ) {
      activeTitle = entry.content.trim() || null;
    }
  }
  return {
    total: entries.length,
    done,
    activeTitle,
    progressLabel: `${done}/${entries.length}`,
  };
}

/**
 * Upsert an incoming `todo:updated` record into the current scoped `BotTodoRecord[]` list
 * using the exact backend sort order (waiting -> in_progress -> todo -> done -> cancelled,
 * then `updatedAt DESC`, then `seq DESC`), avoiding unnecessary IPC re-fetches and avoiding
 * full-app re-renders when an event belongs to a different Bot/thread.
 */
const STATUS_SORT_RANK: Record<string, number> = {
  waiting: 0,
  in_progress: 1,
  todo: 2,
  done: 3,
  cancelled: 4,
};

export type TodoStatusFilterKey = 'all' | 'decision' | 'deliverable' | 'active' | 'closed';

export interface BotTodoCountsSummary {
  total: number;
  active: number;
  closed: number;
  pendingDecision: number;
  unreadDeliverable: number;
}

/**
 * Whether a BotTodoRecord is still open (not `done` / `cancelled`).
 */
export function isOpenBotTodo(todo: Pick<BotTodoRecord, 'status'>): boolean {
  return (
    todo.status === 'todo' ||
    todo.status === 'in_progress' ||
    todo.status === 'waiting'
  );
}

/**
 * Single authoritative predicate for an open todo awaiting user decision (`待拍板`).
 * Closed todos (`done` / `cancelled`) never count as pending decisions even if carrying a stale flag.
 */
export function isPendingDecisionTodo(
  todo: Pick<BotTodoRecord, 'status' | 'hasPendingDecision'>,
): boolean {
  return isOpenBotTodo(todo) && Boolean(todo.hasPendingDecision);
}

/**
 * Single authoritative predicate for a completed Bot deliverable awaiting user review (`待查阅`).
 * Independent from main chat `seenSessions` so glancing at the chat stream never wipes unread deliverables.
 */
export function isUnreadDeliverableTodo(
  todo: Pick<BotTodoRecord, 'status' | 'deliverableUnread'>,
): boolean {
  return todo.status === 'done' && Boolean(todo.deliverableUnread);
}

/**
 * Group unread deliverable counts by owning Bot ID for Sidebar / Bot rail badges.
 */
export function unreadDeliverablesByBotId(
  todos: ReadonlyArray<Pick<BotTodoRecord, 'botId' | 'status' | 'deliverableUnread'>>,
): Map<string, number> {
  const counts = new Map<string, number>();
  for (let i = 0; i < todos.length; i += 1) {
    const t = todos[i];
    if (!isUnreadDeliverableTodo(t)) continue;
    const bid = (t.botId ?? '').trim();
    if (!bid) continue;
    counts.set(bid, (counts.get(bid) ?? 0) + 1);
  }
  return counts;
}

/**
 * Single-pass O(N) summary of total / open / closed / open pending-decision / unread deliverable todos.
 */
export function summarizeBotTodos(
  todos: ReadonlyArray<Pick<BotTodoRecord, 'status' | 'hasPendingDecision' | 'deliverableUnread'>>,
): BotTodoCountsSummary {
  let active = 0;
  let pendingDecision = 0;
  let unreadDeliverable = 0;
  for (let i = 0; i < todos.length; i += 1) {
    const t = todos[i];
    if (isOpenBotTodo(t)) {
      active += 1;
      if (t.hasPendingDecision) {
        pendingDecision += 1;
      }
    } else if (isUnreadDeliverableTodo(t)) {
      unreadDeliverable += 1;
    }
  }
  return {
    total: todos.length,
    active,
    closed: todos.length - active,
    pendingDecision,
    unreadDeliverable,
  };
}

/**
 * Canonical Todo comparator:
 * 1. Open pending-decision (`hasPendingDecision === true`) items ALWAYS pin first.
 * 2. Unread Bot deliverables (`status === 'done' && deliverableUnread === true`) pin second
 *    (ordered by `closedAt DESC`, then `updatedAt DESC`, then `seq DESC`).
 * 3. Status rank: `waiting` -> `in_progress` -> `todo` -> `done` -> `cancelled`.
 * 4. `updatedAt DESC`, then `seq DESC`.
 */
export function compareBotTodos(
  a: Pick<
    BotTodoRecord,
    'status' | 'hasPendingDecision' | 'deliverableUnread' | 'closedAt' | 'updatedAt' | 'seq'
  >,
  b: Pick<
    BotTodoRecord,
    'status' | 'hasPendingDecision' | 'deliverableUnread' | 'closedAt' | 'updatedAt' | 'seq'
  >,
): number {
  const decA = isPendingDecisionTodo(a) ? 0 : 1;
  const decB = isPendingDecisionTodo(b) ? 0 : 1;
  if (decA !== decB) return decA - decB;
  const delivA = isUnreadDeliverableTodo(a) ? 0 : 1;
  const delivB = isUnreadDeliverableTodo(b) ? 0 : 1;
  if (delivA !== delivB) return delivA - delivB;
  if (delivA === 0 && delivB === 0) {
    const ca = a.closedAt || a.updatedAt || '';
    const cb = b.closedAt || b.updatedAt || '';
    if (ca !== cb) {
      return cb < ca ? -1 : 1;
    }
    return b.seq - a.seq;
  }
  const ra = STATUS_SORT_RANK[a.status] ?? 4;
  const rb = STATUS_SORT_RANK[b.status] ?? 4;
  if (ra !== rb) return ra - rb;
  const ua = a.updatedAt ?? '';
  const ub = b.updatedAt ?? '';
  if (ua !== ub) {
    return ub < ua ? -1 : 1;
  }
  return b.seq - a.seq;
}

export function sortBotTodos<
  T extends Pick<
    BotTodoRecord,
    'status' | 'hasPendingDecision' | 'deliverableUnread' | 'closedAt' | 'updatedAt' | 'seq'
  >,
>(todos: ReadonlyArray<T>): T[] {
  if (todos.length <= 1) return todos as T[];
  let alreadySorted = true;
  for (let i = 1; i < todos.length; i += 1) {
    if (compareBotTodos(todos[i - 1], todos[i]) > 0) {
      alreadySorted = false;
      break;
    }
  }
  if (alreadySorted) return todos as T[];
  return [...todos].sort(compareBotTodos);
}

export function filterBotTodosByStatus<
  T extends Pick<BotTodoRecord, 'status' | 'hasPendingDecision' | 'deliverableUnread'>,
>(todos: ReadonlyArray<T>, statusFilter: TodoStatusFilterKey): T[] {
  if (statusFilter === 'decision') {
    return todos.filter((t) => isPendingDecisionTodo(t));
  }
  if (statusFilter === 'deliverable') {
    return todos.filter((t) => isUnreadDeliverableTodo(t));
  }
  if (statusFilter === 'active') {
    return todos.filter((t) => isOpenBotTodo(t));
  }
  if (statusFilter === 'closed') {
    return todos.filter((t) => !isOpenBotTodo(t));
  }
  return todos as T[];
}

export function doesTodoMatchScope(
  todo: Pick<BotTodoRecord, 'botId' | 'threadId'>,
  activeBotId: string | null,
  activeThreadId: string | null,
): boolean {
  if (activeBotId) {
    return todo.botId === activeBotId;
  }
  if (activeThreadId) {
    return todo.threadId === activeThreadId;
  }
  return false;
}

export function upsertScopedBotTodo(
  prev: BotTodoRecord[],
  incoming: BotTodoRecord,
): BotTodoRecord[] {
  const next = prev.filter((item) => item.id !== incoming.id);
  next.push(incoming);
  next.sort(compareBotTodos);
  return next;
}

export interface TodoActivityLayoutInput {
  kind: string;
  body?: string | null;
  childThreadId?: string | null;
  meta?: Record<string, unknown> | null;
}

/**
 * Distinguish compact single-line lifecycle events (`created`, bare `status_changed`,
 * bare `reassigned`) from rich content cards (`comment`, `delegated`, Q&A, settled, etc.).
 */
export function isLightweightTodoActivity(act: TodoActivityLayoutInput): boolean {
  const hasBody = Boolean(act.body?.trim());
  const hasQuote =
    typeof act.meta?.promptQuote === 'string' && act.meta.promptQuote.trim().length > 0;
  const hasChildLink = Boolean(act.childThreadId?.trim());
  if (hasBody || hasQuote || hasChildLink) return false;
  return act.kind === 'created' || act.kind === 'status_changed' || act.kind === 'reassigned';
}

/**
 * Identify historical or verbose `delegated` activity bodies that should default to a clean
 * 3-line clamped preview with an explicit expand/collapse affordance.
 */
export function isLongDelegatedActivityBody(kind: string, body?: string | null): boolean {
  if (kind !== 'delegated') return false;
  const text = (body ?? '').trim();
  if (!text) return false;
  if (text.includes('\n')) return true;
  if (/^#{1,6}\s/m.test(text)) return true;
  return text.length > 120;
}

export interface TodoActorAvatarDescriptor {
  kind: 'bot' | 'user' | 'system';
  seed: string;
}

export interface TodoActorMonogramDescriptor extends TodoActorAvatarDescriptor {
  label: string;
  isSupervisor: boolean;
}

/**
 * Resolve a deterministic avatar descriptor for a Todo assignee or timeline actor so Bot
 * avatars stay 100% consistent with Sidebar / BotDetailPane (`bot.id || bot.name`).
 */
export function resolveTodoActorAvatar(input: {
  actorKind: 'bot' | 'user' | 'system' | string;
  actorId?: string | null;
  actorHandle?: string | null;
  actorName?: string | null;
  fallbackBotId?: string | null;
  fallbackBotHandle?: string | null;
  bots?: ReadonlyArray<{ id: string; handle: string; name: string; isSupervisor?: boolean }>;
}): TodoActorAvatarDescriptor {
  if (input.actorKind === 'user') {
    return { kind: 'user', seed: input.actorId?.trim() || 'user' };
  }

  const normalizeHandle = (raw?: string | null) =>
    (raw ?? '').trim().replace(/^@+/, '').toLowerCase();

  const cleanId = input.actorId?.trim() || '';
  const cleanHandle = normalizeHandle(input.actorHandle);
  const bots = input.bots ?? [];

  const matched =
    (cleanId ? bots.find((b) => b.id === cleanId) : undefined) ??
    (cleanHandle ? bots.find((b) => normalizeHandle(b.handle) === cleanHandle) : undefined);

  if (matched) {
    return {
      kind: 'bot',
      seed: matched.id || matched.name,
    };
  }

  if (input.actorKind === 'system' && !cleanHandle && !cleanId) {
    return { kind: 'system', seed: input.actorName?.trim() || 'system' };
  }

  if (cleanId) {
    return { kind: 'bot', seed: cleanId };
  }

  const fallbackHandle = normalizeHandle(input.fallbackBotHandle);
  if (
    cleanHandle &&
    fallbackHandle &&
    cleanHandle === fallbackHandle &&
    input.fallbackBotId?.trim()
  ) {
    return { kind: 'bot', seed: input.fallbackBotId.trim() };
  }

  return {
    kind: 'bot',
    seed: cleanHandle || input.actorName?.trim() || input.fallbackBotId?.trim() || 'keel-bot',
  };
}

/**
 * Resolve a deterministic `<EntityMonogram />` descriptor (tone seed + display label + supervisor flag)
 * for a Todo assignee or timeline actor while keeping color tone seeds 100% aligned with Sidebar.
 */
export function resolveTodoActorMonogram(input: {
  actorKind: 'bot' | 'user' | 'system' | string;
  actorId?: string | null;
  actorHandle?: string | null;
  actorName?: string | null;
  fallbackBotId?: string | null;
  fallbackBotHandle?: string | null;
  bots?: ReadonlyArray<{ id: string; handle: string; name: string; isSupervisor?: boolean }>;
}): TodoActorMonogramDescriptor {
  const base = resolveTodoActorAvatar(input);
  if (base.kind !== 'bot') {
    return {
      ...base,
      label: input.actorName?.trim() || base.seed,
      isSupervisor: false,
    };
  }

  const normalizeHandle = (raw?: string | null) =>
    (raw ?? '').trim().replace(/^@+/, '').toLowerCase();
  const cleanId = input.actorId?.trim() || '';
  const cleanHandle = normalizeHandle(input.actorHandle);
  const fallbackId = input.fallbackBotId?.trim() || '';
  const fallbackHandle = normalizeHandle(input.fallbackBotHandle);
  const bots = input.bots ?? [];

  const canFallbackToOwner =
    (!cleanId && !cleanHandle && !input.actorName?.trim()) ||
    (!cleanId && Boolean(cleanHandle) && Boolean(fallbackHandle) && cleanHandle === fallbackHandle);

  const matched =
    (cleanId ? bots.find((b) => b.id === cleanId) : undefined) ??
    (cleanHandle ? bots.find((b) => normalizeHandle(b.handle) === cleanHandle) : undefined) ??
    (canFallbackToOwner && fallbackId ? bots.find((b) => b.id === fallbackId) : undefined) ??
    (canFallbackToOwner && fallbackHandle
      ? bots.find((b) => normalizeHandle(b.handle) === fallbackHandle)
      : undefined);

  const label =
    matched?.handle?.trim() ||
    matched?.name?.trim() ||
    input.actorHandle?.trim() ||
    input.actorName?.trim() ||
    (canFallbackToOwner ? input.fallbackBotHandle?.trim() : '') ||
    base.seed;

  return {
    ...base,
    label,
    isSupervisor: Boolean(matched?.isSupervisor),
  };
}

/**
 * Compute whether RightStage should automatically keep the `事项` (`todo`) tab open
 * without re-inserting it right after a user manually closes it while sibling tabs remain open.
 */
export function computeTodoTabAutoAction(input: {
  shouldHaveTodoTab: boolean;
  todoCount: number;
  dismissedAtTodoCount?: number;
  pendingDecisionCount?: number;
  dismissedAtPendingDecisionCount?: number;
  hasTodoTab: boolean;
  activeStageTab: string;
}): 'add' | 'remove' | 'keep' {
  if (!input.shouldHaveTodoTab) {
    return input.hasTodoTab && input.activeStageTab !== 'todo' ? 'remove' : 'keep';
  }
  const hasNewPendingDecision =
    input.pendingDecisionCount !== undefined &&
    input.dismissedAtPendingDecisionCount !== undefined &&
    input.pendingDecisionCount > input.dismissedAtPendingDecisionCount;
  if (
    !hasNewPendingDecision &&
    input.dismissedAtTodoCount !== undefined &&
    input.todoCount <= input.dismissedAtTodoCount
  ) {
    return 'keep';
  }
  return input.hasTodoTab ? 'keep' : 'add';
}

/**
 * Compute whether RightStage should automatically surface the `子任务` (`subthread`) tab
 * alongside `事项` (`todo`) without stealing active focus or fighting manual tab dismissal.
 */
export function computeSubthreadTabAutoAction(input: {
  hasTodoContext: boolean;
  childCount: number;
  hasRunningChild: boolean;
  dismissedAtChildCount?: number;
  hasSubthreadTab: boolean;
  activeStageTab: string;
}): 'add' | 'remove' | 'keep' {
  if (input.childCount <= 0 && !input.hasRunningChild) {
    return input.hasSubthreadTab && input.activeStageTab !== 'subthread' ? 'remove' : 'keep';
  }
  const shouldSurface = input.hasRunningChild || (input.hasTodoContext && input.childCount > 0);
  if (!shouldSurface) return 'keep';
  if (
    input.dismissedAtChildCount !== undefined &&
    input.childCount <= input.dismissedAtChildCount
  ) {
    return 'keep';
  }
  return input.hasSubthreadTab ? 'keep' : 'add';
}

export type TodoBotScopeFilter = 'all' | 'current_bot';

/**
 * Filter global todos by optional lightweight scope (`all` global view by default,
 * or `current_bot` when inside a specific Shared Bot chat).
 */
export function filterTodosByBotScope(
  todos: ReadonlyArray<BotTodoRecord>,
  scope: TodoBotScopeFilter,
  activeBotId?: string | null,
): BotTodoRecord[] {
  if (scope === 'current_bot' && activeBotId) {
    return todos.filter((t) => t.botId === activeBotId);
  }
  return todos as BotTodoRecord[];
}

/**
 * Pick the smartest initial RightStage tab when the user expands a collapsed RightStage
 * with no open tabs yet (prioritizing global pending decisions & active todos).
 */
export function resolveSmartRightStageTab(input: {
  hasActiveBot: boolean;
  activeTodoCount: number;
  pendingDecisionCount: number;
  totalTodoCount: number;
  childThreadCount: number;
  fileCount: number;
  artifactCount: number;
}): 'todo' | 'subthread' | 'review' | 'artifact' {
  if (input.pendingDecisionCount > 0 || input.activeTodoCount > 0 || input.hasActiveBot) {
    return 'todo';
  }
  if (input.childThreadCount > 0) return 'subthread';
  if (input.fileCount > 0) return 'review';
  if (input.artifactCount > 0) return 'artifact';
  if (input.totalTodoCount > 0) return 'todo';
  return 'review';
}

export interface TodoStageTabIndicator {
  activeCount: number;
  pendingDecisionCount: number;
  displayCount: number | undefined;
  hasPendingDecision: boolean;
  decisionBadgeText: string | null;
  tooltip: string;
}

/**
 * Derive RightStage `事项` tab visual state & tooltip from global Bot todos.
 */
export function resolveTodoStageTabIndicator(
  todos: ReadonlyArray<Pick<BotTodoRecord, 'status' | 'hasPendingDecision'>>,
): TodoStageTabIndicator {
  const summary = summarizeBotTodos(todos);
  const hasPendingDecision = summary.pendingDecision > 0;
  const displayCount = summary.active || summary.total || undefined;
  const decisionBadgeText = hasPendingDecision
    ? summary.pendingDecision > 99
      ? '99+'
      : String(summary.pendingDecision)
    : null;
  const tooltip = hasPendingDecision
    ? `${summary.pendingDecision} 项待拍板${
        summary.active > summary.pendingDecision
          ? ` · 共 ${summary.active} 项进行中事项`
          : ''
      }`
    : summary.active > 0
      ? `${summary.active} 项进行中事项`
      : summary.total > 0
        ? `共 ${summary.total} 项事项`
        : '事项板';

  return {
    activeCount: summary.active,
    pendingDecisionCount: summary.pendingDecision,
    displayCount,
    hasPendingDecision,
    decisionBadgeText,
    tooltip,
  };
}

export interface CollapsedStageToggleIndicator {
  kind: 'decision' | 'active' | 'running' | 'none';
  badgeText: string | null;
  hasPendingDecision: boolean;
  tooltip: string;
  ariaLabel: string;
}

/**
 * Derive top-right RightStage toggle button badge, tooltip & accessible label.
 */
export function resolveCollapsedStageToggleIndicator(input: {
  stageOpen: boolean;
  pendingDecisionCount: number;
  activeTodoCount: number;
  hasRunningChildThreads: boolean;
}): CollapsedStageToggleIndicator {
  if (input.stageOpen) {
    return {
      kind: 'none',
      badgeText: null,
      hasPendingDecision: false,
      tooltip: '收起右栏',
      ariaLabel: '收起右栏',
    };
  }
  if (input.pendingDecisionCount > 0) {
    const badgeText =
      input.pendingDecisionCount > 9 ? '9+' : String(input.pendingDecisionCount);
    const activeSuffix =
      input.activeTodoCount > input.pendingDecisionCount
        ? ` · ${input.activeTodoCount} 项活跃事项`
        : '';
    return {
      kind: 'decision',
      badgeText,
      hasPendingDecision: true,
      tooltip: `${input.pendingDecisionCount} 项事项待拍板${activeSuffix}`,
      ariaLabel: `展开右栏（${input.pendingDecisionCount} 项事项待拍板）`,
    };
  }
  if (input.activeTodoCount > 0) {
    return {
      kind: 'active',
      badgeText: input.activeTodoCount > 99 ? '99+' : String(input.activeTodoCount),
      hasPendingDecision: false,
      tooltip: `展开右栏（${input.activeTodoCount} 项活跃事项）`,
      ariaLabel: `展开右栏（${input.activeTodoCount} 项活跃事项）`,
    };
  }
  if (input.hasRunningChildThreads) {
    return {
      kind: 'running',
      badgeText: null,
      hasPendingDecision: false,
      tooltip: '展开右栏（有运行中的子任务）',
      ariaLabel: '展开右栏（有运行中的子任务）',
    };
  }
  return {
    kind: 'none',
    badgeText: null,
    hasPendingDecision: false,
    tooltip: '展开右栏',
    ariaLabel: '展开右栏',
  };
}

/**
 * Determine which tab to open/focus when expanding a collapsed RightStage.
 * Whenever global open pending decisions exist, always open & focus `todo`.
 */
export function resolveRightStageExpandAction(input: {
  openStageTabs: ReadonlyArray<string>;
  currentStageTab: string;
  hasActiveBot: boolean;
  activeTodoCount: number;
  pendingDecisionCount: number;
  totalTodoCount: number;
  childThreadCount: number;
  fileCount: number;
  artifactCount: number;
}): {
  targetTab: string;
  shouldOpenTab: boolean;
} {
  if (input.pendingDecisionCount > 0) {
    return { targetTab: 'todo', shouldOpenTab: true };
  }
  if (input.openStageTabs.length === 0) {
    return { targetTab: resolveSmartRightStageTab(input), shouldOpenTab: true };
  }
  if (!input.openStageTabs.includes(input.currentStageTab)) {
    const preferred =
      input.openStageTabs.includes('todo') && input.activeTodoCount > 0
        ? 'todo'
        : input.openStageTabs[input.openStageTabs.length - 1];
    return { targetTab: preferred, shouldOpenTab: false };
  }
  return { targetTab: input.currentStageTab, shouldOpenTab: false };
}

/**
 * Determine whether expanding a collapsed RightStage for pending decisions should clear
 * `selectedTodoRef` so the user lands on the pinned pending-decision list rather than an
 * unrelated or already-closed todo detail view.
 */
export function shouldClearSelectedTodoOnDecisionExpand(
  selectedTodoRef: string | null,
  todos: ReadonlyArray<Pick<BotTodoRecord, 'id' | 'seq' | 'status' | 'hasPendingDecision'>>,
): boolean {
  if (!selectedTodoRef) return false;
  const cleanRef = selectedTodoRef.trim().replace(/^#/, '');
  if (!cleanRef) return false;
  const matched = todos.find(
    (t) => t.id === selectedTodoRef || String(t.seq) === cleanRef,
  );
  return !matched || !isPendingDecisionTodo(matched);
}

export interface PendingDecisionTodoEntry {
  todo: BotTodoRecord;
  threadId: string;
}

export interface PendingDecisionTodoIndex {
  entries: readonly PendingDecisionTodoEntry[];
  byThreadId: ReadonlyMap<string, readonly BotTodoRecord[]>;
  countByThreadId: ReadonlyMap<string, number>;
  countByBotId: ReadonlyMap<string, number>;
  threadIds: ReadonlySet<string>;
  botIds: ReadonlySet<string>;
}

export interface BuildPendingDecisionTodoIndexOptions {
  /** Registered Shared Bots; when provided, only registered Bots enter `countByBotId` / `botIds`. */
  bots?: ReadonlyArray<{ id: string; threadId?: string | null }>;
  /**
   * Live, visible, non-archived, non-failed/settled thread IDs eligible for Sidebar「待处理」.
   * Any `todo.threadId` outside this set falls back to the owning Bot's live home thread (if eligible)
   * rather than lighting up dead/hidden/failed subagents.
   */
  eligibleThreadIds?: ReadonlySet<string>;
  /** Explicitly archived thread IDs (excluded from Sidebar badges, `botIds`, and `byThreadId`). */
  archivedThreadIds?: ReadonlySet<string>;
  /** Failed/timed-out/settled thread IDs that must NEVER enter Sidebar「待处理」(#12 red line). */
  excludedThreadIds?: ReadonlySet<string>;
}

export const EMPTY_PENDING_DECISION_TODO_INDEX: PendingDecisionTodoIndex = Object.freeze({
  entries: Object.freeze([]),
  byThreadId: new Map<string, readonly BotTodoRecord[]>(),
  countByThreadId: new Map<string, number>(),
  countByBotId: new Map<string, number>(),
  threadIds: new Set<string>(),
  botIds: new Set<string>(),
});

/**
 * Build a zero-allocation-when-empty lookup index of open pending-decision todos by owning
 * thread and registered Bot. Strictly enforces `#12` red line:
 * - Excludes closed todos (`done` / `cancelled`) even with stale `hasPendingDecision`.
 * - Never indexes `childThreadId` or failed/timed-out/settled threads (`excludedThreadIds`).
 * - Excludes archived owning threads from Sidebar badges & `botIds`.
 * - Excludes unregistered/manual `botId`s (`'bot-manual'`) from Bot rail/row badges.
 * - Only adds a Bot to `botIds` (`decisionBotIds`) when a non-archived pending todo targets
 *   that Bot's home thread (or has no visible thread), preventing cross-thread repo todos from
 *   duplicating unrelated `主聊天` rows under「待处理」.
 */
export function buildPendingDecisionTodoIndex(
  todos: ReadonlyArray<BotTodoRecord>,
  options?: BuildPendingDecisionTodoIndexOptions,
): PendingDecisionTodoIndex {
  const pending: BotTodoRecord[] = [];
  for (let i = 0; i < todos.length; i += 1) {
    const t = todos[i];
    if (isPendingDecisionTodo(t)) {
      pending.push(t);
    }
  }
  if (pending.length === 0) {
    return EMPTY_PENDING_DECISION_TODO_INDEX;
  }

  pending.sort(compareBotTodos);

  const bots = options?.bots;
  const eligibleThreadIds = options?.eligibleThreadIds;
  const archivedThreadIds = options?.archivedThreadIds;
  const excludedThreadIds = options?.excludedThreadIds;

  const registeredBotIds = bots ? new Set<string>() : null;
  const botHomeThreadById = new Map<string, string>();
  if (bots) {
    for (let i = 0; i < bots.length; i += 1) {
      const b = bots[i];
      if (!b.id) continue;
      registeredBotIds!.add(b.id);
      const homeTid = (b.threadId ?? '').trim();
      if (homeTid) {
        botHomeThreadById.set(b.id, homeTid);
      }
    }
  }

  const entries: PendingDecisionTodoEntry[] = [];
  const byThreadId = new Map<string, BotTodoRecord[]>();
  const countByThreadId = new Map<string, number>();
  const countByBotId = new Map<string, number>();
  const threadIds = new Set<string>();
  const botIds = new Set<string>();

  for (let i = 0; i < pending.length; i += 1) {
    const t = pending[i];
    const rawTid = (t.threadId ?? '').trim();
    const isArchivedDirect = Boolean(rawTid && archivedThreadIds?.has(rawTid));
    if (isArchivedDirect) {
      entries.push({ todo: t, threadId: rawTid });
      continue;
    }

    const cleanBotId = (t.botId ?? '').trim();
    const isRegisteredBot = Boolean(
      cleanBotId && (registeredBotIds === null || registeredBotIds.has(cleanBotId)),
    );

    const botHomeTid = isRegisteredBot ? (botHomeThreadById.get(cleanBotId) ?? '') : '';
    const isBotHomeLive = Boolean(
      botHomeTid &&
        !archivedThreadIds?.has(botHomeTid) &&
        !excludedThreadIds?.has(botHomeTid),
    );
    const isBotHomeBlocked = Boolean(
      botHomeTid &&
        (archivedThreadIds?.has(botHomeTid) || excludedThreadIds?.has(botHomeTid)),
    );

    const isRawEligible = Boolean(
      rawTid &&
        !excludedThreadIds?.has(rawTid) &&
        (!eligibleThreadIds || eligibleThreadIds.has(rawTid)),
    );

    const resolvedTid = isRawEligible ? rawTid : isBotHomeLive ? botHomeTid : '';
    entries.push({ todo: t, threadId: resolvedTid });

    if (isRegisteredBot) {
      // Skip Bot-level badges if the todo had no live owning thread and the Bot's own home thread is archived
      const skipArchivedBotHome = !isRawEligible && Boolean(botHomeTid && archivedThreadIds?.has(botHomeTid));
      if (!skipArchivedBotHome) {
        countByBotId.set(cleanBotId, (countByBotId.get(cleanBotId) ?? 0) + 1);
      }
      // Only promote Bot-level「待处理」(`botIds`) when targeting this Bot's home thread
      // (or unattached to any separate visible thread) and the Bot's home thread isn't archived/failed.
      const targetsBotHomeOrUnbound = !resolvedTid || (Boolean(botHomeTid) && resolvedTid === botHomeTid);
      if (targetsBotHomeOrUnbound && !isBotHomeBlocked) {
        botIds.add(cleanBotId);
      }
    }

    if (resolvedTid) {
      threadIds.add(resolvedTid);
      countByThreadId.set(resolvedTid, (countByThreadId.get(resolvedTid) ?? 0) + 1);
      const bucket = byThreadId.get(resolvedTid);
      if (bucket) {
        bucket.push(t);
      } else {
        byThreadId.set(resolvedTid, [t]);
      }
    }
  }

  return {
    entries,
    byThreadId,
    countByThreadId,
    countByBotId,
    threadIds,
    botIds,
  };
}

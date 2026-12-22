import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  SIDEBAR_BOT_CHATS_COLLAPSED_KEY,
  SIDEBAR_BOTS_SECTION_COLLAPSED_KEY,
  SIDEBAR_FREE_SPACE_COLLAPSED_KEY,
  SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY,
  buildQueryFilteredBotEntries,
  buildRegisteredBotHandleKeys,
  buildRegisteredBotHandleSignature,
  buildSidebarBotEntries,
  computeRunningBotIds,
  computeSidebarStatusCounts,
  filterBotEntriesByStatus,
  groupSidebarBotThreads,
  isBotOwnedThread,
  isSettledDelegatedStatus,
  isSidebarThreadAttention,
  isSidebarThreadFailed,
  isSidebarThreadRunning,
  isSidebarThreadWaitingReply,
  isTechnicalThreadSlug,
  isVisibleSidebarThread,
  normalizeBotHandleKey,
  parseRegisteredBotHandleSignature,
  readStoredBooleanFlag,
  readStoredBooleanMap,
  reconcileSettledSubagents,
  resolveSidebarBotHeaderCount,
  resolveSidebarBotsPaneMode,
  resolveSidebarHeaderRunningCount,
  resolveSidebarThreadDisplayTitle,
  resolveStartupActiveThread,
  writeStoredBooleanFlag,
  writeStoredBooleanMap,
} from '../src/lib/sidebarBots.ts';

function makeBot(index, overrides = {}) {
  const hh = String(index % 24).padStart(2, '0');
  return {
    id: `bot-${index}`,
    name: `Bot ${index}`,
    handle: `@bot-${index}`,
    description: `Assistant ${index}`,
    hostNodeId: index % 2 === 0 ? 'local-node' : 'remote-hk',
    hostNodeName: index % 2 === 0 ? '本机' : 'HK Server',
    engine: 'codex',
    status: index % 3 === 0 ? 'offline' : 'online',
    scopeSummary: 'global',
    threadId: `bot-home-${index}`,
    isSupervisor: index === 2,
    createdAt: `2026-12-16T${hh}:00:00Z`,
    updatedAt: `2026-12-16T${hh}:00:00Z`,
    ...overrides,
  };
}

function makeThread(id, slug, projectState = 'chat', overrides = {}) {
  return {
    id,
    slug,
    repo: 'global',
    projectState,
    ambient: 'emerald',
    selectedWorkerId: '',
    activeFileIdx: 0,
    prNumber: null,
    testsLabel: '—',
    testsLog: '',
    artifacts: [],
    workers: [],
    ptyMounted: {},
    ptyLogs: {},
    files: [],
    notes: [],
    stream: [],
    ...overrides,
  };
}

test('all 8+ local and remote bots render inline without any 5-bot truncation cap', () => {
  const bots = Array.from({ length: 8 }, (_, idx) => makeBot(idx + 1));
  const homeMap = new Map(bots.map((b) => [b.id, makeThread(b.threadId, `${b.name} 主聊天`)]));
  const extraMap = new Map(
    bots.map((b, idx) => [
      b.id,
      idx === 7 ? [makeThread('bot-extra-8-1', '第八个 Bot 独立对话')] : [],
    ]),
  );

  const queryEntries = buildQueryFilteredBotEntries({
    bots,
    botHomeThreadById: homeMap,
    botExtraThreadsById: extraMap,
    normalizedQuery: '',
    isArchived: () => false,
    matchesThreadQuery: () => true,
    resolveEngineName: (engine) => String(engine),
  });
  const entries = filterBotEntriesByStatus({
    entries: queryEntries,
    hasQuery: false,
    statusFilter: 'all',
    matchesStatusFilter: () => true,
  });

  // In default statusFilter='all', Tier-2 preserves the exact array reference in O(1)
  assert.equal(entries, queryEntries);
  assert.equal(entries.length, 8);
  assert.deepEqual(
    entries.map((e) => e.bot.id),
    bots.map((b) => b.id),
  );
  assert.equal(entries[7].extraThreads.length, 1);

  const headerCount = resolveSidebarBotHeaderCount({
    hasQuery: false,
    statusFilter: 'all',
    visibleCount: entries.length,
    totalCount: bots.length,
    hasAuthoritativeList: true,
    fallbackOnlineCount: 5,
  });
  assert.equal(headerCount, 8);
});

test('delegated subagents targeting registered Bots are stripped out of left sidebar Bot subtree (while staying excluded from repos) and non-Bot repo subagents stay under repo', () => {
  const devLead = makeBot(1, { id: 'bot-dev-lead', name: '研发调度官', handle: '@dev-lead' });
  const prd = makeBot(2, { id: 'bot-prd', name: '需求评审官', handle: '@prd' });
  const bots = [devLead, prd];
  const handleKeys = buildRegisteredBotHandleKeys(bots);

  const devHome = makeThread(devLead.threadId, '研发调度官 主聊天', 'chat', {
    threadSource: 'bot',
    delegatedAgentHandle: '@dev-lead',
  });
  const prdHome = makeThread(prd.threadId, '需求评审官 主聊天', 'chat', {
    threadSource: 'bot',
    delegatedAgentHandle: '@prd',
  });
  // Standalone extra Bot topic -> MUST appear under @dev-lead in sidebar
  const devTopic = makeThread('bot-chat-dev-1', '架构重构讨论', 'running', {
    repo: 'global',
    threadSource: 'bot',
    delegatedAgentHandle: '@dev-lead',
  });
  // 2 running delegated subagents owned by @dev-lead -> stripped from sidebar subtree, stay in allBotThreadIds
  const devSubRepo = makeThread('sub-dev-repo', '修复侧栏滚动', 'running', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@DEV-LEAD',
    delegatedStatus: 'running',
    parentThreadId: 'chief-home',
  });
  const devSubGlobal = makeThread('sub-dev-global', '梳理跨端依赖', 'running', {
    repo: 'global',
    threadSource: 'subagent',
    delegatedAgentHandle: 'dev-lead',
    delegatedStatus: 'running',
    parentThreadId: 'chief-home',
  });
  // Unregistered / anonymous subagent bound to repo `keel` -> MUST stay under `项目 -> keel`
  const anonRepoSub = makeThread('sub-anon-repo', '独立只读审查', 'running', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@temp-reviewer',
    delegatedStatus: 'running',
    parentThreadId: 'chief-home',
  });
  // Anonymous global subagent -> remains hidden
  const anonGlobalSub = makeThread('sub-anon-global', '内部辅助', 'running', {
    repo: 'global',
    threadSource: 'subagent',
    delegatedStatus: 'running',
  });
  // Swarm/side threads even with matching handle -> remain hidden
  const swarmThread = makeThread('sub::swarm::1', 'Swarm 内部', 'running', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@dev-lead',
    delegatedStatus: 'running',
  });
  const regularRepoThread = makeThread('repo-normal-1', '主线开发', 'chat', { repo: 'keel' });

  const rawProjects = [
    devHome,
    prdHome,
    devTopic,
    devSubRepo,
    devSubGlobal,
    anonRepoSub,
    anonGlobalSub,
    swarmThread,
    regularRepoThread,
  ];
  const visibleProjects = rawProjects.filter((p) => isVisibleSidebarThread(p, handleKeys));
  assert.deepEqual(
    visibleProjects.map((p) => p.id),
    [devHome.id, prdHome.id, devTopic.id, devSubRepo.id, devSubGlobal.id, anonRepoSub.id, regularRepoThread.id],
  );

  const grouped = groupSidebarBotThreads({ bots, visibleProjects });
  // Only standalone extra Bot topics live in botExtraThreadsById; ephemeral subagents are stripped!
  assert.deepEqual(
    (grouped.botExtraThreadsById.get(devLead.id) ?? []).map((t) => t.id),
    [devTopic.id],
  );
  // Bot-owned subagents remain in allBotThreadIds so they never spill into `项目 -> keel`
  assert.equal(grouped.allBotThreadIds.has(devSubRepo.id), true);
  assert.equal(grouped.allBotThreadIds.has(devSubGlobal.id), true);
  // computeRunningBotIds still marks @dev-lead running when its subagent is running
  const runningIdsFromSubOnly = computeRunningBotIds({
    bots,
    projects: [devHome, prdHome, devSubRepo],
  });
  assert.equal(runningIdsFromSubOnly.has(devLead.id), true);

  // Anonymous repo subagent is NOT claimed by any Bot -> stays in `项目 -> keel`
  assert.equal(grouped.allBotThreadIds.has(anonRepoSub.id), false);
  const repoKeelThreads = visibleProjects.filter(
    (p) => p.repo === 'keel' && !grouped.allBotThreadIds.has(p.id),
  );
  assert.deepEqual(
    repoKeelThreads.map((t) => t.id),
    [anonRepoSub.id, regularRepoThread.id],
  );

  // Top status filter counts match rendered sidebar rows (excluding stripped Bot subagents)
  const counts = computeSidebarStatusCounts({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    globalChats: visibleProjects.filter((p) => p.repo === 'global'),
    visibleProjects,
    repoIds: new Set(['keel']),
    allBotThreadIds: grouped.allBotThreadIds,
    isVisible: (p) => isVisibleSidebarThread(p, handleKeys),
    isArchived: () => false,
    isSessionRunning: (p) =>
      p.projectState === 'running' ||
      (p.threadSource === 'subagent' && p.delegatedStatus === 'running'),
    isSessionAttention: (p) =>
      p.projectState === 'decision' ||
      (p.threadSource === 'subagent' && p.delegatedStatus === 'waiting_reply'),
  });
  // Pool: devHome, prdHome, devTopic(run), anonRepoSub(run), regularRepoThread = 5 total, 2 running
  assert.deepEqual(counts, { all: 5, running: 2, attention: 0 });

  // Under `all` filter: @prd has no extra topics -> hides redundant `主聊天` row; @dev-lead has 1 extra topic -> shows `主聊天` + topic
  const allEntries = buildSidebarBotEntries({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    normalizedQuery: '',
    statusFilter: 'all',
    isArchived: () => false,
    matchesStatusFilter: () => true,
    matchesThreadQuery: () => true,
    resolveEngineName: (engine) => String(engine),
  });
  assert.equal(allEntries[0].showHomeRow, true);
  assert.equal(allEntries[1].showHomeRow, false);

  // Under `running` filter, @dev-lead appears with ONLY its running extra topic (not its idle 主聊天)
  const runningEntries = buildSidebarBotEntries({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    normalizedQuery: '',
    statusFilter: 'running',
    isArchived: () => false,
    matchesStatusFilter: (p) =>
      p.projectState === 'running' ||
      (p.threadSource === 'subagent' && p.delegatedStatus === 'running'),
    matchesThreadQuery: () => true,
    resolveEngineName: (engine) => String(engine),
    runningBotIds: new Set([devLead.id]),
  });
  assert.equal(runningEntries.length, 1);
  assert.equal(runningEntries[0].bot.id, devLead.id);
  assert.equal(runningEntries[0].showHomeRow, false);
  assert.deepEqual(
    runningEntries[0].extraThreads.map((t) => t.id),
    [devTopic.id],
  );
  assert.equal(normalizeBotHandleKey('  @@Dev-Lead  '), 'dev-lead');
});

test('empty bot list yields empty entries without errors', () => {
  const entries = buildSidebarBotEntries({
    bots: [],
    botHomeThreadById: new Map(),
    botExtraThreadsById: new Map(),
    normalizedQuery: '',
    statusFilter: 'all',
    isArchived: () => false,
    matchesStatusFilter: () => true,
    matchesThreadQuery: () => true,
    resolveEngineName: (engine) => String(engine),
  });
  assert.deepEqual(entries, []);
});

test('combined query + status filter does not leak unmatched running/attention home threads', () => {
  const bot1 = makeBot(1, { name: 'Alpha', hostNodeName: '本机' });
  const bot2 = makeBot(2, { name: 'Beta', hostNodeName: 'HK Server' });
  const homeMap = new Map([
    [bot1.id, makeThread(bot1.threadId, 'Alpha 主聊天', 'running')],
    [bot2.id, makeThread(bot2.threadId, 'Beta 主聊天', 'decision')],
  ]);
  const extraMap = new Map([
    [bot1.id, [makeThread('extra-1', 'deploy-check', 'chat')]],
    [bot2.id, [makeThread('extra-2', 'deploy-check', 'decision')]],
  ]);

  const runningEntries = buildSidebarBotEntries({
    bots: [bot1, bot2],
    botHomeThreadById: homeMap,
    botExtraThreadsById: extraMap,
    normalizedQuery: 'deploy-check',
    statusFilter: 'running',
    isArchived: () => false,
    matchesStatusFilter: (p) => p.projectState === 'running',
    matchesThreadQuery: (p) => p.slug.toLowerCase().includes('deploy-check'),
    resolveEngineName: (engine) => String(engine),
    runningBotIds: new Set([bot1.id]),
  });
  assert.equal(runningEntries.length, 0);

  const attentionEntries = buildSidebarBotEntries({
    bots: [bot1, bot2],
    botHomeThreadById: homeMap,
    botExtraThreadsById: extraMap,
    normalizedQuery: 'deploy-check',
    statusFilter: 'attention',
    isArchived: () => false,
    matchesStatusFilter: (p) => p.projectState === 'decision',
    matchesThreadQuery: (p) => p.slug.toLowerCase().includes('deploy-check'),
    resolveEngineName: (engine) => String(engine),
  });
  assert.equal(attentionEntries.length, 1);
  assert.equal(attentionEntries[0].bot.id, bot2.id);
  assert.equal(attentionEntries[0].showHomeRow, false);
  assert.deepEqual(
    attentionEntries[0].extraThreads.map((t) => t.id),
    ['extra-2'],
  );
});

test('running filter keeps idle home row hidden when only an extraThread is running even if botId is in runningBotIds', () => {
  const botWithExtraRunning = makeBot(1);
  const botWithScheduledRun = makeBot(2, { status: 'running' });
  const homeMap = new Map([
    [botWithExtraRunning.id, makeThread(botWithExtraRunning.threadId, '主聊天', 'chat')],
    [botWithScheduledRun.id, makeThread(botWithScheduledRun.threadId, '主聊天', 'chat')],
  ]);
  const extraMap = new Map([
    [botWithExtraRunning.id, [makeThread('extra-run-1', '子任务对话', 'running')]],
    [botWithScheduledRun.id, []],
  ]);

  const entries = buildSidebarBotEntries({
    bots: [botWithExtraRunning, botWithScheduledRun],
    botHomeThreadById: homeMap,
    botExtraThreadsById: extraMap,
    normalizedQuery: '',
    statusFilter: 'running',
    isArchived: () => false,
    matchesStatusFilter: (p) => p.projectState === 'running',
    matchesThreadQuery: () => true,
    resolveEngineName: (engine) => String(engine),
    runningBotIds: new Set([botWithExtraRunning.id, botWithScheduledRun.id]),
  });

  assert.equal(entries.length, 2);
  assert.equal(entries[0].bot.id, botWithExtraRunning.id);
  assert.equal(entries[0].showHomeRow, false);
  assert.deepEqual(
    entries[0].extraThreads.map((t) => t.id),
    ['extra-run-1'],
  );
  assert.equal(entries[1].bot.id, botWithScheduledRun.id);
  // Direct Bot entry stays visible without rendering redundant `主聊天` sub-row when extraThreads is empty
  assert.equal(entries[1].showHomeRow, false);
});

test('header running pill count filters cleanly with search and attention statusFilter', () => {
  const bots = Array.from({ length: 8 }, (_, idx) => makeBot(idx + 1));
  const effectiveRunningBotIds = new Set(['bot-2', 'bot-5']);

  assert.equal(
    resolveSidebarHeaderRunningCount({
      visibleBots: bots,
      statusFilter: 'all',
      effectiveRunningBotIds,
    }),
    2,
  );

  const idleRemoteSubset = [bots[0], bots[2], bots[6]];
  assert.equal(
    resolveSidebarHeaderRunningCount({
      visibleBots: idleRemoteSubset,
      statusFilter: 'all',
      effectiveRunningBotIds,
    }),
    0,
  );

  const remoteSubsetWithRunning = [bots[0], bots[2], bots[4]];
  assert.equal(
    resolveSidebarHeaderRunningCount({
      visibleBots: remoteSubsetWithRunning,
      statusFilter: 'all',
      effectiveRunningBotIds,
    }),
    1,
  );

  assert.equal(
    resolveSidebarHeaderRunningCount({
      visibleBots: bots,
      statusFilter: 'attention',
      effectiveRunningBotIds,
    }),
    0,
  );
});

test('explicit empty authoritative bot list returns 0 instead of stale fallback count', () => {
  assert.equal(
    resolveSidebarBotHeaderCount({
      hasQuery: false,
      statusFilter: 'all',
      visibleCount: 0,
      totalCount: 0,
      hasAuthoritativeList: true,
      fallbackOnlineCount: 3,
    }),
    0,
  );
  assert.equal(
    resolveSidebarBotHeaderCount({
      hasQuery: false,
      statusFilter: 'all',
      visibleCount: 0,
      totalCount: 0,
      hasAuthoritativeList: false,
      fallbackOnlineCount: 3,
    }),
    3,
  );
});

test('computeRunningBotIds aligns App & Sidebar semantics: includes active childStats/projectState and excludes non-Bot handoff/archived/swarm threads', () => {
  const chief = makeBot(1, { id: 'bot-chief', name: '研发主管', handle: '@chief' });
  const devLead = makeBot(2, { id: 'bot-dev-lead', name: '研发调度官', handle: '@dev-lead' });
  const prd = makeBot(3, { id: 'bot-prd', name: '需求评审官', handle: '@prd' });
  const ops = makeBot(4, { id: 'bot-ops', name: '运维官', handle: '@ops-hk' });
  const bots = [chief, devLead, prd, ops];

  const chiefHome = makeThread(chief.threadId, '研发主管 主聊天', 'chat', { threadSource: 'bot' });
  const devSub = makeThread('sub-dev-1', '修滚动', 'running', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@dev-lead',
    delegatedStatus: 'running',
    parentThreadId: chiefHome.id,
  });
  // Non-Bot handoff thread carrying delegatedAgentHandle must NOT falsely mark @prd as running
  const nonBotHandoff = makeThread('handoff-1', '交接线程', 'running', {
    repo: 'keel',
    threadSource: 'handoff',
    delegatedAgentHandle: '@prd',
  });
  // Archived running bot subagent must NOT falsely mark @ops-hk as running
  const archivedOpsSub = makeThread('sub-ops-archived', '已归档任务', 'running', {
    repo: 'global',
    threadSource: 'subagent',
    delegatedAgentHandle: '@ops-hk',
    delegatedStatus: 'running',
  });
  const archivedHomeBot = makeBot(5, {
    id: 'bot-archived-home',
    name: '归档测试 Bot',
    handle: '@archived-bot',
    threadId: 'bot-home-archived',
  });

  const running = computeRunningBotIds({
    bots: [...bots, archivedHomeBot],
    projects: [chiefHome, devSub, nonBotHandoff, archivedOpsSub],
    runningThreadIds: new Set([nonBotHandoff.id, archivedHomeBot.threadId]),
    childStatsByParent: { [chiefHome.id]: { total: 1, active: 1, waiting: 0 } },
    isArchived: (id) => id === archivedOpsSub.id || id === archivedHomeBot.threadId,
  });

  assert.equal(running.has(chief.id), true, 'chief home with active childStats must be marked running');
  assert.equal(running.has(devLead.id), true, 'dev-lead with active delegated subagent must be marked running');
  assert.equal(running.has(prd.id), false, 'non-Bot handoff thread must not falsely light @prd as running');
  assert.equal(running.has(ops.id), false, 'archived subagent must not falsely light @ops-hk as running');
  assert.equal(
    running.has(archivedHomeBot.id),
    false,
    'archived bot home thread in runningThreadIds must not falsely mark bot as running',
  );

  // Handle signature stays strictly identical across status/lastRunAt churn
  const sig1 = buildRegisteredBotHandleSignature(bots);
  const botsAfterStatusUpdate = bots.map((b) => ({
    ...b,
    status: 'running',
    lastRunAt: '2026-12-16T17:50:00Z',
  }));
  const sig2 = buildRegisteredBotHandleSignature(botsAfterStatusUpdate);
  assert.equal(sig1, sig2);
  const parsed = parseRegisteredBotHandleSignature(sig1);
  assert.equal(isBotOwnedThread(devSub, parsed), true);
  assert.equal(isBotOwnedThread(nonBotHandoff, parsed), false);
});

test('resolveSidebarBotsPaneMode dynamically expands Bot pane as lower sections collapse', () => {
  // Both 自由空间 & 项目 expanded -> balanced dual-scroll panes
  assert.deepEqual(
    resolveSidebarBotsPaneMode({
      botsListOpen: true,
      hasBots: true,
      hasFreeSpaceSection: true,
      hasProjectsSection: true,
      hasArchivedSection: false,
      freeSpaceOpen: true,
      projectsOpen: true,
      archivedOpen: false,
      hasLowerEmptyState: false,
    }),
    { mode: 'balanced', lowerAllCollapsed: false, hasAnyLowerSection: true },
  );

  // Collapsing 项目 while 自由空间 stays open -> Bot pane widens (`expanded-wide`)
  assert.deepEqual(
    resolveSidebarBotsPaneMode({
      botsListOpen: true,
      hasBots: true,
      hasFreeSpaceSection: true,
      hasProjectsSection: true,
      hasArchivedSection: false,
      freeSpaceOpen: true,
      projectsOpen: false,
      archivedOpen: false,
      hasLowerEmptyState: false,
    }),
    { mode: 'expanded-wide', lowerAllCollapsed: false, hasAnyLowerSection: true },
  );

  // Collapsing both 自由空间 & 项目 -> Bot pane drops max-height cap (`expanded-fill`) and lower pane docks compactly
  assert.deepEqual(
    resolveSidebarBotsPaneMode({
      botsListOpen: true,
      hasBots: true,
      hasFreeSpaceSection: true,
      hasProjectsSection: true,
      hasArchivedSection: true,
      freeSpaceOpen: false,
      projectsOpen: false,
      archivedOpen: false,
      hasLowerEmptyState: false,
    }),
    { mode: 'expanded-fill', lowerAllCollapsed: true, hasAnyLowerSection: true },
  );

  // When 自由空间 is absent and 项目 is collapsed -> immediately `expanded-fill`
  assert.deepEqual(
    resolveSidebarBotsPaneMode({
      botsListOpen: true,
      hasBots: true,
      hasFreeSpaceSection: false,
      hasProjectsSection: true,
      hasArchivedSection: false,
      freeSpaceOpen: false,
      projectsOpen: false,
      archivedOpen: false,
      hasLowerEmptyState: false,
    }),
    { mode: 'expanded-fill', lowerAllCollapsed: true, hasAnyLowerSection: true },
  );

  // Search only matching Bots (no lower sections rendered) -> `expanded-fill`
  assert.deepEqual(
    resolveSidebarBotsPaneMode({
      botsListOpen: true,
      hasBots: true,
      hasFreeSpaceSection: false,
      hasProjectsSection: false,
      hasArchivedSection: false,
      freeSpaceOpen: false,
      projectsOpen: false,
      archivedOpen: false,
      hasLowerEmptyState: false,
    }),
    { mode: 'expanded-fill', lowerAllCollapsed: false, hasAnyLowerSection: false },
  );

  // When 自由空间 is absent, 项目 is collapsed, and 已归档 is expanded -> Bot pane still widens (`expanded-wide`)
  assert.deepEqual(
    resolveSidebarBotsPaneMode({
      botsListOpen: true,
      hasBots: true,
      hasFreeSpaceSection: false,
      hasProjectsSection: true,
      hasArchivedSection: true,
      freeSpaceOpen: false,
      projectsOpen: false,
      archivedOpen: true,
      hasLowerEmptyState: false,
    }),
    { mode: 'expanded-wide', lowerAllCollapsed: false, hasAnyLowerSection: true },
  );

  // Bot section collapsed -> compact header height regardless of lower pane state
  assert.deepEqual(
    resolveSidebarBotsPaneMode({
      botsListOpen: false,
      hasBots: true,
      hasFreeSpaceSection: true,
      hasProjectsSection: true,
      hasArchivedSection: false,
      freeSpaceOpen: false,
      projectsOpen: false,
      archivedOpen: false,
      hasLowerEmptyState: false,
    }),
    { mode: 'collapsed', lowerAllCollapsed: true, hasAnyLowerSection: true },
  );
});

test('sidebar section collapse localStorage helpers persist cleanly and resist corrupted/throwing storage', () => {
  assert.equal(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, 'keel.sidebar.freeSpaceCollapsed.v1');
  assert.equal(SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY, 'keel.sidebar.projectsSectionCollapsed.v1');
  assert.equal(SIDEBAR_BOTS_SECTION_COLLAPSED_KEY, 'keel.sidebar.botsSectionCollapsed.v1');
  assert.equal(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, 'keel.sidebar.collapsedBotChats.v1');

  const backing = new Map();
  const mockStorage = {
    getItem: (k) => (backing.has(k) ? backing.get(k) : null),
    setItem: (k, v) => {
      backing.set(k, String(v));
    },
  };

  assert.equal(readStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, mockStorage), false);
  writeStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, true, mockStorage);
  writeStoredBooleanFlag(SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY, true, mockStorage);
  assert.equal(readStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, mockStorage), true);
  assert.equal(readStoredBooleanFlag(SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY, mockStorage), true);

  writeStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, false, mockStorage);
  assert.equal(readStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, mockStorage), false);

  // Corrupted or non-plain-object JSON in boolean map must safely degrade
  backing.set(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, '[true,false]');
  assert.deepEqual(readStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, mockStorage), {});
  backing.set(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, '{"bot-1":true,"bad":"yes","bot-2":false}');
  assert.deepEqual(readStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, mockStorage), {
    'bot-1': true,
    'bot-2': false,
  });
  writeStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, { 'bot-1': false }, mockStorage);
  assert.deepEqual(readStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, mockStorage), {
    'bot-1': false,
  });

  // Throwing / unavailable storage must never throw
  const brokenStorage = {
    getItem: () => {
      throw new Error('SecurityError');
    },
    setItem: () => {
      throw new Error('QuotaExceededError');
    },
  };
  assert.equal(readStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, brokenStorage), false);
  assert.doesNotThrow(() =>
    writeStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, true, brokenStorage),
  );
  assert.deepEqual(readStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, brokenStorage), {});
  assert.doesNotThrow(() =>
    writeStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, { a: true }, brokenStorage),
  );
});

test('computeSidebarStatusCounts guarantees zero duplicate counting across all/running/attention including waiting_reply & archived threads', () => {
  const devLead = makeBot(1, { id: 'bot-dev-lead', name: '研发调度官', handle: '@dev-lead' });
  const bots = [devLead];
  const handleKeys = buildRegisteredBotHandleKeys(bots);

  const devHome = makeThread(devLead.threadId, '研发调度官 主聊天', 'chat', {
    threadSource: 'bot',
    delegatedAgentHandle: '@dev-lead',
  });
  const devRepoRunning = makeThread('sub-repo-run', '并行任务 A', 'running', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@dev-lead',
    delegatedStatus: 'running',
  });
  const devRepoWaiting = makeThread('sub-repo-wait', '待拍板任务 B', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@dev-lead',
    delegatedStatus: 'waiting_reply',
  });
  const devArchivedSub = makeThread('sub-repo-arch', '已归档子任务', 'running', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@dev-lead',
    delegatedStatus: 'running',
  });
  const anonRepoWait = makeThread('sub-anon-wait', '临时审查', 'chat', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@unregistered',
    delegatedStatus: 'waiting_reply',
  });
  const freeChat = makeThread('free-1', '自由讨论', 'running', { repo: 'global' });

  const allThreads = [
    devHome,
    devRepoRunning,
    devRepoWaiting,
    devArchivedSub,
    anonRepoWait,
    freeChat,
  ];
  const visibleProjects = allThreads.filter((p) => isVisibleSidebarThread(p, handleKeys));
  const grouped = groupSidebarBotThreads({ bots, visibleProjects });

  const counts = computeSidebarStatusCounts({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    globalChats: visibleProjects.filter((p) => p.repo === 'global'),
    visibleProjects,
    repoIds: new Set(['keel']),
    allBotThreadIds: grouped.allBotThreadIds,
    isVisible: (p) => isVisibleSidebarThread(p, handleKeys),
    isArchived: (id) => id === devArchivedSub.id,
    isSessionRunning: (p) =>
      p.projectState === 'running' ||
      (p.threadSource === 'subagent' && p.delegatedStatus === 'running'),
    isSessionAttention: (p) =>
      p.projectState === 'decision' ||
      (p.threadSource === 'subagent' && p.delegatedStatus === 'waiting_reply'),
  });

  // Active non-archived sidebar pool: devHome(idle), anonRepoWait(att), freeChat(run)
  // (Bot-owned ephemeral subagents are stripped from left sidebar Bot subtree and live in RightStage)
  assert.deepEqual(counts, { all: 3, running: 1, attention: 1 });
});

test('structural invariants: no MAX_INLINE_BOTS cap, dual-pane flex scroll, collapsible lower sections & safe subagent click', () => {
  const sidebarSrc = fs.readFileSync(new URL('../src/components/Sidebar.tsx', import.meta.url), 'utf8');
  assert.equal(
    sidebarSrc.includes('MAX_INLINE_BOTS'),
    false,
    'Sidebar.tsx must not reintroduce MAX_INLINE_BOTS truncation cap',
  );
  assert.equal(
    sidebarSrc.includes('filteredBotEntries.slice('),
    false,
    'Sidebar.tsx must render all filteredBotEntries without slicing',
  );
  assert.ok(
    sidebarSrc.includes('SIDEBAR_FREE_SPACE_COLLAPSED_KEY') &&
      sidebarSrc.includes('SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY'),
    'Sidebar.tsx must persist collapse state for 自由空间 and 项目 via localStorage keys',
  );
  assert.match(
    sidebarSrc,
    /runningBotIds:\s*gatedEffectiveRunningBotIds/,
    'Sidebar.tsx must pass effectiveRunningBotIds into filterBotEntriesByStatus when running filter is active',
  );
  assert.match(
    sidebarSrc,
    /if\s*\(isExtraDelegated\)\s*\{\s*onSwitchProject\(bt\.id,\s*bt\.repo\);/s,
    'Sidebar.tsx must open delegated Bot subagent sessions via onSwitchProject without mutating threadSource',
  );
  assert.match(
    sidebarSrc,
    /prevBootstrapSeqRef\.current\s*!==\s*bootstrapSeq[\s\S]*?if\s*\(mainView\s*!==\s*'chat'\)\s*return;[\s\S]*?threadFlags\[activeProjId\]\?\.archived[\s\S]*?\},\s*\[activeProjId,\s*mainView,\s*bootstrapSeq\]\);/,
    'Sidebar.tsx auto-expand effect must gate on atomic bootstrapSeq before mainView, skip archived threads, and depend only on [activeProjId, mainView, bootstrapSeq]',
  );
  assert.match(
    sidebarSrc,
    /trimmed\s*!==\s*p\.slug\s*&&\s*trimmed\s*!==\s*initial/,
    'Sidebar.tsx commitRename must not commit unchanged technical-slug display titles on blur',
  );

  const appSrc = fs.readFileSync(new URL('../src/App.tsx', import.meta.url), 'utf8');
  assert.match(
    appSrc,
    /setBootstrapSeq\(\(n\)\s*=>\s*n\s*\+\s*1\)/,
    'App.tsx applyBootstrapState must atomically increment bootstrapSeq for race-free sidebar hydration',
  );
  assert.match(
    appSrc,
    /if\s*\(target\.threadSource\s*===\s*'subagent'\)\s*\{\s*return\s+target;\s*\}/s,
    'App.tsx ensureThreadBoundToBot must never overwrite subagent threadSource to bot',
  );
  assert.match(
    appSrc,
    /p\.id\s*!==\s*threadId\s*\|\|\s*p\.projectState\s*!==\s*'running'/,
    'App.tsx acp:turn_finished else branch must converge cancelled running turns back to ready',
  );
  assert.match(
    appSrc,
    /\[proj\?\.id,\s*isActiveProjRunningSubthread,\s*isActiveProjBusy,\s*handleHydratePlanEntries\]/,
    'App.tsx mid-run hydration effect must depend on scalar isActiveProjBusy instead of whole busyThreadIds Set',
  );
  assert.match(
    appSrc,
    /targetThread\?\.threadSource\s*===\s*'subagent'\s*&&\s*!getThreadStream\(targetTid\)/,
    'App.tsx acp:session_update must not clear busyThreadIds while a live stream is still active',
  );

  const sidebarCss = fs.readFileSync(new URL('../src/styles/sidebar-orca.css', import.meta.url), 'utf8');
  assert.match(
    sidebarCss,
    /\.sb-body\s*\{[^}]*display:\s*flex;[^}]*flex-direction:\s*column;[^}]*overflow:\s*hidden;/s,
    '.sb-body must be a constrained flex-column host for dual-pane scrolling',
  );
  assert.match(
    sidebarCss,
    /\.sb-bots-list\s*\{[^}]*overflow-y:\s*auto;[^}]*overscroll-behavior:\s*contain;/s,
    '.sb-bots-list must be independently vertically scrollable with contained overscroll',
  );
  assert.match(
    sidebarCss,
    /\.sb-bots-pane\.mode-collapsed\s*\{[^}]*flex:\s*0\s+1\s+auto;[^}]*min-height:\s*0;[^}]*max-height:\s*max\(/s,
    '.sb-bots-pane.mode-collapsed must cap exit-animation height with flex: 0 1 auto and max-height',
  );
  assert.match(
    sidebarCss,
    /\.sb-bots-pane\.mode-expanded-fill\s*\{[^}]*flex:\s*1\s+1\s+0;[^}]*max-height:\s*none;/s,
    '.sb-bots-pane.mode-expanded-fill must drop max-height and expand via flex: 1 1 0',
  );
  assert.match(
    sidebarCss,
    /\.sb-lower-pane\.all-collapsed\s*\{[^}]*flex:\s*0\s+1\s+auto;[^}]*max-height:\s*46%;/s,
    '.sb-lower-pane.all-collapsed must shrink to compact header height while capping collapse-animation height to avoid squishing Bot pane',
  );
  assert.match(
    sidebarCss,
    /\.sb-scroll\s*\{[^}]*overflow-y:\s*auto;/s,
    '.sb-scroll must keep overflow-y: auto',
  );
  assert.match(
    sidebarCss,
    /\.sb-scroll\s*>\s*\*\s*\{[^}]*flex-shrink:\s*0;/s,
    '.sb-scroll direct children must not shrink and clip CollapseRegion content',
  );
  assert.match(
    sidebarCss,
    /\.sb-mesh-wrap\s*>\s*\*\s*\{[^}]*flex-shrink:\s*0;/s,
    '.sb-mesh-wrap direct children must not shrink inside flex column',
  );
  assert.match(
    sidebarCss,
    /\.sb-bot-item\s*\{[^}]*flex-shrink:\s*0;/s,
    '.sb-bot-item must not shrink vertically',
  );
  assert.match(
    sidebarCss,
    /\.sb-bot-chat-repo\s*\{/,
    '.sb-bot-chat-repo lightweight repo badge style must exist',
  );

  const botsCss = fs.readFileSync(new URL('../src/styles/bots-orca.css', import.meta.url), 'utf8');
  assert.match(
    botsCss,
    /\.bots-rail-list\s*\{[^}]*overflow-y:\s*auto;/s,
    '.bots-rail-list must keep overflow-y: auto',
  );
  assert.match(
    botsCss,
    /\.bots-rail-item\s*\{[^}]*flex-shrink:\s*0;/s,
    '.bots-rail-item must set flex-shrink: 0 to prevent WebKit flex-column button squishing',
  );

  // Item #10 invariants: no dual-color background-clip shimmer, CircleAlert failure semantics,
  // and authoritative busy/stream cleanup on subagent settlement.
  const motionCss = fs.readFileSync(new URL('../src/styles/motion.css', import.meta.url), 'utf8');
  assert.equal(
    motionCss.includes('background-clip: text'),
    false,
    'motion.css must not use background-clip: text gradient shimmer on titles',
  );
  assert.equal(
    motionCss.includes('keel-sweep'),
    false,
    'motion.css must not keep keel-sweep dual-color title sweep animation',
  );
  assert.match(
    motionCss,
    /\.st-run\s*\{[^}]*color:\s*var\(--ink-primary\);/s,
    '.st-run must stay calm high-contrast primary ink',
  );

  assert.match(
    sidebarCss,
    /\.sb-status-icon\.err\s*\{[^}]*color:\s*var\(--danger-ink\);/s,
    '.sb-status-icon.err must use semantic --danger-ink for failed subagents',
  );
  assert.match(
    sidebarSrc,
    /<CircleAlert\b/,
    'Sidebar.tsx must render CircleAlert icon for failed delegated subagents instead of question mark',
  );
  assert.match(
    appSrc,
    /clearThreadStream\(ev\.childThread\.id\);\s*setThreadBusy\(ev\.childThread\.id,\s*false\);/s,
    'App.tsx orchestration:child_update must clear both live stream and busyThreadIds on subagent settlement',
  );

  const streamStoreSrc = fs.readFileSync(new URL('../src/lib/streamStore.ts', import.meta.url), 'utf8');
  assert.match(
    streamStoreSrc,
    /if\s*\(isNew\)\s*\{[^}]*const\s+canStartStream\s*=/s,
    'streamStore.ts must ignore trailing passive status/tool_result events when no live stream exists',
  );
});

test('settled or waiting delegated subagents converge out of running state even with stale runningThreadIds (Item #10)', () => {
  const prdBot = makeBot(1, { id: 'bot-prd', name: '需求评审官', handle: '@prd' });
  const doneSub = makeThread('sub-prd-done', 'prd-keel-connect-ssh', 'ready', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@prd',
    delegatedStatus: 'done',
  });
  const failedSub = makeThread('sub-fix-failed', 'fix-sidebar-bot-scroll', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@prd',
    delegatedStatus: 'failed',
  });
  const cancelledSub = makeThread('sub-cancelled', 'audit-cancelled', 'ready', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@prd',
    delegatedStatus: 'cancelled',
  });
  const waitingSub = makeThread('sub-waiting', 'ask-design', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@prd',
    delegatedStatus: 'waiting_reply',
  });
  const activeFollowUpSub = makeThread('sub-manual-rerun', 'prd-keel-connect-ssh', 'running', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@prd',
    delegatedStatus: 'done',
  });
  const staleRunningIds = new Set([doneSub.id, failedSub.id, cancelledSub.id, waitingSub.id]);

  assert.equal(isSettledDelegatedStatus('done'), true);
  assert.equal(isSettledDelegatedStatus('completed'), true);
  assert.equal(isSettledDelegatedStatus('failed'), true);
  assert.equal(isSettledDelegatedStatus('cancelled'), true);
  assert.equal(isSettledDelegatedStatus('running'), false);

  assert.equal(isSidebarThreadRunning(doneSub, staleRunningIds), false);
  assert.equal(isSidebarThreadRunning(failedSub, staleRunningIds), false);
  assert.equal(isSidebarThreadRunning(cancelledSub, staleRunningIds), false);
  assert.equal(isSidebarThreadRunning(waitingSub, staleRunningIds), false);
  assert.equal(isSidebarThreadRunning(activeFollowUpSub, staleRunningIds), true);

  assert.equal(isSidebarThreadFailed(failedSub), true);
  assert.equal(isSidebarThreadFailed({ ...failedSub, projectState: 'running' }), false);
  assert.equal(isSidebarThreadFailed(waitingSub), false);
  assert.equal(isSidebarThreadWaitingReply(waitingSub), true);
  assert.equal(isSidebarThreadWaitingReply(failedSub), false);

  const runningBots = computeRunningBotIds({
    bots: [prdBot],
    projects: [doneSub, failedSub, cancelledSub, waitingSub],
    runningThreadIds: staleRunningIds,
  });
  assert.equal(
    runningBots.has(prdBot.id),
    false,
    'settled/waiting subagents with stale runningThreadIds must not falsely mark Bot as running',
  );

  // reconcileSettledSubagents fixes stale running flags using parent DelegationCard or settled delegatedStatus
  const staleChildByCard = makeThread('sub-stale-card', 'keel-visual-taste', 'running', {
    repo: 'keel',
    parentThreadId: 'chief-home',
    threadSource: 'subagent',
    delegatedStatus: 'running',
  });
  const staleChildByState = makeThread('sub-stale-state', 'prd-keel-connect-ssh', 'running', {
    repo: 'keel',
    parentThreadId: 'chief-home',
    threadSource: 'subagent',
    delegatedStatus: 'done',
  });
  const parentWithSettledCard = makeThread('chief-home', '研发主管', 'chat', {
    stream: [
      {
        type: 'delegation_card',
        id: 'card-1',
        childThreadId: staleChildByCard.id,
        slug: staleChildByCard.slug,
        role: '视觉品味审查',
        engine: 'AGY',
        isolation: 'worktree',
        status: 'done',
        summary: '已完成',
        time: '17:39',
      },
    ],
  });
  const reconciled = reconcileSettledSubagents([
    parentWithSettledCard,
    staleChildByCard,
    staleChildByState,
  ]);
  assert.equal(reconciled[1].delegatedStatus, 'done');
  assert.equal(reconciled[1].projectState, 'ready');
  assert.equal(reconciled[2].delegatedStatus, 'done');
  assert.equal(reconciled[2].projectState, 'ready');

  // Already-settled array keeps exact reference (zero churn)
  assert.equal(reconcileSettledSubagents(reconciled), reconciled);
});

test('resolveSidebarThreadDisplayTitle prefers readable delegatedRole over technical ASCII slug without repeating owner Bot (Item #10)', () => {
  const devLead = makeBot(1, { id: 'bot-dev-lead', name: '研发调度官', handle: '@dev-lead' });

  assert.equal(isTechnicalThreadSlug('fix-ci-speedup-stability'), true);
  assert.equal(isTechnicalThreadSlug('sub-a1b2c3'), true);
  assert.equal(isTechnicalThreadSlug('修复侧栏滚动'), false);

  // Technical ASCII slug + readable Chinese delegatedRole -> displays role
  assert.equal(
    resolveSidebarThreadDisplayTitle(
      makeThread('sub-1', 'fix-ci-speedup-stability', 'running', {
        threadSource: 'subagent',
        delegatedRole: 'CI 提速与稳定性修复',
        delegatedAgentHandle: '@dev-lead',
      }),
      devLead,
    ),
    'CI 提速与稳定性修复',
  );

  // Technical slug where delegatedRole repeats owner Bot name/handle -> falls back to slug (avoid repeating Bot name)
  assert.equal(
    resolveSidebarThreadDisplayTitle(
      makeThread('sub-2', 'fix-sidebar-bot-scroll', 'decision', {
        threadSource: 'subagent',
        delegatedRole: '研发调度官',
        delegatedAgentHandle: '@dev-lead',
      }),
      devLead,
    ),
    'fix-sidebar-bot-scroll',
  );
  assert.equal(
    resolveSidebarThreadDisplayTitle(
      makeThread('sub-3', 'fix-sidebar-bot-scroll', 'decision', {
        threadSource: 'subagent',
        delegatedRole: '@dev-lead',
        delegatedAgentHandle: '@dev-lead',
      }),
      devLead,
    ),
    'fix-sidebar-bot-scroll',
  );

  // Explicit user rename or AI summary always wins over delegatedRole
  assert.equal(
    resolveSidebarThreadDisplayTitle(
      makeThread('sub-4', 'fix-ci-speedup-stability', 'ready', {
        threadSource: 'subagent',
        titleSource: 'user',
        delegatedRole: '独立开发',
      }),
      devLead,
    ),
    'fix-ci-speedup-stability',
  );

  // Already human-readable slug stays intact
  assert.equal(
    resolveSidebarThreadDisplayTitle(
      makeThread('sub-5', '修复侧栏滚动', 'ready', {
        threadSource: 'subagent',
        delegatedRole: '独立开发',
      }),
      devLead,
    ),
    '修复侧栏滚动',
  );

  // Non-subagent threads keep their exact slug
  assert.equal(
    resolveSidebarThreadDisplayTitle(
      makeThread('chat-1', 'keel-connect-ssh', 'chat', {
        threadSource: 'user',
        delegatedRole: '不应生效',
      }),
    ),
    'keel-connect-ssh',
  );
});

test('attention filter & badge strictly exclude failed/timed-out threads while keeping pending approvals, questions, and waiting_reply', () => {
  const devLead = makeBot(1, { id: 'bot-dev-lead', name: '研发调度官', handle: '@dev-lead' });
  const prd = makeBot(2, { id: 'bot-prd', name: '需求评审官', handle: '@prd' });
  const bots = [devLead, prd];
  const handleKeys = buildRegisteredBotHandleKeys(bots);

  const devHome = makeThread(devLead.threadId, '研发调度官 主聊天', 'chat', {
    threadSource: 'bot',
    delegatedAgentHandle: '@dev-lead',
  });
  const prdHome = makeThread(prd.threadId, '需求评审官 主聊天', 'chat', {
    threadSource: 'bot',
    delegatedAgentHandle: '@prd',
  });

  // Exact reproduction of the 3 legacy 600s-timed-out threads in SQLite (`delegatedStatus: 'failed'` + stale `projectState: 'decision'`)
  const legacyTimedOutSub1 = makeThread('sub-ci-timeout', 'fix-ci-speedup-stability', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedStatus: 'failed',
    testsLabel: '需关注',
  });
  const legacyTimedOutSub2 = makeThread('sub-ssh-timeout', 'keel-connect-ssh', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedStatus: 'error',
    testsLabel: '执行失败',
  });
  const botOwnedFailedSub = makeThread('sub-dev-failed', 'fix-artifact-preview', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@dev-lead',
    delegatedStatus: 'failed',
    testsLabel: '需关注',
  });
  // Legacy failed handoff thread without any pending decision/question
  const legacyFailedHandoff = makeThread('handoff-failed', 'handoff-timeout', 'decision', {
    repo: 'keel',
    threadSource: 'handoff',
    testsLabel: '需关注',
  });
  // Regular user chat that failed/timed out (tracked via turnErrorByThread -> failedThreadIds)
  const erroredUserChat = makeThread('chat-errored', '主线超时对话', 'ready', {
    repo: 'keel',
  });
  // Normal completed chat that is merely unread (no pending user action)
  const completedChat = makeThread('chat-completed', '已完成对话', 'ready', {
    repo: 'global',
  });

  // Actionable threads that MUST appear in「待处理」:
  // 1. Thread with pending permission approval (surfaced via decisionThreadIds)
  const pendingApprovalChat = makeThread('chat-perm', '权限审批对话', 'running', {
    repo: 'keel',
  });
  // 2. Thread with blocking ask_user_questions / structured QA (surfaced via decisionThreadIds)
  const pendingQaChat = makeThread('chat-qa', '阻塞提问对话', 'chat', {
    repo: 'global',
  });
  // 3. Delegated subagent blocked in waiting_reply (`ask_parent`)
  const waitingSub = makeThread('sub-waiting-reply', 'prd-confirm-api', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedAgentHandle: '@prd',
    delegatedStatus: 'waiting_reply',
    parentThreadId: prdHome.id,
  });
  // 4. Thread with an unresolved product_decision card in its stream
  const unresolvedDecisionChat = makeThread('chat-decision', '架构拍板', 'decision', {
    repo: 'keel',
    stream: [
      {
        type: 'product_decision',
        id: 'dec-1',
        title: '选择存储方案',
        options: [{ label: 'SQLite' }, { label: 'Postgres' }],
      },
    ],
  });
  // 5. Failed parent thread that ALSO has an active waiting_reply child MUST still surface in attention
  const failedParentWithWaitingChild = makeThread('sub-failed-parent', 'failed-parent', 'ready', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedStatus: 'failed',
  });

  const decisionThreadIds = new Set([pendingApprovalChat.id, pendingQaChat.id]);
  const failedThreadIds = new Set([erroredUserChat.id]);
  const childStatsByParent = {
    [prdHome.id]: { total: 1, active: 0, waiting: 1 },
    [failedParentWithWaitingChild.id]: { total: 1, active: 0, waiting: 1 },
  };
  const attentionOpts = { decisionThreadIds, childStatsByParent, failedThreadIds };

  // Failed/timed-out threads remain clearly flagged as failed (for「全部」view error icon)...
  assert.equal(isSidebarThreadFailed(legacyTimedOutSub1, failedThreadIds), true);
  assert.equal(isSidebarThreadFailed(legacyTimedOutSub2, failedThreadIds), true);
  assert.equal(isSidebarThreadFailed(botOwnedFailedSub, failedThreadIds), true);
  assert.equal(isSidebarThreadFailed(legacyFailedHandoff, failedThreadIds), true);
  assert.equal(isSidebarThreadFailed(erroredUserChat, failedThreadIds), true);

  // ...but are strictly EXCLUDED from「待处理」(`isSidebarThreadAttention`)!
  assert.equal(isSidebarThreadAttention(legacyTimedOutSub1, attentionOpts), false);
  assert.equal(isSidebarThreadAttention(legacyTimedOutSub2, attentionOpts), false);
  assert.equal(isSidebarThreadAttention(botOwnedFailedSub, attentionOpts), false);
  assert.equal(isSidebarThreadAttention(legacyFailedHandoff, attentionOpts), false);
  assert.equal(isSidebarThreadAttention(erroredUserChat, attentionOpts), false);
  assert.equal(isSidebarThreadAttention(completedChat, attentionOpts), false);
  assert.equal(isSidebarThreadAttention(devHome, attentionOpts), false);

  // Actionable threads (permission approval, blocking QA, waiting_reply, unresolved decision, waiting child) ARE included!
  assert.equal(isSidebarThreadAttention(pendingApprovalChat, attentionOpts), true);
  assert.equal(isSidebarThreadAttention(pendingQaChat, attentionOpts), true);
  assert.equal(isSidebarThreadAttention(waitingSub, attentionOpts), true);
  assert.equal(isSidebarThreadAttention(prdHome, attentionOpts), true);
  assert.equal(isSidebarThreadAttention(unresolvedDecisionChat, attentionOpts), true);
  assert.equal(isSidebarThreadAttention(failedParentWithWaitingChild, attentionOpts), true);

  // Verify reconcileSettledSubagents settles failed subagents to `ready` (never `decision`)
  const staleRunningFailed = makeThread('sub-stale-fail', 'stale-fail', 'running', {
    repo: 'keel',
    parentThreadId: devHome.id,
    threadSource: 'subagent',
    delegatedStatus: 'failed',
  });
  const staleRunningCardFailed = makeThread('sub-stale-card-fail', 'stale-card-fail', 'running', {
    repo: 'keel',
    parentThreadId: devHome.id,
    threadSource: 'subagent',
    delegatedStatus: 'running',
  });
  const parentWithFailedCard = makeThread(devHome.id, devHome.slug, 'chat', {
    stream: [
      {
        type: 'delegation_card',
        id: 'card-fail-1',
        childThreadId: staleRunningCardFailed.id,
        slug: staleRunningCardFailed.slug,
        role: '审查',
        engine: 'AGY',
        isolation: 'worktree',
        status: 'failed',
        summary: '超时失败',
        time: '09:46',
      },
    ],
  });
  const reconciledFailed = reconcileSettledSubagents([
    parentWithFailedCard,
    staleRunningFailed,
    staleRunningCardFailed,
  ]);
  assert.equal(reconciledFailed[1].projectState, 'ready');
  assert.equal(reconciledFailed[1].delegatedStatus, 'failed');
  assert.equal(isSidebarThreadFailed(reconciledFailed[1]), true);
  assert.equal(isSidebarThreadAttention(reconciledFailed[1]), false);
  assert.equal(reconciledFailed[2].projectState, 'ready');
  assert.equal(reconciledFailed[2].delegatedStatus, 'failed');
  assert.equal(isSidebarThreadFailed(reconciledFailed[2]), true);
  assert.equal(isSidebarThreadAttention(reconciledFailed[2]), false);

  // Pending-decision BotTodo surfaces owning Bot/thread in「待处理」without ever re-mixing failed/timeout threads (#12 red line)
  const chief = makeBot({
    id: 'bot-chief',
    name: '研发主管',
    handle: '@chief',
    threadId: 'bot-home-chief',
  });
  const chiefHome = makeThread('bot-home-chief', '研发主管 (@chief)', 'chat', { repo: 'global' });
  const chiefFailedSub = makeThread('sub-chief-timeout', 'timeout-worker', 'decision', {
    repo: 'keel',
    parentThreadId: chiefHome.id,
    threadSource: 'subagent',
    delegatedAgentHandle: '@chief',
    delegatedStatus: 'failed',
  });
  const todoDecisionThreadIds = new Set([chiefHome.id]);
  const todoDecisionBotIds = new Set([chief.id]);
  const todoAttentionOpts = {
    decisionThreadIds: todoDecisionThreadIds,
    failedThreadIds,
  };
  assert.equal(isSidebarThreadAttention(chiefHome, todoAttentionOpts), true);
  assert.equal(isSidebarThreadAttention(chiefFailedSub, todoAttentionOpts), false);

  const chiefBots = [chief, devLead];
  const chiefThreads = [chiefHome, chiefFailedSub, devHome, botOwnedFailedSub];
  const chiefHandleKeys = buildRegisteredBotHandleKeys(chiefBots);
  const chiefVisible = chiefThreads.filter((p) => isVisibleSidebarThread(p, chiefHandleKeys));
  const chiefGrouped = groupSidebarBotThreads({ bots: chiefBots, visibleProjects: chiefVisible });
  const chiefAttentionEntries = buildSidebarBotEntries({
    bots: chiefBots,
    botHomeThreadById: chiefGrouped.botHomeThreadById,
    botExtraThreadsById: chiefGrouped.botExtraThreadsById,
    normalizedQuery: '',
    statusFilter: 'attention',
    isArchived: () => false,
    matchesStatusFilter: (p) => isSidebarThreadAttention(p, todoAttentionOpts),
    matchesThreadQuery: () => true,
    resolveEngineName: (engine) => String(engine),
    decisionThreadIds: todoDecisionThreadIds,
    decisionBotIds: todoDecisionBotIds,
  });
  assert.deepEqual(
    chiefAttentionEntries.map((e) => e.bot.id),
    [chief.id],
  );
  assert.equal(chiefAttentionEntries[0].showHomeRow, false);
  assert.deepEqual(chiefAttentionEntries[0].extraThreads, []);

  // Even when a Bot's homeThread is not yet hydrated in projects, decisionBotIds still surfaces its Bot row under「待处理」
  const unhydratedHomeEntries = buildSidebarBotEntries({
    bots: [chief, devLead],
    botHomeThreadById: new Map(),
    botExtraThreadsById: new Map([
      [chief.id, [chiefFailedSub]],
      [devLead.id, [botOwnedFailedSub]],
    ]),
    normalizedQuery: '',
    statusFilter: 'attention',
    isArchived: () => false,
    matchesStatusFilter: (p) => isSidebarThreadAttention(p, todoAttentionOpts),
    matchesThreadQuery: () => true,
    resolveEngineName: (engine) => String(engine),
    decisionThreadIds: todoDecisionThreadIds,
    decisionBotIds: todoDecisionBotIds,
  });
  assert.deepEqual(
    unhydratedHomeEntries.map((e) => e.bot.id),
    [chief.id],
  );
  assert.equal(unhydratedHomeEntries[0].showHomeRow, false);
  assert.deepEqual(unhydratedHomeEntries[0].extraThreads, []);

  // Parity check: computeSidebarStatusCounts tallies unhydrated Bot home thread with pending decision 1:1
  // with buildSidebarBotEntries, while still excluding all failed subagents (#12).
  const unhydratedCounts = computeSidebarStatusCounts({
    bots: [chief, devLead],
    botHomeThreadById: new Map(),
    botExtraThreadsById: new Map([
      [chief.id, [chiefFailedSub]],
      [devLead.id, [botOwnedFailedSub]],
    ]),
    globalChats: [],
    visibleProjects: [chiefFailedSub, botOwnedFailedSub],
    repoIds: new Set(['keel']),
    allBotThreadIds: new Set([chiefFailedSub.id, botOwnedFailedSub.id]),
    isVisible: () => true,
    isArchived: () => false,
    isSessionRunning: () => false,
    isSessionAttention: (p) => isSidebarThreadAttention(p, todoAttentionOpts),
    decisionThreadIds: todoDecisionThreadIds,
    decisionBotIds: todoDecisionBotIds,
  });
  assert.equal(unhydratedCounts.attention, 1);

  // Verify sidebar counts and Bot attention filtering exclude all failed threads
  const allThreads = [
    devHome,
    prdHome,
    legacyTimedOutSub1,
    legacyTimedOutSub2,
    botOwnedFailedSub,
    legacyFailedHandoff,
    erroredUserChat,
    completedChat,
    pendingApprovalChat,
    pendingQaChat,
    waitingSub,
    unresolvedDecisionChat,
  ];
  const visibleProjects = allThreads.filter((p) => isVisibleSidebarThread(p, handleKeys));
  const grouped = groupSidebarBotThreads({ bots, visibleProjects });

  const counts = computeSidebarStatusCounts({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    globalChats: visibleProjects.filter((p) => p.repo === 'global'),
    visibleProjects,
    repoIds: new Set(['keel']),
    allBotThreadIds: grouped.allBotThreadIds,
    isVisible: (p) => isVisibleSidebarThread(p, handleKeys),
    isArchived: () => false,
    isSessionRunning: (p) => isSidebarThreadRunning(p, undefined, childStatsByParent),
    isSessionAttention: (p) => isSidebarThreadAttention(p, attentionOpts),
  });
  // Actionable sidebar threads in pool: prdHome(waitingChild), pendingApprovalChat, pendingQaChat, unresolvedDecisionChat = 4
  // (Bot-owned subagents waitingSub & botOwnedFailedSub are stripped from left sidebar Bot subtree and live in RightStage)
  // Excluded failed/normal threads: devHome, legacyTimedOutSub1, legacyTimedOutSub2, legacyFailedHandoff, erroredUserChat, completedChat = 6
  assert.deepEqual(counts, { all: 10, running: 1, attention: 4 });

  // Under `attention` filter, @dev-lead (who only owns a failed subagent) MUST NOT appear,
  // while @prd (home waiting on child) DOES appear without rendering redundant `主聊天` sub-row.
  const attentionBotEntries = buildSidebarBotEntries({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    normalizedQuery: '',
    statusFilter: 'attention',
    isArchived: () => false,
    matchesStatusFilter: (p) => isSidebarThreadAttention(p, attentionOpts),
    matchesThreadQuery: () => true,
    resolveEngineName: (engine) => String(engine),
  });
  assert.deepEqual(
    attentionBotEntries.map((e) => e.bot.id),
    [prd.id],
  );
  assert.equal(attentionBotEntries[0].showHomeRow, false);
  assert.deepEqual(attentionBotEntries[0].extraThreads, []);

  // Structural invariants: Sidebar.tsx and App.tsx wire the unified attention predicate cleanly
  const sidebarSrc = fs.readFileSync(new URL('../src/components/Sidebar.tsx', import.meta.url), 'utf8');
  assert.match(
    sidebarSrc,
    /const isSessionDecision = \(p: ProjectRun\) =>\s*isSidebarThreadAttention\(p,/,
    'Sidebar.tsx must delegate decision/attention filtering to isSidebarThreadAttention',
  );
  assert.equal(
    /isSessionAttention\s*=\s*\(p:\s*ProjectRun\)\s*=>[\s\S]{0,120}isSessionFailed\(p\)/.test(sidebarSrc),
    false,
    'Sidebar.tsx isSessionAttention must never include isSessionFailed(p)',
  );

  const appSrc = fs.readFileSync(new URL('../src/App.tsx', import.meta.url), 'utf8');
  assert.match(
    appSrc,
    /const isFailedThread = isSidebarThreadFailed\(p,\s*turnErrorThreadIds\);/,
    'App.tsx decisionSessions must exclude failed/timed-out threads from projectState === decision fallback',
  );
  assert.match(
    appSrc,
    /failedThreadIds=\{turnErrorThreadIds\}/,
    'App.tsx must pass failedThreadIds={turnErrorThreadIds} to Sidebar',
  );

  // Historical `projectState: 'decision'` cleanup & O(1) precomputed unresolvedDecisionThreadIds checks
  const legacyCancelledSub = makeThread('sub-cancelled-stale', 'cancelled-stale', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedStatus: 'cancelled',
  });
  const legacyDoneSub = makeThread('sub-done-stale', 'done-stale', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedStatus: 'done',
  });
  const settledSubWithPendingQ = makeThread('sub-failed-with-q', 'failed-with-q', 'decision', {
    repo: 'keel',
    threadSource: 'subagent',
    delegatedStatus: 'failed',
    pendingQuestion: {
      id: 'q-keep',
      fromSlug: 'failed-with-q',
      question: '需要确认吗？',
      options: ['继续'],
      createdAt: '2026-12-17T00:00:00Z',
    },
  });
  const settledSubWithUnresolvedDec = makeThread(
    'sub-failed-with-dec',
    'failed-with-dec',
    'decision',
    {
      repo: 'keel',
      threadSource: 'subagent',
      delegatedStatus: 'failed',
      stream: [
        {
          type: 'product_decision',
          id: 'dec-keep',
          title: '待拍板',
          options: [{ label: 'A' }],
        },
      ],
    },
  );

  // Settled cancelled/done subagents with stale `projectState: 'decision'` must NOT enter「待处理」
  assert.equal(isSidebarThreadAttention(legacyCancelledSub, attentionOpts), false);
  assert.equal(isSidebarThreadAttention(legacyDoneSub, attentionOpts), false);
  // Threads carrying explicit pendingQuestion or unresolved product_decision MUST stay in「待处理」
  assert.equal(isSidebarThreadAttention(settledSubWithPendingQ, attentionOpts), true);
  assert.equal(isSidebarThreadAttention(settledSubWithUnresolvedDec, attentionOpts), true);

  // O(1) unresolvedDecisionThreadIds fast-path matches fallback identically without scanning stream
  const precomputedUnresolvedIds = new Set([
    unresolvedDecisionChat.id,
    settledSubWithUnresolvedDec.id,
  ]);
  const fastOpts = { ...attentionOpts, unresolvedDecisionThreadIds: precomputedUnresolvedIds };
  assert.equal(isSidebarThreadAttention(unresolvedDecisionChat, fastOpts), true);
  assert.equal(isSidebarThreadAttention(settledSubWithUnresolvedDec, fastOpts), true);
  assert.equal(isSidebarThreadAttention(legacyTimedOutSub1, fastOpts), false);
  assert.equal(isSidebarThreadAttention(legacyFailedHandoff, fastOpts), false);

  // reconcileSettledSubagents cleans legacy `projectState: 'decision'` on settled subagents and
  // failed handoffs while preserving pendingQuestion / unresolved product_decision / waiting_reply
  const cleaned = reconcileSettledSubagents([
    legacyTimedOutSub1,
    legacyCancelledSub,
    legacyDoneSub,
    legacyFailedHandoff,
    waitingSub,
    settledSubWithPendingQ,
    settledSubWithUnresolvedDec,
  ]);
  assert.equal(cleaned[0].projectState, 'ready');
  assert.equal(cleaned[0].testsLabel, '执行失败');
  assert.equal(isSidebarThreadFailed(cleaned[0]), true);
  assert.equal(isSidebarThreadAttention(cleaned[0]), false);
  assert.equal(cleaned[1].projectState, 'ready');
  assert.equal(cleaned[2].projectState, 'ready');
  assert.equal(cleaned[3].projectState, 'ready');
  assert.equal(cleaned[3].testsLabel, '执行失败');
  assert.equal(isSidebarThreadFailed(cleaned[3]), true);
  assert.equal(isSidebarThreadAttention(cleaned[3]), false);
  assert.equal(cleaned[4].projectState, 'decision');
  assert.equal(cleaned[5].projectState, 'decision');
  assert.equal(cleaned[6].projectState, 'decision');

  // Re-running reconcileSettledSubagents on already-clean input returns the exact same array reference
  assert.strictEqual(reconcileSettledSubagents(cleaned), cleaned);

  // Performance invariants: Sidebar gates runningThreadIds strictly to `running` tab and precomputes unresolvedDecisionThreadIds
  assert.match(
    sidebarSrc,
    /const gatedRunningThreadIds = isRunningStatusFiltered \? runningThreadIds : undefined;/,
    'Sidebar.tsx must gate runningThreadIds behind isRunningStatusFiltered so attention tab avoids streaming recomputations',
  );
  assert.match(
    sidebarSrc,
    /const unresolvedDecisionThreadIds = useMemo\(/,
    'Sidebar.tsx must precompute unresolvedDecisionThreadIds in useMemo to avoid per-row stream scans',
  );
  assert.match(
    sidebarSrc,
    /const attentionOptions = useMemo\(/,
    'Sidebar.tsx must memoize attentionOptions to avoid per-row object allocations',
  );
});

test('zero-bot sidebar empty state, status counts, and UI invariants without native @keel', () => {
  const bots = [];
  const globalChat = makeThread('global-1', '自由对话', 'chat', { repo: 'global' });
  const repoChat = makeThread('repo-1', '主线开发', 'running', { repo: 'keel' });
  const grouped = groupSidebarBotThreads({
    bots,
    visibleProjects: [globalChat, repoChat],
  });
  assert.equal(grouped.allBotThreadIds.size, 0);
  assert.equal(grouped.botHomeThreadById.size, 0);

  const runningBots = computeRunningBotIds({
    bots,
    projects: [globalChat, repoChat],
    runningThreadIds: new Set(['repo-1']),
  });
  assert.equal(runningBots.size, 0);

  const entries = buildSidebarBotEntries({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    normalizedQuery: '',
    statusFilter: 'all',
    isArchived: () => false,
    matchesThreadQuery: () => true,
    matchesStatusFilter: () => true,
    resolveEngineName: (engine) => String(engine),
  });
  assert.equal(entries.length, 0);

  const counts = computeSidebarStatusCounts({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    globalChats: [globalChat],
    visibleProjects: [globalChat, repoChat],
    repoIds: new Set(['keel']),
    allBotThreadIds: grouped.allBotThreadIds,
    isVisible: () => true,
    isArchived: () => false,
    isSessionRunning: (p) => p.projectState === 'running',
    isSessionAttention: () => false,
  });
  assert.deepEqual(counts, { all: 2, running: 1, attention: 0 });

  assert.equal(
    resolveSidebarBotHeaderCount({
      hasQuery: false,
      statusFilter: 'all',
      visibleCount: 0,
      totalCount: 0,
      hasAuthoritativeList: true,
      fallbackOnlineCount: 3,
    }),
    0,
    'Authoritative empty bot list must display 0 (no badge) even if fallbackOnlineCount is stale',
  );

  const paneMode = resolveSidebarBotsPaneMode({
    botsListOpen: true,
    hasBots: false,
    hasFreeSpaceSection: true,
    hasProjectsSection: true,
    hasArchivedSection: false,
    freeSpaceOpen: true,
    projectsOpen: true,
    archivedOpen: false,
    hasLowerEmptyState: false,
  });
  assert.equal(paneMode.mode, 'collapsed');

  const sidebarSrc = fs.readFileSync(new URL('../src/components/Sidebar.tsx', import.meta.url), 'utf8');
  const sidebarCss = fs.readFileSync(new URL('../src/styles/sidebar-orca.css', import.meta.url), 'utf8');
  assert.ok(
    sidebarSrc.includes('always-visible') && sidebarSrc.includes('创建主管或专职 Bot…'),
    'Sidebar.tsx must keep the + button always-visible and render the zero-bot empty CTA',
  );
  assert.ok(
    sidebarCss.includes('.sb-nav-actions.always-visible'),
    'sidebar-orca.css must style .sb-nav-actions.always-visible for zero-bot state',
  );
  assert.equal(
    sidebarSrc.includes('isNativeMascotBot') || sidebarSrc.includes('KeelMascotSvg'),
    false,
    'Sidebar.tsx must not reference removed native mascot symbols',
  );
});

test('resolveStartupActiveThread gracefully falls back from archived legacy @keel threads', () => {
  const archivedKeel = makeThread('bot-chat-keel-old', 'Keel (@keel)', 'chat', { repo: 'global' });
  const regularThread = makeThread('thread-normal-1', '普通开发会话', 'chat', { repo: 'keel' });
  const chiefHome = makeThread('bot-chat-chief', '研发主管 (@chief)', 'chat', {
    repo: 'global',
    threadSource: 'bot',
    delegatedAgentHandle: '@chief',
  });
  const hiddenSub = makeThread('sub-1', '子任务', 'chat', {
    repo: 'keel',
    threadSource: 'subagent',
  });
  const swarmThread = makeThread('t::swarm::1', 'swarm', 'chat', { repo: 'keel' });
  const sideThread = makeThread('side:1', 'side', 'chat', { repo: 'keel' });

  const chiefBot = makeBot(1, {
    id: 'bot-chief',
    name: '研发主管',
    handle: '@chief',
    threadId: 'bot-chat-chief',
    isSupervisor: true,
  });

  // 1. Unarchived primary candidate stays selected directly
  assert.equal(
    resolveStartupActiveThread({
      projects: [regularThread, chiefHome],
      threadFlags: {},
      bots: [chiefBot],
    })?.id,
    'thread-normal-1',
  );

  // 2. Archived primary candidate (@keel) prefers unarchived default supervisor home chat
  assert.equal(
    resolveStartupActiveThread({
      projects: [archivedKeel, regularThread, chiefHome],
      threadFlags: { 'bot-chat-keel-old': { archived: true } },
      bots: [chiefBot],
    })?.id,
    'bot-chat-chief',
  );

  // 3. If supervisor home chat is also archived or absent, fall back to first unarchived regular thread
  assert.equal(
    resolveStartupActiveThread({
      projects: [archivedKeel, hiddenSub, swarmThread, sideThread, regularThread, chiefHome],
      threadFlags: {
        'bot-chat-keel-old': { archived: true },
        'bot-chat-chief': { archived: true },
      },
      bots: [chiefBot],
    })?.id,
    'thread-normal-1',
  );

  // 4. If no supervisor exists and first candidate is archived, pick first unarchived regular thread
  assert.equal(
    resolveStartupActiveThread({
      projects: [archivedKeel, regularThread],
      threadFlags: { 'bot-chat-keel-old': { archived: true } },
      bots: [],
    })?.id,
    'thread-normal-1',
  );

  // 5. All threads archived or only internal threads -> returns null (App falls back to draft-welcome)
  assert.equal(
    resolveStartupActiveThread({
      projects: [archivedKeel, hiddenSub, swarmThread, sideThread],
      threadFlags: { 'bot-chat-keel-old': { archived: true } },
      bots: [],
    }),
    null,
  );

  // 6. Empty projects list -> returns null
  assert.equal(
    resolveStartupActiveThread({
      projects: [],
      threadFlags: {},
      bots: [chiefBot],
    }),
    null,
  );

  // 7. Defensive guard: a Bot marked isNative: true is never selected as fallback supervisor
  const legacyNativeSupervisor = makeBot(9, {
    id: 'keel-native-mascot',
    handle: '@keel',
    threadId: 'bot-chat-chief',
    isNative: true,
    isSupervisor: true,
  });
  assert.equal(
    resolveStartupActiveThread({
      projects: [archivedKeel, regularThread, chiefHome],
      threadFlags: { 'bot-chat-keel-old': { archived: true } },
      bots: [legacyNativeSupervisor],
    })?.id,
    'thread-normal-1',
  );

  // 8. Same-host replay_gap preserves an intentionally opened archived legacy @keel thread
  assert.equal(
    resolveStartupActiveThread({
      projects: [archivedKeel, regularThread, chiefHome],
      threadFlags: { 'bot-chat-keel-old': { archived: true } },
      bots: [chiefBot],
      currentThreadId: 'bot-chat-keel-old',
      preserveCurrentThread: true,
    })?.id,
    'bot-chat-keel-old',
  );

  // 9. preserveCurrentThread falls back cleanly when currentThreadId is draft-welcome or deleted
  assert.equal(
    resolveStartupActiveThread({
      projects: [archivedKeel, regularThread, chiefHome],
      threadFlags: { 'bot-chat-keel-old': { archived: true } },
      bots: [chiefBot],
      currentThreadId: 'draft-welcome',
      preserveCurrentThread: true,
    })?.id,
    'bot-chat-chief',
  );
  assert.equal(
    resolveStartupActiveThread({
      projects: [archivedKeel, regularThread, chiefHome],
      threadFlags: { 'bot-chat-keel-old': { archived: true } },
      bots: [chiefBot],
      currentThreadId: 'deleted-thread-id',
      preserveCurrentThread: true,
    })?.id,
    'bot-chat-chief',
  );

  // Structural invariants across App, SettingsView, UnifiedBotsView, settingsRoutes
  const appSrc = fs.readFileSync(new URL('../src/App.tsx', import.meta.url), 'utf8');
  const settingsSrc = fs.readFileSync(new URL('../src/components/SettingsView.tsx', import.meta.url), 'utf8');
  const settingsRoutesSrc = fs.readFileSync(
    new URL('../src/components/settings/settingsRoutes.ts', import.meta.url),
    'utf8',
  );
  const unifiedBotsSrc = fs.readFileSync(new URL('../src/components/UnifiedBotsView.tsx', import.meta.url), 'utf8');

  assert.equal(
    appSrc.includes('ensureNativeMascotBotFirst') ||
      appSrc.includes('createFallbackNativeBot') ||
      appSrc.includes('mascotIpc'),
    false,
    'App.tsx must not retain native mascot bootstrap or mascotIpc imports',
  );
  assert.ok(
    appSrc.includes('resolveStartupActiveThread'),
    'App.tsx must delegate startup archived-thread fallback to resolveStartupActiveThread',
  );
  assert.ok(
    appSrc.includes('sharedBotsSeqRef') &&
      appSrc.includes('commitSharedBots') &&
      appSrc.includes('patchSharedBots') &&
      appSrc.includes('refreshMeshAndBots({ skipBots: true })'),
    'App.tsx must guard sharedBots commits & point patches with monotonic sequence and host checks',
  );
  assert.equal(
    (appSrc.match(/\bsetSharedBots\(/g) ?? []).length,
    2,
    'All sharedBots writes in App.tsx must funnel exclusively through commitSharedBots and patchSharedBots',
  );
  assert.ok(
    appSrc.includes('preserveCurrentThread: true') &&
      appSrc.includes('targetHostId !== activeHostIdRef.current'),
    'App.tsx replay_gap must preserve active archived threads and ignore stale responses after host switch',
  );
  assert.ok(
    settingsRoutesSrc.includes("case 'keel':") &&
      settingsRoutesSrc.includes("case 'mascot':") &&
      !settingsSrc.includes('KeelMascotSection') &&
      !fs.existsSync(new URL('../src/components/settings/BotSettingsSection.tsx', import.meta.url)),
    'SettingsView must map legacy keel/mascot routes cleanly without KeelMascotSection or redundant BotSettingsSection',
  );
  assert.ok(
    unifiedBotsSrc.includes('onClick={() => openCreateModal()}'),
    'UnifiedBotsView empty CTA must call openCreateModal() so first Bot defaults to supervisor template',
  );
  assert.ok(
    appSrc.includes("if (tab === 'bots' || tab === 'bot')") &&
      appSrc.includes("setMainView('bots')"),
    'App.tsx openSettingsView must redirect legacy bots/bot tabs to UnifiedBotsView',
  );
});

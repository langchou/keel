import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import ts from 'typescript';

const REPO_ROOT = path.resolve(new URL('..', import.meta.url).pathname);

function readFile(relPath) {
  return fs.readFileSync(path.join(REPO_ROOT, relPath), 'utf8');
}

function loadTsModule(relPath, customRequire = () => ({})) {
  const source = readFile(relPath);
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2022,
      jsx: ts.JsxEmit.React,
      esModuleInterop: true,
    },
  });
  const mod = { exports: {} };
  const fn = new Function('exports', 'require', 'module', outputText);
  fn(mod.exports, customRequire, mod);
  return mod.exports;
}

const subthreadLiveProgress = loadTsModule('src/lib/subthreadLiveProgress.ts');
const sidebarBots = loadTsModule('src/lib/sidebarBots.ts', (spec) => {
  if (spec === '../data/botTemplates.ts' || spec === '../data/botTemplates') {
    return { extractBotPurpose: (desc = '') => String(desc || '') };
  }
  return {};
});

function loadSidebarExports() {
  const noop = () => {};
  const stubReact = {
    default: {},
    useEffect: noop,
    useLayoutEffect: noop,
    useMemo: (fn) => fn(),
    useRef: (init) => ({ current: init }),
    useState: (init) => [typeof init === 'function' ? init() : init, noop],
  };
  return loadTsModule('src/components/Sidebar.tsx', (spec) => {
    if (spec === 'react') return stubReact;
    if (spec === '../lib/subthreadLiveProgress') return subthreadLiveProgress;
    if (spec === '../lib/sidebarBots') return sidebarBots;
    if (spec === '../data/seed') return { GLOBAL_SPACE_ID: 'global' };
    if (spec === '../lib/ime') return { useImeGuard: () => ({ compositionProps: {}, handleImeKeyDown: () => false }) };
    if (spec === '../lib/ipc') return { ipc: {}, subscribeEvent: async () => noop };
    if (spec === './RightStageSplitContainer') return { setRightStageThreadMemoryActiveTab: noop };
    if (spec.endsWith('.css')) return {};
    return new Proxy({}, { get: () => noop });
  });
}

test('Settings `/` and Cmd/Ctrl+F search shortcut respects form focus, IME composition, and modal dialogs', () => {
  const routes = loadTsModule('src/components/settings/settingsRoutes.ts');
  const { shouldFocusSettingsSearchKey } = routes;

  // Bare `/` on non-editable targets focuses settings search
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', target: { tagName: 'DIV' } }), true);
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', target: { tagName: 'BUTTON' } }), true);
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', target: null }), true);

  // Cmd+F and Ctrl+F focus settings search even when inside a text input
  assert.equal(
    shouldFocusSettingsSearchKey({ key: 'f', metaKey: true, target: { tagName: 'INPUT' } }),
    true,
  );
  assert.equal(
    shouldFocusSettingsSearchKey({ key: 'F', ctrlKey: true, target: { tagName: 'TEXTAREA' } }),
    true,
  );

  // Bare `/` MUST NOT hijack typing inside inputs, textareas, selects, contenteditable, or ARIA textboxes
  for (const tagName of ['INPUT', 'TEXTAREA', 'SELECT']) {
    assert.equal(
      shouldFocusSettingsSearchKey({ key: '/', target: { tagName } }),
      false,
      `bare "/" inside <${tagName.toLowerCase()}> must not steal focus`,
    );
  }
  assert.equal(
    shouldFocusSettingsSearchKey({ key: '/', target: { tagName: 'DIV', isContentEditable: true } }),
    false,
  );
  assert.equal(
    shouldFocusSettingsSearchKey({
      key: '/',
      target: { tagName: 'DIV', getAttribute: (name) => (name === 'role' ? 'textbox' : null) },
    }),
    false,
  );
  assert.equal(
    shouldFocusSettingsSearchKey({
      key: '/',
      target: { tagName: 'SPAN', closest: () => ({ tagName: 'DIV' }) },
    }),
    false,
  );
  assert.equal(
    shouldFocusSettingsSearchKey(
      { key: '/', target: { tagName: 'DIV' } },
      { activeElement: { tagName: 'INPUT' } },
    ),
    false,
  );

  // Chinese / CJK IME protection (isComposing, keyCode 229, recent compositionend guard)
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', isComposing: true }), false);
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', keyCode: 229 }), false);
  assert.equal(shouldFocusSettingsSearchKey({ key: '/' }, { isImeComposing: true }), false);
  assert.equal(shouldFocusSettingsSearchKey({ key: 'f', metaKey: true }, { isImeComposing: true }), false);

  // Modifier keys, defaultPrevented, or open modal dialogs suppress hijack
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', shiftKey: true }), false);
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', altKey: true }), false);
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', metaKey: true }), false);
  assert.equal(
    shouldFocusSettingsSearchKey({ key: 'f', metaKey: true, shiftKey: true }),
    false,
    'Cmd+Shift+F global search must not be hijacked by Settings search',
  );
  assert.equal(
    shouldFocusSettingsSearchKey({ key: 'F', ctrlKey: true, shiftKey: true }),
    false,
    'Ctrl+Shift+F global search must not be hijacked by Settings search',
  );
  assert.equal(shouldFocusSettingsSearchKey({ key: '/', defaultPrevented: true }), false);
  assert.equal(shouldFocusSettingsSearchKey({ key: '/' }, { hasOpenModal: true }), false);
  assert.equal(shouldFocusSettingsSearchKey({ key: 'f', metaKey: true }, { hasOpenModal: true }), false);

  const settingsViewSrc = readFile('src/components/SettingsView.tsx');
  assert.ok(
    settingsViewSrc.includes('shouldFocusSettingsSearchKey') &&
      settingsViewSrc.includes('compositionstart') &&
      settingsViewSrc.includes('compositionend') &&
      settingsViewSrc.includes('navFilterRef') &&
      settingsViewSrc.includes('onBackToChatRef') &&
      settingsViewSrc.includes('if (e.defaultPrevented) return;') &&
      settingsViewSrc.includes('<kbd className="ks-keycap">/</kbd>'),
    'SettingsView.tsx must wire `/` search shortcut with persistent ref-stable IME guard and keycap hint',
  );
  const providersSrc = readFile('src/components/settings/ProvidersSection.tsx');
  assert.ok(
    providersSrc.includes("if (e.key === 'Escape') {\n        e.preventDefault();\n        e.stopPropagation();"),
    'ProvidersSection.tsx must stop Escape propagation when closing default engine dropdown',
  );
});

test('SettingsView single-layer 12px SettingsGroup layout with grid-cols-[minmax(0,1fr)_auto] and zero nested shadow cards', () => {
  const settingsCss = readFile('src/styles/settings-orca.css');
  assert.match(
    settingsCss,
    /\.ks-card\s*\{[^}]*border-radius:\s*var\(--r-surface\);[^}]*box-shadow:\s*none;/s,
    '.ks-card must be a flat 12px hairline SettingsGroup container with zero shadow',
  );
  assert.match(
    settingsCss,
    /\.ks-row\s*\{[^}]*padding:\s*12px\s+16px;[^}]*display:\s*grid;[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)\s+auto;/s,
    '.ks-row must use two-column CSS grid minmax(0, 1fr) auto with 12px 16px padding',
  );
  assert.match(
    settingsCss,
    /\.ks-disclosure-body\s+\.ks-card[\s\S]*?border:\s*none;[^}]*border-radius:\s*0;[^}]*box-shadow:\s*none;/s,
    '.ks-disclosure-body must flatten inner cards to prevent nested card-in-card borders and shadows',
  );
  assert.match(
    settingsCss,
    /\.ks-select-menu\s*\{[^}]*padding:\s*4px;[^}]*border-radius:\s*var\(--r-ctl\);/s,
    '.ks-select-menu must align with unified 8px radius and 4px padding',
  );
  assert.match(
    settingsCss,
    /\.ks-select-option\s*\{[^}]*min-height:\s*28px;[^}]*border-radius:\s*5px;/s,
    '.ks-select-option must enforce 28px item height and 5px radius',
  );

  // Verify zero legacy `studio-card` nesting in settings sub-sections
  const settingsDir = path.join(REPO_ROOT, 'src/components/settings');
  for (const file of fs.readdirSync(settingsDir).filter((f) => f.endsWith('.tsx'))) {
    const content = readFile(`src/components/settings/${file}`);
    assert.equal(
      content.includes('studio-card'),
      false,
      `src/components/settings/${file} must use .ks-card SettingsGroup rather than legacy .studio-card`,
    );
  }
});

test('Site-wide 28px menus and 16px blur(4px) modal shells (W3-AC2 / W3-AC3)', () => {
  const tokensCss = readFile('src/styles/tokens.css');
  assert.match(tokensCss, /--r-ctl:\s*8px;/, '--r-ctl must resolve to 8px');
  assert.match(tokensCss, /--r-surface:\s*12px;/, '--r-surface must resolve to 12px');
  assert.match(tokensCss, /--r-dialog:\s*16px;/, '--r-dialog must resolve to 16px');

  const componentsCss = readFile('src/styles/components.css');
  assert.match(
    componentsCss,
    /\.menu\s*\{[^}]*padding:\s*4px;[^}]*border-radius:\s*var\(--r-ctl\);/s,
    '.menu must enforce 8px outer radius and 4px padding',
  );
  assert.match(
    componentsCss,
    /\.keel-ctx-menu\s*\{[^}]*padding:\s*4px;[^}]*border-radius:\s*var\(--r-ctl\);/s,
    '.keel-ctx-menu must enforce 8px outer radius and 4px padding',
  );
  assert.match(
    componentsCss,
    /\.kcm-item\s*\{[^}]*min-height:\s*28px;[^}]*height:\s*28px;[^}]*border-radius:\s*5px;/s,
    '.kcm-item must enforce 28px row height and 5px item radius',
  );
  assert.match(
    componentsCss,
    /\.menu-row\s*\{[^}]*min-height:\s*28px;[^}]*border-radius:\s*5px;/s,
    '.menu-row must enforce 28px single-row height and 5px item radius',
  );
  assert.match(
    componentsCss,
    /\.modal-backdrop\s*\{[^}]*backdrop-filter:\s*blur\(4px\);/s,
    '.modal-backdrop must apply low-glare backdrop-filter: blur(4px)',
  );
  assert.match(
    componentsCss,
    /\.modal-card\s*\{[^}]*border-radius:\s*var\(--r-dialog\);/s,
    '.modal-card must enforce 16px (--r-dialog) border-radius',
  );
  assert.match(
    componentsCss,
    /\.modal-head\s*\{[^}]*min-height:\s*44px;/s,
    '.modal-head must unify header height to 44px',
  );
  assert.match(
    componentsCss,
    /\.modal-foot\s*\{[^}]*padding:\s*12px\s+16px;[^}]*border-top:\s*1px\s+solid\s+var\(--line-soft\);/s,
    '.modal-foot must unify footer padding and 1px hairline border',
  );

  const sidebarCss = readFile('src/styles/sidebar-orca.css');
  assert.match(
    sidebarCss,
    /\.sb-thread-ctx-menu\s*\{[^}]*padding:\s*4px;[^}]*border-radius:\s*var\(--r-ctl\);/s,
    '.sb-thread-ctx-menu must align with unified 8px radius and 4px padding',
  );
  assert.match(
    sidebarCss,
    /\.sb-thread-ctx-item\s*\{[^}]*height:\s*28px;[^}]*border-radius:\s*5px;/s,
    '.sb-thread-ctx-item must align with 28px row height and 5px radius',
  );

  const mainCtxSrc = readFile('src/components/MainContextMenu.tsx');
  assert.ok(
    mainCtxSrc.includes('pointerLockRef') &&
      mainCtxSrc.includes('hasAnyIcon') &&
      mainCtxSrc.includes('activeIdxRef') &&
      mainCtxSrc.includes("scrollIntoView({ block: 'nearest' })"),
    'MainContextMenu.tsx must use activeIdxRef, pointerLockRef, scrollIntoView, and conditional icon column',
  );
  assert.equal(
    componentsCss.includes('.kcm-item:hover:not(:disabled)'),
    false,
    'components.css must drive .kcm-item highlight solely via .is-active to avoid keyboard+hover dual highlight',
  );
});

test('KeelEmptyState implements stacked 36x36px static wireframe badge and replaces Bots/Extensions/Settings/Modals empty states', () => {
  const emptySrc = readFile('src/components/KeelEmptyState.tsx');
  assert.match(emptySrc, /useInsertionEffect/);
  assert.match(emptySrc, /\.keel-empty-state\s*\{[^}]*gap:\s*0;/s);
  assert.match(emptySrc, /\.keel-empty-badge-back\s*\{[^}]*width:\s*36px;[^}]*height:\s*36px;/s);
  assert.match(emptySrc, /\.keel-empty-badge-front\s*\{[^}]*width:\s*36px;[^}]*height:\s*36px;/s);
  assert.match(emptySrc, /\.keel-empty-title\s*\{[^}]*font-size:\s*14px;/s);
  assert.match(emptySrc, /\.keel-empty-desc\s*\{[^}]*font-size:\s*12\.5px;/s);
  assert.match(emptySrc, /\.keel-empty-tile\s*\{[^}]*border-radius:\s*var\(--r-surface\);/s);

  for (const rel of [
    'src/components/UnifiedBotsView.tsx',
    'src/components/ExtensionsView.tsx',
    'src/components/SettingsView.tsx',
    'src/components/Modals.tsx',
  ]) {
    const content = readFile(rel);
    assert.ok(
      content.includes('KeelEmptyState'),
      `${rel} must render unified <KeelEmptyState /> for empty states`,
    );
  }
});

test('Sidebar unread deliverable badge priority, reactive cache patching, and 待处理 filter/count integration (Spec 2B §4.3.1)', () => {
  const {
    resolveSidebarBotBadge,
    buildSidebarUnreadDeliverableIndex,
    patchSidebarUnreadDeliverableTodos,
    removeSidebarUnreadDeliverableTodo,
    reconcileHydratedUnreadDeliverables,
  } = loadSidebarExports();

  // 1. Tail badge priority: amber `N 待拍板` strictly wins over teal `N 待阅`
  const bothBadge = resolveSidebarBotBadge(2, 3);
  assert.equal(bothBadge.kind, 'decision');
  assert.equal(bothBadge.text, '2 待拍板');
  assert.match(bothBadge.title, /2 项事项待拍板.*3 项待阅交付/);

  const deliverableOnly = resolveSidebarBotBadge(0, 2);
  assert.equal(deliverableOnly.kind, 'deliverable');
  assert.equal(deliverableOnly.text, '2 待阅');

  const cappedDeliverable = resolveSidebarBotBadge(0, 14);
  assert.equal(cappedDeliverable.kind, 'deliverable');
  assert.equal(cappedDeliverable.text, '9+ 待阅');

  const cappedDecision = resolveSidebarBotBadge(12, 0);
  assert.equal(cappedDecision.kind, 'decision');
  assert.equal(cappedDecision.text, '9+ 待拍板');

  assert.equal(resolveSidebarBotBadge(0, 0), null);

  // 2. Deliverable indexing uses isUnreadDeliverableTodo / unreadDeliverablesByBotId and guards archived / unregistered bots
  const makeBot = (id, handle, name, threadId, extra = {}) => ({
    id,
    handle,
    name,
    threadId,
    engine: 'AGY',
    status: 'online',
    hostNodeId: 'local',
    hostNodeName: '本机',
    description: '',
    scopeSummary: '',
    ...extra,
  });
  const makeThread = (id, slug, projectState = 'ready', extra = {}) => ({
    id,
    slug,
    repo: 'global',
    projectState,
    stream: [],
    files: [],
    artifacts: [],
    workers: [],
    ...extra,
  });
  const makeTodo = (id, seq, botId, status, extra = {}) => ({
    id,
    seq,
    botId,
    botHandle: '@chief',
    botName: '研发主管',
    threadId: 'chief-home',
    title: `事项 #${seq}`,
    acceptanceCriteria: '',
    status,
    hasPendingDecision: false,
    deliverableUnread: false,
    createdBy: 'bot',
    createdAt: '2026-12-22T01:00:00Z',
    updatedAt: '2026-12-22T01:00:00Z',
    closedAt: null,
    ...extra,
  });

  const chief = makeBot('bot-chief', '@chief', '研发主管', 'chief-home', { isSupervisor: true });
  const prd = makeBot('bot-prd', '@prd', '需求评审官', 'prd-home');
  const archivedBot = makeBot('bot-arch', '@arch', '已归档助手', 'arch-home');
  const unloadedBot = makeBot('bot-lazy', '@lazy', '未加载主聊天助手', null);
  const bots = [chief, prd, archivedBot, unloadedBot];

  const chiefHome = makeThread('chief-home', '研发主管 (@chief)', 'ready', { threadSource: 'bot', delegatedAgentHandle: '@chief' });
  const prdHome = makeThread('prd-home', '需求评审官 (@prd)', 'ready', { threadSource: 'bot', delegatedAgentHandle: '@prd' });
  const archHome = makeThread('arch-home', '已归档助手 (@arch)', 'ready', { threadSource: 'bot', delegatedAgentHandle: '@arch' });
  const normalGlobal = makeThread('g-1', '普通自由对话', 'ready');

  const todos = [
    makeTodo('t1', 10, 'bot-chief', 'done', { deliverableUnread: true, closedAt: '2026-12-22T02:00:00Z' }),
    makeTodo('t2', 11, 'bot-chief', 'done', { deliverableUnread: true, closedAt: '2026-12-22T04:00:00Z' }),
    makeTodo('t3', 12, 'bot-chief', 'done', { deliverableUnread: false, closedAt: '2026-12-22T05:00:00Z' }),
    makeTodo('t4', 13, 'bot-prd', 'in_progress', { deliverableUnread: true }), // stale open flag ignored
    makeTodo('t5', 14, 'bot-arch', 'done', { deliverableUnread: true, closedAt: '2026-12-22T03:00:00Z' }),
    makeTodo('t6', 15, 'bot-lazy', 'done', { deliverableUnread: true, closedAt: '2026-12-22T03:30:00Z' }),
    makeTodo('t7', 16, 'bot-manual', 'done', { deliverableUnread: true, closedAt: '2026-12-22T03:40:00Z' }), // unregistered bot ignored
  ];

  const grouped = sidebarBots.groupSidebarBotThreads({
    bots,
    visibleProjects: [chiefHome, prdHome, archHome, normalGlobal],
  });
  const isArchived = (tid) => tid === 'arch-home';

  const delivIdx = buildSidebarUnreadDeliverableIndex({
    bots,
    todos,
    botHomeThreadById: grouped.botHomeThreadById,
    isArchived,
  });

  assert.equal(delivIdx.countByBotId.get('bot-chief'), 2);
  assert.equal(delivIdx.countByBotId.get('bot-lazy'), 1);
  assert.equal(delivIdx.countByBotId.has('bot-prd'), false);
  assert.equal(delivIdx.countByBotId.has('bot-arch'), false);
  assert.equal(delivIdx.countByBotId.has('bot-manual'), false);
  assert.equal(delivIdx.latestTodoRefByBotId.get('bot-chief'), '11');
  assert.equal(delivIdx.homeThreadIds.has('chief-home'), true);

  // 3. Top filter bar `全部 | 运行中 | 待处理` includes both `hasPendingDecision` and `deliverableUnread` with zero double-counting
  const decisionThreadIds = new Set(['prd-home']);
  const decisionBotIds = new Set(['bot-prd']);
  const combinedAttentionBotIds = new Set([...decisionBotIds, ...delivIdx.botIds]);
  const combinedAttentionThreadIds = new Set([...decisionThreadIds, ...delivIdx.homeThreadIds]);
  const isSessionAttention = (p) =>
    sidebarBots.isSidebarThreadAttention(p, { decisionThreadIds }) ||
    delivIdx.homeThreadIds.has(p.id);

  const counts = sidebarBots.computeSidebarStatusCounts({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    globalChats: [normalGlobal],
    visibleProjects: [chiefHome, prdHome, archHome, normalGlobal],
    repoIds: new Set(),
    allBotThreadIds: grouped.allBotThreadIds,
    isVisible: () => true,
    isArchived,
    isSessionRunning: () => false,
    isSessionAttention,
    decisionBotIds: combinedAttentionBotIds,
    decisionThreadIds: combinedAttentionThreadIds,
  });
  // chief (unread deliverable) + prd (pending decision) + unloadedBot (unread deliverable without loaded homeThread) = 3
  assert.deepEqual(counts, { all: 3, running: 0, attention: 3 });

  // Adding a pending decision on @chief must NOT double-count @chief
  const bothDecisionThreads = new Set(['prd-home', 'chief-home']);
  const bothDecisionBots = new Set(['bot-prd', 'bot-chief']);
  const countsNoDouble = sidebarBots.computeSidebarStatusCounts({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    globalChats: [normalGlobal],
    visibleProjects: [chiefHome, prdHome, archHome, normalGlobal],
    repoIds: new Set(),
    allBotThreadIds: grouped.allBotThreadIds,
    isVisible: () => true,
    isArchived,
    isSessionRunning: () => false,
    isSessionAttention: (p) =>
      sidebarBots.isSidebarThreadAttention(p, { decisionThreadIds: bothDecisionThreads }) ||
      delivIdx.homeThreadIds.has(p.id),
    decisionBotIds: new Set([...bothDecisionBots, ...delivIdx.botIds]),
    decisionThreadIds: new Set([...bothDecisionThreads, ...delivIdx.homeThreadIds]),
  });
  assert.deepEqual(countsNoDouble, { all: 3, running: 0, attention: 3 });

  // `attention` filter includes both unread deliverable Bots (chief & lazy) and pending decision Bot (prd)
  const attentionEntries = sidebarBots.buildSidebarBotEntries({
    bots,
    botHomeThreadById: grouped.botHomeThreadById,
    botExtraThreadsById: grouped.botExtraThreadsById,
    normalizedQuery: '',
    statusFilter: 'attention',
    isArchived,
    matchesStatusFilter: isSessionAttention,
    matchesThreadQuery: () => true,
    resolveEngineName: (e) => String(e),
    decisionBotIds: combinedAttentionBotIds,
    decisionThreadIds: combinedAttentionThreadIds,
  });
  assert.deepEqual(
    attentionEntries.map((e) => e.bot.id),
    ['bot-chief', 'bot-prd', 'bot-lazy'],
  );

  // 4. Zero-churn reactive todo cache patching
  const initialUnread = todos.filter(subthreadLiveProgress.isUnreadDeliverableTodo);
  const activeTodoUpdate = makeTodo('t-unrelated', 99, 'bot-chief', 'in_progress', { deliverableUnread: false });
  assert.strictEqual(
    patchSidebarUnreadDeliverableTodos(initialUnread, activeTodoUpdate),
    initialUnread,
    'unrelated active todo update must return exact previous array reference',
  );
  assert.strictEqual(
    patchSidebarUnreadDeliverableTodos(initialUnread, todos[0]),
    initialUnread,
    'identical unread deliverable update must return exact previous array reference',
  );
  const markedRead = patchSidebarUnreadDeliverableTodos(initialUnread, {
    ...todos[0],
    deliverableUnread: false,
  });
  assert.equal(markedRead.some((t) => t.id === 't1'), false);
  const afterDelete = removeSidebarUnreadDeliverableTodo(markedRead, 't2');
  assert.equal(afterDelete.some((t) => t.id === 't2'), false);
  assert.strictEqual(
    removeSidebarUnreadDeliverableTodo(afterDelete, 'non-existent'),
    afterDelete,
  );

  // 4b. Hydration race protection: live mark-read & new-deliverable events arriving during in-flight IPC win over stale snapshot
  const staleSnapshot = [todos[0], todos[1], todos[2]];
  const liveNewTodo = makeTodo('t-live-new', 99, 'bot-prd', 'done', {
    deliverableUnread: true,
    closedAt: '2026-12-22T06:00:00Z',
  });
  const reconciled = reconcileHydratedUnreadDeliverables(staleSnapshot, [
    { kind: 'upsert', todo: { ...todos[0], deliverableUnread: false } }, // marked read mid-flight
    { kind: 'upsert', todo: liveNewTodo }, // new deliverable landed mid-flight
    { kind: 'delete', todoId: 't2' }, // deleted mid-flight
  ]);
  assert.deepEqual(
    reconciled.map((t) => t.id),
    ['t-live-new'],
    'reconcileHydratedUnreadDeliverables must replay buffered events so stale snapshot never reverts live state',
  );

  // 5. Structural check: Sidebar.tsx reuses subthreadLiveProgress exports and opens deliverables cleanly
  const sidebarSrc = readFile('src/components/Sidebar.tsx');
  assert.ok(
    sidebarSrc.includes('isUnreadDeliverableTodo') &&
      sidebarSrc.includes('unreadDeliverablesByBotId') &&
      sidebarSrc.includes('sb-bot-deliverable-badge') &&
      sidebarSrc.includes('handleOpenBotDeliverables') &&
      sidebarSrc.includes('reconcileHydratedUnreadDeliverables') &&
      sidebarSrc.includes('sb-bot-passive-tail'),
    'Sidebar.tsx must wire unreadDeliverablesByBotId, isUnreadDeliverableTodo, static teal badge, race-safe hydration, and RightStage todo focus',
  );
  const sidebarCss = readFile('src/styles/sidebar-orca.css');
  assert.match(
    sidebarCss,
    /\.sb-bot-decision-badge\s*\{[^}]*white-space:\s*nowrap;[^}]*cursor:\s*pointer;/s,
    '.sb-bot-decision-badge must prevent wrapping and remain clickable',
  );
});

test('Zero kubai-icons, zero decorative emoji, and zero idle CSS infinite animations across all Wave 3C touched files', () => {
  const touchedCodeFiles = [
    'src/components/KeelEmptyState.tsx',
    'src/components/SettingsView.tsx',
    'src/components/settings/settingsRoutes.ts',
    'src/components/settings/DiagnosticsSection.tsx',
    'src/components/settings/SystemPermissionsSection.tsx',
    'src/components/settings/UpdateSection.tsx',
    'src/components/Modals.tsx',
    'src/components/MainContextMenu.tsx',
    'src/components/UnifiedBotsView.tsx',
    'src/components/ExtensionsView.tsx',
    'src/components/Sidebar.tsx',
  ];
  const touchedCssFiles = [
    'src/styles/settings-orca.css',
    'src/styles/sidebar-orca.css',
  ];

  const emojiRe = /\p{Extended_Pictographic}/u;

  for (const rel of touchedCodeFiles) {
    const content = readFile(rel);
    assert.equal(content.includes('kubai-icons'), false, `${rel} must not import kubai-icons`);
    assert.equal(emojiRe.test(content), false, `${rel} must contain 0 decorative emojis`);
    assert.equal(
      /animation[^;\n]*\binfinite\b/i.test(content),
      false,
      `${rel} must contain 0 idle CSS infinite animations`,
    );
  }

  for (const rel of touchedCssFiles) {
    const content = readFile(rel);
    assert.equal(emojiRe.test(content), false, `${rel} must contain 0 decorative emojis`);
    assert.equal(
      /\binfinite\b/i.test(content),
      false,
      `${rel} must contain 0 CSS infinite animations`,
    );
  }
});

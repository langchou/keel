import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  parseTodoLinkRef,
  preprocessMarkdownSource,
  STREAMING_TODO_HREF,
} from '../src/lib/markdownHighlight.ts';
import {
  buildPendingDecisionTodoIndex,
  compareBotTodos,
  computeSubthreadTabAutoAction,
  computeTodoTabAutoAction,
  doesTodoMatchScope,
  EMPTY_PENDING_DECISION_TODO_INDEX,
  extractLiveThoughtSummary,
  filterBotTodosByStatus,
  filterTodosByBotScope,
  isLightweightTodoActivity,
  isLongDelegatedActivityBody,
  isOpenBotTodo,
  isPendingDecisionTodo,
  isUnreadDeliverableTodo,
  resolveCollapsedStageToggleIndicator,
  resolveRightStageExpandAction,
  resolveSmartRightStageTab,
  resolveTodoActorAvatar,
  resolveTodoActorMonogram,
  resolveTodoStageTabIndicator,
  shouldClearSelectedTodoOnDecisionExpand,
  shouldHydrateLiveSnapshot,
  sortBotTodos,
  summarizeBotTodos,
  summarizePlanSteps,
  unreadDeliverablesByBotId,
  upsertScopedBotTodo,
} from '../src/lib/subthreadLiveProgress.ts';

test('parseTodoLinkRef accepts keel://todo/<ref> and todo://<ref> while rejecting unsafe or bare refs (AC-7)', () => {
  assert.equal(parseTodoLinkRef('keel://todo/7'), '7');
  assert.equal(parseTodoLinkRef('keel://todo/#7'), '7');
  assert.equal(parseTodoLinkRef('keel://todo/todo_abc-123_XYZ'), 'todo_abc-123_XYZ');
  assert.equal(parseTodoLinkRef('todo://42'), '42');
  assert.equal(parseTodoLinkRef('KEEL://TODO/18'), '18');

  // Reject unsafe / injection / non-todo URLs / bare #7
  assert.equal(parseTodoLinkRef('#7'), null);
  assert.equal(parseTodoLinkRef('PR #7'), null);
  assert.equal(parseTodoLinkRef('https://example.com/todo/7'), null);
  assert.equal(parseTodoLinkRef('javascript:alert(1)'), null);
  assert.equal(parseTodoLinkRef('keel://todo/7?foo=bar'), null);
  assert.equal(parseTodoLinkRef('keel://todo/7<script>'), null);
  assert.equal(parseTodoLinkRef('keel://todo/'), null);
  assert.equal(parseTodoLinkRef(`keel://todo/${'a'.repeat(65)}`), null);
});

test('streaming unclosed inline todo link resolves to non-clickable STREAMING_TODO_HREF (AC-7)', () => {
  const partial = '已在 [排查缺失字段](keel://todo/7';
  const prepared = preprocessMarkdownSource(partial, true);
  assert.ok(
    prepared.includes(`(${STREAMING_TODO_HREF})`),
    `expected streaming placeholder ${STREAMING_TODO_HREF}, got: ${prepared}`,
  );
  // Completed link must stay intact
  const complete = '已在 [排查缺失字段](keel://todo/7) 挂了拍板，另见 PR #7';
  const preparedComplete = preprocessMarkdownSource(complete, false);
  assert.ok(preparedComplete.includes('[排查缺失字段](keel://todo/7)'));
  assert.ok(!preparedComplete.includes('[PR #7]'));
});

test('structural invariants: slim DelegationCard, zero .nsub-grid, height 36, hidden wake bubbles, sidebar QA guard (AC-2/3/4/5)', () => {
  const virtualSrc = fs.readFileSync('src/components/VirtualizedStreamList.tsx', 'utf8');
  assert.match(
    virtualSrc,
    /case 'delegation_card':\s*return 36;/,
    'VirtualizedStreamList must estimate delegation_card height as 36',
  );

  const stripSrc = fs.readFileSync('src/components/NativeSubagentStrip.tsx', 'utf8');
  assert.equal(
    /className=["'{`][^"'}`]*nsub-grid/.test(stripSrc),
    false,
    'NativeSubagentStrip must not render legacy .nsub-grid 2-column card wall',
  );

  const appSrc = fs.readFileSync('src/App.tsx', 'utf8');
  assert.equal(
    appSrc.includes("id: `child:${c.id}`"),
    false,
    'App.tsx must not double-project delegated childThreads into NativeSubagentStrip',
  );
  assert.ok(
    appSrc.includes("q.surface !== 'todo_sidebar' && !q.todoId"),
    'App.tsx must exclude todo_sidebar question sets from blocking Composer dock',
  );

  const composerSrc = fs.readFileSync('src/components/Composer.tsx', 'utf8');
  assert.ok(
    composerSrc.includes("q.surface !== 'todo_sidebar' && !q.todoId"),
    'Composer.tsx must defensively exclude todo_sidebar question sets from showQuestionDock',
  );
  assert.ok(
    composerSrc.includes('!hideQuiescenceTray && quiescence'),
    'Composer.tsx must hide quiescence tray when RightStage subthread tab is active',
  );
  assert.ok(
    composerSrc.includes('查看子任务 ↗'),
    'Composer.tsx quiescence tray action must say 查看子任务 ↗',
  );

  const streamRowSrc = fs.readFileSync('src/components/StreamItemRow.tsx', 'utf8');
  assert.ok(
    streamRowSrc.includes("startsWith('[系统唤醒 · ')"),
    'StreamItemRow.tsx must silently hide legacy [系统唤醒 · user bubbles',
  );

  const rightStageSrc = fs.readFileSync('src/components/RightStage.tsx', 'utf8');
  assert.ok(
    rightStageSrc.includes('todo: 0') && rightStageSrc.includes('subthread: 1'),
    'RightStage.tsx must pin 事项 before 子任务 in fixed tab ordering',
  );
  assert.ok(
    rightStageSrc.includes("label: '子任务'"),
    'RightStage.tsx must rename subthread tab label to 子任务',
  );

  // Task 2 + Code Review invariants
  const liveSrc = fs.readFileSync('src/components/LiveStreamView.tsx', 'utf8');
  assert.ok(
    liveSrc.includes('expandLiveProgress') && liveSrc.includes('slp-card'),
    'LiveStreamView must render collapsible default-open live progress card for running subagents',
  );
  const childStageSrc = fs.readFileSync('src/components/ChildThreadStagePanel.tsx', 'utf8');
  assert.ok(
    childStageSrc.includes('getAcpLiveTurnSnapshot') &&
      childStageSrc.includes('hydrateThreadLiveStream') &&
      childStageSrc.includes('expandLiveProgress={isRunning}'),
    'ChildThreadStagePanel must hydrate mid-run active snapshots and expand live progress while running',
  );
  const botDetailSrc = fs.readFileSync('src/components/BotDetailPane.tsx', 'utf8');
  assert.ok(
    botDetailSrc.includes('setSelectedBotTodoRef(null);\n  }, [bot.id]);'),
    'BotDetailPane must only reset selectedBotTodoRef when bot.id changes, never on comment/status refreshes',
  );
  assert.ok(
    appSrc.includes('upsertScopedBotTodo') && appSrc.includes('resolveRightStageExpandAction'),
    'App.tsx must upsert global botTodos via upsertScopedBotTodo and resolve RightStage expand action globally',
  );
  assert.equal(
    appSrc.includes('aria-label="查看事项板"'),
    false,
    'App.tsx must remove redundant center-chat topbar [事项 N] chip so Todos live strictly in RightStage',
  );
  assert.ok(
    appSrc.includes('stage-toggle-badge') && appSrc.includes('stage-toggle-dot'),
    'App.tsx collapsed RightStage toggle button must expose subtle active-todo/running badge',
  );
});

test('shouldHydrateLiveSnapshot restores missing/stale mid-run child progress without downgrading newer local buffers', () => {
  const incoming = {
    threadId: 'sub-1',
    sessionId: 'sess-1',
    engine: 'AGY',
    startedAtMs: 1_700_000_000_000,
    phase: 'tool',
    text: '阶段进度',
    thought: '**检查代码**',
    totalToolCalls: 175,
    recentToolEvents: [
      { kind: 'tool_call', toolName: 'edit_file', text: 'edit_file: foo.ts', time: '16:00:01' },
    ],
    planEntries: [{ content: '排查根因', status: 'completed' }],
  };

  // Cold open / reload -> must hydrate
  assert.equal(shouldHydrateLiveSnapshot(undefined, incoming), true);
  // Optimistic pending -> must hydrate
  assert.equal(
    shouldHydrateLiveSnapshot(
      {
        sessionId: '__pending__:sub-1',
        isPendingSession: true,
        text: '',
        thought: '',
        totalToolCalls: 0,
        toolLogLength: 0,
      },
      incoming,
    ),
    true,
  );
  // Newer local buffer -> do NOT downgrade
  assert.equal(
    shouldHydrateLiveSnapshot(
      {
        sessionId: 'sess-1',
        isPendingSession: false,
        text: '阶段进度（更多内容）',
        thought: '**检查代码**\n已定位问题',
        totalToolCalls: 176,
        toolLogLength: 10,
      },
      incoming,
    ),
    false,
  );
});

test('extractLiveThoughtSummary & summarizePlanSteps produce calm compact progress metadata', () => {
  const thought = '### 第一步\n排查 SQLite 查询\n**正在修改 bot_todos.rs**\n移除重复 pragma 检查';
  const summary = extractLiveThoughtSummary(thought, 120);
  assert.equal(summary, '正在修改 bot_todos.rs · 移除重复 pragma 检查');
  assert.equal(extractLiveThoughtSummary('   '), null);

  const steps = summarizePlanSteps([
    { content: '需求评审', status: 'completed' },
    { content: '补强子任务实时可见性', status: 'in_progress' },
    { content: '全量单测验收', status: 'pending' },
  ]);
  assert.equal(steps.done, 1);
  assert.equal(steps.total, 3);
  assert.equal(steps.progressLabel, '1/3');
  assert.equal(steps.activeTitle, '补强子任务实时可见性');
});

test('doesTodoMatchScope & upsertScopedBotTodo filter unrelated bots and maintain canonical sort order', () => {
  assert.equal(
    doesTodoMatchScope({ botId: 'bot-chief', threadId: 't1' }, 'bot-chief', 't-other'),
    true,
  );
  assert.equal(
    doesTodoMatchScope({ botId: 'bot-prd', threadId: 't2' }, 'bot-chief', 't1'),
    false,
  );
  assert.equal(
    doesTodoMatchScope({ botId: 'bot-manual', threadId: 't-local' }, null, 't-local'),
    true,
  );
  assert.equal(
    doesTodoMatchScope({ botId: 'bot-manual', threadId: 't-other' }, null, 't-local'),
    false,
  );

  const makeTodo = (id, seq, status, updatedAt) => ({
    id,
    seq,
    botId: 'bot-chief',
    botHandle: '@chief',
    botName: '总管',
    threadId: 't1',
    title: `事项 ${seq}`,
    acceptanceCriteria: '',
    status,
    createdBy: 'bot',
    createdAt: updatedAt,
    updatedAt,
  });

  const initial = [
    makeTodo('todo-1', 1, 'done', '2026-12-16T08:00:00Z'),
    makeTodo('todo-2', 2, 'in_progress', '2026-12-16T08:01:00Z'),
  ];
  const next = upsertScopedBotTodo(
    initial,
    makeTodo('todo-3', 3, 'waiting', '2026-12-16T08:02:00Z'),
  );
  assert.deepEqual(
    next.map((t) => t.id),
    ['todo-3', 'todo-2', 'todo-1'],
  );
  // Updating existing item replaces in-place without duplication
  const updated = upsertScopedBotTodo(
    next,
    makeTodo('todo-2', 2, 'waiting', '2026-12-16T08:05:00Z'),
  );
  assert.deepEqual(
    updated.map((t) => t.id),
    ['todo-2', 'todo-3', 'todo-1'],
  );
  // sortBotTodos O(N) fast-path returns the exact input reference when already sorted
  assert.equal(sortBotTodos(updated), updated);
  // Nullish updatedAt does not throw during sorting
  const withNullishDate = [
    makeTodo('todo-a', 1, 'todo', undefined),
    makeTodo('todo-b', 2, 'todo', '2026-12-16T08:00:00Z'),
  ];
  assert.deepEqual(
    sortBotTodos(withNullishDate).map((t) => t.id),
    ['todo-b', 'todo-a'],
  );
});

test('todo panel polish helpers: lightweight events, long legacy delegation clamping, deterministic avatars & RightStage subthread tab surfacing', () => {
  // Lightweight lifecycle events vs rich content cards
  assert.equal(isLightweightTodoActivity({ kind: 'created', body: '' }), true);
  assert.equal(isLightweightTodoActivity({ kind: 'status_changed', body: '  ' }), true);
  assert.equal(
    isLightweightTodoActivity({ kind: 'delegated', body: '已开独立会话派发', childThreadId: 'sub-1' }),
    false,
  );
  assert.equal(
    isLightweightTodoActivity({ kind: 'comment', body: '收到' }),
    false,
  );
  assert.equal(
    isLightweightTodoActivity({
      kind: 'status_changed',
      body: '',
      meta: { promptQuote: '若修改，空值与生效口径选哪种？' },
    }),
    false,
  );

  // Legacy verbose/multiline delegated prompts trigger 3-line clamp; concise 1-line summary does not
  assert.equal(
    isLongDelegatedActivityBody(
      'delegated',
      '已开独立会话派发给 研发调度官 (@dev-lead)（fix-sidebar-bot-scroll · Antigravity · sub-fbd6eb8d），等待回执自动唤醒',
    ),
    false,
  );
  assert.equal(
    isLongDelegatedActivityBody('delegated', '第一段\n\n## 排查与修复\n长内容...'),
    true,
  );
  assert.equal(isLongDelegatedActivityBody('comment', '第一段\n\n## 标题'), false);

  // Deterministic avatar resolution matching Sidebar / BotDetailPane seeds
  const bots = [
    { id: 'bot-chief-1', handle: '@chief', name: '研发主管' },
    { id: 'bot-dev-2', handle: '@dev-lead', name: '研发调度官' },
    { id: 'bot-user-keel', handle: '@keel', name: 'Keel' },
  ];
  assert.deepEqual(
    resolveTodoActorAvatar({
      actorKind: 'bot',
      actorId: 'bot-chief-1',
      actorHandle: '@chief',
      actorName: '研发主管',
      bots,
    }),
    { kind: 'bot', seed: 'bot-chief-1' },
  );
  assert.deepEqual(
    resolveTodoActorAvatar({
      actorKind: 'system',
      actorId: null,
      actorHandle: '@dev-lead',
      actorName: '研发调度官',
      bots,
    }),
    { kind: 'bot', seed: 'bot-dev-2' },
  );
  assert.deepEqual(
    resolveTodoActorAvatar({
      actorKind: 'bot',
      actorHandle: '@keel',
      actorName: 'Keel',
      bots,
    }),
    { kind: 'bot', seed: 'bot-user-keel' },
  );
  assert.deepEqual(
    resolveTodoActorAvatar({
      actorKind: 'bot',
      actorId: 'keel-native-mascot',
      actorHandle: '@keel',
      actorName: 'Keel',
    }),
    { kind: 'bot', seed: 'keel-native-mascot' },
  );
  assert.deepEqual(
    resolveTodoActorAvatar({
      actorKind: 'bot',
      actorId: null,
      actorHandle: '@keel',
      actorName: 'Keel',
      bots: [],
    }),
    { kind: 'bot', seed: 'keel' },
  );
  assert.deepEqual(
    resolveTodoActorAvatar({ actorKind: 'user', actorName: '你', bots }),
    { kind: 'user', seed: 'user' },
  );
  assert.deepEqual(
    resolveTodoActorAvatar({ actorKind: 'system', actorName: '子任务', bots }),
    { kind: 'system', seed: '子任务' },
  );

  // Monogram resolution preserves deterministic seed while surfacing handle label & supervisor flag
  const botsWithSupervisor = [
    { id: 'bot-chief-1', handle: '@chief', name: '研发主管', isSupervisor: true },
    { id: 'bot-dev-2', handle: '@dev-lead', name: '研发调度官', isSupervisor: false },
  ];
  assert.deepEqual(
    resolveTodoActorMonogram({
      actorKind: 'bot',
      actorId: 'bot-chief-1',
      actorHandle: '@chief',
      actorName: '研发主管',
      bots: botsWithSupervisor,
    }),
    { kind: 'bot', seed: 'bot-chief-1', label: '@chief', isSupervisor: true },
  );
  assert.deepEqual(
    resolveTodoActorMonogram({
      actorKind: 'bot',
      actorId: 'bot-dev-2',
      actorHandle: '@dev-lead',
      actorName: '研发调度官',
      bots: botsWithSupervisor,
    }),
    { kind: 'bot', seed: 'bot-dev-2', label: '@dev-lead', isSupervisor: false },
  );
  // Fallback bot ID / handle also preserves supervisor status symmetrically when actor has no independent identity
  assert.deepEqual(
    resolveTodoActorMonogram({
      actorKind: 'bot',
      actorId: null,
      actorHandle: null,
      actorName: null,
      fallbackBotId: 'bot-chief-1',
      fallbackBotHandle: '@chief',
      bots: botsWithSupervisor,
    }),
    { kind: 'bot', seed: 'bot-chief-1', label: '@chief', isSupervisor: true },
  );
  // Retired legacy @keel or unregistered Bot activity under a supervisor Todo must NOT be hijacked by owner fallback
  assert.deepEqual(
    resolveTodoActorMonogram({
      actorKind: 'bot',
      actorId: 'keel-native-mascot',
      actorHandle: '@keel',
      actorName: 'Keel',
      fallbackBotId: 'bot-chief-1',
      fallbackBotHandle: '@chief',
      bots: botsWithSupervisor,
    }),
    { kind: 'bot', seed: 'keel-native-mascot', label: '@keel', isSupervisor: false },
  );
  assert.deepEqual(
    resolveTodoActorMonogram({
      actorKind: 'bot',
      actorId: null,
      actorHandle: '@qa-bot',
      actorName: 'QA 助手',
      fallbackBotId: 'bot-chief-1',
      fallbackBotHandle: '@chief',
      bots: botsWithSupervisor,
    }),
    { kind: 'bot', seed: 'qa-bot', label: '@qa-bot', isSupervisor: false },
  );

  // RightStage subthread tab auto-surfacing with dismissal & cleanup
  assert.equal(
    computeSubthreadTabAutoAction({
      hasTodoContext: true,
      childCount: 1,
      hasRunningChild: true,
      hasSubthreadTab: false,
      activeStageTab: 'todo',
    }),
    'add',
  );
  assert.equal(
    computeSubthreadTabAutoAction({
      hasTodoContext: true,
      childCount: 1,
      hasRunningChild: true,
      dismissedAtChildCount: 1,
      hasSubthreadTab: false,
      activeStageTab: 'todo',
    }),
    'keep',
  );
  assert.equal(
    computeSubthreadTabAutoAction({
      hasTodoContext: true,
      childCount: 2,
      hasRunningChild: true,
      dismissedAtChildCount: 1,
      hasSubthreadTab: false,
      activeStageTab: 'todo',
    }),
    'add',
  );
  assert.equal(
    computeSubthreadTabAutoAction({
      hasTodoContext: true,
      childCount: 0,
      hasRunningChild: false,
      hasSubthreadTab: true,
      activeStageTab: 'todo',
    }),
    'remove',
  );
  assert.equal(
    computeSubthreadTabAutoAction({
      hasTodoContext: true,
      childCount: 0,
      hasRunningChild: false,
      hasSubthreadTab: true,
      activeStageTab: 'subthread',
    }),
    'keep',
  );

  // Todo tab auto-action respects manual close when sibling tabs remain open
  assert.equal(
    computeTodoTabAutoAction({
      shouldHaveTodoTab: true,
      todoCount: 1,
      dismissedAtTodoCount: 1,
      hasTodoTab: false,
      activeStageTab: 'subthread',
    }),
    'keep',
  );
  assert.equal(
    computeTodoTabAutoAction({
      shouldHaveTodoTab: true,
      todoCount: 2,
      dismissedAtTodoCount: 1,
      hasTodoTab: false,
      activeStageTab: 'subthread',
    }),
    'add',
  );
  // Re-surface manually closed 事项 tab when an existing todo transitions into 待拍板 (todoCount unchanged)
  assert.equal(
    computeTodoTabAutoAction({
      shouldHaveTodoTab: true,
      todoCount: 5,
      dismissedAtTodoCount: 5,
      pendingDecisionCount: 1,
      dismissedAtPendingDecisionCount: 0,
      hasTodoTab: false,
      activeStageTab: 'subthread',
    }),
    'add',
  );
  assert.equal(
    computeTodoTabAutoAction({
      shouldHaveTodoTab: true,
      todoCount: 5,
      dismissedAtTodoCount: 5,
      pendingDecisionCount: 1,
      dismissedAtPendingDecisionCount: 1,
      hasTodoTab: false,
      activeStageTab: 'subthread',
    }),
    'keep',
  );
  assert.equal(
    computeTodoTabAutoAction({
      shouldHaveTodoTab: false,
      todoCount: 0,
      hasTodoTab: true,
      activeStageTab: 'subthread',
    }),
    'remove',
  );
});

test('todo panel UI polish structural invariants (avatars, Markdown AC, heading downgrade, clean placeholder, subthread sync)', () => {
  const panelSrc = fs.readFileSync('src/components/BotTodoStagePanel.tsx', 'utf8');
  assert.ok(
    panelSrc.includes('EntityMonogram') &&
      panelSrc.includes('TodoActorAvatar') &&
      !panelSrc.includes('KeelDinoAvatar'),
    'BotTodoStagePanel must render Bot/User avatars via TodoActorAvatar & EntityMonogram (zero KeelDinoAvatar)',
  );
  assert.ok(
    panelSrc.includes('className="bt-meta-value bt-meta-ac"') &&
      panelSrc.includes('text={todo.acceptanceCriteria}'),
    'Acceptance criteria must render inline code via MarkdownContent',
  );
  assert.ok(
    panelSrc.includes('bot-todo-activity-body') && panelSrc.includes('is-delegated-clamp'),
    'Activity body must apply bot-todo-activity-body and 3-line delegated clamp',
  );
  assert.ok(
    panelSrc.includes("'+ 添加评论...'") &&
      !panelSrc.includes("placeholder={\n                    silentComment\n                      ? '+ 添加静默备注（不唤醒 Bot）…'\n                      : '+ 添加评论…（Enter 唤醒 Bot，Alt+Enter 仅备注）'"),
    'Comment composer placeholder must stay clean without verbose shortcut copy',
  );
  assert.ok(
    panelSrc.includes('Enter 唤醒 Bot，Alt+Enter 仅备注'),
    'Shortcut hint must remain accessible in wake toggle title tooltip',
  );

  const cssSrc = fs.readFileSync('src/styles/bot-todo-orca.css', 'utf8');
  assert.ok(
    cssSrc.includes('.bot-todo-activity-body h2') &&
      cssSrc.includes('font-size: 13px;') &&
      cssSrc.includes('font-weight: 600;'),
    'bot-todo-orca.css must flatten h1/h2/h3 inside .bot-todo-activity-body to 13px 600',
  );
  assert.ok(
    cssSrc.includes('.bt-activity-item.is-event') && cssSrc.includes('.bt-activity-item.is-card'),
    'bot-todo-orca.css must differentiate lightweight event rows from content cards',
  );

  const appSrc = fs.readFileSync('src/App.tsx', 'utf8');
  assert.ok(
    appSrc.includes('const shouldHaveGlobalTodoTab =\n    Boolean(activeBotForTodos) || activeTodoSummary.total > 0;'),
    'App.tsx must allow global todo tab in any session whenever any global todo exists',
  );
  assert.ok(
    appSrc.includes('computeSubthreadTabAutoAction') && appSrc.includes('handleOpenTodoSubtask'),
    'App.tsx must auto-surface subthread tab and support cross-thread subtask jump from global Todo board',
  );

  const rightStageSrc = fs.readFileSync('src/components/RightStage.tsx', 'utf8');
  assert.ok(
    rightStageSrc.includes('globalScope'),
    'RightStage must mount BotTodoStagePanel in globalScope mode',
  );
  assert.ok(
    panelSrc.includes('bt-list-owner') && panelSrc.includes('bt-scope-bar'),
    'BotTodoStagePanel must show owner Bot avatar/name on list rows and lightweight global/current-bot scope toggle',
  );
});

test('global todo board scope filtering & RightStage smart-open prioritization', () => {
  const todos = [
    { id: 't1', seq: 1, botId: 'bot-chief', botHandle: '@chief', botName: '总管', threadId: 'th-1', title: 'A', acceptanceCriteria: '', status: 'waiting', createdBy: 'bot', createdAt: '', updatedAt: '' },
    { id: 't2', seq: 2, botId: 'bot-dev', botHandle: '@dev-lead', botName: '研发调度官', threadId: 'th-2', title: 'B', acceptanceCriteria: '', status: 'in_progress', createdBy: 'bot', createdAt: '', updatedAt: '' },
  ];

  assert.equal(filterTodosByBotScope(todos, 'all', 'bot-chief').length, 2);
  assert.deepEqual(
    filterTodosByBotScope(todos, 'current_bot', 'bot-chief').map((t) => t.id),
    ['t1'],
  );
  // Leaving Bot context automatically falls back to all global todos
  assert.equal(filterTodosByBotScope(todos, 'current_bot', null).length, 2);

  // Any session with active global todos opens RightStage to `todo` even when not inside a Bot chat
  assert.equal(
    resolveSmartRightStageTab({
      hasActiveBot: false,
      activeTodoCount: 3,
      pendingDecisionCount: 0,
      totalTodoCount: 4,
      childThreadCount: 1,
      fileCount: 2,
      artifactCount: 0,
    }),
    'todo',
  );
  // Clean local chat with 0 active todos prefers subtasks / diff review as before
  assert.equal(
    resolveSmartRightStageTab({
      hasActiveBot: false,
      activeTodoCount: 0,
      pendingDecisionCount: 0,
      totalTodoCount: 0,
      childThreadCount: 0,
      fileCount: 2,
      artifactCount: 0,
    }),
    'review',
  );
});

test('pending-decision todo counting, canonical pinning sort, and status filtering', () => {
  const makeTodo = (id, seq, status, updatedAt, extra = {}) => ({
    id,
    seq,
    botId: 'bot-chief',
    botHandle: '@chief',
    botName: '研发主管',
    threadId: 'th-chief',
    title: `事项 #${seq}`,
    acceptanceCriteria: '',
    status,
    hasPendingDecision: false,
    createdBy: 'bot',
    createdAt: updatedAt,
    updatedAt,
    ...extra,
  });

  const closedStaleDecision = makeTodo('t-closed-stale', 10, 'done', '2026-12-17T14:05:00Z', {
    hasPendingDecision: true,
  });
  const cancelledStaleDecision = makeTodo('t-cancel-stale', 11, 'cancelled', '2026-12-17T14:06:00Z', {
    hasPendingDecision: true,
  });
  const normalWaitingNewer = makeTodo('t-wait-new', 20, 'waiting', '2026-12-17T14:04:00Z', {
    hasPendingDecision: false,
  });
  const normalInProgressNewest = makeTodo('t-prog-new', 21, 'in_progress', '2026-12-17T14:08:00Z', {
    hasPendingDecision: false,
  });
  const pendingWaitingOlder = makeTodo('t-dec-wait', 23, 'waiting', '2026-12-17T12:00:00Z', {
    hasPendingDecision: true,
  });
  const pendingInProgressOlder = makeTodo('t-dec-prog', 24, 'in_progress', '2026-12-17T13:30:00Z', {
    hasPendingDecision: true,
  });
  const normalTodo = makeTodo('t-todo', 25, 'todo', '2026-12-17T14:00:00Z', {
    hasPendingDecision: false,
  });

  // Closed todos never count as open or pending-decision even with stale hasPendingDecision=true
  assert.equal(isOpenBotTodo(closedStaleDecision), false);
  assert.equal(isPendingDecisionTodo(closedStaleDecision), false);
  assert.equal(isPendingDecisionTodo(cancelledStaleDecision), false);
  assert.equal(isPendingDecisionTodo(pendingWaitingOlder), true);
  assert.equal(isPendingDecisionTodo(pendingInProgressOlder), true);
  assert.equal(isPendingDecisionTodo(normalWaitingNewer), false);

  const raw = [
    closedStaleDecision,
    normalInProgressNewest,
    normalWaitingNewer,
    normalTodo,
    pendingInProgressOlder,
    cancelledStaleDecision,
    pendingWaitingOlder,
  ];

  const summary = summarizeBotTodos(raw);
  assert.deepEqual(summary, {
    total: 7,
    active: 5,
    closed: 2,
    pendingDecision: 2,
    unreadDeliverable: 0,
  });

  // Canonical sort pins open pending-decision todos ahead of all ordinary open todos regardless of updatedAt,
  // while keeping stale-flag closed todos at the bottom with closed items.
  const sorted = sortBotTodos(raw);
  assert.deepEqual(
    sorted.map((t) => t.id),
    [
      't-dec-wait',
      't-dec-prog',
      't-wait-new',
      't-prog-new',
      't-todo',
      't-closed-stale',
      't-cancel-stale',
    ],
  );
  assert.ok(compareBotTodos(pendingInProgressOlder, normalWaitingNewer) < 0);
  assert.ok(compareBotTodos(normalTodo, closedStaleDecision) < 0);

  // upsertScopedBotTodo maintains pending-decision-first ordering on live `todo:updated` events
  const upserted = upsertScopedBotTodo(
    [normalWaitingNewer, normalInProgressNewest, closedStaleDecision],
    pendingInProgressOlder,
  );
  assert.deepEqual(
    upserted.map((t) => t.id),
    ['t-dec-prog', 't-wait-new', 't-prog-new', 't-closed-stale'],
  );

  // Status filter: `decision` returns ONLY open pending-decision todos (1:1 parity with summary.pendingDecision)
  const decisionOnly = filterBotTodosByStatus(sorted, 'decision');
  assert.deepEqual(
    decisionOnly.map((t) => t.id),
    ['t-dec-wait', 't-dec-prog'],
  );
  assert.equal(decisionOnly.length, summary.pendingDecision);
  assert.equal(filterBotTodosByStatus(sorted, 'active').length, summary.active);
  assert.equal(filterBotTodosByStatus(sorted, 'closed').length, summary.closed);
  assert.equal(filterBotTodosByStatus(sorted, 'all').length, summary.total);
});

test('RightStage todo tab indicator, collapsed toggle badge, and expand-to-todo focus action', () => {
  const todosWithDecision = [
    { status: 'waiting', hasPendingDecision: true },
    { status: 'in_progress', hasPendingDecision: false },
    { status: 'done', hasPendingDecision: true },
  ];

  const tabWithDec = resolveTodoStageTabIndicator(todosWithDecision);
  assert.equal(tabWithDec.activeCount, 2);
  assert.equal(tabWithDec.pendingDecisionCount, 1);
  assert.equal(tabWithDec.hasPendingDecision, true);
  assert.equal(tabWithDec.decisionBadgeText, '1');
  assert.match(tabWithDec.tooltip, /1 项待拍板/);

  // 100+ pending decisions cap cleanly at 99+
  const manyDecisions = Array.from({ length: 105 }, () => ({
    status: 'waiting',
    hasPendingDecision: true,
  }));
  assert.equal(resolveTodoStageTabIndicator(manyDecisions).decisionBadgeText, '99+');

  // When only closed todos have stale flag, indicator stays calm with no pending decision
  const tabNoDec = resolveTodoStageTabIndicator([
    { status: 'in_progress', hasPendingDecision: false },
    { status: 'done', hasPendingDecision: true },
  ]);
  assert.equal(tabNoDec.hasPendingDecision, false);
  assert.equal(tabNoDec.decisionBadgeText, null);
  assert.equal(tabNoDec.displayCount, 1);

  // Collapsed RightStage expand button shows amber decision badge & tooltip
  const collapsedDec = resolveCollapsedStageToggleIndicator({
    stageOpen: false,
    pendingDecisionCount: 2,
    activeTodoCount: 6,
    hasRunningChildThreads: true,
  });
  assert.equal(collapsedDec.kind, 'decision');
  assert.equal(collapsedDec.badgeText, '2');
  assert.equal(collapsedDec.hasPendingDecision, true);
  assert.match(collapsedDec.tooltip, /2 项事项待拍板/);
  assert.match(collapsedDec.ariaLabel, /2 项事项待拍板/);

  // 10+ pending decisions cap at 9+ on the tiny corner badge
  assert.equal(
    resolveCollapsedStageToggleIndicator({
      stageOpen: false,
      pendingDecisionCount: 12,
      activeTodoCount: 12,
      hasRunningChildThreads: false,
    }).badgeText,
    '9+',
  );

  // Expanded RightStage hides collapsed badge
  assert.equal(
    resolveCollapsedStageToggleIndicator({
      stageOpen: true,
      pendingDecisionCount: 2,
      activeTodoCount: 6,
      hasRunningChildThreads: true,
    }).kind,
    'none',
  );

  // Expanding collapsed RightStage while pendingDecisionCount > 0 ALWAYS opens & focuses `todo`,
  // even if user was previously on `subthread` or had manually closed the `todo` tab.
  assert.deepEqual(
    resolveRightStageExpandAction({
      openStageTabs: ['todo', 'subthread'],
      currentStageTab: 'subthread',
      hasActiveBot: true,
      activeTodoCount: 6,
      pendingDecisionCount: 1,
      totalTodoCount: 25,
      childThreadCount: 5,
      fileCount: 0,
      artifactCount: 0,
    }),
    { targetTab: 'todo', shouldOpenTab: true },
  );
  assert.deepEqual(
    resolveRightStageExpandAction({
      openStageTabs: ['subthread'],
      currentStageTab: 'subthread',
      hasActiveBot: false,
      activeTodoCount: 2,
      pendingDecisionCount: 1,
      totalTodoCount: 5,
      childThreadCount: 3,
      fileCount: 0,
      artifactCount: 0,
    }),
    { targetTab: 'todo', shouldOpenTab: true },
  );
  // With 0 pending decisions, expanding preserves the user's current open tab
  assert.deepEqual(
    resolveRightStageExpandAction({
      openStageTabs: ['todo', 'subthread'],
      currentStageTab: 'subthread',
      hasActiveBot: true,
      activeTodoCount: 6,
      pendingDecisionCount: 0,
      totalTodoCount: 25,
      childThreadCount: 5,
      fileCount: 0,
      artifactCount: 0,
    }),
    { targetTab: 'subthread', shouldOpenTab: false },
  );
  // Expanding collapsed RightStage clears stale/closed/ordinary selectedTodoRef,
  // while keeping an already-selected open pending-decision todo in view.
  const expandTodos = [
    { id: 'todo-5', seq: 5, status: 'done', hasPendingDecision: false },
    { id: 'todo-6', seq: 6, status: 'in_progress', hasPendingDecision: false },
    { id: 'todo-23', seq: 23, status: 'waiting', hasPendingDecision: true },
  ];
  assert.equal(shouldClearSelectedTodoOnDecisionExpand(null, expandTodos), false);
  assert.equal(shouldClearSelectedTodoOnDecisionExpand('5', expandTodos), true);
  assert.equal(shouldClearSelectedTodoOnDecisionExpand('#6', expandTodos), true);
  assert.equal(shouldClearSelectedTodoOnDecisionExpand('999', expandTodos), true);
  assert.equal(shouldClearSelectedTodoOnDecisionExpand('23', expandTodos), false);
  assert.equal(shouldClearSelectedTodoOnDecisionExpand('todo-23', expandTodos), false);
});

test('buildPendingDecisionTodoIndex enforces #12 red line, archive exclusion, registered-bot gating & cross-thread parity', () => {
  // Fast-path singleton when no open pending decisions exist (even with closed stale flag)
  const emptyIdx = buildPendingDecisionTodoIndex([
    {
      id: 'done-1',
      seq: 1,
      botId: 'bot-chief',
      botHandle: '@chief',
      botName: '研发主管',
      threadId: 'th-chief',
      childThreadId: 'sub-failed-1',
      title: '已完成',
      acceptanceCriteria: '',
      status: 'done',
      hasPendingDecision: true,
      createdBy: 'bot',
      createdAt: '2026-12-17T10:00:00Z',
      updatedAt: '2026-12-17T10:00:00Z',
    },
  ]);
  assert.equal(emptyIdx, EMPTY_PENDING_DECISION_TODO_INDEX);

  const bots = [
    { id: 'bot-chief', threadId: 'th-chief-home' },
    { id: 'bot-prd', threadId: 'th-prd-home' },
    { id: 'bot-ops', threadId: 'th-ops-home' },
    { id: 'bot-arch', threadId: 'th-arch-home' },
  ];
  const eligibleThreadIds = new Set([
    'th-chief-home',
    'th-prd-home',
    'th-ops-home',
    'th-repo-1',
    'th-repo-cross',
  ]);
  const archivedThreadIds = new Set(['th-archived-chat', 'th-arch-home']);
  const excludedThreadIds = new Set(['sub-failed-timeout', 'th-failed-nonbot']);

  const idx = buildPendingDecisionTodoIndex(
    [
      // 1. Live Bot home thread todo with a failed childThreadId -> indexes home thread, NEVER childThreadId
      {
        id: 't-23',
        seq: 23,
        botId: 'bot-chief',
        botHandle: '@chief',
        botName: '研发主管',
        threadId: 'th-chief-home',
        childThreadId: 'sub-failed-timeout',
        title: 'Keel 手机端拍板',
        acceptanceCriteria: '',
        status: 'waiting',
        hasPendingDecision: true,
        createdBy: 'bot',
        createdAt: '2026-12-17T12:00:00Z',
        updatedAt: '2026-12-17T14:00:00Z',
      },
      // 2. Todo whose own threadId is a FAILED/TIMED-OUT subagent -> falls back to owning Bot's live home thread (#12)
      {
        id: 't-24',
        seq: 24,
        botId: 'bot-prd',
        botHandle: '@prd',
        botName: '需求评审官',
        threadId: 'sub-failed-timeout',
        title: '失败子会话关联的拍板',
        acceptanceCriteria: '',
        status: 'waiting',
        hasPendingDecision: true,
        createdBy: 'bot',
        createdAt: '2026-12-17T12:05:00Z',
        updatedAt: '2026-12-17T14:05:00Z',
      },
      // 3. Manual / unregistered botId on a normal repo thread -> indexes repo thread, NEVER botIds/countByBotId
      {
        id: 't-25',
        seq: 25,
        botId: 'bot-manual',
        botHandle: '',
        botName: '手动',
        threadId: 'th-repo-1',
        title: '普通项目线程拍板',
        acceptanceCriteria: '',
        status: 'todo',
        hasPendingDecision: true,
        createdBy: 'user',
        createdAt: '2026-12-17T12:10:00Z',
        updatedAt: '2026-12-17T14:10:00Z',
      },
      // 4. Cross-thread registered Bot todo on a repo thread -> indexes repo thread & Bot count, does NOT promote bot-ops to botIds
      {
        id: 't-26',
        seq: 26,
        botId: 'bot-ops',
        botHandle: '@ops-hk',
        botName: '运维官',
        threadId: 'th-repo-cross',
        title: '跨线程仓库拍板',
        acceptanceCriteria: '',
        status: 'in_progress',
        hasPendingDecision: true,
        createdBy: 'bot',
        createdAt: '2026-12-17T12:15:00Z',
        updatedAt: '2026-12-17T14:15:00Z',
      },
      // 5. Todo on an archived thread -> strictly excluded from Sidebar badges, threadIds & botIds
      {
        id: 't-27',
        seq: 27,
        botId: 'bot-arch',
        botHandle: '@arch',
        botName: '归档测试',
        threadId: 'th-archived-chat',
        title: '已归档线程拍板',
        acceptanceCriteria: '',
        status: 'waiting',
        hasPendingDecision: true,
        createdBy: 'bot',
        createdAt: '2026-12-17T12:20:00Z',
        updatedAt: '2026-12-17T14:20:00Z',
      },
      // 6. Non-Bot failed thread todo with no Bot fallback -> NEVER enters threadIds (#12)
      {
        id: 't-28',
        seq: 28,
        botId: 'bot-manual',
        botHandle: '',
        botName: '手动',
        threadId: 'th-failed-nonbot',
        title: '失败非Bot线程拍板',
        acceptanceCriteria: '',
        status: 'waiting',
        hasPendingDecision: true,
        createdBy: 'user',
        createdAt: '2026-12-17T12:25:00Z',
        updatedAt: '2026-12-17T14:25:00Z',
      },
    ],
    {
      bots,
      eligibleThreadIds,
      archivedThreadIds,
      excludedThreadIds,
    },
  );

  // Live threads indexed cleanly
  assert.equal(idx.threadIds.has('th-chief-home'), true);
  assert.equal(idx.threadIds.has('th-prd-home'), true);
  assert.equal(idx.threadIds.has('th-repo-1'), true);
  assert.equal(idx.threadIds.has('th-repo-cross'), true);

  // Failed/timed-out & archived threads NEVER enter threadIds (#12)
  assert.equal(idx.threadIds.has('sub-failed-timeout'), false);
  assert.equal(idx.threadIds.has('th-failed-nonbot'), false);
  assert.equal(idx.threadIds.has('th-archived-chat'), false);

  // Registered Bots counted; manual/archived Bots excluded
  assert.equal(idx.countByBotId.get('bot-chief'), 1);
  assert.equal(idx.countByBotId.get('bot-prd'), 1);
  assert.equal(idx.countByBotId.get('bot-ops'), 1);
  assert.equal(idx.countByBotId.has('bot-manual'), false);
  assert.equal(idx.countByBotId.has('bot-arch'), false);

  // botIds (decisionBotIds) includes home-targeted Bots, NEVER cross-thread repo Bot or archived Bot
  assert.equal(idx.botIds.has('bot-chief'), true);
  assert.equal(idx.botIds.has('bot-prd'), true);
  assert.equal(idx.botIds.has('bot-ops'), false);
  assert.equal(idx.botIds.has('bot-arch'), false);
  assert.equal(idx.botIds.has('bot-manual'), false);
});

test('structural invariants: pending-decision tab badge, quick filter, collapsed glow, GPU animations & thread-memory sync', () => {
  const rightStageSrc = fs.readFileSync('src/components/RightStage.tsx', 'utf8');
  assert.ok(
    rightStageSrc.includes('resolveTodoStageTabIndicator') &&
      rightStageSrc.includes('bt-stage-decision-pill') &&
      rightStageSrc.includes('bt-stage-decision-dot'),
    'RightStage.tsx must render amber pending-decision dot/pill on 事项 tab',
  );

  const panelSrc = fs.readFileSync('src/components/BotTodoStagePanel.tsx', 'utf8');
  assert.ok(
    panelSrc.includes("setStatusFilter('decision')") &&
      panelSrc.includes('bt-filter-pill-decision') &&
      panelSrc.includes('sortBotTodos') &&
      panelSrc.includes('filterBotTodosByStatus') &&
      panelSrc.includes('const navTodos = useMemo'),
    'BotTodoStagePanel.tsx must provide 待拍板 filter pill, pending-decision-first sorting, and filter-aware 1/N stepper',
  );

  const appSrc = fs.readFileSync('src/App.tsx', 'utf8');
  assert.ok(
    appSrc.includes('buildPendingDecisionTodoIndex') &&
      appSrc.includes('resolveCollapsedStageToggleIndicator') &&
      appSrc.includes('shouldClearSelectedTodoOnDecisionExpand') &&
      appSrc.includes('has-pending-decision') &&
      appSrc.includes('hasLivePendingTodo = Boolean(pendingTodo && !isFailedThread && !isSettledSubagent)') &&
      appSrc.includes("setRightStageThreadMemoryActiveTab(target.id, 'todo')") &&
      appSrc.includes('todoDecisionCountByThreadId={pendingDecisionTodoIndex.countByThreadId}'),
    'App.tsx must wire global pending-decision index with #12 guard, thread-memory sync, stale-selection clear & Sidebar props',
  );

  const todoCss = fs.readFileSync('src/styles/bot-todo-orca.css', 'utf8');
  assert.ok(
    todoCss.includes('.bt-stage-decision-pill') &&
      todoCss.includes('.bt-filter-pill-decision.has-pending') &&
      todoCss.includes('.stage-toggle-btn.has-pending-decision') &&
      todoCss.includes('.bt-stage-decision-dot') &&
      todoCss.includes('.bt-filter-decision-dot') &&
      todoCss.includes('.stage-toggle-badge.warn'),
    'bot-todo-orca.css must style static pending-decision pills, dots, and badges',
  );
  // Zero idle infinite pulse/breathe animations in bot-todo-orca.css (Wave 1-C)
  assert.equal(
    /bt-decision-pulse|bt-badge-breathe|bt-live-pulse|infinite/.test(todoCss),
    false,
    'bot-todo-orca.css must keep pending-decision/live dots strictly static with zero infinite CSS animations',
  );

  const sidebarCss = fs.readFileSync('src/styles/sidebar-orca.css', 'utf8');
  assert.ok(
    sidebarCss.includes('.sb-bot-decision-badge') &&
      sidebarCss.includes('.sb-todo-decision-pill') &&
      sidebarCss.includes('.rail-online-dot.decision'),
    'sidebar-orca.css must style Bot/thread/rail pending-decision indicators',
  );
  assert.equal(
    /sb-decision-pulse|sb-bot-live-pulse|sb-bot-halo|infinite/.test(sidebarCss),
    false,
    'sidebar-orca.css must keep Bot/decision indicators strictly static with zero infinite CSS animations',
  );
});

test('unread deliverable inbox data layer: predicate, Bot grouping, pinning order, and deliverable filter (Spec 2B M3)', () => {
  const makeTodo = (id, seq, status, extra = {}) => ({
    id,
    seq,
    botId: 'bot-chief',
    botHandle: '@chief',
    botName: '研发主管',
    threadId: 'chief-home',
    title: `事项 ${seq}`,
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

  const pendingDec = makeTodo('t-dec', 1, 'waiting', {
    hasPendingDecision: true,
    updatedAt: '2026-12-22T01:00:00Z',
  });
  const unreadOlder = makeTodo('t-deliv-old', 2, 'done', {
    deliverableUnread: true,
    closedAt: '2026-12-22T02:00:00Z',
    updatedAt: '2026-12-22T02:00:00Z',
  });
  const unreadNewer = makeTodo('t-deliv-new', 3, 'done', {
    botId: 'bot-dev-lead',
    deliverableUnread: true,
    closedAt: '2026-12-22T03:00:00Z',
    updatedAt: '2026-12-22T03:00:00Z',
  });
  const activeProg = makeTodo('t-prog', 4, 'in_progress', {
    updatedAt: '2026-12-22T05:00:00Z',
  });
  const readDone = makeTodo('t-read-done', 5, 'done', {
    deliverableUnread: false,
    closedAt: '2026-12-22T06:00:00Z',
    updatedAt: '2026-12-22T06:00:00Z',
  });
  // Open todo with stale deliverableUnread flag must NOT be treated as an unread deliverable
  const staleOpenDeliverable = makeTodo('t-stale-open', 6, 'todo', {
    deliverableUnread: true,
    updatedAt: '2026-12-22T04:00:00Z',
  });

  assert.equal(isUnreadDeliverableTodo(unreadNewer), true);
  assert.equal(isUnreadDeliverableTodo(readDone), false);
  assert.equal(isUnreadDeliverableTodo(staleOpenDeliverable), false);

  const list = [readDone, activeProg, unreadOlder, staleOpenDeliverable, unreadNewer, pendingDec];
  const summary = summarizeBotTodos(list);
  assert.deepEqual(summary, {
    total: 6,
    active: 3,
    closed: 3,
    pendingDecision: 1,
    unreadDeliverable: 2,
  });

  const byBot = unreadDeliverablesByBotId(list);
  assert.equal(byBot.get('bot-chief'), 1);
  assert.equal(byBot.get('bot-dev-lead'), 1);
  assert.equal(byBot.size, 2);

  // Ordering: pendingDecision -> unreadDeliverable (closedAt DESC) -> active (waiting/in_progress/todo) -> read done
  const sorted = sortBotTodos(list);
  assert.deepEqual(
    sorted.map((t) => t.id),
    ['t-dec', 't-deliv-new', 't-deliv-old', 't-prog', 't-stale-open', 't-read-done'],
  );

  // `deliverable` filter returns ONLY unread completed deliverables
  assert.deepEqual(
    filterBotTodosByStatus(sorted, 'deliverable').map((t) => t.id),
    ['t-deliv-new', 't-deliv-old'],
  );
});

test('structural invariants: pinned Deliverable Card, 2000ms auto-read, TriageInbox deliverables, ChildThread retry, Disk SOUL & 3-step BotCreateModal', () => {
  const todoPanelSrc = fs.readFileSync('src/components/BotTodoStagePanel.tsx', 'utf8');
  assert.ok(
    todoPanelSrc.includes('export const DELIVERABLE_AUTO_READ_DELAY_MS = 2000;') &&
      todoPanelSrc.includes('bt-deliverable-card') &&
      todoPanelSrc.includes('markBotTodoDeliverableRead') &&
      todoPanelSrc.includes('wakeBotTodo') &&
      todoPanelSrc.includes('CLOSE_GUARD_BLOCKED') &&
      todoPanelSrc.includes('强制取消') &&
      todoPanelSrc.includes("link.kind === 'chat_anchor'") &&
      todoPanelSrc.includes('markingInFlightRef') &&
      todoPanelSrc.includes('bt-assignee-select') &&
      todoPanelSrc.includes('PackageCheck'),
    'BotTodoStagePanel must implement pinned deliverable card, 2000ms auto-mark-read, link click mark-read, chat_anchor routing, reassign/wake, and status-preserving close guard UI',
  );
  assert.equal(todoPanelSrc.includes('kubai-icons'), false);

  const triageSrc = fs.readFileSync('src/components/TriageInboxPopover.tsx', 'utf8');
  assert.ok(
    triageSrc.includes("kind === 'todo_deliverable'") &&
      triageSrc.includes('onMarkTodoDeliverableRead') &&
      triageSrc.includes('ipc.markBotTodoDeliverableRead') &&
      triageSrc.includes("s === 'silent_ok'") &&
      triageSrc.includes("s === 'skipped_precheck'") &&
      triageSrc.includes("s === 'circuit_open'") &&
      triageSrc.includes('PackageCheck'),
    'TriageInboxPopover must prioritize unread todo_deliverable items, support direct IPC deliverable mark-read fallback, and normalize silent_ok/skipped_precheck/circuit_open statuses',
  );

  const childPanelSrc = fs.readFileSync('src/components/ChildThreadStagePanel.tsx', 'utf8');
  assert.ok(
    childPanelSrc.includes('retryDelegatedChild') &&
      childPanelSrc.includes('原址重试') &&
      childPanelSrc.includes("status === 'interrupted'") &&
      childPanelSrc.includes('RotateCw'),
    'ChildThreadStagePanel must expose in-place retry button and interrupted status pill',
  );

  const botDetailSrc = fs.readFileSync('src/components/BotDetailPane.tsx', 'utf8');
  assert.ok(
    botDetailSrc.includes('readBotDiskProfile') &&
      botDetailSrc.includes('saveBotDiskProfile') &&
      botDetailSrc.includes('configJson: JSON.stringify(nextConfig)') &&
      botDetailSrc.includes('soulDirtyRef') &&
      botDetailSrc.includes('autoDirtyRef') &&
      botDetailSrc.includes('resetCircuit: true') &&
      botDetailSrc.includes('COMMON_IANA_TIMEZONES') &&
      botDetailSrc.includes('SOUL.md 权威人设正文'),
    'BotDetailPane must sync authoritative disk SOUL.md & configJson, protect unsaved drafts during patrol refresh, and support circuit_open recovery',
  );

  const botCreateSrc = fs.readFileSync('src/components/BotCreateModal.tsx', 'utf8');
  assert.ok(
    botCreateSrc.includes('saveBotDiskProfile') &&
      botCreateSrc.includes('configJson: JSON.stringify(finalConfig)') &&
      botCreateSrc.includes('if (cancelled || !profile) return;') &&
      botCreateSrc.includes('SOUL.md 权威人设正文') &&
      botCreateSrc.includes('高级配置：权限审批、专属记忆、定时触发与工作区工具'),
    'BotCreateModal must slim first screen to 3 steps, edit single SOUL.md with cleanup guard & configJson sync, and fold advanced controls',
  );

  const templatesSrc = fs.readFileSync('src/data/botTemplates.ts', 'utf8');
  assert.ok(
    templatesSrc.includes('resolution_summary') && templatesSrc.includes('keel://todo/<seq>'),
    'Supervisor bot template must mandate resolution_summary deliverable writing and concise closing links',
  );
});

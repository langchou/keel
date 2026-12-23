import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {
  buildSlashCatalog,
  detectSlashArgTrigger,
  HIDDEN_TUI_ACP_COMMANDS,
  HOST_OWNED_SLASH_COMMANDS,
  isPathWord,
  KEEL_BUILTIN_SLASH_COMMANDS,
  matchModelAndEffortFromQuery,
  resolveKeelSlashCommand,
  resolveSlashSelectionBehavior,
  ruleEntriesToSkillCandidates,
} from '../src/lib/slashCommands.ts';

test('M1-AC1: built-in slash catalog drops /checkpoint & /commit, hides /delegate, omits redundant 内置 badge, and filters TUI/host-owned ACP commands', () => {
  const builtinNames = KEEL_BUILTIN_SLASH_COMMANDS.map((c) => c.name);
  assert.equal(builtinNames.includes('checkpoint'), false, '/checkpoint must be removed');
  assert.equal(builtinNames.includes('commit'), false, '/commit must be removed');
  assert.equal(builtinNames.includes('delegate'), false, '/delegate must be folded out of menu');

  for (const required of ['btw', 'plan', 'compact', 'clear', 'model', 'fork', 'review', 'handoff', 'swarm', 'group']) {
    assert.ok(builtinNames.includes(required), `missing required command /${required}`);
  }
  for (const cmd of KEEL_BUILTIN_SLASH_COMMANDS) {
    assert.equal(cmd.badge, undefined, `built-in /${cmd.name} must not render redundant 内置 badge`);
  }

  // Filter TUI commands and host-owned duplicates from ACP engine commands
  const acpFromEngine = [
    { name: 'exit', description: 'quit cli' },
    { name: 'quit', description: 'quit cli' },
    { name: 'login', description: 'tui login' },
    { name: 'logout', description: 'tui logout' },
    { name: 'vim', description: 'toggle vim' },
    { name: 'theme', description: 'change theme' },
    { name: 'terminal-setup', description: 'setup' },
    { name: 'ide', description: 'ide' },
    { name: 'setup', description: 'setup' },
    { name: 'restart', description: 'restart' },
    { name: 'clear', description: 'engine clear (must be blocked by host)' },
    { name: 'fork', description: 'engine fork (must be blocked by host)' },
    { name: 'goal', description: 'run overnight goal', inputHint: '<goal>' },
    { name: 'grill-me', description: 'interview alignment' },
  ];

  const skills = ruleEntriesToSkillCandidates(
    [
      {
        id: 'ws:skill:review',
        name: 'code-review',
        kind: 'skill',
        scope: 'workspace',
        path: '/repo/.agents/skills/code-review/SKILL.md',
        relativePath: 'code-review/SKILL.md',
        exists: true,
        description: 'Workspace code review skill',
        sizeBytes: 512,
        sourceLabel: '.agents/skills',
      },
      {
        id: 'global:skill:deploy',
        name: 'deploy-helper',
        kind: 'skill',
        scope: 'global',
        path: '/home/.agents/skills/deploy-helper/SKILL.md',
        relativePath: 'deploy-helper/SKILL.md',
        exists: true,
        description: 'Personal deploy helper',
        sizeBytes: 256,
        sourceLabel: '~/.agents/skills',
      },
    ],
    ['bot-special'],
  );

  const catalog = buildSlashCatalog(acpFromEngine, {
    includeBuiltins: true,
    hasGitRepo: true,
    swarmInstalled: true,
    localSkills: skills,
  });

  for (const tui of HIDDEN_TUI_ACP_COMMANDS) {
    assert.equal(
      catalog.some((c) => c.name.toLowerCase() === tui),
      false,
      `TUI command /${tui} must be filtered`,
    );
  }
  assert.ok(HOST_OWNED_SLASH_COMMANDS.has('clear'));
  assert.ok(HOST_OWNED_SLASH_COMMANDS.has('fork'));

  // Host-owned clear/fork appear only once (as builtin, never as ACP duplicate)
  assert.equal(catalog.filter((c) => c.name === 'clear').length, 1);
  assert.equal(catalog.find((c) => c.name === 'clear')?.source, 'builtin');
  assert.equal(catalog.filter((c) => c.name === 'fork').length, 1);

  // Legitimate engine commands pass through in group 3 with ACP badge
  const goalCmd = catalog.find((c) => c.name === 'goal');
  assert.ok(goalCmd);
  assert.equal(goalCmd.source, 'acp');
  assert.equal(goalCmd.group, 'engine_skill');
  assert.equal(goalCmd.badge, 'ACP');

  // Pre-scanned skills exposed as /skill:<name> with scope badges
  const wsSkill = catalog.find((c) => c.name === 'skill:code-review');
  const botSkill = catalog.find((c) => c.name === 'skill:bot-special');
  const globalSkill = catalog.find((c) => c.name === 'skill:deploy-helper');
  assert.equal(wsSkill?.badge, '项目技能');
  assert.equal(botSkill?.badge, 'Bot 技能');
  assert.equal(globalSkill?.badge, '个人技能');

  // Non-Git space hides /review and /rewind automatically
  const noGitCatalog = buildSlashCatalog([], { hasGitRepo: false });
  assert.equal(noGitCatalog.some((c) => c.name === 'review'), false);
  assert.equal(noGitCatalog.some((c) => c.name === 'rewind'), false);
});

test('isPathWord prevents filesystem paths from triggering slash menu while preserving valid slash commands', () => {
  assert.equal(isPathWord('/src/App.tsx'), true);
  assert.equal(isPathWord('/Users/example/code/project'), true);
  assert.equal(isPathWord('//comment'), true);

  assert.equal(isPathWord('/compact'), false);
  assert.equal(isPathWord('/btw'), false);
  assert.equal(isPathWord('/skill:review'), false);
  assert.equal(isPathWord('/grill-me'), false);
  assert.equal(isPathWord('src/App.tsx'), false);
});

test('Tab vs Enter selection behavior distinguishes zero-arg, optional-arg, and required-arg slash commands', () => {
  const clearCmd = KEEL_BUILTIN_SLASH_COMMANDS.find((c) => c.name === 'clear');
  const planCmd = KEEL_BUILTIN_SLASH_COMMANDS.find((c) => c.name === 'plan');
  const btwCmd = KEEL_BUILTIN_SLASH_COMMANDS.find((c) => c.name === 'btw');
  assert.ok(clearCmd && planCmd && btwCmd);

  assert.equal(resolveSlashSelectionBehavior(clearCmd, 'Enter'), 'execute_now');
  assert.equal(resolveSlashSelectionBehavior(clearCmd, 'Click'), 'execute_now');
  assert.equal(resolveSlashSelectionBehavior(clearCmd, 'Tab'), 'complete_for_args');

  assert.equal(resolveSlashSelectionBehavior(planCmd, 'Enter'), 'execute_now');
  assert.equal(resolveSlashSelectionBehavior(planCmd, 'Tab'), 'complete_for_args');

  assert.equal(resolveSlashSelectionBehavior(btwCmd, 'Enter'), 'complete_for_args');
  assert.equal(resolveSlashSelectionBehavior(btwCmd, 'Tab'), 'complete_for_args');
});

test('M1-AC2 & M1-AC3: resolveKeelSlashCommand short-circuits local actions before draft materialization and preserves attachments', () => {
  // Local commands must NOT materialize empty draft into garbage "/xxx" thread and MUST preserve attachments
  for (const input of [
    '/clear',
    '/btw 这个报错是什么原因',
    '/side 帮我解释一下',
    '/plan',
    '/plan on',
    '/plan off',
    '/compact',
    '/compact 保留 API 契约',
    '/model',
    '/model sonnet high',
    '/fork',
    '/rewind',
    '/new',
    '/retry',
    '/handoff @dev-lead',
    '/delegate 写单测',
    '/group 架构评审',
  ]) {
    const resolved = resolveKeelSlashCommand(input);
    assert.ok(resolved, `expected resolved action for ${input}`);
    assert.equal(
      resolved.requiresMaterializedThread,
      false,
      `${input} must not materialize blank draft`,
    );
    assert.equal(
      resolved.preserveAttachments,
      true,
      `${input} must preserve unsent attachments`,
    );
  }

  // `/btw` & `/side` both resolve to `btw`
  const btw1 = resolveKeelSlashCommand('/btw 测试问题');
  const btw2 = resolveKeelSlashCommand('/side 测试问题');
  assert.equal(btw1?.kind, 'btw');
  assert.equal(btw2?.kind, 'btw');
  assert.equal(btw1?.kind === 'btw' && btw1.question, '测试问题');

  // Prompt-sending commands require materialized thread
  const reviewNoArg = resolveKeelSlashCommand('/review');
  assert.deepEqual(reviewNoArg, {
    kind: 'review',
    target: null,
    requiresMaterializedThread: true,
    preserveAttachments: false,
  });

  const planWithGoal = resolveKeelSlashCommand('/plan 设计登录鉴权');
  assert.equal(planWithGoal?.kind, 'plan');
  assert.equal(planWithGoal?.requiresMaterializedThread, true);
  assert.equal(planWithGoal?.kind === 'plan' && planWithGoal.goal, '设计登录鉴权');

  const skillCmd = resolveKeelSlashCommand('/skill:audit src/acp');
  assert.deepEqual(skillCmd, {
    kind: 'skill',
    skillName: 'audit',
    args: 'src/acp',
    requiresMaterializedThread: true,
    preserveAttachments: false,
  });

  // Path input is NEVER treated as slash command
  assert.equal(resolveKeelSlashCommand('/src/App.tsx 请看一下'), null);
  // Dropped commands are NOT intercepted as local client actions
  assert.equal(resolveKeelSlashCommand('/checkpoint save'), null);
  assert.equal(resolveKeelSlashCommand('/commit fix bug'), null);
});

test('/model query matcher handles direct model, effort-only, combined, and picker-prefill cases', () => {
  const options = [
    {
      id: 'model',
      name: 'Model',
      category: 'model',
      currentValue: 'claude-sonnet-4',
      options: [
        { value: 'claude-sonnet-4', name: 'Claude Sonnet 4' },
        { value: 'claude-opus-4', name: 'Claude Opus 4' },
        { value: 'gemini-3-pro', name: 'Gemini 3 Pro' },
      ],
    },
    {
      id: 'effort',
      name: 'Thinking Effort',
      category: 'effort',
      currentValue: 'medium',
      options: [
        { value: 'low', name: 'Low' },
        { value: 'medium', name: 'Medium' },
        { value: 'high', name: 'High' },
        { value: 'xhigh', name: 'XHigh' },
      ],
    },
  ];

  // Empty -> open picker
  assert.equal(matchModelAndEffortFromQuery('', options).openPickerWithSearch, '');

  // Effort-only switch
  const effOnly = matchModelAndEffortFromQuery('xhigh', options);
  assert.equal(effOnly.effortValue, 'xhigh');
  assert.equal(effOnly.openPickerWithSearch, null);

  // Unique model + effort combined switch
  const combined = matchModelAndEffortFromQuery('opus high', options);
  assert.equal(combined.modelValue, 'claude-opus-4');
  assert.equal(combined.effortValue, 'high');
  assert.equal(combined.openPickerWithSearch, null);

  // Ambiguous query -> open picker prefilled with search query
  const ambiguous = matchModelAndEffortFromQuery('claude', options);
  assert.equal(ambiguous.openPickerWithSearch, 'claude');

  // Secondary inline arg trigger detection
  assert.deepEqual(detectSlashArgTrigger('/model son'), {
    command: 'model',
    argStart: 7,
    argEnd: 10,
    query: 'son',
  });
  assert.deepEqual(detectSlashArgTrigger('/handoff @dev'), {
    command: 'handoff',
    argStart: 9,
    argEnd: 13,
    query: '@dev',
  });
  assert.equal(detectSlashArgTrigger('/clear '), null);
});

test('W3-AC2 & M1 source guardrails: pre-materialization intercept, no QueuedFloatingPill/textarea/30s timer, 500ms Stop guard, 0 Emoji', () => {
  const appSrc = fs.readFileSync(new URL('../src/App.tsx', import.meta.url), 'utf8');
  const queueSrc = fs.readFileSync(
    new URL('../src/components/QueuedMessagesFeed.tsx', import.meta.url),
    'utf8',
  );
  const composerSrc = fs.readFileSync(
    new URL('../src/components/Composer.tsx', import.meta.url),
    'utf8',
  );

  // App.tsx resolves Keel slash commands BEFORE shouldMaterializeDraft
  const resolveIdx = appSrc.indexOf('const slashAction = resolveKeelSlashCommand(clean);');
  const materializeIdx = appSrc.indexOf('const shouldMaterializeDraft =');
  assert.ok(
    resolveIdx > 0 && materializeIdx > resolveIdx,
    'resolveKeelSlashCommand must run before shouldMaterializeDraft',
  );

  // Wave 3B QueuedMessagesFeed: 0 QueuedFloatingPill, 0 textarea, 0 30_000 interval, max 3 visible cards
  assert.equal(queueSrc.includes('QueuedFloatingPill'), false);
  assert.equal(queueSrc.includes('<textarea'), false);
  assert.equal(queueSrc.includes('30_000'), false);
  assert.ok(queueSrc.includes('MAX_VISIBLE_QUEUED_CARDS = 3'));

  // Wave 3B Composer: 500ms stop guard, ±16px hysteresis, Draft Stash, threshold context meter, default-hidden shield
  assert.ok(composerSrc.includes('STOP_LANDED_CLICK_GUARD_MS = 500'));
  assert.ok(composerSrc.includes('CONTEXT_STRIP_COMPACT_ENTER_PX = 476'));
  assert.ok(composerSrc.includes('CONTEXT_STRIP_COMPACT_EXIT_PX = 508'));
  assert.ok(composerSrc.includes('if (pct < 60 && !open) return null;'));
  assert.ok(composerSrc.includes('const isCritical = pct >= 85;'));
  assert.ok(composerSrc.includes("effectivePermissionMode !== 'supervised'"));
  assert.ok(composerSrc.includes('handleToggleDraftStash'));

  // Zero decorative Emoji in new/modified UI modules (plain text arrows like ↗/↑ are allowed)
  const emojiRe = /\p{Emoji_Presentation}|\p{Extended_Pictographic}\uFE0F/u;
  for (const relPath of [
    '../src/lib/slashCommands.ts',
    '../src/lib/contextMentions.ts',
    '../src/components/QueuedMessagesFeed.tsx',
    '../src/components/ComposerMentionsPopover.tsx',
    '../src/components/Composer.tsx',
  ]) {
    const content = fs.readFileSync(new URL(relPath, import.meta.url), 'utf8');
    assert.equal(emojiRe.test(content), false, `Decorative Emoji found in ${relPath}`);
  }
});

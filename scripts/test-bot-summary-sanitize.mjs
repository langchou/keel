import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { performance } from 'node:perf_hooks';
import {
  composeSoulMarkdown,
  extractBotPurpose,
  formatBotSettingsSubtitle,
  formatBotSummary,
  hasBotMetadataComment,
  mergeSharedBotQuickEditDescription,
  parseBotOrcaConfig,
  serializeBotDescription,
  stripBotMetadataComments,
} from '../src/data/botTemplates.ts';

function makeBot(overrides = {}) {
  return {
    id: 'bot-chief',
    name: '研发主管',
    handle: '@chief',
    description: '',
    hostNodeId: 'local',
    hostNodeName: 'workstation-01',
    engine: 'AGY',
    modelId: 'gemini-4-neon',
    effort: 'xhigh',
    scheduleCron: null,
    status: 'online',
    scopeSummary: '全局工作区',
    threadId: null,
    lastRunAt: null,
    lastSummary: null,
    createdAt: '2026-12-17T00:00:00Z',
    updatedAt: '2026-12-17T00:00:00Z',
    ...overrides,
  };
}

test('strips complete v1 metadata comment with multiline SOUL instructions', () => {
  const purpose =
    '作为单一主入口统筹多个本地仓库、专职 Bot 与 Mesh 远端设备，负责拆解需求、隔离派发并汇总交付结果。';
  const payload = JSON.stringify({
    templateId: 'supervisor',
    purpose,
    watches: '已接入的所有本地 Git 仓库、在册专职 Bot、在线 Mesh 节点',
    does: '先盘点仓库状态，再通过 Worktree 隔离派发',
    reports: '先给出简明总控结论与任务状态表',
    instructions:
      '# 研发主管 (SOUL.md)\n\n作为用户的单一工作流主控入口。\n\n## 协作原则\n- `isolation: "worktree"`',
    memoryEnabled: true,
    memoryScope: 'global',
    memoryProjects: 'all',
    boundRepos: [],
    triggerKind: 'manual',
    schedulePreset: 'daily',
    scheduleTime: '09:30',
    scheduleDay: 1,
    scheduleCron: '',
    eventTriggers: [],
    precheckCmd: '',
    runsIn: 'home_chat',
    resultsTo: 'home_chat',
    permissionMode: 'auto',
    mcpTools: [],
    skills: ['跨仓任务拆解', 'Worktree 隔离派发'],
  });
  const raw = `${purpose} <!--keel-orca-bot:v1:${payload}-->`;

  assert.equal(hasBotMetadataComment(raw), true);
  assert.equal(stripBotMetadataComments(raw), purpose);
  assert.equal(extractBotPurpose(raw), purpose);
  assert.equal(formatBotSummary(raw), purpose);
  assert.equal(formatBotSummary(raw).includes('keel-orca-bot'), false);
  assert.equal(formatBotSummary(raw).includes('instructions'), false);
});

test('handles unversioned, v0/v2/v12, uppercase, empty object, whitespace, and multiple blocks', () => {
  // Backend mcp_hub/tests.rs unversioned format
  const unversioned =
    '代码安全审查 <!--keel-orca-bot:{"purpose":"专注安全与回归审查","boundRepos":["alpha"]}-->';
  assert.equal(hasBotMetadataComment(unversioned), true);
  assert.equal(stripBotMetadataComments(unversioned), '代码安全审查');
  assert.equal(extractBotPurpose(unversioned), '代码安全审查');
  const parsedUnversioned = parseBotOrcaConfig(makeBot({ description: unversioned }));
  assert.deepEqual(parsedUnversioned.boundRepos, ['alpha']);

  const versioned =
    '第一段职责 <!-- keel-orca-bot:v2: {"templateId":"architect","purpose":"内嵌职责"} --> 补充说明 <!--KEEL-ORCA-BOT:V12:{"extra":1}--> <!--keel-orca-bot:v0:{}-->';
  assert.equal(stripBotMetadataComments(versioned), '第一段职责 补充说明');
  assert.equal(extractBotPurpose(versioned), '第一段职责 补充说明');
  assert.equal(formatBotSummary(versioned), '第一段职责 补充说明');

  // Closing Chinese punctuation directly after comment should not gain stray space
  assert.equal(stripBotMetadataComments('负责巡检<!--keel-orca-bot:v1:{}-->。'), '负责巡检。');
});

test('preserves JSON containing --> arrows and escaped quotes inside instructions strings', () => {
  const raw =
    '流程图架构师\n<!--keel-orca-bot:v1:{"templateId":"architect","purpose":"流程图架构师","instructions":"Step A --> Step B \\\\\\"quoted\\\\\\" --> Step C","skills":["mermaid"]}-->';
  assert.equal(stripBotMetadataComments(raw), '流程图架构师');
  assert.equal(extractBotPurpose(raw), '流程图架构师');

  const parsed = parseBotOrcaConfig(makeBot({ description: raw }));
  assert.equal(parsed.templateId, 'architect');
  assert.equal(parsed.purpose, '流程图架构师');
  assert.equal(parsed.instructions, 'Step A --> Step B \\"quoted\\" --> Step C');
  assert.deepEqual(parsed.skills, ['mermaid']);
});

test('strips truncated prefixes, malformed blocks, non-object JSON arrays, and never swallows trailing prose or ordinary comments', () => {
  // P1-1: truncated prefixes
  assert.equal(stripBotMetadataComments('负责巡检 <!--keel-orca-bot:v1'), '负责巡检');
  assert.equal(stripBotMetadataComments('负责巡检 <!--keel-orca-bot:v'), '负责巡检');
  assert.equal(stripBotMetadataComments('负责巡检 <!--keel-orca-bot:'), '负责巡检');
  assert.equal(stripBotMetadataComments('负责巡检 <!--keel-orca-bot'), '负责巡检');
  assert.equal(stripBotMetadataComments('负责巡检 <!--keel-orca-bot -->'), '负责巡检');

  // P0-1 regression: malformed closed block followed by prose containing `}` must NEVER swallow prose
  assert.equal(
    stripBotMetadataComments('前文 <!--keel-orca-bot:v1:{broken--> 正文代码: const x = 1; } 后续正文'),
    '前文 正文代码: const x = 1; } 后续正文',
  );

  // P1-1 regression: valid JSON missing `-->` must NOT swallow following prose or ordinary HTML comments
  assert.equal(
    stripBotMetadataComments(
      '前文 <!--keel-orca-bot:v1:{"purpose":"职责"} 正常正文 <!-- 正常非bot注释 --> 结尾',
    ),
    '前文 正常正文 <!-- 正常非bot注释 --> 结尾',
  );
  assert.equal(stripBotMetadataComments('A <!--keel-orca-bot:v1:{"a":1} B'), 'A B');

  // P1-1 regression: non-object JSON array/string payloads & missing `-->` boundaries
  assert.equal(
    stripBotMetadataComments('前文 <!--keel-orca-bot:v1:["a --> b"]--> 后文'),
    '前文 后文',
  );
  assert.equal(
    stripBotMetadataComments('前文 <!--keel-orca-bot:v1:["a"] 正常正文 <!-- keep me --> 结尾'),
    '前文 正常正文 <!-- keep me --> 结尾',
  );
  assert.equal(
    stripBotMetadataComments('前文 <!--keel-orca-bot:v1:"abc" 正常正文'),
    '前文 正常正文',
  );
  assert.equal(
    stripBotMetadataComments('前文 <!--keel-orca-bot:v1:[broken <!-- keep me --> 结尾'),
    '前文 <!-- keep me --> 结尾',
  );

  // Round-2 P1-2: Subcase A unclosed `{` followed by ordinary HTML comment or valid metadata block
  assert.equal(
    stripBotMetadataComments('前文 <!--keel-orca-bot:v1:{broken <!-- keep me --> 尾部'),
    '前文 <!-- keep me --> 尾部',
  );
  const brokenThenValid =
    '<!--keel-orca-bot:v1:{broken <!--keel-orca-bot:v1:{"purpose":"真实职责","instructions":"SOUL"}-->';
  assert.equal(extractBotPurpose(brokenThenValid), '真实职责');
  assert.equal(parseBotOrcaConfig(makeBot({ description: brokenThenValid })).instructions, 'SOUL');

  // Truncated JSON object reaching EOF (with or without `-->` inside unclosed string)
  const truncatedPlain =
    '负责线上巡检 <!--keel-orca-bot:v1:{"templateId":"server-ops","instructions":"# 很长的未闭合内容';
  assert.equal(stripBotMetadataComments(truncatedPlain), '负责线上巡检');
  assert.equal(extractBotPurpose(truncatedPlain), '负责线上巡检');

  const truncatedWithArrowInString =
    '负责发布验证 <!--keel-orca-bot:v1:{"instructions":"build --> test --> deploy';
  assert.equal(stripBotMetadataComments(truncatedWithArrowInString), '负责发布验证');
  assert.equal(formatBotSummary(truncatedWithArrowInString).includes('deploy'), false);

  // Ordinary non-bot HTML comments stay untouched
  assert.equal(
    stripBotMetadataComments('普通文本 <!-- keep me --> 与 <!--keel-orca-bot-other: foo-->'),
    '普通文本 <!-- keep me --> 与 <!--keel-orca-bot-other: foo-->',
  );

  // Malformed non-JSON comments
  assert.equal(stripBotMetadataComments('前文 <!--keel-orca-bot:v1:corrupted-payload--> 后文'), '前文 后文');
  assert.equal(stripBotMetadataComments('前文 <!--keel-orca-bot:v1:corrupted-payload'), '前文');
  assert.equal(stripBotMetadataComments('前文 <!--keel-orca-bot:v2:{broken json--> 后文'), '前文 后文');
  assert.equal(
    stripBotMetadataComments('前文 <!--keel-orca-bot:v1:broken <!-- keep me --> 尾部'),
    '前文 <!-- keep me --> 尾部',
  );
});

test('P0/P1 performance invariants: linear O(N) on adversarial Subcase A/C inputs & zero ReDoS on trailing punctuation', () => {
  const cases = [
    ['4000 unclosed-brace blocks', () => stripBotMetadataComments('<!--keel-orca-bot:v1:{x-->'.repeat(4000)), ''],
    ['8000 unclosed Subcase C blocks', () => stripBotMetadataComments('<!--keel-orca-bot:v1:x'.repeat(8000)), ''],
    ['8000 unclosed Subcase C with trailing -->', () => stripBotMetadataComments(`${'<!--keel-orca-bot:v1:x'.repeat(4000)}-->`), ''],
    ['10000 truncated version prefixes', () => stripBotMetadataComments('<!--keel-orca-bot:v1'.repeat(10000)), ''],
    ['4000 unclosed Subcase C via extractBotPurpose', () => extractBotPurpose('<!--keel-orca-bot:v1:x'.repeat(4000)), ''],
    ['20000 hyphens truncation without ReDoS', () => formatBotSummary(`${'-'.repeat(20000)}xyz`, { maxChars: 20002 }), `${'-'.repeat(20000)}x…`],
  ];

  for (const [label, fn, expected] of cases) {
    const start = performance.now();
    const actual = fn();
    const elapsedMs = performance.now() - start;
    assert.equal(actual, expected, `${label} output mismatch`);
    assert.ok(
      elapsedMs < 80,
      `${label} exceeded 80ms budget: ${elapsedMs.toFixed(2)}ms`,
    );
  }
});

test('runtime non-string inputs and empty scheduleTime fallback never throw', () => {
  assert.equal(hasBotMetadataComment(123), false);
  assert.equal(hasBotMetadataComment({}), false);
  assert.equal(stripBotMetadataComments(123), '');
  assert.equal(extractBotPurpose(123), '');
  assert.equal(formatBotSummary(123, { fallback: '兜底' }), '兜底');

  const dirtySubtitle = formatBotSettingsSubtitle({
    hostNodeName: 123,
    modelId: 456,
    engine: 'AGY',
    description: 789,
  });
  assert.equal(dirtySubtitle.text, '本机 · AGY');

  const dirtyBotCfg = parseBotOrcaConfig(makeBot({ description: 123, scheduleCron: 456 }));
  assert.equal(dirtyBotCfg.purpose, '');
  assert.equal(dirtyBotCfg.scheduleCron, '');

  // P2-2: explicit empty scheduleTime falls back to inferredSchedule.time
  const emptyScheduleTimeCfg = parseBotOrcaConfig(
    makeBot({
      description:
        '<!--keel-orca-bot:v1:{"triggerKind":"schedule","schedulePreset":"daily","scheduleTime":"","scheduleCron":"0 9 * * *"}-->',
    }),
  );
  assert.equal(emptyScheduleTimeCfg.scheduleTime, '09:00');
});

test('aligns purpose precedence, falls back to JSON purpose, and guards parseBotOrcaConfig against dirty field types', () => {
  const onlyComment =
    '<!--keel-orca-bot:v1:{"templateId":"pr-review","purpose":"专注性能与正确性审查","instructions":"SOUL"}-->';
  assert.equal(stripBotMetadataComments(onlyComment), '');
  assert.equal(extractBotPurpose(onlyComment), '专注性能与正确性审查');
  assert.equal(formatBotSummary(onlyComment), '专注性能与正确性审查');

  const nestedPolluted =
    '<!--keel-orca-bot:v1:{"templateId":"custom","purpose":"外层干净职责 <!--keel-orca-bot:v1:{\\"x\\":1}-->"}-->';
  assert.equal(extractBotPurpose(nestedPolluted), '外层干净职责');
  assert.equal(parseBotOrcaConfig(makeBot({ description: nestedPolluted })).purpose, '外层干净职责');

  // P1-2: Outer visible text precedence matches between extractBotPurpose and parseBotOrcaConfig
  const diverged = '外层新职责\n<!--keel-orca-bot:v1:{"purpose":"内层旧职责"}-->';
  assert.equal(extractBotPurpose(diverged), '外层新职责');
  assert.equal(parseBotOrcaConfig(makeBot({ description: diverged })).purpose, '外层新职责');

  // P1-2: Dirty non-string JSON field types never crash parseBotOrcaConfig or composeSoulMarkdown
  const dirtyTypes =
    '<!--keel-orca-bot:v1:{"templateId":"bogus","purpose":456,"instructions":123,"watches":999,"does":null,"reports":[],"scheduleCron":789,"skills":["ok",42,null],"boundRepos":[1,"repo-a"]}-->';
  const cfg = parseBotOrcaConfig(makeBot({ description: dirtyTypes }));
  assert.equal(cfg.templateId, 'custom');
  assert.equal(cfg.purpose, '');
  assert.equal(cfg.instructions, '');
  assert.equal(cfg.watches, '');
  assert.equal(cfg.scheduleCron, '');
  assert.deepEqual(cfg.skills, ['ok']);
  assert.deepEqual(cfg.boundRepos, ['repo-a']);
  assert.equal(typeof composeSoulMarkdown('研发主管', cfg), 'string');
});

test('normalizes multiline descriptions, plain text, empty values, word-boundary and grapheme-safe truncation', () => {
  const multiline =
    '  第一行核心职责\r\n\r\n\t第二行补充能力   第三段说明 \n<!--keel-orca-bot:v1:{"purpose":"ignored"}-->';
  assert.equal(formatBotSummary(multiline), '第一行核心职责 第二行补充能力 第三段说明');

  assert.equal(formatBotSummary('纯文本描述，不含任何元数据注释。'), '纯文本描述，不含任何元数据注释。');
  assert.equal(formatBotSummary('   '), '');
  assert.equal(formatBotSummary(null, { fallback: '暂无简介' }), '暂无简介');
  assert.equal(formatBotSummary(undefined), '');

  // Truncation with trailing punctuation cleanup & length cap
  const longText = '一二三四五六七八，九十十一十二十三';
  const cut = formatBotSummary(longText, { maxChars: 10 });
  assert.equal(Array.from(cut).length <= 10, true);
  assert.equal(cut, '一二三四五六七八…');

  // P1-6 regression: space right at the cut point must NOT chop the preceding complete word
  assert.equal(formatBotSummary('hello_world_123 foo bar', { maxChars: 21 }), 'hello_world_123 foo…');
  // Mid-word cut still backs off cleanly to previous space
  assert.equal(formatBotSummary('hello world123456789', { maxChars: 10 }), 'hello…');

  // Surrogate pair & ZWJ grapheme cluster safety (P2-3)
  assert.equal(formatBotSummary('😀😁😂😃😄', { maxChars: 3 }), '😀😁…');
  assert.equal(formatBotSummary('👨‍💻 运维助手', { maxChars: 3 }), '👨‍💻…');
  assert.equal(formatBotSummary('abcdef', { maxChars: 1 }), '…');
  assert.equal(formatBotSummary('abcdef', { maxChars: 0 }), '');
});

test('serializeBotDescription and SharedBotsView quick-edit merge keep metadata and scheduleCron synchronized', () => {
  const baseCfg = {
    ...parseBotOrcaConfig(makeBot()),
    templateId: 'server-ops',
    purpose: '干净职责 <!--keel-orca-bot:v1:{"nested":true}-->',
    instructions: '# Ops SOUL',
    triggerKind: 'schedule',
    scheduleCron: '0 9 * * *',
    skills: ['巡检'],
  };
  const serialized = serializeBotDescription(baseCfg);
  assert.equal(extractBotPurpose(serialized), '干净职责');
  assert.equal((serialized.match(/<!--keel-orca-bot:v1:/g) ?? []).length, 1);

  // P1-3: Editing a v1 Bot in SharedBotsView updates scheduleCron & triggerKind inside metadata
  const existingBot = makeBot({
    description: serialized,
    scheduleCron: '0 9 * * *',
  });
  const updatedWithNewCron = mergeSharedBotQuickEditDescription(
    existingBot,
    '更新后的职责 <!--keel-orca-bot:v1:{"injected":1}-->',
    '*/15 * * * *',
  );
  const parsedNewCron = parseBotOrcaConfig(
    makeBot({ description: updatedWithNewCron, scheduleCron: '*/15 * * * *' }),
  );
  assert.equal(parsedNewCron.purpose, '更新后的职责');
  assert.equal(parsedNewCron.instructions, '# Ops SOUL');
  assert.equal(parsedNewCron.scheduleCron, '*/15 * * * *');
  assert.equal(parsedNewCron.triggerKind, 'schedule');
  assert.equal(parsedNewCron.schedulePreset, 'every_15m');

  // Clearing scheduleCron flips schedule trigger back to manual
  const updatedClearedCron = mergeSharedBotQuickEditDescription(existingBot, '按需巡检', '');
  const parsedCleared = parseBotOrcaConfig(
    makeBot({ description: updatedClearedCron, scheduleCron: null }),
  );
  assert.equal(parsedCleared.scheduleCron, '');
  assert.equal(parsedCleared.triggerKind, 'manual');

  // Creating new plain-text bot also strips pasted metadata comments
  assert.equal(
    mergeSharedBotQuickEditDescription(null, '新机器人 <!--keel-orca-bot:v1:{"x":1}-->', ''),
    '新机器人',
  );
});

test('formatBotSettingsSubtitle builds concise host · model · summary, fullSummary, and safe tooltip', () => {
  const longPurpose = `${'一'.repeat(120)}关键词XYZ`;
  const rawDescription = `${longPurpose}\n<!--keel-orca-bot:v1:{"templateId":"architect","instructions":"# 很长的 SOUL"}-->`;
  const sub = formatBotSettingsSubtitle(
    makeBot({
      hostNodeName: 'workstation-01',
      modelId: 'gemini-4-carbon',
      description: rawDescription,
    }),
    { maxSummaryChars: 24 },
  );

  assert.equal(sub.text.startsWith('workstation-01 · gemini-4-carbon · '), true);
  assert.equal(sub.text.endsWith('…'), true);
  assert.equal(Array.from(sub.summary).length <= 24, true);
  assert.equal(sub.text.includes('keel-orca-bot'), false);
  assert.equal(sub.title.includes('keel-orca-bot'), false);
  // P1-4: fullSummary and title preserve complete text beyond truncation cap for settings search
  assert.equal(sub.fullSummary.includes('关键词XYZ'), true);
  assert.equal(sub.title.includes('关键词XYZ'), true);

  const fallbackSub = formatBotSettingsSubtitle(
    makeBot({
      hostNodeName: '',
      modelId: null,
      engine: 'CLAUDE',
      description: '<!--keel-orca-bot:v1:{"templateId":"custom","purpose":""}-->',
    }),
  );
  assert.equal(fallbackSub.text, '本机 · CLAUDE');
  assert.equal(fallbackSub.title, '本机 · CLAUDE');
  assert.equal(fallbackSub.summary, '');
  assert.equal(fallbackSub.fullSummary, '');
});

test('frontend bot summary rendering & CSS line-clamp invariants', () => {
  const settingsBotSrc = fs.readFileSync('src/components/settings/BotSettingsSection.tsx', 'utf8');
  assert.ok(
    settingsBotSrc.includes('formatBotSettingsSubtitle'),
    'BotSettingsSection must use formatBotSettingsSubtitle to strip metadata comments',
  );
  assert.equal(
    settingsBotSrc.includes('bot.description'),
    false,
    'BotSettingsSection must never render raw bot.description',
  );
  assert.ok(
    settingsBotSrc.includes('ks-row-desc-clamp'),
    'BotSettingsSection must clamp bot subtitle lines for compact scannability',
  );
  assert.ok(
    settingsBotSrc.includes('subtitle.title'),
    'BotSettingsSection search & tooltip must use full sanitized subtitle.title',
  );

  const sharedBotsSrc = fs.readFileSync('src/components/SharedBotsView.tsx', 'utf8');
  assert.equal(
    sharedBotsSrc.includes('setDescDraft(bot.description)'),
    false,
    'SharedBotsView must strip metadata before populating description draft input',
  );
  assert.equal(
    sharedBotsSrc.includes('b.description.toLowerCase()'),
    false,
    'SharedBotsView search must not match raw metadata JSON in b.description',
  );
  assert.ok(
    sharedBotsSrc.includes('mergeSharedBotQuickEditDescription'),
    'SharedBotsView must sync metadata & scheduleCron via mergeSharedBotQuickEditDescription',
  );

  const unifiedBotsSrc = fs.readFileSync('src/components/UnifiedBotsView.tsx', 'utf8');
  assert.equal(
    unifiedBotsSrc.includes('b.description.toLowerCase()'),
    false,
    'UnifiedBotsView search must not match raw metadata JSON in b.description',
  );

  const sidebarBotsSrc = fs.readFileSync('src/lib/sidebarBots.ts', 'utf8');
  assert.equal(
    sidebarBotsSrc.includes('bot.description.toLowerCase()'),
    false,
    'sidebarBots search must not match raw metadata JSON in bot.description',
  );

  const modalsSrc = fs.readFileSync('src/components/Modals.tsx', 'utf8');
  assert.equal(
    modalsSrc.includes('${bot.description}'),
    false,
    'Modals command palette keywords must not include raw bot.description JSON',
  );

  const settingsCss = fs.readFileSync('src/styles/settings-orca.css', 'utf8');
  const cssWithoutComments = settingsCss.replace(/\/\*[\s\S]*?\*\//g, '');
  assert.equal(
    cssWithoutComments.includes('!important'),
    false,
    'settings-orca.css must not introduce !important rules',
  );
  assert.ok(
    settingsCss.includes('.ks-row-desc.ks-row-desc-clamp') &&
      settingsCss.includes('-webkit-line-clamp: 2;') &&
      settingsCss.includes('line-clamp: 2;'),
    'settings-orca.css must define 2-line clamp (webkit + standard) for bot list summaries',
  );
});

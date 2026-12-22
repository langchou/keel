import test from 'node:test';
import assert from 'node:assert/strict';
import {
  applyEffectiveThreadConfigOptions,
  filterDelegatableMentionTargets,
  findStandaloneChatBot,
  findThreadBoundBot,
  resolveBotChatHeaderDisplay,
  resolveBotChatInitialEngine,
  resolvePromptTurnRouting,
  updateSelectionForConfigChange,
  updateSelectionForEngineSwitch,
} from '../src/lib/botChatEngine.ts';
import { extractRoutedTargets } from '../src/lib/mentionRouting.ts';

const CHIEF_BOT = {
  id: 'bot-chief',
  name: '研发主管',
  handle: '@chief',
  description: '总控 Bot',
  hostNodeId: 'local',
  hostNodeName: 'MacBook',
  engine: 'AGY',
  modelId: 'gemini-3-pro',
  effort: 'high',
  status: 'online',
  threadId: 'bot-chat-chief',
};

const OPS_HK_BOT = {
  id: 'bot-ops-hk',
  name: '香港运维',
  handle: '@ops-hk',
  description: '远端节点运维 Bot',
  hostNodeId: 'node-hk-01',
  hostNodeName: 'hk-prod-01',
  engine: 'CLAUDE',
  modelId: 'claude-sonnet-4-5',
  effort: 'medium',
  status: 'online',
  threadId: 'bot-chat-ops-hk',
};

const PRD_AGENT = {
  id: 'agent-prd',
  name: '需求评审官',
  handle: '@prd',
  role: '需求评审',
  engine: 'CDX',
  scope: 'global',
  enabled: true,
};

const BOTS = [CHIEF_BOT, OPS_HK_BOT];
const GLOBAL_AGENTS = [PRD_AGENT];

const AGY_OPTIONS = [
  {
    id: 'model',
    name: 'Model',
    category: 'model',
    currentValue: 'claude-sonnet-4-5',
    options: [
      { value: 'claude-sonnet-4-5', name: 'Claude Sonnet 4.5' },
      { value: 'gemini-3-pro', name: 'Gemini 3 Pro' },
      { value: 'claude-opus-4-6', name: 'Claude Opus 4.6' },
      { value: 'gpt-4o-mini', name: 'GPT-4o Mini' },
    ],
  },
  {
    id: 'thought_level',
    name: 'Thinking',
    category: 'effort',
    currentValue: 'medium',
    options: [
      { value: 'low', name: 'Low' },
      { value: 'medium', name: 'Medium' },
      { value: 'high', name: 'High' },
    ],
  },
];

const AGY_EFFORT_BY_MODEL = {
  'claude-sonnet-4-5': AGY_OPTIONS[1],
  'gemini-3-pro': AGY_OPTIONS[1],
  'claude-opus-4-6': {
    id: 'thought_level',
    name: 'Thinking',
    category: 'effort',
    currentValue: 'medium',
    options: [
      { value: 'low', name: 'Low' },
      { value: 'medium', name: 'Medium' },
      { value: 'high', name: 'High' },
    ],
  },
  'gpt-4o-mini': null,
};

const PI_OPTIONS = [
  {
    id: 'model',
    name: 'Model',
    category: 'model',
    currentValue: 'deepseek-chat',
    options: [
      { value: 'deepseek-chat', name: 'DeepSeek Chat' },
      { value: 'deepseek-reasoner', name: 'DeepSeek Reasoner' },
    ],
  },
];

test('fresh Bot standalone chat initializes composer engine/model/effort from boundBot defaults', () => {
  const freshThread = {
    id: 'bot-chat-chief',
    acpEngine: 'AGY',
    acpSessionId: null,
    stream: [],
    threadSource: 'bot',
    delegatedAgentHandle: '@chief',
  };

  assert.equal(findThreadBoundBot(freshThread, BOTS)?.id, 'bot-chief');
  assert.equal(findStandaloneChatBot(freshThread, BOTS)?.id, 'bot-chief');

  const initialEngine = resolveBotChatInitialEngine({
    thread: freshThread,
    boundBot: CHIEF_BOT,
    selection: null,
    fallbackEngine: 'CLAUDE',
  });
  assert.equal(initialEngine, 'AGY');

  // Even when global AGY cache is currently on claude-sonnet-4-5 / medium, entering @chief
  // overlays @chief's configured default model & effort before any live session or user change.
  const effectiveOpts = applyEffectiveThreadConfigOptions({
    baseOptions: AGY_OPTIONS,
    effortByModel: AGY_EFFORT_BY_MODEL,
    engine: 'AGY',
    boundBot: CHIEF_BOT,
    selection: null,
    hasLiveSessionForThread: false,
  });
  assert.equal(effectiveOpts.find((o) => o.category === 'model')?.currentValue, 'gemini-3-pro');
  assert.equal(effectiveOpts.find((o) => o.category === 'effort')?.currentValue, 'high');

  const routing = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread: freshThread,
    text: '帮我看下今天任务',
    engine: 'AGY',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: null,
  });
  assert.equal(routing.targetEngine, 'AGY');
  assert.equal(routing.agentHandle, '@chief');
  assert.equal(routing.modelOverride, 'gemini-3-pro');
  assert.equal(routing.effortOverride, 'high');
  assert.equal(routing.isCrossTargetMention, false);
});

test('manual engine switch inside Bot standalone chat overrides boundBot.engine without leaking AGY model/effort', () => {
  const thread = {
    id: 'bot-chat-chief',
    acpEngine: 'AGY',
    acpSessionId: 'agy-conv-1',
    stream: [{ id: 'a1', type: 'assistant', engine: 'AGY', text: 'hi' }],
    threadSource: 'bot',
    delegatedAgentHandle: '@chief',
  };

  // User switches engine from AGY -> PI in composer
  const selAfterEngine = updateSelectionForEngineSwitch(undefined, 'PI');
  assert.deepEqual(selAfterEngine, { engine: 'PI' });

  // Sending immediately after switching to PI must honor PI and NOT leak gemini-3-pro/high
  const routingOnPiDefault = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread,
    text: '切到 DeepSeek 回答我',
    engine: 'PI',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: selAfterEngine,
  });
  assert.equal(routingOnPiDefault.targetEngine, 'PI');
  assert.equal(routingOnPiDefault.agentHandle, '@chief');
  assert.equal(routingOnPiDefault.modelOverride, null);
  assert.equal(routingOnPiDefault.effortOverride, null);
  assert.equal(routingOnPiDefault.isCrossTargetMention, false);

  // User explicitly picks deepseek-reasoner on PI
  const selAfterPiModel = updateSelectionForConfigChange({
    prev: selAfterEngine,
    engine: 'PI',
    configId: 'model',
    value: 'deepseek-reasoner',
    options: PI_OPTIONS,
  });
  const routingOnPiModel = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread,
    text: '用 reasoner 深度分析一下',
    engine: 'PI',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: selAfterPiModel,
  });
  assert.equal(routingOnPiModel.targetEngine, 'PI');
  assert.equal(routingOnPiModel.agentHandle, '@chief');
  assert.equal(routingOnPiModel.modelOverride, 'deepseek-reasoner');
  assert.equal(routingOnPiModel.effortOverride, null);

  // Re-opening this Bot chat after switching (persisted acpEngine = PI) restores PI, not AGY
  const persistedPiThread = { ...thread, acpEngine: 'PI' };
  const reopenedEngine = resolveBotChatInitialEngine({
    thread: persistedPiThread,
    boundBot: CHIEF_BOT,
    selection: null,
    fallbackEngine: 'AGY',
  });
  assert.equal(reopenedEngine, 'PI');
});

test('same-engine model and effort overrides inside Bot standalone chat are respected without leaking stale bot defaults', () => {
  const thread = {
    id: 'bot-chat-chief',
    acpEngine: 'AGY',
    acpSessionId: null,
    stream: [],
    threadSource: 'bot',
    delegatedAgentHandle: '@chief',
  };

  // 1. User changes effort only -> keeps bot model (gemini-3-pro) with new effort (low)
  const effortOnlySel = updateSelectionForConfigChange({
    prev: undefined,
    engine: 'AGY',
    configId: 'thought_level',
    value: 'low',
    options: AGY_OPTIONS,
    effortByModel: AGY_EFFORT_BY_MODEL,
  });
  const effortOnlyOpts = applyEffectiveThreadConfigOptions({
    baseOptions: AGY_OPTIONS,
    effortByModel: AGY_EFFORT_BY_MODEL,
    engine: 'AGY',
    boundBot: CHIEF_BOT,
    selection: effortOnlySel,
    hasLiveSessionForThread: false,
  });
  assert.equal(effortOnlyOpts.find((o) => o.category === 'model')?.currentValue, 'gemini-3-pro');
  assert.equal(effortOnlyOpts.find((o) => o.category === 'effort')?.currentValue, 'low');

  const effortOnlyRouting = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread,
    text: '快速回答',
    engine: 'AGY',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: effortOnlySel,
  });
  assert.equal(effortOnlyRouting.targetEngine, 'AGY');
  assert.equal(effortOnlyRouting.modelOverride, 'gemini-3-pro');
  assert.equal(effortOnlyRouting.effortOverride, 'low');

  // 2. User switches to a zero-effort model on AGY -> must NOT force bot's stale 'high' effort
  const zeroEffortSel = updateSelectionForConfigChange({
    prev: effortOnlySel,
    engine: 'AGY',
    configId: 'model',
    value: 'gpt-4o-mini',
    options: AGY_OPTIONS,
    effortByModel: AGY_EFFORT_BY_MODEL,
  });
  const zeroEffortRouting = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread,
    text: '简单总结',
    engine: 'AGY',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: zeroEffortSel,
  });
  assert.equal(zeroEffortRouting.targetEngine, 'AGY');
  assert.equal(zeroEffortRouting.modelOverride, 'gpt-4o-mini');
  assert.equal(zeroEffortRouting.effortOverride, null);
});

test('explicit @other-bot (including remote @ops-hk) and @other-agent preserve target routing and engine', () => {
  const chiefThread = {
    id: 'bot-chat-chief',
    acpEngine: 'PI',
    acpSessionId: 'pi-conv-2',
    stream: [],
    threadSource: 'bot',
    delegatedAgentHandle: '@chief',
  };

  // Explicit @ops-hk inside @chief's chat (even though @chief is currently switched to PI)
  const crossBotRouting = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread: chiefThread,
    text: '请 @ops-hk 检查香港服务器 nginx 状态',
    engine: 'PI',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: { engine: 'PI', model: 'deepseek-chat', hasModelSelection: true },
  });
  assert.equal(crossBotRouting.isCrossTargetMention, true);
  assert.equal(crossBotRouting.activeBot?.id, 'bot-ops-hk');
  assert.equal(crossBotRouting.targetEngine, 'CLAUDE');
  assert.equal(crossBotRouting.agentHandle, '@ops-hk');
  assert.equal(crossBotRouting.modelOverride, 'claude-sonnet-4-5');
  assert.equal(crossBotRouting.effortOverride, 'medium');

  // Explicit @prd specialist agent inside @chief's chat
  const crossAgentRouting = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread: chiefThread,
    text: '让 @prd 评审一下这份需求',
    engine: 'PI',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: { engine: 'PI' },
  });
  assert.equal(crossAgentRouting.isCrossTargetMention, true);
  assert.equal(crossAgentRouting.detectedGlobal?.id, 'agent-prd');
  assert.equal(crossAgentRouting.targetEngine, 'CDX');
  assert.equal(crossAgentRouting.agentHandle, '@prd');
  assert.equal(crossAgentRouting.modelOverride, null);

  // Self-mentioning @chief inside @chief's own chat after switching to PI keeps user's PI engine
  const selfMentionRouting = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread: chiefThread,
    text: '@chief 帮我总结一下刚才的内容',
    engine: 'PI',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: { engine: 'PI', model: 'deepseek-chat', hasModelSelection: true },
  });
  assert.equal(selfMentionRouting.isCrossTargetMention, false);
  assert.equal(selfMentionRouting.targetEngine, 'PI');
  assert.equal(selfMentionRouting.agentHandle, '@chief');
  assert.equal(selfMentionRouting.modelOverride, 'deepseek-chat');

  // Mention inside a code block must NOT hijack routing
  const codeBlockRouting = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread: chiefThread,
    text: '查看这段代码：`const owner = "@ops-hk";`',
    engine: 'PI',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: { engine: 'PI' },
  });
  assert.equal(codeBlockRouting.isCrossTargetMention, false);
  assert.equal(codeBlockRouting.targetEngine, 'PI');
  assert.equal(codeBlockRouting.agentHandle, '@chief');
});

test('top header badge and welcome display stay unified with active leadEngine and effective model', () => {
  // Initial AGY state
  const initialOpts = applyEffectiveThreadConfigOptions({
    baseOptions: AGY_OPTIONS,
    effortByModel: AGY_EFFORT_BY_MODEL,
    engine: 'AGY',
    boundBot: CHIEF_BOT,
    selection: null,
    hasLiveSessionForThread: false,
  });
  const initialHeader = resolveBotChatHeaderDisplay({
    activeChatBot: CHIEF_BOT,
    leadEngine: 'AGY',
    effectiveConfigOptions: initialOpts,
    selection: null,
  });
  assert.deepEqual(initialHeader, { engine: 'AGY', model: 'gemini-3-pro' });

  // After switching to PI: top header badge & welcome card immediately show PI + deepseek-chat (never AGY/gemini-3-pro)
  const piSelection = { engine: 'PI' };
  const piOpts = applyEffectiveThreadConfigOptions({
    baseOptions: PI_OPTIONS,
    engine: 'PI',
    boundBot: CHIEF_BOT,
    selection: piSelection,
    hasLiveSessionForThread: false,
  });
  const piHeader = resolveBotChatHeaderDisplay({
    activeChatBot: CHIEF_BOT,
    leadEngine: 'PI',
    effectiveConfigOptions: piOpts,
    selection: piSelection,
  });
  assert.deepEqual(piHeader, { engine: 'PI', model: 'deepseek-chat' });

  // Even before PI options finish probing, top header shows PI and does NOT leak AGY's gemini-3-pro
  const piHeaderLoading = resolveBotChatHeaderDisplay({
    activeChatBot: CHIEF_BOT,
    leadEngine: 'PI',
    effectiveConfigOptions: [],
    selection: piSelection,
  });
  assert.deepEqual(piHeaderLoading, { engine: 'PI', model: null });
});

test('live session protection, @self filtering in sendPrompt, and multi-mention non-shadowing', () => {
  const chiefThread = {
    id: 'bot-chat-chief',
    acpEngine: 'AGY',
    acpSessionId: 'agy-conv-1',
    stream: [],
    threadSource: 'bot',
    delegatedAgentHandle: '@chief',
  };

  // 1. Live session on same engine without explicit in-thread selection -> null overrides
  //    so mid-turn `set_session_config` / live model is NEVER clobbered back to boundBot.modelId
  const liveRouting = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread: chiefThread,
    text: '排队第二轮消息',
    engine: 'AGY',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: null,
    hasLiveSessionForThread: true,
  });
  assert.equal(liveRouting.targetEngine, 'AGY');
  assert.equal(liveRouting.agentHandle, '@chief');
  assert.equal(liveRouting.modelOverride, null);
  assert.equal(liveRouting.effortOverride, null);

  // 2. `filterDelegatableMentionTargets` lets @self pass through to active engine (PI),
  //    while keeping @other-bot (@ops-hk) delegatable
  const selfOnlyRaw = extractRoutedTargets('@chief 帮我总结一下刚才的内容', {
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
  });
  assert.equal(selfOnlyRaw.length, 1);
  assert.deepEqual(filterDelegatableMentionTargets(selfOnlyRaw, CHIEF_BOT), []);

  const mixedRaw = extractRoutedTargets('@chief 请让 @ops-hk 检查香港 nginx', {
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
  });
  const mixedDelegatable = filterDelegatableMentionTargets(mixedRaw, CHIEF_BOT);
  assert.equal(mixedDelegatable.length, 1);
  assert.equal(mixedDelegatable[0].handle, '@ops-hk');
  assert.equal(mixedDelegatable[0].engine, 'CLAUDE');

  // 3. Leading @self in direct `resolvePromptTurnRouting` must NOT shadow a subsequent @other-bot
  const multiMentionRouting = resolvePromptTurnRouting({
    threadId: 'bot-chat-chief',
    thread: chiefThread,
    text: '@chief 请让 @ops-hk 检查香港 nginx',
    engine: 'PI',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: { engine: 'PI' },
  });
  assert.equal(multiMentionRouting.isCrossTargetMention, true);
  assert.equal(multiMentionRouting.activeBot?.id, 'bot-ops-hk');
  assert.equal(multiMentionRouting.targetEngine, 'CLAUDE');
  assert.equal(multiMentionRouting.agentHandle, '@ops-hk');

  // 4. `applyEffectiveThreadConfigOptions` preserves reference identity when already matching
  const alreadyMatchedOpts = [
    { ...AGY_OPTIONS[0], currentValue: 'gemini-3-pro' },
    { ...AGY_OPTIONS[1], currentValue: 'high' },
  ];
  const res = applyEffectiveThreadConfigOptions({
    baseOptions: alreadyMatchedOpts,
    effortByModel: AGY_EFFORT_BY_MODEL,
    engine: 'AGY',
    boundBot: CHIEF_BOT,
    selection: null,
    hasLiveSessionForThread: false,
  });
  assert.equal(res, alreadyMatchedOpts);

  // 5. Ordinary non-Bot thread respects explicit threadSelection so UI & dispatch stay aligned
  const ordinaryRouting = resolvePromptTurnRouting({
    threadId: 'chat-normal-1',
    thread: { id: 'chat-normal-1', delegatedAgentHandle: null, threadSource: 'user' },
    text: '普通线程提问',
    engine: 'PI',
    bots: BOTS,
    globalAgents: GLOBAL_AGENTS,
    threadSelection: {
      engine: 'PI',
      model: 'deepseek-reasoner',
      hasModelSelection: true,
    },
  });
  assert.equal(ordinaryRouting.targetEngine, 'PI');
  assert.equal(ordinaryRouting.modelOverride, 'deepseek-reasoner');
  assert.equal(ordinaryRouting.effortOverride, null);
});

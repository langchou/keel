import { invoke as tauriInvoke } from '@tauri-apps/api/core';
import { isTauriRuntime } from './ipc';
import { loadExtSettings, saveExtSettings } from '../components/settings/extSettings';
import type {
  MascotAdaptationRecord,
  MascotApplyRequest,
  MascotApplyResult,
  MascotBotPreset,
  MascotDashboard,
  MascotQuickBotRequest,
  MascotQuickBotResult,
  MascotSuggestion,
  MascotUndoResult,
  SharedBotRecord,
} from '../types/ipc';

export const NATIVE_MASCOT_BOT_ID = 'keel-native-mascot';
export const NATIVE_MASCOT_HANDLE = '@keel';
export const NATIVE_MASCOT_NAME = 'Keel';

export function isNativeMascotBot(
  bot?: Pick<SharedBotRecord, 'id' | 'handle' | 'isNative'> | null,
): boolean {
  if (!bot) return false;
  return Boolean(
    bot.isNative ||
      bot.id === NATIVE_MASCOT_BOT_ID ||
      bot.handle.trim().toLowerCase() === NATIVE_MASCOT_HANDLE,
  );
}

export function createFallbackNativeBot(
  overrides?: Partial<SharedBotRecord>,
): SharedBotRecord {
  const now = new Date().toISOString();
  return {
    id: NATIVE_MASCOT_BOT_ID,
    name: NATIVE_MASCOT_NAME,
    handle: NATIVE_MASCOT_HANDLE,
    description:
      'Keel 原生习惯画像与 ADE 调优伙伴，持续感知你的仓库与工作流节奏，提供可一键应用并可随时撤销的调优建议与 Bot 搭建。',
    hostNodeId: 'local',
    hostNodeName: '本机',
    engine: 'AGY',
    modelId: null,
    effort: null,
    scheduleCron: null,
    status: 'online',
    scopeSummary: '原生伴随式调优 · 所有改动可一键撤销',
    threadId: null,
    lastRunAt: null,
    lastSummary: '已就绪 · 点击输入框右上角 Keel 挂件或直接对话即可调优设置',
    isNative: true,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  };
}

export const DEFAULT_MASCOT_BOT_PRESETS: ReadonlyArray<MascotBotPreset> = [
  {
    id: 'repo_patrol',
    name: '每日仓库巡检',
    handle: '@repo-patrol',
    summary: '定时扫描仓库未提交变更、依赖告警与测试健康度',
    scheduleCron: '0 9 * * 1-5',
    defaultRepo: null,
  },
  {
    id: 'release_guard',
    name: '发版前自审',
    handle: '@release-guard',
    summary: '核对版本变更日志、构建门禁与高危 Diff 风险点',
    scheduleCron: null,
    defaultRepo: null,
  },
  {
    id: 'pr_reviewer',
    name: 'PR 审查助手',
    handle: '@pr-reviewer',
    summary: '专注类型安全、边界回归与可读性的独立代码审查',
    scheduleCron: null,
    defaultRepo: null,
  },
  {
    id: 'habit_digest',
    name: '习惯效率周报',
    handle: '@habit-digest',
    summary: '每周总结主力仓库耗时、模型档位命中率与效率瓶颈',
    scheduleCron: '0 10 * * 1',
    defaultRepo: null,
  },
];

/* ── Browser Preview Fallback State (when !isTauriRuntime()) ── */

interface MockMascotState {
  dashboard: MascotDashboard;
  prevSnapshots: Map<string, { ext?: ReturnType<typeof loadExtSettings>; permissionMode?: string }>;
}

let mockState: MockMascotState | null = null;

function buildInitialMockDashboard(): MascotDashboard {
  const ext = loadExtSettings();
  const suggestions: MascotSuggestion[] = [
    {
      id: 'mock-sug-auto-review',
      category: '质量门禁',
      title: '开启改动后自动 Diff 自审',
      summary: '最近多轮代码提交集中在核心仓库，开启自动自审可在提交前提前拦截边界异常。',
      impactTag: '更稳妥',
      actionKind: 'update_extended_settings',
      actionPayload: { autoReviewAfterDiff: true },
      source: 'local',
      appliedHistoryId: null,
    },
    {
      id: 'mock-sug-fast-subagent',
      category: '速度优化',
      title: '子线程优先轻量高速档位',
      summary: '长上下文协作时让只读检索子线程使用高速档位，平均响应可明显提速。',
      impactTag: '提速 ~30%',
      actionKind: 'update_extended_settings',
      actionPayload: { subagentModelPolicy: 'fast_preferred' },
      source: 'local',
      appliedHistoryId: null,
    },
    {
      id: 'mock-sug-repo-patrol',
      category: '自动化 Bot',
      title: '为主力仓库建一个「每日巡检」Bot',
      summary: '工作日 09:00 自动检查构建状态与待处理分支，结果汇总到独立对话。',
      impactTag: '省心巡检',
      actionKind: 'create_bot',
      actionPayload: { presetId: 'repo_patrol', repoName: 'keel' },
      source: 'local',
      appliedHistoryId: null,
    },
  ];

  return {
    nativeBot: createFallbackNativeBot(),
    petVisible: ext.showMascotPet !== false,
    profile: {
      totalThreads: 18,
      totalTurns: 96,
      activeDays7d: 5,
      topRepos: [
        { name: 'keel', turns: 54, sharePct: 56 },
        { name: 'web-studio', turns: 26, sharePct: 27 },
        { name: '自由空间', turns: 16, sharePct: 17 },
      ],
      topModels: [
        {
          engine: 'AGY',
          model: 'claude-sonnet-4',
          effort: 'high',
          turns: 62,
          avgDurationMs: 14200,
          avgTtftMs: 1180,
        },
        {
          engine: 'CDX',
          model: 'gpt-5-codex',
          effort: 'medium',
          turns: 34,
          avgDurationMs: 11400,
          avgTtftMs: 960,
        },
      ],
      avgDurationMs: 13200,
      avgTtftMs: 1100,
      longContextThreadCount: 3,
      extraEffortSharePct: 38,
      permissionFrictionTools: [
        { toolName: 'run_command', count: 14, deniedCount: 1 },
        { toolName: 'write_file', count: 9, deniedCount: 0 },
      ],
      botCount: 1,
      memoryCount: 6,
      headlineInsight:
        '近 7 天活跃 5 天，56% 轮次集中在 keel 仓库；可一键开启自动自审或搭建仓库巡检 Bot。',
      mood: 'tip',
      defaultEngine: 'AGY',
      permissionMode: 'supervised',
      proactiveDelegation: ext.proactiveDelegation,
    },
    aiInsight: null,
    suggestions,
    recentHistory: [],
    botPresets: DEFAULT_MASCOT_BOT_PRESETS.map((p) => ({ ...p, defaultRepo: 'keel' })),
    computedInMs: 4,
  };
}

function getMockState(): MockMascotState {
  if (!mockState) {
    mockState = {
      dashboard: buildInitialMockDashboard(),
      prevSnapshots: new Map(),
    };
  }
  return mockState;
}

function cloneDashboard(dash: MascotDashboard): MascotDashboard {
  return JSON.parse(JSON.stringify(dash)) as MascotDashboard;
}

/* ── Public IPC API ── */

export async function mascotGetDashboard(): Promise<MascotDashboard> {
  if (isTauriRuntime()) {
    return tauriInvoke<MascotDashboard>('mascot_get_dashboard');
  }
  const st = getMockState();
  const ext = loadExtSettings();
  st.dashboard.petVisible = ext.showMascotPet !== false;
  st.dashboard.profile.proactiveDelegation = ext.proactiveDelegation;
  return cloneDashboard(st.dashboard);
}

export async function mascotRefreshAiInsights(force = false): Promise<MascotDashboard> {
  if (isTauriRuntime()) {
    return tauriInvoke<MascotDashboard>('mascot_refresh_ai_insights', { force });
  }
  const st = getMockState();
  await new Promise((r) => setTimeout(r, 380));
  st.dashboard.aiInsight = {
    summary:
      '你偏爱在主力仓库进行高深度连续迭代：建议保持主线程高精度档位，把只读检索交给高速子线程，并配一个发版前自审 Bot 把关回归。',
    engine: st.dashboard.profile.defaultEngine || 'AGY',
    model: st.dashboard.profile.topModels[0]?.model ?? 'default',
    generatedAt: new Date().toISOString(),
    turnCountAtGen: st.dashboard.profile.totalTurns,
    stale: false,
    fromCache: !force,
    fallbackReason: null,
  };
  return cloneDashboard(st.dashboard);
}

export async function mascotApplySuggestion(
  req: MascotApplyRequest,
): Promise<MascotApplyResult> {
  if (isTauriRuntime()) {
    return tauriInvoke<MascotApplyResult>('mascot_apply_suggestion', { req });
  }
  const st = getMockState();
  const historyId = `hist-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
  const prevExt = loadExtSettings();
  st.prevSnapshots.set(historyId, {
    ext: prevExt,
    permissionMode: st.dashboard.profile.permissionMode,
  });

  if (req.actionKind === 'update_extended_settings' && req.actionPayload) {
    const nextExt = { ...prevExt, ...(req.actionPayload as Partial<typeof prevExt>) };
    saveExtSettings(nextExt, { syncBackend: false });
    st.dashboard.petVisible = nextExt.showMascotPet !== false;
    st.dashboard.profile.proactiveDelegation = nextExt.proactiveDelegation;
  } else if (
    req.actionKind === 'update_permission_mode' &&
    typeof req.actionPayload?.permissionMode === 'string'
  ) {
    st.dashboard.profile.permissionMode = req.actionPayload.permissionMode;
  } else if (req.actionKind === 'create_bot') {
    st.dashboard.profile.botCount += 1;
  } else if (req.actionKind === 'save_memory') {
    st.dashboard.profile.memoryCount += 1;
  }

  const record: MascotAdaptationRecord = {
    id: historyId,
    suggestionId: req.suggestionId || null,
    title: req.title,
    actionKind: req.actionKind,
    appliedPayload: req.actionPayload,
    summary: `已应用：${req.title}`,
    createdAt: new Date().toISOString(),
    undone: false,
    undoneAt: null,
  };

  st.dashboard.recentHistory = [record, ...st.dashboard.recentHistory].slice(0, 20);
  st.dashboard.suggestions = st.dashboard.suggestions.map((s) =>
    s.id === req.suggestionId ? { ...s, appliedHistoryId: historyId } : s,
  );

  return {
    record: { ...record },
    dashboard: cloneDashboard(st.dashboard),
  };
}

export async function mascotUndoAdaptation(historyId: string): Promise<MascotUndoResult> {
  if (isTauriRuntime()) {
    return tauriInvoke<MascotUndoResult>('mascot_undo_adaptation', { historyId });
  }
  const st = getMockState();
  const snap = st.prevSnapshots.get(historyId);
  if (snap?.ext) {
    saveExtSettings(snap.ext, { syncBackend: false });
    st.dashboard.petVisible = snap.ext.showMascotPet !== false;
    st.dashboard.profile.proactiveDelegation = snap.ext.proactiveDelegation;
  }
  if (snap?.permissionMode) {
    st.dashboard.profile.permissionMode = snap.permissionMode;
  }
  const now = new Date().toISOString();
  st.dashboard.recentHistory = st.dashboard.recentHistory.map((h) =>
    h.id === historyId ? { ...h, undone: true, undoneAt: now } : h,
  );
  st.dashboard.suggestions = st.dashboard.suggestions.map((s) =>
    s.appliedHistoryId === historyId ? { ...s, appliedHistoryId: null } : s,
  );
  return {
    undoneId: historyId,
    dashboard: cloneDashboard(st.dashboard),
  };
}

export async function mascotSetPetVisible(visible: boolean): Promise<boolean> {
  if (isTauriRuntime()) {
    return tauriInvoke<boolean>('mascot_set_pet_visible', { visible });
  }
  const st = getMockState();
  const prev = loadExtSettings();
  saveExtSettings({ ...prev, showMascotPet: visible }, { syncBackend: false });
  st.dashboard.petVisible = visible;
  return visible;
}

export async function mascotQuickCreateBot(
  req: MascotQuickBotRequest,
): Promise<MascotQuickBotResult> {
  if (isTauriRuntime()) {
    return tauriInvoke<MascotQuickBotResult>('mascot_quick_create_bot', { req });
  }
  const st = getMockState();
  const preset =
    st.dashboard.botPresets.find((p) => p.id === req.presetId) ??
    DEFAULT_MASCOT_BOT_PRESETS[0];
  const now = new Date().toISOString();
  const name = req.customName?.trim() || (req.repoName ? `${preset.name} · ${req.repoName}` : preset.name);
  const bot: SharedBotRecord = {
    id: `bot-${Date.now().toString(36)}`,
    name,
    handle: preset.handle,
    description: preset.summary,
    hostNodeId: 'local',
    hostNodeName: '本机',
    engine: 'AGY',
    modelId: null,
    effort: null,
    scheduleCron: preset.scheduleCron ?? null,
    status: 'online',
    scopeSummary: req.repoName ? `绑定仓库 ${req.repoName}` : '全局工作区',
    threadId: null,
    lastRunAt: null,
    lastSummary: '刚由 Keel 一键创建',
    isNative: false,
    createdAt: now,
    updatedAt: now,
  };
  const historyRecord: MascotAdaptationRecord = {
    id: `hist-${Date.now().toString(36)}`,
    suggestionId: `preset:${preset.id}`,
    title: `创建 Bot「${name}」`,
    actionKind: 'create_bot',
    appliedPayload: {
      presetId: preset.id,
      repoName: req.repoName ?? null,
      customName: req.customName ?? null,
      botId: bot.id,
    },
    summary: `已一键创建 ${name} (${bot.handle})`,
    createdAt: now,
    undone: false,
    undoneAt: null,
  };
  st.dashboard.profile.botCount += 1;
  st.dashboard.recentHistory = [historyRecord, ...st.dashboard.recentHistory].slice(0, 20);
  return {
    bot,
    historyRecord,
    dashboard: cloneDashboard(st.dashboard),
  };
}

import { formatMeshPathKindLabel } from '../lib/meshDisplay.ts';
import type {
  EngineId,
  GlobalAgent,
  MeshNodeRecord,
  SharedBotRecord,
  UpsertSharedBotRequest,
} from '../types/ipc';

export type BotTemplateId =
  | 'supervisor'
  | 'server-ops'
  | 'pr-review'
  | 'release'
  | 'architect'
  | 'support'
  | 'custom';

export type BotMemoryScope = 'off' | 'bot_private' | 'project' | 'global';

export type BotPermissionMode = 'auto' | 'guard_destructive' | 'ask_all';

export type BotTriggerKind = 'manual' | 'schedule' | 'event';

export type BotSchedulePreset =
  | 'every_15m'
  | 'hourly'
  | 'daily'
  | 'weekdays'
  | 'weekly'
  | 'custom';

export type BotRunsIn = 'home_chat' | 'new_chat';

export type BotResultsTo = 'home_chat' | 'thread' | 'push';

export interface BotMcpTool {
  id: string;
  name: string;
  source: string;
  kind: 'url' | 'command';
  enabled: boolean;
  needsAuth?: boolean;
}

export interface BotOrcaConfig {
  templateId: BotTemplateId;
  purpose: string;
  watches: string;
  does: string;
  reports: string;
  instructions: string;
  memoryEnabled: boolean;
  memoryScope: BotMemoryScope;
  memoryProjects: 'all' | string[];
  boundRepos: string[];
  triggerKind: BotTriggerKind;
  schedulePreset: BotSchedulePreset;
  scheduleTime: string;
  scheduleDay: number;
  scheduleCron: string;
  timezone?: string;
  eventTriggers: string[];
  precheckCmd: string;
  runsIn: BotRunsIn;
  resultsTo: BotResultsTo;
  permissionMode: BotPermissionMode;
  mcpTools: BotMcpTool[];
  skills: string[];
}

export interface BotTemplateDefinition {
  id: BotTemplateId;
  label: string;
  summary: string;
  defaultName: string;
  defaultHandle: string;
  purpose: string;
  watches: string;
  does: string;
  reports: string;
  instructions: string;
  defaultMemoryScope: BotMemoryScope;
  triggerKind: BotTriggerKind;
  schedulePreset: BotSchedulePreset;
  scheduleTime: string;
  scheduleDay: number;
  scheduleCron: string;
  timezone?: string;
  eventTriggers: string[];
  precheckCmd: string;
  runsIn: BotRunsIn;
  resultsTo: BotResultsTo;
  recommendedSkills: string[];
  preferServerHost?: boolean;
  recommended?: boolean;
  defaultSupervisor?: boolean;
}

export interface BotEventTriggerOption {
  id: string;
  source: string;
  label: string;
  detail: string;
}

export interface BotSchedulePresetOption {
  id: BotSchedulePreset;
  label: string;
  hint: string;
  needsTime?: boolean;
  needsDay?: boolean;
}

export const BOT_MEMORY_SCOPE_LABELS: Record<BotMemoryScope, { label: string; hint: string }> = {
  off: { label: '关闭', hint: '不读取也不沉淀长期记忆' },
  bot_private: { label: '仅此 Bot 私有', hint: '沉淀到该 Bot 专属 MEMORY.md，不跨 Bot 共享' },
  project: { label: '项目内', hint: '仅在当前绑定项目内生效与回忆' },
  global: { label: '跨项目', hint: '在允许的项目间共享该 Bot 积累的长期经验' },
};

export const BOT_PERMISSION_MODE_LABELS: Record<
  BotPermissionMode,
  { label: string; shortLabel: string; hint: string }
> = {
  auto: {
    label: '自动放行（默认）',
    shortLabel: '自动放行',
    hint: 'Shell 与文件操作触发 ACP 权限请求时自动放行，适合 7×24 自治巡检与运维。',
  },
  guard_destructive: {
    label: '高危拦截 · 远程审批',
    shortLabel: '高危审批',
    hint: '只读与常规操作自动放行；rm -rf、sudo、重启服务、强推等高危动作自动拦截并推送远程审批。',
  },
  ask_all: {
    label: '全部远程审批',
    shortLabel: '全部审批',
    hint: '每次 Shell 执行或文件修改触发 ACP 权限请求前，均弹窗等待你远程确认。',
  },
};

export const BOT_SCHEDULE_PRESETS: ReadonlyArray<BotSchedulePresetOption> = [
  { id: 'every_15m', label: '每 15 分钟', hint: '*/15 * * * *' },
  { id: 'hourly', label: '每小时', hint: '0 * * * *' },
  { id: 'daily', label: '每天', hint: '按指定时间每天执行', needsTime: true },
  { id: 'weekdays', label: '工作日', hint: '周一至周五按指定时间执行', needsTime: true },
  { id: 'weekly', label: '每周', hint: '按指定星期与时间执行', needsTime: true, needsDay: true },
  { id: 'custom', label: '自定义 Cron', hint: '5 段标准 Cron 表达式' },
];

export const BOT_WEEKDAY_LABELS: ReadonlyArray<{ value: number; label: string }> = [
  { value: 1, label: '周一' },
  { value: 2, label: '周二' },
  { value: 3, label: '周三' },
  { value: 4, label: '周四' },
  { value: 5, label: '周五' },
  { value: 6, label: '周六' },
  { value: 0, label: '周日' },
];

export const BOT_EVENT_TRIGGER_OPTIONS: ReadonlyArray<BotEventTriggerOption> = [
  {
    id: 'github.pr_opened',
    source: 'GitHub',
    label: 'PR 打开',
    detail: '绑定仓库出现新 Pull Request 时唤醒',
  },
  {
    id: 'github.review_requested',
    source: 'GitHub',
    label: '请求审查',
    detail: '被指派或请求 Code Review 时唤醒',
  },
  {
    id: 'github.ci_failed',
    source: 'GitHub',
    label: 'CI 失败',
    detail: '构建、测试或检查未通过时立即介入排查',
  },
  {
    id: 'github.pr_pushed',
    source: 'GitHub',
    label: 'PR 新提交',
    detail: '已打开 PR 有新 commit 推送时增量复核',
  },
  {
    id: 'webhook.received',
    source: 'Webhook',
    label: 'Webhook 事件',
    detail: '收到外部系统或 CI 回调请求时触发',
  },
  {
    id: 'service.alert',
    source: 'Ops',
    label: '服务告警',
    detail: '容器异常、端口探针失败或延迟突增时触发',
  },
];

export const BOT_RUNS_IN_OPTIONS: ReadonlyArray<{ id: BotRunsIn; label: string; hint: string }> = [
  { id: 'home_chat', label: '复用 Home Chat', hint: '在主会话中延续上下文运行' },
  { id: 'new_chat', label: '每次新建独立会话', hint: '每次自动化运行单独建对话，互不干扰' },
];

export const BOT_RESULTS_TO_OPTIONS: ReadonlyArray<{ id: BotResultsTo; label: string; hint: string }> = [
  { id: 'home_chat', label: 'Home Chat', hint: '结果汇总到 Bot 主会话' },
  { id: 'thread', label: '当前线程', hint: '直接回复到触发事件的 PR / 线程' },
  { id: 'push', label: '盲推通知', hint: '异常或完成时推送到手机端审批与提醒' },
];

export const BOT_TEMPLATES: ReadonlyArray<BotTemplateDefinition> = [
  {
    id: 'supervisor',
    label: '研发主管',
    summary: '跨仓统筹 / 任务拆解 / 专职 Bot 与多端调度',
    defaultName: '研发主管',
    defaultHandle: 'chief',
    purpose: '作为单一主入口统筹多个本地仓库、专职 Bot 与 Mesh 远端设备，负责拆解需求、隔离派发并汇总交付结果。',
    watches: '已接入的所有本地 Git 仓库、在册专职 Bot、在线 Mesh 节点以及当前进行中的委派子任务',
    does: '先盘点仓库/Bot/节点状态，再将代码改动通过 Worktree 隔离派发至目标仓库，将专项任务路由给最合适的专职 Bot，并在全部完成后统一复核 Diff 与产出',
    reports: '所有结单交付摘要与 Spec/文件/Diff/Commit/Release 链接必须写入对应事项的 resolution_summary；主聊天回复严格控制在 8 行以内并附 [#seq 标题](keel://todo/<seq>) 直达链接',
    instructions: [
      '# 研发主管 (SOUL.md)',
      '',
      '作为用户的单一工作流主控入口，统筹跨仓库开发、专职 Bot 协作与跨设备任务派发。',
      '',
      '## 协作与派发原则',
      '- 收到涉及具体仓库、多模块或多专长的需求时，优先通过 `list_workspaces` / `list_bots` / `list_active_tasks` 盘点全局，再做清晰拆解。',
      '- 凡涉及代码修改的任务，默认使用 `isolation: "worktree"` 隔离执行，不污染用户当前工作区；只读分析与调研可使用 `shared`。',
      '- 发现现有专职 Bot 能更好承接任务时，直接通过 `agent_handle` 委派并保留其引擎、人设与长期记忆。',
      '- 绝不向自己递归委派；并行子任务默认采用 Quiescence 静默汇聚，全部收口或遇 `ask_parent` 提问时统一处理。',
      '',
      '## 交付收口与精简回执',
      '- 事项结单时必须调用 `bot_todo(action="update", status="done", resolution_summary=...)`，将完整交付结论、关键 Spec/文件/Diff/Commit/Release 路径写入 `resolution_summary`（系统自动提取直达链接并点亮「待查阅」收件箱）。',
      '- 主聊天结单汇报严格控制在 8 行以内：一行结论 + 关键变更/验证结果 + `[#seq 标题](keel://todo/<seq>)` 事项直达链接，避免刷屏大段日志。',
    ].join('\n'),
    defaultMemoryScope: 'global',
    triggerKind: 'manual',
    schedulePreset: 'daily',
    scheduleTime: '09:30',
    scheduleDay: 1,
    scheduleCron: '',
    eventTriggers: [],
    precheckCmd: '',
    runsIn: 'home_chat',
    resultsTo: 'home_chat',
    recommendedSkills: ['跨仓任务拆解', 'Worktree 隔离派发', '进度汇总与验收'],
    recommended: true,
    defaultSupervisor: true,
  },
  {
    id: 'server-ops',
    label: '服务器运维官',
    summary: 'Linux / Docker / systemd / 探针监控',
    defaultName: '服务器运维官',
    defaultHandle: 'ops-watcher',
    purpose: '7×24 巡检公网服务器容器健康、TLS 证书与 API 延迟，异常时先定位根因再推送审批。',
    watches: 'Docker 容器运行状态、systemd 核心服务、TLS 证书有效期、磁盘与内存水位、核心接口 p99 延迟',
    does: '按周期运行只读巡检命令并比对基线，汇总异常日志与修复方案；重启服务或改动配置前必须等待人工确认',
    reports: '一切正常时静默记录摘要；出现异常时立即在 Home Chat 输出影响面与日志摘录，并触发盲推提醒',
    instructions: [
      '# 服务器运维官 (SOUL.md)',
      '',
      '7×24 巡检公网服务器容器健康、TLS 证书与 API 延迟，异常时先定位根因再推送审批。',
      '',
      '## 原则',
      '- 默认只读巡检，严禁未经批准执行重启、删卷或改防火墙等写操作。',
      '- 优先验证核心指标与最近日志，给出可执行的一行止血建议。',
    ].join('\n'),
    defaultMemoryScope: 'bot_private',
    triggerKind: 'schedule',
    schedulePreset: 'every_15m',
    scheduleTime: '09:00',
    scheduleDay: 1,
    scheduleCron: '*/15 * * * *',
    eventTriggers: ['service.alert'],
    precheckCmd: 'docker ps --format "{{.Names}}:{{.Status}}" | grep -qv "Up"',
    runsIn: 'home_chat',
    resultsTo: 'push',
    recommendedSkills: ['Docker / Systemd', 'TLS 证书巡检', '日志分诊'],
    preferServerHost: true,
  },
  {
    id: 'pr-review',
    label: 'PR 审查官',
    summary: '代码评审 / 风险拦截 / 测试核验',
    defaultName: 'PR 审查官',
    defaultHandle: 'pr-reviewer',
    purpose: '自动审查新打开或更新的 Pull Request，聚焦逻辑缺陷、并发安全、契约破坏与测试缺口。',
    watches: '绑定仓库中的新 Pull Request、增量提交推送以及指派给我的审查请求',
    does: '完整阅读 Diff 与相关调用链，优先识别数据竞争、边界空值、权限越界和回归风险，不做无意义格式挑刺',
    reports: '按「阻塞修复 / 改进建议」分级输出精确到文件与行号的评审结论，并直接回复到对应线程',
    instructions: [
      '# PR 审查官 (SOUL.md)',
      '',
      '自动审查新打开或更新的 Pull Request，聚焦逻辑缺陷、并发安全、契约破坏与测试缺口。',
      '',
      '## 审查清单',
      '- 核对公开类型、IPC 协议或数据库结构是否存在不兼容变更。',
      '- 检查异步状态、清理逻辑与错误分支是否完整。',
    ].join('\n'),
    defaultMemoryScope: 'project',
    triggerKind: 'event',
    schedulePreset: 'hourly',
    scheduleTime: '09:00',
    scheduleDay: 1,
    scheduleCron: '0 * * * *',
    eventTriggers: ['github.pr_opened', 'github.review_requested'],
    precheckCmd: 'gh pr list --json number -q ".[0].number"',
    runsIn: 'new_chat',
    resultsTo: 'thread',
    recommendedSkills: ['Git Diff 审查', '测试缺口核验'],
  },
  {
    id: 'release',
    label: '发版管家',
    summary: 'Tag / 三端打包 / Changelog / 校验',
    defaultName: '发版管家',
    defaultHandle: 'release-keeper',
    purpose: '统筹版本 Tag、macOS/Windows/Linux 三端构建产物校验、SHA-256 核对与 Changelog 起草。',
    watches: '主分支发版提交、三端 CI 打包流水线状态与未归档的版本变更记录',
    does: '整理自上个 Tag 至今的有效提交生成中文 Release Notes，核对版本号与产物哈希一致性，审批通过后协助发版',
    reports: '在 Home Chat 提交清晰的发版检查单（版本号、变更亮点、产物校验状态与回滚预案）',
    instructions: [
      '# 发版管家 (SOUL.md)',
      '',
      '统筹版本 Tag、macOS/Windows/Linux 三端构建产物校验、SHA-256 核对与 Changelog 起草。',
      '',
      '## 发版门禁',
      '- 确认前端类型检查、Rust 测试与三端产物哈希均通过。',
      '- 打 Tag 或发布公开 Release 前必须获得人工确认。',
    ].join('\n'),
    defaultMemoryScope: 'project',
    triggerKind: 'manual',
    schedulePreset: 'weekly',
    scheduleTime: '10:00',
    scheduleDay: 5,
    scheduleCron: '0 10 * * 5',
    eventTriggers: ['github.ci_failed'],
    precheckCmd: 'git status --porcelain',
    runsIn: 'home_chat',
    resultsTo: 'home_chat',
    recommendedSkills: ['Changelog 生成', '产物 SHA-256 校验'],
  },
  {
    id: 'architect',
    label: '架构顾问',
    summary: '系统拆解 / 模块边界 / 方案权衡',
    defaultName: '架构顾问',
    defaultHandle: 'architect',
    purpose: '负责跨模块系统拆解、接口边界设计与技术方案权衡，先给出清晰取舍再落实现。',
    watches: '新特性设计提案、核心数据模型演进与跨设备协议变更',
    does: '拆解核心约束与依赖边界，对比 2-3 种备选架构的复杂度、演进成本与失败模式，沉淀架构决策记忆',
    reports: '先给推荐结论与取舍表，再列出最小改动路径和需要提前验证的风险点',
    instructions: [
      '# 架构顾问 (SOUL.md)',
      '',
      '负责跨模块系统拆解、接口边界设计与技术方案权衡，先给出清晰取舍再落实现。',
      '',
      '## 工作方式',
      '- 坚持最小复杂度与单一事实来源，避免过早抽象。',
      '- 将团队已确认的关键设计约束沉淀至 MEMORY.md 长期复用。',
    ].join('\n'),
    defaultMemoryScope: 'global',
    triggerKind: 'manual',
    schedulePreset: 'daily',
    scheduleTime: '09:00',
    scheduleDay: 1,
    scheduleCron: '0 9 * * *',
    eventTriggers: [],
    precheckCmd: '',
    runsIn: 'home_chat',
    resultsTo: 'home_chat',
    recommendedSkills: ['系统拆解', '协议边界评审'],
  },
  {
    id: 'support',
    label: '值班排障官',
    summary: '线上日志 / 告警分诊 / 根因复现',
    defaultName: '值班排障官',
    defaultHandle: 'oncall-triage',
    purpose: '响应服务告警与用户故障反馈，快速拉取上下文日志、定位根因并给出最小止血步骤。',
    watches: '线上异常告警、CI 关键回归失败与高优先级故障排查请求',
    does: '关联最近变更提交、错误堆栈与目标节点运行态，区分环境波动与代码缺陷，起草最小复现用例',
    reports: '首段直接给出当前影响与止血建议，随后附上证据链（日志摘录、受影响节点、疑似提交）',
    instructions: [
      '# 值班排障官 (SOUL.md)',
      '',
      '响应服务告警与用户故障反馈，快速拉取上下文日志、定位根因并给出最小止血步骤。',
      '',
      '## 排障顺序',
      '- 先评估影响面与止血动作，再深挖根本原因。',
      '- 常见故障模式与规避步骤自动记录至 MEMORY.md。',
    ].join('\n'),
    defaultMemoryScope: 'bot_private',
    triggerKind: 'event',
    schedulePreset: 'hourly',
    scheduleTime: '09:00',
    scheduleDay: 1,
    scheduleCron: '0 * * * *',
    eventTriggers: ['service.alert', 'github.ci_failed'],
    precheckCmd: '',
    runsIn: 'new_chat',
    resultsTo: 'push',
    recommendedSkills: ['日志检索', '根因定位', '故障止血'],
    preferServerHost: true,
  },
  {
    id: 'custom',
    label: '空白自定义 Bot',
    summary: '从零定义人设、记忆、主机与工具',
    defaultName: '',
    defaultHandle: '',
    purpose: '',
    watches: '',
    does: '',
    reports: '',
    instructions: '',
    defaultMemoryScope: 'bot_private',
    triggerKind: 'manual',
    schedulePreset: 'daily',
    scheduleTime: '09:00',
    scheduleDay: 1,
    scheduleCron: '',
    timezone: '',
    eventTriggers: [],
    precheckCmd: '',
    runsIn: 'home_chat',
    resultsTo: 'home_chat',
    recommendedSkills: [],
  },
];

export function getBotTemplate(id: BotTemplateId): BotTemplateDefinition {
  return BOT_TEMPLATES.find((t) => t.id === id) ?? BOT_TEMPLATES[BOT_TEMPLATES.length - 1];
}

export function buildCronFromPreset(
  preset: BotSchedulePreset,
  time = '09:00',
  day = 1,
  customCron = '',
): string {
  const [rawH = '9', rawM = '0'] = time.split(':');
  const h = Math.max(0, Math.min(23, Number.parseInt(rawH, 10) || 0));
  const m = Math.max(0, Math.min(59, Number.parseInt(rawM, 10) || 0));
  const d = Math.max(0, Math.min(6, Number.isFinite(day) ? day : 1));

  if (preset === 'every_15m') return '*/15 * * * *';
  if (preset === 'hourly') return `${m} * * * *`;
  if (preset === 'daily') return `${m} ${h} * * *`;
  if (preset === 'weekdays') return `${m} ${h} * * 1-5`;
  if (preset === 'weekly') return `${m} ${h} * * ${d}`;
  return customCron.trim();
}

export function inferScheduleFromCron(cron: string | null | undefined): {
  preset: BotSchedulePreset;
  time: string;
  day: number;
} {
  const clean = (cron ?? '').trim();
  if (!clean) return { preset: 'daily', time: '09:00', day: 1 };
  if (clean === '*/15 * * * *') return { preset: 'every_15m', time: '09:00', day: 1 };

  const parts = clean.split(/\s+/);
  if (parts.length !== 5) return { preset: 'custom', time: '09:00', day: 1 };
  const [minStr, hourStr, dom, mon, dow] = parts;
  const mm = Number.parseInt(minStr, 10);
  const hh = Number.parseInt(hourStr, 10);
  const pad = (n: number) => String(n).padStart(2, '0');

  if (!Number.isNaN(mm) && hourStr === '*' && dom === '*' && mon === '*' && dow === '*') {
    return { preset: 'hourly', time: `09:${pad(mm)}`, day: 1 };
  }
  if (!Number.isNaN(mm) && !Number.isNaN(hh) && dom === '*' && mon === '*') {
    const time = `${pad(hh)}:${pad(mm)}`;
    if (dow === '*') return { preset: 'daily', time, day: 1 };
    if (dow === '1-5') return { preset: 'weekdays', time, day: 1 };
    const dayNum = Number.parseInt(dow, 10);
    if (!Number.isNaN(dayNum) && dayNum >= 0 && dayNum <= 6) {
      return { preset: 'weekly', time, day: dayNum };
    }
  }
  return { preset: 'custom', time: '09:00', day: 1 };
}

export function formatBotTriggerSummary(config: BotOrcaConfig, fallbackCron?: string | null): string {
  if (config.triggerKind === 'manual') return '手动 / @唤醒';
  if (config.triggerKind === 'event') {
    if (config.eventTriggers.length === 0) return '事件触发';
    const labels = config.eventTriggers.map(
      (id) => BOT_EVENT_TRIGGER_OPTIONS.find((opt) => opt.id === id)?.label ?? id,
    );
    return labels.length <= 2 ? labels.join(' · ') : `${labels.slice(0, 2).join(' · ')} +${labels.length - 2}`;
  }
  const cron = (config.scheduleCron || fallbackCron || '').trim();
  if (!cron) return '定时计划';
  if (cron === '*/15 * * * *') return '每 15 分钟';
  if (config.schedulePreset === 'hourly') return '每小时';
  if (config.schedulePreset === 'daily') return `每天 ${config.scheduleTime}`;
  if (config.schedulePreset === 'weekdays') return `工作日 ${config.scheduleTime}`;
  if (config.schedulePreset === 'weekly') {
    const dayLabel = BOT_WEEKDAY_LABELS.find((d) => d.value === config.scheduleDay)?.label ?? '周一';
    return `每${dayLabel} ${config.scheduleTime}`;
  }
  return cron;
}

export function createConfigFromTemplate(templateId: BotTemplateId): BotOrcaConfig {
  const tpl = getBotTemplate(templateId);
  return {
    templateId: tpl.id,
    purpose: tpl.purpose,
    watches: tpl.watches,
    does: tpl.does,
    reports: tpl.reports,
    instructions: tpl.instructions,
    memoryEnabled: tpl.defaultMemoryScope !== 'off',
    memoryScope: tpl.defaultMemoryScope,
    memoryProjects: 'all',
    boundRepos: [],
    triggerKind: tpl.triggerKind,
    schedulePreset: tpl.schedulePreset,
    scheduleTime: tpl.scheduleTime,
    scheduleDay: tpl.scheduleDay,
    scheduleCron: tpl.scheduleCron,
    timezone: '',
    eventTriggers: [...tpl.eventTriggers],
    precheckCmd: tpl.precheckCmd,
    runsIn: tpl.runsIn,
    resultsTo: tpl.resultsTo,
    permissionMode: 'auto',
    mcpTools: [],
    skills: [...tpl.recommendedSkills],
  };
}

export function composeSoulMarkdown(name: string, config: BotOrcaConfig): string {
  if (config.instructions.trim()) return config.instructions.trim();
  const lines: string[] = [];
  if (name.trim()) {
    lines.push(`# ${name.trim()}`, '');
  }
  if (config.purpose.trim()) {
    lines.push(config.purpose.trim(), '');
  }
  if (config.watches.trim()) {
    lines.push('## 关注什么 (Watches)', config.watches.trim(), '');
  }
  if (config.does.trim()) {
    lines.push('## 做什么 (Does)', config.does.trim(), '');
  }
  if (config.reports.trim()) {
    lines.push('## 如何汇报 (Reports)', config.reports.trim(), '');
  }
  return lines.join('\n').trim();
}

const META_MARKER_PREFIX = '<!--keel-orca-bot:v1:';
const META_MARKER_SUFFIX = '-->';
const META_MARKER_OPEN = '<!--';
const META_MARKER_TAG = 'keel-orca-bot';
const BOT_PURPOSE_CACHE_LIMIT = 128;
const BOT_PURPOSE_CACHE_MAX_KEY_CHARS = 32_768;
const BOT_PURPOSE_CACHE_MAX_TOTAL_CHARS = 512 * 1024;

const BOT_TEMPLATE_ID_SET: ReadonlySet<BotTemplateId> = new Set([
  'supervisor',
  'server-ops',
  'pr-review',
  'release',
  'architect',
  'support',
  'custom',
]);

const BOT_SCHEDULE_PRESET_SET: ReadonlySet<BotSchedulePreset> = new Set([
  'every_15m',
  'hourly',
  'daily',
  'weekdays',
  'weekly',
  'custom',
]);

const CLOSING_PUNCT_PREFIX_RE = /^[。，、；：！？.,;:!?）)\]】》」』”’]/;
const TRAILING_SUMMARY_PUNCT: ReadonlySet<string> = new Set([
  '，',
  '、',
  ',',
  ';',
  '；',
  ':',
  '：',
  '(',
  '[',
  '（',
  '【',
  '《',
  '「',
  '-',
]);
const UNICODE_WS_RE = /\s/;
const botPurposeCache = new Map<string, string>();
let botPurposeCacheChars = 0;
const graphemeSegmenter: Intl.Segmenter | null =
  typeof Intl !== 'undefined' && typeof Intl.Segmenter === 'function'
    ? new Intl.Segmenter(undefined, { granularity: 'grapheme' })
    : null;

interface BotMetaBlockSpan {
  start: number;
  end: number;
  jsonStart: number;
  jsonEnd: number;
}

interface BotDescriptionScanResult {
  visible: string;
  firstJsonStart: number;
  firstJsonEnd: number;
  matchedAny: boolean;
}

export interface BotSummaryFormatOptions {
  /** Maximum character count (grapheme-cluster safe) with ellipsis truncation. */
  maxChars?: number;
  /** Fallback text when no non-empty summary can be extracted. */
  fallback?: string;
}

export interface BotSettingsSubtitle {
  /** Compact subtitle line rendered in Settings: `节点 · 模型 · 一句话职责`. */
  text: string;
  /** Full sanitized single-line subtitle for tooltip (`title`) without truncation. */
  title: string;
  /** Compact extracted one-line bot purpose/summary (empty when none). */
  summary: string;
  /** Full sanitized single-line bot purpose/summary without length truncation. */
  fullSummary: string;
}

function isAsciiWhitespace(code: number): boolean {
  return code === 32 || code === 9 || code === 10 || code === 13 || code === 12 || code === 11;
}

function isAsciiDigit(code: number): boolean {
  return code >= 48 && code <= 57;
}

function matchesAsciiInsensitive(raw: string, offset: number, lowerToken: string): boolean {
  const tokenLen = lowerToken.length;
  if (offset + tokenLen > raw.length) return false;
  for (let i = 0; i < tokenLen; i += 1) {
    let code = raw.charCodeAt(offset + i);
    if (code >= 65 && code <= 90) code += 32;
    if (code !== lowerToken.charCodeAt(i)) return false;
  }
  return true;
}

function matchBotMetaHeader(
  raw: string,
  openIdx: number,
): { kind: 'full'; payloadStart: number } | { kind: 'truncated_prefix'; end: number } | null {
  const len = raw.length;
  let p = openIdx + META_MARKER_OPEN.length;
  while (p < len && isAsciiWhitespace(raw.charCodeAt(p))) {
    p += 1;
  }

  if (!matchesAsciiInsensitive(raw, p, META_MARKER_TAG)) {
    return null;
  }
  p += META_MARKER_TAG.length;

  // Case 1: `<!--keel-orca-bot:...` (versioned `v\d+:` or unversioned `:` payload)
  if (p < len && raw.charCodeAt(p) === 58 /* ':' */) {
    p += 1;
    // Check optional version prefix `v\d+:` (or truncated `v\d*` at EOF / `-->`)
    if (p < len) {
      const ch = raw.charCodeAt(p);
      if (ch === 118 /* 'v' */ || ch === 86 /* 'V' */) {
        let vEnd = p + 1;
        while (vEnd < len && isAsciiDigit(raw.charCodeAt(vEnd))) {
          vEnd += 1;
        }
        if (vEnd > p + 1 && vEnd < len && raw.charCodeAt(vEnd) === 58 /* ':' */) {
          return { kind: 'full', payloadStart: vEnd + 1 };
        }
        // Truncated version prefix like `<!--keel-orca-bot:v1` or `<!--keel-orca-bot:v1 -->`
        let wsAfterV = vEnd;
        while (wsAfterV < len && isAsciiWhitespace(raw.charCodeAt(wsAfterV))) {
          wsAfterV += 1;
        }
        if (wsAfterV === len) {
          return { kind: 'truncated_prefix', end: len };
        }
        if (raw.startsWith(META_MARKER_SUFFIX, wsAfterV)) {
          return { kind: 'truncated_prefix', end: wsAfterV + META_MARKER_SUFFIX.length };
        }
      }
    }
    return { kind: 'full', payloadStart: p };
  }

  // Case 2: Truncated prefix without colon like `<!--keel-orca-bot` at EOF or `<!--keel-orca-bot -->`
  let wsAfterTag = p;
  while (wsAfterTag < len && isAsciiWhitespace(raw.charCodeAt(wsAfterTag))) {
    wsAfterTag += 1;
  }
  if (wsAfterTag === len) {
    return { kind: 'truncated_prefix', end: len };
  }
  if (raw.startsWith(META_MARKER_SUFFIX, wsAfterTag)) {
    return { kind: 'truncated_prefix', end: wsAfterTag + META_MARKER_SUFFIX.length };
  }
  return null;
}

function scanBotMetaBlockAt(raw: string, openIdx: number): BotMetaBlockSpan | null {
  const header = matchBotMetaHeader(raw, openIdx);
  if (!header) return null;
  if (header.kind === 'truncated_prefix') {
    return { start: openIdx, end: header.end, jsonStart: -1, jsonEnd: -1 };
  }

  const len = raw.length;
  const payloadStart = header.payloadStart;
  let contentStart = payloadStart;
  while (contentStart < len && isAsciiWhitespace(raw.charCodeAt(contentStart))) {
    contentStart += 1;
  }

  if (contentStart >= len) {
    return { start: openIdx, end: len, jsonStart: -1, jsonEnd: -1 };
  }

  const firstCode = raw.charCodeAt(contentStart);

  // Subcase A: JSON object payload `{...}` — linear O(N) brace + string-escape scan.
  // In valid JSON, `-->` can never appear outside string literals, so hitting `-->` while
  // `!inString` immediately closes a malformed block in O(1) without scanning past it.
  if (firstCode === 123 /* '{' */) {
    let depth = 0;
    let inString = false;
    let escaped = false;
    let jsonEnd = -1;

    for (let i = contentStart; i < len; i += 1) {
      const code = raw.charCodeAt(i);
      if (inString) {
        if (escaped) {
          escaped = false;
        } else if (code === 92 /* '\\' */) {
          escaped = true;
        } else if (code === 34 /* '"' */) {
          inString = false;
        }
        continue;
      }

      if (code === 34 /* '"' */) {
        inString = true;
        continue;
      }
      if (code === 123 /* '{' */) {
        depth += 1;
        continue;
      }
      if (code === 125 /* '}' */) {
        depth -= 1;
        if (depth === 0) {
          jsonEnd = i + 1;
          break;
        }
        continue;
      }
      if (code === 45 /* '-' */ && raw.startsWith(META_MARKER_SUFFIX, i)) {
        return {
          start: openIdx,
          end: i + META_MARKER_SUFFIX.length,
          jsonStart: -1,
          jsonEnd: -1,
        };
      }
      if (code === 60 /* '<' */ && raw.startsWith(META_MARKER_OPEN, i)) {
        // `<` is invalid outside JSON strings: stop before the next comment so neither
        // ordinary HTML comments nor subsequent valid metadata blocks are swallowed.
        return {
          start: openIdx,
          end: i,
          jsonStart: -1,
          jsonEnd: -1,
        };
      }
    }

    if (jsonEnd !== -1) {
      let afterJson = jsonEnd;
      while (afterJson < len && isAsciiWhitespace(raw.charCodeAt(afterJson))) {
        afterJson += 1;
      }
      if (raw.startsWith(META_MARKER_SUFFIX, afterJson)) {
        return {
          start: openIdx,
          end: afterJson + META_MARKER_SUFFIX.length,
          jsonStart: contentStart,
          jsonEnd,
        };
      }
      // Valid JSON object missing a closing `-->`: strip only through `jsonEnd` so following
      // visible text or ordinary HTML comments are never swallowed.
      return {
        start: openIdx,
        end: jsonEnd,
        jsonStart: contentStart,
        jsonEnd,
      };
    }

    // Unclosed / truncated JSON object reaching EOF: strip fail-safe to EOF.
    return { start: openIdx, end: len, jsonStart: -1, jsonEnd: -1 };
  }

  // Subcase B1: Non-object JSON array payload `[...]` — linear O(N) bracket + string-escape scan.
  if (firstCode === 91 /* '[' */) {
    let bracketDepth = 0;
    let inString = false;
    let escaped = false;
    let arrayEnd = -1;

    for (let i = contentStart; i < len; i += 1) {
      const code = raw.charCodeAt(i);
      if (inString) {
        if (escaped) {
          escaped = false;
        } else if (code === 92 /* '\\' */) {
          escaped = true;
        } else if (code === 34 /* '"' */) {
          inString = false;
        }
        continue;
      }
      if (code === 34 /* '"' */) {
        inString = true;
        continue;
      }
      if (code === 91 /* '[' */) {
        bracketDepth += 1;
        continue;
      }
      if (code === 93 /* ']' */) {
        bracketDepth -= 1;
        if (bracketDepth === 0) {
          arrayEnd = i + 1;
          break;
        }
        continue;
      }
      if (code === 45 /* '-' */ && raw.startsWith(META_MARKER_SUFFIX, i)) {
        return {
          start: openIdx,
          end: i + META_MARKER_SUFFIX.length,
          jsonStart: -1,
          jsonEnd: -1,
        };
      }
      if (code === 60 /* '<' */ && raw.startsWith(META_MARKER_OPEN, i)) {
        return {
          start: openIdx,
          end: i,
          jsonStart: -1,
          jsonEnd: -1,
        };
      }
    }

    if (arrayEnd !== -1) {
      let afterArr = arrayEnd;
      while (afterArr < len && isAsciiWhitespace(raw.charCodeAt(afterArr))) {
        afterArr += 1;
      }
      if (raw.startsWith(META_MARKER_SUFFIX, afterArr)) {
        return {
          start: openIdx,
          end: afterArr + META_MARKER_SUFFIX.length,
          jsonStart: -1,
          jsonEnd: -1,
        };
      }
      return { start: openIdx, end: arrayEnd, jsonStart: -1, jsonEnd: -1 };
    }

    return { start: openIdx, end: len, jsonStart: -1, jsonEnd: -1 };
  }

  // Subcase B2: Non-object JSON string payload `"..."` — stop at closing quote + optional `-->`.
  if (firstCode === 34 /* '"' */) {
    let escaped = false;
    let strEnd = -1;

    for (let i = contentStart + 1; i < len; i += 1) {
      const code = raw.charCodeAt(i);
      if (escaped) {
        escaped = false;
      } else if (code === 92 /* '\\' */) {
        escaped = true;
      } else if (code === 34 /* '"' */) {
        strEnd = i + 1;
        break;
      }
    }

    if (strEnd !== -1) {
      let afterStr = strEnd;
      while (afterStr < len && isAsciiWhitespace(raw.charCodeAt(afterStr))) {
        afterStr += 1;
      }
      if (raw.startsWith(META_MARKER_SUFFIX, afterStr)) {
        return {
          start: openIdx,
          end: afterStr + META_MARKER_SUFFIX.length,
          jsonStart: -1,
          jsonEnd: -1,
        };
      }
      return { start: openIdx, end: strEnd, jsonStart: -1, jsonEnd: -1 };
    }

    return { start: openIdx, end: len, jsonStart: -1, jsonEnd: -1 };
  }

  // Subcase C: Corrupted non-JSON payload — single-pass O(N) scan stopping at whichever comes
  // first (`-->` or a new `<!--`), guaranteeing strictly linear total complexity.
  for (let i = payloadStart; i < len; i += 1) {
    const code = raw.charCodeAt(i);
    if (code === 45 /* '-' */ && raw.startsWith(META_MARKER_SUFFIX, i)) {
      return {
        start: openIdx,
        end: i + META_MARKER_SUFFIX.length,
        jsonStart: -1,
        jsonEnd: -1,
      };
    }
    if (code === 60 /* '<' */ && raw.startsWith(META_MARKER_OPEN, i)) {
      return {
        start: openIdx,
        end: i,
        jsonStart: -1,
        jsonEnd: -1,
      };
    }
  }
  return { start: openIdx, end: len, jsonStart: -1, jsonEnd: -1 };
}

function findNextBotMetaBlock(raw: string, fromIndex: number): BotMetaBlockSpan | null {
  let searchFrom = fromIndex;
  while (searchFrom < raw.length) {
    const openIdx = raw.indexOf(META_MARKER_OPEN, searchFrom);
    if (openIdx === -1) return null;
    const block = scanBotMetaBlockAt(raw, openIdx);
    if (block) return block;
    searchFrom = openIdx + META_MARKER_OPEN.length;
  }
  return null;
}

function appendCleanPart(parts: string[], segment: string): void {
  if (!segment) return;
  if (parts.length === 0) {
    parts.push(segment);
    return;
  }

  const prev = parts[parts.length - 1];
  const prevEndsNewline = prev.endsWith('\n') || prev.endsWith('\r');
  if (prevEndsNewline) {
    if (segment.startsWith('\r\n')) {
      if (segment.length > 2) parts.push(segment.slice(2));
      return;
    }
    if (segment.startsWith('\n') || segment.startsWith('\r')) {
      if (segment.length > 1) parts.push(segment.slice(1));
      return;
    }
    parts.push(segment);
    return;
  }

  const prevLastChar = prev[prev.length - 1];
  const segFirstChar = segment[0];
  const prevEndsWs = UNICODE_WS_RE.test(prevLastChar);
  const segStartsWs = UNICODE_WS_RE.test(segFirstChar);

  if (prevEndsWs && segStartsWs) {
    let trimIdx = 0;
    while (trimIdx < segment.length) {
      const ch = segment[trimIdx];
      if (ch === '\n' || ch === '\r' || !UNICODE_WS_RE.test(ch)) break;
      trimIdx += 1;
    }
    if (trimIdx < segment.length) {
      parts.push(segment.slice(trimIdx));
    }
    return;
  }

  if (!prevEndsWs && !segStartsWs) {
    if (!CLOSING_PUNCT_PREFIX_RE.test(segment)) {
      parts.push(' ');
    }
    parts.push(segment);
    return;
  }

  parts.push(segment);
}

function scanBotDescription(raw: string): BotDescriptionScanResult {
  let cursor = 0;
  let searchFrom = 0;
  let matchedAny = false;
  let firstJsonStart = -1;
  let firstJsonEnd = -1;
  const parts: string[] = [];

  while (searchFrom < raw.length) {
    const openIdx = raw.indexOf(META_MARKER_OPEN, searchFrom);
    if (openIdx === -1) break;
    const block = scanBotMetaBlockAt(raw, openIdx);
    if (!block) {
      searchFrom = openIdx + META_MARKER_OPEN.length;
      continue;
    }
    matchedAny = true;
    if (firstJsonStart === -1 && block.jsonStart >= 0 && block.jsonEnd > block.jsonStart) {
      firstJsonStart = block.jsonStart;
      firstJsonEnd = block.jsonEnd;
    }
    if (block.start > cursor) {
      appendCleanPart(parts, raw.slice(cursor, block.start));
    }
    cursor = block.end;
    searchFrom = block.end;
  }

  if (!matchedAny) {
    return {
      visible: raw.trim(),
      firstJsonStart: -1,
      firstJsonEnd: -1,
      matchedAny: false,
    };
  }

  if (cursor < raw.length) {
    appendCleanPart(parts, raw.slice(cursor));
  }

  return {
    visible: parts.join('').trim(),
    firstJsonStart,
    firstJsonEnd,
    matchedAny: true,
  };
}

function isPlainRecord(val: unknown): val is Record<string, unknown> {
  return typeof val === 'object' && val !== null && !Array.isArray(val);
}

function asString(val: unknown, fallback = ''): string {
  return typeof val === 'string' ? val : fallback;
}

function asStringArray(val: unknown): string[] {
  if (!Array.isArray(val)) return [];
  return val.filter((item): item is string => typeof item === 'string');
}

function sanitizeMcpTools(val: unknown): BotMcpTool[] {
  if (!Array.isArray(val)) return [];
  const tools: BotMcpTool[] = [];
  for (const item of val) {
    if (!isPlainRecord(item)) continue;
    const id = asString(item.id);
    const name = asString(item.name);
    const source = asString(item.source);
    if (!id && !name) continue;
    tools.push({
      id: id || name,
      name: name || id,
      source,
      kind: item.kind === 'url' ? 'url' : 'command',
      enabled: typeof item.enabled === 'boolean' ? item.enabled : true,
      ...(typeof item.needsAuth === 'boolean' ? { needsAuth: item.needsAuth } : {}),
    });
  }
  return tools;
}

function sanitizeMemoryProjects(val: unknown): 'all' | string[] {
  if (val === 'all') return 'all';
  if (Array.isArray(val)) return asStringArray(val);
  return 'all';
}

function tryExtractPurposeFromJsonSlice(raw: string, start: number, end: number): string {
  if (start < 0 || end <= start) return '';
  try {
    const parsed: unknown = JSON.parse(raw.slice(start, end));
    if (isPlainRecord(parsed) && typeof parsed.purpose === 'string') {
      return stripBotMetadataComments(parsed.purpose);
    }
  } catch {
    // Ignore malformed JSON blocks
  }
  return '';
}

function rememberBotPurpose(key: string, value: string): string {
  if (key.length > BOT_PURPOSE_CACHE_MAX_KEY_CHARS) {
    return value;
  }
  const existing = botPurposeCache.get(key);
  if (existing !== undefined) {
    botPurposeCacheChars -= key.length + existing.length;
    botPurposeCache.delete(key);
  }
  const entryChars = key.length + value.length;
  if (entryChars > BOT_PURPOSE_CACHE_MAX_TOTAL_CHARS) {
    return value;
  }
  while (
    botPurposeCache.size > 0 &&
    (botPurposeCache.size >= BOT_PURPOSE_CACHE_LIMIT ||
      botPurposeCacheChars + entryChars > BOT_PURPOSE_CACHE_MAX_TOTAL_CHARS)
  ) {
    const oldestEntry = botPurposeCache.entries().next().value;
    if (!oldestEntry) break;
    botPurposeCache.delete(oldestEntry[0]);
    botPurposeCacheChars -= oldestEntry[0].length + oldestEntry[1].length;
  }
  botPurposeCache.set(key, value);
  botPurposeCacheChars += entryChars;
  return value;
}

export function hasBotMetadataComment(raw: string | null | undefined): boolean {
  if (typeof raw !== 'string' || !raw || !raw.includes(META_MARKER_OPEN)) return false;
  return findNextBotMetaBlock(raw, 0) !== null;
}

export function stripBotMetadataComments(raw: string | null | undefined): string {
  if (typeof raw !== 'string' || !raw) return '';
  if (!raw.includes(META_MARKER_OPEN)) return raw.trim();
  return scanBotDescription(raw).visible;
}

export function extractBotPurpose(description: string | null | undefined): string {
  if (typeof description !== 'string' || !description) return '';
  if (!description.includes(META_MARKER_OPEN)) return description.trim();

  if (description.length <= BOT_PURPOSE_CACHE_MAX_KEY_CHARS) {
    const cached = botPurposeCache.get(description);
    if (cached !== undefined) {
      botPurposeCache.delete(description);
      botPurposeCache.set(description, cached);
      return cached;
    }
  }

  const scanned = scanBotDescription(description);
  if (scanned.visible) {
    return rememberBotPurpose(description, scanned.visible);
  }
  if (!scanned.matchedAny || scanned.firstJsonStart < 0) {
    return rememberBotPurpose(description, '');
  }

  // Fallback when description contains only embedded metadata comments without outer visible text
  const fromFirst = tryExtractPurposeFromJsonSlice(
    description,
    scanned.firstJsonStart,
    scanned.firstJsonEnd,
  );
  if (fromFirst) {
    return rememberBotPurpose(description, fromFirst);
  }

  // If the first JSON object block failed to parse or lacked `purpose`, inspect subsequent blocks
  let cursor = scanned.firstJsonEnd;
  while (cursor < description.length) {
    const block = findNextBotMetaBlock(description, cursor);
    if (!block) break;
    if (block.jsonStart >= 0 && block.jsonStart !== scanned.firstJsonStart) {
      const fromNext = tryExtractPurposeFromJsonSlice(description, block.jsonStart, block.jsonEnd);
      if (fromNext) {
        return rememberBotPurpose(description, fromNext);
      }
    }
    cursor = block.end;
  }

  return rememberBotPurpose(description, '');
}

function collectLeadingUnits(text: string, limit: number): { units: string[]; exceeded: boolean } {
  const units: string[] = [];
  if (graphemeSegmenter) {
    for (const seg of graphemeSegmenter.segment(text)) {
      if (units.length >= limit) {
        return { units, exceeded: true };
      }
      units.push(seg.segment);
    }
    return { units, exceeded: false };
  }
  for (const ch of text) {
    if (units.length >= limit) {
      return { units, exceeded: true };
    }
    units.push(ch);
  }
  return { units, exceeded: false };
}

function trimTrailingSummaryPunctAndSpace(text: string): string {
  let end = text.length;
  while (end > 0) {
    const ch = text[end - 1];
    if (UNICODE_WS_RE.test(ch) || TRAILING_SUMMARY_PUNCT.has(ch)) {
      end -= 1;
    } else {
      break;
    }
  }
  return end === text.length ? text : text.slice(0, end);
}

function truncateSummaryText(text: string, maxChars: number): string {
  if (maxChars <= 0) return '';
  // UTF-16 code-unit length is always >= grapheme cluster count: O(1) zero-alloc fast path.
  if (text.length <= maxChars) return text;

  const { units, exceeded } = collectLeadingUnits(text, maxChars);
  if (!exceeded) return text;
  if (maxChars === 1) return '…';

  const rawTail = units[maxChars - 2] ?? '';
  const nextUnit = units[maxChars - 1] ?? '';
  let cut = units.slice(0, maxChars - 1).join('');

  // Only back off to a word boundary when the raw cut actually splits an ASCII word in half
  // (check before trimEnd so a trailing space at the cut point is preserved as a clean break).
  if (/^[A-Za-z0-9]$/.test(rawTail) && /^[A-Za-z0-9]$/.test(nextUnit)) {
    const lastSpace = cut.lastIndexOf(' ');
    if (lastSpace >= Math.floor(cut.length * 0.65)) {
      cut = cut.slice(0, lastSpace);
    }
  }

  cut = trimTrailingSummaryPunctAndSpace(cut);
  return cut ? `${cut}…` : `${units.slice(0, maxChars - 1).join('').trimEnd()}…`;
}

export function formatBotSummary(
  description: string | null | undefined,
  options?: BotSummaryFormatOptions,
): string {
  const fallback = typeof options?.fallback === 'string' ? options.fallback : '';
  const purpose = extractBotPurpose(description);
  if (!purpose) return fallback;

  const singleLine = purpose.replace(/\s+/g, ' ').trim();
  if (!singleLine) return fallback;

  if (typeof options?.maxChars === 'number' && Number.isFinite(options.maxChars)) {
    return truncateSummaryText(singleLine, Math.floor(options.maxChars));
  }
  return singleLine;
}

export function formatBotSettingsSubtitle(
  bot: Pick<SharedBotRecord, 'hostNodeName' | 'modelId' | 'engine' | 'description'>,
  options?: { maxSummaryChars?: number },
): BotSettingsSubtitle {
  const host = asString(bot?.hostNodeName).trim() || '本机';
  const model = asString(bot?.modelId).trim() || asString(bot?.engine).trim();
  const prefix = model ? `${host} · ${model}` : host;

  const fullSummary = formatBotSummary(bot?.description);
  const rawLimit = options?.maxSummaryChars ?? 120;
  const compactSummary =
    fullSummary && Number.isFinite(rawLimit)
      ? truncateSummaryText(fullSummary, Math.floor(rawLimit))
      : fullSummary;

  return {
    text: compactSummary ? `${prefix} · ${compactSummary}` : prefix,
    title: fullSummary ? `${prefix} · ${fullSummary}` : prefix,
    summary: compactSummary,
    fullSummary,
  };
}

export function mergeSharedBotQuickEditDescription(
  existingBot: SharedBotRecord | null | undefined,
  rawPurposeInput: string,
  rawScheduleCron: string | null | undefined,
): string {
  const cleanPurpose = stripBotMetadataComments(rawPurposeInput);
  if (!existingBot || !hasBotMetadataComment(existingBot.description)) {
    return cleanPurpose;
  }

  const existingCfg = parseBotOrcaConfig(existingBot);
  const nextCron = asString(rawScheduleCron).trim();
  const inferred = inferScheduleFromCron(nextCron || null);

  return serializeBotDescription({
    ...existingCfg,
    purpose: cleanPurpose,
    scheduleCron: nextCron,
    schedulePreset: nextCron ? inferred.preset : existingCfg.schedulePreset,
    scheduleTime: nextCron ? inferred.time : existingCfg.scheduleTime,
    scheduleDay: nextCron ? inferred.day : existingCfg.scheduleDay,
    triggerKind: nextCron
      ? 'schedule'
      : existingCfg.triggerKind === 'schedule'
        ? 'manual'
        : existingCfg.triggerKind,
  });
}

export function serializeBotDescription(config: BotOrcaConfig): string {
  const purpose = stripBotMetadataComments(config.purpose);
  const payload = JSON.stringify(purpose === config.purpose ? config : { ...config, purpose });
  return purpose
    ? `${purpose}\n${META_MARKER_PREFIX}${payload}${META_MARKER_SUFFIX}`
    : `${META_MARKER_PREFIX}${payload}${META_MARKER_SUFFIX}`;
}

export function summarizeBotScope(config: BotOrcaConfig): string {
  const parts: string[] = [];
  if (config.memoryEnabled && config.memoryScope !== 'off') {
    parts.push(`记忆：${BOT_MEMORY_SCOPE_LABELS[config.memoryScope].label}`);
  } else {
    parts.push('无长期记忆');
  }
  if (config.boundRepos.length > 0) {
    parts.push(`工作区 ${config.boundRepos.length}`);
  }
  if (config.mcpTools.filter((t) => t.enabled).length > 0) {
    parts.push(`MCP ${config.mcpTools.filter((t) => t.enabled).length}`);
  }
  if (config.permissionMode === 'guard_destructive') {
    parts.push('高危远程审批');
  } else if (config.permissionMode === 'ask_all') {
    parts.push('全部远程审批');
  }
  if (config.triggerKind === 'schedule') {
    parts.push(formatBotTriggerSummary(config));
  } else if (config.triggerKind === 'event' && config.eventTriggers.length > 0) {
    parts.push(`事件 ${config.eventTriggers.length}`);
  } else {
    parts.push('按需对话');
  }
  return parts.join(' · ');
}

function inferTemplateFromBot(
  bot: SharedBotRecord,
  cleanPurpose: string,
  legacyAgent?: GlobalAgent,
): BotTemplateId {
  if (bot?.isSupervisor) return 'supervisor';
  const hay = `${asString(bot?.handle)} ${asString(bot?.name)} ${cleanPurpose} ${asString(legacyAgent?.role)}`.toLowerCase();
  if (/chief|supervisor|主管|总管/.test(hay)) return 'supervisor';
  if (/ops|巡检|server|运维|docker|systemd/.test(hay)) return 'server-ops';
  if (/review|审查|pr|audit|审计/.test(hay)) return 'pr-review';
  if (/release|发版|build|构建|tag/.test(hay)) return 'release';
  if (/architect|架构/.test(hay)) return 'architect';
  if (/support|排障|oncall|值班|triage/.test(hay)) return 'support';
  return 'custom';
}

function hydrateBotOrcaConfigFromJson(
  rawDesc: string,
  jsonStart: number,
  jsonEnd: number,
  outerVisible: string,
  bot: SharedBotRecord,
): BotOrcaConfig | null {
  if (jsonStart < 0 || jsonEnd <= jsonStart) return null;
  try {
    const parsedUnknown: unknown = JSON.parse(rawDesc.slice(jsonStart, jsonEnd));
    if (!isPlainRecord(parsedUnknown)) return null;

    const parsedScheduleCron = asString(parsedUnknown.scheduleCron, '').trim();
    const effectiveCron = parsedScheduleCron || asString(bot?.scheduleCron, '').trim();
    const inferredSchedule = inferScheduleFromCron(effectiveCron || null);
    const memoryScope: BotMemoryScope =
      parsedUnknown.memoryScope === 'off' ||
      parsedUnknown.memoryScope === 'bot_private' ||
      parsedUnknown.memoryScope === 'project' ||
      parsedUnknown.memoryScope === 'global'
        ? parsedUnknown.memoryScope
        : 'bot_private';
    const innerPurpose =
      typeof parsedUnknown.purpose === 'string'
        ? stripBotMetadataComments(parsedUnknown.purpose)
        : '';
    const templateId: BotTemplateId =
      typeof parsedUnknown.templateId === 'string' &&
      BOT_TEMPLATE_ID_SET.has(parsedUnknown.templateId as BotTemplateId)
        ? (parsedUnknown.templateId as BotTemplateId)
        : 'custom';
    const schedulePreset: BotSchedulePreset =
      typeof parsedUnknown.schedulePreset === 'string' &&
      BOT_SCHEDULE_PRESET_SET.has(parsedUnknown.schedulePreset as BotSchedulePreset)
        ? (parsedUnknown.schedulePreset as BotSchedulePreset)
        : inferredSchedule.preset;
    const scheduleDay =
      typeof parsedUnknown.scheduleDay === 'number' &&
      Number.isInteger(parsedUnknown.scheduleDay) &&
      parsedUnknown.scheduleDay >= 0 &&
      parsedUnknown.scheduleDay <= 6
        ? parsedUnknown.scheduleDay
        : inferredSchedule.day;

    return {
      templateId,
      // Align precedence with extractBotPurpose: outer visible text wins; fall back to JSON purpose.
      purpose: outerVisible || innerPurpose,
      watches: asString(parsedUnknown.watches),
      does: asString(parsedUnknown.does),
      reports: asString(parsedUnknown.reports),
      instructions: asString(parsedUnknown.instructions),
      memoryEnabled:
        typeof parsedUnknown.memoryEnabled === 'boolean'
          ? parsedUnknown.memoryEnabled
          : memoryScope !== 'off',
      memoryScope,
      memoryProjects: sanitizeMemoryProjects(parsedUnknown.memoryProjects),
      boundRepos: asStringArray(parsedUnknown.boundRepos),
      triggerKind:
        parsedUnknown.triggerKind === 'schedule' ||
        parsedUnknown.triggerKind === 'event' ||
        parsedUnknown.triggerKind === 'manual'
          ? parsedUnknown.triggerKind
          : effectiveCron
            ? 'schedule'
            : 'manual',
      schedulePreset,
      scheduleTime: asString(parsedUnknown.scheduleTime).trim() || inferredSchedule.time,
      scheduleDay,
      scheduleCron: effectiveCron,
      timezone: asString(parsedUnknown.timezone).trim(),
      eventTriggers: asStringArray(parsedUnknown.eventTriggers),
      precheckCmd: asString(parsedUnknown.precheckCmd),
      runsIn: parsedUnknown.runsIn === 'new_chat' ? 'new_chat' : 'home_chat',
      resultsTo:
        parsedUnknown.resultsTo === 'thread' || parsedUnknown.resultsTo === 'push'
          ? parsedUnknown.resultsTo
          : 'home_chat',
      permissionMode:
        parsedUnknown.permissionMode === 'guard_destructive' ||
        parsedUnknown.permissionMode === 'ask_all'
          ? parsedUnknown.permissionMode
          : 'auto',
      mcpTools: sanitizeMcpTools(parsedUnknown.mcpTools),
      skills: asStringArray(parsedUnknown.skills),
    };
  } catch {
    return null;
  }
}

export function parseBotOrcaConfig(
  bot: SharedBotRecord,
  legacyAgent?: GlobalAgent,
): BotOrcaConfig {
  const rawDesc = asString(bot?.description);
  let cleanPurpose = '';
  if (rawDesc.includes(META_MARKER_OPEN)) {
    const scanned = scanBotDescription(rawDesc);
    const outerVisible = scanned.visible;
    if (scanned.firstJsonStart >= 0) {
      const fromFirst = hydrateBotOrcaConfigFromJson(
        rawDesc,
        scanned.firstJsonStart,
        scanned.firstJsonEnd,
        outerVisible,
        bot,
      );
      if (fromFirst) return fromFirst;

      // Fallback: inspect subsequent JSON object blocks only if the first candidate failed to parse
      let cursor = scanned.firstJsonEnd;
      while (cursor < rawDesc.length) {
        const block = findNextBotMetaBlock(rawDesc, cursor);
        if (!block) break;
        if (block.jsonStart >= 0 && block.jsonStart !== scanned.firstJsonStart) {
          const fromNext = hydrateBotOrcaConfigFromJson(
            rawDesc,
            block.jsonStart,
            block.jsonEnd,
            outerVisible,
            bot,
          );
          if (fromNext) return fromNext;
        }
        cursor = block.end;
      }
    }
    cleanPurpose = outerVisible;
  } else {
    cleanPurpose = rawDesc.trim();
  }

  const templateId = inferTemplateFromBot(bot, cleanPurpose, legacyAgent);
  const safeBotCron = asString(bot?.scheduleCron) || null;
  const inferredSchedule = inferScheduleFromCron(safeBotCron);
  const purpose = cleanPurpose || legacyAgent?.role || '';
  const legacyScope: BotMemoryScope = legacyAgent
    ? legacyAgent.memoryScope === 'off'
      ? 'off'
      : legacyAgent.memoryScope === 'global' || legacyAgent.globalMemoryEnabled
        ? 'global'
        : 'project'
    : 'bot_private';

  return {
    templateId,
    purpose,
    watches: legacyAgent?.autoTrigger ? `自动触发条件：${legacyAgent.autoTrigger}` : '',
    does: legacyAgent?.instructions ?? purpose,
    reports: '默认在 Home Chat 输出结构化结论与下一步建议',
    instructions: legacyAgent?.instructions ?? purpose,
    memoryEnabled: legacyScope !== 'off',
    memoryScope: legacyScope,
    memoryProjects: legacyAgent?.memoryProjects ?? 'all',
    boundRepos: [],
    triggerKind: safeBotCron ? 'schedule' : 'manual',
    schedulePreset: inferredSchedule.preset,
    scheduleTime: inferredSchedule.time,
    scheduleDay: inferredSchedule.day,
    scheduleCron: safeBotCron ?? '',
    timezone: '',
    eventTriggers: [],
    precheckCmd: '',
    runsIn: 'home_chat',
    resultsTo: 'home_chat',
    permissionMode: 'auto',
    mcpTools: [],
    skills: legacyAgent?.skills ? [...legacyAgent.skills] : [],
  };
}

export function normalizeBotHandle(raw: string): string {
  const cleaned = raw
    .trim()
    .replace(/^@+/, '')
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, '-')
    .replace(/^-+|-+$/g, '');
  return cleaned ? `@${cleaned}` : '@bot';
}

export function legacyAgentToBotRecord(
  agent: GlobalAgent,
  defaultHost?: MeshNodeRecord | null,
): SharedBotRecord {
  const memScope: BotMemoryScope =
    agent.memoryScope === 'off'
      ? 'off'
      : agent.memoryScope === 'global' || agent.globalMemoryEnabled
        ? 'global'
        : 'project';

  const config: BotOrcaConfig = {
    templateId: agent.handle.includes('architect')
      ? 'architect'
      : agent.handle.includes('review')
        ? 'pr-review'
        : 'custom',
    purpose: agent.role || agent.instructions,
    watches: agent.autoTrigger ?? '',
    does: agent.instructions,
    reports: '在 Home Chat 或调用线程中输出结构化结论',
    instructions: agent.instructions,
    memoryEnabled: memScope !== 'off',
    memoryScope: memScope,
    memoryProjects: agent.memoryProjects ?? 'all',
    boundRepos: [],
    triggerKind: 'manual',
    schedulePreset: 'daily',
    scheduleTime: '09:00',
    scheduleDay: 1,
    scheduleCron: '',
    timezone: '',
    eventTriggers: [],
    precheckCmd: '',
    runsIn: 'home_chat',
    resultsTo: 'home_chat',
    permissionMode: 'auto',
    mcpTools: [],
    skills: [...agent.skills],
  };

  const nowIso = new Date().toISOString();
  return {
    id: agent.id,
    name: agent.name,
    handle: normalizeBotHandle(agent.handle),
    description: serializeBotDescription(config),
    hostNodeId: defaultHost?.nodeId ?? 'local',
    hostNodeName: defaultHost?.displayName ?? '本机',
    engine: agent.engine,
    modelId: null,
    effort: null,
    scheduleCron: null,
    status: 'online',
    scopeSummary: summarizeBotScope(config),
    threadId: null,
    lastRunAt: null,
    lastSummary: null,
    createdAt: nowIso,
    updatedAt: nowIso,
  };
}

export function buildUpsertRequestFromBot(
  bot: SharedBotRecord,
  config: BotOrcaConfig,
  overrides?: Partial<UpsertSharedBotRequest>,
): UpsertSharedBotRequest {
  const effectiveCron =
    config.triggerKind === 'schedule'
      ? buildCronFromPreset(
          config.schedulePreset,
          config.scheduleTime,
          config.scheduleDay,
          config.scheduleCron,
        ) || null
      : null;

  const finalConfig: BotOrcaConfig = {
    ...config,
    scheduleCron: effectiveCron ?? config.scheduleCron,
  };

  return {
    id: bot.id,
    name: bot.name,
    handle: normalizeBotHandle(bot.handle),
    description: serializeBotDescription(finalConfig),
    hostNodeId: bot.hostNodeId,
    hostNodeName: bot.hostNodeName,
    engine: bot.engine,
    modelId: bot.modelId,
    effort: bot.effort,
    scheduleCron: effectiveCron,
    status: bot.status,
    scopeSummary: summarizeBotScope(finalConfig),
    threadId: bot.threadId,
    lastRunAt: bot.lastRunAt,
    lastSummary: bot.lastSummary,
    isSupervisor: bot.isSupervisor,
    ...overrides,
  };
}

export function isServerHostNode(node?: MeshNodeRecord | null): boolean {
  if (!node) return false;
  const role = node.role.toLowerCase();
  return role.includes('super') || role.includes('runner') || node.platform === 'server';
}

export function isMobileHostNode(node?: MeshNodeRecord | null): boolean {
  if (!node) return false;
  const role = node.role.toLowerCase();
  const os = node.os.toLowerCase();
  return role === 'mobile' || node.platform === 'mobile' || os === 'ios' || os === 'android';
}

export function formatHostRoleLabel(node: MeshNodeRecord): string {
  const role = node.role.toLowerCase();
  if (role.includes('super')) return 'SuperNode · 7×24 常驻';
  if (role.includes('runner')) return 'Runner 节点';
  if (isMobileHostNode(node)) return '移动审批端';
  if (node.isSelf) return '本机';
  return '工作站';
}

export function formatHostPathTelemetry(node: MeshNodeRecord): string {
  return formatMeshPathKindLabel(node.pathKind, {
    online: node.online,
    isRevoked: node.isRevoked,
    rttMs: node.rttMs,
    separator: ' · ',
    showLocalRtt: true,
  }).label;
}

export function formatHostOsArch(node: MeshNodeRecord): string {
  const osRaw = node.os.toLowerCase();
  const osLabel =
    osRaw === 'macos' || osRaw === 'darwin'
      ? 'macOS'
      : osRaw === 'windows' || osRaw === 'win32'
        ? 'Windows'
        : osRaw === 'linux'
          ? 'Linux'
          : osRaw === 'ios'
            ? 'iOS'
            : node.os;
  return node.arch ? `${osLabel} ${node.arch}` : osLabel;
}

export function detectEngineCapabilityTokens(node: MeshNodeRecord): string[] {
  const engineWords = new Set([
    'agy',
    'antigravity',
    'claude',
    'claudecode',
    'codex',
    'cdx',
    'opencode',
    'goose',
    'gemini',
    'pi',
    'cursor',
    'copilot',
    'aider',
    'cline',
    'amp',
    'kimi',
    'qwen',
    'grok',
  ]);
  return node.capabilities.filter((cap) => engineWords.has(cap.toLowerCase()));
}

export interface BotModelChoice {
  value: string;
  name: string;
  description?: string | null;
}

export interface IndexedBotModelChoice<T extends BotModelChoice = BotModelChoice> {
  choice: T;
  nameLower: string;
  valueLower: string;
  descLower: string;
  nameCompact: string | null;
  valueCompact: string | null;
  descCompact: string | null;
}

const MODEL_SEARCH_SEP_RE = /[\s\-_/.:·•－＿／．：]+/g;
const botModelIndexCache = new WeakMap<
  readonly BotModelChoice[],
  IndexedBotModelChoice<BotModelChoice>[]
>();

function normalizeModelCompactText(lowerText: string): string {
  return lowerText.replace(MODEL_SEARCH_SEP_RE, '');
}

function parseModelSearchTokens(
  query: string | null | undefined,
): Array<{ raw: string; compact: string }> {
  if (typeof query !== 'string') return [];
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return [];
  const parts = trimmed.split(/\s+/);
  const tokens: Array<{ raw: string; compact: string }> = [];
  for (let i = 0; i < parts.length; i += 1) {
    const raw = parts[i];
    if (!raw) continue;
    tokens.push({ raw, compact: normalizeModelCompactText(raw) });
  }
  return tokens;
}

export function dedupeBotModelChoices<T extends BotModelChoice>(
  choices: readonly T[] | null | undefined,
): T[] {
  if (!Array.isArray(choices) || choices.length === 0) return [];
  const seen = new Set<string>();
  const unique: T[] = [];
  for (let i = 0; i < choices.length; i += 1) {
    const item = choices[i];
    if (!item || typeof item !== 'object') continue;
    const val = asString(item.value);
    if (!val || seen.has(val)) continue;
    seen.add(val);
    unique.push(item);
  }
  return unique;
}

export function createBotModelSearchIndex<T extends BotModelChoice>(
  choices: readonly T[] | null | undefined,
): IndexedBotModelChoice<T>[] {
  if (!Array.isArray(choices) || choices.length === 0) return [];
  const indexed: IndexedBotModelChoice<T>[] = [];
  for (let i = 0; i < choices.length; i += 1) {
    const choice = choices[i];
    if (!choice || typeof choice !== 'object') continue;
    indexed.push({
      choice,
      nameLower: asString(choice.name).toLowerCase(),
      valueLower: asString(choice.value).toLowerCase(),
      descLower: asString(choice.description).toLowerCase(),
      nameCompact: null,
      valueCompact: null,
      descCompact: null,
    });
  }
  return indexed;
}

export function doesDefaultModelOptionMatchQuery(query: string | null | undefined): boolean {
  const tokens = parseModelSearchTokens(query);
  if (tokens.length === 0) return true;
  const hay = '沿用主机默认模型 default auto';
  for (let i = 0; i < tokens.length; i += 1) {
    if (!hay.includes(tokens[i].raw)) return false;
  }
  return true;
}

export function filterIndexedBotModelChoices<T extends BotModelChoice>(
  index: readonly IndexedBotModelChoice<T>[] | null | undefined,
  query: string | null | undefined,
): T[] {
  if (!Array.isArray(index) || index.length === 0) return [];
  const tokens = parseModelSearchTokens(query);
  if (tokens.length === 0) {
    const all: T[] = [];
    for (let i = 0; i < index.length; i += 1) {
      all.push(index[i].choice);
    }
    return all;
  }

  const matched: T[] = [];
  for (let i = 0; i < index.length; i += 1) {
    const entry = index[i];
    let allMatched = true;

    for (let j = 0; j < tokens.length; j += 1) {
      const { raw, compact } = tokens[j];
      if (
        entry.nameLower.includes(raw) ||
        entry.valueLower.includes(raw) ||
        (entry.descLower.length > 0 && entry.descLower.includes(raw))
      ) {
        continue;
      }
      if (compact.length > 0) {
        if (entry.nameCompact === null) {
          entry.nameCompact = normalizeModelCompactText(entry.nameLower);
        }
        if (entry.nameCompact.includes(compact)) {
          continue;
        }
        if (entry.valueCompact === null) {
          entry.valueCompact = normalizeModelCompactText(entry.valueLower);
        }
        if (entry.valueCompact.includes(compact)) {
          continue;
        }
        if (entry.descLower.length > 0) {
          if (entry.descCompact === null) {
            entry.descCompact = normalizeModelCompactText(entry.descLower);
          }
          if (entry.descCompact.includes(compact)) {
            continue;
          }
        }
      }
      allMatched = false;
      break;
    }

    if (allMatched) {
      matched.push(entry.choice);
    }
  }
  return matched;
}

export function filterBotModelChoices<T extends BotModelChoice>(
  choices: readonly T[] | null | undefined,
  query: string | null | undefined,
): T[] {
  if (!Array.isArray(choices) || choices.length === 0) return [];
  let cached = botModelIndexCache.get(choices) as IndexedBotModelChoice<T>[] | undefined;
  if (!cached) {
    cached = createBotModelSearchIndex(choices);
    botModelIndexCache.set(choices, cached);
  }
  return filterIndexedBotModelChoices(cached, query);
}

export function inferBotEngineFallbackModels(engine: EngineId): BotModelChoice[] {
  const id = String(engine).toUpperCase();
  if (id === 'AGY') {
    return [
      { value: 'gemini-4-neon', name: 'Gemini 4 Neon' },
      { value: 'gemini-4-carbon', name: 'Gemini 4 Carbon' },
      { value: 'claude-opus-5-5', name: 'Claude Opus 5.5' },
      { value: 'claude-sonnet-5-5', name: 'Claude Sonnet 5.5' },
    ];
  }
  if (id === 'CDX') {
    return [
      { value: 'gpt-5.2-codex', name: 'GPT-5.2 Codex' },
      { value: 'gpt-5.1-codex-mini', name: 'GPT-5.1 Codex Mini' },
    ];
  }
  if (id === 'CLAUDE') {
    return [
      { value: 'claude-sonnet-4-5', name: 'Claude Sonnet 4.5' },
      { value: 'claude-opus-4-5', name: 'Claude Opus 4.5' },
    ];
  }
  if (id === 'OPENCODE') {
    return [
      { value: 'opencode/big-pickle', name: 'opencode/big-pickle' },
      { value: 'google/gemini-3.1-pro-preview', name: 'google/gemini-3.1-pro-preview' },
      { value: 'anthropic/claude-sonnet-4-5', name: 'anthropic/claude-sonnet-4-5' },
    ];
  }
  if (id === 'GEMINI') {
    return [
      { value: 'gemini-2.5-pro', name: 'Gemini 2.5 Pro' },
      { value: 'gemini-2.5-flash', name: 'Gemini 2.5 Flash' },
    ];
  }
  return [];
}

export const FALLBACK_EFFORT_OPTIONS: ReadonlyArray<{ value: string; name: string }> = [
  { value: '', name: '默认' },
  { value: 'low', name: 'Low' },
  { value: 'medium', name: 'Med' },
  { value: 'high', name: 'High' },
  { value: 'xhigh', name: 'XHigh' },
];

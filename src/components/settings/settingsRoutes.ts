/** Pure settings routing, legacy 28-tab deep-link compatibility, and search auto-expansion helpers. */

export type CanonicalSettingsTab =
  | 'general'
  | 'engines'
  | 'tools'
  | 'security'
  | 'system';

/** Backwards-compatible union preserving all 28 historical tab literals + canonical `'system'`. */
export type SettingsTab =
  | CanonicalSettingsTab
  | 'assistants'
  | 'mesh'
  | 'updates'
  | 'account'
  | 'appearance'
  | 'notifications'
  | 'usage'
  | 'git'
  | 'keel'
  | 'mascot'
  | 'bots'
  | 'bot'
  | 'providers'
  | 'orchestration'
  | 'memory'
  | 'mcp'
  | 'permissions'
  | 'security-sandbox'
  | 'mobile'
  | 'remote'
  | 'remote-security'
  | 'storage'
  | 'system-permissions'
  | 'diagnostics';

export type DeepLinkSection =
  | 'notifications'
  | 'general-advanced'
  | 'memory'
  | 'orchestration'
  | 'security-advanced'
  | 'git'
  | 'updates'
  | 'usage'
  | 'diagnostics'
  | null;

export interface SettingsNavItem {
  id: CanonicalSettingsTab;
  label: string;
  keywords: string;
}

export const ADVANCED_SEARCH_HAYSTACKS = {
  generalAdvanced:
    'bark webhook 手机 推送 盲推 push config.toml data dir 配置文件 数据目录 路径 本地存储',
  enginesCustom: '自定义 custom acp 供应商 添加 代理 command',
  toolsAdvanced:
    '自动 审查 reviewer 测试 验证 build test autoReviewAfterDiff autoVerifyTests 高级',
  securityAdvanced:
    'system permissions network proxy 系统权限 磁盘 屏幕录制 辅助功能 代理 onboarding audit log 审计 日志 tool_audit_log 脱敏 redacted 清空',
  systemAccountServer: 'server url 服务器 地址 自托管 8791 检测 官网',
  systemAccountSessions: 'session 会话 登录态 设备 吊销 同步 mesh',
  systemAdvanced:
    'prerelease 预发布 alpha beta rc gitea github mirror 更新源 token diagnostics debug sandbox devtools pid acp pty log rust 开发者 诊断 调试 自举 内核日志 usage analytics token cost 用量 统计 费用',
} as const;

export const SETTINGS_NAV_ITEMS: ReadonlyArray<SettingsNavItem> = [
  {
    id: 'general',
    label: '通用',
    keywords: [
      'general appearance theme editor zed cursor vscode notifications power 外观 通用 主题 geist linear vesper flexoki 浅色 深色 light dark 紧凑 密度 density 编辑器 外部编辑器 终端 shell zsh bash fish pwsh 排队 队列 忙碌 steer 通知 提醒 审批 后台 休眠 keep awake 电源',
      ADVANCED_SEARCH_HAYSTACKS.generalAdvanced,
    ].join(' '),
  },
  {
    id: 'engines',
    label: 'AI 引擎',
    keywords: [
      'ai providers agents engines 供应商 智能体 引擎 antigravity agy claude codex opencode goose gemini deepseek login 登录 默认 命令 路径 参数 环境变量 api key base url 引导 onboarding',
      ADVANCED_SEARCH_HAYSTACKS.enginesCustom,
    ].join(' '),
  },
  {
    id: 'tools',
    label: '工具与记忆',
    keywords: [
      'mcp hub server 协同 总线 端口 port 外部 导入 import probe 探测 gemini claude stdio http context7 github playwright 手动添加 memory l1 l2 l3 记忆 注入 分层 偏好 架构 排障 orchestration subagent 编排 协作 委派 子线程 模型',
      ADVANCED_SEARCH_HAYSTACKS.toolsAdvanced,
    ].join(' '),
  },
  {
    id: 'security',
    label: '权限与沙箱',
    keywords: [
      'permissions rules allow deny 权限 策略 规则 白名单 黑名单 总是允许 命令前缀 command_prefix tool_name path_glob domain supervised auto_edits full_access 每次询问 自动编辑 完全访问 高危 销毁 硬拦截 sandbox security seatbelt bwrap bubblewrap 沙箱 安全 外网 可写目录',
      ADVANCED_SEARCH_HAYSTACKS.securityAdvanced,
    ].join(' '),
  },
  {
    id: 'system',
    label: '账号与系统',
    keywords: [
      'account system 账号 同步 google oauth 登录 退出 昵称 保险库 vault 零知识 恢复 git branch 默认基准分支 main master develop updates about release version auto sha256 更新 版本 关于',
      ADVANCED_SEARCH_HAYSTACKS.systemAccountServer,
      ADVANCED_SEARCH_HAYSTACKS.systemAccountSessions,
      ADVANCED_SEARCH_HAYSTACKS.systemAdvanced,
    ].join(' '),
  },
];

/**
 * Resolves external view redirects for context-owned legacy tabs when called via `openSettingsView`.
 * Returns `'bots'` or `'mesh'` when the target lives in its dedicated sidebar workspace, or `null`
 * to open `SettingsView` directly.
 */
export function resolveExternalSettingsRedirect(
  tab?: SettingsTab | null,
  hasTargetEngine = false,
): 'bots' | 'mesh' | null {
  if (hasTargetEngine || !tab) return null;
  if (tab === 'bots' || tab === 'bot') return 'bots';
  if (
    tab === 'mesh' ||
    tab === 'mobile' ||
    tab === 'remote' ||
    tab === 'remote-security' ||
    tab === 'storage'
  ) {
    return 'mesh';
  }
  return null;
}

export function normalizeSettingsTab(
  tab?: SettingsTab | null,
  hasExpandedEngine = false,
): CanonicalSettingsTab {
  if (hasExpandedEngine) return 'engines';
  switch (tab) {
    case 'general':
    case 'appearance':
    case 'notifications':
      return 'general';
    case 'engines':
    case 'providers':
      return 'engines';
    case 'tools':
    case 'mcp':
    case 'memory':
    case 'orchestration':
    case 'assistants':
    case 'bots':
    case 'bot':
    case 'keel':
    case 'mascot':
      return 'tools';
    case 'security':
    case 'permissions':
    case 'security-sandbox':
    case 'system-permissions':
    case 'remote-security':
      return 'security';
    case 'system':
    case 'account':
    case 'updates':
    case 'diagnostics':
    case 'git':
    case 'usage':
    case 'mesh':
    case 'mobile':
    case 'remote':
    case 'storage':
      return 'system';
    default:
      return 'general';
  }
}

export function resolveDeepLinkSection(tab?: SettingsTab | null): DeepLinkSection {
  switch (tab) {
    case 'notifications':
      return 'notifications';
    case 'memory':
      return 'memory';
    case 'orchestration':
      return 'orchestration';
    case 'system-permissions':
      return 'security-advanced';
    case 'git':
      return 'git';
    case 'updates':
      return 'updates';
    case 'usage':
      return 'usage';
    case 'diagnostics':
      return 'diagnostics';
    default:
      return null;
  }
}

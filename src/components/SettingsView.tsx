import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  Bot,
  CloudDownload,
  Plug,
  RotateCw,
  Search,
  ShieldCheck,
  Sliders,
  Trash,
  Waypoints,
  X,
} from 'kubai-icons-react/line';
import { m } from 'motion/react';
import { ipc, isTauriRuntime } from '../lib/ipc';
import { isNativeMascotBot } from '../lib/mascotIpc';
import { THREAD_TRANSITION } from '../lib/motion';
import type { ReadyUpdateState } from '../lib/updaterFlow';
import type {
  AccountStateSnapshot,
  AppSettings,
  EngineId,
  EngineInfo,
  ExternalMcpServerRecord,
  MascotDashboard,
  McpHubInfo,
  MeshStatusSnapshot,
  ProjectRun,
  RemoteHostStatus,
  RepoWorkspace,
  RuntimeDiagnostics,
  SharedBotRecord,
  UpdateCheckResult,
  UpdateInstallResult,
  UpdateProgressEvent,
} from '../types/ipc';
import { KeelMascotSvg } from './KeelMascotPet';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { UsageAnalyticsCard } from './UsageAnalyticsCard';
import { AccountSection } from './settings/AccountSection';
import { AppearanceSection } from './settings/AppearanceSection';
import { BotSettingsSection } from './settings/BotSettingsSection';
import { DiagnosticsSection } from './settings/DiagnosticsSection';
import type { ManagedExternalMcpServer } from './settings/ExternalMcpImportSection';
import { matchesSearchQuery, useExtSettings } from './settings/extSettings';
import { GeneralSection } from './settings/GeneralSection';
import { GitWorktreeSection } from './settings/GitWorktreeSection';
import { KeelMascotSection } from './settings/KeelMascotSection';
import { McpHubSection } from './settings/McpHubSection';
import { MemoryFirewallSection } from './settings/MemoryFirewallSection';
import { MeshSettingsSection } from './settings/MeshSettingsSection';
import { NotificationsSection } from './settings/NotificationsSection';
import { OrchestrationSection } from './settings/OrchestrationSection';
import {
  PermissionRulesSection,
  type PermissionRuleMatchKind,
  type PermissionRuleRecord as UiPermissionRuleRecord,
} from './settings/PermissionRulesSection';
import { ProvidersSection } from './settings/ProvidersSection';
import { RemoteSecuritySection } from './settings/RemoteSecuritySection';
import { RemoteSyncSection } from './settings/RemoteSyncSection';
import { SecuritySandboxSection } from './settings/SecuritySandboxSection';
import { SettingsDisclosure } from './settings/SettingsDisclosure';
import { StorageCleanupSection } from './settings/StorageCleanupSection';
import { SystemPermissionsSection } from './settings/SystemPermissionsSection';
import { UpdateSection } from './settings/UpdateSection';
import '../styles/self-debug.css';
import '../styles/settings-orca.css';

export type CanonicalSettingsTab =
  | 'general'
  | 'engines'
  | 'assistants'
  | 'tools'
  | 'security'
  | 'mesh'
  | 'updates';

/** Backwards-compatible union preserving every tab id referenced across the app. */
export type SettingsTab =
  | CanonicalSettingsTab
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

type SettingsGroupId = 'core' | 'capabilities' | 'system';

type DeepLinkSection =
  | 'notifications'
  | 'usage'
  | 'bots'
  | 'memory'
  | 'orchestration'
  | 'system-permissions'
  | 'remote-security'
  | 'mobile'
  | 'git'
  | 'storage'
  | 'diagnostics'
  | null;

interface SettingsNavItem {
  id: CanonicalSettingsTab;
  group: SettingsGroupId;
  label: string;
  keywords: string;
}

const SETTINGS_GROUPS: ReadonlyArray<{ id: SettingsGroupId; label: string }> = [
  { id: 'core', label: '常用' },
  { id: 'capabilities', label: '能力与安全' },
  { id: 'system', label: '多端与系统' },
];

const SETTINGS_NAV_ITEMS: ReadonlyArray<SettingsNavItem> = [
  // Group 1: 常用 (3 items)
  {
    id: 'general',
    group: 'core',
    label: '通用与外观',
    keywords:
      'general appearance theme notifications power usage analytics token cost 外观 通用 主题 geist linear vesper flexoki 浅色 深色 light dark 紧凑 密度 density 字体 ime 中文 输入法 enter 防误触 工作区 终端 shell zsh bash 配置文件 路径 通知 提醒 审批 后台 dock 休眠 keep awake 电源 推送 bark webhook 用量 统计 费用 缓存',
  },
  {
    id: 'engines',
    group: 'core',
    label: 'AI 引擎',
    keywords:
      'ai providers agents engines 供应商 智能体 引擎 antigravity agy claude codex opencode goose gemini deepseek login 登录 默认 模型 权限 命令 环境变量 api key base url 代理',
  },
  {
    id: 'assistants',
    group: 'core',
    label: 'Keel 与 Bot',
    keywords:
      'keel @keel mascot pet bot bots 伙伴 宠物 挂件 习惯 画像 洞察 insight 建议 撤销 undo 共享 bot 定时 巡检 常驻 私有记忆 memory.md 隔离 策略 后台',
  },

  // Group 2: 能力与安全 (2 items)
  {
    id: 'tools',
    group: 'capabilities',
    label: 'MCP 与记忆',
    keywords:
      'mcp hub server 协同 总线 端口 port endpoint bridge 外部 导入 import probe 探测 gemini claude stdio http context7 github playwright keel_mesh memory firewall l1 l2 l3 记忆 防火墙 对话记忆 跨项目 隔离 脱敏 密钥 仓库 repo orchestration subagent 编排 多任务 并行 子线程 并发 concurrency worktree 委派 reviewer',
  },
  {
    id: 'security',
    group: 'capabilities',
    label: '权限与安全',
    keywords:
      'permissions rules allow deny 权限 规则 白名单 黑名单 总是允许 命令前缀 command_prefix tool_name path_glob domain sandbox security audit seatbelt bwrap bubblewrap 沙箱 安全 审计 高危 销毁 脱敏 风险 试算 命令 日志 full_access 护栏 system permissions network proxy 系统权限 磁盘 屏幕录制 辅助功能 代理 remote security viewport port tunnel allowRemoteExec DesktopView DesktopControl 远程 访问 看屏 键鼠 控制 loopback ssrf 127.0.0.1 急停 supernode',
  },

  // Group 3: 多端与系统 (2 items)
  {
    id: 'mesh',
    group: 'system',
    label: '账号、多端与 Git',
    keywords:
      'account 账号 同步 google oauth 登录 注册 会话 session 保险库 vault mesh privacy connect 网格 隐私 节点 node mesh_id 直连 中继 局域网 lan_only auto direct_or_private_relay iroh-relay sg-oracle clash fake-ip tun mobile iphone remote sync p2p 设备 配对 二维码 qr 扫码 票据 吊销 常驻主机 多主机 git worktree branch 工作树 分支 main master develop 脏工作树 reset --hard shadow wip prune storage cleanup disk budget ssd 存储 缓存 清理 磁盘 预算 warm cache bare mirror',
  },
  {
    id: 'updates',
    group: 'system',
    label: '更新与诊断',
    keywords:
      'updates about release version auto gitea sha256 prerelease 更新 版本 关于 更新源 diagnostics debug sandbox devtools pid acp pty log rust 开发者 诊断 调试 自举 沙箱 运行日志 内核日志',
  },
];

function normalizeTab(tab?: SettingsTab | null, hasExpandedEngine?: boolean): CanonicalSettingsTab {
  if (hasExpandedEngine) return 'engines';
  switch (tab) {
    case 'general':
    case 'appearance':
    case 'notifications':
    case 'usage':
      return 'general';
    case 'providers':
    case 'engines':
      return 'engines';
    case 'assistants':
    case 'keel':
    case 'mascot':
    case 'bots':
    case 'bot':
      return 'assistants';
    case 'tools':
    case 'mcp':
    case 'memory':
    case 'orchestration':
      return 'tools';
    case 'security':
    case 'permissions':
    case 'security-sandbox':
    case 'system-permissions':
    case 'remote-security':
      return 'security';
    case 'account':
    case 'mesh':
    case 'mobile':
    case 'remote':
    case 'git':
    case 'storage':
      return 'mesh';
    case 'updates':
    case 'diagnostics':
      return 'updates';
    default:
      return 'general';
  }
}

function resolveDeepLinkSection(tab?: SettingsTab | null): DeepLinkSection {
  switch (tab) {
    case 'notifications':
      return 'notifications';
    case 'usage':
      return 'usage';
    case 'bots':
    case 'bot':
      return 'bots';
    case 'memory':
      return 'memory';
    case 'orchestration':
      return 'orchestration';
    case 'system-permissions':
      return 'system-permissions';
    case 'remote-security':
      return 'remote-security';
    case 'mobile':
    case 'remote':
      return 'mobile';
    case 'git':
      return 'git';
    case 'storage':
      return 'storage';
    case 'diagnostics':
      return 'diagnostics';
    default:
      return null;
  }
}

export interface SettingsViewProps {
  settings: AppSettings;
  engines: EngineInfo[];
  mcpHub: McpHubInfo;
  probing: boolean;
  initialTab?: SettingsTab | null;
  initialExpandedEngine?: EngineId | null;
  modKey?: '⌘' | 'Ctrl';
  onTabChange?: (tab: SettingsTab) => void;
  onOpenMobileSide?: () => void;
  onBackToChat: () => void;
  onUpdateSettings: (next: AppSettings, toastMsg?: string) => Promise<void>;
  onRefreshEngines: () => Promise<void>;
  onReopenOnboarding?: () => void;
  onOpenSelfModPanel?: () => void;
  activeHostId?: string | null;
  remoteHosts?: RemoteHostStatus[];
  switchingHost?: boolean;
  onSwitchHost?: (hostId: string | null) => Promise<void>;
  onRefreshRemoteHosts?: () => Promise<void>;
  currentAppVersion?: string | null;
  updateInfo?: UpdateCheckResult | null;
  checkingUpdate?: boolean;
  installingUpdate?: boolean;
  relaunchingUpdate?: boolean;
  readyUpdate?: ReadyUpdateState | null;
  updateProgress?: UpdateProgressEvent | null;
  installResult?: UpdateInstallResult | null;
  onCheckUpdates?: (force?: boolean) => Promise<UpdateCheckResult | null>;
  onInstallUpdate?: (releaseTag?: string) => Promise<UpdateInstallResult | null>;
  onPromptRestartUpdate?: () => void;
  onOpenWhatsNew?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
  projects?: ProjectRun[];
  activeThreadId?: string | null;
  repos?: RepoWorkspace[];
  activeRepoId?: string | null;
  desktopNotificationsEnabled?: boolean;
  onToggleDesktopNotifications?: (enabled: boolean) => void | Promise<void>;
  keepAwakeWhileRunning?: boolean;
  onToggleKeepAwake?: (enabled: boolean) => void | Promise<void>;
  /* Keel Mascot & Bot dedicated settings props (optional with standalone fallbacks) */
  bots?: SharedBotRecord[];
  mascotDashboard?: MascotDashboard | null;
  loadingMascotDashboard?: boolean;
  refreshingMascotAi?: boolean;
  onRefreshMascotDashboard?: () => void;
  onRefreshMascotAi?: (force?: boolean) => Promise<void>;
  onUndoMascotAdaptation?: (historyId: string) => Promise<void>;
  onOpenMascotChat?: (initialMessage?: string) => void;
  onOpenBots?: () => void;
  onSelectBot?: (botId: string) => void;
  /* Account, Google OAuth & Zero-Knowledge Mesh Vault props */
  account?: AccountStateSnapshot | null;
  accountBusy?: boolean;
  onAccountUpdated?: (next: AccountStateSnapshot) => void;
  onOpenAccountModal?: () => void;
  onStartGoogleLogin?: () => Promise<void>;
  onCancelGoogleLogin?: () => Promise<void>;
  onLogoutAccount?: () => Promise<void>;
  onOpenMesh?: () => void;
  meshStatus?: MeshStatusSnapshot | null;
  onRefreshMeshStatus?: () => Promise<void>;
}

function normalizeMatchKind(raw: string): PermissionRuleMatchKind {
  if (raw === 'tool_name' || raw === 'path_glob' || raw === 'domain') return raw;
  return 'command_prefix';
}

function mapExternalMcpServer(s: ExternalMcpServerRecord): ManagedExternalMcpServer {
  return {
    id: s.id,
    name: s.name,
    transport: s.transport === 'http' ? 'http' : 'stdio',
    command: s.command || undefined,
    args: s.args,
    url: s.url || undefined,
    enabled: s.enabled,
    lastProbeOk: s.lastProbeOk,
    lastProbeTools: s.lastProbeTools,
    updatedAt: s.updatedAt,
  };
}

export function SettingsView({
  settings,
  engines,
  mcpHub,
  probing,
  initialTab,
  initialExpandedEngine,
  modKey,
  onTabChange,
  onBackToChat,
  onUpdateSettings,
  onRefreshEngines,
  onReopenOnboarding,
  onOpenSelfModPanel,
  activeHostId = null,
  remoteHosts = [],
  switchingHost = false,
  onSwitchHost,
  onRefreshRemoteHosts,
  currentAppVersion = null,
  updateInfo = null,
  checkingUpdate = false,
  installingUpdate = false,
  relaunchingUpdate = false,
  readyUpdate = null,
  updateProgress = null,
  installResult = null,
  onCheckUpdates,
  onInstallUpdate,
  onPromptRestartUpdate,
  onOpenWhatsNew,
  onNotify,
  projects = [],
  activeThreadId = null,
  repos = [],
  activeRepoId = null,
  desktopNotificationsEnabled,
  onToggleDesktopNotifications,
  keepAwakeWhileRunning,
  onToggleKeepAwake,
  bots,
  mascotDashboard,
  loadingMascotDashboard = false,
  refreshingMascotAi = false,
  onRefreshMascotDashboard,
  onRefreshMascotAi,
  onUndoMascotAdaptation,
  onOpenMascotChat,
  onOpenBots,
  onSelectBot,
  account = null,
  accountBusy = false,
  onAccountUpdated,
  onOpenAccountModal,
  onStartGoogleLogin,
  onCancelGoogleLogin,
  onLogoutAccount,
  onOpenMesh,
  meshStatus: externalMeshStatus,
  onRefreshMeshStatus,
}: SettingsViewProps) {
  const [ext] = useExtSettings();
  const [activeTab, setActiveTab] = useState<CanonicalSettingsTab>(() =>
    normalizeTab(initialTab, Boolean(initialExpandedEngine)),
  );
  const [deepLinkSection, setDeepLinkSection] = useState<DeepLinkSection>(() =>
    resolveDeepLinkSection(initialTab),
  );
  const [navFilter, setNavFilter] = useState('');
  const [localMeshSummary, setLocalMeshSummary] = useState<MeshStatusSnapshot | null>(null);
  const hasExternalMesh = externalMeshStatus !== undefined;
  const meshSummary = hasExternalMesh ? externalMeshStatus : localMeshSummary;

  // Developer Diagnostics state
  const [diagnostics, setDiagnostics] = useState<RuntimeDiagnostics | null>(null);
  const [loadingDiag, setLoadingDiag] = useState(false);
  const [launchingSelfDebug, setLaunchingSelfDebug] = useState(false);
  const [launchBanner, setLaunchBanner] = useState<{ text: string; tone: 'ok' | 'warn' } | null>(null);

  const contentScrollRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const isMacPlatform =
    typeof navigator !== 'undefined' && /mac|iphone|ipad/i.test(navigator.platform || navigator.userAgent);
  const resolvedModKey = modKey ?? (isMacPlatform ? '⌘' : 'Ctrl');
  const devtoolsShortcut = isMacPlatform ? '⌘⌥I' : 'Ctrl+Shift+I';

  const selectTab = useCallback(
    (tab: CanonicalSettingsTab, section: DeepLinkSection = null) => {
      setActiveTab(tab);
      setDeepLinkSection(section);
      onTabChange?.(tab);
      if (section) {
        requestAnimationFrame(() => {
          document.getElementById(`ks-anchor-${section}`)?.scrollIntoView({
            behavior: 'smooth',
            block: 'start',
          });
        });
      } else {
        contentScrollRef.current?.scrollTo({ top: 0 });
      }
    },
    [onTabChange],
  );

  useEffect(() => {
    const target = normalizeTab(initialTab, Boolean(initialExpandedEngine));
    const section = resolveDeepLinkSection(initialTab);
    setActiveTab(target);
    setDeepLinkSection(section);
    if (section) {
      requestAnimationFrame(() => {
        document.getElementById(`ks-anchor-${section}`)?.scrollIntoView({
          behavior: 'smooth',
          block: 'start',
        });
      });
    }
  }, [initialTab, initialExpandedEngine]);

  const refreshDiagnostics = useCallback(
    async (silent = false) => {
      setLoadingDiag(true);
      try {
        const next = await ipc.getRuntimeDiagnostics();
        setDiagnostics(next);
      } catch (err) {
        if (!silent) {
          onNotify?.(`获取运行诊断失败：${String(err)}`, 'amber');
        }
      } finally {
        setLoadingDiag(false);
      }
    },
    [onNotify],
  );

  useEffect(() => {
    void refreshDiagnostics(true);
    if (!hasExternalMesh) {
      void ipc
        .meshGetStatus()
        .then((snap) => setLocalMeshSummary(snap))
        .catch(() => {});
    }
  }, [refreshDiagnostics, hasExternalMesh]);

  // ⌘F / Ctrl+F focuses Settings search; Escape clears search or closes Settings
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'f') {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }
      if (e.key !== 'Escape') return;
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.tagName === 'SELECT')) {
        if (target === searchInputRef.current && navFilter) {
          e.preventDefault();
          setNavFilter('');
        }
        return;
      }
      e.preventDefault();
      onBackToChat();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [navFilter, onBackToChat]);

  const handleLaunchSelfDebug = async () => {
    setLaunchingSelfDebug(true);
    setLaunchBanner(null);
    try {
      const res = await ipc.launchSelfDebugInstance();
      const tone = res.pid ? 'ok' : 'warn';
      setLaunchBanner({ text: res.message, tone });
      onNotify?.(res.message, res.pid ? 'emerald' : 'amber');
      void refreshDiagnostics(true);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setLaunchBanner({ text: msg, tone: 'warn' });
      onNotify?.(msg, 'amber');
    } finally {
      setLaunchingSelfDebug(false);
    }
  };

  const handleToggleDevtools = async () => {
    try {
      if (!isTauriRuntime()) {
        await ipc.toggleDevtools();
        onNotify?.(`浏览器模式请使用原生快捷键 ${devtoolsShortcut}`, 'amber');
        void refreshDiagnostics(true);
        return;
      }
      const isOpen = await ipc.toggleDevtools();
      onNotify?.(isOpen ? '已打开 WebView DevTools' : '已关闭 WebView DevTools', 'emerald');
      void refreshDiagnostics(true);
    } catch (err) {
      onNotify?.(`切换 DevTools 失败：${String(err)}`, 'amber');
    }
  };

  const handleClearRuntimeLogs = async () => {
    try {
      await ipc.clearRuntimeLogs();
      await refreshDiagnostics(true);
      onNotify?.('已清空内核运行日志', 'emerald');
    } catch (err) {
      onNotify?.(`清空日志失败：${String(err)}`, 'amber');
    }
  };

  const filteredItems = useMemo(() => {
    const q = navFilter.trim().toLowerCase();
    if (!q) return SETTINGS_NAV_ITEMS;
    const tokens = q.split(/\s+/);
    return SETTINGS_NAV_ITEMS.filter((item) => {
      const hay = `${item.label} ${item.keywords}`.toLowerCase();
      return tokens.every((tok) => hay.includes(tok));
    });
  }, [navFilter]);

  useEffect(() => {
    if (filteredItems.length > 0 && !filteredItems.some((it) => it.id === activeTab)) {
      setActiveTab(filteredItems[0].id);
    }
  }, [filteredItems, activeTab]);

  const installedEngineCount = useMemo(
    () => engines.filter((e) => e.installed || e.supportsAcp || Boolean(e.resolvedPath)).length,
    [engines],
  );

  const customBotCount = useMemo(
    () => (bots ?? []).filter((b) => !isNativeMascotBot(b)).length,
    [bots],
  );

  const effectiveMcpHub: McpHubInfo =
    diagnostics?.mcpHub && (diagnostics.mcpHub.running || diagnostics.mcpHub.tools.length > 0)
      ? diagnostics.mcpHub
      : mcpHub;

  const activeMeta = SETTINGS_NAV_ITEMS.find((it) => it.id === activeTab) ?? SETTINGS_NAV_ITEMS[0];

  // Search-driven auto-expansion for folded disclosures
  const notifySearchMatch = matchesSearchQuery(
    navFilter,
    'notifications power 通知 提醒 审批 后台 dock 休眠 sleep keep awake 电源 推送 bark webhook',
  );
  const usageSearchMatch = matchesSearchQuery(navFilter, 'usage analytics token cost 用量 统计 费用 缓存 cache');
  const botsSearchMatch = matchesSearchQuery(navFilter, 'bot bots 共享 bot 定时 巡检 常驻 私有记忆 memory.md');
  const orchSearchMatch = matchesSearchQuery(
    navFilter,
    'orchestration subagent 编排 多任务 并行 子线程 并发 concurrency worktree 委派 reviewer',
  );
  const sysPermSearchMatch = matchesSearchQuery(
    navFilter,
    'system permissions network proxy 系统权限 磁盘 屏幕录制 辅助功能 代理 onboarding',
  );
  const remoteSecSearchMatch = matchesSearchQuery(
    navFilter,
    'remote security viewport port tunnel allowRemoteExec DesktopView DesktopControl 远程 看屏 键鼠 控制 loopback ssrf 127.0.0.1 急停 supernode',
  );
  const mobileSearchMatch = matchesSearchQuery(
    navFilter,
    'mobile iphone remote sync p2p 设备 配对 二维码 qr 扫码 票据 吊销 常驻主机 多主机',
  );
  const gitSearchMatch = matchesSearchQuery(
    navFilter,
    'git worktree branch 工作树 分支 main master develop 脏工作树 reset --hard shadow wip prune',
  );
  const storageSearchMatch = matchesSearchQuery(
    navFilter,
    'storage cleanup disk budget ssd 存储 缓存 清理 磁盘 预算 warm cache bare mirror .env',
  );
  const diagSearchMatch = matchesSearchQuery(
    navFilter,
    'diagnostics debug sandbox devtools pid acp pty log rust 开发者 诊断 调试 自举 沙箱 运行日志 内核日志',
  );

  const renderNavIcon = (id: CanonicalSettingsTab) => {
    switch (id) {
      case 'general':
        return <Sliders size={15} strokeWidth={1.6} trigger="none" />;
      case 'engines':
        return <Bot size={15} strokeWidth={1.6} trigger="none" />;
      case 'assistants':
        return <KeelMascotSvg size={15} />;
      case 'tools':
        return <Plug size={15} strokeWidth={1.6} trigger="none" />;
      case 'security':
        return <ShieldCheck size={15} strokeWidth={1.6} trigger="none" />;
      case 'mesh':
        return <Waypoints size={15} strokeWidth={1.6} trigger="none" />;
      case 'updates':
        return <CloudDownload size={15} strokeWidth={1.6} trigger="none" />;
    }
  };

  const renderNavMeta = (id: CanonicalSettingsTab) => {
    if (id === 'engines' && installedEngineCount > 0) {
      return <span className="ks-nav-meta">{installedEngineCount}</span>;
    }
    if (id === 'assistants') {
      if (customBotCount > 0) return <span className="ks-nav-meta">{customBotCount}</span>;
      return (
        <span
          className={`ks-nav-dot ${ext.showMascotPet ? 'ok' : ''}`}
          title={ext.showMascotPet ? 'Keel 挂件已开启' : 'Keel 挂件已隐藏'}
          aria-hidden="true"
        />
      );
    }
    if (id === 'tools') {
      return (
        <span
          className={`ks-nav-dot ${effectiveMcpHub.running ? 'ok' : 'warn'}`}
          title={effectiveMcpHub.running ? 'MCP 服务运行中' : 'MCP 服务未启动'}
          aria-hidden="true"
        />
      );
    }
    if (id === 'mesh') {
      if (meshSummary?.initialized) {
        return (
          <span className={`ks-nav-meta ${meshSummary.onlineCount > 0 ? 'ok' : ''}`}>
            {meshSummary.onlineCount}/{meshSummary.totalCount}
          </span>
        );
      }
      if (account?.authenticated) {
        return (
          <span
            className={`ks-nav-dot ${account.offlineCached ? 'warn' : 'ok'}`}
            title={account.offlineCached ? '离线缓存登录态' : '已登录 Keel 账号'}
            aria-hidden="true"
          />
        );
      }
    }
    if (id === 'updates' && (readyUpdate || updateInfo?.hasUpdate)) {
      const badgeVer = (readyUpdate?.version || updateInfo?.latestVersion || '').replace(/^v/i, '');
      return (
        <span
          className="ks-nav-dot ok"
          title={readyUpdate ? `已下载 v${badgeVer}，等待重启更新` : `发现新版本 v${badgeVer}`}
          aria-hidden="true"
        />
      );
    }
    if (id === 'updates' && diagnostics?.instanceLabel) {
      return <span className="ks-nav-meta warn">调试</span>;
    }
    return null;
  };

  const handleNavKeyDown = (e: React.KeyboardEvent, idx: number) => {
    if (filteredItems.length <= 1) return;
    let nextIdx = -1;
    if (e.key === 'ArrowDown') {
      nextIdx = (idx + 1) % filteredItems.length;
    } else if (e.key === 'ArrowUp') {
      nextIdx = (idx - 1 + filteredItems.length) % filteredItems.length;
    } else if (e.key === 'Home') {
      nextIdx = 0;
    } else if (e.key === 'End') {
      nextIdx = filteredItems.length - 1;
    }
    if (nextIdx >= 0) {
      e.preventDefault();
      const target = filteredItems[nextIdx];
      selectTab(target.id);
      document.getElementById(`settings-tab-${target.id}`)?.focus();
    }
  };

  const activeRepoCleanId = activeRepoId && activeRepoId !== '__global__' ? activeRepoId : null;
  const activeRepoName = repos.find((r) => r.id === activeRepoId)?.name ?? null;

  return (
    <section className="main-panel ks-shell" aria-label="设置">
      {/* Left Grouped Navigation Rail (7 crisp tabs across 3 groups) */}
      <nav className="ks-rail" aria-label="设置导航">
        <button type="button" className="ks-back-btn" onClick={onBackToChat}>
          <ArrowLeft size={14} strokeWidth={1.6} trigger="none" />
          <span>返回应用</span>
        </button>

        <div className="ks-search-box">
          <Search size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
          <input
            ref={searchInputRef}
            type="text"
            value={navFilter}
            onChange={(e) => setNavFilter(e.target.value)}
            placeholder="搜索设置"
            aria-label="搜索设置"
          />
          {navFilter ? (
            <button
              type="button"
              className="icon-btn xs"
              aria-label="清空搜索"
              onClick={() => setNavFilter('')}
            >
              <X size={11} strokeWidth={1.6} trigger="none" />
            </button>
          ) : (
            <span className="ks-search-keys" aria-hidden="true">
              <kbd className="ks-keycap">{resolvedModKey}</kbd>
              <kbd className="ks-keycap">F</kbd>
            </span>
          )}
        </div>

        <div className="ks-rail-scroll" role="tablist" aria-label="设置分区">
          {filteredItems.length === 0 ? (
            <div className="settings-nav-empty">
              <span>未找到匹配设置项</span>
              <button type="button" className="link-btn" onClick={() => setNavFilter('')}>
                清空搜索
              </button>
            </div>
          ) : (
            SETTINGS_GROUPS.map((grp) => {
              const groupItems = filteredItems.filter((it) => it.group === grp.id);
              if (groupItems.length === 0) return null;
              return (
                <div className="ks-nav-group" key={grp.id}>
                  <div className="ks-nav-group-label">{grp.label}</div>
                  {groupItems.map((item) => {
                    const selected = activeTab === item.id;
                    const flatIdx = filteredItems.findIndex((x) => x.id === item.id);
                    return (
                      <button
                        key={item.id}
                        id={`settings-tab-${item.id}`}
                        type="button"
                        role="tab"
                        aria-selected={selected}
                        aria-controls={`settings-tabpanel-${item.id}`}
                        tabIndex={selected ? 0 : -1}
                        className={`ks-nav-item ${selected ? 'active' : ''}`}
                        onClick={() => selectTab(item.id)}
                        onKeyDown={(e) => handleNavKeyDown(e, flatIdx)}
                      >
                        {selected && (
                          <SlidingIndicator
                            layoutId="settings-nav-active"
                            className="ks-nav-pill"
                          />
                        )}
                        <span className="ks-nav-icon">{renderNavIcon(item.id)}</span>
                        <span className="ks-nav-label">{item.label}</span>
                        {renderNavMeta(item.id)}
                      </button>
                    );
                  })}
                </div>
              );
            })
          )}
        </div>

        <div className="ks-rail-foot">
          <span className="mono">Keel v{diagnostics?.version ?? '0.4.24'}</span>
          <span>{diagnostics?.instanceLabel ? diagnostics.instanceLabel : '主实例'}</span>
        </div>
      </nav>

      {/* Right Pane: Breadcrumb Topbar + Focused Settings Body */}
      <div className="ks-main">
        <header className="ks-topbar">
          <div className="ks-breadcrumb">
            <span className="ks-breadcrumb-root">设置</span>
            <span className="ks-breadcrumb-sep" aria-hidden="true">/</span>
            <span className="ks-breadcrumb-cur">{activeMeta.label}</span>
          </div>
          <div className="ks-topbar-right">
            <button
              type="button"
              className="ks-close-btn"
              onClick={onBackToChat}
              title="关闭设置 (Esc)"
              aria-label="关闭设置"
            >
              <X size={16} strokeWidth={1.6} trigger="none" />
            </button>
          </div>
        </header>

        <div
          ref={contentScrollRef}
          id={`settings-tabpanel-${activeTab}`}
          role="tabpanel"
          aria-labelledby={`settings-tab-${activeTab}`}
          className="ks-scroll"
        >
          <m.div
            key={activeTab}
            className="ks-inner"
            initial={{ opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0, transition: THREAD_TRANSITION }}
          >
            {/* Cross-category search match jumper */}
            {navFilter.trim() && filteredItems.length > 0 && (
              <div className="ks-search-banner" role="status">
                <span>
                  搜索「<strong>{navFilter.trim()}</strong>」命中 {filteredItems.length} 个栏目
                </span>
                <div className="ks-search-chips">
                  {filteredItems.map((it) => (
                    <button
                      key={it.id}
                      type="button"
                      className={`ks-search-chip ${activeTab === it.id ? 'active' : ''}`}
                      onClick={() => selectTab(it.id)}
                    >
                      {it.label}
                    </button>
                  ))}
                </div>
              </div>
            )}

            {/* ── 1. General & Appearance ── */}
            {activeTab === 'general' && (
              <div className="ks-stack">
                <AppearanceSection
                  settings={settings}
                  searchQuery={navFilter}
                  onUpdateSettings={onUpdateSettings}
                  onNotify={onNotify}
                />

                <GeneralSection
                  settings={settings}
                  diagnostics={diagnostics}
                  searchQuery={navFilter}
                  onUpdateSettings={onUpdateSettings}
                  onNotify={onNotify}
                />

                <SettingsDisclosure
                  id="ks-anchor-notifications"
                  title="系统通知、防休眠与手机推送"
                  subtitle="后台任务提醒、Keep Awake 电源保持与 Bark / Webhook 盲推"
                  forceOpen={deepLinkSection === 'notifications' || notifySearchMatch}
                  highlighted={notifySearchMatch}
                >
                  <NotificationsSection
                    settings={settings}
                    searchQuery={navFilter}
                    onUpdateSettings={onUpdateSettings}
                    desktopNotificationsEnabled={desktopNotificationsEnabled}
                    onToggleDesktopNotifications={onToggleDesktopNotifications}
                    keepAwakeWhileRunning={keepAwakeWhileRunning}
                    onToggleKeepAwake={onToggleKeepAwake}
                    onNotify={onNotify}
                  />
                </SettingsDisclosure>

                <SettingsDisclosure
                  id="ks-anchor-usage"
                  title="Token 用量与费用统计"
                  subtitle="按线程、引擎与缓存命中统计本地会话消耗"
                  forceOpen={deepLinkSection === 'usage' || usageSearchMatch}
                  highlighted={usageSearchMatch}
                >
                  <UsageAnalyticsCard
                    projects={projects}
                    activeThreadId={activeThreadId}
                  />
                </SettingsDisclosure>
              </div>
            )}

            {/* ── 2. AI Engines ── */}
            {activeTab === 'engines' && (
              <ProvidersSection
                settings={settings}
                engines={engines}
                probing={probing}
                searchQuery={navFilter}
                initialExpandedEngine={initialExpandedEngine}
                onUpdateSettings={onUpdateSettings}
                onRefreshEngines={onRefreshEngines}
                onReopenOnboarding={onReopenOnboarding}
                onNotify={onNotify}
              />
            )}

            {/* ── 3. Keel Companion & Bots ── */}
            {activeTab === 'assistants' && (
              <div className="ks-stack">
                <KeelMascotSection
                  dashboard={mascotDashboard}
                  loadingDashboard={loadingMascotDashboard}
                  refreshingAi={refreshingMascotAi}
                  searchQuery={navFilter}
                  onRefreshDashboard={onRefreshMascotDashboard}
                  onRefreshAi={onRefreshMascotAi}
                  onUndoAdaptation={onUndoMascotAdaptation}
                  onOpenMascotChat={onOpenMascotChat}
                  onNotify={onNotify}
                />

                <SettingsDisclosure
                  id="ks-anchor-bots"
                  title="共享 Bot 与私有记忆策略"
                  subtitle="管理常驻 Bot 列表、MEMORY.md 隔离策略与后台运行通知"
                  badge={customBotCount > 0 ? <span className="ks-count-pill">{customBotCount} 个 Bot</span> : undefined}
                  defaultOpen={deepLinkSection === 'bots' || customBotCount > 0}
                  forceOpen={deepLinkSection === 'bots' || botsSearchMatch}
                  highlighted={botsSearchMatch}
                >
                  <BotSettingsSection
                    bots={bots}
                    searchQuery={navFilter}
                    desktopNotificationsEnabled={desktopNotificationsEnabled}
                    onToggleDesktopNotifications={onToggleDesktopNotifications}
                    keepAwakeWhileRunning={keepAwakeWhileRunning}
                    onToggleKeepAwake={onToggleKeepAwake}
                    onOpenBots={onOpenBots}
                    onSelectBot={onSelectBot}
                    onOpenNotificationsSettings={() => selectTab('general', 'notifications')}
                    onNotify={onNotify}
                  />
                </SettingsDisclosure>
              </div>
            )}

            {/* ── 4. MCP, Memory & Orchestration ── */}
            {activeTab === 'tools' && (
              <div className="ks-stack">
                <McpHubSection
                  mcpHub={effectiveMcpHub}
                  searchQuery={navFilter}
                  onListMcpServers={async () => {
                    const list = await ipc.listExternalMcpServers();
                    return list.map(mapExternalMcpServer);
                  }}
                  onImportExternalMcp={async () => {
                    const res = await ipc.importExternalMcpConfigs();
                    const allServers = await ipc.listExternalMcpServers();
                    return {
                      importedCount: res.imported.length,
                      skippedCount: res.skipped,
                      sources: res.sourcesScanned,
                      servers: allServers.map(mapExternalMcpServer),
                      warnings: res.warnings,
                    };
                  }}
                  onProbeMcpServer={async (id) => {
                    const res = await ipc.probeExternalMcpServer(id);
                    return {
                      id: res.id,
                      ok: res.ok,
                      tools: res.tools,
                      latencyMs: res.latencyMs,
                      error: res.error,
                      probedAt: new Date().toISOString(),
                    };
                  }}
                  onToggleMcpServer={async (id, enabled) => {
                    const all = await ipc.listExternalMcpServers();
                    const target = all.find((s) => s.id === id);
                    if (!target) return;
                    await ipc.upsertExternalMcpServer({
                      id: target.id,
                      name: target.name,
                      transport: target.transport,
                      command: target.command,
                      args: target.args,
                      url: target.url,
                      headers: target.headers,
                      env: target.env,
                      enabled,
                      botId: target.botId,
                    });
                  }}
                  onDeleteMcpServer={async (id) => {
                    await ipc.deleteExternalMcpServer(id);
                  }}
                  onNotify={onNotify}
                />

                <div id="ks-anchor-memory">
                  <MemoryFirewallSection
                    searchQuery={navFilter}
                    defaultExpandTiers={deepLinkSection === 'memory'}
                    onOpenBotSettings={() => selectTab('assistants', 'bots')}
                    onNotify={onNotify}
                  />
                </div>

                <SettingsDisclosure
                  id="ks-anchor-orchestration"
                  title="多智能体编排与子线程高级策略"
                  subtitle="并发子线程上限、默认 Worktree 隔离与主动委派规则"
                  forceOpen={deepLinkSection === 'orchestration' || orchSearchMatch}
                  highlighted={orchSearchMatch}
                >
                  <OrchestrationSection searchQuery={navFilter} onNotify={onNotify} />
                </SettingsDisclosure>
              </div>
            )}

            {/* ── 5. Permissions, Sandbox & System Security ── */}
            {activeTab === 'security' && (
              <div className="ks-stack">
                <SecuritySandboxSection
                  repoId={activeRepoCleanId}
                  repoName={activeRepoName}
                  availableRepos={repos.map((r) => ({ id: r.id, name: r.name, path: r.path }))}
                  searchQuery={navFilter}
                  onProbeSandbox={() => ipc.securityProbeSandbox()}
                  onGetSandboxPolicy={(rid) => ipc.securityGetSandboxPolicy(rid)}
                  onUpsertSandboxPolicy={(payload) => ipc.securityUpsertSandboxPolicy(payload)}
                  onClassifyCommand={(cmd, tool) => ipc.securityClassifyCommand(cmd, tool)}
                  onListAuditLog={(query) =>
                    ipc.securityListAuditLog(
                      query?.threadId ?? null,
                      query?.repoId ?? null,
                      query?.riskLevel ?? null,
                      query?.limit ?? 200,
                    )
                  }
                  onClearAuditLog={(beforeIso) => ipc.securityClearAuditLog(beforeIso ?? null)}
                  onNotify={onNotify}
                  betweenPolicyAndDiagnostics={
                    <PermissionRulesSection
                      repoId={activeRepoCleanId}
                      repoName={activeRepoName}
                      availableRepos={repos.map((r) => ({ id: r.id, name: r.name }))}
                      searchQuery={navFilter}
                      onListRules={async (rid) => {
                        const list = await ipc.listPermissionRules(rid);
                        return list.map(
                          (r): UiPermissionRuleRecord => ({
                            id: r.id,
                            scope: r.scope === 'repo' ? 'repo' : 'global',
                            repoId: r.repoId ?? null,
                            action: r.action === 'deny' ? 'deny' : 'allow',
                            matchKind: normalizeMatchKind(r.matchKind),
                            pattern: r.pattern,
                            note: r.note || undefined,
                            createdAt: r.createdAt,
                          }),
                        );
                      }}
                      onUpsertRule={async (rule) => {
                        const saved = await ipc.upsertPermissionRule({
                          id: rule.id,
                          scope: rule.scope,
                          repoId: rule.repoId ?? null,
                          action: rule.action,
                          matchKind: rule.matchKind,
                          pattern: rule.pattern,
                          note: rule.note,
                        });
                        return {
                          id: saved.id,
                          scope: saved.scope === 'repo' ? 'repo' : 'global',
                          repoId: saved.repoId ?? null,
                          action: saved.action === 'deny' ? 'deny' : 'allow',
                          matchKind: normalizeMatchKind(saved.matchKind),
                          pattern: saved.pattern,
                          note: saved.note || undefined,
                          createdAt: saved.createdAt,
                        };
                      }}
                      onDeleteRule={async (id) => {
                        await ipc.deletePermissionRule(id);
                      }}
                      onNotify={onNotify}
                    />
                  }
                />

                <SettingsDisclosure
                  id="ks-anchor-system-permissions"
                  title="系统权限与本机网络代理"
                  subtitle="macOS 磁盘/屏幕/辅助功能授权状态与系统代理继承"
                  forceOpen={deepLinkSection === 'system-permissions' || sysPermSearchMatch}
                  highlighted={sysPermSearchMatch}
                >
                  <SystemPermissionsSection
                    searchQuery={navFilter}
                    onReopenOnboarding={onReopenOnboarding}
                    onNotify={onNotify}
                  />
                </SettingsDisclosure>

                <SettingsDisclosure
                  id="ks-anchor-remote-security"
                  title="远端视口与端口隧道安全"
                  subtitle="DesktopView/Control 授权边界、127.0.0.1 回环锁定与 SuperNode 上限"
                  forceOpen={deepLinkSection === 'remote-security' || remoteSecSearchMatch}
                  highlighted={remoteSecSearchMatch}
                >
                  <RemoteSecuritySection searchQuery={navFilter} onNotify={onNotify} />
                </SettingsDisclosure>
              </div>
            )}

            {/* ── 6. Account, Multi-device Mesh, Git & Storage ── */}
            {activeTab === 'mesh' && (
              <div className="ks-stack">
                <AccountSection
                  account={account}
                  accountBusy={accountBusy}
                  searchQuery={navFilter}
                  onAccountUpdated={onAccountUpdated ?? (() => {})}
                  onOpenAccountModal={onOpenAccountModal ?? (() => {})}
                  onStartGoogleLogin={onStartGoogleLogin ?? (async () => {})}
                  onCancelGoogleLogin={onCancelGoogleLogin ?? (async () => {})}
                  onLogout={onLogoutAccount ?? (async () => {})}
                  onOpenMesh={onOpenMesh}
                  onNotify={onNotify}
                />

                <MeshSettingsSection
                  searchQuery={navFilter}
                  meshStatus={externalMeshStatus}
                  onRefreshMeshStatus={onRefreshMeshStatus}
                  onNotify={onNotify}
                />

                <SettingsDisclosure
                  id="ks-anchor-mobile"
                  title="移动端扫码配对与常驻主机"
                  subtitle="配对远端常驻主机、管理信任设备与开启 iPhone P2P 扫码共享"
                  badge={
                    remoteHosts.length > 0 ? (
                      <span className="ks-count-pill ok">{remoteHosts.length} 台主机</span>
                    ) : undefined
                  }
                  forceOpen={deepLinkSection === 'mobile' || mobileSearchMatch}
                  highlighted={mobileSearchMatch}
                >
                  <RemoteSyncSection
                    activeHostId={activeHostId}
                    remoteHosts={remoteHosts}
                    switchingHost={switchingHost}
                    onSwitchHost={onSwitchHost ?? (async () => {})}
                    onRefreshRemoteHosts={onRefreshRemoteHosts ?? (async () => {})}
                    onNotify={onNotify}
                  />
                </SettingsDisclosure>

                <SettingsDisclosure
                  id="ks-anchor-git"
                  title="Git 与工作树高级策略"
                  subtitle="默认基准分支、Worktree 目录策略、脏工作树保护与过期自动回收"
                  forceOpen={deepLinkSection === 'git' || gitSearchMatch}
                  highlighted={gitSearchMatch}
                >
                  <GitWorktreeSection searchQuery={navFilter} onNotify={onNotify} />
                </SettingsDisclosure>

                <SettingsDisclosure
                  id="ks-anchor-storage"
                  title="工作区清理与 SSD 磁盘预算"
                  subtitle="磁盘底线熔断、Warm Cache 过期回收与 Shadow WIP 密钥拦截"
                  forceOpen={deepLinkSection === 'storage' || storageSearchMatch}
                  highlighted={storageSearchMatch}
                >
                  <StorageCleanupSection searchQuery={navFilter} onNotify={onNotify} />
                </SettingsDisclosure>
              </div>
            )}

            {/* ── 7. Updates & Developer Diagnostics ── */}
            {activeTab === 'updates' && (
              <div className="ks-stack">
                <UpdateSection
                  settings={settings}
                  diagnostics={diagnostics}
                  currentAppVersion={currentAppVersion}
                  updateInfo={updateInfo}
                  checkingUpdate={checkingUpdate}
                  installingUpdate={installingUpdate}
                  relaunchingUpdate={relaunchingUpdate}
                  readyUpdate={readyUpdate}
                  updateProgress={updateProgress}
                  installResult={installResult}
                  onUpdateSettings={onUpdateSettings}
                  onCheckUpdates={onCheckUpdates ?? (async () => null)}
                  onInstallUpdate={onInstallUpdate ?? (async () => null)}
                  onPromptRestartUpdate={onPromptRestartUpdate}
                  onOpenWhatsNew={onOpenWhatsNew}
                />

                <SettingsDisclosure
                  id="ks-anchor-diagnostics"
                  title="开发者诊断与内核运行日志"
                  subtitle="沙箱自举实例、WebView DevTools、ACP/PTY 会话状态与 Rust 内核日志"
                  badge={
                    diagnostics?.instanceLabel ? (
                      <span className="ks-count-pill warn">{diagnostics.instanceLabel}</span>
                    ) : undefined
                  }
                  actions={
                    <>
                      <button
                        type="button"
                        className="btn secondary xs"
                        disabled={loadingDiag}
                        onClick={() => void refreshDiagnostics()}
                      >
                        <RotateCw
                          size={12}
                          strokeWidth={1.6}
                          className={loadingDiag ? 'run-icon' : undefined}
                          trigger="none"
                        />
                        <span>刷新诊断</span>
                      </button>
                      <button
                        type="button"
                        className="btn ghost xs"
                        disabled={!diagnostics || diagnostics.recentLogs.length === 0}
                        onClick={() => void handleClearRuntimeLogs()}
                      >
                        <Trash size={12} strokeWidth={1.6} trigger="none" />
                        <span>清空日志</span>
                      </button>
                    </>
                  }
                  forceOpen={deepLinkSection === 'diagnostics' || diagSearchMatch}
                  highlighted={diagSearchMatch}
                >
                  <DiagnosticsSection
                    settings={settings}
                    mcpHub={effectiveMcpHub}
                    diagnostics={diagnostics}
                    launchingSelfDebug={launchingSelfDebug}
                    launchBanner={launchBanner}
                    devtoolsShortcut={devtoolsShortcut}
                    onLaunchSelfDebug={handleLaunchSelfDebug}
                    onToggleDevtools={handleToggleDevtools}
                    onOpenSelfModPanel={onOpenSelfModPanel}
                    onNotify={onNotify}
                  />
                </SettingsDisclosure>
              </div>
            )}
          </m.div>
        </div>
      </div>
    </section>
  );
}

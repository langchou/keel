import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  Bot,
  Plug,
  RotateCw,
  Search,
  ShieldCheck,
  Sliders,
  Trash,
  UserCog,
  X,
} from 'lucide-react';
import { m } from 'motion/react';
import { ipc, isTauriRuntime } from '../lib/ipc';
import { THREAD_TRANSITION } from '../lib/motion';
import type { ReadyUpdateState } from '../lib/updaterFlow';
import type {
  AccountStateSnapshot,
  AppSettings,
  EngineId,
  EngineInfo,
  ExternalMcpServerRecord,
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
  UpsertSharedBotRequest,
} from '../types/ipc';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { KeelEmptyState } from './KeelEmptyState';
import { UsageAnalyticsCard } from './UsageAnalyticsCard';
import { AccountSection } from './settings/AccountSection';
import { DiagnosticsSection } from './settings/DiagnosticsSection';
import {
  ExternalMcpImportSection,
  type ManagedExternalMcpServer,
} from './settings/ExternalMcpImportSection';
import { GeneralSection } from './settings/GeneralSection';
import { MemoryAndOrchestrationSection } from './settings/MemoryAndOrchestrationSection';
import {
  PermissionRulesSection,
  type PermissionRuleMatchKind,
  type PermissionRuleRecord as UiPermissionRuleRecord,
} from './settings/PermissionRulesSection';
import { ProvidersSection } from './settings/ProvidersSection';
import { SecuritySandboxSection } from './settings/SecuritySandboxSection';
import {
  SETTINGS_NAV_ITEMS,
  normalizeSettingsTab,
  resolveDeepLinkSection,
  shouldFocusSettingsSearchKey,
  type CanonicalSettingsTab,
  type DeepLinkSection,
  type SettingsTab,
} from './settings/settingsRoutes';
import { SystemPermissionsSection } from './settings/SystemPermissionsSection';
import { UpdateSection } from './settings/UpdateSection';
import '../styles/self-debug.css';
import '../styles/settings-orca.css';

export type { CanonicalSettingsTab, SettingsTab };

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
  /* Legacy optional props retained for zero-conflict backwards compatibility with App.tsx */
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
  bots?: SharedBotRecord[];
  onUpsertBot?: (req: UpsertSharedBotRequest) => Promise<SharedBotRecord>;
  onOpenBots?: () => void;
  onSelectBot?: (botId: string) => void;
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
  account = null,
  accountBusy = false,
  onAccountUpdated,
  onOpenAccountModal,
  onStartGoogleLogin,
  onCancelGoogleLogin,
  onLogoutAccount,
  onOpenMesh,
}: SettingsViewProps) {
  const [activeTab, setActiveTab] = useState<CanonicalSettingsTab>(() =>
    normalizeSettingsTab(initialTab, Boolean(initialExpandedEngine)),
  );
  const [deepLinkSection, setDeepLinkSection] = useState<DeepLinkSection>(() =>
    resolveDeepLinkSection(initialTab),
  );
  const [navFilter, setNavFilter] = useState('');

  // Developer Diagnostics state
  const [diagnostics, setDiagnostics] = useState<RuntimeDiagnostics | null>(null);
  const [loadingDiag, setLoadingDiag] = useState(false);
  const [launchingSelfDebug, setLaunchingSelfDebug] = useState(false);
  const [launchBanner, setLaunchBanner] = useState<{ text: string; tone: 'ok' | 'warn' } | null>(
    null,
  );

  const contentScrollRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const navFilterRef = useRef(navFilter);
  navFilterRef.current = navFilter;
  const onBackToChatRef = useRef(onBackToChat);
  onBackToChatRef.current = onBackToChat;

  const isMacPlatform =
    typeof navigator !== 'undefined' &&
    /mac|iphone|ipad/i.test(navigator.platform || navigator.userAgent);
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
    const target = normalizeSettingsTab(initialTab, Boolean(initialExpandedEngine));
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
  }, [refreshDiagnostics]);

  // `/` and `⌘F` / `Ctrl+F` focus Settings search (with input-focus & persistent CJK IME guards);
  // Escape clears search or closes Settings when no dropdown/modal intercepted it.
  useEffect(() => {
    let imeComposing = false;
    let lastCompositionEndTs = 0;

    const nowMs = () =>
      typeof performance !== 'undefined' && typeof performance.now === 'function'
        ? performance.now()
        : Date.now();

    const onCompositionStart = () => {
      imeComposing = true;
    };
    const onCompositionEnd = () => {
      imeComposing = false;
      lastCompositionEndTs = nowMs();
    };
    const onWindowBlur = () => {
      imeComposing = false;
    };

    const isImeActive = () => imeComposing || nowMs() - lastCompositionEndTs < 120;

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      const hasOpenModal = Boolean(
        document.querySelector('[role="dialog"][aria-modal="true"]'),
      );
      const imeActive = isImeActive();

      if (
        shouldFocusSettingsSearchKey(e, {
          isImeComposing: imeActive,
          hasOpenModal,
          activeElement:
            document.activeElement instanceof HTMLElement ? document.activeElement : null,
        })
      ) {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }

      if (e.key !== 'Escape') return;
      if (imeActive || e.isComposing || e.keyCode === 229 || hasOpenModal) return;

      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.tagName === 'SELECT' ||
          target.isContentEditable)
      ) {
        if (target === searchInputRef.current && navFilterRef.current) {
          e.preventDefault();
          setNavFilter('');
        }
        return;
      }
      e.preventDefault();
      onBackToChatRef.current();
    };

    window.addEventListener('compositionstart', onCompositionStart, true);
    window.addEventListener('compositionend', onCompositionEnd, true);
    window.addEventListener('blur', onWindowBlur);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('compositionstart', onCompositionStart, true);
      window.removeEventListener('compositionend', onCompositionEnd, true);
      window.removeEventListener('blur', onWindowBlur);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, []);

  // Smoothly bring the first matched Settings group into view when searching
  useEffect(() => {
    if (!navFilter.trim()) return;
    const raf = requestAnimationFrame(() => {
      const matchEl = contentScrollRef.current?.querySelector('.search-match');
      if (matchEl && typeof matchEl.scrollIntoView === 'function') {
        matchEl.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [navFilter, activeTab]);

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

  const effectiveMcpHub: McpHubInfo =
    diagnostics?.mcpHub && (diagnostics.mcpHub.running || diagnostics.mcpHub.tools.length > 0)
      ? diagnostics.mcpHub
      : mcpHub;

  const activeMeta = SETTINGS_NAV_ITEMS.find((it) => it.id === activeTab) ?? SETTINGS_NAV_ITEMS[0];

  const renderNavIcon = (id: CanonicalSettingsTab) => {
    switch (id) {
      case 'general':
        return <Sliders size={15} strokeWidth={1.6} />;
      case 'engines':
        return <Bot size={15} strokeWidth={1.6} />;
      case 'tools':
        return <Plug size={15} strokeWidth={1.6} />;
      case 'security':
        return <ShieldCheck size={15} strokeWidth={1.6} />;
      case 'system':
        return <UserCog size={15} strokeWidth={1.6} />;
    }
  };

  const renderNavMeta = (id: CanonicalSettingsTab) => {
    if (id === 'engines' && installedEngineCount > 0) {
      return <span className="ks-nav-meta">{installedEngineCount}</span>;
    }
    if (id === 'tools') {
      return (
        <span
          className={`ks-nav-dot ${effectiveMcpHub.running ? 'ok' : 'warn'}`}
          title={effectiveMcpHub.running ? 'MCP Hub 运行中' : 'MCP Hub 未启动'}
          aria-hidden="true"
        />
      );
    }
    if (id === 'system') {
      if (readyUpdate || updateInfo?.hasUpdate) {
        const badgeVer = (readyUpdate?.version || updateInfo?.latestVersion || '').replace(/^v/i, '');
        return (
          <span
            className="ks-nav-dot ok"
            title={readyUpdate ? `已下载 v${badgeVer}，等待重启更新` : `发现新版本 v${badgeVer}`}
            aria-hidden="true"
          />
        );
      }
      if (diagnostics?.instanceLabel) {
        return <span className="ks-nav-meta warn">调试</span>;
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

  // Stable memoized props & IPC adapter callbacks to avoid child effect storms on search/toast renders
  const availableRepoItems = useMemo(
    () => repos.map((r) => ({ id: r.id, name: r.name, path: r.path })),
    [repos],
  );

  const handleListMcpServers = useCallback(async () => {
    const list = await ipc.listExternalMcpServers();
    return list.map(mapExternalMcpServer);
  }, []);

  const handleImportExternalMcp = useCallback(async () => {
    const res = await ipc.importExternalMcpConfigs();
    const allServers = await ipc.listExternalMcpServers();
    return {
      importedCount: res.imported.length,
      skippedCount: res.skipped,
      sources: res.sourcesScanned,
      servers: allServers.map(mapExternalMcpServer),
      warnings: res.warnings,
    };
  }, []);

  const handleUpsertMcpServer = useCallback(
    async (payload: {
      name: string;
      transport: 'stdio' | 'http';
      command?: string;
      args?: string[];
      url?: string;
      enabled: boolean;
    }) => {
      const saved = await ipc.upsertExternalMcpServer({
        name: payload.name,
        transport: payload.transport,
        command: payload.command ?? '',
        args: payload.args ?? [],
        url: payload.url ?? '',
        headers: {},
        env: {},
        enabled: payload.enabled,
        botId: null,
      });
      return mapExternalMcpServer(saved);
    },
    [],
  );

  const handleProbeMcpServer = useCallback(async (id: string) => {
    const res = await ipc.probeExternalMcpServer(id);
    return {
      id: res.id,
      ok: res.ok,
      tools: res.tools,
      latencyMs: res.latencyMs,
      error: res.error,
      probedAt: new Date().toISOString(),
    };
  }, []);

  const handleToggleMcpServer = useCallback(async (id: string, enabled: boolean) => {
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
  }, []);

  const handleDeleteMcpServer = useCallback(async (id: string) => {
    await ipc.deleteExternalMcpServer(id);
  }, []);

  const handleProbeSandbox = useCallback(() => ipc.securityProbeSandbox(), []);
  const handleGetSandboxPolicy = useCallback(
    (rid: string) => ipc.securityGetSandboxPolicy(rid),
    [],
  );
  const handleUpsertSandboxPolicy = useCallback(
    (payload: Parameters<typeof ipc.securityUpsertSandboxPolicy>[0]) =>
      ipc.securityUpsertSandboxPolicy(payload),
    [],
  );
  const handleListAuditLog = useCallback(
    (query?: {
      threadId?: string | null;
      repoId?: string | null;
      riskLevel?: string | null;
      limit?: number;
    }) =>
      ipc.securityListAuditLog(
        query?.threadId ?? null,
        query?.repoId ?? null,
        query?.riskLevel ?? null,
        query?.limit ?? 200,
      ),
    [],
  );
  const handleClearAuditLog = useCallback(
    (beforeIso?: string | null) => ipc.securityClearAuditLog(beforeIso ?? null),
    [],
  );

  const handleListPermissionRules = useCallback(async (rid?: string | null) => {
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
  }, []);

  const handleUpsertPermissionRule = useCallback(
    async (rule: Parameters<typeof ipc.upsertPermissionRule>[0]) => {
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
      } as UiPermissionRuleRecord;
    },
    [],
  );

  const handleDeletePermissionRule = useCallback(async (id: string) => {
    await ipc.deletePermissionRule(id);
  }, []);

  return (
    <section className="main-panel ks-shell" aria-label="设置">
      {/* Left Flat 5-Tab Navigation Rail (zero group headers) */}
      <nav className="ks-rail" aria-label="设置导航">
        <button type="button" className="ks-back-btn" onClick={onBackToChat}>
          <ArrowLeft size={14} strokeWidth={1.6} />
          <span>返回应用</span>
        </button>

        <div className="ks-search-box">
          <Search size={13} strokeWidth={1.6} color="var(--ink-muted)" />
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
              <X size={11} strokeWidth={1.6} />
            </button>
          ) : (
            <span className="ks-search-keys" aria-hidden="true">
              <kbd className="ks-keycap">/</kbd>
              <kbd className="ks-keycap">{resolvedModKey}F</kbd>
            </span>
          )}
        </div>

        <div className="ks-rail-scroll ks-rail-flat" role="tablist" aria-label="设置分区">
          {filteredItems.length === 0 ? (
            <KeelEmptyState
              compact
              icon={<Search size={18} strokeWidth={1.65} />}
              title="未找到匹配设置项"
              description="换个关键词试试，或清空搜索。"
              actions={[
                {
                  id: 'clear-settings-search',
                  label: '清空搜索',
                  icon: <X size={13} strokeWidth={1.7} />,
                  onClick: () => setNavFilter(''),
                },
              ]}
            />
          ) : (
            filteredItems.map((item, flatIdx) => {
              const selected = activeTab === item.id;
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
                    <SlidingIndicator layoutId="settings-nav-active" className="ks-nav-pill" />
                  )}
                  <span className="ks-nav-icon">{renderNavIcon(item.id)}</span>
                  <span className="ks-nav-label">{item.label}</span>
                  {renderNavMeta(item.id)}
                </button>
              );
            })
          )}
        </div>

        <div className="ks-rail-foot">
          <span className="mono">Keel v{diagnostics?.version ?? currentAppVersion ?? '0.4.27'}</span>
          <span>{diagnostics?.instanceLabel ? diagnostics.instanceLabel : '主实例'}</span>
        </div>
      </nav>

      {/* Right Pane: Breadcrumb Topbar + Focused Settings Body */}
      <div className="ks-main">
        <header className="ks-topbar">
          <div className="ks-breadcrumb">
            <span className="ks-breadcrumb-root">设置</span>
            <span className="ks-breadcrumb-sep" aria-hidden="true">
              /
            </span>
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
              <X size={16} strokeWidth={1.6} />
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

            {/* ── 1. General (Appearance, Editor, Shell, Queue, Notifications, Keep Awake + Advanced) ── */}
            {activeTab === 'general' && (
              <GeneralSection
                settings={settings}
                diagnostics={diagnostics}
                searchQuery={navFilter}
                forceOpenAdvanced={deepLinkSection === 'general-advanced'}
                onUpdateSettings={onUpdateSettings}
                desktopNotificationsEnabled={desktopNotificationsEnabled}
                onToggleDesktopNotifications={onToggleDesktopNotifications}
                keepAwakeWhileRunning={keepAwakeWhileRunning}
                onToggleKeepAwake={onToggleKeepAwake}
                onNotify={onNotify}
              />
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

            {/* ── 3. Tools & Memory (Unified External MCP + L1/L2/L3 + Collaboration) ── */}
            {activeTab === 'tools' && (
              <div className="ks-stack">
                <ExternalMcpImportSection
                  mcpHub={effectiveMcpHub}
                  searchQuery={navFilter}
                  onListMcpServers={handleListMcpServers}
                  onImportExternalMcp={handleImportExternalMcp}
                  onUpsertMcpServer={handleUpsertMcpServer}
                  onProbeMcpServer={handleProbeMcpServer}
                  onToggleMcpServer={handleToggleMcpServer}
                  onDeleteMcpServer={handleDeleteMcpServer}
                  onNotify={onNotify}
                />

                <MemoryAndOrchestrationSection
                  searchQuery={navFilter}
                  forceOpenAdvanced={deepLinkSection === 'orchestration'}
                  onNotify={onNotify}
                />
              </div>
            )}

            {/* ── 4. Permissions & Sandbox ── */}
            {activeTab === 'security' && (
              <SecuritySandboxSection
                settings={settings}
                onUpdateSettings={onUpdateSettings}
                repoId={activeRepoCleanId}
                repoName={activeRepoName}
                availableRepos={availableRepoItems}
                searchQuery={navFilter}
                forceOpenAdvanced={deepLinkSection === 'security-advanced'}
                onProbeSandbox={handleProbeSandbox}
                onGetSandboxPolicy={handleGetSandboxPolicy}
                onUpsertSandboxPolicy={handleUpsertSandboxPolicy}
                onListAuditLog={handleListAuditLog}
                onClearAuditLog={handleClearAuditLog}
                onNotify={onNotify}
                permissionRulesNode={
                  <PermissionRulesSection
                    repoId={activeRepoCleanId}
                    repoName={activeRepoName}
                    availableRepos={availableRepoItems}
                    searchQuery={navFilter}
                    onListRules={handleListPermissionRules}
                    onUpsertRule={handleUpsertPermissionRule}
                    onDeleteRule={handleDeletePermissionRule}
                    onNotify={onNotify}
                  />
                }
                systemPermissionsNode={
                  <SystemPermissionsSection
                    searchQuery={navFilter}
                    onReopenOnboarding={onReopenOnboarding}
                    onNotify={onNotify}
                  />
                }
              />
            )}

            {/* ── 5. Account & System (Account, Git Base Branch, Updates + Advanced Diagnostics/Usage) ── */}
            {activeTab === 'system' && (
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

                <UpdateSection
                  settings={settings}
                  diagnostics={diagnostics}
                  searchQuery={navFilter}
                  forceOpenAdvanced={
                    deepLinkSection === 'diagnostics' || deepLinkSection === 'usage'
                  }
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
                  onNotify={onNotify}
                  advancedBadge={
                    diagnostics?.instanceLabel ? (
                      <span className="ks-count-pill warn">{diagnostics.instanceLabel}</span>
                    ) : undefined
                  }
                  advancedActions={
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
                        />
                        <span>刷新诊断</span>
                      </button>
                      <button
                        type="button"
                        className="btn ghost xs"
                        disabled={!diagnostics || diagnostics.recentLogs.length === 0}
                        onClick={() => void handleClearRuntimeLogs()}
                      >
                        <Trash size={12} strokeWidth={1.6} />
                        <span>清空日志</span>
                      </button>
                    </>
                  }
                  diagnosticsNode={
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
                  }
                  usageNode={
                    <div id="ks-anchor-usage">
                      <UsageAnalyticsCard projects={projects} activeThreadId={activeThreadId} />
                    </div>
                  }
                />
              </div>
            )}
          </m.div>
        </div>
      </div>
    </section>
  );
}

import React, { useEffect, useMemo, useState } from 'react';
import {
  Blocks,
  BookOpen,
  Check,
  FileDiff,
  FolderOpen,
  Globe,
  Kanban,
  Layers,
  MoreVertical,
  Package,
  Plug,
  Plus,
  RotateCw,
  Search,
  Settings,
  ShieldAlert,
  Sliders,
  Terminal,
  Users,
  X,
} from 'lucide-react';
import {
  describeCapability,
  getExtensionSourceBadge,
  isExtensionRunnable,
  needsCapabilityConsent,
} from '../lib/extensionHostRuntime';
import { ipc } from '../lib/ipc';
import type { ExtensionDescriptor } from '../types/extensions';
import {
  makeExtensionStageTab,
  type EngineId,
  type EngineInfo,
  type KeelExtension,
  type PluginCategory,
  type StageTab,
  type VendorLogoId,
} from '../types/ipc';
import '../styles/extensions-stage.css';
import { KeelEmptyState, type KeelEmptyStateAction } from './KeelEmptyState';
import { AnchoredPopover, DialogShell } from './motion/Overlays';
import { SlidingIndicator } from './motion/SlidingIndicator';
import {
  RulesSkillsStudio,
  type LifecycleHookEvent,
  type LifecycleHookRecord as StudioLifecycleHookRecord,
  type RuleFileEntry,
  type SkillEntry,
} from './RulesSkillsStudio';
import { ENGINE_META, ENGINE_ORDER, EngineLogo, getExtensionVendorLogo, VendorLogo } from './VendorLogo';

interface ExtensionsViewProps {
  extensions: KeelExtension[];
  extensionDescriptors?: ExtensionDescriptor[];
  engines: EngineInfo[];
  marketScope: 'browse' | 'installed';
  marketCat: '全部' | PluginCategory;
  marketQuery: string;
  onSetScope: (scope: 'browse' | 'installed') => void;
  onSetCat: (cat: '全部' | PluginCategory) => void;
  onSetQuery: (q: string) => void;
  onOpenMobileSide?: () => void;
  onBackToChat: () => void;
  onToggleInstall: (ext: KeelExtension) => void;
  onMountPanel: (tab: StageTab) => void;
  onConfigureEngine: (engineId: EngineId) => void;
  onLinkDevDir?: () => Promise<void> | void;
  onInstallArchive?: () => Promise<void> | void;
  onRefreshExtensions?: () => Promise<unknown> | void;
  onToggleExternalExtension?: (ext: ExtensionDescriptor) => Promise<void> | void;
  onReloadExtension?: (extId: string) => Promise<unknown> | void;
  onOpenExtensionSettings?: (extId: string) => void;
  onRemoveExtension?: (ext: ExtensionDescriptor) => void;
  repoId?: string | null;
  repoName?: string | null;
  repoPath?: string | null;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

interface FeaturedSpot {
  id: string;
  title: string;
  desc: string;
  kicker: string;
  actionLabel: string;
  detailText: string;
  icon: React.ReactNode;
  onPrimary: () => void;
}

function abbreviateDevPath(raw: string): string {
  const parts = raw.split(/[\\/]/).filter(Boolean);
  if (parts.length <= 4) return raw;
  return `…/${parts.slice(-4).join('/')}`;
}

function renderExternalExtensionIcon(ext: ExtensionDescriptor): React.ReactNode {
  const vendorLogo = getExtensionVendorLogo({
    id: ext.id,
    vendorLogo: (ext.vendorLogo as VendorLogoId | null | undefined) ?? null,
  });
  if (vendorLogo) return <VendorLogo vendor={vendorLogo} size={20} />;
  const stageIcon = ext.manifest?.stageTab?.icon;
  if (stageIcon === 'layers') return <Layers size={18} strokeWidth={1.6} />;
  if (stageIcon === 'kanban') return <Kanban size={18} strokeWidth={1.6} />;
  if (stageIcon === 'globe') return <Globe size={18} strokeWidth={1.6} />;
  if (stageIcon === 'terminal') return <Terminal size={18} strokeWidth={1.6} />;
  if (stageIcon === 'book-open') return <BookOpen size={18} strokeWidth={1.6} />;
  if (stageIcon === 'plug' || ext.category === 'MCP') return <Plug size={18} strokeWidth={1.6} />;
  if (ext.category === 'Skill') return <BookOpen size={18} strokeWidth={1.6} />;
  return <Blocks size={18} strokeWidth={1.6} />;
}

export function ExtensionsView({
  extensions,
  extensionDescriptors,
  engines,
  marketScope,
  marketCat,
  marketQuery,
  onSetScope,
  onSetCat,
  onSetQuery,
  onBackToChat,
  onToggleInstall,
  onMountPanel,
  onConfigureEngine,
  onLinkDevDir,
  onInstallArchive,
  onRefreshExtensions,
  onToggleExternalExtension,
  onReloadExtension,
  onOpenExtensionSettings,
  onRemoveExtension,
  repoId = null,
  repoName = null,
  repoPath = null,
  onNotify,
}: ExtensionsViewProps) {
  const [filterOpen, setFilterOpen] = useState(false);
  const [selectedHeroIdx, setSelectedHeroIdx] = useState(0);
  const [detailSpot, setDetailSpot] = useState<FeaturedSpot | null>(null);
  const [rowMenuId, setRowMenuId] = useState<string | null>(null);
  const [studioTabActive, setStudioTabActive] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [reloadingExtId, setReloadingExtId] = useState<string | null>(null);

  useEffect(() => {
    void onRefreshExtensions?.();
  }, []);

  const engineById = useMemo(() => new Map(engines.map((e) => [e.id, e])), [engines]);
  const swarmExt = extensions.find((e) => e.id === 'swarm-orchestrator');
  const externalDescriptors = useMemo<ExtensionDescriptor[]>(() => {
    if (extensionDescriptors) {
      return extensionDescriptors.filter(
        (d) =>
          d.sourceKind !== 'builtin' &&
          d.id !== 'swarm-orchestrator' &&
          d.id !== 'browser-stage',
      );
    }
    return extensions
      .filter((e) => e.id !== 'swarm-orchestrator' && e.id !== 'browser-stage')
      .map((e) => ({
        id: e.id,
        name: e.name,
        version: '1.0.0',
        category: e.category,
        author: e.author,
        desc: e.desc,
        vendorLogo: e.vendorLogo ?? null,
        sourceKind: 'directory',
        manifestFormat: 'toml_legacy',
        sourcePath: null,
        isSymlink: false,
        hasShadowedDirectory: false,
        bundleSha256: null,
        lastReloadedAt: null,
        installed: e.installed,
        connected: e.connected ?? null,
        panelEnabled: e.panelEnabled ?? null,
        grantStatus: 'granted',
        capabilityFingerprint: null,
        grantedCapabilities: [],
        approvedOrigins: [],
        pendingOrigins: [],
        secretProtection: 'unavailable',
        manifest: null,
        loadError: null,
      }));
  }, [extensionDescriptors, extensions]);

  const featuredSpots: FeaturedSpot[] = useMemo(
    () => [
      {
        id: 'spot-swarm',
        title: 'Swarm 多智能体协同',
        kicker: '精选工作台',
        desc: '自动为多个 ACP 智能体分配独立 Git Worktree，实时通过共享留言板并行推进与交叉验收。',
        actionLabel: swarmExt?.installed ? '打开面板' : '启用扩展',
        detailText:
          'Swarm 通过本地内嵌 MCP Hub 为并行执行的智能体提供任务分发、共享留言板、Artifact 发布与人工决策挂起能力。需要至少 1 个就绪的本地 ACP 智能体。',
        icon: <Users size={24} strokeWidth={1.6} color="var(--accent-signal)" />,
        onPrimary: () => {
          if (swarmExt && !swarmExt.installed) {
            onToggleInstall(swarmExt);
          } else {
            onMountPanel('swarm');
          }
        },
      },
      {
        id: 'spot-agy',
        title: 'Antigravity ACP',
        kicker: '精选智能体',
        desc: '通过标准 ACP JSON-RPC stdio 协议直连本地 Antigravity 引擎，支持工具调用、会话续传与本地文件读写。',
        actionLabel: engineById.get('AGY')?.supportsAcp ? '管理配置' : '配置接入',
        detailText:
          '运行本地 `agy acp --stdio` 作为原生 ACP 服务端，可在「设置 → AI 供应商」测试握手延迟、配置自定义参数与环境变量。',
        icon: <EngineLogo engine="AGY" size={24} />,
        onPrimary: () => onConfigureEngine('AGY'),
      },
      {
        id: 'spot-claude',
        title: 'Claude Code ACP',
        kicker: '精选智能体',
        desc: '通过 claude-code-acp 适配器接入 Claude Code，复用本地权限策略与工作区上下文。',
        actionLabel: engineById.get('CLAUDE')?.supportsAcp ? '管理配置' : '配置接入',
        detailText:
          '支持安装 `@zed-industries/claude-code-acp` 适配器或自定义 ACP 命令，并在设置中注入自定义 API Key 与端点环境变量。',
        icon: <EngineLogo engine="CLAUDE" size={24} />,
        onPrimary: () => onConfigureEngine('CLAUDE'),
      },
      {
        id: 'spot-opencode',
        title: 'OpenCode ACP',
        kicker: '精选智能体',
        desc: '开源多模型编程引擎，开箱支持 `opencode acp` 原生 stdio 协议与多供应商模型切换。',
        actionLabel: engineById.get('OPENCODE')?.supportsAcp ? '管理配置' : '配置接入',
        detailText:
          '本地安装 `opencode` 后即可自动识别并一键握手，支持 HTTP MCP 注入与任意自定义模型供应商。',
        icon: <EngineLogo engine="OPENCODE" size={24} />,
        onPrimary: () => onConfigureEngine('OPENCODE'),
      },
      {
        id: 'spot-codex',
        title: 'Codex ACP',
        kicker: '精选智能体',
        desc: '通过本地 codex-acp 适配器将 OpenAI Codex 接入 Keel，可作为主引擎或 Swarm 交叉审查节点。',
        actionLabel: engineById.get('CDX')?.supportsAcp ? '管理配置' : '配置接入',
        detailText:
          '优先探测本地 `codex-acp` 二进制，避免阻塞在网络下载；可在设置中配置环境变量与实时握手测试。',
        icon: <EngineLogo engine="CDX" size={24} />,
        onPrimary: () => onConfigureEngine('CDX'),
      },
    ],
    [swarmExt, engineById, onToggleInstall, onMountPanel, onConfigureEngine],
  );

  const activeHero = featuredSpots[selectedHeroIdx] ?? featuredSpots[0];

  const q = marketQuery.trim().toLowerCase();

  const builtinWorkbenches = useMemo(() => {
    const items: Array<{
      id: string;
      name: string;
      desc: string;
      tab: StageTab;
      ext?: KeelExtension;
      installed: boolean;
      icon: React.ReactNode;
      category: PluginCategory;
    }> = [
      {
        id: 'swarm-orchestrator',
        name: swarmExt?.name ?? 'Swarm 多智能体协同',
        desc: swarmExt?.desc ?? '按隔离 Worktree 并行调度多个 ACP 智能体并在共享留言板协同',
        tab: 'swarm',
        ext: swarmExt,
        installed: swarmExt?.installed ?? true,
        icon: <Users size={20} strokeWidth={1.6} color="var(--accent-signal)" />,
        category: 'ADE 扩展',
      },
      {
        id: 'builtin-diff',
        name: '代码验收与行内批注',
        desc: '读取真实 git diff，支持按行留修改意见并直接发回智能体修复',
        tab: 'review',
        installed: true,
        icon: <FileDiff size={20} strokeWidth={1.6} color="var(--warn-ink)" />,
        category: 'ADE 扩展',
      },
      {
        id: 'builtin-pty',
        name: '内置交互终端 (PTY)',
        desc: '按需挂载真实系统 Shell，直连当前仓库或 Worktree 目录',
        tab: 'pty',
        installed: true,
        icon: <Terminal size={20} strokeWidth={1.6} color="var(--ink-primary)" />,
        category: 'ADE 扩展',
      },
      {
        id: 'builtin-artifact',
        name: 'Artifact 实时预览画布',
        desc: '安全沙箱渲染 HTML / SVG / Markdown 与图像产出',
        tab: 'artifact',
        installed: true,
        icon: <Layers size={20} strokeWidth={1.6} color="var(--accent-signal)" />,
        category: 'ADE 扩展',
      },
    ];

    return items.filter((it) => {
      if (marketScope === 'installed' && !it.installed) return false;
      if (marketCat !== '全部' && it.category !== marketCat) return false;
      if (q && !`${it.name} ${it.desc}`.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [swarmExt, marketScope, marketCat, q]);

  const acpProviders = useMemo(() => {
    return ENGINE_ORDER.map((eid) => {
      const meta = ENGINE_META[eid];
      const info = engineById.get(eid);
      const ready = Boolean(info?.enabled && info?.supportsAcp);
      return { eid, meta, info, ready };
    }).filter(({ meta, info, ready }) => {
      if (marketScope === 'installed' && !ready) return false;
      if (marketCat !== '全部' && marketCat !== 'ADE 扩展') return false;
      if (q && !`${meta.name} ${info?.description ?? ''} ${info?.binary ?? ''}`.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [engineById, marketScope, marketCat, q]);

  const filteredExternalExts = useMemo(() => {
    return externalDescriptors.filter((pl) => {
      if (marketScope === 'installed' && !pl.installed) return false;
      if (marketCat !== '全部' && pl.category !== marketCat) return false;
      if (
        q &&
        !`${pl.name} ${pl.id} ${pl.desc} ${pl.category} ${pl.author} ${pl.sourcePath ?? ''}`
          .toLowerCase()
          .includes(q)
      ) {
        return false;
      }
      return true;
    });
  }, [externalDescriptors, marketScope, marketCat, q]);

  const installedTotal =
    builtinWorkbenches.filter((b) => b.installed).length +
    engines.filter((e) => e.enabled && e.supportsAcp).length +
    externalDescriptors.filter((e) => e.installed).length;

  const handleRefreshClick = async () => {
    if (!onRefreshExtensions || refreshing) return;
    setRefreshing(true);
    try {
      await onRefreshExtensions();
    } finally {
      setRefreshing(false);
    }
  };

  const handleReloadExtClick = async (extId: string) => {
    if (!onReloadExtension || reloadingExtId) return;
    setReloadingExtId(extId);
    try {
      await onReloadExtension(extId);
    } finally {
      setReloadingExtId(null);
    }
  };

  const externalEmptyActions = useMemo<KeelEmptyStateAction[]>(() => {
    const list: KeelEmptyStateAction[] = [];
    if (onLinkDevDir) {
      list.push({
        id: 'ext-link-dev',
        label: '加载开发目录',
        description: '直连本地目录热重载',
        icon: <FolderOpen size={14} strokeWidth={1.65} />,
        onClick: () => void onLinkDevDir(),
      });
    }
    if (onInstallArchive) {
      list.push({
        id: 'ext-import-archive',
        label: '导入 .keel-ext',
        description: '从本地离线扩展包安装',
        icon: <Package size={14} strokeWidth={1.65} />,
        onClick: () => void onInstallArchive(),
      });
    }
    return list;
  }, [onLinkDevDir, onInstallArchive]);

  const hasSearchOrFilterEmpty =
    (Boolean(q) || marketCat !== '全部' || marketScope === 'installed') &&
    builtinWorkbenches.length === 0 &&
    acpProviders.length === 0 &&
    filteredExternalExts.length === 0;

  return (
    <section
      className="main-panel"
      aria-label="扩展市场"
      onClick={() => {
        if (filterOpen) setFilterOpen(false);
        if (rowMenuId) setRowMenuId(null);
      }}
    >
      <header className="panel-head">
        <div className="panel-head-left">
          <Blocks size={16} strokeWidth={1.6} color="var(--ink-secondary)" />
          <h1 className="panel-title">扩展与接入</h1>
        </div>
        <div className="panel-head-right">
          <div className="slide-track recessed" role="tablist" aria-label="扩展视图">
            <button
              type="button"
              role="tab"
              aria-selected={!studioTabActive && marketScope === 'browse'}
              className={`slide-item ${!studioTabActive && marketScope === 'browse' ? 'active' : ''}`}
              onClick={() => {
                setStudioTabActive(false);
                onSetScope('browse');
              }}
            >
              {!studioTabActive && marketScope === 'browse' && <SlidingIndicator layoutId="ext-scope" />}
              <span>探索</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={!studioTabActive && marketScope === 'installed'}
              className={`slide-item ${!studioTabActive && marketScope === 'installed' ? 'active' : ''}`}
              onClick={() => {
                setStudioTabActive(false);
                onSetScope('installed');
              }}
            >
              {!studioTabActive && marketScope === 'installed' && <SlidingIndicator layoutId="ext-scope" />}
              <span>已启用</span>
              <span className="kbd">{installedTotal}</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={studioTabActive}
              className={`slide-item ${studioTabActive ? 'active' : ''}`}
              onClick={() => setStudioTabActive(true)}
            >
              {studioTabActive && <SlidingIndicator layoutId="ext-scope" />}
              <span>规则 / Skills / Hooks</span>
            </button>
          </div>
          <button
            type="button"
            className="icon-btn action-icon"
            onClick={onBackToChat}
            title="返回对话"
            aria-label="返回对话"
          >
            <X size={16} strokeWidth={1.6} />
          </button>
        </div>
      </header>

      {studioTabActive ? (
        <div className="studio-scroll">
          <div className="market-inner">
            <RulesSkillsStudio
              repoId={repoId}
              repoName={repoName}
              repoPath={repoPath}
              onListRulesAndSkills={async (rp) => {
                const res = await ipc.listRulesAndSkills(rp ?? repoPath ?? null);
                const rules: RuleFileEntry[] = res.rules.map((r) => ({
                  id: r.id,
                  name: r.name,
                  path: r.path,
                  relativePath: r.relativePath,
                  scope: r.scope === 'global' ? 'global' : 'workspace',
                  kind: r.kind,
                  exists: true,
                  sizeBytes: r.sizeBytes,
                  updatedAt: r.modifiedAt ?? undefined,
                  summary: r.description ?? undefined,
                }));
                const skills: SkillEntry[] = res.skills.map((s) => ({
                  id: s.id,
                  name: s.name,
                  path: s.path,
                  relativePath: s.relativePath,
                  scope: s.scope === 'global' ? 'global' : 'workspace',
                  source: s.sourceLabel,
                  description: s.description ?? undefined,
                  sizeBytes: s.sizeBytes,
                  updatedAt: s.modifiedAt ?? undefined,
                }));
                return { rules, skills };
              }}
              onReadFile={async (filePath) => {
                const doc = await ipc.readRuleOrSkill(filePath);
                return doc.content;
              }}
              onSaveFile={async (filePath, content, rp) => {
                await ipc.saveRuleOrSkill(filePath, content, rp ?? repoPath ?? null);
              }}
              onListHooks={async (rid) => {
                const list = await ipc.listLifecycleHooks(rid ?? repoId ?? null);
                return list.map(
                  (h): StudioLifecycleHookRecord => ({
                    id: h.id,
                    event: (h.event === 'PreToolUse' || h.event === 'PostToolUse' || h.event === 'OnTurnComplete'
                      ? h.event
                      : 'PreToolUse') as LifecycleHookEvent,
                    matcher: h.matcher ?? undefined,
                    command: h.command,
                    enabled: h.enabled,
                    repoId: h.repoId ?? null,
                    updatedAt: h.createdAt,
                  }),
                );
              }}
              onUpsertHook={async (hook) => {
                const saved = await ipc.upsertLifecycleHook({
                  id: hook.id,
                  event: hook.event,
                  name: hook.name,
                  matcher: hook.matcher,
                  command: hook.command,
                  enabled: hook.enabled,
                  repoId: hook.repoId ?? null,
                });
                return {
                  id: saved.id,
                  event: (saved.event === 'PreToolUse' || saved.event === 'PostToolUse' || saved.event === 'OnTurnComplete'
                    ? saved.event
                    : 'PreToolUse') as LifecycleHookEvent,
                  name: saved.name || undefined,
                  matcher: saved.matcher || undefined,
                  command: saved.command,
                  enabled: saved.enabled,
                  repoId: saved.repoId ?? null,
                  updatedAt: saved.updatedAt || saved.createdAt,
                };
              }}
              onDeleteHook={async (id) => {
                await ipc.deleteLifecycleHook(id);
              }}
              onNotify={onNotify}
            />
          </div>
        </div>
      ) : (
      <div className="studio-scroll">
        <div className="market-inner">
          {/* Pill Search Bar + Filter Button (Antigravity Customizations craft) */}
          <div className="market-search-row">
            <div className="market-search-pill">
              <Search size={15} strokeWidth={1.6} color="var(--ink-muted)" />
              <input
                value={marketQuery}
                onChange={(e) => onSetQuery(e.target.value)}
                placeholder="搜索扩展、工作台面板、ACP 智能体…"
              />
              {marketQuery && (
                <button
                  type="button"
                  className="icon-btn sm"
                  aria-label="清空搜索"
                  onClick={() => onSetQuery('')}
                >
                  <X size={13} strokeWidth={1.6} />
                </button>
              )}
            </div>

            <div className="market-filter-anchor" onClick={(e) => e.stopPropagation()}>
              <button
                type="button"
                className={`icon-btn market-filter-btn ${filterOpen || marketCat !== '全部' ? 'open' : ''}`}
                title="按分类筛选"
                aria-label="按分类筛选"
                aria-expanded={filterOpen}
                onClick={() => setFilterOpen((v) => !v)}
              >
                <Sliders size={15} strokeWidth={1.6} />
              </button>
              <AnchoredPopover
                open={filterOpen}
                origin="top right"
                className="menu market-filter-menu"
                role="menu"
                ariaLabel="扩展分类"
              >
                {(['全部', 'ADE 扩展', 'MCP', 'Skill', '连接器'] as const).map((cat) => (
                  <button
                    key={cat}
                    type="button"
                    role="menuitemradio"
                    aria-checked={marketCat === cat}
                    className={`menu-row ${marketCat === cat ? 'selected' : ''}`}
                    onClick={() => {
                      onSetCat(cat);
                      setFilterOpen(false);
                    }}
                  >
                    <span className="menu-label">
                      <span className="menu-title">{cat}</span>
                    </span>
                    {marketCat === cat && <Check size={14} strokeWidth={1.6} color="var(--ink-primary)" />}
                  </button>
                ))}
              </AnchoredPopover>
            </div>
          </div>

          {/* Featured Spotlight Hero Card (Antigravity Marketplace split layout) */}
          {marketScope === 'browse' && !q && marketCat === '全部' && (
            <div className="market-hero">
              <div className="market-hero-stage" aria-label="精选扩展图标">
                <div className="market-hero-tiles">
                  {featuredSpots.map((spot, idx) => {
                    const active = idx === selectedHeroIdx;
                    return (
                      <button
                        key={spot.id}
                        type="button"
                        className={`market-hero-tile tile-${idx} ${active ? 'active' : ''}`}
                        title={spot.title}
                        aria-label={spot.title}
                        aria-pressed={active}
                        onClick={() => setSelectedHeroIdx(idx)}
                      >
                        {spot.icon}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="market-hero-copy">
                <span className="market-hero-kicker">{activeHero.kicker}</span>
                <h2 className="market-hero-title">{activeHero.title}</h2>
                <p className="market-hero-desc">{activeHero.desc}</p>
                <div className="market-hero-actions">
                  <button
                    type="button"
                    className="btn primary sm pill"
                    onClick={activeHero.onPrimary}
                  >
                    <span>{activeHero.actionLabel}</span>
                  </button>
                  <button
                    type="button"
                    className="btn secondary sm pill"
                    onClick={() => setDetailSpot(activeHero)}
                  >
                    <span>详情</span>
                  </button>
                </div>
              </div>
            </div>
          )}

          {hasSearchOrFilterEmpty ? (
            <KeelEmptyState
              icon={<Search size={18} strokeWidth={1.65} />}
              title="未找到匹配的扩展"
              description="当前搜索词或分类下暂无匹配项，可重置筛选条件浏览全部扩展。"
              actions={[
                {
                  id: 'reset-market-filters',
                  label: '重置搜索与筛选',
                  icon: <X size={14} strokeWidth={1.7} />,
                  onClick: () => {
                    onSetQuery('');
                    onSetCat('全部');
                    onSetScope('browse');
                  },
                },
              ]}
            />
          ) : (
            <>
          {/* Shelf 1: Built-in Workbench Extensions (Strictly official builtin modules) */}
          {builtinWorkbenches.length > 0 && (
            <div className="market-shelf">
              <div className="market-shelf-head">
                <div className="ext-shelf-title-line">
                  <h3 className="market-shelf-title">工作台扩展</h3>
                  <span className="ext-badge">官方内置</span>
                </div>
                <p className="market-shelf-sub">
                  右栏原生 ADE 面板，直接驱动代码验收、终端、实时预览与多智能体并行协同。
                </p>
              </div>
              <div className="market-shelf-grid">
                {builtinWorkbenches.map((item) => {
                  const menuOpen = rowMenuId === item.id;
                  return (
                    <div
                      key={item.id}
                      className="market-row"
                      onClick={() => {
                        if (item.installed) onMountPanel(item.tab);
                        else if (item.ext) onToggleInstall(item.ext);
                      }}
                    >
                      <span className="market-row-icon">{item.icon}</span>
                      <div className="market-row-copy">
                        <div className="market-row-name">{item.name}</div>
                        <div className="market-row-desc">{item.desc}</div>
                      </div>
                      <div className="market-row-tail" onClick={(e) => e.stopPropagation()}>
                        {!item.installed && item.ext ? (
                          <button
                            type="button"
                            className="icon-btn sm action-icon"
                            title="启用"
                            aria-label={`启用 ${item.name}`}
                            onClick={() => onToggleInstall(item.ext!)}
                          >
                            <Plus size={16} strokeWidth={1.6} />
                          </button>
                        ) : (
                          <div className="market-row-menu-anchor">
                            <button
                              type="button"
                              className="icon-btn sm action-icon"
                              title="操作"
                              aria-label={`${item.name} 操作`}
                              onClick={() => setRowMenuId(menuOpen ? null : item.id)}
                            >
                              <MoreVertical size={15} strokeWidth={1.6} />
                            </button>
                            <AnchoredPopover
                              open={menuOpen}
                              origin="top right"
                              className="menu market-row-menu"
                              role="menu"
                              ariaLabel={item.name}
                            >
                              <button
                                type="button"
                                role="menuitem"
                                className="menu-row"
                                onClick={() => {
                                  setRowMenuId(null);
                                  onMountPanel(item.tab);
                                }}
                              >
                                <span className="menu-title">在右栏打开</span>
                              </button>
                              {item.ext && (
                                <button
                                  type="button"
                                  role="menuitem"
                                  className="menu-row"
                                  onClick={() => {
                                    setRowMenuId(null);
                                    onToggleInstall(item.ext!);
                                  }}
                                >
                                  <span className="menu-title">停用面板</span>
                                </button>
                              )}
                            </AnchoredPopover>
                          </div>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {/* Shelf 2: ACP Agent Providers (2-column borderless rows with official brand marks) */}
          {acpProviders.length > 0 && (
            <div className="market-shelf">
              <div className="market-shelf-head">
                <h3 className="market-shelf-title">ACP 智能体接入</h3>
                <p className="market-shelf-sub">
                  统一通过 Agent Client Protocol (ACP) 接入本地编程智能体，点击即可配置命令、环境变量与握手测试。
                </p>
              </div>
              <div className="market-shelf-grid">
                {acpProviders.map(({ eid, meta, info, ready }) => (
                  <div
                    key={eid}
                    className="market-row"
                    onClick={() => onConfigureEngine(eid)}
                  >
                    <span className="market-row-icon">
                      <EngineLogo engine={eid} size={22} />
                    </span>
                    <div className="market-row-copy">
                      <div className="market-row-name">
                        <span>{meta.name}</span>
                        {ready ? (
                          <span className="tag ok">已就绪</span>
                        ) : info?.adapterRequired ? (
                          <span className="tag warn">需适配器</span>
                        ) : null}
                      </div>
                      <div className="market-row-desc">
                        {info?.description || meta.name}
                      </div>
                    </div>
                    <div className="market-row-tail" onClick={(e) => e.stopPropagation()}>
                      <button
                        type="button"
                        className="icon-btn sm action-icon"
                        title={ready ? `配置 ${meta.name}` : `接入 ${meta.name}`}
                        aria-label={ready ? `配置 ${meta.name}` : `接入 ${meta.name}`}
                        onClick={() => onConfigureEngine(eid)}
                      >
                        {ready ? (
                          <MoreVertical size={15} strokeWidth={1.6} />
                        ) : (
                          <Plus size={16} strokeWidth={1.6} />
                        )}
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* Shelf 3: External Third-Party User Extensions (directory / local_link / archive) */}
          <div className="market-shelf">
            <div className="ext-shelf-head-row">
              <div className="market-shelf-head">
                <h3 className="market-shelf-title">外部用户扩展</h3>
                <p className="market-shelf-sub">
                  隔离运行于沙箱 Web Worker 与受限 iframe，支持本地开发目录直连热重载、离线包导入及 ~/.keel/extensions 自动扫描。
                </p>
              </div>
              <div className="ext-shelf-actions">
                {onLinkDevDir && (
                  <button
                    type="button"
                    className="btn secondary sm"
                    onClick={() => void onLinkDevDir()}
                  >
                    <FolderOpen size={13} strokeWidth={1.65} />
                    <span>加载开发目录…</span>
                  </button>
                )}
                {onInstallArchive && (
                  <button
                    type="button"
                    className="btn secondary sm"
                    onClick={() => void onInstallArchive()}
                  >
                    <Package size={13} strokeWidth={1.65} />
                    <span>导入 .keel-ext…</span>
                  </button>
                )}
                {onRefreshExtensions && (
                  <button
                    type="button"
                    className="btn secondary sm"
                    disabled={refreshing}
                    onClick={() => void handleRefreshClick()}
                    title="重新扫描 ~/.keel/extensions/"
                  >
                    <RotateCw size={13} strokeWidth={1.65} />
                    <span>{refreshing ? '刷新中' : '刷新'}</span>
                  </button>
                )}
              </div>
            </div>

            {filteredExternalExts.length > 0 ? (
              <div className="ext-card-list">
                {filteredExternalExts.map((pl) => {
                  const sourceBadge = getExtensionSourceBadge(pl);
                  const caps = (pl.manifest?.capabilities ?? []).map(describeCapability);
                  const runnable = isExtensionRunnable(pl);
                  const pendingReconsent = pl.installed && needsCapabilityConsent(pl);
                  const hasSettings =
                    Boolean(pl.manifest?.settings?.length) ||
                    Boolean(pl.manifest?.capabilities.some((c) => c.kind === 'network:http'));
                  const menuOpen = rowMenuId === `ext:${pl.id}`;
                  const icon = renderExternalExtensionIcon(pl);

                  return (
                    <div key={pl.id} className="ext-card" data-ext-id={pl.id}>
                      <span className="market-row-icon">{icon}</span>
                      <div className="ext-card-body">
                        <div className="ext-card-head">
                          <span className="ext-card-title">{pl.name}</span>
                          <span className="ext-card-version">v{pl.version}</span>
                          <span className={`ext-badge tone-${sourceBadge.tone}`}>
                            {sourceBadge.label}
                          </span>
                          {pl.hasShadowedDirectory && (
                            <span className="ext-badge tone-accent">覆盖同名目录</span>
                          )}
                          {pendingReconsent && (
                            <span className="ext-badge tone-warn">
                              <ShieldAlert size={10} strokeWidth={1.7} />
                              <span>待重授权</span>
                            </span>
                          )}
                          {pl.loadError && (
                            <span className="ext-badge tone-danger">清单错误</span>
                          )}
                          {runnable && (
                            <span className="ext-badge tone-ok">运行中</span>
                          )}
                        </div>

                        <div className="ext-card-desc">
                          {pl.desc || `${pl.author} · ${pl.category}`}
                        </div>

                        {pl.sourceKind === 'local_link' && pl.sourcePath && (
                          <div className="ext-card-path" title={pl.sourcePath}>
                            {abbreviateDevPath(pl.sourcePath)}
                          </div>
                        )}

                        {caps.length > 0 && (
                          <div className="ext-card-caps" aria-label="声明权限">
                            {caps.map((cap) => (
                              <span
                                key={cap.key}
                                className={`ext-cap-chip ${cap.highRisk ? 'high-risk' : ''}`}
                                title={cap.detail}
                              >
                                {cap.label}
                              </span>
                            ))}
                          </div>
                        )}

                        {pl.loadError && (
                          <div className="ext-card-error" role="alert">
                            {pl.loadError}
                          </div>
                        )}
                      </div>

                      <div
                        className="ext-card-actions"
                        onClick={(e) => e.stopPropagation()}
                      >
                        {pl.sourceKind === 'local_link' && onReloadExtension && (
                          <button
                            type="button"
                            className="icon-btn sm action-icon"
                            title="重新加载开发目录"
                            aria-label={`重新加载 ${pl.name}`}
                            disabled={reloadingExtId === pl.id}
                            onClick={() => void handleReloadExtClick(pl.id)}
                          >
                            <RotateCw size={14} strokeWidth={1.65} />
                          </button>
                        )}

                        {runnable && pl.manifest?.stageTab && (
                          <button
                            type="button"
                            className="btn secondary sm"
                            onClick={() => onMountPanel(makeExtensionStageTab(pl.id))}
                          >
                            <span>打开面板</span>
                          </button>
                        )}

                        {onToggleExternalExtension ? (
                          <button
                            type="button"
                            className={`btn sm ${
                              pendingReconsent || !pl.installed ? 'primary' : 'secondary'
                            }`}
                            disabled={Boolean(pl.loadError) && !pl.installed}
                            title={
                              pl.loadError && !pl.installed
                                ? '清单存在错误，请修复后点击重新加载'
                                : undefined
                            }
                            onClick={() => void onToggleExternalExtension(pl)}
                          >
                            <span>
                              {pendingReconsent
                                ? '审查权限'
                                : pl.installed
                                ? '停用'
                                : '启用'}
                            </span>
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="btn secondary sm"
                            onClick={() =>
                              onToggleInstall({
                                id: pl.id,
                                name: pl.name,
                                category: (pl.category as PluginCategory) || 'ADE 扩展',
                                author: pl.author,
                                desc: pl.desc,
                                installed: pl.installed,
                              })
                            }
                          >
                            <span>{pl.installed ? '停用' : '启用'}</span>
                          </button>
                        )}

                        <div className="market-row-menu-anchor">
                          <button
                            type="button"
                            className="icon-btn sm action-icon"
                            title="更多操作"
                            aria-label={`${pl.name} 更多操作`}
                            onClick={() => setRowMenuId(menuOpen ? null : `ext:${pl.id}`)}
                          >
                            <MoreVertical size={15} strokeWidth={1.6} />
                          </button>
                          <AnchoredPopover
                            open={menuOpen}
                            origin="top right"
                            className="menu market-row-menu"
                            role="menu"
                            ariaLabel={`${pl.name} 操作`}
                          >
                            {runnable && pl.manifest?.stageTab && (
                              <button
                                type="button"
                                role="menuitem"
                                className="menu-row"
                                onClick={() => {
                                  setRowMenuId(null);
                                  onMountPanel(makeExtensionStageTab(pl.id));
                                }}
                              >
                                <span className="menu-title">在右栏打开</span>
                              </button>
                            )}
                            {onReloadExtension && (
                              <button
                                type="button"
                                role="menuitem"
                                className="menu-row"
                                onClick={() => {
                                  setRowMenuId(null);
                                  void handleReloadExtClick(pl.id);
                                }}
                              >
                                <span className="menu-title">重新加载</span>
                              </button>
                            )}
                            {hasSettings && onOpenExtensionSettings && (
                              <button
                                type="button"
                                role="menuitem"
                                className="menu-row"
                                onClick={() => {
                                  setRowMenuId(null);
                                  onOpenExtensionSettings(pl.id);
                                }}
                              >
                                <Settings size={13} strokeWidth={1.6} />
                                <span className="menu-title">设置</span>
                              </button>
                            )}
                            {onRemoveExtension && (
                              <button
                                type="button"
                                role="menuitem"
                                className="menu-row"
                                onClick={() => {
                                  setRowMenuId(null);
                                  onRemoveExtension(pl);
                                }}
                              >
                                <span className="menu-title" style={{ color: 'var(--danger-ink)' }}>
                                  {pl.sourceKind === 'local_link' ? '解除开发链接…' : '移除…'}
                                </span>
                              </button>
                            )}
                          </AnchoredPopover>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            ) : (
              <KeelEmptyState
                compact
                surface
                icon={<Plug size={18} strokeWidth={1.65} />}
                title="暂无外部扩展"
                description={
                  <>
                    可直连本地开发目录、导入 <code className="mono">.keel-ext</code> 离线包，或将扩展包放入{' '}
                    <code className="mono">~/.keel/extensions/</code> 后刷新。
                  </>
                }
                actions={externalEmptyActions}
              />
            )}
          </div>
            </>
          )}
        </div>
      </div>
      )}

      {/* Hero Details Dialog */}
      <DialogShell
        open={Boolean(detailSpot)}
        onClose={() => setDetailSpot(null)}
        width={460}
        ariaLabel={detailSpot?.title ?? '扩展详情'}
      >
        {detailSpot && (
          <>
            <div className="modal-head">
              <span className="modal-head-title">
                {detailSpot.icon}
                <span>{detailSpot.title}</span>
              </span>
              <button
                type="button"
                className="icon-btn action-icon"
                onClick={() => setDetailSpot(null)}
                aria-label="关闭"
              >
                <X size={16} strokeWidth={1.6} />
              </button>
            </div>
            <div className="modal-form">
              <p className="market-detail-text">{detailSpot.detailText}</p>
              <div className="modal-foot">
                <button type="button" className="btn secondary" onClick={() => setDetailSpot(null)}>
                  关闭
                </button>
                <button
                  type="button"
                  className="btn primary"
                  onClick={() => {
                    const fn = detailSpot.onPrimary;
                    setDetailSpot(null);
                    fn();
                  }}
                >
                  <span>{detailSpot.actionLabel}</span>
                </button>
              </div>
            </div>
          </>
        )}
      </DialogShell>
    </section>
  );
}

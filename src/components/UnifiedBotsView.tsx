import { useEffect, useMemo, useRef, useState } from 'react';
import {
  BotMessageSquare,
  Brain,
  Clock,
  Compass,
  Globe,
  Laptop,
  LoaderCircle,
  Plus,
  Search,
  Server,
  X,
  Zap,
} from 'lucide-react';
import {
  BOT_TEMPLATES,
  buildUpsertRequestFromBot,
  extractBotPurpose,
  formatBotTriggerSummary,
  isServerHostNode,
  legacyAgentToBotRecord,
  normalizeBotHandle,
  parseBotOrcaConfig,
  type BotTemplateId,
} from '../data/botTemplates';
import { useImeGuard } from '../lib/ime';
import type {
  EngineInfo,
  GlobalAgent,
  MeshNodeRecord,
  MeshStatusSnapshot,
  ProjectRun,
  RepoWorkspace,
  SharedBotRecord,
  UpsertSharedBotRequest,
} from '../types/ipc';
import { BotCreateModal } from './BotCreateModal';
import { BotDetailPane } from './BotDetailPane';
import { EntityMonogram } from './EntityMonogram';
import { KeelEmptyState } from './KeelEmptyState';
import { ENGINE_META, EngineLogo } from './VendorLogo';
import '../styles/bots-orca.css';

export interface UnifiedBotsViewProps {
  bots: SharedBotRecord[];
  legacyAgents?: GlobalAgent[];
  meshStatus: MeshStatusSnapshot | null;
  repos: RepoWorkspace[];
  engines: EngineInfo[];
  threads?: ProjectRun[];
  runningBotIds?: ReadonlySet<string>;
  runningThreadIds?: ReadonlySet<string>;
  loading?: boolean;
  initialSelectedBotId?: string | null;
  openCreateNonce?: number;
  onConsumeCreateNonce?: () => void;
  onUpsertBot: (req: UpsertSharedBotRequest) => Promise<SharedBotRecord>;
  onDeleteBot: (botId: string) => Promise<void>;
  onDeleteLegacyAgent?: (agentId: string) => Promise<void>;
  onRunBot?: (bot: SharedBotRecord) => Promise<void> | void;
  onOpenBotChat: (
    bot: SharedBotRecord,
    opts?: { threadId?: string; forceNew?: boolean; initialMessage?: string },
  ) => void;
  onOpenMesh?: () => void;
  onClose: () => void;
}

function railStatusTone(status: string): 'ok' | 'accent' | 'warn' | 'muted' {
  const s = status.toLowerCase();
  if (s === 'running') return 'accent';
  if (s === 'online' || s === 'active') return 'ok';
  if (s === 'paused') return 'warn';
  return 'muted';
}

function shortNodeLabel(name: string): string {
  const trimmed = name.trim();
  if (trimmed.length <= 16) return trimmed;
  return `${trimmed.slice(0, 15)}…`;
}

export function UnifiedBotsView({
  bots,
  legacyAgents = [],
  meshStatus,
  repos,
  engines,
  threads = [],
  runningBotIds: externalRunningBotIds,
  runningThreadIds,
  loading = false,
  initialSelectedBotId = null,
  openCreateNonce = 0,
  onConsumeCreateNonce,
  onUpsertBot,
  onDeleteBot,
  onDeleteLegacyAgent,
  onRunBot,
  onOpenBotChat,
  onOpenMesh,
  onClose,
}: UnifiedBotsViewProps) {
  const searchIme = useImeGuard();
  const [query, setQuery] = useState('');
  const [hostFilter, setHostFilter] = useState<string>('all');
  const [selectedBotId, setSelectedBotId] = useState<string | null>(initialSelectedBotId);
  const [modalOpen, setModalOpen] = useState(false);
  const [editingBot, setEditingBot] = useState<SharedBotRecord | null>(null);
  const [modalTemplateId, setModalTemplateId] = useState<BotTemplateId | null>(null);
  const [runningBotIds, setRunningBotIds] = useState<Record<string, boolean>>({});
  const [dismissedLegacyIds, setDismissedLegacyIds] = useState<Record<string, boolean>>({});

  useEffect(() => {
    if (initialSelectedBotId) {
      setSelectedBotId(initialSelectedBotId);
    }
  }, [initialSelectedBotId]);

  const hasSupervisorBot = useMemo(
    () => bots.some((b) => Boolean(b.isSupervisor)),
    [bots],
  );
  const hasSupervisorBotRef = useRef(hasSupervisorBot);
  hasSupervisorBotRef.current = hasSupervisorBot;
  const onConsumeCreateNonceRef = useRef(onConsumeCreateNonce);
  onConsumeCreateNonceRef.current = onConsumeCreateNonce;
  const lastConsumedCreateNonceRef = useRef<number>(0);

  useEffect(() => {
    if (openCreateNonce <= 0) {
      lastConsumedCreateNonceRef.current = 0;
      return;
    }
    if (openCreateNonce !== lastConsumedCreateNonceRef.current) {
      lastConsumedCreateNonceRef.current = openCreateNonce;
      setEditingBot(null);
      setModalTemplateId(hasSupervisorBotRef.current ? 'custom' : 'supervisor');
      setModalOpen(true);
      onConsumeCreateNonceRef.current?.();
    }
  }, [openCreateNonce]);

  const activeNodes = useMemo(
    () => (meshStatus?.nodes ?? []).filter((n) => !n.isRevoked),
    [meshStatus],
  );

  const defaultLocalHost = useMemo(
    () => activeNodes.find((n) => n.isSelf) ?? activeNodes[0] ?? null,
    [activeNodes],
  );

  const nodeMap = useMemo(() => {
    const map = new Map<string, MeshNodeRecord>();
    for (const node of activeNodes) map.set(node.nodeId, node);
    return map;
  }, [activeNodes]);

  const legacyByHandle = useMemo(() => {
    const map = new Map<string, GlobalAgent>();
    for (const ag of legacyAgents) {
      map.set(normalizeBotHandle(ag.handle).toLowerCase(), ag);
    }
    return map;
  }, [legacyAgents]);

  // Unified Bot roster: Bots IS Agents — merge SharedBotRecord + any unpromoted legacy GlobalAgent cleanly
  const unifiedBots = useMemo(() => {
    const seenHandles = new Set<string>();
    const list: SharedBotRecord[] = [];
    for (const b of bots) {
      seenHandles.add(normalizeBotHandle(b.handle).toLowerCase());
      list.push(b);
    }
    for (const ag of legacyAgents) {
      if (dismissedLegacyIds[ag.id]) continue;
      const key = normalizeBotHandle(ag.handle).toLowerCase();
      if (seenHandles.has(key)) continue;
      seenHandles.add(key);
      list.push(legacyAgentToBotRecord(ag, defaultLocalHost));
    }
    list.sort((a, b) => {
      const aSup = a.isSupervisor ? 1 : 0;
      const bSup = b.isSupervisor ? 1 : 0;
      return bSup - aSup;
    });
    return list;
  }, [bots, legacyAgents, dismissedLegacyIds, defaultLocalHost]);

  const onlineBotCount = useMemo(
    () =>
      unifiedBots.filter((b) => {
        const s = b.status.toLowerCase();
        return s === 'online' || s === 'running' || s === 'active';
      }).length,
    [unifiedBots],
  );

  const activeRunningCount = useMemo(
    () =>
      unifiedBots.filter(
        (b) =>
          Boolean(runningBotIds[b.id]) ||
          Boolean(externalRunningBotIds?.has(b.id)) ||
          b.status.toLowerCase() === 'running',
      ).length,
    [externalRunningBotIds, runningBotIds, unifiedBots],
  );

  // Host filter pills: all non-revoked mesh nodes + any host referenced by existing bots
  const hostFilterOptions = useMemo(() => {
    const map = new Map<string, string>();
    for (const node of activeNodes) {
      if (node.platform === 'mobile' || node.role.toLowerCase() === 'mobile') continue;
      map.set(node.nodeId, node.isSelf ? `本机 · ${shortNodeLabel(node.displayName)}` : shortNodeLabel(node.displayName));
    }
    for (const bot of unifiedBots) {
      if (bot.hostNodeId && !map.has(bot.hostNodeId)) {
        map.set(bot.hostNodeId, shortNodeLabel(bot.hostNodeName || bot.hostNodeId));
      }
    }
    return Array.from(map.entries()).map(([id, label]) => ({ id, label }));
  }, [activeNodes, unifiedBots]);

  const botPurposeLowerById = useMemo(() => {
    const map = new Map<string, string>();
    for (const b of unifiedBots) {
      map.set(b.id, extractBotPurpose(b.description).toLowerCase());
    }
    return map;
  }, [unifiedBots]);

  const filteredBots = useMemo(() => {
    const q = query.trim().toLowerCase();
    return unifiedBots.filter((b) => {
      if (hostFilter !== 'all' && b.hostNodeId !== hostFilter) return false;
      if (!q) return true;
      return (
        b.name.toLowerCase().includes(q) ||
        b.handle.toLowerCase().includes(q) ||
        b.hostNodeName.toLowerCase().includes(q) ||
        (botPurposeLowerById.get(b.id) ?? '').includes(q) ||
        (b.lastSummary ?? '').toLowerCase().includes(q)
      );
    });
  }, [unifiedBots, botPurposeLowerById, hostFilter, query]);

  // Keep selectedBotId synced to an existing item
  useEffect(() => {
    if (filteredBots.length === 0) {
      if (unifiedBots.length === 0) setSelectedBotId(null);
      return;
    }
    if (!selectedBotId || !filteredBots.some((b) => b.id === selectedBotId)) {
      setSelectedBotId(filteredBots[0].id);
    }
  }, [filteredBots, unifiedBots.length, selectedBotId]);

  const selectedBot = useMemo(
    () => unifiedBots.find((b) => b.id === selectedBotId) ?? filteredBots[0] ?? null,
    [unifiedBots, filteredBots, selectedBotId],
  );

  const selectedLegacyAgent = useMemo(() => {
    if (!selectedBot) return null;
    return legacyByHandle.get(normalizeBotHandle(selectedBot.handle).toLowerCase()) ?? null;
  }, [selectedBot, legacyByHandle]);

  const openCreateModal = (templateId?: BotTemplateId) => {
    setEditingBot(null);
    setModalTemplateId(templateId ?? (hasSupervisorBot ? 'custom' : 'supervisor'));
    setModalOpen(true);
  };

  const openEditModal = (bot: SharedBotRecord) => {
    setEditingBot(bot);
    setModalTemplateId(null);
    setModalOpen(true);
  };

  const handleUpsert = async (req: UpsertSharedBotRequest): Promise<SharedBotRecord> => {
    // If editing an unpromoted legacy agent (not yet present in `bots`), submit as a new SharedBotRecord so backend persists it cleanly
    const isLegacyOnly = Boolean(
      req.id &&
        !bots.some((b) => b.id === req.id) &&
        legacyAgents.some((a) => a.id === req.id),
    );
    const saved = await onUpsertBot(isLegacyOnly ? { ...req, id: null } : req);
    setSelectedBotId(saved.id);
    return saved;
  };

  const handleDelete = async (botId: string) => {
    const isPersistedBot = bots.some((b) => b.id === botId);
    const matchingBot = unifiedBots.find((b) => b.id === botId);
    const matchingLegacy = matchingBot
      ? legacyByHandle.get(normalizeBotHandle(matchingBot.handle).toLowerCase()) ??
        legacyAgents.find((a) => a.id === botId)
      : legacyAgents.find((a) => a.id === botId);

    if (isPersistedBot) {
      await onDeleteBot(botId);
    }
    if (matchingLegacy) {
      if (onDeleteLegacyAgent) {
        await onDeleteLegacyAgent(matchingLegacy.id);
      } else {
        setDismissedLegacyIds((prev) => ({ ...prev, [matchingLegacy.id]: true }));
      }
    }
    if (selectedBotId === botId) {
      setSelectedBotId(null);
    }
  };

  const handleRunBot = async (bot: SharedBotRecord) => {
    if (runningBotIds[bot.id]) return;
    setRunningBotIds((prev) => ({ ...prev, [bot.id]: true }));
    try {
      if (onRunBot) {
        await onRunBot(bot);
      } else {
        const cfg = parseBotOrcaConfig(bot, selectedLegacyAgent ?? undefined);
        const nowLabel = new Date().toLocaleTimeString('zh-CN', {
          hour: '2-digit',
          minute: '2-digit',
          hour12: false,
        });
        await handleUpsert(
          buildUpsertRequestFromBot(bot, cfg, {
            status: 'online',
            lastRunAt: `刚刚 ${nowLabel}`,
            lastSummary: `已在「${bot.hostNodeName}」手动触发执行，已就绪待查看 Home Chat。`,
          }),
        );
      }
    } finally {
      setRunningBotIds((prev) => {
        const next = { ...prev };
        delete next[bot.id];
        return next;
      });
    }
  };

  return (
    <section className="main-panel bots-orca-shell" aria-label="Bots 与智能体">
      <div className="bots-orca-body">
        {/* Left Master Rail (280px) */}
        <aside className="bots-rail" aria-label="Bot 列表">
          <div className="bots-rail-head">
            <div className="bots-rail-title-wrap">
              <h1 className="bots-rail-title">Bots</h1>
              {activeRunningCount > 0 ? (
                <span className="bots-working-badge">
                  <LoaderCircle size={10} strokeWidth={2} className="run-icon" />
                  <span>{activeRunningCount} 工作中</span>
                </span>
              ) : (
                <span className="bots-rail-count mono">
                  {onlineBotCount > 0
                    ? `${onlineBotCount} 在线 / ${unifiedBots.length}`
                    : `${unifiedBots.length}`}
                </span>
              )}
            </div>

            <button
              type="button"
              className="btn primary xs"
              onClick={() => openCreateModal()}
            >
              <Plus size={13} strokeWidth={1.7} />
              <span>新建 Bot</span>
            </button>
          </div>

          <div className="bots-rail-controls">
            <div className="bots-search-box">
              <Search size={13} strokeWidth={1.6} color="var(--ink-muted)" />
              <input
                type="text"
                value={query}
                {...searchIme.compositionProps}
                onKeyDown={searchIme.handleImeKeyDown}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="搜索 Bot、@handle 或机器…"
                aria-label="搜索 Bot"
              />
              {query && (
                <button
                  type="button"
                  className="icon-btn xs"
                  aria-label="清空搜索"
                  onClick={() => setQuery('')}
                >
                  <X size={11} strokeWidth={1.6} />
                </button>
              )}
            </div>

            {hostFilterOptions.length > 0 && (
              <div className="bots-host-filter-row" role="tablist" aria-label="按部署机器筛选">
                <button
                  type="button"
                  role="tab"
                  aria-selected={hostFilter === 'all'}
                  className={`bots-filter-pill ${hostFilter === 'all' ? 'on' : ''}`}
                  onClick={() => setHostFilter('all')}
                >
                  全部机器
                </button>
                {hostFilterOptions.map((opt) => (
                  <button
                    key={opt.id}
                    type="button"
                    role="tab"
                    aria-selected={hostFilter === opt.id}
                    className={`bots-filter-pill ${hostFilter === opt.id ? 'on' : ''}`}
                    onClick={() => setHostFilter(opt.id)}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
            )}
          </div>

          <div className="bots-rail-list" role="listbox" aria-label="已配置的 Bot">
            {loading && unifiedBots.length === 0 ? (
              <div className="bots-rail-empty">
                <LoaderCircle size={16} strokeWidth={1.6} className="run-icon" />
                <span>正在同步网格中的 Bots…</span>
              </div>
            ) : filteredBots.length === 0 ? (
              <KeelEmptyState
                compact
                icon={<BotMessageSquare size={18} strokeWidth={1.65} />}
                title={unifiedBots.length === 0 ? '还没有任何 Bot' : '没有匹配的 Bot'}
                description={
                  unifiedBots.length === 0
                    ? '按需创建专职或主管 Bot。'
                    : '调整关键词或机器筛选条件。'
                }
                actions={
                  unifiedBots.length > 0
                    ? [
                        {
                          id: 'clear-bots-filter',
                          label: '清除筛选',
                          icon: <X size={13} strokeWidth={1.7} />,
                          onClick: () => {
                            setQuery('');
                            setHostFilter('all');
                          },
                        },
                      ]
                    : undefined
                }
              />
            ) : (
              filteredBots.map((bot) => {
                const selected = selectedBot?.id === bot.id;
                const hostNode = nodeMap.get(bot.hostNodeId);
                const legacyMatch = legacyByHandle.get(normalizeBotHandle(bot.handle).toLowerCase());
                const cfg = parseBotOrcaConfig(bot, legacyMatch);
                const isBotRunning =
                  Boolean(runningBotIds[bot.id]) ||
                  Boolean(externalRunningBotIds?.has(bot.id)) ||
                  bot.status.toLowerCase() === 'running';
                const tone = railStatusTone(isBotRunning ? 'running' : bot.status);
                const entitySeed = bot.id || bot.name;
                const engineLabel = ENGINE_META[bot.engine]?.name ?? String(bot.engine);
                const hostShort = hostNode?.isSelf
                  ? `本机 · ${shortNodeLabel(hostNode.displayName)}`
                  : shortNodeLabel(bot.hostNodeName || hostNode?.displayName || '本机');

                return (
                  <button
                    key={bot.id}
                    type="button"
                    role="option"
                    aria-selected={selected}
                    className={`bots-rail-item ${selected ? 'selected' : ''} ${
                      isBotRunning ? 'running' : ''
                    }`}
                    onClick={() => setSelectedBotId(bot.id)}
                  >
                    <span
                      className={`bots-rail-logo ${isBotRunning ? 'running' : ''}`}
                      title={`${bot.name} (${bot.handle})`}
                    >
                      <EntityMonogram
                        seed={entitySeed}
                        label={bot.handle || bot.name}
                        isSupervisor={Boolean(bot.isSupervisor)}
                        size={28}
                        title={`${bot.name} (${bot.handle})`}
                      />
                    </span>

                    <div className="bots-rail-item-body">
                      <div className="bots-rail-item-top">
                        <span className="bots-rail-item-name">{bot.name}</span>
                        {bot.isSupervisor && (
                          <span className="bots-supervisor-badge compact" title="默认主管 Bot">
                            <Compass size={10} strokeWidth={1.8} />
                            <span>主管</span>
                          </span>
                        )}
                        {isBotRunning ? (
                          <span className="bots-working-badge">
                            <LoaderCircle size={10} strokeWidth={2} className="run-icon" />
                            <span>工作中</span>
                          </span>
                        ) : (
                          <span className={`bots-dot ${tone}`} aria-hidden="true" />
                        )}
                      </div>

                      <span className="bots-rail-item-handle mono">{bot.handle}</span>

                      <div className="bots-rail-item-foot">
                        <span className="bots-rail-host-pill" title={`部署机器：${bot.hostNodeName}`}>
                          {isServerHostNode(hostNode) ? (
                            <Server size={10} strokeWidth={1.7} />
                          ) : (
                            <Laptop size={10} strokeWidth={1.7} />
                          )}
                          <span>{hostShort}</span>
                        </span>

                        <span className="bots-rail-indicators">
                          <span className="bots-engine-mini-tag" title={`驱动引擎：${engineLabel}`}>
                            <EngineLogo engine={bot.engine} size={10} />
                          </span>
                          {cfg.triggerKind === 'schedule' && (
                            <span title={`定时计划：${formatBotTriggerSummary(cfg, bot.scheduleCron)}`}>
                              <Clock size={11} strokeWidth={1.6} />
                            </span>
                          )}
                          {cfg.triggerKind === 'event' && (
                            <span title={`事件触发：${formatBotTriggerSummary(cfg, bot.scheduleCron)}`}>
                              <Zap size={11} strokeWidth={1.6} />
                            </span>
                          )}
                          {cfg.memoryEnabled && cfg.memoryScope !== 'off' && (
                            <span title="已启用专属 MEMORY.md">
                              <Brain size={11} strokeWidth={1.6} />
                            </span>
                          )}
                        </span>
                      </div>
                    </div>
                  </button>
                );
              })
            )}
          </div>

          <div className="bots-rail-foot">
            <span className="bots-rail-foot-note">
              {activeNodes.length > 0
                ? `${activeNodes.filter((n) => n.online).length}/${activeNodes.length} 台节点在线`
                : '本机模式'}
            </span>
            {onOpenMesh && (
              <button type="button" className="link-btn" onClick={onOpenMesh}>
                <Globe size={11} strokeWidth={1.6} /> Keel Connect
              </button>
            )}
          </div>
        </aside>

        {/* Right Detail Pane */}
        {selectedBot ? (
          <BotDetailPane
            bot={selectedBot}
            allBots={bots}
            legacyAgent={selectedLegacyAgent}
            meshStatus={meshStatus}
            nodes={activeNodes}
            engines={engines}
            repos={repos}
            threads={threads}
            running={
              Boolean(runningBotIds[selectedBot.id]) ||
              Boolean(externalRunningBotIds?.has(selectedBot.id))
            }
            runningThreadIds={runningThreadIds}
            onUpsertBot={handleUpsert}
            onDeleteBot={handleDelete}
            onRunBot={handleRunBot}
            onOpenBotChat={onOpenBotChat}
            onEditBot={openEditModal}
            onOpenMesh={onOpenMesh}
            onClose={onClose}
          />
        ) : (
          <div className="bots-detail">
            <div className="bots-detail-head compact">
              <div className="bots-detail-head-row">
                <div className="bots-detail-title-col">
                  <h2 className="bots-detail-name">开始创建你的第一个 Bot</h2>
                </div>
                <div className="bots-detail-actions">
                  <button
                    type="button"
                    className="icon-btn sm action-icon"
                    title="返回对话"
                    aria-label="返回对话"
                    onClick={onClose}
                  >
                    <X size={15} strokeWidth={1.6} />
                  </button>
                </div>
              </div>
            </div>

            <div className="bots-detail-empty">
              <KeelEmptyState
                icon={<BotMessageSquare size={18} strokeWidth={1.65} />}
                title="还没有创建 Bot"
                description="Bot 不会默认创建，你可以按需新建专属助手，配置人设、记忆、AI 供应商与定时任务并 1 对 1 独立对话。"
                actions={[
                  {
                    id: 'create-new-bot',
                    label: '新建 Bot',
                    description: '从零配置专属助手',
                    icon: <Plus size={14} strokeWidth={1.75} />,
                    primary: true,
                    onClick: () => openCreateModal(),
                  },
                  ...BOT_TEMPLATES.slice(0, 3).map((tpl) => ({
                    id: `tpl-${tpl.id}`,
                    label: `${tpl.label}模板`,
                    description: tpl.defaultHandle,
                    icon: <Plus size={14} strokeWidth={1.65} />,
                    onClick: () => openCreateModal(tpl.id),
                  })),
                ]}
              />
            </div>
          </div>
        )}
      </div>

      <BotCreateModal
        open={modalOpen}
        editingBot={editingBot}
        editingLegacyAgent={
          editingBot
            ? legacyByHandle.get(normalizeBotHandle(editingBot.handle).toLowerCase()) ?? null
            : null
        }
        initialTemplateId={modalTemplateId}
        nodes={activeNodes}
        engines={engines}
        repos={repos}
        onClose={() => {
          setModalOpen(false);
          setEditingBot(null);
        }}
        onSubmit={handleUpsert}
      />
    </section>
  );
}

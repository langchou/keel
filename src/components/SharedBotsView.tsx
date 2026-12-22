import React, { useMemo, useState } from 'react';
import {
  BotMessageSquare,
  Check,
  Clock,
  Laptop,
  LoaderCircle,
  MessageSquare,
  Pencil,
  Play,
  Plus,
  Search,
  Server,
  Trash,
  X,
} from 'kubai-icons-react/line';
import {
  extractBotPurpose,
  mergeSharedBotQuickEditDescription,
} from '../data/botTemplates';
import { useImeGuard } from '../lib/ime';
import { isNativeMascotBot } from '../lib/mascotIpc';
import type {
  EngineId,
  EngineInfo,
  MeshNodeRecord,
  SharedBotRecord,
  SharedBotRunResult,
  UpsertSharedBotRequest,
} from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { summarizeNotificationText } from '../lib/notificationPreview';
import { KeelDinoAvatar, describeDinoTraits } from './KeelDinoAvatar';
import { KeelMascotSvg } from './KeelMascotPet';
import { ENGINE_META, ENGINE_ORDER, EngineLogo, ModelLogo } from './VendorLogo';

export interface SharedBotsViewProps {
  bots: SharedBotRecord[];
  nodes: MeshNodeRecord[];
  engines: EngineInfo[];
  loading?: boolean;
  onBackToChat: () => void;
  onOpenBotChat: (bot: SharedBotRecord) => void;
  onRunBot: (bot: SharedBotRecord) => Promise<SharedBotRunResult | null>;
  onUpsertBot: (req: UpsertSharedBotRequest) => Promise<SharedBotRecord>;
  onDeleteBot: (botId: string) => Promise<void>;
  onOpenMesh: () => void;
}

const SCHEDULE_PRESETS: ReadonlyArray<{ label: string; cron: string }> = [
  { label: '按需触发', cron: '' },
  { label: '每 15 分钟', cron: '*/15 * * * *' },
  { label: '每小时', cron: '0 * * * *' },
  { label: '每日 02:00', cron: '0 2 * * *' },
];

function formatScheduleLabel(cron: string | null): string {
  const clean = cron?.trim();
  if (!clean) return '按需触发';
  if (clean === '*/15 * * * *') return '每 15 分钟';
  if (clean === '0 * * * *') return '每小时';
  if (clean === '0 2 * * *') return '每日 02:00';
  return clean;
}

function statusMeta(status: string): { label: string; tone: 'ok' | 'accent' | 'warn' | 'muted' } {
  const s = status.toLowerCase();
  if (s === 'running') return { label: '运行中', tone: 'accent' };
  if (s === 'online' || s === 'active') return { label: '在线', tone: 'ok' };
  if (s === 'paused') return { label: '已暂停', tone: 'warn' };
  if (s === 'offline') return { label: '离线', tone: 'muted' };
  return { label: '待命', tone: 'muted' };
}

function isServerLikeNode(node?: MeshNodeRecord | null): boolean {
  if (!node) return false;
  const role = node.role.toLowerCase();
  return role.includes('super') || role.includes('runner') || node.platform === 'server';
}

export function SharedBotsView({
  bots,
  nodes,
  engines,
  loading = false,
  onBackToChat,
  onOpenBotChat,
  onRunBot,
  onUpsertBot,
  onDeleteBot,
  onOpenMesh,
}: SharedBotsViewProps) {
  const formIme = useImeGuard();
  const searchIme = useImeGuard();

  const [query, setQuery] = useState('');
  const [nodeFilter, setNodeFilter] = useState<string>('all');
  const [creatorOpen, setCreatorOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [runningBotIds, setRunningBotIds] = useState<ReadonlySet<string>>(() => new Set());

  const activeNodes = useMemo(
    () => nodes.filter((n) => !n.isRevoked),
    [nodes],
  );

  const defaultHostNode = useMemo(
    () =>
      activeNodes.find((n) => n.role.toLowerCase().includes('super') && n.online) ??
      activeNodes.find((n) => n.isSelf) ??
      activeNodes[0] ??
      null,
    [activeNodes],
  );

  const [nameDraft, setNameDraft] = useState('');
  const [handleDraft, setHandleDraft] = useState('');
  const [hostNodeIdDraft, setHostNodeIdDraft] = useState('');
  const [engineDraft, setEngineDraft] = useState<EngineId>('AGY');
  const [modelDraft, setModelDraft] = useState('');
  const [scheduleDraft, setScheduleDraft] = useState('');
  const [scopeDraft, setScopeDraft] = useState('');
  const [descDraft, setDescDraft] = useState('');

  const availableEngineIds = useMemo<EngineId[]>(() => {
    const ids = engines.map((e) => e.id);
    return ids.length > 0 ? ids : ENGINE_ORDER;
  }, [engines]);

  const onlineBotCount = useMemo(
    () =>
      bots.filter((b) => {
        const s = b.status.toLowerCase();
        return s === 'online' || s === 'running' || s === 'active';
      }).length,
    [bots],
  );

  const nodeMap = useMemo(() => {
    const map = new Map<string, MeshNodeRecord>();
    for (const n of nodes) map.set(n.nodeId, n);
    return map;
  }, [nodes]);

  const filterHostOptions = useMemo(() => {
    const seen = new Map<string, string>();
    for (const b of bots) {
      if (b.hostNodeId && !seen.has(b.hostNodeId)) {
        seen.set(b.hostNodeId, b.hostNodeName || nodeMap.get(b.hostNodeId)?.displayName || b.hostNodeId);
      }
    }
    return Array.from(seen.entries()).map(([id, label]) => ({ id, label }));
  }, [bots, nodeMap]);

  const botPurposeLowerById = useMemo(() => {
    const map = new Map<string, string>();
    for (const b of bots) {
      map.set(b.id, extractBotPurpose(b.description).toLowerCase());
    }
    return map;
  }, [bots]);

  const filteredBots = useMemo(() => {
    const q = query.trim().toLowerCase();
    return bots
      .filter((b) => {
        if (nodeFilter !== 'all' && b.hostNodeId !== nodeFilter) return false;
        if (!q) return true;
        return (
          b.name.toLowerCase().includes(q) ||
          b.handle.toLowerCase().includes(q) ||
          b.hostNodeName.toLowerCase().includes(q) ||
          (botPurposeLowerById.get(b.id) ?? '').includes(q) ||
          (b.lastSummary ?? '').toLowerCase().includes(q)
        );
      })
      .sort((a, b) => Number(isNativeMascotBot(b)) - Number(isNativeMascotBot(a)));
  }, [bots, botPurposeLowerById, nodeFilter, query]);

  const openCreatorForNew = () => {
    setEditingId(null);
    setNameDraft('');
    setHandleDraft('');
    setHostNodeIdDraft(defaultHostNode?.nodeId ?? '');
    setEngineDraft('AGY');
    setModelDraft('');
    setScheduleDraft('');
    setScopeDraft('网格共享对话 · 变更需人工审批');
    setDescDraft('');
    setCreatorOpen(true);
  };

  const openCreatorForEdit = (bot: SharedBotRecord) => {
    setEditingId(bot.id);
    setNameDraft(bot.name);
    setHandleDraft(bot.handle.replace(/^@/, ''));
    setHostNodeIdDraft(bot.hostNodeId || defaultHostNode?.nodeId || '');
    setEngineDraft(bot.engine);
    setModelDraft(bot.modelId ?? '');
    setScheduleDraft(bot.scheduleCron ?? '');
    setScopeDraft(bot.scopeSummary);
    setDescDraft(extractBotPurpose(bot.description));
    setCreatorOpen(true);
  };

  const handleSubmitBot = async (e: React.FormEvent) => {
    e.preventDefault();
    if (formIme.isComposingOrRecent()) return;
    const cleanName = nameDraft.trim();
    const rawHandle = handleDraft.trim().replace(/^@+/, '');
    if (!cleanName || !rawHandle || saving) return;

    const pickedNode =
      activeNodes.find((n) => n.nodeId === hostNodeIdDraft) ?? defaultHostNode;

    const editingTarget = editingId ? bots.find((b) => b.id === editingId) ?? null : null;
    const nextScheduleCron = scheduleDraft.trim();
    const nextDescription = mergeSharedBotQuickEditDescription(
      editingTarget,
      descDraft,
      nextScheduleCron,
    );

    setSaving(true);
    try {
      await onUpsertBot({
        id: editingId,
        name: cleanName,
        handle: `@${rawHandle}`,
        description: nextDescription,
        hostNodeId: pickedNode?.nodeId ?? 'local',
        hostNodeName: pickedNode?.displayName ?? '本机',
        engine: engineDraft,
        modelId: modelDraft.trim() || null,
        scheduleCron: nextScheduleCron || null,
        status: editingId ? undefined : 'online',
        scopeSummary: scopeDraft.trim() || '网格共享对话 · 变更需人工审批',
      });
      setCreatorOpen(false);
      setEditingId(null);
    } finally {
      setSaving(false);
    }
  };

  const handleConfirmDelete = async (botId: string) => {
    setDeletingId(botId);
    try {
      await onDeleteBot(botId);
      setConfirmDeleteId(null);
    } finally {
      setDeletingId(null);
    }
  };

  const handleRunBotNow = async (bot: SharedBotRecord) => {
    if (runningBotIds.has(bot.id)) return;
    setRunningBotIds((prev) => {
      const next = new Set(prev);
      next.add(bot.id);
      return next;
    });
    try {
      await onRunBot(bot);
    } finally {
      setRunningBotIds((prev) => {
        const next = new Set(prev);
        next.delete(bot.id);
        return next;
      });
    }
  };

  return (
    <section className="main-panel" aria-label="全网共享 BOT">
      <header className="panel-head">
        <div className="panel-head-left">
          <BotMessageSquare size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
          <h1 className="panel-title">共享 BOTs</h1>
          <span className="mesh-count-meta mono">
            {onlineBotCount > 0 ? `${onlineBotCount} 在线 · 共 ${bots.length}` : `${bots.length}`}
          </span>
        </div>
        <div className="panel-head-right">
          <button
            type="button"
            className="btn primary sm"
            onClick={() => {
              if (creatorOpen && !editingId) setCreatorOpen(false);
              else openCreatorForNew();
            }}
          >
            <Plus size={14} strokeWidth={1.7} trigger="none" />
            <span>新建共享 BOT</span>
          </button>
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

      <div className="studio-scroll">
        <div className="studio-inner mesh-page-inner">
          <p className="mesh-lead-copy">
            共享 BOT 运行在个人网格中的任意节点（如常驻 Linux 服务器或开发工作站），跨所有设备统一接续对话与定时巡检，不再绑定单台笔记本。
          </p>

          {/* Clean Inline Creator / Editor (No intrusive modal) */}
          <CollapseRegion open={creatorOpen}>
            <form className="mesh-surface bot-editor-form" onSubmit={(e) => void handleSubmitBot(e)}>
              <div className="mesh-section-bar">
                <h2 className="mesh-section-title">
                  {editingId ? '编辑共享 BOT' : '新建共享 BOT'}
                </h2>
                <button
                  type="button"
                  className="icon-btn xs"
                  aria-label="收起表单"
                  onClick={() => {
                    setCreatorOpen(false);
                    setEditingId(null);
                  }}
                >
                  <X size={13} strokeWidth={1.6} trigger="none" />
                </button>
              </div>

              <div className="bot-form-grid">
                <label className="mesh-field">
                  <span>名称</span>
                  <input
                    type="text"
                    className="field-input"
                    value={nameDraft}
                    {...formIme.compositionProps}
                    onKeyDown={formIme.handleImeKeyDown}
                    onChange={(e) => setNameDraft(e.target.value)}
                    placeholder="例如：线上巡检官"
                    required
                  />
                </label>

                <label className="mesh-field">
                  <span>调用标识 (@handle)</span>
                  <input
                    type="text"
                    className="field-input mono"
                    value={handleDraft}
                    {...formIme.compositionProps}
                    onKeyDown={formIme.handleImeKeyDown}
                    onChange={(e) => setHandleDraft(e.target.value.replace(/\s+/g, '-'))}
                    placeholder="ops-watcher"
                    required
                  />
                </label>

                <label className="mesh-field">
                  <span>目标执行节点</span>
                  <select
                    className="field-input"
                    value={hostNodeIdDraft}
                    onChange={(e) => setHostNodeIdDraft(e.target.value)}
                  >
                    {activeNodes.length === 0 ? (
                      <option value="local">本机</option>
                    ) : (
                      activeNodes.map((n) => (
                        <option key={n.nodeId} value={n.nodeId}>
                          {n.displayName} ({n.os} · {n.online ? '在线' : '离线'})
                        </option>
                      ))
                    )}
                  </select>
                </label>

                <label className="mesh-field">
                  <span>指定模型（可选）</span>
                  <input
                    type="text"
                    className="field-input mono"
                    value={modelDraft}
                    {...formIme.compositionProps}
                    onKeyDown={formIme.handleImeKeyDown}
                    onChange={(e) => setModelDraft(e.target.value)}
                    placeholder="留空沿用节点默认模型"
                  />
                </label>
              </div>

              <div className="mesh-field">
                <span>AI 引擎</span>
                <div className="bot-engine-picker" role="radiogroup" aria-label="选择 AI 引擎">
                  {availableEngineIds.map((eid) => {
                    const meta = ENGINE_META[eid];
                    if (!meta) return null;
                    const active = engineDraft === eid;
                    return (
                      <button
                        key={eid}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        className={`bot-engine-opt ${active ? 'active' : ''}`}
                        onClick={() => setEngineDraft(eid)}
                      >
                        <EngineLogo engine={eid} size={14} />
                        <span>{meta.name}</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="bot-form-grid">
                <div className="mesh-field">
                  <span>触发与定时计划 (Cron)</span>
                  <div className="bot-schedule-row">
                    <input
                      type="text"
                      className="field-input mono"
                      value={scheduleDraft}
                      {...formIme.compositionProps}
                      onKeyDown={formIme.handleImeKeyDown}
                      onChange={(e) => setScheduleDraft(e.target.value)}
                      placeholder="留空表示按需触发，如 */15 * * * *"
                    />
                  </div>
                  <div className="bot-preset-chips">
                    {SCHEDULE_PRESETS.map((p) => (
                      <button
                        key={p.label}
                        type="button"
                        className={`mesh-chip ${scheduleDraft.trim() === p.cron ? 'on' : ''}`}
                        onClick={() => setScheduleDraft(p.cron)}
                      >
                        {p.label}
                      </button>
                    ))}
                  </div>
                </div>

                <label className="mesh-field">
                  <span>权限边界说明</span>
                  <input
                    type="text"
                    className="field-input"
                    value={scopeDraft}
                    {...formIme.compositionProps}
                    onKeyDown={formIme.handleImeKeyDown}
                    onChange={(e) => setScopeDraft(e.target.value)}
                    placeholder="例如：只读巡检 · 高危操作需人类审批"
                  />
                </label>
              </div>

              <label className="mesh-field">
                <span>职责与提示词简述</span>
                <input
                  type="text"
                  className="field-input"
                  value={descDraft}
                  {...formIme.compositionProps}
                  onKeyDown={formIme.handleImeKeyDown}
                  onChange={(e) => setDescDraft(e.target.value)}
                  placeholder="简要描述这个共享 BOT 负责的自动化或协调试任务"
                />
              </label>

              <div className="bot-form-foot">
                <span className="mesh-muted-note">
                  将在「{activeNodes.find((n) => n.nodeId === hostNodeIdDraft)?.displayName ?? defaultHostNode?.displayName ?? '本机'}」上注册并同步至网格所有设备
                </span>
                <div className="bot-form-actions">
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => {
                      setCreatorOpen(false);
                      setEditingId(null);
                    }}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    className="btn primary sm"
                    disabled={saving || !nameDraft.trim() || !handleDraft.trim()}
                  >
                    {saving ? (
                      <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                    ) : (
                      <Check size={13} strokeWidth={1.7} trigger="none" />
                    )}
                    <span>{saving ? '保存中…' : editingId ? '保存修改' : '创建 BOT'}</span>
                  </button>
                </div>
              </div>
            </form>
          </CollapseRegion>

          {/* Quiet Filter Toolbar */}
          {bots.length > 0 && (
            <div className="mesh-toolbar">
              <div className="studio-search">
                <Search size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                <input
                  type="text"
                  value={query}
                  {...searchIme.compositionProps}
                  onKeyDown={searchIme.handleImeKeyDown}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder="搜索 BOT 名称、@handle 或执行节点…"
                  aria-label="搜索共享 BOT"
                />
              </div>

              {filterHostOptions.length > 1 && (
                <div className="mesh-filter-pills" role="tablist" aria-label="按节点筛选">
                  <button
                    type="button"
                    role="tab"
                    aria-selected={nodeFilter === 'all'}
                    className={`mesh-chip ${nodeFilter === 'all' ? 'on' : ''}`}
                    onClick={() => setNodeFilter('all')}
                  >
                    全部节点
                  </button>
                  {filterHostOptions.map((opt) => (
                    <button
                      key={opt.id}
                      type="button"
                      role="tab"
                      aria-selected={nodeFilter === opt.id}
                      className={`mesh-chip ${nodeFilter === opt.id ? 'on' : ''}`}
                      onClick={() => setNodeFilter(opt.id)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}

          {/* Structured Row List (Calm hairline rows, zero heavy boxed cards) */}
          {loading && bots.length === 0 ? (
            <div className="mesh-empty-surface">
              <LoaderCircle size={18} strokeWidth={1.6} className="run-icon" trigger="none" />
              <span>正在同步网格共享 BOT…</span>
            </div>
          ) : bots.length === 0 ? (
            <div className="mesh-empty-surface">
              <BotMessageSquare size={22} strokeWidth={1.5} color="var(--ink-muted)" trigger="none" />
              <div className="mesh-empty-title">还没有全网共享 BOT</div>
              <p className="mesh-empty-sub">
                把常驻巡检、构建或审计助手挂载到任意网格节点，在 Mac、Windows 或手机上随时打开对话。
              </p>
              <div className="mesh-empty-actions">
                <button type="button" className="btn primary sm" onClick={openCreatorForNew}>
                  <Plus size={14} strokeWidth={1.7} trigger="none" />
                  <span>新建共享 BOT</span>
                </button>
                <button type="button" className="btn secondary sm" onClick={onOpenMesh}>
                  查看设备网格
                </button>
              </div>
            </div>
          ) : filteredBots.length === 0 ? (
            <div className="mesh-empty-surface">
              <div className="mesh-empty-title">没有匹配的共享 BOT</div>
              <button
                type="button"
                className="btn ghost sm"
                onClick={() => {
                  setQuery('');
                  setNodeFilter('all');
                }}
              >
                清除筛选条件
              </button>
            </div>
          ) : (
            <div className="mesh-surface mesh-row-list" role="list" aria-label="共享 BOT 列表">
              {filteredBots.map((bot) => {
                const nativeBot = isNativeMascotBot(bot);
                const hostNode = nodeMap.get(bot.hostNodeId);
                const engMeta = ENGINE_META[bot.engine] ?? ENGINE_META.AGY;
                const isRunningNow = runningBotIds.has(bot.id);
                const isBotWorking = isRunningNow || bot.status.toLowerCase() === 'running';
                const dinoSeed = bot.id || bot.name;
                const dinoState = isBotWorking
                  ? 'working'
                  : bot.status.toLowerCase() === 'paused'
                    ? 'waiting'
                    : 'idle';
                const dinoTraits = nativeBot ? null : describeDinoTraits(dinoSeed);
                const st = isRunningNow ? { label: '运行中', tone: 'accent' as const } : statusMeta(bot.status);
                const isConfirmingDel = confirmDeleteId === bot.id;
                const isDeleting = deletingId === bot.id;

                return (
                  <div className={`bot-row ${isRunningNow ? 'is-running' : ''}`} key={bot.id} role="listitem">
                    <div className="bot-row-leading">
                      <span
                        className={`agent-plate ${nativeBot ? 'km-native-plate' : 'kda-bot-plate'}`}
                        title={nativeBot ? 'Keel 原生伴随伙伴' : `${bot.name} · ${dinoTraits?.summary ?? engMeta.name}`}
                      >
                        {nativeBot ? (
                          <KeelMascotSvg size={18} />
                        ) : (
                          <KeelDinoAvatar
                            seed={dinoSeed}
                            size={22}
                            state={dinoState}
                            title={`${bot.name} · ${dinoTraits?.summary ?? engMeta.name}`}
                          />
                        )}
                      </span>
                    </div>

                    <div className="bot-row-body">
                      <div className="bot-row-top">
                        <span className="bot-row-name">{bot.name}</span>
                        {nativeBot && <span className="km-native-badge">原生</span>}
                        <span className="bot-row-handle mono">{bot.handle}</span>
                        <span className={`mesh-status-label ${st.tone}`}>
                          {isRunningNow ? (
                            <LoaderCircle
                              size={11}
                              strokeWidth={1.8}
                              className="run-icon"
                              trigger="none"
                            />
                          ) : (
                            <span className={`mesh-dot ${st.tone}`} aria-hidden="true" />
                          )}
                          <span>{st.label}</span>
                        </span>
                        <span className="bot-schedule-pill mono" title={bot.scheduleCron || '按需触发'}>
                          <Clock size={11} strokeWidth={1.6} trigger="none" />
                          <span>{formatScheduleLabel(bot.scheduleCron)}</span>
                        </span>
                      </div>

                      <div className="bot-row-meta">
                        <span className="bot-host-chip" title={`执行节点：${bot.hostNodeName}`}>
                          {isServerLikeNode(hostNode) ? (
                            <Server size={12} strokeWidth={1.6} trigger="none" />
                          ) : (
                            <Laptop size={12} strokeWidth={1.6} trigger="none" />
                          )}
                          <span>{bot.hostNodeName}</span>
                        </span>
                        <span className="bot-meta-sep" aria-hidden="true">·</span>
                        <span className="bot-engine-chip">
                          {bot.modelId ? (
                            <ModelLogo modelId={bot.modelId} engine={bot.engine} size={12} />
                          ) : (
                            <EngineLogo engine={bot.engine} size={11} />
                          )}
                          <span>{engMeta.name}</span>
                          {bot.modelId && <span className="mono">{bot.modelId}</span>}
                        </span>
                        {bot.scopeSummary && (
                          <>
                            <span className="bot-meta-sep" aria-hidden="true">·</span>
                            <span className="bot-scope-text">{bot.scopeSummary}</span>
                          </>
                        )}
                      </div>

                      {(bot.lastSummary || isRunningNow) && (
                        <div className="bot-last-run">
                          <span className="bot-last-summary">
                            {isRunningNow
                              ? `正在 ${bot.hostNodeName} 上触发执行并收集运行摘要…`
                              : summarizeNotificationText(bot.lastSummary, { maxChars: 110 })}
                          </span>
                          {(isRunningNow || bot.lastRunAt) && (
                            <span className="bot-last-time mono">
                              {isRunningNow ? '执行中' : bot.lastRunAt}
                            </span>
                          )}
                        </div>
                      )}
                    </div>

                    <div className="bot-row-actions">
                      <button
                        type="button"
                        className="btn secondary sm"
                        disabled={isRunningNow}
                        onClick={() => void handleRunBotNow(bot)}
                      >
                        {isRunningNow ? (
                          <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" trigger="none" />
                        ) : (
                          <Play size={13} strokeWidth={1.6} trigger="none" />
                        )}
                        <span>{isRunningNow ? '运行中…' : '立即运行'}</span>
                      </button>
                      <button
                        type="button"
                        className="btn ghost sm"
                        onClick={() => onOpenBotChat(bot)}
                      >
                        <MessageSquare size={13} strokeWidth={1.6} trigger="none" />
                        <span>打开对话</span>
                      </button>
                      <button
                        type="button"
                        className="icon-btn sm"
                        title={`编辑 ${bot.name}`}
                        aria-label={`编辑 ${bot.name}`}
                        onClick={() => openCreatorForEdit(bot)}
                      >
                        <Pencil size={13} strokeWidth={1.6} trigger="none" />
                      </button>

                      {!nativeBot && (
                        isConfirmingDel ? (
                          <div className="mesh-confirm-inline">
                            <button
                              type="button"
                              className="btn danger-solid xs"
                              disabled={isDeleting}
                              onClick={() => void handleConfirmDelete(bot.id)}
                            >
                              {isDeleting ? '删除中…' : '确认删除'}
                            </button>
                            <button
                              type="button"
                              className="btn ghost xs"
                              disabled={isDeleting}
                              onClick={() => setConfirmDeleteId(null)}
                            >
                              取消
                            </button>
                          </div>
                        ) : (
                          <button
                            type="button"
                            className="icon-btn sm danger"
                            title={`删除 ${bot.name}`}
                            aria-label={`删除 ${bot.name}`}
                            onClick={() => setConfirmDeleteId(bot.id)}
                          >
                            <Trash size={13} strokeWidth={1.6} trigger="none" />
                          </button>
                        )
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </section>
  );
}

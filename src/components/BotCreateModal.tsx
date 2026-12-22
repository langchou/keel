import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  Bot,
  Brain,
  Check,
  ChevronDown,
  ChevronRight,
  Clock,
  Compass,
  Cpu,
  FileText,
  Folder,
  GitPullRequest,
  Laptop,
  Layers,
  LoaderCircle,
  Lock,
  Plug,
  Plus,
  Search,
  Server,
  Shield,
  Smartphone,
  Terminal,
  Trash,
  Wrench,
  X,
  Zap,
} from 'lucide-react';
import {
  BOT_EVENT_TRIGGER_OPTIONS,
  BOT_MEMORY_SCOPE_LABELS,
  BOT_PERMISSION_MODE_LABELS,
  BOT_RESULTS_TO_OPTIONS,
  BOT_RUNS_IN_OPTIONS,
  BOT_SCHEDULE_PRESETS,
  BOT_TEMPLATES,
  BOT_WEEKDAY_LABELS,
  buildCronFromPreset,
  composeSoulMarkdown,
  createBotModelSearchIndex,
  createConfigFromTemplate,
  dedupeBotModelChoices,
  detectEngineCapabilityTokens,
  doesDefaultModelOptionMatchQuery,
  FALLBACK_EFFORT_OPTIONS,
  filterIndexedBotModelChoices,
  formatHostOsArch,
  formatHostPathTelemetry,
  formatHostRoleLabel,
  getBotTemplate,
  inferBotEngineFallbackModels,
  isMobileHostNode,
  isServerHostNode,
  normalizeBotHandle,
  parseBotOrcaConfig,
  serializeBotDescription,
  summarizeBotScope,
  type BotMcpTool,
  type BotMemoryScope,
  type BotModelChoice,
  type BotOrcaConfig,
  type BotPermissionMode,
  type BotResultsTo,
  type BotRunsIn,
  type BotSchedulePreset,
  type BotTemplateId,
  type BotTriggerKind,
} from '../data/botTemplates';
import { useImeGuard } from '../lib/ime';
import { ipc } from '../lib/ipc';
import type {
  AcpConfigOption,
  AcpEngineConfigState,
  EngineId,
  EngineInfo,
  GlobalAgent,
  MeshNodeRecord,
  RepoWorkspace,
  SharedBotRecord,
  UpsertSharedBotRequest,
} from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { BotModelList } from './BotModelList';
import { DialogShell } from './motion/Overlays';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { ENGINE_META, ENGINE_ORDER, EngineLogo, ModelLogo } from './VendorLogo';

export interface BotCreateModalProps {
  open: boolean;
  editingBot: SharedBotRecord | null;
  editingLegacyAgent?: GlobalAgent | null;
  initialTemplateId?: BotTemplateId | null;
  nodes: MeshNodeRecord[];
  engines: EngineInfo[];
  repos: RepoWorkspace[];
  onClose: () => void;
  onSubmit: (req: UpsertSharedBotRequest) => Promise<SharedBotRecord>;
}

const TEMPLATE_ICON: Record<BotTemplateId, React.ReactNode> = {
  supervisor: <Compass size={14} strokeWidth={1.6} />,
  'server-ops': <Server size={14} strokeWidth={1.6} />,
  'pr-review': <GitPullRequest size={14} strokeWidth={1.6} />,
  release: <Layers size={14} strokeWidth={1.6} />,
  architect: <Cpu size={14} strokeWidth={1.6} />,
  support: <Activity size={14} strokeWidth={1.6} />,
  custom: <Bot size={14} strokeWidth={1.6} />,
};

function isModelOpt(opt: AcpConfigOption): boolean {
  const cat = opt.category.toLowerCase();
  const id = opt.id.toLowerCase();
  return cat === 'model' || id === 'model' || id === '__legacy_model__';
}

function isEffortOpt(opt: AcpConfigOption): boolean {
  const cat = opt.category.toLowerCase();
  const id = opt.id.toLowerCase();
  return (
    cat === 'effort' ||
    cat === 'thought_level' ||
    cat === 'reasoning_effort' ||
    id === 'effort' ||
    id === 'thought_level' ||
    id === 'reasoning_effort'
  );
}

export function BotCreateModal({
  open,
  editingBot,
  editingLegacyAgent,
  initialTemplateId,
  nodes,
  engines,
  repos,
  onClose,
  onSubmit,
}: BotCreateModalProps) {
  const ime = useImeGuard();
  const isEditing = Boolean(editingBot);

  const activeNodes = useMemo(() => {
    const valid = nodes.filter((n) => !n.isRevoked);
    if (valid.length > 0) return valid;
    const fallbackLocal: MeshNodeRecord = {
      nodeId: 'local',
      displayName: '本机',
      role: 'admin',
      platform: 'desktop',
      os: 'macos',
      arch: '',
      online: true,
      pathKind: 'local',
      rttMs: 0,
      scopes: ['read', 'interact', 'exec'],
      capabilities: [],
      boundRepos: repos.map((r) => r.name),
      isSelf: true,
      isRevoked: false,
      lastSeenAt: new Date().toISOString(),
    };
    return [fallbackLocal];
  }, [nodes, repos]);

  const runnableNodes = useMemo(
    () => activeNodes.filter((n) => !isMobileHostNode(n)),
    [activeNodes],
  );

  const pickDefaultHostId = (preferServer?: boolean): string => {
    if (preferServer) {
      const server = runnableNodes.find((n) => isServerHostNode(n) && n.online);
      if (server) return server.nodeId;
    }
    const selfNode = runnableNodes.find((n) => n.isSelf);
    if (selfNode) return selfNode.nodeId;
    return runnableNodes[0]?.nodeId ?? activeNodes[0]?.nodeId ?? 'local';
  };

  const engineItems = useMemo(() => {
    if (engines.length > 0) {
      return engines.map((e) => ({
        id: e.id,
        name: e.name || ENGINE_META[e.id]?.name || String(e.id),
        installed: e.installed,
        enabled: e.enabled,
        description: e.description,
      }));
    }
    return ENGINE_ORDER.map((id) => ({
      id,
      name: ENGINE_META[id]?.name ?? String(id),
      installed: true,
      enabled: true,
      description: '',
    }));
  }, [engines]);

  const [templateId, setTemplateId] = useState<BotTemplateId>('supervisor');
  const [name, setName] = useState('');
  const [handle, setHandle] = useState('');
  const [isSupervisor, setIsSupervisor] = useState(false);
  const [hostNodeId, setHostNodeId] = useState('local');
  const [engine, setEngine] = useState<EngineId>('AGY');
  const [modelId, setModelId] = useState('');
  const [effort, setEffort] = useState('');
  const [config, setConfig] = useState<BotOrcaConfig>(() => createConfigFromTemplate('supervisor'));

  const searchIme = useImeGuard();
  const [engineQuery, setEngineQuery] = useState('');
  const [modelQuery, setModelQuery] = useState('');
  const formRef = useRef<HTMLFormElement | null>(null);
  const engineSearchInputRef = useRef<HTMLInputElement | null>(null);
  const modelSearchInputRef = useRef<HTMLInputElement | null>(null);
  const engineQueryRef = useRef(engineQuery);
  engineQueryRef.current = engineQuery;
  const modelQueryRef = useRef(modelQuery);
  modelQueryRef.current = modelQuery;
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [toolNameDraft, setToolNameDraft] = useState('');
  const [toolSourceDraft, setToolSourceDraft] = useState('');
  const [skillDraft, setSkillDraft] = useState('');
  const [saving, setSaving] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const [acpConfigCache, setAcpConfigCache] = useState<Partial<Record<EngineId, AcpEngineConfigState>>>({});

  useEffect(() => {
    if (!open) {
      setEngineQuery('');
      setModelQuery('');
      searchIme.reset();
      ime.reset();
      return;
    }
    setErrorMsg(null);
    setEngineQuery('');
    setModelQuery('');
    setToolNameDraft('');
    setToolSourceDraft('');
    setSkillDraft('');

    let cancelled = false;
    if (editingBot) {
      const parsed = parseBotOrcaConfig(editingBot, editingLegacyAgent ?? undefined);
      setTemplateId(parsed.templateId);
      setName(editingBot.name);
      setHandle(editingBot.handle.replace(/^@+/, ''));
      setIsSupervisor(Boolean(editingBot.isSupervisor));
      setHostNodeId(editingBot.hostNodeId || pickDefaultHostId(false));
      setEngine(editingBot.engine);
      setModelId(editingBot.modelId ?? '');
      setEffort(editingBot.effort ?? '');
      setConfig({
        ...parsed,
        instructions: parsed.instructions || composeSoulMarkdown(editingBot.name, parsed),
      });
      setAdvancedOpen(
        parsed.boundRepos.length > 0 ||
          parsed.mcpTools.length > 0 ||
          parsed.skills.length > 0 ||
          parsed.triggerKind !== 'manual' ||
          parsed.permissionMode !== 'auto' ||
          Boolean(parsed.precheckCmd.trim()),
      );
      void ipc
        .readBotDiskProfile(editingBot.id, editingBot.handle)
        .then((profile) => {
          if (cancelled || !profile) return;
          setConfig((prev) => ({
            ...prev,
            instructions:
              profile.soulExists && profile.soulMd.trim() ? profile.soulMd : prev.instructions,
            timezone: profile.timezone.trim() || prev.timezone,
          }));
        })
        .catch(() => {});
    } else {
      const tplId = initialTemplateId ?? 'supervisor';
      const tpl = getBotTemplate(tplId);
      const tplCfg = createConfigFromTemplate(tplId);
      setTemplateId(tplId);
      setName(tpl.defaultName);
      setHandle(tpl.defaultHandle);
      setIsSupervisor(Boolean(tpl.defaultSupervisor));
      setHostNodeId(pickDefaultHostId(tpl.preferServerHost));
      setEngine(engineItems[0]?.id ?? 'AGY');
      setModelId('');
      setEffort('');
      setConfig({
        ...tplCfg,
        instructions: tplCfg.instructions || composeSoulMarkdown(tpl.defaultName, tplCfg),
      });
      setAdvancedOpen(false);
    }
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, editingBot?.id, initialTemplateId]);

  useEffect(() => {
    if (!open) return;
    if (acpConfigCache[engine]) return;
    let cancelled = false;
    void ipc
      .getAcpConfigOptions(engine)
      .then((state) => {
        if (!cancelled) {
          setAcpConfigCache((prev) => ({ ...prev, [engine]: state }));
        }
      })
      .catch(() => {
        // Ignore probe failures; fallback choices still work smoothly
      });
    return () => {
      cancelled = true;
    };
  }, [open, engine, acpConfigCache]);

  const applyTemplate = (nextTplId: BotTemplateId) => {
    const tpl = getBotTemplate(nextTplId);
    const tplCfg = createConfigFromTemplate(nextTplId);
    setTemplateId(nextTplId);
    setName(tpl.defaultName);
    setHandle(tpl.defaultHandle);
    setIsSupervisor(Boolean(tpl.defaultSupervisor));
    setConfig({
      ...tplCfg,
      instructions: tplCfg.instructions || composeSoulMarkdown(tpl.defaultName, tplCfg),
    });
    setHostNodeId(pickDefaultHostId(tpl.preferServerHost));
  };

  const acpState = acpConfigCache[engine];
  const modelChoices = useMemo<BotModelChoice[]>(() => {
    const live = acpState?.options.find((opt) => isModelOpt(opt) && opt.options.length > 0);
    if (live) {
      return dedupeBotModelChoices(
        live.options.map((c) => ({
          value: c.value,
          name: c.name || c.value,
          description: c.description ?? null,
        })),
      );
    }
    return inferBotEngineFallbackModels(engine);
  }, [acpState, engine]);

  const modelSearchIndex = useMemo(
    () => createBotModelSearchIndex(modelChoices),
    [modelChoices],
  );
  const filteredModelChoices = useMemo(
    () => filterIndexedBotModelChoices(modelSearchIndex, modelQuery),
    [modelSearchIndex, modelQuery],
  );
  const showDefaultModelRow = useMemo(
    () => doesDefaultModelOptionMatchQuery(modelQuery),
    [modelQuery],
  );

  const handleSelectModelFromList = useCallback((nextModel: string | null) => {
    setModelId(nextModel ?? '');
  }, []);

  const handleClearModelQuery = useCallback(() => {
    setModelQuery('');
    modelSearchInputRef.current?.focus({ preventScroll: true });
  }, []);

  const handleIsModalImeEscape = useCallback((): boolean => {
    const activeEl = document.activeElement;
    if (!activeEl) return false;
    const onSearchInput =
      activeEl === modelSearchInputRef.current || activeEl === engineSearchInputRef.current;
    if (onSearchInput) {
      return searchIme.isComposingNow();
    }
    const inModalForm = Boolean(formRef.current?.contains(activeEl));
    if (!inModalForm) return false;
    const isTextLikeInput =
      activeEl instanceof HTMLTextAreaElement ||
      (activeEl instanceof HTMLInputElement &&
        (activeEl.type === 'text' ||
          activeEl.type === 'search' ||
          activeEl.type === 'url' ||
          activeEl.type === 'email' ||
          activeEl.type === 'password'));
    return isTextLikeInput && ime.isComposingNow();
  }, [searchIme, ime]);

  const handleBeforeModalEscape = useCallback((): boolean => {
    const activeEl = document.activeElement;
    if (activeEl === modelSearchInputRef.current && modelQueryRef.current.length > 0) {
      setModelQuery('');
      return true;
    }
    if (activeEl === engineSearchInputRef.current && engineQueryRef.current.length > 0) {
      setEngineQuery('');
      return true;
    }
    return false;
  }, []);

  const effortChoices = useMemo(() => {
    const effectiveModel = modelId.trim() || modelChoices[0]?.value || '';
    const byModel = effectiveModel ? acpState?.effortByModel?.[effectiveModel] : null;
    if (byModel && byModel.options.length > 0) {
      return [
        { value: '', name: '默认' },
        ...byModel.options.map((c) => ({ value: c.value, name: c.name || c.value })),
      ];
    }
    const direct = acpState?.options.find((opt) => isEffortOpt(opt) && opt.options.length > 0);
    if (direct) {
      return [
        { value: '', name: '默认' },
        ...direct.options.map((c) => ({ value: c.value, name: c.name || c.value })),
      ];
    }
    return [...FALLBACK_EFFORT_OPTIONS];
  }, [acpState, modelId, modelChoices]);

  const filteredEngines = useMemo(() => {
    const q = engineQuery.trim().toLowerCase();
    if (!q) return engineItems;
    return engineItems.filter(
      (e) =>
        e.name.toLowerCase().includes(q) ||
        String(e.id).toLowerCase().includes(q) ||
        e.description.toLowerCase().includes(q),
    );
  }, [engineItems, engineQuery]);

  const selectedHost =
    activeNodes.find((n) => n.nodeId === hostNodeId) ??
    runnableNodes[0] ??
    activeNodes[0];

  const updateConfig = (patch: Partial<BotOrcaConfig>) => {
    setConfig((prev) => ({ ...prev, ...patch }));
  };

  const handleSchedulePresetChange = (preset: BotSchedulePreset) => {
    const cron = buildCronFromPreset(preset, config.scheduleTime, config.scheduleDay, config.scheduleCron);
    updateConfig({ schedulePreset: preset, scheduleCron: cron });
  };

  const handleScheduleTimeChange = (nextTime: string) => {
    const cron = buildCronFromPreset(config.schedulePreset, nextTime, config.scheduleDay, config.scheduleCron);
    updateConfig({ scheduleTime: nextTime, scheduleCron: cron });
  };

  const handleScheduleDayChange = (nextDay: number) => {
    const cron = buildCronFromPreset(config.schedulePreset, config.scheduleTime, nextDay, config.scheduleCron);
    updateConfig({ scheduleDay: nextDay, scheduleCron: cron });
  };

  const toggleEventTrigger = (eventId: string) => {
    setConfig((prev) => {
      const exists = prev.eventTriggers.includes(eventId);
      return {
        ...prev,
        eventTriggers: exists
          ? prev.eventTriggers.filter((e) => e !== eventId)
          : [...prev.eventTriggers, eventId],
      };
    });
  };

  const toggleBoundRepo = (repoId: string) => {
    setConfig((prev) => {
      const exists = prev.boundRepos.includes(repoId);
      return {
        ...prev,
        boundRepos: exists
          ? prev.boundRepos.filter((r) => r !== repoId)
          : [...prev.boundRepos, repoId],
      };
    });
  };

  const toggleMemoryProject = (repoId: string) => {
    setConfig((prev) => {
      const cur = prev.memoryProjects === 'all' ? [] : prev.memoryProjects;
      const next = cur.includes(repoId) ? cur.filter((id) => id !== repoId) : [...cur, repoId];
      return {
        ...prev,
        memoryProjects: next.length === 0 ? 'all' : next,
      };
    });
  };

  const addMcpTool = () => {
    const src = toolSourceDraft.trim();
    if (!src) return;
    const isUrl = /^https?:\/\//i.test(src);
    const derivedName =
      toolNameDraft.trim() ||
      (isUrl
        ? src.replace(/^https?:\/\//i, '').split('/')[0] || 'mcp-server'
        : src.split(/\s+/).find((tok) => !tok.startsWith('-') && tok !== 'npx' && tok !== 'uvx') || 'mcp-tool');
    const item: BotMcpTool = {
      id: `tool-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
      name: derivedName,
      source: src,
      kind: isUrl ? 'url' : 'command',
      enabled: true,
      needsAuth: isUrl,
    };
    updateConfig({ mcpTools: [...config.mcpTools, item] });
    setToolNameDraft('');
    setToolSourceDraft('');
  };

  const addSkill = () => {
    const clean = skillDraft.trim();
    if (!clean) return;
    if (!config.skills.includes(clean)) {
      updateConfig({ skills: [...config.skills, clean] });
    }
    setSkillDraft('');
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const activeEl = document.activeElement;
    if (
      ime.isComposingOrRecent() ||
      searchIme.isComposingOrRecent() ||
      activeEl === engineSearchInputRef.current ||
      activeEl === modelSearchInputRef.current ||
      saving
    ) {
      return;
    }

    const cleanName = name.trim();
    const cleanHandle = normalizeBotHandle(handle || cleanName);
    if (!cleanName) {
      setErrorMsg('请填写 Bot 名称。');
      return;
    }

    const effectiveCron =
      config.triggerKind === 'schedule'
        ? buildCronFromPreset(
            config.schedulePreset,
            config.scheduleTime,
            config.scheduleDay,
            config.scheduleCron,
          ) || null
        : null;

    const effectiveSoulMd =
      config.instructions.trim() || composeSoulMarkdown(cleanName, config);
    let browserTz = 'Asia/Shanghai';
    try {
      browserTz = Intl.DateTimeFormat().resolvedOptions().timeZone || 'Asia/Shanghai';
    } catch {
      browserTz = 'Asia/Shanghai';
    }
    const effectiveTimezone = (config.timezone ?? '').trim() || browserTz;

    const finalConfig: BotOrcaConfig = {
      ...config,
      templateId,
      instructions: effectiveSoulMd,
      timezone: effectiveTimezone,
      memoryEnabled: config.memoryScope !== 'off',
      scheduleCron: effectiveCron ?? config.scheduleCron,
    };

    setSaving(true);
    setErrorMsg(null);
    try {
      const savedBot = await onSubmit({
        id: editingBot?.id ?? null,
        name: cleanName,
        handle: cleanHandle,
        description: serializeBotDescription(finalConfig),
        hostNodeId: selectedHost?.nodeId ?? 'local',
        hostNodeName: selectedHost?.displayName ?? '本机',
        engine,
        modelId: modelId.trim() || null,
        effort: effort.trim() || null,
        scheduleCron: effectiveCron,
        status: editingBot?.status ?? 'online',
        scopeSummary: summarizeBotScope(finalConfig),
        threadId: editingBot?.threadId ?? null,
        lastRunAt: editingBot?.lastRunAt ?? null,
        lastSummary: editingBot?.lastSummary ?? null,
        isSupervisor,
      });
      if (savedBot?.id) {
        await ipc
          .saveBotDiskProfile({
            botId: savedBot.id,
            handle: savedBot.handle || cleanHandle,
            soulMd: effectiveSoulMd,
            timezone: effectiveTimezone,
            configJson: JSON.stringify(finalConfig),
          })
          .catch(() => {});
      }
      onClose();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '保存 Bot 失败，请稍后重试。');
    } finally {
      setSaving(false);
    }
  };

  return (
    <DialogShell
      open={open}
      onClose={onClose}
      isImeEscape={handleIsModalImeEscape}
      onBeforeEscape={handleBeforeModalEscape}
      width={760}
      ariaLabel={isEditing ? '编辑 Bot' : '新建 Bot'}
      className="bots-modal-card"
    >
      <div className="modal-head">
        <span className="modal-head-title">
          <Bot size={16} strokeWidth={1.6} color="var(--ink-secondary)" />
          <span>{isEditing ? `编辑 Bot · ${editingBot?.name}` : '新建 Bot'}</span>
        </span>
        <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>

      <form
        ref={formRef}
        className="bots-modal-form"
        onBlurCapture={(e) => {
          const target: EventTarget = e.target;
          if (target === engineSearchInputRef.current || target === modelSearchInputRef.current) {
            searchIme.reset();
          } else if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) {
            ime.reset();
          }
        }}
        onSubmit={(e) => void handleSubmit(e)}
      >
        <div className="bots-modal-scroll">
          {/* Built-in Orca Templates (--template) */}
          {!isEditing && (
            <div className="bots-modal-section">
              <div className="bots-modal-section-head">
                <h2 className="bots-modal-section-title">选择模板</h2>
                <span className="bots-field-hint">选择后自动预填人设、关注范围与推荐计划</span>
              </div>
              <div className="bots-template-grid" role="radiogroup" aria-label="Bot 内置模板">
                {BOT_TEMPLATES.map((tpl) => {
                  const active = templateId === tpl.id;
                  return (
                    <button
                      key={tpl.id}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      className={`bots-template-btn ${active ? 'active' : ''}`}
                      onClick={() => applyTemplate(tpl.id)}
                    >
                      <span className="bots-template-btn-title">
                        {TEMPLATE_ICON[tpl.id]}
                        <span>{tpl.label}</span>
                        {tpl.recommended && (
                          <span className="bots-template-recommended-tag">推荐工作流</span>
                        )}
                      </span>
                      <span className="bots-template-btn-desc">{tpl.summary}</span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {/* Identity & SOUL.md */}
          <div className="bots-modal-section">
            <div className="bots-modal-section-head">
              <h2 className="bots-modal-section-title">
                <FileText size={14} strokeWidth={1.6} />
                <span>身份与人设 (SOUL.md)</span>
              </h2>
              <span className="bots-field-hint mono">
                {normalizeBotHandle(handle || name || 'my-bot')}
              </span>
            </div>

            <div className="bots-field-grid-2">
              <label className="bots-field">
                <span className="bots-field-label">名称</span>
                <input
                  type="text"
                  required
                  className="field-input"
                  value={name}
                  {...ime.compositionProps}
                  onKeyDown={ime.handleImeKeyDown}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="例如：服务器运维官"
                />
              </label>

              <label className="bots-field">
                <span className="bots-field-label">调用标识 (@handle)</span>
                <input
                  type="text"
                  required
                  className="field-input mono"
                  value={handle}
                  {...ime.compositionProps}
                  onKeyDown={ime.handleImeKeyDown}
                  onChange={(e) => setHandle(e.target.value.replace(/^@+/, '').replace(/\s+/g, '-'))}
                  placeholder="ops-watcher"
                />
              </label>
            </div>

            <label className={`bots-supervisor-toggle-row ${isSupervisor ? 'active' : ''}`}>
              <span className="bots-supervisor-toggle-copy">
                <span className="bots-supervisor-toggle-title">
                  <Compass size={14} strokeWidth={1.7} />
                  <span>设为默认主管 Bot</span>
                  <span className="bots-template-recommended-tag">推荐总控入口</span>
                </span>
                <span className="bots-field-hint">
                  开启后自动解锁跨本地仓库 Worktree 派发、专职 Bot 路由与全局任务盘点能力；同一时间最多 1 个默认主管。
                </span>
              </span>
              <input
                type="checkbox"
                checked={isSupervisor}
                onChange={(e) => setIsSupervisor(e.target.checked)}
              />
            </label>

            <label className="bots-field">
              <span className="bots-field-label">
                <span>一句话定位</span>
                <span className="bots-field-hint">列表卡片摘要</span>
              </span>
              <input
                type="text"
                className="field-input"
                value={config.purpose}
                {...ime.compositionProps}
                onKeyDown={ime.handleImeKeyDown}
                onChange={(e) => updateConfig({ purpose: e.target.value })}
                placeholder="例如：7×24 监控公网节点容器健康与证书有效期，异常时先诊断再推送审批"
              />
            </label>

            <label className="bots-field">
              <span className="bots-field-label">
                <span>SOUL.md 权威人设正文</span>
                <span className="bots-field-hint">
                  写入 ~/.keel/bots/{normalizeBotHandle(handle || name || 'my-bot').replace(/^@/, '')}/SOUL.md
                </span>
              </span>
              <textarea
                rows={5}
                className="field-textarea mono"
                value={config.instructions}
                {...ime.compositionProps}
                onKeyDown={ime.handleImeKeyDown}
                onChange={(e) => updateConfig({ instructions: e.target.value })}
                placeholder="# SOUL.md 详细行为准则、协作边界与汇报约定"
              />
            </label>
          </div>

          {/* Deployment Host (--on) */}
          <div className="bots-modal-section">
            <div className="bots-modal-section-head">
              <h2 className="bots-modal-section-title">
                <Server size={14} strokeWidth={1.6} />
                <span>部署机器 (--on)</span>
              </h2>
              <span className="bots-field-hint">决定该 Bot 在哪台物理机或常驻服务器上运行</span>
            </div>

            <div className="bots-host-grid" role="radiogroup" aria-label="选择部署机器">
              {activeNodes.map((node) => {
                const mobile = isMobileHostNode(node);
                const server = isServerHostNode(node);
                const active = selectedHost?.nodeId === node.nodeId;
                const engineCaps = detectEngineCapabilityTokens(node);

                return (
                  <button
                    key={node.nodeId}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    disabled={mobile}
                    className={`bots-host-card ${active ? 'active' : ''}`}
                    onClick={() => {
                      if (!mobile) setHostNodeId(node.nodeId);
                    }}
                  >
                    <div className="bots-host-card-top">
                      <span className="bots-host-card-name">
                        <span className={`bots-dot ${node.online ? 'ok' : 'muted'}`} aria-hidden="true" />
                        {mobile ? (
                          <Smartphone size={13} strokeWidth={1.6} />
                        ) : server ? (
                          <Server size={13} strokeWidth={1.6} />
                        ) : (
                          <Laptop size={13} strokeWidth={1.6} />
                        )}
                        <span>{node.displayName}</span>
                      </span>
                      {active && <Check size={13} strokeWidth={1.8} color="var(--accent-signal)" />}
                    </div>

                    <div className="bots-host-card-meta">
                      <span>{formatHostRoleLabel(node)}</span>
                      <span aria-hidden="true">·</span>
                      <span className="mono">{formatHostOsArch(node)}</span>
                      <span aria-hidden="true">·</span>
                      <span className="mono">{formatHostPathTelemetry(node)}</span>
                    </div>

                    {mobile ? (
                      <div className="bots-host-card-meta">
                        <span>仅用于远程审批与接收通知，不支持常驻运行</span>
                      </div>
                    ) : engineCaps.length > 0 ? (
                      <div className="bots-host-caps">
                        {engineCaps.slice(0, 6).map((cap) => (
                          <span key={cap} className="bots-cap-pill mono">
                            {cap}
                          </span>
                        ))}
                      </div>
                    ) : null}
                  </button>
                );
              })}
            </div>
          </div>

          {/* Step 3: AI Engine + Model + Effort (--agent, --model, --effort) */}
          <div className="bots-modal-section">
            <div className="bots-modal-section-head">
              <h2 className="bots-modal-section-title">
                <Cpu size={14} strokeWidth={1.6} />
                <span>AI 引擎与模型 (--agent / --model / --effort)</span>
              </h2>
              {engineItems.length > 6 && (
                <div className="bots-search-box bots-popover-search">
                  <Search size={12} strokeWidth={1.6} color="var(--ink-muted)" />
                  <input
                    ref={engineSearchInputRef}
                    type="text"
                    value={engineQuery}
                    {...searchIme.compositionProps}
                    onBlur={() => searchIme.reset()}
                    onKeyDown={(e) => {
                      if (searchIme.handleImeKeyDown(e)) return;
                      if (e.key === 'Enter') e.preventDefault();
                    }}
                    onChange={(e) => setEngineQuery(e.target.value)}
                    placeholder="筛选引擎…"
                    aria-label="筛选 AI 引擎"
                  />
                  {engineQuery && (
                    <button
                      type="button"
                      className="bots-search-clear"
                      aria-label="清空引擎搜索"
                      onClick={() => {
                        setEngineQuery('');
                        engineSearchInputRef.current?.focus({ preventScroll: true });
                      }}
                    >
                      <X size={11} strokeWidth={1.7} />
                    </button>
                  )}
                </div>
              )}
            </div>

            {filteredEngines.length === 0 ? (
              <div className="bots-popover-empty">
                <span>未找到匹配「{engineQuery.trim()}」的引擎</span>
                <button
                  type="button"
                  className="link-btn"
                  onClick={() => {
                    setEngineQuery('');
                    engineSearchInputRef.current?.focus({ preventScroll: true });
                  }}
                >
                  清空搜索
                </button>
              </div>
            ) : (
              <div className="bots-engine-grid" role="radiogroup" aria-label="选择 AI 引擎">
                {filteredEngines.map((item) => {
                  const active = engine === item.id;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      className={`bots-engine-btn ${active ? 'active' : ''}`}
                      onClick={() => {
                        setEngine(item.id);
                        setModelId('');
                        setModelQuery('');
                        setEffort('');
                      }}
                    >
                      <EngineLogo engine={item.id} size={15} />
                      <span className="bots-engine-btn-name">{item.name}</span>
                      {active && <Check size={12} strokeWidth={1.8} color="var(--accent-signal)" />}
                    </button>
                  );
                })}
              </div>
            )}

            <div className="bots-field">
              <div className="bots-popover-head">
                <span className="bots-field-label">
                  <span>模型 (--model)</span>
                  {modelId && <ModelLogo modelId={modelId} engine={engine} size={12} />}
                </span>
                {modelChoices.length > 0 && (
                  <div className="bots-search-box bots-popover-search">
                    <Search size={12} strokeWidth={1.6} color="var(--ink-muted)" />
                    <input
                      ref={modelSearchInputRef}
                      type="text"
                      value={modelQuery}
                      {...searchIme.compositionProps}
                      onBlur={() => searchIme.reset()}
                      onKeyDown={(e) => {
                        if (searchIme.handleImeKeyDown(e)) return;
                        if (e.key === 'Enter') e.preventDefault();
                      }}
                      onChange={(e) => setModelQuery(e.target.value)}
                      placeholder="搜索模型…"
                      aria-label="搜索模型"
                    />
                    {modelQuery && (
                      <button
                        type="button"
                        className="bots-search-clear"
                        aria-label="清空模型搜索"
                        onClick={() => {
                          setModelQuery('');
                          modelSearchInputRef.current?.focus({ preventScroll: true });
                        }}
                      >
                        <X size={11} strokeWidth={1.7} />
                      </button>
                    )}
                  </div>
                )}
              </div>

              {modelChoices.length > 0 && (
                <BotModelList
                  choices={filteredModelChoices}
                  showDefaultOption={showDefaultModelRow}
                  selectedModelId={modelId}
                  engine={engine}
                  emptyQuery={modelQuery}
                  className="bots-popover-list bots-modal-model-list"
                  emptyContainerClassName="bots-modal-model-list"
                  onSelect={handleSelectModelFromList}
                  onClearSearch={handleClearModelQuery}
                />
              )}

              <input
                type="text"
                className="field-input mono"
                value={modelId}
                {...ime.compositionProps}
                onKeyDown={ime.handleImeKeyDown}
                onChange={(e) => setModelId(e.target.value)}
                placeholder="留空默认，或手动输入自定义模型 ID"
              />
            </div>

            <div className="bots-field">
              <span className="bots-field-label">推理强度 (Effort)</span>
              <div className="bots-effort-seg" role="radiogroup" aria-label="推理强度">
                {effortChoices.map((opt) => {
                  const active = effort === opt.value;
                  return (
                    <button
                      key={opt.value || 'default'}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      className={`bots-effort-btn ${active ? 'active' : ''}`}
                      onClick={() => setEffort(opt.value)}
                    >
                      {opt.name}
                    </button>
                  );
                })}
              </div>
            </div>
          </div>

          {/* Advanced Drawer: Permissions, Memory, Automations, Workspaces & MCP Tools */}
          <div className="bots-modal-section">
            <button
              type="button"
              className="bots-disclosure-btn"
              aria-expanded={advancedOpen}
              onClick={() => setAdvancedOpen((v) => !v)}
            >
              {advancedOpen ? (
                <ChevronDown size={13} strokeWidth={1.6} />
              ) : (
                <ChevronRight size={13} strokeWidth={1.6} />
              )}
              <Wrench size={13} strokeWidth={1.6} />
              <span>
                高级配置：权限审批、专属记忆、定时触发与工作区工具
                {config.boundRepos.length + config.mcpTools.length + config.skills.length > 0
                  ? `（已配 ${config.boundRepos.length + config.mcpTools.length + config.skills.length} 项）`
                  : ''}
              </span>
            </button>

            <CollapseRegion open={advancedOpen}>
              <div className="bots-modal-section">
                {/* ACP Permission Approval Mode */}
                <div className="bots-modal-section">
                  <div className="bots-modal-section-head">
                    <h2 className="bots-modal-section-title">
                      <Shield size={14} strokeWidth={1.6} />
                      <span>权限审批策略 (Shell / 改文件)</span>
                    </h2>
                    <div className="seg" role="radiogroup" aria-label="权限审批策略">
                      {(['auto', 'guard_destructive', 'ask_all'] as BotPermissionMode[]).map(
                        (mode) => {
                          const active = config.permissionMode === mode;
                          return (
                            <button
                              key={mode}
                              type="button"
                              role="radio"
                              aria-checked={active}
                              className={`seg-btn ${active ? 'on' : ''}`}
                              onClick={() => updateConfig({ permissionMode: mode })}
                            >
                              {active && <SlidingIndicator layoutId="bot-modal-perm-mode" />}
                              <span>{BOT_PERMISSION_MODE_LABELS[mode].shortLabel}</span>
                            </button>
                          );
                        },
                      )}
                    </div>
                  </div>
                  <p className="bots-section-sub">
                    {BOT_PERMISSION_MODE_LABELS[config.permissionMode].hint}
                  </p>
                </div>

                {/* Bot Persistent Memory (MEMORY.md) */}
                <div className="bots-modal-section">
                  <div className="bots-modal-section-head">
                    <h2 className="bots-modal-section-title">
                      <Brain size={14} strokeWidth={1.6} />
                      <span>专属记忆 (MEMORY.md)</span>
                    </h2>
                    <div className="seg" role="radiogroup" aria-label="记忆范围">
                      {(['off', 'bot_private', 'project', 'global'] as BotMemoryScope[]).map(
                        (scope) => {
                          const active = config.memoryScope === scope;
                          return (
                            <button
                              key={scope}
                              type="button"
                              role="radio"
                              aria-checked={active}
                              className={`seg-btn ${active ? 'on' : ''}`}
                              onClick={() =>
                                updateConfig({
                                  memoryScope: scope,
                                  memoryEnabled: scope !== 'off',
                                })
                              }
                            >
                              {active && <SlidingIndicator layoutId="bot-modal-mem-scope" />}
                              <span>{BOT_MEMORY_SCOPE_LABELS[scope].label}</span>
                            </button>
                          );
                        },
                      )}
                    </div>
                  </div>

                  <p className="bots-section-sub">
                    {BOT_MEMORY_SCOPE_LABELS[config.memoryScope].hint}
                  </p>

                  <CollapseRegion open={config.memoryScope === 'global' && repos.length > 0}>
                    <div className="bots-preset-row">
                      <button
                        type="button"
                        className={`chip ${config.memoryProjects === 'all' ? 'on' : ''}`}
                        onClick={() => updateConfig({ memoryProjects: 'all' })}
                      >
                        全部非隔离仓库
                      </button>
                      {repos.map((r) => {
                        const on =
                          config.memoryProjects !== 'all' && config.memoryProjects.includes(r.id);
                        return (
                          <button
                            key={r.id}
                            type="button"
                            className={`chip ${on ? 'on' : ''} ${r.firewall ? 'locked' : ''}`}
                            disabled={Boolean(r.firewall)}
                            title={r.firewall ? `${r.name} 已开启记忆隔离` : undefined}
                            onClick={() => toggleMemoryProject(r.id)}
                          >
                            {r.firewall && <Lock size={11} strokeWidth={1.6} />}
                            <span>{r.name}</span>
                          </button>
                        );
                      })}
                    </div>
                  </CollapseRegion>
                </div>

                {/* Automations & Triggers */}
                <div className="bots-modal-section">
                  <div className="bots-modal-section-head">
                    <h2 className="bots-modal-section-title">
                      <Clock size={14} strokeWidth={1.6} />
                      <span>自动化与触发</span>
                    </h2>
                    <div className="seg" role="radiogroup" aria-label="触发方式">
                      {(
                        [
                          ['manual', '手动 / @唤醒'],
                          ['schedule', '定时计划'],
                          ['event', '事件触发'],
                        ] as ReadonlyArray<[BotTriggerKind, string]>
                      ).map(([kind, label]) => {
                        const active = config.triggerKind === kind;
                        return (
                          <button
                            key={kind}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            className={`seg-btn ${active ? 'on' : ''}`}
                            onClick={() => updateConfig({ triggerKind: kind })}
                          >
                            {active && <SlidingIndicator layoutId="bot-modal-trigger-kind" />}
                            <span>{label}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <CollapseRegion open={config.triggerKind === 'schedule'}>
                    <div className="bots-field">
                      <div className="bots-preset-row">
                        {BOT_SCHEDULE_PRESETS.map((p) => (
                          <button
                            key={p.id}
                            type="button"
                            className={`chip ${config.schedulePreset === p.id ? 'on' : ''}`}
                            onClick={() => handleSchedulePresetChange(p.id)}
                          >
                            {p.label}
                          </button>
                        ))}
                      </div>

                      <div className="bots-schedule-detail-row">
                        {(config.schedulePreset === 'daily' ||
                          config.schedulePreset === 'weekdays' ||
                          config.schedulePreset === 'weekly') && (
                          <input
                            type="time"
                            className="bots-time-input mono"
                            value={config.scheduleTime}
                            onChange={(e) => handleScheduleTimeChange(e.target.value)}
                            aria-label="执行时间"
                          />
                        )}
                        {config.schedulePreset === 'weekly' && (
                          <select
                            className="bots-time-input"
                            value={config.scheduleDay}
                            onChange={(e) => handleScheduleDayChange(Number(e.target.value))}
                            aria-label="执行星期"
                          >
                            {BOT_WEEKDAY_LABELS.map((d) => (
                              <option key={d.value} value={d.value}>
                                {d.label}
                              </option>
                            ))}
                          </select>
                        )}
                        <input
                          type="text"
                          className="field-input mono"
                          value={config.scheduleCron}
                          {...ime.compositionProps}
                          onKeyDown={ime.handleImeKeyDown}
                          onChange={(e) =>
                            updateConfig({ schedulePreset: 'custom', scheduleCron: e.target.value })
                          }
                          placeholder="5 段 Cron，如 */15 * * * *"
                          aria-label="Cron 表达式"
                        />
                      </div>

                      <label className="bots-field">
                        <span className="bots-field-label">执行时区 (IANA)</span>
                        <input
                          type="text"
                          className="field-input mono"
                          value={config.timezone ?? ''}
                          {...ime.compositionProps}
                          onKeyDown={ime.handleImeKeyDown}
                          onChange={(e) => updateConfig({ timezone: e.target.value })}
                          placeholder="Asia/Shanghai（留空使用本机时区）"
                          aria-label="执行时区"
                        />
                      </label>
                    </div>
                  </CollapseRegion>

                  <CollapseRegion open={config.triggerKind === 'event'}>
                    <div className="bots-event-grid">
                      {BOT_EVENT_TRIGGER_OPTIONS.map((ev) => {
                        const on = config.eventTriggers.includes(ev.id);
                        return (
                          <button
                            key={ev.id}
                            type="button"
                            className={`bots-event-opt ${on ? 'on' : ''}`}
                            aria-pressed={on}
                            onClick={() => toggleEventTrigger(ev.id)}
                          >
                            <span className="bots-event-opt-copy">
                              <span className="bots-event-opt-title">
                                <Zap size={12} strokeWidth={1.6} />
                                <span>{ev.label}</span>
                                <span className="bots-event-opt-source">{ev.source}</span>
                              </span>
                              <span className="bots-event-opt-desc">{ev.detail}</span>
                            </span>
                            {on && (
                              <Check size={13} strokeWidth={1.8} color="var(--accent-signal)" />
                            )}
                          </button>
                        );
                      })}
                    </div>
                  </CollapseRegion>

                  <div className="bots-field-grid-2">
                    <div className="bots-field">
                      <span className="bots-field-label">运行会话 (--runs-in)</span>
                      <div className="seg" role="radiogroup" aria-label="运行会话">
                        {BOT_RUNS_IN_OPTIONS.map((opt) => {
                          const active = config.runsIn === opt.id;
                          return (
                            <button
                              key={opt.id}
                              type="button"
                              role="radio"
                              aria-checked={active}
                              className={`seg-btn ${active ? 'on' : ''}`}
                              onClick={() => updateConfig({ runsIn: opt.id as BotRunsIn })}
                            >
                              {active && <SlidingIndicator layoutId="bot-modal-runs-in" />}
                              <span>{opt.label}</span>
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    <div className="bots-field">
                      <span className="bots-field-label">结果送达 (--results-to)</span>
                      <div className="seg" role="radiogroup" aria-label="结果送达">
                        {BOT_RESULTS_TO_OPTIONS.map((opt) => {
                          const active = config.resultsTo === opt.id;
                          return (
                            <button
                              key={opt.id}
                              type="button"
                              role="radio"
                              aria-checked={active}
                              className={`seg-btn ${active ? 'on' : ''}`}
                              onClick={() => updateConfig({ resultsTo: opt.id as BotResultsTo })}
                            >
                              {active && <SlidingIndicator layoutId="bot-modal-results-to" />}
                              <span>{opt.label}</span>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  </div>
                </div>
                {config.triggerKind !== 'manual' && (
                  <label className="bots-field">
                    <span className="bots-field-label">
                      <span>预检命令 (--precheck，可选)</span>
                      <span className="bots-field-hint">返回码 0 才继续执行</span>
                    </span>
                    <input
                      type="text"
                      className="field-input mono"
                      value={config.precheckCmd}
                      {...ime.compositionProps}
                      onKeyDown={ime.handleImeKeyDown}
                      onChange={(e) => updateConfig({ precheckCmd: e.target.value })}
                      placeholder="例如：gh pr list --json number -q '.[0].number'"
                    />
                  </label>
                )}

                <div className="bots-field">
                  <span className="bots-field-label">
                    <span>绑定仓库 / Worktree (--worktree)</span>
                  </span>
                  {repos.length === 0 ? (
                    <span className="bots-field-hint">尚未打开本地仓库，创建后可随时在「部署与工具」中绑定</span>
                  ) : (
                    <div className="bots-preset-row">
                      {repos.map((r) => {
                        const on = config.boundRepos.includes(r.id);
                        return (
                          <button
                            key={r.id}
                            type="button"
                            className={`chip ${on ? 'on' : ''}`}
                            aria-pressed={on}
                            onClick={() => toggleBoundRepo(r.id)}
                          >
                            <Folder size={12} strokeWidth={1.6} />
                            <span>{r.name}</span>
                            {on && <Check size={11} strokeWidth={1.8} />}
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>

                <div className="bots-field">
                  <span className="bots-field-label">专属 MCP 工具 (bot tools)</span>
                  <div className="bots-memory-add-row">
                    <input
                      type="text"
                      className="field-input"
                      value={toolNameDraft}
                      {...ime.compositionProps}
                      onKeyDown={ime.handleImeKeyDown}
                      onChange={(e) => setToolNameDraft(e.target.value)}
                      placeholder="名称（可选，如 notion）"
                    />
                    <input
                      type="text"
                      className="field-input mono"
                      value={toolSourceDraft}
                      {...ime.compositionProps}
                      onKeyDown={(e) => {
                        if (ime.handleImeKeyDown(e)) return;
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          addMcpTool();
                        }
                      }}
                      onChange={(e) => setToolSourceDraft(e.target.value)}
                      placeholder="MCP URL 或启动命令（如 npx -y @modelcontextprotocol/...）"
                    />
                    <button
                      type="button"
                      className="btn secondary sm"
                      disabled={!toolSourceDraft.trim()}
                      onClick={addMcpTool}
                    >
                      <Plus size={13} strokeWidth={1.6} />
                      <span>添加</span>
                    </button>
                  </div>

                  {config.mcpTools.length > 0 && (
                    <div className="bots-surface">
                      {config.mcpTools.map((tool) => (
                        <div key={tool.id} className="bots-tool-row">
                          <div className="bots-tool-main">
                            <div className="bots-tool-title-line">
                              {tool.kind === 'url' ? (
                                <Plug size={12} strokeWidth={1.6} />
                              ) : (
                                <Terminal size={12} strokeWidth={1.6} />
                              )}
                              <span className="bots-tool-name">{tool.name}</span>
                            </div>
                            <span className="bots-tool-source mono">{tool.source}</span>
                          </div>
                          <button
                            type="button"
                            className="icon-btn xs danger"
                            aria-label={`移除 ${tool.name}`}
                            onClick={() =>
                              updateConfig({
                                mcpTools: config.mcpTools.filter((t) => t.id !== tool.id),
                              })
                            }
                          >
                            <Trash size={12} strokeWidth={1.6} />
                          </button>
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                <div className="bots-field">
                  <span className="bots-field-label">技能标签 (Skills)</span>
                  <div className="bots-memory-add-row">
                    <input
                      type="text"
                      className="field-input"
                      value={skillDraft}
                      {...ime.compositionProps}
                      onKeyDown={(e) => {
                        if (ime.handleImeKeyDown(e)) return;
                        if (e.key === 'Enter') {
                          e.preventDefault();
                          addSkill();
                        }
                      }}
                      onChange={(e) => setSkillDraft(e.target.value)}
                      placeholder="输入技能名称后回车添加"
                    />
                    <button
                      type="button"
                      className="btn secondary sm"
                      disabled={!skillDraft.trim()}
                      onClick={addSkill}
                    >
                      <Plus size={13} strokeWidth={1.6} />
                      <span>添加</span>
                    </button>
                  </div>
                  {config.skills.length > 0 && (
                    <div className="bots-skill-chips">
                      {config.skills.map((sk) => (
                        <span key={sk} className="bots-skill-tag">
                          <span>{sk}</span>
                          <button
                            type="button"
                            className="bots-skill-del"
                            aria-label={`移除技能 ${sk}`}
                            onClick={() =>
                              updateConfig({ skills: config.skills.filter((s) => s !== sk) })
                            }
                          >
                            <X size={11} strokeWidth={1.6} />
                          </button>
                        </span>
                      ))}
                    </div>
                  )}
                </div>
              </div>
            </CollapseRegion>
          </div>

          {errorMsg && (
            <div className="bots-section-sub" role="alert">
              <Shield size={13} strokeWidth={1.6} color="var(--danger-ink)" />{' '}
              <span>{errorMsg}</span>
            </div>
          )}
        </div>

        <div className="bots-modal-footer">
          <div className="bots-modal-footer-meta">
            <span className={`bots-dot ${selectedHost?.online ? 'ok' : 'muted'}`} aria-hidden="true" />
            <span>
              将部署到「{selectedHost?.displayName ?? '本机'}」并同步至个人网格
            </span>
          </div>
          <div className="bots-modal-footer-actions">
            <button type="button" className="btn ghost sm" onClick={onClose}>
              取消
            </button>
            <button
              type="submit"
              className="btn primary sm"
              disabled={saving || !name.trim()}
            >
              {saving ? (
                <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" />
              ) : (
                <Check size={13} strokeWidth={1.7} />
              )}
              <span>{saving ? '保存中…' : isEditing ? '保存修改' : '创建 Bot'}</span>
            </button>
          </div>
        </div>
      </form>
    </DialogShell>
  );
}

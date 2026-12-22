import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Brain,
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  Clock,
  Compass,
  Cpu,
  FileText,
  Folder,
  Globe,
  HardDrive,
  Home,
  Laptop,
  LoaderCircle,
  Lock,
  MessageSquare,
  Pencil,
  Play,
  Plug,
  Plus,
  RotateCw,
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
import { sanitizeAssistantDisplayText } from '../lib/assistantSanitize';
import {
  BOT_EVENT_TRIGGER_OPTIONS,
  BOT_MEMORY_SCOPE_LABELS,
  BOT_PERMISSION_MODE_LABELS,
  BOT_RESULTS_TO_OPTIONS,
  BOT_RUNS_IN_OPTIONS,
  BOT_SCHEDULE_PRESETS,
  BOT_WEEKDAY_LABELS,
  buildCronFromPreset,
  buildUpsertRequestFromBot,
  composeSoulMarkdown,
  createBotModelSearchIndex,
  dedupeBotModelChoices,
  detectEngineCapabilityTokens,
  doesDefaultModelOptionMatchQuery,
  extractBotPurpose,
  FALLBACK_EFFORT_OPTIONS,
  filterIndexedBotModelChoices,
  formatBotTriggerSummary,
  formatHostOsArch,
  formatHostPathTelemetry,
  formatHostRoleLabel,
  inferBotEngineFallbackModels,
  isMobileHostNode,
  isServerHostNode,
  parseBotOrcaConfig,
  type BotMcpTool,
  type BotMemoryScope,
  type BotModelChoice,
  type BotOrcaConfig,
  type BotPermissionMode,
  type BotResultsTo,
  type BotRunsIn,
  type BotSchedulePreset,
  type BotTriggerKind,
} from '../data/botTemplates';
import { flushComposerDrafts, usePersistedDraftText } from '../lib/composerDraftStore';
import { useImeGuard } from '../lib/ime';
import { ipc, subscribeEvent } from '../lib/ipc';
import { summarizeNotificationText } from '../lib/notificationPreview';
import type {
  AcpConfigOption,
  AcpEngineConfigState,
  AgentMemoryItem,
  BotDiskProfile,
  BotTodoDeletedEvent,
  BotTodoUpdatedEvent,
  EngineId,
  EngineInfo,
  GlobalAgent,
  MemoryTier,
  MeshNodeRecord,
  MeshStatusSnapshot,
  ProjectRun,
  RepoWorkspace,
  SharedBotRecord,
  UpsertSharedBotRequest,
} from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { AnchoredPopover } from './motion/Overlays';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { BotModelList } from './BotModelList';
import { summarizeBotTodos } from '../lib/subthreadLiveProgress';
import { BotTodoStagePanel } from './BotTodoStagePanel';
import { EntityMonogram } from './EntityMonogram';
import { ENGINE_META, ENGINE_ORDER, EngineLogo, ModelLogo } from './VendorLogo';

export type BotDetailTab = 'chats' | 'todos' | 'soul_memory' | 'automations' | 'host_tools';

export interface BotDetailPaneProps {
  bot: SharedBotRecord;
  allBots?: SharedBotRecord[];
  legacyAgent?: GlobalAgent | null;
  meshStatus: MeshStatusSnapshot | null;
  nodes: MeshNodeRecord[];
  engines: EngineInfo[];
  repos: RepoWorkspace[];
  threads: ProjectRun[];
  running?: boolean;
  runningThreadIds?: ReadonlySet<string>;
  onUpsertBot: (req: UpsertSharedBotRequest) => Promise<SharedBotRecord>;
  onDeleteBot: (botId: string) => Promise<void>;
  onRunBot: (bot: SharedBotRecord) => Promise<void>;
  onOpenBotChat: (
    bot: SharedBotRecord,
    opts?: { threadId?: string; forceNew?: boolean; initialMessage?: string },
  ) => void;
  onEditBot: (bot: SharedBotRecord) => void;
  onOpenMesh?: () => void;
  onClose?: () => void;
}

function statusMeta(status: string): { label: string; tone: 'ok' | 'accent' | 'warn' | 'muted' } {
  const s = status.toLowerCase();
  if (s === 'running') return { label: '运行中', tone: 'accent' };
  if (s === 'online' || s === 'active') return { label: '在线', tone: 'ok' };
  if (s === 'circuit_open') return { label: '已熔断', tone: 'warn' };
  if (s === 'paused') return { label: '已暂停', tone: 'warn' };
  if (s === 'offline') return { label: '离线', tone: 'muted' };
  return { label: '待命', tone: 'muted' };
}

const COMMON_IANA_TIMEZONES: ReadonlyArray<string> = [
  'Asia/Shanghai',
  'UTC',
  'Asia/Tokyo',
  'Asia/Singapore',
  'America/Los_Angeles',
  'America/New_York',
  'Europe/London',
  'Europe/Berlin',
];

function detectBrowserTimezone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'Asia/Shanghai';
  } catch {
    return 'Asia/Shanghai';
  }
}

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

function threadLastText(thread: ProjectRun): string {
  for (let i = thread.stream.length - 1; i >= 0; i -= 1) {
    const item = thread.stream[i];
    if (item.type === 'assistant') {
      const clean = sanitizeAssistantDisplayText(item.text);
      const summary = summarizeNotificationText(clean, { maxChars: 110, fallback: '' });
      if (summary) return summary;
      continue;
    }
    if (item.type === 'user' || item.type === 'deliverable') {
      const summary = summarizeNotificationText(item.text, { maxChars: 110, fallback: '' });
      if (summary) return summary;
    }
  }
  return '暂无消息';
}

function formatMemoryTier(tier: MemoryTier): string {
  if (tier === 'L1') return 'L1 规则';
  if (tier === 'L2') return 'L2 偏好';
  return 'L3 经验';
}

export function BotDetailPane({
  bot,
  allBots,
  legacyAgent,
  meshStatus,
  nodes,
  engines,
  repos,
  threads,
  running = false,
  runningThreadIds,
  onUpsertBot,
  onDeleteBot,
  onRunBot,
  onOpenBotChat,
  onEditBot,
  onOpenMesh,
  onClose,
}: BotDetailPaneProps) {
  const ime = useImeGuard();
  const searchIme = useImeGuard();
  const [activeTab, setActiveTab] = useState<BotDetailTab>('chats');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [savingPatch, setSavingPatch] = useState(false);

  // Header popovers (Host picker + Engine/Model/Effort picker)
  const [hostPopoverOpen, setHostPopoverOpen] = useState(false);
  const [enginePopoverOpen, setEnginePopoverOpen] = useState(false);
  const [engineFilter, setEngineFilter] = useState('');
  const [modelFilter, setModelFilter] = useState('');
  const [customModelDraft, setCustomModelDraft] = useState('');
  const hostAnchorRef = useRef<HTMLDivElement | null>(null);
  const hostTriggerRef = useRef<HTMLButtonElement | null>(null);
  const engineAnchorRef = useRef<HTMLDivElement | null>(null);
  const engineTriggerRef = useRef<HTMLButtonElement | null>(null);
  const engineSearchInputRef = useRef<HTMLInputElement | null>(null);
  const modelSearchInputRef = useRef<HTMLInputElement | null>(null);
  const customModelInputRef = useRef<HTMLInputElement | null>(null);
  const engineFilterRef = useRef(engineFilter);
  engineFilterRef.current = engineFilter;
  const modelFilterRef = useRef(modelFilter);
  modelFilterRef.current = modelFilter;
  const [acpConfigCache, setAcpConfigCache] = useState<Partial<Record<EngineId, AcpEngineConfigState>>>({});

  // Parsed Orca config + disk authoritative SOUL.md/MEMORY.md profile + inline drafts
  const parsedConfig = useMemo(
    () => parseBotOrcaConfig(bot, legacyAgent ?? undefined),
    [bot, legacyAgent],
  );
  const [diskProfile, setDiskProfile] = useState<BotDiskProfile | null>(null);
  const [soulDraft, setSoulDraft] = useState<BotOrcaConfig>(() => ({
    ...parsedConfig,
    instructions: parsedConfig.instructions || composeSoulMarkdown(bot.name, parsedConfig),
  }));
  const [soulDirty, setSoulDirty] = useState(false);
  const soulDirtyRef = useRef(false);
  soulDirtyRef.current = soulDirty;
  const [legacyFieldsOpen, setLegacyFieldsOpen] = useState(false);

  const [autoDraft, setAutoDraft] = useState<BotOrcaConfig>(() => ({
    ...parsedConfig,
    timezone: parsedConfig.timezone || detectBrowserTimezone(),
  }));
  const [autoDirty, setAutoDirty] = useState(false);
  const autoDirtyRef = useRef(false);
  autoDirtyRef.current = autoDirty;
  const prevBotIdRef = useRef<string>(bot.id);
  const [recoveringCircuit, setRecoveringCircuit] = useState(false);

  // Persistent Memory state (MEMORY.md)
  const [memories, setMemories] = useState<AgentMemoryItem[]>([]);
  const [loadingMemories, setLoadingMemories] = useState(false);
  const [memoryTextDraft, setMemoryTextDraft] = useState('');
  const [memoryTierDraft, setMemoryTierDraft] = useState<MemoryTier>('L2');
  const [memoryTagDraft, setMemoryTagDraft] = useState('');
  const [addingMemory, setAddingMemory] = useState(false);

  // Quick inline standalone chat draft (persisted per bot across view/bot switches)
  const [quickMsgDraft, setQuickMsgDraft] = usePersistedDraftText(`bot-quick:${bot.id}`);

  // Per-Bot TodoList state (shared BotTodoStagePanel)
  const [selectedBotTodoRef, setSelectedBotTodoRef] = useState<string | null>(null);
  const [botTodoCount, setBotTodoCount] = useState<number>(0);
  const [botTodoPendingDecisionCount, setBotTodoPendingDecisionCount] = useState<number>(0);
  const [botTodoNonce, setBotTodoNonce] = useState<number>(0);

  // Per-Bot MCP Tools & Skills inline drafts
  const [toolNameDraft, setToolNameDraft] = useState('');
  const [toolSourceDraft, setToolSourceDraft] = useState('');
  const [skillDraft, setSkillDraft] = useState('');

  // Reset selected todo & counts immediately on Bot switch (never flash previous Bot's amber badge!)
  useEffect(() => {
    setSelectedBotTodoRef(null);
  }, [bot.id]);

  useEffect(() => {
    setBotTodoCount(0);
    setBotTodoPendingDecisionCount(0);
  }, [bot.id]);

  // Subscribe to Bot-scoped `todo:updated` / `todo:deleted` events so counts & embedded panel stay live
  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];
    const targetBotId = bot.id;
    void (async () => {
      const u1 = await subscribeEvent<BotTodoUpdatedEvent>('todo:updated', (ev) => {
        if (disposed || !ev?.todo || ev.todo.botId !== targetBotId) return;
        setBotTodoNonce((n) => n + 1);
      });
      const u2 = await subscribeEvent<BotTodoDeletedEvent>('todo:deleted', (ev) => {
        if (disposed || !ev?.todoId) return;
        if (ev.botId && ev.botId !== targetBotId) return;
        setBotTodoNonce((n) => n + 1);
      });
      unlisteners.push(u1, u2);
      if (disposed) {
        unlisteners.forEach((fn) => fn());
      }
    })();
    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
    };
  }, [bot.id]);

  useEffect(() => {
    let cancelled = false;
    void ipc
      .listBotTodos({ botId: bot.id, statusFilter: 'active', limit: 80 })
      .then((list) => {
        if (!cancelled) {
          const summary = summarizeBotTodos(list);
          setBotTodoCount(summary.active);
          setBotTodoPendingDecisionCount(summary.pendingDecision);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [bot.id, botTodoNonce]);

  useEffect(() => {
    const switchedBot = prevBotIdRef.current !== bot.id;
    prevBotIdRef.current = bot.id;
    const initialTz = parsedConfig.timezone || detectBrowserTimezone();
    const hydratedSoul: BotOrcaConfig = {
      ...parsedConfig,
      instructions: parsedConfig.instructions || composeSoulMarkdown(bot.name, parsedConfig),
    };
    if (switchedBot) {
      setDiskProfile(null);
      setSoulDraft(hydratedSoul);
      setSoulDirty(false);
      setAutoDraft({ ...parsedConfig, timezone: initialTz });
      setAutoDirty(false);
      setConfirmDelete(false);
      setHostPopoverOpen(false);
      setEnginePopoverOpen(false);
      setCustomModelDraft(bot.modelId ?? '');
      return;
    }
    // Preserve active unsaved user edits when background patrols refresh `bot.updatedAt`.
    if (!soulDirtyRef.current) {
      setSoulDraft(hydratedSoul);
    }
    if (!autoDirtyRef.current) {
      setAutoDraft({ ...parsedConfig, timezone: initialTz });
    }
    setCustomModelDraft(bot.modelId ?? '');
  }, [bot.id, bot.name, bot.updatedAt, bot.modelId, parsedConfig]);

  // Hydrate authoritative disk SOUL.md + timezone + circuit-breaker count
  useEffect(() => {
    let cancelled = false;
    void ipc
      .readBotDiskProfile(bot.id, bot.handle)
      .then((profile) => {
        if (cancelled || !profile) return;
        setDiskProfile(profile);
        if (!soulDirtyRef.current && profile.soulExists && profile.soulMd.trim()) {
          setSoulDraft((prev) => ({
            ...prev,
            instructions: profile.soulMd,
          }));
        }
        if (!autoDirtyRef.current && profile.timezone.trim()) {
          setAutoDraft((prev) => ({
            ...prev,
            timezone: profile.timezone.trim(),
          }));
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [bot.id, bot.handle, bot.updatedAt]);

  // Reset search filters when engine popover closes or active engine/bot switches
  useEffect(() => {
    if (!enginePopoverOpen) {
      setEngineFilter('');
      setModelFilter('');
      searchIme.reset();
    }
  }, [enginePopoverOpen, searchIme]);

  useEffect(() => {
    setModelFilter('');
  }, [bot.id, bot.engine]);

  // Close popovers on outside click or Escape (with IME & clear-search-first guard)
  useEffect(() => {
    if (!hostPopoverOpen && !enginePopoverOpen) return;
    const onMouseDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (hostPopoverOpen && hostAnchorRef.current && !hostAnchorRef.current.contains(target)) {
        setHostPopoverOpen(false);
      }
      if (enginePopoverOpen && engineAnchorRef.current && !engineAnchorRef.current.contains(target)) {
        setEnginePopoverOpen(false);
      }
    };
    const isImeEscapeEvent = (e: KeyboardEvent): boolean => {
      const activeEl = document.activeElement;
      const onSearchInput =
        activeEl === modelSearchInputRef.current || activeEl === engineSearchInputRef.current;
      const onCustomModelInput = activeEl === customModelInputRef.current;
      return (
        e.isComposing ||
        e.keyCode === 229 ||
        (onSearchInput && searchIme.isComposingNow()) ||
        (onCustomModelInput && ime.isComposingNow())
      );
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (isImeEscapeEvent(e)) return;
      e.preventDefault();
      e.stopPropagation();
      const activeEl = document.activeElement;
      if (enginePopoverOpen) {
        if (activeEl === modelSearchInputRef.current && modelFilterRef.current.length > 0) {
          setModelFilter('');
          return;
        }
        if (activeEl === engineSearchInputRef.current && engineFilterRef.current.length > 0) {
          setEngineFilter('');
          return;
        }
      }
      const restoreEngineFocus = Boolean(
        enginePopoverOpen && engineAnchorRef.current?.contains(activeEl),
      );
      const restoreHostFocus = Boolean(
        hostPopoverOpen && hostAnchorRef.current?.contains(activeEl),
      );
      setHostPopoverOpen(false);
      setEnginePopoverOpen(false);
      if (restoreEngineFocus) {
        engineTriggerRef.current?.focus({ preventScroll: true });
      } else if (restoreHostFocus) {
        hostTriggerRef.current?.focus({ preventScroll: true });
      }
    };
    const onBubbleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && isImeEscapeEvent(e)) {
        e.stopPropagation();
      }
    };
    window.addEventListener('mousedown', onMouseDown, true);
    window.addEventListener('keydown', onKeyDown, true);
    document.addEventListener('keydown', onBubbleKeyDown);
    return () => {
      window.removeEventListener('mousedown', onMouseDown, true);
      window.removeEventListener('keydown', onKeyDown, true);
      document.removeEventListener('keydown', onBubbleKeyDown);
    };
  }, [hostPopoverOpen, enginePopoverOpen, searchIme, ime]);

  // Load ACP engine config when engine popover opens or engine changes
  useEffect(() => {
    if (!enginePopoverOpen) return;
    if (acpConfigCache[bot.engine]) return;
    let cancelled = false;
    void ipc
      .getAcpConfigOptions(bot.engine)
      .then((state) => {
        if (!cancelled) {
          setAcpConfigCache((prev) => ({ ...prev, [bot.engine]: state }));
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [enginePopoverOpen, bot.engine, acpConfigCache]);

  // Load this Bot's persistent memories (MEMORY.md)
  const loadMemories = useCallback(async () => {
    setLoadingMemories(true);
    try {
      const queries: Array<Promise<AgentMemoryItem[]>> = [
        ipc.queryMemories({ agentId: bot.id, includeCrossProject: true, limit: 100 }),
      ];
      if (legacyAgent && legacyAgent.id !== bot.id) {
        queries.push(
          ipc.queryMemories({ agentId: legacyAgent.id, includeCrossProject: true, limit: 100 }),
        );
      }
      const results = await Promise.all(queries.map((p) => p.catch(() => [] as AgentMemoryItem[])));
      const map = new Map<string, AgentMemoryItem>();
      for (const list of results) {
        for (const item of list) map.set(item.id, item);
      }
      for (const item of legacyAgent?.memoryItems ?? []) {
        if (!map.has(item.id)) map.set(item.id, item);
      }
      setMemories(Array.from(map.values()));
    } finally {
      setLoadingMemories(false);
    }
  }, [bot.id, legacyAgent]);

  useEffect(() => {
    void loadMemories();
  }, [loadMemories]);

  const activeNodes = useMemo(() => nodes.filter((n) => !n.isRevoked), [nodes]);
  const assignedNode = useMemo(
    () =>
      activeNodes.find((n) => n.nodeId === bot.hostNodeId) ??
      activeNodes.find((n) => n.displayName === bot.hostNodeName) ??
      null,
    [activeNodes, bot.hostNodeId, bot.hostNodeName],
  );

  const engineItems = useMemo(() => {
    if (engines.length > 0) {
      return engines.map((e) => ({
        id: e.id,
        name: e.name || ENGINE_META[e.id]?.name || String(e.id),
        description: e.description,
      }));
    }
    return ENGINE_ORDER.map((id) => ({
      id,
      name: ENGINE_META[id]?.name ?? String(id),
      description: '',
    }));
  }, [engines]);

  const filteredEngines = useMemo(() => {
    const q = engineFilter.trim().toLowerCase();
    if (!q) return engineItems;
    return engineItems.filter(
      (e) =>
        e.name.toLowerCase().includes(q) ||
        String(e.id).toLowerCase().includes(q) ||
        e.description.toLowerCase().includes(q),
    );
  }, [engineItems, engineFilter]);

  const engineDisplayName =
    engines.find((e) => e.id === bot.engine)?.name ??
    ENGINE_META[bot.engine]?.name ??
    String(bot.engine);

  const acpState = acpConfigCache[bot.engine];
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
    return inferBotEngineFallbackModels(bot.engine);
  }, [acpState, bot.engine]);

  const modelSearchIndex = useMemo(
    () => createBotModelSearchIndex(modelChoices),
    [modelChoices],
  );
  const filteredModelChoices = useMemo(
    () => filterIndexedBotModelChoices(modelSearchIndex, modelFilter),
    [modelSearchIndex, modelFilter],
  );
  const showDefaultModelRow = useMemo(
    () => doesDefaultModelOptionMatchQuery(modelFilter),
    [modelFilter],
  );

  const effortChoices = useMemo(() => {
    const effectiveModel = bot.modelId || modelChoices[0]?.value || '';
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
  }, [acpState, bot.modelId, modelChoices]);

  const botThreads = useMemo(() => {
    const handleLower = bot.handle.toLowerCase();
    return threads.filter((t) => {
      if (t.id.includes('::swarm::') || t.id.startsWith('side:')) return false;
      if (bot.threadId && t.id === bot.threadId) return true;
      if (t.delegatedAgentHandle && t.delegatedAgentHandle.toLowerCase() === handleLower) return true;
      if (t.slug.toLowerCase().includes(handleLower)) return true;
      return t.stream.some(
        (item) =>
          (item.type === 'user' && item.mention?.toLowerCase() === handleLower) ||
          (item.type === 'assistant' && item.author?.toLowerCase() === handleLower),
      );
    });
  }, [threads, bot.threadId, bot.handle]);

  const homeThread = useMemo(
    () =>
      (bot.threadId ? threads.find((t) => t.id === bot.threadId) : undefined) ??
      botThreads.find((t) => t.slug === `${bot.name} (${bot.handle})`) ??
      null,
    [threads, bot.threadId, bot.name, bot.handle, botThreads],
  );

  const subThreads = useMemo(
    () => botThreads.filter((t) => !homeThread || t.id !== homeThread.id),
    [botThreads, homeThread],
  );

  const persistConfigPatch = async (
    nextConfig: BotOrcaConfig,
    overrides?: Partial<UpsertSharedBotRequest>,
    diskPatch?: { soulMd?: string; timezone?: string },
  ) => {
    setSavingPatch(true);
    try {
      const saved = await onUpsertBot(buildUpsertRequestFromBot(bot, nextConfig, overrides));
      const targetId = saved?.id ?? bot.id;
      const targetHandle = saved?.handle ?? overrides?.handle ?? bot.handle;
      const syncedProfile = await ipc
        .saveBotDiskProfile({
          botId: targetId,
          handle: targetHandle,
          soulMd: diskPatch?.soulMd,
          timezone: diskPatch?.timezone ?? (nextConfig.timezone?.trim() || undefined),
          configJson: JSON.stringify(nextConfig),
        })
        .catch(() => null);
      if (syncedProfile) {
        setDiskProfile(syncedProfile);
      }
    } finally {
      setSavingPatch(false);
    }
  };

  const handleMigrateHost = async (node: MeshNodeRecord) => {
    if (isMobileHostNode(node)) return;
    setHostPopoverOpen(false);
    await persistConfigPatch(parsedConfig, {
      hostNodeId: node.nodeId,
      hostNodeName: node.displayName,
    });
  };

  const handlePermissionModeChange = async (mode: BotPermissionMode) => {
    if (parsedConfig.permissionMode === mode) return;
    await persistConfigPatch({
      ...parsedConfig,
      permissionMode: mode,
    });
  };

  const handleQuickEngineChange = async (nextEngine: EngineId) => {
    setModelFilter('');
    await persistConfigPatch(parsedConfig, {
      engine: nextEngine,
      modelId: null,
      effort: null,
    });
  };

  const handleQuickModelChange = async (nextModel: string | null) => {
    const normalized = nextModel?.trim() || null;
    setCustomModelDraft(normalized ?? '');
    if ((bot.modelId?.trim() || null) === normalized) {
      setEnginePopoverOpen(false);
      return;
    }
    await persistConfigPatch(parsedConfig, {
      modelId: normalized,
    });
  };
  const quickModelChangeRef = useRef(handleQuickModelChange);
  quickModelChangeRef.current = handleQuickModelChange;
  const handleSelectModelFromList = useCallback((nextModel: string | null) => {
    void quickModelChangeRef.current(nextModel);
  }, []);
  const handleClearModelFilter = useCallback(() => {
    setModelFilter('');
    modelSearchInputRef.current?.focus({ preventScroll: true });
  }, []);

  const handleQuickEffortChange = async (nextEffort: string) => {
    await persistConfigPatch(parsedConfig, {
      effort: nextEffort.trim() || null,
    });
  };

  const handleSaveSoul = async () => {
    const effectiveSoulMd =
      soulDraft.instructions.trim() || composeSoulMarkdown(bot.name, soulDraft);
    const nextConfig: BotOrcaConfig = {
      ...soulDraft,
      instructions: effectiveSoulMd,
    };
    await persistConfigPatch(nextConfig, undefined, { soulMd: effectiveSoulMd });
    setSoulDirty(false);
  };

  const handleSaveAutomations = async () => {
    const effectiveTz = (autoDraft.timezone ?? '').trim() || detectBrowserTimezone();
    const nextConfig: BotOrcaConfig = {
      ...autoDraft,
      timezone: effectiveTz,
    };
    await persistConfigPatch(nextConfig, undefined, { timezone: effectiveTz });
    setAutoDirty(false);
  };

  const handleRecoverCircuitBreaker = async () => {
    if (recoveringCircuit) return;
    setRecoveringCircuit(true);
    try {
      const savedProfile = await ipc
        .saveBotDiskProfile({
          botId: bot.id,
          handle: bot.handle,
          resetCircuit: true,
        })
        .catch(() => null);
      if (savedProfile) setDiskProfile(savedProfile);
      await persistConfigPatch(parsedConfig, { status: 'online' });
    } finally {
      setRecoveringCircuit(false);
    }
  };

  const handleMemoryScopeChange = async (scope: BotMemoryScope) => {
    const next: BotOrcaConfig = {
      ...parsedConfig,
      memoryScope: scope,
      memoryEnabled: scope !== 'off',
    };
    setSoulDraft((prev) => ({ ...prev, memoryScope: scope, memoryEnabled: scope !== 'off' }));
    await persistConfigPatch(next);
  };

  const handleToggleMemoryProject = async (repoId: string) => {
    const cur = parsedConfig.memoryProjects === 'all' ? [] : parsedConfig.memoryProjects;
    const nextList = cur.includes(repoId) ? cur.filter((id) => id !== repoId) : [...cur, repoId];
    const nextProjects: 'all' | string[] = nextList.length === 0 ? 'all' : nextList;
    const next: BotOrcaConfig = { ...parsedConfig, memoryProjects: nextProjects };
    setSoulDraft((prev) => ({ ...prev, memoryProjects: nextProjects }));
    await persistConfigPatch(next);
  };

  const handleAddMemory = async (e: React.FormEvent) => {
    e.preventDefault();
    if (ime.isComposingOrRecent() || addingMemory) return;
    const text = memoryTextDraft.trim();
    if (!text) return;
    const tags = memoryTagDraft
      .split(/[,，\s]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    setAddingMemory(true);
    try {
      const created = await ipc.upsertMemory({
        agentId: bot.id,
        tier: memoryTierDraft,
        scope: parsedConfig.memoryScope === 'off' ? 'bot_private' : parsedConfig.memoryScope,
        text,
        tags,
        enabled: true,
      });
      setMemories((prev) => [created, ...prev.filter((m) => m.id !== created.id)]);
      setMemoryTextDraft('');
      setMemoryTagDraft('');
    } finally {
      setAddingMemory(false);
    }
  };

  const handleToggleMemoryItem = async (item: AgentMemoryItem) => {
    const nextEnabled = !item.enabled;
    setMemories((prev) => prev.map((m) => (m.id === item.id ? { ...m, enabled: nextEnabled } : m)));
    try {
      await ipc.toggleMemory(item.id, nextEnabled);
    } catch {
      setMemories((prev) => prev.map((m) => (m.id === item.id ? item : m)));
    }
  };

  const handleDeleteMemoryItem = async (memoryId: string) => {
    const prevList = memories;
    setMemories((prev) => prev.filter((m) => m.id !== memoryId));
    try {
      await ipc.deleteMemory(memoryId);
    } catch {
      setMemories(prevList);
    }
  };

  const handleToggleBoundRepo = async (repoId: string) => {
    const exists = parsedConfig.boundRepos.includes(repoId);
    const nextRepos = exists
      ? parsedConfig.boundRepos.filter((id) => id !== repoId)
      : [...parsedConfig.boundRepos, repoId];
    await persistConfigPatch({ ...parsedConfig, boundRepos: nextRepos });
  };

  const handleAddMcpTool = async (e: React.FormEvent) => {
    e.preventDefault();
    if (ime.isComposingOrRecent()) return;
    const src = toolSourceDraft.trim();
    if (!src) return;
    const isUrl = /^https?:\/\//i.test(src);
    const derivedName =
      toolNameDraft.trim() ||
      (isUrl
        ? src.replace(/^https?:\/\//i, '').split('/')[0] || 'mcp-server'
        : src.split(/\s+/).find((tok) => !tok.startsWith('-') && tok !== 'npx' && tok !== 'uvx') ||
          'mcp-tool');
    const item: BotMcpTool = {
      id: `tool-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
      name: derivedName,
      source: src,
      kind: isUrl ? 'url' : 'command',
      enabled: true,
      needsAuth: isUrl,
    };
    setToolNameDraft('');
    setToolSourceDraft('');
    await persistConfigPatch({
      ...parsedConfig,
      mcpTools: [...parsedConfig.mcpTools, item],
    });
  };

  const handleToggleMcpTool = async (toolId: string) => {
    const nextTools = parsedConfig.mcpTools.map((t) =>
      t.id === toolId ? { ...t, enabled: !t.enabled } : t,
    );
    await persistConfigPatch({ ...parsedConfig, mcpTools: nextTools });
  };

  const handleRemoveMcpTool = async (toolId: string) => {
    const nextTools = parsedConfig.mcpTools.filter((t) => t.id !== toolId);
    await persistConfigPatch({ ...parsedConfig, mcpTools: nextTools });
  };

  const handleAddSkill = async (e: React.FormEvent) => {
    e.preventDefault();
    if (ime.isComposingOrRecent()) return;
    const clean = skillDraft.trim();
    if (!clean) return;
    setSkillDraft('');
    if (parsedConfig.skills.includes(clean)) return;
    await persistConfigPatch({ ...parsedConfig, skills: [...parsedConfig.skills, clean] });
  };

  const handleRemoveSkill = async (skill: string) => {
    await persistConfigPatch({
      ...parsedConfig,
      skills: parsedConfig.skills.filter((s) => s !== skill),
    });
  };

  const handleToggleSupervisor = async () => {
    if (savingPatch) return;
    setSavingPatch(true);
    try {
      await onUpsertBot(
        buildUpsertRequestFromBot(bot, parsedConfig, {
          isSupervisor: !bot.isSupervisor,
        }),
      );
    } finally {
      setSavingPatch(false);
    }
  };

  const handleConfirmDelete = async () => {
    setDeleting(true);
    try {
      await onDeleteBot(bot.id);
      setConfirmDelete(false);
    } finally {
      setDeleting(false);
    }
  };

  const isLiveWorking = running || bot.status.toLowerCase() === 'running';
  const isCircuitOpen =
    bot.status.toLowerCase() === 'circuit_open' || (diskProfile?.consecutiveFailures ?? 0) >= 3;
  const st = statusMeta(isLiveWorking ? 'running' : isCircuitOpen ? 'circuit_open' : bot.status);
  const purposeLine = parsedConfig.purpose || extractBotPurpose(bot.description);
  const cleanHandleSlug = bot.handle.replace(/^@+/, '') || bot.id;
  const botEntitySeed = bot.id || bot.name;
  const stableTodoBots = useMemo(
    () => (allBots && allBots.length > 0 ? allBots : [bot]),
    [allBots, bot],
  );

  const tabs: ReadonlyArray<{
    id: BotDetailTab;
    label: string;
    count?: number;
    decisionCount?: number;
  }> = [
    { id: 'chats', label: '独立对话', count: botThreads.length || undefined },
    {
      id: 'todos',
      label: '事项',
      count: botTodoPendingDecisionCount > 0 ? undefined : botTodoCount || undefined,
      decisionCount: botTodoPendingDecisionCount || undefined,
    },
    { id: 'soul_memory', label: '人设与记忆', count: memories.length || undefined },
    { id: 'automations', label: '定时与触发' },
    {
      id: 'host_tools',
      label: '运行位置与工具',
      count: parsedConfig.mcpTools.length + parsedConfig.boundRepos.length || undefined,
    },
  ];

  const handleSchedulePresetDraft = (preset: BotSchedulePreset) => {
    const cron = buildCronFromPreset(preset, autoDraft.scheduleTime, autoDraft.scheduleDay, autoDraft.scheduleCron);
    setAutoDraft((prev) => ({ ...prev, schedulePreset: preset, scheduleCron: cron }));
    setAutoDirty(true);
  };

  return (
    <div className="bots-detail">
      {/* Top Header */}
      <header className="bots-detail-head">
        <div className="bots-detail-head-row">
          <div className="bots-detail-ident">
            <span
              className={`bots-detail-plate ${isLiveWorking ? 'running' : ''}`}
              title={`${bot.name} (${bot.handle})`}
            >
              <EntityMonogram
                seed={botEntitySeed}
                label={bot.handle || bot.name}
                isSupervisor={Boolean(bot.isSupervisor)}
                size={36}
                title={`${bot.name} (${bot.handle})`}
              />
            </span>

            <div className="bots-detail-title-col">
              <div className="bots-detail-title-line">
                <h2 className="bots-detail-name">{bot.name}</h2>
                {bot.isSupervisor && (
                  <span className="bots-supervisor-badge" title="当前默认研发主管总控入口">
                    <Compass size={11} strokeWidth={1.8} />
                    <span>主管</span>
                  </span>
                )}
                <span className="bots-detail-handle mono">{bot.handle}</span>
                {isLiveWorking ? (
                  <span className="bots-working-badge md">
                    <LoaderCircle size={11} strokeWidth={2} className="run-icon" />
                    <span>工作中</span>
                  </span>
                ) : (
                  <span className={`bots-status-text ${st.tone}`}>
                    <span className={`bots-dot ${st.tone}`} aria-hidden="true" />
                    <span>{st.label}</span>
                  </span>
                )}
              </div>
              {purposeLine && <p className="bots-detail-purpose">{purposeLine}</p>}
            </div>
          </div>

          <div className="bots-detail-actions">
            <button
              type="button"
              className="btn primary sm"
              onClick={() => onOpenBotChat(bot)}
            >
              <MessageSquare size={13} strokeWidth={1.6} />
              <span>开始独立对话</span>
            </button>

            <button
              type="button"
              className="btn secondary sm"
              disabled={running}
              onClick={() => void onRunBot(bot)}
            >
              {running ? (
                <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" />
              ) : (
                <Play size={13} strokeWidth={1.6} />
              )}
              <span>{running ? '运行中…' : '立即运行'}</span>
            </button>

            <button
              type="button"
              className={`btn sm ${bot.isSupervisor ? 'secondary bots-supervisor-btn active' : 'ghost'}`}
              disabled={savingPatch}
              title={
                bot.isSupervisor
                  ? '当前为默认主管 Bot，点击取消主管标记'
                  : '设为默认主管 Bot（解锁跨仓派发、专职 Bot 路由与推荐工作流置顶入口）'
              }
              onClick={() => void handleToggleSupervisor()}
            >
              <Compass size={13} strokeWidth={1.7} />
              <span>{bot.isSupervisor ? '默认主管' : '设为主管'}</span>
            </button>

            <button
              type="button"
              className="icon-btn sm"
              title={`编辑 ${bot.name}`}
              aria-label={`编辑 ${bot.name}`}
              onClick={() => onEditBot(bot)}
            >
              <Pencil size={13} strokeWidth={1.6} />
            </button>

            {confirmDelete ? (
              <div className="bots-confirm-del">
                <button
                  type="button"
                  className="btn danger-solid xs"
                  disabled={deleting}
                  onClick={() => void handleConfirmDelete()}
                >
                  {deleting ? '删除中…' : '确认删除'}
                </button>
                <button
                  type="button"
                  className="btn ghost xs"
                  disabled={deleting}
                  onClick={() => setConfirmDelete(false)}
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
                onClick={() => setConfirmDelete(true)}
              >
                <Trash size={13} strokeWidth={1.6} />
              </button>
            )}

            {onClose && (
              <button
                type="button"
                className="icon-btn sm action-icon"
                title="返回对话"
                aria-label="返回对话"
                onClick={onClose}
              >
                <X size={15} strokeWidth={1.6} />
              </button>
            )}
          </div>
        </div>

        {/* Orca Header Quick Config Strip: Deployment Machine (--on) + Engine/Model/Effort (orca bot set) */}
        <div className="bots-quick-bar">
          {/* Deployment Node Selector Pill */}
          <div className="bots-popover-anchor" ref={hostAnchorRef}>
            <button
              ref={hostTriggerRef}
              type="button"
              className={`bots-quick-pill ${hostPopoverOpen ? 'open' : ''}`}
              aria-haspopup="dialog"
              aria-expanded={hostPopoverOpen}
              onClick={() => {
                setEnginePopoverOpen(false);
                setHostPopoverOpen((v) => !v);
              }}
            >
              <span
                className={`bots-dot ${assignedNode ? (assignedNode.online ? 'ok' : 'muted') : 'ok'}`}
                aria-hidden="true"
              />
              {isServerHostNode(assignedNode) ? (
                <Server size={13} strokeWidth={1.6} />
              ) : (
                <Laptop size={13} strokeWidth={1.6} />
              )}
              <span>{assignedNode?.displayName ?? bot.hostNodeName ?? '本机'}</span>
              {assignedNode && (
                <span className="bots-quick-pill-muted mono">
                  {formatHostPathTelemetry(assignedNode)}
                </span>
              )}
              <ChevronDown size={12} strokeWidth={1.6} color="var(--ink-muted)" />
            </button>

            <AnchoredPopover
              open={hostPopoverOpen}
              origin="top left"
              className="bots-quick-popover"
              role="dialog"
              ariaLabel="切换部署节点"
            >
              <div className="bots-popover-head">
                <span>部署机器 (--on)</span>
                {onOpenMesh && (
                  <button
                    type="button"
                    className="link-btn"
                    onClick={() => {
                      setHostPopoverOpen(false);
                      onOpenMesh();
                    }}
                  >
                    管理网格节点
                  </button>
                )}
              </div>

              <div className="bots-popover-list">
                {activeNodes.length === 0 ? (
                  <div className="bots-inline-empty">当前仅本机在线，加入个人网格后可将 Bot 迁移到其他设备或常驻服务器。</div>
                ) : (
                  activeNodes.map((node) => {
                    const mobile = isMobileHostNode(node);
                    const server = isServerHostNode(node);
                    const active = node.nodeId === bot.hostNodeId;
                    return (
                      <button
                        key={node.nodeId}
                        type="button"
                        disabled={mobile || savingPatch}
                        className={`bots-popover-row ${active ? 'active' : ''}`}
                        onClick={() => void handleMigrateHost(node)}
                      >
                        <span className="bots-popover-row-main">
                          <span className={`bots-dot ${node.online ? 'ok' : 'muted'}`} aria-hidden="true" />
                          {mobile ? (
                            <Smartphone size={13} strokeWidth={1.6} />
                          ) : server ? (
                            <Server size={13} strokeWidth={1.6} />
                          ) : (
                            <Laptop size={13} strokeWidth={1.6} />
                          )}
                          <span className="bots-popover-row-copy">
                            <span className="bots-popover-row-title">{node.displayName}</span>
                            <span className="bots-popover-row-sub">
                              {formatHostRoleLabel(node)} · {formatHostOsArch(node)} · {formatHostPathTelemetry(node)}
                            </span>
                          </span>
                        </span>
                        {active && <Check size={13} strokeWidth={1.8} color="var(--accent-signal)" />}
                      </button>
                    );
                  })
                )}
              </div>
            </AnchoredPopover>
          </div>

          {/* Engine / Model / Effort Quick Bar (orca bot set parity) */}
          <div className="bots-popover-anchor" ref={engineAnchorRef}>
            <button
              ref={engineTriggerRef}
              type="button"
              className={`bots-quick-pill ${enginePopoverOpen ? 'open' : ''}`}
              aria-haspopup="dialog"
              aria-expanded={enginePopoverOpen}
              onClick={() => {
                setHostPopoverOpen(false);
                setEnginePopoverOpen((v) => !v);
              }}
            >
              <EngineLogo engine={bot.engine} size={14} />
              <span>{engineDisplayName}</span>
              <span className="bots-quick-pill-sep" aria-hidden="true">/</span>
              {bot.modelId && <ModelLogo modelId={bot.modelId} engine={bot.engine} size={12} />}
              <span className="bots-quick-pill-muted mono">
                {bot.modelId || '默认模型'}
              </span>
              {bot.effort && (
                <>
                  <span className="bots-quick-pill-sep" aria-hidden="true">·</span>
                  <span className="bots-quick-pill-muted">{bot.effort}</span>
                </>
              )}
              <ChevronDown size={12} strokeWidth={1.6} color="var(--ink-muted)" />
            </button>

            <AnchoredPopover
              open={enginePopoverOpen}
              origin="top left"
              className="bots-quick-popover wide"
              role="dialog"
              ariaLabel="配置 AI 引擎、模型与推理强度"
            >
              <div className="bots-popover-section">
                <div className="bots-popover-head">
                  <span>AI 引擎 (--agent)</span>
                  {engineItems.length > 6 && (
                    <div className="bots-search-box bots-popover-search">
                      <Search size={11} strokeWidth={1.6} color="var(--ink-muted)" />
                      <input
                        ref={engineSearchInputRef}
                        type="text"
                        value={engineFilter}
                        {...searchIme.compositionProps}
                        onBlur={() => searchIme.reset()}
                        onKeyDown={(e) => {
                          if (searchIme.handleImeKeyDown(e)) return;
                          if (e.key === 'Enter') e.preventDefault();
                        }}
                        onChange={(e) => setEngineFilter(e.target.value)}
                        placeholder="搜索引擎…"
                        aria-label="搜索引擎"
                      />
                      {engineFilter && (
                        <button
                          type="button"
                          className="bots-search-clear"
                          aria-label="清空引擎搜索"
                          onClick={() => {
                            setEngineFilter('');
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
                    <span>未找到匹配「{engineFilter.trim()}」的引擎</span>
                    <button
                      type="button"
                      className="link-btn"
                      onClick={() => {
                        setEngineFilter('');
                        engineSearchInputRef.current?.focus({ preventScroll: true });
                      }}
                    >
                      清空搜索
                    </button>
                  </div>
                ) : (
                  <div className="bots-engine-grid">
                    {filteredEngines.map((item) => {
                      const active = bot.engine === item.id;
                      return (
                        <button
                          key={item.id}
                          type="button"
                          className={`bots-engine-btn ${active ? 'active' : ''}`}
                          onClick={() => void handleQuickEngineChange(item.id)}
                        >
                          <EngineLogo engine={item.id} size={14} />
                          <span className="bots-engine-btn-name">{item.name}</span>
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>

              <div className="bots-popover-section">
                <div className="bots-popover-head">
                  <span>模型 (--model)</span>
                  {modelChoices.length > 0 && (
                    <div className="bots-search-box bots-popover-search">
                      <Search size={11} strokeWidth={1.6} color="var(--ink-muted)" />
                      <input
                        ref={modelSearchInputRef}
                        type="text"
                        value={modelFilter}
                        {...searchIme.compositionProps}
                        onBlur={() => searchIme.reset()}
                        onKeyDown={(e) => {
                          if (searchIme.handleImeKeyDown(e)) return;
                          if (e.key === 'Enter') e.preventDefault();
                        }}
                        onChange={(e) => setModelFilter(e.target.value)}
                        placeholder="搜索模型…"
                        aria-label="搜索模型"
                      />
                      {modelFilter && (
                        <button
                          type="button"
                          className="bots-search-clear"
                          aria-label="清空模型搜索"
                          onClick={() => {
                            setModelFilter('');
                            modelSearchInputRef.current?.focus({ preventScroll: true });
                          }}
                        >
                          <X size={11} strokeWidth={1.7} />
                        </button>
                      )}
                    </div>
                  )}
                </div>
                <BotModelList
                  choices={filteredModelChoices}
                  showDefaultOption={showDefaultModelRow}
                  selectedModelId={bot.modelId ?? ''}
                  engine={bot.engine}
                  emptyQuery={modelFilter}
                  onSelect={handleSelectModelFromList}
                  onClearSearch={handleClearModelFilter}
                />

                <div className="bots-memory-add-row">
                  <input
                    ref={customModelInputRef}
                    type="text"
                    className="field-input sm mono"
                    value={customModelDraft}
                    {...ime.compositionProps}
                    onBlur={() => ime.reset()}
                    onKeyDown={(e) => {
                      if (ime.handleImeKeyDown(e)) return;
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        void handleQuickModelChange(customModelDraft);
                      }
                    }}
                    onChange={(e) => setCustomModelDraft(e.target.value)}
                    placeholder="自定义模型 ID，回车生效"
                  />
                  <button
                    type="button"
                    className="btn secondary xs"
                    onClick={() => void handleQuickModelChange(customModelDraft)}
                  >
                    应用
                  </button>
                </div>
              </div>

              <div className="bots-popover-section">
                <span className="bots-popover-label">推理强度 (--effort)</span>
                <div className="bots-effort-seg" role="radiogroup" aria-label="快捷推理强度">
                  {effortChoices.map((opt) => {
                    const active = (bot.effort ?? '') === opt.value;
                    return (
                      <button
                        key={opt.value || 'default'}
                        type="button"
                        role="radio"
                        aria-checked={active}
                        className={`bots-effort-btn ${active ? 'active' : ''}`}
                        onClick={() => void handleQuickEffortChange(opt.value)}
                      >
                        {opt.name}
                      </button>
                    );
                  })}
                </div>
              </div>
            </AnchoredPopover>
          </div>
        </div>

        {/* Clean 4-Tab Bar */}
        <nav className="bots-tab-bar" role="tablist" aria-label="Bot 详情标签页">
          {tabs.map((tab) => {
            const active = activeTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                aria-label={
                  tab.decisionCount
                    ? `${tab.label}（${tab.decisionCount} 项待拍板）`
                    : undefined
                }
                title={
                  tab.decisionCount
                    ? `${tab.decisionCount} 项事项待拍板`
                    : undefined
                }
                className={`bots-tab-btn ${active ? 'active' : ''}`}
                onClick={() => setActiveTab(tab.id)}
              >
                {active && <SlidingIndicator layoutId="bot-detail-active-tab" />}
                <span>{tab.label}</span>
                {tab.decisionCount ? (
                  <span className="bt-stage-decision-pill" aria-hidden="true">
                    <span className="bt-stage-decision-dot" />
                    <span className="mono">
                      {tab.decisionCount > 99 ? '99+' : tab.decisionCount}
                    </span>
                  </span>
                ) : (
                  tab.count !== undefined && (
                    <span className="bots-tab-count mono">{tab.count}</span>
                  )
                )}
              </button>
            );
          })}
        </nav>
      </header>

      {/* Scrollable Detail Content */}
      <div className="bots-detail-scroll">
        <div className="bots-detail-inner">
          {/* TAB 1: CHATS */}
          {activeTab === 'chats' && (
            <>
              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <Home size={14} strokeWidth={1.6} />
                    <span>独立对话</span>
                  </h3>
                  <button
                    type="button"
                    className="btn secondary sm"
                    onClick={() => onOpenBotChat(bot, { forceNew: true })}
                  >
                    <Plus size={13} strokeWidth={1.6} />
                    <span>新建独立对话</span>
                  </button>
                </div>

                <div className="bots-surface">
                  <div className="bots-home-chat-card">
                    <div className="bots-home-chat-copy">
                      <div className="bots-home-chat-title">
                        <span>{homeThread ? homeThread.slug : `${bot.name} (${bot.handle})`}</span>
                      </div>
                      <p className="bots-home-chat-summary">
                        {(bot.lastSummary &&
                          summarizeNotificationText(
                            sanitizeAssistantDisplayText(bot.lastSummary),
                            { maxChars: 120 },
                          )) ||
                          (homeThread
                            ? threadLastText(homeThread)
                            : `直接与「${bot.name}」进行 1 对 1 独立对话，自动沿用它的人设、专属记忆、模型和绑定工作区。`)}
                      </p>
                      <div className="bots-home-chat-meta">
                        <span className="mono">
                          触发：{formatBotTriggerSummary(parsedConfig, bot.scheduleCron)}
                        </span>
                        <span aria-hidden="true">·</span>
                        <span>记忆：{BOT_MEMORY_SCOPE_LABELS[parsedConfig.memoryScope].label}</span>
                        {bot.lastRunAt && (
                          <>
                            <span aria-hidden="true">·</span>
                            <span className="mono">最近活动：{bot.lastRunAt}</span>
                          </>
                        )}
                      </div>
                    </div>

                    <button
                      type="button"
                      className="btn primary sm"
                      onClick={() => onOpenBotChat(bot, { threadId: homeThread?.id })}
                    >
                      <MessageSquare size={13} strokeWidth={1.6} />
                      <span>{homeThread ? '继续对话' : '进入对话'}</span>
                    </button>
                  </div>

                  <form
                    className="bots-quick-chat-form"
                    onSubmit={(e) => {
                      e.preventDefault();
                      if (ime.isComposingOrRecent()) return;
                      const text = quickMsgDraft.trim();
                      if (!text) return;
                      setQuickMsgDraft('');
                      flushComposerDrafts();
                      onOpenBotChat(bot, { threadId: homeThread?.id, initialMessage: text });
                    }}
                  >
                    <input
                      type="text"
                      className="field-input bots-quick-chat-input"
                      value={quickMsgDraft}
                      {...ime.compositionProps}
                      onKeyDown={ime.handleImeKeyDown}
                      onChange={(e) => setQuickMsgDraft(e.target.value)}
                      placeholder={`直接给「${bot.name}」发一条消息，按回车开始独立对话…`}
                      aria-label={`给 ${bot.name} 发消息`}
                    />
                    <button
                      type="submit"
                      className="btn primary sm"
                      disabled={!quickMsgDraft.trim()}
                    >
                      发送
                    </button>
                  </form>
                </div>
              </section>

              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <MessageSquare size={14} strokeWidth={1.6} />
                    <span>历史独立对话</span>
                  </h3>
                  <span className="bots-field-hint mono">{subThreads.length} 个会话</span>
                </div>

                <div className="bots-surface">
                  {subThreads.length === 0 ? (
                    <div className="bots-inline-empty">
                      暂无其他独立对话。你可以点击上方「新建独立对话」为不同任务开新会话，或在任意普通对话中输入 <code className="mono">{bot.handle}</code> 临时召唤它。
                    </div>
                  ) : (
                    subThreads.map((thread) => {
                      const isThreadRunning = Boolean(runningThreadIds?.has(thread.id));
                      return (
                        <button
                          key={thread.id}
                          type="button"
                          className={`bots-chat-row ${isThreadRunning ? 'running' : ''}`}
                          onClick={() => onOpenBotChat(bot, { threadId: thread.id })}
                        >
                          <div className="bots-chat-row-main">
                            <span className="bots-chat-row-title">{thread.slug}</span>
                            <span className="bots-chat-row-sub">{threadLastText(thread)}</span>
                          </div>
                          <div className="bots-chat-row-meta">
                            {isThreadRunning ? (
                              <span className="bots-working-badge">
                                <LoaderCircle size={10} strokeWidth={2} className="run-icon" />
                                <span>回复中</span>
                              </span>
                            ) : (
                              <span className="mono">{thread.stream.length} 条消息</span>
                            )}
                            <ChevronRight size={13} strokeWidth={1.6} />
                          </div>
                        </button>
                      );
                    })
                  )}
                </div>
              </section>
            </>
          )}

          {/* TAB 1b: BOT TODOS */}
          {activeTab === 'todos' && (
            <section className="bots-section">
              <BotTodoStagePanel
                embeddedInBotDetail
                botId={bot.id}
                bots={stableTodoBots}
                threadId={bot.threadId ?? botThreads[0]?.id ?? ''}
                selectedTodoRef={selectedBotTodoRef}
                refreshNonce={botTodoNonce}
                onSelectTodo={setSelectedBotTodoRef}
                onOpenThread={(tid) => onOpenBotChat(bot, { threadId: tid })}
                onTodosChanged={() => setBotTodoNonce((n) => n + 1)}
              />
            </section>
          )}

          {/* TAB 2: SOUL & MEMORY */}
          {activeTab === 'soul_memory' && (
            <>
              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <FileText size={14} strokeWidth={1.6} />
                    <span>人设定义 (SOUL.md)</span>
                  </h3>
                  <span className="bots-path-code mono">~/.keel/bots/{cleanHandleSlug}/SOUL.md</span>
                </div>

                <div className="bots-surface">
                  <div className="bots-surface-pad">
                    <label className="bots-field">
                      <span className="bots-field-label">
                        <span>一句话定位 (Purpose)</span>
                        <span className="bots-field-hint">列表卡片摘要</span>
                      </span>
                      <input
                        type="text"
                        className="field-input"
                        value={soulDraft.purpose}
                        {...ime.compositionProps}
                        onKeyDown={ime.handleImeKeyDown}
                        onChange={(e) => {
                          setSoulDraft((prev) => ({ ...prev, purpose: e.target.value }));
                          setSoulDirty(true);
                        }}
                        placeholder="描述这个 Bot 的核心定位与边界"
                      />
                    </label>

                    <label className="bots-field">
                      <span className="bots-field-label">
                        <span>SOUL.md 权威人设正文 (Single Source of Truth)</span>
                        <span className="bots-field-hint">
                          {diskProfile?.soulExists ? '已与磁盘文件同步' : '保存时自动写入磁盘'}
                        </span>
                      </span>
                      <textarea
                        rows={10}
                        className="field-textarea mono"
                        value={soulDraft.instructions}
                        {...ime.compositionProps}
                        onKeyDown={ime.handleImeKeyDown}
                        onChange={(e) => {
                          setSoulDraft((prev) => ({ ...prev, instructions: e.target.value }));
                          setSoulDirty(true);
                        }}
                        placeholder="# SOUL.md 人设定位、协作红线、汇报格式与禁区"
                      />
                    </label>

                    <button
                      type="button"
                      className="bots-disclosure-btn"
                      aria-expanded={legacyFieldsOpen}
                      onClick={() => setLegacyFieldsOpen((v) => !v)}
                    >
                      {legacyFieldsOpen ? (
                        <ChevronDown size={13} strokeWidth={1.6} />
                      ) : (
                        <ChevronRight size={13} strokeWidth={1.6} />
                      )}
                      <span>可选：结构化摘要字段 (Watches / Does / Reports)</span>
                    </button>

                    <CollapseRegion open={legacyFieldsOpen}>
                      <div className="bots-field-grid-3">
                        <label className="bots-field">
                          <span className="bots-field-label">关注什么 (Watches)</span>
                          <textarea
                            rows={2}
                            className="field-textarea"
                            value={soulDraft.watches}
                            {...ime.compositionProps}
                            onKeyDown={ime.handleImeKeyDown}
                            onChange={(e) => {
                              setSoulDraft((prev) => ({ ...prev, watches: e.target.value }));
                              setSoulDirty(true);
                            }}
                            placeholder="监听的仓库、服务、告警或话题"
                          />
                        </label>

                        <label className="bots-field">
                          <span className="bots-field-label">做什么 (Does)</span>
                          <textarea
                            rows={2}
                            className="field-textarea"
                            value={soulDraft.does}
                            {...ime.compositionProps}
                            onKeyDown={ime.handleImeKeyDown}
                            onChange={(e) => {
                              setSoulDraft((prev) => ({ ...prev, does: e.target.value }));
                              setSoulDirty(true);
                            }}
                            placeholder="执行步骤与高危审批约束"
                          />
                        </label>

                        <label className="bots-field">
                          <span className="bots-field-label">如何汇报 (Reports)</span>
                          <textarea
                            rows={2}
                            className="field-textarea"
                            value={soulDraft.reports}
                            {...ime.compositionProps}
                            onKeyDown={ime.handleImeKeyDown}
                            onChange={(e) => {
                              setSoulDraft((prev) => ({ ...prev, reports: e.target.value }));
                              setSoulDirty(true);
                            }}
                            placeholder="输出结构与汇报去向"
                          />
                        </label>
                      </div>
                    </CollapseRegion>
                  </div>

                  {soulDirty && (
                    <div className="bots-save-strip">
                      <span className="bots-field-hint">SOUL.md 有未保存修改</span>
                      <div className="bots-modal-footer-actions">
                        <button
                          type="button"
                          className="btn ghost xs"
                          onClick={() => {
                            const restoredSoul =
                              diskProfile?.soulExists && diskProfile.soulMd.trim()
                                ? diskProfile.soulMd
                                : parsedConfig.instructions ||
                                  composeSoulMarkdown(bot.name, parsedConfig);
                            setSoulDraft({ ...parsedConfig, instructions: restoredSoul });
                            setSoulDirty(false);
                          }}
                        >
                          还原
                        </button>
                        <button
                          type="button"
                          className="btn primary xs"
                          disabled={savingPatch}
                          onClick={() => void handleSaveSoul()}
                        >
                          {savingPatch ? '保存中…' : '保存人设'}
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              </section>

              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <Brain size={14} strokeWidth={1.6} />
                    <span>专属记忆 (MEMORY.md)</span>
                  </h3>
                  <span className="bots-path-code mono">
                    ~/.keel/bots/{cleanHandleSlug}/MEMORY.md · {memories.length} 条
                  </span>
                </div>

                <div className="bots-surface">
                  <div className="bots-memory-scope-bar">
                    <div>
                      <div className="bots-field-label">记忆范围</div>
                      <div className="bots-field-hint">
                        {BOT_MEMORY_SCOPE_LABELS[parsedConfig.memoryScope].hint}
                      </div>
                    </div>

                    <div className="seg" role="radiogroup" aria-label={`${bot.name} 记忆范围`}>
                      {(['off', 'bot_private', 'project', 'global'] as BotMemoryScope[]).map((scope) => {
                        const active = parsedConfig.memoryScope === scope;
                        return (
                          <button
                            key={scope}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            className={`seg-btn ${active ? 'on' : ''}`}
                            onClick={() => void handleMemoryScopeChange(scope)}
                          >
                            {active && <SlidingIndicator layoutId={`bot-mem-scope-${bot.id}`} />}
                            <span>{BOT_MEMORY_SCOPE_LABELS[scope].label}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <CollapseRegion open={parsedConfig.memoryScope === 'global' && repos.length > 0}>
                    <div className="bots-memory-repos-wrap">
                      <button
                        type="button"
                        className={`chip ${parsedConfig.memoryProjects === 'all' ? 'on' : ''}`}
                        onClick={() =>
                          void persistConfigPatch({ ...parsedConfig, memoryProjects: 'all' })
                        }
                      >
                        全部非隔离仓库
                      </button>
                      {repos.map((r) => {
                        const on =
                          parsedConfig.memoryProjects !== 'all' &&
                          parsedConfig.memoryProjects.includes(r.id);
                        return (
                          <button
                            key={r.id}
                            type="button"
                            className={`chip ${on ? 'on' : ''} ${r.firewall ? 'locked' : ''}`}
                            disabled={Boolean(r.firewall)}
                            title={r.firewall ? `${r.name} 已开启记忆隔离` : undefined}
                            onClick={() => void handleToggleMemoryProject(r.id)}
                          >
                            {r.firewall && <Lock size={11} strokeWidth={1.6} />}
                            <span>{r.name}</span>
                          </button>
                        );
                      })}
                    </div>
                  </CollapseRegion>

                  {/* Add persistent memory form */}
                  <form className="bots-memory-add-form" onSubmit={(e) => void handleAddMemory(e)}>
                    <div className="bots-memory-add-row">
                      <select
                        className="bots-memory-tier-select"
                        value={memoryTierDraft}
                        onChange={(e) => setMemoryTierDraft(e.target.value as MemoryTier)}
                        aria-label="记忆层级"
                      >
                        <option value="L1">L1 硬性规则</option>
                        <option value="L2">L2 工作偏好</option>
                        <option value="L3">L3 项目经验</option>
                      </select>

                      <input
                        type="text"
                        className="field-input"
                        value={memoryTextDraft}
                        {...ime.compositionProps}
                        onKeyDown={ime.handleImeKeyDown}
                        onChange={(e) => setMemoryTextDraft(e.target.value)}
                        placeholder={`为 ${bot.name} 添加一条持久记忆，例如：生产容器重启前必须先快照日志`}
                      />

                      <input
                        type="text"
                        className="field-input"
                        value={memoryTagDraft}
                        {...ime.compositionProps}
                        onKeyDown={ime.handleImeKeyDown}
                        onChange={(e) => setMemoryTagDraft(e.target.value)}
                        placeholder="标签（空格分隔）"
                      />

                      <button
                        type="submit"
                        className="btn primary sm"
                        disabled={addingMemory || !memoryTextDraft.trim()}
                      >
                        <Plus size={13} strokeWidth={1.6} />
                        <span>写入记忆</span>
                      </button>
                    </div>
                  </form>

                  {/* Live persistent memory items */}
                  <div className="bots-memory-list">
                    {loadingMemories && memories.length === 0 ? (
                      <div className="bots-inline-empty">正在读取该 Bot 的持久记忆…</div>
                    ) : memories.length === 0 ? (
                      <div className="bots-inline-empty">
                        尚未记录专属记忆。对话中沉淀的经验或上方手动写入的规则会持久保存在该 Bot 的 MEMORY.md 中。
                      </div>
                    ) : (
                      memories.map((item) => (
                        <div
                          key={item.id}
                          className={`bots-memory-item ${item.enabled ? '' : 'disabled'}`}
                        >
                          <button
                            type="button"
                            role="switch"
                            aria-checked={item.enabled}
                            aria-label={item.enabled ? '停用该记忆' : '启用该记忆'}
                            className={`switch ${item.enabled ? 'on' : ''}`}
                            onClick={() => void handleToggleMemoryItem(item)}
                          >
                            <span />
                          </button>

                          <div className="bots-memory-item-body">
                            <div className="bots-memory-item-text">{item.text}</div>
                            <div className="bots-memory-item-meta">
                              <span className="bots-tier-tag mono">{formatMemoryTier(item.tier)}</span>
                              {item.sourceRepo && <span className="mono">{item.sourceRepo}</span>}
                              {(item.tags ?? []).map((tag) => (
                                <span key={tag} className="bots-cap-pill">
                                  #{tag}
                                </span>
                              ))}
                            </div>
                          </div>

                          <button
                            type="button"
                            className="icon-btn xs danger"
                            title="删除记忆"
                            aria-label="删除记忆"
                            onClick={() => void handleDeleteMemoryItem(item.id)}
                          >
                            <Trash size={12} strokeWidth={1.6} />
                          </button>
                        </div>
                      ))
                    )}
                  </div>
                </div>
              </section>
            </>
          )}

          {/* TAB 3: AUTOMATIONS */}
          {activeTab === 'automations' && (
            <>
              {isCircuitOpen && (
                <section className="bots-section">
                  <div className="bt-close-guard-banner" role="alert">
                    <div className="bt-close-guard-copy">
                      <CircleAlert size={14} strokeWidth={1.8} />
                      <span>
                        该 Bot 定时巡检已连续失败 {Math.max(3, diskProfile?.consecutiveFailures ?? 3)}{' '}
                        次并自动熔断（circuit_open），已暂停后续自动调度以避免持续消耗 Token。
                      </span>
                    </div>
                    <div className="bt-close-guard-actions">
                      <button
                        type="button"
                        className="btn secondary xs"
                        disabled={recoveringCircuit}
                        onClick={() => void handleRecoverCircuitBreaker()}
                      >
                        <RotateCw size={11} strokeWidth={1.8} />
                        <span>{recoveringCircuit ? '恢复中…' : '恢复调度'}</span>
                      </button>
                    </div>
                  </div>
                </section>
              )}

              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <Clock size={14} strokeWidth={1.6} />
                    <span>触发规则 (Automations)</span>
                  </h3>
                  <span className="bots-field-hint mono">
                    {formatBotTriggerSummary(autoDraft, bot.scheduleCron)}
                  </span>
                </div>

                <div className="bots-surface">
                  <div className="bots-surface-pad">
                    <div className="bots-section-head">
                      <span className="bots-field-label">触发模式</span>
                      <div className="seg" role="radiogroup" aria-label="自动化触发模式">
                        {(
                          [
                            ['manual', '手动 / @唤醒'],
                            ['schedule', '定时计划'],
                            ['event', '事件触发'],
                          ] as ReadonlyArray<[BotTriggerKind, string]>
                        ).map(([kind, label]) => {
                          const active = autoDraft.triggerKind === kind;
                          return (
                            <button
                              key={kind}
                              type="button"
                              role="radio"
                              aria-checked={active}
                              className={`seg-btn ${active ? 'on' : ''}`}
                              onClick={() => {
                                setAutoDraft((prev) => ({ ...prev, triggerKind: kind }));
                                setAutoDirty(true);
                              }}
                            >
                              {active && <SlidingIndicator layoutId={`bot-auto-kind-${bot.id}`} />}
                              <span>{label}</span>
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    <CollapseRegion open={autoDraft.triggerKind === 'schedule'}>
                      <div className="bots-field">
                        <div className="bots-preset-row">
                          {BOT_SCHEDULE_PRESETS.map((p) => (
                            <button
                              key={p.id}
                              type="button"
                              className={`chip ${autoDraft.schedulePreset === p.id ? 'on' : ''}`}
                              onClick={() => handleSchedulePresetDraft(p.id)}
                            >
                              {p.label}
                            </button>
                          ))}
                        </div>

                        <div className="bots-schedule-detail-row">
                          {(autoDraft.schedulePreset === 'daily' ||
                            autoDraft.schedulePreset === 'weekdays' ||
                            autoDraft.schedulePreset === 'weekly') && (
                            <input
                              type="time"
                              className="bots-time-input mono"
                              value={autoDraft.scheduleTime}
                              onChange={(e) => {
                                const nextTime = e.target.value;
                                const cron = buildCronFromPreset(
                                  autoDraft.schedulePreset,
                                  nextTime,
                                  autoDraft.scheduleDay,
                                  autoDraft.scheduleCron,
                                );
                                setAutoDraft((prev) => ({
                                  ...prev,
                                  scheduleTime: nextTime,
                                  scheduleCron: cron,
                                }));
                                setAutoDirty(true);
                              }}
                              aria-label="定时执行时间"
                            />
                          )}

                          {autoDraft.schedulePreset === 'weekly' && (
                            <select
                              className="bots-time-input"
                              value={autoDraft.scheduleDay}
                              onChange={(e) => {
                                const nextDay = Number(e.target.value);
                                const cron = buildCronFromPreset(
                                  autoDraft.schedulePreset,
                                  autoDraft.scheduleTime,
                                  nextDay,
                                  autoDraft.scheduleCron,
                                );
                                setAutoDraft((prev) => ({
                                  ...prev,
                                  scheduleDay: nextDay,
                                  scheduleCron: cron,
                                }));
                                setAutoDirty(true);
                              }}
                              aria-label="每周执行星期"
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
                            value={autoDraft.scheduleCron}
                            {...ime.compositionProps}
                            onKeyDown={ime.handleImeKeyDown}
                            onChange={(e) => {
                              setAutoDraft((prev) => ({
                                ...prev,
                                schedulePreset: 'custom',
                                scheduleCron: e.target.value,
                              }));
                              setAutoDirty(true);
                            }}
                            placeholder="5 段 Cron 表达式，例如 */15 * * * *"
                          />
                        </div>

                        <label className="bots-field">
                          <span className="bots-field-label">
                            <span>执行时区 (IANA Timezone)</span>
                            <span className="bots-field-hint">
                              桌面端与远端 SuperNode 统一按此时区解析 Cron，消除本地/UTC 漂移
                            </span>
                          </span>
                          <input
                            type="text"
                            list={`bot-tz-list-${bot.id}`}
                            className="field-input mono"
                            value={autoDraft.timezone ?? ''}
                            {...ime.compositionProps}
                            onKeyDown={ime.handleImeKeyDown}
                            onChange={(e) => {
                              setAutoDraft((prev) => ({ ...prev, timezone: e.target.value }));
                              setAutoDirty(true);
                            }}
                            placeholder={detectBrowserTimezone()}
                          />
                          <datalist id={`bot-tz-list-${bot.id}`}>
                            {COMMON_IANA_TIMEZONES.map((tz) => (
                              <option key={tz} value={tz} />
                            ))}
                          </datalist>
                        </label>
                      </div>
                    </CollapseRegion>

                    <CollapseRegion open={autoDraft.triggerKind === 'event'}>
                      <div className="bots-event-grid">
                        {BOT_EVENT_TRIGGER_OPTIONS.map((ev) => {
                          const on = autoDraft.eventTriggers.includes(ev.id);
                          return (
                            <button
                              key={ev.id}
                              type="button"
                              className={`bots-event-opt ${on ? 'on' : ''}`}
                              aria-pressed={on}
                              onClick={() => {
                                setAutoDraft((prev) => ({
                                  ...prev,
                                  eventTriggers: on
                                    ? prev.eventTriggers.filter((id) => id !== ev.id)
                                    : [...prev.eventTriggers, ev.id],
                                }));
                                setAutoDirty(true);
                              }}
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

                    <label className="bots-field">
                      <span className="bots-field-label">
                        <span>预检命令 (--precheck，可选)</span>
                        <span className="bots-field-hint">
                          仅定时执行前运行，返回 0 继续，非 0 跳过；手动「立即运行」会绕过预检
                        </span>
                      </span>
                      <input
                        type="text"
                        className="field-input mono"
                        value={autoDraft.precheckCmd}
                        {...ime.compositionProps}
                        onKeyDown={ime.handleImeKeyDown}
                        onChange={(e) => {
                          setAutoDraft((prev) => ({ ...prev, precheckCmd: e.target.value }));
                          setAutoDirty(true);
                        }}
                        placeholder="例如：gh pr list --json number -q '.[0].number'"
                      />
                    </label>

                    <div className="bots-field-grid-2">
                      <div className="bots-field">
                        <span className="bots-field-label">运行会话 (--runs-in)</span>
                        <div className="seg" role="radiogroup" aria-label="自动化运行会话">
                          {BOT_RUNS_IN_OPTIONS.map((opt) => {
                            const active = autoDraft.runsIn === opt.id;
                            return (
                              <button
                                key={opt.id}
                                type="button"
                                role="radio"
                                aria-checked={active}
                                className={`seg-btn ${active ? 'on' : ''}`}
                                onClick={() => {
                                  setAutoDraft((prev) => ({ ...prev, runsIn: opt.id as BotRunsIn }));
                                  setAutoDirty(true);
                                }}
                              >
                                {active && <SlidingIndicator layoutId={`bot-runs-in-${bot.id}`} />}
                                <span>{opt.label}</span>
                              </button>
                            );
                          })}
                        </div>
                      </div>

                      <div className="bots-field">
                        <span className="bots-field-label">结果送达 (--results-to)</span>
                        <div className="seg" role="radiogroup" aria-label="自动化结果送达">
                          {BOT_RESULTS_TO_OPTIONS.map((opt) => {
                            const active = autoDraft.resultsTo === opt.id;
                            return (
                              <button
                                key={opt.id}
                                type="button"
                                role="radio"
                                aria-checked={active}
                                className={`seg-btn ${active ? 'on' : ''}`}
                                onClick={() => {
                                  setAutoDraft((prev) => ({
                                    ...prev,
                                    resultsTo: opt.id as BotResultsTo,
                                  }));
                                  setAutoDirty(true);
                                }}
                              >
                                {active && <SlidingIndicator layoutId={`bot-results-to-${bot.id}`} />}
                                <span>{opt.label}</span>
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    </div>
                  </div>

                  {autoDirty && (
                    <div className="bots-save-strip">
                      <span className="bots-field-hint">自动化规则有未保存修改</span>
                      <div className="bots-modal-footer-actions">
                        <button
                          type="button"
                          className="btn ghost xs"
                          onClick={() => {
                            setAutoDraft(parsedConfig);
                            setAutoDirty(false);
                          }}
                        >
                          还原
                        </button>
                        <button
                          type="button"
                          className="btn primary xs"
                          disabled={savingPatch}
                          onClick={() => void handleSaveAutomations()}
                        >
                          {savingPatch ? '保存中…' : '保存规则'}
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              </section>

              <section className="bots-section">
                <h3 className="bots-section-title">最近一次执行</h3>
                <div className="bots-surface">
                  <div className="bots-run-summary-bar">
                    <div className="bots-home-chat-copy">
                      <div className="bots-home-chat-meta">
                        <span className="mono">{bot.lastRunAt || '尚未运行'}</span>
                        <span aria-hidden="true">·</span>
                        <span>目标主机：{bot.hostNodeName}</span>
                      </div>
                      <p className="bots-home-chat-summary">
                        {(bot.lastSummary &&
                          summarizeNotificationText(
                            sanitizeAssistantDisplayText(bot.lastSummary),
                            { maxChars: 120 },
                          )) ||
                          '点击右侧「立即运行」可在当前部署机器上发起一次即时测试运行。'}
                      </p>
                    </div>
                    <button
                      type="button"
                      className="btn secondary sm"
                      disabled={running}
                      onClick={() => void onRunBot(bot)}
                    >
                      {running ? (
                        <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" />
                      ) : (
                        <Play size={13} strokeWidth={1.6} />
                      )}
                      <span>{running ? '运行中…' : '立即运行'}</span>
                    </button>
                  </div>
                </div>
              </section>
            </>
          )}

          {/* TAB 4: HOST & TOOLS */}
          {activeTab === 'host_tools' && (
            <>
              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <Server size={14} strokeWidth={1.6} />
                    <span>部署机器 (--on)</span>
                  </h3>
                  {onOpenMesh && (
                    <button type="button" className="btn ghost xs" onClick={onOpenMesh}>
                      <Globe size={12} strokeWidth={1.6} />
                      <span>查看设备网格</span>
                    </button>
                  )}
                </div>

                <div className="bots-surface">
                  <div className="bots-surface-pad">
                    {assignedNode && (
                      <div className="bots-home-chat-copy">
                        <div className="bots-home-chat-title">
                          <span className={`bots-dot ${assignedNode.online ? 'ok' : 'muted'}`} aria-hidden="true" />
                          <span>{assignedNode.displayName}</span>
                          <span className="bots-field-hint">{formatHostRoleLabel(assignedNode)}</span>
                        </div>
                        <div className="bots-home-chat-meta">
                          <span className="mono">{formatHostOsArch(assignedNode)}</span>
                          <span aria-hidden="true">·</span>
                          <span className="mono">{formatHostPathTelemetry(assignedNode)}</span>
                          {assignedNode.isSelf && meshStatus?.selfCapabilities && (
                            <>
                              <span aria-hidden="true">·</span>
                              <span className="bots-home-chat-meta">
                                <HardDrive size={11} strokeWidth={1.6} />
                                <span className="mono">
                                  可用磁盘 {meshStatus.selfCapabilities.freeDiskGb} GB（缓存预算{' '}
                                  {meshStatus.selfCapabilities.diskBudgetGb} GB）
                                </span>
                              </span>
                            </>
                          )}
                        </div>
                        {assignedNode.capabilities.length > 0 && (
                          <div className="bots-host-caps">
                            {assignedNode.capabilities.map((cap) => (
                              <span key={cap} className="bots-cap-pill mono">
                                {cap}
                              </span>
                            ))}
                          </div>
                        )}
                      </div>
                    )}

                    <div className="bots-field">
                      <span className="bots-field-label">切换或迁移部署机器</span>
                      <div className="bots-host-grid" role="radiogroup" aria-label="迁移 Bot 部署机器">
                        {activeNodes.map((node) => {
                          const mobile = isMobileHostNode(node);
                          const server = isServerHostNode(node);
                          const active = node.nodeId === bot.hostNodeId;
                          const engineCaps = detectEngineCapabilityTokens(node);
                          return (
                            <button
                              key={node.nodeId}
                              type="button"
                              role="radio"
                              aria-checked={active}
                              disabled={mobile || savingPatch}
                              className={`bots-host-card ${active ? 'active' : ''}`}
                              onClick={() => void handleMigrateHost(node)}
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
                                {active && (
                                  <Check size={13} strokeWidth={1.8} color="var(--accent-signal)" />
                                )}
                              </div>
                              <div className="bots-host-card-meta">
                                <span>{formatHostRoleLabel(node)}</span>
                                <span aria-hidden="true">·</span>
                                <span className="mono">{formatHostOsArch(node)}</span>
                                <span aria-hidden="true">·</span>
                                <span className="mono">{formatHostPathTelemetry(node)}</span>
                              </div>
                              {!mobile && engineCaps.length > 0 && (
                                <div className="bots-host-caps">
                                  {engineCaps.slice(0, 5).map((cap) => (
                                    <span key={cap} className="bots-cap-pill mono">
                                      {cap}
                                    </span>
                                  ))}
                                </div>
                              )}
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  </div>
                </div>
              </section>

              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <Shield size={14} strokeWidth={1.6} />
                    <span>权限审批策略 (Shell / 改文件)</span>
                  </h3>
                  <div className="seg" role="radiogroup" aria-label="Bot 权限审批策略">
                    {(['auto', 'guard_destructive', 'ask_all'] as BotPermissionMode[]).map((mode) => {
                      const active = parsedConfig.permissionMode === mode;
                      return (
                        <button
                          key={mode}
                          type="button"
                          role="radio"
                          aria-checked={active}
                          disabled={savingPatch}
                          className={`seg-btn ${active ? 'on' : ''}`}
                          onClick={() => void handlePermissionModeChange(mode)}
                        >
                          {active && <SlidingIndicator layoutId={`bot-detail-perm-${bot.id}`} />}
                          <span>{BOT_PERMISSION_MODE_LABELS[mode].shortLabel}</span>
                        </button>
                      );
                    })}
                  </div>
                </div>
                <div className="bots-surface">
                  <div className="bots-surface-pad">
                    <p className="bots-section-sub">
                      {BOT_PERMISSION_MODE_LABELS[parsedConfig.permissionMode].hint}
                    </p>
                  </div>
                </div>
              </section>

              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <Folder size={14} strokeWidth={1.6} />
                    <span>绑定工作区 (--worktree)</span>
                  </h3>
                  <span className="bots-field-hint mono">已绑定 {parsedConfig.boundRepos.length} 个</span>
                </div>

                <div className="bots-surface">
                  <div className="bots-surface-pad">
                    {repos.length === 0 ? (
                      <p className="bots-section-sub">
                        尚未打开任何代码仓库。在左侧栏打开本地项目后，可在此绑定给该 Bot 接管。
                      </p>
                    ) : (
                      <div className="bots-preset-row">
                        {repos.map((r) => {
                          const on = parsedConfig.boundRepos.includes(r.id);
                          return (
                            <button
                              key={r.id}
                              type="button"
                              className={`chip ${on ? 'on' : ''}`}
                              aria-pressed={on}
                              title={r.path}
                              onClick={() => void handleToggleBoundRepo(r.id)}
                            >
                              <Folder size={12} strokeWidth={1.6} />
                              <span>{r.name}</span>
                              {r.defaultBranch && <span className="bots-field-hint mono">{r.defaultBranch}</span>}
                              {on && <Check size={11} strokeWidth={1.8} />}
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                </div>
              </section>

              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <Wrench size={14} strokeWidth={1.6} />
                    <span>专属 MCP 工具 (bot tools)</span>
                  </h3>
                  <span className="bots-field-hint">
                    仅该 Bot 独享的 MCP 服务，默认同时继承宿主 AI 引擎的全局工具
                  </span>
                </div>

                <div className="bots-surface">
                  <form className="bots-memory-add-form" onSubmit={(e) => void handleAddMcpTool(e)}>
                    <div className="bots-memory-add-row">
                      <input
                        type="text"
                        className="field-input"
                        value={toolNameDraft}
                        {...ime.compositionProps}
                        onKeyDown={ime.handleImeKeyDown}
                        onChange={(e) => setToolNameDraft(e.target.value)}
                        placeholder="工具名（可选，如 linear / notion）"
                      />
                      <input
                        type="text"
                        className="field-input mono"
                        value={toolSourceDraft}
                        {...ime.compositionProps}
                        onKeyDown={ime.handleImeKeyDown}
                        onChange={(e) => setToolSourceDraft(e.target.value)}
                        placeholder="MCP URL (https://...) 或命令 (npx -y @notionhq/notion-mcp-server)"
                      />
                      <button
                        type="submit"
                        className="btn primary sm"
                        disabled={!toolSourceDraft.trim() || savingPatch}
                      >
                        <Plus size={13} strokeWidth={1.6} />
                        <span>添加工具</span>
                      </button>
                    </div>
                  </form>

                  {parsedConfig.mcpTools.length === 0 ? (
                    <div className="bots-inline-empty">
                      尚未挂载专属 MCP 工具。支持直接填写远程 MCP URL 或本地 stdio 启动命令。
                    </div>
                  ) : (
                    parsedConfig.mcpTools.map((tool) => (
                      <div key={tool.id} className="bots-tool-row">
                        <div className="bots-tool-main">
                          <div className="bots-tool-title-line">
                            {tool.kind === 'url' ? (
                              <Plug size={13} strokeWidth={1.6} />
                            ) : (
                              <Terminal size={13} strokeWidth={1.6} />
                            )}
                            <span className="bots-tool-name">{tool.name}</span>
                            <span className="bots-tier-tag mono">
                              {tool.kind === 'url' ? 'HTTP MCP' : 'STDIO'}
                            </span>
                          </div>
                          <span className="bots-tool-source mono">{tool.source}</span>
                        </div>

                        <div className="bots-tool-actions">
                          <button
                            type="button"
                            role="switch"
                            aria-checked={tool.enabled}
                            aria-label={tool.enabled ? `停用 ${tool.name}` : `启用 ${tool.name}`}
                            className={`switch ${tool.enabled ? 'on' : ''}`}
                            onClick={() => void handleToggleMcpTool(tool.id)}
                          >
                            <span />
                          </button>
                          <button
                            type="button"
                            className="icon-btn xs danger"
                            title={`移除 ${tool.name}`}
                            aria-label={`移除 ${tool.name}`}
                            onClick={() => void handleRemoveMcpTool(tool.id)}
                          >
                            <Trash size={12} strokeWidth={1.6} />
                          </button>
                        </div>
                      </div>
                    ))
                  )}
                </div>
              </section>

              <section className="bots-section">
                <div className="bots-section-head">
                  <h3 className="bots-section-title">
                    <Cpu size={14} strokeWidth={1.6} />
                    <span>专属技能 (Skills)</span>
                  </h3>
                </div>

                <div className="bots-surface">
                  <div className="bots-surface-pad">
                    <form className="bots-memory-add-row" onSubmit={(e) => void handleAddSkill(e)}>
                      <input
                        type="text"
                        className="field-input"
                        value={skillDraft}
                        {...ime.compositionProps}
                        onKeyDown={ime.handleImeKeyDown}
                        onChange={(e) => setSkillDraft(e.target.value)}
                        placeholder="添加技能标识或工作流（如 security-audit / docker-ops）"
                      />
                      <button
                        type="submit"
                        className="btn secondary sm"
                        disabled={!skillDraft.trim() || savingPatch}
                      >
                        <Plus size={13} strokeWidth={1.6} />
                        <span>添加</span>
                      </button>
                    </form>

                    {parsedConfig.skills.length > 0 ? (
                      <div className="bots-skill-chips">
                        {parsedConfig.skills.map((skill) => (
                          <span key={skill} className="bots-skill-tag">
                            <span>{skill}</span>
                            <button
                              type="button"
                              className="bots-skill-del"
                              aria-label={`移除技能 ${skill}`}
                              onClick={() => void handleRemoveSkill(skill)}
                            >
                              <X size={11} strokeWidth={1.6} />
                            </button>
                          </span>
                        ))}
                      </div>
                    ) : (
                      <span className="bots-field-hint">暂无技能标签</span>
                    )}
                  </div>
                </div>
              </section>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

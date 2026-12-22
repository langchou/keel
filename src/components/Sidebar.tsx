import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  Archive,
  Blocks,
  BotMessageSquare,
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  Copy,
  Download,
  FolderPlus,
  GitFork,
  Globe,
  Home,
  Laptop,
  LoaderCircle,
  Lock,
  MessageCircle,
  MessageCircleQuestion,
  MessageSquare,
  MoreHorizontal,
  Pencil,
  Pin,
  Plus,
  Search,
  Server,
  Sliders,
  SquarePen,
  Trash,
  Waypoints,
  X,
} from 'kubai-icons-react/line';
import { GLOBAL_SPACE_ID } from '../data/seed';
import { useImeGuard } from '../lib/ime';
import { ipc } from '../lib/ipc';
import type {
  EngineId,
  ProjectRun,
  RemoteHostStatus,
  RepoWorkspace,
  SharedBotRecord,
  ThreadFlagsRecord,
} from '../types/ipc';
import { AnchoredPopover } from './motion/Overlays';
import { CollapseRegion } from './motion/CollapseRegion';
import { KeelDinoAvatar } from './KeelDinoAvatar';
import { KeelMascotSvg } from './KeelMascotPet';
import { SidebarStatusFilterBar, type SidebarThreadFilter } from './TriageInboxPopover';
import { ENGINE_META, EngineLogo, SessionTitle } from './VendorLogo';
import { isNativeMascotBot } from '../lib/mascotIpc';
import {
  SIDEBAR_BOT_CHATS_COLLAPSED_KEY,
  SIDEBAR_BOTS_SECTION_COLLAPSED_KEY,
  SIDEBAR_FREE_SPACE_COLLAPSED_KEY,
  SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY,
  buildQueryFilteredBotEntries,
  buildRegisteredBotHandleSignature,
  computeRunningBotIds,
  computeSidebarStatusCounts,
  filterBotEntriesByStatus,
  groupSidebarBotThreads,
  hasUnresolvedProductDecision,
  isDelegatedProjectSession as isDelegatedProjectSessionCore,
  isSidebarThreadAttention,
  isSidebarThreadFailed,
  isSidebarThreadRunning,
  isSidebarThreadWaitingReply,
  isVisibleSidebarThread,
  parseRegisteredBotHandleSignature,
  readStoredBooleanFlag,
  readStoredBooleanMap,
  resolveSidebarBotHeaderCount,
  resolveSidebarBotsPaneMode,
  resolveSidebarHeaderRunningCount,
  resolveSidebarThreadDisplayTitle,
  writeStoredBooleanFlag,
  writeStoredBooleanMap,
} from '../lib/sidebarBots';
import '../styles/sidebar-orca.css';

export type MainView = 'home' | 'chat' | 'bots' | 'mesh' | 'agents' | 'extensions' | 'settings';

const BOT_EXTRA_SESSIONS_PREVIEW = 5;

export interface SidebarProps {
  sideCollapsed: boolean;
  mobileSideOpen: boolean;
  mainView: MainView;
  activeRepo: string;
  activeProjId: string;
  /** Monotonic counter incremented atomically on every full bootstrapState hydration (cold start, host switch, replay gap). */
  bootstrapSeq?: number;
  modKey?: '⌘' | 'Ctrl';
  globalChats: ProjectRun[];
  repos: RepoWorkspace[];
  projects: ProjectRun[];
  expandedRepos: Record<string, boolean>;
  seenSessions: Record<string, boolean>;
  runningThreadIds?: ReadonlySet<string>;
  decisionThreadIds?: ReadonlySet<string>;
  decisionBotIds?: ReadonlySet<string>;
  todoDecisionCountByThreadId?: ReadonlyMap<string, number>;
  todoDecisionCountByBotId?: ReadonlyMap<string, number>;
  failedThreadIds?: ReadonlySet<string>;
  childStatsByParent?: Record<string, { total: number; active: number; waiting: number }>;
  onSetMainView: (view: MainView) => void;
  onCloseMobile: () => void;
  onStartNewChat: (repoOverride?: string) => void;
  onSwitchProject: (targetId: string, targetRepo?: string) => void;
  onToggleRepoExpand: (repoId: string) => void;
  onOpenRepoMenu: (repoId: string, x: number, y: number) => void;
  onOpenRepoModal: () => void;
  onDeleteThread?: (threadId: string) => void;
  onRenameThread?: (threadId: string, nextTitle: string) => void;
  threadFlags?: Record<string, ThreadFlagsRecord>;
  onTogglePinThread?: (threadId: string) => void;
  onToggleArchiveThread?: (threadId: string) => void;
  onExportThread?: (threadId: string, format: 'markdown' | 'json') => void;
  onDropFolderToAddRepo?: (folderPath: string) => void;
  activeHostId?: string | null;
  remoteHosts?: RemoteHostStatus[];
  switchingHost?: boolean;
  onSwitchHost?: (hostId: string | null) => void;
  onOpenRemoteSettings?: () => void;
  meshInitialized?: boolean;
  meshOnlineCount?: number;
  sharedBotsOnlineCount?: number;
  /** Unified Bots list rendered inline in the sidebar (optional for backwards compatibility). */
  bots?: SharedBotRecord[];
  runningBotIds?: ReadonlySet<string>;
  activeBotId?: string | null;
  onOpenBots?: () => void;
  onSelectBot?: (botId: string) => void;
  onOpenBotChat?: (
    bot: SharedBotRecord,
    opts?: { threadId?: string; forceNew?: boolean },
  ) => void;
  onCreateBot?: () => void;
}

export function isDelegatedProjectSession(p: ProjectRun): boolean {
  return isDelegatedProjectSessionCore(p, GLOBAL_SPACE_ID);
}

export function isVisibleThread(
  p: ProjectRun,
  registeredBotHandleKeys?: ReadonlySet<string>,
): boolean {
  return isVisibleSidebarThread(p, registeredBotHandleKeys, GLOBAL_SPACE_ID);
}

function resolveThreadEngine(p: ProjectRun): EngineId | null {
  if (p.acpEngine) return p.acpEngine;
  if (p.delegatedEngine) return p.delegatedEngine;
  for (let i = p.stream.length - 1; i >= 0; i -= 1) {
    const item = p.stream[i];
    if (item.type === 'assistant' && item.engine) {
      return item.engine;
    }
  }
  return null;
}

function formatQuietTime(raw?: string | null): string | null {
  const clean = raw?.trim();
  if (!clean) return null;
  if (/^\d{4}-\d{2}-\d{2}/.test(clean)) {
    const ts = Date.parse(clean);
    if (!Number.isNaN(ts)) {
      const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
      if (diffSec < 60) return '刚刚';
      const diffMin = Math.floor(diffSec / 60);
      if (diffMin < 60) return `${diffMin}分钟`;
      const diffHour = Math.floor(diffMin / 60);
      if (diffHour < 24) return `${diffHour}小时`;
      const diffDay = Math.floor(diffHour / 24);
      if (diffDay < 30) return `${diffDay}天`;
      const d = new Date(ts);
      return `${d.getMonth() + 1}/${d.getDate()}`;
    }
  }
  return clean;
}

function resolveThreadQuietTime(p: ProjectRun): string | null {
  for (let i = p.stream.length - 1; i >= 0; i -= 1) {
    const item = p.stream[i];
    if ('time' in item && item.time) {
      const formatted = formatQuietTime(item.time);
      if (formatted) return formatted;
    }
  }
  return null;
}

function compactHostLabel(hostNodeName?: string | null): string {
  const clean = hostNodeName?.trim();
  if (!clean) return '本机';
  const head = clean.split(/\s*·\s*/)[0]?.trim();
  return head || clean;
}

function botStatusMeta(status: string): { label: string; tone: 'ok' | 'run' | 'warn' | 'muted' } {
  const s = status.toLowerCase();
  if (s === 'running') return { label: '运行中', tone: 'run' };
  if (s === 'online' || s === 'active') return { label: '在线', tone: 'ok' };
  if (s === 'paused') return { label: '已暂停', tone: 'warn' };
  if (s === 'offline') return { label: '离线', tone: 'muted' };
  return { label: '待命', tone: 'muted' };
}

function isBotOnline(bot: SharedBotRecord): boolean {
  const s = bot.status.toLowerCase();
  return s === 'online' || s === 'running' || s === 'active';
}

export function Sidebar({
  sideCollapsed,
  mobileSideOpen,
  mainView,
  activeRepo,
  activeProjId,
  bootstrapSeq = 0,
  modKey = '⌘',
  globalChats,
  repos,
  projects,
  expandedRepos,
  seenSessions,
  runningThreadIds,
  decisionThreadIds,
  decisionBotIds,
  todoDecisionCountByThreadId,
  todoDecisionCountByBotId,
  failedThreadIds,
  childStatsByParent,
  onSetMainView,
  onCloseMobile,
  onStartNewChat,
  onSwitchProject,
  onToggleRepoExpand,
  onOpenRepoMenu,
  onOpenRepoModal,
  onDeleteThread,
  onRenameThread,
  threadFlags = {},
  onTogglePinThread,
  onToggleArchiveThread,
  onExportThread,
  onDropFolderToAddRepo,
  activeHostId = null,
  remoteHosts = [],
  switchingHost = false,
  onSwitchHost,
  onOpenRemoteSettings,
  meshInitialized = false,
  meshOnlineCount = 0,
  sharedBotsOnlineCount = 0,
  bots,
  runningBotIds,
  activeBotId = null,
  onOpenBots,
  onSelectBot,
  onOpenBotChat,
  onCreateBot,
}: SidebarProps) {
  const [hostMenuOpen, setHostMenuOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [statusFilter, setStatusFilter] = useState<SidebarThreadFilter>('all');
  const [fallbackBots, setFallbackBots] = useState<SharedBotRecord[]>([]);
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const [archivedExpanded, setArchivedExpanded] = useState(false);
  const [botsSectionCollapsed, setBotsSectionCollapsed] = useState<boolean>(() =>
    readStoredBooleanFlag(SIDEBAR_BOTS_SECTION_COLLAPSED_KEY),
  );
  const [freeSpaceCollapsed, setFreeSpaceCollapsed] = useState<boolean>(() =>
    readStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY),
  );
  const [projectsSectionCollapsed, setProjectsSectionCollapsed] = useState<boolean>(() =>
    readStoredBooleanFlag(SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY),
  );
  const [collapsedBotChats, setCollapsedBotChats] = useState<Record<string, boolean>>(() =>
    readStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY),
  );
  const [expandedMoreBotSessions, setExpandedMoreBotSessions] = useState<Record<string, boolean>>({});
  const [dragFolderOver, setDragFolderOver] = useState(false);

  const toggleBotsSectionCollapsed = () => {
    setBotsSectionCollapsed((prev) => {
      const next = !prev;
      writeStoredBooleanFlag(SIDEBAR_BOTS_SECTION_COLLAPSED_KEY, next);
      return next;
    });
  };

  const toggleFreeSpaceCollapsed = () => {
    setFreeSpaceCollapsed((prev) => {
      const next = !prev;
      writeStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, next);
      return next;
    });
  };

  const toggleProjectsSectionCollapsed = () => {
    setProjectsSectionCollapsed((prev) => {
      const next = !prev;
      writeStoredBooleanFlag(SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY, next);
      return next;
    });
  };

  const expandFreeSpaceSection = () => {
    setFreeSpaceCollapsed((prev) => {
      if (!prev) return prev;
      writeStoredBooleanFlag(SIDEBAR_FREE_SPACE_COLLAPSED_KEY, false);
      return false;
    });
  };

  const expandProjectsSection = () => {
    setProjectsSectionCollapsed((prev) => {
      if (!prev) return prev;
      writeStoredBooleanFlag(SIDEBAR_PROJECTS_SECTION_COLLAPSED_KEY, false);
      return false;
    });
  };

  const toggleBotChatCollapsed = (botId: string) => {
    setCollapsedBotChats((prev) => {
      const next = { ...prev, [botId]: !prev[botId] };
      writeStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, next);
      return next;
    });
  };

  const expandBotChats = (botId: string) => {
    setCollapsedBotChats((prev) => {
      if (!prev[botId]) return prev;
      const next = { ...prev, [botId]: false };
      writeStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, next);
      return next;
    });
  };
  const [threadCtxMenu, setThreadCtxMenu] = useState<{
    thread: ProjectRun;
    ownerBot?: SharedBotRecord;
    x: number;
    y: number;
  } | null>(null);
  const [botCtxMenu, setBotCtxMenu] = useState<{
    bot: SharedBotRecord;
    x: number;
    y: number;
  } | null>(null);
  const [sidebarCtxPos, setSidebarCtxPos] = useState<{ left: number; top: number }>({
    left: 0,
    top: 0,
  });

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const renameInputRef = useRef<HTMLInputElement | null>(null);
  const renameInitialRef = useRef<string>('');
  const sidebarCtxMenuRef = useRef<HTMLDivElement | null>(null);
  const dragDepthRef = useRef(0);
  const searchIme = useImeGuard();
  const renameIme = useImeGuard();

  const activeSidebarCtx = threadCtxMenu ?? botCtxMenu;

  useLayoutEffect(() => {
    if (!activeSidebarCtx) return;
    const margin = 8;
    const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
    const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
    const node = sidebarCtxMenuRef.current;
    const width = node && node.offsetWidth > 0 ? node.offsetWidth : 192;
    const height = node && node.offsetHeight > 0 ? node.offsetHeight : 220;

    let left = activeSidebarCtx.x;
    let top = activeSidebarCtx.y;
    if (left + width + margin > vw) left = Math.max(margin, activeSidebarCtx.x - width);
    if (top + height + margin > vh) top = Math.max(margin, activeSidebarCtx.y - height);
    left = Math.max(margin, Math.min(left, vw - width - margin));
    top = Math.max(margin, Math.min(top, vh - height - margin));
    setSidebarCtxPos({ left, top });
  }, [activeSidebarCtx]);

  useEffect(() => {
    if (!activeSidebarCtx) return undefined;
    const dismissAll = () => {
      setThreadCtxMenu(null);
      setBotCtxMenu(null);
    };
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (sidebarCtxMenuRef.current && target && sidebarCtxMenuRef.current.contains(target)) {
        return;
      }
      dismissAll();
    };
    const onScroll = (e: Event) => {
      const target = e.target as Node | null;
      if (sidebarCtxMenuRef.current && target && sidebarCtxMenuRef.current.contains(target)) {
        return;
      }
      dismissAll();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        dismissAll();
      }
    };
    window.addEventListener('mousedown', onPointerDown, true);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', dismissAll);
    window.addEventListener('blur', dismissAll);
    window.addEventListener('keydown', onKey, true);
    return () => {
      window.removeEventListener('mousedown', onPointerDown, true);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', dismissAll);
      window.removeEventListener('blur', dismissAll);
      window.removeEventListener('keydown', onKey, true);
    };
  }, [activeSidebarCtx]);

  const isPinned = (threadId: string) => Boolean(threadFlags[threadId]?.pinned);
  const isArchived = (threadId: string) => Boolean(threadFlags[threadId]?.archived);

  const sortByPinned = (list: ProjectRun[]): ProjectRun[] => {
    const pinned: ProjectRun[] = [];
    const regular: ProjectRun[] = [];
    for (const item of list) {
      if (isPinned(item.id)) pinned.push(item);
      else regular.push(item);
    }
    return [...pinned, ...regular];
  };

  // Backwards-compatible fallback when parent has not yet passed `bots`:
  // read the existing IPC list once (zero extra calls once `bots` prop is wired).
  useEffect(() => {
    if (bots !== undefined) return;
    let cancelled = false;
    void ipc
      .listSharedBots()
      .then((list) => {
        if (!cancelled && Array.isArray(list)) {
          setFallbackBots(list);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [bots, sharedBotsOnlineCount]);

  useEffect(() => {
    if (renamingId && renameInputRef.current) {
      renameInputRef.current.focus();
      renameInputRef.current.select();
    }
  }, [renamingId]);

  const resolvedBots = bots ?? fallbackBots;
  const activeRemoteHost = activeHostId
    ? remoteHosts.find((h) => h.endpointId === activeHostId) ?? null
    : null;
  const showHostSwitcher = remoteHosts.length > 0 || activeHostId !== null;
  const newChatShortcut = modKey === '⌘' ? '⌘N' : 'Ctrl+N';
  const settingsShortcut = modKey === '⌘' ? '⌘,' : 'Ctrl+,';
  const isBotsView = mainView === 'bots' || mainView === 'agents';
  const normalizedQuery = searchQuery.trim().toLowerCase();
  const hasQuery = normalizedQuery.length > 0;

  const effectiveBotsOnlineCount = useMemo(() => {
    if (resolvedBots.length > 0) {
      return resolvedBots.filter(isBotOnline).length;
    }
    return sharedBotsOnlineCount;
  }, [resolvedBots, sharedBotsOnlineCount]);

  const registeredBotHandleSig = buildRegisteredBotHandleSignature(resolvedBots);
  const registeredBotHandleKeys = useMemo(
    () => parseRegisteredBotHandleSignature(registeredBotHandleSig),
    [registeredBotHandleSig],
  );

  const visibleProjects = useMemo(
    () => projects.filter((p) => isVisibleThread(p, registeredBotHandleKeys)),
    [projects, registeredBotHandleKeys],
  );

  const repoNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const r of repos) map.set(r.id, r.name);
    return map;
  }, [repos]);

  const threadSlugById = useMemo(() => {
    const map = new Map<string, string>();
    for (const p of projects) map.set(p.id, p.slug);
    for (const p of globalChats) {
      if (!map.has(p.id)) map.set(p.id, p.slug);
    }
    return map;
  }, [projects, globalChats]);

  const unresolvedDecisionThreadIds = useMemo(() => {
    const ids = new Set<string>();
    for (const p of projects) {
      if (hasUnresolvedProductDecision(p)) ids.add(p.id);
    }
    for (const p of globalChats) {
      if (!ids.has(p.id) && hasUnresolvedProductDecision(p)) ids.add(p.id);
    }
    return ids;
  }, [projects, globalChats]);

  const attentionOptions = useMemo(
    () => ({
      decisionThreadIds,
      childStatsByParent,
      failedThreadIds,
      unresolvedDecisionThreadIds,
    }),
    [decisionThreadIds, childStatsByParent, failedThreadIds, unresolvedDecisionThreadIds],
  );

  const isSessionFailed = (p: ProjectRun) =>
    isSidebarThreadFailed(p, failedThreadIds, unresolvedDecisionThreadIds);

  const isSessionDecision = (p: ProjectRun) => isSidebarThreadAttention(p, attentionOptions);

  const isSessionRunning = (p: ProjectRun) =>
    isSidebarThreadRunning(p, runningThreadIds, childStatsByParent);

  // 「待处理」strictly tracks sessions requiring user decision / reply / approval.
  // Settled failed/timed-out threads keep their error icon in「全部」without polluting「待处理」.
  const isSessionAttention = (p: ProjectRun) => isSessionDecision(p);

  const matchesStatusFilter = (p: ProjectRun) => {
    if (statusFilter === 'all') return true;
    if (statusFilter === 'running') return isSessionRunning(p);
    return isSessionAttention(p);
  };

  const matchesThreadQuery = (p: ProjectRun) => {
    const engine = resolveThreadEngine(p);
    const engineName = engine ? (ENGINE_META[engine]?.name ?? engine) : '';
    const repoName =
      p.repo && p.repo !== GLOBAL_SPACE_ID ? (repoNameById.get(p.repo) ?? p.repo) : '';
    return (
      p.slug.toLowerCase().includes(normalizedQuery) ||
      (p.branchName ?? '').toLowerCase().includes(normalizedQuery) ||
      (p.delegatedRole ?? '').toLowerCase().includes(normalizedQuery) ||
      (p.delegatedAgentHandle ?? '').toLowerCase().includes(normalizedQuery) ||
      repoName.toLowerCase().includes(normalizedQuery) ||
      engineName.toLowerCase().includes(normalizedQuery)
    );
  };

  // Group standalone Bot chats & Bot-owned delegated subagents per Bot and exclude them
  // from 自由空间 & 绑定仓库 to avoid duplicate rows or double counting.
  const {
    botHomeThreadById,
    botExtraThreadsById,
    allBotThreadIds,
    botHomeThreadIds,
  } = useMemo(
    () =>
      groupSidebarBotThreads({
        bots: resolvedBots,
        visibleProjects,
        sortThreads: sortByPinned,
      }),
    [resolvedBots, visibleProjects, threadFlags],
  );

  // Auto-expand a collapsed Bot (or lower section) when the user navigates into or creates one of its sessions.
  // Keep read-only lookup collections in a render-synced ref so streaming ticks never re-schedule this effect.
  // Skip any activeProjId jump caused by bootstrapState hydration (cold start, async host switch, replay gap)
  // via the atomic `bootstrapSeq` counter so persisted collapse state is never overwritten.
  const prevActiveProjIdRef = useRef<string>(activeProjId);
  const prevBootstrapSeqRef = useRef<number>(bootstrapSeq);
  const autoExpandLookupRef = useRef({
    resolvedBots,
    botExtraThreadsById,
    allBotThreadIds,
    visibleProjects,
    repoNameById,
    threadFlags,
  });
  autoExpandLookupRef.current = {
    resolvedBots,
    botExtraThreadsById,
    allBotThreadIds,
    visibleProjects,
    repoNameById,
    threadFlags,
  };
  useEffect(() => {
    if (prevBootstrapSeqRef.current !== bootstrapSeq) {
      prevBootstrapSeqRef.current = bootstrapSeq;
      prevActiveProjIdRef.current = activeProjId;
      return;
    }
    if (mainView !== 'chat') return;
    if (prevActiveProjIdRef.current === activeProjId) return;
    prevActiveProjIdRef.current = activeProjId;
    const lookup = autoExpandLookupRef.current;
    if (Boolean(lookup.threadFlags[activeProjId]?.archived)) return;
    for (const bot of lookup.resolvedBots) {
      const extras = lookup.botExtraThreadsById.get(bot.id);
      if (extras?.some((bt) => bt.id === activeProjId)) {
        expandBotChats(bot.id);
        return;
      }
    }
    if (lookup.allBotThreadIds.has(activeProjId)) return;
    const activeThread = lookup.visibleProjects.find((p) => p.id === activeProjId);
    if (!activeThread) return;
    if (activeThread.repo === GLOBAL_SPACE_ID) {
      expandFreeSpaceSection();
    } else if (lookup.repoNameById.has(activeThread.repo)) {
      expandProjectsSection();
    }
  }, [activeProjId, mainView, bootstrapSeq]);

  const useParentRunningBotIds = bots !== undefined && runningBotIds !== undefined;
  const effectiveRunningBotIds = useMemo<ReadonlySet<string>>(() => {
    if (useParentRunningBotIds) {
      return runningBotIds;
    }
    const ids = computeRunningBotIds({
      bots: resolvedBots,
      projects: visibleProjects,
      runningThreadIds,
      childStatsByParent,
      isArchived,
    });
    if (runningBotIds) {
      runningBotIds.forEach((id) => ids.add(id));
    }
    return ids;
  }, [
    useParentRunningBotIds,
    runningBotIds,
    useParentRunningBotIds ? undefined : resolvedBots,
    useParentRunningBotIds ? undefined : visibleProjects,
    useParentRunningBotIds ? undefined : runningThreadIds,
    useParentRunningBotIds ? undefined : childStatsByParent,
    useParentRunningBotIds ? undefined : threadFlags,
  ]);

  const runningBotsCount = effectiveRunningBotIds.size;

  const gatedQueryRepoNameById = hasQuery ? repoNameById : undefined;
  const queryFilteredBotEntries = useMemo(
    () =>
      buildQueryFilteredBotEntries({
        bots: resolvedBots,
        botHomeThreadById,
        botExtraThreadsById,
        normalizedQuery,
        isArchived,
        matchesThreadQuery,
        resolveEngineName: (engine) => ENGINE_META[engine]?.name ?? engine,
      }),
    [
      resolvedBots,
      botHomeThreadById,
      botExtraThreadsById,
      normalizedQuery,
      threadFlags,
      gatedQueryRepoNameById,
    ],
  );

  // Gate high-frequency runtime dependencies behind `statusFilter !== 'all'` so default mode
  // never recomputes or reallocates the Bot/Global/Repo lists when threads stream or active chat switches.
  const isBotStatusFiltered = statusFilter !== 'all';
  const isRunningStatusFiltered = statusFilter === 'running';
  const isAttentionStatusFiltered = statusFilter === 'attention';
  const gatedEffectiveRunningBotIds = isRunningStatusFiltered
    ? effectiveRunningBotIds
    : undefined;
  const gatedRunningThreadIds = isRunningStatusFiltered ? runningThreadIds : undefined;
  const gatedDecisionThreadIds = isAttentionStatusFiltered ? decisionThreadIds : undefined;
  const gatedDecisionBotIds = isAttentionStatusFiltered ? decisionBotIds : undefined;
  const gatedFailedThreadIds = isAttentionStatusFiltered ? failedThreadIds : undefined;
  const gatedUnresolvedDecisionThreadIds = isAttentionStatusFiltered
    ? unresolvedDecisionThreadIds
    : undefined;
  const gatedChildStatsByParent = isBotStatusFiltered ? childStatsByParent : undefined;

  const filteredBotEntries = useMemo(
    () =>
      filterBotEntriesByStatus({
        entries: queryFilteredBotEntries,
        hasQuery,
        statusFilter,
        matchesStatusFilter,
        runningBotIds: gatedEffectiveRunningBotIds,
        runningThreadIds: gatedRunningThreadIds,
        decisionBotIds: gatedDecisionBotIds,
        decisionThreadIds: gatedDecisionThreadIds,
      }),
    [
      queryFilteredBotEntries,
      hasQuery,
      statusFilter,
      gatedEffectiveRunningBotIds,
      gatedRunningThreadIds,
      gatedDecisionBotIds,
      gatedDecisionThreadIds,
      gatedFailedThreadIds,
      gatedUnresolvedDecisionThreadIds,
      gatedChildStatsByParent,
    ],
  );

  const filteredBots = useMemo(
    () => filteredBotEntries.map((entry) => entry.bot),
    [filteredBotEntries],
  );

  const headerRunningBotsCount = useMemo(
    () =>
      resolveSidebarHeaderRunningCount({
        visibleBots: filteredBots,
        statusFilter,
        effectiveRunningBotIds,
      }),
    [filteredBots, statusFilter, effectiveRunningBotIds],
  );

  const allBotChatsCollapsed =
    filteredBots.length > 0 && filteredBots.every((b) => Boolean(collapsedBotChats[b.id]));

  const toggleAllBotChats = () => {
    const targetCollapsed = !allBotChatsCollapsed;
    setCollapsedBotChats((prev) => {
      const next = { ...prev };
      for (const b of filteredBots) {
        next[b.id] = targetCollapsed;
      }
      writeStoredBooleanMap(SIDEBAR_BOT_CHATS_COLLAPSED_KEY, next);
      return next;
    });
  };

  const statusFilterCounts = useMemo(
    () =>
      computeSidebarStatusCounts({
        bots: resolvedBots,
        botHomeThreadById,
        botExtraThreadsById,
        globalChats,
        visibleProjects,
        repoIds: repoNameById,
        allBotThreadIds,
        isVisible: (p) => isVisibleThread(p, registeredBotHandleKeys),
        isArchived,
        isSessionRunning,
        isSessionAttention,
        decisionBotIds,
        decisionThreadIds,
      }),
    [
      resolvedBots,
      botHomeThreadById,
      botExtraThreadsById,
      globalChats,
      visibleProjects,
      repoNameById,
      allBotThreadIds,
      registeredBotHandleKeys,
      threadFlags,
      runningThreadIds,
      decisionBotIds,
      decisionThreadIds,
      failedThreadIds,
      unresolvedDecisionThreadIds,
      childStatsByParent,
    ],
  );

  const visibleGlobalChats = useMemo(() => {
    const filtered = globalChats.filter((p) => {
      if (!isVisibleThread(p, registeredBotHandleKeys) || p.threadSource === 'subagent') {
        return false;
      }
      if (allBotThreadIds.has(p.id)) return false;
      if (!hasQuery && isArchived(p.id)) return false;
      if (!matchesStatusFilter(p)) return false;
      if (!hasQuery) return true;
      return matchesThreadQuery(p);
    });
    return sortByPinned(filtered);
  }, [
    globalChats,
    registeredBotHandleKeys,
    allBotThreadIds,
    hasQuery,
    normalizedQuery,
    gatedQueryRepoNameById,
    threadFlags,
    statusFilter,
    gatedRunningThreadIds,
    gatedDecisionThreadIds,
    gatedFailedThreadIds,
    gatedUnresolvedDecisionThreadIds,
    gatedChildStatsByParent,
  ]);

  const archivedThreads = useMemo(
    () =>
      sortByPinned(
        visibleProjects.filter((p) => !botHomeThreadIds.has(p.id) && isArchived(p.id)),
      ),
    [visibleProjects, botHomeThreadIds, threadFlags],
  );

  const filteredRepoEntries = useMemo(() => {
    const isStatusFiltered = statusFilter !== 'all';
    const threadsByRepo = new Map<string, ProjectRun[]>();
    for (const p of visibleProjects) {
      if (
        !p.repo ||
        p.repo === GLOBAL_SPACE_ID ||
        allBotThreadIds.has(p.id) ||
        (!hasQuery && isArchived(p.id)) ||
        !matchesStatusFilter(p)
      ) {
        continue;
      }
      const bucket = threadsByRepo.get(p.repo);
      if (bucket) bucket.push(p);
      else threadsByRepo.set(p.repo, [p]);
    }

    const entries: Array<{ repo: RepoWorkspace; threads: ProjectRun[]; forceExpand: boolean }> = [];
    for (const repo of repos) {
      const rawRepoThreads = threadsByRepo.get(repo.id);
      const repoThreads =
        rawRepoThreads && rawRepoThreads.length > 0 ? sortByPinned(rawRepoThreads) : [];
      if (!hasQuery) {
        if (isStatusFiltered && repoThreads.length === 0) continue;
        entries.push({
          repo,
          threads: repoThreads,
          forceExpand: isStatusFiltered && repoThreads.length > 0,
        });
        continue;
      }
      const repoMatches =
        repo.name.toLowerCase().includes(normalizedQuery) ||
        repo.path.toLowerCase().includes(normalizedQuery);
      const matchingThreads = repoThreads.filter(matchesThreadQuery);
      if ((!repoMatches || isStatusFiltered) && matchingThreads.length === 0) continue;
      entries.push({
        repo,
        threads: repoMatches && matchingThreads.length === 0 ? repoThreads : matchingThreads,
        forceExpand: matchingThreads.length > 0,
      });
    }
    return entries;
  }, [
    repos,
    visibleProjects,
    allBotThreadIds,
    hasQuery,
    normalizedQuery,
    gatedQueryRepoNameById,
    threadFlags,
    statusFilter,
    gatedRunningThreadIds,
    gatedDecisionThreadIds,
    gatedFailedThreadIds,
    gatedUnresolvedDecisionThreadIds,
    gatedChildStatsByParent,
  ]);

  const hasAnySearchMatch =
    filteredBotEntries.length > 0 ||
    visibleGlobalChats.length > 0 ||
    filteredRepoEntries.length > 0;

  const isFilteredSidebar = hasQuery || statusFilter !== 'all';
  const showPrimaryNav =
    (statusFilter === 'all' && (!hasQuery || filteredBotEntries.length > 0)) ||
    (statusFilter !== 'all' && filteredBotEntries.length > 0);
  const botsListOpen = !botsSectionCollapsed || isFilteredSidebar;
  const hasFreeSpaceSection = visibleGlobalChats.length > 0;
  const hasProjectsSection = !isFilteredSidebar || filteredRepoEntries.length > 0;
  const hasArchivedSection = !isFilteredSidebar && archivedThreads.length > 0;
  const hasLowerEmptyState = isFilteredSidebar && !hasAnySearchMatch;
  const freeSpaceOpen = hasFreeSpaceSection && (isFilteredSidebar || !freeSpaceCollapsed);
  const projectsOpen = hasProjectsSection && (isFilteredSidebar || !projectsSectionCollapsed);
  const archivedOpen = hasArchivedSection && archivedExpanded;

  const {
    mode: botsPaneMode,
    lowerAllCollapsed,
    hasAnyLowerSection,
  } = resolveSidebarBotsPaneMode({
    botsListOpen,
    hasBots: filteredBotEntries.length > 0,
    hasFreeSpaceSection,
    hasProjectsSection,
    hasArchivedSection,
    freeSpaceOpen,
    projectsOpen,
    archivedOpen,
    hasLowerEmptyState,
  });

  const handleOpenBots = () => {
    if (onOpenBots) {
      onOpenBots();
    } else {
      onSetMainView(isBotsView ? 'chat' : 'bots');
    }
    onCloseMobile();
  };

  const handleCreateBot = () => {
    if (onCreateBot) {
      onCreateBot();
    } else if (onOpenBots) {
      onOpenBots();
    } else {
      onSetMainView('bots');
    }
    onCloseMobile();
  };

  const handleSelectBot = (bot: SharedBotRecord) => {
    if (onSelectBot) {
      onSelectBot(bot.id);
    } else if (onOpenBotChat) {
      onOpenBotChat(bot);
    } else if (onOpenBots) {
      onOpenBots();
    } else {
      onSetMainView('bots');
    }
    onCloseMobile();
  };

  const handleOpenBotHomeChat = (bot: SharedBotRecord) => {
    if (onOpenBotChat) {
      onOpenBotChat(bot);
    } else if (bot.threadId) {
      onSwitchProject(bot.threadId, GLOBAL_SPACE_ID);
    } else if (onSelectBot) {
      onSelectBot(bot.id);
    } else if (onOpenBots) {
      onOpenBots();
    } else {
      onSetMainView('bots');
    }
    onCloseMobile();
  };

  const startInlineRename = (threadId: string, initialDraft: string) => {
    renameInitialRef.current = initialDraft.trim();
    setRenameDraft(initialDraft);
    setRenamingId(threadId);
  };

  const commitRename = (p: ProjectRun) => {
    const trimmed = renameDraft.trim();
    const initial = renameInitialRef.current;
    setRenamingId(null);
    if (trimmed && trimmed !== p.slug && trimmed !== initial) {
      onRenameThread?.(p.id, trimmed);
    }
  };

  const renderThreadRow = (p: ProjectRun, targetRepo: string) => {
    const isAct = mainView === 'chat' && p.id === activeProjId;
    const isDelegatedSession =
      p.threadSource === 'subagent' && !p.id.includes('::swarm::') && !p.id.startsWith('side:');
    const displayTitle = resolveSidebarThreadDisplayTitle(p);
    const subStats = childStatsByParent?.[p.id];
    const threadTodoDecisionCount = todoDecisionCountByThreadId?.get(p.id) ?? 0;
    const isDec = isSessionDecision(p);
    const isFailed = !isDec && isSessionFailed(p);
    const isRun = !isDec && !isFailed && isSessionRunning(p);
    const isUnreadDone = !isFailed && !isRun && seenSessions[p.id] === false && !isAct;
    const titleState = isFailed ? 'idle' : isDec ? 'decision' : isRun ? 'running' : p.projectState;
    const threadEngine = resolveThreadEngine(p);
    const quietTime = resolveThreadQuietTime(p);
    const pinned = isPinned(p.id);
    const delegatedRoleLabel = p.delegatedRole?.trim() || '';
    const delegatedHandleLabel = p.delegatedAgentHandle?.trim() || '';
    const parentSlug = p.parentThreadId ? threadSlugById.get(p.parentThreadId) : undefined;
    const delegatedDetailParts: string[] = [];
    if (delegatedRoleLabel && delegatedRoleLabel !== displayTitle) {
      delegatedDetailParts.push(delegatedRoleLabel);
    }
    if (
      delegatedHandleLabel &&
      delegatedHandleLabel.toLowerCase() !== delegatedRoleLabel.toLowerCase()
    ) {
      delegatedDetailParts.push(delegatedHandleLabel);
    }
    if (p.slug && displayTitle !== p.slug) {
      delegatedDetailParts.push(p.slug);
    }
    if (parentSlug) delegatedDetailParts.push(`来自 ${parentSlug}`);
    if (isFailed) delegatedDetailParts.push('执行失败');
    const delegatedBadgeTitle =
      delegatedDetailParts.length > 0
        ? `派发子任务 · ${delegatedDetailParts.join(' · ')}`
        : '派发子任务';
    const rowTitle = isDelegatedSession
      ? `${displayTitle} · ${delegatedBadgeTitle}`
      : p.threadSource === 'handoff'
      ? `${displayTitle} · 交接线程`
      : displayTitle;
    const hasMenuActions = Boolean(
      onRenameThread ||
        onDeleteThread ||
        onTogglePinThread ||
        onToggleArchiveThread ||
        onExportThread,
    );

    const openThreadMenuAt = (x: number, y: number) => {
      if (!hasMenuActions) return;
      setBotCtxMenu(null);
      setThreadCtxMenu({ thread: p, x, y });
    };

    if (renamingId === p.id && onRenameThread) {
      return (
        <div key={p.id} className="sb-thread-wrap active">
          <div className="sb-thread-rename-row">
            <span className="sb-thread-icon" aria-hidden="true">
              {threadEngine ? (
                <EngineLogo engine={threadEngine} size={14} />
              ) : isDelegatedSession ? (
                <GitFork size={13} strokeWidth={1.6} trigger="none" className="sb-thread-glyph-muted" />
              ) : (
                <MessageSquare size={13} strokeWidth={1.6} trigger="none" className="sb-thread-glyph-muted" />
              )}
            </span>
            <input
              ref={renameInputRef}
              type="text"
              className="sb-thread-rename-input"
              aria-label="重命名对话"
              value={renameDraft}
              onChange={(e) => setRenameDraft(e.target.value)}
              onBlur={() => commitRename(p)}
              onKeyDown={(e) => {
                if (renameIme.handleImeKeyDown(e)) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  commitRename(p);
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  setRenamingId(null);
                }
              }}
              {...renameIme.compositionProps}
            />
          </div>
        </div>
      );
    }

    return (
      <div
        key={p.id}
        className={`sb-thread-wrap ${isAct ? 'active' : ''} ${hasMenuActions ? 'has-actions' : ''}`}
        onContextMenu={(e) => {
          if (!hasMenuActions) return;
          e.preventDefault();
          e.stopPropagation();
          openThreadMenuAt(e.clientX + 2, e.clientY + 4);
        }}
      >
        <button
          type="button"
          className={`sb-thread-row ${isAct ? 'active' : ''} ${isDelegatedSession ? 'is-delegated' : ''}`}
          title={rowTitle}
          onClick={() => {
            onSwitchProject(p.id, targetRepo);
            onCloseMobile();
          }}
        >
          <span className="sb-thread-icon" aria-hidden="true">
            {threadEngine ? (
              <EngineLogo engine={threadEngine} size={14} />
            ) : isDelegatedSession ? (
              <GitFork size={13} strokeWidth={1.6} trigger="none" className="sb-thread-glyph-muted" />
            ) : (
              <MessageSquare size={13} strokeWidth={1.6} trigger="none" className="sb-thread-glyph-muted" />
            )}
          </span>
          <SessionTitle className="sb-thread-title" state={titleState} unread={isFailed || isDec || isUnreadDone}>
            {displayTitle}
          </SessionTitle>
          {isDelegatedSession && (
            <span
              className="sb-delegated-badge"
              title={delegatedBadgeTitle}
              aria-label={delegatedBadgeTitle}
            >
              <GitFork size={10} strokeWidth={1.7} trigger="none" />
            </span>
          )}
          {pinned && (
            <span className="sb-pin-badge" title="已置顶" aria-label="已置顶">
              <Pin size={11} strokeWidth={1.7} trigger="none" />
            </span>
          )}
          {subStats && subStats.waiting > 0 ? (
            <span className="ch-sub-pill warn mono" title={`${subStats.waiting} 个子任务等待回复`}>
              {subStats.waiting}
            </span>
          ) : subStats && subStats.active > 0 ? (
            <span className="ch-sub-pill mono" title={`${subStats.active} 个后台子任务执行中`}>
              {subStats.active}
            </span>
          ) : null}
          <span className="sb-thread-meta">
            {isFailed ? (
              <span className="sb-status-icon err" title="执行失败">
                <CircleAlert size={13} strokeWidth={1.7} trigger="none" />
              </span>
            ) : isDec && threadTodoDecisionCount > 0 ? (
              <span
                className="sb-todo-decision-pill"
                title={`${threadTodoDecisionCount} 项事项待拍板`}
              >
                <span className="sb-todo-decision-dot" aria-hidden="true" />
                <span>
                  待拍板{threadTodoDecisionCount > 1 ? ` ${threadTodoDecisionCount}` : ''}
                </span>
              </span>
            ) : isDec ? (
              <span
                className="sb-status-icon dec"
                title={isSidebarThreadWaitingReply(p) ? '等待回复' : '需要你决定'}
              >
                <MessageCircleQuestion size={13} strokeWidth={1.65} trigger="none" />
              </span>
            ) : isRun ? (
              <span className="sb-status-icon run" title="执行中">
                <LoaderCircle className="run-icon" size={13} strokeWidth={1.65} trigger="none" />
              </span>
            ) : p.projectState === 'shipped' && p.prNumber ? (
              <span className="sb-row-time mono">#{p.prNumber}</span>
            ) : quietTime ? (
              <span className="sb-row-time">{quietTime}</span>
            ) : null}
          </span>
        </button>

        {hasMenuActions && (
          <div className="sb-thread-actions">
            {(onTogglePinThread || onToggleArchiveThread || onExportThread) && (
              <button
                type="button"
                className="sb-row-act-btn"
                title="更多操作（置顶 / 归档 / 导出）"
                aria-label={`${p.slug} 更多操作`}
                onClick={(e) => {
                  e.stopPropagation();
                  const rc = e.currentTarget.getBoundingClientRect();
                  openThreadMenuAt(rc.left, rc.bottom + 4);
                }}
              >
                <MoreHorizontal size={12} strokeWidth={1.65} trigger="none" />
              </button>
            )}
            {onRenameThread && (
              <button
                type="button"
                className="sb-row-act-btn"
                title="重命名对话"
                aria-label={`重命名对话 ${displayTitle}`}
                onClick={(e) => {
                  e.stopPropagation();
                  startInlineRename(p.id, displayTitle);
                }}
              >
                <Pencil size={12} strokeWidth={1.6} trigger="none" />
              </button>
            )}
            {onDeleteThread && (
              <button
                type="button"
                className="sb-row-act-btn danger"
                title="删除对话"
                aria-label={`删除对话 ${p.slug}`}
                onClick={(e) => {
                  e.stopPropagation();
                  onDeleteThread(p.id);
                }}
              >
                <Trash size={12} strokeWidth={1.6} trigger="none" />
              </button>
            )}
          </div>
        )}
      </div>
    );
  };

  const totalBotTodoDecisions = useMemo(() => {
    if (!todoDecisionCountByBotId || todoDecisionCountByBotId.size === 0) return 0;
    let total = 0;
    todoDecisionCountByBotId.forEach((n) => {
      total += n;
    });
    return total;
  }, [todoDecisionCountByBotId]);

  const botHeaderCount = resolveSidebarBotHeaderCount({
    hasQuery,
    statusFilter,
    visibleCount: filteredBots.length,
    totalCount: resolvedBots.length,
    hasAuthoritativeList: bots !== undefined,
    fallbackOnlineCount: sharedBotsOnlineCount,
  });

  const handleSidebarDragEnter = (e: React.DragEvent<HTMLElement>) => {
    if (!onDropFolderToAddRepo) return;
    if (e.dataTransfer.types.includes('Files') || e.dataTransfer.types.includes('text/uri-list')) {
      e.preventDefault();
      dragDepthRef.current += 1;
      setDragFolderOver(true);
    }
  };

  const handleSidebarDragOver = (e: React.DragEvent<HTMLElement>) => {
    if (!onDropFolderToAddRepo) return;
    if (e.dataTransfer.types.includes('Files') || e.dataTransfer.types.includes('text/uri-list')) {
      e.preventDefault();
      e.dataTransfer.dropEffect = 'copy';
    }
  };

  const handleSidebarDragLeave = () => {
    if (!onDropFolderToAddRepo) return;
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0) {
      setDragFolderOver(false);
    }
  };

  const handleSidebarDrop = (e: React.DragEvent<HTMLElement>) => {
    if (!onDropFolderToAddRepo) return;
    dragDepthRef.current = 0;
    setDragFolderOver(false);
    const files = Array.from(e.dataTransfer.files ?? []);
    let candidatePath: string | null = null;
    for (const f of files) {
      const p = (f as File & { path?: string }).path;
      if (p && p.trim()) {
        candidatePath = p.trim();
        break;
      }
    }
    if (!candidatePath) {
      const uriList = e.dataTransfer.getData('text/uri-list') || e.dataTransfer.getData('text/plain');
      const firstLine = uriList
        .split(/\r?\n/)
        .map((s) => s.trim())
        .find((s) => s && !s.startsWith('#'));
      if (firstLine?.startsWith('file://')) {
        candidatePath = decodeURIComponent(firstLine.replace(/^file:\/\//, ''));
      } else if (firstLine && (/^\//.test(firstLine) || /^[A-Za-z]:\\/.test(firstLine))) {
        candidatePath = firstLine;
      }
    }
    if (candidatePath) {
      e.preventDefault();
      e.stopPropagation();
      onDropFolderToAddRepo(candidatePath);
    }
  };

  return (
    <aside
      data-keel-sidebar="true"
      className={`sidebar ${sideCollapsed ? 'collapsed' : ''} ${!mobileSideOpen ? 'mobile-hidden' : ''} ${dragFolderOver ? 'drag-folder-over' : ''}`}
      aria-label="空间与导航"
      onDragEnter={handleSidebarDragEnter}
      onDragOver={handleSidebarDragOver}
      onDragLeave={handleSidebarDragLeave}
      onDrop={handleSidebarDrop}
    >
      {dragFolderOver && !sideCollapsed && (
        <div className="sb-drop-overlay" aria-live="polite">
          <FolderPlus size={20} strokeWidth={1.6} trigger="none" />
          <span>松开添加项目文件夹</span>
          <span className="sb-drop-overlay-sub">拖入本地目录即可注册为工作区仓库</span>
        </div>
      )}
      {sideCollapsed ? (
        <>
          <div className="rail-group">
            <button
              type="button"
              className={`rail-btn ${mainView === 'home' ? 'active' : ''}`}
              title="主页"
              aria-label="主页"
              onClick={() => onSetMainView(mainView === 'home' ? 'chat' : 'home')}
            >
              <Home size={16} strokeWidth={1.6} />
            </button>
            <button
              type="button"
              className="rail-btn action-icon"
              title={`新对话 (${newChatShortcut})`}
              aria-label="新对话"
              onClick={() => onStartNewChat(GLOBAL_SPACE_ID)}
            >
              <SquarePen size={16} strokeWidth={1.6} />
            </button>
            <button
              type="button"
              className={`rail-btn ${isBotsView ? 'active' : ''}`}
              title={
                totalBotTodoDecisions > 0
                  ? `Bot（${totalBotTodoDecisions} 项事项待拍板${
                      runningBotsCount > 0 ? ` · ${runningBotsCount} 个工作中` : ''
                    }）`
                  : runningBotsCount > 0
                    ? `Bot（${runningBotsCount} 个工作中）`
                    : effectiveBotsOnlineCount > 0
                      ? `Bot (${effectiveBotsOnlineCount} 在线)`
                      : 'Bot'
              }
              aria-label={
                totalBotTodoDecisions > 0
                  ? `Bot（${totalBotTodoDecisions} 项事项待拍板）`
                  : 'Bot'
              }
              onClick={handleOpenBots}
            >
              <BotMessageSquare size={16} strokeWidth={1.6} />
              {totalBotTodoDecisions > 0 ? (
                <span className="rail-online-dot decision" aria-hidden="true" />
              ) : runningBotsCount > 0 ? (
                <span className="rail-online-dot running" aria-hidden="true" />
              ) : (
                effectiveBotsOnlineCount > 0 && (
                  <span className="rail-online-dot" aria-hidden="true" />
                )
              )}
            </button>
            <button
              type="button"
              className={`rail-btn ${mainView === 'mesh' ? 'active' : ''}`}
              title={meshInitialized ? `Keel Connect (${meshOnlineCount} 在线)` : 'Keel Connect'}
              aria-label="Keel Connect"
              onClick={() => onSetMainView(mainView === 'mesh' ? 'chat' : 'mesh')}
            >
              <Waypoints size={16} strokeWidth={1.6} />
              {meshInitialized && meshOnlineCount > 0 && (
                <span className="rail-online-dot" aria-hidden="true" />
              )}
            </button>
            <div className="rail-divider" />
            <button
              type="button"
              className={`rail-btn ${mainView === 'chat' && activeRepo === GLOBAL_SPACE_ID ? 'active' : ''}`}
              title="自由空间"
              aria-label="自由空间"
              onClick={() => {
                onSetMainView('chat');
                const first = visibleProjects.find(
                  (p) =>
                    p.repo === GLOBAL_SPACE_ID &&
                    !allBotThreadIds.has(p.id) &&
                    p.threadSource !== 'subagent',
                );
                if (first) onSwitchProject(first.id, GLOBAL_SPACE_ID);
                else onStartNewChat(GLOBAL_SPACE_ID);
              }}
            >
              <MessageSquare size={16} strokeWidth={1.6} />
            </button>
            <div className="rail-repos-scroll">
              {repos.map((r) => (
                <button
                  key={r.id}
                  type="button"
                  className={`rail-btn ${mainView === 'chat' && activeRepo === r.id ? 'active' : ''}`}
                  title={r.name}
                  onClick={() => {
                    onSetMainView('chat');
                    const first = visibleProjects.find(
                      (p) => p.repo === r.id && !allBotThreadIds.has(p.id),
                    );
                    if (first) onSwitchProject(first.id, r.id);
                    else onStartNewChat(r.id);
                  }}
                >
                  <span>{r.short || r.name.charAt(0).toUpperCase()}</span>
                </button>
              ))}
              <button
                type="button"
                className="rail-btn action-icon"
                title="打开项目"
                aria-label="打开项目"
                onClick={onOpenRepoModal}
              >
                <FolderPlus size={16} strokeWidth={1.6} />
              </button>
            </div>
          </div>

          <div className="rail-group">
            <button
              type="button"
              className={`rail-btn ${mainView === 'extensions' ? 'active' : ''}`}
              title="扩展"
              aria-label="扩展"
              onClick={() => onSetMainView(mainView === 'extensions' ? 'chat' : 'extensions')}
            >
              <Blocks size={16} strokeWidth={1.6} />
            </button>
            <button
              type="button"
              className={`rail-btn ${mainView === 'settings' ? 'active' : ''}`}
              title={`设置 (${settingsShortcut})`}
              aria-label="设置"
              onClick={() => onSetMainView(mainView === 'settings' ? 'chat' : 'settings')}
            >
              <Sliders size={16} strokeWidth={1.6} />
            </button>
          </div>
        </>
      ) : (
        <>
          <div className="sb-top">
            {showHostSwitcher && (
              <div className="host-switcher-anchor" onClick={(e) => e.stopPropagation()}>
                <button
                  type="button"
                  className={`host-switcher-btn ${activeRemoteHost ? 'remote' : ''}`}
                  disabled={switchingHost}
                  aria-haspopup="menu"
                  aria-expanded={hostMenuOpen}
                  onClick={() => setHostMenuOpen((v) => !v)}
                >
                  <span
                    className={`remote-host-dot ${
                      !activeRemoteHost
                        ? 'ok'
                        : activeRemoteHost.state === 'connected'
                        ? 'ok'
                        : activeRemoteHost.state === 'connecting'
                        ? 'warn'
                        : 'offline'
                    }`}
                  />
                  {activeRemoteHost ? (
                    <Server size={13} strokeWidth={1.6} trigger="none" />
                  ) : (
                    <Laptop size={13} strokeWidth={1.6} trigger="none" />
                  )}
                  <span className="host-switcher-label">
                    {switchingHost
                      ? '切换主机中…'
                      : activeRemoteHost
                      ? activeRemoteHost.hostName
                      : '本机'}
                  </span>
                  <ChevronDown size={12} strokeWidth={1.6} trigger="none" />
                </button>

                <AnchoredPopover
                  open={hostMenuOpen}
                  origin="top left"
                  className="menu host-switcher-menu"
                  role="menu"
                  ariaLabel="切换控制主机"
                  onClick={(e) => e.stopPropagation()}
                >
                  <div className="menu-head">
                    <span>控制主机</span>
                  </div>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-row"
                    onClick={() => {
                      setHostMenuOpen(false);
                      onSwitchHost?.(null);
                    }}
                  >
                    <span className="remote-host-dot ok" />
                    <Laptop size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                    <span className="menu-label">
                      <span className="menu-title">本机</span>
                    </span>
                    {activeHostId === null && (
                      <Check size={13} strokeWidth={1.7} color="var(--ink-primary)" trigger="none" />
                    )}
                  </button>
                  {remoteHosts.map((h) => {
                    const isOnline = h.state === 'connected';
                    return (
                      <button
                        key={h.endpointId}
                        type="button"
                        role="menuitem"
                        className={`menu-row ${!isOnline ? 'muted' : ''}`}
                        onClick={() => {
                          setHostMenuOpen(false);
                          onSwitchHost?.(h.endpointId);
                        }}
                      >
                        <span
                          className={`remote-host-dot ${
                            isOnline ? 'ok' : h.state === 'connecting' ? 'warn' : 'offline'
                          }`}
                        />
                        <Server size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                        <span className="menu-label">
                          <span className="menu-title">{h.hostName}</span>
                          <span className="menu-sub">
                            {isOnline ? '在线' : h.state === 'connecting' ? '连接中…' : '离线（点击重连）'}
                          </span>
                        </span>
                        {activeHostId === h.endpointId && (
                          <Check size={13} strokeWidth={1.7} color="var(--ink-primary)" trigger="none" />
                        )}
                      </button>
                    );
                  })}
                  <div className="menu-sep" />
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-row"
                    onClick={() => {
                      setHostMenuOpen(false);
                      onOpenRemoteSettings?.();
                    }}
                  >
                    <Globe size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                    <span className="menu-label">
                      <span className="menu-title">管理多端共联…</span>
                    </span>
                  </button>
                </AnchoredPopover>
              </div>
            )}

            <div className="sb-search">
              <span className="sb-search-icon" aria-hidden="true">
                <Search size={13} strokeWidth={1.65} trigger="none" />
              </span>
              <input
                ref={searchInputRef}
                type="text"
                className="sb-search-input"
                value={searchQuery}
                placeholder="搜索"
                aria-label="搜索 Bots、对话和项目"
                onChange={(e) => setSearchQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (searchIme.handleImeKeyDown(e)) return;
                  if (e.key === 'Escape' && searchQuery) {
                    e.preventDefault();
                    setSearchQuery('');
                  }
                }}
                {...searchIme.compositionProps}
              />
              {searchQuery && (
                <button
                  type="button"
                  className="sb-search-clear"
                  title="清除搜索"
                  aria-label="清除搜索"
                  onClick={() => {
                    setSearchQuery('');
                    searchInputRef.current?.focus();
                  }}
                >
                  <X size={12} strokeWidth={1.8} trigger="none" />
                </button>
              )}
            </div>

            <div className="sb-top-actions">
              <button
                type="button"
                className="sb-new-btn action-icon"
                onClick={() => {
                  onStartNewChat(GLOBAL_SPACE_ID);
                  onCloseMobile();
                }}
              >
                <Plus size={14} strokeWidth={1.85} />
                <span className="sb-new-label">新对话</span>
                <kbd className="sb-kbd">{newChatShortcut}</kbd>
              </button>
              <button
                type="button"
                className={`sb-home-chip ${mainView === 'home' ? 'active' : ''}`}
                title="打开 Keel 主页"
                aria-label="主页"
                aria-current={mainView === 'home' ? 'page' : undefined}
                onClick={() => {
                  onSetMainView(mainView === 'home' ? 'chat' : 'home');
                  onCloseMobile();
                }}
              >
                <Home size={15} strokeWidth={1.65} trigger="none" />
              </button>
            </div>

            <SidebarStatusFilterBar
              value={statusFilter}
              onChange={setStatusFilter}
              counts={statusFilterCounts}
            />
          </div>

          <div className="sb-body">
            {/* 1. Primary Peer Navigation: Bot & Keel Connect */}
            {showPrimaryNav && (
              <div
                className={`sb-mesh-wrap sb-primary-nav sb-bots-pane mode-${botsPaneMode}`}
                data-bots-pane-mode={botsPaneMode}
                aria-label="Bot 与设备网络"
              >
                <div className="sb-nav-row-wrap">
                  <button
                    type="button"
                    className={`sb-nav-row ${isBotsView ? 'active' : ''}`}
                    aria-current={isBotsView ? 'page' : undefined}
                    onClick={handleOpenBots}
                  >
                    {filteredBotEntries.length > 0 ? (
                      <span
                        role="button"
                        tabIndex={0}
                        className={`sb-bots-sec-chev ${
                          botsListOpen ? 'open' : ''
                        }`}
                        title={
                          isFilteredSidebar
                            ? 'Bot 列表（筛选中自动展开）'
                            : botsSectionCollapsed
                            ? '展开 Bot 列表'
                            : '收起 Bot 列表'
                        }
                        aria-label={
                          isFilteredSidebar
                            ? 'Bot 列表（筛选中自动展开）'
                            : botsSectionCollapsed
                            ? '展开 Bot 列表'
                            : '收起 Bot 列表'
                        }
                        aria-expanded={botsListOpen}
                        onClick={(e) => {
                          e.stopPropagation();
                          if (!isFilteredSidebar) toggleBotsSectionCollapsed();
                        }}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' || e.key === ' ') {
                            e.preventDefault();
                            e.stopPropagation();
                            if (!isFilteredSidebar) toggleBotsSectionCollapsed();
                          }
                        }}
                      >
                        <ChevronRight size={12} strokeWidth={1.7} trigger="none" />
                      </span>
                    ) : (
                      <BotMessageSquare size={14} strokeWidth={1.6} trigger="none" />
                    )}
                    <span className="sb-nav-label">Bot</span>
                    {headerRunningBotsCount > 0 ? (
                      <span className="sb-bot-running-pill mono">
                        <span className="sb-bot-live-dot" aria-hidden="true" />
                        <span>{headerRunningBotsCount} 工作中</span>
                      </span>
                    ) : (
                      botHeaderCount > 0 && (
                        <span className="sb-nav-count mono">{botHeaderCount}</span>
                      )
                    )}
                  </button>
                  <div className="sb-nav-actions">
                    {filteredBotEntries.length > 0 &&
                      !botsSectionCollapsed &&
                      !hasQuery &&
                      statusFilter === 'all' && (
                        <button
                          type="button"
                          className={`sb-nav-add-btn ${allBotChatsCollapsed ? 'active' : ''}`}
                          title={allBotChatsCollapsed ? '展开全部 Bot 对话' : '一键收起全部 Bot 对话'}
                          aria-label={allBotChatsCollapsed ? '展开全部 Bot 对话' : '一键收起全部 Bot 对话'}
                          onClick={(e) => {
                            e.stopPropagation();
                            toggleAllBotChats();
                          }}
                        >
                          <MessageCircle size={12} strokeWidth={1.7} trigger="none" />
                        </button>
                      )}
                    <button
                      type="button"
                      className="sb-nav-add-btn"
                      title="新建 Bot"
                      aria-label="新建 Bot"
                      onClick={(e) => {
                        e.stopPropagation();
                        handleCreateBot();
                      }}
                    >
                      <Plus size={13} strokeWidth={1.75} trigger="none" />
                    </button>
                  </div>
                </div>

                {filteredBotEntries.length > 0 && (
                  <CollapseRegion open={botsListOpen} className="sb-bots-collapse">
                  <div className="sb-bots-list">
                    {filteredBotEntries.map(({ bot, homeThread, showHomeRow, extraThreads }) => {
                      const isHomeChatRunning = Boolean(
                        (bot.threadId && runningThreadIds?.has(bot.threadId)) ||
                          (homeThread && isSessionRunning(homeThread)),
                      );
                      const homeThreadId = homeThread?.id ?? bot.threadId ?? null;
                      const isHomeBlockedByArchiveOrFailure = Boolean(
                        homeThread
                          ? isArchived(homeThread.id) || isSessionFailed(homeThread)
                          : homeThreadId && isArchived(homeThreadId),
                      );
                      const homeTodoDecisionCount =
                        !isHomeBlockedByArchiveOrFailure && homeThreadId
                          ? (todoDecisionCountByThreadId?.get(homeThreadId) ?? 0)
                          : 0;
                      const botTodoDecisionCount = todoDecisionCountByBotId?.get(bot.id) ?? 0;
                      const isHomeDecision = Boolean(
                        (homeThread && isSessionDecision(homeThread)) ||
                          homeTodoDecisionCount > 0,
                      );
                      const isHomeFailed = Boolean(
                        homeThread && !isHomeDecision && !isHomeChatRunning && isSessionFailed(homeThread),
                      );
                      const isHomeUnreadDone = Boolean(
                        homeThread &&
                          !isHomeFailed &&
                          !isHomeChatRunning &&
                          seenSessions[homeThread.id] === false &&
                          homeThread.id !== activeProjId,
                      );
                      const homeSubStats = homeThread ? childStatsByParent?.[homeThread.id] : undefined;
                      const hasRunningExtra = extraThreads.some(
                        (bt) => !isArchived(bt.id) && isSessionRunning(bt),
                      );
                      const isBotRunning =
                        effectiveRunningBotIds.has(bot.id) ||
                        isHomeChatRunning ||
                        hasRunningExtra;
                      const status = isBotRunning
                        ? { label: '工作中', tone: 'run' as const }
                        : botStatusMeta(bot.status);
                      const hostShort = compactHostLabel(bot.hostNodeName);
                      const isBotSelected = isBotsView && activeBotId === bot.id;
                      const isHomeChatActive =
                        mainView === 'chat' &&
                        Boolean(bot.threadId) &&
                        bot.threadId === activeProjId;
                      const rawTime =
                        (homeThread ? resolveThreadQuietTime(homeThread) : null) ??
                        formatQuietTime(bot.lastRunAt);
                      const homeChatTime =
                        isBotRunning || (status.tone === 'run' && rawTime === '正在执行')
                          ? null
                          : rawTime;

                      const hasActiveExtra = extraThreads.some(
                        (bt) => mainView === 'chat' && bt.id === activeProjId,
                      );
                      const isChatCollapsed =
                        Boolean(collapsedBotChats[bot.id]) &&
                        !hasQuery &&
                        statusFilter === 'all';

                      const showAllExtra =
                        hasQuery ||
                        statusFilter !== 'all' ||
                        Boolean(expandedMoreBotSessions[bot.id]) ||
                        extraThreads.length <= BOT_EXTRA_SESSIONS_PREVIEW;

                      let displayedExtraThreads = extraThreads;
                      if (!showAllExtra) {
                        const keptIds = new Set<string>();
                        for (const bt of extraThreads) {
                          if (
                            bt.id === activeProjId ||
                            isPinned(bt.id) ||
                            isSessionRunning(bt) ||
                            isSessionFailed(bt) ||
                            isSessionDecision(bt)
                          ) {
                            keptIds.add(bt.id);
                          }
                        }
                        for (const bt of extraThreads) {
                          if (keptIds.size >= BOT_EXTRA_SESSIONS_PREVIEW) break;
                          keptIds.add(bt.id);
                        }
                        displayedExtraThreads = extraThreads.filter((bt) => keptIds.has(bt.id));
                      }
                      const hiddenExtraCount = extraThreads.length - displayedExtraThreads.length;
                      const hasExtraMenuActions = Boolean(
                        onRenameThread ||
                          onDeleteThread ||
                          onTogglePinThread ||
                          onToggleArchiveThread ||
                          onExportThread,
                      );

                      return (
                        <div key={bot.id} className="sb-bot-item">
                          <div
                            className={`sb-bot-row-wrap ${isBotSelected ? 'active' : ''} ${
                              isBotRunning ? 'is-running' : ''
                            } ${botTodoDecisionCount > 0 ? 'has-decision' : ''} ${
                              isChatCollapsed && (isHomeChatActive || hasActiveExtra)
                                ? 'chat-active-collapsed'
                                : ''
                            }`}
                            onContextMenu={(e) => {
                              e.preventDefault();
                              e.stopPropagation();
                              setThreadCtxMenu(null);
                              setBotCtxMenu({ bot, x: e.clientX + 2, y: e.clientY + 4 });
                            }}
                          >
                            <button
                              type="button"
                              className={`sb-bot-chev-btn ${isChatCollapsed ? '' : 'open'}`}
                              title={isChatCollapsed ? `展开 ${bot.name} 会话` : `收起 ${bot.name} 会话`}
                              aria-label={isChatCollapsed ? `展开 ${bot.name} 会话` : `收起 ${bot.name} 会话`}
                              aria-expanded={!isChatCollapsed}
                              onClick={(e) => {
                                e.stopPropagation();
                                toggleBotChatCollapsed(bot.id);
                              }}
                            >
                              <ChevronRight size={11} strokeWidth={1.75} trigger="none" />
                            </button>
                            <button
                              type="button"
                              className="sb-bot-row"
                              title={`进入 ${bot.name} 主聊天 (${bot.handle}) · ${bot.hostNodeName || '本机'}${
                                botTodoDecisionCount > 0
                                  ? ` · ${botTodoDecisionCount} 项事项待拍板`
                                  : ''
                              }${isBotRunning ? ' · 工作中' : ''}`}
                              onClick={() => handleOpenBotHomeChat(bot)}
                            >
                              <span
                                className={`sb-bot-avatar ${isBotRunning ? 'running' : ''}`}
                                aria-hidden="true"
                              >
                                {isNativeMascotBot(bot) ? (
                                  <KeelMascotSvg size={18} />
                                ) : (
                                  <KeelDinoAvatar
                                    seed={bot.id || bot.name}
                                    size={18}
                                    state={isBotRunning ? 'working' : 'idle'}
                                  />
                                )}
                              </span>
                              <span className="sb-bot-copy">
                                <span className="sb-bot-name">{bot.name}</span>
                                <span className="sb-bot-sub">
                                  <span className="sb-bot-host">{hostShort}</span>
                                  <span className="sb-bot-sep" aria-hidden="true">·</span>
                                  <span className={`sb-bot-status ${status.tone}`}>
                                    {isBotRunning && (
                                      <span className="sb-bot-live-dot" aria-hidden="true" />
                                    )}
                                    <span>{status.label}</span>
                                  </span>
                                </span>
                              </span>
                              {botTodoDecisionCount > 0 && (
                                <span
                                  className="sb-bot-decision-badge mono"
                                  title={`${botTodoDecisionCount} 项事项待拍板`}
                                  aria-label={`${botTodoDecisionCount} 项事项待拍板`}
                                >
                                  <span className="sb-bot-decision-dot" aria-hidden="true" />
                                  <span>
                                    {botTodoDecisionCount > 9 ? '9+' : botTodoDecisionCount}
                                  </span>
                                </span>
                              )}
                              {isBotRunning && (
                                <span className="sb-bot-run-badge" aria-label="工作中">
                                  <LoaderCircle className="run-icon" size={12} strokeWidth={1.9} trigger="none" />
                                </span>
                              )}
                            </button>
                            {onOpenBotChat && (
                              <div className="sb-bot-actions">
                                <button
                                  type="button"
                                  className="sb-bot-new-chat-btn"
                                  title={`与 ${bot.name} 新建独立会话`}
                                  aria-label={`与 ${bot.name} 新建独立会话`}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    expandBotChats(bot.id);
                                    onOpenBotChat(bot, { forceNew: true });
                                    onCloseMobile();
                                  }}
                                >
                                  <Plus size={12} strokeWidth={1.8} trigger="none" />
                                </button>
                              </div>
                            )}
                          </div>
                          <CollapseRegion open={!isChatCollapsed}>
                            <div className="sb-bot-chats-tree">
                            {showHomeRow && (
                              <button
                                type="button"
                                className={`sb-bot-chat-row ${isHomeChatActive ? 'active' : ''} ${
                                  isHomeChatRunning ? 'running' : ''
                                }`}
                                title={`进入 ${bot.name} 主聊天`}
                                onClick={() => handleOpenBotHomeChat(bot)}
                                onContextMenu={(e) => {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  setThreadCtxMenu(null);
                                  setBotCtxMenu({ bot, x: e.clientX + 2, y: e.clientY + 4 });
                                }}
                              >
                                <span
                                  className={`sb-bot-chat-icon ${isHomeChatRunning ? 'running' : ''}`}
                                  aria-hidden="true"
                                >
                                  {isHomeChatRunning ? (
                                    <LoaderCircle className="run-icon" size={12} strokeWidth={1.85} trigger="none" />
                                  ) : (
                                    <MessageCircle size={12} strokeWidth={1.6} trigger="none" />
                                  )}
                                </span>
                                <SessionTitle
                                  className="sb-bot-chat-label"
                                  state={isHomeDecision ? 'decision' : isHomeChatRunning ? 'running' : 'idle'}
                                  unread={isHomeDecision || isHomeUnreadDone}
                                >
                                  主聊天
                                </SessionTitle>
                                {homeSubStats && homeSubStats.waiting > 0 ? (
                                  <span
                                    className="ch-sub-pill warn mono"
                                    title={`${homeSubStats.waiting} 个子任务等待回复`}
                                  >
                                    {homeSubStats.waiting}
                                  </span>
                                ) : homeSubStats && homeSubStats.active > 0 ? (
                                  <span
                                    className="ch-sub-pill mono"
                                    title={`${homeSubStats.active} 个后台子任务执行中`}
                                  >
                                    {homeSubStats.active}
                                  </span>
                                ) : null}
                                <span className="sb-bot-chat-meta">
                                  {homeTodoDecisionCount > 0 ? (
                                    <span
                                      className="sb-todo-decision-pill"
                                      title={`${homeTodoDecisionCount} 项事项待拍板`}
                                    >
                                      <span className="sb-todo-decision-dot" aria-hidden="true" />
                                      <span>
                                        待拍板
                                        {homeTodoDecisionCount > 1
                                          ? ` ${homeTodoDecisionCount}`
                                          : ''}
                                      </span>
                                    </span>
                                  ) : isHomeDecision ? (
                                    <span className="sb-status-icon dec" title="需要你决定">
                                      <MessageCircleQuestion size={12} strokeWidth={1.65} trigger="none" />
                                    </span>
                                  ) : isHomeFailed ? (
                                    <span className="sb-status-icon err" title="执行失败">
                                      <CircleAlert size={12} strokeWidth={1.7} trigger="none" />
                                    </span>
                                  ) : isHomeChatRunning ? (
                                    <span className="sb-bot-chat-running">回复中</span>
                                  ) : (
                                    homeChatTime && <span className="sb-row-time">{homeChatTime}</span>
                                  )}
                                </span>
                              </button>
                            )}
                            {displayedExtraThreads.map((bt) => {
                              const isExtraDelegated = bt.threadSource === 'subagent';
                              const extraDisplayTitle = resolveSidebarThreadDisplayTitle(bt, bot);
                              const isExtraActive = mainView === 'chat' && bt.id === activeProjId;
                              const extraTodoDecisionCount =
                                todoDecisionCountByThreadId?.get(bt.id) ?? 0;
                              const isExtraDec = isSessionDecision(bt);
                              const isExtraFailed = !isExtraDec && isSessionFailed(bt);
                              const isExtraRunning =
                                !isExtraDec && !isExtraFailed && isSessionRunning(bt);
                              const isExtraUnreadDone =
                                !isExtraFailed &&
                                !isExtraRunning &&
                                seenSessions[bt.id] === false &&
                                !isExtraActive;
                              const extraSubStats = childStatsByParent?.[bt.id];
                              const extraTitleState = isExtraFailed
                                ? 'idle'
                                : isExtraDec
                                ? 'decision'
                                : isExtraRunning
                                ? 'running'
                                : bt.projectState;
                              const extraTime = resolveThreadQuietTime(bt);
                              const extraPinned = isPinned(bt.id);
                              const extraRepoName =
                                isExtraDelegated && bt.repo && bt.repo !== GLOBAL_SPACE_ID
                                  ? (repoNameById.get(bt.repo) ?? bt.repo)
                                  : null;
                              const extraParentSlug = bt.parentThreadId
                                ? threadSlugById.get(bt.parentThreadId)
                                : undefined;
                              const extraDetailParts: string[] = [];
                              if (extraRepoName) extraDetailParts.push(`仓库 ${extraRepoName}`);
                              const extraRole = bt.delegatedRole?.trim();
                              if (extraRole && extraRole !== extraDisplayTitle) {
                                extraDetailParts.push(extraRole);
                              }
                              if (bt.slug && extraDisplayTitle !== bt.slug) {
                                extraDetailParts.push(bt.slug);
                              }
                              if (extraParentSlug) extraDetailParts.push(`来自 ${extraParentSlug}`);
                              if (isExtraFailed) extraDetailParts.push('执行失败');
                              const extraRowTitle = isExtraDelegated
                                ? extraDetailParts.length > 0
                                  ? `${extraDisplayTitle} · 委派子会话 · ${extraDetailParts.join(' · ')}`
                                  : `${extraDisplayTitle} · 委派子会话`
                                : extraDisplayTitle;

                              if (renamingId === bt.id && onRenameThread) {
                                return (
                                  <div key={bt.id} className="sb-bot-chat-wrap active">
                                    <div className="sb-bot-chat-rename-row">
                                      <span className="sb-bot-chat-icon" aria-hidden="true">
                                        {isExtraDelegated ? (
                                          <GitFork size={11} strokeWidth={1.65} trigger="none" />
                                        ) : (
                                          <MessageSquare size={11} strokeWidth={1.6} trigger="none" />
                                        )}
                                      </span>
                                      <input
                                        ref={renameInputRef}
                                        type="text"
                                        className="sb-thread-rename-input"
                                        aria-label="重命名对话"
                                        value={renameDraft}
                                        onChange={(e) => setRenameDraft(e.target.value)}
                                        onBlur={() => commitRename(bt)}
                                        onKeyDown={(e) => {
                                          if (renameIme.handleImeKeyDown(e)) return;
                                          if (e.key === 'Enter') {
                                            e.preventDefault();
                                            commitRename(bt);
                                          } else if (e.key === 'Escape') {
                                            e.preventDefault();
                                            setRenamingId(null);
                                          }
                                        }}
                                        {...renameIme.compositionProps}
                                      />
                                    </div>
                                  </div>
                                );
                              }

                              const openExtraMenuAt = (x: number, y: number) => {
                                if (!hasExtraMenuActions) return;
                                setBotCtxMenu(null);
                                setThreadCtxMenu({ thread: bt, ownerBot: bot, x, y });
                              };

                              return (
                                <div
                                  key={bt.id}
                                  className={`sb-bot-chat-wrap ${isExtraActive ? 'active' : ''} ${
                                    hasExtraMenuActions ? 'has-actions' : ''
                                  }`}
                                  onContextMenu={(e) => {
                                    if (!hasExtraMenuActions) return;
                                    e.preventDefault();
                                    e.stopPropagation();
                                    openExtraMenuAt(e.clientX + 2, e.clientY + 4);
                                  }}
                                >
                                  <button
                                    type="button"
                                    className={`sb-bot-chat-row ${isExtraActive ? 'active' : ''} ${
                                      isExtraRunning ? 'running' : ''
                                    } ${isExtraDelegated ? 'is-delegated' : ''}`}
                                    title={extraRowTitle}
                                    onClick={() => {
                                      if (isExtraDelegated) {
                                        onSwitchProject(bt.id, bt.repo);
                                      } else if (onOpenBotChat) {
                                        onOpenBotChat(bot, { threadId: bt.id });
                                      } else {
                                        onSwitchProject(bt.id, bt.repo);
                                      }
                                      onCloseMobile();
                                    }}
                                  >
                                    <span
                                      className={`sb-bot-chat-icon ${isExtraRunning ? 'running' : ''}`}
                                      aria-hidden="true"
                                    >
                                      {isExtraRunning ? (
                                        <LoaderCircle className="run-icon" size={11} strokeWidth={1.85} trigger="none" />
                                      ) : isExtraDelegated ? (
                                        <GitFork size={11} strokeWidth={1.65} trigger="none" />
                                      ) : (
                                        <MessageSquare size={11} strokeWidth={1.6} trigger="none" />
                                      )}
                                    </span>
                                    <SessionTitle
                                      className="sb-bot-chat-label"
                                      state={extraTitleState}
                                      unread={isExtraFailed || isExtraDec || isExtraUnreadDone}
                                    >
                                      {extraDisplayTitle}
                                    </SessionTitle>
                                    {extraRepoName && (
                                      <span
                                        className="sb-bot-chat-repo"
                                        title={`所属仓库：${extraRepoName}`}
                                      >
                                        {extraRepoName}
                                      </span>
                                    )}
                                    {extraPinned && (
                                      <span className="sb-pin-badge" title="已置顶" aria-label="已置顶">
                                        <Pin size={10} strokeWidth={1.7} trigger="none" />
                                      </span>
                                    )}
                                    {extraSubStats && extraSubStats.waiting > 0 ? (
                                      <span
                                        className="ch-sub-pill warn mono"
                                        title={`${extraSubStats.waiting} 个子任务等待回复`}
                                      >
                                        {extraSubStats.waiting}
                                      </span>
                                    ) : extraSubStats && extraSubStats.active > 0 ? (
                                      <span
                                        className="ch-sub-pill mono"
                                        title={`${extraSubStats.active} 个后台子任务执行中`}
                                      >
                                        {extraSubStats.active}
                                      </span>
                                    ) : null}
                                    <span className="sb-bot-chat-meta">
                                      {isExtraFailed ? (
                                        <span className="sb-status-icon err" title="执行失败">
                                          <CircleAlert size={12} strokeWidth={1.7} trigger="none" />
                                        </span>
                                      ) : isExtraDec && extraTodoDecisionCount > 0 ? (
                                        <span
                                          className="sb-todo-decision-pill"
                                          title={`${extraTodoDecisionCount} 项事项待拍板`}
                                        >
                                          <span
                                            className="sb-todo-decision-dot"
                                            aria-hidden="true"
                                          />
                                          <span>
                                            待拍板
                                            {extraTodoDecisionCount > 1
                                              ? ` ${extraTodoDecisionCount}`
                                              : ''}
                                          </span>
                                        </span>
                                      ) : isExtraDec ? (
                                        <span
                                          className="sb-status-icon dec"
                                          title={
                                            isSidebarThreadWaitingReply(bt)
                                              ? '等待回复'
                                              : '需要你决定'
                                          }
                                        >
                                          <MessageCircleQuestion size={12} strokeWidth={1.65} trigger="none" />
                                        </span>
                                      ) : isExtraRunning ? (
                                        <span className="sb-bot-chat-running">
                                          {isExtraDelegated ? '执行中' : '回复中'}
                                        </span>
                                      ) : (
                                        extraTime && <span className="sb-row-time">{extraTime}</span>
                                      )}
                                    </span>
                                  </button>
                                  {hasExtraMenuActions && (
                                    <div className="sb-bot-chat-actions">
                                      <button
                                        type="button"
                                        className="sb-row-act-btn"
                                        title="会话操作（重命名 / 置顶 / 归档 / 删除）"
                                        aria-label={`${bt.slug} 更多操作`}
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          const rc = e.currentTarget.getBoundingClientRect();
                                          openExtraMenuAt(rc.left, rc.bottom + 4);
                                        }}
                                      >
                                        <MoreHorizontal size={12} strokeWidth={1.65} trigger="none" />
                                      </button>
                                    </div>
                                  )}
                                </div>
                              );
                            })}
                            {!hasQuery && statusFilter === 'all' && hiddenExtraCount > 0 && (
                              <button
                                type="button"
                                className="sb-bot-chat-more-btn"
                                onClick={() =>
                                  setExpandedMoreBotSessions((prev) => ({
                                    ...prev,
                                    [bot.id]: true,
                                  }))
                                }
                              >
                                展开其余 {hiddenExtraCount} 个会话
                              </button>
                            )}
                            {!hasQuery &&
                              statusFilter === 'all' &&
                              Boolean(expandedMoreBotSessions[bot.id]) &&
                              extraThreads.length > BOT_EXTRA_SESSIONS_PREVIEW && (
                                <button
                                  type="button"
                                  className="sb-bot-chat-more-btn"
                                  onClick={() =>
                                    setExpandedMoreBotSessions((prev) => ({
                                      ...prev,
                                      [bot.id]: false,
                                    }))
                                  }
                                >
                                  收起多余会话
                                </button>
                              )}
                            </div>
                          </CollapseRegion>
                        </div>
                      );
                    })}
                  </div>
                  </CollapseRegion>
                )}

                {statusFilter === 'all' && !hasQuery && (
                  <button
                    type="button"
                    className={`sb-nav-row ${mainView === 'mesh' ? 'active' : ''}`}
                    onClick={() => {
                      onSetMainView(mainView === 'mesh' ? 'chat' : 'mesh');
                      onCloseMobile();
                    }}
                  >
                    <Waypoints size={14} strokeWidth={1.6} trigger="none" />
                    <span className="sb-nav-label">Keel Connect</span>
                    {meshInitialized && meshOnlineCount > 0 ? (
                      <span className="sb-mesh-live">
                        <span className="mesh-dot ok" aria-hidden="true" />
                        <span>{meshOnlineCount} 在线</span>
                      </span>
                    ) : null}
                  </button>
                )}
              </div>
            )}

            {/* 2. Lower Workspace Pane: Free Space + Projects + Archived (collapsible to expand Bot list) */}
            {hasAnyLowerSection && (
              <div
                className={`sb-scroll sb-lower-pane ${lowerAllCollapsed ? 'all-collapsed' : ''}`}
                data-lower-collapsed={lowerAllCollapsed ? 'true' : 'false'}
              >
                {/* 3. Free Space (Flat List of Non-Repo Threads) */}
                {hasFreeSpaceSection && (
                  <section className="sb-section" aria-label="自由空间">
                    <div className={`sb-sec-head first ${!freeSpaceOpen ? 'is-collapsed' : ''}`}>
                      <button
                        type="button"
                        className={`sb-sec-toggle ${isFilteredSidebar ? 'is-locked' : ''}`}
                        aria-expanded={freeSpaceOpen}
                        title={
                          isFilteredSidebar
                            ? '自由空间（筛选中自动展开）'
                            : freeSpaceOpen
                            ? '收起自由空间，为 Bot 栏腾出空间'
                            : '展开自由空间'
                        }
                        onClick={() => {
                          if (!isFilteredSidebar) toggleFreeSpaceCollapsed();
                        }}
                      >
                        <ChevronRight
                          size={12}
                          strokeWidth={1.75}
                          trigger="none"
                          className={`sb-chevron ${freeSpaceOpen ? 'open' : ''}`}
                        />
                        <span className="sb-sec-label">自由空间</span>
                        <span className="sb-sec-count">{visibleGlobalChats.length}</span>
                      </button>
                    </div>
                    <CollapseRegion open={freeSpaceOpen}>
                      <div className="sb-sec-body">
                        {visibleGlobalChats.map((p) => renderThreadRow(p, GLOBAL_SPACE_ID))}
                      </div>
                    </CollapseRegion>
                  </section>
                )}

                {/* 4. Projects (Flat 2-Level Workspace Hierarchy) */}
                {hasProjectsSection && (
                  <section className="sb-section" aria-label="项目">
                    <div
                      className={`sb-sec-head ${!hasFreeSpaceSection ? 'first' : ''} ${
                        !projectsOpen ? 'is-collapsed' : ''
                      }`}
                    >
                      <button
                        type="button"
                        className={`sb-sec-toggle ${isFilteredSidebar ? 'is-locked' : ''}`}
                        aria-expanded={projectsOpen}
                        title={
                          isFilteredSidebar
                            ? '项目（筛选中自动展开）'
                            : projectsOpen
                            ? '收起项目，为 Bot 栏腾出空间'
                            : '展开项目'
                        }
                        onClick={() => {
                          if (!isFilteredSidebar) toggleProjectsSectionCollapsed();
                        }}
                      >
                        <ChevronRight
                          size={12}
                          strokeWidth={1.75}
                          trigger="none"
                          className={`sb-chevron ${projectsOpen ? 'open' : ''}`}
                        />
                        <span className="sb-sec-label">项目</span>
                        {filteredRepoEntries.length > 0 && (
                          <span className="sb-sec-count">{filteredRepoEntries.length}</span>
                        )}
                      </button>
                      <div className="sb-sec-actions">
                        <button
                          type="button"
                          className="sb-sec-icon-btn"
                          title="打开项目"
                          aria-label="打开项目"
                          onClick={onOpenRepoModal}
                        >
                          <Plus size={14} strokeWidth={1.75} trigger="none" />
                        </button>
                      </div>
                    </div>

                    <CollapseRegion open={projectsOpen}>
                      <div className="sb-sec-body">
                        {repos.length === 0 && !hasQuery && (
                          <button
                            type="button"
                            className="sb-thread-row muted"
                            onClick={onOpenRepoModal}
                          >
                            <span className="sb-thread-icon" aria-hidden="true">
                              <FolderPlus size={14} strokeWidth={1.6} trigger="none" />
                            </span>
                            <span className="sb-thread-title">打开本地项目…</span>
                          </button>
                        )}

                        {filteredRepoEntries.map(({ repo: r, threads: items, forceExpand }) => {
                          const isExp = forceExpand || Boolean(expandedRepos[r.id]);
                          const hasFailed = items.some((p) => isSessionFailed(p));
                          const hasDecision = items.some((p) => isSessionDecision(p));
                          const hasRunning = items.some((p) => isSessionRunning(p));
                          const hasUnreadDone = items.some(
                            (p) =>
                              !isSessionRunning(p) &&
                              seenSessions[p.id] === false &&
                              p.id !== activeProjId,
                          );
                          const collapsedRunning = !isExp && !hasDecision && !hasFailed && hasRunning;

                          return (
                            <div className="sb-proj-group" key={r.id}>
                              <div
                                className="sb-proj-row"
                                onContextMenu={(e) => {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  setThreadCtxMenu(null);
                                  setBotCtxMenu(null);
                                  onOpenRepoMenu(r.id, e.clientX + 2, e.clientY + 6);
                                }}
                              >
                                <button
                                  type="button"
                                  className="sb-proj-main"
                                  aria-expanded={isExp}
                                  onClick={() => onToggleRepoExpand(r.id)}
                                >
                                  <ChevronRight
                                    size={12}
                                    strokeWidth={1.75}
                                    trigger="none"
                                    className={`sb-chevron ${isExp ? 'open' : ''}`}
                                  />
                                  <span className="sb-proj-badge" aria-hidden="true">
                                    {(r.short || r.name.charAt(0) || 'P').slice(0, 1)}
                                  </span>
                                  <SessionTitle
                                    className="sb-proj-name"
                                    state={collapsedRunning ? 'running' : 'idle'}
                                    unread={!isExp && (hasDecision || hasFailed || hasUnreadDone)}
                                  >
                                    {r.name}
                                  </SessionTitle>
                                  {r.firewall && (
                                    <span className="fw-lock" title="记忆已隔离">
                                      <Lock size={11} strokeWidth={1.6} trigger="none" />
                                    </span>
                                  )}
                                </button>

                                <div className="sb-proj-tail">
                                  {!isExp && hasDecision ? (
                                    <span className="sb-status-icon dec" title="需要你决定">
                                      <MessageCircleQuestion size={13} strokeWidth={1.65} trigger="none" />
                                    </span>
                                  ) : !isExp && hasFailed ? (
                                    <span className="sb-status-icon err" title="有子任务执行失败">
                                      <CircleAlert size={13} strokeWidth={1.7} trigger="none" />
                                    </span>
                                  ) : !isExp && hasRunning ? (
                                    <span className="sb-status-icon run" title="执行中">
                                      <LoaderCircle className="run-icon" size={13} strokeWidth={1.65} trigger="none" />
                                    </span>
                                  ) : !isExp && items.length > 0 ? (
                                    <span className="sb-proj-count">{items.length}</span>
                                  ) : null}
                                </div>

                                <div className="sb-proj-actions">
                                  <button
                                    type="button"
                                    className="sb-row-act-btn"
                                    title="项目设置"
                                    aria-label={`${r.name} 项目设置`}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      setThreadCtxMenu(null);
                                      setBotCtxMenu(null);
                                      const rc = (e.currentTarget as HTMLElement).getBoundingClientRect();
                                      onOpenRepoMenu(r.id, rc.left, rc.bottom + 4);
                                    }}
                                  >
                                    <MoreHorizontal size={13} strokeWidth={1.65} trigger="none" />
                                  </button>
                                  <button
                                    type="button"
                                    className="sb-proj-new-btn"
                                    title={`在 ${r.name} 新建线程`}
                                    aria-label={`在 ${r.name} 新建线程`}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      onStartNewChat(r.id);
                                      onCloseMobile();
                                    }}
                                  >
                                    <Plus size={11} strokeWidth={2} trigger="none" />
                                    <span>新线程</span>
                                  </button>
                                </div>
                              </div>

                              <CollapseRegion open={isExp}>
                                <div className="sb-proj-threads">
                                  {items.length === 0 ? (
                                    <button
                                      type="button"
                                      className="sb-thread-row muted"
                                      onClick={() => {
                                        onStartNewChat(r.id);
                                        onCloseMobile();
                                      }}
                                    >
                                      <span className="sb-thread-icon" aria-hidden="true">
                                        <Plus size={13} strokeWidth={1.7} trigger="none" />
                                      </span>
                                      <span className="sb-thread-title">开启首条对话</span>
                                    </button>
                                  ) : (
                                    items.map((p) => renderThreadRow(p, r.id))
                                  )}
                                </div>
                              </CollapseRegion>
                            </div>
                          );
                        })}
                      </div>
                    </CollapseRegion>
                  </section>
                )}

                {hasArchivedSection && (
                  <section className="sb-archived-section" aria-label="已归档对话">
                    <button
                      type="button"
                      className="sb-archived-toggle"
                      aria-expanded={archivedExpanded}
                      onClick={() => setArchivedExpanded((v) => !v)}
                    >
                      <ChevronRight
                        size={12}
                        strokeWidth={1.75}
                        trigger="none"
                        className={`sb-chevron ${archivedExpanded ? 'open' : ''}`}
                      />
                      <Archive size={12} strokeWidth={1.6} trigger="none" />
                      <span>已归档</span>
                      <span className="sb-sec-count">{archivedThreads.length}</span>
                    </button>
                    <CollapseRegion open={archivedExpanded}>
                      <div className="sb-proj-threads">
                        {archivedThreads.map((p) => renderThreadRow(p, p.repo))}
                      </div>
                    </CollapseRegion>
                  </section>
                )}

                {hasLowerEmptyState && (
                  <div className="sb-search-empty">
                    <span>
                      {hasQuery
                        ? '未找到匹配的 Bot、项目或对话'
                        : statusFilter === 'running'
                        ? '当前没有运行中的对话线程'
                        : '当前没有待处理的对话线程'}
                    </span>
                    <button
                      type="button"
                      className="sb-search-empty-btn"
                      onClick={() => {
                        if (hasQuery) {
                          setSearchQuery('');
                          searchInputRef.current?.focus();
                        }
                        if (statusFilter !== 'all') {
                          setStatusFilter('all');
                        }
                      }}
                    >
                      {hasQuery && statusFilter !== 'all'
                        ? '重置搜索与筛选'
                        : hasQuery
                        ? '清除搜索'
                        : '查看全部线程'}
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>

          {/* Bottom 1-Row Quiet Dock (扩展 + 设置；账号登录集成在设置 → 账号与同步) */}
          <div className="sb-foot">
            <button
              type="button"
              className={`sb-foot-btn ${mainView === 'extensions' ? 'active' : ''}`}
              title="扩展"
              aria-label="扩展"
              aria-current={mainView === 'extensions' ? 'page' : undefined}
              onClick={() => {
                onSetMainView(mainView === 'extensions' ? 'chat' : 'extensions');
                onCloseMobile();
              }}
            >
              <Blocks size={15} strokeWidth={1.6} />
            </button>
            <button
              type="button"
              className={`sb-foot-btn ${mainView === 'settings' ? 'active' : ''}`}
              title={`设置 (${settingsShortcut})`}
              aria-label="设置"
              aria-current={mainView === 'settings' ? 'page' : undefined}
              onClick={() => {
                onSetMainView(mainView === 'settings' ? 'chat' : 'settings');
                onCloseMobile();
              }}
            >
              <Sliders size={15} strokeWidth={1.6} />
            </button>
          </div>
        </>
      )}

      {threadCtxMenu && (
        <div
          ref={sidebarCtxMenuRef}
          className="sb-thread-ctx-menu"
          role="menu"
          aria-label={`对话操作 · ${threadCtxMenu.thread.slug}`}
          style={{ left: sidebarCtxPos.left, top: sidebarCtxPos.top }}
          onMouseDown={(e) => e.stopPropagation()}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
        >
          {onRenameThread && (
            <button
              type="button"
              role="menuitem"
              className="sb-thread-ctx-item"
              onClick={() => {
                const target = threadCtxMenu.thread;
                const ownerBot = threadCtxMenu.ownerBot;
                setThreadCtxMenu(null);
                startInlineRename(target.id, resolveSidebarThreadDisplayTitle(target, ownerBot));
              }}
            >
              <Pencil size={13} strokeWidth={1.6} trigger="none" />
              <span>重命名对话</span>
            </button>
          )}
          {onTogglePinThread && (
            <button
              type="button"
              role="menuitem"
              className="sb-thread-ctx-item"
              onClick={() => {
                const id = threadCtxMenu.thread.id;
                setThreadCtxMenu(null);
                onTogglePinThread(id);
              }}
            >
              <Pin size={13} strokeWidth={1.6} trigger="none" />
              <span>{isPinned(threadCtxMenu.thread.id) ? '取消置顶' : '置顶对话'}</span>
            </button>
          )}
          {onToggleArchiveThread && (
            <button
              type="button"
              role="menuitem"
              className="sb-thread-ctx-item"
              onClick={() => {
                const id = threadCtxMenu.thread.id;
                setThreadCtxMenu(null);
                onToggleArchiveThread(id);
              }}
            >
              <Archive size={13} strokeWidth={1.6} trigger="none" />
              <span>{isArchived(threadCtxMenu.thread.id) ? '取消归档' : '归档对话'}</span>
            </button>
          )}
          {onExportThread && (
            <>
              <div className="sb-thread-ctx-sep" />
              <button
                type="button"
                role="menuitem"
                className="sb-thread-ctx-item"
                onClick={() => {
                  const id = threadCtxMenu.thread.id;
                  setThreadCtxMenu(null);
                  onExportThread(id, 'markdown');
                }}
              >
                <Download size={13} strokeWidth={1.6} trigger="none" />
                <span>导出 Markdown</span>
              </button>
              <button
                type="button"
                role="menuitem"
                className="sb-thread-ctx-item"
                onClick={() => {
                  const id = threadCtxMenu.thread.id;
                  setThreadCtxMenu(null);
                  onExportThread(id, 'json');
                }}
              >
                <Download size={13} strokeWidth={1.6} trigger="none" />
                <span>导出 JSON</span>
              </button>
            </>
          )}
          {onDeleteThread && (
            <>
              <div className="sb-thread-ctx-sep" />
              <button
                type="button"
                role="menuitem"
                className="sb-thread-ctx-item danger"
                onClick={() => {
                  const id = threadCtxMenu.thread.id;
                  setThreadCtxMenu(null);
                  onDeleteThread(id);
                }}
              >
                <Trash size={13} strokeWidth={1.6} trigger="none" />
                <span>删除对话</span>
              </button>
            </>
          )}
        </div>
      )}

      {botCtxMenu && (
        <div
          ref={sidebarCtxMenuRef}
          className="sb-thread-ctx-menu"
          role="menu"
          aria-label={`Bot 操作 · ${botCtxMenu.bot.name}`}
          style={{ left: sidebarCtxPos.left, top: sidebarCtxPos.top }}
          onMouseDown={(e) => e.stopPropagation()}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
        >
          <button
            type="button"
            role="menuitem"
            className="sb-thread-ctx-item"
            onClick={() => {
              const target = botCtxMenu.bot;
              setBotCtxMenu(null);
              handleOpenBotHomeChat(target);
            }}
          >
            <MessageCircle size={13} strokeWidth={1.6} trigger="none" />
            <span>打开主聊天</span>
          </button>
          {onOpenBotChat && (
            <button
              type="button"
              role="menuitem"
              className="sb-thread-ctx-item"
              onClick={() => {
                const target = botCtxMenu.bot;
                setBotCtxMenu(null);
                expandBotChats(target.id);
                onOpenBotChat(target, { forceNew: true });
                onCloseMobile();
              }}
            >
              <Plus size={13} strokeWidth={1.7} trigger="none" />
              <span>新建独立对话</span>
            </button>
          )}
          <button
            type="button"
            role="menuitem"
            className="sb-thread-ctx-item"
            onClick={() => {
              const target = botCtxMenu.bot;
              setBotCtxMenu(null);
              handleSelectBot(target);
            }}
          >
            <Sliders size={13} strokeWidth={1.6} trigger="none" />
            <span>配置 Bot</span>
          </button>
          {botCtxMenu.bot.handle && (
            <>
              <div className="sb-thread-ctx-sep" />
              <button
                type="button"
                role="menuitem"
                className="sb-thread-ctx-item"
                onClick={() => {
                  const handle = botCtxMenu.bot.handle;
                  setBotCtxMenu(null);
                  void ipc.writeClipboardText(handle).catch(() => {});
                }}
              >
                <Copy size={13} strokeWidth={1.6} trigger="none" />
                <span>复制 {botCtxMenu.bot.handle}</span>
              </button>
            </>
          )}
        </div>
      )}
    </aside>
  );
}

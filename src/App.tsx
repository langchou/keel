import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  ArrowLeftRight,
  ChevronDown,
  Clock,
  Copy,
  Download,
  FileDiff,
  FolderOpen,
  Forward,
  GitFork,
  LoaderCircle,
  Lock,
  PanelBottom,
  PanelRightClose,
  PanelRightOpen,
  Pencil,
  Pin,
  Play,
  Plus,
  Server,
  Sliders,
  SquarePen,
  Trash,
  X,
  Zap,
} from 'lucide-react';
import { AccountModal } from './components/AccountModal';
import { BottomStatusBar } from './components/BottomStatusBar';
import { ChatStarterList } from './components/ChatStarterList';
import {
  CheckpointRestoreModal,
  type TurnCheckpointSummary,
} from './components/CheckpointRestoreModal';
import { Composer, type ComposerHandle } from './components/Composer';
import { HomeView } from './components/HomeView';
import { DesktopConsentGuard } from './components/DesktopConsentGuard';
import { EngineHandoffBanner } from './components/EngineHandoffBanner';
import { EntityMonogram } from './components/EntityMonogram';
import {
  ExtensionConsentModal,
  ExtensionOriginApprovalModal,
  ExtensionRemoveModal,
  ExtensionSettingsModal,
} from './components/ExtensionSettingsModal';
import { ExtensionsView } from './components/ExtensionsView';
import {
  GitCommitPopover,
  type GitBranchItem,
  type GitCommitSummary,
  type RichWorktreeItem,
} from './components/GitCommitPopover';
import {
  GlobalSearchModal,
  downloadThreadExport,
  type MessageSearchHit as UiMessageSearchHit,
  type ThreadExportFormat,
} from './components/GlobalSearchModal';
import {
  LiveStreamView,
  traceLogToToolCalls,
} from './components/LiveStreamView';
import { MeshView } from './components/MeshView';
import { NativeSubagentStrip, type NativeSubagentRun } from './components/NativeSubagentStrip';
import { OnboardingWizard } from './components/OnboardingWizard';
import {
  ImageLightboxModal,
  MessageAttachmentsRow,
} from './components/PromptAttachments';
import {
  QueuedMessagesFeed,
  describeBatchBlockReason,
} from './components/QueuedMessagesFeed';
import {
  AddRepoModal,
  CommandPaletteModal,
  CreateAgentModal,
  DelegateTaskModal,
  HandoffThreadModal,
  ConfirmActionModal,
  TestsPopover,
  ToastRack,
  type CommandItem,
} from './components/Modals';
import type { OpenFilePreviewItem } from './components/FilePreviewPanel';
import type { DecisionCapsuleItem } from './components/motion/DecisionCapsule';
import { m } from 'motion/react';
import { AnchoredPopover } from './components/motion/Overlays';
import { VIEW_TRANSITION } from './lib/motion';
import {
  readSavedSidebarWidth,
  readSavedStageWidth,
  SidebarResizer,
  SplitResizer,
} from './components/motion/SplitResizer';
import { RightStage } from './components/RightStage';
import { isValidStageTab, setRightStageThreadMemoryActiveTab } from './components/RightStageSplitContainer';
import { SettingsView, type SettingsTab } from './components/SettingsView';
import { hydrateExtSettingsFromBackend, useExtSettings } from './components/settings/extSettings';
import { ShortcutsModal } from './components/ShortcutsModal';
import { Sidebar, isVisibleThread, type MainView } from './components/Sidebar';
import {
  buildRegisteredBotHandleSignature,
  computeRunningBotIds,
  isBotOwnedThread,
  isSettledDelegatedStatus,
  isSidebarThreadFailed,
  isSidebarThreadWaitingReply,
  parseRegisteredBotHandleSignature,
  reconcileSettledSubagents,
  resolveStartupActiveThread,
} from './lib/sidebarBots';
import { StreamItemRow, type StreamItemRowActions } from './components/StreamItemRow';
import { TitleBar, WindowResizeHandles } from './components/TitleBar';
import type {
  TriageApprovalItem,
  TriageBotRunItem,
  TriageCompletedItem,
  TriageInboxPopoverProps,
  TriageInterruptedItem,
} from './components/TriageInboxPopover';
import { ChatScrollNavigator } from './components/TurnActionBar';
import { TurnErrorBanner, type TurnErrorFallbackEngine } from './components/TurnErrorBanner';
import { UpdateRestartModal, WhatsNewModal } from './components/UpdateModals';
import { UnifiedBotsView } from './components/UnifiedBotsView';
import { BUNDLED_CHANGELOG_MD } from './data/bundledChangelog';
import {
  ENGINE_META,
  SessionTitle,
} from './components/VendorLogo';
import { useImeGuard } from './lib/ime';
import { extractBotPurpose, parseBotOrcaConfig } from './data/botTemplates';
import {
  VirtualizedStreamList,
  type VirtualizedStreamListHandle,
} from './components/VirtualizedStreamList';
import {
  MainContextMenu,
  inspectMainContextMenuTarget,
  type MainContextMenuSnapshot,
} from './components/MainContextMenu';
import { buildMainContextMenuEntries } from './components/mainContextMenuBuilder';
import { clearXtermInstance } from './components/XtermTerminal';
import { createEmptyDraftThread, createSeedBootstrapState, GLOBAL_SPACE_ID, THEMES } from './data/seed';
import { mergeHydratedPendingApprovals } from './lib/daemonUiModel';
import { getDaemonRuntime } from './lib/transport';
import { resolveSafeWorkspaceScanPath } from './lib/workspacePathGuard';
import {
  appendComposerDraftAttachments,
  clearComposerDraft,
  flushComposerDrafts,
  getComposerDraftAttachments,
  getComposerDraftText,
  hasComposerDraft,
  moveComposerDraft,
  removeComposerDraftAttachment,
  setComposerDraftAttachments,
  setComposerDraftMention,
  setComposerDraftSnippets,
  setComposerDraftText,
  useComposerDraftAttachments,
  useComposerDraftMention,
} from './lib/composerDraftStore';
import {
  insertImagePlaceholdersAtSelection,
  isValidImageIndex,
  removeImagePlaceholderFromText,
} from './lib/imagePlaceholders';
import {
  ExtensionHostRuntime,
  formatExtensionKeybindingHint,
  isExtensionRunnable,
  matchesExtensionKeybinding,
  needsCapabilityConsent,
  parseExtensionDeepLink,
} from './lib/extensionHostRuntime';
import {
  filterVisibleStreamItems,
  hasVisibleAssistantContent,
  sanitizeAssistantDisplayText,
} from './lib/assistantSanitize';
import { ipc, isTauriRuntime, openExternalUrl, setActiveRemoteHost, subscribeEvent } from './lib/ipc';
import {
  dedupeAppendStreamItem,
  hasStreamOverlap,
  isConfirmedEmptyThread,
  mergeHydratedThreadStream,
  mergeLightweightThreadMeta,
} from './lib/streamHydration';
import { formatMeshNetworkChannelSummary } from './lib/meshDisplay';
import {
  matchModelAndEffortFromQuery,
  resolveKeelSlashCommand,
  ruleEntriesToSkillCandidates,
  type LocalSkillCandidate,
  type ResolvedSlashAction,
} from './lib/slashCommands';
import {
  findBlockedRemoteBotMentions,
  formatSelectionCiteInsertion,
  parseGitReflogCommits,
  SELECTION_CITE_EVENTS,
  WorkspaceFileLru,
  type MentionCommitCandidate,
  type MentionTerminalCandidate,
  type SelectionCiteDetail,
} from './lib/contextMentions';
import {
  applyEffectiveThreadConfigOptions,
  classifyConfigOptionKind,
  filterDelegatableMentionTargets,
  findStandaloneChatBot,
  findThreadBoundBot,
  inferLastAssistantEngine,
  resolveBotChatInitialEngine,
  resolvePromptTurnRouting,
  updateSelectionForConfigChange,
  updateSelectionForEngineSwitch,
  type ThreadComposerSelection,
} from './lib/botChatEngine';
import {
  extractConfigOptionValue,
  filterVisibleQueuedCards,
  mergeQueueSnapshot,
  normalizeConfigValue,
  resolveActiveSessionModelConfig,
} from './lib/queueModelConfig';
import { summarizeNotificationText } from './lib/notificationPreview';
import {
  beginOptimisticStream,
  clearStreamBySession,
  clearThreadStream,
  consumeLastThreadThought,
  getThreadStream,
  hydrateThreadLiveStream,
  markThreadCancelling,
  pushAcpStreamEvent,
  useRunningStreamThreadIds,
  useThreadActiveSessionId,
  useThreadContextUsage,
} from './lib/streamStore';
import {
  buildPendingDecisionTodoIndex,
  computeSubthreadTabAutoAction,
  computeTodoTabAutoAction,
  EMPTY_PENDING_DECISION_TODO_INDEX,
  resolveCollapsedStageToggleIndicator,
  resolveRightStageExpandAction,
  shouldClearSelectedTodoOnDecisionExpand,
  sortBotTodos,
  summarizeBotTodos,
  upsertScopedBotTodo,
} from './lib/subthreadLiveProgress';
import { APP_BUILD_VERSION } from './lib/appVersion';
import { syncWindowBackgroundColor, useWindowChromeState } from './lib/window';
import {
  IDLE_ACTIVE_WORK,
  cleanVersionString,
  deferReadyUpdate,
  evaluateWhatsNewOnStartup,
  hydrateReadyUpdateFromPending,
  isSameVersion,
  isVersionUpgrade,
  resolveInstallCompletion,
  resolveVersionReleaseNotes,
  summarizeActiveWorkForRestart,
  type OnlineReleaseCandidate,
  type ReadyUpdateState,
} from './lib/updaterFlow';
import { SwipeNavigationHint, useHistorySwipe } from './lib/useHistorySwipe';
import {
  createToastController,
  type ToastController,
  type ToastItem,
  type ToastPushOptions,
  type ToastTone,
} from './lib/toastQueue';
import {
  makeExtensionStageTab,
  type StageTab,
  type ThreadUiMetaPatch,
} from './types/ipc';
import type {
  ExtGrantsUpdatedEvent,
  ExtNavigateEvent,
  ExtOriginApprovalNeededEvent,
  ExtRegistryUpdatedEvent,
  ExtReloadedEvent,
  ExtRemovedEvent,
  ExtSettingsChangedEvent,
  ExtensionCommandSchema,
  ExtensionDescriptor,
  ExtensionStatusBarPillProps,
  ExtensionStatusBarState,
  ManifestCapability,
  PendingOriginPrompt,
} from './types/extensions';
import type {
  AccountStateSnapshot,
  AcpCommandsUpdatedEvent,
  AcpEngineConfigState,
  AcpPermissionRequestEvent,
  AcpPlanEntry,
  AcpPlanUpdatedEvent,
  AcpSessionClosedEvent,
  AcpSessionUpdateEvent,
  AcpSlashCommand,
  AcpSteerStatusEvent,
  AcpToolActivityEvent,
  AcpTurnError,
  AcpTurnErrorEvent,
  AcpTurnFinishedEvent,
  AcpTurnStartedEvent,
  AppSettings,
  BootstrapState,
  BotRunRecord,
  BotTodoDeletedEvent,
  BotTodoRecord,
  BotTodoUpdatedEvent,
  CodeSymbolItem,
  CreateGlobalAgentRequest,
  DelegateTaskRequest,
  DesktopMediaStatusSnapshot,
  DiskBudgetStatusSnapshot,
  DiskGcResult,
  DispatchSwarmWorkerRequest,
  EngineHandoffSummary,
  EngineHealthProbeResult,
  EngineId,
  EngineInfo,
  EngineLoginCommandSpec,
  EnginesProbedEvent,
  ForgeIssueItem,
  GlobalAgent,
  HandoffThreadRequest,
  HookRunRecord,
  PromptDeliveryPreference,
  QueuedMessageCard,
  QueuedSendNowMode,
  StarterPromptItem,
  ThreadQueueSnapshot,
  ThreadStreamPage,
  WorkspaceTreeNode,
  InlineNote,
  KeelExtension,
  LivingArtifact,
  LocalInboundPolicy,
  McpHubInfo,
  MemoryScope,
  MeshConfigureNodeTransportRequest,
  MeshCreateEnrollTicketRequest,
  MeshEnrollDeviceRequest,
  MeshEnrollServerViaSshRequest,
  MeshEnrollServerViaSshResult,
  MeshEnrollTicketResult,
  MeshPrebindServerSshRequest,
  MeshProbeNodeTransportResult,
  MeshRevokeNodeRequest,
  MeshStatusSnapshot,
  MeshSyncNowRequest,
  MeshSyncStatusSnapshot,
  OrchestrationChildUpdateEvent,
  OrchestrationHandoffCreatedEvent,
  OrchestrationQuiescenceEvent,
  PluginCategory,
  ProjectRun,
  PromptAttachment,
  PtyExitEvent,
  RemoteHostStatus,
  RepoWorkspace,
  SharedBotRecord,
  SharedBotRunResult,
  StreamItem,
  StructuredQuestionAnswer,
  StructuredQuestionSet,
  SwarmBoardPost,
  SwarmWorkerSpec,
  ThreadTitleUpdatedEvent,
  ThemeId,
  ThreadFlagsRecord,
  ThreadLeaseSummary,
  TrayFocusThreadPayload,
  TrayThreadSummary,
  TurnCheckpointRecord,
  UpdateCheckResult,
  UpdateInstallResult,
  UpdateProgressEvent,
  UpdaterStateSnapshot,
  UpsertSharedBotRequest,
  WorkerNode,
  WorkspaceFilesChangedEvent,
} from './types/ipc';
import {
  buildRoutedPromptForTarget,
  extractRoutedTargets,
} from './lib/mentionRouting';

function renderUserText(text: string): React.ReactNode {
  const parts = text.split(/(`[^`]+`|(?<![a-zA-Z0-9._+-])@[a-zA-Z0-9][\w.-]*)/g);
  return parts.map((part, i) => {
    if (part.startsWith('`') && part.endsWith('`')) return <code key={i}>{part.slice(1, -1)}</code>;
    if (/^@[a-zA-Z0-9][\w.-]*$/.test(part)) return <span key={i} className="mention-ink">{part}</span>;
    return <React.Fragment key={i}>{part}</React.Fragment>;
  });
}

function dedupeBoardPosts(posts: SwarmBoardPost[]): SwarmBoardPost[] {
  const seen = new Set<string>();
  const out: SwarmBoardPost[] = [];
  for (const post of posts) {
    if (!post?.id || seen.has(post.id)) continue;
    seen.add(post.id);
    out.push(post);
  }
  return out;
}

function upsertStreamItem(stream: StreamItem[], item: StreamItem): StreamItem[] {
  return dedupeAppendStreamItem(stream, item);
}

function nowTimeStr(): string {
  const d = new Date();
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

interface LegacyQueuedPrompt {
  id: string;
  text: string;
  mention?: string | null;
  engine: EngineId;
  customAgentId?: string | null;
  attachments?: PromptAttachment[];
  queuedAt?: string;
}

const LEGACY_QUEUED_PROMPTS_STORAGE_KEY = 'keel:queued-prompts:v1';
const UNREAD_THREADS_STORAGE_KEY = 'keel:unread-threads:v1';

function loadPersistedUnreadSessions(): Record<string, boolean> {
  if (typeof window === 'undefined') return {};
  try {
    const raw = window.localStorage.getItem(UNREAD_THREADS_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return {};
    const out: Record<string, boolean> = {};
    for (const id of parsed) {
      if (typeof id === 'string' && id.trim()) {
        out[id] = false;
      }
    }
    return out;
  } catch {
    return {};
  }
}

function savePersistedUnreadSessions(seen: Record<string, boolean>): void {
  if (typeof window === 'undefined') return;
  try {
    const unreadIds = Object.entries(seen)
      .filter(([, isSeen]) => isSeen === false)
      .map(([id]) => id);
    if (unreadIds.length === 0) {
      window.localStorage.removeItem(UNREAD_THREADS_STORAGE_KEY);
    } else {
      window.localStorage.setItem(UNREAD_THREADS_STORAGE_KEY, JSON.stringify(unreadIds.slice(0, 200)));
    }
  } catch {
    // Ignore storage quota errors
  }
}

function sanitizeAttachmentForStorage(att: PromptAttachment): PromptAttachment {
  // Never bloat localStorage / SQLite with huge base64 strings when a real local disk path exists;
  // in browser-only dev mode keep modest thumbnails (< 180 KB) so preview survives refresh.
  const keepPreview =
    !isTauriRuntime() &&
    typeof att.previewDataUrl === 'string' &&
    att.previewDataUrl.length < 180_000;
  return {
    id: att.id,
    kind: att.kind,
    path: att.path,
    name: att.name,
    mimeType: att.mimeType ?? null,
    isDirectory: Boolean(att.isDirectory),
    ...(att.kind === 'image' && isValidImageIndex(att.imageIndex)
      ? { imageIndex: att.imageIndex }
      : {}),
    ...(keepPreview ? { previewDataUrl: att.previewDataUrl } : {}),
  };
}

function stripAttachmentPreviewForIpc(att: PromptAttachment): PromptAttachment {
  return {
    id: att.id,
    kind: att.kind,
    path: att.path,
    name: att.name,
    mimeType: att.mimeType ?? null,
    isDirectory: Boolean(att.isDirectory),
    ...(att.kind === 'image' && isValidImageIndex(att.imageIndex)
      ? { imageIndex: att.imageIndex }
      : {}),
  };
}

function loadLegacyPersistedQueuesOnce(): Record<string, LegacyQueuedPrompt[]> {
  if (typeof window === 'undefined') return {};
  try {
    const raw = window.localStorage.getItem(LEGACY_QUEUED_PROMPTS_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const out: Record<string, LegacyQueuedPrompt[]> = {};
    for (const [tid, list] of Object.entries(parsed as Record<string, unknown>)) {
      if (!tid || !Array.isArray(list)) continue;
      const valid = list.filter(
        (item): item is LegacyQueuedPrompt =>
          Boolean(item) &&
          typeof item === 'object' &&
          typeof (item as LegacyQueuedPrompt).id === 'string' &&
          typeof (item as LegacyQueuedPrompt).text === 'string' &&
          typeof (item as LegacyQueuedPrompt).engine === 'string',
      );
      if (valid.length > 0) out[tid] = valid;
    }
    return out;
  } catch {
    return {};
  }
}

const ONBOARDING_SKIPPED_STORAGE_KEY = 'keel:onboarding:completed:v2';

function readOnboardingSkipped(): boolean {
  if (typeof window === 'undefined') return false;
  try {
    return window.localStorage.getItem(ONBOARDING_SKIPPED_STORAGE_KEY) === '1';
  } catch {
    return false;
  }
}

function writeOnboardingSkipped(skipped: boolean): void {
  if (typeof window === 'undefined') return;
  try {
    if (skipped) {
      window.localStorage.setItem(ONBOARDING_SKIPPED_STORAGE_KEY, '1');
    } else {
      window.localStorage.removeItem(ONBOARDING_SKIPPED_STORAGE_KEY);
    }
  } catch {
    // ignore storage errors
  }
}

function formatStructuredQuestionAnswersSummary(
  set: StructuredQuestionSet,
  answers: StructuredQuestionAnswer[],
): string {
  const lines = [`### 澄清问题已回复：${set.title}`];
  set.questions.forEach((q, idx) => {
    const ans = answers.find((a) => a.questionId === q.id);
    const chosen: string[] = [];
    if (ans) {
      for (const oid of ans.selectedOptions) {
        const opt = q.options.find((o) => o.id === oid || o.label === oid);
        chosen.push(opt ? opt.label : oid);
      }
      if (ans.freeText?.trim()) {
        chosen.push(`补充说明：${ans.freeText.trim()}`);
      }
    }
    const val = chosen.length > 0 ? chosen.join('；') : '（未作答）';
    lines.push(`${idx + 1}. **${q.question}** → ${val}`);
  });
  return `${lines.join('\n')}\n\n请基于以上确认结果继续推进。`;
}

export default function App() {
  const initialSeed = useMemo(() => createSeedBootstrapState(), []);
  const urlDeepLink = useMemo(() => {
    if (typeof window === 'undefined') return { view: null, stage: null, theme: null } as const;
    const sp = new URLSearchParams(window.location.search);
    const v = sp.get('view');
    const view: MainView | null =
      v === 'home' || v === 'chat' || v === 'bots' || v === 'mesh' || v === 'agents' || v === 'extensions' || v === 'settings'
        ? v
        : null;
    const st = sp.get('stage');
    const stage: StageTab | null =
      st === 'remote' || st === 'review' || st === 'pty' ? st : null;
    const th = sp.get('theme');
    const theme: AppSettings['theme'] | null =
      th === 'geist' || th === 'linear' || th === 'vesper' || th === 'flexoki' ? th : null;
    return { view, stage, theme };
  }, []);
  const windowChrome = useWindowChromeState();

  const [settings, setSettings] = useState<AppSettings>(() =>
    urlDeepLink.theme ? { ...initialSeed.settings, theme: urlDeepLink.theme } : initialSeed.settings,
  );
  const [engines, setEngines] = useState<EngineInfo[]>(initialSeed.engines);
  const [mcpHub, setMcpHub] = useState<McpHubInfo>(initialSeed.mcpHub);
  const [repos, setRepos] = useState<RepoWorkspace[]>(initialSeed.repos);
  const [extensions, setExtensions] = useState<KeelExtension[]>(initialSeed.extensions);
  const [extensionDescriptors, setExtensionDescriptors] = useState<ExtensionDescriptor[]>([]);
  const [extStatusBarState, setExtStatusBarState] = useState<ExtensionStatusBarState | null>(null);
  const [extConsentModal, setExtConsentModal] = useState<{
    descriptor: ExtensionDescriptor;
    mode: 'initial' | 'reconsent';
    previousCapabilities?: ManifestCapability[];
  } | null>(null);
  const [extSettingsTargetId, setExtSettingsTargetId] = useState<string | null>(null);
  const [extOriginPrompt, setExtOriginPrompt] = useState<ExtOriginApprovalNeededEvent | null>(null);
  const [extRemoveTarget, setExtRemoveTarget] = useState<ExtensionDescriptor | null>(null);
  const [extModalBusy, setExtModalBusy] = useState(false);

  const extRuntime = useMemo(
    () =>
      new ExtensionHostRuntime({
        ipcBridge: {
          extReadBundle: (req) => ipc.extReadBundle(req),
          extHostCall: (req) => ipc.extHostCall(req),
        },
        onOpenSettings: (extId) => {
          setExtSettingsTargetId(extId);
        },
        onStatusBarChange: () => {
          setExtStatusBarState(extRuntimeRef.current?.getActiveStatusBarItem() ?? null);
        },
      }),
    [],
  );
  const extRuntimeRef = useRef<ExtensionHostRuntime | null>(null);
  extRuntimeRef.current = extRuntime;
  const extensionDescriptorsRef = useRef<ExtensionDescriptor[]>(extensionDescriptors);
  extensionDescriptorsRef.current = extensionDescriptors;
  const extSettingsTargetIdRef = useRef<string | null>(extSettingsTargetId);
  extSettingsTargetIdRef.current = extSettingsTargetId;
  const [globalAgents, setGlobalAgents] = useState<GlobalAgent[]>(initialSeed.globalAgents);
  const [projects, setProjects] = useState<ProjectRun[]>(initialSeed.projects);

  const [activeRepo, setActiveRepo] = useState<string>(GLOBAL_SPACE_ID);
  const [activeProjId, setActiveProjId] = useState<string>('draft-welcome');
  const [bootstrapSeq, setBootstrapSeq] = useState(0);
  const [mainView, setMainView] = useState<MainView>(() => urlDeepLink.view ?? 'chat');
  const [settingsTab, setSettingsTab] = useState<SettingsTab>('general');
  const [settingsTargetEngine, setSettingsTargetEngine] = useState<EngineId | null>(null);
  const [activeCustomAgentId, setActiveCustomAgentId] = useState<string | null>(null);
  const [lastAcpErrorByThread, setLastAcpErrorByThread] = useState<Record<string, string | null>>({});
  const [midTurnSwitchByThread, setMidTurnSwitchByThread] = useState<Record<string, boolean>>({});

  // Layout & Stage states
  const [sideCollapsed, setSideCollapsed] = useState(false);
  const [mobileSideOpen, setMobileSideOpen] = useState(false);
  const [isNarrow, setIsNarrow] = useState(() => (typeof window !== 'undefined' ? window.innerWidth <= 1020 : false));
  const [stageWidth, setStageWidth] = useState<string>(() => readSavedStageWidth(46));
  const [sidebarWidth, setSidebarWidth] = useState<string>(() => readSavedSidebarWidth(252));
  const [expandedRepos, setExpandedRepos] = useState<Record<string, boolean>>({});
  const [stageOpen, setStageOpen] = useState(() => Boolean(urlDeepLink.stage));
  const [stageFull, setStageFull] = useState(false);
  const [openStageTabs, setOpenStageTabs] = useState<StageTab[]>(() =>
    urlDeepLink.stage ? [urlDeepLink.stage] : [],
  );
  const [stageTab, setStageTab] = useState<StageTab>(() => urlDeepLink.stage ?? 'review');
  const [launcherOpen, setLauncherOpen] = useState(false);

  // Extensions & Artifacts
  const [marketScope, setMarketScope] = useState<'browse' | 'installed'>('browse');
  const [marketCat, setMarketCat] = useState<'全部' | PluginCategory>('全部');
  const [marketQuery, setMarketQuery] = useState('');
  const [selectedArtId, setSelectedArtId] = useState<string | null>(null);

  // Composer, 6-Engine Picker & @ Summon
  const [expandedCapsules, setExpandedCapsules] = useState<Record<string, boolean>>({});
  const [leadEngine, setLeadEngine] = useState<EngineId>(initialSeed.settings.defaultEngine);
  const [threadComposerOverrides, setThreadComposerOverrides] = useState<
    Record<string, ThreadComposerSelection | undefined>
  >({});
  const threadComposerOverridesRef = useRef<Record<string, ThreadComposerSelection | undefined>>(
    {},
  );
  const configSwitchSeqByThreadRef = useRef<Record<string, number>>({});
  const configSwitchSeqByEngineRef = useRef<Partial<Record<EngineId, number>>>({});
  const botDefaultSyncedThreadsRef = useRef<Set<string>>(new Set());
  const [engineConfigs, setEngineConfigs] = useState<Partial<Record<EngineId, AcpEngineConfigState>>>({});
  const engineConfigsRef = useRef<Partial<Record<EngineId, AcpEngineConfigState>>>(engineConfigs);
  engineConfigsRef.current = engineConfigs;
  const applyThreadComposerOverride = useCallback(
    (threadId: string, nextValue: ThreadComposerSelection | undefined) => {
      const nextMap = { ...threadComposerOverridesRef.current };
      if (nextValue) {
        nextMap[threadId] = nextValue;
      } else {
        delete nextMap[threadId];
      }
      threadComposerOverridesRef.current = nextMap;
      setThreadComposerOverrides(nextMap);
    },
    [],
  );
  const [loadingEngineConfig, setLoadingEngineConfig] = useState(false);
  const [agentMenuOpen, setAgentMenuOpen] = useState(false);
  const [mentionMenuOpen, setMentionMenuOpen] = useState(false);
  const [attachMenuOpen, setAttachMenuOpen] = useState(false);
  const [manualPathDraft, setManualPathDraft] = useState('');
  const [isDraggingFiles, setIsDraggingFiles] = useState(false);
  const [previewImageAtt, setPreviewImageAtt] = useState<PromptAttachment | null>(null);

  // Wave 2 Tracks M + L + Q state: paginated stream, engine health, onboarding, structured errors, handoff & Q&A
  const [engineHealthById, setEngineHealthById] = useState<
    Partial<Record<EngineId, EngineHealthProbeResult>>
  >({});
  const [probingHealth, setProbingHealth] = useState(false);
  const [enginesProbedOnce, setEnginesProbedOnce] = useState(false);
  const [onboardingSkipped, setOnboardingSkipped] = useState<boolean>(() => readOnboardingSkipped());
  const [forceShowOnboarding, setForceShowOnboarding] = useState(false);
  const [runningLoginCommand, setRunningLoginCommand] = useState(false);
  const [turnErrorByThread, setTurnErrorByThread] = useState<
    Record<string, { engine: EngineId | null; error: AcpTurnError } | undefined>
  >({});
  const [handoffByThread, setHandoffByThread] = useState<
    Record<string, EngineHandoffSummary | undefined>
  >({});
  const [questionSetsByThread, setQuestionSetsByThread] = useState<
    Record<string, StructuredQuestionSet[]>
  >({});
  const [submittingQaId, setSubmittingQaId] = useState<string | null>(null);
  const [botTodos, setBotTodos] = useState<BotTodoRecord[]>([]);
  const [todosLoaded, setTodosLoaded] = useState<boolean>(false);
  const [selectedTodoRef, setSelectedTodoRef] = useState<string | null>(null);
  const [todoRefreshNonce, setTodoRefreshNonce] = useState<number>(0);
  const [todoDetailNonce, setTodoDetailNonce] = useState<number>(0);
  const dismissedGlobalTodoCountRef = useRef<number | null>(null);
  const dismissedGlobalPendingDecisionCountRef = useRef<number | null>(null);
  const dismissedSubthreadCountByThreadRef = useRef<Map<string, number>>(new Map());
  const selectedTodoRefRef = useRef<string | null>(null);
  selectedTodoRefRef.current = selectedTodoRef;
  const stageOpenRef = useRef<boolean>(stageOpen);
  stageOpenRef.current = stageOpen;
  const stageTabRef = useRef<StageTab>(stageTab);
  stageTabRef.current = stageTab;
  const openStageTabsRef = useRef<StageTab[]>(openStageTabs);
  openStageTabsRef.current = openStageTabs;
  const [streamPageMetaByThread, setStreamPageMetaByThread] = useState<
    Record<
      string,
      {
        hasMore: boolean;
        oldestSeq: number | null;
        totalCount: number;
        loading: boolean;
        loadFailed?: boolean;
      }
    >
  >({});
  const streamPageMetaByThreadRef = useRef(streamPageMetaByThread);
  streamPageMetaByThreadRef.current = streamPageMetaByThread;
  const skipBootstrapStreamHydrationRef = useRef<{ threadId: string; hydratedAt: number } | null>(
    null,
  );

  const applyHydratedThreadStreamPage = useCallback((tid: string, page: ThreadStreamPage) => {
    const currentProj = projectsRef.current.find((p) => p.id === tid);
    const existingMeta = streamPageMetaByThreadRef.current[tid];
    const currentWasHydrated = Boolean(existingMeta && !existingMeta.loadFailed);
    const overlapsCurrent =
      currentProj != null && hasStreamOverlap(page.items, currentProj.stream);

    setStreamPageMetaByThread((prev) => {
      const existing = prev[tid];
      const keepOlderBoundary =
        overlapsCurrent &&
        existing != null &&
        !existing.loadFailed &&
        existing.oldestSeq != null &&
        page.oldestSeq != null &&
        existing.oldestSeq < page.oldestSeq;
      return {
        ...prev,
        [tid]: {
          hasMore: keepOlderBoundary ? existing.hasMore : page.hasMore,
          oldestSeq: keepOlderBoundary ? existing.oldestSeq : page.oldestSeq,
          totalCount: keepOlderBoundary
            ? Math.max(existing.totalCount, page.totalCount)
            : page.totalCount,
          loading: false,
          loadFailed: false,
        },
      };
    });
    if (page.totalCount > 0) {
      sessionCreatedEmptyThreadIdsRef.current.delete(tid);
    }
    if (page.items.length > 0) {
      setProjects((prev) =>
        prev.map((p) => {
          if (p.id !== tid) return p;
          const merged = mergeHydratedThreadStream(page.items, p.stream, {
            currentWasHydrated,
          });
          return merged === p.stream ? p : { ...p, stream: merged };
        }),
      );
    }
  }, []);
  const sessionCreatedEmptyThreadIdsRef = useRef<Set<string>>(new Set());
  const hydratedChildBootstrapSeqRef = useRef<Map<string, number>>(new Map());

  // Real-time ACP Permission Requests & Backend-Authoritative SQLite Prompt Queue Snapshots
  const [pendingPermissions, setPendingPermissions] = useState<AcpPermissionRequestEvent[]>([]);
  const [busyThreadIds, setBusyThreadIds] = useState<ReadonlySet<string>>(() => new Set());
  const [queueSnapshotsByThread, setQueueSnapshotsByThread] = useState<
    Record<string, ThreadQueueSnapshot>
  >({});
  const [steerStatusesByThread, setSteerStatusesByThread] = useState<
    Record<string, Record<string, AcpSteerStatusEvent>>
  >({});
  const [headMenuOpen, setHeadMenuOpen] = useState<boolean>(false);
  const [composerModPreview, setComposerModPreview] = useState<{
    active: boolean;
    actionLabel: string;
    targetHeadCard: boolean;
  }>({ active: false, actionLabel: '', targetHeadCard: false });
  const [recentStreamIds, setRecentStreamIds] = useState<ReadonlySet<string>>(() => new Set());
  const activeStreamThreadIds = useRunningStreamThreadIds();

  // Async flags, Popovers & Modals
  const [probingEngines, setProbingEngines] = useState(false);
  const [refreshingDiff, setRefreshingDiff] = useState(false);
  const [createAgentOpen, setCreateAgentOpen] = useState(false);
  const [delegateModalOpen, setDelegateModalOpen] = useState(false);
  const [delegateInitialPrompt, setDelegateInitialPrompt] = useState<string | undefined>(undefined);
  const [handoffModalOpen, setHandoffModalOpen] = useState(false);
  const [handoffInitialGoal, setHandoffInitialGoal] = useState<string | undefined>(undefined);
  const [selectedChildThreadId, setSelectedChildThreadId] = useState<string | null>(null);
  const [quiescenceByThread, setQuiescenceByThread] = useState<
    Record<string, { pendingCount: number; pendingSlugs: string[] }>
  >({});
  const [projMenu, setProjMenu] = useState<{ repoId: string; x: number; y: number } | null>(null);
  const [mainCtxMenu, setMainCtxMenu] = useState<MainContextMenuSnapshot | null>(null);
  const [openMemLines, setOpenMemLines] = useState<Record<string, boolean>>({});
  const [seenSessions, setSeenSessions] = useState<Record<string, boolean>>(() =>
    loadPersistedUnreadSessions(),
  );
  const [popover, setPopover] = useState<'tests' | null>(null);
  const [cmdOpen, setCmdOpen] = useState(false);
  const [cmdQuery, setCmdQuery] = useState('');
  const [cmdIdx, setCmdIdx] = useState(0);
  const [repoModalOpen, setRepoModalOpen] = useState(false);
  const [openPreviewFiles, setOpenPreviewFiles] = useState<OpenFilePreviewItem[]>([]);
  const [activePreviewFileId, setActivePreviewFileId] = useState<string | null>(null);
  const [activeHostId, setActiveHostId] = useState<string | null>(null);
  const [remoteHosts, setRemoteHosts] = useState<RemoteHostStatus[]>([]);
  const [switchingHost, setSwitchingHost] = useState(false);
  const activeHostIdRef = useRef<string | null>(null);
  activeHostIdRef.current = activeHostId;

  // Keel v2 Personal Mesh & Shared BOTs state
  const [meshStatus, setMeshStatus] = useState<MeshStatusSnapshot | null>(null);
  const [loadingMesh, setLoadingMesh] = useState(false);
  const [probingMesh, setProbingMesh] = useState(false);
  const [meshSyncStatus, setMeshSyncStatus] = useState<MeshSyncStatusSnapshot | null>(null);
  const [syncingMesh, setSyncingMesh] = useState(false);
  const [meshDiskBudget, setMeshDiskBudget] = useState<DiskBudgetStatusSnapshot | null>(null);
  const [runningDiskGc, setRunningDiskGc] = useState(false);
  const [takingOverThreadId, setTakingOverThreadId] = useState<string | null>(null);
  const [takenOverLeaseByThread, setTakenOverLeaseByThread] = useState<Record<string, number>>({});
  const [sharedBots, setSharedBots] = useState<SharedBotRecord[]>([]);
  const [loadingBots, setLoadingBots] = useState(false);
  const [selectedBotId, setSelectedBotId] = useState<string | null>(null);
  const [botCreateNonce, setBotCreateNonce] = useState(0);
  const [remoteDebugNodeId, setRemoteDebugNodeId] = useState<string | null>(null);
  const [desktopStatus, setDesktopStatus] = useState<DesktopMediaStatusSnapshot | null>(null);

  // Extended settings (hydrated from Rust backend) + new Orca/AGY workbench states
  const [extSettings, updateExtSettings] = useExtSettings();
  const extSettingsRef = useRef(extSettings);
  extSettingsRef.current = extSettings;
  const [acpCommandsByThread, setAcpCommandsByThread] = useState<Record<string, AcpSlashCommand[]>>({});
  const [acpCommandsByEngine, setAcpCommandsByEngine] = useState<Record<string, AcpSlashCommand[]>>({});
  const [sessionModeByThread, setSessionModeByThread] = useState<Record<string, string>>({});
  const sessionModeByThreadRef = useRef<Record<string, string>>({});
  sessionModeByThreadRef.current = sessionModeByThread;
  const [pendingAutoCompactByThread, setPendingAutoCompactByThread] = useState<
    Record<string, { focus?: string }>
  >({});
  const pendingAutoCompactByThreadRef = useRef<Record<string, { focus?: string }>>({});
  pendingAutoCompactByThreadRef.current = pendingAutoCompactByThread;
  const [btwReplyByThread, setBtwReplyByThread] = useState<
    Record<string, { question: string; reply: string | null; loading: boolean; error?: string | null }>
  >({});
  const [editingQueuedByThread, setEditingQueuedByThread] = useState<
    Record<string, { card: QueuedMessageCard; editorId: string; draftBackup: string }>
  >({});
  const editingQueuedByThreadRef = useRef<
    Record<string, { card: QueuedMessageCard; editorId: string; draftBackup: string }>
  >({});
  editingQueuedByThreadRef.current = editingQueuedByThread;
  const [recentCommitsByRepo, setRecentCommitsByRepo] = useState<
    Record<string, { fetchedAt: number; commits: MentionCommitCandidate[] }>
  >({});
  const recentCommitsByRepoRef = useRef<
    Record<string, { fetchedAt: number; commits: MentionCommitCandidate[] }>
  >({});
  recentCommitsByRepoRef.current = recentCommitsByRepo;
  const recentCommitsInFlightRef = useRef<Set<string>>(new Set());
  const activeTerminalsInFlightRef = useRef<Set<string>>(new Set());
  const activeTerminalsFetchedAtRef = useRef<Map<string, number>>(new Map());
  const workspaceFileSearchSeqRef = useRef<number>(0);
  const workspaceSymbolSearchSeqRef = useRef<number>(0);
  const [terminalsByThread, setTerminalsByThread] = useState<
    Record<string, MentionTerminalCandidate[]>
  >({});
  const [searchFileNodesByRepo, setSearchFileNodesByRepo] = useState<
    Record<string, WorkspaceTreeNode[]>
  >({});
  const [symbolResultsByThread, setSymbolResultsByThread] = useState<
    Record<string, Array<{ filePath: string; symbol: CodeSymbolItem }>>
  >({});
  const [localSkillsByRepo, setLocalSkillsByRepo] = useState<Record<string, LocalSkillCandidate[]>>({});
  const fileLruRef = useRef<WorkspaceFileLru>(new WorkspaceFileLru(16));
  const [fileLruVersion, setFileLruVersion] = useState(0);
  const [modelPickerInitialSearch, setModelPickerInitialSearch] = useState('');
  const handleCompactContextRef = useRef<(focus?: string, overrideThreadId?: string) => Promise<void>>(
    async () => {},
  );
  const [planEntriesByThread, setPlanEntriesByThread] = useState<Record<string, AcpPlanEntry[]>>({});
  const [nativeSubagentsByThread, setNativeSubagentsByThread] = useState<Record<string, NativeSubagentRun[]>>({});
  const [nativeSwarmRefreshNonce, setNativeSwarmRefreshNonce] = useState(0);
  const [nativeSwarmPendingByThread, setNativeSwarmPendingByThread] = useState<Record<string, string>>({});
  const autoOpenedNativeSwarmThreadsRef = useRef<Set<string>>(new Set());
  const [threadFlags, setThreadFlags] = useState<Record<string, ThreadFlagsRecord>>({});
  const threadFlagsRef = useRef<Record<string, ThreadFlagsRecord>>(threadFlags);
  threadFlagsRef.current = threadFlags;
  const [checkpointsByThread, setCheckpointsByThread] = useState<Record<string, TurnCheckpointRecord[]>>({});
  const [workspaceFilesByRepo, setWorkspaceFilesByRepo] = useState<Record<string, string[]>>({});
  const [globalSearchOpen, setGlobalSearchOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [gitPopoverOpen, setGitPopoverOpen] = useState(false);
  const [gitBranches, setGitBranches] = useState<GitBranchItem[]>([]);
  const [gitWorktrees, setGitWorktrees] = useState<RichWorktreeItem[]>([]);
  const [gitPopoverSummary, setGitPopoverSummary] = useState<GitCommitSummary | undefined>(undefined);
  const [gitPopoverLoading, setGitPopoverLoading] = useState(false);
  const [restoreCheckpointTarget, setRestoreCheckpointTarget] = useState<TurnCheckpointSummary | null>(null);
  const [compactingThreadId, setCompactingThreadId] = useState<string | null>(null);
  const [unfocusedCompletedCount, setUnfocusedCompletedCount] = useState(0);
  const [triageInboxOpen, setTriageInboxOpen] = useState(false);
  const [swarmInspectorOpen, setSwarmInspectorOpen] = useState(false);
  const [recentBotRuns, setRecentBotRuns] = useState<BotRunRecord[]>([]);
  const [workspaceFilesChangedNonce, setWorkspaceFilesChangedNonce] = useState(0);
  const [filesSubModeRequest, setFilesSubModeRequest] = useState<{
    mode: 'tree' | 'search';
    nonce: number;
  } | null>(null);
  const [navHistoryMeta, setNavHistoryMeta] = useState<{
    canBack: boolean;
    canForward: boolean;
  }>({ canBack: false, canForward: false });

  // Online Auto-Updater state (shared across TitleBar pill, Settings → 在线更新 & update modals)
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const [updaterState, setUpdaterState] = useState<UpdaterStateSnapshot | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [relaunchingUpdate, setRelaunchingUpdate] = useState(false);
  const [relaunchError, setRelaunchError] = useState<string | null>(null);
  const [readyUpdate, setReadyUpdate] = useState<ReadyUpdateState | null>(null);
  const [restartConfirmOpen, setRestartConfirmOpen] = useState(false);
  const [whatsNewModal, setWhatsNewModal] = useState<{
    open: boolean;
    mode: 'upgraded' | 'manual';
  }>({ open: false, mode: 'manual' });
  const [onlineCurrentRelease, setOnlineCurrentRelease] =
    useState<OnlineReleaseCandidate | null>(null);
  const [loadingWhatsNewOnline, setLoadingWhatsNewOnline] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressEvent | null>(null);
  const [installResult, setInstallResult] = useState<UpdateInstallResult | null>(null);
  const checkingUpdateRef = useRef(false);
  const installingUpdateRef = useRef(false);
  const relaunchingUpdateRef = useRef(false);
  const updateInfoRef = useRef<UpdateCheckResult | null>(null);
  updateInfoRef.current = updateInfo;
  const readyUpdateRef = useRef<ReadyUpdateState | null>(null);
  readyUpdateRef.current = readyUpdate;
  const whatsNewAutoPromptedRef = useRef(false);
  const fetchedOnlineWhatsNewVersionRef = useRef<string | null>(null);

  // Keel Account, Google OAuth & Zero-Knowledge Mesh Vault state
  const [accountState, setAccountState] = useState<AccountStateSnapshot | null>(null);
  const [accountBusy, setAccountBusy] = useState(false);
  const [accountModalOpen, setAccountModalOpen] = useState(false);
  const accountStateRef = useRef<AccountStateSnapshot | null>(null);
  accountStateRef.current = accountState;
  const autoInstalledTagRef = useRef<string | null>(null);
  const [confirmState, setConfirmState] = useState<{
    title: string;
    description: string;
    confirmLabel: string;
    onConfirm: () => void | Promise<void>;
  } | null>(null);
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const toastCtrlRef = useRef<ToastController | null>(null);
  if (!toastCtrlRef.current) {
    toastCtrlRef.current = createToastController({ onChange: setToasts });
  }
  useEffect(() => () => toastCtrlRef.current?.dispose(), []);

  const workspaceRef = useRef<HTMLDivElement>(null);
  const mainChatPaneRef = useRef<HTMLElement | null>(null);
  const feedRef = useRef<HTMLDivElement>(null);
  const navHistoryRef = useRef<{ ids: string[]; index: number }>({ ids: [], index: -1 });
  const navigatingHistoryRef = useRef(false);
  const switchProjectRef = useRef<(targetId: string, targetRepo?: string) => void>(() => {});
  const startNewChatRef = useRef<(repoOverride?: string) => void>(() => {});
  const openSettingsViewRef = useRef<(tab?: SettingsTab, targetEngine?: EngineId | null) => void>(
    () => {},
  );
  const checkUpdatesRef = useRef<(force?: boolean, silent?: boolean) => Promise<unknown>>(
    async () => {},
  );
  const activeWatchedRepoPathRef = useRef<string | null>(null);
  const activeWatchedCanonicalRepoPathRef = useRef<string | null>(null);
  const fsChangeTimerRef = useRef<number | null>(null);
  const streamListRef = useRef<VirtualizedStreamListHandle>(null);
  const isFeedPinnedRef = useRef<boolean>(true);
  const lastFeedScrollTopRef = useRef<number>(0);
  const composerRef = useRef<ComposerHandle>(null);
  const lastSubmittedPromptByThreadRef = useRef<
    Map<
      string,
      {
        text: string;
        mention?: string | null;
        engine: EngineId;
        customAgentId?: string | null;
        attachments?: PromptAttachment[];
      }
    >
  >(new Map());
  const turnErrorEventEpochByThreadRef = useRef<Map<string, number>>(new Map());
  const activeTurnTokenByThreadRef = useRef<Map<string, number>>(new Map());
  const turnTokenSeqRef = useRef<number>(0);
  const activeProjIdRef = useRef<string>(activeProjId);
  activeProjIdRef.current = activeProjId;
  const projectsRef = useRef<ProjectRun[]>(projects);
  projectsRef.current = projects;
  const reposRef = useRef<RepoWorkspace[]>(repos);
  reposRef.current = repos;
  const globalAgentsRef = useRef<GlobalAgent[]>(globalAgents);
  globalAgentsRef.current = globalAgents;
  const sharedBotsRef = useRef<SharedBotRecord[]>(sharedBots);
  sharedBotsRef.current = sharedBots;
  const summarizingTitleThreadsRef = useRef<Set<string>>(new Set());
  const settingsRef = useRef<AppSettings>(settings);
  settingsRef.current = settings;
  const busyThreadsRef = useRef<Set<string>>(new Set());
  const startingSwarmThreadsRef = useRef<Set<string>>(new Set());
  const queueSnapshotsRef = useRef<Record<string, ThreadQueueSnapshot>>(queueSnapshotsByThread);
  queueSnapshotsRef.current = queueSnapshotsByThread;
  const activeQueueTurnMetaRef = useRef<
    Map<
      string,
      {
        turnStartedAt: number;
        hadAssistantBefore: boolean;
        boundBotId?: string;
        isCrossTargetMention?: boolean;
        effectiveCwd?: string | null;
        text: string;
        repoId: string;
        engine: EngineId;
        customAgentId?: string | null;
        attachments: PromptAttachment[];
        autoTitle: string;
      }
    >
  >(new Map());
  const browserImageInputRef = useRef<HTMLInputElement>(null);
  const manualPathInputRef = useRef<HTMLInputElement>(null);
  const mainViewRef = useRef<MainView>(mainView);
  mainViewRef.current = mainView;
  const lastProjMenuRef = useRef<{ repoId: string; x: number; y: number } | null>(null);
  if (projMenu) lastProjMenuRef.current = projMenu;
  const sendPromptRef = useRef<
    | ((
        overrideText?: string,
        opts?: {
          interruptAndSend?: boolean;
          delivery?: PromptDeliveryPreference;
          fromComposer?: boolean;
          targetThreadId?: string;
          targetRepoId?: string;
        },
      ) => Promise<void>)
    | null
  >(null);

  const markRecentStreamIds = useCallback((...ids: string[]) => {
    if (!ids.length) return;
    setRecentStreamIds((prev) => {
      const next = new Set(prev);
      ids.forEach((id) => next.add(id));
      return next;
    });
  }, []);

  const pinFeedScrollNow = useCallback(() => {
    if (streamListRef.current) {
      streamListRef.current.scrollToBottom('auto');
      return;
    }
    const el = feedRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    lastFeedScrollTopRef.current = el.scrollTop;
  }, []);

  const scrollFeedToBottom = useCallback(
    (force = true) => {
      if (force) {
        isFeedPinnedRef.current = true;
      } else if (!isFeedPinnedRef.current) {
        return;
      }
      requestAnimationFrame(() => {
        if (!force && !isFeedPinnedRef.current) return;
        pinFeedScrollNow();
        requestAnimationFrame(() => {
          if (force || isFeedPinnedRef.current) {
            pinFeedScrollNow();
          }
        });
      });
    },
    [pinFeedScrollNow],
  );

  // Reset sticky pin state when switching thread or returning to chat view
  useEffect(() => {
    if (mainView !== 'chat') return;
    isFeedPinnedRef.current = true;
    const raf = requestAnimationFrame(() => {
      pinFeedScrollNow();
    });
    return () => cancelAnimationFrame(raf);
  }, [mainView, activeProjId, pinFeedScrollNow]);

  const notify = useCallback((text: string, tone: ToastTone = 'emerald', opts?: ToastPushOptions) => {
    const clean = summarizeNotificationText(text, {
      maxChars: 110,
      fallback: text.trim().slice(0, 110),
    });
    if (!clean) return;
    toastCtrlRef.current?.push(clean, tone, opts);
  }, []);

  const setThreadAcpError = useCallback((threadId: string, msg: string | null) => {
    setLastAcpErrorByThread((prev) => {
      if ((prev[threadId] ?? null) === msg) return prev;
      if (msg === null) {
        const next = { ...prev };
        delete next[threadId];
        return next;
      }
      return { ...prev, [threadId]: msg };
    });
  }, []);

  // Sync theme, colorScheme & native desktop window background to document root
  useEffect(() => {
    document.documentElement.dataset.theme = settings.theme;
    document.documentElement.style.colorScheme = settings.theme === 'geist' ? 'light' : 'dark';
    void syncWindowBackgroundColor(settings.theme);
  }, [settings.theme]);

  // Bootstrap from Tauri backend (or browser-dev localStorage fallback)
  const applyBootstrapState = useCallback(
    (
      boot: BootstrapState,
      hydration?: {
        threadFlags?: Record<string, ThreadFlagsRecord>;
        bots?: SharedBotRecord[];
        preserveCurrentThread?: boolean;
      },
    ) => {
      setSettings(
        urlDeepLink.theme ? { ...boot.settings, theme: urlDeepLink.theme } : boot.settings,
      );
      setEngines(boot.engines);
      setMcpHub(boot.mcpHub);
      setRepos(boot.repos);
      setGlobalAgents(boot.globalAgents);
      setExtensions(boot.extensions);
      const reconciledProjects = reconcileSettledSubagents(boot.projects);
      if (hydration?.preserveCurrentThread) {
        const prevById = new Map(projectsRef.current.map((p) => [p.id, p]));
        setProjects(
          reconciledProjects.map((p) => mergeLightweightThreadMeta(prevById.get(p.id), p)),
        );
      } else {
        sessionCreatedEmptyThreadIdsRef.current.clear();
        setStreamPageMetaByThread({});
        setProjects(reconciledProjects);
      }
      setBootstrapSeq((n) => n + 1);
      getDaemonRuntime().markBootstrapCompleted();
      // Prune stale busy flags for threads that are already settled in the authoritative snapshot
      if (busyThreadsRef.current.size > 0) {
        let busyChanged = false;
        for (const p of reconciledProjects) {
          if (
            busyThreadsRef.current.has(p.id) &&
            p.threadSource === 'subagent' &&
            isSettledDelegatedStatus(p.delegatedStatus) &&
            p.projectState !== 'running'
          ) {
            busyThreadsRef.current.delete(p.id);
            clearThreadStream(p.id);
            busyChanged = true;
          }
        }
        if (busyChanged) {
          setBusyThreadIds(new Set(busyThreadsRef.current));
        }
      }

      // Prefer configured default engine if ready, otherwise pick first ACP-ready engine on target host
      const defaultInfo = boot.engines.find((e) => e.id === boot.settings.defaultEngine);
      const firstReady = boot.engines.find((e) => e.enabled && e.supportsAcp);
      const fallbackBootEngine =
        defaultInfo?.enabled && defaultInfo?.supportsAcp
          ? boot.settings.defaultEngine
          : firstReady?.id ?? boot.settings.defaultEngine;

      if (boot.repos.length > 0) {
        setExpandedRepos((prev) => ({ ...prev, [boot.repos[0].id]: true }));
      }

      const effectiveFlags = hydration?.threadFlags ?? threadFlagsRef.current;
      const effectiveBots = hydration?.bots ?? sharedBotsRef.current;
      const first = resolveStartupActiveThread({
        projects: reconciledProjects,
        threadFlags: effectiveFlags,
        bots: effectiveBots,
        currentThreadId: activeProjIdRef.current,
        preserveCurrentThread: hydration?.preserveCurrentThread,
      });

      if (first) {
        const firstBoundBot = findThreadBoundBot(first, effectiveBots, {
          excludeSubagent: true,
        });
        const initialEngine =
          firstBoundBot ||
          first.threadSource === 'bot' ||
          first.id.startsWith('bot-chat-') ||
          first.id.startsWith('bot-thread-') ||
          first.threadSource === 'subagent'
            ? resolveBotChatInitialEngine({
                thread: first,
                boundBot: firstBoundBot,
                selection: threadComposerOverridesRef.current[first.id],
                fallbackEngine: fallbackBootEngine,
              })
            : fallbackBootEngine;
        setLeadEngine(initialEngine);
        setActiveProjId(first.id);
        setActiveRepo(first.repo);
        if (!urlDeepLink.stage && !hydration?.preserveCurrentThread) {
          setOpenStageTabs([]);
          setStageOpen(false);
        }
      } else {
        setLeadEngine(fallbackBootEngine);
        setActiveRepo(boot.repos[0]?.id ?? GLOBAL_SPACE_ID);
        setActiveProjId('draft-welcome');
        if (!urlDeepLink.stage && !hydration?.preserveCurrentThread) {
          setOpenStageTabs([]);
          setStageOpen(false);
        }
      }
    },
    [urlDeepLink.stage, urlDeepLink.theme],
  );

  const refreshRemoteHosts = useCallback(async () => {
    try {
      const list = await ipc.remoteListHosts();
      setRemoteHosts(list);
    } catch {
      // ignore in browser preview
    }
  }, []);

  const meshStatusSeqRef = useRef(0);
  const sharedBotsSeqRef = useRef(0);
  const meshQuietRefreshInFlightRef = useRef(false);
  const meshQuietRefreshQueuedRef = useRef(false);

  const commitMeshStatus = useCallback((status: MeshStatusSnapshot, seq: number): boolean => {
    if (seq < meshStatusSeqRef.current) return false;
    setMeshStatus(status);
    return true;
  }, []);

  const commitSharedBots = useCallback(
    (bots: SharedBotRecord[], seq: number, expectedHostId: string | null): boolean => {
      if (seq < sharedBotsSeqRef.current || expectedHostId !== activeHostIdRef.current) {
        return false;
      }
      sharedBotsRef.current = bots;
      setSharedBots(bots);
      return true;
    },
    [],
  );

  const patchSharedBots = useCallback(
    (
      expectedHostId: string | null,
      updater: (prev: SharedBotRecord[]) => SharedBotRecord[],
    ): boolean => {
      if (expectedHostId !== activeHostIdRef.current) {
        return false;
      }
      sharedBotsSeqRef.current += 1;
      setSharedBots((prev) => {
        const next = updater(prev);
        sharedBotsRef.current = next;
        return next;
      });
      return true;
    },
    [],
  );

  const refreshMeshStatusQuiet = useCallback(async () => {
    if (meshQuietRefreshInFlightRef.current) {
      meshQuietRefreshQueuedRef.current = true;
      return;
    }
    meshQuietRefreshInFlightRef.current = true;
    try {
      do {
        meshQuietRefreshQueuedRef.current = false;
        const seq = ++meshStatusSeqRef.current;
        const status = await ipc.meshGetStatus().catch(() => null);
        if (status) {
          commitMeshStatus(status, seq);
        }
      } while (meshQuietRefreshQueuedRef.current);
    } finally {
      meshQuietRefreshInFlightRef.current = false;
    }
  }, [commitMeshStatus]);

  const refreshMeshAndBots = useCallback(
    async (opts?: { skipBots?: boolean }) => {
      const skipBots = Boolean(opts?.skipBots);
      setLoadingMesh(true);
      if (!skipBots) setLoadingBots(true);
      const seq = ++meshStatusSeqRef.current;
      const botsSeq = skipBots ? 0 : ++sharedBotsSeqRef.current;
      const reqHostId = activeHostIdRef.current;
      try {
        const [status, bots, disk, syncSnap] = await Promise.all([
          ipc.meshGetStatus().catch(() => null),
          skipBots ? Promise.resolve(null) : ipc.listSharedBots().catch(() => null),
          ipc.meshDiskBudgetStatus().catch(() => null),
          ipc.meshSyncNow({ dryRun: true }).catch(() => null),
        ]);
        if (status) commitMeshStatus(status, seq);
        if (!skipBots && Array.isArray(bots)) {
          commitSharedBots(bots, botsSeq, reqHostId);
        }
        if (disk) setMeshDiskBudget(disk);
        if (syncSnap) setMeshSyncStatus(syncSnap);
      } finally {
        setLoadingMesh(false);
        if (!skipBots) setLoadingBots(false);
      }
    },
    [commitMeshStatus, commitSharedBots],
  );

  const handleRefreshMeshWithProbe = useCallback(async () => {
    setProbingMesh(true);
    try {
      await ipc.meshProbeCapabilities().catch(() => {});
      // Capture monotonic seq AFTER capability probe finishes so an event firing mid-probe
      // (which read stale pre-probe capabilities) cannot supersede the fresh post-probe snapshot.
      const seq = ++meshStatusSeqRef.current;
      const botsSeq = ++sharedBotsSeqRef.current;
      const reqHostId = activeHostIdRef.current;
      const [status, bots, disk, syncSnap] = await Promise.all([
        ipc.meshGetStatus(),
        ipc.listSharedBots(),
        ipc.meshDiskBudgetStatus().catch(() => null),
        ipc.meshSyncNow({ dryRun: true }).catch(() => null),
      ]);
      if (!commitMeshStatus(status, seq)) {
        void refreshMeshStatusQuiet();
      }
      commitSharedBots(bots, botsSeq, reqHostId);
      if (disk) setMeshDiskBudget(disk);
      if (syncSnap) setMeshSyncStatus(syncSnap);
      notify('已刷新设备网格状态与本机能力探测', 'emerald');
    } catch (err) {
      notify(`刷新设备网格失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setProbingMesh(false);
    }
  }, [commitMeshStatus, commitSharedBots, refreshMeshStatusQuiet]);

  const handleInitMeshIdentity = useCallback(async (meshName?: string): Promise<string[]> => {
    const seq = ++meshStatusSeqRef.current;
    try {
      const res = await ipc.meshInitIdentity(meshName ?? null);
      if (!commitMeshStatus(res.status, seq)) {
        void refreshMeshStatusQuiet();
      }
      notify(`个人网格「${res.status.meshName}」已初始化`, 'emerald');
      return res.recoveryPhrase;
    } catch (err) {
      notify(`初始化个人网格失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      return [];
    }
  }, [commitMeshStatus, refreshMeshStatusQuiet]);

  const handleCreateEnrollTicket = useCallback(
    async (req: MeshCreateEnrollTicketRequest): Promise<MeshEnrollTicketResult> => {
      try {
        const res = await ipc.meshCreateEnrollTicket(req);
        notify(
          res.targetRole === 'super_node'
            ? '已生成 10 分钟一次性服务器安装入网命令与安全核对码'
            : '已生成 10 分钟一次性入网二维码与 6 位 SAS 核验码',
          'emerald',
        );
        return res;
      } catch (err) {
        notify(`生成入网票据失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        throw err;
      }
    },
    [],
  );

  const handleEnrollDevice = useCallback(async (req: MeshEnrollDeviceRequest) => {
    const seq = ++meshStatusSeqRef.current;
    try {
      const next = await ipc.meshEnrollDevice(req);
      if (!commitMeshStatus(next, seq)) {
        void refreshMeshStatusQuiet();
      }
      notify('设备已认证并加入个人网格', 'emerald');
    } catch (err) {
      notify(`加入网格失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      throw err;
    }
  }, [commitMeshStatus, refreshMeshStatusQuiet]);

  const handleRevokeMeshNode = useCallback(async (req: MeshRevokeNodeRequest) => {
    const seq = ++meshStatusSeqRef.current;
    try {
      const next = await ipc.meshRevokeNode(req);
      if (!commitMeshStatus(next, seq)) {
        void refreshMeshStatusQuiet();
      }
      notify('已吊销该设备证书并立即断开连接', 'amber');
    } catch (err) {
      notify(`吊销失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  }, [commitMeshStatus, refreshMeshStatusQuiet]);

  const handleConfigureNodeTransport = useCallback(
    async (req: MeshConfigureNodeTransportRequest): Promise<MeshStatusSnapshot | null> => {
      const seq = ++meshStatusSeqRef.current;
      try {
        const next = await ipc.meshConfigureNodeTransport(req);
        if (!commitMeshStatus(next, seq)) {
          void refreshMeshStatusQuiet();
        }
        return next;
      } catch (err) {
        notify(`更新 SSH 通道配置失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        throw err;
      }
    },
    [commitMeshStatus, refreshMeshStatusQuiet],
  );

  const handleProbeNodeTransport = useCallback(
    async (nodeId: string): Promise<MeshProbeNodeTransportResult | null> => {
      try {
        const res = await ipc.meshProbeNodeTransport(nodeId);
        await refreshMeshStatusQuiet();
        notify(res.message, res.ok && !res.diagCode ? 'emerald' : 'amber');
        return res;
      } catch (err) {
        notify(`探测节点通道失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        throw err;
      }
    },
    [refreshMeshStatusQuiet],
  );

  const handleEnrollServerViaSsh = useCallback(
    async (req: MeshEnrollServerViaSshRequest): Promise<MeshEnrollServerViaSshResult | null> => {
      const seq = ++meshStatusSeqRef.current;
      try {
        const res = await ipc.meshEnrollServerViaSsh(req);
        if (res.status && !commitMeshStatus(res.status, seq)) {
          void refreshMeshStatusQuiet();
        }
        notify(res.message, res.ok ? 'emerald' : 'amber');
        return res;
      } catch (err) {
        notify(`纯 SSH 入网失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        throw err;
      }
    },
    [commitMeshStatus, refreshMeshStatusQuiet],
  );

  const handlePrebindServerSsh = useCallback(
    async (req: MeshPrebindServerSshRequest): Promise<boolean> => {
      try {
        return await ipc.meshPrebindServerSsh(req);
      } catch {
        return false;
      }
    },
    [],
  );

  const handleUpdateInboundPolicy = useCallback(async (policy: LocalInboundPolicy) => {
    try {
      const saved = await ipc.meshUpdateInboundPolicy(policy);
      meshStatusSeqRef.current += 1;
      setMeshStatus((prev) =>
        prev
          ? {
              ...prev,
              privacyMode: saved.privacyMode,
              inboundPolicy: saved,
              selfCapabilities: prev.selfCapabilities
                ? { ...prev.selfCapabilities, diskBudgetGb: saved.ephemeralDiskBudgetGb }
                : prev.selfCapabilities,
            }
          : prev,
      );
      void refreshMeshStatusQuiet();
      void ipc
        .meshDiskBudgetStatus()
        .then((disk) => setMeshDiskBudget(disk))
        .catch(() => {});
      notify('已更新本机入站安全策略', 'emerald');
    } catch (err) {
      notify(`更新安全策略失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  }, [refreshMeshStatusQuiet]);

  const handleMeshSyncNow = useCallback(
    async (req?: MeshSyncNowRequest): Promise<MeshSyncStatusSnapshot | null> => {
      setSyncingMesh(true);
      try {
        const snap = await ipc.meshSyncNow(req ?? null);
        setMeshSyncStatus(snap);
        notify(
          snap.ok ? snap.summary : snap.error || '同步信箱返回警告',
          snap.ok ? 'emerald' : 'amber',
        );
        return snap;
      } catch (err) {
        notify(`会话同步失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        return null;
      } finally {
        setSyncingMesh(false);
      }
    },
    [],
  );

  const handleRefreshDiskBudget = useCallback(async () => {
    try {
      const disk = await ipc.meshDiskBudgetStatus();
      setMeshDiskBudget(disk);
    } catch (err) {
      notify(`扫描借调磁盘占用失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  }, []);

  const handleRunDiskGc = useCallback(async (): Promise<DiskGcResult | null> => {
    setRunningDiskGc(true);
    try {
      const res = await ipc.meshRunDiskGc();
      setMeshDiskBudget(res.status);
      meshStatusSeqRef.current += 1;
      setMeshStatus((prev) =>
        prev?.selfCapabilities
          ? {
              ...prev,
              selfCapabilities: {
                ...prev.selfCapabilities,
                freeDiskGb: res.status.hostFreeGb,
              },
            }
          : prev,
      );
      void refreshMeshStatusQuiet();
      notify(res.message, res.ok ? 'emerald' : 'amber');
      return res;
    } catch (err) {
      notify(`清理借调缓存失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      return null;
    } finally {
      setRunningDiskGc(false);
    }
  }, [refreshMeshStatusQuiet]);

  const handleEmergencyKillDesktop = useCallback(async () => {
    try {
      const res = await ipc.meshEmergencyKillDesktop('mesh_view_kill_switch');
      const next = await ipc.meshDesktopStatus().catch(() => null);
      if (next) setDesktopStatus(next);
      notify(
        `已紧急断开全部远控会话（吊销 ${res.revokedGrants} 项授权 · ${Math.max(0, Math.round(res.elapsedMs))}ms）`,
        'amber',
      );
    } catch (err) {
      notify(`紧急断开远控失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  }, [notify]);

  const handleRunSharedBot = useCallback(
    async (bot: SharedBotRecord): Promise<SharedBotRunResult | null> => {
      const reqHostId = activeHostIdRef.current;
      try {
        const res = await ipc.runSharedBot(bot.id, null);
        patchSharedBots(reqHostId, (prev) =>
          prev.map((b) =>
            b.id === res.bot.id
              ? {
                  ...b,
                  ...res.bot,
                  lastRunAt: res.bot.lastRunAt ?? res.ranAt,
                  lastSummary: res.bot.lastSummary ?? res.summary,
                }
              : b,
          ),
        );
        notify(
          `${bot.name} 已完成执行（${Math.max(1, Math.round(res.durationMs))}ms）`,
          res.ok ? 'emerald' : 'amber',
        );
        return res;
      } catch (err) {
        notify(`运行 ${bot.name} 失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        return null;
      }
    },
    [patchSharedBots],
  );

  const handleUpsertSharedBot = useCallback(
    async (
      req: UpsertSharedBotRequest,
      opts?: { silent?: boolean },
    ): Promise<SharedBotRecord> => {
      const reqHostId = activeHostIdRef.current;
      try {
        const saved = await ipc.upsertSharedBot(req);
        patchSharedBots(reqHostId, (prev) => {
          const normalized = saved.isSupervisor
            ? prev.map((b) =>
                b.id === saved.id || !b.isSupervisor ? b : { ...b, isSupervisor: false },
              )
            : prev;
          const exists = normalized.some((b) => b.id === saved.id);
          return exists
            ? normalized.map((b) => (b.id === saved.id ? saved : b))
            : [saved, ...normalized];
        });
        if (!opts?.silent) {
          notify(`已保存共享 BOT ${saved.handle}`, 'emerald');
        }
        return saved;
      } catch (err) {
        if (!opts?.silent) {
          notify(`保存共享 BOT 失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        }
        throw err;
      }
    },
    [patchSharedBots],
  );

  const handleUpsertSharedBotSilent = useCallback(
    (req: UpsertSharedBotRequest) => handleUpsertSharedBot(req, { silent: true }),
    [handleUpsertSharedBot],
  );

  const handleDeleteSharedBot = useCallback(
    async (botId: string) => {
      const reqHostId = activeHostIdRef.current;
      try {
        await ipc.deleteSharedBot(botId);
        patchSharedBots(reqHostId, (prev) => prev.filter((b) => b.id !== botId));
        notify('已移除 Bot', 'emerald');
      } catch (err) {
        notify(`删除 Bot 失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      }
    },
    [patchSharedBots],
  );

  const handleDeleteLegacyAgent = useCallback(async (agentId: string) => {
    try {
      await ipc.deleteGlobalAgent(agentId);
      setGlobalAgents((prev) => prev.filter((a) => a.id !== agentId));
    } catch (err) {
      notify(`删除旧版智能体失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  }, []);

  const handleInstallUpdate = useCallback(
    async (releaseTag?: string, opts?: { silent?: boolean }): Promise<UpdateInstallResult | null> => {
      if (installingUpdateRef.current || relaunchingUpdateRef.current) return null;
      installingUpdateRef.current = true;
      setInstallingUpdate(true);
      setInstallResult(null);
      setRelaunchError(null);
      setUpdateProgress({
        stage: 'checking',
        version: releaseTag?.replace(/^v/i, '') ?? null,
        percent: null,
        downloadedBytes: null,
        totalBytes: null,
        message: '正在准备下载并校验更新…',
      });
      try {
        const res = await ipc.updaterInstall(releaseTag);
        setInstallResult(res);
        if (res.ok) {
          const outcome = resolveInstallCompletion(res, updateInfoRef.current);
          if (outcome.readyUpdate) {
            setReadyUpdate(outcome.readyUpdate);
            setRestartConfirmOpen(outcome.shouldOpenRestartModal);
            void ipc
              .updaterGetState()
              .then((snap) => setUpdaterState(snap))
              .catch(() => {});
            notify(`已下载 v${outcome.readyUpdate.version}，请确认是否立即重启更新`, 'emerald');
          } else {
            setReadyUpdate(null);
            setRestartConfirmOpen(false);
            void ipc
              .updaterGetState()
              .then((snap) => setUpdaterState(snap))
              .catch(() => {});
            notify(res.message, 'emerald');
          }
        } else if (!opts?.silent) {
          notify(res.message, 'amber');
        }
        return res;
      } catch (err) {
        const msg = String(err).replace(/^Error:\s*/, '');
        const failed: UpdateInstallResult = {
          ok: false,
          version: releaseTag?.replace(/^v/i, '') ?? '',
          downloadedPath: '',
          installedPath: null,
          relaunchTriggered: false,
          readyToRestart: false,
          sha256Verified: false,
          message: msg,
        };
        setInstallResult(failed);
        setUpdateProgress({
          stage: 'error',
          version: releaseTag?.replace(/^v/i, '') ?? null,
          percent: null,
          downloadedBytes: null,
          totalBytes: null,
          message: msg,
        });
        notify(`安装更新失败：${msg}`, 'amber');
        return failed;
      } finally {
        installingUpdateRef.current = false;
        setInstallingUpdate(false);
      }
    },
    [],
  );

  const handleDeferRestartUpdate = useCallback(() => {
    setRestartConfirmOpen(false);
    setRelaunchError(null);
    setReadyUpdate((prev) => deferReadyUpdate(prev));
    const ver = cleanVersionString(readyUpdateRef.current?.version);
    if (ver) {
      notify(`已保留 v${ver} 更新包，可随时点击标题栏「重启更新」完成升级`, 'emerald');
    }
  }, []);

  const handlePromptRestartUpdate = useCallback(() => {
    if (!readyUpdateRef.current) return;
    setRelaunchError(null);
    setRestartConfirmOpen(true);
  }, []);

  const handleConfirmRelaunchUpdate = useCallback(async () => {
    const target = readyUpdateRef.current;
    if (!target || relaunchingUpdateRef.current || installingUpdateRef.current) return;
    relaunchingUpdateRef.current = true;
    setRelaunchingUpdate(true);
    setRelaunchError(null);
    try {
      const res = await ipc.updaterRelaunch({
        version: target.version,
        releaseTag: target.releaseTag,
        releaseName: target.releaseName,
        notes: target.notes,
        pubDate: target.pubDate,
        htmlUrl: target.htmlUrl,
      });
      if (res.ok && res.relaunchTriggered) {
        notify(`正在应用 v${cleanVersionString(res.version || target.version)} 并重启 Keel…`, 'emerald');
      } else {
        const msg = res.message || '未能触发应用重启，请稍后重试';
        setRelaunchError(msg);
        notify(`重启更新失败：${msg}`, 'amber');
        relaunchingUpdateRef.current = false;
        setRelaunchingUpdate(false);
      }
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '');
      setRelaunchError(msg);
      notify(`重启更新失败：${msg}`, 'amber');
      relaunchingUpdateRef.current = false;
      setRelaunchingUpdate(false);
    }
  }, []);

  const handleOpenWhatsNewManual = useCallback(() => {
    setWhatsNewModal({ open: true, mode: 'manual' });
  }, []);

  const handleCloseWhatsNew = useCallback(() => {
    setWhatsNewModal((prev) => ({ ...prev, open: false }));
    const currentVer = cleanVersionString(
      updaterState?.currentVersion || updateInfoRef.current?.currentVersion || APP_BUILD_VERSION,
    );
    const shouldAdvanceSeen = Boolean(
      currentVer &&
        (!updaterState?.lastSeenVersion ||
          isVersionUpgrade(updaterState.lastSeenVersion, currentVer)),
    );
    if (shouldAdvanceSeen) {
      void ipc
        .updaterMarkVersionSeen(currentVer)
        .then((nextSnap) => setUpdaterState(nextSnap))
        .catch(() => {});
    }
  }, [updaterState?.currentVersion, updaterState?.lastSeenVersion]);

  // Hydrate persisted updater state on startup (StrictMode-safe):
  // 1) Restore deferred ready-to-restart update if user previously chose "稍后重启"
  // 2) Evaluate What's New: show once strictly on version upgrade; silently record on fresh install
  useEffect(() => {
    let cancelled = false;
    void ipc
      .updaterGetState()
      .then((snap) => {
        if (cancelled) return;
        setUpdaterState(snap);
        const hydratedReady = hydrateReadyUpdateFromPending(
          snap.pendingUpdate,
          snap.currentVersion,
        );
        if (hydratedReady) {
          setReadyUpdate(hydratedReady);
        }
        if (whatsNewAutoPromptedRef.current) return;
        const decision = evaluateWhatsNewOnStartup({
          currentVersion: snap.currentVersion,
          lastSeenVersion: snap.lastSeenVersion,
          pendingUpdate: snap.pendingUpdate,
        });
        whatsNewAutoPromptedRef.current = true;
        if (decision.action === 'record_silent') {
          void ipc
            .updaterMarkVersionSeen(decision.currentVersion)
            .then((nextSnap) => {
              if (!cancelled) setUpdaterState(nextSnap);
            })
            .catch(() => {});
        } else if (decision.action === 'show_whats_new') {
          setWhatsNewModal({ open: true, mode: 'upgraded' });
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  const handleCheckUpdates = useCallback(
    async (force = false, silent = false): Promise<UpdateCheckResult | null> => {
      if (checkingUpdateRef.current) return null;
      checkingUpdateRef.current = true;
      setCheckingUpdate(true);
      try {
        const res = await ipc.updaterCheck(force);
        setUpdateInfo(res);
        if (!silent) {
          if (res.error) {
            notify(`检查更新失败：${res.error}`, 'amber');
          } else if (res.hasUpdate) {
            notify(`发现新版本 v${res.latestVersion.replace(/^v/i, '')}`, 'emerald');
          } else {
            notify(`当前已是最新版本 v${res.currentVersion.replace(/^v/i, '')}`, 'emerald');
          }
        }
        const alreadyReady = Boolean(
          readyUpdateRef.current &&
            isSameVersion(readyUpdateRef.current.version, res.latestVersion),
        );
        if (
          res.hasUpdate &&
          settingsRef.current.autoInstallUpdates &&
          !installingUpdateRef.current &&
          !alreadyReady
        ) {
          const tagKey = res.releaseTag || res.latestVersion;
          if (autoInstalledTagRef.current !== tagKey) {
            autoInstalledTagRef.current = tagKey;
            void handleInstallUpdate(res.releaseTag || undefined, { silent: true });
          }
        }
        return res;
      } catch (err) {
        if (!silent) {
          notify(`检查更新失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        }
        return null;
      } finally {
        checkingUpdateRef.current = false;
        setCheckingUpdate(false);
      }
    },
    [handleInstallUpdate],
  );

  // Silent startup check (after 4s delay) & periodic 30-minute check
  useEffect(() => {
    if (settings.autoCheckUpdates === false) return;
    const startupTimer = window.setTimeout(() => {
      if (settingsRef.current.autoCheckUpdates !== false) {
        void handleCheckUpdates(false, true);
      }
    }, 4000);
    const intervalTimer = window.setInterval(() => {
      if (settingsRef.current.autoCheckUpdates !== false) {
        void handleCheckUpdates(false, true);
      }
    }, 30 * 60 * 1000);
    return () => {
      window.clearTimeout(startupTimer);
      window.clearInterval(intervalTimer);
    };
  }, [settings.autoCheckUpdates, handleCheckUpdates]);

  // If user turns on autoInstallUpdates after an update was already detected, start downloading once
  useEffect(() => {
    if (
      !settings.autoInstallUpdates ||
      !updateInfo?.hasUpdate ||
      installingUpdateRef.current
    ) {
      return;
    }
    if (
      readyUpdateRef.current &&
      isSameVersion(readyUpdateRef.current.version, updateInfo.latestVersion)
    ) {
      return;
    }
    const tagKey = updateInfo.releaseTag || updateInfo.latestVersion;
    if (autoInstalledTagRef.current === tagKey) return;
    autoInstalledTagRef.current = tagKey;
    void handleInstallUpdate(updateInfo.releaseTag || undefined, { silent: true });
  }, [settings.autoInstallUpdates, updateInfo, handleInstallUpdate]);

  const currentAppVersion = cleanVersionString(
    updaterState?.currentVersion || updateInfo?.currentVersion || APP_BUILD_VERSION,
  );

  const effectiveOnlineCurrentRelease = useMemo<OnlineReleaseCandidate | null>(() => {
    if (onlineCurrentRelease && isSameVersion(onlineCurrentRelease.version, currentAppVersion)) {
      return onlineCurrentRelease;
    }
    if (
      updateInfo &&
      !updateInfo.error &&
      isSameVersion(updateInfo.latestVersion, currentAppVersion)
    ) {
      return {
        version: updateInfo.latestVersion,
        releaseTag: updateInfo.releaseTag,
        releaseName: updateInfo.releaseName,
        notes: updateInfo.releaseNotes,
        pubDate: updateInfo.publishedAt,
        htmlUrl: updateInfo.htmlUrl,
      };
    }
    return null;
  }, [onlineCurrentRelease, updateInfo, currentAppVersion]);

  const resolvedWhatsNew = useMemo(
    () =>
      resolveVersionReleaseNotes({
        targetVersion: currentAppVersion,
        pendingUpdate: updaterState?.pendingUpdate ?? null,
        bundledChangelogMd: BUNDLED_CHANGELOG_MD,
        onlineRelease: effectiveOnlineCurrentRelease,
      }),
    [currentAppVersion, updaterState?.pendingUpdate, effectiveOnlineCurrentRelease],
  );

  const handleSwitchHost = useCallback(
    async (hostId: string | null) => {
      if (hostId === activeHostIdRef.current && !switchingHost) return;
      setSwitchingHost(true);
      const prevHostId = activeHostIdRef.current;
      try {
        if (hostId !== null) {
          await ipc.remoteConnectHost(hostId);
          await refreshRemoteHosts();
        }
        setActiveRemoteHost(hostId);
        activeHostIdRef.current = hostId;
        setActiveHostId(hostId);
        setOpenPreviewFiles([]);
        setActivePreviewFileId(null);
        setPendingPermissions([]);
        setQuiescenceByThread({});
        setEngineConfigs({});
        threadComposerOverridesRef.current = {};
        setThreadComposerOverrides({});
        configSwitchSeqByThreadRef.current = {};
        configSwitchSeqByEngineRef.current = {};
        botDefaultSyncedThreadsRef.current.clear();
        const botsSeq = ++sharedBotsSeqRef.current;
        const [boot, flagsList, botsList, approvalsList] = await Promise.all([
          ipc.bootstrapState(),
          ipc.listThreadFlags().catch(() => null),
          ipc.listSharedBots().catch(() => null),
          ipc.getPendingApprovals().catch(() => null),
        ]);
        if (hostId !== activeHostIdRef.current) return;
        const nextFlags: Record<string, ThreadFlagsRecord> = {};
        if (Array.isArray(flagsList)) {
          for (const item of flagsList) {
            nextFlags[item.threadId] = item;
          }
        }
        threadFlagsRef.current = nextFlags;
        setThreadFlags(nextFlags);
        const nextBots = Array.isArray(botsList) ? botsList : [];
        let resolvedBots = sharedBotsRef.current;
        if (commitSharedBots(nextBots, botsSeq, hostId)) {
          resolvedBots = nextBots;
        }
        if (Array.isArray(approvalsList)) {
          setPendingPermissions((prev) =>
            mergeHydratedPendingApprovals(prev, approvalsList, { replace: false }),
          );
        }
        applyBootstrapState(boot, { threadFlags: nextFlags, bots: resolvedBots });
        const hostLabel =
          hostId === null
            ? '本机'
            : remoteHosts.find((h) => h.endpointId === hostId)?.hostName ?? '远端主机';
        notify(`已切换控制主机：${hostLabel}`, 'emerald');
      } catch (err) {
        setActiveRemoteHost(prevHostId);
        activeHostIdRef.current = prevHostId;
        setActiveHostId(prevHostId);
        notify(`切换主机失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        await refreshRemoteHosts();
      } finally {
        setSwitchingHost(false);
      }
    },
    [applyBootstrapState, commitSharedBots, refreshRemoteHosts, remoteHosts, switchingHost],
  );

  const refreshEngineHealthInBackground = useCallback(async () => {
    setProbingHealth(true);
    try {
      const probes = await ipc.probeEngineHealth();
      setEngineHealthById((prev) => {
        const next = { ...prev };
        for (const p of probes) {
          next[p.engineId] = p;
        }
        return next;
      });
    } catch {
      // Ignore probe error in degraded environments
    } finally {
      setProbingHealth(false);
      setEnginesProbedOnce(true);
    }
  }, []);

  useEffect(() => {
    let alive = true;
    const reqHostId = activeHostIdRef.current;
    const botsSeq = ++sharedBotsSeqRef.current;
    setLoadingBots(true);

    const bootstrapApp = async () => {
      // Ensure local `keeld` transport (if available) is activated before first RPCs;
      // falls back silently to in-process Tauri transport in embedded/mock/web modes.
      await getDaemonRuntime().initialize().catch(() => {});
      if (!alive || reqHostId !== activeHostIdRef.current) {
        if (alive) setLoadingBots(false);
        return;
      }

      const flagsPromise = ipc.listThreadFlags().catch(() => null);
      const botsPromise = ipc
        .listSharedBots()
        .catch(() => null)
        .finally(() => {
          if (alive) setLoadingBots(false);
        });
      const approvalsPromise = ipc.getPendingApprovals().catch(() => null);
      void refreshRemoteHosts();
      void refreshMeshAndBots({ skipBots: true });
      // Non-blocking startup engine probe: returns fast filesystem snapshot right away and emits `acp:engines_probed` when concurrent version probing finishes.
      void ipc
        .probeEnginesAsync()
        .then((fastEngines) => {
          if (!alive || !fastEngines.length) return;
          setEngines(fastEngines);
        })
        .catch(() => {});

      try {
        const [boot, flagsList, botsList, approvalsList] = await Promise.all([
          ipc.bootstrapState(),
          flagsPromise,
          botsPromise,
          approvalsPromise,
        ]);
        if (!alive || reqHostId !== activeHostIdRef.current) return;
        let resolvedFlags = threadFlagsRef.current;
        if (Array.isArray(flagsList)) {
          const map: Record<string, ThreadFlagsRecord> = {};
          for (const item of flagsList) {
            map[item.threadId] = item;
          }
          resolvedFlags = map;
          threadFlagsRef.current = map;
          setThreadFlags(map);
        }
        let resolvedBots = sharedBotsRef.current;
        if (Array.isArray(botsList) && commitSharedBots(botsList, botsSeq, reqHostId)) {
          resolvedBots = botsList;
        }
        if (Array.isArray(approvalsList) && approvalsList.length > 0) {
          setPendingPermissions((prev) =>
            mergeHydratedPendingApprovals(prev, approvalsList, { replace: false }),
          );
        }
        applyBootstrapState(boot, { threadFlags: resolvedFlags, bots: resolvedBots });
        void refreshEngineHealthInBackground();
      } catch {
        if (alive) {
          notify('加载本地数据失败', 'amber');
          void refreshEngineHealthInBackground();
        }
      }
    };

    void bootstrapApp();
    return () => {
      alive = false;
    };
  }, [applyBootstrapState, commitSharedBots, refreshRemoteHosts, refreshMeshAndBots, refreshEngineHealthInBackground]);

  // Subscribe to live mesh transport & peer status updates (e.g. SSH tunnel Connecting -> Ready)
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;

    void subscribeEvent('mesh:status_updated', () => {
      if (!disposed) {
        void refreshMeshStatusQuiet();
      }
    })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [refreshMeshStatusQuiet]);

  const viewingMesh = mainView === 'mesh';
  const viewingMeshConsumers =
    viewingMesh ||
    mainView === 'bots' ||
    mainView === 'agents' ||
    mainView === 'home' ||
    mainView === 'settings' ||
    (stageOpen && stageTab === 'remote');

  // Refresh live mesh status when entering mesh-aware views, and keep MeshView fresh while open
  useEffect(() => {
    if (!viewingMeshConsumers) return;

    void refreshMeshStatusQuiet();
    if (!viewingMesh) return;

    const timer = window.setInterval(() => {
      void refreshMeshStatusQuiet();
    }, 15_000);
    return () => {
      window.clearInterval(timer);
    };
  }, [viewingMesh, viewingMeshConsumers, refreshMeshStatusQuiet]);

  // Load initial M4 remote desktop media status & subscribe to live status updates
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;

    void ipc
      .meshDesktopStatus()
      .then((snap) => {
        if (!disposed) setDesktopStatus(snap);
      })
      .catch(() => {});

    void subscribeEvent<DesktopMediaStatusSnapshot>('mesh:desktop-status', (snap) => {
      if (!disposed && snap) {
        setDesktopStatus(snap);
      }
    })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // Subscribe to all real-time Tauri / local event streams
  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const register = async () => {
      const u1 = await subscribeEvent<AcpSessionUpdateEvent>('acp:session_update', (ev) => {
        if (disposed) return;
        const targetTid = ev.threadId || activeProjIdRef.current;
        if (
          targetTid &&
          ev.kind !== 'done' &&
          ev.kind !== 'error' &&
          ev.kind !== 'usage' &&
          !busyThreadsRef.current.has(targetTid) &&
          !getThreadStream(targetTid)
        ) {
          const targetThread = projectsRef.current.find((p) => p.id === targetTid);
          if (
            targetThread?.threadSource === 'subagent' &&
            isSettledDelegatedStatus(targetThread.delegatedStatus) &&
            targetThread.projectState !== 'running'
          ) {
            return;
          }
        }
        const { isError, errorText } = pushAcpStreamEvent(ev, activeProjIdRef.current);
        if (targetTid && (ev.kind === 'done' || ev.kind === 'error')) {
          const targetThread = projectsRef.current.find((p) => p.id === targetTid);
          if (targetThread?.threadSource === 'subagent' && !getThreadStream(targetTid)) {
            setThreadBusy(targetTid, false);
          }
        }
        if (isError && errorText) {
          notify(`智能体响应出错：${errorText}`, 'amber');
        }
      });

      let permArriveSeq = 0;
      const permArrivedSeqById = new Map<string, number>();

      const u2 = await subscribeEvent<AcpPermissionRequestEvent>('acp:permission_request', (ev) => {
        if (disposed) return;
        if (ev.requestId) {
          permArrivedSeqById.set(ev.requestId, ++permArriveSeq);
          if (permArrivedSeqById.size > 256) {
            const oldestKey = permArrivedSeqById.keys().next().value;
            if (oldestKey) permArrivedSeqById.delete(oldestKey);
          }
        }
        setPendingPermissions((prev) =>
          prev.some((x) => x.requestId === ev.requestId) ? prev : [...prev, ev],
        );
        const engineLabel = ENGINE_META[ev.engine]?.name ?? ev.engine;
        notify(`${engineLabel} 需要你确认：${ev.title}`, 'amber');
        if (extSettingsRef.current.desktopNotificationsEnabled && typeof document !== 'undefined' && !document.hasFocus()) {
          void ipc
            .trayNotifyThreadEvent(
              ev.threadId || activeProjIdRef.current,
              `需要权限审批 · ${engineLabel}`,
              ev.title,
              null,
              true,
            )
            .catch(() => {});
        }
      });

      const u2b = await subscribeEvent<AcpPermissionRequestEvent[]>(
        'acp:pending_approvals_hydrated',
        (approvals) => {
          if (disposed || activeHostIdRef.current !== null || !Array.isArray(approvals)) return;
          setPendingPermissions((prev) =>
            mergeHydratedPendingApprovals(prev, approvals, { replace: true }),
          );
        },
      );

      const u3 = await subscribeEvent<AcpSessionClosedEvent>('acp:session_closed', (ev) => {
        if (disposed) return;
        clearStreamBySession(ev.sessionId);
      });

      const u4 = await subscribeEvent<
        { threadId?: string; post?: SwarmBoardPost } | (SwarmBoardPost & { threadId?: string })
      >('swarm:board_post', (raw) => {
        if (disposed) return;
        const threadId = raw.threadId || activeProjIdRef.current;
        const post: SwarmBoardPost | undefined = 'post' in raw && raw.post ? raw.post : (raw as SwarmBoardPost);
        if (!post?.id) return;
        setProjects((prev) =>
          prev.map((p) => {
            if (p.id !== threadId) return p;
            const cur = p.swarmBoard ?? [];
            if (cur.some((x) => x.id === post.id)) return p;
            return { ...p, swarmBoard: [...cur, post] };
          }),
        );
      });

      const u5 = await subscribeEvent<
        { threadId?: string; worker?: WorkerNode } | (WorkerNode & { threadId?: string })
      >('swarm:worker_update', (raw) => {
        if (disposed) return;
        const threadId = raw.threadId || activeProjIdRef.current;
        const worker: WorkerNode | undefined = 'worker' in raw && raw.worker ? raw.worker : (raw as WorkerNode);
        if (!worker?.id) return;
        setProjects((prev) =>
          prev.map((p) => {
            if (p.id !== threadId) return p;
            const exists = p.workers.some((w) => w.id === worker.id);
            const workers = exists
              ? p.workers.map((w) => (w.id === worker.id ? { ...w, ...worker } : w))
              : [...p.workers, worker];
            const selectedWorkerId = p.selectedWorkerId || worker.id;
            return { ...p, workers, selectedWorkerId };
          }),
        );
      });

      const u6 = await subscribeEvent<
        { threadId?: string; artifact?: LivingArtifact } | (LivingArtifact & { threadId?: string })
      >('swarm:artifact_published', (raw) => {
        if (disposed) return;
        const threadId = raw.threadId || activeProjIdRef.current;
        const artifact: LivingArtifact | undefined =
          'artifact' in raw && raw.artifact ? raw.artifact : (raw as LivingArtifact);
        if (!artifact?.id) return;
        setProjects((prev) =>
          prev.map((p) => {
            if (p.id !== threadId) return p;
            const exists = p.artifacts.some((a) => a.id === artifact.id);
            const artifacts = exists
              ? p.artifacts.map((a) => (a.id === artifact.id ? artifact : a))
              : [artifact, ...p.artifacts];
            return { ...p, artifacts };
          }),
        );
        if (threadId === activeProjIdRef.current) {
          setSelectedArtId(artifact.id);
          setOpenStageTabs((prev) => (prev.includes('artifact') ? prev : [...prev, 'artifact']));
          setStageTab('artifact');
          setStageOpen(true);
        }
      });

      const u7 = await subscribeEvent<
        { threadId?: string; item?: StreamItem; decision?: StreamItem } | (StreamItem & { threadId?: string })
      >('swarm:decision_requested', (raw) => {
        if (disposed) return;
        const threadId = raw.threadId || activeProjIdRef.current;
        const item: StreamItem | undefined =
          'item' in raw && raw.item
            ? raw.item
            : 'decision' in raw && raw.decision
            ? raw.decision
            : (raw as StreamItem);
        if (!item?.id) return;
        setProjects((prev) =>
          prev.map((p) => {
            if (p.id !== threadId) return p;
            if (p.stream.some((s) => s.id === item.id)) return p;
            return {
              ...p,
              projectState: 'decision',
              ambient: 'amber',
              stream: [...p.stream, item],
            };
          }),
        );
        notify('有 1 件事需要你决定', 'amber');
      });

      const u8 = await subscribeEvent<PtyExitEvent>('pty:exit', (ev) => {
        if (disposed) return;
        const [threadPrefix, slotId] = ev.sessionKey.split(':');
        setProjects((prev) =>
          prev.map((p) => {
            if (p.id !== threadPrefix && !p.ptyMounted[ev.sessionKey]) return p;
            return {
              ...p,
              ptyMounted: {
                ...p.ptyMounted,
                [ev.sessionKey]: false,
                ...(slotId ? { [slotId]: false } : {}),
              },
            };
          }),
        );
      });

      const u10 = await subscribeEvent<AcpEngineConfigState>('acp:config_updated', (ev) => {
        if (disposed || !ev?.engine) return;
        setEngineConfigs((prev) => ({ ...prev, [ev.engine]: ev }));
      });

      const u11 = await subscribeEvent<{ threadId?: string; item?: StreamItem }>(
        'swarm:summary_update',
        (raw) => {
          if (disposed || !raw?.item?.id) return;
          const threadId = raw.threadId || activeProjIdRef.current;
          const item = raw.item;
          setProjects((prev) =>
            prev.map((p) => {
              if (p.id !== threadId) return p;
              const isDoneSummary =
                item.type === 'auto_summary' &&
                (item.duration.startsWith('已完成') || item.headline.includes('已完成'));
              return {
                ...p,
                ...(isDoneSummary && p.projectState === 'running'
                  ? { projectState: 'ready' as const, testsLabel: '就绪' }
                  : {}),
                stream: upsertStreamItem(p.stream, item),
              };
            }),
          );
        },
      );

      const u12 = await subscribeEvent<{ threadId?: string; item?: StreamItem }>(
        'swarm:stream_item',
        (raw) => {
          if (disposed || !raw?.item?.id) return;
          const threadId = raw.threadId || activeProjIdRef.current;
          const rawItem = raw.item;
          const item: StreamItem =
            rawItem.type === 'assistant'
              ? { ...rawItem, text: sanitizeAssistantDisplayText(rawItem.text) }
              : rawItem;
          const targetThread = projectsRef.current.find((p) => p.id === threadId);
          const targetRepo = targetThread
            ? reposRef.current.find((r) => r.id === targetThread.repo)
            : undefined;
          const skipGhostAssistant =
            item.type === 'assistant' &&
            !hasVisibleAssistantContent(item, {
              artifacts: targetThread?.artifacts,
              globalAgents: globalAgentsRef.current,
              repoFirewall: Boolean(targetRepo?.firewall),
            });
          if (item.type === 'assistant' && !busyThreadsRef.current.has(threadId)) {
            clearThreadStream(threadId);
          }
          if (!skipGhostAssistant) {
            markRecentStreamIds(item.id);
          }
          setProjects((prev) =>
            prev.map((p) => {
              if (p.id !== threadId) return p;
              const hasRunningWorkers = p.workers.some((w) => w.status === 'run');
              const settleRunning =
                item.type === 'assistant' && p.projectState === 'running' && !hasRunningWorkers;
              const alreadyHasItem = skipGhostAssistant || p.stream.some((s) => s.id === item.id);
              if (alreadyHasItem && !settleRunning) return p;
              return {
                ...p,
                ...(settleRunning ? { projectState: 'ready' as const } : {}),
                stream: alreadyHasItem ? p.stream : upsertStreamItem(p.stream, item),
              };
            }),
          );
          if (!skipGhostAssistant && threadId === activeProjIdRef.current) {
            scrollFeedToBottom();
          }
        },
      );

      const u13 = await subscribeEvent<OrchestrationChildUpdateEvent>(
        'orchestration:child_update',
        (ev) => {
          if (disposed || !ev?.childThread?.id) return;
          const prevChild = projectsRef.current.find((p) => p.id === ev.childThread.id);
          const isDoneStatus = (status?: string | null) =>
            status === 'done' || status === 'completed';
          const newlyWaiting =
            ev.childThread.delegatedStatus === 'waiting_reply' &&
            prevChild?.delegatedStatus !== 'waiting_reply';
          const newlyCompleted =
            isDoneStatus(ev.childThread.delegatedStatus) &&
            !isDoneStatus(prevChild?.delegatedStatus);

          if (ev.childThread.delegatedStatus && ev.childThread.delegatedStatus !== 'running') {
            clearThreadStream(ev.childThread.id);
            setThreadBusy(ev.childThread.id, false);
          }

          if (ev.card?.id) {
            markRecentStreamIds(ev.card.id);
          }

          setProjects((prev) => {
            let childFound = false;
            const mapped = prev.map((p) => {
              if (p.id === ev.childThread.id) {
                childFound = true;
                return { ...p, ...ev.childThread };
              }
              if (p.id === ev.parentThreadId && ev.card?.id) {
                return {
                  ...p,
                  stream: upsertStreamItem(p.stream, ev.card),
                };
              }
              return p;
            });
            return childFound ? mapped : [ev.childThread, ...mapped];
          });

          if (newlyWaiting && ev.childThread.pendingQuestion) {
            notify(`子任务 @${ev.childThread.slug.replace(/^@/, '')} 需要你确认`, 'amber');
          }
          if (
            newlyCompleted &&
            ev.parentThreadId &&
            (activeProjIdRef.current !== ev.parentThreadId ||
              mainViewRef.current !== 'chat' ||
              (typeof document !== 'undefined' && !document.hasFocus()))
          ) {
            setSeenSessions((prev) =>
              prev[ev.parentThreadId] === false ? prev : { ...prev, [ev.parentThreadId]: false },
            );
          }
          if (ev.parentThreadId === activeProjIdRef.current) {
            scrollFeedToBottom(false);
          }
        },
      );

      const u14 = await subscribeEvent<OrchestrationQuiescenceEvent>(
        'orchestration:quiescence',
        (ev) => {
          if (disposed || !ev?.parentThreadId) return;
          setQuiescenceByThread((prev) => ({
            ...prev,
            [ev.parentThreadId]: {
              pendingCount: ev.pendingCount,
              pendingSlugs: ev.pendingSlugs ?? [],
            },
          }));
          // If backend reports zero pending children while frontend still thinks a child is active,
          // reconcile once from authoritative SQLite so missed `child_update` events never leave spinners stuck.
          if (ev.pendingCount === 0) {
            const staleChildren = projectsRef.current.filter(
              (p) =>
                p.threadSource === 'subagent' &&
                p.parentThreadId === ev.parentThreadId &&
                (p.delegatedStatus === 'running' ||
                  p.delegatedStatus === 'waiting_reply' ||
                  p.projectState === 'running'),
            );
            if (staleChildren.length > 0) {
              const staleIds = new Set(staleChildren.map((c) => c.id));
              void ipc
                .listThreads()
                .then((fresh) => {
                  if (disposed || !Array.isArray(fresh)) return;
                  const freshById = new Map(fresh.map((t) => [t.id, t]));
                  for (const id of staleIds) {
                    const updated = freshById.get(id);
                    if (updated && updated.delegatedStatus !== 'running') {
                      clearThreadStream(id);
                      setThreadBusy(id, false);
                    }
                  }
                  setProjects((prev) => {
                    let patched = false;
                    const next = prev.map((p) => {
                      if (!staleIds.has(p.id)) return p;
                      const updated = freshById.get(p.id);
                      if (!updated) return p;
                      const merged = mergeLightweightThreadMeta(p, updated);
                      if (
                        merged.delegatedStatus === p.delegatedStatus &&
                        merged.projectState === p.projectState &&
                        merged.stream.length === p.stream.length
                      ) {
                        return p;
                      }
                      patched = true;
                      return merged;
                    });
                    return patched ? next : prev;
                  });
                })
                .catch(() => {});
            }
          }
        },
      );

      const u15 = await subscribeEvent<OrchestrationHandoffCreatedEvent>(
        'orchestration:handoff_created',
        (ev) => {
          if (disposed || !ev?.thread?.id) return;
          setProjects((prev) => {
            if (prev.some((p) => p.id === ev.thread.id)) {
              return prev.map((p) => (p.id === ev.thread.id ? { ...p, ...ev.thread } : p));
            }
            return [ev.thread, ...prev];
          });
        },
      );

      const u16 = await subscribeEvent<{ agents?: GlobalAgent[] }>(
        'store:agents_updated',
        (ev) => {
          if (disposed || !Array.isArray(ev?.agents)) return;
          setGlobalAgents(ev.agents);
        },
      );

      const u17 = await subscribeEvent<{
        hostId?: string;
        state?: string;
        lastSeq?: number;
        error?: string | null;
      }>('remote:host_status', (ev) => {
        if (disposed || !ev?.hostId) return;
        setRemoteHosts((prev) =>
          prev.map((h) =>
            h.endpointId === ev.hostId
              ? {
                  ...h,
                  state: ev.state ?? h.state,
                  lastSeq: typeof ev.lastSeq === 'number' ? Math.max(h.lastSeq, ev.lastSeq) : h.lastSeq,
                  error: ev.error ?? null,
                }
              : h,
          ),
        );
      });

      const u18 = await subscribeEvent<{ hostId?: string }>('remote:host_removed', (ev) => {
        if (disposed || !ev?.hostId) return;
        setRemoteHosts((prev) => prev.filter((h) => h.endpointId !== ev.hostId));
      });

      const u19 = await subscribeEvent<{ hostId?: string }>('remote:host_replay_gap', (ev) => {
        if (disposed || !ev?.hostId) return;
        const targetHostId = ev.hostId;
        if (targetHostId === activeHostIdRef.current) {
          const botsSeq = ++sharedBotsSeqRef.current;
          void Promise.all([
            ipc.bootstrapState(),
            ipc.listThreadFlags().catch(() => null),
            ipc.listSharedBots().catch(() => null),
          ])
            .then(([boot, flagsList, botsList]) => {
              if (disposed || targetHostId !== activeHostIdRef.current) return;
              let resolvedFlags = threadFlagsRef.current;
              if (Array.isArray(flagsList)) {
                const map: Record<string, ThreadFlagsRecord> = {};
                for (const item of flagsList) {
                  map[item.threadId] = item;
                }
                resolvedFlags = map;
                threadFlagsRef.current = map;
                setThreadFlags(map);
              }
              let resolvedBots = sharedBotsRef.current;
              if (Array.isArray(botsList) && commitSharedBots(botsList, botsSeq, targetHostId)) {
                resolvedBots = botsList;
              }
              applyBootstrapState(boot, {
                threadFlags: resolvedFlags,
                bots: resolvedBots,
                preserveCurrentThread: true,
              });
            })
            .catch(() => {});
        }
      });

      let replayGapSeq = 0;
      const u19b = await subscribeEvent<{
        expectedSeq?: number;
        latestSeq?: number;
        reason?: string;
      }>('transport:replay_gap', (gapEvent) => {
        // `transport:replay_gap` belongs strictly to the local `keeld` bus; remote host replay gaps
        // are handled independently by `u19` (`remote:host_replay_gap`).
        if (disposed || activeHostIdRef.current !== null) return;
        const gapSeq = ++replayGapSeq;
        const isDaemonHotSwap = gapEvent?.reason === 'daemon_hot_swap';
        const activeTid = activeProjIdRef.current;
        const canHydrateActiveThread = Boolean(activeTid && !activeTid.startsWith('draft-'));

        // 1. Lightweight targeted re-hydration of active thread stream + in-flight turn snapshot
        //    + pending approvals so messages & approval cards recover without page reload, draft loss,
        //    or duplicate `bootstrapSeq` double-fetch.
        if (canHydrateActiveThread) {
          skipBootstrapStreamHydrationRef.current = {
            threadId: activeTid,
            hydratedAt: Date.now(),
          };
          void ipc
            .loadThreadStream(activeTid, 60, null)
            .then((page) => {
              if (disposed || gapSeq !== replayGapSeq || activeHostIdRef.current !== null) {
                return;
              }
              applyHydratedThreadStreamPage(activeTid, page);
            })
            .catch(() => {
              if (disposed || gapSeq !== replayGapSeq || activeHostIdRef.current !== null) {
                return;
              }
              // Clear skip hint on failure so `bootstrapSeq` refresh can retry stream hydration,
              // and mark `loadFailed` if `bootstrapState` already consumed the hint earlier.
              const hadUnconsumedHint =
                skipBootstrapStreamHydrationRef.current?.threadId === activeTid;
              if (hadUnconsumedHint) {
                skipBootstrapStreamHydrationRef.current = null;
              } else {
                setStreamPageMetaByThread((prev) => {
                  const existing = prev[activeTid];
                  return {
                    ...prev,
                    [activeTid]: existing
                      ? { ...existing, loading: false, loadFailed: true }
                      : {
                          hasMore: false,
                          oldestSeq: null,
                          totalCount: 0,
                          loading: false,
                          loadFailed: true,
                        },
                  };
                });
              }
            });

          // Unconditionally reconcile active thread's live turn snapshot (O(1) backend memory read):
          // restores mid-turn streams started while disconnected AND clears stale busy/stream bubbles
          // after a forced `[立即切换]` or missed `acp:turn_finished`.
          void ipc
            .getAcpLiveTurnSnapshot(activeTid)
            .then((snap) => {
              if (disposed || gapSeq !== replayGapSeq || activeHostIdRef.current !== null) {
                return;
              }
              if (snap) {
                if (!busyThreadsRef.current.has(activeTid)) {
                  busyThreadsRef.current.add(activeTid);
                  setBusyThreadIds(new Set(busyThreadsRef.current));
                }
                hydrateThreadLiveStream(snap);
                if (snap.planEntries?.length) {
                  setPlanEntriesByThread((prev) => ({ ...prev, [activeTid]: snap.planEntries }));
                }
              } else {
                const curLive = getThreadStream(activeTid);
                if (!curLive?.isPendingSession) {
                  if (curLive) {
                    clearThreadStream(activeTid);
                  }
                  if (busyThreadsRef.current.delete(activeTid)) {
                    setBusyThreadIds(new Set(busyThreadsRef.current));
                  }
                }
              }
            })
            .catch(() => {});
        }

        const permSeqBeforeFetch = permArriveSeq;
        void ipc
          .getPendingApprovals()
          .then((approvals) => {
            if (disposed || gapSeq !== replayGapSeq || activeHostIdRef.current !== null) {
              return;
            }
            if (Array.isArray(approvals)) {
              setPendingPermissions((prev) => {
                // Keep any brand-new WS permission requests that arrived while `getPendingApprovals` was in flight
                const concurrentNew = prev.filter(
                  (p) => (permArrivedSeqById.get(p.requestId) ?? 0) > permSeqBeforeFetch,
                );
                const authoritative =
                  concurrentNew.length > 0
                    ? mergeHydratedPendingApprovals(approvals, concurrentNew, { replace: false })
                    : approvals;
                return mergeHydratedPendingApprovals(prev, authoritative, { replace: true });
              });
            }
          })
          .catch(() => {});

        // 2. Refresh lightweight workspace & thread list projection preserving active thread & drafts
        const botsSeq = ++sharedBotsSeqRef.current;
        void Promise.all([
          ipc.bootstrapState(),
          ipc.listThreadFlags().catch(() => null),
          ipc.listSharedBots().catch(() => null),
        ])
          .then(([boot, flagsList, botsList]) => {
            if (disposed || gapSeq !== replayGapSeq || activeHostIdRef.current !== null) {
              return;
            }
            let resolvedFlags = threadFlagsRef.current;
            if (Array.isArray(flagsList)) {
              const map: Record<string, ThreadFlagsRecord> = {};
              for (const item of flagsList) {
                map[item.threadId] = item;
              }
              resolvedFlags = map;
              threadFlagsRef.current = map;
              setThreadFlags(map);
            }
            let resolvedBots = sharedBotsRef.current;
            if (Array.isArray(botsList) && commitSharedBots(botsList, botsSeq, null)) {
              resolvedBots = botsList;
            }
            applyBootstrapState(boot, {
              threadFlags: resolvedFlags,
              bots: resolvedBots,
              preserveCurrentThread: true,
            });
            // After a daemon hot-swap (e.g. forced `[立即切换]`), clear stale busy/stream flags
            // for any thread no longer reported as running by the newly attached `keeld`.
            if (isDaemonHotSwap && busyThreadsRef.current.size > 0) {
              const runningIds = new Set(
                boot.projects
                  .filter((p) => p.projectState === 'running')
                  .map((p) => p.id),
              );
              let pruned = false;
              for (const tid of Array.from(busyThreadsRef.current)) {
                if (runningIds.has(tid)) continue;
                const live = getThreadStream(tid);
                if (live?.isPendingSession) continue;
                busyThreadsRef.current.delete(tid);
                if (live) clearThreadStream(tid);
                pruned = true;
              }
              if (pruned) {
                setBusyThreadIds(new Set(busyThreadsRef.current));
              }
            }
          })
          .catch(() => {});
      });

      const u20 = await subscribeEvent<UpdateProgressEvent>('updater:progress', (ev) => {
        if (disposed || !ev?.stage) return;
        setUpdateProgress(ev);
      });

      const u21 = await subscribeEvent<AcpCommandsUpdatedEvent>('acp:commands_updated', (ev) => {
        if (disposed || !ev?.threadId) return;
        const cmds = ev.commands ?? [];
        setAcpCommandsByThread((prev) => ({ ...prev, [ev.threadId]: cmds }));
        if (ev.engine && cmds.length > 0) {
          setAcpCommandsByEngine((prev) => ({ ...prev, [ev.engine]: cmds }));
        }
      });

      const u21b = await subscribeEvent<{ threadId?: string; mode?: string }>('acp:mode_updated', (ev) => {
        if (disposed || !ev?.threadId || !ev.mode) return;
        setSessionModeByThread((prev) => ({ ...prev, [ev.threadId!]: ev.mode! }));
      });

      const u22 = await subscribeEvent<AcpPlanUpdatedEvent>('acp:plan_updated', (ev) => {
        if (disposed || !ev?.threadId) return;
        setPlanEntriesByThread((prev) => ({ ...prev, [ev.threadId]: ev.entries ?? [] }));
      });

      const u24 = await subscribeEvent<AcpToolActivityEvent>('acp:tool_activity', (ev) => {
        if (disposed || !ev?.threadId || !ev.toolName) return;
        const toolLower = ev.toolName.toLowerCase();
        const inputObj =
          ev.rawInput && typeof ev.rawInput === 'object'
            ? (ev.rawInput as Record<string, unknown>)
            : null;
        const normalizedToolId = toolLower
          .trim()
          .replace(/^run\s+/, '')
          .replace(/^default_api:/, '')
          .replace(/^functions\./, '');
        const targetFilePath =
          typeof inputObj?.Path === 'string'
            ? inputObj.Path
            : typeof inputObj?.path === 'string'
            ? inputObj.path
            : typeof inputObj?.file_path === 'string'
            ? inputObj.file_path
            : '';
        if (
          /^(?:mcp_keel-orchestrator_)?(?:swarm|swarm_wait|post_message|post_board|board_post|read_board|board_read|update_steps|dispatch_task)$/.test(
            normalizedToolId,
          ) ||
          targetFilePath.replace(/\\/g, '/').includes('/.system_generated/swarm/')
        ) {
          setNativeSwarmRefreshNonce((n) => n + 1);
        }

        // Strict native subagent detector:
        // 1. NEVER treat shell commands (`grep`, `rg`, `git`, `CommandLine`, etc.) as subagent calls.
        // 2. NEVER duplicate Keel's own `delegate_task` MCP tool here — it already renders as an
        //    inline `DelegationCard` in the stream and an active child thread while running.
        const isShellOrFileInput = Boolean(
          inputObj &&
            (typeof inputObj.CommandLine === 'string' ||
              typeof inputObj.command === 'string' ||
              typeof inputObj.cmd === 'string' ||
              typeof inputObj.Path === 'string' ||
              typeof inputObj.file_path === 'string'),
        );
        const isKeelDelegateTool =
          normalizedToolId === 'delegate_task' ||
          normalizedToolId.endsWith('_delegate_task') ||
          normalizedToolId.includes('keel-orchestrator');
        const isExactNativeSubagentTool =
          !isShellOrFileInput &&
          !isKeelDelegateTool &&
          (/^(?:invoke_subagent|spawn_agent|run_subagent|launch_subagent|subagent)$/.test(
            normalizedToolId,
          ) ||
            ((normalizedToolId === 'task' || normalizedToolId === 'agent') &&
              Boolean(
                inputObj &&
                  (typeof inputObj.subagent_type === 'string' ||
                    typeof inputObj.Prompt === 'string' ||
                    typeof inputObj.prompt === 'string'),
              )));

        if (isExactNativeSubagentTool) {
          const runId = ev.toolCallId || `${ev.toolName}-${Date.now()}`;
          const role =
            (typeof inputObj?.Role === 'string' && inputObj.Role) ||
            (typeof inputObj?.role === 'string' && inputObj.role) ||
            (typeof inputObj?.name === 'string' && inputObj.name) ||
            (typeof inputObj?.TypeName === 'string' && inputObj.TypeName) ||
            (typeof inputObj?.subagent_type === 'string' && inputObj.subagent_type) ||
            (typeof inputObj?.description === 'string' && inputObj.description.slice(0, 32)) ||
            '子代理';
          const typeName =
            (typeof inputObj?.TypeName === 'string' && inputObj.TypeName) ||
            (typeof inputObj?.subagent_type === 'string' && inputObj.subagent_type) ||
            (typeof inputObj?.type === 'string' && inputObj.type) ||
            undefined;
          const rawModel =
            (typeof inputObj?.Model === 'string' && inputObj.Model) ||
            (typeof inputObj?.model === 'string' && inputObj.model) ||
            undefined;
          const model = rawModel && rawModel !== 'inherit' ? rawModel : undefined;
          const promptPreview =
            (typeof inputObj?.Prompt === 'string' && inputObj.Prompt.slice(0, 160)) ||
            (typeof inputObj?.prompt === 'string' && inputObj.prompt.slice(0, 160)) ||
            (typeof inputObj?.brief === 'string' && inputObj.brief.slice(0, 160)) ||
            (typeof inputObj?.description === 'string' && inputObj.description.slice(0, 160)) ||
            undefined;
          const status =
            ev.kind === 'tool_result'
              ? ev.status?.toLowerCase() === 'failed' || ev.status?.toLowerCase() === 'error'
                ? 'failed'
                : 'done'
              : 'running';
          const resultPreview =
            ev.kind === 'tool_result' && ev.text
              ? ev.text.slice(0, 180)
              : undefined;

          setNativeSubagentsByThread((prev) => {
            const list = prev[ev.threadId] ?? [];
            const existsIdx = list.findIndex((r) => r.id === runId);
            if (existsIdx >= 0) {
              const updated = [...list];
              updated[existsIdx] = {
                ...updated[existsIdx],
                status,
                ...(resultPreview ? { resultPreview } : {}),
                ...(promptPreview && !updated[existsIdx].promptPreview ? { promptPreview } : {}),
              };
              return { ...prev, [ev.threadId]: updated };
            }
            const nextRun: NativeSubagentRun = {
              id: runId,
              role,
              typeName,
              model,
              status,
              promptPreview,
              resultPreview,
            };
            return { ...prev, [ev.threadId]: [...list.slice(-7), nextRun] };
          });
        }
      });

      const u25 = await subscribeEvent<BotRunRecord>('bot:run_completed', (ev) => {
        if (disposed || !ev?.id) return;
        setRecentBotRuns((prev) => [ev, ...prev.filter((r) => r.id !== ev.id)].slice(0, 20));
        const botsSeq = ++sharedBotsSeqRef.current;
        const reqHostId = activeHostIdRef.current;
        void ipc
          .listSharedBots()
          .then((bots) => {
            if (!disposed) {
              commitSharedBots(bots, botsSeq, reqHostId);
            }
          })
          .catch(() => {});
        const fallbackSummary = ev.status === 'ok' ? '定时任务执行完成' : `状态：${ev.status}`;
        const summary = summarizeNotificationText(ev.outputSummary, {
          maxChars: 60,
          fallback: fallbackSummary,
        });
        notify(`Bot「${ev.botName}」${ev.status === 'error' ? '执行失败' : '已完成'}：${summary}`, ev.status === 'error' ? 'amber' : 'emerald');
        if (extSettingsRef.current.desktopNotificationsEnabled && typeof document !== 'undefined' && !document.hasFocus()) {
          setUnfocusedCompletedCount((c) => c + 1);
          if (ev.threadId) {
            void ipc
              .trayNotifyThreadEvent(ev.threadId, `Bot 执行完成 · ${ev.botName}`, summary, null, true)
              .catch(() => {});
          } else {
            void ipc.desktopSendNotification(`Bot 执行完成 · ${ev.botName}`, summary, null, true).catch(() => {});
          }
        }
      });

      const u26 = await subscribeEvent<EnginesProbedEvent>('acp:engines_probed', (ev) => {
        if (disposed || !ev?.engines?.length) return;
        setEngines(ev.engines);
        setEnginesProbedOnce(true);
      });

      const u27 = await subscribeEvent<AcpTurnErrorEvent | (AcpTurnError & { threadId?: string; engine?: EngineId | null })>(
        'acp:turn_error',
        (raw) => {
          if (disposed || !raw) return;
          const isWrapped = 'error' in raw && Boolean(raw.error);
          const tid = (raw.threadId || activeProjIdRef.current || '').trim();
          const errObj: AcpTurnError | null = isWrapped
            ? (raw as AcpTurnErrorEvent).error
            : 'kind' in raw
            ? (raw as AcpTurnError)
            : null;
          if (!tid || !errObj) return;
          turnErrorEventEpochByThreadRef.current.set(tid, Date.now());
          setTurnErrorByThread((prev) => ({
            ...prev,
            [tid]: {
              engine: raw.engine ?? null,
              error: errObj,
            },
          }));
          if (tid === activeProjIdRef.current) {
            scrollFeedToBottom(false);
          }
        },
      );

      const u28 = await subscribeEvent<
        EngineHandoffSummary | { handoff?: EngineHandoffSummary; summary?: EngineHandoffSummary }
      >('acp:engine_handoff', (raw) => {
        if (disposed || !raw) return;
        const summary: EngineHandoffSummary | null =
          'summaryMarkdown' in raw
            ? (raw as EngineHandoffSummary)
            : 'handoff' in raw && raw.handoff
            ? raw.handoff
            : 'summary' in raw && raw.summary
            ? raw.summary
            : null;
        if (!summary?.threadId) return;
        setHandoffByThread((prev) => ({ ...prev, [summary.threadId]: summary }));
        if (summary.threadId === activeProjIdRef.current) {
          scrollFeedToBottom(false);
        }
      });

      const u29 = await subscribeEvent<
        StructuredQuestionSet | { threadId?: string; questionSet?: StructuredQuestionSet }
      >('qa:questions_created', (raw) => {
        if (disposed || !raw) return;
        const qSet: StructuredQuestionSet | null =
          'questions' in raw
            ? (raw as StructuredQuestionSet)
            : 'questionSet' in raw && raw.questionSet
            ? raw.questionSet
            : null;
        if (!qSet?.id || !qSet.threadId) return;
        setQuestionSetsByThread((prev) => {
          const list = prev[qSet.threadId] ?? [];
          const exists = list.some((item) => item.id === qSet.id);
          const next = exists
            ? list.map((item) => (item.id === qSet.id ? qSet : item))
            : [...list, qSet];
          return { ...prev, [qSet.threadId]: next };
        });
        if (qSet.surface === 'todo_sidebar' || qSet.todoId) {
          // `todo:updated` already patches `botTodos`; only bump detail refresh if the user
          // is currently inspecting this exact todo so unrelated main chat stays zero-rerender.
          const curSel = selectedTodoRefRef.current;
          if (curSel && qSet.todoId && curSel === qSet.todoId) {
            setTodoDetailNonce((n) => n + 1);
          }
        } else if (qSet.threadId === activeProjIdRef.current) {
          scrollFeedToBottom(false);
        }
      });

      const u29b = await subscribeEvent<
        StructuredQuestionSet | { threadId?: string; questionSet?: StructuredQuestionSet }
      >('qa:questions_answered', (raw) => {
        if (disposed || !raw) return;
        const qSet: StructuredQuestionSet | null =
          'questions' in raw
            ? (raw as StructuredQuestionSet)
            : 'questionSet' in raw && raw.questionSet
            ? raw.questionSet
            : null;
        if (!qSet?.id || !qSet.threadId) return;
        setQuestionSetsByThread((prev) => {
          const list = prev[qSet.threadId] ?? [];
          const exists = list.some((item) => item.id === qSet.id);
          const next = exists
            ? list.map((item) => (item.id === qSet.id ? qSet : item))
            : [...list, qSet];
          return { ...prev, [qSet.threadId]: next };
        });
        if (qSet.surface === 'todo_sidebar' || qSet.todoId) {
          const curSel = selectedTodoRefRef.current;
          if (curSel && qSet.todoId && curSel === qSet.todoId) {
            setTodoDetailNonce((n) => n + 1);
          }
        }
      });

      const u30 = await subscribeEvent<TrayFocusThreadPayload>('tray:focus_thread', (ev) => {
        if (disposed || !ev?.threadId) return;
        const target = projectsRef.current.find((p) => p.id === ev.threadId);
        if (target) {
          switchProjectRef.current(target.id, target.repo);
        } else {
          setMainView('chat');
          setActiveProjId(ev.threadId);
        }
      });

      const u31 = await subscribeEvent<Record<string, unknown>>('tray:new_thread', () => {
        if (disposed) return;
        startNewChatRef.current(GLOBAL_SPACE_ID);
      });

      const u32 = await subscribeEvent<Record<string, unknown>>('tray:check_update', () => {
        if (disposed) return;
        openSettingsViewRef.current('updates');
        void checkUpdatesRef.current(true, false);
      });

      const u33 = await subscribeEvent<WorkspaceFilesChangedEvent>(
        'workspace:files_changed',
        (ev) => {
          if (disposed || !ev?.repoPath) return;
          if (fsChangeTimerRef.current !== null) {
            window.clearTimeout(fsChangeTimerRef.current);
          }
          const changedRepo = ev.repoPath;
          fsChangeTimerRef.current = window.setTimeout(() => {
            fsChangeTimerRef.current = null;
            if (disposed) return;
            setWorkspaceFilesChangedNonce((n) => n + 1);
            const normalizePath = (p: string): string => {
              let s = p.trim().replace(/^\\\\\?\\/, '').replace(/\\/g, '/').replace(/\/+$/, '');
              if (/^[A-Za-z]:\//.test(s)) s = s.toLowerCase();
              return s;
            };
            const watched = activeWatchedRepoPathRef.current;
            const watchedCanon = activeWatchedCanonicalRepoPathRef.current;
            const normChanged = normalizePath(changedRepo);
            const matchesWatched =
              (Boolean(watched) &&
                (normChanged === normalizePath(watched!) ||
                  (watched!.startsWith('/var/') && normChanged === `/private${normalizePath(watched!)}`) ||
                  (watched!.startsWith('/tmp/') && normChanged === `/private${normalizePath(watched!)}`))) ||
              (Boolean(watchedCanon) && normChanged === normalizePath(watchedCanon!));
            if (watched && matchesWatched) {
              const currentThreadId = activeProjIdRef.current;
              const targetRepoKey = watched;
              void ipc
                .gitDiffSummary(targetRepoKey)
                .then((diff) => {
                  if (disposed) return;
                  setProjects((prev) =>
                    prev.map((p) => (p.id === currentThreadId ? { ...p, files: diff.files } : p)),
                  );
                })
                .catch(() => {});
              void ipc
                .workspaceListTree(targetRepoKey, 4, 400)
                .then((tree) => {
                  if (disposed) return;
                  const flat = tree.nodes
                    .filter((node) => !node.isDirectory)
                    .map((node) => node.relativePath || node.name);
                  setWorkspaceFilesByRepo((prev) => ({
                    ...prev,
                    [targetRepoKey]: flat,
                    [changedRepo]: flat,
                  }));
                })
                .catch(() => {});
            }
          }, 300);
        },
      );

      const u34 = await subscribeEvent<HookRunRecord>('hooks:executed', (ev) => {
        if (disposed || !ev) return;
        const preview = (ev.blockReason || ev.stderrTail || '').trim();
        if (ev.blocked) {
          notify(
            `Hook「${ev.hookName}」已拦截操作${preview ? `：${preview.slice(0, 80)}` : ''}`,
            'amber',
          );
        } else if (ev.exitCode != null && ev.exitCode !== 0) {
          notify(
            `Hook「${ev.hookName}」执行失败 (exit ${ev.exitCode})${
              preview ? `：${preview.slice(0, 80)}` : ''
            }`,
            'amber',
          );
        }
      });

      const u36 = await subscribeEvent<ThreadTitleUpdatedEvent>(
        'thread:title_updated',
        (ev) => {
          if (disposed || !ev?.threadId || !ev.slug) return;
          setProjects((prev) =>
            prev.map((p) => {
              if (p.id !== ev.threadId) return p;
              if (p.titleSource === 'user' && ev.titleSource !== 'user') return p;
              return { ...p, slug: ev.slug, titleSource: ev.titleSource };
            }),
          );
        },
      );

      const u37 = await subscribeEvent<{ threadId?: string }>(
        'acp:native_swarm_updated',
        (ev) => {
          if (disposed || !ev?.threadId) return;
          setNativeSwarmRefreshNonce((n) => n + 1);
          setNativeSwarmPendingByThread((prev) => {
            if (!prev[ev.threadId!]) return prev;
            const next = { ...prev };
            delete next[ev.threadId!];
            return next;
          });
          if (
            ev.threadId === activeProjIdRef.current &&
            !autoOpenedNativeSwarmThreadsRef.current.has(ev.threadId)
          ) {
            autoOpenedNativeSwarmThreadsRef.current.add(ev.threadId);
            setMainView('chat');
            setStageOpen(true);
            setOpenStageTabs((prev) => (prev.includes('swarm') ? prev : [...prev, 'swarm']));
            setStageTab('swarm');
          }
        },
      );

      const u38 = await subscribeEvent<AccountStateSnapshot>(
        'account:changed',
        (ev) => {
          if (disposed || !ev) return;
          const prev = accountStateRef.current;
          setAccountState(ev);
          if (prev?.oauthPending && ev.authenticated && ev.user) {
            setAccountModalOpen(false);
            notify(`已登录 ${ev.user.displayName || ev.user.email}`, 'emerald');
          } else if (prev?.oauthPending && !ev.oauthPending && !ev.authenticated && ev.lastError) {
            notify(ev.lastError, 'amber');
          }
        },
      );

      const u40 = await subscribeEvent<ThreadQueueSnapshot>('acp:queue_updated', (ev) => {
        if (disposed || !ev?.threadId) return;
        setQueueSnapshotsByThread((prev) => {
          const merged = mergeQueueSnapshot(prev[ev.threadId], ev);
          return merged === prev[ev.threadId] ? prev : { ...prev, [ev.threadId]: merged };
        });
        if (ev.isBusy) {
          setThreadBusy(ev.threadId, true);
        } else if (!getThreadStream(ev.threadId)?.isPendingSession) {
          setThreadBusy(ev.threadId, false);
        }
      });

      const u41 = await subscribeEvent<AcpSteerStatusEvent>('acp:steer_status', (ev) => {
        if (disposed || !ev?.threadId || !ev.messageId) return;
        setSteerStatusesByThread((prev) => ({
          ...prev,
          [ev.threadId]: { ...(prev[ev.threadId] ?? {}), [ev.messageId]: ev },
        }));
        if (ev.phase === 'answered') {
          window.setTimeout(() => {
            if (disposed) return;
            setSteerStatusesByThread((prev) => {
              const map = prev[ev.threadId];
              if (!map || !map[ev.messageId]) return prev;
              const nextMap = { ...map };
              delete nextMap[ev.messageId];
              return { ...prev, [ev.threadId]: nextMap };
            });
          }, 2500);
        }
      });

      const u42 = await subscribeEvent<AcpTurnStartedEvent>('acp:turn_started', (ev) => {
        if (disposed || !ev?.threadId) return;
        const threadId = ev.threadId;
        const currentThread = projectsRef.current.find((p) => p.id === threadId);
        const latestSettings = settingsRef.current;
        const latestBots = sharedBotsRef.current;
        const latestRepos = reposRef.current;
        const boundBot = findThreadBoundBot(
          currentThread ?? { id: threadId, delegatedAgentHandle: null, threadSource: null },
          latestBots,
        );
        const customAgentName = ev.customAgentId
          ? (latestSettings.customAcpAgents ?? []).find((a) => a.id === ev.customAgentId)?.name
          : undefined;
        const authorLabel =
          boundBot?.name ??
          boundBot?.handle ??
          customAgentName ??
          ENGINE_META[ev.engine]?.name ??
          ev.engine;

        if (ev.cardId) {
          const dispatchedCardId = ev.cardId;
          setQueueSnapshotsByThread((prev) => {
            const cur = prev[threadId];
            if (!cur?.cards?.length) return prev;
            let changed = false;
            const nextCards = cur.cards.map((c) => {
              if (c.id === dispatchedCardId && c.state === 'waiting') {
                changed = true;
                return { ...c, state: 'dispatched' as const };
              }
              return c;
            });
            return changed ? { ...prev, [threadId]: { ...cur, cards: nextCards } } : prev;
          });
        }

        if (ev.userItem) {
          const userItem = ev.userItem;
          markRecentStreamIds(userItem.id);
          sessionCreatedEmptyThreadIdsRef.current.delete(threadId);
          const textForTitle =
            userItem.type === 'user'
              ? userItem.text.trim() || userItem.attachments?.[0]?.name || '新对话'
              : '新对话';
          const autoTitle =
            textForTitle.length > 16 ? `${textForTitle.slice(0, 16)}…` : textForTitle;
          const isCurrentUntitled = Boolean(
            currentThread &&
              (currentThread.slug === '新对话' ||
                currentThread.titleSource === 'default' ||
                (boundBot != null && currentThread.slug === `${boundBot.name} · 新对话`)),
          );
          setProjects((prev) =>
            prev.map((p) => {
              if (p.id !== threadId) return p;
              const isDefaultUntitled =
                p.slug === '新对话' ||
                p.titleSource === 'default' ||
                (boundBot != null && p.slug === `${boundBot.name} · 新对话`);
              const nextStream = dedupeAppendStreamItem(p.stream, userItem);
              if (nextStream === p.stream && !isDefaultUntitled) return p;
              return {
                ...p,
                slug: isDefaultUntitled ? autoTitle : p.slug,
                titleSource: isDefaultUntitled ? 'auto_seed' : p.titleSource,
                stream: nextStream,
              };
            }),
          );
          if (isCurrentUntitled) {
            void ipc
              .patchThreadUiMeta(threadId, {
                slug: autoTitle,
                titleSource: 'auto_seed',
              })
              .catch(() => {});
          }
        }

        if (ev.isSteer) {
          if (activeProjIdRef.current === threadId) {
            scrollFeedToBottom(true);
          }
          return;
        }

        // Main turn started (could be immediate dispatch, background auto-drain, Send all, or agent_wake)
        const targetRepoObj = latestRepos.find((r) => r.id === currentThread?.repo);
        let effectiveCwd = currentThread?.worktreePath || targetRepoObj?.path || null;
        if (!effectiveCwd && boundBot) {
          const botCfg = parseBotOrcaConfig(boundBot);
          for (const br of botCfg.boundRepos) {
            const repoHit = latestRepos.find(
              (r) => r.id === br || r.name === br || r.path === br,
            );
            if (repoHit?.path) {
              effectiveCwd = repoHit.path;
              break;
            }
          }
        }
        const hadAssistantBefore = Boolean(
          currentThread?.stream.some((s) => s.type === 'assistant'),
        );
        const userText =
          ev.userItem && ev.userItem.type === 'user' ? ev.userItem.text : '';
        const userAtts =
          ev.userItem && ev.userItem.type === 'user' ? ev.userItem.attachments ?? [] : [];
        const titleSeed = userText.trim() || userAtts[0]?.name || currentThread?.slug || '新对话';
        const autoTitle = titleSeed.length > 16 ? `${titleSeed.slice(0, 16)}…` : titleSeed;

        if (!activeQueueTurnMetaRef.current.has(threadId)) {
          activeQueueTurnMetaRef.current.set(threadId, {
            turnStartedAt: Date.now(),
            hadAssistantBefore,
            boundBotId: boundBot?.id,
            effectiveCwd,
            text: userText,
            repoId: currentThread?.repo ?? GLOBAL_SPACE_ID,
            engine: ev.engine,
            customAgentId: ev.customAgentId ?? null,
            attachments: userAtts,
            autoTitle,
          });
        }

        if (userText || userAtts.length > 0) {
          lastSubmittedPromptByThreadRef.current.set(threadId, {
            text: userText,
            mention:
              ev.userItem && ev.userItem.type === 'user' ? ev.userItem.mention : undefined,
            engine: ev.engine,
            customAgentId: ev.customAgentId ?? null,
            attachments: userAtts,
          });
        }

        setThreadAcpError(threadId, null);
        setTurnErrorByThread((prev) => {
          if (!prev[threadId]) return prev;
          const next = { ...prev };
          delete next[threadId];
          return next;
        });
        setSeenSessions((prev) =>
          prev[threadId] === false ? { ...prev, [threadId]: true } : prev,
        );
        setNativeSubagentsByThread((prev) => {
          const list = prev[threadId];
          if (!list || list.length === 0) return prev;
          const activeOnly = list.filter((r) => {
            const s = (r.status || '').toLowerCase();
            return s === 'running' || s === 'waiting' || s === 'in_progress' || s === 'pending';
          });
          if (activeOnly.length === list.length) return prev;
          if (activeOnly.length === 0) {
            const next = { ...prev };
            delete next[threadId];
            return next;
          }
          return { ...prev, [threadId]: activeOnly };
        });
        setPlanEntriesByThread((prev) => {
          const existing = prev[threadId];
          if (!existing || existing.length === 0) return prev;
          const allSettled = existing.every((entry) => {
            const s = (entry.status || '').trim().toLowerCase();
            return (
              s === 'done' ||
              s === 'completed' ||
              s === 'skipped' ||
              s === 'cancelled' ||
              s === 'canceled'
            );
          });
          if (!allSettled) return prev;
          const next = { ...prev };
          delete next[threadId];
          return next;
        });
        if (currentThread?.threadSource === 'subagent' && currentThread.projectState !== 'running') {
          setProjects((prev) =>
            prev.map((p) =>
              p.id === threadId && p.projectState !== 'running'
                ? { ...p, projectState: 'running' as const }
                : p,
            ),
          );
        }
        setThreadBusy(threadId, true);
        beginOptimisticStream(threadId, ev.engine, authorLabel);
        if (activeProjIdRef.current === threadId) {
          scrollFeedToBottom();
        }
      });

      const u43 = await subscribeEvent<AcpTurnFinishedEvent>('acp:turn_finished', (ev) => {
        if (disposed || !ev?.threadId) return;
        const threadId = ev.threadId;
        if (ev.isSteer) {
          if (ev.error) {
            notify(`中途注入失败：${ev.error}`, 'amber');
          }
          return;
        }

        const meta = activeQueueTurnMetaRef.current.get(threadId);
        activeQueueTurnMetaRef.current.delete(threadId);
        const turnStartedAt = meta?.turnStartedAt ?? Date.now() - 1000;
        const targetEngine = ev.engine;
        const currentThread = projectsRef.current.find((p) => p.id === threadId);
        const boundBot = meta?.boundBotId
          ? sharedBotsRef.current.find((b) => b.id === meta.boundBotId)
          : sharedBotsRef.current.find((b) => b.threadId === threadId);
        const repoId = meta?.repoId ?? currentThread?.repo ?? GLOBAL_SPACE_ID;
        const effectiveCwd =
          meta?.effectiveCwd ??
          currentThread?.worktreePath ??
          reposRef.current.find((r) => r.id === repoId)?.path ??
          null;
        const autoTitle = meta?.autoTitle ?? currentThread?.slug ?? '新对话';

        if (ev.error) {
          const msg = ev.error.replace(/^Error:\s*/, '');
          setThreadAcpError(threadId, msg);
          setProjects((prev) =>
            prev.map((p) =>
              p.id === threadId && p.projectState === 'running'
                ? { ...p, projectState: 'ready' as const }
                : p,
            ),
          );
          const lastEventEpoch = turnErrorEventEpochByThreadRef.current.get(threadId) ?? 0;
          if (lastEventEpoch < turnStartedAt) {
            void ipc
              .classifyTurnErrorPreview(msg, null, false)
              .then((classified) => {
                if ((turnErrorEventEpochByThreadRef.current.get(threadId) ?? 0) >= turnStartedAt)
                  return;
                setTurnErrorByThread((prev) => ({
                  ...prev,
                  [threadId]: { engine: targetEngine, error: classified },
                }));
              })
              .catch(() => {});
          }
          notify(msg, 'amber');
          if (
            extSettingsRef.current.desktopNotificationsEnabled &&
            typeof document !== 'undefined' &&
            !document.hasFocus()
          ) {
            setUnfocusedCompletedCount((c) => c + 1);
            void ipc
              .trayNotifyThreadEvent(
                threadId,
                `执行遇到错误 · ${currentThread?.slug || autoTitle}`,
                summarizeNotificationText(msg, {
                  maxChars: 64,
                  fallback: '执行遇到错误，点击查看详情',
                }),
                null,
                true,
              )
              .catch(() => {});
          }
        } else if (ev.assistantItem) {
          setThreadAcpError(threadId, null);
          const liveSnapBeforeSettle = getThreadStream(threadId);
          const capturedToolCalls = liveSnapBeforeSettle?.toolLog?.length
            ? traceLogToToolCalls(liveSnapBeforeSettle.toolLog, null)
            : undefined;
          const capturedThought = consumeLastThreadThought(threadId);
          const settledItem: StreamItem =
            ev.assistantItem.type === 'assistant'
              ? {
                  ...ev.assistantItem,
                  text: sanitizeAssistantDisplayText(ev.assistantItem.text),
                  ...(capturedThought
                    ? {
                        thought: ev.assistantItem.thought || capturedThought.thought,
                        thoughtSec:
                          ev.assistantItem.thoughtSec ?? capturedThought.thoughtSec,
                      }
                    : {}),
                  ...(capturedToolCalls?.length && !ev.assistantItem.toolCalls?.length
                    ? { toolCalls: capturedToolCalls }
                    : {}),
                }
              : ev.assistantItem;

          const isCancelMarkerText =
            settledItem.type === 'assistant' &&
            (settledItem.text.trim() === '(已取消当前生成)' ||
              settledItem.text.trim() === '(已停止当前生成)');
          const hasRealReplyText =
            settledItem.type === 'assistant' &&
            settledItem.text.trim().length > 0 &&
            !isCancelMarkerText;
          const isCancelledReply = Boolean(ev.cancelled) || isCancelMarkerText;
          const targetRepoForVis = reposRef.current.find((r) => r.id === repoId);
          const isEmptyGhostAssistant =
            settledItem.type === 'assistant' &&
            !hasVisibleAssistantContent(settledItem, {
              artifacts: currentThread?.artifacts,
              globalAgents: globalAgentsRef.current,
              repoFirewall: Boolean(targetRepoForVis?.firewall),
            });
          const shouldSkipSettledItem =
            isEmptyGhostAssistant || (isCancelledReply && !hasRealReplyText);

          if (!shouldSkipSettledItem) {
            markRecentStreamIds(settledItem.id);
          }

          setProjects((prev) =>
            prev.map((p) => {
              if (p.id !== threadId) return p;
              return {
                ...p,
                ...(p.projectState === 'running' ? { projectState: 'ready' as const } : {}),
                ...(p.threadSource === 'subagent' &&
                p.delegatedStatus === 'failed' &&
                !isCancelledReply
                  ? { delegatedStatus: 'done' as const }
                  : {}),
                acpSessionId: !meta?.isCrossTargetMention
                  ? ev.acpSessionId ?? p.acpSessionId
                  : p.acpSessionId,
                acpEngine:
                  !meta?.isCrossTargetMention && (ev.acpSessionId || !isCancelledReply)
                    ? targetEngine
                    : p.acpEngine,
                stream: shouldSkipSettledItem
                  ? p.stream
                  : dedupeAppendStreamItem(p.stream, settledItem),
              };
            }),
          );

          if (boundBot && !shouldSkipSettledItem && settledItem.type === 'assistant') {
            const reqHostId = activeHostIdRef.current;
            const summaryLine = summarizeNotificationText(settledItem.text, {
              maxChars: 100,
              fallback: '',
            });
            const hhmm = nowTimeStr();
            void ipc
              .upsertSharedBot({
                id: boundBot.id,
                name: boundBot.name,
                handle: boundBot.handle,
                description: boundBot.description,
                hostNodeId: boundBot.hostNodeId,
                hostNodeName: boundBot.hostNodeName,
                engine: boundBot.engine,
                modelId: boundBot.modelId,
                effort: boundBot.effort,
                scheduleCron: boundBot.scheduleCron,
                status: boundBot.status === 'running' ? 'online' : boundBot.status,
                scopeSummary: boundBot.scopeSummary,
                threadId: boundBot.threadId ?? threadId,
                lastRunAt: `刚刚 ${hhmm}`,
                lastSummary: summaryLine || boundBot.lastSummary,
              })
              .then((updated) => {
                patchSharedBots(reqHostId, (prev) =>
                  prev.map((b) => (b.id === updated.id ? updated : b)),
                );
              })
              .catch(() => {});
          }

          const isPrimaryBotHome = Boolean(boundBot && boundBot.threadId === threadId);
          const eligibleForTitleSummary =
            !shouldSkipSettledItem &&
            !meta?.hadAssistantBefore &&
            Boolean(meta?.text || meta?.attachments?.length) &&
            !isPrimaryBotHome &&
            !summarizingTitleThreadsRef.current.has(threadId) &&
            currentThread?.titleSource !== 'user' &&
            currentThread?.titleSource !== 'ai_summary';

          if (eligibleForTitleSummary && meta) {
            summarizingTitleThreadsRef.current.add(threadId);
            const replySnippet =
              settledItem.type === 'assistant' ? settledItem.text : '';
            void ipc
              .summarizeThreadTitle({
                threadId,
                engine: targetEngine,
                customAgentId: meta.customAgentId ?? null,
                cwd: effectiveCwd,
                userMessage: meta.text,
                assistantReply: replySnippet,
                attachmentNames: meta.attachments.map((a) => a.name).filter(Boolean),
              })
              .then((res) => {
                if (res.updated && res.title) {
                  setProjects((prev) =>
                    prev.map((p) =>
                      p.id === threadId && p.titleSource !== 'user'
                        ? { ...p, slug: res.title, titleSource: res.titleSource }
                        : p,
                    ),
                  );
                }
              })
              .catch(() => {})
              .finally(() => {
                summarizingTitleThreadsRef.current.delete(threadId);
              });
          }

          if (effectiveCwd) {
            void ipc
              .gitDiffSummary(effectiveCwd)
              .then((diff) => {
                setProjects((prev) =>
                  prev.map((p) => (p.id === threadId ? { ...p, files: diff.files } : p)),
                );
              })
              .catch(() => {});

            if (repoId !== GLOBAL_SPACE_ID) {
              void ipc
                .checkpointList(effectiveCwd, threadId)
                .then((ckpts) => {
                  setCheckpointsByThread((prev) => ({ ...prev, [threadId]: ckpts }));
                })
                .catch(() => {});
            }
          }

          if (
            !shouldSkipSettledItem &&
            (activeProjIdRef.current !== threadId ||
              mainViewRef.current !== 'chat' ||
              (typeof document !== 'undefined' && !document.hasFocus()))
          ) {
            setSeenSessions((prev) =>
              prev[threadId] === false ? prev : { ...prev, [threadId]: false },
            );
          }

          if (
            !shouldSkipSettledItem &&
            extSettingsRef.current.desktopNotificationsEnabled &&
            typeof document !== 'undefined' &&
            !document.hasFocus()
          ) {
            setUnfocusedCompletedCount((c) => c + 1);
            const bodyPreview =
              settledItem.type === 'assistant'
                ? summarizeNotificationText(settledItem.text, {
                    maxChars: 56,
                    fallback: '回复已完成，点击回到 Keel 查看',
                  })
                : '任务已更新，点击查看详情';
            void ipc
              .trayNotifyThreadEvent(
                threadId,
                `回复已完成 · ${currentThread?.slug || autoTitle}`,
                bodyPreview,
                null,
                true,
              )
              .catch(() => {});
          }
        } else {
          // Empty/cancelled completion (no error & no assistant payload): ensure any running
          // projectState (such as a cancelled subagent rerun) converges back to ready.
          setProjects((prev) => {
            let changed = false;
            const next = prev.map((p) => {
              if (p.id !== threadId || p.projectState !== 'running') return p;
              changed = true;
              return { ...p, projectState: 'ready' as const };
            });
            return changed ? next : prev;
          });
        }

        clearThreadStream(threadId);
        setThreadBusy(threadId, false);
        setNativeSwarmPendingByThread((prev) => {
          if (!prev[threadId]) return prev;
          const next = { ...prev };
          delete next[threadId];
          return next;
        });
        setNativeSwarmRefreshNonce((n) => n + 1);
        setMidTurnSwitchByThread((prev) => {
          if (!prev[threadId]) return prev;
          const next = { ...prev };
          delete next[threadId];
          return next;
        });
        if (activeProjIdRef.current === threadId) {
          scrollFeedToBottom(false);
        }
        // M1: Execute scheduled busy-time `/compact` automatically once turn completes
        const scheduledCompact = pendingAutoCompactByThreadRef.current[threadId];
        if (scheduledCompact) {
          setPendingAutoCompactByThread((prev) => {
            if (!prev[threadId]) return prev;
            const next = { ...prev };
            delete next[threadId];
            return next;
          });
          setTimeout(() => {
            if (disposed) return;
            void handleCompactContextRef.current(scheduledCompact.focus, threadId);
          }, 80);
        }
      });

      const u44 = await subscribeEvent<BotTodoUpdatedEvent>('todo:updated', (ev) => {
        if (disposed || !ev?.todo) return;
        setBotTodos((prev) => upsertScopedBotTodo(prev, ev.todo));
        const curSel = selectedTodoRefRef.current;
        const matchesSelected = Boolean(
          curSel &&
            (curSel === ev.todo.id || curSel.replace(/^#/, '') === String(ev.todo.seq)),
        );
        if (matchesSelected) {
          setTodoDetailNonce((n) => n + 1);
        }
      });

      const u45 = await subscribeEvent<BotTodoDeletedEvent>('todo:deleted', (ev) => {
        if (disposed || !ev?.todoId) return;
        const curSel = selectedTodoRefRef.current;
        const matchesSelected = Boolean(
          curSel && (curSel === ev.todoId || curSel.replace(/^#/, '') === String(ev.seq)),
        );
        if (matchesSelected) {
          setSelectedTodoRef(null);
        }
        setBotTodos((prev) =>
          prev.some((t) => t.id === ev.todoId) ? prev.filter((t) => t.id !== ev.todoId) : prev,
        );
      });

      unlisteners.push(
        u1, u2, u2b, u3, u4, u5, u6, u7, u8, u10, u11, u12, u13, u14, u15, u16, u17, u18, u19, u19b, u20,
        u21, u21b, u22, u24, u25, u26, u27, u28, u29, u29b, u30, u31, u32, u33, u34, u36, u37, u38,
        u40, u41, u42, u43, u44, u45,
      );
      if (disposed) {
        unlisteners.forEach((fn) => fn());
      }
    };

    void register();
    return () => {
      disposed = true;
      if (fsChangeTimerRef.current !== null) {
        window.clearTimeout(fsChangeTimerRef.current);
        fsChangeTimerRef.current = null;
      }
      unlisteners.forEach((fn) => fn());
    };
  }, [markRecentStreamIds, scrollFeedToBottom]);

  const swarmInstalled = useMemo(
    () => extensions.some((p) => p.id === 'swarm-orchestrator' && p.installed),
    [extensions],
  );
  const registeredBotHandleSig = buildRegisteredBotHandleSignature(sharedBots);
  const registeredBotHandleKeys = useMemo(
    () => parseRegisteredBotHandleSignature(registeredBotHandleSig),
    [registeredBotHandleSig],
  );
  const topLevelProjects = useMemo(
    () => projects.filter((p) => isVisibleThread(p, registeredBotHandleKeys)),
    [projects, registeredBotHandleKeys],
  );
  const globalChats = useMemo(
    () => topLevelProjects.filter((p) => p.repo === GLOBAL_SPACE_ID),
    [topLevelProjects],
  );
  const repoProjects = useMemo(
    () => topLevelProjects.filter((p) => p.repo === activeRepo),
    [topLevelProjects, activeRepo],
  );
  const fallbackDraft = useMemo(() => createEmptyDraftThread(activeRepo, 'draft-welcome'), [activeRepo]);
  const proj = useMemo(
    () =>
      projects.find((p) => p.id === activeProjId) ??
      repoProjects[0] ??
      topLevelProjects[0] ??
      projects[0] ??
      fallbackDraft,
    [repoProjects, topLevelProjects, projects, activeProjId, fallbackDraft],
  );
  const activeResolvedProjIdRef = useRef<string>(proj.id);
  activeResolvedProjIdRef.current = proj.id;
  const composerAttachments = useComposerDraftAttachments(proj.id);
  const activeMention = useComposerDraftMention(proj.id);
  const setActiveMention = useCallback((next: string | null) => {
    setComposerDraftMention(activeResolvedProjIdRef.current, next);
  }, []);
  const handleRemoveComposerAttachment = useCallback((attId: string) => {
    const tid = activeResolvedProjIdRef.current;
    const { removedImageIndex } = removeComposerDraftAttachment(tid, attId);
    if (removedImageIndex !== null) {
      if (composerRef.current) {
        composerRef.current.removeImagePlaceholder(removedImageIndex);
      } else {
        const prevText = getComposerDraftText(tid);
        const { nextText, removedCount } = removeImagePlaceholderFromText(
          prevText,
          removedImageIndex,
        );
        if (removedCount > 0) {
          setComposerDraftText(tid, nextText);
        }
      }
    }
  }, []);
  const childStatsByParent = useMemo(() => {
    const map: Record<string, { total: number; active: number; waiting: number }> = {};
    for (const p of projects) {
      if (p.threadSource !== 'subagent' || !p.parentThreadId) continue;
      const cur = map[p.parentThreadId] ?? { total: 0, active: 0, waiting: 0 };
      cur.total += 1;
      if (p.delegatedStatus === 'running' || p.delegatedStatus === 'waiting_reply') {
        cur.active += 1;
      }
      if (p.delegatedStatus === 'waiting_reply') {
        cur.waiting += 1;
      }
      map[p.parentThreadId] = cur;
    }
    return map;
  }, [projects]);
  const activeChildThreads = useMemo(
    () => projects.filter((p) => p.parentThreadId === proj.id),
    [projects, proj.id],
  );
  const parentThreadOfActive = useMemo(
    () => (proj.parentThreadId ? projects.find((p) => p.id === proj.parentThreadId) ?? null : null),
    [projects, proj.parentThreadId],
  );
  const activeQuiescence = useMemo(() => {
    const activeChildren = activeChildThreads.filter(
      (c) => c.delegatedStatus === 'running' || c.delegatedStatus === 'waiting_reply',
    );
    if (activeChildren.length > 0) {
      return {
        pendingCount: activeChildren.length,
        pendingSlugs: activeChildren.map((c) => c.slug.replace(/^@/, '')),
      };
    }
    const evQ = quiescenceByThread[proj.id];
    if (evQ && evQ.pendingCount > 0) {
      return evQ;
    }
    return { pendingCount: 0, pendingSlugs: [] as string[] };
  }, [activeChildThreads, quiescenceByThread, proj.id]);
  const isEphemeralDraft = !projects.some((p) => p.id === proj.id);
  const selectedWorker: WorkerNode | undefined = useMemo(
    () => proj.workers.find((w) => w.id === proj.selectedWorkerId) ?? proj.workers[0],
    [proj],
  );
  const activeRepoObj = useMemo(() => repos.find((r) => r.id === proj.repo), [repos, proj.repo]);
  const engineById = useMemo(() => new Map(engines.map((e) => [e.id, e])), [engines]);
  const readyAcpCount = useMemo(
    () =>
      engines.filter((e) => e.enabled && e.supportsAcp).length +
      (settings.customAcpAgents ?? []).filter((a) => a.enabled).length,
    [engines, settings.customAcpAgents],
  );
  const activeCustomAgent = useMemo(
    () =>
      activeCustomAgentId
        ? (settings.customAcpAgents ?? []).find((a) => a.id === activeCustomAgentId && a.enabled)
        : undefined,
    [activeCustomAgentId, settings.customAcpAgents],
  );
  const activeArtifact: LivingArtifact | undefined =
    proj.artifacts.find((a) => a.id === selectedArtId) ?? proj.artifacts[0];

  // Live session status sets for Sidebar row-tail icons & TitleBar DecisionCapsule
  const runningThreadIds = useMemo(() => {
    const ids = new Set<string>();
    activeStreamThreadIds.forEach((tid) => {
      const rootTid = tid.includes('::swarm::') ? tid.split('::swarm::')[0] : tid;
      ids.add(rootTid);
    });
    busyThreadIds.forEach((tid) => ids.add(tid));
    return ids;
  }, [activeStreamThreadIds, busyThreadIds]);

  // Unified live running Bots set (covers scheduled runs, Home Chat, extra standalone chats & delegated subthreads)
  const runningBotIds = useMemo(
    () =>
      computeRunningBotIds({
        bots: sharedBots,
        projects,
        runningThreadIds,
        childStatsByParent,
        isArchived: (id) => Boolean(threadFlags[id]?.archived),
      }),
    [projects, runningThreadIds, childStatsByParent, sharedBots, threadFlags],
  );

  const turnErrorThreadIds = useMemo(() => {
    const ids = new Set<string>();
    for (const [tid, rec] of Object.entries(turnErrorByThread)) {
      if (rec) ids.add(tid);
    }
    return ids;
  }, [turnErrorByThread]);

  const activeTodoSummary = useMemo(
    () => summarizeBotTodos(botTodos),
    [botTodos],
  );

  // Memoized primitive thread-id signatures avoid render-body array allocations and prevent
  // streaming token updates on `projects` from reallocating `pendingDecisionTodoIndex`.
  const hasAnyPendingTodoDecision = activeTodoSummary.pendingDecision > 0;
  const { eligibleTodoThreadKey, archivedTodoThreadKey, excludedTodoThreadKey } = useMemo(() => {
    if (!hasAnyPendingTodoDecision) {
      return {
        eligibleTodoThreadKey: '',
        archivedTodoThreadKey: '',
        excludedTodoThreadKey: '',
      };
    }
    let eligibleKey = '';
    let excludedKey = '';
    for (let i = 0; i < topLevelProjects.length; i += 1) {
      const p = topLevelProjects[i];
      if (threadFlags[p.id]?.archived) continue;
      if (
        isSidebarThreadFailed(p, turnErrorThreadIds) ||
        (p.threadSource === 'subagent' && isSettledDelegatedStatus(p.delegatedStatus))
      ) {
        excludedKey = excludedKey ? `${excludedKey}\0${p.id}` : p.id;
      } else {
        eligibleKey = eligibleKey ? `${eligibleKey}\0${p.id}` : p.id;
      }
    }
    let archivedKey = '';
    for (const [tid, flags] of Object.entries(threadFlags)) {
      if (flags?.archived) {
        archivedKey = archivedKey ? `${archivedKey}\0${tid}` : tid;
      }
    }
    return {
      eligibleTodoThreadKey: eligibleKey,
      archivedTodoThreadKey: archivedKey,
      excludedTodoThreadKey: excludedKey,
    };
  }, [
    hasAnyPendingTodoDecision,
    hasAnyPendingTodoDecision ? topLevelProjects : null,
    hasAnyPendingTodoDecision ? threadFlags : null,
    hasAnyPendingTodoDecision ? turnErrorThreadIds : null,
  ]);

  const pendingDecisionTodoIndex = useMemo(() => {
    if (!hasAnyPendingTodoDecision) {
      return EMPTY_PENDING_DECISION_TODO_INDEX;
    }
    return buildPendingDecisionTodoIndex(botTodos, {
      bots: sharedBots,
      eligibleThreadIds: eligibleTodoThreadKey
        ? new Set(eligibleTodoThreadKey.split('\0'))
        : new Set<string>(),
      archivedThreadIds: archivedTodoThreadKey
        ? new Set(archivedTodoThreadKey.split('\0'))
        : undefined,
      excludedThreadIds: excludedTodoThreadKey
        ? new Set(excludedTodoThreadKey.split('\0'))
        : undefined,
    });
  }, [
    hasAnyPendingTodoDecision,
    botTodos,
    sharedBots,
    eligibleTodoThreadKey,
    archivedTodoThreadKey,
    excludedTodoThreadKey,
  ]);

  const decisionSessions: DecisionCapsuleItem[] = useMemo(() => {
    const list: DecisionCapsuleItem[] = [];
    for (const p of topLevelProjects) {
      if (threadFlags[p.id]?.archived) continue;
      const perm = pendingPermissions.find((ev) => ev.threadId === p.id);
      const pendingQa = (questionSetsByThread[p.id] ?? []).find(
        (q) => q.status === 'pending' && q.surface !== 'todo_sidebar' && !q.todoId,
      );
      const unresolvedDec = p.stream.find(
        (s): s is Extract<StreamItem, { type: 'product_decision' }> =>
          s.type === 'product_decision' && !s.resolved,
      );
      const pendingTodo = pendingDecisionTodoIndex.byThreadId.get(p.id)?.[0];
      const waitingChild = projects.find(
        (c) => c.parentThreadId === p.id && c.delegatedStatus === 'waiting_reply',
      );
      const surfacedViaParentWaiting =
        p.threadSource === 'subagent' &&
        p.delegatedStatus === 'waiting_reply' &&
        Boolean(p.parentThreadId) &&
        !threadFlags[p.parentThreadId!]?.archived &&
        topLevelProjects.some((parent) => parent.id === p.parentThreadId);
      const isFailedThread = isSidebarThreadFailed(p, turnErrorThreadIds);
      const isSettledSubagent =
        p.threadSource === 'subagent' && isSettledDelegatedStatus(p.delegatedStatus);
      const hasLivePendingTodo = Boolean(pendingTodo && !isFailedThread && !isSettledSubagent);
      if (
        perm ||
        pendingQa ||
        unresolvedDec ||
        hasLivePendingTodo ||
        waitingChild ||
        (Boolean(p.pendingQuestion) && !surfacedViaParentWaiting) ||
        (isSidebarThreadWaitingReply(p) && !surfacedViaParentWaiting) ||
        (p.projectState === 'decision' &&
          !isFailedThread &&
          !isSettledSubagent &&
          !surfacedViaParentWaiting)
      ) {
        const repoName =
          p.repo === GLOBAL_SPACE_ID
            ? '自由空间'
            : repos.find((r) => r.id === p.repo)?.name ?? p.repo;
        list.push({
          id: p.id,
          slug: p.slug,
          repoName,
          title:
            perm?.title ??
            pendingQa?.title ??
            unresolvedDec?.title ??
            (hasLivePendingTodo && pendingTodo
              ? `#${pendingTodo.seq} ${pendingTodo.title}`
              : undefined) ??
            p.pendingQuestion?.question ??
            (waitingChild
              ? `@${waitingChild.slug.replace(/^@/, '')}: ${waitingChild.pendingQuestion?.question ?? '等待回复'}`
              : undefined),
        });
      }
    }
    return list;
  }, [
    topLevelProjects,
    projects,
    pendingPermissions,
    questionSetsByThread,
    pendingDecisionTodoIndex,
    threadFlags,
    repos,
    turnErrorThreadIds,
  ]);

  const decisionThreadIds = useMemo(
    () => new Set(decisionSessions.map((d) => d.id)),
    [decisionSessions],
  );

  useEffect(() => {
    savePersistedUnreadSessions(seenSessions);
  }, [seenSessions]);

  useEffect(() => {
    if (mainView !== 'chat' || (stageOpen && stageFull)) return;
    setSeenSessions((prev) => (prev[proj.id] === false ? { ...prev, [proj.id]: true } : prev));
  }, [proj.id, mainView, stageOpen, stageFull]);

  // Fetch real ACP Model & Effort options whenever active engine or thread changes
  useEffect(() => {
    if (activeCustomAgent) {
      setLoadingEngineConfig(false);
      return;
    }
    let cancelled = false;
    setLoadingEngineConfig(true);
    ipc
      .getAcpConfigOptions(leadEngine, proj.id, activeRepoObj?.path ?? null, false)
      .then((state) => {
        if (state?.engine) {
          setEngineConfigs((prev) => ({ ...prev, [state.engine]: state }));
        }
      })
      .catch(() => {
        // Engine may not be installed yet or may not expose dynamic config options
      })
      .finally(() => {
        if (!cancelled) setLoadingEngineConfig(false);
      });
    return () => {
      cancelled = true;
    };
  }, [leadEngine, proj.id, activeRepoObj?.path, activeCustomAgent]);

  const handleSelectAcpConfig = useCallback(
    async (configId: string, value: string) => {
      const targetEngine = leadEngine;
      const targetThreadId = proj.id;
      const isBusyNow = busyThreadsRef.current.has(targetThreadId);
      const prevState = engineConfigsRef.current[targetEngine];
      const prevThreadOverride = threadComposerOverridesRef.current[targetThreadId];
      const optionKind = classifyConfigOptionKind(configId, prevState?.options);
      const normalizedVal = normalizeConfigValue(value);
      const threadSeq = (configSwitchSeqByThreadRef.current[targetThreadId] ?? 0) + 1;
      configSwitchSeqByThreadRef.current[targetThreadId] = threadSeq;
      const engineSeq = (configSwitchSeqByEngineRef.current[targetEngine] ?? 0) + 1;
      configSwitchSeqByEngineRef.current[targetEngine] = engineSeq;
      const nextThreadOverride = updateSelectionForConfigChange({
        prev: prevThreadOverride,
        engine: targetEngine,
        configId,
        value,
        options: prevState?.options,
        effortByModel: prevState?.effortByModel,
      });
      applyThreadComposerOverride(targetThreadId, nextThreadOverride);
      if (isBusyNow) {
        setMidTurnSwitchByThread((prev) =>
          prev[targetThreadId] ? prev : { ...prev, [targetThreadId]: true },
        );
      }
      if (prevState) {
        setEngineConfigs((prev) => {
          const cur = prev[targetEngine];
          if (!cur) return prev;
          const isModel = cur.options.some(
            (opt) =>
              opt.id === configId &&
              (opt.category.toLowerCase() === 'model' ||
                opt.id.toLowerCase() === 'model' ||
                opt.id === '__legacy_model__'),
          );
          const isEffortOpt = (opt: (typeof cur.options)[number]) => {
            const cat = opt.category.toLowerCase();
            const id = opt.id.toLowerCase();
            return (
              cat === 'effort' ||
              cat === 'thought_level' ||
              cat === 'reasoning_effort' ||
              id === 'thought_level' ||
              id === 'reasoning_effort' ||
              id === 'effort'
            );
          };

          if (isModel) {
            const hasCachedEffort =
              cur.effortByModel != null &&
              Object.prototype.hasOwnProperty.call(cur.effortByModel, value);
            const nextEffort = hasCachedEffort ? cur.effortByModel![value] ?? null : undefined;
            const nextOptions = cur.options
              .filter((opt) => (hasCachedEffort ? !isEffortOpt(opt) : true))
              .map((opt) => (opt.id === configId ? { ...opt, currentValue: value } : opt));
            if (hasCachedEffort && nextEffort && nextEffort.options.length > 0) {
              nextOptions.push(nextEffort);
            }
            return {
              ...prev,
              [targetEngine]: {
                ...cur,
                threadId: targetThreadId,
                options: nextOptions,
                supportsEffort: nextOptions.some((o) => isEffortOpt(o) && o.options.length > 0),
                pendingForNextTurn: isBusyNow ? true : cur.pendingForNextTurn,
              },
            };
          }

          const activeModelVal = cur.options.find(
            (opt) =>
              opt.category.toLowerCase() === 'model' ||
              opt.id.toLowerCase() === 'model' ||
              opt.id === '__legacy_model__',
          )?.currentValue;
          const nextOptions = cur.options.map((opt) =>
            opt.id === configId ? { ...opt, currentValue: value } : opt,
          );
          const nextEffortByModel = cur.effortByModel ? { ...cur.effortByModel } : undefined;
          if (activeModelVal && nextEffortByModel) {
            const updatedEffort = nextOptions.find((o) => o.id === configId && isEffortOpt(o));
            if (updatedEffort) {
              nextEffortByModel[activeModelVal] = updatedEffort;
            }
          }
          return {
            ...prev,
            [targetEngine]: {
              ...cur,
              threadId: targetThreadId,
              options: nextOptions,
              effortByModel: nextEffortByModel,
              pendingForNextTurn: isBusyNow ? true : cur.pendingForNextTurn,
            },
          };
        });
      }
      try {
        const updated = await ipc.setAcpConfigOption({
          engine: targetEngine,
          threadId: targetThreadId,
          cwd: activeRepoObj?.path ?? null,
          configId,
          value,
        });
        if (updated?.engine && configSwitchSeqByEngineRef.current[targetEngine] === engineSeq) {
          setEngineConfigs((prev) => ({ ...prev, [updated.engine]: updated }));
          if (
            optionKind === 'model' &&
            updated.engine === targetEngine &&
            configSwitchSeqByThreadRef.current[targetThreadId] === threadSeq
          ) {
            const cur = threadComposerOverridesRef.current[targetThreadId];
            if (cur && cur.engine === targetEngine && cur.model === normalizedVal) {
              const resolvedEffort = extractConfigOptionValue(updated.options, 'effort');
              applyThreadComposerOverride(targetThreadId, {
                ...cur,
                effort: resolvedEffort,
                hasEffortSelection: true,
              });
            }
          }
        }
        return true;
      } catch (err) {
        if (prevState && configSwitchSeqByEngineRef.current[targetEngine] === engineSeq) {
          setEngineConfigs((prev) => ({ ...prev, [targetEngine]: prevState }));
        }
        if (configSwitchSeqByThreadRef.current[targetThreadId] === threadSeq) {
          applyThreadComposerOverride(targetThreadId, prevThreadOverride);
        }
        notify(`切换模型或思考深度失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        return false;
      }
    },
    [leadEngine, proj.id, activeRepoObj?.path, applyThreadComposerOverride],
  );

  const handleRefreshAcpConfig = useCallback(async () => {
    if (activeCustomAgent) return;
    const targetEngine = leadEngine;
    setLoadingEngineConfig(true);
    try {
      const state = await ipc.getAcpConfigOptions(
        targetEngine,
        proj.id,
        activeRepoObj?.path ?? null,
        true,
      );
      if (state?.engine) {
        setEngineConfigs((prev) => ({ ...prev, [state.engine]: state }));
      }
    } catch (err) {
      notify(`刷新模型列表失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setLoadingEngineConfig(false);
    }
  }, [activeCustomAgent, leadEngine, proj.id, activeRepoObj?.path]);

  const updateProj = (
    updater: (p: ProjectRun) => ProjectRun,
    uiMetaPatch?: ThreadUiMetaPatch | null,
  ) => {
    const targetId = proj.id;
    setProjects((prev) => prev.map((p) => (p.id === targetId ? updater(p) : p)));
    if (
      uiMetaPatch &&
      !targetId.startsWith('draft-') &&
      Object.keys(uiMetaPatch).length > 0
    ) {
      void ipc.patchThreadUiMeta(targetId, uiMetaPatch).catch(() => {});
    }
  };

  const openRightTab = useCallback((tab: StageTab) => {
    if (!isValidStageTab(tab)) return;
    const activeTid = activeResolvedProjIdRef.current;
    if (tab === 'todo') {
      dismissedGlobalTodoCountRef.current = null;
      dismissedGlobalPendingDecisionCountRef.current = null;
    } else if (tab === 'subthread') {
      dismissedSubthreadCountByThreadRef.current.delete(activeTid);
    }
    setMainView('chat');
    setStageOpen(true);
    setOpenStageTabs((prev) => (prev.includes(tab) ? prev : [...prev, tab]));
    setStageTab(tab);
    setLauncherOpen(false);
  }, []);

  const openArtifact = (id: string) => {
    setSelectedArtId(id);
    openRightTab('artifact');
  };

  const closeRightTabMetaRef = useRef({
    botTodoCount: 0,
    pendingDecision: 0,
    projId: '',
    activeChildCount: 0,
  });
  closeRightTabMetaRef.current = {
    botTodoCount: botTodos.length,
    pendingDecision: activeTodoSummary.pendingDecision,
    projId: proj.id,
    activeChildCount: activeChildThreads.length,
  };

  const closeRightTab = useCallback((tab: StageTab) => {
    const meta = closeRightTabMetaRef.current;
    if (tab === 'todo') {
      dismissedGlobalTodoCountRef.current = meta.botTodoCount;
      dismissedGlobalPendingDecisionCountRef.current = meta.pendingDecision;
    } else if (tab === 'subthread') {
      dismissedSubthreadCountByThreadRef.current.set(meta.projId, meta.activeChildCount);
    }
    const prev = openStageTabsRef.current;
    if (!prev.includes(tab)) return;
    const next = prev.filter((t) => t !== tab);
    openStageTabsRef.current = next;
    setOpenStageTabs(next);
    if (next.length === 0) {
      setStageFull(false);
      setStageOpen(false);
      return;
    }
    if (stageTabRef.current === tab) {
      const nextTab = next[next.length - 1];
      stageTabRef.current = nextTab;
      setStageTab(nextTab);
    }
  }, []);

  const syncNavHistoryMeta = useCallback(() => {
    const h = navHistoryRef.current;
    const canBack = h.index > 0;
    const canForward = h.index >= 0 && h.index < h.ids.length - 1;
    setNavHistoryMeta((prev) =>
      prev.canBack === canBack && prev.canForward === canForward
        ? prev
        : { canBack, canForward },
    );
  }, []);

  const recordThreadHistoryVisit = useCallback(
    (threadId: string) => {
      if (!threadId || navigatingHistoryRef.current) return;
      const h = navHistoryRef.current;
      if (h.index >= 0 && h.ids[h.index] === threadId) {
        syncNavHistoryMeta();
        return;
      }
      const nextIds = h.index >= 0 ? h.ids.slice(0, h.index + 1) : [];
      nextIds.push(threadId);
      const trimmed = nextIds.length > 60 ? nextIds.slice(nextIds.length - 60) : nextIds;
      navHistoryRef.current = { ids: trimmed, index: trimmed.length - 1 };
      syncNavHistoryMeta();
    },
    [syncNavHistoryMeta],
  );

  useEffect(() => {
    if (proj.id && navHistoryRef.current.ids.length === 0) {
      navHistoryRef.current = { ids: [proj.id], index: 0 };
      syncNavHistoryMeta();
    }
  }, [proj.id, syncNavHistoryMeta]);

  const switchProject = (targetId: string, targetRepo?: string) => {
    const targetProj = projectsRef.current.find((p) => p.id === targetId);
    const protectedBotThreadIds = new Set(
      sharedBotsRef.current.map((b) => b.threadId).filter((id): id is string => Boolean(id)),
    );
    const emptyToDrop = projectsRef.current.filter(
      (p) =>
        p.threadSource !== 'subagent' &&
        !protectedBotThreadIds.has(p.id) &&
        !p.id.includes('::swarm::') &&
        !p.id.startsWith('side:') &&
        isConfirmedEmptyThread(
          p,
          streamPageMetaByThreadRef.current[p.id],
          sessionCreatedEmptyThreadIdsRef.current,
        ) &&
        p.id !== targetId,
    );
    emptyToDrop.forEach((e) => {
      sessionCreatedEmptyThreadIdsRef.current.delete(e.id);
      void ipc.deleteThread(e.id).catch(() => {});
    });
    if (emptyToDrop.length > 0) {
      const dropIds = new Set(emptyToDrop.map((e) => e.id));
      setProjects((prev) => prev.filter((p) => !dropIds.has(p.id)));
    }
    if (targetProj) {
      const boundBot = findThreadBoundBot(targetProj, sharedBotsRef.current, {
        excludeSubagent: true,
      });
      const savedOverride = threadComposerOverridesRef.current[targetProj.id];
      if (boundBot) {
        setActiveCustomAgentId(null);
        setLeadEngine(
          resolveBotChatInitialEngine({
            thread: targetProj,
            boundBot,
            selection: savedOverride,
            fallbackEngine: boundBot.engine,
          }),
        );
      } else if (targetProj.threadSource === 'subagent') {
        const subEngine =
          savedOverride?.engine ?? targetProj.acpEngine ?? targetProj.delegatedEngine;
        if (subEngine) {
          setActiveCustomAgentId(null);
          setLeadEngine(subEngine);
        }
      } else if (savedOverride?.engine) {
        setActiveCustomAgentId(null);
        setLeadEngine(savedOverride.engine);
      }
    }
    recordThreadHistoryVisit(targetId);
    setMainView('chat');
    setMobileSideOpen(false);
    setStageFull(false);
    setRecentStreamIds(new Set());
    const resolvedRepo = targetRepo ?? targetProj?.repo;
    if (resolvedRepo) {
      setActiveRepo(resolvedRepo);
      const isTargetBotOwned = Boolean(
        targetProj &&
          isBotOwnedThread(targetProj, registeredBotHandleKeys, protectedBotThreadIds),
      );
      if (resolvedRepo !== GLOBAL_SPACE_ID && !isTargetBotOwned) {
        setExpandedRepos((prev) => ({ ...prev, [resolvedRepo]: true }));
      }
    }
    setActiveProjId(targetId);
    setSelectedArtId(null);
    setSelectedChildThreadId(null);
    setMentionMenuOpen(false);
    setAgentMenuOpen(false);
  };

  const navigateHistoryStep = (direction: 'back' | 'forward', fallbackAdjacent = false) => {
    const h = navHistoryRef.current;
    const step = direction === 'back' ? -1 : 1;
    let cursor = h.index + step;
    while (cursor >= 0 && cursor < h.ids.length) {
      const candidateId = h.ids[cursor];
      const candidate = projectsRef.current.find((p) => p.id === candidateId);
      if (candidate && candidate.id !== activeProjIdRef.current) {
        navHistoryRef.current = { ids: h.ids, index: cursor };
        syncNavHistoryMeta();
        navigatingHistoryRef.current = true;
        try {
          switchProject(candidate.id, candidate.repo);
        } finally {
          navigatingHistoryRef.current = false;
        }
        return;
      }
      cursor += step;
    }
    if (!fallbackAdjacent) return;
    const visibleList = topLevelProjects.filter((p) => !threadFlags[p.id]?.archived);
    if (visibleList.length > 1) {
      const curIdx = visibleList.findIndex((p) => p.id === proj.id);
      const nextIdx =
        curIdx >= 0 ? (curIdx + step + visibleList.length) % visibleList.length : 0;
      const target = visibleList[nextIdx];
      if (target) switchProject(target.id, target.repo);
    }
  };

  const handleJumpDecision = (sessionId: string) => {
    const target = projects.find((p) => p.id === sessionId);
    const pendingTodo = pendingDecisionTodoIndex.byThreadId.get(sessionId)?.[0];
    const hasBlockingPerm = pendingPermissions.some((ev) => ev.threadId === sessionId);
    const hasBlockingQa = (questionSetsByThread[sessionId] ?? []).some(
      (q) => q.status === 'pending' && q.surface !== 'todo_sidebar' && !q.todoId,
    );
    const hasUnresolvedDec = Boolean(
      target?.stream.some((s) => s.type === 'product_decision' && !s.resolved),
    );
    const shouldOpenPendingTodo = Boolean(
      pendingTodo && !hasBlockingPerm && !hasBlockingQa && !hasUnresolvedDec,
    );
    if (target) {
      if (shouldOpenPendingTodo) {
        setRightStageThreadMemoryActiveTab(target.id, 'todo');
      }
      switchProject(target.id, target.repo);
    }
    if (shouldOpenPendingTodo && pendingTodo) {
      setSelectedTodoRef(String(pendingTodo.seq));
      openRightTab('todo');
    }
  };

  const startNewChat = (repoOverride?: string) => {
    const targetRepo = repoOverride ?? activeRepo;
    setMainView('chat');
    setMobileSideOpen(false);
    setStageFull(false);
    setStageOpen(false);
    setSelectedChildThreadId(null);
    setRecentStreamIds(new Set());

    const isBotOwnedThread = (p: ProjectRun): boolean =>
      p.threadSource === 'bot' ||
      p.id.startsWith('bot-chat-') ||
      p.id.startsWith('bot-thread-') ||
      sharedBotsRef.current.some((b) => b.threadId === p.id);

    const existingEmpty = projects.find(
      (p) =>
        p.threadSource !== 'subagent' &&
        !isBotOwnedThread(p) &&
        !p.id.includes('::swarm::') &&
        !p.id.startsWith('side:') &&
        p.repo === targetRepo &&
        isConfirmedEmptyThread(
          p,
          streamPageMetaByThreadRef.current[p.id],
          sessionCreatedEmptyThreadIdsRef.current,
        ),
    );
    if (existingEmpty) {
      setActiveRepo(targetRepo);
      setActiveProjId(existingEmpty.id);
      setTimeout(() => composerRef.current?.focus(), 40);
      return;
    }

    const id = `chat-${Date.now()}`;
    const fresh: ProjectRun = {
      id,
      slug: '新对话',
      repo: targetRepo,
      projectState: 'chat',
      ambient: 'emerald',
      selectedWorkerId: '',
      activeFileIdx: 0,
      prNumber: null,
      testsLabel: '—',
      testsLog: '',
      artifacts: [],
      workers: [],
      ptyMounted: {},
      ptyLogs: {},
      files: [],
      notes: [],
      stream: [],
    };
    sessionCreatedEmptyThreadIdsRef.current.add(id);
    setProjects((prev) => [
      fresh,
      ...prev.filter(
        (p) =>
          !(
            p.threadSource !== 'subagent' &&
            !isBotOwnedThread(p) &&
            !p.id.includes('::swarm::') &&
            !p.id.startsWith('side:') &&
            isConfirmedEmptyThread(
              p,
              streamPageMetaByThreadRef.current[p.id],
              sessionCreatedEmptyThreadIdsRef.current,
            ) &&
            !hasComposerDraft(p.id)
          ),
      ),
    ]);
    setActiveRepo(targetRepo);
    if (targetRepo !== GLOBAL_SPACE_ID) {
      setExpandedRepos((prev) => ({ ...prev, [targetRepo]: true }));
    }
    setActiveProjId(id);
    setMentionMenuOpen(false);
    setAgentMenuOpen(false);
    void ipc.createThread({ id, slug: '新对话', repo: targetRepo }).catch(() => {});
    setTimeout(() => composerRef.current?.focus(), 40);
  };

  const openSettingsView = useCallback((tab?: SettingsTab, targetEngine?: EngineId | null) => {
    if (!targetEngine) {
      if (tab === 'bots' || tab === 'bot') {
        setSettingsTargetEngine(null);
        setMainView('bots');
        return;
      }
      if (
        tab === 'mesh' ||
        tab === 'mobile' ||
        tab === 'remote' ||
        tab === 'remote-security' ||
        tab === 'storage'
      ) {
        setSettingsTargetEngine(null);
        setMainView('mesh');
        return;
      }
    }
    if (targetEngine !== undefined) {
      setSettingsTargetEngine(targetEngine);
    } else if (tab && tab !== 'providers' && tab !== 'engines') {
      setSettingsTargetEngine(null);
    }
    if (targetEngine) {
      setSettingsTab('engines');
    } else if (tab) {
      setSettingsTab(tab);
    }
    setMainView('settings');
  }, []);

  // Load initial local-first Account snapshot on startup
  useEffect(() => {
    let cancelled = false;
    void ipc
      .accountGetState()
      .then((snap) => {
        if (!cancelled) setAccountState(snap);
      })
      .catch(() => {
        // Keep Local-First experience uninterrupted if account subsystem is unavailable
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const handleOpenAccountEntry = useCallback(() => {
    if (accountStateRef.current?.authenticated) {
      openSettingsView('account');
    } else {
      setAccountModalOpen(true);
    }
  }, [openSettingsView]);

  const handleStartGoogleLogin = useCallback(
    async (serverUrlOverride?: string) => {
      const current = accountStateRef.current;
      if (
        !serverUrlOverride &&
        current?.serverReachable &&
        current.serverProviders &&
        !current.serverProviders.googleEnabled
      ) {
        setAccountModalOpen(true);
        notify('当前账号服务器未配置 Google OAuth，可使用邮箱或本地开发登录', 'amber');
        return;
      }
      setAccountBusy(true);
      try {
        const res = await ipc.accountStartGoogleLogin(serverUrlOverride ?? null);
        setAccountState((prev) =>
          prev
            ? { ...prev, oauthPending: res.pending, oauthAuthUrl: res.authUrl, lastError: null }
            : {
                serverUrl: serverUrlOverride || 'http://127.0.0.1:8791',
                serverReachable: true,
                authenticated: false,
                offlineCached: false,
                oauthPending: res.pending,
                oauthAuthUrl: res.authUrl,
                serverProviders: null,
                user: null,
                currentSessionId: null,
                linkedProviders: [],
                sessions: [],
                meshDevices: [],
                recoveryVaultMeta: null,
                lastSyncedAt: null,
                lastError: null,
              },
        );
        notify('已在浏览器中打开 Google 授权页面，请完成登录', 'emerald');
      } catch (err) {
        const msg = String(err).replace(/^Error:\s*/, '');
        notify(`发起 Google 登录失败：${msg}`, 'amber');
        setAccountModalOpen(true);
      } finally {
        setAccountBusy(false);
      }
    },
    [notify],
  );

  const handleCancelGoogleLogin = useCallback(async () => {
    setAccountBusy(true);
    try {
      const next = await ipc.accountCancelGoogleLogin();
      setAccountState(next);
      notify('已取消等待 Google 授权', 'amber');
    } catch (err) {
      notify(`取消授权失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setAccountBusy(false);
    }
  }, [notify]);

  const handleSyncAccountMeshDevices = useCallback(async () => {
    setAccountBusy(true);
    try {
      const next = await ipc.accountSyncMeshDevices();
      setAccountState(next);
      notify('已将本机 Mesh 设备同步到账号', 'emerald');
    } catch (err) {
      notify(`同步设备失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setAccountBusy(false);
    }
  }, [notify]);

  const handleAccountLogout = useCallback(async () => {
    setAccountBusy(true);
    try {
      const next = await ipc.accountLogout();
      setAccountState(next);
      notify('已退出 Keel 账号，当前以本地模式运行', 'emerald');
    } catch (err) {
      notify(`退出登录失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setAccountBusy(false);
    }
  }, [notify]);

  // Global keyboard shortcuts moved below handlers so cancel/search/tabs are all in scope
  const cancelShortcutRef = useRef<() => void>(() => {});
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      const lower = e.key.toLowerCase();
      if (mod && !e.shiftKey && lower === 'k') {
        e.preventDefault();
        setCmdOpen((v) => !v);
        setCmdQuery('');
        setCmdIdx(0);
      } else if (mod && e.shiftKey && lower === 'f') {
        e.preventDefault();
        setGlobalSearchOpen((v) => !v);
      } else if (mod && e.shiftKey && lower === 'd') {
        e.preventDefault();
        setMainView('chat');
        openRightTab('review');
      } else if (mod && e.shiftKey && lower === 'e') {
        e.preventDefault();
        setMainView('chat');
        openRightTab('file');
        setFilesSubModeRequest({ mode: 'tree', nonce: Date.now() });
      } else if (mod && e.shiftKey && lower === 'g') {
        e.preventDefault();
        setMainView('chat');
        openRightTab('file');
        setFilesSubModeRequest({ mode: 'search', nonce: Date.now() });
      } else if (mod && e.shiftKey && lower === 'n') {
        e.preventDefault();
        startNewChat(activeRepo);
      } else if (mod && !e.shiftKey && lower === 'n') {
        e.preventDefault();
        startNewChat(GLOBAL_SPACE_ID);
      } else if (mod && !e.shiftKey && lower === 'b') {
        e.preventDefault();
        setSideCollapsed((v) => !v);
      } else if (mod && !e.shiftKey && lower === 'j') {
        e.preventDefault();
        setMainView('chat');
        if (stageOpen && stageTab === 'pty') {
          setStageOpen(false);
        } else {
          openRightTab('pty');
        }
      } else if (mod && e.key === '/') {
        e.preventDefault();
        setShortcutsOpen((v) => !v);
      } else if (mod && (e.key === '[' || e.key === ']')) {
        e.preventDefault();
        navigateHistoryStep(e.key === '[' ? 'back' : 'forward', true);
      } else if (mod && e.key === '.') {
        e.preventDefault();
        cancelShortcutRef.current();
      } else if (mod && e.key === ',') {
        e.preventDefault();
        setMainView((cur) => (cur === 'settings' ? 'chat' : 'settings'));
      } else if (e.key === 'Escape' && !e.isComposing && e.keyCode !== 229) {
        setPopover(null);
        setLauncherOpen(false);
        setCmdOpen(false);
        setGlobalSearchOpen(false);
        setShortcutsOpen(false);
        setTriageInboxOpen(false);
        setGitPopoverOpen(false);
        setRestoreCheckpointTarget(null);
        setRepoModalOpen(false);
        setCreateAgentOpen(false);
        setDelegateModalOpen(false);
        setHandoffModalOpen(false);
        setMobileSideOpen(false);
        setMentionMenuOpen(false);
        setAgentMenuOpen(false);
        setProjMenu(null);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [activeRepo, proj.id, projects, stageOpen, stageTab, threadFlags, topLevelProjects]);

  const handleAddWorkspaceRepo = async (rawPath: string) => {
    const cleaned = rawPath.trim().replace(/\/+$/, '');
    if (!cleaned) return;
    const name = cleaned.split('/').pop() || cleaned;
    const id = name.toLowerCase().replace(/[^a-z0-9-_]+/g, '-');
    const existing = repos.find((r) => r.id === id || r.path === cleaned);
    if (existing) {
      setRepoModalOpen(false);
      const first = projects.find((p) => p.repo === existing.id);
      if (first) switchProject(first.id, existing.id);
      else startNewChat(existing.id);
      notify(`已切换到项目 ${existing.name}`, 'emerald');
      return;
    }
    try {
      const added = await ipc.addRepo(name, cleaned);
      setRepos((prev) => [...prev, added]);
      setExpandedRepos((prev) => ({ ...prev, [added.id]: true }));
      setRepoModalOpen(false);
      startNewChat(added.id);
      notify(`已打开项目 ${added.name}`, 'emerald');
    } catch {
      notify('打开项目失败', 'amber');
    }
  };

  const handleToggleFirewall = async (repoId: string) => {
    const r = repos.find((x) => x.id === repoId);
    if (!r) return;
    const nextFw = !r.firewall;
    setRepos((prev) => prev.map((x) => (x.id === repoId ? { ...x, firewall: nextFw } : x)));
    try {
      const updated = await ipc.setRepoFirewall(repoId, nextFw);
      setRepos((prev) => prev.map((x) => (x.id === repoId ? updated : x)));
      notify(nextFw ? `${r.name} 的内容不会再被带出` : `${r.name} 已解除隔离`, 'emerald');
    } catch {
      setRepos((prev) => prev.map((x) => (x.id === repoId ? { ...x, firewall: r.firewall } : x)));
      notify('更新记忆隔离失败', 'amber');
    }
  };

  const handleRemoveRepo = async (repoId: string) => {
    const r = repos.find((x) => x.id === repoId);
    if (!r) return;
    setProjMenu(null);
    setConfirmState({
      title: `移除项目「${r.name}」？`,
      description: '仅从 Keel 侧栏列表中移除，不会删除或修改你本地磁盘上的代码文件。',
      confirmLabel: '确认移除',
      onConfirm: async () => {
        try {
          await ipc.removeRepo(repoId);
          const nextRepos = repos.filter((x) => x.id !== repoId);
          setRepos(nextRepos);
          if (activeRepo === repoId) {
            const nextRepoId = nextRepos[0]?.id ?? GLOBAL_SPACE_ID;
            setActiveRepo(nextRepoId);
            const nextThread = projects.find((p) => p.repo === nextRepoId);
            setActiveProjId(nextThread?.id ?? 'draft-welcome');
          }
          notify(`已从列表移除 ${r.name}（本地文件不受影响）`, 'emerald');
        } catch {
          notify('移除项目失败', 'amber');
        }
      },
    });
  };

  const performDeleteThread = async (threadId: string) => {
    const deletedThread = projects.find((p) => p.id === threadId) ?? null;
    const deletedHandle = deletedThread?.delegatedAgentHandle?.trim().toLowerCase() ?? null;
    const deletedBot =
      sharedBotsRef.current.find((b) => b.threadId === threadId) ??
      (deletedThread &&
      deletedHandle &&
      (deletedThread.threadSource === 'bot' ||
        deletedThread.id.startsWith('bot-chat-') ||
        deletedThread.id.startsWith('bot-thread-'))
        ? sharedBotsRef.current.find((b) => b.handle.trim().toLowerCase() === deletedHandle)
        : undefined) ??
      null;

    const reqHostId = activeHostIdRef.current;
    try {
      await ipc.deleteThread(threadId);
    } catch {
      notify('删除对话失败', 'amber');
      return;
    }
    const remaining = projects.filter((p) => p.id !== threadId);
    setProjects(remaining);
    void ipc.clearThreadQueue(threadId).catch(() => {});
    setQueueSnapshotsByThread((prev) => {
      if (!prev[threadId]) return prev;
      const next = { ...prev };
      delete next[threadId];
      return next;
    });
    clearComposerDraft(threadId);
    setThreadAcpError(threadId, null);
    setMidTurnSwitchByThread((prev) => {
      if (!prev[threadId]) return prev;
      const next = { ...prev };
      delete next[threadId];
      return next;
    });
    botDefaultSyncedThreadsRef.current.delete(threadId);
    delete configSwitchSeqByThreadRef.current[threadId];
    applyThreadComposerOverride(threadId, undefined);

    if (deletedBot && deletedBot.threadId === threadId) {
      patchSharedBots(reqHostId, (prev) =>
        prev.map((b) => (b.id === deletedBot.id ? { ...b, threadId: null } : b)),
      );
      void ipc
        .upsertSharedBot({
          id: deletedBot.id,
          name: deletedBot.name,
          handle: deletedBot.handle,
          description: deletedBot.description,
          hostNodeId: deletedBot.hostNodeId,
          hostNodeName: deletedBot.hostNodeName,
          engine: deletedBot.engine,
          modelId: deletedBot.modelId,
          effort: deletedBot.effort,
          scheduleCron: deletedBot.scheduleCron,
          status: deletedBot.status,
          scopeSummary: deletedBot.scopeSummary,
          threadId: null,
          lastRunAt: deletedBot.lastRunAt,
          lastSummary: deletedBot.lastSummary,
          isSupervisor: deletedBot.isSupervisor,
        })
        .catch(() => {});
    }

    if (activeProjId === threadId) {
      const topRemaining = remaining.filter((p) => isVisibleThread(p, registeredBotHandleKeys));
      const sameBotFallback = deletedBot
        ? (deletedBot.threadId && deletedBot.threadId !== threadId
            ? topRemaining.find((p) => p.id === deletedBot.threadId)
            : undefined) ??
          topRemaining.find(
            (p) =>
              p.threadSource !== 'subagent' &&
              (p.threadSource === 'bot' ||
                p.id.startsWith('bot-chat-') ||
                p.id.startsWith('bot-thread-')) &&
              p.delegatedAgentHandle?.trim().toLowerCase() ===
                deletedBot.handle.trim().toLowerCase(),
          )
        : undefined;
      const parentFallback = deletedThread?.parentThreadId
        ? remaining.find((p) => p.id === deletedThread.parentThreadId)
        : undefined;
      const sameRepo = topRemaining.find((p) => p.repo === activeRepo);
      const fallback = sameBotFallback ?? sameRepo ?? parentFallback ?? topRemaining[0];
      if (fallback) {
        const fallbackBoundBot = findThreadBoundBot(fallback, sharedBotsRef.current, {
          excludeSubagent: true,
        });
        const fallbackOverride = threadComposerOverridesRef.current[fallback.id];
        if (fallbackBoundBot) {
          setActiveCustomAgentId(null);
          setLeadEngine(
            resolveBotChatInitialEngine({
              thread: fallback,
              boundBot: fallbackBoundBot,
              selection: fallbackOverride,
              fallbackEngine: fallbackBoundBot.engine,
            }),
          );
        } else if (fallback.threadSource === 'subagent') {
          const subEngine =
            fallbackOverride?.engine ?? fallback.acpEngine ?? fallback.delegatedEngine;
          if (subEngine) {
            setActiveCustomAgentId(null);
            setLeadEngine(subEngine);
          }
        } else if (fallbackOverride?.engine) {
          setActiveCustomAgentId(null);
          setLeadEngine(fallbackOverride.engine);
        }
        setActiveProjId(fallback.id);
        setActiveRepo(fallback.repo);
      } else {
        setActiveProjId('draft-welcome');
        setStageOpen(false);
      }
    }
    notify('已删除对话', 'emerald');
  };

  const handleDeleteThread = (threadId: string) => {
    const target = projects.find((p) => p.id === threadId);
    const label = target?.slug?.trim() || '该对话';
    setConfirmState({
      title: `删除对话「${label}」？`,
      description: '删除后该对话的消息记录与关联子任务状态将永久移除，无法恢复。',
      confirmLabel: '确认删除',
      onConfirm: () => performDeleteThread(threadId),
    });
  };

  const handleUpdateSettings = async (next: AppSettings, toastMsg?: string) => {
    setSettings(next);
    setLeadEngine(next.defaultEngine);
    try {
      const saved = await ipc.updateSettings(next);
      setSettings(saved);
      if (toastMsg) notify(toastMsg, 'emerald');
    } catch {
      notify('保存设置失败', 'amber');
    }
  };

  const handleRefreshEngines = async () => {
    setProbingEngines(true);
    try {
      const [probed, hub, healthList] = await Promise.all([
        ipc.probeEnginesAsync(),
        ipc.getMcpHubInfo(),
        ipc.probeEngineHealth().catch(() => [] as EngineHealthProbeResult[]),
      ]);
      setEngines(probed);
      setMcpHub(hub);
      if (healthList.length > 0) {
        setEngineHealthById((prev) => {
          const next = { ...prev };
          for (const h of healthList) next[h.engineId] = h;
          return next;
        });
      }
      setEnginesProbedOnce(true);
      const readyCnt = probed.filter((e) => e.enabled && e.supportsAcp).length;
      notify(`已检测：${readyCnt}/${probed.length} 个 AI 供应商已就绪`, 'emerald');
    } catch {
      notify('检测智能体失败', 'amber');
    } finally {
      setProbingEngines(false);
    }
  };

  const handleShipPr = async () => {
    if (proj.prNumber || proj.repo === GLOBAL_SPACE_ID) return;
    const repoPath = activeRepoObj?.path ?? '';
    if (!repoPath) {
      notify('未找到当前项目的本地路径', 'amber');
      return;
    }
    try {
      const res = await ipc.gitCreatePr({
        repoPath,
        title: `feat(${proj.slug}): Keel delivery`,
        body: `Delivered via Keel.\n\n- Tests: ${proj.testsLabel}\n- Agents: ${proj.workers.length}`,
        headBranch: selectedWorker?.branch ?? proj.branchName ?? undefined,
      });
      const prNum = res.prNumber ?? null;
      const shipId = `ship-${Date.now()}`;
      const shipSummaryItem: StreamItem = {
        id: shipId,
        type: 'auto_summary',
        headline: prNum ? `已创建 PR #${prNum}` : '已创建 PR',
        duration: nowTimeStr(),
        steps: [
          {
            id: `sh-${Date.now()}`,
            actors: [leadEngine],
            tag: 'PR',
            summary: res.url || (prNum ? `PR #${prNum} 已创建` : '已提交远端 PR'),
            time: nowTimeStr(),
          },
        ],
      };
      markRecentStreamIds(shipId);
      updateProj(
        (p) => ({
          ...p,
          prNumber: prNum,
          prUrl: res.url,
          projectState: 'shipped',
          stream: dedupeAppendStreamItem(p.stream, shipSummaryItem),
        }),
        {
          prNumber: prNum,
          prUrl: res.url || null,
        },
      );
      if (!proj.id.startsWith('draft-')) {
        void ipc.appendStreamItem(proj.id, shipSummaryItem).catch(() => {});
      }
      notify(prNum ? `PR #${prNum} 已创建` : 'PR 已创建', 'emerald');
      scrollFeedToBottom();
    } catch (err) {
      notify(String(err).replace(/^Error:\s*/, ''), 'amber');
    }
  };

  const handleResolveProductDecision = async (itemId: string, _optionId: string, label: string) => {
    try {
      await ipc.resolveDecision(proj.id, itemId, label);
    } catch {
      // keep optimistic update
    }
    markRecentStreamIds(itemId);
    updateProj(
      (p) => ({
        ...p,
        projectState: 'ready',
        ambient: 'emerald',
        stream: p.stream.map((s) =>
          s.id === itemId && s.type === 'product_decision' ? { ...s, resolved: label } : s,
        ),
      }),
      { ambient: 'emerald' },
    );
    notify(`已确认决策「${label}」，正在通知智能体继续…`, 'emerald');
    await sendPrompt(`我确认选择「${label}」，请基于这个决定继续推进。`);
  };

  const supportsNativeSwarmFor = useCallback(
    (threadId: string, engine: EngineId, customAgentId: string | null) => {
      if (customAgentId) return false;
      if (engine === 'AGY') return true;
      const cmds = acpCommandsByThread[threadId] ?? [];
      return cmds.some((c) => c.name.replace(/^\/+/, '').trim().toLowerCase() === 'swarm');
    },
    [acpCommandsByThread],
  );

  const handleGraduateChatToTask = async (
    proposalId: string | null,
    suggestedSlug: string,
    targetMode: 'current' | 'new-repo' | 'existing-repo' = 'current',
    existingRepoId?: string,
    goalOverride?: string,
    workerSpecs?: SwarmWorkerSpec[],
  ) => {
    const goal = goalOverride?.trim() || '';
    if (!goal) {
      openRightTab('swarm');
      notify('请先填写本次 Swarm 的具体目标', 'amber');
      return;
    }

    const slug = suggestedSlug || (goal.length > 20 ? `${goal.slice(0, 20)}…` : goal);
    let finalRepo = proj.repo;

    if (targetMode === 'new-repo' || (targetMode === 'current' && proj.repo === GLOBAL_SPACE_ID)) {
      try {
        const ws = await ipc.initLocalProject({ slug, initGit: true });
        finalRepo = ws.id;
        setRepos((prev) => (prev.some((r) => r.id === ws.id) ? prev : [...prev, ws]));
        setExpandedRepos((prev) => ({ ...prev, [ws.id]: true }));
        setActiveRepo(ws.id);
      } catch (err) {
        notify(`创建本地项目失败：${String(err)}`, 'amber');
        return;
      }
    } else if (targetMode === 'existing-repo' && existingRepoId) {
      finalRepo = existingRepoId;
      setExpandedRepos((prev) => ({ ...prev, [existingRepoId]: true }));
      setActiveRepo(existingRepoId);
    }

    // Ensure thread is persisted before starting Swarm
    let targetThreadId = proj.id;
    let targetThreadObj: ProjectRun = { ...proj, repo: finalRepo };
    if (isEphemeralDraft) {
      const realId = `chat-${Date.now()}`;
      const materialized: ProjectRun = { ...proj, id: realId, slug, repo: finalRepo };
      moveComposerDraft(proj.id, realId);
      setProjects((prev) => [materialized, ...prev]);
      setActiveProjId(realId);
      targetThreadId = realId;
      targetThreadObj = materialized;
      await ipc.createThread({ id: realId, slug, repo: finalRepo }).catch(() => {});
    }

    // On Antigravity (or any engine advertising native `/swarm`), delegate directly to the
    // engine's native `/swarm` coordinator instead of spawning Keel's separate MCP Swarm.
    if (
      (!workerSpecs || workerSpecs.length === 0) &&
      supportsNativeSwarmFor(targetThreadId, leadEngine, activeCustomAgent?.id ?? null)
    ) {
      if (proposalId) {
        markRecentStreamIds(proposalId);
        setProjects((prev) =>
          prev.map((p) =>
            p.id === targetThreadId
              ? {
                  ...p,
                  repo: finalRepo,
                  slug: p.slug === '新对话' ? slug : p.slug,
                  stream: p.stream.map((s) =>
                    s.id === proposalId && s.type === 'plan_proposal' ? { ...s, launched: true } : s,
                  ),
                }
              : p,
          ),
        );
      }
      await sendPrompt(`/swarm ${goal}`, { targetThread: targetThreadObj });
      return;
    }

    if (startingSwarmThreadsRef.current.has(targetThreadId)) {
      notify('Swarm 正在启动中，请稍候…', 'amber');
      return;
    }
    startingSwarmThreadsRef.current.add(targetThreadId);
    setThreadAcpError(targetThreadId, null);

    try {
      const res = await ipc.startSwarmRun({
        threadId: targetThreadId,
        goal,
        repoId: finalRepo === GLOBAL_SPACE_ID ? null : finalRepo,
        leadEngine,
        workerSpecs,
      });

      markRecentStreamIds(...(proposalId ? [proposalId, res.autoSummary.id] : [res.autoSummary.id]));
      // Pure React state update (zero ipc.saveThread inside updater — Rust start_swarm owns SQLite writes)
      setProjects((prev) =>
        prev.map((p) => {
          if (p.id !== targetThreadId) return p;
          const updatedStream = p.stream.map((s) =>
            s.id === proposalId && s.type === 'plan_proposal' ? { ...s, launched: true } : s,
          );
          return {
            ...p,
            repo: finalRepo,
            slug,
            projectState: 'running',
            selectedWorkerId: res.workers[0]?.id ?? '',
            testsLabel: '运行中',
            swarmGoal: res.goal,
            swarmBoard: dedupeBoardPosts([...(p.swarmBoard ?? []), ...res.board]),
            workers: res.workers,
            stream: upsertStreamItem(updatedStream, res.autoSummary),
          };
        }),
      );
      openRightTab('swarm');
      notify(
        res.workers.length === 1 && res.workers[0]?.slug === 'coordinator'
          ? 'Swarm 协调者已启动，正在规划分工'
          : `Swarm 已启动（${res.workers.length} 个成员）`,
        'emerald',
      );
      scrollFeedToBottom();
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '');
      setThreadAcpError(targetThreadId, msg);
      notify(msg, 'amber');
    } finally {
      startingSwarmThreadsRef.current.delete(targetThreadId);
    }
  };

  const setThreadBusy = (threadId: string, busy: boolean) => {
    const had = busyThreadsRef.current.has(threadId);
    if (busy === had) return;
    if (busy) busyThreadsRef.current.add(threadId);
    else busyThreadsRef.current.delete(threadId);
    setBusyThreadIds(new Set(busyThreadsRef.current));
  };

  // Hydrate backend authoritative queue snapshot whenever active thread changes
  useEffect(() => {
    const tid = activeProjId;
    if (!tid || tid.startsWith('draft-')) return;
    let cancelled = false;
    void ipc
      .getThreadQueueSnapshot(tid)
      .then((snap) => {
        if (cancelled) return;
        setQueueSnapshotsByThread((prev) => {
          const merged = mergeQueueSnapshot(prev[tid], snap);
          return merged === prev[tid] ? prev : { ...prev, [tid]: merged };
        });
        if (snap.isBusy) {
          setThreadBusy(tid, true);
        } else if (!getThreadStream(tid)?.isPendingSession) {
          setThreadBusy(tid, false);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [activeProjId]);

  // One-time migration of legacy localStorage queues into backend SQLite authoritative queue
  const legacyQueueMigratedRef = useRef(false);
  useEffect(() => {
    if (legacyQueueMigratedRef.current) return;
    legacyQueueMigratedRef.current = true;
    const legacy = loadLegacyPersistedQueuesOnce();
    const entries = Object.entries(legacy);
    if (entries.length === 0) return;
    void (async () => {
      for (const [tid, list] of entries) {
        for (const item of list) {
          try {
            await ipc.enqueueThreadPrompt({
              threadId: tid,
              engine: item.engine,
              text: item.text,
              clientOperationId: item.id,
              source: 'user',
              delivery: 'queue_if_active',
              mention: item.mention ?? null,
              customAgentId: item.customAgentId ?? null,
              attachments: (item.attachments ?? []).map(stripAttachmentPreviewForIpc),
            });
          } catch {
            // Skip invalid/deleted legacy threads cleanly
          }
        }
      }
      try {
        window.localStorage.removeItem(LEGACY_QUEUED_PROMPTS_STORAGE_KEY);
      } catch {
        // ignore
      }
    })();
  }, []);

  const addComposerAttachments = useCallback(
    (incoming: PromptAttachment[], targetThreadId?: string) => {
      if (!incoming.length) return { addedImagesCount: 0 };
      const tid = targetThreadId ?? activeResolvedProjIdRef.current;
      const result = appendComposerDraftAttachments(tid, incoming);
      if (result.addedImages.length > 0) {
        const indices = result.addedImages.map((img) => img.imageIndex);
        if (tid === activeResolvedProjIdRef.current && composerRef.current) {
          composerRef.current.insertImagePlaceholders(indices);
        } else {
          const prevText = getComposerDraftText(tid);
          const { nextText } = insertImagePlaceholdersAtSelection(
            prevText,
            prevText.length,
            prevText.length,
            indices,
          );
          if (nextText !== prevText) {
            setComposerDraftText(tid, nextText);
          }
        }
      }
      return { addedImagesCount: result.addedImages.length };
    },
    [],
  );

  const attachLocalPaths = useCallback(
    async (paths: string[]) => {
      const cleanPaths = paths.map((p) => p.trim()).filter(Boolean);
      if (!cleanPaths.length) return;
      const targetThreadId = activeResolvedProjIdRef.current;
      try {
        const inspected = await ipc.inspectLocalPaths(cleanPaths);
        if (!inspected.length) return;
        const { addedImagesCount } = addComposerAttachments(inspected, targetThreadId);
        if (addedImagesCount === 0) {
          composerRef.current?.focus();
        }
      } catch (err) {
        notify(`附加路径失败：${String(err)}`, 'amber');
      }
    },
    [addComposerAttachments],
  );

  const handlePickLocalFiles = async (directory: boolean) => {
    setAttachMenuOpen(false);
    if (isTauriRuntime()) {
      const paths = await ipc.pickLocalAttachmentPaths({
        kind: 'file',
        directory,
        defaultPath: activeRepoObj?.path ?? null,
      });
      if (paths.length > 0) {
        await attachLocalPaths(paths);
      }
      return;
    }
    setAttachMenuOpen(true);
    setTimeout(() => manualPathInputRef.current?.focus(), 30);
  };

  const handlePickLocalImages = async () => {
    setAttachMenuOpen(false);
    if (isTauriRuntime()) {
      const paths = await ipc.pickLocalAttachmentPaths({
        kind: 'image',
        directory: false,
        defaultPath: activeRepoObj?.path ?? null,
      });
      if (paths.length > 0) {
        await attachLocalPaths(paths);
      }
      return;
    }
    browserImageInputRef.current?.click();
  };

  const stageImageFileObjects = useCallback(
    async (files: File[]) => {
      const imageFiles = files.filter((f) => f.type.startsWith('image/'));
      if (!imageFiles.length) return;
      const targetThreadId = activeResolvedProjIdRef.current;
      const staged: PromptAttachment[] = [];
      for (const file of imageFiles) {
        try {
          const dataUrl = await new Promise<string>((resolve, reject) => {
            const reader = new FileReader();
            reader.onload = () => resolve(String(reader.result ?? ''));
            reader.onerror = () => reject(new Error('读取图片失败'));
            reader.readAsDataURL(file);
          });
          if (!dataUrl) continue;
          const saved = await ipc.savePastedImage(dataUrl, file.type || 'image/png');
          staged.push({
            ...saved,
            previewDataUrl: saved.previewDataUrl ?? dataUrl,
          });
        } catch (err) {
          notify(`处理图片失败：${String(err)}`, 'amber');
        }
      }
      if (staged.length > 0) {
        const { addedImagesCount } = addComposerAttachments(staged, targetThreadId);
        if (addedImagesCount === 0) {
          composerRef.current?.focus();
        }
      }
    },
    [addComposerAttachments],
  );

  const handleComposerPaste = (e: React.ClipboardEvent<HTMLElement>) => {
    const items = Array.from(e.clipboardData?.items ?? []);
    const imageFiles: File[] = [];
    for (const item of items) {
      if (item.kind === 'file' && item.type.startsWith('image/')) {
        const f = item.getAsFile();
        if (f) imageFiles.push(f);
      }
    }
    if (imageFiles.length > 0) {
      const plainText = (e.clipboardData?.getData('text/plain') ?? '').trim();
      const isJustImageFilename =
        plainText.length === 0 ||
        imageFiles.some((f) => Boolean(f.name) && f.name.trim() === plainText);
      if (isJustImageFilename) {
        e.preventDefault();
      }
      void stageImageFileObjects(imageFiles);
    }
  };

  const handleAddManualPath = async () => {
    const trimmed = manualPathDraft.trim();
    if (!trimmed) return;
    setManualPathDraft('');
    setAttachMenuOpen(false);
    await attachLocalPaths([trimmed]);
  };

  // Native Tauri v2 Drag-and-Drop listener -> captures exact OS filesystem paths (never uploads full files)
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    let unlisten: (() => void) | null = null;
    void (async () => {
      try {
        const { getCurrentWebview } = await import('@tauri-apps/api/webview');
        const stop = await getCurrentWebview().onDragDropEvent((event) => {
          if (!active) return;
          if (mainViewRef.current !== 'chat') return;
          const payload = event.payload;
          if (payload.type === 'enter' || payload.type === 'over') {
            setIsDraggingFiles(true);
          } else if (payload.type === 'leave') {
            setIsDraggingFiles(false);
          } else if (payload.type === 'drop') {
            setIsDraggingFiles(false);
            if (payload.paths.length > 0) {
              const sidebarEl = document.querySelector<HTMLElement>('[data-keel-sidebar="true"]');
              const pos = (payload as { position?: { x: number; y: number } }).position;
              const dpr = window.devicePixelRatio || 1;
              if (sidebarEl && pos) {
                const rect = sidebarEl.getBoundingClientRect();
                const logicalX = pos.x / dpr;
                const logicalY = pos.y / dpr;
                const insideSidebar =
                  (logicalX >= rect.left && logicalX <= rect.right && logicalY >= rect.top && logicalY <= rect.bottom) ||
                  (pos.x >= rect.left && pos.x <= rect.right && pos.y >= rect.top && pos.y <= rect.bottom);
                if (insideSidebar) {
                  void handleAddWorkspaceRepo(payload.paths[0]);
                  return;
                }
              }
              void attachLocalPaths(payload.paths);
            }
          }
        });
        if (!active) {
          stop();
        } else {
          unlisten = stop;
        }
      } catch {
        // Ignore when drag-drop API is unavailable
      }
    })();
    return () => {
      active = false;
      unlisten?.();
    };
  }, [attachLocalPaths]);

  const dispatchAcpPromptTurn = async (params: {
    threadId: string;
    repoId: string;
    text: string;
    mention?: string | null;
    engine: EngineId;
    customAgentId?: string | null;
    attachments?: PromptAttachment[];
    initialThread?: ProjectRun;
    delivery?: PromptDeliveryPreference;
  }) => {
    const {
      threadId,
      repoId,
      text,
      mention,
      engine,
      customAgentId,
      initialThread,
      delivery = 'auto',
    } = params;
    const turnAttachments = params.attachments ?? [];
    const storedAttachments = turnAttachments.map(sanitizeAttachmentForStorage);
    const ipcAttachments = turnAttachments.map(stripAttachmentPreviewForIpc);
    const latestAgents = globalAgentsRef.current;
    const latestBots = sharedBotsRef.current;
    const latestRepos = reposRef.current;
    const latestSettings = settingsRef.current;
    const targetThreadBefore = projectsRef.current.find((p) => p.id === threadId) ?? initialThread;
    const hadAssistantBefore = Boolean(
      targetThreadBefore?.stream.some((s) => s.type === 'assistant'),
    );

    const engineCfgForTurn = engineConfigsRef.current[engine];
    const activeTurnMetaForThread = activeQueueTurnMetaRef.current.get(threadId);
    const hasLiveSessionForThread =
      Boolean(engineCfgForTurn?.sessionId && engineCfgForTurn?.threadId === threadId) ||
      (busyThreadsRef.current.has(threadId) &&
        (activeTurnMetaForThread?.engine ?? targetThreadBefore?.acpEngine) === engine);

    const routing = resolvePromptTurnRouting({
      threadId,
      thread: targetThreadBefore,
      text,
      mention,
      engine,
      customAgentId,
      bots: latestBots,
      globalAgents: latestAgents,
      threadSelection: threadComposerOverridesRef.current[threadId],
      hasLiveSessionForThread,
    });
    const boundBot = routing.activeBot;
    const detectedGlobal = routing.detectedGlobal;
    const mentionUsed = routing.mentionUsed;
    const targetEngine: EngineId = routing.targetEngine;
    const customId = routing.customAgentId;
    const customAgentName = customId
      ? (latestSettings.customAcpAgents ?? []).find((a) => a.id === customId)?.name
      : undefined;
    const authorLabel =
      boundBot?.name ??
      boundBot?.handle ??
      detectedGlobal?.handle ??
      mentionUsed ??
      customAgentName ??
      ENGINE_META[targetEngine]?.name ??
      targetEngine;

    const titleSource = text.trim() || turnAttachments[0]?.name || '新对话';
    const autoTitle = titleSource.length > 16 ? `${titleSource.slice(0, 16)}…` : titleSource;

    const targetRepoObj = latestRepos.find((r) => r.id === repoId);
    const targetThreadObj = projectsRef.current.find((p) => p.id === threadId) ?? initialThread;
    let effectiveCwd = targetThreadObj?.worktreePath || targetRepoObj?.path || null;
    if (!effectiveCwd && boundBot) {
      const botCfg = parseBotOrcaConfig(boundBot);
      for (const br of botCfg.boundRepos) {
        const repoHit = latestRepos.find((r) => r.id === br || r.name === br || r.path === br);
        if (repoHit?.path) {
          effectiveCwd = repoHit.path;
          break;
        }
      }
    }

    // Ensure freshly created thread is present in React state before enqueue response/events arrive.
    if (initialThread) {
      setProjects((prev) =>
        prev.some((p) => p.id === threadId) ? prev : [initialThread, ...prev],
      );
    }

    const clientOperationId = `q-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;

    try {
      const resp = await ipc.enqueueThreadPrompt({
        threadId,
        engine: targetEngine,
        text,
        clientOperationId,
        source: 'user',
        delivery,
        mention: mentionUsed ?? null,
        cwd: effectiveCwd,
        agentHandle: routing.agentHandle,
        customAgentId: customId,
        attachments: ipcAttachments,
        modelOverride: routing.modelOverride,
        effortOverride: routing.effortOverride,
      });

      setQueueSnapshotsByThread((prev) => {
        const merged = mergeQueueSnapshot(prev[threadId], resp.snapshot);
        return merged === prev[threadId] ? prev : { ...prev, [threadId]: merged };
      });

      if (resp.status === 'dispatched') {
        activeQueueTurnMetaRef.current.set(threadId, {
          turnStartedAt: Date.now(),
          hadAssistantBefore,
          boundBotId: boundBot?.id,
          isCrossTargetMention: routing.isCrossTargetMention,
          effectiveCwd,
          text,
          repoId,
          engine: targetEngine,
          customAgentId: customId,
          attachments: storedAttachments,
          autoTitle,
        });
        lastSubmittedPromptByThreadRef.current.set(threadId, {
          text,
          mention: mentionUsed,
          engine: targetEngine,
          customAgentId: customId,
          attachments: storedAttachments,
        });
        if (resp.userItem) {
          const userItem = resp.userItem;
          markRecentStreamIds(userItem.id);
          sessionCreatedEmptyThreadIdsRef.current.delete(threadId);
          const targetBefore =
            projectsRef.current.find((p) => p.id === threadId) ?? initialThread ?? null;
          const isTargetUntitled = Boolean(
            targetBefore &&
              (targetBefore.slug === '新对话' ||
                targetBefore.titleSource === 'default' ||
                (boundBot != null && targetBefore.slug === `${boundBot.name} · 新对话`)),
          );
          setProjects((prev) => {
            const exists = prev.some((p) => p.id === threadId);
            const baseList = !exists && initialThread ? [initialThread, ...prev] : prev;
            return baseList.map((p) => {
              if (p.id !== threadId) return p;
              const isDefaultUntitled =
                p.slug === '新对话' ||
                p.titleSource === 'default' ||
                (boundBot != null && p.slug === `${boundBot.name} · 新对话`);
              return {
                ...p,
                slug: isDefaultUntitled ? autoTitle : p.slug,
                titleSource: isDefaultUntitled ? 'auto_seed' : p.titleSource,
                acpEngine: !routing.isCrossTargetMention ? targetEngine : p.acpEngine,
                stream: dedupeAppendStreamItem(p.stream, userItem),
              };
            });
          });
          if (isTargetUntitled) {
            void ipc
              .patchThreadUiMeta(threadId, {
                slug: autoTitle,
                titleSource: 'auto_seed',
              })
              .catch(() => {});
          }
        }
        setThreadAcpError(threadId, null);
        setTurnErrorByThread((prev) => {
          if (!prev[threadId]) return prev;
          const next = { ...prev };
          delete next[threadId];
          return next;
        });
        setSeenSessions((prev) => (prev[threadId] === false ? { ...prev, [threadId]: true } : prev));
        setThreadBusy(threadId, true);
        beginOptimisticStream(threadId, targetEngine, authorLabel);
        if (activeProjIdRef.current === threadId) {
          scrollFeedToBottom();
        }
      } else if (activeProjIdRef.current === threadId) {
        scrollFeedToBottom(true);
      }
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '');
      notify(msg || '发送消息失败', 'amber');
    }
  };

  const sendPrompt = async (
    overrideText?: string,
    opts?: {
      interruptAndSend?: boolean;
      delivery?: PromptDeliveryPreference;
      fromComposer?: boolean;
      targetThreadId?: string;
      targetThread?: ProjectRun;
      targetRepoId?: string;
      attachments?: PromptAttachment[];
    },
  ) => {
    const sourceThreadId = proj.id;
    const isFromComposer = Boolean(opts?.fromComposer || overrideText === undefined);
    const rawInput = isFromComposer
      ? overrideText ?? composerRef.current?.getDraft() ?? getComposerDraftText(sourceThreadId)
      : overrideText ?? '';
    const clean = rawInput.trim();
    const attachmentsForTurn =
      opts?.attachments ?? (isFromComposer ? getComposerDraftAttachments(sourceThreadId) : []);
    if (!clean && attachmentsForTurn.length === 0) {
      composerRef.current?.focus();
      notify('先输入内容或添加文件/图片', 'amber');
      return;
    }

    const explicitTargetThread =
      opts?.targetThread ??
      (opts?.targetThreadId
        ? projectsRef.current.find((p) => p.id === opts.targetThreadId) ?? null
        : null);

    let workingProj = explicitTargetThread ?? proj;
    const requestedRepoId =
      opts?.targetRepoId && opts.targetRepoId !== workingProj.repo ? opts.targetRepoId : null;
    const effectiveRepoId = requestedRepoId ?? activeRepo;
    const effectiveTargetRepoObj =
      reposRef.current.find((r) => r.id === effectiveRepoId) ?? activeRepoObj;

    // M2 Security Guard: Pre-send hard block for remote-node `@Bot` mentions in `firewall: true` repos
    // Preserves draft and unsent attachments cleanly without clearing Composer!
    const localMeshNodeId =
      meshStatus?.nodes.find((n) => n.isSelf)?.nodeId ?? null;
    const blockedRemoteBots = findBlockedRemoteBotMentions(
      clean,
      sharedBotsRef.current,
      Boolean(effectiveTargetRepoObj?.firewall),
      localMeshNodeId,
    );
    if (blockedRemoteBots.length > 0) {
      notify(
        `当前仓库已开启本地防火墙，已拦截远端 Bot：${blockedRemoteBots.map((b) => b.handle).join('、')}（草稿已保留）`,
        'amber',
      );
      return;
    }

    // M1 Pre-Materialization Slash Command Intercept:
    // Local client commands execute BEFORE `shouldMaterializeDraft` so blank drafts never create
    // garbage `"/xxx"` SQLite threads and unsent attachments remain 100% intact.
    const slashAction = resolveKeelSlashCommand(clean);

    const dispatchLocalSlashAction = async (action: ResolvedSlashAction): Promise<boolean> => {
      switch (action.kind) {
        case 'btw': {
          if (!action.question) {
            openRightTab('sidechat');
            notify('请在 /btw 后输入旁路追问内容，或直接在右侧边聊输入', 'amber');
            return true;
          }
          const q = action.question;
          const tid = workingProj.id;
          // Render ephemeral `/btw` answer strictly in the inline Composer tray without disrupting
          // active turn or opening the disconnected RightStage sidechat pane.
          setBtwReplyByThread((prev) => ({
            ...prev,
            [tid]: { question: q, reply: null, loading: true, error: null },
          }));
          void handleSendSideChat(q)
            .then((reply) => {
              setBtwReplyByThread((prev) => ({
                ...prev,
                [tid]: { question: q, reply, loading: false, error: null },
              }));
            })
            .catch((err) => {
              setBtwReplyByThread((prev) => ({
                ...prev,
                [tid]: {
                  question: q,
                  reply: null,
                  loading: false,
                  error: String(err).replace(/^Error:\s*/, ''),
                },
              }));
            });
          return true;
        }
        case 'clear': {
          const tid = workingProj.id;
          // 1. Cancel any active turn first so the live ACP session tears down cleanly
          if (busyThreadsRef.current.has(tid)) {
            await ipc.cancelAcpThread(tid).catch(() => {});
            clearThreadStream(tid);
            busyThreadsRef.current.delete(tid);
            setBusyThreadIds(new Set(busyThreadsRef.current));
          }
          // 2. Enumerate & close ALL live ACP sessions bound to `tid` (idle sessions are not in activeLiveSessionId)
          const liveSessions = await ipc.listAcpSessions().catch(() => []);
          const sidsToClose = new Set<string>();
          if (activeLiveSessionId) sidsToClose.add(activeLiveSessionId);
          for (const s of liveSessions) {
            if (s.threadId === tid && s.status !== 'closed') {
              sidsToClose.add(s.sessionId);
            }
          }
          await Promise.all(
            Array.from(sidsToClose).map((sid) => ipc.closeAcpSession(sid).catch(() => {})),
          );
          const dividerItem: StreamItem = {
            id: `ctx-clear-${Date.now()}`,
            type: 'auto_summary',
            headline: '上下文已清空 · 历史消息保留可见',
            duration: nowTimeStr(),
            steps: [],
          };
          markRecentStreamIds(dividerItem.id);
          if (!isEphemeralDraft) {
            const latestTarget = projectsRef.current.find((p) => p.id === tid);
            if (latestTarget) {
              setProjects((prev) =>
                prev.map((p) =>
                  p.id === tid
                    ? { ...p, acpSessionId: undefined, stream: upsertStreamItem(p.stream, dividerItem) }
                    : p,
                ),
              );
              // Persist append-only divider item and clear `acpSessionId` via narrow single-writer RPCs
              void ipc.appendStreamItem(tid, dividerItem).catch(() => {});
              void ipc.patchThreadUiMeta(tid, { acpSessionId: null }).catch(() => {});
            }
          }
          notify(
            attachmentsForTurn.length > 0
              ? '上下文已清空，下轮将启动干净会话（附件已保留）'
              : '上下文已清空，下轮将启动干净会话',
            'emerald',
          );
          return true;
        }
        case 'plan': {
          if (action.goal) return false; // Handled below after draft materialization
          const tid = workingProj.id;
          const curMode = sessionModeByThreadRef.current[tid] ?? 'default';
          const nextMode =
            action.modeToggle === 'on'
              ? 'plan'
              : action.modeToggle === 'off'
              ? 'default'
              : curMode === 'plan'
              ? 'default'
              : 'plan';
          setSessionModeByThread((prev) => ({ ...prev, [tid]: nextMode }));
          if (!isEphemeralDraft) {
            await ipc.setAcpSessionMode(tid, nextMode).catch(() => {});
          }
          notify(
            nextMode === 'plan'
              ? attachmentsForTurn.length > 0
                ? '已切换至规划模式（附件已保留）'
                : '已切换至只读规划模式'
              : '已退出规划模式，恢复默认执行',
            'emerald',
          );
          return true;
        }
        case 'compact': {
          const tid = workingProj.id;
          if (isEphemeralDraft || workingProj.stream.length === 0) {
            notify('当前会话暂无可压缩的历史上下文', 'amber');
            return true;
          }
          if (busyThreadsRef.current.has(tid)) {
            setPendingAutoCompactByThread((prev) => ({
              ...prev,
              [tid]: { focus: action.focus ?? undefined },
            }));
            notify('当前回复进行中，已预约在本轮结束后自动压缩上下文', 'emerald');
            return true;
          }
          await handleCompactContext(action.focus ?? undefined, tid);
          return true;
        }
        case 'model': {
          const matched = matchModelAndEffortFromQuery(
            action.query,
            effectiveComposerConfigOptions,
          );
          if (matched.modelConfigId && matched.modelValue) {
            await handleSelectAcpConfig(matched.modelConfigId, matched.modelValue);
            if (matched.effortConfigId && matched.effortValue) {
              await handleSelectAcpConfig(matched.effortConfigId, matched.effortValue);
            }
            notify(
              matched.effortName
                ? `已切换至 ${matched.modelName} · ${matched.effortName}`
                : `已切换至 ${matched.modelName}`,
              'emerald',
            );
            return true;
          }
          if (matched.effortConfigId && matched.effortValue) {
            await handleSelectAcpConfig(matched.effortConfigId, matched.effortValue);
            notify(`已切换思考强度至 ${matched.effortName}`, 'emerald');
            return true;
          }
          setModelPickerInitialSearch(matched.openPickerWithSearch ?? action.query);
          setAgentMenuOpen(true);
          return true;
        }
        case 'fork': {
          const lastItem = workingProj.stream[workingProj.stream.length - 1];
          if (!lastItem) {
            notify('当前对话尚无历史轮次可供分叉', 'amber');
            return true;
          }
          await handleForkTurn(lastItem.id);
          return true;
        }
        case 'rewind': {
          const ckpts = checkpointsByThread[workingProj.id] ?? [];
          if (ckpts.length === 0) {
            notify('当前会话暂无可回退的轮次检查点', 'amber');
            return true;
          }
          handleOpenCheckpointRestore(ckpts[0].checkpointId);
          return true;
        }
        case 'new': {
          startNewChat(effectiveRepoId);
          return true;
        }
        case 'retry': {
          if (isCurrentThreadBusy) {
            notify('当前回复正在进行中', 'amber');
            return true;
          }
          handleTurnErrorRetry();
          return true;
        }
        case 'delegate': {
          setDelegateInitialPrompt(action.goal || undefined);
          setDelegateModalOpen(true);
          return true;
        }
        case 'handoff': {
          setHandoffInitialGoal(action.goal || undefined);
          setHandoffModalOpen(true);
          return true;
        }
        case 'group': {
          notify(
            action.topic
              ? `多 AI 讨论群（议题：${action.topic}）：可通过右侧或 /swarm 发起并行协同`
              : '多 AI 讨论群已就绪：可直接在输入框 @ 多个 Bot 并发讨论',
            'emerald',
          );
          return true;
        }
        default:
          return false;
      }
    };

    if (slashAction && !slashAction.requiresMaterializedThread) {
      if (isFromComposer) {
        composerRef.current?.clear();
        setComposerDraftText(sourceThreadId, '');
        setComposerDraftSnippets(sourceThreadId, []);
        if (!slashAction.preserveAttachments && attachmentsForTurn.length > 0) {
          setComposerDraftAttachments(sourceThreadId, []);
        }
        flushComposerDrafts();
      }
      setMentionMenuOpen(false);
      setAttachMenuOpen(false);
      await dispatchLocalSlashAction(slashAction);
      return;
    }

    // Pre-materialization `/review` (no target): abort before minting a thread if repo has no uncommitted changes
    let prefetchedReviewFiles: ProjectRun['files'] | null = null;
    if (slashAction?.kind === 'review' && !slashAction.target) {
      const repoCwd = workingProj.worktreePath || effectiveTargetRepoObj?.path;
      openRightTab('review');
      if (!repoCwd || effectiveRepoId === GLOBAL_SPACE_ID) {
        if (isFromComposer) {
          composerRef.current?.clear();
          setComposerDraftText(sourceThreadId, '');
          setComposerDraftSnippets(sourceThreadId, []);
          flushComposerDrafts();
        }
        notify('当前会话未绑定 Git 仓库，请指定具体审查内容', 'amber');
        return;
      }
      const diffRes = await ipc.gitDiffSummary(repoCwd).catch(() => null);
      if (diffRes && diffRes.files.length > 0) {
        prefetchedReviewFiles = diffRes.files;
      } else if (workingProj.files.length === 0) {
        if (isFromComposer) {
          composerRef.current?.clear();
          setComposerDraftText(sourceThreadId, '');
          setComposerDraftSnippets(sourceThreadId, []);
          flushComposerDrafts();
        }
        notify('当前工作区无未提交改动，可指定分支范围如 /review main..HEAD', 'amber');
        return;
      }
    }

    if (isFromComposer) {
      composerRef.current?.clear();
      setComposerDraftText(sourceThreadId, '');
      setComposerDraftSnippets(sourceThreadId, []);
      if (attachmentsForTurn.length > 0) {
        setComposerDraftAttachments(sourceThreadId, []);
      }
      flushComposerDrafts();
    }

    // Materialize ephemeral welcome draft (or empty cross-repo switch) into a real persisted thread
    const isWorkingEmpty = isConfirmedEmptyThread(
      workingProj,
      streamPageMetaByThreadRef.current[workingProj.id],
      sessionCreatedEmptyThreadIdsRef.current,
    );
    const shouldMaterializeDraft =
      !explicitTargetThread &&
      (isEphemeralDraft || (Boolean(requestedRepoId) && isWorkingEmpty));

    if (requestedRepoId) {
      setActiveRepo(requestedRepoId);
      setExpandedRepos((prev) => ({ ...prev, [requestedRepoId]: true }));
    }

    setThreadAcpError(workingProj.id, null);
    setTurnErrorByThread((prev) => {
      if (!prev[workingProj.id]) return prev;
      const next = { ...prev };
      delete next[workingProj.id];
      return next;
    });
    setMentionMenuOpen(false);
    setAgentMenuOpen(false);
    setAttachMenuOpen(false);

    if (shouldMaterializeDraft) {
      const oldEmptyId = !isEphemeralDraft && isWorkingEmpty ? workingProj.id : null;
      const inheritedMode = sessionModeByThreadRef.current[sourceThreadId];
      const realId = `chat-${Date.now()}`;
      const titleSeed = clean || attachmentsForTurn[0]?.name || '新对话';
      const realSlug = titleSeed.length > 16 ? `${titleSeed.slice(0, 16)}…` : titleSeed;
      workingProj = createEmptyDraftThread(effectiveRepoId, realId);
      workingProj.slug = realSlug;
      workingProj.titleSource = 'auto_seed';
      if (prefetchedReviewFiles) {
        workingProj.files = prefetchedReviewFiles;
        workingProj.activeFileIdx = 0;
      }
      setProjects((prev) => [
        workingProj,
        ...(oldEmptyId ? prev.filter((p) => p.id !== oldEmptyId) : prev),
      ]);
      if (oldEmptyId) {
        void ipc.deleteThread(oldEmptyId).catch(() => {});
      }
      setActiveProjId(realId);
      await ipc
        .createThread({
          id: realId,
          slug: realSlug,
          repo: effectiveRepoId,
          titleSource: 'auto_seed',
        })
        .catch(() => {});
      // P1-6: Carry pre-selected `/plan` mode from ephemeral draft into the newly materialized thread
      if (inheritedMode && inheritedMode !== 'default') {
        setSessionModeByThread((prev) => {
          const next = { ...prev, [realId]: inheritedMode };
          delete next[sourceThreadId];
          return next;
        });
        await ipc.setAcpSessionMode(realId, inheritedMode).catch(() => {});
      }
    }

    // Sync fresh PTY ringbuffer snapshots into thread `ptyLogs` (NOT `stream_json`) when idle & `@terminal` referenced
    if (
      !busyThreadsRef.current.has(workingProj.id) &&
      /(?:^|[^a-zA-Z0-9._+-])@(?:terminal|term|pty)(?::|\b)/i.test(clean)
    ) {
      await syncActivePtySnapshotsToThread(workingProj);
    }

    // Prompt-sending slash commands (`/review`, `/plan <goal>`, `/skill:<name>`, `/swarm`)
    if (slashAction?.kind === 'review') {
      openRightTab('review');
      if (!slashAction.target) {
        if (prefetchedReviewFiles && !shouldMaterializeDraft) {
          updateProj((p) => ({ ...p, files: prefetchedReviewFiles!, activeFileIdx: 0 }), {
            activeFileIdx: 0,
          });
        }
        await dispatchAcpPromptTurn({
          threadId: workingProj.id,
          repoId: workingProj.repo,
          text: '请审查当前工作区未提交的 Git 变更（@diff），按 P0/P1/P2 分级指出性能、正确性、边界条件与安全风险，并附精确文件与行号。',
          engine: leadEngine,
          customAgentId: activeCustomAgent?.id ?? null,
          attachments: attachmentsForTurn,
          initialThread: workingProj,
        });
        return;
      }
      await dispatchAcpPromptTurn({
        threadId: workingProj.id,
        repoId: workingProj.repo,
        text: `请对以下范围执行代码审查，按 P0/P1/P2 分级指出性能、正确性、边界条件与回归风险：${slashAction.target}`,
        engine: leadEngine,
        customAgentId: activeCustomAgent?.id ?? null,
        attachments: attachmentsForTurn,
        initialThread: workingProj,
      });
      return;
    }

    if (slashAction?.kind === 'plan' && slashAction.goal) {
      setSessionModeByThread((prev) => ({ ...prev, [workingProj.id]: 'plan' }));
      await ipc.setAcpSessionMode(workingProj.id, 'plan').catch(() => {});
      const threadCmds = acpCommandsByThread[workingProj.id] ?? acpCommandsByEngine[leadEngine] ?? [];
      const supportsNativePlan = threadCmds.some(
        (c) => c.name.replace(/^\/+/, '').toLowerCase() === 'plan',
      );
      await dispatchAcpPromptTurn({
        threadId: workingProj.id,
        repoId: workingProj.repo,
        text: supportsNativePlan ? `/plan ${slashAction.goal}` : slashAction.goal,
        engine: leadEngine,
        customAgentId: activeCustomAgent?.id ?? null,
        attachments: attachmentsForTurn,
        initialThread: workingProj,
      });
      return;
    }

    if (slashAction?.kind === 'skill') {
      const skillText = slashAction.args
        ? `/skill:${slashAction.skillName} ${slashAction.args}`
        : `/skill:${slashAction.skillName}`;
      await dispatchAcpPromptTurn({
        threadId: workingProj.id,
        repoId: workingProj.repo,
        text: skillText,
        engine: leadEngine,
        customAgentId: activeCustomAgent?.id ?? null,
        attachments: attachmentsForTurn,
        initialThread: workingProj,
      });
      return;
    }

    // 1c. Slash command: /swarm
    let passThroughNativeSwarm = false;
    if (slashAction?.kind === 'swarm') {
      const rawGoal = slashAction.goal ?? '';
      const useNativeSwarm = supportsNativeSwarmFor(
        workingProj.id,
        leadEngine,
        activeCustomAgent?.id ?? null,
      );
      const hasThreadContext = workingProj.stream.length > 0;
      if (!rawGoal && !hasThreadContext) {
        openRightTab('swarm');
        notify(
          useNativeSwarm
            ? '请在 /swarm 后写明目标，或在右侧 Swarm 面板直接发起，主智能体会自动拆分分工'
            : '请在 /swarm 后写明目标，或在右侧 Swarm 面板直接发起',
          'amber',
        );
        return;
      }

      if (useNativeSwarm) {
        // Antigravity native `/swarm`: pass directly to the main ACP session so the engine's own
        // coordinator splits the task and manages workers, while Keel's Swarm tab serves as the live panel.
        passThroughNativeSwarm = true;
        autoOpenedNativeSwarmThreadsRef.current.add(workingProj.id);
        const pendingGoalLabel = rawGoal || '基于当前对话上下文启动 Swarm 并行开发';
        setNativeSwarmPendingByThread((prev) => ({ ...prev, [workingProj.id]: pendingGoalLabel }));
        openRightTab('swarm');
        notify(
          rawGoal
            ? '已交由 Antigravity 原生 /swarm 自动拆分与调度'
            : '已直接交由 Antigravity 原生 /swarm 基于当前对话启动',
          'emerald',
        );
      } else {
        const goal = (() => {
          if (rawGoal) return rawGoal;
          for (let i = workingProj.stream.length - 1; i >= 0; i -= 1) {
            const item = workingProj.stream[i];
            if (
              item.type === 'user' &&
              item.text.trim() &&
              !/^\/swarm(?:\s|$)/i.test(item.text.trim())
            ) {
              return item.text.trim();
            }
          }
          return workingProj.slug && workingProj.slug !== '新对话'
            ? workingProj.slug
            : '基于当前对话上下文启动 Swarm 并行开发';
        })();
        if (startingSwarmThreadsRef.current.has(workingProj.id)) {
          notify('Swarm 正在启动中，请稍候…', 'amber');
          return;
        }
        startingSwarmThreadsRef.current.add(workingProj.id);
        const userItem: StreamItem = {
          id: `u-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          type: 'user',
          time: nowTimeStr(),
          text: clean,
        };
        markRecentStreamIds(userItem.id);
        sessionCreatedEmptyThreadIdsRef.current.delete(workingProj.id);
        const swarmAutoTitle = goal.length > 16 ? `${goal.slice(0, 16)}…` : goal;
        const swarmWasUntitled =
          workingProj.slug === '新对话' || workingProj.titleSource === 'default';
        setProjects((prev) =>
          prev.map((p) =>
            p.id === workingProj.id
              ? {
                  ...p,
                  slug: p.slug === '新对话' ? swarmAutoTitle : p.slug,
                  titleSource:
                    p.slug === '新对话' || p.titleSource === 'default'
                      ? 'auto_seed'
                      : p.titleSource,
                  stream: upsertStreamItem(p.stream, userItem),
                }
              : p,
          ),
        );
        try {
          await ipc.appendStreamItem(workingProj.id, userItem).catch(() => {});
          if (swarmWasUntitled) {
            void ipc
              .patchThreadUiMeta(workingProj.id, {
                slug: swarmAutoTitle,
                titleSource: 'auto_seed',
              })
              .catch(() => {});
          }
          const res = await ipc.startSwarmRun({
            threadId: workingProj.id,
            goal,
            repoId: workingProj.repo === GLOBAL_SPACE_ID ? null : workingProj.repo,
            leadEngine,
          });
          markRecentStreamIds(res.autoSummary.id);
          // Pure React state update (zero ipc.saveThread inside updater — Rust start_swarm owns SQLite writes)
          setProjects((prev) =>
            prev.map((p) => {
              if (p.id !== workingProj.id) return p;
              return {
                ...p,
                projectState: 'running',
                swarmGoal: res.goal,
                selectedWorkerId: res.workers[0]?.id ?? p.selectedWorkerId,
                workers: res.workers,
                swarmBoard: dedupeBoardPosts([...(p.swarmBoard ?? []), ...res.board]),
                stream: upsertStreamItem(p.stream, res.autoSummary),
              };
            }),
          );
          openRightTab('swarm');
          notify(
            res.workers.length === 1 && res.workers[0]?.slug === 'coordinator'
              ? 'Swarm 协调者已启动，正在规划分工'
              : `Swarm 已启动（${res.workers.length} 个成员）`,
            'emerald',
          );
        } catch (err) {
          const msg = String(err).replace(/^Error:\s*/, '');
          setThreadAcpError(workingProj.id, msg);
          notify(msg, 'amber');
        } finally {
          startingSwarmThreadsRef.current.delete(workingProj.id);
        }
        scrollFeedToBottom();
        return;
      }
    }

    // 2. Unified Single & Multi-Target @Bot / @Agent / @Worker Parallel Routing
    const targetsDifferentThread = Boolean(explicitTargetThread && explicitTargetThread.id !== proj.id);
    const legacyMention = targetsDifferentThread || passThroughNativeSwarm ? null : activeMention;
    if (!targetsDifferentThread && !passThroughNativeSwarm && activeMention) {
      setComposerDraftMention(sourceThreadId, null);
      flushComposerDrafts();
    }
    const effectiveText =
      legacyMention && !clean.toLowerCase().includes(legacyMention.toLowerCase())
        ? `${legacyMention}${clean ? ` ${clean}` : ''}`
        : clean;

    const workingStandaloneBot = findStandaloneChatBot(workingProj, sharedBotsRef.current);
    const routedTargets = passThroughNativeSwarm
      ? []
      : filterDelegatableMentionTargets(
          extractRoutedTargets(effectiveText, {
            bots: sharedBotsRef.current,
            globalAgents: globalAgentsRef.current,
            workers: workingProj.workers,
          }),
          workingStandaloneBot,
        );

    if (routedTargets.length > 0) {
      const storedAttachments = attachmentsForTurn.map(sanitizeAttachmentForStorage);
      const ipcAttachments = attachmentsForTurn.map(stripAttachmentPreviewForIpc);
      const titleSource = effectiveText.trim() || attachmentsForTurn[0]?.name || '新对话';
      const autoTitle = titleSource.length > 16 ? `${titleSource.slice(0, 16)}…` : titleSource;

      const userItem: StreamItem = {
        id: `u-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        type: 'user',
        time: nowTimeStr(),
        text: effectiveText,
        ...(storedAttachments.length > 0 ? { attachments: storedAttachments } : {}),
      };
      markRecentStreamIds(userItem.id);
      sessionCreatedEmptyThreadIdsRef.current.delete(workingProj.id);
      const routedWasUntitled =
        workingProj.slug === '新对话' || workingProj.titleSource === 'default';
      setProjects((prev) =>
        prev.map((p) => {
          if (p.id !== workingProj.id) return p;
          const isDefaultUntitled = p.slug === '新对话' || p.titleSource === 'default';
          return {
            ...p,
            slug: isDefaultUntitled ? autoTitle : p.slug,
            titleSource: isDefaultUntitled ? 'auto_seed' : p.titleSource,
            stream: upsertStreamItem(p.stream, userItem),
          };
        }),
      );
      await ipc.appendStreamItem(workingProj.id, userItem).catch(() => {});
      if (routedWasUntitled) {
        void ipc
          .patchThreadUiMeta(workingProj.id, {
            slug: autoTitle,
            titleSource: 'auto_seed',
          })
          .catch(() => {});
      }

      const workerTargets = routedTargets.filter((t) => t.kind === 'worker' && t.workerSlug);
      const delegationTargets = routedTargets.filter(
        (t) => t.kind === 'bot' || t.kind === 'agent',
      );

      const failedHandles: string[] = [];

      // 2a. Parallel Swarm worker steering (if any @worker targets matched)
      if (workerTargets.length > 0) {
        const workerResults = await Promise.allSettled(
          workerTargets.map((target) =>
            ipc.steerSwarmWorker(
              workingProj.id,
              target.workerSlug!,
              buildRoutedPromptForTarget(effectiveText, target, routedTargets),
            ),
          ),
        );
        const newPosts: SwarmBoardPost[] = [];
        workerResults.forEach((res, idx) => {
          if (res.status === 'fulfilled') {
            newPosts.push(res.value);
          } else {
            failedHandles.push(workerTargets[idx].handle);
          }
        });
        if (newPosts.length > 0) {
          setProjects((prev) =>
            prev.map((p) =>
              p.id === workingProj.id
                ? { ...p, swarmBoard: dedupeBoardPosts([...(p.swarmBoard ?? []), ...newPosts]) }
                : p,
            ),
          );
        }
        if (delegationTargets.length === 0) {
          openRightTab('swarm');
        }
      }

      // 2b. Unified single/multi-target parallel child-task dispatch for @Bot & @Agent
      if (delegationTargets.length > 0) {
        const delegationResults = await Promise.allSettled(
          delegationTargets.map((target) =>
            ipc.delegateChildTask({
              parentThreadId: workingProj.id,
              prompt: buildRoutedPromptForTarget(effectiveText, target, routedTargets),
              slug: target.key,
              role: target.name,
              agentHandle: target.handle,
              engine: target.engine,
              model: target.model ?? undefined,
              effort: target.effort ?? undefined,
              isolation: 'shared',
              mode: 'async',
              wakeParent: false,
              respectAgentConfig: true,
              ...(ipcAttachments.length > 0 ? { attachments: ipcAttachments } : {}),
            }),
          ),
        );

        const createdChildren: ProjectRun[] = [];
        delegationResults.forEach((res, idx) => {
          if (res.status === 'fulfilled') {
            createdChildren.push(res.value);
          } else {
            failedHandles.push(delegationTargets[idx].handle);
          }
        });

        if (createdChildren.length > 0) {
          setProjects((prev) => {
            let next = prev;
            for (const child of createdChildren) {
              next = next.some((p) => p.id === child.id)
                ? next.map((p) => (p.id === child.id ? { ...p, ...child } : p))
                : [...next, child];
            }
            return next;
          });
        }
      }

      const succeededTargets = routedTargets.filter((t) => !failedHandles.includes(t.handle));
      if (failedHandles.length > 0 && succeededTargets.length === 0) {
        notify(`路由派发失败：${failedHandles.join('、')}`, 'amber');
      } else if (failedHandles.length > 0) {
        notify(
          `已派发 ${succeededTargets.map((t) => t.handle).join('、')}；失败：${failedHandles.join('、')}`,
          'amber',
        );
      } else if (workerTargets.length > 0 && delegationTargets.length === 0) {
        notify(
          workerTargets.length > 1
            ? `已向 ${workerTargets.map((t) => t.handle).join('、')} 并行派发干预指令`
            : `已向 ${workerTargets[0].handle} 派发干预指令`,
          'emerald',
        );
      } else if (delegationTargets.length === 1 && workerTargets.length === 0) {
        notify(`已路由至 ${delegationTargets[0].handle}（并行子任务执行中）`, 'emerald');
      } else {
        notify(
          `已并行路由至 ${routedTargets.map((t) => t.handle).join('、')}（共 ${routedTargets.length} 个目标）`,
          'emerald',
        );
      }

      scrollFeedToBottom();
      return;
    }

    // 3. Authoritative Backend Queue Admission (atomic SQLite anti-overtake + capability-aware Steer/Interrupt)
    const mentionForTurn = null;
    const customIdForTurn = activeCustomAgent?.id ?? null;
    const resolvedDelivery: PromptDeliveryPreference =
      opts?.delivery ?? (opts?.interruptAndSend ? 'interrupt_and_send' : 'auto');

    await dispatchAcpPromptTurn({
      threadId: workingProj.id,
      repoId: workingProj.repo,
      text: effectiveText,
      mention: mentionForTurn,
      engine: leadEngine,
      customAgentId: customIdForTurn,
      attachments: attachmentsForTurn,
      initialThread: workingProj,
      delivery: resolvedDelivery,
    });
  };
  sendPromptRef.current = sendPrompt;

  const handleSendSideChat = async (text: string): Promise<string> => {
    const resp = await ipc.sendAcpPrompt({
      threadId: `side:${proj.id}`,
      engine: leadEngine,
      text,
      cwd: proj.worktreePath || activeRepoObj?.path || null,
      customAgentId: activeCustomAgent?.id ?? null,
    });
    if (resp.assistantItem.type === 'assistant') {
      return resp.assistantItem.text;
    }
    return '已完成回复。';
  };

  const handleRespondPermission = async (ev: AcpPermissionRequestEvent, optionId: string, label: string) => {
    setPendingPermissions((prev) => prev.filter((x) => x.requestId !== ev.requestId));
    try {
      await ipc.respondAcpPermission(ev.requestId, optionId);
      notify(`已确认「${label}」`, 'emerald');
    } catch {
      notify('确认失败', 'amber');
    }
  };

  const handleRefreshGitDiff = async () => {
    const repoPath = proj.worktreePath || activeRepoObj?.path;
    if (!repoPath) return;
    setRefreshingDiff(true);
    try {
      const res = await ipc.gitDiffSummary(repoPath);
      if (res.files.length > 0) {
        updateProj((p) => ({ ...p, files: res.files, activeFileIdx: 0 }), {
          activeFileIdx: 0,
        });
        notify(`已刷新 ${res.files.length} 个文件的改动`, 'emerald');
      } else {
        notify('当前没有未提交的改动', 'emerald');
      }
    } catch {
      notify('读取改动失败', 'amber');
    } finally {
      setRefreshingDiff(false);
    }
  };

  const handleAddInlineNote = async (fileIdx: number, line: number, text: string) => {
    const note: InlineNote = {
      id: `note-${Date.now()}`,
      fileIdx,
      line,
      author: 'You',
      text,
      dispatched: false,
    };
    try {
      const saved = await ipc.addInlineNote(proj.id, note);
      updateProj((p) => ({ ...p, notes: [...p.notes, saved] }));
    } catch {
      updateProj((p) => ({ ...p, notes: [...p.notes, note] }));
    }
  };

  const handleDispatchFeedback = async () => {
    const pending = proj.notes.filter((n) => !n.dispatched);
    if (!pending.length) return;
    const summaryLines = pending.map((n) => {
      const filePath = proj.files[n.fileIdx]?.path ?? `file#${n.fileIdx}`;
      return `- ${filePath}:${n.line} — ${n.text}`;
    });
    try {
      await ipc.markNotesDispatched(proj.id);
    } catch {
      // keep optimistic UI update; Rust single-writer owns notes persistence
    }
    updateProj((p) => ({
      ...p,
      notes: p.notes.map((n) => ({ ...n, dispatched: true })),
    }));
    await sendPrompt(`请按以下行内代码验收意见修改并验证：\n${summaryLines.join('\n')}`);
  };

  const handleDispatchSwarmWorker = async (req: DispatchSwarmWorkerRequest) => {
    try {
      const worker = await ipc.dispatchSwarmWorker(req);
      setProjects((prev) =>
        prev.map((p) => {
          if (p.id !== req.threadId) return p;
          const exists = p.workers.some((w) => w.id === worker.id);
          const workers = exists
            ? p.workers.map((w) => (w.id === worker.id ? { ...w, ...worker } : w))
            : [...p.workers, worker];
          return {
            ...p,
            projectState: 'running',
            selectedWorkerId: worker.id,
            workers,
          };
        }),
      );
      openRightTab('swarm');
      notify(`已派发 @${worker.slug} (${ENGINE_META[worker.engine]?.name ?? worker.engine})`, 'emerald');
    } catch (err) {
      notify(`派发成员失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      throw err;
    }
  };

  const handleStopAllSwarmWorkers = () => {
    const runningWorkers = proj.workers.filter((w) => w.status === 'run');
    const targets = runningWorkers.length > 0 ? runningWorkers : proj.workers;
    if (targets.length === 0) return;
    setConfirmState({
      title: `停止全部 ${targets.length} 个 Swarm 成员？`,
      description: '将立即中断这些 Swarm 成员当前正在运行的会话，未完成任务不会自动继续。',
      confirmLabel: '确认全部停止',
      onConfirm: () => {
        for (const w of targets) {
          const swarmTid = `${proj.id}::swarm::${w.slug}`;
          markThreadCancelling(swarmTid);
          void ipc.cancelAcpThread(swarmTid).catch(() => {});
        }
        notify('已停止当前 Swarm 运行中的成员', 'amber');
      },
    });
  };

  const handleAttachPty = async (ptyKey: string, cwd: string, cols = 96, rows = 28) => {
    try {
      await ipc.ptySpawn({ sessionKey: ptyKey, cwd, cols, rows });
      const slotId = ptyKey.split(':')[1] ?? ptyKey;
      updateProj((p) => ({
        ...p,
        ptyMounted: { ...p.ptyMounted, [ptyKey]: true, [slotId]: true },
      }));
    } catch {
      notify('打开终端失败', 'amber');
    }
  };

  const handleDetachPty = async (ptyKey: string) => {
    try {
      await ipc.ptyKill(ptyKey);
    } catch {
      // ignore already exited
    }
    const slotId = ptyKey.split(':')[1] ?? ptyKey;
    updateProj((p) => ({
      ...p,
      ptyMounted: { ...p.ptyMounted, [ptyKey]: false, [slotId]: false },
    }));
    notify('终端已关闭', 'emerald');
  };

  const handleSendPtyCommand = async (ptyKey: string, cmdWithNewline: string) => {
    try {
      await ipc.ptyWrite(ptyKey, cmdWithNewline);
    } catch {
      notify('终端写入失败', 'amber');
    }
  };

  const loadPreviewFile = useCallback(
    async (fileId: string, requestPath: string, baseDir?: string | null) => {
      setOpenPreviewFiles((prev) =>
        prev.map((item) =>
          item.id === fileId ? { ...item, requestPath, loading: true, error: null } : item,
        ),
      );
      try {
        const data = await ipc.readLocalFile(requestPath, baseDir);
        setOpenPreviewFiles((prev) =>
          prev.map((item) =>
            item.id === fileId
              ? { ...item, requestPath, loading: false, error: null, data }
              : item,
          ),
        );
      } catch (err) {
        const msg = String(err).replace(/^Error:\s*/, '');
        setOpenPreviewFiles((prev) =>
          prev.map((item) =>
            item.id === fileId ? { ...item, loading: false, error: msg } : item,
          ),
        );
      }
    },
    [],
  );

  const handleOpenLocalFile = useCallback(
    (localPath: string) => {
      const trimmed = localPath.trim();
      if (!trimmed) return;
      const baseDir =
        proj.worktreePath || selectedWorker?.worktreePath || activeRepoObj?.path || null;
      const canonicalKey = trimmed.replace(/^file:\/\//i, '').split('#')[0];
      const fileId = `file:${canonicalKey}`;

      setOpenPreviewFiles((prev) => {
        if (prev.some((f) => f.id === fileId)) {
          return prev.map((f) => (f.id === fileId ? { ...f, requestPath: trimmed } : f));
        }
        return [
          ...prev,
          {
            id: fileId,
            requestPath: trimmed,
            loading: true,
            error: null,
            data: null,
          },
        ];
      });
      setActivePreviewFileId(fileId);
      setMainView('chat');
      setOpenStageTabs((prev) => (prev.includes('file') ? prev : [...prev, 'file']));
      setStageTab('file');
      setStageOpen(true);
      setLauncherOpen(false);
      void loadPreviewFile(fileId, trimmed, baseDir);
    },
    [proj.worktreePath, selectedWorker?.worktreePath, activeRepoObj?.path, loadPreviewFile],
  );

  const handleClosePreviewFile = useCallback(
    (fileId: string) => {
      setOpenPreviewFiles((prev) => {
        const next = prev.filter((f) => f.id !== fileId);
        if (next.length === 0) {
          setActivePreviewFileId(null);
          closeRightTab('file');
        } else if (activePreviewFileId === fileId) {
          setActivePreviewFileId(next[next.length - 1].id);
        }
        return next;
      });
    },
    [activePreviewFileId, closeRightTab],
  );

  const handleReloadPreviewFile = useCallback(
    (item: OpenFilePreviewItem) => {
      const baseDir =
        proj.worktreePath || selectedWorker?.worktreePath || activeRepoObj?.path || null;
      void loadPreviewFile(item.id, item.requestPath, baseDir);
    },
    [proj.worktreePath, selectedWorker?.worktreePath, activeRepoObj?.path, loadPreviewFile],
  );

  const performCancelAcpSession = useCallback((sessionId: string, threadId?: string) => {
    const tid = threadId ?? activeProjIdRef.current;
    markThreadCancelling(tid);
    // Cascade visual cancellation marker to active delegated child threads
    const childIds = projectsRef.current
      .filter(
        (p) =>
          p.parentThreadId === tid &&
          (p.delegatedStatus === 'running' || p.delegatedStatus === 'waiting_reply'),
      )
      .map((p) => p.id);
    for (const cid of childIds) {
      markThreadCancelling(cid);
    }
    if (tid) {
      void ipc.cancelAcpThread(tid).catch(() => {});
    } else if (sessionId && !sessionId.startsWith('__pending__:')) {
      void ipc.cancelAcpSession(sessionId).catch(() => {});
    }
  }, []);

  const handleCancelAcpSession = useCallback(
    (sessionId: string, threadId?: string) => {
      const tid = threadId ?? activeProjIdRef.current;
      if (tid.includes('::swarm::')) {
        const workerSlug = tid.split('::swarm::')[1] || '成员';
        setConfirmState({
          title: `停止 Swarm 成员 @${workerSlug}？`,
          description: '将中断该成员当前正在执行的会话轮次。',
          confirmLabel: '确认停止',
          onConfirm: () => performCancelAcpSession(sessionId, tid),
        });
        return;
      }
      const activeChildren = projectsRef.current.filter(
        (p) =>
          p.parentThreadId === tid &&
          (p.delegatedStatus === 'running' || p.delegatedStatus === 'waiting_reply'),
      );
      if (activeChildren.length > 0) {
        setConfirmState({
          title: `停止当前对话及 ${activeChildren.length} 个运行中的子任务？`,
          description: '停止父对话将同时级联中断正在执行的子线程，未完成产出不会继续。',
          confirmLabel: '确认停止',
          onConfirm: () => performCancelAcpSession(sessionId, tid),
        });
        return;
      }
      performCancelAcpSession(sessionId, tid);
    },
    [performCancelAcpSession],
  );

  cancelShortcutRef.current = () => {
    if (busyThreadsRef.current.has(proj.id)) {
      handleCancelAcpSession(activeLiveSessionId ?? '', proj.id);
    }
  };

  // Hydrate extended settings, recent Bot runs & pending structured questions on boot
  useEffect(() => {
    void hydrateExtSettingsFromBackend();
    void ipc
      .listBotRuns(null, 15)
      .then((runs) => {
        if (Array.isArray(runs)) setRecentBotRuns(runs);
      })
      .catch(() => {});
    void ipc
      .listPendingStructuredQuestions()
      .then((pendingSets) => {
        if (!Array.isArray(pendingSets) || pendingSets.length === 0) return;
        setQuestionSetsByThread((prev) => {
          const next = { ...prev };
          for (const set of pendingSets) {
            const cur = next[set.threadId] ?? [];
            const idx = cur.findIndex((item) => item.id === set.id);
            next[set.threadId] =
              idx >= 0 ? cur.map((item, i) => (i === idx ? set : item)) : [...cur, set];
          }
          return next;
        });
      })
      .catch(() => {});
  }, []);

  // Refresh recent Bot runs & pending structured Q&A whenever Triage Inbox popover opens
  useEffect(() => {
    if (!triageInboxOpen) return;
    let cancelled = false;
    void ipc
      .listBotRuns(null, 15)
      .then((runs) => {
        if (!cancelled && Array.isArray(runs)) setRecentBotRuns(runs);
      })
      .catch(() => {});
    void ipc
      .listPendingStructuredQuestions()
      .then((pendingSets) => {
        if (cancelled || !Array.isArray(pendingSets)) return;
        setQuestionSetsByThread((prev) => {
          const pendingIds = new Set(pendingSets.map((s) => s.id));
          const next: Record<string, StructuredQuestionSet[]> = {};
          for (const [tid, list] of Object.entries(prev)) {
            // Reconcile stale pending items that may have been answered elsewhere while preserving answered history
            next[tid] = list.filter((item) => item.status !== 'pending' || pendingIds.has(item.id));
          }
          for (const set of pendingSets) {
            const cur = next[set.threadId] ?? [];
            const idx = cur.findIndex((item) => item.id === set.id);
            next[set.threadId] =
              idx >= 0 ? cur.map((item, i) => (i === idx ? set : item)) : [...cur, set];
          }
          return next;
        });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [triageInboxOpen]);

  // Reset unfocused notification badge count AND consume pending notification click-to-thread on window focus
  useEffect(() => {
    const onFocus = () => {
      setUnfocusedCompletedCount(0);
      void ipc
        .trayConsumePendingFocusThread()
        .then((pendingThreadId) => {
          if (!pendingThreadId) return;
          const target = projectsRef.current.find((p) => p.id === pendingThreadId);
          if (target) {
            switchProjectRef.current(target.id, target.repo);
          } else {
            setMainView('chat');
            setActiveProjId(pendingThreadId);
          }
        })
        .catch(() => {});
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, []);

  // Debounced sync of live running / pending-approval summary to macOS Menu Bar Tray (250ms)
  useEffect(() => {
    const timer = window.setTimeout(() => {
      const repoNameById = new Map(repos.map((r) => [r.id, r.name]));
      const permThreadIds = new Set(pendingPermissions.map((p) => p.threadId).filter(Boolean));
      const items: TrayThreadSummary[] = [];

      const pushItem = (p: ProjectRun, status: TrayThreadSummary['status']) => {
        if (items.length >= 12 || items.some((x) => x.threadId === p.id)) return;
        items.push({
          threadId: p.id,
          title: p.slug,
          repo: p.repo === GLOBAL_SPACE_ID ? '自由空间' : repoNameById.get(p.repo) ?? p.repo,
          status,
        });
      };

      for (const p of topLevelProjects) {
        if (threadFlags[p.id]?.archived) continue;
        if (
          permThreadIds.has(p.id) ||
          decisionThreadIds.has(p.id) ||
          (p.projectState === 'decision' &&
            !isSidebarThreadFailed(p, turnErrorThreadIds) &&
            !(p.threadSource === 'subagent' && isSettledDelegatedStatus(p.delegatedStatus)))
        ) {
          pushItem(p, 'approval');
        }
      }
      for (const p of topLevelProjects) {
        if (threadFlags[p.id]?.archived) continue;
        if (runningThreadIds.has(p.id) || p.projectState === 'running') {
          pushItem(p, 'running');
        }
      }
      for (const p of topLevelProjects) {
        if (threadFlags[p.id]?.archived) continue;
        if (turnErrorByThread[p.id]) {
          pushItem(p, 'error');
        }
      }
      for (const p of topLevelProjects) {
        if (threadFlags[p.id]?.archived) continue;
        if (p.projectState === 'ready' || seenSessions[p.id] === false) {
          pushItem(p, 'done');
        }
      }

      const pendingCount = Math.max(pendingPermissions.length, decisionThreadIds.size);
      void ipc.trayUpdateSummary(runningThreadIds.size, pendingCount, items).catch(() => {});
    }, 250);
    return () => window.clearTimeout(timer);
  }, [
    topLevelProjects,
    repos,
    pendingPermissions,
    decisionThreadIds,
    runningThreadIds,
    turnErrorByThread,
    turnErrorThreadIds,
    seenSessions,
    threadFlags,
  ]);

  // Live workspace file watcher tied to the active repository/worktree path (never `$HOME` or macOS TCC dirs)
  const activeWatchedRepoPath =
    resolveSafeWorkspaceScanPath(proj.repo, proj.worktreePath) ??
    resolveSafeWorkspaceScanPath(proj.repo, activeRepoObj?.path);
  activeWatchedRepoPathRef.current = activeWatchedRepoPath;

  useEffect(() => {
    if (!activeWatchedRepoPath) {
      activeWatchedCanonicalRepoPathRef.current = null;
      return;
    }
    const targetRepoPath = activeWatchedRepoPath;
    let cancelled = false;
    void ipc
      .workspaceWatchStart(targetRepoPath)
      .then((status) => {
        if (cancelled) return;
        const last = status?.watchedPaths?.[status.watchedPaths.length - 1] ?? null;
        activeWatchedCanonicalRepoPathRef.current = last;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      void ipc.workspaceWatchStop(targetRepoPath).catch(() => {});
    };
  }, [activeWatchedRepoPath]);

  // Sync macOS / Desktop Dock badge with pending approvals + decisions + unread completions
  useEffect(() => {
    const badgeCount = pendingPermissions.length + decisionThreadIds.size + unfocusedCompletedCount;
    void ipc.desktopSetDockBadge(badgeCount).catch(() => {});
  }, [pendingPermissions.length, decisionThreadIds.size, unfocusedCompletedCount]);

  // Sync system Keep-Awake lock while agents are running
  useEffect(() => {
    const hasActiveRun = busyThreadIds.size > 0 || runningThreadIds.size > 0;
    const shouldHold = Boolean(extSettings.keepAwakeWhileRunning && hasActiveRun);
    void ipc.desktopSetKeepAwake(shouldHold).catch(() => {});
  }, [extSettings.keepAwakeWhileRunning, busyThreadIds.size, runningThreadIds.size]);

  // Fetch per-thread + engine-level ACP slash commands (prefills new draft sessions),
  // pre-scan local/workspace skills (`/skill:<name>`), plan entries, checkpoints & repo tree
  useEffect(() => {
    let cancelled = false;
    void ipc
      .getAcpSlashCommands(proj.id, leadEngine)
      .then((cmds) => {
        if (!cancelled && cmds.length > 0) {
          setAcpCommandsByThread((prev) => ({ ...prev, [proj.id]: cmds }));
          setAcpCommandsByEngine((prev) => ({ ...prev, [leadEngine]: cmds }));
        }
      })
      .catch(() => {});

    void ipc
      .getAcpPlan(proj.id)
      .then((entries) => {
        if (!cancelled && entries.length > 0) {
          setPlanEntriesByThread((prev) => ({ ...prev, [proj.id]: entries }));
        }
      })
      .catch(() => {});

    const repoCwd = proj.worktreePath || activeRepoObj?.path;
    if (repoCwd && proj.repo !== GLOBAL_SPACE_ID) {
      void ipc
        .checkpointList(repoCwd, proj.id)
        .then((ckpts) => {
          if (!cancelled) {
            setCheckpointsByThread((prev) => ({ ...prev, [proj.id]: ckpts }));
          }
        })
        .catch(() => {});
    }

    const baseRepoPath = resolveSafeWorkspaceScanPath(proj.repo, activeRepoObj?.path);
    const skillCacheKey = baseRepoPath ?? '__global__';
    if (!localSkillsByRepo[skillCacheKey]) {
      void ipc
        .listRulesAndSkills(baseRepoPath ?? null)
        .then((inv) => {
          if (cancelled) return;
          const mapped = ruleEntriesToSkillCandidates(inv.skills);
          setLocalSkillsByRepo((prev) => ({ ...prev, [skillCacheKey]: mapped }));
        })
        .catch(() => {});
    }

    if (baseRepoPath && !workspaceFilesByRepo[baseRepoPath]) {
      void ipc
        .workspaceListTree(baseRepoPath, 4, 400)
        .then((tree) => {
          if (cancelled) return;
          const flat = tree.nodes
            .filter((node) => !node.isDirectory)
            .map((node) => node.relativePath || node.name);
          setWorkspaceFilesByRepo((prev) => ({ ...prev, [baseRepoPath]: flat }));
        })
        .catch(() => {});
    }

    return () => {
      cancelled = true;
    };
  }, [proj.id, proj.repo, proj.worktreePath, leadEngine, activeRepoObj?.path]);

  // Listen to Wave 3A `SelectionCite` custom events to insert cited text/file-ranges into Composer
  useEffect(() => {
    if (typeof window === 'undefined') return undefined;
    const handleSelectionCite = (ev: Event) => {
      const composer = composerRef.current;
      if (!composer) return;
      const detail = (ev as CustomEvent<SelectionCiteDetail>).detail;
      if (!detail) return;
      const insertion = formatSelectionCiteInsertion(detail);
      if (!insertion) return;
      // Claim cancelable `keel:cite-to-composer` events so SelectionCiteToolbar does not also
      // fall through to its direct DOM bridge and double-insert the citation.
      if (ev.cancelable) {
        ev.preventDefault();
      }
      composer.appendText(insertion, '\n');
      requestAnimationFrame(() => composerRef.current?.focus());
    };
    for (const evtName of SELECTION_CITE_EVENTS) {
      window.addEventListener(evtName, handleSelectionCite);
    }
    return () => {
      for (const evtName of SELECTION_CITE_EVENTS) {
        window.removeEventListener(evtName, handleSelectionCite);
      }
    };
  }, []);

  // Refs for stable Composer mention callbacks (keeps React.memo(<Composer />) effective)
  const openPreviewFilesRef = useRef(openPreviewFiles);
  openPreviewFilesRef.current = openPreviewFiles;
  const activePreviewFileIdRef = useRef(activePreviewFileId);
  activePreviewFileIdRef.current = activePreviewFileId;
  const checkpointsByThreadRef = useRef(checkpointsByThread);
  checkpointsByThreadRef.current = checkpointsByThread;
  const projPtyMountedRef = useRef(proj.ptyMounted);
  projPtyMountedRef.current = proj.ptyMounted;

  // M2: Sync active PTY scrollback snapshots into thread `ptyLogs` before sending `@terminal`
  // Strictly skips busy threads (never races with `stream_json`), strips ANSI, caps tail <= 16KB / 200 lines,
  // and stores under a single key (zero duplicate array bloat).
  const syncActivePtySnapshotsToThread = useCallback(
    async (targetThread: ProjectRun) => {
      if (busyThreadsRef.current.has(targetThread.id) || targetThread.id.startsWith('draft-')) {
        return;
      }
      try {
        const list = await ipc.ptyList().catch(() => []);
        const matchingKeys = list
          .filter((p) => p.sessionKey.startsWith(`${targetThread.id}:`) || p.sessionKey === targetThread.id)
          .map((p) => p.sessionKey);
        for (const [k, mounted] of Object.entries(targetThread.ptyMounted ?? {})) {
          if (mounted) {
            const fullKey = k.includes(':') ? k : `${targetThread.id}:${k}`;
            if (!matchingKeys.includes(fullKey)) matchingKeys.push(fullKey);
          }
        }
        if (matchingKeys.length === 0) return;
        const nextLogs: Record<string, string[]> = { ...(targetThread.ptyLogs ?? {}) };
        let updated = false;
        const MAX_PTY_BYTES = 16 * 1024;
        for (const key of matchingKeys.slice(0, 4)) {
          const snap = await ipc.ptySnapshot(key).catch(() => null);
          if (snap && snap.trim()) {
            const cleaned = snap.replace(/\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, '');
            const tailRaw = cleaned.length > MAX_PTY_BYTES ? cleaned.slice(-MAX_PTY_BYTES) : cleaned;
            const lines = tailRaw.split(/\r?\n/).slice(-200);
            nextLogs[key] = lines;
            updated = true;
          }
        }
        if (updated && !busyThreadsRef.current.has(targetThread.id)) {
          setProjects((prev) =>
            prev.map((p) => (p.id === targetThread.id ? { ...p, ptyLogs: nextLogs } : p)),
          );
        }
      } catch {
        // Non-fatal; backend will fall back to existing `ptyLogs`
      }
    },
    [],
  );

  // M2: Debounced 25k-file backend search (`workspace_search_files`) with monotonic stale-response guard
  const handleSearchWorkspaceFiles = useCallback(
    (query: string) => {
      const baseRepoPath = resolveSafeWorkspaceScanPath(
        proj.repo,
        proj.worktreePath || activeRepoObj?.path,
      );
      if (!baseRepoPath) return;
      const reqSeq = ++workspaceFileSearchSeqRef.current;
      void ipc
        .workspaceSearchFiles(baseRepoPath, query, 60)
        .then((nodes) => {
          if (reqSeq !== workspaceFileSearchSeqRef.current) return;
          setSearchFileNodesByRepo((prev) => ({ ...prev, [baseRepoPath]: nodes }));
        })
        .catch(() => {});
    },
    [proj.repo, proj.worktreePath, activeRepoObj?.path],
  );

  // M2: Symbol lookup (`workspace_file_symbols`) with monotonic stale-response guard & stable ref deps
  const handleSearchWorkspaceSymbols = useCallback(
    (targetFilePath: string | null, _query: string) => {
      const baseRepoPath = resolveSafeWorkspaceScanPath(
        proj.repo,
        proj.worktreePath || activeRepoObj?.path,
      );
      const activePreview = openPreviewFilesRef.current.find(
        (f) => f.id === activePreviewFileIdRef.current,
      );
      const rawPath = targetFilePath || activePreview?.data?.path || activePreview?.requestPath || null;
      if (!rawPath) return;
      const resolvedPath =
        baseRepoPath && !rawPath.startsWith('/') && !rawPath.startsWith('~')
          ? `${baseRepoPath.replace(/\/+$/, '')}/${rawPath.replace(/^\/+/, '')}`
          : rawPath;
      const relDisplay =
        baseRepoPath && resolvedPath.startsWith(baseRepoPath)
          ? resolvedPath.slice(baseRepoPath.length).replace(/^\/+/, '')
          : rawPath;
      const reqSeq = ++workspaceSymbolSearchSeqRef.current;
      const targetTid = proj.id;
      void ipc
        .workspaceFileSymbols(resolvedPath, baseRepoPath ?? null)
        .then((syms) => {
          if (reqSeq !== workspaceSymbolSearchSeqRef.current) return;
          setSymbolResultsByThread((prev) => ({
            ...prev,
            [targetTid]: syms.map((symbol) => ({ filePath: relDisplay, symbol })),
          }));
        })
        .catch(() => {});
    },
    [proj.id, proj.repo, proj.worktreePath, activeRepoObj?.path],
  );

  // M2: Lazy-load recent 20 Git commits on demand (in-flight dedup, 30s TTL cache, truncation-safe reflog)
  const handleRequestRecentCommits = useCallback(() => {
    const repoCwd = proj.worktreePath || activeRepoObj?.path;
    if (!repoCwd || proj.repo === GLOBAL_SPACE_ID) return;
    const cached = recentCommitsByRepoRef.current[repoCwd];
    if (cached && Date.now() - cached.fetchedAt < 30_000 && cached.commits.length > 0) return;
    if (recentCommitsInFlightRef.current.has(repoCwd)) return;
    recentCommitsInFlightRef.current.add(repoCwd);
    const targetTid = proj.id;
    const mainRepoPath = activeRepoObj?.path;

    void (async () => {
      try {
        const merged: MentionCommitCandidate[] = [];
        const seen = new Set<string>();
        const pushUnique = (c: MentionCommitCandidate) => {
          const short = (c.shortSha || c.sha.slice(0, 7)).toLowerCase();
          if (!short || /^0+$/.test(short) || seen.has(short)) return;
          seen.add(short);
          merged.push({ ...c, shortSha: short });
        };

        // 1. Read non-truncated reflog (if `.git/logs/HEAD` > 512KB head-truncated, fall back to smaller
        //    per-branch reflog `.git/logs/refs/heads/<branch>` + live branch HEADs so we NEVER serve ancient history)
        const tryParseReflog = async (reflogPath: string, baseDir: string): Promise<boolean> => {
          const res = await ipc.readLocalFile(reflogPath, baseDir).catch(() => null);
          if (res?.content && !res.truncated) {
            for (const c of parseGitReflogCommits(res.content, 20)) {
              pushUnique(c);
            }
            return merged.length > 0;
          }
          return false;
        };

        let parsedFreshReflog = await tryParseReflog('.git/logs/HEAD', repoCwd);
        if (!parsedFreshReflog) {
          // Worktree `.git` file (`gitdir: ...`) or per-branch reflog fallback
          let gitDirBase: string | null = null;
          const dotGit = await ipc.readLocalFile('.git', repoCwd).catch(() => null);
          const gitdirMatch = dotGit?.content ? /gitdir:\s*(.+)/i.exec(dotGit.content) : null;
          if (gitdirMatch?.[1]) {
            gitDirBase = gitdirMatch[1].trim();
            parsedFreshReflog = await tryParseReflog(`${gitDirBase}/logs/HEAD`, repoCwd);
          }
          if (!parsedFreshReflog) {
            const headRes = await ipc
              .readLocalFile(gitDirBase ? `${gitDirBase}/HEAD` : '.git/HEAD', repoCwd)
              .catch(() => null);
            const refMatch = headRes?.content ? /^ref:\s*(refs\/heads\/[^\s]+)/m.exec(headRes.content) : null;
            if (refMatch?.[1]) {
              const branchRef = refMatch[1].trim();
              parsedFreshReflog = await tryParseReflog(`.git/logs/${branchRef}`, repoCwd);
              if (!parsedFreshReflog && mainRepoPath && mainRepoPath !== repoCwd) {
                parsedFreshReflog = await tryParseReflog(`.git/logs/${branchRef}`, mainRepoPath);
              }
            }
          }
        }

        // 2. Always supplement with live branch HEADs (current branch first) & recent checkpoints
        const branches = await ipc.gitListBranches(repoCwd).catch(() => []);
        const sortedBranches = [...branches].sort((a, b) => Number(b.isCurrent) - Number(a.isCurrent));
        for (const b of sortedBranches) {
          if (b.headOid && b.lastCommitSubject) {
            pushUnique({
              sha: b.headOid,
              shortSha: b.headOid.slice(0, 7),
              message: `${b.lastCommitSubject} (${b.name})`,
            });
          }
        }
        for (const ckpt of checkpointsByThreadRef.current[targetTid] ?? []) {
          if (ckpt.commitOid) {
            pushUnique({
              sha: ckpt.commitOid,
              shortSha: ckpt.commitOid.slice(0, 7),
              message: ckpt.label,
              date: ckpt.createdAt?.slice(0, 10),
            });
          }
        }

        setRecentCommitsByRepo((prev) => ({
          ...prev,
          [repoCwd]: { fetchedAt: Date.now(), commits: merged.slice(0, 20) },
        }));
      } finally {
        recentCommitsInFlightRef.current.delete(repoCwd);
      }
    })();
  }, [proj.id, proj.repo, proj.worktreePath, activeRepoObj?.path]);

  // M2: Populate active PTY terminal candidates + 1-line tail preview (3s TTL + in-flight dedup)
  const handleRequestActiveTerminals = useCallback(() => {
    const tid = proj.id;
    const lastFetched = activeTerminalsFetchedAtRef.current.get(tid) ?? 0;
    if (Date.now() - lastFetched < 3_000) return;
    if (activeTerminalsInFlightRef.current.has(tid)) return;
    activeTerminalsInFlightRef.current.add(tid);
    const fallbackCwd = proj.worktreePath || activeRepoObj?.path || undefined;

    void (async () => {
      try {
        const list = await ipc.ptyList().catch(() => []);
        const matching = list.filter(
          (p) => p.sessionKey.startsWith(`${tid}:`) || p.sessionKey === tid,
        );
        const candidates: MentionTerminalCandidate[] = [];
        for (const info of matching) {
          const snap = await ipc.ptySnapshot(info.sessionKey).catch(() => null);
          const cleanLines = (snap ?? '')
            .replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, '')
            .split(/\r?\n/)
            .map((l) => l.trim())
            .filter(Boolean);
          const lastLine = cleanLines[cleanLines.length - 1] ?? '';
          const slot = info.sessionKey.includes(':')
            ? info.sessionKey.slice(info.sessionKey.indexOf(':') + 1)
            : info.sessionKey;
          candidates.push({
            id: slot,
            label: slot === 'main' ? 'Shell #1 (main)' : `Shell (${slot})`,
            cwd: info.cwd,
            preview: lastLine.slice(0, 96) || info.cwd,
            byteSize: snap ? Math.min(16 * 1024, snap.length) : 0,
          });
        }
        // Fallback to `proj.ptyMounted` keys when running in browser preview
        if (candidates.length === 0) {
          for (const [k, mounted] of Object.entries(projPtyMountedRef.current ?? {})) {
            if (!mounted) continue;
            const slot = k.includes(':') ? k.slice(k.indexOf(':') + 1) : k;
            if (candidates.some((c) => c.id === slot)) continue;
            candidates.push({
              id: slot,
              label: slot === 'main' ? 'Shell #1 (main)' : `Shell (${slot})`,
              cwd: fallbackCwd,
              preview: '活跃终端会话',
            });
          }
        }
        activeTerminalsFetchedAtRef.current.set(tid, Date.now());
        setTerminalsByThread((prev) => ({ ...prev, [tid]: candidates }));
      } finally {
        activeTerminalsInFlightRef.current.delete(tid);
      }
    })();
  }, [proj.id, proj.worktreePath, activeRepoObj?.path]);

  // Wave 3B: Queued message backfill editing callbacks moved below `visibleQueuedCards` to avoid TDZ.

  const handleOpenExternalUrl = useCallback(
    (url: string) => {
      const clean = url.trim();
      if (!clean) return;
      void openExternalUrl(clean).catch((err) => {
        notify(`打开外部链接失败：${String(err)}`, 'amber');
      });
    },
    [notify],
  );

  const handleRenameThread = useCallback((threadId: string, nextTitle: string) => {
    const clean = nextTitle.trim();
    if (!clean) return;
    setProjects((prev) =>
      prev.map((p) => (p.id === threadId ? { ...p, slug: clean, titleSource: 'user' } : p)),
    );
    if (!threadId.startsWith('draft-')) {
      void ipc
        .patchThreadUiMeta(threadId, { slug: clean, titleSource: 'user' })
        .catch(() => {});
    }
    notify(`对话已重命名为「${clean}」`, 'emerald');
  }, []);

  const handleTogglePinThread = useCallback(
    async (threadId: string) => {
      const current = threadFlags[threadId];
      const nextPinned = !current?.pinned;
      try {
        const updated = await ipc.setThreadFlags(threadId, nextPinned, undefined);
        setThreadFlags((prev) => ({ ...prev, [threadId]: updated }));
        notify(nextPinned ? '已置顶对话' : '已取消置顶', 'emerald');
      } catch (err) {
        notify(`更新置顶状态失败：${String(err)}`, 'amber');
      }
    },
    [threadFlags],
  );

  const handleToggleArchiveThread = useCallback(
    async (threadId: string) => {
      const current = threadFlags[threadId];
      const nextArchived = !current?.archived;
      try {
        const updated = await ipc.setThreadFlags(threadId, undefined, nextArchived);
        setThreadFlags((prev) => ({ ...prev, [threadId]: updated }));
        notify(nextArchived ? '已归档对话' : '已取消归档', 'emerald');
      } catch (err) {
        notify(`更新归档状态失败：${String(err)}`, 'amber');
      }
    },
    [threadFlags],
  );

  const handleExportThread = useCallback(
    async (threadId: string, format: ThreadExportFormat) => {
      const target = projectsRef.current.find((p) => p.id === threadId);
      const repoName = target ? reposRef.current.find((r) => r.id === target.repo)?.name : undefined;
      try {
        const doc = await ipc.exportThreadDocument(threadId, format);
        const blob = new Blob([doc.content], {
          type: format === 'json' ? 'application/json;charset=utf-8' : 'text/markdown;charset=utf-8',
        });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = doc.filename || `keel-${threadId}.${format === 'json' ? 'json' : 'md'}`;
        document.body.appendChild(a);
        a.click();
        document.body.removeChild(a);
        URL.revokeObjectURL(url);
        notify(`已导出 ${a.download}`, 'emerald');
      } catch {
        if (target) {
          const payload = downloadThreadExport(target, format, repoName);
          notify(`已导出 ${payload.filename}`, 'emerald');
        } else {
          notify('导出对话失败', 'amber');
        }
      }
    },
    [],
  );

  const handleCompactContext = useCallback(
    async (focus?: string, overrideThreadId?: string) => {
      const targetTid = overrideThreadId ?? proj.id;
      const targetProj = overrideThreadId
        ? projectsRef.current.find((p) => p.id === targetTid)
        : projectsRef.current.find((p) => p.id === targetTid) ?? proj;
      if (!targetProj || targetProj.id.startsWith('draft-') || targetProj.stream.length === 0) {
        if (!overrideThreadId) {
          notify('当前会话暂无可压缩的历史上下文', 'amber');
        }
        return;
      }
      if (busyThreadsRef.current.has(targetTid)) {
        setPendingAutoCompactByThread((prev) => ({
          ...prev,
          [targetTid]: { focus: focus?.trim() || undefined },
        }));
        notify('当前回复尚未完成，已预约本轮结束后自动压缩上下文', 'emerald');
        return;
      }
      setCompactingThreadId(targetTid);
      try {
        const targetEngine = targetProj.acpEngine ?? leadEngine;
        const targetCustomAgentId = targetTid === proj.id ? (activeCustomAgent?.id ?? null) : null;
        const trimmedFocus = focus?.trim();
        const threadCommands =
          acpCommandsByThread[targetTid] ?? acpCommandsByEngine[targetEngine] ?? [];
        const supportsNativeCompact =
          (!targetCustomAgentId && (targetEngine === 'AGY' || targetEngine === 'CLAUDE')) ||
          threadCommands.some(
            (cmd) => cmd.name.replace(/^\/+/, '').trim().toLowerCase() === 'compact',
          );
        const promptText = supportsNativeCompact
          ? trimmedFocus
            ? `/compact ${trimmedFocus}`
            : '/compact'
          : trimmedFocus
          ? `请重点围绕「${trimmedFocus}」压缩总结目前对话的关键上下文、已完成修改、未决问题与下一步计划，以便在更精简的上下文窗口中继续推进。`
          : '请压缩总结目前对话的关键上下文、已完成修改、未决问题与下一步计划，以便在更精简的上下文窗口中继续推进。';
        await dispatchAcpPromptTurn({
          threadId: targetProj.id,
          repoId: targetProj.repo,
          text: promptText,
          engine: targetEngine,
          customAgentId: targetCustomAgentId,
          initialThread: targetProj,
        });
      } finally {
        setCompactingThreadId((cur) => (cur === targetTid ? null : cur));
      }
    },
    [acpCommandsByEngine, acpCommandsByThread, activeCustomAgent, leadEngine, proj],
  );
  handleCompactContextRef.current = handleCompactContext;

  const handleAlwaysAllowPermission = useCallback(
    async (ev: AcpPermissionRequestEvent) => {
      const rawDesc = (ev.description || '').trim();
      const rawTitle = (ev.title || '').trim();
      let matchKind: 'command_prefix' | 'tool_name' = 'tool_name';
      let pattern = rawTitle || 'tool';
      const cmdCandidate = rawDesc.split('\n')[0]?.trim() || rawTitle;
      const cmdTokens = cmdCandidate.replace(/^[$>]\s*/, '').split(/\s+/).filter(Boolean);
      if (cmdTokens.length >= 1 && /^[a-z0-9_./-]+$/i.test(cmdTokens[0]) && rawDesc.length > 0) {
        matchKind = 'command_prefix';
        pattern = cmdTokens.slice(0, Math.min(2, cmdTokens.length)).join(' ');
      }
      try {
        await ipc.upsertPermissionRule({
          scope: activeRepo !== GLOBAL_SPACE_ID ? 'repo' : 'global',
          repoId: activeRepo !== GLOBAL_SPACE_ID ? activeRepo : null,
          action: 'allow',
          matchKind,
          pattern,
          note: `一键允许：${rawTitle || pattern}`,
        });
        notify(`已添加永久允许规则：${pattern}`, 'emerald');
      } catch (err) {
        notify(`保存权限规则失败：${String(err)}`, 'amber');
      }
      const allowOpt =
        ev.options.find((o) => /allow|approve|yes|允许|通过/i.test(`${o.id} ${o.label}`)) ??
        ev.options[0];
      if (allowOpt) {
        await handleRespondPermission(ev, allowOpt.id, allowOpt.label);
      }
    },
    [activeRepo],
  );

  const handleRetryTurn = useCallback(
    async (turnId: string, overrideEngine?: EngineId) => {
      if (busyThreadsRef.current.has(proj.id)) {
        notify('当前回复尚未完成，请先停止后再重试', 'amber');
        return;
      }
      const idx = proj.stream.findIndex((s) => s.id === turnId);
      if (idx < 0) return;
      let userPromptText: string | null = null;
      let userMention: string | null | undefined = null;
      let userAttachments: PromptAttachment[] | undefined = undefined;
      for (let i = idx; i >= 0; i -= 1) {
        const cur = proj.stream[i];
        if (cur.type === 'user') {
          userPromptText = cur.text;
          userMention = cur.mention;
          userAttachments = cur.attachments;
          break;
        }
      }
      if (!userPromptText) {
        notify('未找到对应的用户输入，无法重试', 'amber');
        return;
      }
      const targetEng = overrideEngine ?? leadEngine;
      if (overrideEngine && overrideEngine !== leadEngine) {
        configSwitchSeqByThreadRef.current[proj.id] =
          (configSwitchSeqByThreadRef.current[proj.id] ?? 0) + 1;
        const nextSelection = updateSelectionForEngineSwitch(
          threadComposerOverridesRef.current[proj.id],
          overrideEngine,
        );
        applyThreadComposerOverride(proj.id, nextSelection);
        setActiveCustomAgentId(null);
        setLeadEngine(overrideEngine);
      }
      await dispatchAcpPromptTurn({
        threadId: proj.id,
        repoId: proj.repo,
        text: userPromptText,
        mention: userMention,
        engine: targetEng,
        customAgentId: overrideEngine ? null : activeCustomAgent?.id ?? null,
        attachments: userAttachments,
        initialThread: proj,
      });
    },
    [activeCustomAgent?.id, applyThreadComposerOverride, leadEngine, proj],
  );

  const handleEditResendTurn = useCallback((_turnId: string, text: string) => {
    composerRef.current?.setDraft(text);
    requestAnimationFrame(() => {
      composerRef.current?.select();
    });
    notify('已载入输入框，修改后按回车发送', 'emerald');
  }, []);

  const handleForkTurn = useCallback(
    async (turnId: string) => {
      const idx = proj.stream.findIndex((s) => s.id === turnId);
      if (idx < 0) return;
      const forkedStream = proj.stream.slice(0, idx + 1);
      const forkId = `fork-${Date.now()}`;
      const forkSlug = `${proj.slug} · 分支`;
      const forkedThread: ProjectRun = {
        ...proj,
        id: forkId,
        slug: forkSlug,
        stream: forkedStream,
        acpSessionId: undefined,
      };
      try {
        await ipc.createThread({
          id: forkId,
          slug: forkSlug,
          repo: proj.repo,
          titleSource: 'user',
          threadSource: proj.threadSource ?? undefined,
          delegatedAgentHandle: proj.delegatedAgentHandle ?? undefined,
        });
        for (const item of forkedStream) {
          await ipc.appendStreamItem(forkId, item);
        }
        await ipc
          .patchThreadUiMeta(forkId, {
            ambient: proj.ambient,
            testsLabel: proj.testsLabel || null,
            worktreePath: proj.worktreePath ?? null,
            branchName: proj.branchName ?? null,
            threadSource: proj.threadSource ?? null,
            delegatedAgentHandle: proj.delegatedAgentHandle ?? null,
          })
          .catch(() => {});
        // Seed pagination metadata before activating `forkId` so `loadThreadStream` never caches totalCount=0 mid-persist
        setStreamPageMetaByThread((prev) => ({
          ...prev,
          [forkId]: {
            hasMore: false,
            oldestSeq: forkedStream.length > 0 ? 1 : null,
            totalCount: forkedStream.length,
            loading: false,
          },
        }));
        setProjects((prev) => [forkedThread, ...prev]);
        setActiveProjId(forkId);
        setMainView('chat');
        const forkSession = await ipc.forkAcpSession(proj.id, forkId).catch(() => null);
        if (forkSession?.acpSessionId) {
          setProjects((prev) =>
            prev.map((p) =>
              p.id === forkId
                ? { ...p, acpSessionId: forkSession.acpSessionId, acpEngine: leadEngine }
                : p,
            ),
          );
        }
        notify(`已从该轮分叉创建新对话「${forkSlug}」`, 'emerald');
      } catch (err) {
        notify(`分叉保存遇到问题：${String(err)}`, 'amber');
      }
    },
    [activeRepoObj?.path, leadEngine, proj],
  );

  const handleOpenCheckpointRestore = useCallback(
    (checkpointId: string) => {
      const ckpts = checkpointsByThread[proj.id] ?? [];
      const found = ckpts.find((c) => c.checkpointId === checkpointId);
      if (!found) {
        notify('未找到对应的代码检查点记录', 'amber');
        return;
      }
      setRestoreCheckpointTarget({
        checkpointId: found.checkpointId,
        threadId: found.threadId,
        turnId: found.turnId,
        refName: found.refName,
        commitOid: found.commitOid,
        label: found.label,
        filesChanged: found.filesChanged,
        createdAt: found.createdAt,
      });
    },
    [checkpointsByThread, proj.id],
  );

  const refreshGitPopoverData = useCallback(async () => {
    const repoCwd = proj.worktreePath || activeRepoObj?.path;
    if (!repoCwd || proj.repo === GLOBAL_SPACE_ID) {
      setGitBranches([]);
      setGitWorktrees([]);
      setGitPopoverSummary(undefined);
      return;
    }
    setGitPopoverLoading(true);
    try {
      const [branches, worktrees, scopedAll, scopedStaged, scopedUnstaged] = await Promise.all([
        ipc.gitListBranches(repoCwd).catch(() => []),
        ipc.worktreeRichStatus(repoCwd).catch(() => []),
        ipc.gitDiffScoped(repoCwd, 'all').catch(() => null),
        ipc.gitDiffScoped(repoCwd, 'staged').catch(() => null),
        ipc.gitDiffScoped(repoCwd, 'unstaged').catch(() => null),
      ]);
      setGitBranches(
        branches.map((b) => ({
          name: b.name,
          isCurrent: b.isCurrent,
          isRemote: b.isRemote,
          upstream: b.upstream,
          ahead: b.ahead,
          behind: b.behind,
          lastCommitSubject: b.lastCommitSubject,
        })),
      );
      setGitWorktrees(
        worktrees.map((w) => ({
          path: w.path,
          branch: w.branch,
          head: w.head,
          isMain: w.isMain,
          locked: w.locked,
          dirtyCount: w.dirtyCount,
          isDirty: w.dirtyCount > 0,
          ahead: w.ahead,
          behind: w.behind,
          prunable: w.prunable,
          statusSummary: w.dirtyCount > 0 ? `${w.dirtyCount} 项未提交` : '工作树干净',
        })),
      );
      if (scopedAll) {
        const stagedSet = new Set((scopedStaged?.files ?? []).map((f) => f.path));
        const untrackedSet = new Set(
          (scopedAll.fileMeta ?? []).filter((m) => m.isUntracked).map((m) => m.path),
        );
        setGitPopoverSummary({
          stagedCount: scopedStaged?.files.length ?? 0,
          unstagedCount: scopedUnstaged?.files.length ?? 0,
          untrackedCount: untrackedSet.size,
          totalAdd: scopedAll.totalAdd,
          totalDel: scopedAll.totalDel,
          changedFiles: scopedAll.files.map((f) => ({
            path: f.path,
            add: f.add,
            del: f.del,
            staged: stagedSet.has(f.path),
            untracked: untrackedSet.has(f.path),
          })),
        });
      }
    } finally {
      setGitPopoverLoading(false);
    }
  }, [activeRepoObj?.path, proj.repo, proj.worktreePath]);

  useEffect(() => {
    if (gitPopoverOpen) {
      void refreshGitPopoverData();
    }
  }, [gitPopoverOpen, refreshGitPopoverData]);

  const handleJumpToSearchHit = useCallback(
    (threadId: string, msgIndex: number) => {
      const target = projectsRef.current.find((p) => p.id === threadId);
      if (!target) return;
      const targetRepo = reposRef.current.find((r) => r.id === target.repo);
      const visibleItems = filterVisibleStreamItems(target.stream, {
        artifacts: target.artifacts,
        globalAgents: globalAgentsRef.current,
        repoFirewall: Boolean(targetRepo?.firewall),
      });
      const rawTargetItem = target.stream[msgIndex];
      const mappedIdx = rawTargetItem
        ? visibleItems.findIndex((s) => s.id === rawTargetItem.id)
        : -1;
      const targetIdx =
        mappedIdx >= 0
          ? mappedIdx
          : Math.max(0, Math.min(msgIndex, visibleItems.length - 1));
      switchProject(target.id, target.repo);
      setMainView('chat');
      setGlobalSearchOpen(false);
      setTimeout(() => {
        if (streamListRef.current) {
          streamListRef.current.scrollToIndex(targetIdx, { align: 'center', behavior: 'smooth' });
          return;
        }
        const container = feedRef.current;
        if (!container) return;
        const msgEl = container.querySelector<HTMLElement>(`[data-msg-index="${targetIdx}"]`);
        msgEl?.scrollIntoView({ behavior: 'smooth', block: 'center' });
      }, 120);
    },
    [],
  );

  // AC-4: Do NOT double-project `delegate_task` child threads into `<NativeSubagentStrip />` —
  // delegated children already render as slim 30px inline `DelegationCard` rows + RightStage `子任务` tab.
  const combinedNativeSubagents = useMemo<NativeSubagentRun[]>(
    () => nativeSubagentsByThread[proj.id] ?? [],
    [nativeSubagentsByThread, proj.id],
  );

  const activeThreadCheckpointsByTurnId = useMemo(() => {
    const map = new Map<string, TurnCheckpointRecord>();
    for (const ckpt of checkpointsByThread[proj.id] ?? []) {
      if (ckpt.turnId) map.set(ckpt.turnId, ckpt);
    }
    return map;
  }, [checkpointsByThread, proj.id]);

  const activeRepoWorkspaceFiles = activeRepoObj?.path
    ? workspaceFilesByRepo[activeRepoObj.path] ?? []
    : [];

  const ensureMaterializedCurrentThread = async (titleSeed: string): Promise<ProjectRun> => {
    if (!isEphemeralDraft) return proj;
    const realId = `chat-${Date.now()}`;
    const cleanSeed = titleSeed.trim() || '新对话';
    const realSlug = cleanSeed.length > 16 ? `${cleanSeed.slice(0, 16)}…` : cleanSeed;
    const materialized = createEmptyDraftThread(activeRepo, realId);
    materialized.slug = realSlug;
    moveComposerDraft(proj.id, realId);
    setProjects((prev) => [materialized, ...prev]);
    setActiveProjId(realId);
    await ipc.createThread({ id: realId, slug: realSlug, repo: activeRepo }).catch(() => {});
    return materialized;
  };

  const handleDelegateChildTask = async (req: Omit<DelegateTaskRequest, 'parentThreadId'>) => {
    try {
      const parentThread = await ensureMaterializedCurrentThread(req.prompt || req.role || '子任务');
      const child = await ipc.delegateChildTask({
        ...req,
        parentThreadId: parentThread.id,
      });
      setProjects((prev) =>
        prev.some((p) => p.id === child.id)
          ? prev.map((p) => (p.id === child.id ? { ...p, ...child } : p))
          : [child, ...prev],
      );
      setSelectedChildThreadId(child.id);
      openRightTab('subthread');
      const resolvedEngine = req.engine ?? child.delegatedEngine ?? leadEngine;
      notify(
        `已委派子任务 @${child.slug.replace(/^@/, '')} (${ENGINE_META[resolvedEngine]?.name ?? resolvedEngine})`,
        'emerald',
      );
      scrollFeedToBottom(false);
    } catch (err) {
      notify(`委派子任务失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      throw err;
    }
  };

  const handleSendChildThreadMessage = async (childThreadId: string, text: string) => {
    try {
      const updated = await ipc.sendChildThreadMessage({ childThreadId, text, from: 'You' });
      setProjects((prev) =>
        prev.some((p) => p.id === updated.id)
          ? prev.map((p) => (p.id === updated.id ? { ...p, ...updated } : p))
          : [...prev, updated],
      );
    } catch (err) {
      notify(`发送子线程消息失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  };

  const handleReplyDelegatedQuestion = async (
    childThreadId: string,
    questionId: string,
    answer: string,
  ) => {
    try {
      const updated = await ipc.replyDelegatedQuestion({ childThreadId, questionId, answer });
      setProjects((prev) =>
        prev.some((p) => p.id === updated.id)
          ? prev.map((p) => (p.id === updated.id ? { ...p, ...updated } : p))
          : [...prev, updated],
      );
      notify('已回复子线程，继续执行', 'emerald');
    } catch (err) {
      notify(`回复失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  };

  const handleCancelDelegatedChild = (childThreadId: string) => {
    const target = projectsRef.current.find((p) => p.id === childThreadId);
    const label = target?.slug ? `@${target.slug.replace(/^@/, '')}` : '该子任务';
    setConfirmState({
      title: `停止子任务 ${label}？`,
      description: '将中断该子线程当前正在进行的执行，后续需手动发消息才会继续。',
      confirmLabel: '确认停止',
      onConfirm: async () => {
        markThreadCancelling(childThreadId);
        try {
          const updated = await ipc.cancelDelegatedChild(childThreadId);
          setProjects((prev) =>
            prev.map((p) => (p.id === updated.id ? { ...p, ...updated } : p)),
          );
          notify('已停止子任务', 'amber');
        } catch (err) {
          notify(`停止子任务失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        }
      },
    });
  };

  const handleStopAllDelegatedChildren = () => {
    const activeChildren = activeChildThreads.filter(
      (c) => c.delegatedStatus === 'running' || c.delegatedStatus === 'waiting_reply',
    );
    setConfirmState({
      title:
        activeChildren.length > 0
          ? `停止全部 ${activeChildren.length} 个运行中的子任务？`
          : '停止当前所有子任务？',
      description: '将立即中断当前父对话及全部活跃子线程的执行，未完成的产出不会自动继续。',
      confirmLabel: '确认全部停止',
      onConfirm: () => {
        performCancelAcpSession(activeLiveSessionId ?? '', proj.id);
        for (const child of activeChildren) {
          markThreadCancelling(child.id);
          void ipc.cancelDelegatedChild(child.id).catch(() => {});
        }
        notify('已停止父对话与运行中的子任务', 'amber');
      },
    });
  };

  const handleHandoffThread = async (req: Omit<HandoffThreadRequest, 'sourceThreadId'>) => {
    try {
      const sourceThread = await ensureMaterializedCurrentThread(req.goal);
      const created = await ipc.handoffThread({
        ...req,
        sourceThreadId: sourceThread.id,
      });
      setProjects((prev) =>
        prev.some((p) => p.id === created.id)
          ? prev.map((p) => (p.id === created.id ? { ...p, ...created } : p))
          : [created, ...prev],
      );
      setActiveCustomAgentId(null);
      if (req.engine) {
        setLeadEngine(req.engine);
      }
      switchProject(created.id, created.repo);
      notify(`已交接到新线程：${created.slug}`, 'emerald');
    } catch (err) {
      notify(`交接失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      throw err;
    }
  };

  const handleOpenChildInSide = (childThreadId: string) => {
    setSelectedChildThreadId(childThreadId);
    openRightTab('subthread');
  };

  const handleOpenChildInMain = (childThreadId: string) => {
    const target = projectsRef.current.find((p) => p.id === childThreadId);
    if (!target) return;
    setSelectedChildThreadId(childThreadId);
    switchProject(target.id, target.repo);
  };

  const handleOpenChildDiff = async (child: ProjectRun) => {
    const childRepoPath =
      child.worktreePath ||
      (child.repo && child.repo !== GLOBAL_SPACE_ID
        ? repos.find((r) => r.id === child.repo)?.path ?? null
        : null);
    if (childRepoPath) {
      setRefreshingDiff(true);
      try {
        const res = await ipc.gitDiffSummary(childRepoPath);
        if (res.files.length > 0) {
          setProjects((prev) =>
            prev.map((p) => (p.id === child.id ? { ...p, files: res.files, activeFileIdx: 0 } : p)),
          );
        }
      } catch {
        // Keep existing files if git diff fails
      } finally {
        setRefreshingDiff(false);
      }
      switchProject(child.id, child.repo);
      openRightTab('review');
    } else {
      await handleRefreshGitDiff();
      openRightTab('review');
    }
  };

  const applyQueueSnapshot = useCallback((threadId: string, snap: ThreadQueueSnapshot) => {
    setQueueSnapshotsByThread((prev) => {
      const merged = mergeQueueSnapshot(prev[threadId], snap);
      return merged === prev[threadId] ? prev : { ...prev, [threadId]: merged };
    });
  }, []);

  const handleSendQueuedNow = useCallback(
    async (threadId: string, messageId: string, mode: QueuedSendNowMode) => {
      try {
        const snap = await ipc.sendQueuedMessageNow(threadId, messageId, mode);
        applyQueueSnapshot(threadId, snap);
      } catch (err) {
        notify(String(err).replace(/^Error:\s*/, '') || '发送排队消息失败', 'amber');
      }
    },
    [applyQueueSnapshot],
  );

  const handleSendAllQueued = useCallback(
    async (threadId: string, expectedRevision: number, messageIds: string[]) => {
      try {
        const res = await ipc.sendAllQueuedMessages({
          threadId,
          expectedRevision,
          messageIds,
        });
        applyQueueSnapshot(threadId, res.snapshot);
        if (!res.ok) {
          notify(describeBatchBlockReason(res.blockReason) ?? '当前暂不可合并发送', 'amber');
        }
      } catch (err) {
        notify(String(err).replace(/^Error:\s*/, '') || '合并发送失败', 'amber');
      }
    },
    [applyQueueSnapshot],
  );

  const handleResumeThreadQueue = useCallback(
    async (threadId: string) => {
      try {
        const snap = await ipc.resumeThreadQueue(threadId);
        applyQueueSnapshot(threadId, snap);
      } catch (err) {
        notify(String(err).replace(/^Error:\s*/, '') || '恢复队列失败', 'amber');
      }
    },
    [applyQueueSnapshot],
  );

  const handleClearThreadQueue = useCallback(
    async (threadId: string) => {
      try {
        const activeEdit = editingQueuedByThreadRef.current[threadId];
        const snap = await ipc.clearThreadQueue(threadId);
        applyQueueSnapshot(threadId, snap);
        if (activeEdit) {
          setEditingQueuedByThread((prev) => {
            if (!prev[threadId]) return prev;
            const next = { ...prev };
            delete next[threadId];
            return next;
          });
          setComposerDraftText(threadId, activeEdit.draftBackup);
          if (activeResolvedProjIdRef.current === threadId) {
            composerRef.current?.setDraft(activeEdit.draftBackup);
          }
        }
      } catch (err) {
        notify(String(err).replace(/^Error:\s*/, '') || '清空队列失败', 'amber');
      }
    },
    [applyQueueSnapshot],
  );

  const handleDeleteQueuedCard = useCallback(
    async (threadId: string, messageId: string) => {
      try {
        const activeEdit = editingQueuedByThreadRef.current[threadId];
        const snap = await ipc.deleteQueuedMessage(threadId, messageId);
        applyQueueSnapshot(threadId, snap);
        if (activeEdit && activeEdit.card.id === messageId) {
          setEditingQueuedByThread((prev) => {
            if (!prev[threadId]) return prev;
            const next = { ...prev };
            delete next[threadId];
            return next;
          });
          setComposerDraftText(threadId, activeEdit.draftBackup);
          if (activeResolvedProjIdRef.current === threadId) {
            composerRef.current?.setDraft(activeEdit.draftBackup);
          }
        }
      } catch (err) {
        notify(String(err).replace(/^Error:\s*/, '') || '移除排队消息失败', 'amber');
      }
    },
    [applyQueueSnapshot],
  );

  const handleMoveQueuedCard = useCallback(
    async (
      threadId: string,
      messageId: string,
      beforeId?: string | null,
      afterId?: string | null,
    ) => {
      try {
        const snap = await ipc.moveQueuedMessage({
          threadId,
          messageId,
          beforeId: beforeId ?? null,
          afterId: afterId ?? null,
        });
        applyQueueSnapshot(threadId, snap);
      } catch (err) {
        notify(String(err).replace(/^Error:\s*/, '') || '调整顺序失败', 'amber');
      }
    },
    [applyQueueSnapshot],
  );

  const handleManageQueuedEditLease = useCallback(
    async (
      threadId: string,
      messageId: string,
      editorId: string,
      action: 'acquire' | 'renew' | 'release',
      expectedFingerprint?: string,
    ) => {
      const res = await ipc.manageQueuedEditLease({
        threadId,
        messageId,
        editorId,
        action,
        expectedFingerprint: expectedFingerprint ?? null,
      });
      applyQueueSnapshot(threadId, res.snapshot);
      return { ok: res.ok, reason: res.reason };
    },
    [applyQueueSnapshot],
  );

  const handleSaveQueuedEdit = useCallback(
    async (
      threadId: string,
      messageId: string,
      expectedFingerprint: string,
      text: string,
      attachments: PromptAttachment[],
      editorId: string,
    ) => {
      const res = await ipc.updateQueuedMessage({
        threadId,
        messageId,
        expectedFingerprint,
        text,
        attachments: attachments.map(stripAttachmentPreviewForIpc),
        editorId,
      });
      applyQueueSnapshot(threadId, res.snapshot);
      return { updated: res.updated, conflictReason: res.conflictReason };
    },
    [applyQueueSnapshot],
  );

  // Global Agents & Memory Scope Handlers
  const handleCreateGlobalAgent = async (req: CreateGlobalAgentRequest) => {
    try {
      const created = await ipc.createGlobalAgent(req);
      setGlobalAgents((prev) => [created, ...prev]);
      notify(`已创建 ${created.handle}`, 'emerald');
    } catch {
      notify('创建智能体失败', 'amber');
    }
  };

  const handleSetAgentMemory = async (
    agent: GlobalAgent,
    patch: { memoryScope?: MemoryScope; memoryProjects?: 'all' | string[] },
  ) => {
    const nextScope = patch.memoryScope ?? agent.memoryScope;
    const nextProjects = patch.memoryProjects ?? agent.memoryProjects;
    setGlobalAgents((prev) =>
      prev.map((a) =>
        a.id === agent.id
          ? {
              ...a,
              memoryScope: nextScope,
              memoryProjects: nextProjects,
              globalMemoryEnabled: nextScope === 'global',
            }
          : a,
      ),
    );
    try {
      const updated = await ipc.updateGlobalAgent({
        id: agent.id,
        memoryScope: nextScope,
        memoryProjects: nextProjects,
        globalMemoryEnabled: nextScope === 'global',
      });
      setGlobalAgents((prev) => prev.map((a) => (a.id === agent.id ? updated : a)));
    } catch {
      notify('更新记忆范围失败', 'amber');
    }
  };

  const handleToggleAgentMemProject = async (agent: GlobalAgent, repoId: string) => {
    const cur = agent.memoryProjects === 'all' ? [] : agent.memoryProjects;
    const next = cur.includes(repoId) ? cur.filter((r) => r !== repoId) : [...cur, repoId];
    await handleSetAgentMemory(agent, { memoryProjects: next.length === 0 ? 'all' : next });
  };

  const handleDeleteGlobalAgent = (agent: GlobalAgent) => {
    setConfirmState({
      title: `删除智能体 ${agent.handle}？`,
      description: `将永久移除「${agent.name}」的配置与本地 TOML 文件，无法撤销。`,
      confirmLabel: '确认删除',
      onConfirm: async () => {
        try {
          await ipc.deleteGlobalAgent(agent.id);
          setGlobalAgents((prev) => prev.filter((a) => a.id !== agent.id));
          notify(`已删除 ${agent.handle}`, 'emerald');
        } catch {
          notify('删除失败', 'amber');
        }
      },
    });
  };

  const handleDeleteMemory = async (memoryId: string, toastMsg?: string) => {
    setGlobalAgents((prev) =>
      prev.map((a) => ({
        ...a,
        memoryItems: a.memoryItems.filter((m) => m.id !== memoryId),
      })),
    );
    try {
      await ipc.deleteMemory(memoryId);
    } catch {
      // allow optimistic forget if item was seed-only
    }
    if (toastMsg) notify(toastMsg, 'emerald');
  };

  const updateStreamItem = (itemId: string, patch: Record<string, unknown>) => {
    updateProj((p) => ({
      ...p,
      stream: p.stream.map((it) => (it.id === itemId ? ({ ...it, ...patch } as StreamItem) : it)),
    }));
  };

  const handleToggleExtInstall = async (ext: KeelExtension) => {
    try {
      const updated = await ipc.toggleExtensionInstall(ext.id, !ext.installed);
      setExtensions((prev) => prev.map((x) => (x.id === ext.id ? updated : x)));
      void refreshExtensionDescriptors();
      notify(updated.installed ? `已启用 ${ext.name}` : `已停用 ${ext.name}`, 'emerald');
    } catch {
      notify('操作失败', 'amber');
    }
  };

  const applyExtensionDescriptorsList = useCallback((list: ExtensionDescriptor[]) => {
    setExtensionDescriptors(list);
    setExtensions(
      list.map((d) => ({
        id: d.id,
        name: d.name,
        category: (d.category as PluginCategory) || 'ADE 扩展',
        author: d.author,
        desc: d.desc,
        installed: d.installed,
        connected: d.connected ?? undefined,
        panelEnabled: d.panelEnabled ?? undefined,
        vendorLogo: (d.vendorLogo as KeelExtension['vendorLogo']) ?? null,
      })),
    );
  }, []);

  const refreshExtensionDescriptors = useCallback(async (): Promise<ExtensionDescriptor[]> => {
    try {
      const list = await ipc.extList();
      applyExtensionDescriptorsList(list);
      return list;
    } catch {
      return [];
    }
  }, [applyExtensionDescriptorsList]);

  const handleOpenExtensionSettings = useCallback((extId: string) => {
    setExtSettingsTargetId(extId);
  }, []);

  const handleRequestExtensionReconsent = useCallback((ext: ExtensionDescriptor) => {
    setExtConsentModal({
      descriptor: ext,
      mode: ext.installed ? 'reconsent' : 'initial',
      previousCapabilities: ext.grantedCapabilities,
    });
  }, []);

  const handleExecuteExtensionCommand = useCallback(
    async (ext: ExtensionDescriptor, cmd: ExtensionCommandSchema) => {
      const action = cmd.action ?? 'worker_command';
      if (action === 'open_stage_tab') {
        setMainView('chat');
        openRightTab(makeExtensionStageTab(ext.id));
        return;
      }
      if (action === 'open_settings') {
        setExtSettingsTargetId(ext.id);
        return;
      }
      try {
        await extRuntime.invokeWorkerCommand(ext.id, cmd.id);
      } catch (err) {
        notify(
          `执行扩展命令失败：${err instanceof Error ? err.message : String(err)}`,
          'amber',
        );
      }
    },
    [extRuntime, notify, openRightTab],
  );

  const handleReloadExtension = useCallback(
    async (extId: string): Promise<'reloaded' | 'reconsent' | 'failed'> => {
      try {
        // Backend `ext_reload` emits `ext:reloaded`, which drives worker restart,
        // descriptor refresh, and panel revision rotation cleanly as a single source of truth.
        const res = await ipc.extReload(extId);
        if (res.reconsentRequired) {
          notify(`扩展「${res.descriptor.name}」权限已变更，请重新确认授权`, 'amber');
          return 'reconsent';
        }
        notify(`已热重载扩展「${res.descriptor.name}」`, 'emerald');
        return 'reloaded';
      } catch (err) {
        notify(
          `重新加载扩展失败：${err instanceof Error ? err.message : String(err)}`,
          'amber',
        );
        return 'failed';
      }
    },
    [notify],
  );

  const handleReloadAllEnabledExtensions = useCallback(async () => {
    const targets = extensionDescriptors.filter(
      (ext) => ext.sourceKind !== 'builtin' && ext.installed,
    );
    if (targets.length === 0) {
      notify('当前没有已启用的外部扩展', 'amber');
      return;
    }
    let reloaded = 0;
    let reconsentCount = 0;
    for (const ext of targets) {
      const outcome = await handleReloadExtension(ext.id);
      if (outcome === 'reloaded') reloaded += 1;
      else if (outcome === 'reconsent') reconsentCount += 1;
    }
    if (reloaded > 1 || (reloaded > 0 && reconsentCount > 0)) {
      notify(
        reconsentCount > 0
          ? `已热重载 ${reloaded} 个扩展，另有 ${reconsentCount} 个权限变更待重授权`
          : `已完成 ${reloaded} 个已启用扩展的热重载`,
        reconsentCount > 0 ? 'amber' : 'emerald',
      );
    }
  }, [extensionDescriptors, handleReloadExtension, notify]);

  const handleLinkExtensionDevDir = useCallback(async () => {
    const picked = await ipc.pickExtensionDevDir();
    if (!picked) return;
    try {
      const linked = await ipc.extLinkDevDir(picked);
      await refreshExtensionDescriptors();
      if (needsCapabilityConsent(linked)) {
        setExtConsentModal({ descriptor: linked, mode: 'initial' });
      }
      notify(`已挂载开发目录扩展「${linked.name}」`, 'emerald');
    } catch (err) {
      notify(
        `加载开发目录失败：${err instanceof Error ? err.message : String(err)}`,
        'amber',
      );
    }
  }, [notify, refreshExtensionDescriptors]);

  const handleInstallExtensionArchive = useCallback(async () => {
    const picked = await ipc.pickExtensionArchive();
    if (!picked) return;
    try {
      const installed = await ipc.extInstallArchive(picked);
      await refreshExtensionDescriptors();
      if (needsCapabilityConsent(installed)) {
        setExtConsentModal({ descriptor: installed, mode: 'initial' });
      }
      notify(`已导入离线扩展包「${installed.name}」`, 'emerald');
    } catch (err) {
      notify(
        `导入 .keel-ext 失败：${err instanceof Error ? err.message : String(err)}`,
        'amber',
      );
    }
  }, [notify, refreshExtensionDescriptors]);

  const handleToggleExternalExtension = useCallback(
    async (desc: ExtensionDescriptor) => {
      if (desc.installed && !needsCapabilityConsent(desc)) {
        try {
          await ipc.extToggle({ extId: desc.id, installed: false, approveCapabilities: false });
          closeRightTab(makeExtensionStageTab(desc.id));
          await refreshExtensionDescriptors();
          notify(`已停用 ${desc.name}`, 'emerald');
        } catch (err) {
          notify(`停用扩展失败：${err instanceof Error ? err.message : String(err)}`, 'amber');
        }
        return;
      }

      if (needsCapabilityConsent(desc)) {
        setExtConsentModal({
          descriptor: desc,
          mode: desc.installed ? 'reconsent' : 'initial',
          previousCapabilities: desc.grantedCapabilities,
        });
        return;
      }

      try {
        await ipc.extToggle({ extId: desc.id, installed: true, approveCapabilities: false });
        await refreshExtensionDescriptors();
        notify(`已启用 ${desc.name}`, 'emerald');
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        if (msg.includes('ERR_CAPABILITY_RECONSENT_REQUIRED')) {
          setExtConsentModal({
            descriptor: desc,
            mode: 'reconsent',
            previousCapabilities: desc.grantedCapabilities,
          });
        } else {
          notify(`启用扩展失败：${msg}`, 'amber');
        }
      }
    },
    [closeRightTab, notify, refreshExtensionDescriptors],
  );

  const handleApproveExtensionConsent = useCallback(
    async (desc: ExtensionDescriptor) => {
      setExtModalBusy(true);
      try {
        await ipc.extToggle({ extId: desc.id, installed: true, approveCapabilities: true });
        setExtConsentModal(null);
        await refreshExtensionDescriptors();
        notify(`已授权并启用 ${desc.name}`, 'emerald');
      } catch (err) {
        notify(`授权启用失败：${err instanceof Error ? err.message : String(err)}`, 'amber');
      } finally {
        setExtModalBusy(false);
      }
    },
    [notify, refreshExtensionDescriptors],
  );

  const handleRejectExtensionConsent = useCallback(
    async (desc: ExtensionDescriptor) => {
      setExtModalBusy(true);
      try {
        await ipc.extToggle({ extId: desc.id, installed: false, approveCapabilities: false });
        setExtConsentModal(null);
        closeRightTab(makeExtensionStageTab(desc.id));
        await refreshExtensionDescriptors();
        notify(`已拒绝权限变更并停用 ${desc.name}`, 'amber');
      } catch (err) {
        notify(`停用扩展失败：${err instanceof Error ? err.message : String(err)}`, 'amber');
      } finally {
        setExtModalBusy(false);
      }
    },
    [closeRightTab, notify, refreshExtensionDescriptors],
  );

  const handleConfirmRemoveExtension = useCallback(
    async (extId: string, purgeDataAndSecrets: boolean) => {
      setExtModalBusy(true);
      try {
        const res = await ipc.extRemove({ extId, purgeDataAndSecrets });
        setExtRemoveTarget(null);
        if (!res.fallbackDescriptor) {
          closeRightTab(makeExtensionStageTab(extId));
        }
        await refreshExtensionDescriptors();
        notify(
          res.removedSourceKind === 'local_link'
            ? '已解除开发目录链接（源目录文件未受影响）'
            : res.dataPurged
            ? '已移除扩展并清除其本地配置与凭据'
            : '已移除外部扩展',
          'emerald',
        );
      } catch (err) {
        notify(`移除扩展失败：${err instanceof Error ? err.message : String(err)}`, 'amber');
      } finally {
        setExtModalBusy(false);
      }
    },
    [closeRightTab, notify, refreshExtensionDescriptors],
  );

  const handleApproveExtensionOrigin = useCallback(
    async (extId: string, pending: PendingOriginPrompt) => {
      setExtModalBusy(true);
      try {
        const grant = await ipc.extApproveOrigin({
          extId,
          origin: pending.origin,
          settingKey: pending.settingKey,
          methods: pending.methods,
          revoke: false,
        });
        extRuntime.handleGrantsUpdated(extId, grant.approvedOrigins);
        setExtOriginPrompt((cur) =>
          cur && cur.extId === extId && cur.origin === pending.origin ? null : cur,
        );
        notify(`已批准访问 ${pending.origin}`, 'emerald');
      } catch (err) {
        notify(`域名授权失败：${err instanceof Error ? err.message : String(err)}`, 'amber');
        throw err;
      } finally {
        setExtModalBusy(false);
      }
    },
    [extRuntime, notify],
  );

  const handleRevokeExtensionOrigin = useCallback(
    async (extId: string, origin: string) => {
      try {
        const grant = await ipc.extApproveOrigin({ extId, origin, revoke: true });
        extRuntime.handleGrantsUpdated(extId, grant.approvedOrigins);
        notify(`已撤销 ${origin} 访问授权`, 'emerald');
      } catch (err) {
        notify(`撤销域名授权失败：${err instanceof Error ? err.message : String(err)}`, 'amber');
        throw err;
      }
    },
    [extRuntime, notify],
  );

  // Command Palette entries
  const commands: CommandItem[] = useMemo(() => {
    const isMac = windowChrome.modKey === '⌘';
    const sidebarHint = isMac ? '⌘B' : 'Ctrl+B';
    const newChatHint = isMac ? '⌘N' : 'Ctrl+N';
    const devtoolsHint = isMac ? '⌘⌥I' : 'Ctrl+Shift+I';
    const extensionPaletteCommands: CommandItem[] = [
      {
        label: '扩展：重新加载已启用扩展',
        hint: 'Extensions',
        keywords: 'extension reload 扩展 重新加载 热重载',
        run: () => {
          setCmdOpen(false);
          void handleReloadAllEnabledExtensions();
        },
      },
      ...extensionDescriptors
        .filter((ext) => ext.sourceKind !== 'builtin' && isExtensionRunnable(ext))
        .flatMap((ext) =>
          (ext.manifest?.commands ?? []).map((cmd): CommandItem => ({
            label: cmd.title.startsWith(ext.name) ? cmd.title : `${ext.name}：${cmd.title}`,
            hint: cmd.keybinding
              ? formatExtensionKeybindingHint(cmd.keybinding, isMac)
              : ext.name,
            keywords: `${ext.id} ${ext.name} ${cmd.id} ${cmd.keywords ?? ''}`.trim(),
            run: () => {
              setCmdOpen(false);
              void handleExecuteExtensionCommand(ext, cmd);
            },
          })),
        ),
    ];
    const base: CommandItem[] = [
      {
        label: '委派子任务给其他智能体 (Delegate)',
        hint: '/delegate',
        run: () => {
          setCmdOpen(false);
          setMainView('chat');
          setDelegateInitialPrompt(undefined);
          setDelegateModalOpen(true);
        },
      },
      {
        label: '交接到新工作区 / 智能体 (Handoff)',
        hint: '/handoff',
        run: () => {
          setCmdOpen(false);
          setMainView('chat');
          setHandoffInitialGoal(undefined);
          setHandoffModalOpen(true);
        },
      },
      {
        label: '打开开发者工具 (DevTools)',
        hint: devtoolsHint,
        run: () => {
          setCmdOpen(false);
          void ipc.toggleDevtools().catch(() => {});
        },
      },
      {
        label: '打开自举调试面板 (Self-Mod)',
        hint: '',
        run: () => {
          setCmdOpen(false);
          setMainView('chat');
          openRightTab('selfmod');
        },
      },
      {
        label: '启动自举调试实例 (Self-Debug)',
        hint: '',
        run: () => {
          setCmdOpen(false);
          void ipc
            .launchSelfDebugInstance(activeRepoObj?.path ?? null, false)
            .then((res) => notify(res.message, res.pid ? 'emerald' : 'amber'))
            .catch((err) => notify(`启动自举调试失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber'));
        },
      },
      { label: '展开 / 收拢侧栏', hint: sidebarHint, run: () => { setCmdOpen(false); setSideCollapsed((v) => !v); } },
      { label: '主页', hint: 'Home', run: () => { setCmdOpen(false); setMainView('home'); } },
      { label: '登录 / 管理 Keel 账号', hint: 'Account', run: () => { setCmdOpen(false); handleOpenAccountEntry(); } },
      { label: '新对话', hint: newChatHint, run: () => { setCmdOpen(false); startNewChat(GLOBAL_SPACE_ID); } },
      { label: '在此新开对话', hint: '', run: () => { setCmdOpen(false); startNewChat(); } },
      { label: '打开本地项目', hint: '', run: () => { setCmdOpen(false); setRepoModalOpen(true); } },
      { label: 'Bots 工作台', hint: 'Bots / 智能体', run: () => { setCmdOpen(false); setMainView('bots'); } },
      { label: 'Keel Connect (设备网格与远控安全)', hint: 'Mesh / SSH', run: () => { setCmdOpen(false); setMainView('mesh'); } },
      { label: '扩展与接入', hint: '', run: () => { setCmdOpen(false); setMainView('extensions'); } },
      { label: '设置', hint: windowChrome.modKey === '⌘' ? '⌘,' : 'Ctrl+,', run: () => { setCmdOpen(false); openSettingsView(); } },
      { label: '设置 · 通用', hint: '外观 / 编辑器', run: () => { setCmdOpen(false); openSettingsView('general'); } },
      { label: '设置 · AI 引擎', hint: 'ACP', run: () => { setCmdOpen(false); openSettingsView('engines'); } },
      { label: '设置 · 工具与记忆', hint: 'MCP / 记忆', run: () => { setCmdOpen(false); openSettingsView('tools'); } },
      { label: '设置 · 权限与沙箱', hint: '安全', run: () => { setCmdOpen(false); openSettingsView('security'); } },
      { label: '设置 · 账号与系统', hint: '更新 / 诊断', run: () => { setCmdOpen(false); openSettingsView('system'); } },
      { label: '设置 · 用量与费用', hint: 'Token', run: () => { setCmdOpen(false); openSettingsView('usage'); } },
      {
        label: '打开子线程总览',
        hint: '',
        run: () => {
          setCmdOpen(false);
          setSelectedChildThreadId(null);
          openRightTab('subthread');
        },
      },
      { label: '打开验收 (Git Diff)', hint: '', run: () => { setCmdOpen(false); openRightTab('review'); } },
      {
        label: '工作区代码全文搜索',
        hint: `${windowChrome.modKey}⇧G`,
        run: () => {
          setCmdOpen(false);
          setMainView('chat');
          openRightTab('file');
          setFilesSubModeRequest({ mode: 'search', nonce: Date.now() });
        },
      },
      { label: '打开远端调试视口 (keel/media/1)', hint: 'Mesh', run: () => { setCmdOpen(false); openRightTab('remote'); } },
      { label: '打开边聊', hint: '', run: () => { setCmdOpen(false); openRightTab('sidechat'); } },
      { label: '打开 Swarm', hint: '', run: () => { setCmdOpen(false); openRightTab('swarm'); } },
      { label: '打开 Shell 终端', hint: '', run: () => { setCmdOpen(false); openRightTab('pty'); } },
      ...extensionPaletteCommands,
      ...topLevelProjects.map((p) => ({
        label: p.slug,
        hint: p.repo === GLOBAL_SPACE_ID ? '自由空间' : p.repo,
        run: () => {
          setCmdOpen(false);
          switchProject(p.id, p.repo);
        },
      })),
    ];
    const q = cmdQuery.trim().toLowerCase();
    return q
      ? base.filter(
          (c) =>
            c.label.toLowerCase().includes(q) ||
            c.hint.toLowerCase().includes(q) ||
            (c.keywords?.toLowerCase().includes(q) ?? false),
        )
      : base;
  }, [
    cmdQuery,
    topLevelProjects,
    windowChrome.modKey,
    activeRepoObj?.path,
    openSettingsView,
    handleOpenAccountEntry,
    extensionDescriptors,
    handleExecuteExtensionCommand,
    handleReloadAllEnabledExtensions,
  ]);

  useEffect(() => {
    const onResize = () => {
      const narrow = window.innerWidth <= 1020;
      setIsNarrow(narrow);
      if (window.innerWidth > 760) setMobileSideOpen(false);
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  const activeLiveSessionId = useThreadActiveSessionId(proj.id);
  const liveContextUsage = useThreadContextUsage(proj.id);
  const isCurrentThreadBusy = busyThreadIds.has(proj.id) || Boolean(activeLiveSessionId);
  const lastAcpError = lastAcpErrorByThread[proj.id] ?? null;
  const isTimeoutAcpError = Boolean(lastAcpError && /timed out|超时/i.test(lastAcpError));

  const latestSettledContextUsage = useMemo(() => {
    for (let i = proj.stream.length - 1; i >= 0; i -= 1) {
      const it = proj.stream[i];
      if (
        it.type === 'assistant' &&
        it.metrics?.contextUsed != null &&
        it.metrics?.contextSize != null &&
        it.metrics.contextSize > 0
      ) {
        return { used: it.metrics.contextUsed, size: it.metrics.contextSize };
      }
    }
    return null;
  }, [proj.stream]);

  const activeContextUsage = liveContextUsage ?? latestSettledContextUsage;
  const activeEngineCfg = engineConfigs[leadEngine];
  const hasPendingBackendConfig =
    Boolean(activeEngineCfg?.pendingForNextTurn) &&
    (!activeEngineCfg?.threadId || activeEngineCfg.threadId === proj.id);
  const isConfigPendingForNextTurn =
    hasPendingBackendConfig || (isCurrentThreadBusy && Boolean(midTurnSwitchByThread[proj.id]));

  const currentQueueSnapshot = queueSnapshotsByThread[proj.id] ?? null;
  const activeThreadBoundBot = useMemo(
    () =>
      findThreadBoundBot(
        {
          id: proj.id,
          delegatedAgentHandle: proj.delegatedAgentHandle,
          threadSource: proj.threadSource,
        },
        sharedBots,
        { excludeSubagent: true },
      ),
    [sharedBots, proj.id, proj.delegatedAgentHandle, proj.threadSource],
  );
  const activeThreadComposerSelection = threadComposerOverrides[proj.id];
  const hasLiveSessionForActiveThread = Boolean(
    activeEngineCfg?.sessionId && activeEngineCfg?.threadId === proj.id,
  );
  const effectiveComposerConfigOptions = useMemo(
    () =>
      applyEffectiveThreadConfigOptions({
        baseOptions: activeEngineCfg?.options ?? [],
        effortByModel: activeEngineCfg?.effortByModel,
        engine: leadEngine,
        boundBot: activeThreadBoundBot,
        selection: activeThreadComposerSelection,
        hasLiveSessionForThread: hasLiveSessionForActiveThread,
      }),
    [
      activeEngineCfg?.options,
      activeEngineCfg?.effortByModel,
      leadEngine,
      activeThreadBoundBot,
      activeThreadComposerSelection,
      hasLiveSessionForActiveThread,
    ],
  );
  const activeQueuedModelConfig = useMemo(
    () =>
      resolveActiveSessionModelConfig({
        snapshotModel: currentQueueSnapshot?.activeModel,
        snapshotEffort: currentQueueSnapshot?.activeEffort,
        boundBotModel:
          activeThreadBoundBot && activeThreadBoundBot.engine === leadEngine
            ? activeThreadBoundBot.modelId
            : null,
        boundBotEffort:
          activeThreadBoundBot && activeThreadBoundBot.engine === leadEngine
            ? activeThreadBoundBot.effort
            : null,
        engineConfigOptions: effectiveComposerConfigOptions,
      }),
    [
      currentQueueSnapshot?.activeModel,
      currentQueueSnapshot?.activeEffort,
      activeThreadBoundBot,
      leadEngine,
      effectiveComposerConfigOptions,
    ],
  );
  const renderedUserItemIds = useMemo(() => {
    const ids = new Set<string>();
    for (const s of proj.stream) {
      if (s.type === 'user') ids.add(s.id);
    }
    return ids;
  }, [proj.stream]);
  const visibleQueuedCards = useMemo(
    () => filterVisibleQueuedCards(currentQueueSnapshot?.cards, renderedUserItemIds),
    [currentQueueSnapshot, renderedUserItemIds],
  );
  const headEligibleQueuedCard = useMemo(
    () =>
      visibleQueuedCards.find(
        (c) => c.state === 'waiting' && !c.holdReason && !c.editingBy,
      ) ?? null,
    [visibleQueuedCards],
  );

  // Wave 3B: Queued message backfill editing in main Composer (declared after queue helpers & visibleQueuedCards)
  const handleStartEditQueuedInComposer = useCallback(
    async (card: QueuedMessageCard) => {
      if (card.state === 'dispatched') return;
      const tid = proj.id;
      const prevEdit = editingQueuedByThreadRef.current[tid];
      if (prevEdit && prevEdit.card.id === card.id) {
        composerRef.current?.focus();
        return;
      }
      if (prevEdit) {
        await handleManageQueuedEditLease(tid, prevEdit.card.id, prevEdit.editorId, 'release').catch(
          () => {},
        );
      }
      const editorId = `cmp-ed-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
      const leaseRes = await handleManageQueuedEditLease(
        tid,
        card.id,
        editorId,
        'acquire',
        card.bodyFingerprint,
      ).catch(() => ({ ok: false, reason: 'error' as string | null }));
      if (!leaseRes.ok) {
        if (prevEdit) {
          setEditingQueuedByThread((prev) => {
            if (!prev[tid]) return prev;
            const next = { ...prev };
            delete next[tid];
            return next;
          });
          setComposerDraftText(tid, prevEdit.draftBackup);
          composerRef.current?.setDraft(prevEdit.draftBackup);
        }
        if (leaseRes.reason === 'already_sent') {
          notify('这条排队消息已被自动发出，无法再编辑', 'amber');
        }
        return;
      }
      const draftBackup =
        prevEdit?.draftBackup ?? composerRef.current?.getDraft() ?? getComposerDraftText(tid);
      setEditingQueuedByThread((prev) => ({
        ...prev,
        [tid]: { card, editorId, draftBackup },
      }));
      composerRef.current?.setDraft(card.text);
      requestAnimationFrame(() => composerRef.current?.focus());
    },
    [handleManageQueuedEditLease, proj.id],
  );

  const handleStartEditLatestQueued = useCallback((): boolean => {
    const editable = visibleQueuedCards.filter((c) => c.state !== 'dispatched');
    const latest = editable[editable.length - 1];
    if (!latest) return false;
    void handleStartEditQueuedInComposer(latest);
    return true;
  }, [handleStartEditQueuedInComposer, visibleQueuedCards]);

  const handleCancelEditingQueued = useCallback(() => {
    const tid = proj.id;
    const active = editingQueuedByThreadRef.current[tid];
    if (!active) return;
    setEditingQueuedByThread((prev) => {
      const next = { ...prev };
      delete next[tid];
      return next;
    });
    composerRef.current?.setDraft(active.draftBackup);
    requestAnimationFrame(() => composerRef.current?.focus());
    void handleManageQueuedEditLease(tid, active.card.id, active.editorId, 'release').catch(
      () => {},
    );
  }, [handleManageQueuedEditLease, proj.id]);

  const handleSaveEditingQueued = useCallback(
    async (nextText: string) => {
      const tid = proj.id;
      const active = editingQueuedByThreadRef.current[tid];
      if (!active) return;
      const clean = nextText.trim();
      if (!clean && (active.card.attachments?.length ?? 0) === 0) {
        notify('排队消息内容不能为空', 'amber');
        return;
      }
      const res = await handleSaveQueuedEdit(
        tid,
        active.card.id,
        active.card.bodyFingerprint,
        nextText,
        active.card.attachments ?? [],
        active.editorId,
      );
      setEditingQueuedByThread((prev) => {
        const next = { ...prev };
        delete next[tid];
        return next;
      });
      if (res.updated) {
        setComposerDraftText(tid, active.draftBackup);
        composerRef.current?.setDraft(active.draftBackup);
        notify('已保存排队消息修改', 'emerald');
      } else {
        const reason =
          res.conflictReason === 'already_sent'
            ? '这条消息刚刚已被发出，已将你的修改保留在输入框中'
            : '排队消息在编辑期间发生了变更，已将你的修改保留在输入框中';
        // Merge `active.draftBackup` + `nextText` directly without re-reading `composerRef` (prevents double-paste)
        const backup = active.draftBackup.trim();
        const edited = nextText.trim();
        const recovered =
          backup && edited && backup !== edited
            ? `${active.draftBackup}\n\n${nextText}`
            : nextText || active.draftBackup;
        setComposerDraftText(tid, recovered);
        composerRef.current?.setDraft(recovered);
        notify(reason, 'amber');
      }
      requestAnimationFrame(() => composerRef.current?.focus());
    },
    [handleSaveQueuedEdit, proj.id],
  );

  // Silent background lease renewal (45s) while editing a queued card in Composer (zero UI timer; prevents 120s TTL drop)
  const activeEditingCardId = editingQueuedByThread[proj.id]?.card.id ?? null;
  useEffect(() => {
    if (!activeEditingCardId) return undefined;
    const tid = proj.id;
    let disposed = false;
    const timer = window.setInterval(() => {
      const active = editingQueuedByThreadRef.current[tid];
      if (!active || active.card.id !== activeEditingCardId) return;
      void handleManageQueuedEditLease(
        tid,
        active.card.id,
        active.editorId,
        'renew',
        active.card.bodyFingerprint,
      )
        .then((res) => {
          if (disposed || res.ok) return;
          setEditingQueuedByThread((prev) => {
            if (!prev[tid]) return prev;
            const next = { ...prev };
            delete next[tid];
            return next;
          });
          notify('排队消息锁定已失效，已保留当前输入内容', 'amber');
        })
        .catch(() => {});
    }, 45_000);
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [activeEditingCardId, handleManageQueuedEditLease, proj.id]);

  // Release any active queued edit lease AND restore original draft cleanly when leaving a thread or unmounting
  useEffect(() => {
    const tid = proj.id;
    return () => {
      const active = editingQueuedByThreadRef.current[tid];
      if (active) {
        setComposerDraftText(tid, active.draftBackup);
        setEditingQueuedByThread((prev) => {
          if (!prev[tid]) return prev;
          const next = { ...prev };
          delete next[tid];
          return next;
        });
        void handleManageQueuedEditLease(tid, active.card.id, active.editorId, 'release').catch(
          () => {},
        );
      }
    };
  }, [proj.id, handleManageQueuedEditLease]);

  // Stable memoized mention/slash props for React.memo(<Composer />)
  const activeComposerAcpCommands = useMemo(
    () =>
      (acpCommandsByThread[proj.id]?.length ?? 0) > 0
        ? acpCommandsByThread[proj.id]
        : acpCommandsByEngine[leadEngine] ?? [],
    [acpCommandsByEngine, acpCommandsByThread, leadEngine, proj.id],
  );
  const activeSafeScanRepoPath = useMemo(
    () => resolveSafeWorkspaceScanPath(proj.repo, activeRepoObj?.path),
    [proj.repo, activeRepoObj?.path],
  );
  const activeSafeSearchRepoPath = useMemo(
    () => resolveSafeWorkspaceScanPath(proj.repo, proj.worktreePath || activeRepoObj?.path),
    [proj.repo, proj.worktreePath, activeRepoObj?.path],
  );
  const activeComposerLocalSkills = useMemo(
    () => localSkillsByRepo[activeSafeScanRepoPath ?? '__global__'] ?? [],
    [activeSafeScanRepoPath, localSkillsByRepo],
  );
  const activeComposerSearchFileNodes = useMemo(
    () => (activeSafeSearchRepoPath ? searchFileNodesByRepo[activeSafeSearchRepoPath] : undefined),
    [activeSafeSearchRepoPath, searchFileNodesByRepo],
  );
  const activeOpenRightStagePaths = useMemo(() => {
    const root = proj.worktreePath || activeRepoObj?.path || '';
    const set = new Set<string>();
    for (const f of openPreviewFiles) {
      const candidatePath = f.data?.path || f.requestPath || '';
      if (!candidatePath) continue;
      const rel = root && candidatePath.startsWith(root)
        ? candidatePath.slice(root.length).replace(/^\/+/, '')
        : candidatePath;
      if (rel) set.add(rel);
    }
    return set;
  }, [openPreviewFiles, proj.worktreePath, activeRepoObj?.path]);
  const activeRecentLruPaths = useMemo(() => {
    void fileLruVersion;
    const repoKey = proj.worktreePath || activeRepoObj?.path || proj.repo;
    return fileLruRef.current.getSet(repoKey);
  }, [fileLruVersion, proj.worktreePath, activeRepoObj?.path, proj.repo]);
  const activeComposerCommits = useMemo(
    () => recentCommitsByRepo[proj.worktreePath || activeRepoObj?.path || '']?.commits ?? [],
    [recentCommitsByRepo, proj.worktreePath, activeRepoObj?.path],
  );
  const activeComposerTerminals = useMemo(
    () => terminalsByThread[proj.id] ?? [],
    [terminalsByThread, proj.id],
  );
  const activeLocalMeshNodeId = useMemo(
    () => meshStatus?.nodes.find((n) => n.isSelf)?.nodeId ?? null,
    [meshStatus?.nodes],
  );
  const handleTouchFileLruStable = useCallback(
    (relPath: string) => {
      const repoKey = proj.worktreePath || activeRepoObj?.path || proj.repo;
      fileLruRef.current.touch(repoKey, relPath);
      setFileLruVersion((v) => v + 1);
    },
    [proj.worktreePath, activeRepoObj?.path, proj.repo],
  );
  const handleExecuteSlashNowStable = useCallback(
    (cmdText: string) => {
      void sendPromptRef.current?.(cmdText, { fromComposer: true });
    },
    [],
  );
  const handleTogglePlanModeStable = useCallback(() => {
    const cur = sessionModeByThreadRef.current[proj.id] ?? 'default';
    const nextMode = cur === 'plan' ? 'default' : 'plan';
    setSessionModeByThread((prev) => ({ ...prev, [proj.id]: nextMode }));
    if (!isEphemeralDraft) {
      void ipc.setAcpSessionMode(proj.id, nextMode).catch(() => {});
    }
    notify(nextMode === 'plan' ? '已切换至规划模式' : '已退出规划模式', 'emerald');
  }, [isEphemeralDraft, proj.id]);
  const activeBtwReply = btwReplyByThread[proj.id] ?? null;
  const activeBtwTray = useMemo(() => {
    if (!activeBtwReply) return undefined;
    const tid = proj.id;
    return (
      <div className="composer-tray btw-tray" role="status" aria-live="polite">
        <div className="tray-copy column">
          <span className="tray-title">/btw 旁路问答 · {activeBtwReply.question}</span>
          <span className="tray-sub">
            {activeBtwReply.loading
              ? '边聊智能体思考中（不打断主线）…'
              : activeBtwReply.error
              ? `边聊失败：${activeBtwReply.error}`
              : activeBtwReply.reply}
          </span>
        </div>
        <div className="tray-actions">
          <button
            type="button"
            className="btn sm ghost"
            onClick={() => openRightTab('sidechat')}
          >
            打开边聊
          </button>
          <button
            type="button"
            className="icon-btn sm"
            aria-label="关闭旁路回答"
            onClick={() =>
              setBtwReplyByThread((prev) => {
                if (!prev[tid]) return prev;
                const next = { ...prev };
                delete next[tid];
                return next;
              })
            }
          >
            <X size={13} strokeWidth={1.75} />
          </button>
        </div>
      </div>
    );
  }, [activeBtwReply, proj.id]);
  const handleCancelPendingAutoCompactStable = useCallback(() => {
    setPendingAutoCompactByThread((prev) => {
      if (!prev[proj.id]) return prev;
      const next = { ...prev };
      delete next[proj.id];
      return next;
    });
    notify('已取消自动压缩预约', 'emerald');
  }, [proj.id]);
  const handleModelPickerInitialSearchConsumedStable = useCallback(
    () => setModelPickerInitialSearch(''),
    [],
  );
  const currentSteeringCapability =
    currentQueueSnapshot?.steeringCapability ??
    (leadEngine === 'AGY' ? 'concurrent_prompt' : 'queue_only');
  const threadPermissions = pendingPermissions.filter((p) => !p.threadId || p.threadId === proj.id);
  const pendingPermission = threadPermissions[0];

  type DecisionItem = Extract<StreamItem, { type: 'product_decision' }>;
  type ProposalItem = Extract<StreamItem, { type: 'plan_proposal' }>;
  const pendingDecision = pendingPermission
    ? undefined
    : proj.stream.find((i): i is DecisionItem => i.type === 'product_decision' && !i.resolved);
  const pendingProposal =
    pendingPermission || pendingDecision
      ? undefined
      : proj.stream.find((i): i is ProposalItem => i.type === 'plan_proposal' && !i.launched);

  const hasTray = Boolean(
    pendingPermission || pendingDecision || pendingProposal,
  );
  const leadEngineMeta = ENGINE_META[leadEngine] ?? ENGINE_META.AGY;
  const activeRepoName =
    proj.repo === GLOBAL_SPACE_ID ? '自由空间' : repos.find((r) => r.id === proj.repo)?.name ?? proj.repo;

  const meshOnlineCount = meshStatus?.onlineCount ?? 0;
  const meshRemoteOnlineCount = useMemo(
    () =>
      (meshStatus?.nodes ?? []).filter((n) => !n.isSelf && !n.isRevoked && n.online).length,
    [meshStatus],
  );
  const meshChannelSummary = useMemo(
    () => formatMeshNetworkChannelSummary(meshStatus?.nodes ?? []).label,
    [meshStatus],
  );
  const meshBestRttMs = useMemo(() => {
    const nodes = meshStatus?.nodes ?? [];
    let best: number | null = null;
    for (const n of nodes) {
      if (n.isSelf || n.isRevoked || !n.online || n.rttMs == null) continue;
      if (best === null || n.rttMs < best) best = n.rttMs;
    }
    return best;
  }, [meshStatus]);

  const sharedBotsOnlineCount = useMemo(
    () =>
      sharedBots.filter((b) => {
        const s = b.status.toLowerCase();
        return s === 'online' || s === 'running' || s === 'active';
      }).length,
    [sharedBots],
  );

  const activeChatBot = useMemo<SharedBotRecord | null>(
    () =>
      findStandaloneChatBot(
        {
          id: proj.id,
          delegatedAgentHandle: proj.delegatedAgentHandle,
          threadSource: proj.threadSource,
        },
        sharedBots,
      ),
    [proj.id, proj.delegatedAgentHandle, proj.threadSource, sharedBots],
  );

  // When launching directly into a Bot standalone chat before `sharedBots` finishes hydrating,
  // align `leadEngine` once to the thread's initial engine without ever overwriting manual switches.
  useEffect(() => {
    if (!activeChatBot) return;
    if (threadComposerOverridesRef.current[proj.id]?.engine) return;
    if (botDefaultSyncedThreadsRef.current.has(proj.id)) return;
    botDefaultSyncedThreadsRef.current.add(proj.id);
    const currentProj = projectsRef.current.find((p) => p.id === proj.id) ?? proj;
    const initial = resolveBotChatInitialEngine({
      thread: currentProj,
      boundBot: activeChatBot,
      selection: threadComposerOverridesRef.current[proj.id],
      fallbackEngine: leadEngine,
    });
    if (initial !== leadEngine) {
      setActiveCustomAgentId(null);
      setLeadEngine(initial);
    }
  }, [activeChatBot, leadEngine, proj.id]);

  const activeBotForTodos = useMemo<SharedBotRecord | null>(
    () => activeChatBot ?? null,
    [activeChatBot],
  );

  // Hydrate Global Bot TodoList across all Bots & threads so switching to any project,
  // Global Space, or other Bot keeps full Todo visibility & selection intact.
  useEffect(() => {
    let cancelled = false;
    void ipc
      .listBotTodos({
        statusFilter: 'all',
        limit: 120,
      })
      .then((rows) => {
        if (!cancelled) {
          setBotTodos(sortBotTodos(rows));
          setTodosLoaded(true);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setTodosLoaded(true);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [todoRefreshNonce]);

  const handleBotTodosChanged = useCallback(() => {
    setTodoRefreshNonce((n) => n + 1);
    setTodoDetailNonce((n) => n + 1);
  }, []);

  const handleHydratePlanEntries = useCallback((tid: string, entries: AcpPlanEntry[]) => {
    if (!tid || !entries?.length) return;
    setPlanEntriesByThread((prev) => {
      const existing = prev[tid];
      if (
        existing &&
        existing.length === entries.length &&
        existing.every((e, i) => e.content === entries[i]?.content && e.status === entries[i]?.status)
      ) {
        return prev;
      }
      return { ...prev, [tid]: entries };
    });
  }, []);

  // Mid-run snapshot hydration for active main-view threads (especially delegated subagent threads
  // opened from the left sidebar or "主视图打开" mid-run / after reload).
  const isActiveProjBusy = Boolean(proj?.id && busyThreadIds.has(proj.id));
  const isActiveProjRunningSubthread =
    Boolean(proj) &&
    proj.threadSource === 'subagent' &&
    (proj.delegatedStatus === 'running' || proj.projectState === 'running' || isActiveProjBusy);

  useEffect(() => {
    if (!proj?.id) return;
    const shouldCheckLive =
      isActiveProjRunningSubthread ||
      (isActiveProjBusy && !getThreadStream(proj.id));
    if (!shouldCheckLive) return;
    let cancelled = false;
    const tid = proj.id;
    void ipc
      .getAcpLiveTurnSnapshot(tid)
      .then((snap) => {
        if (cancelled) return;
        if (snap) {
          hydrateThreadLiveStream(snap);
          if (snap.planEntries?.length) {
            handleHydratePlanEntries(tid, snap.planEntries);
          }
        } else {
          const curLive = getThreadStream(tid);
          if (curLive && !curLive.isPendingSession) {
            clearThreadStream(tid);
          }
          if (!curLive?.isPendingSession) {
            setThreadBusy(tid, false);
            if (isActiveProjRunningSubthread) {
              void ipc
                .listThreads()
                .then((fresh) => {
                  if (cancelled || !Array.isArray(fresh)) return;
                  const authoritative = fresh.find((t) => t.id === tid);
                  if (!authoritative) return;
                  setProjects((prev) => {
                    let changed = false;
                    const next = prev.map((p) => {
                      if (p.id !== tid) return p;
                      const merged = mergeLightweightThreadMeta(p, authoritative);
                      if (
                        p.delegatedStatus === merged.delegatedStatus &&
                        p.projectState === merged.projectState &&
                        p.stream.length === merged.stream.length
                      ) {
                        return p;
                      }
                      changed = true;
                      return merged;
                    });
                    return changed ? next : prev;
                  });
                })
                .catch(() => {});
            }
          }
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [proj?.id, isActiveProjRunningSubthread, isActiveProjBusy, handleHydratePlanEntries]);

  const shouldHaveGlobalTodoTab =
    Boolean(activeBotForTodos) || activeTodoSummary.total > 0;

  // Keep global `事项` (`todo`) tab available on RightStage in any session whenever any global todo
  // exists or inside a Shared Bot session, while respecting global manual close.
  useEffect(() => {
    if (!todosLoaded) return;
    const todoCount = botTodos.length;
    const pendingCount = activeTodoSummary.pendingDecision;
    if (!shouldHaveGlobalTodoTab) {
      dismissedGlobalTodoCountRef.current = null;
      dismissedGlobalPendingDecisionCountRef.current = null;
    } else {
      const dismissedAt = dismissedGlobalTodoCountRef.current;
      const dismissedPendingAt = dismissedGlobalPendingDecisionCountRef.current;
      const hasNewPending =
        dismissedPendingAt !== null && pendingCount > dismissedPendingAt;
      if (hasNewPending) {
        dismissedGlobalTodoCountRef.current = null;
        dismissedGlobalPendingDecisionCountRef.current = null;
      } else {
        if (dismissedAt !== null) {
          if (todoCount > dismissedAt) {
            dismissedGlobalTodoCountRef.current = null;
            dismissedGlobalPendingDecisionCountRef.current = null;
          } else if (todoCount < dismissedAt) {
            dismissedGlobalTodoCountRef.current = todoCount;
          }
        }
        if (dismissedPendingAt !== null && pendingCount < dismissedPendingAt) {
          dismissedGlobalPendingDecisionCountRef.current = pendingCount;
        }
      }
    }
    setOpenStageTabs((prev) => {
      const action = computeTodoTabAutoAction({
        shouldHaveTodoTab: shouldHaveGlobalTodoTab,
        todoCount,
        dismissedAtTodoCount: dismissedGlobalTodoCountRef.current ?? undefined,
        pendingDecisionCount: pendingCount,
        dismissedAtPendingDecisionCount:
          dismissedGlobalPendingDecisionCountRef.current ?? undefined,
        hasTodoTab: prev.includes('todo'),
        activeStageTab: stageTab,
      });
      if (action === 'add') {
        return ['todo', ...prev];
      }
      if (action === 'remove') {
        return prev.filter((t) => t !== 'todo');
      }
      return prev;
    });
  }, [
    shouldHaveGlobalTodoTab,
    botTodos.length,
    activeTodoSummary.pendingDecision,
    todosLoaded,
    stageTab,
  ]);

  const hasThreadTodoContext = useMemo(
    () =>
      Boolean(activeBotForTodos) ||
      activeChildThreads.some((c) => Boolean(c.linkedTodoId)) ||
      botTodos.some((t) => t.threadId === proj.id),
    [activeBotForTodos, activeChildThreads, botTodos, proj.id],
  );

  const hasRunningChildThreads = useMemo(
    () =>
      activeChildThreads.some(
        (c) => c.delegatedStatus === 'running' || c.delegatedStatus === 'waiting_reply',
      ) || activeQuiescence.pendingCount > 0,
    [activeChildThreads, activeQuiescence.pendingCount],
  );

  // Keep `子任务` (`subthread`) tab visible alongside `事项` whenever this thread has running
  // subtasks or thread-linked todos + child threads, without stealing focus or fighting manual close.
  useEffect(() => {
    const childCount = activeChildThreads.length;
    if (childCount === 0 && !hasRunningChildThreads) {
      dismissedSubthreadCountByThreadRef.current.delete(proj.id);
    } else {
      const dismissedAt = dismissedSubthreadCountByThreadRef.current.get(proj.id);
      if (dismissedAt !== undefined) {
        if (childCount > dismissedAt) {
          dismissedSubthreadCountByThreadRef.current.delete(proj.id);
        } else if (childCount < dismissedAt) {
          dismissedSubthreadCountByThreadRef.current.set(proj.id, childCount);
        }
      }
    }
    setOpenStageTabs((prev) => {
      const action = computeSubthreadTabAutoAction({
        hasTodoContext: hasThreadTodoContext,
        childCount,
        hasRunningChild: hasRunningChildThreads,
        dismissedAtChildCount: dismissedSubthreadCountByThreadRef.current.get(proj.id),
        hasSubthreadTab: prev.includes('subthread'),
        activeStageTab: stageTab,
      });
      if (action === 'add') {
        return [...prev, 'subthread'];
      }
      if (action === 'remove') {
        return prev.filter((t) => t !== 'subthread');
      }
      return prev;
    });
  }, [
    hasThreadTodoContext,
    activeChildThreads.length,
    hasRunningChildThreads,
    proj.id,
    stageTab,
  ]);

  // Open an inline `[标题](keel://todo/7)` reference in RightStage `事项` tab WITHOUT switching main chat (AC-7).
  const handleOpenTodoRef = useCallback(
    (todoRef: string) => {
      const clean = todoRef.trim();
      if (!clean) return;
      dismissedGlobalTodoCountRef.current = null;
      dismissedGlobalPendingDecisionCountRef.current = null;
      setSelectedTodoRef(clean);
      setOpenStageTabs((prev) => (prev.includes('todo') ? prev : ['todo', ...prev]));
      setStageTab('todo');
      setStageOpen(true);
    },
    [],
  );

  const handleOpenTodoThread = useCallback(
    (targetThreadId: string) => {
      const target = projectsRef.current.find((p) => p.id === targetThreadId);
      if (target) {
        if (target.id !== activeResolvedProjIdRef.current) {
          if (stageOpenRef.current && stageTabRef.current === 'todo') {
            setRightStageThreadMemoryActiveTab(target.id, 'todo');
          }
          switchProjectRef.current(target.id, target.repo);
        } else {
          setMainView('chat');
        }
      }
    },
    [],
  );

  // Lifecycle guard (React StrictMode safe: reopen before syncDescriptors, dispose on unmount)
  useEffect(() => {
    extRuntime.reopen();
    return () => {
      void extRuntime.dispose();
    };
  }, [extRuntime]);

  // Hydrate external extension descriptors on mount & bootstrap refreshes
  useEffect(() => {
    void refreshExtensionDescriptors();
  }, [bootstrapSeq, refreshExtensionDescriptors]);

  // Synchronize runtime workers whenever authoritative descriptors update
  useEffect(() => {
    void extRuntime.syncDescriptors(extensionDescriptors).catch(() => {});
  }, [extRuntime, extensionDescriptors]);

  // Synchronize live theme CSS variables into all active sandboxed extension iframes
  useEffect(() => {
    const raf = requestAnimationFrame(() => {
      extRuntime.syncTheme(settings.theme);
    });
    return () => cancelAnimationFrame(raf);
  }, [extRuntime, settings.theme]);

  // Global postMessage bridge + backend ext:* event subscriptions
  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const onPanelMessage = (event: MessageEvent) => {
      extRuntime.handlePanelMessage(event);
    };
    window.addEventListener('message', onPanelMessage);

    const register = async () => {
      const uReg = await subscribeEvent<ExtRegistryUpdatedEvent>('ext:registry_updated', () => {
        if (disposed) return;
        void refreshExtensionDescriptors();
      });
      const uReload = await subscribeEvent<ExtReloadedEvent>('ext:reloaded', (ev) => {
        if (disposed || !ev?.extId) return;
        void (async () => {
          let list: ExtensionDescriptor[] = [];
          try {
            list = await ipc.extList();
          } catch {
            list = extensionDescriptorsRef.current;
          }
          if (disposed) return;
          const latest = list.find((d) => d.id === ev.extId);
          if (ev.reconsentRequired) {
            // Commit grant_pending descriptors BEFORE bumping panel revision so the frame
            // switches directly to the consent guard instead of calling extReadBundle(panel) once.
            applyExtensionDescriptorsList(list);
            await extRuntime.handleReloadedEvent(ev, latest);
            if (disposed) return;
            if (latest) {
              setExtConsentModal({
                descriptor: latest,
                mode: 'reconsent',
                previousCapabilities: ev.previousCapabilities ?? latest.grantedCapabilities,
              });
            }
            return;
          }
          // Restart worker & bump panel revision BEFORE committing descriptors so
          // syncDescriptors sees the already-updated worker SHA and never double-restarts.
          await extRuntime.handleReloadedEvent(ev, latest);
          if (disposed) return;
          applyExtensionDescriptorsList(list);
        })();
      });
      const uRemoved = await subscribeEvent<ExtRemovedEvent>('ext:removed', (ev) => {
        if (disposed || !ev?.extId) return;
        if (!ev.hasFallback) {
          closeRightTab(makeExtensionStageTab(ev.extId));
        }
        void extRuntime.handleRemovedEvent(ev);
        void refreshExtensionDescriptors();
      });
      const uGrants = await subscribeEvent<ExtGrantsUpdatedEvent>('ext:grants_updated', (ev) => {
        if (disposed || !ev?.extId) return;
        extRuntime.handleGrantsUpdated(ev.extId, ev.approvedOrigins ?? []);
        void refreshExtensionDescriptors();
      });
      const uSettings = await subscribeEvent<ExtSettingsChangedEvent>('ext:settings_changed', (ev) => {
        if (disposed || !ev?.extId) return;
        extRuntime.handleSettingsChanged(ev);
      });
      const uOrigin = await subscribeEvent<ExtOriginApprovalNeededEvent>(
        'ext:origin_approval_needed',
        (ev) => {
          if (disposed || !ev?.extId || !ev.origin) return;
          void refreshExtensionDescriptors();
          // Avoid stacking a second modal when ExtensionSettingsModal is already open for this extension
          if (extSettingsTargetIdRef.current !== ev.extId) {
            setExtOriginPrompt(ev);
          }
        },
      );
      const uNav = await subscribeEvent<ExtNavigateEvent>('ext:navigate', (ev) => {
        if (disposed || !ev?.target) return;
        const parsed = parseExtensionDeepLink(ev.target);
        if (!parsed) return;
        if (parsed.kind === 'todo') {
          setMainView('chat');
          handleOpenTodoRef(parsed.ref);
        } else if (parsed.kind === 'thread') {
          handleOpenTodoThread(parsed.threadId);
        } else if (parsed.kind === 'ext') {
          const targetExt = extensionDescriptorsRef.current.find((d) => d.id === parsed.extId);
          if (targetExt && targetExt.manifest?.stageTab) {
            openRightTab(makeExtensionStageTab(parsed.extId));
          }
        }
      });

      unlisteners.push(uReg, uReload, uRemoved, uGrants, uSettings, uOrigin, uNav);
      if (disposed) {
        unlisteners.forEach((fn) => fn());
      }
    };

    void register();
    return () => {
      disposed = true;
      window.removeEventListener('message', onPanelMessage);
      unlisteners.forEach((fn) => fn());
    };
  }, [
    extRuntime,
    applyExtensionDescriptorsList,
    refreshExtensionDescriptors,
    handleOpenTodoRef,
    handleOpenTodoThread,
    openRightTab,
    closeRightTab,
  ]);

  // Global keyboard shortcuts declared by active external extensions (e.g., Mod+Shift+K)
  useEffect(() => {
    const isMac = windowChrome.modKey === '⌘';
    const bindings: Array<{ ext: ExtensionDescriptor; cmd: ExtensionCommandSchema }> = [];
    for (const ext of extensionDescriptors) {
      if (ext.sourceKind === 'builtin' || !isExtensionRunnable(ext)) continue;
      for (const cmd of ext.manifest?.commands ?? []) {
        if (cmd.keybinding?.trim()) {
          bindings.push({ ext, cmd });
        }
      }
    }
    if (bindings.length === 0) return;

    const EDITABLE_RESERVED_KEYS = new Set(['c', 'v', 'x', 'a', 'z', 'y', 'k']);

    const onExtKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      const hasPrimaryMod = e.metaKey || e.ctrlKey || e.altKey;
      if (!hasPrimaryMod) return;
      const target = e.target as HTMLElement | null;
      const inEditable = Boolean(
        target &&
          (target.tagName === 'INPUT' ||
            target.tagName === 'TEXTAREA' ||
            target.isContentEditable),
      );
      if (inEditable && !e.shiftKey && !e.altKey && EDITABLE_RESERVED_KEYS.has(e.key.toLowerCase())) {
        return;
      }

      for (const { ext, cmd } of bindings) {
        if (cmd.keybinding && matchesExtensionKeybinding(e, cmd.keybinding, isMac)) {
          e.preventDefault();
          void handleExecuteExtensionCommand(ext, cmd);
          return;
        }
      }
    };
    window.addEventListener('keydown', onExtKey);
    return () => window.removeEventListener('keydown', onExtKey);
  }, [extensionDescriptors, windowChrome.modKey, handleExecuteExtensionCommand]);

  const extStatusBarPill = useMemo<ExtensionStatusBarPillProps | null>(() => {
    if (!extStatusBarState) return null;
    const ext = extensionDescriptors.find((d) => d.id === extStatusBarState.extId);
    if (!ext || !isExtensionRunnable(ext)) return null;
    return {
      id: extStatusBarState.id,
      text: extStatusBarState.text,
      tooltip: extStatusBarState.tooltip || ext.name,
      tone: extStatusBarState.tone,
      onClick: () => {
        const cmdId = extStatusBarState.command;
        const matchedCmd = cmdId
          ? ext.manifest?.commands?.find((c) => c.id === cmdId)
          : undefined;
        if (matchedCmd) {
          void handleExecuteExtensionCommand(ext, matchedCmd);
        } else if (ext.manifest?.stageTab) {
          setMainView('chat');
          openRightTab(makeExtensionStageTab(ext.id));
        }
      },
    };
  }, [extStatusBarState, extensionDescriptors, handleExecuteExtensionCommand, openRightTab]);

  const extSettingsDescriptor = useMemo(
    () =>
      extSettingsTargetId
        ? extensionDescriptors.find((d) => d.id === extSettingsTargetId) ?? null
        : null,
    [extSettingsTargetId, extensionDescriptors],
  );

  const handleOpenTodoSubtask = useCallback(
    (childThreadId: string) => {
      const child = projectsRef.current.find((p) => p.id === childThreadId);
      if (child?.parentThreadId && child.parentThreadId !== activeResolvedProjIdRef.current) {
        const parent = projectsRef.current.find((p) => p.id === child.parentThreadId);
        if (parent) {
          dismissedSubthreadCountByThreadRef.current.delete(parent.id);
          setRightStageThreadMemoryActiveTab(parent.id, 'subthread');
          switchProjectRef.current(parent.id, parent.repo);
          setSelectedChildThreadId(childThreadId);
          setMainView('chat');
          setStageOpen(true);
          setOpenStageTabs((prev) => (prev.includes('subthread') ? prev : [...prev, 'subthread']));
          setStageTab('subthread');
          setLauncherOpen(false);
          return;
        }
        if (stageOpenRef.current && stageTabRef.current === 'todo') {
          setRightStageThreadMemoryActiveTab(child.id, 'todo');
        }
        switchProjectRef.current(child.id, child.repo);
        return;
      }
      if (child && !child.parentThreadId && child.id !== activeResolvedProjIdRef.current) {
        if (stageOpenRef.current && stageTabRef.current === 'todo') {
          setRightStageThreadMemoryActiveTab(child.id, 'todo');
        }
        switchProjectRef.current(child.id, child.repo);
        return;
      }
      setSelectedChildThreadId(childThreadId);
      openRightTab('subthread');
    },
    [openRightTab],
  );

  const handleOpenBotChat = (
    bot: SharedBotRecord,
    opts?: { threadId?: string; forceNew?: boolean; initialMessage?: string },
  ) => {
    const ensureThreadBoundToBot = (target: ProjectRun): ProjectRun => {
      if (target.threadSource === 'subagent') {
        return target;
      }
      if (target.threadSource === 'bot' && target.delegatedAgentHandle === bot.handle) {
        return target;
      }
      const patched: ProjectRun = {
        ...target,
        threadSource: 'bot',
        delegatedAgentHandle: bot.handle,
        acpEngine: target.acpEngine ?? bot.engine,
      };
      setProjects((prev) => prev.map((p) => (p.id === target.id ? patched : p)));
      if (!target.id.startsWith('draft-')) {
        void ipc
          .patchThreadUiMeta(target.id, {
            threadSource: 'bot',
            delegatedAgentHandle: bot.handle,
            acpEngine: target.acpEngine ?? bot.engine,
          })
          .catch(() => {});
      }
      return patched;
    };

    const sendInitialIfNeeded = (target: ProjectRun, targetEngine: EngineId) => {
      const initial = opts?.initialMessage?.trim();
      if (!initial) {
        setTimeout(() => composerRef.current?.focus(), 40);
        return;
      }
      setTimeout(() => {
        void dispatchAcpPromptTurn({
          threadId: target.id,
          repoId: target.repo,
          text: initial,
          engine: targetEngine,
          customAgentId: null,
          initialThread: target,
        });
      }, 30);
    };

    const openExistingBotThread = (existingThread: ProjectRun) => {
      const bound = ensureThreadBoundToBot(existingThread);
      const effectiveEngine = resolveBotChatInitialEngine({
        thread: bound,
        boundBot: bot,
        selection: threadComposerOverridesRef.current[bound.id],
        fallbackEngine: bot.engine,
      });
      setActiveCustomAgentId(null);
      setLeadEngine(effectiveEngine);
      switchProject(bound.id, bound.repo);
      sendInitialIfNeeded(bound, effectiveEngine);
    };

    if (!opts?.forceNew && opts?.threadId) {
      const target = projects.find((p) => p.id === opts.threadId);
      if (target) {
        openExistingBotThread(target);
        return;
      }
    }
    if (!opts?.forceNew && bot.threadId) {
      const existing = projects.find((p) => p.id === bot.threadId);
      if (existing) {
        openExistingBotThread(existing);
        return;
      }
    }
    if (!opts?.forceNew) {
      const existingBySlug = projects.find(
        (p) =>
          p.threadSource !== 'subagent' &&
          !p.id.includes('::swarm::') &&
          !p.id.startsWith('side:') &&
          p.slug === `${bot.name} (${bot.handle})`,
      );
      if (existingBySlug) {
        const bound = ensureThreadBoundToBot(existingBySlug);
        if (bot.threadId !== bound.id && sharedBots.some((b) => b.id === bot.id)) {
          const reqHostId = activeHostIdRef.current;
          void ipc
            .upsertSharedBot({
              id: bot.id,
              name: bot.name,
              handle: bot.handle,
              description: bot.description,
              hostNodeId: bot.hostNodeId,
              hostNodeName: bot.hostNodeName,
              engine: bot.engine,
              modelId: bot.modelId,
              effort: bot.effort,
              scheduleCron: bot.scheduleCron,
              status: bot.status,
              scopeSummary: bot.scopeSummary,
              threadId: bound.id,
              lastRunAt: bot.lastRunAt,
              lastSummary: bot.lastSummary,
              isSupervisor: bot.isSupervisor,
            })
            .then((updated) => {
              patchSharedBots(reqHostId, (prev) =>
                prev.map((b) => (b.id === updated.id ? updated : b)),
              );
            })
            .catch(() => {});
        }
        openExistingBotThread(bound);
        return;
      }
    }

    setActiveCustomAgentId(null);
    setLeadEngine(bot.engine);

    const botCfg = parseBotOrcaConfig(bot);
    const boundRepoObj = botCfg.boundRepos
      .map((br) => repos.find((r) => r.id === br || r.name === br || r.path === br))
      .find((r): r is RepoWorkspace => Boolean(r));
    const targetRepo = boundRepoObj?.id ?? GLOBAL_SPACE_ID;

    const id = `bot-chat-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    const isExtraNewChat = Boolean(opts?.forceNew);
    const slug = isExtraNewChat ? `${bot.name} · 新对话` : `${bot.name} (${bot.handle})`;
    const titleSource = isExtraNewChat ? 'default' : 'user';
    const fresh: ProjectRun = {
      ...createEmptyDraftThread(targetRepo, id),
      slug,
      titleSource,
      threadSource: 'bot',
      delegatedAgentHandle: bot.handle,
      acpEngine: bot.engine,
    };
    setProjects((prev) => [fresh, ...prev]);
    setActiveRepo(targetRepo);
    setActiveProjId(id);
    setMainView('chat');
    setMobileSideOpen(false);
    setStageOpen(false);
    void ipc
      .createThread({
        id,
        slug,
        repo: targetRepo,
        titleSource,
        threadSource: 'bot',
        delegatedAgentHandle: bot.handle,
      })
      .catch(() => {});

    // Persist primary threadId on the Bot when creating/re-anchoring its Home Chat (never overwrite for extra sessions)
    const isPersistedBot = sharedBots.some((b) => b.id === bot.id);
    if (!isExtraNewChat || !isPersistedBot) {
      const reqHostId = activeHostIdRef.current;
      const nextThreadId = isExtraNewChat ? (bot.threadId ?? null) : id;
      void ipc
        .upsertSharedBot({
          id: isPersistedBot ? bot.id : null,
          name: bot.name,
          handle: bot.handle,
          description: bot.description,
          hostNodeId: bot.hostNodeId,
          hostNodeName: bot.hostNodeName,
          engine: bot.engine,
          modelId: bot.modelId,
          effort: bot.effort,
          scheduleCron: bot.scheduleCron,
          status: bot.status,
          scopeSummary: bot.scopeSummary,
          threadId: nextThreadId,
          lastRunAt: bot.lastRunAt,
          lastSummary: bot.lastSummary,
          isSupervisor: bot.isSupervisor,
        })
        .then((updated) => {
          patchSharedBots(reqHostId, (prev) => {
            const exists = prev.some((b) => b.id === updated.id);
            return exists ? prev.map((b) => (b.id === updated.id ? updated : b)) : [updated, ...prev];
          });
        })
        .catch(() => {});
    }
    sendInitialIfNeeded(fresh, bot.engine);
  };

  const handleSelectStarter = (item: StarterPromptItem) => {
    switch (item.action) {
      case 'open_repo_modal':
        setRepoModalOpen(true);
        return;
      case 'open_settings_providers':
        openSettingsView('providers');
        return;
      case 'open_bots':
        setMainView('bots');
        return;
      case 'open_thread': {
        if (item.targetThreadId) {
          const exists = projectsRef.current.find((p) => p.id === item.targetThreadId);
          if (exists) {
            switchProject(exists.id, item.targetRepoId ?? exists.repo);
            return;
          }
        }
        if (item.prompt?.trim()) {
          void sendPrompt(item.prompt, { targetRepoId: item.targetRepoId ?? undefined });
        }
        return;
      }
      case 'open_bot_chat': {
        const targetBot = item.targetBotId
          ? sharedBots.find((b) => b.id === item.targetBotId)
          : null;
        if (targetBot) {
          handleOpenBotChat(targetBot, {
            threadId: item.targetThreadId ?? undefined,
            initialMessage: item.prompt ?? undefined,
          });
        } else {
          setMainView('bots');
        }
        return;
      }
      case 'fill_composer': {
        if (item.targetRepoId && item.targetRepoId !== activeRepo) {
          setActiveRepo(item.targetRepoId);
          setExpandedRepos((prev) => ({ ...prev, [item.targetRepoId!]: true }));
        }
        const nextDraft = item.prompt ?? '';
        setComposerDraftText(proj.id, nextDraft);
        setMainView('chat');
        composerRef.current?.setDraft(nextDraft);
        composerRef.current?.focus();
        return;
      }
      case 'send_prompt':
      default: {
        const text = item.prompt?.trim() || item.title;
        if (!text) return;
        void sendPrompt(text, { targetRepoId: item.targetRepoId ?? undefined });
      }
    }
  };

  const handleStartAgentServerOnboarding = (opts: { sshTarget?: string }) => {
    const target = (opts.sshTarget ?? '')
      .replace(/[\r\n`]+/g, ' ')
      .trim()
      .slice(0, 128);
    const id = `mesh-ssh-${Date.now()}`;
    const slug = target ? `连接服务器 · ${target}` : '连接外部 Linux 服务器';
    const targetRepo = GLOBAL_SPACE_ID;
    const fresh: ProjectRun = {
      ...createEmptyDraftThread(targetRepo, id),
      slug,
      titleSource: 'user',
      acpEngine: leadEngine,
    };

    setProjects((prev) => [fresh, ...prev]);
    setActiveRepo(targetRepo);
    setActiveProjId(id);
    setMainView('chat');
    setMobileSideOpen(false);
    setStageOpen(false);
    void ipc
      .createThread({
        id,
        slug,
        repo: targetRepo,
        titleSource: 'user',
      })
      .catch(() => {});

    const promptText = target
      ? `请通过 SSH 连接到 \`${target}\`，帮我自动安装 \`keel-server\` 并接入当前的 Keel Connect 网络。\n` +
        `执行步骤：\n` +
        `1. 调用 \`keel_mesh_create_enroll_ticket\`（\`target_role: "super_node"\`）获取最新的一次性一行安装入网命令与本地兜底脚本路径；\n` +
        `2. 通过 SSH 在 \`${target}\` 上运行该一行命令（如果远端无法直接下载脚本，改用返回的 \`sshPipeFallbackCommand\` 推送本地脚本执行）；\n` +
        `3. 安装并启动服务后，等待数秒并调用 \`keel_mesh_list_nodes\` 验证该服务器已上线，然后向我汇报节点 ID、连接方式与状态。`
      : `我想把一台外部 Linux 服务器接入当前的 Keel Connect 个人网络，请帮我通过 SSH 自动安装并连接 \`keel-server\`。\n` +
        `请先用 \`ask_user_questions\` 向我确认目标服务器的 SSH 连接地址（如 \`ubuntu@1.2.3.4\` 或 \`~/.ssh/config\` 别名）以及期望的节点名称；拿到信息后调用 \`keel_mesh_create_enroll_ticket\`（\`target_role: "super_node"\`）并通过 SSH 完成安装、入网与常驻启动，最后调用 \`keel_mesh_list_nodes\` 验证节点已上线。`;

    setTimeout(() => {
      void dispatchAcpPromptTurn({
        threadId: id,
        repoId: targetRepo,
        text: promptText,
        engine: leadEngine,
        customAgentId: activeCustomAgentId,
        initialThread: fresh,
      });
    }, 30);
  };

  const activeRemoteLease: ThreadLeaseSummary | null = useMemo(() => {
    const leases = meshSyncStatus?.activeLeases ?? [];
    const remoteMatch = leases.find(
      (lease) => lease.threadId === proj.id && !lease.isLocalHolder && !lease.released,
    );
    if (remoteMatch) return remoteMatch;
    if (
      (proj.threadSource === 'mesh_sync' || proj.threadSource === 'remote_handoff') &&
      !takenOverLeaseByThread[proj.id]
    ) {
      return {
        threadId: proj.id,
        holderNodeId: 'remote',
        holderNodeName: '远端网格设备',
        leaseEpoch: 1,
        fencingToken: '',
        isLocalHolder: false,
        released: false,
        wipCommitOid: null,
        updatedAt: new Date().toISOString(),
      };
    }
    return null;
  }, [meshSyncStatus?.activeLeases, proj.id, proj.threadSource, takenOverLeaseByThread]);

  /* ── Wave 2 Tracks M + L + Q + R Integration Effects & Handlers ── */

  // Load paginated stream metadata (`load_thread_stream`) & structured clarification Q&A (`list_structured_questions`) per active thread.
  // Also re-hydrates after bootstrap/reconnect (`bootstrapSeq`) so lightweight `list_threads` projections (`stream: []`) never flash blank,
  // while skipping redundant double-fetch when `transport:replay_gap` just hydrated the same active thread.
  useEffect(() => {
    if (isEphemeralDraft || !proj.id) return;
    let cancelled = false;
    const tid = proj.id;

    const skipHint = skipBootstrapStreamHydrationRef.current;
    const skipDuplicateStreamFetch = Boolean(
      skipHint && skipHint.threadId === tid && Date.now() - skipHint.hydratedAt < 5_000,
    );
    if (skipDuplicateStreamFetch) {
      skipBootstrapStreamHydrationRef.current = null;
    }

    if (!skipDuplicateStreamFetch) {
      void ipc
        .loadThreadStream(tid, 60, null)
        .then((page) => {
          if (cancelled) return;
          applyHydratedThreadStreamPage(tid, page);
        })
        .catch(() => {
          if (cancelled) return;
          setStreamPageMetaByThread((prev) => {
            const existing = prev[tid];
            return {
              ...prev,
              [tid]: existing
                ? { ...existing, loading: false, loadFailed: true }
                : {
                    hasMore: false,
                    oldestSeq: null,
                    totalCount: 0,
                    loading: false,
                    loadFailed: true,
                  },
            };
          });
        });
    }

    void ipc
      .listStructuredQuestions(tid)
      .then((sets) => {
        if (cancelled) return;
        setQuestionSetsByThread((prev) => ({ ...prev, [tid]: sets }));
      })
      .catch(() => {});

    return () => {
      cancelled = true;
    };
  }, [proj.id, isEphemeralDraft, bootstrapSeq, applyHydratedThreadStreamPage]);

  // On-demand stream hydration & replay_gap re-hydration for selected child thread under lightweight `list_threads` projection
  useEffect(() => {
    if (!selectedChildThreadId) return;
    const child = projectsRef.current.find((p) => p.id === selectedChildThreadId);
    if (!child) return;
    const alreadyHydratedForBoot =
      hydratedChildBootstrapSeqRef.current.get(selectedChildThreadId) === bootstrapSeq;
    if (child.stream.length > 0 && alreadyHydratedForBoot) return;
    let cancelled = false;
    const tid = selectedChildThreadId;
    const bootSnap = bootstrapSeq;
    const childWasHydrated = hydratedChildBootstrapSeqRef.current.has(tid);
    void ipc
      .loadThreadStream(tid, 60, null)
      .then((page) => {
        if (cancelled) return;
        hydratedChildBootstrapSeqRef.current.set(tid, bootSnap);
        if (page.items.length === 0) return;
        setProjects((prev) =>
          prev.map((p) => {
            if (p.id !== tid) return p;
            const merged = mergeHydratedThreadStream(page.items, p.stream, {
              currentWasHydrated: childWasHydrated,
            });
            return merged === p.stream ? p : { ...p, stream: merged };
          }),
        );
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [selectedChildThreadId, bootstrapSeq]);

  const activeStreamPageMeta = streamPageMetaByThread[proj.id];

  const handleLoadOlderMessages = useCallback(async () => {
    const tid = proj.id;
    const meta = streamPageMetaByThread[tid];
    if (!meta?.hasMore || meta.loading || meta.oldestSeq == null) return;
    setStreamPageMetaByThread((prev) => ({
      ...prev,
      [tid]: { ...meta, loading: true },
    }));
    try {
      const page = await ipc.loadThreadStream(tid, 60, meta.oldestSeq);
      if (page.items.length > 0) {
        setProjects((prev) =>
          prev.map((p) => {
            if (p.id !== tid) return p;
            const existingIds = new Set(p.stream.map((s) => s.id));
            const uniqueOlder = page.items.filter((s) => !existingIds.has(s.id));
            if (uniqueOlder.length === 0) return p;
            return { ...p, stream: [...uniqueOlder, ...p.stream] };
          }),
        );
      }
      setStreamPageMetaByThread((prev) => ({
        ...prev,
        [tid]: {
          hasMore: page.hasMore,
          oldestSeq: page.oldestSeq,
          totalCount: page.totalCount,
          loading: false,
        },
      }));
    } catch (err) {
      setStreamPageMetaByThread((prev) => ({
        ...prev,
        [tid]: { ...meta, loading: false },
      }));
      notify(`加载更早消息失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  }, [proj.id, streamPageMetaByThread, notify]);

  const handleSelectEngineWithHandoff = useCallback(
    (nextEngine: EngineId) => {
      const prevEngine = leadEngine;
      const tid = proj.id;
      if (isCurrentThreadBusy && (activeCustomAgent != null || nextEngine !== prevEngine)) {
        setMidTurnSwitchByThread((prev) => ({ ...prev, [tid]: true }));
      }
      const switchSeq = (configSwitchSeqByThreadRef.current[tid] ?? 0) + 1;
      configSwitchSeqByThreadRef.current[tid] = switchSeq;
      const nextSelection = updateSelectionForEngineSwitch(
        threadComposerOverridesRef.current[tid],
        nextEngine,
      );
      applyThreadComposerOverride(tid, nextSelection);
      setActiveCustomAgentId(null);
      setLeadEngine(nextEngine);
      const currentThread = projectsRef.current.find((p) => p.id === tid);
      const currentPersistedEngine =
        proj.acpEngine ?? inferLastAssistantEngine(currentThread ?? null);
      if (nextEngine === currentPersistedEngine) {
        setHandoffByThread((prev) => {
          if (!prev[tid]) return prev;
          const next = { ...prev };
          delete next[tid];
          return next;
        });
      } else if (nextEngine !== prevEngine && !isEphemeralDraft && proj.stream.length > 0) {
        void ipc
          .previewEngineHandoff(tid, nextEngine)
          .then((summary) => {
            if (summary && configSwitchSeqByThreadRef.current[tid] === switchSeq) {
              setHandoffByThread((prev) => ({ ...prev, [tid]: summary }));
            }
          })
          .catch(() => {});
      }
    },
    [
      activeCustomAgent,
      applyThreadComposerOverride,
      isCurrentThreadBusy,
      isEphemeralDraft,
      leadEngine,
      proj.acpEngine,
      proj.id,
      proj.stream.length,
    ],
  );

  const handleRunLoginCommandInTerminal = useCallback(
    async (spec: EngineLoginCommandSpec, mode: 'login' | 'install' = 'login') => {
      const cmdLine =
        mode === 'install'
          ? spec.installCommand
          : [spec.command, ...spec.args].filter(Boolean).join(' ');
      if (!cmdLine.trim()) return;
      setRunningLoginCommand(true);
      try {
        const ptyKey = `${proj.id}:main`;
        const cwd = proj.worktreePath || activeRepoObj?.path || '~';
        openRightTab('pty');
        await handleAttachPty(ptyKey, cwd);
        await new Promise((r) => setTimeout(r, 260));
        await handleSendPtyCommand(ptyKey, `${cmdLine}\n`);
        notify(`已在内置终端启动：${cmdLine}`, 'emerald');
      } catch (err) {
        notify(`启动终端登录失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      } finally {
        setRunningLoginCommand(false);
      }
    },
    [activeRepoObj?.path, notify, proj.id, proj.worktreePath],
  );

  const handleTurnErrorRelogin = useCallback(
    async (engineOverride?: EngineId | null) => {
      const targetEngine = engineOverride ?? turnErrorByThread[proj.id]?.engine ?? leadEngine;
      try {
        const loginRes = await ipc.loginAcpEngine(targetEngine).catch(() => null);
        if (loginRes?.ok && loginRes.authenticated) {
          notify(loginRes.message || `${ENGINE_META[targetEngine]?.name ?? targetEngine} 已完成认证`, 'emerald');
          void refreshEngineHealthInBackground();
          return;
        }
        const spec = await ipc.getEngineLoginCommand(targetEngine);
        await handleRunLoginCommandInTerminal(spec, 'login');
      } catch (err) {
        notify(`触发登录失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      }
    },
    [handleRunLoginCommandInTerminal, leadEngine, notify, proj.id, refreshEngineHealthInBackground, turnErrorByThread],
  );

  const resolveLastUserTurnForRetry = useCallback(() => {
    const cached = lastSubmittedPromptByThreadRef.current.get(proj.id);
    if (cached && (cached.text.trim() || cached.attachments?.length)) {
      return cached;
    }
    for (let i = proj.stream.length - 1; i >= 0; i -= 1) {
      const item = proj.stream[i];
      if (item.type === 'user') {
        return {
          text: item.text,
          mention: item.mention,
          engine: leadEngine,
          customAgentId: activeCustomAgent?.id ?? null,
          attachments: item.attachments,
        };
      }
    }
    return null;
  }, [activeCustomAgent?.id, leadEngine, proj.id, proj.stream]);

  const handleTurnErrorRetry = useCallback(
    async (overrideEngine?: EngineId) => {
      if (busyThreadsRef.current.has(proj.id)) {
        notify('当前回复尚未完成，请稍候', 'amber');
        return;
      }
      const lastPrompt = resolveLastUserTurnForRetry();
      if (!lastPrompt) {
        const draftVal = composerRef.current?.getDraft().trim();
        if (draftVal) {
          await sendPromptRef.current?.(draftVal, { fromComposer: true });
          return;
        }
        notify('未找到上一轮提问内容，请在输入框重新发送', 'amber');
        composerRef.current?.focus();
        return;
      }
      const targetEngine = overrideEngine ?? lastPrompt.engine ?? leadEngine;
      if (overrideEngine && overrideEngine !== leadEngine) {
        handleSelectEngineWithHandoff(overrideEngine);
      }
      setTurnErrorByThread((prev) => {
        const next = { ...prev };
        delete next[proj.id];
        return next;
      });
      setThreadAcpError(proj.id, null);
      await dispatchAcpPromptTurn({
        threadId: proj.id,
        repoId: proj.repo,
        text: lastPrompt.text,
        mention: lastPrompt.mention,
        engine: targetEngine,
        customAgentId: overrideEngine ? null : lastPrompt.customAgentId ?? null,
        attachments: lastPrompt.attachments,
        initialThread: proj,
      });
    },
    [handleSelectEngineWithHandoff, leadEngine, notify, proj, resolveLastUserTurnForRetry, setThreadAcpError],
  );

  const handleTurnErrorCompactAndRetry = useCallback(async () => {
    setTurnErrorByThread((prev) => {
      const next = { ...prev };
      delete next[proj.id];
      return next;
    });
    setThreadAcpError(proj.id, null);
    await handleCompactContext();
    await handleTurnErrorRetry();
  }, [handleCompactContext, handleTurnErrorRetry, proj.id, setThreadAcpError]);

  const handleSubmitStructuredAnswers = useCallback(
    async (questionSetId: string, answers: StructuredQuestionAnswer[]) => {
      setSubmittingQaId(questionSetId);
      try {
        const updated = await ipc.submitStructuredQuestionAnswers(questionSetId, answers);
        setQuestionSetsByThread((prev) => ({
          ...prev,
          [updated.threadId]: (prev[updated.threadId] ?? []).map((q) =>
            q.id === updated.id ? updated : q,
          ),
        }));
        if (updated.surface === 'todo_sidebar' || updated.todoId) {
          // Non-blocking right-stage Todo decision (AC-3): backend already emitted `todo:updated`
          // to patch `botTodos` & detail timeline and enqueued an invisible `AgentWake` onto the
          // owning Bot's thread. Do NOT send a visible user bubble into main chat.
          setTodoDetailNonce((n) => n + 1);
          notify('已提交事项拍板，负责 Bot 正在后台同步处理', 'emerald');
        } else if (updated.deliveredInTurn) {
          // Answers were handed directly into the waiting in-turn `ask_user_questions` MCP call:
          // do NOT send a separate user chat message or enqueue anything into the thread queue.
          notify('已将你的选择直接回传给当前智能体', 'emerald');
        } else {
          // Waiter already timed out/ended (or native bridged question): fall back to follow-up prompt.
          const summaryPrompt = formatStructuredQuestionAnswersSummary(updated, answers);
          await sendPromptRef.current?.(summaryPrompt, {
            targetThreadId: updated.threadId || activeProjIdRef.current,
          });
          notify('已提交澄清回复并继续推进', 'emerald');
        }
      } catch (err) {
        notify(`提交澄清回复失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        throw err;
      } finally {
        setSubmittingQaId(null);
      }
    },
    [notify],
  );

  const handleImportIssueAsTask = useCallback(
    async (issue: ForgeIssueItem) => {
      const targetRepo = proj.repo !== GLOBAL_SPACE_ID ? proj.repo : activeRepo;
      const slugRaw = `#${issue.number} ${issue.title}`.trim();
      const slug = slugRaw.length > 24 ? `${slugRaw.slice(0, 23)}…` : slugRaw;
      const id = `issue-${issue.number}-${Date.now()}`;
      const fresh = createEmptyDraftThread(targetRepo, id);
      fresh.slug = slug;
      setProjects((prev) => [fresh, ...prev]);
      setActiveRepo(targetRepo);
      setActiveProjId(id);
      setMainView('chat');
      await ipc.createThread({ id, slug, repo: targetRepo }).catch(() => {});
      const prompt = [
        `请根据以下 Issue 需求进行调研并制定/执行实现方案：`,
        `### Issue #${issue.number}: ${issue.title}`,
        issue.url ? `链接：${issue.url}` : '',
        issue.labels.length > 0 ? `标签：${issue.labels.join(', ')}` : '',
        issue.body ? `\n${issue.body}` : '',
      ]
        .filter(Boolean)
        .join('\n');
      notify(`已从 Issue #${issue.number} 创建新线程`, 'emerald');
      await dispatchAcpPromptTurn({
        threadId: id,
        repoId: targetRepo,
        text: prompt,
        engine: leadEngine,
        customAgentId: activeCustomAgent?.id ?? null,
        initialThread: fresh,
      });
    },
    [activeCustomAgent?.id, activeRepo, leadEngine, notify, proj.repo],
  );

  const handleReopenOnboarding = useCallback(() => {
    writeOnboardingSkipped(false);
    setOnboardingSkipped(false);
    setForceShowOnboarding(true);
    setMainView('chat');
    void refreshEngineHealthInBackground();
  }, [refreshEngineHealthInBackground]);

  const onboardingProbes = useMemo<EngineHealthProbeResult[]>(() => {
    const probedList = Object.values(engineHealthById).filter(
      (p): p is EngineHealthProbeResult => Boolean(p),
    );
    if (probedList.length > 0) return probedList;
    return engines.map((e) => ({
      engineId: e.id,
      installed: e.installed,
      binaryPath: e.resolvedPath ?? null,
      version: e.version ?? null,
      authStatus: e.installed && e.supportsAcp ? 'authenticated' : 'unknown',
      ready: e.installed && e.enabled && e.supportsAcp,
      accountHint: null,
      quotaHint: null,
      capabilities: {
        supportsResume: true,
        supportsFork: e.id === 'AGY' || e.id === 'CLAUDE',
        supportsSetMode: true,
        supportsSlashCommands: true,
        supportsPlan: true,
        supportsImage: true,
      },
      detail: e.description || e.installHint || '',
      loginCommandHint: e.binary ? `${e.binary} login` : null,
    }));
  }, [engineHealthById, engines]);

  const isHydratingActiveStream =
    !isEphemeralDraft &&
    proj.stream.length === 0 &&
    !activeLiveSessionId &&
    !sessionCreatedEmptyThreadIdsRef.current.has(proj.id) &&
    (activeStreamPageMeta == null || activeStreamPageMeta.loading);

  const showOnboardingWizard =
    forceShowOnboarding ||
    (enginesProbedOnce &&
      !onboardingSkipped &&
      proj.stream.length === 0 &&
      !activeLiveSessionId &&
      !isHydratingActiveStream);

  const activeTurnError = turnErrorByThread[proj.id] ?? null;
  const activeHandoff = handoffByThread[proj.id] ?? null;
  const activeQuestionSets = useMemo(() => {
    const list = questionSetsByThread[proj.id] ?? [];
    return [...list].sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  }, [questionSetsByThread, proj.id]);

  const pendingQuestionSets = useMemo(
    () =>
      activeQuestionSets.filter(
        (q) => q.status === 'pending' && q.surface !== 'todo_sidebar' && !q.todoId,
      ),
    [activeQuestionSets],
  );

  const turnErrorFallbackEngines = useMemo<TurnErrorFallbackEngine[]>(() => {
    const failedEngine = activeTurnError?.engine ?? leadEngine;
    return engines
      .filter((e) => e.id !== failedEngine)
      .map((e) => {
        const health = engineHealthById[e.id];
        return {
          id: e.id,
          name: e.name,
          installed: health?.installed ?? e.installed,
          ready: health?.ready ?? (e.enabled && e.supportsAcp),
          accountHint: health?.accountHint ?? null,
          detail: health?.detail ?? e.description,
        };
      });
  }, [activeTurnError?.engine, engineHealthById, engines, leadEngine]);

  // Stable action ref for React.memo-wrapped `<StreamItemRow />` inside `<VirtualizedStreamList />`
  const streamRowActionsRef = useRef<StreamItemRowActions>({
    onOpenFile: () => {},
    onOpenUrl: () => {},
    onPreviewImage: () => {},
    onEditResend: () => {},
    onRestoreCheckpoint: () => {},
    onFork: () => {},
    onRetry: () => {},
    onToggleMemLine: () => {},
    onUpdateStreamItem: () => {},
    onDeleteMemory: () => {},
    onOpenArtifact: () => {},
    onToggleCapsule: () => {},
    onOpenRightTab: () => {},
    onSelectDiffFile: () => {},
    onShipPr: () => {},
    onOpenChildInSide: () => {},
    onOpenChildInMain: () => {},
    onReplyDelegatedQuestion: async () => {},
    onCancelDelegatedChild: () => {},
    onNotify: () => {},
  });
  streamRowActionsRef.current = {
    onOpenFile: handleOpenLocalFile,
    onOpenUrl: handleOpenExternalUrl,
    onOpenTodo: handleOpenTodoRef,
    onPreviewImage: setPreviewImageAtt,
    onEditResend: handleEditResendTurn,
    onRestoreCheckpoint: (ckptId) => handleOpenCheckpointRestore(ckptId),
    onFork: (tid) => void handleForkTurn(tid),
    onRetry: (tid) => void handleRetryTurn(tid),
    onToggleMemLine: (itemId) =>
      setOpenMemLines((prev) => ({ ...prev, [itemId]: !prev[itemId] })),
    onUpdateStreamItem: updateStreamItem,
    onDeleteMemory: (memoryId, toastMsg) => void handleDeleteMemory(memoryId, toastMsg),
    onOpenArtifact: openArtifact,
    onToggleCapsule: (itemId) =>
      setExpandedCapsules((prev) => ({ ...prev, [itemId]: !prev[itemId] })),
    onOpenRightTab: openRightTab,
    onSelectDiffFile: (fIdx) => {
      updateProj((p) => ({ ...p, activeFileIdx: fIdx }), { activeFileIdx: fIdx });
      openRightTab('review');
    },
    onShipPr: () => void handleShipPr(),
    onOpenChildInSide: handleOpenChildInSide,
    onOpenChildInMain: handleOpenChildInMain,
    onReplyDelegatedQuestion: handleReplyDelegatedQuestion,
    onCancelDelegatedChild: handleCancelDelegatedChild,
    onNotify: notify,
  };

  const activeRepoFirewall = Boolean(activeRepoObj?.firewall);
  const visibleStream = useMemo(
    () =>
      filterVisibleStreamItems(proj.stream, {
        artifacts: proj.artifacts,
        globalAgents,
        repoFirewall: activeRepoFirewall,
      }),
    [proj.stream, proj.artifacts, globalAgents, activeRepoFirewall],
  );
  const childByIdMap = useMemo(() => {
    const map = new Map<string, ProjectRun>();
    for (const p of projects) {
      if (p.parentThreadId === proj.id) map.set(p.id, p);
    }
    return map;
  }, [projects, proj.id]);

  const renderVirtualizedStreamItem = useCallback(
    (item: StreamItem, msgIdx: number) => {
      const turnCkpt = item.type === 'user' ? activeThreadCheckpointsByTurnId.get(item.id) : undefined;
      let activeArtIdForRow: string | null = null;
      if (stageOpen && stageTab === 'artifact' && activeArtifact) {
        if (item.type === 'assistant') {
          const ids = item.artifactIds ?? (item.artifactId ? [item.artifactId] : []);
          if (ids.includes(activeArtifact.id)) activeArtIdForRow = activeArtifact.id;
        } else if (item.type === 'deliverable' && item.artifactId === activeArtifact.id) {
          activeArtIdForRow = activeArtifact.id;
        }
      }
      const isChildActive =
        item.type === 'delegation_card' &&
        stageOpen &&
        stageTab === 'subthread' &&
        selectedChildThreadId === item.childThreadId;

      return (
        <StreamItemRow
          item={item}
          msgIdx={msgIdx}
          isRecent={recentStreamIds.has(item.id)}
          repoPath={activeRepoObj?.path}
          repoFirewall={activeRepoFirewall}
          projArtifacts={proj.artifacts}
          projFiles={proj.files}
          projPrNumber={proj.prNumber}
          activeArtifactIdForRow={activeArtIdForRow}
          isChildActive={isChildActive}
          checkpointId={turnCkpt?.checkpointId ?? null}
          checkpointLabel={turnCkpt?.label ?? null}
          isBusy={isCurrentThreadBusy}
          globalAgents={globalAgents}
          childProj={item.type === 'delegation_card' ? childByIdMap.get(item.childThreadId) : undefined}
          swarmInstalled={
            swarmInstalled ||
            supportsNativeSwarmFor(proj.id, leadEngine, activeCustomAgent?.id ?? null)
          }
          memOpen={Boolean(openMemLines[item.id])}
          capsuleOpen={Boolean(expandedCapsules[item.id])}
          actionsRef={streamRowActionsRef}
        />
      );
    },
    [
      activeArtifact,
      activeCustomAgent?.id,
      activeRepoFirewall,
      activeRepoObj?.path,
      activeThreadCheckpointsByTurnId,
      childByIdMap,
      expandedCapsules,
      globalAgents,
      isCurrentThreadBusy,
      leadEngine,
      openMemLines,
      proj.artifacts,
      proj.files,
      proj.id,
      proj.prNumber,
      recentStreamIds,
      selectedChildThreadId,
      stageOpen,
      stageTab,
      supportsNativeSwarmFor,
      swarmInstalled,
    ],
  );

  const handleTakeOverActiveThread = async () => {
    if (!activeRemoteLease || takingOverThreadId === proj.id) return;
    setTakingOverThreadId(proj.id);
    try {
      const res = await ipc.meshTakeOverThread({
        threadId: proj.id,
        mailboxMode: meshSyncStatus?.mailboxMode ?? null,
        mailboxPath: meshSyncStatus?.mailboxTarget ?? null,
        repoPath: activeRepoObj?.path ?? null,
        captureShadowWip: true,
      });
      setTakenOverLeaseByThread((prev) => ({ ...prev, [proj.id]: res.leaseEpoch }));
      setMeshSyncStatus((prev) => {
        if (!prev) return prev;
        const selfName =
          meshStatus?.nodes.find((n) => n.isSelf)?.displayName ?? '本机';
        const updatedLease: ThreadLeaseSummary = {
          threadId: res.threadId,
          holderNodeId: res.holderNodeId,
          holderNodeName: selfName,
          leaseEpoch: res.leaseEpoch,
          fencingToken: res.fencingToken,
          isLocalHolder: true,
          released: false,
          wipCommitOid: res.wipCommitOid,
          updatedAt: res.takenOverAt,
        };
        return {
          ...prev,
          activeLeases: [
            ...prev.activeLeases.filter((l) => l.threadId !== res.threadId),
            updatedLease,
          ],
          lastSyncedAt: res.takenOverAt,
        };
      });
      const packKb = (res.rehydrationPackBytes / 1024).toFixed(1);
      notify(
        res.divergedRef
          ? `${res.message}（检测到并发分叉，已无损保留 ${res.divergedRef}）`
          : `${res.message} · 上下文水合 ${packKb} KiB`,
        res.divergedRef ? 'amber' : 'emerald',
      );
      composerRef.current?.focus();
    } catch (err) {
      notify(`本地接管失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setTakingOverThreadId(null);
    }
  };

  const handleOpenRemoteDebug = (nodeId: string) => {
    setRemoteDebugNodeId(nodeId);
    openRightTab('remote');
  };

  // Keep event-listener callback refs fresh on every render
  switchProjectRef.current = switchProject;
  startNewChatRef.current = startNewChat;
  openSettingsViewRef.current = openSettingsView;
  checkUpdatesRef.current = handleCheckUpdates;

  const whatsNewVisible =
    whatsNewModal.open && (whatsNewModal.mode === 'manual' || !showOnboardingWizard);

  // Level-3 fallback: lazily query online Gitea Release notes for currentVersion ONLY if
  // both cached notes and bundled CHANGELOG.md lacked content for this version.
  // StrictMode & early-close safe: resets loading on unmount and allows retry on transient errors.
  const whatsNewShouldFetchOnline =
    whatsNewVisible && resolvedWhatsNew.source === 'empty' && Boolean(currentAppVersion);

  useEffect(() => {
    if (!whatsNewShouldFetchOnline) {
      setLoadingWhatsNewOnline(false);
      return;
    }
    if (fetchedOnlineWhatsNewVersionRef.current === currentAppVersion) return;
    let cancelled = false;
    setLoadingWhatsNewOnline(true);
    void ipc
      .updaterCheck(false, `v${currentAppVersion}`)
      .then((res) => {
        if (cancelled) return;
        if (!res.error) {
          fetchedOnlineWhatsNewVersionRef.current = currentAppVersion;
          if (isSameVersion(res.latestVersion, currentAppVersion)) {
            setOnlineCurrentRelease({
              version: res.latestVersion,
              releaseTag: res.releaseTag,
              releaseName: res.releaseName,
              notes: res.releaseNotes,
              pubDate: res.publishedAt,
              htmlUrl: res.htmlUrl,
            });
          }
        }
      })
      .catch(() => {
        // Leave fetchedOnlineWhatsNewVersionRef unset so user can retry on next open
      })
      .finally(() => {
        if (!cancelled) setLoadingWhatsNewOnline(false);
      });
    return () => {
      cancelled = true;
      setLoadingWhatsNewOnline(false);
    };
  }, [whatsNewShouldFetchOnline, currentAppVersion]);

  const activeWorkForRestart = useMemo(
    () =>
      restartConfirmOpen
        ? summarizeActiveWorkForRestart({ runningThreadIds, projects })
        : IDLE_ACTIVE_WORK,
    [restartConfirmOpen, runningThreadIds, projects],
  );

  // Overlay blocking state: true whenever ANY modal, settings view, or popover overlays the stage
  const isOverlayBlocking = Boolean(
    mainView !== 'chat' ||
      globalSearchOpen ||
      cmdOpen ||
      shortcutsOpen ||
      gitPopoverOpen ||
      restoreCheckpointTarget ||
      repoModalOpen ||
      accountModalOpen ||
      createAgentOpen ||
      delegateModalOpen ||
      handoffModalOpen ||
      confirmState ||
      restartConfirmOpen ||
      whatsNewVisible ||
      previewImageAtt ||
      popover !== null ||
      projMenu !== null ||
      mainCtxMenu !== null ||
      headMenuOpen ||
      agentMenuOpen ||
      launcherOpen ||
      mobileSideOpen ||
      triageInboxOpen ||
      swarmInspectorOpen ||
      (desktopStatus?.pendingRequests?.some((r) => r.direction !== 'outbound') ?? false),
  );

  // macOS trackpad two-finger horizontal swipe navigation (`⌘[` / `⌘]`) on main chat pane
  const historySwipeState = useHistorySwipe({
    targetRef: mainChatPaneRef,
    canGoBack: navHistoryMeta.canBack,
    canGoForward: navHistoryMeta.canForward,
    onBack: () => navigateHistoryStep('back', false),
    onForward: () => navigateHistoryStep('forward', false),
    enabled: mainView === 'chat' && !isOverlayBlocking,
  });

  // Unified Triage Inbox data & handlers for TitleBar popover
  const triageInboxProps = useMemo<Omit<TriageInboxPopoverProps, 'placement' | 'compact'>>(() => {
    const repoNameById = new Map(repos.map((r) => [r.id, r.name]));
    const projectById = new Map(projects.map((p) => [p.id, p]));

    const approvals: TriageApprovalItem[] = [];

    for (const ev of pendingPermissions) {
      const targetThread = projectById.get(ev.threadId);
      approvals.push({
        id: ev.requestId,
        kind: 'permission',
        requestId: ev.requestId,
        sessionId: ev.sessionId,
        threadId: ev.threadId,
        threadTitle: targetThread?.slug ?? '当前对话',
        repoName:
          targetThread && targetThread.repo !== GLOBAL_SPACE_ID
            ? repoNameById.get(targetThread.repo) ?? null
            : null,
        engine: ev.engine,
        title: ev.title,
        description: ev.description,
        commandPreview: ev.description || ev.title,
        options: ev.options,
      });
    }

    for (const [tid, sets] of Object.entries(questionSetsByThread)) {
      if (threadFlags[tid]?.archived) continue;
      const targetThread = projectById.get(tid);
      if (!targetThread) continue;
      for (const qSet of sets) {
        if (qSet.status !== 'pending') continue;
        if (qSet.surface === 'todo_sidebar' || qSet.todoId) continue;
        const firstPrompt = qSet.questions[0]?.question?.trim() || null;
        const countHint =
          qSet.questions.length > 1 ? `共 ${qSet.questions.length} 个问题` : null;
        approvals.push({
          id: `qa:${qSet.id}`,
          kind: 'question',
          threadId: tid,
          threadTitle: targetThread.slug,
          repoName:
            targetThread.repo !== GLOBAL_SPACE_ID
              ? repoNameById.get(targetThread.repo) ?? null
              : null,
          engine: targetThread.acpEngine ?? null,
          title: qSet.title || '待确认的澄清问题',
          description: firstPrompt
            ? countHint
              ? `${firstPrompt}（${countHint}）`
              : firstPrompt
            : countHint,
          risk: 'medium',
          riskLabel: '待回答',
          actionLabel: '前往回答',
          createdAt: qSet.createdAt,
        });
      }
    }

    for (const p of topLevelProjects) {
      if (threadFlags[p.id]?.archived) continue;
      for (const s of p.stream) {
        if (s.type !== 'product_decision' || s.resolved) continue;
        approvals.push({
          id: `dec:${p.id}:${s.id}`,
          kind: 'decision',
          threadId: p.id,
          threadTitle: p.slug,
          repoName: p.repo !== GLOBAL_SPACE_ID ? repoNameById.get(p.repo) ?? null : null,
          engine: p.acpEngine ?? null,
          title: s.title || '需要你拍板决定',
          description: s.options.length > 0 ? s.options.map((o) => o.label).join(' · ') : null,
          risk: 'medium',
          riskLabel: '待决策',
          actionLabel: '前往决策',
        });
      }
    }

    for (const { todo, threadId: resolvedTid } of pendingDecisionTodoIndex.entries) {
      if (resolvedTid && threadFlags[resolvedTid]?.archived) continue;
      const targetThread = resolvedTid ? projectById.get(resolvedTid) : undefined;
      approvals.push({
        id: `todo-dec:${todo.id}`,
        kind: 'decision',
        threadId: resolvedTid,
        threadTitle: targetThread?.slug ?? todo.threadTitle ?? todo.botName ?? '事项板',
        repoName:
          targetThread && targetThread.repo !== GLOBAL_SPACE_ID
            ? repoNameById.get(targetThread.repo) ?? null
            : null,
        engine: targetThread?.acpEngine ?? null,
        title: `#${todo.seq} ${todo.title}`,
        description: `${todo.botName || todo.botHandle || 'Bot'} · 侧栏事项待拍板`,
        risk: 'medium',
        riskLabel: '待拍板',
        actionLabel: '前往拍板',
        todoRef: String(todo.seq),
        createdAt: todo.updatedAt,
      });
    }

    for (const c of projects) {
      if (c.threadSource !== 'subagent' || c.delegatedStatus !== 'waiting_reply') continue;
      const parentId = c.parentThreadId ?? c.id;
      if (threadFlags[parentId]?.archived) continue;
      const parentThread = projectById.get(parentId);
      const repoId = parentThread?.repo ?? c.repo;
      approvals.push({
        id: `child-q:${c.id}`,
        kind: 'child_question',
        threadId: parentId,
        threadTitle: parentThread?.slug ?? c.slug,
        repoName: repoId !== GLOBAL_SPACE_ID ? repoNameById.get(repoId) ?? null : null,
        engine: c.acpEngine ?? parentThread?.acpEngine ?? null,
        title: `@${c.slug.replace(/^@/, '')} 等待你的回复`,
        description: c.pendingQuestion?.question ?? '子代理提出了需要确认的问题',
        risk: 'medium',
        riskLabel: '子代理提问',
        actionLabel: '前往回复',
        createdAt: c.pendingQuestion?.createdAt ?? null,
      });
    }

    const interrupted: TriageInterruptedItem[] = Object.entries(turnErrorByThread)
      .filter((entry): entry is [string, { engine: EngineId | null; error: AcpTurnError }] =>
        Boolean(entry[1]),
      )
      .map(([tid, rec]) => {
        const targetThread = projectById.get(tid);
        return {
          id: `err:${tid}`,
          threadId: tid,
          threadTitle: targetThread?.slug ?? tid,
          repoName:
            targetThread && targetThread.repo !== GLOBAL_SPACE_ID
              ? repoNameById.get(targetThread.repo) ?? null
              : null,
          engine: rec.engine ?? targetThread?.acpEngine ?? null,
          reason: rec.error.message || rec.error.title || '执行异常中断',
          errorCode: rec.error.kind?.type ?? null,
        };
      });

    const completed: TriageCompletedItem[] = [];
    for (const p of topLevelProjects) {
      if (
        seenSessions[p.id] !== false ||
        runningThreadIds.has(p.id) ||
        turnErrorByThread[p.id] ||
        threadFlags[p.id]?.archived
      ) {
        continue;
      }
      let lastAssistant: Extract<StreamItem, { type: 'assistant' }> | undefined;
      let lastSummary: Extract<StreamItem, { type: 'auto_summary' }> | undefined;
      for (let i = p.stream.length - 1; i >= 0; i -= 1) {
        const it = p.stream[i];
        if (!lastAssistant && it.type === 'assistant' && hasVisibleAssistantContent(it)) {
          lastAssistant = it;
          break;
        }
        if (!lastSummary && it.type === 'auto_summary') {
          lastSummary = it;
        }
      }
      if (!lastAssistant && !lastSummary) continue;

      const add = p.files.reduce((acc, f) => acc + (f.add || 0), 0);
      const del = p.files.reduce((acc, f) => acc + (f.del || 0), 0);
      let summary: string | null = null;
      if (lastAssistant) {
        const cleanText = sanitizeAssistantDisplayText(lastAssistant.text);
        if (cleanText.trim()) {
          summary = summarizeNotificationText(cleanText, { maxChars: 96 });
        } else if (lastAssistant.toolCalls?.length) {
          summary = `已执行 ${lastAssistant.toolCalls.length} 项操作`;
        } else if (lastAssistant.thought?.trim()) {
          summary = summarizeNotificationText(lastAssistant.thought, { maxChars: 96 });
        }
      } else if (lastSummary) {
        summary = summarizeNotificationText(lastSummary.headline, { maxChars: 96 });
      }
      completed.push({
        id: `done:${p.id}`,
        threadId: p.id,
        threadTitle: p.slug,
        repoName: p.repo !== GLOBAL_SPACE_ID ? repoNameById.get(p.repo) ?? null : null,
        engine: p.acpEngine ?? (lastAssistant ? lastAssistant.engine : null),
        summary,
        filesChanged: p.files.length || null,
        add: add || null,
        del: del || null,
        completedAt: lastAssistant ? lastAssistant.time ?? null : null,
      });
    }

    const botRuns: TriageBotRunItem[] = recentBotRuns.slice(0, 12).map((run) => ({
      id: run.id,
      botId: run.botId,
      botName: run.botName,
      threadId: run.threadId ?? null,
      status: run.status,
      triggerKind: run.triggerKind,
      engine: run.engine ?? null,
      outputSummary: run.outputSummary
        ? summarizeNotificationText(run.outputSummary, { maxChars: 96 })
        : null,
      startedAt: run.startedAt ?? null,
      finishedAt: run.finishedAt ?? null,
      durationMs: run.durationMs ?? null,
    }));

    return {
      approvals,
      interrupted,
      completed,
      botRuns,
      open: triageInboxOpen,
      onOpenChange: setTriageInboxOpen,
      onJumpToThread: (threadId) => {
        setSeenSessions((prev) => (prev[threadId] === false ? { ...prev, [threadId]: true } : prev));
        setStageFull(false);
        const target = projectsRef.current.find((p) => p.id === threadId);
        if (target) {
          switchProject(target.id, target.repo);
        } else {
          setMainView('chat');
        }
      },
      onJumpToTodo: (threadId, todoRef) => {
        if (threadId) {
          setSeenSessions((prev) =>
            prev[threadId] === false ? { ...prev, [threadId]: true } : prev,
          );
          setStageFull(false);
          const target = projectsRef.current.find((p) => p.id === threadId);
          if (target) {
            setRightStageThreadMemoryActiveTab(target.id, 'todo');
            switchProject(target.id, target.repo);
          } else {
            setMainView('chat');
          }
        } else {
          setMainView('chat');
        }
        setSelectedTodoRef(todoRef);
        openRightTab('todo');
      },
      onApproveOnce: async (item) => {
        const ev = pendingPermissions.find((p) => p.requestId === (item.requestId ?? item.id));
        if (!ev) return;
        const allowOpt =
          ev.options.find(
            (o) => o.kind?.toLowerCase().includes('allow_once') || o.kind?.toLowerCase() === 'allow',
          ) ??
          ev.options.find((o) => o.kind?.toLowerCase().includes('allow')) ??
          ev.options[0];
        if (allowOpt) {
          await handleRespondPermission(ev, allowOpt.id, allowOpt.label);
        }
      },
      onAlwaysAllowPrefix: async (item, prefix) => {
        const ev = pendingPermissions.find((p) => p.requestId === (item.requestId ?? item.id));
        const targetThread = projectsRef.current.find((p) => p.id === item.threadId);
        const repoId =
          targetThread && targetThread.repo !== GLOBAL_SPACE_ID ? targetThread.repo : null;
        try {
          await ipc.upsertPermissionRule({
            scope: repoId ? 'repo' : 'global',
            repoId,
            action: 'allow',
            matchKind: 'command_prefix',
            pattern: prefix,
            note: '统一收件箱 · 总是允许此前缀',
          });
          notify(`已添加允许前缀规则：${prefix}`, 'emerald');
        } catch (err) {
          notify(`保存规则失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
        }
        if (ev) {
          const alwaysOpt =
            ev.options.find((o) => o.kind?.toLowerCase().includes('allow_always')) ??
            ev.options.find((o) => o.kind?.toLowerCase().includes('allow')) ??
            ev.options[0];
          if (alwaysOpt) {
            await handleRespondPermission(ev, alwaysOpt.id, alwaysOpt.label);
          }
        }
      },
      onDenyApproval: async (item) => {
        const ev = pendingPermissions.find((p) => p.requestId === (item.requestId ?? item.id));
        if (!ev) return;
        const denyOpt =
          ev.options.find(
            (o) =>
              o.kind?.toLowerCase().includes('reject') ||
              o.kind?.toLowerCase().includes('deny') ||
              o.kind?.toLowerCase().includes('cancel'),
          ) ?? ev.options[ev.options.length - 1];
        if (denyOpt) {
          await handleRespondPermission(ev, denyOpt.id, denyOpt.label);
        }
      },
      onJumpAndRetry: async (threadId) => {
        const target = projectsRef.current.find((p) => p.id === threadId);
        if (!target) return;
        setTurnErrorByThread((prev) => {
          if (!prev[threadId]) return prev;
          const next = { ...prev };
          delete next[threadId];
          return next;
        });
        switchProject(target.id, target.repo);
        if (busyThreadsRef.current.has(threadId)) return;
        const cached = lastSubmittedPromptByThreadRef.current.get(threadId);
        if (cached) {
          await dispatchAcpPromptTurn({
            threadId: target.id,
            repoId: target.repo,
            text: cached.text,
            mention: cached.mention,
            engine: cached.engine,
            customAgentId: cached.customAgentId,
            attachments: cached.attachments,
            initialThread: target,
          });
          return;
        }
        const lastUser = [...target.stream].reverse().find((it) => it.type === 'user');
        if (lastUser && lastUser.type === 'user') {
          await dispatchAcpPromptTurn({
            threadId: target.id,
            repoId: target.repo,
            text: lastUser.text,
            mention: lastUser.mention,
            engine: target.acpEngine ?? leadEngine,
            customAgentId: null,
            attachments: lastUser.attachments,
            initialThread: target,
          });
        }
      },
      onMarkRead: (threadId) => {
        setSeenSessions((prev) => ({ ...prev, [threadId]: true }));
      },
      onMarkAllRead: () => {
        setSeenSessions((prev) => {
          const next = { ...prev };
          for (const c of completed) {
            next[c.threadId] = true;
          }
          return next;
        });
      },
      onJumpToBotThread: (threadId, botId) => {
        if (threadId) {
          const target = projectsRef.current.find((p) => p.id === threadId);
          if (target) {
            switchProject(target.id, target.repo);
            return;
          }
        }
        setSelectedBotId(botId);
        setMainView('bots');
      },
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    repos,
    projects,
    topLevelProjects,
    pendingPermissions,
    questionSetsByThread,
    pendingDecisionTodoIndex,
    runningThreadIds,
    turnErrorByThread,
    seenSessions,
    proj.id,
    threadFlags,
    recentBotRuns,
    triageInboxOpen,
    leadEngine,
    openRightTab,
  ]);

  const activeDiffTotals = useMemo(() => {
    if (proj.repo === GLOBAL_SPACE_ID || proj.files.length === 0) return null;
    let add = 0;
    let del = 0;
    for (const f of proj.files) {
      add += f.add || 0;
      del += f.del || 0;
    }
    return { count: proj.files.length, add, del };
  }, [proj.repo, proj.files]);

  const displayProjMenu = projMenu ?? lastProjMenuRef.current;
  const projMenuRepo = displayProjMenu ? repos.find((x) => x.id === displayProjMenu.repoId) : undefined;
  const projMenuRef = useRef<HTMLDivElement | null>(null);
  const [projMenuPos, setProjMenuPos] = useState<{ left: number; top: number; origin: 'top left' | 'top right' | 'bottom left' | 'bottom right' }>({
    left: 0,
    top: 0,
    origin: 'top left',
  });

  useLayoutEffect(() => {
    if (!projMenu) return;
    const margin = 8;
    const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
    const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
    const node = projMenuRef.current;
    const width = node && node.offsetWidth > 0 ? node.offsetWidth : 240;
    const height = node && node.offsetHeight > 0 ? node.offsetHeight : 220;

    let left = projMenu.x;
    let top = projMenu.y;
    let horiz: 'left' | 'right' = 'left';
    let vert: 'top' | 'bottom' = 'top';

    if (left + width + margin > vw) {
      left = Math.max(margin, projMenu.x - width);
      horiz = 'right';
    }
    if (top + height + margin > vh) {
      top = Math.max(margin, projMenu.y - height);
      vert = 'bottom';
    }
    left = Math.max(margin, Math.min(left, vw - width - margin));
    top = Math.max(margin, Math.min(top, vh - height - margin));
    setProjMenuPos({ left, top, origin: `${vert} ${horiz}` });
  }, [projMenu]);

  useEffect(() => {
    if (!projMenu) return undefined;
    const handlePointerDown = (ev: MouseEvent) => {
      const target = ev.target as Node | null;
      if (projMenuRef.current && target && projMenuRef.current.contains(target)) {
        return;
      }
      setProjMenu(null);
    };
    const handleScroll = (ev: Event) => {
      const target = ev.target as Node | null;
      if (projMenuRef.current && target && projMenuRef.current.contains(target)) {
        return;
      }
      setProjMenu(null);
    };
    const dismiss = () => setProjMenu(null);
    const handleKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        ev.preventDefault();
        ev.stopPropagation();
        setProjMenu(null);
      }
    };
    window.addEventListener('mousedown', handlePointerDown, true);
    window.addEventListener('scroll', handleScroll, true);
    window.addEventListener('resize', dismiss);
    window.addEventListener('blur', dismiss);
    window.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.removeEventListener('mousedown', handlePointerDown, true);
      window.removeEventListener('scroll', handleScroll, true);
      window.removeEventListener('resize', dismiss);
      window.removeEventListener('blur', dismiss);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [projMenu]);

  const projMenuStyle: React.CSSProperties | undefined = displayProjMenu
    ? {
        left: projMenuPos.left,
        top: projMenuPos.top,
      }
    : undefined;

  const toggleRightStageSmart = useCallback(() => {
    setStageFull(false);
    if (stageOpen) {
      setStageOpen(false);
      return;
    }
    const action = resolveRightStageExpandAction({
      openStageTabs,
      currentStageTab: stageTab,
      hasActiveBot: Boolean(activeBotForTodos),
      activeTodoCount: activeTodoSummary.active,
      pendingDecisionCount: activeTodoSummary.pendingDecision,
      totalTodoCount: activeTodoSummary.total,
      childThreadCount: activeChildThreads.length,
      fileCount: proj.files.length,
      artifactCount: proj.artifacts.length,
    });
    if (action.shouldOpenTab && isValidStageTab(action.targetTab)) {
      if (action.targetTab === 'subthread') {
        setSelectedChildThreadId(null);
      } else if (
        action.targetTab === 'todo' &&
        activeTodoSummary.pendingDecision > 0 &&
        shouldClearSelectedTodoOnDecisionExpand(selectedTodoRefRef.current, botTodos)
      ) {
        setSelectedTodoRef(null);
      }
      openRightTab(action.targetTab);
    } else {
      if (isValidStageTab(action.targetTab) && action.targetTab !== stageTab) {
        setStageTab(action.targetTab);
      }
      setStageOpen(true);
    }
  }, [
    stageOpen,
    openStageTabs,
    activeBotForTodos,
    activeTodoSummary.active,
    activeTodoSummary.pendingDecision,
    activeTodoSummary.total,
    botTodos,
    activeChildThreads.length,
    proj.files.length,
    proj.artifacts.length,
    stageTab,
    openRightTab,
  ]);

  const stageToggleIndicator = useMemo(
    () =>
      resolveCollapsedStageToggleIndicator({
        stageOpen,
        pendingDecisionCount: activeTodoSummary.pendingDecision,
        activeTodoCount: activeTodoSummary.active,
        hasRunningChildThreads,
      }),
    [
      stageOpen,
      activeTodoSummary.pendingDecision,
      activeTodoSummary.active,
      hasRunningChildThreads,
    ],
  );

  const handleOpenPathInExternalEditor = useCallback(
    (rawPath: string) => {
      const cleaned = rawPath.trim().replace(/^file:\/\//i, '').split('#')[0];
      if (!cleaned) return;
      const isAbsolute =
        cleaned.startsWith('/') ||
        cleaned.startsWith('~') ||
        /^[a-zA-Z]:[/\\]/.test(cleaned);
      const baseDir = proj.worktreePath || activeRepoObj?.path || '';
      const resolvedPath =
        isAbsolute || !baseDir
          ? cleaned
          : `${baseDir.replace(/[/\\]+$/, '')}/${cleaned.replace(/^[/\\]+/, '')}`;
      const editorName = settings.defaultEditor || 'Cursor';
      void ipc
        .openInEditor(resolvedPath, editorName)
        .then((msg) => notify(msg || `已在 ${editorName} 中打开`, 'emerald'))
        .catch((err) =>
          notify(`在 ${editorName} 中打开失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber'),
        );
    },
    [proj.worktreePath, activeRepoObj?.path, settings.defaultEditor],
  );

  const handleShellContextMenu = useCallback(
    (e: React.MouseEvent<HTMLDivElement>) => {
      // Respect dedicated component context menus (Sidebar repo/thread/bot rows, RemoteViewportPanel, etc.)
      if (e.defaultPrevented) return;
      e.preventDefault();

      // Suppress native WKWebView menu when right-clicking on an already-open dropdown/context menu
      // without stacking a second context menu on top of it.
      const targetEl =
        e.target instanceof HTMLElement
          ? e.target
          : e.target instanceof Node
          ? e.target.parentElement
          : null;
      if (targetEl?.closest('[role="menu"], .menu, .ctx-menu, .sb-thread-ctx-menu, .keel-ctx-menu')) {
        return;
      }

      if (projMenu) setProjMenu(null);
      if (popover) setPopover(null);
      if (launcherOpen) setLauncherOpen(false);
      if (mentionMenuOpen) setMentionMenuOpen(false);
      if (agentMenuOpen) setAgentMenuOpen(false);
      if (attachMenuOpen) setAttachMenuOpen(false);

      setMainCtxMenu(inspectMainContextMenuTarget(e));
    },
    [projMenu, popover, launcherOpen, mentionMenuOpen, agentMenuOpen, attachMenuOpen],
  );

  const mainContextMenuEntries = useMemo(() => {
    if (!mainCtxMenu) return [];
    return buildMainContextMenuEntries({
      snapshot: mainCtxMenu,
      mainView,
      modKey: windowChrome.modKey,
      isDesktop: windowChrome.isDesktop,
      sideCollapsed,
      stageOpen,
      isCurrentThreadBusy,
      stream: proj.stream,
      activeRepoPath: proj.worktreePath || activeRepoObj?.path || null,
      defaultEditor: settings.defaultEditor || 'Cursor',
      canGoBack: navHistoryMeta.canBack,
      canGoForward: navHistoryMeta.canForward,
      checkpointsByTurnId: activeThreadCheckpointsByTurnId,
      copyText: async (text, toastMsg) => {
        if (!text) return;
        try {
          await ipc.writeClipboardText(text);
          if (toastMsg) notify(toastMsg, 'emerald');
        } catch {
          notify('复制到剪贴板失败', 'amber');
        }
      },
      readClipboardText: async () => {
        try {
          return await ipc.readClipboardText();
        } catch {
          notify('读取剪贴板失败，请尝试使用快捷键粘贴', 'amber');
          return '';
        }
      },
      onQuoteToComposer: (text, codeLang) => {
        const trimmed = text.trim();
        if (!trimmed) return;
        const formatted = codeLang
          ? `\`\`\`${codeLang === 'text' ? '' : codeLang}\n${trimmed}\n\`\`\`\n`
          : `${trimmed
              .split(/\r?\n/)
              .map((line) => `> ${line}`)
              .join('\n')}\n`;
        if (mainView !== 'chat') {
          setMainView('chat');
          requestAnimationFrame(() => {
            composerRef.current?.appendText(formatted, '\n\n');
            composerRef.current?.focus();
          });
        } else {
          composerRef.current?.appendText(formatted, '\n\n');
          composerRef.current?.focus();
        }
      },
      onFillComposer: (text) => {
        const trimmed = text.trim();
        if (!trimmed) return;
        if (mainView !== 'chat') {
          setMainView('chat');
          requestAnimationFrame(() => {
            composerRef.current?.setDraft(trimmed);
            composerRef.current?.focus();
          });
        } else {
          composerRef.current?.setDraft(trimmed);
          composerRef.current?.focus();
        }
      },
      onClearComposer: () => {
        composerRef.current?.clear();
        composerRef.current?.focus();
      },
      onPickLocalFiles: () => void handlePickLocalFiles(false),
      onPickLocalImages: () => void handlePickLocalImages(),
      onSendStarterPrompt: (prompt, title) => {
        const text = prompt.trim() || title.trim();
        if (!text) return;
        void sendPrompt(text);
      },
      onRefreshStarters: () => {
        const btn = document.querySelector<HTMLButtonElement>('[data-starter-refresh="true"]');
        btn?.click();
      },
      onOpenExternalUrl: handleOpenExternalUrl,
      onOpenLocalFile: handleOpenLocalFile,
      onOpenPathInEditor: handleOpenPathInExternalEditor,
      onRetryTurn: (turnId) => void handleRetryTurn(turnId),
      onEditResendTurn: handleEditResendTurn,
      onForkTurn: (turnId) => void handleForkTurn(turnId),
      onRestoreCheckpoint: handleOpenCheckpointRestore,
      onPasteToTerminal: async (sessionKey) => {
        try {
          const text = await ipc.readClipboardText();
          if (text) {
            await ipc.ptyWrite(sessionKey, text);
          }
        } catch {
          notify('粘贴到终端失败', 'amber');
        }
      },
      onClearTerminal: (sessionKey) => {
        clearXtermInstance(sessionKey);
        void ipc.ptyWrite(sessionKey, '\x0c').catch(() => {});
      },
      onStartNewChat: () => startNewChat(),
      onBackToChat: () => setMainView('chat'),
      onOpenCmdPalette: () => {
        setCmdOpen(true);
        setCmdQuery('');
        setCmdIdx(0);
      },
      onOpenGlobalSearch: () => setGlobalSearchOpen(true),
      onExportActiveThread: () => void handleExportThread(proj.id, 'markdown'),
      onCompactContext: () => void handleCompactContext(),
      onOpenDelegate: () => {
        setMainView('chat');
        setDelegateInitialPrompt(undefined);
        setDelegateModalOpen(true);
      },
      onOpenHandoff: () => {
        setMainView('chat');
        setHandoffInitialGoal(undefined);
        setHandoffModalOpen(true);
      },
      onNavigateHistory: (dir) => navigateHistoryStep(dir, false),
      onToggleSidebar: () => setSideCollapsed((v) => !v),
      onToggleRightStage: toggleRightStageSmart,
      onOpenRightTab: (tab) => {
        setMainView('chat');
        openRightTab(tab);
      },
      onOpenShortcuts: () => setShortcutsOpen(true),
      onOpenSettings: () => openSettingsView(),
      onReloadWindow: () => {
        if (typeof window !== 'undefined') window.location.reload();
      },
      onToggleDevtools: () => {
        void ipc.toggleDevtools().catch(() => {});
      },
    });
  }, [
    mainCtxMenu,
    mainView,
    windowChrome.modKey,
    windowChrome.isDesktop,
    sideCollapsed,
    stageOpen,
    isCurrentThreadBusy,
    proj.id,
    proj.stream,
    proj.worktreePath,
    activeRepoObj?.path,
    settings.defaultEditor,
    navHistoryMeta.canBack,
    navHistoryMeta.canForward,
    activeThreadCheckpointsByTurnId,
    handleOpenExternalUrl,
    handleOpenLocalFile,
    handleOpenPathInExternalEditor,
    handleRetryTurn,
    handleEditResendTurn,
    handleForkTurn,
    handleOpenCheckpointRestore,
    handleExportThread,
    handleCompactContext,
    toggleRightStageSmart,
  ]);

  const handleOpenBotChatRef = useRef(handleOpenBotChat);
  handleOpenBotChatRef.current = handleOpenBotChat;
  const parentThreadId = parentThreadOfActive?.id ?? null;
  const parentThreadRepo = parentThreadOfActive?.repo;

  const handleHeadOpenRemoteSettings = useCallback(() => {
    openSettingsView('remote');
  }, [openSettingsView]);

  const handleHeadReturnParentThread = useCallback(() => {
    if (!parentThreadId) return;
    setSelectedChildThreadId(proj.id);
    switchProjectRef.current(parentThreadId, parentThreadRepo);
    openRightTab('subthread');
  }, [openRightTab, parentThreadId, parentThreadRepo, proj.id]);

  const handleHeadNewChat = useCallback(() => {
    if (activeChatBot) {
      handleOpenBotChatRef.current(activeChatBot, { forceNew: true });
    } else {
      startNewChatRef.current(proj.repo);
    }
  }, [activeChatBot, proj.repo]);

  const handleHeadConfigureBot = useCallback(() => {
    if (!activeChatBot) return;
    setSelectedBotId(activeChatBot.id);
    setMainView('bots');
  }, [activeChatBot]);

  const handleHeadOpenDelegate = useCallback(() => {
    setDelegateInitialPrompt(undefined);
    setDelegateModalOpen(true);
  }, []);

  const handleHeadOpenHandoff = useCallback(() => {
    setHandoffInitialGoal(undefined);
    setHandoffModalOpen(true);
  }, []);

  const handleHeadTogglePin = useCallback(
    (tid: string) => {
      void handleTogglePinThread(tid);
    },
    [handleTogglePinThread],
  );

  const handleHeadExportMarkdown = useCallback(
    (tid: string) => {
      void handleExportThread(tid, 'markdown');
    },
    [handleExportThread],
  );

  return (
    <div
      className="keel-shell"
      data-theme={settings.theme}
      data-platform={windowChrome.platform}
      data-window-focused={String(windowChrome.isFocused)}
      data-window-maximized={String(windowChrome.isMaximized)}
      data-window-fullscreen={String(windowChrome.isFullscreen)}
      data-desktop={String(windowChrome.isDesktop)}
      onContextMenu={handleShellContextMenu}
      onClick={() => {
        if (popover) setPopover(null);
        if (launcherOpen) setLauncherOpen(false);
        if (mentionMenuOpen) setMentionMenuOpen(false);
        if (agentMenuOpen) setAgentMenuOpen(false);
        if (attachMenuOpen) setAttachMenuOpen(false);
        if (projMenu) setProjMenu(null);
        if (mainCtxMenu) setMainCtxMenu(null);
      }}
    >
      <WindowResizeHandles
        isDesktop={windowChrome.isDesktop}
        platform={windowChrome.platform}
        isMaximized={windowChrome.isMaximized}
      />

      <TitleBar
        sideCollapsed={sideCollapsed}
        isDesktop={windowChrome.isDesktop}
        platform={windowChrome.platform}
        isMaximized={windowChrome.isMaximized}
        isFullscreen={windowChrome.isFullscreen}
        modKey={windowChrome.modKey}
        decisionSessions={decisionSessions}
        activeSessionId={proj.id}
        isChatView={mainView === 'chat'}
        onToggleSidebar={() => setSideCollapsed((v) => !v)}
        onOpenMobileSidebar={() => setMobileSideOpen((v) => !v)}
        onJumpDecision={handleJumpDecision}
        onOpenCmdPalette={() => {
          setCmdOpen(true);
          setCmdQuery('');
          setCmdIdx(0);
        }}
        updateAvailableVersion={updateInfo?.hasUpdate ? updateInfo.latestVersion : null}
        readyToRestartVersion={readyUpdate?.version ?? null}
        installingUpdate={installingUpdate}
        updateProgressPercent={updateProgress?.percent ?? null}
        onOpenUpdates={() => openSettingsView('updates')}
        onPromptRestartUpdate={handlePromptRestartUpdate}
        meshInitialized={Boolean(meshStatus?.initialized)}
        meshOnlineCount={meshOnlineCount}
        meshRemoteOnlineCount={meshRemoteOnlineCount}
        meshBestRttMs={meshBestRttMs}
        meshChannelSummary={meshChannelSummary}
        isMeshView={mainView === 'mesh'}
        onOpenMesh={() => setMainView((cur) => (cur === 'mesh' ? 'chat' : 'mesh'))}
        triageInboxProps={triageInboxProps}
        onNotify={notify}
      />

      <DesktopConsentGuard
        status={desktopStatus}
        modKey={windowChrome.modKey}
        onStatusChange={setDesktopStatus}
        onNotify={notify}
      />

      {(mobileSideOpen || (stageOpen && !stageFull && isNarrow && mainView === 'chat')) && (
        <div
          className="drawer-backdrop"
          onClick={() => {
            setMobileSideOpen(false);
            if (isNarrow && !stageFull) setStageOpen(false);
          }}
        />
      )}

      {/* Project Context Menu (New chat + Editor/Path + Memory Firewall switch + Remove) */}
      <AnchoredPopover
        open={Boolean(projMenu && projMenuRepo)}
        origin={projMenuPos.origin}
        popoverRef={projMenuRef}
        className="menu ctx-menu"
        style={projMenuStyle}
        role="menu"
        ariaLabel={projMenuRepo ? `${projMenuRepo.name} 项目操作` : '项目操作'}
        onClick={(e) => e.stopPropagation()}
        onMouseDown={(e) => e.stopPropagation()}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
        }}
      >
        {projMenuRepo && (
          <>
            <div className="menu-head">
              <span>{projMenuRepo.name}</span>
            </div>
            <button
              type="button"
              role="menuitem"
              className="menu-row"
              onClick={() => {
                setProjMenu(null);
                startNewChat(projMenuRepo.id);
              }}
            >
              <SquarePen size={16} strokeWidth={1.6} color="var(--ink-secondary)" />
              <span className="menu-label">
                <span className="menu-title">在此新开对话</span>
              </span>
            </button>
            {projMenuRepo.path && windowChrome.isDesktop && (
              <button
                type="button"
                role="menuitem"
                className="menu-row"
                onClick={() => {
                  const targetPath = projMenuRepo.path;
                  setProjMenu(null);
                  handleOpenPathInExternalEditor(targetPath);
                }}
              >
                <FolderOpen size={15} strokeWidth={1.6} color="var(--ink-secondary)" />
                <span className="menu-label">
                  <span className="menu-title">在 {settings.defaultEditor || '编辑器'} 中打开</span>
                </span>
              </button>
            )}
            {projMenuRepo.path && (
              <button
                type="button"
                role="menuitem"
                className="menu-row"
                onClick={() => {
                  const targetPath = projMenuRepo.path;
                  setProjMenu(null);
                  void ipc
                    .writeClipboardText(targetPath)
                    .then(() => notify('已复制项目路径', 'emerald'))
                    .catch(() => notify('复制项目路径失败', 'amber'));
                }}
              >
                <Copy size={15} strokeWidth={1.6} color="var(--ink-secondary)" />
                <span className="menu-label">
                  <span className="menu-title">复制项目路径</span>
                </span>
              </button>
            )}
            <div className="menu-sep" />
            <button
              type="button"
              className="menu-row"
              role="switch"
              aria-checked={Boolean(projMenuRepo.firewall)}
              title="开启后，智能体不会把这个项目的内容记到其他项目"
              onClick={() => void handleToggleFirewall(projMenuRepo.id)}
            >
              <Lock size={16} strokeWidth={1.6} color="var(--ink-secondary)" />
              <span className="menu-label">
                <span className="menu-title">记忆隔离</span>
              </span>
              <span className={`switch ${projMenuRepo.firewall ? 'on' : ''}`} aria-hidden="true">
                <span />
              </span>
            </button>
            <div className="menu-sep" />
            <button
              type="button"
              role="menuitem"
              className="menu-row danger"
              onClick={() => void handleRemoveRepo(projMenuRepo.id)}
            >
              <Trash size={15} strokeWidth={1.6} color="var(--danger-ink)" />
              <span className="menu-label">
                <span className="menu-title">从列表移除</span>
              </span>
            </button>
          </>
        )}
      </AnchoredPopover>

      <div
        ref={workspaceRef}
        className="keel-workspace"
        style={
          {
            '--stage-width': stageWidth,
            '--side-w': sidebarWidth,
          } as React.CSSProperties
        }
      >
        {/* 1. Persistent Collapsible Left Sidebar (hidden during full-bleed Settings) */}
        {mainView !== 'settings' && (
          <Sidebar
            sideCollapsed={sideCollapsed}
            mobileSideOpen={mobileSideOpen}
            mainView={mainView}
            activeRepo={activeRepo}
            activeProjId={proj.id}
            bootstrapSeq={bootstrapSeq}
            modKey={windowChrome.modKey}
            globalChats={globalChats}
            repos={repos}
            projects={topLevelProjects}
            expandedRepos={expandedRepos}
            seenSessions={seenSessions}
            runningThreadIds={runningThreadIds}
            decisionThreadIds={decisionThreadIds}
            decisionBotIds={pendingDecisionTodoIndex.botIds}
            todoDecisionCountByThreadId={pendingDecisionTodoIndex.countByThreadId}
            todoDecisionCountByBotId={pendingDecisionTodoIndex.countByBotId}
            failedThreadIds={turnErrorThreadIds}
            childStatsByParent={childStatsByParent}
            onSetMainView={(view) => setMainView(view === 'agents' ? 'bots' : view)}
            onCloseMobile={() => setMobileSideOpen(false)}
            onStartNewChat={startNewChat}
            onSwitchProject={switchProject}
            onToggleRepoExpand={(rid) => setExpandedRepos((prev) => ({ ...prev, [rid]: !prev[rid] }))}
            onOpenRepoMenu={(repoId, x, y) => {
              setMainCtxMenu(null);
              setProjMenu({ repoId, x, y });
            }}
            onOpenRepoModal={() => setRepoModalOpen(true)}
            onDeleteThread={(tid) => void handleDeleteThread(tid)}
            onRenameThread={handleRenameThread}
            threadFlags={threadFlags}
            onTogglePinThread={(tid) => void handleTogglePinThread(tid)}
            onToggleArchiveThread={(tid) => void handleToggleArchiveThread(tid)}
            onExportThread={(tid, fmt) => void handleExportThread(tid, fmt)}
            onDropFolderToAddRepo={(folderPath) => void handleAddWorkspaceRepo(folderPath)}
            activeHostId={activeHostId}
            remoteHosts={remoteHosts}
            switchingHost={switchingHost}
            onSwitchHost={(hid) => void handleSwitchHost(hid)}
            onOpenRemoteSettings={() => openSettingsView('mobile')}
            meshInitialized={Boolean(meshStatus?.initialized)}
            meshOnlineCount={meshOnlineCount}
            sharedBotsOnlineCount={sharedBotsOnlineCount}
            bots={sharedBots}
            runningBotIds={runningBotIds}
            activeBotId={selectedBotId}
            onOpenBots={() => {
              setBotCreateNonce(0);
              setMainView('bots');
            }}
            onSelectBot={(botId) => {
              setBotCreateNonce(0);
              setSelectedBotId(botId);
              setMainView('bots');
            }}
            onOpenBotChat={(bot, opts) => handleOpenBotChat(bot, opts)}
            onCreateBot={() => {
              setBotCreateNonce((n) => n + 1);
              setMainView('bots');
            }}
          />
        )}

        <SidebarResizer
          containerRef={workspaceRef}
          hidden={sideCollapsed || mainView === 'settings'}
          onWidthChange={setSidebarWidth}
        />

        {/* 2. Workspace Body: Studios or Chat + SplitResizer + RightStage */}
        <div className="workspace-body">
          {mainView === 'home' ? (
            <HomeView
              account={accountState}
              accountBusy={accountBusy}
              projects={topLevelProjects}
              repos={repos}
              bots={sharedBots}
              runningBotIds={runningBotIds}
              meshStatus={meshStatus}
              threadFlags={threadFlags}
              onStartNewChat={startNewChat}
              onSwitchProject={switchProject}
              onOpenRepoModal={() => setRepoModalOpen(true)}
              onOpenMesh={() => setMainView('mesh')}
              onOpenBots={() => setMainView('bots')}
              onOpenBotChat={(bot) => handleOpenBotChat(bot)}
              onOpenExtensions={() => setMainView('extensions')}
              onOpenSettings={() => openSettingsView()}
              onOpenAccountSettings={() => openSettingsView('account')}
              onOpenAccountModal={() => setAccountModalOpen(true)}
              onStartGoogleLogin={() => handleStartGoogleLogin()}
              onCancelGoogleLogin={handleCancelGoogleLogin}
              onSyncMeshDevices={handleSyncAccountMeshDevices}
              onLogout={handleAccountLogout}
              onNotify={notify}
            />
          ) : mainView === 'bots' || mainView === 'agents' ? (
            <m.div
              key="view-bots"
              className="view-motion-frame"
              initial={{ opacity: 0, y: 5 }}
              animate={{ opacity: 1, y: 0, transition: VIEW_TRANSITION }}
            >
              <UnifiedBotsView
                bots={sharedBots}
                legacyAgents={globalAgents}
                meshStatus={meshStatus}
                repos={repos}
                engines={engines}
                threads={topLevelProjects}
                runningBotIds={runningBotIds}
                runningThreadIds={runningThreadIds}
                loading={loadingBots}
                initialSelectedBotId={selectedBotId}
                openCreateNonce={botCreateNonce}
                onConsumeCreateNonce={() => setBotCreateNonce(0)}
                onUpsertBot={handleUpsertSharedBot}
                onDeleteBot={handleDeleteSharedBot}
                onDeleteLegacyAgent={handleDeleteLegacyAgent}
                onRunBot={async (bot) => {
                  await handleRunSharedBot(bot);
                }}
                onOpenBotChat={handleOpenBotChat}
                onOpenMesh={() => setMainView('mesh')}
                onClose={() => setMainView('chat')}
              />
            </m.div>
          ) : mainView === 'mesh' ? (
            <m.div
              key="view-mesh"
              className="view-motion-frame"
              initial={{ opacity: 0, y: 5 }}
              animate={{ opacity: 1, y: 0, transition: VIEW_TRANSITION }}
            >
              <MeshView
                meshStatus={meshStatus}
                syncStatus={meshSyncStatus}
                diskBudget={meshDiskBudget}
                loading={loadingMesh}
                probing={probingMesh}
                syncing={syncingMesh}
                runningGc={runningDiskGc}
                guardModeEngaged={Boolean(desktopStatus?.guardModeEngaged)}
                onEmergencyKillDesktop={handleEmergencyKillDesktop}
                onBackToChat={() => setMainView('chat')}
                onRefreshMesh={handleRefreshMeshWithProbe}
                onInitIdentity={handleInitMeshIdentity}
                onCreateEnrollTicket={handleCreateEnrollTicket}
                onEnrollDevice={handleEnrollDevice}
                onRevokeNode={handleRevokeMeshNode}
                onUpdateInboundPolicy={handleUpdateInboundPolicy}
                onSyncNow={handleMeshSyncNow}
                onRefreshDiskBudget={handleRefreshDiskBudget}
                onRunDiskGc={handleRunDiskGc}
                onOpenRemoteDebug={handleOpenRemoteDebug}
                onNotify={notify}
                updateGiteaUrl={settings.updateGiteaUrl}
                updateGiteaRepo={settings.updateGiteaRepo}
                onStartAgentServerOnboarding={handleStartAgentServerOnboarding}
                onConfigureNodeTransport={handleConfigureNodeTransport}
                onProbeNodeTransport={handleProbeNodeTransport}
                onEnrollServerViaSsh={handleEnrollServerViaSsh}
                onPrebindServerSsh={handlePrebindServerSsh}
              />
            </m.div>
          ) : mainView === 'settings' ? (
            <SettingsView
              settings={settings}
              engines={engines}
              mcpHub={mcpHub}
              probing={probingEngines}
              initialTab={settingsTab}
              initialExpandedEngine={settingsTargetEngine}
              modKey={windowChrome.modKey}
              onTabChange={setSettingsTab}
              onOpenMobileSide={() => setMobileSideOpen(true)}
              onBackToChat={() => {
                setSettingsTargetEngine(null);
                setMainView('chat');
              }}
              onUpdateSettings={handleUpdateSettings}
              onRefreshEngines={handleRefreshEngines}
              onReopenOnboarding={handleReopenOnboarding}
              onOpenSelfModPanel={() => {
                setSettingsTargetEngine(null);
                setMainView('chat');
                openRightTab('selfmod');
              }}
              activeHostId={activeHostId}
              remoteHosts={remoteHosts}
              switchingHost={switchingHost}
              onSwitchHost={handleSwitchHost}
              onRefreshRemoteHosts={refreshRemoteHosts}
              currentAppVersion={currentAppVersion}
              updateInfo={updateInfo}
              checkingUpdate={checkingUpdate}
              installingUpdate={installingUpdate}
              relaunchingUpdate={relaunchingUpdate}
              readyUpdate={readyUpdate}
              updateProgress={updateProgress}
              installResult={installResult}
              onCheckUpdates={(force) => handleCheckUpdates(Boolean(force), false)}
              onInstallUpdate={(tag) => handleInstallUpdate(tag)}
              onPromptRestartUpdate={handlePromptRestartUpdate}
              onOpenWhatsNew={handleOpenWhatsNewManual}
              onNotify={notify}
              projects={topLevelProjects}
              activeThreadId={proj.id}
              repos={repos}
              activeRepoId={activeRepo}
              desktopNotificationsEnabled={extSettings.desktopNotificationsEnabled}
              onToggleDesktopNotifications={(enabled) => {
                updateExtSettings({ desktopNotificationsEnabled: enabled });
              }}
              keepAwakeWhileRunning={extSettings.keepAwakeWhileRunning}
              onToggleKeepAwake={async (enabled) => {
                updateExtSettings({ keepAwakeWhileRunning: enabled });
                await ipc.desktopSetKeepAwake(enabled && (busyThreadIds.size > 0 || runningThreadIds.size > 0)).catch(() => {});
              }}
              bots={sharedBots}
              onUpsertBot={handleUpsertSharedBotSilent}
              onOpenBots={() => {
                setSettingsTargetEngine(null);
                setBotCreateNonce(0);
                setMainView('bots');
              }}
              onSelectBot={(botId) => {
                setSettingsTargetEngine(null);
                setBotCreateNonce(0);
                setSelectedBotId(botId);
                setMainView('bots');
              }}
              account={accountState}
              accountBusy={accountBusy}
              onAccountUpdated={setAccountState}
              onOpenAccountModal={() => setAccountModalOpen(true)}
              onStartGoogleLogin={() => handleStartGoogleLogin()}
              onCancelGoogleLogin={handleCancelGoogleLogin}
              onLogoutAccount={handleAccountLogout}
              onOpenMesh={() => {
                setSettingsTargetEngine(null);
                setMainView('mesh');
              }}
              meshStatus={meshStatus}
              onRefreshMeshStatus={refreshMeshStatusQuiet}
            />
          ) : mainView === 'extensions' ? (
            <ExtensionsView
              extensions={extensions}
              extensionDescriptors={extensionDescriptors}
              engines={engines}
              marketScope={marketScope}
              marketCat={marketCat}
              marketQuery={marketQuery}
              onSetScope={setMarketScope}
              onSetCat={setMarketCat}
              onSetQuery={setMarketQuery}
              onOpenMobileSide={() => setMobileSideOpen(true)}
              onBackToChat={() => setMainView('chat')}
              onToggleInstall={(ext) => void handleToggleExtInstall(ext)}
              onMountPanel={(tab) => openRightTab(tab)}
              onConfigureEngine={(eid) => {
                openSettingsView('providers', eid);
              }}
              onLinkDevDir={handleLinkExtensionDevDir}
              onInstallArchive={handleInstallExtensionArchive}
              onRefreshExtensions={refreshExtensionDescriptors}
              onToggleExternalExtension={handleToggleExternalExtension}
              onReloadExtension={handleReloadExtension}
              onOpenExtensionSettings={handleOpenExtensionSettings}
              onRemoveExtension={setExtRemoveTarget}
              repoId={activeRepo === GLOBAL_SPACE_ID ? null : activeRepo}
              repoName={activeRepoObj?.name ?? null}
              repoPath={activeRepoObj?.path ?? null}
              onNotify={notify}
            />
          ) : (
            <>
              {/* Center Calm Conversation Panel */}
              <section
                ref={mainChatPaneRef}
                className={`main-panel ${stageOpen && stageFull ? 'hidden-for-full' : ''}`}
                aria-label="对话流"
              >
                <header className="panel-head">
                  <PanelHeadBreadcrumb
                    threadId={proj.id}
                    threadTitle={proj.slug}
                    projectState={proj.projectState}
                    contextLabel={activeChatBot ? activeChatBot.name : activeRepoName}
                    activeChatBot={activeChatBot}
                    isPinned={Boolean(threadFlags[proj.id]?.pinned)}
                    sideCollapsed={sideCollapsed}
                    activeHostName={
                      activeHostId
                        ? (remoteHosts.find((h) => h.endpointId === activeHostId)?.hostName ??
                            '远端主机')
                        : null
                    }
                    parentThreadSlug={parentThreadOfActive?.slug ?? null}
                    onOpenRemoteSettings={handleHeadOpenRemoteSettings}
                    onReturnParentThread={handleHeadReturnParentThread}
                    onRenameThread={handleRenameThread}
                    onNewChat={handleHeadNewChat}
                    onConfigureBot={activeChatBot ? handleHeadConfigureBot : undefined}
                    onOpenDelegate={handleHeadOpenDelegate}
                    onOpenHandoff={handleHeadOpenHandoff}
                    onTogglePin={handleHeadTogglePin}
                    onExportMarkdown={handleHeadExportMarkdown}
                    onMenuOpenChange={setHeadMenuOpen}
                  />

                  <div className="panel-head-right">
                    {activeDiffTotals &&
                      (activeDiffTotals.count > 0 ||
                        activeDiffTotals.add > 0 ||
                        activeDiffTotals.del > 0) && (
                        <button
                          type="button"
                          className={`head-diff-chip ${stageOpen && stageTab === 'review' ? 'is-open' : ''}`}
                          title={
                            stageOpen && stageTab === 'review'
                              ? '收起右侧验收面板'
                              : `点击在右侧栏查看 ${activeDiffTotals.count} 个文件的改动验收`
                          }
                          aria-label={`查看 ${activeDiffTotals.count} 个文件改动`}
                          aria-pressed={stageOpen && stageTab === 'review'}
                          onClick={() => {
                            if (stageOpen && stageTab === 'review') {
                              setStageFull(false);
                              setStageOpen(false);
                            } else {
                              openRightTab('review');
                            }
                          }}
                        >
                          <FileDiff size={13} strokeWidth={1.7} />
                          <span className="head-diff-stat mono">
                            <span className="add">+{activeDiffTotals.add}</span>
                            <span className="del">-{activeDiffTotals.del}</span>
                          </span>
                        </button>
                      )}
                    <button
                      type="button"
                      className={`icon-btn action-icon panel-head-icon-btn ${
                        stageOpen && stageTab === 'pty' ? 'open' : ''
                      }`}
                      title={`${stageOpen && stageTab === 'pty' ? '收起终端' : '打开终端'} (${
                        windowChrome.modKey === '⌘' ? '⌘J' : 'Ctrl+J'
                      })`}
                      aria-label={stageOpen && stageTab === 'pty' ? '收起终端' : '打开终端'}
                      aria-pressed={stageOpen && stageTab === 'pty'}
                      onClick={() => {
                        if (stageOpen && stageTab === 'pty') {
                          setStageFull(false);
                          setStageOpen(false);
                        } else {
                          openRightTab('pty');
                        }
                      }}
                    >
                      <PanelBottom size={16} strokeWidth={1.65} />
                    </button>
                    <button
                      type="button"
                      className={`icon-btn action-icon panel-head-icon-btn stage-toggle-btn ${
                        stageOpen ? 'open' : ''
                      } ${
                        stageToggleIndicator.hasPendingDecision ? 'has-pending-decision' : ''
                      }`}
                      title={stageToggleIndicator.tooltip}
                      aria-label={stageToggleIndicator.ariaLabel}
                      onClick={toggleRightStageSmart}
                    >
                      {stageOpen ? (
                        <PanelRightClose size={16} strokeWidth={1.65} />
                      ) : (
                        <>
                          <PanelRightOpen size={16} strokeWidth={1.65} />
                          {stageToggleIndicator.kind === 'decision' &&
                          stageToggleIndicator.badgeText ? (
                            <span className="stage-toggle-badge warn" aria-hidden="true">
                              {stageToggleIndicator.badgeText}
                            </span>
                          ) : stageToggleIndicator.kind === 'active' &&
                            stageToggleIndicator.badgeText ? (
                            <span className="stage-toggle-badge" aria-hidden="true">
                              {stageToggleIndicator.badgeText}
                            </span>
                          ) : stageToggleIndicator.kind === 'running' ? (
                            <span className="stage-toggle-dot" aria-hidden="true" />
                          ) : null}
                        </>
                      )}
                    </button>
                  </div>
                </header>

                {/* Conversation Feed (Virtualized + Memoized rows, zero re-render on Composer typing) */}
                <div className="feed-stage-wrap">
                  <div className="topbar-scroll-fade" aria-hidden="true" />
                  <div className="feed-scroll" ref={feedRef}>
                  <VirtualizedStreamList
                    ref={streamListRef}
                    items={visibleStream}
                    renderItem={renderVirtualizedStreamItem}
                    scrollContainerRef={feedRef}
                    innerClassName="feed-inner"
                    cacheScopeKey={proj.id}
                    followSignal={`${proj.id}:${visibleStream.length}:${pendingQuestionSets.length}:${Boolean(activeTurnError)}:${Boolean(activeHandoff)}:${Boolean(activeRemoteLease)}`}
                    hasMore={Boolean(activeStreamPageMeta?.hasMore)}
                    olderCount={
                      activeStreamPageMeta
                        ? Math.max(0, activeStreamPageMeta.totalCount - proj.stream.length)
                        : undefined
                    }
                    loadingOlder={Boolean(activeStreamPageMeta?.loading)}
                    onLoadOlder={handleLoadOlderMessages}
                    onNearBottomChange={(near) => {
                      isFeedPinnedRef.current = near;
                    }}
                    header={
                      <>
                        {showOnboardingWizard ? (
                          <OnboardingWizard
                            probes={onboardingProbes}
                            scanning={probingHealth}
                            onLoadLoginCommand={(eid) =>
                              ipc.getEngineLoginCommand(eid).catch(() => null)
                            }
                            workspaces={repos.map((r) => ({
                              id: r.id,
                              name: r.name,
                              path: r.path,
                              defaultBranch: r.defaultBranch,
                            }))}
                            initialEngine={leadEngine}
                            initialRepoPath={activeRepoObj?.path ?? null}
                            runningLoginCommand={runningLoginCommand}
                            onRescan={async () => {
                              await Promise.all([
                                refreshEngineHealthInBackground(),
                                ipc
                                  .probeEnginesAsync()
                                  .then((list) => {
                                    if (list.length > 0) setEngines(list);
                                  })
                                  .catch(() => {}),
                              ]);
                            }}
                            onRunLoginCommand={handleRunLoginCommandInTerminal}
                            onAddWorkspace={() => {
                              setRepoModalOpen(true);
                            }}
                            onComplete={(selectedEngine, selectedRepoPath) => {
                              setLeadEngine(selectedEngine);
                              if (selectedRepoPath) {
                                const matched = repos.find((r) => r.path === selectedRepoPath);
                                if (matched) {
                                  setActiveRepo(matched.id);
                                  setExpandedRepos((prev) => ({ ...prev, [matched.id]: true }));
                                }
                              }
                              writeOnboardingSkipped(true);
                              setOnboardingSkipped(true);
                              setForceShowOnboarding(false);
                              setTimeout(() => composerRef.current?.focus(), 60);
                            }}
                            onSkip={() => {
                              writeOnboardingSkipped(true);
                              setOnboardingSkipped(true);
                              setForceShowOnboarding(false);
                            }}
                            onNotify={notify}
                          />
                        ) : (
                          proj.stream.length === 0 &&
                          !activeLiveSessionId &&
                          !isHydratingActiveStream &&
                          (activeChatBot ? (
                            <div className="chat-empty bot-chat-welcome">
                              <div className="chat-empty-bot-head">
                                <EntityMonogram
                                  seed={activeChatBot.id || activeChatBot.name}
                                  label={activeChatBot.handle || activeChatBot.name}
                                  isSupervisor={Boolean(activeChatBot.isSupervisor)}
                                  size={28}
                                />
                                <div className="chat-empty-bot-copy">
                                  <div className="chat-empty-bot-title-row">
                                    <h2 className="chat-empty-title">{activeChatBot.name}</h2>
                                    {activeChatBot.isSupervisor && (
                                      <span className="em-supervisor-tag">主管</span>
                                    )}
                                    {activeChatBot.handle && (
                                      <span className="chat-empty-bot-handle mono">
                                        {activeChatBot.handle}
                                      </span>
                                    )}
                                  </div>
                                  {extractBotPurpose(activeChatBot.description) && (
                                    <p className="chat-empty-subtitle">
                                      {extractBotPurpose(activeChatBot.description)}
                                    </p>
                                  )}
                                </div>
                              </div>
                              <ChatStarterList
                                repoId={proj.repo}
                                repoPath={proj.worktreePath || activeRepoObj?.path || null}
                                botId={activeChatBot.id}
                                threadId={proj.id}
                                readyEngineCount={readyAcpCount}
                                refreshSignal={workspaceFilesChangedNonce}
                                limit={3}
                                onSelectStarter={handleSelectStarter}
                              />
                            </div>
                          ) : (
                            <div className="chat-empty">
                              <h2 className="chat-empty-title">
                                {proj.repo === GLOBAL_SPACE_ID
                                  ? '准备好开工了'
                                  : `在 ${activeRepoName} 中工作`}
                              </h2>
                              <ChatStarterList
                                repoId={proj.repo}
                                repoPath={proj.worktreePath || activeRepoObj?.path || null}
                                botId={null}
                                threadId={proj.id}
                                readyEngineCount={readyAcpCount}
                                refreshSignal={workspaceFilesChangedNonce}
                                limit={4}
                                onSelectStarter={handleSelectStarter}
                              />
                            </div>
                          ))
                        )}
                      </>
                    }
                    footer={
                      <>
                        {/* Active Native Subagents & Delegated Child Threads Strip */}
                        {combinedNativeSubagents.length > 0 && (
                          <NativeSubagentStrip
                            runs={combinedNativeSubagents}
                            onSelectRun={(run) => {
                              if (run.id.startsWith('child:')) {
                                setSelectedChildThreadId(run.id.slice('child:'.length));
                                openRightTab('subthread');
                              } else {
                                openRightTab('swarm');
                              }
                            }}
                          />
                        )}

                        {/* Isolated 60fps Live Streaming Bubble (zero <App /> re-renders per token) */}
                        <LiveStreamView
                          threadId={proj.id}
                          isBusy={busyThreadIds.has(proj.id) || isActiveProjRunningSubthread}
                          fallbackEngine={leadEngine}
                          fallbackAuthor={
                            activeChatBot?.name ?? activeCustomAgent?.name ?? leadEngineMeta.name
                          }
                          planEntries={planEntriesByThread[proj.id] ?? []}
                          expandLiveProgress={proj.threadSource === 'subagent'}
                          feedRef={feedRef}
                          onCancel={handleCancelAcpSession}
                          onOpenFile={handleOpenLocalFile}
                          onOpenUrl={handleOpenExternalUrl}
                          onOpenTodo={handleOpenTodoRef}
                        />

                        {/* Pending queued user messages rendered directly in the conversation feed (Wave 3B: <= 3 dashed bubbles, backfill edit in main Composer) */}
                        <QueuedMessagesFeed
                          threadId={proj.id}
                          snapshot={currentQueueSnapshot}
                          renderedUserItemIds={renderedUserItemIds}
                          currentEngine={leadEngine}
                          currentCustomAgentId={activeCustomAgent?.id ?? null}
                          currentModel={activeQueuedModelConfig.model}
                          currentEffort={activeQueuedModelConfig.effort}
                          hasPendingConfigOverride={isConfigPendingForNextTurn}
                          isBusy={isCurrentThreadBusy}
                          modKey={windowChrome.modKey}
                          repoPath={activeRepoObj?.path ?? null}
                          highlightHeadCardId={
                            composerModPreview.targetHeadCard && headEligibleQueuedCard
                              ? headEligibleQueuedCard.id
                              : null
                          }
                          highlightPreviewLabel={
                            composerModPreview.targetHeadCard
                              ? `${windowChrome.modKey}↵ ${composerModPreview.actionLabel}`
                              : null
                          }
                          editingCardId={editingQueuedByThread[proj.id]?.card.id ?? null}
                          steerStatuses={steerStatusesByThread[proj.id]}
                          onOpenFile={handleOpenLocalFile}
                          onPreviewImage={setPreviewImageAtt}
                          onSendNow={handleSendQueuedNow}
                          onSendAll={handleSendAllQueued}
                          onResumeQueue={handleResumeThreadQueue}
                          onClearQueue={handleClearThreadQueue}
                          onDeleteCard={handleDeleteQueuedCard}
                          onMoveCard={handleMoveQueuedCard}
                          onRequestEditInComposer={handleStartEditQueuedInComposer}
                        />
                      </>
                    }
                  />
                  </div>
                  <ChatScrollNavigator
                    scrollContainerRef={feedRef}
                    stream={visibleStream}
                    floating
                    onScrollToBottom={() => streamListRef.current?.scrollToBottom('smooth')}
                    onJumpToTurn={(turnId) => {
                      const idx = visibleStream.findIndex((s) => s.id === turnId);
                      if (idx >= 0) {
                        streamListRef.current?.scrollToIndex(idx, {
                          align: 'start',
                          behavior: 'smooth',
                        });
                      }
                    }}
                  />
                </div>

                {/* Unified ComposerSeamStack: docked seam slot above Composer (736px co-axial) */}
                {(activeRemoteLease ||
                  activeHandoff ||
                  (activeTurnError && !isCurrentThreadBusy)) && (
                  <div className="composer-seam-stack" data-composer-seam-stack="true">
                    <div className="composer-seam-stack-inner">
                      {activeRemoteLease && (
                        <div className="mesh-relay-strip-wrap" role="status" aria-live="polite">
                          <div className="mesh-relay-strip">
                            <div className="mesh-relay-copy">
                              <ArrowLeftRight
                                size={14}
                                strokeWidth={1.6}
                                color="var(--accent-signal)"
                              />
                              <span className="mesh-relay-text">
                                跨机接力 · 当前由「{activeRemoteLease.holderNodeName}」持有写租约
                              </span>
                              <span className="mesh-relay-meta mono">
                                epoch #{activeRemoteLease.leaseEpoch}
                                {activeRemoteLease.wipCommitOid
                                  ? ` · WIP ${activeRemoteLease.wipCommitOid.slice(0, 7)}`
                                  : ''}
                              </span>
                            </div>
                            <button
                              type="button"
                              className="btn primary xs"
                              disabled={takingOverThreadId === proj.id}
                              onClick={() => void handleTakeOverActiveThread()}
                            >
                              {takingOverThreadId === proj.id ? (
                                <LoaderCircle
                                  size={12}
                                  strokeWidth={1.7}
                                  className="run-icon"
                                />
                              ) : (
                                <Play size={11} strokeWidth={1.7} />
                              )}
                              <span>
                                {takingOverThreadId === proj.id ? '接管中…' : '在本地继续执行'}
                              </span>
                            </button>
                          </div>
                        </div>
                      )}

                      {activeHandoff && (
                        <EngineHandoffBanner
                          summary={activeHandoff}
                          onOpenFile={handleOpenLocalFile}
                          onOpenUrl={handleOpenExternalUrl}
                          onDismiss={() =>
                            setHandoffByThread((prev) => {
                              const next = { ...prev };
                              delete next[proj.id];
                              return next;
                            })
                          }
                        />
                      )}

                      {activeTurnError && !isCurrentThreadBusy && (
                        <TurnErrorBanner
                          error={activeTurnError.error}
                          engine={activeTurnError.engine ?? leadEngine}
                          fallbackEngines={turnErrorFallbackEngines}
                          retrying={isCurrentThreadBusy}
                          onRetry={() => handleTurnErrorRetry()}
                          onRetryWithEngine={(eid) => handleTurnErrorRetry(eid)}
                          onCompactAndRetry={handleTurnErrorCompactAndRetry}
                          onRelogin={(eng) => handleTurnErrorRelogin(eng)}
                          onDismiss={() => {
                            setTurnErrorByThread((prev) => {
                              const next = { ...prev };
                              delete next[proj.id];
                              return next;
                            });
                            setThreadAcpError(proj.id, null);
                          }}
                        />
                      )}
                    </div>
                  </div>
                )}

                {/* Orca-Caliber Floating Composer + Context Meta Footer (owns its own draft state!) */}
                <Composer
                  ref={composerRef}
                  draftKey={proj.id}
                  placeholder={
                    activeChatBot
                      ? `给 ${activeChatBot.name} 发消息…`
                      : undefined
                  }
                  onSend={sendPrompt}
                  onCancel={() => handleCancelAcpSession(activeLiveSessionId ?? '', proj.id)}
                  onPaste={handleComposerPaste}
                  modKey={windowChrome.modKey}
                  isBusy={isCurrentThreadBusy}
                  steeringCapability={currentSteeringCapability}
                  queueFollowUpsWhileBusy={settings.queueFollowUpsWhileBusy !== false}
                  hasQueuedHeadEligible={Boolean(headEligibleQueuedCard)}
                  onTriggerHeadQueuedNow={() => {
                    if (headEligibleQueuedCard) {
                      void handleSendQueuedNow(proj.id, headEligibleQueuedCard.id, 'auto');
                    }
                  }}
                  onModifierPreviewChange={setComposerModPreview}
                  isDraggingFiles={isDraggingFiles}
                  attachments={composerAttachments}
                  repoPath={activeRepoObj?.path ?? null}
                  onRemoveAttachment={handleRemoveComposerAttachment}
                  onPreviewImage={setPreviewImageAtt}
                  onPickLocalFiles={handlePickLocalFiles}
                  onPickLocalImages={handlePickLocalImages}
                  onAddManualPath={async (rawPath) => {
                    const trimmed = rawPath.trim();
                    if (!trimmed) return;
                    await attachLocalPaths([trimmed]);
                  }}
                  onStageImageFiles={stageImageFileObjects}
                  activeMention={activeMention}
                  onSelectMention={setActiveMention}
                  globalAgents={globalAgents}
                  bots={sharedBots}
                  workers={proj.workers}
                  swarmInstalled={
                    swarmInstalled ||
                    supportsNativeSwarmFor(proj.id, leadEngine, activeCustomAgent?.id ?? null)
                  }
                  onManageAgents={() => setMainView('bots')}
                  onOpenDelegateModal={() => {
                    setDelegateInitialPrompt(undefined);
                    setDelegateModalOpen(true);
                  }}
                  onOpenHandoffModal={() => {
                    setHandoffInitialGoal(undefined);
                    setHandoffModalOpen(true);
                  }}
                  acpCommands={activeComposerAcpCommands}
                  localSkills={activeComposerLocalSkills}
                  workspaceFiles={activeRepoWorkspaceFiles}
                  searchFileNodes={activeComposerSearchFileNodes}
                  openRightStagePaths={activeOpenRightStagePaths}
                  recentLruPaths={activeRecentLruPaths}
                  diffFiles={proj.files}
                  recentCommits={activeComposerCommits}
                  terminals={activeComposerTerminals}
                  todos={botTodos}
                  symbolResults={symbolResultsByThread[proj.id]}
                  activeStandaloneBotId={activeChatBot?.id ?? null}
                  activeStandaloneBotHandle={activeChatBot?.handle ?? null}
                  repoFirewall={activeRepoFirewall}
                  localNodeId={activeLocalMeshNodeId}
                  onSearchFilesQuery={handleSearchWorkspaceFiles}
                  onSearchSymbols={handleSearchWorkspaceSymbols}
                  onRequestCommits={handleRequestRecentCommits}
                  onRequestTerminals={handleRequestActiveTerminals}
                  onTouchFileLru={handleTouchFileLruStable}
                  onOpenTodo={handleOpenTodoRef}
                  onExecuteSlashNow={handleExecuteSlashNowStable}
                  editingQueuedCard={editingQueuedByThread[proj.id]?.card ?? null}
                  onStartEditLatestQueued={handleStartEditLatestQueued}
                  onSaveEditingQueued={handleSaveEditingQueued}
                  onCancelEditingQueued={handleCancelEditingQueued}
                  sessionMode={sessionModeByThread[proj.id] ?? 'default'}
                  onTogglePlanMode={handleTogglePlanModeStable}
                  pendingAutoCompact={pendingAutoCompactByThread[proj.id] ?? null}
                  onCancelPendingAutoCompact={handleCancelPendingAutoCompactStable}
                  modelPickerInitialSearch={modelPickerInitialSearch}
                  onModelPickerInitialSearchConsumed={handleModelPickerInitialSearchConsumedStable}
                  extraTrays={activeBtwTray}
                  planEntries={planEntriesByThread[proj.id] ?? []}
                  onDismissPlan={() =>
                    setPlanEntriesByThread((prev) => ({ ...prev, [proj.id]: [] }))
                  }
                  permissionMode={settings.permissionMode}
                  onChangePermissionMode={(nextMode) => {
                    void handleUpdateSettings(
                      { ...settings, permissionMode: nextMode },
                      '已更新权限策略',
                    );
                  }}
                  engine={leadEngine}
                  engines={engines}
                  customAgents={settings.customAcpAgents ?? []}
                  activeCustomAgent={activeCustomAgent ?? null}
                  configOptions={effectiveComposerConfigOptions}
                  effortByModel={engineConfigs[leadEngine]?.effortByModel}
                  loadingEngineConfig={loadingEngineConfig}
                  pendingForNextTurn={isConfigPendingForNextTurn}
                  onSelectEngine={handleSelectEngineWithHandoff}
                  onSelectCustomAgent={(cid) => {
                    if (isCurrentThreadBusy && cid !== activeCustomAgent?.id) {
                      setMidTurnSwitchByThread((prev) => ({ ...prev, [proj.id]: true }));
                    }
                    setActiveCustomAgentId(cid);
                  }}
                  onSelectConfig={(configId, value) => void handleSelectAcpConfig(configId, value)}
                  onRefreshConfig={() => void handleRefreshAcpConfig()}
                  onOpenSettings={(targetEngine) => {
                    openSettingsView('engines', targetEngine ?? null);
                  }}
                  contextUsage={activeContextUsage}
                  stream={proj.stream}
                  onCompactContext={() => void handleCompactContext()}
                  compacting={compactingThreadId === proj.id}
                  onNotify={notify}
                  hostNodeName={
                    meshStatus?.selfCapabilities?.hostname ||
                    meshStatus?.nodes.find((n) => n.isSelf)?.displayName ||
                    '本机'
                  }
                  repoName={activeRepoObj?.name ?? '自由空间'}
                  worktreeLabel={proj.worktreePath ? 'Worktree' : '主工作树'}
                  branchName={proj.branchName || activeRepoObj?.defaultBranch || 'main'}
                  engineConnected={Boolean(engines.find((e) => e.id === leadEngine)?.installed)}
                  engineHealth={engineHealthById[leadEngine] ?? null}
                  onOpenMesh={() => setMainView('mesh')}
                  onOpenWorktreeInfo={() => {
                    if (activeRepoObj) setGitPopoverOpen(true);
                  }}
                  onOpenGitPopover={
                    proj.repo !== GLOBAL_SPACE_ID && activeRepoObj?.path
                      ? () => setGitPopoverOpen(true)
                      : undefined
                  }
                  agentMenuOpen={agentMenuOpen}
                  onAgentMenuOpenChange={setAgentMenuOpen}
                  mentionMenuOpen={mentionMenuOpen}
                  onMentionMenuOpenChange={setMentionMenuOpen}
                  quiescence={activeQuiescence.pendingCount > 0 ? activeQuiescence : null}
                  onOpenSubThreads={() => {
                    setSelectedChildThreadId(null);
                    openRightTab('subthread');
                  }}
                  acpError={activeTurnError ? null : lastAcpError}
                  isTimeoutError={isTimeoutAcpError}
                  onDismissAcpError={() => setThreadAcpError(proj.id, null)}
                  pendingPermission={pendingPermission}
                  onRespondPermission={handleRespondPermission}
                  onAlwaysAllowPermission={handleAlwaysAllowPermission}
                  pendingDecision={pendingDecision}
                  onResolveDecision={handleResolveProductDecision}
                  pendingProposal={pendingProposal}
                  pendingQuestionSets={pendingQuestionSets}
                  submittingQuestionSetId={submittingQaId}
                  onSubmitQuestionAnswers={handleSubmitStructuredAnswers}
                  onOpenFile={handleOpenLocalFile}
                  onOpenUrl={handleOpenExternalUrl}
                  isGlobalSpace={proj.repo === GLOBAL_SPACE_ID}
                  defaultRepoForProposal={repos[0] ? { id: repos[0].id, name: repos[0].name } : null}
                  onGraduateProposal={handleGraduateChatToTask}
                  hideQuiescenceTray={stageOpen && stageTab === 'subthread'}
                />
              </section>

              <SplitResizer
                containerRef={workspaceRef}
                hidden={!stageOpen || stageFull}
                onWidthChange={setStageWidth}
              />

              {/* Right Pluggable Multi-Tab Workbench Stage */}
              <RightStage
                theme={settings.theme}
                proj={proj}
                repoPath={activeRepoObj?.path ?? ''}
                engines={engines}
                leadEngine={leadEngine}
                selectedWorker={selectedWorker}
                swarmInstalled={swarmInstalled}
                openStageTabs={openStageTabs}
                stageTab={stageTab}
                stageOpen={stageOpen}
                stageFull={stageFull}
                sideCollapsed={sideCollapsed}
                launcherOpen={launcherOpen}
                selectedArtId={selectedArtId}
                openFiles={openPreviewFiles}
                activeFilePreviewId={activePreviewFileId}
                onSelectPreviewFile={setActivePreviewFileId}
                onClosePreviewFile={handleClosePreviewFile}
                onReloadPreviewFile={handleReloadPreviewFile}
                refreshingDiff={refreshingDiff}
                onSetStageTab={setStageTab}
                onOpenRightTab={openRightTab}
                onCloseRightTab={closeRightTab}
                onSetLauncherOpen={setLauncherOpen}
                onToggleStageFull={() => setStageFull((v) => !v)}
                onCloseStage={() => {
                  setStageFull(false);
                  setStageOpen(false);
                }}
                onOpenExtensionsAde={() => {
                  setLauncherOpen(false);
                  setMainView('extensions');
                  setMarketCat('ADE 扩展');
                }}
                onSelectFileIdx={(idx) =>
                  updateProj((p) => ({ ...p, activeFileIdx: idx }), { activeFileIdx: idx })
                }
                onRefreshGitDiff={handleRefreshGitDiff}
                onAddInlineNote={handleAddInlineNote}
                onRemoveInlineNote={(noteId) =>
                  updateProj((p) => ({ ...p, notes: p.notes.filter((x) => x.id !== noteId) }))
                }
                onDispatchFeedback={handleDispatchFeedback}
                onSelectArtifact={setSelectedArtId}
                onSelectWorker={(wid) =>
                  updateProj((p) => ({ ...p, selectedWorkerId: wid }), {
                    selectedWorkerId: wid || null,
                  })
                }
                onDispatchSwarmWorker={handleDispatchSwarmWorker}
                onStopAllSwarm={handleStopAllSwarmWorkers}
                onSteerWorker={(workerSlug) => {
                  setActiveMention(`@${workerSlug.replace(/^@/, '')}`);
                  setStageFull(false);
                  setTimeout(() => composerRef.current?.focus(), 30);
                }}
                onPostBoardMessage={async (text) => {
                  try {
                    const post = await ipc.postSwarmBoardMessage(proj.id, 'You', leadEngine, text);
                    setProjects((prev) =>
                      prev.map((p) =>
                        p.id === proj.id
                          ? { ...p, swarmBoard: dedupeBoardPosts([...(p.swarmBoard ?? []), post]) }
                          : p,
                      ),
                    );
                  } catch (err) {
                    notify(`发送留言失败：${String(err)}`, 'amber');
                  }
                }}
                onGraduateSwarm={async (goal, workerSpecs) => {
                  const cleanSlug = goal.length > 20 ? `${goal.slice(0, 20)}…` : goal;
                  await handleGraduateChatToTask(
                    null,
                    cleanSlug,
                    proj.repo === GLOBAL_SPACE_ID ? 'new-repo' : 'current',
                    undefined,
                    goal,
                    workerSpecs,
                  );
                }}
                onCancelSession={(sid, workerSlug) =>
                  handleCancelAcpSession(sid, workerSlug ? `${proj.id}::swarm::${workerSlug}` : proj.id)
                }
                onOpenFile={handleOpenLocalFile}
                onSendSideChat={handleSendSideChat}
                onAttachPty={handleAttachPty}
                onDetachPty={handleDetachPty}
                onSendPtyCommand={handleSendPtyCommand}
                onToggleTestsPopover={() => setPopover((v) => (v === 'tests' ? null : 'tests'))}
                onSendPrompt={(text) => sendPrompt(text)}
                onNotify={notify}
                childThreads={activeChildThreads}
                selectedChildId={selectedChildThreadId}
                onSelectChildThread={setSelectedChildThreadId}
                onOpenChildInMain={handleOpenChildInMain}
                onOpenChildDiff={(child) => void handleOpenChildDiff(child)}
                onSendChildMessage={handleSendChildThreadMessage}
                onReplyDelegatedQuestion={handleReplyDelegatedQuestion}
                onCancelDelegatedChild={handleCancelDelegatedChild}
                onStopAllChildren={handleStopAllDelegatedChildren}
                onOpenDelegateModal={() => {
                  setDelegateInitialPrompt(undefined);
                  setDelegateModalOpen(true);
                }}
                meshNodes={meshStatus?.nodes ?? []}
                nativeSwarmRefreshNonce={nativeSwarmRefreshNonce}
                nativeSwarmSupported={supportsNativeSwarmFor(
                  proj.id,
                  leadEngine,
                  activeCustomAgent?.id ?? null,
                )}
                nativeSwarmPendingGoal={nativeSwarmPendingByThread[proj.id] ?? null}
                isThreadBusy={busyThreadIds.has(proj.id)}
                remoteDebugNodeId={remoteDebugNodeId}
                onSelectRemoteDebugNode={setRemoteDebugNodeId}
                onOpenMeshView={() => setMainView('mesh')}
                desktopStatus={desktopStatus}
                onDesktopStatusChange={setDesktopStatus}
                onReferenceInChat={(mentionText) => {
                  composerRef.current?.appendText(`${mentionText} `);
                  setStageFull(false);
                  requestAnimationFrame(() => composerRef.current?.focus());
                }}
                onSendTerminalErrorToChat={(snippet) => {
                  composerRef.current?.appendText(
                    `请帮我排查以下终端输出错误：\n\`\`\`\n${snippet}\n\`\`\``,
                    '\n\n',
                  );
                  setStageFull(false);
                  requestAnimationFrame(() => composerRef.current?.focus());
                }}
                onOpenCommitPopover={() => setGitPopoverOpen(true)}
                onOpenUrl={handleOpenExternalUrl}
                planEntries={planEntriesByThread[proj.id] ?? []}
                planEntriesByThread={planEntriesByThread}
                onHydratePlanEntries={handleHydratePlanEntries}
                checkpoints={checkpointsByThread[proj.id] ?? []}
                onImportIssueAsTask={handleImportIssueAsTask}
                workspaceFilesChangedNonce={workspaceFilesChangedNonce}
                filesSubModeRequest={filesSubModeRequest}
                onSwarmInspectorOpenChange={setSwarmInspectorOpen}
                activeBotId={activeBotForTodos?.id ?? null}
                bots={sharedBots}
                botTodos={botTodos}
                selectedTodoRef={selectedTodoRef}
                todoRefreshNonce={todoDetailNonce}
                submittingQuestionSetId={submittingQaId}
                onSelectTodo={setSelectedTodoRef}
                onOpenTodoThread={handleOpenTodoThread}
                onOpenTodoSubtask={handleOpenTodoSubtask}
                onSubmitQuestionAnswers={handleSubmitStructuredAnswers}
                onBotTodosChanged={handleBotTodosChanged}
                installedExtensions={extensionDescriptors}
                extRuntime={extRuntime}
                onOpenExtensionSettings={handleOpenExtensionSettings}
                onApproveExtensionOrigin={handleApproveExtensionOrigin}
                onRequestExtensionReconsent={handleRequestExtensionReconsent}
                onReloadExtension={handleReloadExtension}
              />
            </>
          )}
        </div>
      </div>

      {/* On-demand single compact extension status capsule (unmounted when zero active extensions) */}
      {extStatusBarPill && (
        <BottomStatusBar showTelemetry={false} extensionPill={extStatusBarPill} />
      )}

      {/* Trackpad Two-Finger History Swipe Edge Indicator Pill */}
      <SwipeNavigationHint state={historySwipeState} />

      {/* Overlays, Modals & Toasts */}
      <CreateAgentModal
        open={createAgentOpen}
        extensions={extensions}
        onClose={() => setCreateAgentOpen(false)}
        onCreate={handleCreateGlobalAgent}
      />

      <DelegateTaskModal
        open={delegateModalOpen}
        defaultEngine={leadEngine}
        hasRepo={proj.repo !== GLOBAL_SPACE_ID && Boolean(activeRepoObj?.path)}
        initialPrompt={delegateInitialPrompt}
        onClose={() => setDelegateModalOpen(false)}
        onDelegate={handleDelegateChildTask}
      />

      <HandoffThreadModal
        open={handoffModalOpen}
        defaultEngine={leadEngine}
        hasRepo={proj.repo !== GLOBAL_SPACE_ID && Boolean(activeRepoObj?.path)}
        initialGoal={handoffInitialGoal}
        onClose={() => setHandoffModalOpen(false)}
        onHandoff={handleHandoffThread}
      />

      <TestsPopover open={popover === 'tests'} testsLabel={proj.testsLabel} testsLog={proj.testsLog} />

      <CommandPaletteModal
        open={cmdOpen}
        query={cmdQuery}
        idx={cmdIdx}
        commands={commands}
        onQueryChange={setCmdQuery}
        onIdxChange={setCmdIdx}
        onClose={() => setCmdOpen(false)}
        engines={engines}
        bots={sharedBots}
        themes={THEMES}
        activeThemeId={settings.theme}
        activeEngineId={leadEngine}
        modKey={windowChrome.modKey}
        onSelectTheme={(tid: ThemeId) => {
          void handleUpdateSettings({ ...settings, theme: tid }, `已切换至 ${THEMES.find((t) => t.id === tid)?.name ?? tid}`);
        }}
        onSelectEngine={(eid) => {
          handleSelectEngineWithHandoff(eid);
          notify(`已切换引擎至 ${ENGINE_META[eid]?.name ?? eid}`, 'emerald');
        }}
        onSelectBot={(bot) => handleOpenBotChat(bot)}
        onOpenGlobalSearch={() => setGlobalSearchOpen(true)}
        onOpenShortcuts={() => setShortcutsOpen(true)}
        onExportActiveThread={() => void handleExportThread(proj.id, 'markdown')}
        onOpenFiles={() => {
          setMainView('chat');
          openRightTab('file');
        }}
      />

      <GlobalSearchModal
        open={globalSearchOpen}
        onClose={() => setGlobalSearchOpen(false)}
        projects={topLevelProjects}
        repos={repos}
        activeRepoId={activeRepo === GLOBAL_SPACE_ID ? null : activeRepo}
        modKey={windowChrome.modKey}
        onJumpToThread={handleJumpToSearchHit}
        onSearchMessages={async (query, repo, limit) => {
          const hits = await ipc.searchAllMessages(query, repo, limit);
          return hits.map(
            (h): UiMessageSearchHit => ({
              threadId: h.threadId,
              slug: h.slug,
              repo: h.repo,
              msgIndex: h.msgIndex,
              role: h.role,
              snippet: h.snippet,
              score: h.score,
            }),
          );
        }}
        onExportThread={(tid, fmt) => void handleExportThread(tid, fmt)}
      />

      <ShortcutsModal
        open={shortcutsOpen}
        onClose={() => setShortcutsOpen(false)}
        modKey={windowChrome.modKey}
      />

      <CheckpointRestoreModal
        open={Boolean(restoreCheckpointTarget)}
        checkpoint={restoreCheckpointTarget}
        onClose={() => setRestoreCheckpointTarget(null)}
        onLoadPreview={async (ckpt) => {
          const repoCwd = proj.worktreePath || activeRepoObj?.path;
          if (!repoCwd) return null;
          const prev = await ipc.checkpointPreviewRestore(repoCwd, ckpt.refName || ckpt.checkpointId);
          return {
            checkpointId: prev.checkpointId,
            summary: prev.summary || `将影响 ${prev.files.length} 个文件`,
            files: prev.files,
          };
        }}
        onConfirmRestore={async (ckpt) => {
          const repoCwd = proj.worktreePath || activeRepoObj?.path;
          if (!repoCwd) return { ok: false, message: '当前线程无本地仓库路径' };
          const res = await ipc.checkpointRestore(repoCwd, proj.id, ckpt.refName || ckpt.checkpointId);
          await handleRefreshGitDiff();
          const refreshed = await ipc.checkpointList(repoCwd, proj.id).catch(() => null);
          if (refreshed) {
            setCheckpointsByThread((prev) => ({ ...prev, [proj.id]: refreshed }));
          }
          return {
            ok: res.ok,
            checkpointId: res.checkpointId,
            restoredFiles: res.restoredFiles.length,
            backupCheckpointId: res.backupCheckpointId,
            message: `已恢复 ${res.restoredFiles.length} 个文件`,
          };
        }}
        onNotify={notify}
      />

      <GitCommitPopover
        open={gitPopoverOpen}
        onClose={() => setGitPopoverOpen(false)}
        mode="drawer"
        repoName={activeRepoObj?.name ?? '自由空间'}
        repoPath={proj.worktreePath || activeRepoObj?.path || ''}
        currentBranch={proj.branchName || activeRepoObj?.defaultBranch || 'main'}
        defaultBaseBranch={extSettings.defaultBaseBranch || activeRepoObj?.defaultBranch || 'main'}
        summary={gitPopoverSummary}
        branches={gitBranches}
        worktrees={gitWorktrees}
        loading={gitPopoverLoading}
        onRefresh={refreshGitPopoverData}
        onCommit={async ({ message, stageAll, push }) => {
          const repoCwd = proj.worktreePath || activeRepoObj?.path;
          if (!repoCwd) return { ok: false, message: '当前无本地仓库路径' };
          if (stageAll && gitPopoverSummary?.changedFiles?.length) {
            for (const f of gitPopoverSummary.changedFiles) {
              if (!f.staged) {
                await ipc.gitStageFile(repoCwd, f.path).catch(() => {});
              }
            }
          }
          const committed = await ipc.gitCommitStaged(repoCwd, message);
          const ok = Boolean(committed.commitOid);
          let pushed = false;
          if (push && ok) {
            const pushRes = await ipc.gitPushCurrentBranch(repoCwd, 'origin', true);
            pushed = pushRes.ok;
          }
          await Promise.all([handleRefreshGitDiff(), refreshGitPopoverData()]);
          return {
            ok,
            commitOid: committed.commitOid,
            pushed,
            message: committed.summary || '提交成功',
          };
        }}
        onCheckoutBranch={async (branch) => {
          const repoCwd = proj.worktreePath || activeRepoObj?.path;
          if (!repoCwd) return;
          await ipc.gitCheckoutBranch(repoCwd, branch, false);
          updateProj((p) => ({ ...p, branchName: branch }), { branchName: branch });
          await Promise.all([handleRefreshGitDiff(), refreshGitPopoverData()]);
        }}
        onCreateBranch={async (branch) => {
          const repoCwd = proj.worktreePath || activeRepoObj?.path;
          if (!repoCwd) return;
          await ipc.gitCheckoutBranch(repoCwd, branch, true);
          updateProj((p) => ({ ...p, branchName: branch }), { branchName: branch });
          await refreshGitPopoverData();
        }}
        onCreateWorktree={async (branch, baseBranch) => {
          const repoCwd = activeRepoObj?.path || proj.worktreePath;
          if (!repoCwd) return;
          await ipc.worktreeCreate(repoCwd, branch, baseBranch);
          await refreshGitPopoverData();
        }}
        onMergeWorktree={async (branch, targetBranch) => {
          const repoCwd = activeRepoObj?.path || proj.worktreePath;
          if (!repoCwd) return { ok: false, message: '无本地仓库' };
          const res = await ipc.worktreeMergeBack(repoCwd, branch, targetBranch);
          await refreshGitPopoverData();
          return { ok: res.ok, message: res.message };
        }}
        onRemoveWorktree={async (wtPath, force) => {
          const repoCwd = activeRepoObj?.path || proj.worktreePath;
          if (!repoCwd) return;
          await ipc.worktreeRemove(repoCwd, wtPath, force);
          await refreshGitPopoverData();
        }}
        onPruneWorktrees={async () => {
          const repoCwd = activeRepoObj?.path || proj.worktreePath;
          if (!repoCwd) return { prunedCount: 0 };
          const res = await ipc.worktreePrune(repoCwd);
          await refreshGitPopoverData();
          return { prunedCount: res.prunedCount, message: res.output || `已清理 ${res.prunedCount} 个失效工作树` };
        }}
        onSelectWorktree={(wt) => {
          updateProj(
            (p) => ({ ...p, worktreePath: wt.isMain ? undefined : wt.path, branchName: wt.branch }),
            { worktreePath: wt.isMain ? null : wt.path, branchName: wt.branch },
          );
          setGitPopoverOpen(false);
          notify(`当前线程已关联工作树分支 ${wt.branch}`, 'emerald');
        }}
        onNotify={notify}
      />

      <AddRepoModal
        open={repoModalOpen}
        onClose={() => setRepoModalOpen(false)}
        onAddRepo={handleAddWorkspaceRepo}
        onPickDirectory={() => ipc.pickLocalDirectory()}
      />

      <AccountModal
        open={accountModalOpen}
        account={accountState}
        busy={accountBusy}
        onClose={() => setAccountModalOpen(false)}
        onAccountUpdated={setAccountState}
        onStartGoogleLogin={handleStartGoogleLogin}
        onCancelGoogleLogin={handleCancelGoogleLogin}
        onNotify={notify}
      />

      <ImageLightboxModal
        att={previewImageAtt}
        onClose={() => setPreviewImageAtt(null)}
        onOpenFile={handleOpenLocalFile}
      />

      <ConfirmActionModal
        open={Boolean(confirmState)}
        title={confirmState?.title ?? ''}
        description={confirmState?.description ?? ''}
        confirmLabel={confirmState?.confirmLabel}
        onClose={() => setConfirmState(null)}
        onConfirm={() => confirmState?.onConfirm()}
      />

      <UpdateRestartModal
        open={restartConfirmOpen}
        readyUpdate={readyUpdate}
        activeWork={activeWorkForRestart}
        relaunching={relaunchingUpdate}
        relaunchError={relaunchError}
        onDefer={handleDeferRestartUpdate}
        onConfirmRelaunch={handleConfirmRelaunchUpdate}
      />

      <WhatsNewModal
        open={whatsNewVisible}
        mode={whatsNewModal.mode}
        resolved={resolvedWhatsNew}
        loadingOnlineNotes={loadingWhatsNewOnline}
        onClose={handleCloseWhatsNew}
      />

      <MainContextMenu
        open={Boolean(mainCtxMenu)}
        x={mainCtxMenu?.x ?? 0}
        y={mainCtxMenu?.y ?? 0}
        entries={mainContextMenuEntries}
        onClose={() => setMainCtxMenu(null)}
      />

      <ExtensionConsentModal
        open={Boolean(extConsentModal)}
        descriptor={extConsentModal?.descriptor ?? null}
        mode={extConsentModal?.mode ?? 'initial'}
        previousCapabilities={extConsentModal?.previousCapabilities}
        busy={extModalBusy}
        onClose={() => setExtConsentModal(null)}
        onApprove={handleApproveExtensionConsent}
        onRejectDisable={handleRejectExtensionConsent}
      />

      <ExtensionOriginApprovalModal
        open={Boolean(extOriginPrompt)}
        prompt={extOriginPrompt}
        busy={extModalBusy}
        onClose={() => setExtOriginPrompt(null)}
        onApprove={async (prompt) => {
          try {
            await handleApproveExtensionOrigin(prompt.extId, {
              settingKey: prompt.settingKey,
              origin: prompt.origin,
              methods: prompt.methods,
            });
          } catch {
            // Failure toast already displayed by handleApproveExtensionOrigin
          }
        }}
      />

      <ExtensionRemoveModal
        open={Boolean(extRemoveTarget)}
        descriptor={extRemoveTarget}
        busy={extModalBusy}
        onClose={() => setExtRemoveTarget(null)}
        onConfirmRemove={handleConfirmRemoveExtension}
      />

      <ExtensionSettingsModal
        open={Boolean(extSettingsDescriptor)}
        descriptor={extSettingsDescriptor}
        onClose={() => setExtSettingsTargetId(null)}
        onRefreshExtensions={refreshExtensionDescriptors}
        onApproveOrigin={handleApproveExtensionOrigin}
        onRevokeOrigin={handleRevokeExtensionOrigin}
        onNotify={notify}
      />

      <ToastRack toasts={toasts} />
    </div>
  );
}

interface PanelHeadBreadcrumbProps {
  threadId: string;
  threadTitle: string;
  projectState: ProjectRun['projectState'];
  contextLabel: string;
  activeChatBot: SharedBotRecord | null;
  isPinned: boolean;
  sideCollapsed: boolean;
  activeHostName: string | null;
  parentThreadSlug: string | null;
  onOpenRemoteSettings: () => void;
  onReturnParentThread: () => void;
  onRenameThread: (threadId: string, nextTitle: string) => void;
  onNewChat: () => void;
  onConfigureBot?: () => void;
  onOpenDelegate: () => void;
  onOpenHandoff: () => void;
  onTogglePin: (threadId: string) => void;
  onExportMarkdown: (threadId: string) => void;
  onMenuOpenChange?: (open: boolean) => void;
}

const PanelHeadBreadcrumb = React.memo(function PanelHeadBreadcrumb({
  threadId,
  threadTitle,
  projectState,
  contextLabel,
  activeChatBot,
  isPinned,
  sideCollapsed,
  activeHostName,
  parentThreadSlug,
  onOpenRemoteSettings,
  onReturnParentThread,
  onRenameThread,
  onNewChat,
  onConfigureBot,
  onOpenDelegate,
  onOpenHandoff,
  onTogglePin,
  onExportMarkdown,
  onMenuOpenChange,
}: PanelHeadBreadcrumbProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const [menuPos, setMenuPos] = useState<{ left: number; top: number; maxHeight: number }>({
    left: 16,
    top: 84,
    maxHeight: 360,
  });
  const [renaming, setRenaming] = useState(false);
  const [renameDraft, setRenameDraft] = useState(threadTitle);
  const anchorRef = useRef<HTMLDivElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const renameInputRef = useRef<HTMLInputElement | null>(null);
  const renameSettledRef = useRef<boolean>(false);
  const renamingThreadIdRef = useRef<string | null>(null);
  const renameIme = useImeGuard();

  useEffect(() => {
    renameSettledRef.current = true;
    renamingThreadIdRef.current = null;
    setMenuOpen(false);
    setRenaming(false);
  }, [threadId]);

  useEffect(() => {
    setMenuOpen(false);
  }, [sideCollapsed]);

  useEffect(() => {
    onMenuOpenChange?.(menuOpen);
    return () => {
      onMenuOpenChange?.(false);
    };
  }, [menuOpen, onMenuOpenChange]);

  useEffect(() => {
    if (renaming && renameInputRef.current) {
      renameInputRef.current.focus();
      renameInputRef.current.select();
    }
  }, [renaming]);

  useLayoutEffect(() => {
    if (!menuOpen) return;
    const anchor = anchorRef.current;
    if (!anchor) return;
    const margin = 8;
    const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
    const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
    const rect = anchor.getBoundingClientRect();
    const menuWidth = menuRef.current && menuRef.current.offsetWidth > 0 ? menuRef.current.offsetWidth : 216;
    const top = Math.min(rect.bottom + 6, Math.max(margin, vh - 120));
    const left = Math.max(margin, Math.min(rect.left, vw - menuWidth - margin));
    const maxHeight = Math.max(120, vh - top - margin);
    setMenuPos({ left, top, maxHeight });
  }, [menuOpen, threadId, activeChatBot]);

  useEffect(() => {
    if (!menuOpen) return undefined;
    const close = () => setMenuOpen(false);
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (
        (anchorRef.current && target && anchorRef.current.contains(target)) ||
        (menuRef.current && target && menuRef.current.contains(target))
      ) {
        return;
      }
      setMenuOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.isComposing && e.keyCode !== 229) {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
        setMenuOpen(false);
      }
    };
    window.addEventListener('mousedown', onPointerDown, true);
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('blur', close);
    window.addEventListener('resize', close);
    return () => {
      window.removeEventListener('mousedown', onPointerDown, true);
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('blur', close);
      window.removeEventListener('resize', close);
    };
  }, [menuOpen]);

  const startRename = () => {
    setMenuOpen(false);
    renameSettledRef.current = false;
    renamingThreadIdRef.current = threadId;
    renameIme.reset();
    setRenameDraft(threadTitle);
    setRenaming(true);
  };

  const cancelRename = useCallback(() => {
    if (renameSettledRef.current) return;
    renameSettledRef.current = true;
    renamingThreadIdRef.current = null;
    setRenaming(false);
  }, []);

  const commitRename = () => {
    if (renameSettledRef.current) return;
    if (renamingThreadIdRef.current !== threadId) {
      renameSettledRef.current = true;
      renamingThreadIdRef.current = null;
      setRenaming(false);
      return;
    }
    renameSettledRef.current = true;
    renamingThreadIdRef.current = null;
    const trimmed = renameDraft.trim();
    setRenaming(false);
    if (trimmed && trimmed !== threadTitle) {
      onRenameThread(threadId, trimmed);
    }
  };

  useEffect(() => {
    if (!renaming) return undefined;
    const onCaptureKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (renameIme.isImeEvent(e)) return;
      e.preventDefault();
      e.stopPropagation();
      cancelRename();
    };
    window.addEventListener('keydown', onCaptureKeyDown, true);
    return () => {
      window.removeEventListener('keydown', onCaptureKeyDown, true);
    };
  }, [renaming, cancelRename, renameIme]);

  return (
    <div className="panel-head-left">
      {activeHostName && (
        <button
          type="button"
          className="head-remote-pill"
          title="当前正在控制远端常驻主机 · 点击打开多端共联设置"
          onClick={onOpenRemoteSettings}
        >
          <Server size={12} strokeWidth={1.6} />
          <span>{activeHostName}</span>
        </button>
      )}
      {parentThreadSlug && (
        <button
          type="button"
          className="panel-parent-back"
          title={`返回父对话：${parentThreadSlug}`}
          onClick={onReturnParentThread}
        >
          <ArrowLeft size={13} strokeWidth={1.7} />
          <span>返回父对话</span>
        </button>
      )}
      <div className="panel-breadcrumb">
        <span className="panel-breadcrumb-ctx" title={contextLabel}>
          {activeChatBot && (
            <EntityMonogram
              seed={activeChatBot.id || activeChatBot.name}
              label={activeChatBot.handle || activeChatBot.name}
              isSupervisor={Boolean(activeChatBot.isSupervisor)}
              size={16}
            />
          )}
          <span className="panel-breadcrumb-ctx-label">{contextLabel}</span>
        </span>
        <span className="panel-breadcrumb-sep" aria-hidden="true">/</span>
        <div ref={anchorRef} className={`panel-title-anchor ${renaming ? 'is-renaming' : ''}`}>
          {renaming ? (
            <input
              ref={renameInputRef}
              type="text"
              className="panel-title-rename-input"
              aria-label="重命名对话"
              value={renameDraft}
              onChange={(e) => setRenameDraft(e.target.value)}
              onBlur={commitRename}
              onKeyDown={(e) => {
                if (renameIme.handleImeKeyDown(e)) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  commitRename();
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  e.stopPropagation();
                  e.nativeEvent.stopImmediatePropagation();
                  cancelRename();
                }
              }}
              {...renameIme.compositionProps}
            />
          ) : (
            <>
              <h1
                className="panel-title"
                title="双击重命名对话"
                onDoubleClick={startRename}
              >
                <SessionTitle state={projectState}>{threadTitle}</SessionTitle>
              </h1>
              <button
                type="button"
                className={`panel-title-menu-btn ${menuOpen ? 'open' : ''}`}
                aria-haspopup="menu"
                aria-expanded={menuOpen}
                aria-label="会话操作"
                title="会话操作"
                onClick={() => setMenuOpen((v) => !v)}
              >
                <ChevronDown size={14} strokeWidth={1.75} />
              </button>
            </>
          )}

          <AnchoredPopover
            open={menuOpen}
            origin="top left"
            popoverRef={menuRef}
            className="menu panel-title-menu"
            style={{ left: menuPos.left, top: menuPos.top, maxHeight: menuPos.maxHeight }}
            role="menu"
            ariaLabel="会话操作菜单"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="menu-head">
              <span>
                {activeChatBot ? `${activeChatBot.name} · ${activeChatBot.handle}` : contextLabel}
              </span>
            </div>
            <button
              type="button"
              role="menuitem"
              className="menu-row"
              onClick={startRename}
            >
              <Pencil size={14} strokeWidth={1.65} color="var(--ink-secondary)" />
              <span className="menu-label">
                <span className="menu-title">重命名对话</span>
              </span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="menu-row"
              onClick={() => {
                setMenuOpen(false);
                onNewChat();
              }}
            >
              {activeChatBot ? (
                <Plus size={14} strokeWidth={1.75} color="var(--ink-secondary)" />
              ) : (
                <SquarePen size={14} strokeWidth={1.65} color="var(--ink-secondary)" />
              )}
              <span className="menu-label">
                <span className="menu-title">
                  {activeChatBot ? `与 ${activeChatBot.name} 新建独立对话` : '在此新建对话'}
                </span>
              </span>
            </button>
            {activeChatBot && onConfigureBot && (
              <button
                type="button"
                role="menuitem"
                className="menu-row"
                onClick={() => {
                  setMenuOpen(false);
                  onConfigureBot();
                }}
              >
                <Sliders size={14} strokeWidth={1.65} color="var(--ink-secondary)" />
                <span className="menu-label">
                  <span className="menu-title">配置 {activeChatBot.name}</span>
                </span>
              </button>
            )}
            <div className="menu-sep" />
            <button
              type="button"
              role="menuitem"
              className="menu-row"
              onClick={() => {
                setMenuOpen(false);
                onOpenDelegate();
              }}
            >
              <GitFork size={14} strokeWidth={1.65} color="var(--ink-secondary)" />
              <span className="menu-label">
                <span className="menu-title">委派子任务</span>
              </span>
              <span className="kbd">/delegate</span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="menu-row"
              onClick={() => {
                setMenuOpen(false);
                onOpenHandoff();
              }}
            >
              <Forward size={14} strokeWidth={1.65} color="var(--ink-secondary)" />
              <span className="menu-label">
                <span className="menu-title">交接到新线程</span>
              </span>
              <span className="kbd">/handoff</span>
            </button>
            <div className="menu-sep" />
            <button
              type="button"
              role="menuitem"
              className="menu-row"
              onClick={() => {
                setMenuOpen(false);
                onTogglePin(threadId);
              }}
            >
              <Pin size={14} strokeWidth={1.65} color="var(--ink-secondary)" />
              <span className="menu-label">
                <span className="menu-title">{isPinned ? '取消置顶' : '置顶对话'}</span>
              </span>
            </button>
            <button
              type="button"
              role="menuitem"
              className="menu-row"
              onClick={() => {
                setMenuOpen(false);
                onExportMarkdown(threadId);
              }}
            >
              <Download size={14} strokeWidth={1.65} color="var(--ink-secondary)" />
              <span className="menu-label">
                <span className="menu-title">导出 Markdown</span>
              </span>
            </button>
          </AnchoredPopover>
        </div>
      </div>
    </div>
  );
});

import React, {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import {
  Archive,
  ArchiveRestore,
  ArrowUp,
  AtSign,
  Check,
  ChevronRight,
  ChevronUp,
  Compass,
  CornerUpRight,
  FileCode,
  Folder,
  FolderPlus,
  GitBranch,
  Image as ImageIcon,
  ListPlus,
  LoaderCircle,
  MessageCircleQuestion,
  Paperclip,
  Pencil,
  Play,
  Plus,
  Server,
  Shield,
  ShieldAlert,
  ShieldCheck,
  ShieldHalf,
  Shrink,
  X,
} from 'lucide-react';
import {
  flushComposerDrafts,
  getComposerDraftSnippets,
  getComposerDraftText,
  setComposerDraftSnippets,
  setComposerDraftText,
} from '../lib/composerDraftStore';
import {
  estimateContextMentionTokens,
  filterMentionableBots,
  getStashedComposerDraft,
  setStashedComposerDraft,
  unquoteMentionPath,
} from '../lib/contextMentions';
import {
  applyImagePlaceholderOps,
  insertImagePlaceholdersAtSelection,
  removeImagePlaceholderFromText,
  type PendingImagePlaceholderOp,
} from '../lib/imagePlaceholders';
import { useImeGuard } from '../lib/ime';
import { isTauriRuntime } from '../lib/ipc';
import {
  resolveSlashSelectionBehavior,
  type LocalSkillCandidate,
  type SlashArgTriggerMatch,
} from '../lib/slashCommands';
import type { MentionChipCategory, MentionChipMeta } from '../lib/composerDocument';
import type { ThreadContextUsage } from '../lib/streamStore';
import { formatCompactTokens } from '../lib/telemetry';
import type {
  AcpConfigOption,
  AcpPermissionRequestEvent,
  AcpPlanEntry,
  AcpSlashCommand,
  BotTodoRecord,
  CodeSymbolItem,
  CustomAcpAgent,
  DiffFile,
  EngineHealthProbeResult,
  EngineId,
  EngineInfo,
  GlobalAgent,
  PermissionMode,
  PromptAttachment,
  PromptDeliveryPreference,
  QueuedMessageCard,
  SharedBotRecord,
  SteeringCapability,
  StreamItem,
  WorkerNode,
  WorkspaceTreeNode,
} from '../types/ipc';
import {
  extractRoutedTargets,
  removeMentionFromDraft,
} from '../lib/mentionRouting';
import {
  AskQuestionsCard,
  getQuestionSetDraftProgress,
  type StructuredQuestionAnswer,
  type StructuredQuestionSet,
} from './AskQuestionsCard';
import {
  AtomicComposerInput,
  type AtomicComposerInputHandle,
} from './AtomicComposerInput';
import {
  ComposerMentionsPopover,
  applyComposerMentionSelection,
  useComposerMentionsController,
  type ComposerMentionItem,
  type ComposerSlashItem,
  type ComposerTriggerMatch,
  type MentionCommitCandidate,
  type MentionTerminalCandidate,
  type SlashArgCandidate,
} from './ComposerMentionsPopover';
import { ModelEffortPicker } from './ModelEffortPicker';
import { AnimatePresence, m } from 'motion/react';
import { FAST_EXIT, SPRING_SNAPPY } from '../lib/motion';
import { CollapseRegion } from './motion/CollapseRegion';
import { AnchoredPopover } from './motion/Overlays';
import {
  PastedSnippetChips,
  createPastedSnippet,
  expandSnippetsIntoPrompt,
  shouldCollapsePaste,
  type PastedSnippetItem,
} from './PastedSnippetChips';
import { ComposerAttachmentsStrip } from './PromptAttachments';
import { TaskChecklistBar } from './TaskChecklistBar';
import { ContextBudgetPopover } from './UsageAnalyticsCard';
import { ENGINE_META, EngineLogo } from './VendorLogo';
import { VoiceDictationButton } from './VoiceDictationButton';
import '../styles/composer-orca.css';

export interface ComposerDecisionTray {
  id: string;
  title: string;
  options: Array<{ id: string; label: string; primary?: boolean }>;
}

export interface ComposerProposalTray {
  id: string;
  title: string;
  summary: string;
  suggestedSlug: string;
}

export interface ComposerQuiescenceState {
  pendingCount: number;
  pendingSlugs: string[];
}

export interface ComposerHandle {
  getDraft: () => string;
  setDraft: (value: string) => void;
  appendText: (value: string, separator?: string) => void;
  insertImagePlaceholders: (indices: readonly number[]) => void;
  removeImagePlaceholder: (imageIndex: number) => void;
  focus: () => void;
  select: () => void;
  clear: () => void;
}

export interface ComposerProps {
  /* ── Draft & Submission ── */
  /** Optional controlled draft value; omit to let Composer own draft state for zero App re-renders per keystroke. */
  draft?: string;
  /** Optional persistence key (e.g. thread id) to preserve unsent text & pasted snippets across view/thread switches and restarts. */
  draftKey?: string | null;
  /** Optional initial value for uncontrolled draft state. */
  initialDraft?: string;
  /** Optional controlled change callback. */
  onDraftChange?: (value: string) => void;
  /** Fired ONLY when trimmed draft flips between empty and non-empty. */
  onDraftEmptyChange?: (isEmpty: boolean) => void;
  onSend: (
    overrideText?: string,
    opts?: {
      interruptAndSend?: boolean;
      delivery?: PromptDeliveryPreference;
      fromComposer?: boolean;
    },
  ) => void | Promise<void>;
  onCancel?: () => void;
  composerRef?: React.RefObject<HTMLElement | null>;
  onPaste?: React.ClipboardEventHandler<HTMLElement>;
  placeholder?: string;
  modKey?: string;
  disabled?: boolean;
  isBusy?: boolean;
  isDraggingFiles?: boolean;
  /** Active thread's mid-turn steering capability (`queue_only` locks default to queue). */
  steeringCapability?: SteeringCapability;
  /** User setting: default Enter behavior while busy (forced true for `queue_only`). */
  queueFollowUpsWhileBusy?: boolean;
  /** Whether an eligible head queued card exists for empty-composer Cmd/Ctrl+Enter action. */
  hasQueuedHeadEligible?: boolean;
  /** Triggered when busy + composer empty + Cmd/Ctrl+Enter. */
  onTriggerHeadQueuedNow?: () => void;
  /** Reports 150ms Cmd/Ctrl hold preview state so the feed can highlight the head queued bubble. */
  onModifierPreviewChange?: (preview: {
    active: boolean;
    actionLabel: string;
    targetHeadCard: boolean;
  }) => void;

  /* ── Attachments & @ Summon ── */
  attachments?: PromptAttachment[];
  repoPath?: string | null;
  onRemoveAttachment?: (attId: string) => void;
  onPreviewImage?: (att: PromptAttachment) => void;
  onPickLocalFiles?: (directory: boolean) => void | Promise<void>;
  onPickLocalImages?: () => void | Promise<void>;
  onAddManualPath?: (rawPath: string) => void | Promise<void>;
  onStageImageFiles?: (files: File[]) => void | Promise<void>;
  activeMention?: string | null;
  onSelectMention?: (handle: string | null) => void;
  globalAgents?: GlobalAgent[];
  bots?: SharedBotRecord[];
  workers?: WorkerNode[];
  swarmInstalled?: boolean;
  onManageAgents?: () => void;
  onOpenDelegateModal?: () => void;
  onOpenHandoffModal?: () => void;
  /** Live ACP slash commands from `acp:commands_updated` / `getAcpSlashCommands` */
  acpCommands?: AcpSlashCommand[];
  /** Pre-scanned local / workspace / Bot skills exposed as `/skill:<name>` */
  localSkills?: LocalSkillCandidate[];
  /** Workspace file paths for `@file` & `@folder` mentions */
  workspaceFiles?: string[];
  /** Backend `workspace_search_files` results (25k files / depth 12) */
  searchFileNodes?: WorkspaceTreeNode[];
  /** Paths currently open in RightStage preview / diff (highest rank tier) */
  openRightStagePaths?: ReadonlySet<string>;
  /** Recently opened/referenced file paths LRU(16) */
  recentLruPaths?: ReadonlySet<string>;
  /** Active Git diff files for `@diff` mentions */
  diffFiles?: DiffFile[];
  diffSummary?: string;
  recentCommits?: MentionCommitCandidate[];
  terminals?: MentionTerminalCandidate[];
  /** Local bot_todos for `@todo` (`@#seq`) mentions */
  todos?: BotTodoRecord[];
  /** Symbol candidates for `@sym:` / `@file#sym` */
  symbolResults?: Array<{ filePath: string; symbol: CodeSymbolItem }>;
  /** Current thread's standalone 1v1 Bot (excluded from `@Bot` menu to avoid self-mention) */
  activeStandaloneBotId?: string | null;
  activeStandaloneBotHandle?: string | null;
  /** Whether current repo has local-only firewall enabled (blocks remote Bots) */
  repoFirewall?: boolean;
  /** Local mesh node ID for distinguishing remote vs local Bots */
  localNodeId?: string | null;
  onSearchFilesQuery?: (query: string) => void;
  onSearchSymbols?: (targetFilePath: string | null, query: string) => void;
  onRequestCommits?: () => void;
  onRequestTerminals?: () => void;
  onTouchFileLru?: (relPath: string) => void;
  onOpenTodo?: (todoRef: string) => void;
  /** Optional custom handler when a slash command is chosen from the popover */
  onSlashCommand?: (item: ComposerSlashItem) => boolean | void;
  /** Immediately execute a zero-arg/optional-arg slash command (Enter in `/` menu without 2nd Enter) */
  onExecuteSlashNow?: (commandText: string) => void | Promise<void>;

  /* ── Wave 3B: Queued Message Backfill Edit in Main Composer ── */
  editingQueuedCard?: QueuedMessageCard | null;
  onStartEditLatestQueued?: () => boolean;
  onSaveEditingQueued?: (text: string) => void | Promise<void>;
  onCancelEditingQueued?: () => void;

  /* ── Session Execution Mode (`/plan`) & Pending Auto-Compact ── */
  sessionMode?: string;
  onTogglePlanMode?: () => void;
  pendingAutoCompact?: { focus?: string } | null;
  onCancelPendingAutoCompact?: () => void;

  /* ── Model Picker `/model <query>` Prefill ── */
  modelPickerInitialSearch?: string;
  onModelPickerInitialSearchConsumed?: () => void;

  /* ── Task Plan Checklist ── */
  planEntries?: AcpPlanEntry[];
  onDismissPlan?: () => void;

  /* ── Permission Mode Shield ── */
  permissionMode?: PermissionMode;
  onChangePermissionMode?: (mode: PermissionMode) => void;

  /* ── Unified Engine + Model + Effort Picker ── */
  engine: EngineId;
  engines: EngineInfo[];
  customAgents?: CustomAcpAgent[];
  activeCustomAgent?: CustomAcpAgent | null;
  configOptions?: AcpConfigOption[];
  effortByModel?: Record<string, AcpConfigOption | null>;
  loadingEngineConfig?: boolean;
  pendingForNextTurn?: boolean;
  onSelectEngine: (engine: EngineId) => void;
  onSelectCustomAgent?: (customAgentId: string) => void;
  onSelectConfig?: (configId: string, value: string) => void;
  onRefreshConfig?: () => void;
  onOpenSettings?: (targetEngine?: EngineId) => void;

  /* ── Context-Window Ring Telemetry & Budget Popover ── */
  contextUsage?: ThreadContextUsage | null;
  hideEmptyContextRing?: boolean;
  stream?: readonly StreamItem[];
  onCompactContext?: () => void | Promise<void>;
  compacting?: boolean;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;

  /* ── Sub-Composer Context Meta Footer ── */
  hostNodeName?: string;
  repoName?: string;
  worktreeLabel?: string;
  branchName?: string;
  engineConnected?: boolean;
  /** Live auth/readiness probe result from `probe_engine_health` */
  engineHealth?: EngineHealthProbeResult | null;
  onOpenMesh?: () => void;
  onOpenWorktreeInfo?: () => void;
  onOpenGitPopover?: () => void;

  /* ── Optional Controlled Popover Overrides ── */
  agentMenuOpen?: boolean;
  onAgentMenuOpenChange?: (open: boolean) => void;
  mentionMenuOpen?: boolean;
  onMentionMenuOpenChange?: (open: boolean) => void;

  /* ── Docked Trays & Quiescence Banner ── */
  quiescence?: ComposerQuiescenceState | null;
  onOpenSubThreads?: () => void;
  acpError?: string | null;
  isTimeoutError?: boolean;
  onDismissAcpError?: () => void;
  pendingPermission?: AcpPermissionRequestEvent | null;
  onRespondPermission?: (
    ev: AcpPermissionRequestEvent,
    optionId: string,
    label: string,
  ) => void | Promise<void>;
  onAlwaysAllowPermission?: (ev: AcpPermissionRequestEvent) => void | Promise<void>;
  pendingDecision?: ComposerDecisionTray | null;
  onResolveDecision?: (
    decisionId: string,
    optionId: string,
    label: string,
  ) => void | Promise<void>;
  pendingProposal?: ComposerProposalTray | null;
  pendingQuestionSets?: StructuredQuestionSet[];
  submittingQuestionSetId?: string | null;
  onSubmitQuestionAnswers?: (
    questionSetId: string,
    answers: StructuredQuestionAnswer[],
  ) => Promise<void> | void;
  onOpenFile?: (localPath: string) => void;
  onOpenUrl?: (url: string) => void;
  isGlobalSpace?: boolean;
  defaultRepoForProposal?: { id: string; name: string } | null;
  onGraduateProposal?: (
    proposalId: string,
    suggestedSlug: string,
    target: 'current' | 'existing-repo' | 'new-repo',
    repoId: string | undefined,
    summary: string,
  ) => void | Promise<void>;
  extraTrays?: React.ReactNode;
  /** Hide the bottom parallel-subtask quiescence bar when RightStage already shows `子任务`. */
  hideQuiescenceTray?: boolean;
}

interface PermissionModeSpec {
  id: PermissionMode;
  label: string;
  shortLabel: string;
  desc: string;
}

const PERMISSION_MODES: PermissionModeSpec[] = [
  {
    id: 'supervised',
    label: '每次询问',
    shortLabel: '每次询问',
    desc: '写入文件或执行命令前请求确认',
  },
  {
    id: 'auto_edits',
    label: '仅高危询问',
    shortLabel: '仅高危询问',
    desc: '自动应用代码修改，高危操作前确认',
  },
  {
    id: 'full_access',
    label: '完全访问',
    shortLabel: '完全访问',
    desc: '自动批准工具与命令（仅限信任环境）',
  },
];

const RING_RADIUS = 6.2;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;
const EMPTY_ATTACHMENTS: PromptAttachment[] = [];
const STOP_LANDED_CLICK_GUARD_MS = 500;
const CONTEXT_STRIP_COMPACT_ENTER_PX = 476;
const CONTEXT_STRIP_COMPACT_EXIT_PX = 508; // 492 ± 16px hysteresis window

function PermissionShieldIcon({ mode, size = 15 }: { mode: PermissionMode; size?: number }) {
  if (mode === 'full_access') {
    return <ShieldAlert size={size} strokeWidth={1.75} />;
  }
  if (mode === 'auto_edits') {
    return <ShieldHalf size={size} strokeWidth={1.75} />;
  }
  return <ShieldCheck size={size} strokeWidth={1.75} />;
}

interface ContextRingMeterProps {
  usage?: ThreadContextUsage | null;
  hideWhenEmpty?: boolean;
  open?: boolean;
  compacting?: boolean;
  onToggle?: () => void;
  onCompact?: () => void | Promise<void>;
  children?: React.ReactNode;
}

/**
 * Wave 3B Threshold-Driven Context Meter:
 * - `< 60%` (or no usage): completely hidden for restrained canvas noise reduction
 * - `60% - 84%`: compact ring + tabular percentage (`68%`), clicks open budget popover
 * - `>= 85%`: amber one-click `压缩上下文` button directly triggering compaction
 */
function ContextRingMeter({
  usage,
  open = false,
  compacting = false,
  onToggle,
  onCompact,
  children,
}: ContextRingMeterProps) {
  const hasUsage = Boolean(usage && usage.size > 0);
  if (!hasUsage) return null;

  const used = Math.max(0, usage!.used);
  const size = Math.max(1, usage!.size);
  const ratio = Math.min(1, Math.max(0, used / size));
  const pct = ratio * 100;
  const roundedPct = Math.round(pct);

  // Wave 3B: hide completely below 60% unless user already opened the budget popover
  if (pct < 60 && !open) return null;

  const pctText = `${roundedPct}%`;
  const dashOffset =
    ratio <= 0
      ? RING_CIRCUMFERENCE
      : RING_CIRCUMFERENCE * (1 - Math.max(ratio, 0.06));
  const isCritical = pct >= 85;
  const toneClass = pct >= 90 ? 'tone-danger' : pct >= 75 ? 'tone-warn' : '';

  const compactSummary = `${formatCompactTokens(used)} / ${formatCompactTokens(size)} · ${pctText}`;
  const detailSummary = `${used.toLocaleString()} / ${size.toLocaleString()} tokens`;

  return (
    <div className="orca-ctx-ring-wrap">
      {isCritical && onCompact ? (
        <button
          type="button"
          className="orca-ctx-compact-btn"
          disabled={compacting}
          aria-label={`上下文已达 ${pctText}，点击一键压缩上下文`}
          title={`上下文窗口已占 ${pctText}（${compactSummary}）· 点击立即压缩上下文`}
          onClick={() => void onCompact()}
        >
          {compacting ? (
            <LoaderCircle size={12} strokeWidth={1.75} className="run-icon" aria-hidden="true" />
          ) : (
            <Shrink size={12} strokeWidth={1.75} aria-hidden="true" />
          )}
          <span>{compacting ? '压缩中…' : '压缩上下文'}</span>
          <span className="orca-ctx-pct mono">{pctText}</span>
        </button>
      ) : (
        <button
          type="button"
          className={`orca-ctx-ring-btn has-pct ${open ? 'open' : ''}`}
          aria-label={`上下文窗口：${compactSummary}`}
          aria-expanded={open}
          aria-haspopup="dialog"
          title={`上下文窗口：${compactSummary} · 点击展开详情`}
          onClick={onToggle}
        >
          <svg
            className="orca-ctx-ring-svg"
            viewBox="0 0 16 16"
            aria-hidden="true"
          >
            <circle
              className="orca-ctx-ring-track"
              cx="8"
              cy="8"
              r={RING_RADIUS}
            />
            {used > 0 && (
              <circle
                className={`orca-ctx-ring-arc ${toneClass}`}
                cx="8"
                cy="8"
                r={RING_RADIUS}
                strokeDasharray={RING_CIRCUMFERENCE}
                strokeDashoffset={dashOffset}
              />
            )}
          </svg>
          <span className="orca-ctx-pct mono">{pctText}</span>
        </button>
      )}
      {!open && (
        <div className="orca-ctx-tooltip" role="tooltip">
          <span className="orca-ctx-tooltip-main">{compactSummary}</span>
          <span className="orca-ctx-tooltip-sub">{detailSummary}</span>
        </div>
      )}
      {children}
    </div>
  );
}

const ComposerInner = forwardRef<ComposerHandle, ComposerProps>(function ComposerInner(
  {
    draft: controlledDraft,
    draftKey = null,
    initialDraft = '',
    onDraftChange,
    onDraftEmptyChange,
    onSend,
    onCancel,
    composerRef,
    onPaste,
    placeholder,
    modKey = '⌘',
    disabled = false,
    isBusy = false,
    isDraggingFiles = false,
    steeringCapability = 'queue_only',
    queueFollowUpsWhileBusy = true,
    hasQueuedHeadEligible = false,
    onTriggerHeadQueuedNow,
    onModifierPreviewChange,
    attachments = EMPTY_ATTACHMENTS,
    repoPath,
    onRemoveAttachment,
    onPreviewImage,
    onPickLocalFiles,
    onPickLocalImages,
    onAddManualPath,
    onStageImageFiles,
    activeMention = null,
    onSelectMention,
    globalAgents = [],
    bots = [],
    workers = [],
    swarmInstalled = false,
    onManageAgents,
    onOpenDelegateModal,
    onOpenHandoffModal,
    acpCommands = [],
    localSkills = [],
    workspaceFiles = [],
    searchFileNodes,
    openRightStagePaths,
    recentLruPaths,
    diffFiles = [],
    diffSummary,
    recentCommits = [],
    terminals = [],
    todos = [],
    symbolResults,
    activeStandaloneBotId = null,
    activeStandaloneBotHandle = null,
    repoFirewall = false,
    localNodeId = null,
    onSearchFilesQuery,
    onSearchSymbols,
    onRequestCommits,
    onRequestTerminals,
    onTouchFileLru,
    onOpenTodo,
    onSlashCommand,
    onExecuteSlashNow,
    editingQueuedCard = null,
    onStartEditLatestQueued,
    onSaveEditingQueued,
    onCancelEditingQueued,
    sessionMode = 'default',
    onTogglePlanMode,
    pendingAutoCompact = null,
    onCancelPendingAutoCompact,
    modelPickerInitialSearch = '',
    onModelPickerInitialSearchConsumed,
    planEntries = [],
    onDismissPlan,
    permissionMode,
    onChangePermissionMode,
    engine,
    engines,
    customAgents = [],
    activeCustomAgent = null,
    configOptions = [],
    effortByModel,
    loadingEngineConfig = false,
    pendingForNextTurn = false,
    onSelectEngine,
    onSelectCustomAgent,
    onSelectConfig,
    onRefreshConfig,
    onOpenSettings,
    contextUsage = null,
    hideEmptyContextRing = false,
    stream,
    onCompactContext,
    compacting = false,
    onNotify,
    hostNodeName,
    repoName,
    worktreeLabel,
    branchName,
    engineConnected,
    engineHealth = null,
    onOpenMesh,
    onOpenWorktreeInfo,
    onOpenGitPopover,
    agentMenuOpen: controlledAgentOpen,
    onAgentMenuOpenChange,
    mentionMenuOpen: controlledMentionOpen,
    onMentionMenuOpenChange,
    quiescence,
    onOpenSubThreads,
    acpError,
    isTimeoutError = false,
    onDismissAcpError,
    pendingPermission,
    onRespondPermission,
    onAlwaysAllowPermission,
    pendingDecision,
    onResolveDecision,
    pendingProposal,
    pendingQuestionSets = [],
    submittingQuestionSetId = null,
    onSubmitQuestionAnswers,
    onOpenFile,
    onOpenUrl,
    isGlobalSpace = false,
    defaultRepoForProposal,
    onGraduateProposal,
    extraTrays,
    hideQuiescenceTray = false,
  },
  ref,
) {
  const editorInputRef = useRef<AtomicComposerInputHandle | null>(null);
  const anchorRef = useRef<HTMLDivElement | null>(null);
  const contextFooterRef = useRef<HTMLDivElement | null>(null);
  const browserImageInputRef = useRef<HTMLInputElement | null>(null);
  const manualPathInputRef = useRef<HTMLInputElement | null>(null);
  const stopLandedAtRef = useRef<number>(0);
  const pendingStopGuardRef = useRef<boolean>(false);
  const prevBusyRef = useRef<boolean>(isBusy);
  const [contextStripCompact, setContextStripCompact] = useState(false);
  const [modKeyHeld, setModKeyHeld] = useState(false);

  const isControlledDraft = controlledDraft !== undefined;
  const effectiveDraftKey = !isControlledDraft && draftKey ? draftKey : null;
  const draftKeyRef = useRef<string | null>(effectiveDraftKey);
  draftKeyRef.current = effectiveDraftKey;

  const [hasStash, setHasStash] = useState<boolean>(() =>
    effectiveDraftKey ? Boolean(getStashedComposerDraft(effectiveDraftKey)) : false,
  );

  const [uncontrolledDraft, setUncontrolledDraft] = useState<string>(() =>
    effectiveDraftKey ? getComposerDraftText(effectiveDraftKey) || initialDraft : initialDraft,
  );
  const draft = isControlledDraft ? controlledDraft : uncontrolledDraft;
  const draftRef = useRef<string>(draft);
  draftRef.current = draft;

  const prevEmptyRef = useRef<boolean>(draft.trim().length === 0);
  const onDraftEmptyChangeRef = useRef(onDraftEmptyChange);
  onDraftEmptyChangeRef.current = onDraftEmptyChange;

  const updateDraft = useCallback(
    (nextValue: string | ((prev: string) => string)) => {
      const resolved =
        typeof nextValue === 'function' ? nextValue(draftRef.current) : nextValue;
      draftRef.current = resolved;
      if (!isControlledDraft) {
        setUncontrolledDraft(resolved);
        if (draftKeyRef.current) {
          setComposerDraftText(draftKeyRef.current, resolved);
        }
      }
      onDraftChange?.(resolved);
      const nextEmpty = resolved.trim().length === 0;
      if (nextEmpty !== prevEmptyRef.current) {
        prevEmptyRef.current = nextEmpty;
        onDraftEmptyChangeRef.current?.(nextEmpty);
      }
    },
    [isControlledDraft, onDraftChange],
  );

  useEffect(() => {
    const nextEmpty = draft.trim().length === 0;
    if (nextEmpty !== prevEmptyRef.current) {
      prevEmptyRef.current = nextEmpty;
      onDraftEmptyChangeRef.current?.(nextEmpty);
    }
  }, [draft]);

  const composerIme = useImeGuard();
  const manualPathIme = useImeGuard();

  const [plusMenuOpen, setPlusMenuOpen] = useState(false);
  const [permMenuOpen, setPermMenuOpen] = useState(false);
  const [budgetOpen, setBudgetOpen] = useState(false);
  const [uncontrolledAgentOpen, setUncontrolledAgentOpen] = useState(false);
  const [uncontrolledMentionOpen, setUncontrolledMentionOpen] = useState(false);
  const [forcedMentionMode, setForcedMentionMode] = useState<'@' | '/' | null>(null);
  const [caretPos, setCaretPos] = useState<number>(draft.length);
  const selectionRef = useRef<{ start: number; end: number }>({
    start: draft.length,
    end: draft.length,
  });
  const compEndRafRef = useRef<number | null>(null);
  const pendingImageOpsRef = useRef<PendingImagePlaceholderOp[]>([]);
  const [localPermMode, setLocalPermMode] = useState<PermissionMode>(permissionMode ?? 'supervised');
  const [manualPathDraft, setManualPathDraft] = useState('');
  const [minimizedQuestionSetId, setMinimizedQuestionSetId] = useState<string | null>(null);
  // Defense-in-depth (AC-3): never mount `todo_sidebar` decisions in the bottom Composer dock.
  const dockPendingQuestionSets = useMemo(
    () =>
      pendingQuestionSets.filter(
        (q) => q.status === 'pending' && q.surface !== 'todo_sidebar' && !q.todoId,
      ),
    [pendingQuestionSets],
  );
  const activePendingQuestionSet = dockPendingQuestionSets[0] ?? null;
  const activePendingQuestionSetRef = useRef<StructuredQuestionSet | null>(activePendingQuestionSet);
  activePendingQuestionSetRef.current = activePendingQuestionSet;
  const showQuestionDock = Boolean(
    activePendingQuestionSet &&
      onSubmitQuestionAnswers &&
      minimizedQuestionSetId !== activePendingQuestionSet.id,
  );
  useEffect(() => {
    if (!composerRef) return;
    composerRef.current = editorInputRef.current?.getElement() ?? null;
    return () => {
      composerRef.current = null;
    };
  }, [composerRef, showQuestionDock]);
  const [pastedSnippets, setPastedSnippets] = useState<PastedSnippetItem[]>(() =>
    effectiveDraftKey ? getComposerDraftSnippets(effectiveDraftKey) : [],
  );
  const pastedSnippetsRef = useRef<PastedSnippetItem[]>(pastedSnippets);
  pastedSnippetsRef.current = pastedSnippets;
  const snippetSeqRef = useRef<number>(
    pastedSnippets.reduce((max, item) => Math.max(max, item.index), 0),
  );

  const updatePastedSnippets = useCallback(
    (updater: PastedSnippetItem[] | ((prev: PastedSnippetItem[]) => PastedSnippetItem[])) => {
      const next =
        typeof updater === 'function' ? updater(pastedSnippetsRef.current) : updater;
      pastedSnippetsRef.current = next;
      if (next.length === 0) {
        snippetSeqRef.current = 0;
      }
      setPastedSnippets(next);
      if (draftKeyRef.current) {
        setComposerDraftSnippets(draftKeyRef.current, next);
      }
    },
    [],
  );

  const cancelComposerRafs = useCallback(() => {
    if (compEndRafRef.current !== null) {
      window.cancelAnimationFrame(compEndRafRef.current);
      compEndRafRef.current = null;
    }
  }, []);

  // Synchronously restore per-thread draft & snippets when switching threads (before paint)
  const prevDraftKeyRef = useRef<string | null>(effectiveDraftKey);
  useLayoutEffect(() => {
    const prevKey = prevDraftKeyRef.current;
    if (prevKey === effectiveDraftKey) return;
    prevDraftKeyRef.current = effectiveDraftKey;

    cancelComposerRafs();
    composerIme.reset();
    if (pendingImageOpsRef.current.length > 0) {
      const orphanedOps = pendingImageOpsRef.current.splice(0, pendingImageOpsRef.current.length);
      if (prevKey && !isControlledDraft) {
        const prevText = getComposerDraftText(prevKey);
        const { nextText, changed } = applyImagePlaceholderOps(
          prevText,
          selectionRef.current.start,
          selectionRef.current.end,
          orphanedOps,
        );
        if (changed) {
          setComposerDraftText(prevKey, nextText);
        }
      }
    }

    if (isControlledDraft) return;
    const restoredText = effectiveDraftKey ? getComposerDraftText(effectiveDraftKey) : '';
    const restoredSnippets = effectiveDraftKey ? getComposerDraftSnippets(effectiveDraftKey) : [];
    draftRef.current = restoredText;
    setUncontrolledDraft(restoredText);
    selectionRef.current = { start: restoredText.length, end: restoredText.length };
    setCaretPos(restoredText.length);
    editorInputRef.current?.resetSession(restoredText, {
      start: restoredText.length,
      end: restoredText.length,
    });
    pastedSnippetsRef.current = restoredSnippets;
    setPastedSnippets(restoredSnippets);
    snippetSeqRef.current = restoredSnippets.reduce((max, item) => Math.max(max, item.index), 0);
    setForcedMentionMode(null);
    setHasStash(effectiveDraftKey ? Boolean(getStashedComposerDraft(effectiveDraftKey)) : false);
  }, [cancelComposerRafs, composerIme, effectiveDraftKey, isControlledDraft]);

  useEffect(() => {
    return () => {
      cancelComposerRafs();
      if (pendingImageOpsRef.current.length > 0 && draftKeyRef.current) {
        const remainingOps = pendingImageOpsRef.current.splice(
          0,
          pendingImageOpsRef.current.length,
        );
        const curText = getComposerDraftText(draftKeyRef.current);
        const { nextText, changed } = applyImagePlaceholderOps(
          curText,
          selectionRef.current.start,
          selectionRef.current.end,
          remainingOps,
        );
        if (changed) {
          setComposerDraftText(draftKeyRef.current, nextText);
        }
      }
      flushComposerDrafts();
    };
  }, [cancelComposerRafs]);

  const readCurrentSelection = useCallback((): { start: number; end: number } => {
    if (editorInputRef.current) {
      const sel = editorInputRef.current.getSelection();
      selectionRef.current = sel;
      return sel;
    }
    const len = draftRef.current.length;
    const start = Math.max(0, Math.min(len, selectionRef.current.start));
    const end = Math.max(start, Math.min(len, selectionRef.current.end));
    return { start, end };
  }, []);

  const applyEditorDraft = useCallback(
    (
      nextText: string,
      nextCaret: number,
      opts?: { recordHistory?: boolean; skipFocus?: boolean },
    ) => {
      if (editorInputRef.current) {
        editorInputRef.current.setValue(
          nextText,
          { start: nextCaret, end: nextCaret },
          {
            recordHistory: opts?.recordHistory ?? true,
            skipFocus: opts?.skipFocus,
          },
        );
      } else {
        updateDraft(nextText);
        selectionRef.current = { start: nextCaret, end: nextCaret };
        setCaretPos(nextCaret);
      }
    },
    [updateDraft],
  );

  const applyInsertImagePlaceholdersNow = useCallback(
    (indices: readonly number[]) => {
      if (indices.length === 0) return;
      if (activePendingQuestionSetRef.current) {
        setMinimizedQuestionSetId(activePendingQuestionSetRef.current.id);
      }
      if (editorInputRef.current) {
        editorInputRef.current.insertImageChips(indices);
        return;
      }
      const { start, end } = readCurrentSelection();
      const { nextText, nextCaret } = insertImagePlaceholdersAtSelection(
        draftRef.current,
        start,
        end,
        indices,
      );
      if (nextText !== draftRef.current) {
        updateDraft(nextText);
      }
      selectionRef.current = { start: nextCaret, end: nextCaret };
      setCaretPos(nextCaret);
    },
    [readCurrentSelection, updateDraft],
  );

  const applyRemoveImagePlaceholderNow = useCallback(
    (imageIndex: number) => {
      if (editorInputRef.current) {
        editorInputRef.current.removeImageChip(imageIndex);
        return;
      }
      const { start } = readCurrentSelection();
      const { nextText, nextCaret, removedCount } = removeImagePlaceholderFromText(
        draftRef.current,
        imageIndex,
        start,
      );
      if (removedCount === 0) return;
      updateDraft(nextText);
      selectionRef.current = { start: nextCaret, end: nextCaret };
      setCaretPos(nextCaret);
    },
    [readCurrentSelection, updateDraft],
  );

  const flushPendingImageOps = useCallback(
    (opts?: { force?: boolean; skipFocus?: boolean }) => {
      const force = opts?.force ?? false;
      if ((!force && composerIme.isComposingNow()) || pendingImageOpsRef.current.length === 0) {
        return;
      }
      const ops = pendingImageOpsRef.current.splice(0, pendingImageOpsRef.current.length);
      if (
        activePendingQuestionSetRef.current &&
        ops.some((op) => op.kind === 'insert')
      ) {
        setMinimizedQuestionSetId(activePendingQuestionSetRef.current.id);
      }
      if (editorInputRef.current) {
        editorInputRef.current.applyQueuedImageOps(ops, { skipFocus: opts?.skipFocus });
        return;
      }
      const { start, end } = readCurrentSelection();
      const { nextText, nextCaret, changed } = applyImagePlaceholderOps(
        draftRef.current,
        start,
        end,
        ops,
      );
      if (changed) {
        updateDraft(nextText);
        selectionRef.current = { start: nextCaret, end: nextCaret };
        setCaretPos(nextCaret);
      }
    },
    [composerIme, readCurrentSelection, updateDraft],
  );

  const handleInsertImagePlaceholders = useCallback(
    (indices: readonly number[]) => {
      if (indices.length === 0) return;
      if (composerIme.isComposingNow() || compEndRafRef.current !== null) {
        pendingImageOpsRef.current.push({ kind: 'insert', indices: [...indices] });
        return;
      }
      if (pendingImageOpsRef.current.length > 0) {
        pendingImageOpsRef.current.push({ kind: 'insert', indices: [...indices] });
        flushPendingImageOps();
        return;
      }
      applyInsertImagePlaceholdersNow(indices);
    },
    [applyInsertImagePlaceholdersNow, composerIme, flushPendingImageOps],
  );

  const handleInsertSingleImageRef = useCallback(
    (imageIndex: number) => {
      handleInsertImagePlaceholders([imageIndex]);
    },
    [handleInsertImagePlaceholders],
  );

  const handleRemoveAttachmentStable = useCallback(
    (attId: string) => {
      onRemoveAttachment?.(attId);
    },
    [onRemoveAttachment],
  );

  const handleRemoveImagePlaceholder = useCallback(
    (imageIndex: number) => {
      if (composerIme.isComposingNow() || compEndRafRef.current !== null) {
        pendingImageOpsRef.current.push({ kind: 'remove', imageIndex });
        return;
      }
      if (pendingImageOpsRef.current.length > 0) {
        pendingImageOpsRef.current.push({ kind: 'remove', imageIndex });
        flushPendingImageOps();
        return;
      }
      applyRemoveImagePlaceholderNow(imageIndex);
    },
    [applyRemoveImagePlaceholderNow, composerIme, flushPendingImageOps],
  );

  useImperativeHandle(
    ref,
    () => ({
      getDraft: () => editorInputRef.current?.getValue() ?? draftRef.current,
      setDraft: (value: string) => {
        if (activePendingQuestionSetRef.current) {
          setMinimizedQuestionSetId(activePendingQuestionSetRef.current.id);
        }
        applyEditorDraft(value, value.length, { recordHistory: true, skipFocus: true });
      },
      appendText: (value: string, separator?: string) => {
        if (activePendingQuestionSetRef.current) {
          setMinimizedQuestionSetId(activePendingQuestionSetRef.current.id);
        }
        const prev = editorInputRef.current?.getValue() ?? draftRef.current;
        const sep =
          separator !== undefined
            ? prev.length > 0 && !prev.endsWith(separator)
              ? separator
              : ''
            : prev.length > 0 && !/[\s\n]$/.test(prev)
            ? ' '
            : '';
        const next = `${prev}${sep}${value}`;
        applyEditorDraft(next, next.length, { recordHistory: true, skipFocus: true });
      },
      insertImagePlaceholders: (indices: readonly number[]) => {
        handleInsertImagePlaceholders(indices);
      },
      removeImagePlaceholder: (imageIndex: number) => {
        handleRemoveImagePlaceholder(imageIndex);
      },
      focus: () => {
        editorInputRef.current?.focus();
      },
      select: () => {
        editorInputRef.current?.selectAll();
      },
      clear: () => {
        cancelComposerRafs();
        composerIme.reset();
        pendingImageOpsRef.current = [];
        updateDraft('');
        selectionRef.current = { start: 0, end: 0 };
        setCaretPos(0);
        editorInputRef.current?.resetSession('', { start: 0, end: 0 });
        updatePastedSnippets([]);
      },
    }),
    [
      applyEditorDraft,
      cancelComposerRafs,
      composerIme,
      handleInsertImagePlaceholders,
      handleRemoveImagePlaceholder,
      updateDraft,
      updatePastedSnippets,
    ],
  );

  useEffect(() => {
    if (permissionMode) {
      setLocalPermMode(permissionMode);
    }
  }, [permissionMode]);

  const effectivePermissionMode = permissionMode ?? localPermMode;
  const activePermSpec =
    PERMISSION_MODES.find((m) => m.id === effectivePermissionMode) ?? PERMISSION_MODES[0];

  const agentMenuOpen = controlledAgentOpen ?? uncontrolledAgentOpen;
  const setAgentMenuOpen = useCallback(
    (next: boolean) => {
      if (onAgentMenuOpenChange) {
        onAgentMenuOpenChange(next);
      } else {
        setUncontrolledAgentOpen(next);
      }
    },
    [onAgentMenuOpenChange],
  );

  const mentionMenuOpen = controlledMentionOpen ?? uncontrolledMentionOpen;
  const setMentionMenuOpen = useCallback(
    (next: boolean) => {
      if (onMentionMenuOpenChange) {
        onMentionMenuOpenChange(next);
      } else {
        setUncontrolledMentionOpen(next);
      }
      setForcedMentionMode(next ? '@' : null);
    },
    [onMentionMenuOpenChange],
  );

  useEffect(() => {
    if (controlledMentionOpen === true) {
      setForcedMentionMode((prev) => prev ?? '@');
    } else if (controlledMentionOpen === false) {
      setForcedMentionMode(null);
    }
  }, [controlledMentionOpen]);

  const closeComposerMenus = useCallback(() => {
    setPlusMenuOpen(false);
    setPermMenuOpen(false);
    setBudgetOpen(false);
    setMentionMenuOpen(false);
    setAgentMenuOpen(false);
  }, [setAgentMenuOpen, setMentionMenuOpen]);

  // Wave 3B: Record stop-landed timestamp ONLY when busy -> idle follows an explicit Stop click
  useEffect(() => {
    if (prevBusyRef.current && !isBusy && pendingStopGuardRef.current) {
      stopLandedAtRef.current = Date.now();
      pendingStopGuardRef.current = false;
    }
    prevBusyRef.current = isBusy;
  }, [isBusy]);

  // Wave 3B: ResizeObserver with ±16px hysteresis on transparent ContextStrip below Composer
  useEffect(() => {
    const el = contextFooterRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return undefined;
    const ro = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? el.clientWidth;
      setContextStripCompact((prev) => {
        if (!prev && width < CONTEXT_STRIP_COMPACT_ENTER_PX) return true;
        if (prev && width >= CONTEXT_STRIP_COMPACT_EXIT_PX) return false;
        return prev;
      });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const routedTargets = useMemo(
    () => extractRoutedTargets(draft, { bots, globalAgents, workers }),
    [draft, bots, globalAgents, workers],
  );

  // Known Bot + Worker handles & rich chip metadata for AtomicComposerInput mention chips
  const { knownBotHandles, mentionMetaByToken } = useMemo(() => {
    const handles = new Set<string>();
    const meta = new Map<string, MentionChipMeta>();
    const cleanedBots = filterMentionableBots(bots, {
      activeStandaloneBotId,
      activeStandaloneBotHandle,
      repoFirewall,
      localNodeId,
    });
    for (const entry of cleanedBots) {
      const key = entry.handle.replace(/^@+/, '').toLowerCase();
      handles.add(key);
      meta.set(key, {
        label: entry.handle,
        tooltip: entry.blockedByFirewall
          ? `${entry.bot.name} · ${entry.blockedReason}`
          : entry.bot.hostNodeName
          ? `${entry.bot.name} · ${entry.bot.hostNodeName}`
          : entry.bot.name,
        seed: entry.bot.id || entry.handle,
        isSupervisor: Boolean(entry.bot.isSupervisor),
      });
    }
    for (const w of workers) {
      const slug = w.slug.replace(/^@+/, '').toLowerCase();
      if (!slug) continue;
      handles.add(slug);
      if (!meta.has(slug)) {
        meta.set(slug, {
          label: `@${w.slug.replace(/^@+/, '')}`,
          tooltip: w.group ? `${w.group} · Swarm 成员` : `Swarm 成员`,
          seed: w.id || slug,
        });
      }
    }
    // Diff / Todo / Terminal rich tooltips
    const totalAdd = diffFiles.reduce((s, f) => s + (f.add || 0), 0);
    const totalDel = diffFiles.reduce((s, f) => s + (f.del || 0), 0);
    if (diffFiles.length > 0) {
      meta.set('@diff', {
        label: `未提交变更 (+${totalAdd} -${totalDel})`,
        tooltip: `当前工作区 ${diffFiles.length} 个未提交变更文件 (+${totalAdd} -${totalDel})`,
        tokenEstimate: `预计注入 ~${Math.max(1, Math.ceil(Math.min(32 * 1024, (totalAdd + totalDel) * 68) / 3.8))} tok`,
      });
    }
    for (const df of diffFiles) {
      meta.set(`@diff:${df.path}`, {
        label: `${df.short || df.path} (+${df.add} -${df.del})`,
        tooltip: `${df.path} (+${df.add} -${df.del})`,
      });
    }
    for (const todo of todos) {
      const shortTitle = todo.title.length > 18 ? `${todo.title.slice(0, 18)}…` : todo.title;
      const todoMeta: MentionChipMeta = {
        label: `#${todo.seq} ${shortTitle}`,
        tooltip: `事项 #${todo.seq}：${todo.title}`,
      };
      meta.set(`@todo:${todo.seq}`, todoMeta);
      meta.set(`@#${todo.seq}`, todoMeta);
    }
    for (const term of terminals) {
      meta.set(`@terminal:${term.id}`, {
        label: term.label || `Shell ${term.id}`,
        tooltip: term.preview?.trim() || term.cwd || `终端 ${term.id}`,
        tokenEstimate: term.byteSize
          ? `预计注入 ~${Math.ceil(Math.min(16 * 1024, term.byteSize) / 3.8)} tok`
          : undefined,
      });
    }
    return { knownBotHandles: handles, mentionMetaByToken: meta };
  }, [
    bots,
    workers,
    activeStandaloneBotId,
    activeStandaloneBotHandle,
    repoFirewall,
    localNodeId,
    diffFiles,
    todos,
    terminals,
  ]);

  const remainingContextTokens = useMemo(() => {
    if (!contextUsage || contextUsage.size <= 0) return null;
    return Math.max(0, contextUsage.size - contextUsage.used);
  }, [contextUsage]);

  const tokenEstimate = useMemo(
    () =>
      estimateContextMentionTokens({
        draft,
        diffFiles,
        terminals,
        todos,
        pastedSnippets,
        remainingContextTokens,
      }),
    [draft, diffFiles, terminals, todos, pastedSnippets, remainingContextTokens],
  );

  const handleToggleDraftStash = useCallback(() => {
    const key = draftKeyRef.current ?? 'default';
    const currentText = editorInputRef.current?.getValue() ?? draftRef.current;
    const currentSnippets = pastedSnippetsRef.current;
    const existing = getStashedComposerDraft(key);
    const hasCurrent = currentText.trim().length > 0 || currentSnippets.length > 0;

    if (!hasCurrent && !existing) {
      onNotify?.('当前输入框与暂存槽均为空', 'amber');
      return;
    }

    if (hasCurrent && !existing) {
      setStashedComposerDraft(key, {
        text: currentText,
        snippets: currentSnippets,
        stashedAt: Date.now(),
      });
      setHasStash(true);
      updatePastedSnippets([]);
      applyEditorDraft('', 0, { recordHistory: true });
      onNotify?.(`已暂存当前草稿（按 ${modKey}⇧S 随时恢复）`, 'emerald');
      return;
    }

    if (!hasCurrent && existing) {
      setStashedComposerDraft(key, null);
      setHasStash(false);
      updatePastedSnippets(existing.snippets);
      applyEditorDraft(existing.text, existing.text.length, { recordHistory: true });
      onNotify?.('已恢复暂存草稿', 'emerald');
      return;
    }

    // Both non-empty: swap seamlessly
    if (existing) {
      setStashedComposerDraft(key, {
        text: currentText,
        snippets: currentSnippets,
        stashedAt: Date.now(),
      });
      setHasStash(true);
      updatePastedSnippets(existing.snippets);
      applyEditorDraft(existing.text, existing.text.length, { recordHistory: true });
      onNotify?.('已与暂存草稿互换', 'emerald');
    }
  }, [applyEditorDraft, modKey, onNotify, updatePastedSnippets]);

  const handleRemoveRoutedTarget = useCallback(
    (handle: string) => {
      const next = removeMentionFromDraft(draftRef.current, handle);
      applyEditorDraft(next, Math.min(caretPos, next.length));
      if (activeMention && activeMention.toLowerCase() === handle.toLowerCase()) {
        onSelectMention?.(null);
      }
    },
    [activeMention, applyEditorDraft, caretPos, onSelectMention],
  );

  const handlePickMentionItem = useCallback(
    (item: ComposerMentionItem, trigger: ComposerTriggerMatch | null) => {
      if (item.disabled) return;
      const token =
        item.category === 'bot'
          ? item.token.startsWith('@')
            ? item.token
            : `@${item.token}`
          : item.token;

      if (item.category === 'file' && item.value) {
        onTouchFileLru?.(item.value);
      }

      if (trigger) {
        const { nextDraft, nextCaret } = applyComposerMentionSelection(draftRef.current, trigger, token, {
          appendSpace: true,
        });
        applyEditorDraft(nextDraft, nextCaret);
      } else {
        // Insert at current caret position (supporting mid-sentence insertion via `+` menu too)
        const current = draftRef.current;
        const pos = Math.max(0, Math.min(current.length, caretPos));
        const needsLeadingSpace = pos > 0 && /[a-zA-Z0-9._+-]/.test(current[pos - 1]);
        const insertion = needsLeadingSpace ? ` ${token}` : token;
        const { nextDraft, nextCaret } = applyComposerMentionSelection(
          current,
          { mode: '@', start: pos, end: pos, query: '' },
          insertion,
          { appendSpace: true },
        );
        applyEditorDraft(nextDraft, nextCaret);
      }
      setMentionMenuOpen(false);
    },
    [applyEditorDraft, caretPos, onTouchFileLru, setMentionMenuOpen],
  );

  const handleDrillDownFolder = useCallback(
    (folderPath: string, trigger: ComposerTriggerMatch | null) => {
      const cleanDir = folderPath.replace(/\\/g, '/').replace(/^\/+/, '').replace(/\/+$/, '');
      if (!cleanDir) return;
      const replacement = `@${cleanDir}/`;
      const { nextDraft, nextCaret } = applyComposerMentionSelection(
        draftRef.current,
        trigger,
        replacement,
        { appendSpace: false },
      );
      applyEditorDraft(nextDraft, nextCaret, { recordHistory: false });
    },
    [applyEditorDraft],
  );

  const handleResetMentionPrefix = useCallback(
    (trigger: ComposerTriggerMatch | null) => {
      if (!trigger) return;
      const { nextDraft, nextCaret } = applyComposerMentionSelection(
        draftRef.current,
        trigger,
        '@',
        { appendSpace: false },
      );
      applyEditorDraft(nextDraft, nextCaret, { recordHistory: false });
    },
    [applyEditorDraft],
  );

  const handlePickSlashItem = useCallback(
    (
      item: ComposerSlashItem,
      trigger: ComposerTriggerMatch | null,
      viaKey: 'Enter' | 'Tab' | 'Click' = 'Enter',
    ) => {
      const clearTrigger = () => {
        if (trigger) {
          const { nextDraft, nextCaret } = applyComposerMentionSelection(draftRef.current, trigger, '', {
            appendSpace: false,
          });
          applyEditorDraft(nextDraft, nextCaret, { skipFocus: true });
        }
      };

      if (onSlashCommand?.(item) === true) {
        clearTrigger();
        setMentionMenuOpen(false);
        return;
      }

      const behavior = resolveSlashSelectionBehavior(item, viaKey);
      if (behavior === 'execute_now') {
        // Zero-arg or optional-arg on Enter/Click: execute immediately without requiring a 2nd Enter!
        clearTrigger();
        setMentionMenuOpen(false);
        const cmdText = `/${item.name}`;
        if (onExecuteSlashNow) {
          void onExecuteSlashNow(cmdText);
        } else {
          void onSend(cmdText, { fromComposer: true });
        }
        return;
      }

      // `Tab` (or required-arg command): insert `/<name> ` and stay in Composer for argument entry / secondary arg completion
      const insertion = item.insertText ?? `/${item.name}`;
      const { nextDraft, nextCaret } = applyComposerMentionSelection(draftRef.current, trigger, insertion, {
        appendSpace: true,
      });
      setMentionMenuOpen(false);
      applyEditorDraft(nextDraft, nextCaret);
    },
    [
      applyEditorDraft,
      onExecuteSlashNow,
      onSend,
      onSlashCommand,
      setMentionMenuOpen,
    ],
  );

  const handlePickSlashArg = useCallback(
    (cand: SlashArgCandidate, argTrigger: SlashArgTriggerMatch) => {
      if (argTrigger.command === 'model') {
        const cmdText = `/model ${cand.insertValue}`;
        applyEditorDraft('', 0, { skipFocus: true });
        if (onExecuteSlashNow) {
          void onExecuteSlashNow(cmdText);
        } else {
          void onSend(cmdText, { fromComposer: true });
        }
        return;
      }
      const head = draftRef.current.slice(0, argTrigger.argStart);
      const tail = draftRef.current.slice(argTrigger.argEnd);
      const next = `${head}${cand.insertValue}${tail}`;
      const nextCaret = head.length + cand.insertValue.length;
      applyEditorDraft(next, nextCaret);
    },
    [applyEditorDraft, onExecuteSlashNow, onSend],
  );

  const handleMentionChipClick = useCallback(
    (category: MentionChipCategory, rawToken: string) => {
      if (category === 'file' && onOpenFile) {
        const withoutPrefix = rawToken.replace(/^@file:/i, '');
        const clean = unquoteMentionPath(withoutPrefix.replace(/:L?\d+(?:-L?\d+)?$/i, ''));
        if (clean) {
          const fullPath =
            repoPath && !clean.startsWith('/') && !clean.startsWith('~')
              ? `${repoPath.replace(/\/+$/, '')}/${clean}`
              : clean;
          onOpenFile(fullPath);
        }
      } else if (category === 'todo' && onOpenTodo) {
        const match = /(\d+)$/.exec(rawToken);
        if (match) {
          onOpenTodo(`#${match[1]}`);
        }
      }
    },
    [onOpenFile, onOpenTodo, repoPath],
  );

  const mentions = useComposerMentionsController({
    draft,
    caretPos,
    forcedMode: forcedMentionMode,
    onForcedModeClose: () => setMentionMenuOpen(false),
    bots,
    globalAgents,
    workers,
    activeStandaloneBotId,
    activeStandaloneBotHandle,
    repoFirewall,
    localNodeId,
    files: workspaceFiles,
    searchFileNodes,
    openRightStagePaths,
    recentLruPaths,
    diffFiles,
    diffSummary,
    commits: recentCommits,
    terminals,
    todos,
    symbolResults,
    acpCommands,
    includeBuiltins: true,
    hasGitRepo: !isGlobalSpace && Boolean(repoPath),
    swarmInstalled,
    localSkills,
    configOptions,
    onSearchFilesQuery,
    onSearchSymbols,
    onRequestCommits,
    onRequestTerminals,
    onDrillDownFolder: handleDrillDownFolder,
    onResetMentionPrefix: handleResetMentionPrefix,
    onSelectMention: handlePickMentionItem,
    onSelectSlash: handlePickSlashItem,
    onSelectSlashArg: handlePickSlashArg,
  });

  // Outside click + strictly layered Escape dismissal for composer-local popovers (NEVER clears user draft!)
  useEffect(() => {
    if (
      !plusMenuOpen &&
      !permMenuOpen &&
      !budgetOpen &&
      !mentionMenuOpen &&
      !mentions.open &&
      !editingQueuedCard
    ) {
      return undefined;
    }
    const handlePointerDown = (e: MouseEvent) => {
      if (anchorRef.current && !anchorRef.current.contains(e.target as Node)) {
        setPlusMenuOpen(false);
        setPermMenuOpen(false);
        setBudgetOpen(false);
        setMentionMenuOpen(false);
        mentions.dismiss();
      }
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (e.isComposing || e.keyCode === 229 || composerIme.isComposingNow()) return;
      // Layer 1: Mentions / Slash popover
      if (mentions.open || mentionMenuOpen) {
        e.preventDefault();
        e.stopPropagation();
        setMentionMenuOpen(false);
        mentions.dismiss();
        return;
      }
      // Layer 2: Toolbar popovers (+, permission, context budget)
      if (plusMenuOpen || permMenuOpen || budgetOpen) {
        e.preventDefault();
        e.stopPropagation();
        setPlusMenuOpen(false);
        setPermMenuOpen(false);
        setBudgetOpen(false);
        return;
      }
      // Layer 3: Queued backfill editing mode in main Composer -> cancel & restore original draft
      if (editingQueuedCard && onCancelEditingQueued) {
        e.preventDefault();
        e.stopPropagation();
        onCancelEditingQueued();
      }
    };
    window.addEventListener('mousedown', handlePointerDown, true);
    window.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.removeEventListener('mousedown', handlePointerDown, true);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [
    plusMenuOpen,
    permMenuOpen,
    budgetOpen,
    mentionMenuOpen,
    mentions,
    editingQueuedCard,
    onCancelEditingQueued,
    setMentionMenuOpen,
    composerIme,
  ]);

  const handleVoiceTranscript = useCallback(
    (text: string, isFinal: boolean) => {
      if (!isFinal) return;
      const chunk = text.trim();
      if (!chunk) return;
      const prev = draftRef.current;
      const sep = prev.length > 0 && !/[\s\n]$/.test(prev) ? ' ' : '';
      const next = `${prev}${sep}${chunk}`;
      applyEditorDraft(next, next.length);
    },
    [applyEditorDraft],
  );

  const activeEngineMeta = ENGINE_META[engine] ?? ENGINE_META.AGY;
  const activeEngineInfo = useMemo(
    () => engines.find((item) => item.id === engine),
    [engines, engine],
  );
  const engineDisplayName = activeCustomAgent?.name ?? activeEngineInfo?.name ?? activeEngineMeta.name;
  const engineReadiness = useMemo((): {
    state: 'ready' | 'pending_auth' | 'not_installed';
    label: string;
    dotClass: string;
    tooltip: string;
  } => {
    if (activeCustomAgent) {
      return activeCustomAgent.enabled
        ? {
            state: 'ready',
            label: '已就绪',
            dotClass: '',
            tooltip: `${engineDisplayName}（已就绪）· 打开引擎设置`,
          }
        : {
            state: 'not_installed',
            label: '未启用',
            dotClass: 'not-installed',
            tooltip: `${engineDisplayName}（未启用）· 打开引擎设置`,
          };
    }

    if (engineHealth) {
      if (!engineHealth.installed) {
        return {
          state: 'not_installed',
          label: '未安装',
          dotClass: 'not-installed',
          tooltip: `${engineDisplayName}（未安装）${engineHealth.detail ? `· ${engineHealth.detail}` : ''} · 点击前往配置`,
        };
      }
      if (engineHealth.ready || engineHealth.authStatus === 'authenticated') {
        const acct = engineHealth.accountHint ? ` · ${engineHealth.accountHint}` : '';
        return {
          state: 'ready',
          label: '已就绪',
          dotClass: '',
          tooltip: `${engineDisplayName}（已就绪${acct}）· 打开引擎设置`,
        };
      }
      if (engineHealth.authStatus === 'unauthenticated') {
        return {
          state: 'pending_auth',
          label: '待登录',
          dotClass: 'pending-auth',
          tooltip: `${engineDisplayName}（已安装待登录）${engineHealth.loginCommandHint ? `· ${engineHealth.loginCommandHint}` : ''} · 点击前往登录`,
        };
      }
      // Installed with unknown auth status -> treat as ready if ACP-capable, otherwise pending login
      if (activeEngineInfo?.supportsAcp && (activeEngineInfo?.enabled ?? true)) {
        return {
          state: 'ready',
          label: '已就绪',
          dotClass: '',
          tooltip: `${engineDisplayName}（已就绪）· 打开引擎设置`,
        };
      }
      return {
        state: 'pending_auth',
        label: '待登录',
        dotClass: 'pending-auth',
        tooltip: `${engineDisplayName}（待登录或配置）· 打开引擎设置`,
      };
    }

    const fallbackConnected =
      engineConnected ??
      Boolean(
        (activeEngineInfo?.enabled ?? true) &&
          (activeEngineInfo?.supportsAcp ||
            activeEngineInfo?.installed ||
            activeEngineInfo?.status === 'ready' ||
            activeEngineInfo?.status === 'running'),
      );
    if (fallbackConnected) {
      return {
        state: 'ready',
        label: '已就绪',
        dotClass: '',
        tooltip: `${engineDisplayName}（已就绪）· 打开引擎设置`,
      };
    }
    if (activeEngineInfo?.installed) {
      return {
        state: 'pending_auth',
        label: '待登录',
        dotClass: 'pending-auth',
        tooltip: `${engineDisplayName}（已安装待登录/配置）· 打开引擎设置`,
      };
    }
    return {
      state: 'not_installed',
      label: '未安装',
      dotClass: 'not-installed',
      tooltip: `${engineDisplayName}（未安装）· 点击前往安装或配置`,
    };
  }, [activeCustomAgent, activeEngineInfo, engineConnected, engineDisplayName, engineHealth]);

  const handleLongPasteCollapse = useCallback(
    (plainText: string): boolean => {
      if (!shouldCollapsePaste(plainText)) return false;
      snippetSeqRef.current += 1;
      const item = createPastedSnippet(plainText, snippetSeqRef.current);
      updatePastedSnippets((prev) => [...prev, item]);
      return true;
    },
    [updatePastedSnippets],
  );

  const handleDropImageFiles = useCallback(
    (files: File[]) => {
      if (files.length > 0) {
        void onStageImageFiles?.(files);
      }
    },
    [onStageImageFiles],
  );

  const handleRemoveSnippet = useCallback(
    (id: string) => {
      updatePastedSnippets((prev) => prev.filter((item) => item.id !== id));
    },
    [updatePastedSnippets],
  );

  const handleExpandSnippetToDraft = useCallback(
    (snippet: PastedSnippetItem) => {
      updatePastedSnippets((prev) => prev.filter((item) => item.id !== snippet.id));
      const prevDraft = draftRef.current;
      const sep = prevDraft.length > 0 && !prevDraft.endsWith('\n') ? '\n\n' : '';
      const nextDraft = `${prevDraft}${sep}${snippet.content}`;
      applyEditorDraft(nextDraft, nextDraft.length);
    },
    [applyEditorDraft, updatePastedSnippets],
  );

  const handleUpdateSnippet = useCallback(
    (id: string, nextContent: string) => {
      updatePastedSnippets((prev) =>
        prev.map((item) => {
          if (item.id !== id) return item;
          const rebuilt = createPastedSnippet(nextContent, item.index);
          return {
            ...rebuilt,
            id: item.id,
            index: item.index,
            label: item.label,
            createdAt: item.createdAt,
          };
        }),
      );
    },
    [updatePastedSnippets],
  );

  const handleClearAllSnippets = useCallback(() => {
    updatePastedSnippets([]);
  }, [updatePastedSnippets]);

  const supportsTrueSteer = steeringCapability !== 'queue_only';
  const effectiveQueueDefault = !supportsTrueSteer || queueFollowUpsWhileBusy;
  const [modPreviewActive, setModPreviewActive] = useState(false);

  const submitCurrentDraft = useCallback(
    (opts?: { interruptAndSend?: boolean; delivery?: PromptDeliveryPreference }) => {
      // Cancel pending caret/composition rAFs and flush any IME-deferred image ops synchronously
      // before dispatch (covers fast `Space -> Enter` commits arriving ahead of `onCompositionEnd` rAF).
      cancelComposerRafs();
      if (pendingImageOpsRef.current.length > 0) {
        flushPendingImageOps({ force: true, skipFocus: true });
      }
      const currentText = editorInputRef.current?.getValue() ?? draftRef.current;
      const currentSnippets = pastedSnippetsRef.current;
      const expandedText =
        currentSnippets.length > 0
          ? expandSnippetsIntoPrompt(currentText, currentSnippets)
          : currentText;
      // Leave clearing `pastedSnippets` to `composerRef.current?.clear()` once `onSend` passes guards
      void onSend(expandedText, { ...opts, fromComposer: true });
    },
    [cancelComposerRafs, flushPendingImageOps, onSend],
  );

  const hasContent = draft.trim().length > 0 || attachments.length > 0 || pastedSnippets.length > 0;
  const hasUpperTray = Boolean(
    acpError || pendingPermission || pendingDecision || pendingProposal || extraTrays,
  );
  const hasTray = Boolean(
    hasUpperTray || (activePendingQuestionSet && !showQuestionDock),
  );

  const modPreviewActionLabel = useMemo(() => {
    if (!isBusy) return '';
    if (hasContent) {
      if (supportsTrueSteer) {
        return effectiveQueueDefault ? '注入' : '排队';
      }
      return '打断并发送';
    }
    if (hasQueuedHeadEligible) {
      return supportsTrueSteer ? '注入队头' : '打断并发送队头';
    }
    return '';
  }, [isBusy, hasContent, supportsTrueSteer, effectiveQueueDefault, hasQueuedHeadEligible]);

  // Instant Cmd/Ctrl held state (live icon flip) + 150ms hold preview for head queued card highlight
  useEffect(() => {
    if (!isBusy) {
      setModKeyHeld(false);
      setModPreviewActive(false);
      return;
    }
    let timer: number | null = null;
    const isModKey = (e: KeyboardEvent) => e.key === 'Meta' || e.key === 'Control';

    const onKeyDown = (e: KeyboardEvent) => {
      if (!isModKey(e) || e.repeat) return;
      setModKeyHeld(true);
      if (timer !== null) window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        setModPreviewActive(true);
      }, 150);
    };
    const clearMod = () => {
      if (timer !== null) {
        window.clearTimeout(timer);
        timer = null;
      }
      setModKeyHeld(false);
      setModPreviewActive(false);
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (isModKey(e)) clearMod();
    };

    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    window.addEventListener('blur', clearMod);
    return () => {
      clearMod();
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
      window.removeEventListener('blur', clearMod);
    };
  }, [isBusy]);

  useEffect(() => {
    onModifierPreviewChange?.({
      active: modPreviewActive && Boolean(modPreviewActionLabel),
      actionLabel: modPreviewActionLabel,
      targetHeadCard: modPreviewActive && !hasContent && hasQueuedHeadEligible,
    });
  }, [
    modPreviewActive,
    modPreviewActionLabel,
    hasContent,
    hasQueuedHeadEligible,
    onModifierPreviewChange,
  ]);

  const resolvedPlaceholder =
    placeholder ??
    (isBusy
      ? supportsTrueSteer
        ? effectiveQueueDefault
          ? `智能体正在工作中… 回车加入队列，${modKey}↵ 直接注入（Shift+↵ 换行）`
          : `智能体正在工作中… 回车直接注入，${modKey}↵ 加入队列（Shift+↵ 换行）`
        : `智能体正在工作中… 回车加入队列，${modKey}↵ 打断并发送（Shift+↵ 换行）`
      : activeMention
      ? `交给 ${activeMention}…`
      : pendingDecision
      ? '或者说说你的想法…'
      : '有问题尽管问，句中任意位置 @ 多个 Bot 并行路由，或 / 命令');

  const handleSelectPermission = (mode: PermissionMode) => {
    setLocalPermMode(mode);
    onChangePermissionMode?.(mode);
    setPermMenuOpen(false);
  };

  const handleSubmitManualPath = async () => {
    const trimmed = manualPathDraft.trim();
    if (!trimmed) return;
    setManualPathDraft('');
    setPlusMenuOpen(false);
    await onAddManualPath?.(trimmed);
    editorInputRef.current?.focus();
  };

  const handleTriggerImagePicker = () => {
    setPlusMenuOpen(false);
    if (onPickLocalImages) {
      void onPickLocalImages();
    } else {
      browserImageInputRef.current?.click();
    }
  };

  const effectiveHostName = hostNodeName?.trim() || '本机';
  const effectiveRepoName = repoName?.trim() || '自由空间';
  const effectiveWorktreeLabel = worktreeLabel?.trim() || '主工作树';
  const effectiveBranchName = branchName?.trim() || 'main';
  const tauriRuntime = isTauriRuntime();

  return (
    <div className="orca-composer-wrap">
      <div
        ref={anchorRef}
        className="orca-composer-anchor"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Dynamic Agent Plan Checklist Bar (ACP `acp:plan_updated`) */}
        {planEntries.length > 0 && (
          <div className="orca-composer-plan-slot">
            <TaskChecklistBar items={planEntries} onDismiss={onDismissPlan} />
          </div>
        )}

        {/* Unified @ Context Mentions & / Slash Commands Popover */}
        {!showQuestionDock && (
          <ComposerMentionsPopover
            open={mentions.open}
            mode={mentions.mode}
            query={mentions.query}
            mentionItems={mentions.mentionItems}
            slashItems={mentions.slashItems}
            slashArgItems={mentions.slashArgItems}
            slashArgCommand={mentions.slashArgTrigger?.command ?? null}
            activeIndex={mentions.activeIndex}
            onActiveIndexChange={mentions.setActiveIndex}
            onSelectMention={(item) => handlePickMentionItem(item, mentions.trigger)}
            onSelectSlash={(item) => handlePickSlashItem(item, mentions.trigger, 'Click')}
            onSelectSlashArg={(cand) => {
              if (mentions.slashArgTrigger) {
                handlePickSlashArg(cand, mentions.slashArgTrigger);
              }
            }}
            onClose={() => {
              setMentionMenuOpen(false);
              mentions.dismiss();
            }}
            categoryTab={mentions.categoryTab}
            onCategoryTabChange={mentions.setCategoryTab}
            tabCounts={mentions.tabCounts}
          />
        )}

        {/* Parent Quiescence Tray: non-blocking live indicator for active background child tasks */}
        {!hideQuiescenceTray && quiescence && quiescence.pendingCount > 0 && (
          <div className="quiescence-tray" role="status" aria-live="polite">
            <div className="quiescence-tray-left">
              <LoaderCircle size={13} strokeWidth={1.85} className="run-icon" aria-hidden="true" />
              <span className="quiescence-tray-text">
                并行执行 {quiescence.pendingCount} 个子任务
                {quiescence.pendingSlugs.length > 0 && (
                  <>
                    （
                    <span className="mono">
                      {quiescence.pendingSlugs.map((s) => `@${s}`).join('、')}
                    </span>
                    ）
                  </>
                )}
              </span>
            </div>
            {onOpenSubThreads && (
              <div className="quiescence-tray-actions">
                <button
                  type="button"
                  className="btn ghost xs"
                  onClick={onOpenSubThreads}
                >
                  查看子任务 ↗
                </button>
              </div>
            )}
          </div>
        )}

        {/* Main Floating 16px-Radius Orca Composer Card */}
        <div
          className={`orca-composer-card ${hasTray ? 'has-tray' : ''} ${
            hasUpperTray ? 'has-upper-tray' : ''
          } ${showQuestionDock ? 'has-question-dock' : ''} ${
            isDraggingFiles ? 'drag-over' : ''
          }`}
        >
          {/* Docked Tray 0: Inline Real ACP Error Banner */}
          <CollapseRegion open={Boolean(acpError)}>
            {acpError && (
              <div className="composer-tray err-tray">
                <div className="tray-copy column">
                  <span className="tray-title">
                    {isTimeoutError ? '单轮执行空闲超时' : 'ACP 连接或执行未通过'}
                  </span>
                  <span className="tray-sub">{acpError}</span>
                </div>
                <div className="tray-actions">
                  {!isTimeoutError && onOpenSettings && (
                    <button
                      type="button"
                      className="btn sm secondary"
                      onClick={() => onOpenSettings(engine)}
                    >
                      配置智能体
                    </button>
                  )}
                  {onDismissAcpError && (
                    <button
                      type="button"
                      className="icon-btn sm"
                      aria-label="关闭提示"
                      onClick={onDismissAcpError}
                    >
                      <X size={13} strokeWidth={1.6} />
                    </button>
                  )}
                </div>
              </div>
            )}
          </CollapseRegion>

          {/* Docked Tray 1: Pending Permission Request */}
          <CollapseRegion open={Boolean(pendingPermission)}>
            {pendingPermission && (
              <div className="composer-tray">
                <div className="tray-copy column">
                  <span className="tray-title-row">
                    <EngineLogo engine={pendingPermission.engine} size={14} />
                    <span className="tray-title">{pendingPermission.title}</span>
                  </span>
                  {pendingPermission.description && (
                    <span className="tray-sub">{pendingPermission.description}</span>
                  )}
                </div>
                <div className="tray-actions">
                  {onAlwaysAllowPermission && (
                    <button
                      type="button"
                      className="btn sm ghost"
                      title="创建持久化允许规则并批准本次请求"
                      onClick={() => void onAlwaysAllowPermission(pendingPermission)}
                    >
                      总是允许此命令前缀
                    </button>
                  )}
                  {pendingPermission.options.map((opt, idx) => (
                    <button
                      key={opt.id}
                      type="button"
                      className={`btn sm ${idx === 0 ? 'primary' : 'secondary'}`}
                      onClick={() => void onRespondPermission?.(pendingPermission, opt.id, opt.label)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>
            )}
          </CollapseRegion>

          {/* Docked Tray 2: Pending Product Decision */}
          <CollapseRegion open={Boolean(pendingDecision)}>
            {pendingDecision && (
              <div className="composer-tray">
                <div className="tray-copy">
                  <span className="tray-title">{pendingDecision.title}</span>
                </div>
                <div className="tray-actions">
                  {pendingDecision.options.map((opt) => (
                    <button
                      key={opt.id}
                      type="button"
                      className={`btn sm ${opt.primary ? 'primary' : 'secondary'}`}
                      onClick={() =>
                        void onResolveDecision?.(pendingDecision.id, opt.id, opt.label)
                      }
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>
            )}
          </CollapseRegion>

          {/* Docked Tray 3: Pending Plan Graduation Proposal */}
          <CollapseRegion open={Boolean(pendingProposal)}>
            {pendingProposal && (
              <div className="composer-tray">
                <div className="tray-copy column">
                  <span className="tray-title">{pendingProposal.title}</span>
                  <span className="tray-sub">{pendingProposal.summary}</span>
                </div>
                <div className="tray-actions">
                  {isGlobalSpace ? (
                    <>
                      {defaultRepoForProposal && (
                        <button
                          type="button"
                          className="btn sm secondary"
                          onClick={() =>
                            void onGraduateProposal?.(
                              pendingProposal.id,
                              pendingProposal.suggestedSlug,
                              'existing-repo',
                              defaultRepoForProposal.id,
                              pendingProposal.summary || pendingProposal.title,
                            )
                          }
                        >
                          挂到 {defaultRepoForProposal.name}
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn sm primary"
                        onClick={() =>
                          void onGraduateProposal?.(
                            pendingProposal.id,
                            pendingProposal.suggestedSlug,
                            'new-repo',
                            undefined,
                            pendingProposal.summary || pendingProposal.title,
                          )
                        }
                      >
                        <FolderPlus size={14} strokeWidth={1.6} />
                        <span>新建并开工</span>
                      </button>
                    </>
                  ) : (
                    <button
                      type="button"
                      className="btn sm primary"
                      onClick={() =>
                        void onGraduateProposal?.(
                          pendingProposal.id,
                          pendingProposal.suggestedSlug,
                          'current',
                          undefined,
                          pendingProposal.summary || pendingProposal.title,
                        )
                      }
                    >
                      <Play size={14} strokeWidth={1.6} />
                      <span>开工</span>
                    </button>
                  )}
                </div>
              </div>
            )}
          </CollapseRegion>

          {extraTrays}

          {showQuestionDock && activePendingQuestionSet && onSubmitQuestionAnswers ? (
            <AskQuestionsCard
              key={activePendingQuestionSet.id}
              variant="dock"
              questionSet={activePendingQuestionSet}
              queueIndex={0}
              queueTotal={dockPendingQuestionSets.length}
              submitting={submittingQuestionSetId === activePendingQuestionSet.id}
              onSubmitAnswers={onSubmitQuestionAnswers}
              onMinimize={() => setMinimizedQuestionSetId(activePendingQuestionSet.id)}
              onOpenFile={onOpenFile}
              onOpenUrl={onOpenUrl}
            />
          ) : (
            <>
              {activePendingQuestionSet && onSubmitQuestionAnswers && (() => {
                const prog = getQuestionSetDraftProgress(activePendingQuestionSet);
                return (
                  <button
                    type="button"
                    className="aqc-minimized-bar"
                    onClick={() => setMinimizedQuestionSetId(null)}
                  >
                    <span className="aqc-minimized-left">
                      <span className="aqc-live-dot" aria-hidden="true" />
                      <MessageCircleQuestion size={13} strokeWidth={1.8} />
                      <span className="aqc-minimized-title">
                        {activePendingQuestionSet.title || '待确认问题'}
                      </span>
                      <span className="aqc-minimized-meta mono">
                        {prog.total > 1
                          ? `第 ${prog.stepIndex + 1}/${prog.total} 题 · 已填 ${prog.answeredCount}/${prog.total}`
                          : '等待选择'}
                      </span>
                      {dockPendingQuestionSets.length > 1 && (
                        <span className="aqc-minimized-queue">
                          +{dockPendingQuestionSets.length - 1}
                        </span>
                      )}
                    </span>
                    <span className="aqc-minimized-cta">
                      <span>继续回答</span>
                      <ChevronUp size={12} strokeWidth={1.9} />
                    </span>
                  </button>
                );
              })()}

          {/* Wave 3B: Queued Backfill Edit Seam Banner inside Composer */}
          {editingQueuedCard && (
            <div className="orca-editing-queued-bar" role="status" aria-live="polite">
              <span className="orca-editing-queued-left">
                <Pencil size={12} strokeWidth={1.75} />
                <span>正在编辑排队消息（已锁定自动发送）</span>
                <span className="orca-editing-queued-hint mono">Enter 保存 · Esc 取消</span>
              </span>
              {onCancelEditingQueued && (
                <button
                  type="button"
                  className="orca-seam-cancel-btn"
                  onClick={onCancelEditingQueued}
                >
                  取消
                </button>
              )}
            </div>
          )}

          {/* M1: Pending Auto-Compact After Current Turn Seam Banner */}
          {pendingAutoCompact && !editingQueuedCard && (
            <div className="orca-auto-compact-bar" role="status" aria-live="polite">
              <span className="orca-editing-queued-left">
                <Shrink size={12} strokeWidth={1.75} />
                <span>
                  已预约本轮结束后自动压缩上下文
                  {pendingAutoCompact.focus ? `（重点：${pendingAutoCompact.focus}）` : ''}
                </span>
              </span>
              {onCancelPendingAutoCompact && (
                <button
                  type="button"
                  className="orca-seam-cancel-btn"
                  onClick={onCancelPendingAutoCompact}
                >
                  取消预约
                </button>
              )}
            </div>
          )}

          {isDraggingFiles && (
            <div className="orca-composer-drop-hint" aria-live="polite">
              <Paperclip size={14} strokeWidth={1.75} />
              <span>松开即可引用本地文件/目录路径或添加图片</span>
            </div>
          )}

          <ComposerAttachmentsStrip
            attachments={attachments}
            repoPath={repoPath}
            onRemove={handleRemoveAttachmentStable}
            onPreviewImage={onPreviewImage}
            onInsertImageRef={handleInsertSingleImageRef}
          />

          <PastedSnippetChips
            snippets={pastedSnippets}
            disabled={disabled}
            onRemove={handleRemoveSnippet}
            onExpandToDraft={handleExpandSnippetToDraft}
            onUpdate={handleUpdateSnippet}
            onClearAll={handleClearAllSnippets}
          />

          {/* Compact Token Volume Estimate Micro-Badge for inline snapshots & pasted snippets */}
          {tokenEstimate.totalTokens > 0 && (
            <div className="orca-token-est-row">
              <span
                className={`orca-token-est-badge mono ${tokenEstimate.isLarge ? 'is-large' : ''}`}
                title={`预计内联快照载荷约 ${tokenEstimate.totalTokens.toLocaleString()} tokens（${(tokenEstimate.totalBytes / 1024).toFixed(1)} KB）；无行号 @file 仅传路径不计入`}
              >
                {tokenEstimate.label}
              </span>
            </div>
          )}

          {/* Top Multi-Target @Bot Routing Preview Strip:
              M2 spec: hide redundant strip for a single inline `@Bot` chip; show ONLY for >=2 parallel targets or unembedded legacy `activeMention`. */}
          {(routedTargets.length >= 2 ||
            (Boolean(activeMention) &&
              !routedTargets.some(
                (t) => t.handle.toLowerCase() === activeMention!.toLowerCase(),
              ))) && (
            <div className="orca-routing-bar" aria-label="本轮并行路由目标预览">
              <span className="orca-routing-label">
                <AtSign size={12} strokeWidth={1.75} />
                <span>
                  {routedTargets.length >= 2
                    ? routedTargets.every((t) => t.kind === 'worker')
                      ? `并行干预 Swarm · ${routedTargets.length}`
                      : `并行路由至 ${routedTargets.length} 个目标`
                    : '路由目标'}
                </span>
              </span>
              <div className="orca-routing-chips">
                {routedTargets.length >= 2 &&
                  routedTargets.map((target) => {
                    const detail = [
                      target.name !== target.handle ? target.name : null,
                      ENGINE_META[target.engine]?.name ?? target.engine,
                      target.model,
                      target.effort,
                    ]
                      .filter(Boolean)
                      .join(' · ');
                    return (
                      <span
                        key={target.key}
                        className={`orca-routing-chip kind-${target.kind}`}
                        title={`${detail} · 点击 × 从输入框移除`}
                      >
                        <EngineLogo engine={target.engine} size={12} />
                        <span className="orca-routing-chip-handle">{target.handle}</span>
                        <button
                          type="button"
                          className="orca-routing-chip-remove"
                          aria-label={`移除 ${target.handle}`}
                          title={`移除 ${target.handle}`}
                          onClick={() => handleRemoveRoutedTarget(target.handle)}
                        >
                          <X size={11} strokeWidth={1.75} />
                        </button>
                      </span>
                    );
                  })}
                {activeMention &&
                  !routedTargets.some(
                    (t) => t.handle.toLowerCase() === activeMention.toLowerCase(),
                  ) && (
                    <span className="orca-routing-chip kind-bot" title="取消路由目标">
                      <span className="orca-routing-chip-handle">{activeMention}</span>
                      <button
                        type="button"
                        className="orca-routing-chip-remove"
                        aria-label={`移除 ${activeMention}`}
                        onClick={() => onSelectMention?.(null)}
                      >
                        <X size={11} strokeWidth={1.75} />
                      </button>
                    </span>
                  )}
              </div>
            </div>
          )}

          {/* Input Row */}
          <div
            className="orca-composer-input-row"
            onMouseDown={(e) => {
              if (e.target === e.currentTarget && !disabled) {
                e.preventDefault();
                editorInputRef.current?.focus();
              }
            }}
          >
            <AtomicComposerInput
              ref={editorInputRef}
              className="orca-composer-textarea"
              value={draft}
              attachments={attachments}
              knownBotHandles={knownBotHandles}
              mentionMetaByToken={mentionMetaByToken}
              onMentionChipClick={handleMentionChipClick}
              disabled={disabled}
              placeholder={
                editingQueuedCard ? '修改排队消息内容（Enter 保存，Esc 取消）…' : resolvedPlaceholder
              }
              ariaLabel={editingQueuedCard ? '编辑排队消息输入框' : '对话输入框'}
              ime={composerIme}
              onPaste={onPaste}
              onLongPaste={handleLongPasteCollapse}
              onDropImageFiles={handleDropImageFiles}
              onCompositionEnd={(sel) => {
                selectionRef.current = sel;
                setCaretPos(sel.end);
                if (compEndRafRef.current !== null) {
                  window.cancelAnimationFrame(compEndRafRef.current);
                }
                compEndRafRef.current = window.requestAnimationFrame(() => {
                  compEndRafRef.current = null;
                  flushPendingImageOps();
                });
              }}
              onChange={(val, sel) => {
                updateDraft(val);
                selectionRef.current = sel;
                setCaretPos(sel.end);
                if (plusMenuOpen || permMenuOpen || budgetOpen || agentMenuOpen) {
                  setPlusMenuOpen(false);
                  setPermMenuOpen(false);
                  setBudgetOpen(false);
                  setAgentMenuOpen(false);
                }
              }}
              onSelectionChange={(sel) => {
                selectionRef.current = sel;
                setCaretPos(sel.end);
              }}
              onBlur={(sel) => {
                selectionRef.current = sel;
                setCaretPos(sel.end);
              }}
              onPreKeyDown={(e) => {
                // 1. Draft Stash hotkey: Cmd/Ctrl + Shift + S (IME already guarded upstream)
                if (
                  (e.metaKey || e.ctrlKey) &&
                  e.shiftKey &&
                  !e.altKey &&
                  e.key.toLowerCase() === 's'
                ) {
                  e.preventDefault();
                  handleToggleDraftStash();
                  return true;
                }
                // 2. Popover keyboard navigation (`@` mentions & `/` slash commands)
                if (mentions.handleKeyDown(e)) return true;
                // 3. Wave 3B: Empty Composer ArrowUp loads latest queued card for backfill edit
                if (
                  e.key === 'ArrowUp' &&
                  !e.metaKey &&
                  !e.ctrlKey &&
                  !e.altKey &&
                  !e.shiftKey &&
                  !editingQueuedCard &&
                  draftRef.current.length === 0 &&
                  attachments.length === 0 &&
                  pastedSnippetsRef.current.length === 0 &&
                  onStartEditLatestQueued
                ) {
                  if (onStartEditLatestQueued()) {
                    e.preventDefault();
                    return true;
                  }
                }
                return false;
              }}
              onPostKeyDown={(e) => {
                if (editingQueuedCard && e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault();
                  const nextText = editorInputRef.current?.getValue() ?? draftRef.current;
                  void onSaveEditingQueued?.(nextText);
                  return;
                }
                if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && isBusy) {
                  e.preventDefault();
                  if (!hasContent) {
                    if (hasQueuedHeadEligible) {
                      onTriggerHeadQueuedNow?.();
                    }
                    return;
                  }
                  if (supportsTrueSteer) {
                    submitCurrentDraft({
                      delivery: effectiveQueueDefault ? 'steer_now' : 'queue_if_active',
                    });
                  } else {
                    submitCurrentDraft({
                      interruptAndSend: true,
                      delivery: 'interrupt_and_send',
                    });
                  }
                } else if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault();
                  if (!isBusy && Date.now() - stopLandedAtRef.current < STOP_LANDED_CLICK_GUARD_MS) {
                    return;
                  }
                  if (isBusy) {
                    submitCurrentDraft({
                      delivery: effectiveQueueDefault ? 'queue_if_active' : 'steer_now',
                    });
                  } else {
                    submitCurrentDraft({ delivery: 'auto' });
                  }
                }
              }}
            />
          </div>

          {/* Left / Right Split Bottom Toolbar */}
          <div className="orca-composer-bar">
            {/* Left Controls: + Attach/Summon & Permission Shield */}
            <div className="orca-composer-left">
              <div className="orca-ctl-anchor">
                <button
                  type="button"
                  className={`orca-icon-trigger ${plusMenuOpen ? 'open' : ''}`}
                  title="附加文件、图片或召唤 Bot"
                  aria-label="附加文件、图片或召唤 Bot"
                  aria-haspopup="menu"
                  aria-expanded={plusMenuOpen}
                  disabled={disabled}
                  onClick={() => {
                    const next = !plusMenuOpen;
                    closeComposerMenus();
                    setPlusMenuOpen(next);
                  }}
                >
                  <Plus size={16} strokeWidth={1.7} />
                </button>

                <AnchoredPopover
                  open={plusMenuOpen}
                  origin="bottom left"
                  className="orca-popover plus-popover"
                  role="dialog"
                  ariaLabel="附加内容与快捷操作"
                  onClick={(e) => e.stopPropagation()}
                >
                  <div className="orca-popover-head">
                    <span>添加上下文</span>
                  </div>
                  <button
                    type="button"
                    className="orca-popover-row"
                    onClick={handleTriggerImagePicker}
                  >
                    <span className="orca-popover-row-icon">
                      <ImageIcon size={15} strokeWidth={1.6} />
                    </span>
                    <span className="orca-popover-row-copy">
                      <span className="orca-popover-row-title">添加图片…</span>
                      <span className="orca-popover-row-sub">支持拖入或直接粘贴截图</span>
                    </span>
                    <span className="orca-popover-row-end">{modKey}V</span>
                  </button>

                  {tauriRuntime && onPickLocalFiles && (
                    <>
                      <button
                        type="button"
                        className="orca-popover-row"
                        onClick={() => {
                          setPlusMenuOpen(false);
                          void onPickLocalFiles(false);
                        }}
                      >
                        <span className="orca-popover-row-icon">
                          <FileCode size={15} strokeWidth={1.6} />
                        </span>
                        <span className="orca-popover-row-copy">
                          <span className="orca-popover-row-title">引用本地文件…</span>
                          <span className="orca-popover-row-sub">仅传路径，不上传全文</span>
                        </span>
                      </button>
                      <button
                        type="button"
                        className="orca-popover-row"
                        onClick={() => {
                          setPlusMenuOpen(false);
                          void onPickLocalFiles(true);
                        }}
                      >
                        <span className="orca-popover-row-icon">
                          <Folder size={15} strokeWidth={1.6} />
                        </span>
                        <span className="orca-popover-row-copy">
                          <span className="orca-popover-row-title">引用本地目录…</span>
                          <span className="orca-popover-row-sub">供智能体按需检索目录</span>
                        </span>
                      </button>
                    </>
                  )}

                  {onAddManualPath && (
                    <div className="orca-path-form">
                      <input
                        ref={manualPathInputRef}
                        type="text"
                        className="orca-path-input"
                        value={manualPathDraft}
                        onChange={(e) => setManualPathDraft(e.target.value)}
                        {...manualPathIme.compositionProps}
                        onKeyDown={(e) => {
                          if (manualPathIme.handleImeKeyDown(e)) return;
                          if (e.key === 'Enter') {
                            e.preventDefault();
                            void handleSubmitManualPath();
                          } else if (e.key === 'Escape') {
                            setPlusMenuOpen(false);
                          }
                        }}
                        placeholder="粘贴本地路径，回车引用…"
                        aria-label="手动输入本地文件路径"
                      />
                      <button
                        type="button"
                        className="orca-path-submit"
                        disabled={!manualPathDraft.trim()}
                        onClick={() => void handleSubmitManualPath()}
                      >
                        引用
                      </button>
                    </div>
                  )}

                  <div className="orca-popover-sep" />

                  <button
                    type="button"
                    className="orca-popover-row"
                    onClick={() => {
                      setPlusMenuOpen(false);
                      setMentionMenuOpen(true);
                    }}
                  >
                    <span className="orca-popover-row-icon">
                      <AtSign size={15} strokeWidth={1.75} />
                    </span>
                    <span className="orca-popover-row-copy">
                      <span className="orca-popover-row-title">引用上下文 / 召唤 Bot</span>
                      <span className="orca-popover-row-sub">支持 @file、@diff、@terminal、@todo 与 /</span>
                    </span>
                    <span className="orca-popover-row-end">@ /</span>
                  </button>

                  <button
                    type="button"
                    className="orca-popover-row"
                    onClick={() => {
                      setPlusMenuOpen(false);
                      setPermMenuOpen(true);
                    }}
                  >
                    <span className="orca-popover-row-icon">
                      <PermissionShieldIcon mode={effectivePermissionMode} size={15} />
                    </span>
                    <span className="orca-popover-row-copy">
                      <span className="orca-popover-row-title">执行权限策略</span>
                      <span className="orca-popover-row-sub">当前：{activePermSpec.label}</span>
                    </span>
                  </button>

                  <button
                    type="button"
                    className="orca-popover-row"
                    onClick={() => {
                      setPlusMenuOpen(false);
                      handleToggleDraftStash();
                    }}
                  >
                    <span className="orca-popover-row-icon">
                      {hasStash && !hasContent ? (
                        <ArchiveRestore size={15} strokeWidth={1.75} />
                      ) : (
                        <Archive size={15} strokeWidth={1.75} />
                      )}
                    </span>
                    <span className="orca-popover-row-copy">
                      <span className="orca-popover-row-title">
                        {hasStash && !hasContent ? '恢复暂存草稿' : '暂存当前草稿'}
                      </span>
                      <span className="orca-popover-row-sub">临时收起或恢复未发草稿</span>
                    </span>
                    <span className="orca-popover-row-end">{modKey}⇧S</span>
                  </button>
                </AnchoredPopover>
              </div>

              {/* Wave 3B: Hide PermissionShield in default safe mode (`supervised`); show semantic chip when non-default or popover open */}
              <div className="orca-ctl-anchor">
                {(effectivePermissionMode !== 'supervised' || permMenuOpen) && (
                  <button
                    type="button"
                    className={`orca-semantic-chip ${permMenuOpen ? 'open' : ''} ${
                      effectivePermissionMode === 'full_access'
                        ? 'tone-warn'
                        : effectivePermissionMode === 'auto_edits'
                        ? 'tone-neutral'
                        : 'tone-neutral'
                    }`}
                    title={`权限模式：${activePermSpec.label} · 点击切换`}
                    aria-label={`权限模式：${activePermSpec.label}`}
                    aria-haspopup="menu"
                    aria-expanded={permMenuOpen}
                    disabled={disabled}
                    onClick={() => {
                      const next = !permMenuOpen;
                      closeComposerMenus();
                      setPermMenuOpen(next);
                    }}
                  >
                    <PermissionShieldIcon mode={effectivePermissionMode} size={13} />
                    <span>{activePermSpec.shortLabel}</span>
                  </button>
                )}

                <AnchoredPopover
                  open={permMenuOpen}
                  origin="bottom left"
                  className="orca-popover perm-popover"
                  role="radiogroup"
                  ariaLabel="执行权限模式"
                  onClick={(e) => e.stopPropagation()}
                >
                  <div className="orca-popover-head">
                    <span>执行权限策略</span>
                  </div>
                  {PERMISSION_MODES.map((spec) => {
                    const selected = spec.id === effectivePermissionMode;
                    return (
                      <button
                        key={spec.id}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        className={`orca-popover-row ${selected ? 'selected' : ''} ${
                          spec.id === 'full_access' ? 'warn-row' : ''
                        }`}
                        onClick={() => handleSelectPermission(spec.id)}
                      >
                        <span className="orca-popover-row-icon">
                          <PermissionShieldIcon mode={spec.id} size={15} />
                        </span>
                        <span className="orca-popover-row-copy">
                          <span className="orca-popover-row-title">{spec.label}</span>
                          <span className="orca-popover-row-sub">{spec.desc}</span>
                        </span>
                        {selected && (
                          <span className="orca-popover-row-end" aria-hidden="true">
                            <Check size={13} strokeWidth={1.8} />
                          </span>
                        )}
                      </button>
                    );
                  })}
                </AnchoredPopover>
              </div>

              {/* M1: Amber Plan Mode Semantic Chip when `/plan` is active */}
              {sessionMode === 'plan' && (
                <button
                  type="button"
                  className="orca-semantic-chip tone-plan"
                  title="当前为只读规划模式（/plan）· 点击退出规划模式"
                  aria-label="退出规划模式"
                  onClick={() => onTogglePlanMode?.()}
                >
                  <Compass size={13} strokeWidth={1.75} />
                  <span>规划模式</span>
                  <X size={11} strokeWidth={1.75} />
                </button>
              )}

              <input
                ref={browserImageInputRef}
                type="file"
                accept="image/png,image/jpeg,image/webp,image/gif,image/bmp"
                multiple
                className="sr-only-input"
                onChange={(e) => {
                  const files = Array.from(e.target.files ?? []);
                  e.target.value = '';
                  if (files.length > 0) {
                    void onStageImageFiles?.(files);
                  }
                }}
              />
            </div>

            {/* Right Controls: Compact Model+Effort Picker, Threshold Context Meter, Stop/Send */}
            <div className="orca-composer-right">
              <div className="orca-composer-picker-slot">
                <ModelEffortPicker
                  open={agentMenuOpen}
                  onOpenChange={(nextOpen) => {
                    if (nextOpen) {
                      setPlusMenuOpen(false);
                      setPermMenuOpen(false);
                      setMentionMenuOpen(false);
                    }
                    setAgentMenuOpen(nextOpen);
                  }}
                  engine={engine}
                  engines={engines}
                  customAgents={customAgents}
                  activeCustomAgent={activeCustomAgent}
                  options={configOptions}
                  effortByModel={effortByModel}
                  loading={loadingEngineConfig}
                  busy={isBusy}
                  pendingForNextTurn={pendingForNextTurn}
                  initialSearchQuery={modelPickerInitialSearch}
                  onInitialSearchConsumed={onModelPickerInitialSearchConsumed}
                  onSelectEngine={onSelectEngine}
                  onSelectCustomAgent={(cid) => onSelectCustomAgent?.(cid)}
                  onSelectConfig={(configId, value) => onSelectConfig?.(configId, value)}
                  onRefresh={onRefreshConfig}
                  onOpenSettings={(target) => onOpenSettings?.(target)}
                />
              </div>

              <ContextRingMeter
                usage={contextUsage}
                hideWhenEmpty={hideEmptyContextRing}
                open={budgetOpen}
                compacting={compacting}
                onCompact={onCompactContext}
                onToggle={() => {
                  const next = !budgetOpen;
                  closeComposerMenus();
                  setBudgetOpen(next);
                }}
              >
                <ContextBudgetPopover
                  open={budgetOpen}
                  onClose={() => setBudgetOpen(false)}
                  usage={contextUsage}
                  stream={stream}
                  engine={engine}
                  onCompact={onCompactContext}
                  compacting={compacting}
                />
              </ContextRingMeter>

              <VoiceDictationButton
                onTranscript={handleVoiceTranscript}
                disabled={disabled}
                onNotify={onNotify}
              />

              <div className="orca-send-group">
                <AnimatePresence initial={false} mode="popLayout">
                  {isBusy && modPreviewActive && modPreviewActionLabel && !editingQueuedCard && (
                    <m.span
                      key="mod-preview-chip"
                      className="orca-mod-preview-chip"
                      initial={{ opacity: 0, scale: 0.88, x: 4 }}
                      animate={{ opacity: 1, scale: 1, x: 0, transition: SPRING_SNAPPY }}
                      exit={{ opacity: 0, scale: 0.88, x: 4, transition: FAST_EXIT }}
                    >
                      <span>{modKey}↵</span>
                      <span>{modPreviewActionLabel}</span>
                    </m.span>
                  )}

                  {isBusy && hasContent && !editingQueuedCard && (() => {
                    const effectiveFlip = modKeyHeld || modPreviewActive;
                    const willSteer =
                      (!effectiveQueueDefault && !effectiveFlip) ||
                      (effectiveFlip && effectiveQueueDefault);
                    return (
                      <m.button
                        key="queue-btn"
                        type="button"
                        className={`orca-action-btn queue-btn ${willSteer ? 'is-steer-preview' : ''}`}
                        aria-label={
                          effectiveFlip && modPreviewActionLabel
                            ? modPreviewActionLabel
                            : willSteer
                            ? '中途插话注入'
                            : '加入待发送队列'
                        }
                        title={
                          supportsTrueSteer
                            ? effectiveQueueDefault
                              ? `加入待发送队列（Enter）· 按住 ${modKey} 翻转预览插话注入`
                              : `中途插话注入（Enter）· 按住 ${modKey} 翻转预览排队`
                            : `加入待发送队列（Enter）· ${modKey}↵ 可打断并发送`
                        }
                        disabled={disabled}
                        initial={{ opacity: 0, scale: 0.78, x: 4 }}
                        animate={{ opacity: 1, scale: 1, x: 0, transition: SPRING_SNAPPY }}
                        exit={{ opacity: 0, scale: 0.78, x: 4, transition: FAST_EXIT }}
                        whileTap={{ scale: 0.92 }}
                        onClick={() => {
                          if (effectiveFlip) {
                            if (supportsTrueSteer) {
                              submitCurrentDraft({
                                delivery: effectiveQueueDefault ? 'steer_now' : 'queue_if_active',
                              });
                            } else {
                              submitCurrentDraft({
                                interruptAndSend: true,
                                delivery: 'interrupt_and_send',
                              });
                            }
                          } else {
                            submitCurrentDraft({
                              delivery: effectiveQueueDefault ? 'queue_if_active' : 'steer_now',
                            });
                          }
                        }}
                      >
                        {willSteer ? (
                          <CornerUpRight size={14} strokeWidth={1.75} />
                        ) : (
                          <ListPlus size={14} strokeWidth={1.75} />
                        )}
                      </m.button>
                    );
                  })()}

                  {editingQueuedCard ? (
                    <m.button
                      key="save-queued-btn"
                      type="button"
                      className="orca-action-btn send-ready"
                      aria-label="保存排队消息修改"
                      title="保存修改（Enter）"
                      disabled={
                        disabled ||
                        (!draft.trim() && (editingQueuedCard.attachments?.length ?? 0) === 0)
                      }
                      initial={{ opacity: 0, scale: 0.82 }}
                      animate={{ opacity: 1, scale: 1, transition: SPRING_SNAPPY }}
                      exit={{ opacity: 0, scale: 0.82, transition: FAST_EXIT }}
                      whileTap={{ scale: 0.91 }}
                      onClick={() => {
                        const nextText = editorInputRef.current?.getValue() ?? draftRef.current;
                        void onSaveEditingQueued?.(nextText);
                      }}
                    >
                      <Check size={15} strokeWidth={2} />
                    </m.button>
                  ) : isBusy ? (
                    <m.button
                      key="stop-btn"
                      type="button"
                      className="orca-action-btn stop-busy"
                      aria-label="停止当前回复"
                      title="停止当前回复"
                      initial={{ opacity: 0, scale: 0.82 }}
                      animate={{ opacity: 1, scale: 1, transition: SPRING_SNAPPY }}
                      exit={{ opacity: 0, scale: 0.82, transition: FAST_EXIT }}
                      whileTap={{ scale: 0.91 }}
                      onClick={() => {
                        pendingStopGuardRef.current = true;
                        stopLandedAtRef.current = Date.now();
                        onCancel?.();
                      }}
                    >
                      <span className="orca-stop-glyph" aria-hidden="true" />
                    </m.button>
                  ) : (
                    <m.button
                      key="send-btn"
                      type="button"
                      className={`orca-action-btn ${hasContent ? 'send-ready' : 'send-idle'}`}
                      aria-label="发送"
                      title="发送（Enter）"
                      disabled={disabled}
                      initial={{ opacity: 0, scale: 0.82 }}
                      animate={{ opacity: 1, scale: 1, transition: SPRING_SNAPPY }}
                      exit={{ opacity: 0, scale: 0.82, transition: FAST_EXIT }}
                      whileTap={hasContent && !disabled ? { scale: 0.91 } : undefined}
                      onClick={() => {
                        if (Date.now() - stopLandedAtRef.current < STOP_LANDED_CLICK_GUARD_MS) {
                          return;
                        }
                        submitCurrentDraft();
                      }}
                    >
                      <ArrowUp size={15} strokeWidth={2} />
                    </m.button>
                  )}
                </AnimatePresence>
              </div>
            </div>
          </div>
            </>
          )}
        </div>

        {/* Sub-Composer Transparent Adaptive ContextStrip (ResizeObserver ±16px hysteresis) */}
        <div
          ref={contextFooterRef}
          className={`orca-context-footer ${contextStripCompact ? 'is-compact' : ''}`}
          aria-label="当前执行上下文"
        >
          <div className="orca-context-footer-left">
            {onOpenMesh ? (
              <button
                type="button"
                className="orca-meta-btn"
                title={`执行节点：${effectiveHostName} · 查看设备网格`}
                onClick={onOpenMesh}
              >
                <Server size={12} strokeWidth={1.75} />
                <span className="orca-meta-item-label">{effectiveHostName}</span>
              </button>
            ) : (
              <span className="orca-meta-item" title={`执行节点：${effectiveHostName}`}>
                <Server size={12} strokeWidth={1.75} />
                <span className="orca-meta-item-label">{effectiveHostName}</span>
              </span>
            )}

            {onOpenWorktreeInfo ? (
              <button
                type="button"
                className="orca-meta-btn"
                title={`工作区：${effectiveRepoName} · ${effectiveWorktreeLabel}`}
                onClick={onOpenWorktreeInfo}
              >
                <Folder size={12} strokeWidth={1.75} />
                <span className="orca-meta-item-label">
                  {effectiveRepoName} · {effectiveWorktreeLabel}
                </span>
              </button>
            ) : (
              <span
                className="orca-meta-item"
                title={`工作区：${effectiveRepoName} · ${effectiveWorktreeLabel}`}
              >
                <Folder size={12} strokeWidth={1.75} />
                <span className="orca-meta-item-label">
                  {effectiveRepoName} · {effectiveWorktreeLabel}
                </span>
              </span>
            )}

            {onOpenGitPopover ? (
              <button
                type="button"
                className="orca-meta-btn orca-meta-branch"
                title={`Git 分支：${effectiveBranchName} · 点击提交、切换分支或管理 Worktree`}
                onClick={onOpenGitPopover}
              >
                <GitBranch size={12} strokeWidth={1.75} />
                <span className="orca-meta-mono">{effectiveBranchName}</span>
              </button>
            ) : (
              <span
                className="orca-meta-item orca-meta-branch"
                title={`Git 分支：${effectiveBranchName}`}
              >
                <GitBranch size={12} strokeWidth={1.75} />
                <span className="orca-meta-mono">{effectiveBranchName}</span>
              </span>
            )}

            {repoFirewall && (
              <span
                className="orca-meta-item orca-meta-firewall"
                title="本地防火墙已开启：隔离跨项目记忆并拦截远端节点 Bot 路由"
              >
                <Shield size={12} strokeWidth={1.75} />
                <span className="orca-meta-item-label">本地隔离</span>
              </span>
            )}
          </div>

          <div className="orca-context-footer-right">
            {hasStash && (
              <button
                type="button"
                className="orca-meta-btn orca-meta-stash"
                title={`存在已暂存草稿 · 点击或按 ${modKey}⇧S 恢复`}
                onClick={handleToggleDraftStash}
              >
                <ArchiveRestore size={12} strokeWidth={1.75} />
                <span className="orca-meta-item-label">恢复暂存</span>
              </button>
            )}
            <button
              type="button"
              className="orca-meta-btn"
              title={engineReadiness.tooltip}
              onClick={() => onOpenSettings?.(engine)}
            >
              <span
                className={`orca-meta-status-dot ${engineReadiness.dotClass}`}
                aria-hidden="true"
              />
              <span>
                {engineDisplayName} · {engineReadiness.label}
              </span>
              <ChevronRight size={11} strokeWidth={1.75} />
            </button>
          </div>
        </div>
      </div>
    </div>
  );
});

export const Composer = React.memo(ComposerInner);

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
  ArrowUp,
  AtSign,
  Check,
  ChevronRight,
  ChevronUp,
  Clock,
  FileCode,
  Folder,
  FolderPlus,
  GitBranch,
  Image as ImageIcon,
  MessageCircleQuestion,
  Paperclip,
  Play,
  Plus,
  Server,
  ShieldAlert,
  ShieldCheck,
  ShieldHalf,
  X,
  Zap,
} from 'kubai-icons-react/line';
import {
  flushComposerDrafts,
  getComposerDraftSnippets,
  getComposerDraftText,
  setComposerDraftSnippets,
  setComposerDraftText,
} from '../lib/composerDraftStore';
import {
  applyImagePlaceholderOps,
  insertImagePlaceholdersAtSelection,
  removeImagePlaceholderFromText,
  type PendingImagePlaceholderOp,
} from '../lib/imagePlaceholders';
import { useImeGuard } from '../lib/ime';
import { isTauriRuntime } from '../lib/ipc';
import type { ThreadContextUsage } from '../lib/streamStore';
import { formatCompactTokens } from '../lib/telemetry';
import type {
  AcpConfigOption,
  AcpPermissionRequestEvent,
  AcpPlanEntry,
  AcpSlashCommand,
  CustomAcpAgent,
  DiffFile,
  EngineHealthProbeResult,
  EngineId,
  EngineInfo,
  GlobalAgent,
  MascotApplyRequest,
  MascotDashboard,
  MascotQuickBotRequest,
  PermissionMode,
  PromptAttachment,
  PromptDeliveryPreference,
  SharedBotRecord,
  SteeringCapability,
  StreamItem,
  WorkerNode,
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
} from './ComposerMentionsPopover';
import { KeelMascotPet } from './KeelMascotPet';
import { ThinkingSpark } from './LiveStreamView';
import { ModelEffortPicker } from './ModelEffortPicker';
import { AnimatePresence, m } from 'motion/react';
import { FAST_EXIT, SPRING_SNAPPY } from '../lib/motion';
import { CollapseRegion } from './motion/CollapseRegion';
import { AnchoredPopover } from './motion/Overlays';
import type { KeelExtSettings } from './settings/extSettings';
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

export interface ComposerMascotProps {
  visible: boolean;
  hasError?: boolean;
  hasPendingAttention?: boolean;
  justFinishedTick?: number;
  dashboard: MascotDashboard | null;
  loadingDashboard?: boolean;
  refreshingAi?: boolean;
  extSettings: KeelExtSettings;
  onPopoverOpen?: () => void;
  onRefreshAi: (force?: boolean) => Promise<void>;
  onApplySuggestion: (req: MascotApplyRequest) => Promise<void>;
  onUndoAdaptation: (historyId: string) => Promise<void>;
  onQuickCreateBot: (req: MascotQuickBotRequest) => Promise<void>;
  onHidePet: () => Promise<void>;
  onOpenMascotChat: (initialMessage?: string) => void;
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
  /** Workspace file paths for `@file` & `@folder` mentions */
  workspaceFiles?: string[];
  /** Active Git diff files for `@diff` mentions */
  diffFiles?: DiffFile[];
  diffSummary?: string;
  recentCommits?: MentionCommitCandidate[];
  terminals?: MentionTerminalCandidate[];
  /** Optional custom handler when a slash command is chosen from the popover */
  onSlashCommand?: (item: ComposerSlashItem) => boolean | void;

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

  /* ── Perched Native Pixel Mascot 「Keel (@keel)」 ── */
  mascot?: ComposerMascotProps;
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

function PermissionShieldIcon({ mode, size = 15 }: { mode: PermissionMode; size?: number }) {
  if (mode === 'full_access') {
    return <ShieldAlert size={size} strokeWidth={1.65} trigger="none" />;
  }
  if (mode === 'auto_edits') {
    return <ShieldHalf size={size} strokeWidth={1.65} trigger="none" />;
  }
  return <ShieldCheck size={size} strokeWidth={1.65} trigger="none" />;
}

interface ContextRingMeterProps {
  usage?: ThreadContextUsage | null;
  hideWhenEmpty?: boolean;
  open?: boolean;
  onToggle?: () => void;
  children?: React.ReactNode;
}

function ContextRingMeter({
  usage,
  hideWhenEmpty = false,
  open = false,
  onToggle,
  children,
}: ContextRingMeterProps) {
  const hasUsage = Boolean(usage && usage.size > 0);
  if (!hasUsage && hideWhenEmpty) return null;

  const used = hasUsage ? Math.max(0, usage!.used) : 0;
  const size = hasUsage ? Math.max(1, usage!.size) : 0;
  const ratio = hasUsage ? Math.min(1, Math.max(0, used / size)) : 0;
  const pct = ratio * 100;
  const pctText =
    !hasUsage || used === 0
      ? '0%'
      : pct < 1
      ? '<1%'
      : `${Math.round(pct)}%`;

  const dashOffset =
    ratio <= 0
      ? RING_CIRCUMFERENCE
      : RING_CIRCUMFERENCE * (1 - Math.max(ratio, 0.06));

  const toneClass = pct >= 90 ? 'tone-danger' : pct >= 75 ? 'tone-warn' : '';

  const compactSummary = hasUsage
    ? `${formatCompactTokens(used)} / ${formatCompactTokens(size)} · ${pctText}`
    : '上下文窗口 · 0%';

  const detailSummary = hasUsage
    ? `${used.toLocaleString()} / ${size.toLocaleString()} tokens · 点击查看详情`
    : '点击查看预算详情与一键压缩';

  return (
    <div className="orca-ctx-ring-wrap">
      <button
        type="button"
        className={`orca-ctx-ring-btn ${open ? 'open' : ''}`}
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
          {hasUsage && used > 0 && (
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
      </button>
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
    workspaceFiles = [],
    diffFiles = [],
    diffSummary,
    recentCommits = [],
    terminals = [],
    onSlashCommand,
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
    mascot,
  },
  ref,
) {
  const editorInputRef = useRef<AtomicComposerInputHandle | null>(null);
  const anchorRef = useRef<HTMLDivElement | null>(null);
  const browserImageInputRef = useRef<HTMLInputElement | null>(null);
  const manualPathInputRef = useRef<HTMLInputElement | null>(null);

  const isControlledDraft = controlledDraft !== undefined;
  const effectiveDraftKey = !isControlledDraft && draftKey ? draftKey : null;
  const draftKeyRef = useRef<string | null>(effectiveDraftKey);
  draftKeyRef.current = effectiveDraftKey;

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
  const [mascotOpen, setMascotOpen] = useState(false);
  const [isTypingDraft, setIsTypingDraft] = useState(false);
  const typingTimerRef = useRef<number | null>(null);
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
    setIsTypingDraft(false);
    if (typingTimerRef.current !== null) {
      window.clearTimeout(typingTimerRef.current);
      typingTimerRef.current = null;
    }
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

  const markUserTyping = useCallback(() => {
    setIsTypingDraft(true);
    if (typingTimerRef.current !== null) {
      window.clearTimeout(typingTimerRef.current);
    }
    typingTimerRef.current = window.setTimeout(() => {
      typingTimerRef.current = null;
      setIsTypingDraft(false);
    }, 1400);
  }, []);

  useEffect(() => {
    return () => {
      if (typingTimerRef.current !== null) {
        window.clearTimeout(typingTimerRef.current);
        typingTimerRef.current = null;
      }
    };
  }, []);

  const closeComposerMenus = useCallback(() => {
    setPlusMenuOpen(false);
    setPermMenuOpen(false);
    setBudgetOpen(false);
    setMascotOpen(false);
    setMentionMenuOpen(false);
    setAgentMenuOpen(false);
  }, [setAgentMenuOpen, setMentionMenuOpen]);

  const handleToggleMascotPopover = useCallback(() => {
    setMascotOpen((prev) => {
      const next = !prev;
      if (next) {
        setPlusMenuOpen(false);
        setPermMenuOpen(false);
        setBudgetOpen(false);
        setMentionMenuOpen(false);
        setAgentMenuOpen(false);
        mascot?.onPopoverOpen?.();
      }
      return next;
    });
  }, [mascot, setAgentMenuOpen, setMentionMenuOpen]);

  const routedTargets = useMemo(
    () => extractRoutedTargets(draft, { bots, globalAgents, workers }),
    [draft, bots, globalAgents, workers],
  );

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
      const token =
        item.category === 'bot'
          ? item.token.startsWith('@')
            ? item.token
            : `@${item.token}`
          : item.token;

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
    [applyEditorDraft, caretPos, setMentionMenuOpen],
  );

  const handlePickSlashItem = useCallback(
    (item: ComposerSlashItem, trigger: ComposerTriggerMatch | null) => {
      const clearTrigger = () => {
        if (trigger) {
          const { nextDraft, nextCaret } = applyComposerMentionSelection(draftRef.current, trigger, '', {
            appendSpace: false,
          });
          applyEditorDraft(nextDraft, nextCaret, { skipFocus: true });
        }
      };

      if (item.name === 'delegate' && onOpenDelegateModal) {
        clearTrigger();
        setMentionMenuOpen(false);
        onOpenDelegateModal();
        return;
      }
      if (item.name === 'handoff' && onOpenHandoffModal) {
        clearTrigger();
        setMentionMenuOpen(false);
        onOpenHandoffModal();
        return;
      }
      if (onSlashCommand?.(item) === true) {
        clearTrigger();
        setMentionMenuOpen(false);
        return;
      }

      const insertion = item.insertText ?? `/${item.name}`;
      const { nextDraft, nextCaret } = applyComposerMentionSelection(draftRef.current, trigger, insertion, {
        appendSpace: true,
      });
      setMentionMenuOpen(false);
      applyEditorDraft(nextDraft, nextCaret);
    },
    [
      applyEditorDraft,
      onOpenDelegateModal,
      onOpenHandoffModal,
      onSlashCommand,
      setMentionMenuOpen,
    ],
  );

  const mentions = useComposerMentionsController({
    draft,
    caretPos,
    forcedMode: forcedMentionMode,
    onForcedModeClose: () => setMentionMenuOpen(false),
    bots,
    globalAgents,
    workers,
    files: workspaceFiles,
    diffFiles,
    diffSummary,
    commits: recentCommits,
    terminals,
    acpCommands,
    includeBuiltins: true,
    swarmInstalled,
    onSelectMention: handlePickMentionItem,
    onSelectSlash: handlePickSlashItem,
  });

  useEffect(() => {
    if (mentions.open || mascot?.visible === false) {
      setMascotOpen(false);
    }
  }, [mentions.open, mascot?.visible]);

  // Outside click + Escape dismissal for composer-local popovers
  useEffect(() => {
    if (!plusMenuOpen && !permMenuOpen && !budgetOpen && !mentionMenuOpen && !mentions.open) {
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
      if (e.key === 'Escape') {
        setPlusMenuOpen(false);
        setPermMenuOpen(false);
        setBudgetOpen(false);
        setMentionMenuOpen(false);
      }
    };
    window.addEventListener('mousedown', handlePointerDown, true);
    window.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.removeEventListener('mousedown', handlePointerDown, true);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [plusMenuOpen, permMenuOpen, budgetOpen, mentionMenuOpen, mentions, setMentionMenuOpen]);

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
      if (typingTimerRef.current !== null) {
        window.clearTimeout(typingTimerRef.current);
        typingTimerRef.current = null;
      }
      setIsTypingDraft(false);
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
      if (currentSnippets.length > 0) {
        updatePastedSnippets([]);
      }
      void onSend(expandedText, { ...opts, fromComposer: true });
    },
    [cancelComposerRafs, flushPendingImageOps, onSend, updatePastedSnippets],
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

  // 150ms Cmd/Ctrl hold preview while busy
  useEffect(() => {
    if (!isBusy) {
      setModPreviewActive(false);
      return;
    }
    let timer: number | null = null;
    const isModKey = (e: KeyboardEvent) => e.key === 'Meta' || e.key === 'Control';

    const onKeyDown = (e: KeyboardEvent) => {
      if (!isModKey(e) || e.repeat) return;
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
        {/* Perched Native Pixel Mascot 「Keel (@keel)」 */}
        {mascot && (
          <KeelMascotPet
            visible={mascot.visible}
            isBusy={isBusy}
            hasError={Boolean(acpError) || Boolean(mascot.hasError)}
            hasPendingAttention={
              Boolean(pendingPermission || pendingDecision) ||
              Boolean(mascot.hasPendingAttention)
            }
            isTyping={isTypingDraft}
            justFinishedTick={mascot.justFinishedTick}
            suppressOverlays={mentions.open}
            popoverOpen={mascotOpen}
            onTogglePopover={handleToggleMascotPopover}
            onClosePopover={() => setMascotOpen(false)}
            dashboard={mascot.dashboard}
            loadingDashboard={mascot.loadingDashboard}
            refreshingAi={mascot.refreshingAi}
            currentRepoName={repoName ?? null}
            extSettings={mascot.extSettings}
            permissionMode={effectivePermissionMode}
            onRefreshAi={mascot.onRefreshAi}
            onApplySuggestion={mascot.onApplySuggestion}
            onUndoAdaptation={mascot.onUndoAdaptation}
            onQuickCreateBot={mascot.onQuickCreateBot}
            onHidePet={mascot.onHidePet}
            onOpenMascotChat={mascot.onOpenMascotChat}
          />
        )}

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
            activeIndex={mentions.activeIndex}
            onActiveIndexChange={mentions.setActiveIndex}
            onSelectMention={(item) => handlePickMentionItem(item, mentions.trigger)}
            onSelectSlash={(item) => handlePickSlashItem(item, mentions.trigger)}
            onClose={() => {
              setMentionMenuOpen(false);
              mentions.dismiss();
            }}
            categoryFilter={mentions.categoryFilter}
            onCategoryFilterChange={mentions.setCategoryFilter}
            categoryCounts={mentions.categoryCounts}
            onManageAgents={onManageAgents}
          />
        )}

        {/* Parent Quiescence Tray: non-blocking live indicator for active background child tasks */}
        {!hideQuiescenceTray && quiescence && quiescence.pendingCount > 0 && (
          <div className="quiescence-tray" role="status" aria-live="polite">
            <div className="quiescence-tray-left">
              <ThinkingSpark active />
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
                      <X size={13} strokeWidth={1.6} trigger="none" />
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
                        <FolderPlus size={14} strokeWidth={1.6} trigger="none" />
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
                      <Play size={14} strokeWidth={1.6} trigger="none" />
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
                      <MessageCircleQuestion size={13} strokeWidth={1.8} trigger="none" />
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
                      <ChevronUp size={12} strokeWidth={1.9} trigger="none" />
                    </span>
                  </button>
                );
              })()}

              {isDraggingFiles && (
            <div className="orca-composer-drop-hint" aria-live="polite">
              <Paperclip size={14} strokeWidth={1.6} trigger="none" />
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

          {/* Top Multi-Target @Bot Routing Preview Strip */}
          {(routedTargets.length > 0 || activeMention) && (
            <div className="orca-routing-bar" aria-label="本轮路由目标预览">
              <span className="orca-routing-label">
                <AtSign size={12} strokeWidth={1.7} trigger="none" />
                <span>
                  {routedTargets.length > 0
                    ? routedTargets.every((t) => t.kind === 'worker')
                      ? routedTargets.length > 1
                        ? `并行干预 Swarm · ${routedTargets.length}`
                        : '干预 Swarm'
                      : routedTargets.length > 1
                      ? `并行子任务路由 · ${routedTargets.length}`
                      : '子任务路由'
                    : '路由目标'}
                </span>
              </span>
              <div className="orca-routing-chips">
                {routedTargets.map((target) => {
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
                        <X size={11} strokeWidth={1.75} trigger="none" />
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
                        <X size={11} strokeWidth={1.75} trigger="none" />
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
              disabled={disabled}
              placeholder={resolvedPlaceholder}
              ariaLabel="对话输入框"
              ime={composerIme}
              onPaste={onPaste}
              onLongPaste={handleLongPasteCollapse}
              onDropImageFiles={handleDropImageFiles}
              onCompositionUpdate={() => {
                markUserTyping();
              }}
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
                if (val.length > 0) {
                  markUserTyping();
                } else {
                  setIsTypingDraft(false);
                }
                if (plusMenuOpen || permMenuOpen || budgetOpen || agentMenuOpen || mascotOpen) {
                  setPlusMenuOpen(false);
                  setPermMenuOpen(false);
                  setBudgetOpen(false);
                  setAgentMenuOpen(false);
                  setMascotOpen(false);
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
              onPreKeyDown={(e) => mentions.handleKeyDown(e)}
              onPostKeyDown={(e) => {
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
                  <Plus size={16} strokeWidth={1.7} trigger="none" />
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
                      <ImageIcon size={15} strokeWidth={1.6} trigger="none" />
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
                          <FileCode size={15} strokeWidth={1.6} trigger="none" />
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
                          <Folder size={15} strokeWidth={1.6} trigger="none" />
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
                      <AtSign size={15} strokeWidth={1.6} trigger="none" />
                    </span>
                    <span className="orca-popover-row-copy">
                      <span className="orca-popover-row-title">召唤 Bot / 斜杠命令</span>
                      <span className="orca-popover-row-sub">选择专业 Bot 或委派子任务</span>
                    </span>
                    <span className="orca-popover-row-end">@ /</span>
                  </button>
                </AnchoredPopover>
              </div>

              <div className="orca-ctl-anchor">
                <button
                  type="button"
                  className={`orca-icon-trigger ${permMenuOpen ? 'open' : ''} ${
                    effectivePermissionMode === 'full_access'
                      ? 'perm-full'
                      : effectivePermissionMode === 'auto_edits'
                      ? 'perm-auto'
                      : ''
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
                  <PermissionShieldIcon mode={effectivePermissionMode} size={15} />
                </button>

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
                            <Check size={13} strokeWidth={1.8} trigger="none" />
                          </span>
                        )}
                      </button>
                    );
                  })}
                </AnchoredPopover>
              </div>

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

            {/* Right Controls: Compact Model+Effort Picker, Circular Context Ring, Stop/Send */}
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
                  {isBusy && modPreviewActive && modPreviewActionLabel && (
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

                  {isBusy && hasContent && (
                    <m.button
                      key="queue-btn"
                      type="button"
                      className="orca-action-btn queue-btn"
                      aria-label={
                        modPreviewActive && modPreviewActionLabel
                          ? modPreviewActionLabel
                          : effectiveQueueDefault
                          ? '加入待发送队列'
                          : '中途注入当前轮'
                      }
                      title={
                        supportsTrueSteer
                          ? effectiveQueueDefault
                            ? `加入待发送队列（Enter）· ${modKey}↵ 可直接中途注入`
                            : `直接中途注入（Enter）· ${modKey}↵ 可改为排队`
                          : `加入待发送队列（Enter）· ${modKey}↵ 可打断并发送`
                      }
                      disabled={disabled}
                      initial={{ opacity: 0, scale: 0.78, x: 4 }}
                      animate={{ opacity: 1, scale: 1, x: 0, transition: SPRING_SNAPPY }}
                      exit={{ opacity: 0, scale: 0.78, x: 4, transition: FAST_EXIT }}
                      whileTap={{ scale: 0.92 }}
                      onClick={() => {
                        if (modPreviewActive) {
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
                      {(!effectiveQueueDefault && !modPreviewActive) ||
                      (modPreviewActive && effectiveQueueDefault) ? (
                        <Zap size={14} strokeWidth={1.7} trigger="none" />
                      ) : (
                        <Clock size={14} strokeWidth={1.7} trigger="none" />
                      )}
                    </m.button>
                  )}

                  {isBusy ? (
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
                      onClick={() => onCancel?.()}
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
                      onClick={() => submitCurrentDraft()}
                    >
                      <ArrowUp size={15} strokeWidth={2} trigger="none" />
                    </m.button>
                  )}
                </AnimatePresence>
              </div>
            </div>
          </div>
            </>
          )}
        </div>

        {/* Sub-Composer Context Meta Footer (12px muted monochrome strip) */}
        <div className="orca-context-footer" aria-label="当前执行上下文">
          <div className="orca-context-footer-left">
            {onOpenMesh ? (
              <button
                type="button"
                className="orca-meta-btn"
                title={`执行节点：${effectiveHostName} · 查看设备网格`}
                onClick={onOpenMesh}
              >
                <Server size={12} strokeWidth={1.6} trigger="none" />
                <span className="orca-meta-item-label">{effectiveHostName}</span>
              </button>
            ) : (
              <span className="orca-meta-item" title={`执行节点：${effectiveHostName}`}>
                <Server size={12} strokeWidth={1.6} trigger="none" />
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
                <Folder size={12} strokeWidth={1.6} trigger="none" />
                <span className="orca-meta-item-label">
                  {effectiveRepoName} · {effectiveWorktreeLabel}
                </span>
              </button>
            ) : (
              <span
                className="orca-meta-item"
                title={`工作区：${effectiveRepoName} · ${effectiveWorktreeLabel}`}
              >
                <Folder size={12} strokeWidth={1.6} trigger="none" />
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
                <GitBranch size={12} strokeWidth={1.6} trigger="none" />
                <span className="orca-meta-mono">{effectiveBranchName}</span>
              </button>
            ) : (
              <span
                className="orca-meta-item orca-meta-branch"
                title={`Git 分支：${effectiveBranchName}`}
              >
                <GitBranch size={12} strokeWidth={1.6} trigger="none" />
                <span className="orca-meta-mono">{effectiveBranchName}</span>
              </span>
            )}
          </div>

          <div className="orca-context-footer-right">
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
              <ChevronRight size={11} strokeWidth={1.6} trigger="none" />
            </button>
          </div>
        </div>
      </div>
    </div>
  );
});

export const Composer = React.memo(ComposerInner);

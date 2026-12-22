import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  AtSign,
  Blocks,
  BookOpen,
  Camera,
  Check,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CircleDot,
  CircleStop,
  Code,
  Copy,
  Download,
  ExternalLink,
  Eye,
  FileDiff,
  FileText,
  GitFork,
  GitPullRequest,
  Globe,
  Image,
  Kanban,
  Layers,
  LoaderCircle,
  Maximize,
  MessageCircle,
  MessageSquare,
  Minimize,
  Monitor,
  MonitorPlay,
  Palette,
  PanelBottomClose,
  PanelBottomOpen,
  Play,
  Plug,
  Plus,
  RotateCw,
  Search,
  Send,
  ShieldCheck,
  Smartphone,
  Sparkles,
  Terminal,
  Users,
  Wrench,
  X,
} from 'kubai-icons-react/line';
import { GLOBAL_SPACE_ID } from '../data/seed';
import {
  buildSandboxedHtmlDoc,
  buildSandboxedSvgDoc,
  isSvgArtifactSource,
} from '../lib/artifactPreview';
import {
  isExtensionRunnable,
  type ExtensionHostRuntime,
} from '../lib/extensionHostRuntime';
import { useImeGuard } from '../lib/ime';
import { ipc, openExternalUrl } from '../lib/ipc';
import { useThreadStreamSnapshot } from '../lib/streamStore';
import { resolveTodoStageTabIndicator } from '../lib/subthreadLiveProgress';
import { formatTtft } from '../lib/telemetry';
import {
  extractExtensionIdFromStageTab,
  isExtensionStageTab,
  makeExtensionStageTab,
  type AcpPlanEntry,
  type AiReviewFinding,
  type AiSelfReviewReport,
  type ArtifactRevision,
  type BotTodoRecord,
  type BuiltinStageTab,
  type DesktopMediaStatusSnapshot,
  type DiffFile,
  type DispatchSwarmWorkerRequest,
  type DocumentAnnotation,
  type EngineId,
  type EngineInfo,
  type ForgeCiCheck,
  type ForgeIssueItem,
  type ForgePrStatus,
  type ForgeRepoInfo,
  type ForgeReviewComment,
  type LivingArtifact,
  type MeshNodeRecord,
  type NativeSwarmSnapshot,
  type ProjectRun,
  type ScopedGitDiffResponse,
  type SharedBotRecord,
  type StageTab,
  type StructuredQuestionAnswer,
  type SwarmBoardPost,
  type SwarmWorkerSpec,
  type ThemeId,
  type TurnCheckpointRecord,
  type WorkerNode,
  type WorkerStatus,
} from '../types/ipc';
import type {
  ExtensionDescriptor,
  ExtensionStageTabIcon,
  PendingOriginPrompt,
} from '../types/extensions';
import { AiReviewFindingsStrip, type TurnScopeOption } from './AiReviewFindingsStrip';
import { ArtifactStageWorkbench } from './ArtifactPreview';
import { BotTodoStagePanel } from './BotTodoStagePanel';
import { ThinkingSpark } from './LiveStreamView';
import { MarkdownContent } from './MarkdownContent';
import { ChildThreadStagePanel } from './ChildThreadStagePanel';
import type { DelegationCardItem } from './DelegationCard';
import { DiffReviewPanel, type DiffScope } from './DiffReviewPanel';
import { FilePreviewPanel, type OpenFilePreviewItem } from './FilePreviewPanel';
import { MultiTerminalPanel } from './MultiTerminalPanel';
import { NativeSwarmOverview } from './NativeSwarmOverview';
import { PlanArtifactAnnotator } from './PlanArtifactAnnotator';
import { PrChecksBanner } from './PrChecksBanner';
import { RemoteViewportPanel } from './RemoteViewportPanel';
import {
  isValidStageTab,
  RightStageSplitContainer,
  useRightStageThreadMemory,
} from './RightStageSplitContainer';
import { SelfDebugStagePanel } from './SelfDebugStagePanel';
import { ExtensionStagePanel } from './ExtensionStagePanel';
import { WorkspaceCodeSearchPanel } from './WorkspaceCodeSearchPanel';
import { CollapseRegion } from './motion/CollapseRegion';
import { AnchoredPopover } from './motion/Overlays';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { AgentAvatar, ENGINE_META, EngineLogo } from './VendorLogo';

const EMPTY_BOTS: SharedBotRecord[] = [];
const EMPTY_BOT_TODOS: BotTodoRecord[] = [];
const EMPTY_EXTENSIONS: ExtensionDescriptor[] = [];

function renderExtensionStageIcon(icon?: ExtensionStageTabIcon): React.ReactNode {
  switch (icon) {
    case 'layers':
      return <Layers size={14} strokeWidth={1.6} trigger="none" />;
    case 'plug':
      return <Plug size={14} strokeWidth={1.6} trigger="none" />;
    case 'kanban':
      return <Kanban size={14} strokeWidth={1.6} trigger="none" />;
    case 'globe':
      return <Globe size={14} strokeWidth={1.6} trigger="none" />;
    case 'terminal':
      return <Terminal size={14} strokeWidth={1.6} trigger="none" />;
    case 'book-open':
      return <BookOpen size={14} strokeWidth={1.6} trigger="none" />;
    case 'blocks':
    default:
      return <Blocks size={14} strokeWidth={1.6} trigger="none" />;
  }
}

function workerStatusLabel(status: WorkerStatus): string {
  if (status === 'run') return '运行中';
  if (status === 'wait') return '等待中';
  if (status === 'done') return '已完成';
  return '需关注';
}

/**
 * Extract the latest complete, readable reasoning line/sentence for Swarm worker cards
 * without ever slicing mid-word from the left.
 */
function extractCleanThoughtPreview(thought: string): string {
  const clean = thought.trim();
  if (!clean) return '';
  const lines = clean
    .split('\n')
    .map((l) => l.replace(/^#{1,4}\s+/, '').replace(/\*\*/g, '').trim())
    .filter(Boolean);
  if (!lines.length) return '';

  const latest = lines[lines.length - 1];
  if (latest.length <= 140) return latest;

  // Prefer the last complete sentence inside the line (handles both CJK and English)
  const sentences = latest
    .split(/(?<=[。！？；.!?])\s*/)
    .map((s) => s.trim())
    .filter(Boolean);
  const lastSentence = sentences[sentences.length - 1] ?? latest;
  if (lastSentence.length <= 140) return lastSentence;

  // Trim cleanly from the right at a word boundary so we never start mid-word
  const clipped = lastSentence.slice(0, 138);
  const lastSpace = clipped.lastIndexOf(' ');
  const safeEnd = lastSpace > 90 ? lastSpace : clipped.length;
  return `${clipped.slice(0, safeEnd).trimEnd()}…`;
}

function renderBoardPostText(text: string): React.ReactNode {
  const parts = text.split(/(`[^`]+`|@[a-zA-Z0-9_-]+)/g);
  return parts.map((part, i) => {
    if (part.startsWith('`') && part.endsWith('`')) return <code key={i}>{part.slice(1, -1)}</code>;
    if (/^@[a-zA-Z0-9_-]+$/.test(part)) return <span key={i} className="mention-ink">{part}</span>;
    return <React.Fragment key={i}>{part}</React.Fragment>;
  });
}

function detectActiveBoardMention(
  value: string,
  cursor: number,
): { start: number; end: number; query: string } | null {
  const safeCursor = Math.max(0, Math.min(cursor, value.length));
  const before = value.slice(0, safeCursor);
  const match = /(?:^|\s)@([a-zA-Z0-9_-]*)$/.exec(before);
  if (!match) return null;
  const atIndex = before.lastIndexOf('@');
  if (atIndex < 0) return null;
  return { start: atIndex, end: safeCursor, query: match[1] };
}

export function StatusGlyph({ status, size = 14 }: { status: WorkerStatus; size?: number }) {
  if (status === 'done') return <CircleCheck size={size} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />;
  if (status === 'gate') return <CircleAlert size={size} strokeWidth={1.6} color="var(--warn-ink)" trigger="none" />;
  if (status === 'run') return <Activity size={size} strokeWidth={1.6} color="var(--accent-signal)" trigger="none" />;
  return <CircleDot size={size} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
}

const SwarmWorkerLivePanel = React.memo(function SwarmWorkerLivePanel({
  threadId,
  worker,
  board,
  onCancelSession,
  onOpenFile,
}: {
  threadId: string;
  worker: WorkerNode;
  board: SwarmBoardPost[];
  onCancelSession: (sessionId: string, workerSlug?: string) => void;
  onOpenFile?: (localPath: string) => void;
}) {
  const snap = useThreadStreamSnapshot(`${threadId}::swarm::${worker.slug}`);
  const [thoughtExpanded, setThoughtExpanded] = useState(false);

  useEffect(() => {
    setThoughtExpanded(false);
  }, [threadId, worker.slug]);

  const latestPost = useMemo(
    () => [...board].reverse().find((p) => p.from === worker.slug),
    [board, worker.slug],
  );

  const rawThought = snap?.thought.trim() ?? '';
  const thoughtPreview = useMemo(() => extractCleanThoughtPreview(rawThought), [rawThought]);
  const hasText = Boolean(snap?.text.trim());
  const hasTool = Boolean(snap?.toolName);
  const hasThought = rawThought.length > 0;
  const isConnectingOnly = Boolean(snap && !hasThought && !hasTool && !hasText);

  return (
    <div className="worker-live-panel">
      <div className="worker-live-head">
        <span className="worker-live-title">
          <span className="mono">@{worker.slug}</span>
          <span className="stage-meta">· {worker.group}</span>
        </span>
        <div className="worker-live-right">
          {snap ? (
            <>
              {snap.ttftMs != null && (
                <span className="worker-live-ttft" title={`首字延迟 ${Math.round(snap.ttftMs)}ms`}>
                  TTFT {formatTtft(snap.ttftMs)}
                </span>
              )}
              <span className="tag">实时执行中</span>
              <button
                type="button"
                className="link-btn danger"
                onClick={() => onCancelSession(snap.sessionId, worker.slug)}
              >
                停止
              </button>
            </>
          ) : (
            <span className="stage-meta">
              {worker.status === 'wait'
                ? '等待上游节点'
                : worker.status === 'done'
                ? '本阶段已完成'
                : worker.status === 'gate'
                ? '需要关注'
                : '运行中'}
            </span>
          )}
        </div>
      </div>

      {snap ? (
        <div className="worker-live-body">
          {isConnectingOnly && (
            <div className="worker-live-connecting">
              <ThinkingSpark active />
              <span>正在连接智能体…</span>
            </div>
          )}

          {hasThought && (
            <div className={`worker-live-thought ${thoughtExpanded ? 'open' : ''}`}>
              <button
                type="button"
                className="worker-live-thought-row"
                aria-expanded={thoughtExpanded}
                onClick={() => setThoughtExpanded((v) => !v)}
              >
                <ThinkingSpark active={!hasText} />
                <span className="worker-live-thought-preview">{thoughtPreview}</span>
                <ChevronRight size={12} strokeWidth={1.6} className="worker-thought-chev" trigger="none" />
              </button>
              {thoughtExpanded && (
                <div className="worker-live-thought-full">{rawThought}</div>
              )}
            </div>
          )}

          {hasTool && snap.toolName && (
            <div className="worker-live-meta active">
              <Wrench size={12} strokeWidth={1.6} color="var(--accent-signal)" trigger="none" />
              <span>正在调用 {snap.toolName}</span>
            </div>
          )}

          {hasText && (
            <div className="worker-live-stream">
              <MarkdownContent text={snap.text.slice(-2400)} streaming onOpenFile={onOpenFile} />
            </div>
          )}
        </div>
      ) : latestPost ? (
        <div className="worker-live-body">
          <div className="worker-live-stream">
            <MarkdownContent text={latestPost.text} onOpenFile={onOpenFile} />
          </div>
        </div>
      ) : (
        <div className="worker-live-empty">
          {worker.status === 'wait'
            ? '等待上游依赖节点完成后自动启动。'
            : '正在等待该节点返回实时进展，也可打开右侧「Shell」查看工作区。'}
        </div>
      )}
    </div>
  );
});

function isBrowserPreviewableArtifact(art: LivingArtifact, isSvg?: boolean): boolean {
  if (art.kind === 'doc') return false;
  return art.kind === 'ui' || (isSvg ?? isSvgArtifactSource(art.source));
}

interface RightStageProps {
  theme: ThemeId;
  proj: ProjectRun;
  repoPath: string;
  engines: EngineInfo[];
  leadEngine: EngineId;
  selectedWorker: WorkerNode | undefined;
  swarmInstalled: boolean;
  openStageTabs: StageTab[];
  stageTab: StageTab;
  stageOpen: boolean;
  stageFull: boolean;
  sideCollapsed: boolean;
  launcherOpen: boolean;
  selectedArtId: string | null;
  openFiles: OpenFilePreviewItem[];
  activeFilePreviewId: string | null;
  onSelectPreviewFile: (id: string) => void;
  onClosePreviewFile: (id: string) => void;
  onReloadPreviewFile: (item: OpenFilePreviewItem) => void;
  refreshingDiff: boolean;
  onSetStageTab: (tab: StageTab) => void;
  onOpenRightTab: (tab: StageTab) => void;
  onCloseRightTab: (tab: StageTab) => void;
  onSetLauncherOpen: (v: boolean | ((prev: boolean) => boolean)) => void;
  onToggleStageFull: () => void;
  onCloseStage: () => void;
  onOpenExtensionsAde: () => void;
  onSelectFileIdx: (idx: number) => void;
  onRefreshGitDiff: () => Promise<void>;
  onAddInlineNote: (fileIdx: number, line: number, text: string) => Promise<void>;
  onRemoveInlineNote: (noteId: string) => void;
  onDispatchFeedback: () => Promise<void>;
  onSelectArtifact: (artId: string) => void;
  onSelectWorker: (workerId: string) => void;
  onDispatchSwarmWorker: (req: DispatchSwarmWorkerRequest) => Promise<void>;
  onStopAllSwarm: () => void;
  onSteerWorker: (workerSlug: string) => void;
  onPostBoardMessage: (text: string) => Promise<void>;
  onGraduateSwarm: (goal: string, workerSpecs?: SwarmWorkerSpec[]) => Promise<void>;
  onCancelSession: (sessionId: string, workerSlug?: string) => void;
  onOpenFile: (localPath: string) => void;
  onSendSideChat: (text: string) => Promise<string>;
  onAttachPty: (ptyKey: string, cwd: string, cols?: number, rows?: number) => Promise<void>;
  onDetachPty: (ptyKey: string) => Promise<void>;
  onSendPtyCommand: (ptyKey: string, cmd: string) => Promise<void>;
  onToggleTestsPopover: () => void;
  onSendPrompt?: (text: string) => Promise<void>;
  onNotify: (text: string, tone?: 'emerald' | 'amber') => void;
  childThreads: ProjectRun[];
  selectedChildId: string | null;
  onSelectChildThread: (childThreadId: string | null) => void;
  onOpenChildInMain: (childThreadId: string) => void;
  onOpenChildDiff: (child: ProjectRun) => void;
  onSendChildMessage: (childThreadId: string, text: string) => Promise<void>;
  onReplyDelegatedQuestion: (childThreadId: string, questionId: string, answer: string) => Promise<void>;
  onCancelDelegatedChild: (childThreadId: string) => void;
  onStopAllChildren: () => void;
  onOpenDelegateModal: () => void;
  meshNodes?: MeshNodeRecord[];
  nativeSwarm?: NativeSwarmSnapshot | null;
  nativeSwarmRefreshNonce?: number;
  nativeSwarmSupported?: boolean;
  nativeSwarmPendingGoal?: string | null;
  isThreadBusy?: boolean;
  remoteDebugNodeId?: string | null;
  onSelectRemoteDebugNode?: (nodeId: string) => void;
  onOpenMeshView?: () => void;
  desktopStatus?: DesktopMediaStatusSnapshot | null;
  onDesktopStatusChange?: (next: DesktopMediaStatusSnapshot) => void;
  onReferenceInChat?: (mentionText: string) => void;
  onSendTerminalErrorToChat?: (snippet: string) => void;
  onOpenCommitPopover?: () => void;
  onOpenUrl?: (url: string) => void;
  planEntries?: AcpPlanEntry[];
  planEntriesByThread?: Record<string, AcpPlanEntry[]>;
  onHydratePlanEntries?: (threadId: string, entries: AcpPlanEntry[]) => void;
  checkpoints?: TurnCheckpointRecord[];
  onImportIssueAsTask?: (issue: ForgeIssueItem) => Promise<void> | void;
  /** Incremented whenever live file watcher reports changes in active workspace */
  workspaceFilesChangedNonce?: number;
  /** Imperative request (e.g. ⌘⇧G) to switch Files tab sub-mode to tree or code search */
  filesSubModeRequest?: { mode: 'tree' | 'search'; nonce: number } | null;
  /** Notify parent when SwarmWorkerInspector drawer opens/closes */
  onSwarmInspectorOpenChange?: (open: boolean) => void;
  /* ── Bot TodoList & Non-Blocking Sidebar Decisions (v1.2) ── */
  activeBotId?: string | null;
  bots?: SharedBotRecord[];
  botTodos?: BotTodoRecord[];
  selectedTodoRef?: string | null;
  todoRefreshNonce?: number;
  submittingQuestionSetId?: string | null;
  onSelectTodo?: (todoRef: string | null) => void;
  onOpenTodoThread?: (threadId: string) => void;
  onOpenTodoSubtask?: (childThreadId: string) => void;
  onSubmitQuestionAnswers?: (
    questionSetId: string,
    answers: StructuredQuestionAnswer[],
  ) => Promise<void> | void;
  onBotTodosChanged?: () => void;
  /* ── External Extension Sandbox Stage (v1) ── */
  installedExtensions?: ExtensionDescriptor[];
  extRuntime?: ExtensionHostRuntime;
  onOpenExtensionSettings?: (extId: string) => void;
  onApproveExtensionOrigin?: (extId: string, pending: PendingOriginPrompt) => Promise<void> | void;
  onRequestExtensionReconsent?: (ext: ExtensionDescriptor) => void;
  onReloadExtension?: (extId: string) => Promise<unknown> | void;
}

export function RightStage({
  theme,
  proj,
  repoPath,
  engines,
  leadEngine,
  selectedWorker,
  swarmInstalled,
  openStageTabs,
  stageTab,
  stageOpen,
  stageFull,
  sideCollapsed,
  launcherOpen,
  selectedArtId,
  openFiles,
  activeFilePreviewId,
  onSelectPreviewFile,
  onClosePreviewFile,
  onReloadPreviewFile,
  refreshingDiff,
  onSetStageTab,
  onOpenRightTab,
  onCloseRightTab,
  onSetLauncherOpen,
  onToggleStageFull,
  onCloseStage,
  onOpenExtensionsAde,
  onSelectFileIdx,
  onRefreshGitDiff,
  onAddInlineNote,
  onRemoveInlineNote,
  onDispatchFeedback,
  onSelectArtifact,
  onSelectWorker,
  onDispatchSwarmWorker,
  onStopAllSwarm,
  onSteerWorker,
  onPostBoardMessage,
  onGraduateSwarm,
  onCancelSession,
  onOpenFile,
  onSendSideChat,
  onAttachPty,
  onDetachPty,
  onSendPtyCommand,
  onToggleTestsPopover,
  onSendPrompt,
  onNotify,
  childThreads,
  selectedChildId,
  onSelectChildThread,
  onOpenChildInMain,
  onOpenChildDiff,
  onSendChildMessage,
  onReplyDelegatedQuestion,
  onCancelDelegatedChild,
  onStopAllChildren,
  onOpenDelegateModal,
  meshNodes = [],
  nativeSwarm: nativeSwarmProp = null,
  nativeSwarmRefreshNonce = 0,
  nativeSwarmSupported = false,
  nativeSwarmPendingGoal = null,
  isThreadBusy = false,
  remoteDebugNodeId = null,
  onSelectRemoteDebugNode,
  onOpenMeshView,
  desktopStatus = null,
  onDesktopStatusChange,
  onReferenceInChat,
  onSendTerminalErrorToChat,
  onOpenCommitPopover,
  onOpenUrl,
  planEntries = [],
  planEntriesByThread,
  onHydratePlanEntries,
  checkpoints = [],
  onImportIssueAsTask,
  workspaceFilesChangedNonce = 0,
  filesSubModeRequest = null,
  onSwarmInspectorOpenChange,
  activeBotId = null,
  bots = EMPTY_BOTS,
  botTodos = EMPTY_BOT_TODOS,
  selectedTodoRef = null,
  todoRefreshNonce = 0,
  submittingQuestionSetId = null,
  onSelectTodo,
  onOpenTodoThread,
  onOpenTodoSubtask,
  onSubmitQuestionAnswers,
  onBotTodosChanged,
  installedExtensions = EMPTY_EXTENSIONS,
  extRuntime,
  onOpenExtensionSettings,
  onApproveExtensionOrigin,
  onRequestExtensionReconsent,
  onReloadExtension,
}: RightStageProps) {
  const [artViewMode, setArtViewMode] = useState<'preview' | 'source'>('preview');
  const [mockupDevice, setMockupDevice] = useState<'desktop' | 'mobile'>('desktop');
  const [openingArtifactInBrowser, setOpeningArtifactInBrowser] = useState(false);
  const openingArtifactRef = useRef(false);
  const [filesSubMode, setFilesSubMode] = useState<'tree' | 'search'>('tree');
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const lastFilesSubModeNonceRef = useRef<number>(0);

  // Scoped Git Diff state (all / unstaged / staged / branch)
  const [diffScope, setDiffScope] = useState<DiffScope>('all');
  const [scopedDiff, setScopedDiff] = useState<ScopedGitDiffResponse | null>(null);
  const [stagedPaths, setStagedPaths] = useState<string[]>([]);
  const [loadingScopedDiff, setLoadingScopedDiff] = useState(false);

  // Track R: Forge PR / CI / Issues + Turn-Scoped Diff + Independent AI Self-Review
  const [forgeRepoInfo, setForgeRepoInfo] = useState<ForgeRepoInfo | null>(null);
  const [prStatus, setPrStatus] = useState<ForgePrStatus | null>(null);
  const [loadingPr, setLoadingPr] = useState(false);
  const [prError, setPrError] = useState<string | null>(null);
  const [fixingCheckId, setFixingCheckId] = useState<string | null>(null);
  const [addressingCommentId, setAddressingCommentId] = useState<string | null>(null);

  const [reviewCheckpoints, setReviewCheckpoints] = useState<TurnCheckpointRecord[]>(checkpoints);
  const [selectedReviewScopeId, setSelectedReviewScopeId] = useState<string>('working');
  const [turnScopedDiff, setTurnScopedDiff] = useState<ScopedGitDiffResponse | null>(null);
  const [diffHighlightTarget, setDiffHighlightTarget] = useState<{
    path: string;
    line: number;
    nonce: number;
  } | null>(null);

  const [aiReviewReport, setAiReviewReport] = useState<AiSelfReviewReport | null>(null);
  const [aiReviewFindings, setAiReviewFindings] = useState<AiReviewFinding[]>([]);
  const [runningAiReview, setRunningAiReview] = useState(false);
  const [aiReviewError, setAiReviewError] = useState<string | null>(null);
  const [fixingFindingId, setFixingFindingId] = useState<string | null>(null);

  // Track Q: Plan / Artifact Inline Annotations & Revision History
  const [annotationsByKey, setAnnotationsByKey] = useState<Record<string, DocumentAnnotation[]>>({});
  const [revisionsByKey, setRevisionsByKey] = useState<Record<string, ArtifactRevision[]>>({});
  const [loadingRevisionsKey, setLoadingRevisionsKey] = useState<string | null>(null);
  const [revisingDoc, setRevisingDoc] = useState(false);
  const [approvingPlan, setApprovingPlan] = useState(false);
  const [viewingPlanVirtualDoc, setViewingPlanVirtualDoc] = useState(false);
  const [isArtifactFullscreen, setIsArtifactFullscreen] = useState(false);

  // Native Antigravity /swarm snapshot (unified with Keel MCP Swarm)
  const [fetchedNativeSwarm, setFetchedNativeSwarm] = useState<NativeSwarmSnapshot | null>(null);
  const [swarmViewMode, setSwarmViewMode] = useState<'overview' | 'dag'>('overview');

  const [sideChatInput, setSideChatInput] = useState('');
  const [sideChatBusy, setSideChatBusy] = useState(false);
  const [sideChatByThread, setSideChatByThread] = useState<
    Record<string, Array<{ id: string; me: boolean; text: string; isError?: boolean }>>
  >({});

  const [boardDraft, setBoardDraft] = useState('');
  const [boardCursor, setBoardCursor] = useState(0);
  const [boardMentionDismissedAt, setBoardMentionDismissedAt] = useState<number | null>(null);
  const [boardMentionIdx, setBoardMentionIdx] = useState(0);
  const boardInputRef = useRef<HTMLInputElement>(null);
  const boardIme = useImeGuard();

  // Real inline "+ 添加成员" dispatch form state
  const [addWorkerOpen, setAddWorkerOpen] = useState(false);
  const [addWorkerSlug, setAddWorkerSlug] = useState('');
  const [addWorkerGroup, setAddWorkerGroup] = useState('并行执行');
  const [addWorkerEngine, setAddWorkerEngine] = useState<EngineId>(leadEngine);
  const [addWorkerStage, setAddWorkerStage] = useState<1 | 2 | 3>(2);
  const [addWorkerBrief, setAddWorkerBrief] = useState('');
  const [addWorkerIsolated, setAddWorkerIsolated] = useState(true);
  const [addWorkerBusy, setAddWorkerBusy] = useState(false);

  const readyEngines = useMemo(
    () => engines.filter((e) => e.enabled && e.supportsAcp),
    [engines],
  );
  const [swarmGoalDraft, setSwarmGoalDraft] = useState('');
  const [swarmLaunching, setSwarmLaunching] = useState(false);
  const [prDrawerPref, setPrDrawerPref] = useState<'auto' | 'open' | 'closed'>('auto');
  const [aiReviewDrawerPref, setAiReviewDrawerPref] = useState<'auto' | 'open' | 'closed'>('auto');

  useEffect(() => {
    setAddWorkerEngine(leadEngine);
  }, [leadEngine]);

  useEffect(() => {
    setAddWorkerOpen(false);
    setBoardMentionDismissedAt(null);
    setSelectedReviewScopeId('working');
    setTurnScopedDiff(null);
    setAiReviewReport(null);
    setAiReviewError(null);
    setDiffHighlightTarget(null);
    setViewingPlanVirtualDoc(false);
    setFetchedNativeSwarm(null);
    setPrDrawerPref('auto');
    setAiReviewDrawerPref('auto');
  }, [proj.id]);

  useEffect(() => {
    setReviewCheckpoints(checkpoints);
  }, [checkpoints]);

  useEffect(() => {
    if (selectedArtId) {
      setViewingPlanVirtualDoc(false);
    }
  }, [selectedArtId]);

  const boardMentionMatch = useMemo(() => {
    const m = detectActiveBoardMention(boardDraft, boardCursor);
    if (!m) return null;
    if (boardMentionDismissedAt !== null && boardMentionDismissedAt === m.start) return null;
    return m;
  }, [boardDraft, boardCursor, boardMentionDismissedAt]);

  const filteredBoardMentions = useMemo(() => {
    if (!boardMentionMatch) return [];
    const q = boardMentionMatch.query.toLowerCase();
    const entries: Array<{
      slug: string;
      label: string;
      subtitle: string;
      isAll: boolean;
      engine?: EngineId;
      status?: WorkerStatus;
    }> = [
      { slug: 'all', label: '@all', subtitle: '广播给全部成员', isAll: true },
      ...proj.workers.map((w) => {
        const clean = w.slug.replace(/^@/, '');
        return {
          slug: clean,
          label: `@${clean}`,
          subtitle: w.group,
          isAll: false,
          engine: w.engine,
          status: w.status,
        };
      }),
    ];
    if (!q) return entries;
    return entries.filter(
      (item) =>
        item.slug.toLowerCase().includes(q) || item.subtitle.toLowerCase().includes(q),
    );
  }, [boardMentionMatch, proj.workers]);

  useEffect(() => {
    setBoardMentionIdx(0);
  }, [boardMentionMatch?.query, boardMentionMatch?.start]);

  const insertBoardMention = (slug: string) => {
    if (!boardMentionMatch) return;
    const before = boardDraft.slice(0, boardMentionMatch.start);
    const after = boardDraft.slice(boardMentionMatch.end);
    const token = `@${slug} `;
    const nextVal = `${before}${token}${after.replace(/^\s+/, '')}`;
    const nextPos = before.length + token.length;
    setBoardDraft(nextVal);
    setBoardCursor(nextPos);
    setBoardMentionDismissedAt(null);
    requestAnimationFrame(() => {
      const el = boardInputRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextPos, nextPos);
      }
    });
  };

  const hasRunningSwarmWorkers = useMemo(
    () => proj.workers.some((w) => w.status === 'run'),
    [proj.workers],
  );

  const dagBoardRef = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState<Array<{ d: string; x2: number; y2: number; stroke: string; dashed: boolean }>>([]);

  const pendingNotes = useMemo(() => proj.notes.filter((n) => !n.dispatched), [proj.notes]);
  const activeFile = proj.files[proj.activeFileIdx] ?? proj.files[0];
  const activeArtifact: LivingArtifact | undefined =
    proj.artifacts.find((a) => a.id === selectedArtId) ?? proj.artifacts[0];
  const sideChatMsgs = sideChatByThread[proj.id] ?? [];
  const sideChatIme = useImeGuard();
  const addWorkerIme = useImeGuard();
  const swarmSetupIme = useImeGuard();

  const canOpenSwarmPanel =
    swarmInstalled ||
    nativeSwarmSupported ||
    Boolean(fetchedNativeSwarm?.active || nativeSwarmProp?.active) ||
    proj.workers.length > 0;

  // Fixed pinned tab ordering (AC-5): `事项 → 子任务 (N) → 验收 → 文件 → Artifact → ... → 外部扩展`
  const visibleTabs = useMemo(() => {
    const order: Record<BuiltinStageTab, number> = {
      todo: 0,
      subthread: 1,
      review: 2,
      file: 3,
      artifact: 4,
      swarm: 5,
      sidechat: 6,
      pty: 7,
      remote: 8,
      selfmod: 9,
    };
    const rankOf = (t: StageTab): number => (isExtensionStageTab(t) ? 50 : order[t] ?? 99);
    return openStageTabs
      .filter((t) => isValidStageTab(t) && (t !== 'swarm' || canOpenSwarmPanel))
      .slice()
      .sort((a, b) => rankOf(a) - rankOf(b));
  }, [openStageTabs, canOpenSwarmPanel]);

  // Per-thread RightStage layout memory (activeTab, splitTerminalOpen, splitRatio, activeFilePath)
  const threadMemory = useRightStageThreadMemory(proj.id, {
    activeTab: stageTab,
  });

  const rememberedThreadsRef = useRef<Set<string> | null>(null);
  if (rememberedThreadsRef.current === null) {
    const initialSet = new Set<string>();
    try {
      const raw = window.sessionStorage?.getItem('keel.rightStage.threadMemory.v1');
      if (raw) {
        const parsed: unknown = JSON.parse(raw);
        if (Array.isArray(parsed)) {
          for (const entry of parsed) {
            if (Array.isArray(entry) && typeof entry[0] === 'string' && entry[0].trim()) {
              initialSet.add(entry[0]);
            }
          }
        }
      }
    } catch {
      // Ignore sessionStorage errors
    }
    rememberedThreadsRef.current = initialSet;
  }

  const prevMemoryThreadIdRef = useRef<string>(proj.id);

  // Sync imperative Files sub-mode switch requests (e.g. ⌘⇧G -> Code Search)
  useEffect(() => {
    if (!filesSubModeRequest || filesSubModeRequest.nonce === lastFilesSubModeNonceRef.current) {
      return;
    }
    lastFilesSubModeNonceRef.current = filesSubModeRequest.nonce;
    setFilesSubMode(filesSubModeRequest.mode);
  }, [filesSubModeRequest]);

  const extensionById = useMemo(
    () => new Map(installedExtensions.map((ext) => [ext.id, ext])),
    [installedExtensions],
  );
  const stageLaunchableExtensions = useMemo(
    () =>
      installedExtensions.filter(
        (ext) =>
          ext.sourceKind !== 'builtin' &&
          isExtensionRunnable(ext) &&
          Boolean(ext.manifest?.stageTab),
      ),
    [installedExtensions],
  );

  // Restore saved RightStage tab & active file when switching between threads
  useEffect(() => {
    if (prevMemoryThreadIdRef.current === proj.id) return;
    prevMemoryThreadIdRef.current = proj.id;
    if (!rememberedThreadsRef.current?.has(proj.id)) return;

    const rememberedTab = threadMemory.activeTab;
    const rememberedExtId = extractExtensionIdFromStageTab(rememberedTab);
    const rememberedExt = rememberedExtId ? extensionById.get(rememberedExtId) : undefined;
    const rememberedTabAvailable =
      !rememberedExtId ||
      Boolean(rememberedExt && isExtensionRunnable(rememberedExt) && rememberedExt.manifest?.stageTab);
    if (stageOpen && rememberedTab && rememberedTab !== stageTab && rememberedTabAvailable) {
      if (openStageTabs.includes(rememberedTab)) {
        onSetStageTab(rememberedTab);
      } else if (rememberedTab !== 'todo') {
        onOpenRightTab(rememberedTab);
      }
    }
    if (stageOpen && rememberedTab === 'file' && threadMemory.activeFilePath) {
      const alreadyActive = openFiles.some(
        (f) => f.id === activeFilePreviewId && f.requestPath === threadMemory.activeFilePath,
      );
      if (!alreadyActive) {
        onOpenFile(threadMemory.activeFilePath);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [proj.id]);

  // Record active stageTab changes for the current thread
  useEffect(() => {
    if (prevMemoryThreadIdRef.current !== proj.id) return;
    if (!stageOpen || !isValidStageTab(stageTab)) return;
    rememberedThreadsRef.current?.add(proj.id);
    if (threadMemory.activeTab !== stageTab) {
      threadMemory.setActiveTab(stageTab);
    }
  }, [proj.id, stageOpen, stageTab, threadMemory]);

  const diffCwd = proj.worktreePath || selectedWorker?.worktreePath || repoPath || '';

  const loadScopedDiff = async (scope: DiffScope, silent = true) => {
    if (!diffCwd || proj.repo === GLOBAL_SPACE_ID) {
      setScopedDiff(null);
      setStagedPaths([]);
      return;
    }
    setLoadingScopedDiff(true);
    try {
      const [res, stagedRes] = await Promise.all([
        ipc.gitDiffScoped(diffCwd, scope),
        scope === 'staged'
          ? Promise.resolve(null)
          : ipc.gitDiffScoped(diffCwd, 'staged').catch(() => null),
      ]);
      setScopedDiff(res);
      if (scope === 'staged') {
        setStagedPaths(res.files.map((f) => f.path));
      } else if (stagedRes) {
        setStagedPaths(stagedRes.files.map((f) => f.path));
      }
    } catch (err) {
      if (!silent) {
        onNotify(`读取 Diff 失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      }
    } finally {
      setLoadingScopedDiff(false);
    }
  };

  useEffect(() => {
    if (!stageOpen || stageTab !== 'review' || !diffCwd || proj.repo === GLOBAL_SPACE_ID) return;
    void loadScopedDiff(diffScope, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stageOpen, stageTab, diffCwd, proj.id, proj.repo, diffScope]);

  // Live file watcher refresh for Git Diff panel
  useEffect(() => {
    if (workspaceFilesChangedNonce <= 0) return;
    if (!stageOpen || stageTab !== 'review' || !diffCwd || proj.repo === GLOBAL_SPACE_ID) return;
    void loadScopedDiff(diffScope, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workspaceFilesChangedNonce]);

  const loadForgePrStatus = async (silent = true) => {
    if (!diffCwd || proj.repo === GLOBAL_SPACE_ID) {
      setForgeRepoInfo(null);
      setPrStatus(null);
      setPrError(null);
      return;
    }
    setLoadingPr(true);
    setPrError(null);
    try {
      const [repoInfo, pr] = await Promise.all([
        ipc.forgeDetectRepo(diffCwd).catch(() => null),
        ipc.forgeGetPrStatus(diffCwd).catch((err) => {
          if (!silent) {
            setPrError(String(err).replace(/^Error:\s*/, ''));
          }
          return null;
        }),
      ]);
      setForgeRepoInfo(repoInfo);
      setPrStatus(pr);
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '');
      setPrError(msg);
    } finally {
      setLoadingPr(false);
    }
  };

  useEffect(() => {
    if (!stageOpen || stageTab !== 'review' || !diffCwd || proj.repo === GLOBAL_SPACE_ID) return;
    void loadForgePrStatus(true);
    void ipc
      .checkpointList(diffCwd, proj.id)
      .then((list) => setReviewCheckpoints(list))
      .catch(() => {});
    void ipc
      .listAiReviewFindings(proj.id)
      .then((list) => setAiReviewFindings(list))
      .catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stageOpen, stageTab, diffCwd, proj.id, proj.repo]);

  const reviewScopeOptions = useMemo<TurnScopeOption[]>(() => {
    const turnCkpts = reviewCheckpoints
      .filter((c) => !c.turnId.startsWith('backup-') && !c.label.includes('回退前备份'))
      .slice(0, 12);
    const totalTurns = turnCkpts.length;
    const turnOpts: TurnScopeOption[] = turnCkpts.map((c, idx) => ({
      id: `turn:${c.checkpointId}`,
      label: `本轮 Turn #${Math.max(1, totalTurns - idx)}`,
      scope: 'turn',
      checkpointRef: c.refName || c.checkpointId,
      turnNumber: Math.max(1, totalTurns - idx),
      detail: c.label || undefined,
    }));
    return [
      { id: 'working', label: '全部改动', scope: 'working' },
      ...turnOpts,
      { id: 'branch', label: '分支对比', scope: 'branch' },
    ];
  }, [reviewCheckpoints]);

  const handleSelectReviewScope = async (opt: TurnScopeOption) => {
    setSelectedReviewScopeId(opt.id);
    if (!diffCwd || proj.repo === GLOBAL_SPACE_ID) return;
    if (opt.scope === 'turn' && opt.checkpointRef) {
      setLoadingScopedDiff(true);
      try {
        const res = await ipc.gitDiffTurnScope(diffCwd, proj.id, opt.checkpointRef);
        setTurnScopedDiff(res);
      } catch (err) {
        onNotify(`加载轮次 Diff 失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      } finally {
        setLoadingScopedDiff(false);
      }
      return;
    }
    setTurnScopedDiff(null);
    const targetScope: DiffScope = opt.scope === 'branch' ? 'branch' : 'all';
    setDiffScope(targetScope);
    await loadScopedDiff(targetScope, true);
  };

  const handleRunAiSelfReview = async (scopeOption?: TurnScopeOption) => {
    if (!diffCwd || proj.repo === GLOBAL_SPACE_ID || runningAiReview) return;
    setRunningAiReview(true);
    setAiReviewError(null);
    try {
      const opt =
        scopeOption ??
        reviewScopeOptions.find((o) => o.id === selectedReviewScopeId) ??
        reviewScopeOptions[0];
      const report = await ipc.runIndependentAiReview({
        threadId: proj.id,
        repoPath: diffCwd,
        scope: opt?.scope === 'branch' ? 'branch' : 'all',
        checkpointRef: opt?.scope === 'turn' ? opt.checkpointRef ?? null : null,
        engine: leadEngine,
        baseBranch: scopedDiff?.baseBranch ?? null,
      });
      setAiReviewReport(report);
      const persisted = await ipc.listAiReviewFindings(proj.id).catch(() => report.findings);
      setAiReviewFindings(persisted.length > 0 ? persisted : report.findings);
      onNotify(
        report.findings.length > 0
          ? `独立 AI 自审完成：发现 ${report.findings.length} 项待关注问题`
          : '独立 AI 自审完成：未发现阻塞性缺陷',
        report.findings.some((f) => f.severity === 'P0') ? 'amber' : 'emerald',
      );
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '');
      setAiReviewError(msg);
      onNotify(`独立 AI 自审失败：${msg}`, 'amber');
    } finally {
      setRunningAiReview(false);
    }
  };

  const handleFixFailedCheck = async (check: ForgeCiCheck) => {
    if (!diffCwd || !onSendPrompt) return;
    setFixingCheckId(check.id);
    try {
      const log = await ipc
        .forgeGetCheckLog(diffCwd, check.detailsUrl || check.id)
        .catch((err) => `（拉取失败日志异常：${String(err).replace(/^Error:\s*/, '')}）`);
      const trimmedLog = log.trim().slice(-12000);
      const prompt = [
        `PR CI 检查「${check.name}」执行失败（状态：${check.conclusion || check.status}）。`,
        check.detailsUrl ? `检查链接：${check.detailsUrl}` : '',
        '请根据以下失败日志定位根因并完成修复与本地验证：',
        '```text',
        trimmedLog || '（无详细日志输出）',
        '```',
      ]
        .filter(Boolean)
        .join('\n');
      await onSendPrompt(prompt);
      onNotify(`已将失败日志发送给当前线程修复`, 'emerald');
    } finally {
      setFixingCheckId(null);
    }
  };

  const handleAddressReviewComment = async (comment: ForgeReviewComment) => {
    if (!onSendPrompt) return;
    setAddressingCommentId(comment.id);
    try {
      const loc = comment.line ? `${comment.path}:${comment.line}` : comment.path;
      const prompt = [
        `请处理 PR Review 评论（@${comment.author} · \`${loc}\`）：`,
        '',
        `> ${comment.body.replace(/\n/g, '\n> ')}`,
        '',
        '请结合对应上下文给出修改方案并更新代码。',
      ].join('\n');
      await onSendPrompt(prompt);
      onNotify(`已将 Review 评论派给当前线程`, 'emerald');
    } finally {
      setAddressingCommentId(null);
    }
  };

  const handleFixAiFinding = async (finding: AiReviewFinding) => {
    if (!onSendPrompt) return;
    setFixingFindingId(finding.id);
    try {
      const loc = finding.line ? `${finding.file}:${finding.line}` : finding.file;
      const prompt = [
        `请修复独立 AI 自审发现的 [${finding.severity}] 问题：${finding.title}`,
        `- 位置：\`${loc}\``,
        `- 问题描述：${finding.summary}`,
        finding.suggestion ? `- 修复建议：${finding.suggestion}` : '',
        finding.codeSnippet ? `\`\`\`\n${finding.codeSnippet}\n\`\`\`` : '',
        '请在确保不引入回归的前提下完成修复。',
      ]
        .filter(Boolean)
        .join('\n');
      await onSendPrompt(prompt);
      onNotify(`已派发修复任务：${finding.title}`, 'emerald');
    } finally {
      setFixingFindingId(null);
    }
  };

  const handleDismissAiFinding = async (findingId: string, dismissed = true) => {
    setAiReviewFindings((prev) =>
      prev.map((f) => (f.id === findingId ? { ...f, dismissed } : f)),
    );
    try {
      await ipc.dismissAiReviewFinding(findingId, dismissed);
    } catch (err) {
      onNotify(`更新问题状态失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  };

  const activeDiffResponse = turnScopedDiff ?? scopedDiff;

  const effectiveDiffFiles = useMemo<DiffFile[]>(() => {
    if (!activeDiffResponse) return proj.files;
    const metaByPath = new Map(activeDiffResponse.fileMeta.map((m) => [m.path, m]));
    return activeDiffResponse.files.map((f) => {
      const meta = metaByPath.get(f.path);
      if (!meta) return f;
      return {
        ...f,
        isUntracked: meta.isUntracked,
        status: meta.status,
        hunks: meta.hunks,
      } as DiffFile;
    });
  }, [activeDiffResponse, proj.files]);

  const handleJumpToFileLine = (filePath: string, line?: number | null) => {
    const clean = filePath.replace(/\\/g, '/').replace(/^\.\//, '');
    const matchIdx = effectiveDiffFiles.findIndex(
      (f) => f.path === clean || f.path.endsWith(`/${clean}`) || clean.endsWith(`/${f.path}`),
    );
    if (matchIdx >= 0) {
      onSelectFileIdx(matchIdx);
      if (line && line > 0) {
        setDiffHighlightTarget({ path: effectiveDiffFiles[matchIdx].path, line, nonce: Date.now() });
      }
      return;
    }
    const loc = line && line > 0 ? `${clean}#L${line}` : clean;
    onOpenFile(loc);
  };

  const untrackedPaths = useMemo(
    () =>
      activeDiffResponse
        ? activeDiffResponse.fileMeta.filter((m) => m.isUntracked).map((m) => m.path)
        : [],
    [activeDiffResponse],
  );

  // Track Q: Virtual Plan Markdown document derived from live planEntries or plan_proposal
  const virtualPlanDoc = useMemo(() => {
    const latestProposal = [...proj.stream]
      .reverse()
      .find((s) => s.type === 'plan_proposal');
    if (planEntries.length === 0 && !latestProposal) return null;
    const lines: string[] = [];
    const title =
      latestProposal && latestProposal.type === 'plan_proposal'
        ? latestProposal.title
        : `执行方案 · ${proj.slug}`;
    lines.push(`# ${title}`);
    if (latestProposal && latestProposal.type === 'plan_proposal' && latestProposal.summary) {
      lines.push('', latestProposal.summary);
    }
    if (planEntries.length > 0) {
      lines.push('', '## 执行步骤');
      for (const entry of planEntries) {
        const st = (entry.status || '').toLowerCase();
        const box = st === 'completed' || st === 'done' ? '[x]' : '[ ]';
        const prio = entry.priority ? `（${entry.priority}）` : '';
        lines.push(`- ${box} ${entry.content}${prio}`);
      }
    }
    return {
      targetId: `plan-${proj.id}`,
      title,
      markdown: lines.join('\n'),
    };
  }, [planEntries, proj.id, proj.slug, proj.stream]);

  const activeAnnotatableDoc = useMemo(() => {
    if (viewingPlanVirtualDoc && virtualPlanDoc) {
      return {
        targetType: 'plan' as const,
        targetId: virtualPlanDoc.targetId,
        title: virtualPlanDoc.title,
        markdown: virtualPlanDoc.markdown,
      };
    }
    if (activeArtifact && activeArtifact.kind === 'doc') {
      return {
        targetType: 'artifact' as const,
        targetId: activeArtifact.id,
        title: activeArtifact.title,
        markdown: activeArtifact.source,
      };
    }
    if (!activeArtifact && virtualPlanDoc) {
      return {
        targetType: 'plan' as const,
        targetId: virtualPlanDoc.targetId,
        title: virtualPlanDoc.title,
        markdown: virtualPlanDoc.markdown,
      };
    }
    return null;
  }, [activeArtifact, viewingPlanVirtualDoc, virtualPlanDoc]);

  const activeAnnotKey = activeAnnotatableDoc
    ? `${proj.id}::${activeAnnotatableDoc.targetType}::${activeAnnotatableDoc.targetId}`
    : null;

  useEffect(() => {
    if (!stageOpen || stageTab !== 'artifact' || !activeAnnotatableDoc || !activeAnnotKey) return;
    let cancelled = false;
    void ipc
      .listDocumentAnnotations(proj.id, activeAnnotatableDoc.targetType, activeAnnotatableDoc.targetId)
      .then((list) => {
        if (!cancelled) {
          setAnnotationsByKey((prev) => ({ ...prev, [activeAnnotKey]: list }));
        }
      })
      .catch(() => {});

    if (activeAnnotatableDoc.targetType === 'artifact') {
      setLoadingRevisionsKey(activeAnnotKey);
      void ipc
        .listArtifactRevisions(proj.id, activeAnnotatableDoc.targetId)
        .then((revs) => {
          if (!cancelled) {
            setRevisionsByKey((prev) => ({ ...prev, [activeAnnotKey]: revs }));
          }
        })
        .catch(() => {})
        .finally(() => {
          if (!cancelled) setLoadingRevisionsKey((cur) => (cur === activeAnnotKey ? null : cur));
        });
    }
    return () => {
      cancelled = true;
    };
  }, [
    stageOpen,
    stageTab,
    proj.id,
    activeAnnotKey,
    activeAnnotatableDoc?.targetType,
    activeAnnotatableDoc?.targetId,
    activeArtifact?.version,
  ]);

  // Fetch Antigravity native /swarm snapshot immediately and poll gently while active/running
  useEffect(() => {
    if (!stageOpen || stageTab !== 'swarm') return;
    let cancelled = false;
    const pull = () => {
      void ipc
        .getNativeSwarmSnapshot(proj.id)
        .then((snap) => {
          if (!cancelled) setFetchedNativeSwarm(snap);
        })
        .catch(() => {});
    };
    pull();
    const shouldPoll =
      isThreadBusy ||
      Boolean(nativeSwarmPendingGoal) ||
      Boolean(fetchedNativeSwarm?.active || nativeSwarmProp?.active);
    if (!shouldPoll) {
      return () => {
        cancelled = true;
      };
    }
    const timer = window.setInterval(pull, 2000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [
    stageOpen,
    stageTab,
    proj.id,
    nativeSwarmRefreshNonce,
    isThreadBusy,
    nativeSwarmPendingGoal,
    fetchedNativeSwarm?.active,
    nativeSwarmProp?.active,
  ]);

  const effectiveNativeSwarm = nativeSwarmProp?.active
    ? nativeSwarmProp
    : fetchedNativeSwarm?.active
    ? fetchedNativeSwarm
    : null;

  const stages = useMemo(
    () =>
      ([1, 2, 3] as const)
        .map((s) => ({ stage: s, nodes: proj.workers.filter((w) => w.stage === s) }))
        .filter((g) => g.nodes.length),
    [proj.workers],
  );

  const ptyLabel = selectedWorker?.branch ?? (proj.repo !== GLOBAL_SPACE_ID ? proj.repo : '本地终端');
  const ptyCwd = selectedWorker?.worktreePath || repoPath || '';

  const recalcEdges = () => {
    const board = dagBoardRef.current;
    if (!board) return;
    const rect = board.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const byId = new Map(proj.workers.map((w) => [w.id, w]));
    const next: Array<{ d: string; x2: number; y2: number; stroke: string; dashed: boolean }> = [];

    proj.workers.forEach((child) => {
      const childEl = board.querySelector(`[data-dag-id="${child.id}"]`);
      if (!childEl || !child.deps.length) return;
      const cr = childEl.getBoundingClientRect();
      const x2 = cr.left - rect.left + cr.width / 2;
      const y2 = cr.top - rect.top;

      child.deps.forEach((depId) => {
        const parentEl = board.querySelector(`[data-dag-id="${depId}"]`);
        const parent = byId.get(depId);
        if (!parentEl || !parent) return;
        const pr = parentEl.getBoundingClientRect();
        const x1 = pr.left - rect.left + pr.width / 2;
        const y1 = pr.bottom - rect.top;
        const midY = (y1 + y2) / 2;

        let stroke = 'var(--line-mid)';
        let dashed = true;
        if (parent.status === 'gate' || child.status === 'gate') {
          stroke = 'var(--warn)';
          dashed = child.status === 'wait';
        } else if (parent.status === 'done' && child.status === 'done') {
          stroke = 'var(--ok)';
          dashed = false;
        } else if (parent.status === 'done' && child.status === 'run') {
          stroke = 'var(--accent-signal)';
          dashed = false;
        }

        next.push({
          d: `M ${x1.toFixed(1)} ${y1.toFixed(1)} C ${x1.toFixed(1)} ${midY.toFixed(1)}, ${x2.toFixed(1)} ${midY.toFixed(1)}, ${x2.toFixed(1)} ${(y2 - 3).toFixed(1)}`,
          x2,
          y2: y2 - 2,
          stroke,
          dashed,
        });
      });
    });
    setEdges((prev) => {
      if (
        prev.length === next.length &&
        prev.every(
          (edge, idx) =>
            edge.d === next[idx].d &&
            edge.x2 === next[idx].x2 &&
            edge.y2 === next[idx].y2 &&
            edge.stroke === next[idx].stroke &&
            edge.dashed === next[idx].dashed,
        )
      ) {
        return prev;
      }
      return next;
    });
  };

  useLayoutEffect(() => {
    if (!stageOpen || stageTab !== 'swarm') return;
    const board = dagBoardRef.current;
    let rafId: number | null = null;
    const scheduleRecalc = () => {
      if (rafId !== null) return;
      rafId = requestAnimationFrame(() => {
        rafId = null;
        recalcEdges();
      });
    };
    scheduleRecalc();
    let ro: ResizeObserver | null = null;
    if (board && typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(scheduleRecalc);
      ro.observe(board);
    }
    return () => {
      if (rafId !== null) cancelAnimationFrame(rafId);
      ro?.disconnect();
    };
  }, [stageOpen, stageTab, stageFull, sideCollapsed, proj.workers]);

  useEffect(() => {
    const onResize = () => {
      if (stageOpen && stageTab === 'swarm') requestAnimationFrame(recalcEdges);
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, [stageOpen, stageTab, proj.workers]);

  const exportArtifactSource = (art: LivingArtifact) => {
    const ext =
      art.kind === 'doc'
        ? 'md'
        : isSvgArtifactSource(art.source)
        ? 'svg'
        : art.kind === 'ui'
        ? 'html'
        : 'txt';
    const mime =
      ext === 'svg' ? 'image/svg+xml' : ext === 'html' ? 'text/html' : 'text/plain;charset=utf-8';
    try {
      const blob = new Blob([art.source], { type: mime });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `${art.id}.${ext}`;
      a.click();
      URL.revokeObjectURL(url);
      onNotify(`已导出 ${art.title}.${ext}`, 'emerald');
    } catch {
      onNotify('导出失败', 'amber');
    }
  };

  const handleOpenArtifactInBrowser = async (art: LivingArtifact) => {
    const isSvg =
      isArtifactTabActive && art.id === activeArtifact?.id
        ? activeArtifactIsSvg
        : isSvgArtifactSource(art.source);
    if (openingArtifactRef.current || !isBrowserPreviewableArtifact(art, isSvg)) return;
    openingArtifactRef.current = true;
    setOpeningArtifactInBrowser(true);
    try {
      const format: 'html' | 'svg' = isSvg ? 'svg' : 'html';
      await ipc.openArtifactInBrowser({
        title: art.title,
        format,
        source: art.source,
        isLightTheme,
      });
      onNotify(`已在系统浏览器打开 ${art.title}`, 'emerald');
    } catch (err) {
      onNotify(`在浏览器打开失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      openingArtifactRef.current = false;
      if (mountedRef.current) {
        setOpeningArtifactInBrowser(false);
      }
    }
  };

  const submitSideChat = async (e: React.FormEvent) => {
    e.preventDefault();
    if (sideChatIme.isComposingOrRecent()) return;
    const q = sideChatInput.trim();
    if (!q || sideChatBusy) return;
    setSideChatInput('');
    const tid = proj.id;
    const userMsg = { id: `sm-${Date.now()}`, me: true, text: q };
    setSideChatByThread((prev) => ({ ...prev, [tid]: [...(prev[tid] ?? []), userMsg] }));
    setSideChatBusy(true);
    try {
      const reply = await onSendSideChat(q);
      setSideChatByThread((prev) => ({
        ...prev,
        [tid]: [...(prev[tid] ?? []), { id: `sr-${Date.now()}`, me: false, text: reply }],
      }));
    } catch (err) {
      setSideChatByThread((prev) => ({
        ...prev,
        [tid]: [
          ...(prev[tid] ?? []),
          { id: `se-${Date.now()}`, me: false, text: String(err), isError: true },
        ],
      }));
    } finally {
      setSideChatBusy(false);
    }
  };

  const openUrlExternally = useCallback(
    (url: string) => {
      if (onOpenUrl) {
        onOpenUrl(url);
        return;
      }
      void openExternalUrl(url).catch((err) => {
        onNotify(`打开外部链接失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      });
    },
    [onOpenUrl, onNotify],
  );

  const isLightTheme = theme === 'geist';

  const isArtifactTabActive = stageTab === 'artifact';
  const activeArtifactKind = activeArtifact?.kind;
  const activeArtifactSource = activeArtifact?.source ?? '';
  const activeArtifactTitle = activeArtifact?.title ?? '';

  const activeArtifactIsSvg = useMemo(
    () =>
      isArtifactTabActive &&
      activeArtifactKind !== undefined &&
      activeArtifactKind !== 'doc' &&
      isSvgArtifactSource(activeArtifactSource),
    [isArtifactTabActive, activeArtifactKind, activeArtifactSource],
  );

  const canOpenActiveArtifactInBrowser =
    Boolean(activeArtifact) &&
    activeArtifactKind !== 'doc' &&
    (activeArtifactKind === 'ui' || activeArtifactIsSvg);

  const isArtifactLivePreview =
    isArtifactTabActive && Boolean(activeArtifact || virtualPlanDoc);

  const artifactPreviewSrcDoc = useMemo(() => {
    if (
      !isArtifactTabActive ||
      !activeArtifactKind ||
      artViewMode !== 'preview' ||
      viewingPlanVirtualDoc
    ) {
      return '';
    }
    if (activeArtifactKind !== 'doc' && activeArtifactIsSvg) {
      return buildSandboxedSvgDoc(activeArtifactSource, isLightTheme, activeArtifactTitle) ?? '';
    }
    if (activeArtifactKind === 'ui') {
      return buildSandboxedHtmlDoc(activeArtifactSource, isLightTheme, activeArtifactTitle);
    }
    return '';
  }, [
    isArtifactTabActive,
    activeArtifactKind,
    activeArtifactSource,
    activeArtifactTitle,
    activeArtifactIsSvg,
    artViewMode,
    viewingPlanVirtualDoc,
    isLightTheme,
  ]);

  useEffect(() => {
    if (!stageOpen || stageTab !== 'artifact' || (!activeArtifact && !virtualPlanDoc)) {
      setIsArtifactFullscreen(false);
    }
  }, [stageOpen, stageTab, activeArtifact, virtualPlanDoc]);

  useEffect(() => {
    setIsArtifactFullscreen(false);
  }, [proj.id]);

  const activeChildCount = useMemo(
    () =>
      childThreads.filter(
        (c) => c.delegatedStatus === 'running' || c.delegatedStatus === 'waiting_reply',
      ).length,
    [childThreads],
  );
  const hasWaitingChild = useMemo(
    () => childThreads.some((c) => c.delegatedStatus === 'waiting_reply'),
    [childThreads],
  );
  const parentStreamCards = useMemo(
    () =>
      proj.stream.filter(
        (item): item is DelegationCardItem => item.type === 'delegation_card',
      ),
    [proj.stream],
  );

  const activePreviewFile = useMemo(
    () => openFiles.find((f) => f.id === activeFilePreviewId) ?? openFiles[openFiles.length - 1] ?? null,
    [openFiles, activeFilePreviewId],
  );

  // Sync active preview file path into per-thread layout memory
  useEffect(() => {
    if (prevMemoryThreadIdRef.current !== proj.id) return;
    const nextPath = activePreviewFile?.requestPath ?? null;
    if (nextPath && threadMemory.activeFilePath !== nextPath) {
      rememberedThreadsRef.current?.add(proj.id);
      threadMemory.setActiveFilePath(nextPath);
    }
  }, [proj.id, activePreviewFile?.requestPath, threadMemory]);

  const handleMergeSwarmWorker = React.useCallback(
    async (wtPath: string, branch: string) => {
      const targetRepo = repoPath?.trim() || diffCwd || wtPath;
      const res = await ipc.worktreeMergeBack(targetRepo, branch);
      if (res.ok) {
        onNotify(`已将分支 ${branch} 合并回主干`, 'emerald');
        void onRefreshGitDiff();
      } else {
        onNotify(res.message || `合并分支 ${branch} 失败`, 'amber');
      }
      return { ok: res.ok, message: res.message };
    },
    [diffCwd, onNotify, onRefreshGitDiff, repoPath],
  );

  const handleDiscardSwarmWorker = React.useCallback(
    async (wtPath: string) => {
      const targetRepo = repoPath?.trim() || diffCwd || wtPath;
      await ipc.worktreeRemove(targetRepo, wtPath, true);
      onNotify('已丢弃 Worker 改动并移除 Worktree', 'emerald');
      void onRefreshGitDiff();
      return { ok: true, message: '已丢弃改动并清理 Worktree' };
    },
    [diffCwd, onNotify, onRefreshGitDiff, repoPath],
  );
  const activePreviewFileName = useMemo(() => {
    if (!activePreviewFile) return '文件';
    const raw =
      activePreviewFile.data?.name ||
      activePreviewFile.requestPath.replace(/^file:\/\//i, '').split('#')[0].split('/').filter(Boolean).pop() ||
      '文件';
    return raw.length > 18 ? `${raw.slice(0, 17)}…` : raw;
  }, [activePreviewFile]);

  const hasTestsReport =
    Boolean(proj.testsLog?.trim()) ||
    (Boolean(proj.testsLabel?.trim()) &&
      !['—', '-', '就绪', '待运行'].includes(proj.testsLabel.trim()));

  const todoTabIndicator = useMemo(
    () => resolveTodoStageTabIndicator(botTodos),
    [botTodos],
  );

  const handleSelectTodoRef = useCallback(
    (ref: string | null) => {
      onSelectTodo?.(ref);
    },
    [onSelectTodo],
  );

  const handleOpenTodoSubtask = useCallback(
    (childId: string) => {
      if (onOpenTodoSubtask) {
        onOpenTodoSubtask(childId);
        return;
      }
      onSelectChildThread(childId);
      onOpenRightTab('subthread');
    },
    [onOpenTodoSubtask, onSelectChildThread, onOpenRightTab],
  );

  type StageTabMetaEntry = {
    label: string;
    icon: React.ReactNode;
    count?: number;
    warnCount?: boolean;
    liveDot?: boolean;
    decisionBadge?: string | null;
    tooltip?: string;
    ariaLabel?: string;
  };

  const tabMeta: Record<BuiltinStageTab, StageTabMetaEntry> = {
    todo: {
      label: '事项',
      icon: <CircleCheck size={14} strokeWidth={1.6} trigger="none" />,
      count: todoTabIndicator.hasPendingDecision ? undefined : todoTabIndicator.displayCount,
      warnCount: false,
      decisionBadge: todoTabIndicator.decisionBadgeText,
      tooltip: todoTabIndicator.tooltip,
      ariaLabel: todoTabIndicator.hasPendingDecision
        ? `事项（${todoTabIndicator.pendingDecisionCount} 项待拍板）`
        : undefined,
    },
    review: {
      label: '验收',
      icon: <FileDiff size={14} strokeWidth={1.6} trigger="none" />,
      count: pendingNotes.length || undefined,
      warnCount: true,
    },
    file: {
      label: activePreviewFileName,
      icon: <FileText size={14} strokeWidth={1.6} trigger="none" />,
      count: openFiles.length > 1 ? openFiles.length : undefined,
    },
    artifact: {
      label: 'Artifact',
      icon: <Layers size={14} strokeWidth={1.6} trigger="none" />,
      count: proj.artifacts.length || undefined,
    },
    subthread: {
      label: '子任务',
      icon: <GitFork size={14} strokeWidth={1.6} trigger="none" />,
      count: activeChildCount || childThreads.length || undefined,
      warnCount: hasWaitingChild,
      liveDot: activeChildCount > 0 && !hasWaitingChild,
    },
    swarm: { label: 'Swarm', icon: <Users size={14} strokeWidth={1.6} trigger="none" /> },
    sidechat: { label: '边聊', icon: <MessageSquare size={14} strokeWidth={1.6} trigger="none" /> },
    pty: { label: 'Shell', icon: <Terminal size={14} strokeWidth={1.6} trigger="none" /> },
    remote: { label: '远端视口', icon: <MonitorPlay size={14} strokeWidth={1.6} trigger="none" /> },
    selfmod: { label: '自举调试', icon: <Wrench size={14} strokeWidth={1.6} trigger="none" /> },
  };

  const resolveStageTabMeta = (tab: StageTab): StageTabMetaEntry => {
    if (isExtensionStageTab(tab)) {
      const extId = extractExtensionIdFromStageTab(tab) ?? '';
      const ext = extensionById.get(extId);
      return {
        label: ext?.manifest?.stageTab?.title ?? ext?.name ?? extId,
        icon: renderExtensionStageIcon(ext?.manifest?.stageTab?.icon),
        tooltip: ext?.desc || ext?.name || extId,
      };
    }
    return tabMeta[tab];
  };

  return (
    <aside
      className={`stage-panel ${stageOpen ? '' : 'stage-closed'} ${stageFull ? 'stage-full' : ''} ${
        isArtifactFullscreen && stageOpen && stageTab === 'artifact'
          ? 'has-artifact-fullscreen'
          : ''
      }`}
      aria-label="右栏工作台"
      aria-hidden={!stageOpen}
      inert={!stageOpen}
    >
      <header className="stage-head">
        <div className="stage-head-left">
          <div className="stage-tabs-wrap">
            <div className="slide-track" role="tablist" aria-label="右栏页签">
              {visibleTabs.map((tab) => {
                const m = resolveStageTabMeta(tab);
                const isActive = stageTab === tab;
                return (
                  <button
                    key={tab}
                    type="button"
                    role="tab"
                    aria-selected={isActive}
                    aria-label={m.ariaLabel}
                    title={m.tooltip}
                    className={`slide-item ${isActive ? 'active' : ''} ${
                      m.decisionBadge ? 'has-decision' : ''
                    }`}
                    onClick={() => onSetStageTab(tab)}
                  >
                    {isActive && <SlidingIndicator layoutId="stage-tabs" />}
                    {m.icon}
                    <span>{m.label}</span>
                    {m.liveDot && <span className="bt-stage-live-dot" aria-hidden="true" />}
                    {m.decisionBadge ? (
                      <span className="bt-stage-decision-pill" aria-hidden="true">
                        <span className="bt-stage-decision-dot" />
                        <span className="mono">{m.decisionBadge}</span>
                      </span>
                    ) : (
                      m.count && (
                        <span className={`tab-count ${m.warnCount ? 'warn' : ''}`}>{m.count}</span>
                      )
                    )}
                    <span
                      className="tab-close"
                      role="button"
                      aria-label={`关闭 ${m.label}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        onCloseRightTab(tab);
                      }}
                    >
                      <X size={10} strokeWidth={1.6} trigger="none" />
                    </span>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="stage-launcher-anchor" onClick={(e) => e.stopPropagation()}>
            <button
              type="button"
              className={`icon-btn sm action-icon ${launcherOpen ? 'open' : ''}`}
              title="在右侧打开更多面板"
              aria-label="打开更多面板"
              aria-haspopup="menu"
              aria-expanded={launcherOpen}
              onClick={() => onSetLauncherOpen((v) => !v)}
            >
              <Plus size={15} strokeWidth={1.6} />
            </button>

            <AnchoredPopover
              open={launcherOpen}
              origin="top left"
              className="stage-launcher"
              role="menu"
              ariaLabel="打开更多面板"
              onClick={(e) => e.stopPropagation()}
            >
              <div className="launcher-label">常用面板</div>
              <button
                type="button"
                role="menuitem"
                className="launcher-item"
                title={todoTabIndicator.tooltip}
                onClick={() => onOpenRightTab('todo')}
              >
                <span className="launcher-item-left">
                  <CircleCheck size={14} strokeWidth={1.6} trigger="none" />
                  <span>事项板</span>
                </span>
                {todoTabIndicator.decisionBadgeText && (
                  <span className="bt-stage-decision-pill" aria-hidden="true">
                    <span className="bt-stage-decision-dot" />
                    <span className="mono">{todoTabIndicator.decisionBadgeText}</span>
                  </span>
                )}
              </button>
              <button type="button" role="menuitem" className="launcher-item" onClick={() => onOpenRightTab('review')}>
                <span className="launcher-item-left">
                  <FileDiff size={14} strokeWidth={1.6} trigger="none" />
                  <span>验收 (Git Diff)</span>
                </span>
              </button>
              <button type="button" role="menuitem" className="launcher-item" onClick={() => onOpenRightTab('file')}>
                <span className="launcher-item-left">
                  <FileText size={14} strokeWidth={1.6} trigger="none" />
                  <span>工作区文件</span>
                </span>
              </button>
              <button type="button" role="menuitem" className="launcher-item" onClick={() => onOpenRightTab('pty')}>
                <span className="launcher-item-left">
                  <Terminal size={14} strokeWidth={1.6} trigger="none" />
                  <span>本地 Shell</span>
                </span>
              </button>

              <div className="launcher-label spaced">协作与调试</div>
              <button type="button" role="menuitem" className="launcher-item" onClick={() => onOpenRightTab('artifact')}>
                <span className="launcher-item-left">
                  <Layers size={14} strokeWidth={1.6} trigger="none" />
                  <span>Artifact / 方案</span>
                </span>
              </button>
              <button
                type="button"
                role="menuitem"
                className="launcher-item"
                onClick={() => {
                  onSelectChildThread(null);
                  onOpenRightTab('subthread');
                }}
              >
                <span className="launcher-item-left">
                  <GitFork size={14} strokeWidth={1.6} trigger="none" />
                  <span>子任务</span>
                </span>
              </button>
              <button type="button" role="menuitem" className="launcher-item" onClick={() => onOpenRightTab('sidechat')}>
                <span className="launcher-item-left">
                  <MessageSquare size={14} strokeWidth={1.6} trigger="none" />
                  <span>边聊</span>
                </span>
              </button>
              {canOpenSwarmPanel && (
                <button type="button" role="menuitem" className="launcher-item" onClick={() => onOpenRightTab('swarm')}>
                  <span className="launcher-item-left">
                    <Users size={14} strokeWidth={1.6} color="var(--accent-signal)" trigger="none" />
                    <span>{nativeSwarmSupported ? 'Swarm 面板' : 'Swarm 协同'}</span>
                  </span>
                </button>
              )}
              <button type="button" role="menuitem" className="launcher-item" onClick={() => onOpenRightTab('remote')}>
                <span className="launcher-item-left">
                  <MonitorPlay size={14} strokeWidth={1.6} trigger="none" />
                  <span>远端视口</span>
                </span>
              </button>
              <button type="button" role="menuitem" className="launcher-item" onClick={() => onOpenRightTab('selfmod')}>
                <span className="launcher-item-left">
                  <Wrench size={14} strokeWidth={1.6} trigger="none" />
                  <span>自举调试</span>
                </span>
              </button>

              {stageLaunchableExtensions.length > 0 && (
                <>
                  <div className="launcher-label spaced">第三方扩展</div>
                  {stageLaunchableExtensions.map((ext) => (
                    <button
                      key={ext.id}
                      type="button"
                      role="menuitem"
                      className="launcher-item"
                      onClick={() => onOpenRightTab(makeExtensionStageTab(ext.id))}
                    >
                      <span className="launcher-item-left">
                        {renderExtensionStageIcon(ext.manifest?.stageTab?.icon)}
                        <span>{ext.manifest?.stageTab?.title ?? ext.name}</span>
                      </span>
                    </button>
                  ))}
                </>
              )}

              <button type="button" role="menuitem" className="launcher-item more" onClick={onOpenExtensionsAde}>
                <span className="launcher-item-left">
                  <Blocks size={14} strokeWidth={1.6} trigger="none" />
                  <span>扩展与接入…</span>
                </span>
              </button>
            </AnchoredPopover>
          </div>
        </div>

        <div className="stage-head-right">
          {stageTab !== 'pty' && (
            <button
              type="button"
              className={`icon-btn sm action-icon ${threadMemory.splitTerminalOpen ? 'active' : ''}`}
              aria-pressed={threadMemory.splitTerminalOpen}
              title={threadMemory.splitTerminalOpen ? '收起底部分屏终端' : '在底部展开分屏终端'}
              aria-label={threadMemory.splitTerminalOpen ? '收起底部分屏终端' : '展开底部分屏终端'}
              onClick={() => {
                rememberedThreadsRef.current?.add(proj.id);
                threadMemory.setSplitTerminalOpen(!threadMemory.splitTerminalOpen);
              }}
            >
              {threadMemory.splitTerminalOpen ? (
                <PanelBottomClose size={14} strokeWidth={1.6} trigger="none" />
              ) : (
                <PanelBottomOpen size={14} strokeWidth={1.6} trigger="none" />
              )}
            </button>
          )}
          <button
            type="button"
            className="icon-btn sm action-icon hide-sm"
            title={stageFull ? '恢复分屏' : '右栏全屏'}
            aria-label={stageFull ? '恢复分屏' : '右栏全屏'}
            onClick={onToggleStageFull}
          >
            {stageFull ? <Minimize size={14} strokeWidth={1.6} /> : <Maximize size={14} strokeWidth={1.6} />}
          </button>
          <button
            type="button"
            className="icon-btn sm action-icon"
            title="收起右栏"
            aria-label="收起右栏"
            onClick={onCloseStage}
          >
            <X size={15} strokeWidth={1.6} />
          </button>
        </div>
      </header>

      <div style={{ flex: 1, minHeight: 0, display: 'flex', flexDirection: 'column' }}>
      <RightStageSplitContainer
        splitOpen={stageTab !== 'pty' && threadMemory.splitTerminalOpen}
        onToggleSplit={(next) => {
          rememberedThreadsRef.current?.add(proj.id);
          threadMemory.setSplitTerminalOpen(next);
        }}
        splitRatio={threadMemory.splitRatio}
        onSplitRatioChange={(ratio) => {
          rememberedThreadsRef.current?.add(proj.id);
          threadMemory.setSplitRatio(ratio);
        }}
        showHeaderBar={stageTab === 'file'}
        showSplitToggleInHeader={false}
        headerLeft={
          stageTab === 'file' ? (
            <div className="seg" role="tablist" aria-label="工作区文件视图">
              <button
                type="button"
                role="tab"
                aria-selected={filesSubMode === 'tree'}
                className={`seg-btn ${filesSubMode === 'tree' ? 'on' : ''}`}
                onClick={() => setFilesSubMode('tree')}
              >
                {filesSubMode === 'tree' && <SlidingIndicator layoutId="files-submode" />}
                <FileText size={12} strokeWidth={1.65} trigger="none" />
                <span>文件树</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={filesSubMode === 'search'}
                className={`seg-btn ${filesSubMode === 'search' ? 'on' : ''}`}
                onClick={() => setFilesSubMode('search')}
              >
                {filesSubMode === 'search' && <SlidingIndicator layoutId="files-submode" />}
                <Search size={12} strokeWidth={1.65} trigger="none" />
                <span>代码搜索</span>
              </button>
            </div>
          ) : null
        }
        terminalTitle={ptyLabel ? `终端 · ${ptyLabel}` : '终端'}
        keepTerminalMounted={false}
        terminalPane={
          <MultiTerminalPanel
            threadId={`${proj.id}::split`}
            cwd={ptyCwd}
            label={ptyLabel}
            theme={theme}
            active={stageOpen && stageTab !== 'pty' && threadMemory.splitTerminalOpen}
            onAttachPty={onAttachPty}
            onDetachPty={onDetachPty}
            onSendPtyCommand={onSendPtyCommand}
            onSendErrorToChat={onSendTerminalErrorToChat}
            onOpenFile={onOpenFile}
            onNotify={onNotify}
          />
        }
        primaryPane={
      <>
      <div
        key={`stage-body-${isExtensionStageTab(stageTab) ? 'ext-hidden' : stageTab}`}
        className={`stage-body stage-tab-fade ${
          (stageTab === 'review' && proj.repo !== GLOBAL_SPACE_ID) ||
          stageTab === 'todo' ||
          stageTab === 'subthread' ||
          stageTab === 'file' ||
          stageTab === 'remote' ||
          stageTab === 'pty' ||
          isExtensionStageTab(stageTab)
            ? 'review-mode'
            : isArtifactLivePreview
            ? 'artifact-live-mode'
            : ''
        }`}
        style={isExtensionStageTab(stageTab) ? { display: 'none' } : undefined}
      >
        {/* TAB 0: IN-APP FILE EXPLORER, CODE SEARCH & INLINE EDITOR */}
        {stageTab === 'file' &&
          (filesSubMode === 'search' ? (
            <WorkspaceCodeSearchPanel
              rootPath={diffCwd || repoPath || null}
              onSearch={(req) => ipc.workspaceSearchContent(req)}
              onOpenFileAtLine={(absPath, line) => {
                setFilesSubMode('tree');
                onOpenFile(`${absPath}#L${line}`);
              }}
              onReferenceLineInChat={(relPath, line) => {
                onReferenceInChat?.(`@${relPath}#L${line}`);
                onNotify(`已引用到对话：@${relPath}#L${line}`, 'emerald');
              }}
            />
          ) : (
            <FilePreviewPanel
              files={openFiles}
              activeFileId={activeFilePreviewId}
              repoPath={repoPath}
              treeRefreshNonce={workspaceFilesChangedNonce}
              onSelectFile={onSelectPreviewFile}
              onCloseFile={onClosePreviewFile}
              onReloadFile={onReloadPreviewFile}
              onOpenFile={onOpenFile}
              onNotify={onNotify}
              onListTree={(root) => ipc.workspaceListTree(root)}
              onWriteFile={(path, content, root) =>
                ipc.workspaceWriteFile(path, content, root ?? repoPath)
              }
              onReferenceInChat={onReferenceInChat}
            />
          ))}

        {/* TAB 1: SCOPED GIT DIFF REVIEW (PR/CI & AI Self-Review surface on demand) */}
        {stageTab === 'review' && (
          proj.repo !== GLOBAL_SPACE_ID ? (() => {
            const hasPrContent = Boolean(prStatus || prError);
            const prBannerVisible =
              prDrawerPref === 'open' || (prDrawerPref === 'auto' && hasPrContent);
            const hasAiReviewContent = Boolean(
              aiReviewReport || aiReviewFindings.length > 0 || runningAiReview || aiReviewError,
            );
            const aiReviewVisible =
              aiReviewDrawerPref === 'open' ||
              (aiReviewDrawerPref === 'auto' && hasAiReviewContent);

            return (
            <>
              <CollapseRegion open={prBannerVisible}>
                <PrChecksBanner
                  repoInfo={forgeRepoInfo}
                  prStatus={prStatus}
                  loading={loadingPr}
                  error={prError}
                  fixingCheckId={fixingCheckId}
                  addressingCommentId={addressingCommentId}
                  onRefresh={() => loadForgePrStatus(false)}
                  onOpenUrl={openUrlExternally}
                  onFixFailedCheck={handleFixFailedCheck}
                  onAddressReviewComment={handleAddressReviewComment}
                  onJumpToFileLine={handleJumpToFileLine}
                  onListIssues={diffCwd ? (limit) => ipc.forgeListIssues(diffCwd, limit) : undefined}
                  onImportIssueAsTask={
                    onImportIssueAsTask
                      ? onImportIssueAsTask
                      : onSendPrompt
                      ? async (issue) => {
                          const prompt = [
                            `请处理 Issue #${issue.number}：${issue.title}`,
                            issue.url ? `链接：${issue.url}` : '',
                            issue.body ? `\n${issue.body}` : '',
                          ]
                            .filter(Boolean)
                            .join('\n');
                          await onSendPrompt(prompt);
                          onNotify(`已导入 Issue #${issue.number} 到当前线程`, 'emerald');
                        }
                      : undefined
                  }
                />
              </CollapseRegion>
              <CollapseRegion open={aiReviewVisible}>
                <AiReviewFindingsStrip
                  report={aiReviewReport}
                  findings={aiReviewFindings}
                  scopeOptions={reviewScopeOptions}
                  selectedScopeId={selectedReviewScopeId}
                  onSelectScope={(opt) => void handleSelectReviewScope(opt)}
                  running={runningAiReview}
                  fixingFindingId={fixingFindingId}
                  error={aiReviewError}
                  onRunSelfReview={handleRunAiSelfReview}
                  onJumpToFileLine={handleJumpToFileLine}
                  onFixFinding={handleFixAiFinding}
                  onDismissFinding={handleDismissAiFinding}
                />
              </CollapseRegion>
              <DiffReviewPanel
                proj={proj}
                files={effectiveDiffFiles}
                activeFile={effectiveDiffFiles[proj.activeFileIdx] ?? effectiveDiffFiles[0] ?? null}
                pendingNotes={pendingNotes}
                refreshingDiff={refreshingDiff || loadingScopedDiff}
                onRunAiReview={() => void handleRunAiSelfReview()}
                runningAiReview={runningAiReview}
                extraToolbarActions={
                  <>
                    <button
                      type="button"
                      className={`gdo-compact-pill ${
                        runningAiReview || aiReviewVisible || aiReviewFindings.length > 0
                          ? 'active'
                          : ''
                      }`}
                      aria-pressed={aiReviewVisible}
                      title={
                        runningAiReview
                          ? '独立 AI 自审运行中…'
                          : aiReviewVisible
                            ? '收起 AI 自审条'
                            : hasAiReviewContent
                              ? '展开 AI 自审结果'
                              : '对当前 Diff 发起独立 AI 自审'
                      }
                      onClick={() => {
                        if (!hasAiReviewContent) {
                          setAiReviewDrawerPref('open');
                          void handleRunAiSelfReview();
                        } else {
                          setAiReviewDrawerPref(aiReviewVisible ? 'closed' : 'open');
                        }
                      }}
                    >
                      {runningAiReview ? (
                        <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
                      ) : (
                        <Sparkles size={12} strokeWidth={1.65} trigger="none" />
                      )}
                      <span>AI 自审</span>
                      {aiReviewFindings.length > 0 && (
                        <span className="gdo-pill-badge">{aiReviewFindings.length}</span>
                      )}
                    </button>
                    <button
                      type="button"
                      className={`gdo-compact-pill ${prBannerVisible ? 'active' : ''}`}
                      aria-pressed={prBannerVisible}
                      title={
                        prStatus
                          ? `PR #${prStatus.number} · ${prStatus.title}（点击展开/收起）`
                          : '查看 PR / CI 状态或导入 Issue'
                      }
                      onClick={() => {
                        const nextOpen = !prBannerVisible;
                        setPrDrawerPref(nextOpen ? 'open' : 'closed');
                        if (nextOpen && !prStatus && !loadingPr) {
                          void loadForgePrStatus(true);
                        }
                      }}
                    >
                      <GitPullRequest size={12} strokeWidth={1.65} trigger="none" />
                      <span>{prStatus ? `#${prStatus.number}` : 'PR'}</span>
                    </button>
                  </>
                }
                onSelectFileIdx={onSelectFileIdx}
                onRefreshGitDiff={async () => {
                  setTurnScopedDiff(null);
                  setSelectedReviewScopeId(diffScope === 'branch' ? 'branch' : 'working');
                  await Promise.all([onRefreshGitDiff(), loadScopedDiff(diffScope, false)]);
                }}
                onAddInlineNote={onAddInlineNote}
                onRemoveInlineNote={onRemoveInlineNote}
                onDispatchFeedback={onDispatchFeedback}
                onNotify={onNotify}
                diffScope={diffScope}
                onChangeDiffScope={async (nextScope) => {
                  setTurnScopedDiff(null);
                  setSelectedReviewScopeId(nextScope === 'branch' ? 'branch' : 'working');
                  setDiffScope(nextScope);
                  await loadScopedDiff(nextScope, true);
                }}
                branchName={activeDiffResponse?.branch ?? proj.branchName}
                baseBranch={activeDiffResponse?.baseBranch ?? null}
                stagedPaths={stagedPaths}
                untrackedPaths={untrackedPaths}
                highlightTarget={diffHighlightTarget}
                truncationNotice={
                  activeDiffResponse?.truncated ? activeDiffResponse.truncationNotice ?? null : null
                }
                onStageFile={
                  diffCwd
                    ? async (path) => {
                        await ipc.gitStageFile(diffCwd, path);
                        await loadScopedDiff(diffScope, true);
                        await onRefreshGitDiff();
                      }
                    : undefined
                }
                onUnstageFile={
                  diffCwd
                    ? async (path) => {
                        await ipc.gitUnstageFile(diffCwd, path);
                        await loadScopedDiff(diffScope, true);
                        await onRefreshGitDiff();
                      }
                    : undefined
                }
                onDiscardFile={
                  diffCwd
                    ? async (path, untracked) => {
                        await ipc.gitDiscardFile(diffCwd, path, untracked ?? false);
                        await loadScopedDiff(diffScope, true);
                        await onRefreshGitDiff();
                      }
                    : undefined
                }
                onStageHunk={
                  diffCwd
                    ? async (patch) => {
                        await ipc.gitStageHunk(diffCwd, patch);
                        await loadScopedDiff(diffScope, true);
                        await onRefreshGitDiff();
                      }
                    : undefined
                }
                onUnstageHunk={
                  diffCwd
                    ? async (patch) => {
                        await ipc.gitUnstageHunk(diffCwd, patch);
                        await loadScopedDiff(diffScope, true);
                        await onRefreshGitDiff();
                      }
                    : undefined
                }
                onDiscardHunk={
                  diffCwd
                    ? async (patch) => {
                        await ipc.gitDiscardHunk(diffCwd, patch);
                        await loadScopedDiff(diffScope, true);
                        await onRefreshGitDiff();
                      }
                    : undefined
                }
                onOpenCommitPopover={onOpenCommitPopover}
              />
            </>
            );
          })() : (
            <div className="pty-standby">
              <MessageCircle size={26} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
              <div className="pty-standby-title">打开本地项目后可查看 Git Diff</div>
            </div>
          )
        )}

        {/* TAB 2: REAL LIVING ARTIFACT & PLAN ANNOTATOR */}
        {stageTab === 'artifact' && (
          activeArtifact || virtualPlanDoc ? (
            <ArtifactStageWorkbench
              threadId={proj.id}
              stageOpen={stageOpen}
              stageTabActive={isArtifactTabActive}
              artifacts={proj.artifacts}
              activeArtifact={activeArtifact}
              virtualPlanDoc={virtualPlanDoc}
              viewingPlanVirtualDoc={viewingPlanVirtualDoc}
              onSelectArtifact={onSelectArtifact}
              onSelectVirtualPlanDoc={setViewingPlanVirtualDoc}
              artViewMode={artViewMode}
              onChangeArtViewMode={setArtViewMode}
              mockupDevice={mockupDevice}
              onChangeMockupDevice={setMockupDevice}
              activeArtifactIsSvg={activeArtifactIsSvg}
              canOpenInBrowser={canOpenActiveArtifactInBrowser}
              openingInBrowser={openingArtifactInBrowser}
              onOpenInBrowser={(art) => {
                void handleOpenArtifactInBrowser(art);
              }}
              onExportSource={exportArtifactSource}
              onCopySource={(text, label) => {
                navigator.clipboard?.writeText(text).catch(() => {});
                onNotify(`已复制 ${label}`, 'emerald');
              }}
              previewSrcDoc={artifactPreviewSrcDoc}
              isFullscreen={isArtifactFullscreen}
              onChangeFullscreen={setIsArtifactFullscreen}
              annotatorNode={
                activeAnnotatableDoc &&
                activeAnnotKey &&
                (viewingPlanVirtualDoc || !activeArtifact || artViewMode === 'preview') ? (
                  <PlanArtifactAnnotator
                    threadId={proj.id}
                    targetType={activeAnnotatableDoc.targetType}
                    targetId={activeAnnotatableDoc.targetId}
                    title={activeAnnotatableDoc.title}
                    markdown={activeAnnotatableDoc.markdown}
                    annotations={annotationsByKey[activeAnnotKey] ?? []}
                    revisions={revisionsByKey[activeAnnotKey] ?? []}
                    loadingRevisions={loadingRevisionsKey === activeAnnotKey}
                    revising={revisingDoc}
                    approving={approvingPlan}
                    hideHeaderTitle={true}
                    className="paa-in-workbench"
                    onAddAnnotation={async (input) => {
                      const created = await ipc.addDocumentAnnotation({
                        threadId: input.threadId,
                        targetType: input.targetType,
                        targetId: input.targetId,
                        blockId: input.blockId,
                        quote: input.quote,
                        note: input.note,
                      });
                      setAnnotationsByKey((prev) => ({
                        ...prev,
                        [activeAnnotKey]: [...(prev[activeAnnotKey] ?? []), created],
                      }));
                      return created;
                    }}
                    onResolveAnnotation={async (id, resolved) => {
                      await ipc.resolveDocumentAnnotation(id, resolved);
                      setAnnotationsByKey((prev) => ({
                        ...prev,
                        [activeAnnotKey]: (prev[activeAnnotKey] ?? []).map((a) =>
                          a.id === id ? { ...a, resolved } : a,
                        ),
                      }));
                    }}
                    onDeleteAnnotation={async (id) => {
                      await ipc.deleteDocumentAnnotation(id);
                      setAnnotationsByKey((prev) => ({
                        ...prev,
                        [activeAnnotKey]: (prev[activeAnnotKey] ?? []).filter((a) => a.id !== id),
                      }));
                    }}
                    onReviseWithAnnotations={
                      onSendPrompt
                        ? async () => {
                            setRevisingDoc(true);
                            try {
                              const prompt = await ipc.buildAnnotationRevisionPrompt(
                                proj.id,
                                activeAnnotatableDoc.targetType,
                                activeAnnotatableDoc.targetId,
                              );
                              if (!prompt.trim()) {
                                onNotify('暂无未解决的行内批注', 'amber');
                                return;
                              }
                              await onSendPrompt(prompt);
                              onNotify('已携带批注向当前线程发起修订', 'emerald');
                            } catch (err) {
                              onNotify(
                                `生成修订提示词失败：${String(err).replace(/^Error:\s*/, '')}`,
                                'amber',
                              );
                            } finally {
                              setRevisingDoc(false);
                            }
                          }
                        : undefined
                    }
                    onApproveAndExecute={
                      onSendPrompt && activeAnnotatableDoc.targetType === 'plan'
                        ? async () => {
                            setApprovingPlan(true);
                            try {
                              await onSendPrompt('已批准当前方案，请按计划开始执行。');
                              onNotify('已批准方案并开始执行', 'emerald');
                            } finally {
                              setApprovingPlan(false);
                            }
                          }
                        : undefined
                    }
                    onOpenFile={onOpenFile}
                    onOpenUrl={onOpenUrl}
                  />
                ) : null
              }
            />
          ) : (
            <div className="pty-standby">
              <Layers size={26} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
              <div className="pty-standby-title">智能体发布 HTML / SVG / 文档或执行方案后会展示在这里</div>
            </div>
          )
        )}

        {/* TAB 3: UNIFIED SWARM OVERVIEW (Antigravity Native /swarm + Keel MCP Swarm) */}
        {stageTab === 'swarm' && (
          effectiveNativeSwarm ? (
            <NativeSwarmOverview
              source="native_agy"
              title={effectiveNativeSwarm.title ?? 'Antigravity Swarm'}
              goalTitle={effectiveNativeSwarm.goalTitle ?? undefined}
              goalLine={effectiveNativeSwarm.goalLine ?? undefined}
              repoPath={diffCwd || repoPath}
              tasksMap={effectiveNativeSwarm.tasks}
              threads={effectiveNativeSwarm.threads.map((t) => ({
                id: t.id,
                title: t.title,
                goal: t.goal ?? undefined,
                tasks: t.tasks,
              }))}
              members={effectiveNativeSwarm.members.map((m) => ({
                name: m.name,
                role: m.role ?? undefined,
                model: m.model ?? undefined,
                state: m.state,
                summary: m.summary ?? undefined,
                workspace: m.workspace ?? undefined,
              }))}
              board={effectiveNativeSwarm.board.map((b) => ({
                seq: b.seq,
                agent: b.agent,
                text: b.text,
                time: b.time ?? undefined,
                kind: b.kind ?? undefined,
              }))}
              screenshots={effectiveNativeSwarm.screenshots.map((s) => ({
                path: s.path,
                caption: s.caption,
                agent: s.agent ?? undefined,
                seq: s.seq ?? undefined,
              }))}
              onInspectorOpenChange={onSwarmInspectorOpenChange}
              onLoadWorkerDiff={(wtPath) => ipc.gitDiffScoped(wtPath, 'all')}
              onMergeWorker={handleMergeSwarmWorker}
              onDiscardWorker={handleDiscardSwarmWorker}
              onPostBoardMessage={
                onSendPrompt
                  ? async (text) => {
                      await onSendPrompt(text);
                    }
                  : onPostBoardMessage
              }
            />
          ) : proj.workers.length > 0 ? (
            <>
              <div className="swarm-banner">
                <div className="swarm-banner-copy">
                  <div className="swarm-banner-head">
                    <Users size={15} strokeWidth={1.6} color="var(--ink-primary)" trigger="none" />
                    <span className="stage-title">Swarm</span>
                    <span className="tag mono">{proj.workers.length} 个成员</span>
                  </div>
                  <div className="stage-desc">{proj.swarmGoal ?? `并行推进 ${proj.slug}`}</div>
                </div>
                <div className="swarm-banner-actions">
                  <div className="seg" role="tablist" aria-label="Swarm 视图">
                    <button
                      type="button"
                      role="tab"
                      aria-selected={swarmViewMode === 'overview'}
                      className={`seg-btn ${swarmViewMode === 'overview' ? 'on' : ''}`}
                      onClick={() => setSwarmViewMode('overview')}
                    >
                      总览
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={swarmViewMode === 'dag'}
                      className={`seg-btn ${swarmViewMode === 'dag' ? 'on' : ''}`}
                      onClick={() => setSwarmViewMode('dag')}
                    >
                      DAG
                    </button>
                  </div>
                  {hasRunningSwarmWorkers && (
                    <button
                      type="button"
                      className="btn ghost sm swarm-stop-btn"
                      title="停止当前所有运行中的 Swarm 成员"
                      onClick={onStopAllSwarm}
                    >
                      <CircleStop size={13} strokeWidth={1.6} trigger="none" />
                      <span>全部停止</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className={`btn secondary sm ${addWorkerOpen ? 'active-chip' : ''}`}
                    onClick={() => {
                      setAddWorkerOpen((prev) => {
                        const next = !prev;
                        if (next && !addWorkerSlug.trim()) {
                          setAddWorkerSlug(`worker-${proj.workers.length + 1}`);
                        }
                        return next;
                      });
                    }}
                  >
                    <Plus size={14} strokeWidth={1.6} />
                    <span>添加成员</span>
                  </button>
                </div>
              </div>

              {swarmViewMode === 'overview' && !addWorkerOpen && (
                <NativeSwarmOverview
                  source="keel_mcp"
                  title={`Swarm · ${proj.slug}`}
                  goalTitle={proj.swarmGoal ?? `并行推进 ${proj.slug}`}
                  repoPath={diffCwd || repoPath}
                  members={proj.workers.map((w) => ({
                    id: w.id,
                    name: w.slug.replace(/^@/, ''),
                    role: w.group,
                    engine: w.engine,
                    model: ENGINE_META[w.engine]?.name ?? w.engine,
                    state: w.status,
                    summary: w.add || w.del ? `+${w.add} -${w.del} · ${w.elapsed}` : w.elapsed,
                    workspace: w.worktreePath ?? w.branch,
                    worktreePath: w.worktreePath ?? null,
                    branch: w.branch ?? null,
                    add: w.add ?? null,
                    del: w.del ?? null,
                    elapsed: w.elapsed ?? null,
                  }))}
                  board={(proj.swarmBoard ?? []).map((post, idx) => ({
                    seq: idx + 1,
                    agent: post.from,
                    text: post.text,
                    time: post.time,
                  }))}
                  onSelectMember={(memberName) => {
                    const matched = proj.workers.find(
                      (w) => w.slug.replace(/^@/, '') === memberName.replace(/^@/, ''),
                    );
                    if (matched) {
                      onSelectWorker(matched.id);
                    }
                  }}
                  onInspectorOpenChange={onSwarmInspectorOpenChange}
                  onLoadWorkerDiff={(wtPath) => ipc.gitDiffScoped(wtPath, 'all')}
                  onMergeWorker={handleMergeSwarmWorker}
                  onDiscardWorker={handleDiscardSwarmWorker}
                  onPostBoardMessage={onPostBoardMessage}
                />
              )}

              {addWorkerOpen && (
                <form
                  className="swarm-dispatch-form"
                  onSubmit={async (e) => {
                    e.preventDefault();
                    if (addWorkerIme.isComposingOrRecent()) return;
                    const cleanSlug = addWorkerSlug.trim().replace(/^@+/, '');
                    const cleanBrief = addWorkerBrief.trim();
                    if (!cleanSlug || !cleanBrief || addWorkerBusy) return;
                    setAddWorkerBusy(true);
                    try {
                      await onDispatchSwarmWorker({
                        threadId: proj.id,
                        slug: cleanSlug,
                        group: addWorkerGroup.trim() || undefined,
                        engine: addWorkerEngine,
                        stage: addWorkerStage,
                        brief: cleanBrief,
                        isolatedWorktree: proj.repo !== GLOBAL_SPACE_ID && addWorkerIsolated,
                      });
                      setAddWorkerOpen(false);
                      setAddWorkerSlug('');
                      setAddWorkerBrief('');
                    } catch {
                      // Error toast already shown by handler
                    } finally {
                      setAddWorkerBusy(false);
                    }
                  }}
                >
                  <div className="swarm-dispatch-grid">
                    <label className="swarm-field">
                      <span className="swarm-field-label">成员标识</span>
                      <input
                        className="swarm-node-input mono"
                        value={addWorkerSlug}
                        {...addWorkerIme.compositionProps}
                        onKeyDown={(e) => {
                          addWorkerIme.handleImeKeyDown(e);
                        }}
                        onChange={(e) => setAddWorkerSlug(e.target.value)}
                        placeholder="如 ui-polish / verifier"
                        required
                      />
                    </label>
                    <label className="swarm-field">
                      <span className="swarm-field-label">分工名称</span>
                      <input
                        className="swarm-node-input"
                        value={addWorkerGroup}
                        {...addWorkerIme.compositionProps}
                        onKeyDown={(e) => {
                          addWorkerIme.handleImeKeyDown(e);
                        }}
                        onChange={(e) => setAddWorkerGroup(e.target.value)}
                        placeholder="如 前端实现 / 独立验收"
                      />
                    </label>
                    <label className="swarm-field">
                      <span className="swarm-field-label">执行智能体</span>
                      <select
                        className="swarm-node-select"
                        value={addWorkerEngine}
                        onChange={(e) => setAddWorkerEngine(e.target.value as EngineId)}
                      >
                        {(readyEngines.length ? readyEngines : engines).map((eng) => (
                          <option key={eng.id} value={eng.id}>
                            {ENGINE_META[eng.id]?.name ?? eng.name}
                          </option>
                        ))}
                      </select>
                    </label>
                    <label className="swarm-field">
                      <span className="swarm-field-label">阶段</span>
                      <select
                        className="swarm-node-select"
                        value={addWorkerStage}
                        onChange={(e) => {
                          const s = Number(e.target.value) as 1 | 2 | 3;
                          setAddWorkerStage(s);
                          setAddWorkerIsolated(s === 2);
                        }}
                      >
                        <option value={1}>阶段 1 · 规划调研</option>
                        <option value={2}>阶段 2 · 并行实现</option>
                        <option value={3}>阶段 3 · 独立验收</option>
                      </select>
                    </label>
                  </div>

                  <label className="swarm-field">
                    <span className="swarm-field-label">任务简报</span>
                    <textarea
                      className="swarm-goal-input"
                      rows={2}
                      value={addWorkerBrief}
                      {...addWorkerIme.compositionProps}
                      onKeyDown={(e) => {
                        addWorkerIme.handleImeKeyDown(e);
                      }}
                      onChange={(e) => setAddWorkerBrief(e.target.value)}
                      placeholder="写明该成员负责的文件边界、任务目标与完成标准…"
                      required
                    />
                  </label>

                  <div className="swarm-dispatch-foot">
                    <label className="swarm-check-label">
                      <input
                        type="checkbox"
                        checked={proj.repo !== GLOBAL_SPACE_ID && addWorkerIsolated}
                        disabled={proj.repo === GLOBAL_SPACE_ID}
                        onChange={(e) => setAddWorkerIsolated(e.target.checked)}
                      />
                      <span>独立 Git Worktree</span>
                    </label>
                    <div className="swarm-dispatch-btns">
                      <button
                        type="button"
                        className="btn ghost sm"
                        onClick={() => setAddWorkerOpen(false)}
                      >
                        取消
                      </button>
                      <button
                        type="submit"
                        className="btn primary sm"
                        disabled={!addWorkerSlug.trim() || !addWorkerBrief.trim() || addWorkerBusy}
                      >
                        <Send size={12} strokeWidth={1.6} trigger="none" />
                        <span>{addWorkerBusy ? '派发中…' : '派发执行'}</span>
                      </button>
                    </div>
                  </div>
                </form>
              )}

              {swarmViewMode === 'dag' && (
                <>
              <div className={`dag-board ${proj.workers.length <= 2 ? 'compact' : ''}`} ref={dagBoardRef}>
                <svg className="dag-svg" aria-hidden="true">
                  {edges.map((e, i) => (
                    <g key={i}>
                      <path
                        d={e.d}
                        fill="none"
                        stroke={e.stroke}
                        strokeWidth={1.5}
                        strokeDasharray={e.dashed ? '4 3' : undefined}
                        opacity={0.85}
                      />
                      <circle cx={e.x2} cy={e.y2} r={2.4} fill={e.stroke} />
                    </g>
                  ))}
                </svg>

                {stages.map((st) => (
                  <div className={`dag-tier ${st.nodes.length === 1 ? 'single' : ''}`} key={st.stage}>
                    {st.nodes.map((node) => {
                      const isCoord = node.slug === 'coordinator' || node.id === 'w-coordinator';
                      return (
                        <button
                          key={node.id}
                          type="button"
                          data-dag-id={node.id}
                          className={`dag-card ${node.status === 'gate' ? 'gate' : node.status === 'run' ? 'run' : ''} ${selectedWorker && node.id === selectedWorker.id ? 'selected' : ''}`}
                          onClick={() => onSelectWorker(node.id)}
                        >
                          <div className="dag-card-top">
                            <span className="dag-card-ident">
                              <AgentAvatar engine={node.engine} size="xs" />
                              <span className="dag-card-group">{node.group}</span>
                              {isCoord && <span className="dag-coord-badge">协调者</span>}
                            </span>
                            <StatusGlyph status={node.status} size={14} />
                          </div>
                          <div className="dag-card-slug">@{node.slug.replace(/^@/, '')}</div>
                          <div className="dag-card-foot">
                            <span>{workerStatusLabel(node.status)}</span>
                            <span>{node.add || node.del ? `+${node.add} -${node.del}` : node.elapsed}</span>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                ))}
              </div>

              {selectedWorker && (
                <>
                  <div className="worker-detail">
                    <span className="worker-detail-ident">
                      <AgentAvatar engine={selectedWorker.engine} size="xs" />
                      <span className="worker-detail-branch">{selectedWorker.branch}</span>
                      <span className="stage-meta">{selectedWorker.elapsed}</span>
                    </span>
                    <div className="worker-detail-actions">
                      <button type="button" className="btn primary sm" onClick={() => onSteerWorker(selectedWorker.slug)}>
                        <AtSign size={14} strokeWidth={1.6} />
                        <span>干预</span>
                      </button>
                      <button
                        type="button"
                        className="icon-btn sm action-icon"
                        title="在本地 Shell 中打开此节点目录"
                        aria-label="在本地 Shell 中打开此节点目录"
                        onClick={() => onOpenRightTab('pty')}
                      >
                        <Terminal size={14} strokeWidth={1.6} />
                      </button>
                    </div>
                  </div>
                  <SwarmWorkerLivePanel
                    threadId={proj.id}
                    worker={selectedWorker}
                    board={proj.swarmBoard ?? []}
                    onCancelSession={onCancelSession}
                    onOpenFile={onOpenFile}
                  />
                </>
              )}

              {proj.swarmSnapshots && proj.swarmSnapshots.length > 0 && (
                <>
                  <div className="swarm-section-head">
                    <span className="stage-heading">
                      <Camera size={14} strokeWidth={1.6} color="var(--accent-signal)" trigger="none" />
                      <span>阶段检查点</span>
                    </span>
                    <span className="stage-meta">{proj.swarmSnapshots.length} 项</span>
                  </div>
                  <div className="snapshot-grid">
                    {proj.swarmSnapshots.map((sn) => (
                      <button
                        key={sn.id}
                        type="button"
                        className="snapshot-card"
                        onClick={() => {
                          if (sn.kind === 'ui' && proj.artifacts.length) {
                            onSelectArtifact(proj.artifacts[0].id);
                            onSetStageTab('artifact');
                          } else {
                            onSetStageTab('review');
                          }
                        }}
                      >
                        <div className="snapshot-thumb">
                          {sn.kind === 'ui' ? (
                            <Palette size={20} strokeWidth={1.6} trigger="none" />
                          ) : sn.kind === 'test' ? (
                            <ShieldCheck size={20} strokeWidth={1.6} trigger="none" />
                          ) : (
                            <FileDiff size={20} strokeWidth={1.6} trigger="none" />
                          )}
                        </div>
                        <div className="snapshot-title">{sn.label}</div>
                        <div className="snapshot-caption">{sn.caption}</div>
                      </button>
                    ))}
                  </div>
                </>
              )}

              <div className="swarm-section-head">
                <span>共享留言板</span>
                <span className="stage-meta">{(proj.swarmBoard ?? []).length} 条</span>
              </div>
              <div className="board-list">
                {(proj.swarmBoard ?? []).map((post) => (
                  <div className="board-post" key={post.id}>
                    <div className="board-post-head">
                      <span className="board-post-author">
                        <AgentAvatar engine={post.engine} size="xs" />
                        <span className="mono">{post.from}</span>
                      </span>
                      <span className="stage-meta">{post.time}</span>
                    </div>
                    <div className="board-post-body">{renderBoardPostText(post.text)}</div>
                  </div>
                ))}
                <div className="board-compose-anchor" onClick={(e) => e.stopPropagation()}>
                  <AnchoredPopover
                    open={Boolean(boardMentionMatch && filteredBoardMentions.length > 0)}
                    origin="bottom left"
                    className="menu board-mention-menu"
                    role="listbox"
                    ariaLabel="提及 Swarm 成员"
                  >
                    <div className="menu-head">
                      <span>提及 Swarm 成员</span>
                      <span className="stage-meta">↵ 选择</span>
                    </div>
                    {filteredBoardMentions.map((item, idx) => (
                      <button
                        key={item.slug}
                        type="button"
                        role="option"
                        aria-selected={idx === boardMentionIdx}
                        className={`menu-row ${idx === boardMentionIdx ? 'selected' : ''}`}
                        onMouseDown={(e) => e.preventDefault()}
                        onMouseEnter={() => setBoardMentionIdx(idx)}
                        onClick={() => insertBoardMention(item.slug)}
                      >
                        <span className="agent-plate xs">
                          {item.isAll ? (
                            <Users size={12} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                          ) : (
                            <EngineLogo engine={item.engine!} size={13} />
                          )}
                        </span>
                        <span className="menu-label">
                          <span className="menu-title mono">{item.label}</span>
                          <span className="menu-sub">{item.subtitle}</span>
                        </span>
                        {!item.isAll && item.status && (
                          <span className={`board-mention-status ${item.status}`}>
                            <span className="board-mention-dot" aria-hidden="true" />
                            <span>{workerStatusLabel(item.status)}</span>
                          </span>
                        )}
                      </button>
                    ))}
                  </AnchoredPopover>

                  <form
                    className="board-compose-row"
                    onSubmit={async (e) => {
                      e.preventDefault();
                      if (boardIme.isComposingOrRecent()) return;
                      const clean = boardDraft.trim();
                      if (!clean) return;
                      setBoardDraft('');
                      setBoardCursor(0);
                      setBoardMentionDismissedAt(null);
                      await onPostBoardMessage(clean);
                    }}
                  >
                    <input
                      ref={boardInputRef}
                      className="composer-in sm"
                      value={boardDraft}
                      {...boardIme.compositionProps}
                      onChange={(e) => {
                        setBoardDraft(e.target.value);
                        setBoardCursor(e.target.selectionStart ?? e.target.value.length);
                        setBoardMentionDismissedAt(null);
                      }}
                      onClick={(e) => {
                        const target = e.currentTarget;
                        setBoardCursor(target.selectionStart ?? target.value.length);
                      }}
                      onKeyUp={(e) => {
                        boardIme.compositionProps.onKeyUp(e);
                        const target = e.currentTarget;
                        setBoardCursor(target.selectionStart ?? target.value.length);
                      }}
                      onKeyDown={(e) => {
                        if (boardIme.handleImeKeyDown(e)) return;
                        if (boardMentionMatch && filteredBoardMentions.length > 0) {
                          if (e.key === 'ArrowDown') {
                            e.preventDefault();
                            setBoardMentionIdx((prev) => (prev + 1) % filteredBoardMentions.length);
                            return;
                          }
                          if (e.key === 'ArrowUp') {
                            e.preventDefault();
                            setBoardMentionIdx(
                              (prev) =>
                                (prev - 1 + filteredBoardMentions.length) %
                                filteredBoardMentions.length,
                            );
                            return;
                          }
                          if (e.key === 'Enter' || e.key === 'Tab') {
                            e.preventDefault();
                            const picked =
                              filteredBoardMentions[boardMentionIdx] ?? filteredBoardMentions[0];
                            if (picked) insertBoardMention(picked.slug);
                            return;
                          }
                          if (e.key === 'Escape') {
                            e.preventDefault();
                            e.stopPropagation();
                            setBoardMentionDismissedAt(boardMentionMatch.start);
                            return;
                          }
                        }
                      }}
                      placeholder="发消息或 @成员…"
                    />
                    <button type="submit" className="send-btn sm" aria-label="发送">
                      <Send size={12} strokeWidth={1.6} trigger="none" />
                    </button>
                  </form>
                </div>
              </div>
                </>
              )}
            </>
          ) : nativeSwarmPendingGoal ? (
            <div className="swarm-setup-card swarm-observer-card is-pending">
              <div className="swarm-observer-head">
                <div className="swarm-observer-title-wrap">
                  <EngineLogo engine={leadEngine} size={16} />
                  <span className="stage-title">Antigravity 原生 Swarm</span>
                </div>
                <span className="swarm-observer-badge is-live">
                  <ThinkingSpark active />
                  <span>主智能体拆解中</span>
                </span>
              </div>
              <div className="swarm-observer-goal-preview">{nativeSwarmPendingGoal}</div>
              <p className="swarm-observer-desc">
                主智能体正在自动拆解任务、创建协同成员并初始化讨论板，状态会在此面板实时同步。
              </p>
            </div>
          ) : (() => {
            const hasThreadHistory = proj.stream.length > 0;
            const deriveContextGoal = () => {
              for (let i = proj.stream.length - 1; i >= 0; i -= 1) {
                const item = proj.stream[i];
                if (item.type === 'user' && item.text.trim()) {
                  const candidate = item.text.trim();
                  if (!/^\/swarm(?:\s|$)/i.test(candidate)) return candidate;
                }
              }
              return proj.slug && proj.slug !== '新对话'
                ? proj.slug
                : '基于当前对话上下文启动 Swarm 并行开发';
            };
            const launchSwarmWithGoal = async (rawGoal: string) => {
              const cleanGoal = rawGoal.trim();
              if (!cleanGoal && !hasThreadHistory) return;
              if (swarmLaunching) return;
              setSwarmLaunching(true);
              try {
                if (nativeSwarmSupported && onSendPrompt) {
                  await onSendPrompt(cleanGoal ? `/swarm ${cleanGoal}` : '/swarm');
                } else {
                  await onGraduateSwarm(cleanGoal || deriveContextGoal());
                }
                setSwarmGoalDraft('');
              } finally {
                setSwarmLaunching(false);
              }
            };

            return (
              <form
                className="swarm-setup-card swarm-observer-card"
                onSubmit={async (e) => {
                  e.preventDefault();
                  if (swarmSetupIme.isComposingOrRecent()) return;
                  await launchSwarmWithGoal(swarmGoalDraft);
                }}
              >
                <div className="swarm-observer-head">
                  <div className="swarm-observer-title-wrap">
                    {nativeSwarmSupported ? (
                      <EngineLogo engine={leadEngine} size={16} />
                    ) : (
                      <Users size={16} strokeWidth={1.6} color="var(--accent-signal)" trigger="none" />
                    )}
                    <span className="stage-title">
                      {nativeSwarmSupported ? 'Antigravity Swarm 面板' : 'Swarm 协同面板'}
                    </span>
                  </div>
                  <span className="swarm-observer-badge">主 Agent 自动分工</span>
                </div>

                <p className="swarm-observer-desc">
                  {nativeSwarmSupported
                    ? '直接调用 Antigravity 原生 /swarm，由主智能体自主拆解任务、调度成员与讨论板；Keel 仅负责实时监控与检视。'
                    : '由主智能体自主拆解目标并按需派发并行成员；此面板实时展示分工进度、成员状态与讨论板。'}
                </p>

                {hasThreadHistory && (
                  <div className="swarm-context-launch">
                    <div className="swarm-context-launch-copy">
                      <span className="swarm-context-launch-title">当前对话已包含上下文</span>
                      <span className="swarm-context-launch-sub">
                        无需重复输入需求，直接沿用当前对话内容启动并行拆分与协作。
                      </span>
                    </div>
                    <button
                      type="button"
                      className="btn primary sm swarm-context-launch-btn"
                      disabled={swarmLaunching}
                      onClick={() => void launchSwarmWithGoal('')}
                    >
                      <Users size={14} strokeWidth={1.6} />
                      <span>
                        {swarmLaunching
                          ? '发起中…'
                          : nativeSwarmSupported
                          ? '基于当前对话直接发起 /swarm'
                          : '基于当前对话直接发起 Swarm'}
                      </span>
                    </button>
                  </div>
                )}

                <label className="swarm-field">
                  <span className="swarm-field-label">
                    {hasThreadHistory
                      ? '补充额外分工要求（可选）'
                      : '快捷发起（或直接在对话中输入 /swarm）'}
                  </span>
                  <textarea
                    className="swarm-goal-input"
                    rows={3}
                    value={swarmGoalDraft}
                    {...swarmSetupIme.compositionProps}
                    onKeyDown={(e) => {
                      if (swarmSetupIme.handleImeKeyDown(e)) return;
                      if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                        e.preventDefault();
                        e.currentTarget.form?.requestSubmit();
                      }
                    }}
                    onChange={(e) => setSwarmGoalDraft(e.target.value)}
                    placeholder={
                      hasThreadHistory
                        ? '可选：补充额外分工要求，留空则直接沿用当前对话上下文'
                        : '输入任务目标（例如：重构登录鉴权中间件并补充单测），交给主智能体自动拆分…'
                    }
                  />
                </label>

                <div className="swarm-setup-foot">
                  <span className="stage-meta">
                    {nativeSwarmSupported ? '直通 Antigravity 原生 /swarm' : '无需手动配置成员'}
                  </span>
                  <button
                    type="submit"
                    className="btn primary sm"
                    disabled={(!swarmGoalDraft.trim() && !hasThreadHistory) || swarmLaunching}
                  >
                    <Users size={14} strokeWidth={1.6} />
                    <span>
                      {swarmLaunching
                        ? '发起中…'
                        : nativeSwarmSupported
                        ? '发起 /swarm'
                        : '发起 Swarm'}
                    </span>
                  </button>
                </div>
              </form>
            );
          })()
        )}

        {/* TAB 4B: REAL ISOLATED ACP SIDE CHAT */}
        {stageTab === 'sidechat' && (
          <div className="sidechat-wrap">
            <div className="sidechat-head">
              <span className="sidechat-title">
                <MessageSquare size={14} strokeWidth={1.6} color="var(--accent-signal)" trigger="none" />
                <span>边聊</span>
              </span>
              <span className="tag">独立 ACP 会话 · 不写入主上下文</span>
            </div>
            <div className="sidechat-feed">
              {sideChatMsgs.length === 0 ? (
                <div className="sidechat-empty">
                  随时向当前智能体提临时问题，不影响主对话上下文。
                </div>
              ) : (
                sideChatMsgs.map((m) => (
                  <div
                    key={m.id}
                    className={`sidechat-bubble ${m.me ? 'me' : ''} ${m.isError ? 'err' : ''}`}
                  >
                    {m.me ? (
                      m.text
                    ) : (
                      <MarkdownContent
                        text={m.text}
                        onOpenFile={onOpenFile}
                        onOpenUrl={onOpenUrl}
                      />
                    )}
                  </div>
                ))
              )}
              {sideChatBusy && (
                <div className="sidechat-bubble loading">
                  <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                  <span>思考中…</span>
                </div>
              )}
            </div>
            <form className="sidechat-input-row" onSubmit={(e) => void submitSideChat(e)}>
              <input
                className="composer-in"
                value={sideChatInput}
                disabled={sideChatBusy}
                onChange={(e) => setSideChatInput(e.target.value)}
                {...sideChatIme.compositionProps}
                onKeyDown={(e) => {
                  if (sideChatIme.handleImeKeyDown(e)) return;
                }}
                placeholder="随手问当前智能体…"
              />
              <button
                type="submit"
                className="send-btn sm"
                disabled={sideChatBusy || !sideChatInput.trim()}
                aria-label="发送边聊"
              >
                <Send size={13} strokeWidth={1.6} trigger="none" />
              </button>
            </form>
          </div>
        )}

        {/* TAB 4C: ON-DEMAND MULTI-TAB / SPLIT DEV SHELL (Strictly Developer Shell, ZERO Chat TUI Toggle) */}
        {stageTab === 'pty' && (
          <MultiTerminalPanel
            threadId={proj.id}
            cwd={ptyCwd}
            label={ptyLabel}
            theme={theme}
            active={stageOpen && stageTab === 'pty'}
            onAttachPty={onAttachPty}
            onDetachPty={onDetachPty}
            onSendPtyCommand={onSendPtyCommand}
            onSendErrorToChat={onSendTerminalErrorToChat}
            onOpenFile={onOpenFile}
            onNotify={onNotify}
          />
        )}

        {/* TAB 5: SELF-BOOTSTRAP & SELF-MODIFICATION STAGE */}
        {stageTab === 'selfmod' && (
          <SelfDebugStagePanel
            repoPath={repoPath}
            onSendPrompt={async (text) => {
              if (onSendPrompt) await onSendPrompt(text);
            }}
            onNotify={onNotify}
          />
        )}

        {/* TAB 5B: ON-DEMAND REMOTE DEBUG VIEWPORT (keel/media/1 + keel/tunnel/1) */}
        {stageTab === 'remote' && (
          <RemoteViewportPanel
            nodes={meshNodes}
            selectedNodeId={remoteDebugNodeId}
            onSelectNode={(nid) => onSelectRemoteDebugNode?.(nid)}
            onOpenMeshView={() => onOpenMeshView?.()}
            onOpenExternalUrl={openUrlExternally}
            onNotify={onNotify}
            desktopStatus={desktopStatus}
            onDesktopStatusChange={onDesktopStatusChange}
          />
        )}

        {/* TAB 0: GLOBAL BOT TODOLIST & SIDEBAR NON-BLOCKING DECISIONS */}
        {stageTab === 'todo' && (
          <BotTodoStagePanel
            globalScope
            botId={activeBotId}
            threadId={proj.id}
            bots={bots}
            todos={botTodos}
            selectedTodoRef={selectedTodoRef}
            refreshNonce={todoRefreshNonce}
            submittingQuestionSetId={submittingQuestionSetId}
            onSelectTodo={handleSelectTodoRef}
            onOpenThread={onOpenTodoThread}
            onOpenSubtask={handleOpenTodoSubtask}
            onSubmitQuestionAnswers={onSubmitQuestionAnswers}
            onOpenFile={onOpenFile}
            onOpenUrl={onOpenUrl}
            onTodosChanged={onBotTodosChanged}
            onNotify={onNotify}
          />
        )}

        {/* TAB 6: DELEGATED SUBTHREAD INSPECTOR */}
        {stageTab === 'subthread' && (
          <ChildThreadStagePanel
            childThreads={childThreads}
            selectedChildId={selectedChildId}
            parentStreamCards={parentStreamCards}
            planEntriesByThread={planEntriesByThread}
            onHydratePlanEntries={onHydratePlanEntries}
            onSelectChild={onSelectChildThread}
            onOpenInMain={onOpenChildInMain}
            onOpenDiff={onOpenChildDiff}
            onSendMessage={onSendChildMessage}
            onReplyQuestion={onReplyDelegatedQuestion}
            onCancelChild={onCancelDelegatedChild}
            onStopAllChildren={onStopAllChildren}
            onOpenFile={onOpenFile}
            onOpenDelegateModal={onOpenDelegateModal}
            onOpenTodo={(todoRef) => {
              onSelectTodo?.(todoRef);
              onOpenRightTab('todo');
            }}
          />
        )}
      </div>
      {extRuntime && (
        <ExtensionStagePanel
          activeStageTab={stageTab}
          openStageTabs={openStageTabs}
          extensions={installedExtensions}
          runtime={extRuntime}
          theme={theme}
          visible={stageOpen && isExtensionStageTab(stageTab)}
          onOpenSettings={onOpenExtensionSettings}
          onApproveOrigin={onApproveExtensionOrigin}
          onRequestReconsent={onRequestExtensionReconsent}
          onReloadExtension={onReloadExtension}
          onNotify={onNotify}
        />
      )}
      </>
        }
      />
      </div>

      {hasTestsReport && (
        <footer className="stage-foot">
          <button
            type="button"
            className="stage-test-btn"
            title="查看验证报告"
            onClick={(e) => {
              e.stopPropagation();
              onToggleTestsPopover();
            }}
          >
            <ShieldCheck size={14} strokeWidth={1.6} trigger="none" />
            <span>{proj.testsLabel}</span>
          </button>
        </footer>
      )}
    </aside>
  );
}

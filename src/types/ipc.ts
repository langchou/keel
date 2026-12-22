export type WorkerStatus = 'done' | 'run' | 'gate' | 'wait';

export type EngineId =
  | 'AGY'
  | 'CLAUDE'
  | 'CDX'
  | 'OPENCODE'
  | 'GEMINI'
  | 'GOOSE'
  | 'PI'
  | 'CURSOR'
  | 'COPILOT'
  | 'AMP'
  | 'DEVIN'
  | 'CLINE'
  | 'KIMI'
  | 'QWEN'
  | 'DSH'
  | 'KIRO'
  | 'VIBE'
  | 'AIDER';

export type VendorLogoId =
  | 'antigravity'
  | 'claudecode'
  | 'codex'
  | 'opencode'
  | 'gemini'
  | 'goose'
  | 'pi'
  | 'cursor'
  | 'githubcopilot'
  | 'amp'
  | 'devin'
  | 'cline'
  | 'kimi'
  | 'qwen'
  | 'deepseek'
  | 'kiro'
  | 'mistral'
  | 'aider'
  | 'figma'
  | 'github'
  | 'google';

export type BuiltinStageTab =
  | 'todo'
  | 'review'
  | 'file'
  | 'artifact'
  | 'subthread'
  | 'swarm'
  | 'sidechat'
  | 'pty'
  | 'remote'
  | 'selfmod';

export type ExtensionStageTab = `ext:${string}`;

export type StageTab = BuiltinStageTab | ExtensionStageTab;

export const EXTENSION_STAGE_TAB_PREFIX = 'ext:' as const;

export function isExtensionStageTab(tab: unknown): tab is ExtensionStageTab {
  return (
    typeof tab === 'string' &&
    /^ext:[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/.test(tab)
  );
}

export function makeExtensionStageTab(extId: string): ExtensionStageTab {
  return `ext:${extId}`;
}

export function extractExtensionIdFromStageTab(tab: unknown): string | null {
  if (!isExtensionStageTab(tab)) return null;
  return tab.slice(EXTENSION_STAGE_TAB_PREFIX.length);
}

export type ThemeId = 'geist' | 'linear' | 'vesper' | 'flexoki';
export type EditorId = 'Zed' | 'Cursor' | 'VS Code';
export type PluginCategory = 'MCP' | 'Skill' | '连接器' | 'ADE 扩展';
export type MemoryTier = 'L1' | 'L2' | 'L3';
export type MemoryScope = 'off' | 'project' | 'global';
export type PermissionMode = 'supervised' | 'auto_edits' | 'full_access';

export interface MemoryWriteNote {
  id: string;
  text: string;
  undone?: boolean;
}

export interface RepoWorkspace {
  id: string;
  short: string;
  name: string;
  path: string;
  accent: string;
  defaultBranch?: string | null;
  /** Project memory isolation: no agent may carry this repo's content into cross-project memory */
  firewall?: boolean;
  createdAt?: string;
}

export interface WorkerNode {
  id: string;
  stage: 1 | 2 | 3;
  group: string;
  slug: string;
  engine: EngineId;
  branch: string;
  worktreePath?: string | null;
  status: WorkerStatus;
  elapsed: string;
  deps: string[];
  add: number;
  del: number;
}

export interface SwarmBoardPost {
  id: string;
  from: string;
  engine: EngineId;
  time: string;
  text: string;
}

export interface SwarmSnapshot {
  id: string;
  label: string;
  time: string;
  worker: string;
  caption: string;
  kind: 'ui' | 'diff' | 'test';
}

export interface AutoStep {
  id: string;
  actors: EngineId[];
  tag: string;
  summary: string;
  time: string;
}

export interface DiffLine {
  ln: number;
  kind: 'ctx' | 'add' | 'del';
  code: string;
}

export interface DiffFile {
  path: string;
  short: string;
  summary: string;
  workerId: string;
  add: number;
  del: number;
  lines: DiffLine[];
}

export interface InlineNote {
  id: string;
  fileIdx: number;
  line: number;
  author: string;
  text: string;
  dispatched: boolean;
}

export interface LivingArtifact {
  id: string;
  title: string;
  kind: 'ui' | 'image' | 'diagram' | 'doc';
  badge: string;
  version: string;
  source: string;
}

export interface KeelExtension {
  id: string;
  name: string;
  category: PluginCategory;
  author: string;
  desc: string;
  installed: boolean;
  connected?: boolean;
  panelEnabled?: boolean;
  vendorLogo?: VendorLogoId | null;
}

export type KeelPlugin = KeelExtension;

export interface AgentMemoryItem {
  id: string;
  agentId?: string | null;
  tier: MemoryTier;
  scope: string;
  text: string;
  tags?: string[];
  sourceRepo?: string | null;
  targetRepo?: string | null;
  enabled: boolean;
  createdAt?: string;
  updatedAt?: string;
}

export interface GlobalAgent {
  id: string;
  handle: string;
  name: string;
  engine: EngineId;
  role: string;
  instructions: string;
  autoTrigger: string | null;
  skills: string[];
  globalMemoryEnabled: boolean;
  memoryScope: MemoryScope;
  memoryProjects: 'all' | string[];
  memoryItems: AgentMemoryItem[];
}

export interface PromptAttachment {
  id: string;
  /** `"file"` = local path reference only (never reads/uploads file contents); `"image"` = local image path + optional ephemeral thumbnail. */
  kind: 'file' | 'image';
  path: string;
  name: string;
  mimeType?: string | null;
  isDirectory?: boolean;
  previewDataUrl?: string | null;
  /** Stable 1-based monotonic image index within a draft/turn (e.g. `1` -> `[图片 #1]`). */
  imageIndex?: number | null;
}

export interface PendingDelegationQuestion {
  id: string;
  fromSlug: string;
  question: string;
  options: string[];
  createdAt: string;
}

export interface TurnMetrics {
  ttftMs?: number | null;
  durationMs?: number | null;
  tps?: number | null;
  inputTokens?: number | null;
  outputTokens?: number | null;
  cachedReadTokens?: number | null;
  cachedWriteTokens?: number | null;
  thoughtTokens?: number | null;
  totalTokens?: number | null;
  cacheHitRate?: number | null; // 0..100
  contextUsed?: number | null;
  contextSize?: number | null;
  model?: string | null;
  effort?: string | null;
}

export interface ToolCallSummary {
  id: string;
  toolName: string;
  target?: string | null;
  status: 'running' | 'done' | 'error';
  summary?: string | null;
  durationMs?: number | null;
  time?: string | null;
}

export type StreamItem =
  | {
      id: string;
      type: 'user';
      time: string;
      text: string;
      mention?: string;
      attachments?: PromptAttachment[];
    }
  | {
      id: string;
      type: 'assistant';
      engine: EngineId;
      author?: string;
      badge?: string;
      time: string;
      text: string;
      thought?: string;
      thoughtSec?: number;
      toolCalls?: ToolCallSummary[];
      artifactId?: string;
      artifactIds?: string[];
      memoryRefs?: string[];
      memoryWrite?: MemoryWriteNote;
      metrics?: TurnMetrics | null;
    }
  | {
      id: string;
      type: 'plan_proposal';
      title: string;
      summary: string;
      suggestedSlug: string;
      launched: boolean;
    }
  | {
      id: string;
      type: 'auto_summary';
      headline: string;
      duration: string;
      steps: AutoStep[];
    }
  | {
      id: string;
      type: 'deliverable';
      time: string;
      text: string;
      filesCount: number;
      add: number;
      del: number;
      testsSummary: string;
      artifactId?: string;
    }
  | {
      id: string;
      type: 'product_decision';
      title: string;
      options: Array<{ id: string; label: string; primary?: boolean }>;
      resolved: string | null;
    }
  | {
      id: string;
      type: 'delegation_card';
      childThreadId: string;
      role: string;
      slug: string;
      engine: EngineId;
      model?: string | null;
      effort?: string | null;
      isolation: 'shared' | 'worktree' | string;
      branch?: string | null;
      worktreePath?: string | null;
      repoId?: string | null;
      repoName?: string | null;
      nodeName?: string | null;
      status: 'running' | 'waiting_reply' | 'done' | 'failed' | 'cancelled' | string;
      summary: string;
      question?: string | null;
      questionId?: string | null;
      elapsed?: string | null;
      add?: number;
      del?: number;
      time: string;
    };

export interface ProjectRun {
  id: string;
  slug: string;
  titleSource?: 'default' | 'auto_seed' | 'ai_summary' | 'user' | string | null;
  repo: string;
  projectState: 'chat' | 'ready' | 'decision' | 'running' | 'shipped';
  ambient: 'emerald' | 'amber';
  selectedWorkerId: string;
  activeFileIdx: number;
  prNumber: number | null;
  prUrl?: string | null;
  worktreePath?: string | null;
  branchName?: string | null;
  acpSessionId?: string | null;
  acpEngine?: EngineId | null;
  parentThreadId?: string | null;
  threadSource?: 'user' | 'subagent' | 'handoff' | string | null;
  delegatedRole?: string | null;
  delegatedStatus?: 'running' | 'waiting_reply' | 'done' | 'failed' | 'cancelled' | string | null;
  delegatedEngine?: EngineId | null;
  delegatedModel?: string | null;
  delegatedEffort?: string | null;
  delegatedAgentHandle?: string | null;
  linkedTodoId?: string | null;
  linkedTodoSeq?: number | null;
  pendingQuestion?: PendingDelegationQuestion | null;
  testsLabel: string;
  testsLog: string;
  swarmGoal?: string;
  swarmBoard?: SwarmBoardPost[];
  swarmSnapshots?: SwarmSnapshot[];
  artifacts: LivingArtifact[];
  workers: WorkerNode[];
  ptyMounted: Record<string, boolean>;
  ptyLogs: Record<string, string[]>;
  files: DiffFile[];
  notes: InlineNote[];
  stream: StreamItem[];
}

export interface AcpEngineOverride {
  engineId: EngineId;
  enabled: boolean;
  binaryPath: string;
  extraArgs: string[];
  env: Record<string, string>;
}

export interface CustomAcpAgent {
  id: string;
  name: string;
  command: string;
  args: string[];
  env: Record<string, string>;
  enabled: boolean;
}

export interface AppSettings {
  theme: ThemeId;
  defaultEditor: EditorId;
  autoInternalAlign: boolean;
  permissionMode: PermissionMode;
  defaultEngine: EngineId;
  acpOverrides: Record<string, AcpEngineOverride>;
  customAcpAgents: CustomAcpAgent[];
  dataDir: string;
  configPath: string;
  autoCheckUpdates?: boolean;
  autoInstallUpdates?: boolean;
  updateGiteaUrl?: string;
  updateGiteaRepo?: string;
  updateGiteaToken?: string | null;
  updateIncludePrerelease?: boolean;
  pushWebhookUrl?: string | null;
  queueFollowUpsWhileBusy?: boolean;
}

export interface EngineInfo {
  id: EngineId;
  name: string;
  vendor: VendorLogoId;
  binary: string;
  resolvedPath?: string | null;
  installed: boolean;
  enabled: boolean;
  supportsAcp: boolean;
  adapterRequired: boolean;
  installHint: string;
  version?: string | null;
  protocol: 'acp' | 'cli';
  defaultArgs: string[];
  status: 'ready' | 'missing' | 'running' | 'error' | 'adapter_needed' | 'disabled';
  description: string;
}

export interface AcpTestRequest {
  engineId?: EngineId | null;
  command?: string | null;
  args?: string[] | null;
  env?: Record<string, string> | null;
  cwd?: string | null;
}

export interface AcpTestResult {
  ok: boolean;
  command: string;
  args: string[];
  latencyMs: number;
  protocolVersion?: number | null;
  agentName?: string | null;
  agentVersion?: string | null;
  supportsHttpMcp: boolean;
  supportsLoadSession: boolean;
  authMethods: string[];
  error?: string | null;
  stderr?: string | null;
}

export interface AcpConfigChoice {
  value: string;
  name: string;
  description?: string | null;
}

export interface AcpConfigOption {
  id: string;
  name: string;
  category: string;
  currentValue: string;
  options: AcpConfigChoice[];
}

export interface AcpEngineConfigState {
  engine: EngineId;
  threadId?: string | null;
  sessionId?: string | null;
  options: AcpConfigOption[];
  effortByModel?: Record<string, AcpConfigOption | null>;
  supportsModel: boolean;
  supportsEffort: boolean;
  pendingForNextTurn?: boolean;
}

export interface SetAcpConfigRequest {
  engine: EngineId;
  threadId?: string | null;
  cwd?: string | null;
  configId: string;
  value: string;
}

export interface McpHubInfo {
  running: boolean;
  url: string;
  port: number;
  bridgeBinary?: string | null;
  tools: string[];
  connectedSessions: number;
}

export interface BootstrapState {
  repos: RepoWorkspace[];
  projects: ProjectRun[];
  globalAgents: GlobalAgent[];
  extensions: KeelExtension[];
  settings: AppSettings;
  engines: EngineInfo[];
  mcpHub: McpHubInfo;
}

/* ── ACP Session & Streaming ── */
export interface AcpSessionInfo {
  sessionId: string;
  engine: EngineId;
  threadId: string;
  cwd: string;
  status: 'starting' | 'ready' | 'busy' | 'closed' | 'mock';
  pid?: number | null;
  acpSessionId?: string | null;
  isSimulated: boolean;
}

export interface AcpPromptRequest {
  threadId: string;
  engine: EngineId;
  text: string;
  mention?: string | null;
  cwd?: string | null;
  agentHandle?: string | null;
  customAgentId?: string | null;
  attachments?: PromptAttachment[];
  modelOverride?: string | null;
  effortOverride?: string | null;
  skipOrchestrationHint?: boolean;
}

export interface AcpPromptResponse {
  sessionId: string;
  turnId: string;
  assistantItem: StreamItem;
  isSimulated: boolean;
  injectedMemoryCount: number;
  acpSessionId?: string | null;
}

export interface AcpSessionUpdateEvent {
  sessionId: string;
  threadId: string;
  engine: EngineId;
  kind: 'text_delta' | 'thought_delta' | 'tool_call' | 'tool_result' | 'status' | 'usage' | 'done' | 'error';
  text?: string | null;
  toolName?: string | null;
  status?: string | null;
  author?: string | null;
  metrics?: TurnMetrics | null;
}

export interface AcpPermissionRequestEvent {
  requestId: string;
  sessionId: string;
  threadId: string;
  engine: EngineId;
  title: string;
  description: string;
  options: Array<{ id: string; label: string; kind?: string }>;
}

export interface AcpSessionClosedEvent {
  sessionId: string;
  threadId: string;
  engine: EngineId;
  reason: string;
}

/* ── Swarm & Orchestrator MCP ── */
export interface SwarmWorkerSpec {
  slug: string;
  engine: EngineId;
  group: string;
  stage: 1 | 2 | 3;
  deps: string[];
  prompt: string;
}

export interface SwarmStartRequest {
  threadId: string;
  goal: string;
  repoId?: string | null;
  leadEngine: EngineId;
  workerSpecs?: SwarmWorkerSpec[];
}

export interface DispatchSwarmWorkerRequest {
  threadId: string;
  slug: string;
  group?: string;
  engine?: EngineId;
  stage?: number;
  brief: string;
  isolatedWorktree?: boolean;
  deps?: string[];
}

/* ── Unified Orchestration V2 (Parent-Child Delegation, Ask/Reply, Handoff) ── */
export interface DelegateTaskRequest {
  parentThreadId: string;
  prompt: string;
  slug?: string;
  role?: string;
  agentHandle?: string | null;
  engine?: EngineId;
  model?: string;
  effort?: string;
  isolation?: 'shared' | 'worktree';
  mode?: 'async' | 'wait';
  wakeParent?: boolean;
  respectAgentConfig?: boolean;
  repo?: string | null;
  targetNode?: string | null;
  allowGlobalSpace?: boolean;
  todoId?: string | null;
  attachments?: PromptAttachment[];
}

export interface SendChildMessageRequest {
  childThreadId: string;
  text: string;
  from?: string;
}

export interface ReplyDelegatedQuestionRequest {
  childThreadId: string;
  questionId?: string | null;
  answer: string;
  from?: string;
}

export interface HandoffThreadRequest {
  sourceThreadId: string;
  goal: string;
  summary?: string;
  engine?: EngineId;
  model?: string;
  effort?: string;
  isolation?: 'shared' | 'worktree';
  branchName?: string;
}

export interface OrchestrationChildUpdateEvent {
  parentThreadId: string;
  childThread: ProjectRun;
  card: StreamItem;
}

export interface OrchestrationQuiescenceEvent {
  parentThreadId: string;
  pendingCount: number;
  pendingSlugs: string[];
}

export interface OrchestrationHandoffCreatedEvent {
  sourceThreadId: string;
  thread: ProjectRun;
}

export interface SwarmRunResponse {
  runId: string;
  threadId: string;
  goal: string;
  workers: WorkerNode[];
  board: SwarmBoardPost[];
  autoSummary: StreamItem;
}

/* ── Git Worktree, Diff, PR, Editor & Lazy PTY ── */
export interface WorktreeInfo {
  path: string;
  branch: string;
  head: string;
  isMain: boolean;
  locked: boolean;
}

export interface GitDiffResponse {
  files: DiffFile[];
  totalAdd: number;
  totalDel: number;
  branch: string;
  isDirty: boolean;
  repoPath: string;
}

export interface CreatePrRequest {
  repoPath: string;
  title: string;
  body: string;
  baseBranch?: string | null;
  headBranch?: string | null;
  draft?: boolean;
}

export interface CreatePrResponse {
  prNumber?: number | null;
  url: string;
  commandOutput: string;
  simulated: boolean;
}

export interface PtySpawnRequest {
  sessionKey: string;
  cwd: string;
  cols?: number;
  rows?: number;
  shell?: string | null;
  program?: string | null;
  args?: string[] | null;
  env?: Record<string, string> | null;
  repoId?: string | null;
}

export interface PtyInfo {
  sessionKey: string;
  cwd: string;
  shell: string;
  alive: boolean;
}

export interface PtyOutputEvent {
  sessionKey: string;
  data: string;
}

export interface PtyExitEvent {
  sessionKey: string;
  exitCode?: number | null;
}

/* ── Memory Search / CRUD ── */
export interface MemoryQueryRequest {
  query?: string | null;
  agentId?: string | null;
  tier?: MemoryTier | null;
  repo?: string | null;
  includeCrossProject?: boolean;
  limit?: number;
}

export interface MemoryUpsertRequest {
  id?: string | null;
  agentId?: string | null;
  tier: MemoryTier;
  scope: string;
  text: string;
  tags?: string[];
  sourceRepo?: string | null;
  targetRepo?: string | null;
  enabled?: boolean;
}

export interface CreateGlobalAgentRequest {
  handle: string;
  name: string;
  engine: EngineId;
  role: string;
  instructions: string;
  autoTrigger?: string | null;
  skills: string[];
  globalMemoryEnabled?: boolean;
  memoryScope: MemoryScope;
  memoryProjects?: 'all' | string[];
}

export interface UpdateGlobalAgentRequest {
  id: string;
  name?: string;
  engine?: EngineId;
  role?: string;
  instructions?: string;
  autoTrigger?: string | null;
  clearAutoTrigger?: boolean;
  skills?: string[];
  globalMemoryEnabled?: boolean;
  memoryScope?: MemoryScope;
  memoryProjects?: 'all' | string[];
}

export interface CreateThreadRequest {
  id?: string;
  slug: string;
  repo: string;
  titleSource?: 'default' | 'auto_seed' | 'ai_summary' | 'user' | string | null;
  threadSource?: 'user' | 'bot' | 'subagent' | 'handoff' | string | null;
  delegatedAgentHandle?: string | null;
}

export interface SummarizeThreadTitleRequest {
  threadId: string;
  engine?: EngineId | null;
  customAgentId?: string | null;
  cwd?: string | null;
  userMessage?: string | null;
  assistantReply?: string | null;
  attachmentNames?: string[];
  force?: boolean;
}

export interface SummarizeThreadTitleResponse {
  threadId: string;
  title: string;
  titleSource: string;
  updated: boolean;
}

export interface ThreadTitleUpdatedEvent {
  threadId: string;
  slug: string;
  titleSource: string;
}

export interface InitLocalProjectRequest {
  slug: string;
  parentDir?: string | null;
  initGit?: boolean;
}

export interface LocalDirEntry {
  name: string;
  path: string;
  isDirectory: boolean;
  size: number;
}

export interface LocalFilePreviewResponse {
  path: string;
  name: string;
  ext: string;
  kind: 'markdown' | 'code' | 'image' | 'directory' | 'binary' | string;
  content?: string | null;
  entries: LocalDirEntry[];
  size: number;
  lineCount: number;
  truncated: boolean;
  startLine?: number | null;
  endLine?: number | null;
}

/* ── Self-Bootstrap & Runtime Diagnostics ── */
export interface DiagnosticLogEntry {
  timestamp: string;
  level: string;
  target: string;
  message: string;
}

export interface SelfDebugLogLine {
  instanceId: string;
  timestamp: string;
  stream: 'stdout' | 'stderr' | 'system' | string;
  line: string;
}

export interface SelfDebugInstanceInfo {
  id: string;
  pid: number;
  mode: 'tauri-dev' | 'web-only' | string;
  status: 'starting' | 'running' | 'exited' | 'failed' | string;
  port: number | null;
  devUrl: string | null;
  instanceLabel: string | null;
  dataDir: string | null;
  repoRoot: string;
  startedAt: string;
  exitCode: number | null;
  logCount: number;
}

export interface SelfCheckStepResult {
  name: string;
  command: string;
  ok: boolean;
  exitCode: number | null;
  durationMs: number;
  output: string;
}

export interface SelfCheckResult {
  ok: boolean;
  scope: 'frontend' | 'rust' | 'all' | string;
  durationMs: number;
  finishedAt: string;
  steps: SelfCheckStepResult[];
}

export interface RuntimeDiagnostics {
  pid: number;
  version: string;
  instanceLabel: string | null;
  isDebugBuild: boolean;
  dataDir: string;
  dbPath: string;
  configPath: string;
  devUrl: string | null;
  mcpHub: McpHubInfo;
  acpSessions: AcpSessionInfo[];
  ptySessions: PtyInfo[];
  recentLogs: DiagnosticLogEntry[];
  managedInstances?: SelfDebugInstanceInfo[];
  lastSelfCheck?: SelfCheckResult | null;
}

export interface SelfDebugLaunchResult {
  instanceId?: string | null;
  pid: number | null;
  mode: string;
  message: string;
}

/* ── Multi-Device Co-Connection (Pure Rust iroh P2P) ── */
export type DeviceScope =
  | 'read'
  | 'chat'
  | 'approve'
  | 'write'
  | 'terminal'
  | 'admin'
  | 'desktop:view'
  | 'desktop:control';

export interface PairedDevice {
  endpointId: string;
  deviceName: string;
  platform: string;
  scopes: DeviceScope[];
  pairedAt: string;
  lastSeenAt: string;
  revokedAt?: string | null;
}

export interface RemoteHostRecord {
  endpointId: string;
  hostName: string;
  endpointAddrJson: string;
  scopes: DeviceScope[];
  alwaysOn: boolean;
  lastSeq: number;
  pairedAt: string;
  lastConnectedAt?: string | null;
}

export interface RemoteHostStatus {
  endpointId: string;
  hostName: string;
  scopes: DeviceScope[];
  alwaysOn: boolean;
  state: 'connected' | 'connecting' | 'offline' | string;
  lastSeq: number;
  pairedAt: string;
  lastConnectedAt?: string | null;
  error?: string | null;
}

export interface PairingTicketInfo {
  uri: string;
  hostName: string;
  endpointId: string;
  expiresAt: string;
  defaultScopes: DeviceScope[];
}

export interface P2pStatusInfo {
  running: boolean;
  endpointId?: string | null;
  hostName: string;
  relayUrl?: string | null;
  directAddrs: string[];
  activeConnections: number;
  pairedDeviceCount: number;
  latestSeq: number;
}

/* ── Online Auto-Updater & Blind Push Webhook ── */
export interface UpdateAssetInfo {
  name: string;
  downloadUrl: string;
  sizeBytes: number;
  sha256?: string | null;
}

export interface UpdateCheckResult {
  currentVersion: string;
  latestVersion: string;
  releaseTag: string;
  hasUpdate: boolean;
  releaseName: string;
  releaseNotes: string;
  publishedAt?: string | null;
  htmlUrl?: string | null;
  matchedAsset?: UpdateAssetInfo | null;
  allAssets: UpdateAssetInfo[];
  authSource: string;
  checkedAt: string;
  error?: string | null;
}

export interface UpdateInstallResult {
  ok: boolean;
  version: string;
  downloadedPath: string;
  installedPath?: string | null;
  relaunchTriggered: boolean;
  readyToRestart?: boolean;
  sha256Verified: boolean;
  releaseTag?: string | null;
  releaseName?: string | null;
  releaseNotes?: string | null;
  publishedAt?: string | null;
  htmlUrl?: string | null;
  message: string;
}

export interface PendingUpdateRecord {
  version: string;
  releaseTag: string;
  releaseName: string;
  notes: string;
  pubDate?: string | null;
  htmlUrl?: string | null;
  downloadedPath: string;
  stagedAppPath?: string | null;
  targetAppPath?: string | null;
  readyToRestart: boolean;
  sha256Verified: boolean;
  savedAt: string;
}

export interface UpdaterStateSnapshot {
  currentVersion: string;
  lastSeenVersion?: string | null;
  pendingUpdate?: PendingUpdateRecord | null;
}

export interface UpdateRelaunchRequest {
  version?: string | null;
  releaseTag?: string | null;
  releaseName?: string | null;
  notes?: string | null;
  pubDate?: string | null;
  htmlUrl?: string | null;
}

export interface UpdateRelaunchResult {
  ok: boolean;
  version: string;
  relaunchTriggered: boolean;
  message: string;
}

export interface UpdateProgressEvent {
  stage: string;
  version?: string | null;
  percent?: number | null;
  downloadedBytes?: number | null;
  totalBytes?: number | null;
  message: string;
}

export interface PushWebhookTestResult {
  ok: boolean;
  message: string;
}

/* ── Keel v2 Personal Mesh Topology, Governance & Shared BOTs ── */
export type MeshPrivacyMode = 'auto' | 'direct_or_private_relay' | 'lan_only';

export type MeshPathKind =
  | 'local'
  | 'ssh_direct'
  | 'lan_direct'
  | 'wan_direct'
  | 'private_relay'
  | 'public_relay'
  | 'offline';

export type MeshTransportMode = 'auto' | 'ssh' | 'p2p';
export type SshHostKeyPolicy = 'accept_new' | 'strict';

export interface MeshNodeTransportConfig {
  nodeId: string;
  transportMode: MeshTransportMode;
  sshTarget: string | null;
  sshPort: number | null;
  sshIdentityFile: string | null;
  remoteApiPort: number;
  hostKeyPolicy: SshHostKeyPolicy;
}

export interface MeshConfigureNodeTransportRequest {
  nodeId: string;
  transportMode: MeshTransportMode;
  sshTarget?: string | null;
  sshPort?: number | null;
  sshIdentityFile?: string | null;
  remoteApiPort?: number | null;
  hostKeyPolicy?: SshHostKeyPolicy | null;
}

export interface MeshProbeNodeTransportResult {
  nodeId: string;
  ok: boolean;
  activePathKind: MeshPathKind | string;
  rttMs: number | null;
  serverVersion: string | null;
  diagCode: string | null;
  message: string;
}

export interface MeshEnrollServerViaSshRequest {
  sshTarget: string;
  sshPort?: number | null;
  sshIdentityFile?: string | null;
  remoteApiPort?: number | null;
  hostKeyPolicy?: SshHostKeyPolicy | null;
  transportMode?: MeshTransportMode | null;
  hostName?: string | null;
  dataDir?: string | null;
}

export interface MeshEnrollServerViaSshResult {
  ok: boolean;
  nodeId: string;
  displayName: string;
  meshId: string;
  sasCode: string;
  daemonReady: boolean;
  activePathKind: MeshPathKind | string;
  rttMs: number | null;
  serverVersion: string | null;
  diagCode: string | null;
  message: string;
  status: MeshStatusSnapshot;
}

export interface MeshPrebindServerSshRequest {
  sshTarget: string;
  sshPort?: number | null;
  sshIdentityFile?: string | null;
  remoteApiPort?: number | null;
  hostKeyPolicy?: SshHostKeyPolicy | null;
}

export type MeshNodeRole = 'admin' | 'workstation' | 'super_node' | 'mobile' | 'runner';

export interface LocalInboundPolicy {
  allowRemoteExec: boolean;
  allowTunnelPorts: number[];
  allowDesktopView: boolean;
  allowDesktopControl: boolean;
  privacyMode: MeshPrivacyMode | string;
  ephemeralDiskBudgetGb: number;
}

export interface NodeCapabilityManifest {
  os: string;
  arch: string;
  hostname: string;
  tools: string[];
  engines: string[];
  boundRepos: string[];
  freeDiskGb: number;
  diskBudgetGb: number;
  probedAt: string;
}

export interface MeshNodeRecord {
  nodeId: string;
  displayName: string;
  role: MeshNodeRole | string;
  platform: string;
  os: string;
  arch: string;
  online: boolean;
  pathKind: MeshPathKind | string;
  rttMs: number | null;
  scopes: string[];
  capabilities: string[];
  boundRepos: string[];
  isSelf: boolean;
  isRevoked: boolean;
  lastSeenAt: string;
  transportMode?: MeshTransportMode;
  sshTarget?: string | null;
  sshPort?: number | null;
  sshIdentityFile?: string | null;
  remoteApiPort?: number | null;
  hostKeyPolicy?: SshHostKeyPolicy | null;
  transportDiagCode?: string | null;
  transportWarning?: string | null;
}

export interface MeshStatusSnapshot {
  initialized: boolean;
  meshId: string | null;
  meshName: string;
  selfNodeId: string | null;
  selfRole: MeshNodeRole | string;
  privacyMode: MeshPrivacyMode | string;
  relayUrl: string | null;
  onlineCount: number;
  totalCount: number;
  nodes: MeshNodeRecord[];
  selfCapabilities: NodeCapabilityManifest | null;
  inboundPolicy: LocalInboundPolicy;
}

export interface MeshInitResult {
  status: MeshStatusSnapshot;
  recoveryPhrase: string[];
}

export interface MeshCreateEnrollTicketRequest {
  targetRole?: MeshNodeRole | string;
  ttlSecs?: number;
  scopes?: string[];
  relayUrl?: string | null;
}

export interface MeshEnrollTicketResult {
  ticketUri: string;
  sasCode: string;
  expiresAt: string;
  targetRole: MeshNodeRole | string;
}

export interface MeshEnrollDeviceRequest {
  ticketUri: string;
  displayName?: string;
  platform?: string;
  sasCode?: string;
}

export interface MeshRevokeNodeRequest {
  nodeId: string;
  reason?: string;
  cascade?: boolean;
}

export interface SharedBotRecord {
  id: string;
  name: string;
  handle: string;
  description: string;
  hostNodeId: string;
  hostNodeName: string;
  engine: EngineId;
  modelId: string | null;
  effort: string | null;
  scheduleCron: string | null;
  status: 'online' | 'idle' | 'running' | 'paused' | 'offline' | string;
  scopeSummary: string;
  threadId: string | null;
  lastRunAt: string | null;
  lastSummary: string | null;
  isNative?: boolean;
  isSupervisor?: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertSharedBotRequest {
  id?: string | null;
  name: string;
  handle: string;
  description?: string;
  hostNodeId?: string;
  hostNodeName?: string;
  engine: EngineId | string;
  modelId?: string | null;
  effort?: string | null;
  scheduleCron?: string | null;
  status?: string;
  scopeSummary?: string;
  threadId?: string | null;
  lastRunAt?: string | null;
  lastSummary?: string | null;
  isSupervisor?: boolean;
}

/* ── M3 Live Mesh Tunnels, Local-First Sync, Disk Budget GC & Shared BOT Runs ── */
export interface ActiveTunnelRecord {
  tunnelId: string;
  nodeId: string;
  nodeName: string;
  targetHost: string;
  remotePort: number;
  localBindAddr: string;
  localPort: number;
  previewUrl: string;
  label: string;
  status: 'active' | 'closed' | string;
  alpn: string;
  bytesTx: number;
  bytesRx: number;
  createdAt: string;
}

export interface OpenTunnelRequest {
  nodeId: string;
  remoteHost?: string | null;
  remotePort: number;
  localPort?: number | null;
  label?: string | null;
}

export type MeshMailboxMode = 'git_ref' | 'folder' | 'super_node_hub';

export interface MeshSyncNowRequest {
  mailboxMode?: MeshMailboxMode | string | null;
  mailboxPath?: string | null;
  threadId?: string | null;
  dryRun?: boolean | null;
}

export interface ThreadLeaseSummary {
  threadId: string;
  holderNodeId: string;
  holderNodeName: string;
  leaseEpoch: number;
  fencingToken: string;
  isLocalHolder: boolean;
  released: boolean;
  wipCommitOid: string | null;
  updatedAt: string;
}

export interface MeshSyncStatusSnapshot {
  ok: boolean;
  mailboxMode: MeshMailboxMode | string;
  mailboxTarget: string;
  atomicCasLease: boolean;
  pushedEvents: number;
  pulledEvents: number;
  syncedThreads: number;
  activeLeases: ThreadLeaseSummary[];
  lastSyncedAt: string;
  summary: string;
  error: string | null;
}

export interface MeshTakeOverThreadRequest {
  threadId: string;
  mailboxMode?: MeshMailboxMode | string | null;
  mailboxPath?: string | null;
  repoPath?: string | null;
  captureShadowWip?: boolean | null;
}

export interface MeshTakeOverResult {
  ok: boolean;
  threadId: string;
  previousHolderNodeId: string | null;
  holderNodeId: string;
  leaseEpoch: number;
  fencingToken: string;
  wipRef: string | null;
  wipCommitOid: string | null;
  divergedRef: string | null;
  rehydrationPackBytes: number;
  rehydrationEstimatedTokens: number;
  rehydrationWasCompressed: boolean;
  rehydrationPreview: string;
  skippedSecretFiles: string[];
  takenOverAt: string;
  message: string;
}

export interface EphemeralDiskEntry {
  id: string;
  name: string;
  path: string;
  tier: 'primary' | 'pinned' | 'warm' | 'ephemeral' | string;
  protected: boolean;
  sizeBytes: number;
  lastAccessedAt: string;
}

export interface DiskBudgetStatusSnapshot {
  ephemeralRoot: string;
  budgetGb: number;
  budgetBytes: number;
  usedBytes: number;
  usedGb: number;
  usagePercent: number;
  hostFreeGb: number;
  hostFreeFloorGb: number;
  pinnedCount: number;
  warmCount: number;
  entries: EphemeralDiskEntry[];
  needsGc: boolean;
  scannedAt: string;
}

export interface DiskGcResult {
  ok: boolean;
  reclaimedBytes: number;
  reclaimedGb: number;
  evictedPaths: string[];
  preservedPinnedCount: number;
  status: DiskBudgetStatusSnapshot;
  message: string;
}

export interface SharedBotRunResult {
  ok: boolean;
  bot: SharedBotRecord;
  threadId: string;
  executedLocally: boolean;
  summary: string;
  ranAt: string;
  durationMs: number;
}

/* ── M4 In-App Remote Desktop Media (`keel/media/1`) & Triple-Lock Consent Types ── */

export interface DesktopMediaCapsInfo {
  os: string;
  arch: string;
  screenWidth: number;
  screenHeight: number;
  captureBackend: string;
  screenPermissionGranted: boolean;
  hardwareH264Encode: boolean;
  hardwareHevcEncode: boolean;
  supportsInputInjection: boolean;
  supportedCodecs: string[];
  lockWatchdogSupported: boolean;
}

export interface DesktopConsentRequestRecord {
  requestId: string;
  direction?: 'inbound' | 'outbound' | string;
  peerNodeId: string;
  peerDisplayName: string;
  peerShortFingerprint: string;
  peerRole: string;
  peerPlatform: string;
  pathKind: string;
  rttMs: number | null;
  requestedScopes: string[];
  ttlSecs: number;
  allowClipboard: boolean;
  reason: string;
  createdAt: string;
  expiresAt: string;
  remainingSecs: number;
}

export interface DesktopConsentGrantRecord {
  grantId: string;
  direction?: 'inbound' | 'outbound' | string;
  peerNodeId: string;
  peerDisplayName: string;
  peerShortFingerprint: string;
  mode: 'view_only' | 'control' | string;
  grantedScopes: string[];
  mediaStreamActive: boolean;
  allowClipboard: boolean;
  issuedAt: string;
  expiresAt: string;
  remainingSecs: number;
  idleRemainingSecs: number;
}

export interface DesktopViewportSessionRecord {
  sessionId: number;
  grantId: string;
  targetNodeId: string;
  targetDisplayName: string;
  targetOs: string;
  mode: 'view_only' | 'control' | string;
  codec: 'h264' | 'jpeg' | 'telemetry' | string;
  captureBackend: string;
  width: number;
  height: number;
  targetFps: number;
  currentFps: number;
  targetBitrateKbps: number;
  pathKind: string;
  rttMs: number;
  lossPermille: number;
  fecEnabled: boolean;
  fecRecoveredShards: number;
  framesSent: number;
  framesDroppedEarly: number;
  cursorHz: number;
  relayDegraded: boolean;
  startedAt: string;
  expiresAt: string;
}

export interface DesktopAuditEntry {
  id: string;
  timestamp: string;
  action: string;
  peerNodeId: string | null;
  outcome: string;
  detail: string;
}

export interface DesktopMediaStatusSnapshot {
  caps: DesktopMediaCapsInfo;
  guardModeEngaged: boolean;
  physicalInputSuppressedMs: number;
  osScreenLocked: boolean;
  pendingRequests: DesktopConsentRequestRecord[];
  activeGrants: DesktopConsentGrantRecord[];
  activeViewport: DesktopViewportSessionRecord | null;
  lastError?: string | null;
  auditLog: DesktopAuditEntry[];
  updatedAt: string;
}

export interface RequestDesktopConsentRequest {
  nodeId: string;
  requestControl?: boolean;
  ttlSecs?: number;
  allowClipboard?: boolean;
  reason?: string;
}

export interface RespondDesktopConsentRequest {
  requestId: string;
  decision: 'deny' | 'view_only' | 'control';
  ttlSecs?: number;
  allowClipboard?: boolean;
}

export interface StartDesktopStreamRequest {
  nodeId: string;
  grantId?: string | null;
  preferredCodec?: 'auto' | 'h264' | 'jpeg' | 'telemetry' | string;
  maxWidth?: number;
  maxHeight?: number;
  maxFps?: number;
  simulatedLossPermille?: number;
}

export type DesktopInputEventKind =
  | 'pointer_move_abs'
  | 'pointer_move_rel'
  | 'mouse_button'
  | 'wheel'
  | 'key'
  | 'ime_commit_text'
  | 'clipboard_sync'
  | 'release_all_keys';

export interface SendDesktopInputRequest {
  grantId: string;
  sessionId: number;
  inputSeq: number;
  kind: DesktopInputEventKind;
  displayId?: number;
  xNorm?: number;
  yNorm?: number;
  dx?: number;
  dy?: number;
  button?: number;
  pressed?: boolean;
  precisePixels?: boolean;
  usbHidUsage?: number;
  modifiers?: number;
  utf8Text?: string | null;
  mime?: string | null;
  clipboardB64?: string | null;
}

export interface SendDesktopInputResult {
  accepted: boolean;
  suppressedByPhysicalInput: boolean;
  physicalSuppressRemainingMs: number;
  detail: string;
}

export interface EmergencyKillDesktopResult {
  ok: boolean;
  revokedGrants: number;
  stoppedSessions: number;
  releaseAllKeysDispatched: boolean;
  elapsedMs: number;
  reason: string;
}

export interface DesktopFrameEventPayload {
  sessionId: number;
  frameId: number;
  codec: 'h264' | 'jpeg' | 'telemetry' | string;
  isKeyframe: boolean;
  width: number;
  height: number;
  captureTsMs: number;
  spsPpsB64: string | null;
  dataB64: string;
  fecRecoveredShards: number;
  bitrateKbps: number;
  fps: number;
  lossPermille: number;
  fecEnabled: boolean;
  relayDegraded: boolean;
  hostName: string;
  captureBackend: string;
}

export interface DesktopCursorEventPayload {
  sessionId: number;
  displayId: number;
  xNorm: number;
  yNorm: number;
  visible: boolean;
  captureTsUs: number;
}

/* ── Antigravity (`agy acp`) Unification: Slash Commands, Modes, Plan, Daemon & Native Swarm ── */

export type AcpSessionModeId = 'default' | 'accept-edits' | 'auto' | 'plan';

export interface AcpSlashCommand {
  name: string;
  description: string;
  inputHint?: string | null;
}

export interface AcpPlanEntry {
  content: string;
  status: string;
  priority?: string | null;
}

export interface AcpSessionModeState {
  threadId: string;
  sessionId: string | null;
  engine: EngineId | null;
  mode: string;
  appliedLive: boolean;
}

export interface AgyDaemonStatus {
  running: boolean;
  pid: number | null;
  activeSessions: number;
  appDataDir: string;
  geminiDir: string;
  isolated: boolean;
}

export interface AcpLoginResult {
  ok: boolean;
  engine: EngineId;
  authenticated: boolean;
  launched: boolean;
  command: string;
  message: string;
}

export interface NativeSwarmThreadGroup {
  id: string;
  title: string;
  goal?: string | null;
  tasks: string[];
}

export interface NativeSwarmMember {
  name: string;
  role?: string | null;
  model?: string | null;
  state: string;
  summary?: string | null;
  workspace?: string | null;
}

export interface NativeSwarmBoardPost {
  seq: number;
  agent: string;
  text: string;
  time?: string | null;
  kind?: string | null;
}

export interface NativeSwarmScreenshot {
  path: string;
  caption: string;
  agent?: string | null;
  seq?: number | null;
}

export interface NativeSwarmSnapshot {
  active: boolean;
  title?: string | null;
  goalTitle?: string | null;
  goalLine?: string | null;
  threads: NativeSwarmThreadGroup[];
  tasks: Record<string, string>;
  members: NativeSwarmMember[];
  board: NativeSwarmBoardPost[];
  screenshots: NativeSwarmScreenshot[];
}

export interface AcpCommandsUpdatedEvent {
  threadId: string;
  engine: EngineId;
  commands: AcpSlashCommand[];
}

export interface AcpPlanUpdatedEvent {
  threadId: string;
  sessionId?: string | null;
  engine?: EngineId | null;
  entries: AcpPlanEntry[];
}

export interface AcpModeUpdatedEvent {
  threadId: string;
  sessionId: string | null;
  engine: EngineId | null;
  mode: string;
}

export interface AcpToolActivityEvent {
  sessionId: string;
  threadId: string;
  engine: EngineId;
  kind: 'tool_call' | 'tool_result' | string;
  toolCallId?: string | null;
  toolName: string;
  status?: string | null;
  text?: string | null;
  rawInput?: unknown;
  rawOutput?: unknown;
  autoReview?: unknown;
}

/* ── Workspace File Explorer & Confined Write ── */

export interface WorkspaceTreeNode {
  name: string;
  path: string;
  relativePath: string;
  isDirectory: boolean;
  size: number;
  depth: number;
}

export interface WorkspaceTreeResponse {
  rootPath: string;
  nodes: WorkspaceTreeNode[];
  truncated: boolean;
}

/* ── Per-Turn Hidden Git Checkpoints, Scoped Diff, Staging, Branches & Worktree Lifecycle ── */

export interface TurnCheckpointRecord {
  checkpointId: string;
  threadId: string;
  turnId: string;
  refName: string;
  commitOid: string;
  label: string;
  filesChanged: number;
  createdAt: string;
}

export interface CheckpointDiffPreview {
  checkpointId: string;
  summary: string;
  files: DiffFile[];
}

export interface CheckpointRestoreResult {
  ok: boolean;
  checkpointId: string;
  restoredFiles: string[];
  backupCheckpointId: string;
  message: string;
}

export interface DiffHunkMeta {
  index: number;
  header: string;
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  context?: string | null;
  add: number;
  del: number;
  patch: string;
}

export interface ScopedDiffFileMeta {
  path: string;
  oldPath?: string | null;
  status: 'added' | 'modified' | 'deleted' | 'renamed' | 'untracked' | string;
  isUntracked: boolean;
  isBinary: boolean;
  isTruncated?: boolean;
  notice?: string | null;
  hunks: DiffHunkMeta[];
}

export interface ScopedGitDiffResponse extends GitDiffResponse {
  scope: 'all' | 'unstaged' | 'staged' | 'branch' | string;
  baseBranch?: string | null;
  fileMeta: ScopedDiffFileMeta[];
  truncated?: boolean;
  truncationNotice?: string | null;
  omittedFiles?: number;
}

export interface GitCommitResult {
  commitOid: string;
  shortOid: string;
  branch: string;
  summary: string;
  filesChanged: number;
}

export interface GitBranchInfo {
  name: string;
  isCurrent: boolean;
  isRemote: boolean;
  upstream?: string | null;
  headOid: string;
  ahead: number;
  behind: number;
  lastCommitSubject: string;
}

export interface GitPushResult {
  ok: boolean;
  remote: string;
  branch: string;
  output: string;
}

export interface WorktreeRichStatus {
  path: string;
  branch: string;
  head: string;
  isMain: boolean;
  locked: boolean;
  prunable: boolean;
  missing: boolean;
  dirtyCount: number;
  stagedCount: number;
  unstagedCount: number;
  untrackedCount: number;
  ahead: number;
  behind: number;
  upstream?: string | null;
}

export interface WorktreeMergeResult {
  ok: boolean;
  sourceBranch: string;
  targetBranch: string;
  mergeCommitOid?: string | null;
  fastForward: boolean;
  message: string;
}

export interface WorktreePruneResult {
  ok: boolean;
  prunedCount: number;
  prunedEntries: string[];
  output: string;
}

/* ── Persistent Permission Rules, External MCP Servers & Rust-Persisted Extended Settings ── */

export interface PermissionRule {
  id: string;
  scope: 'global' | 'repo' | string;
  repoId?: string | null;
  action: 'allow' | 'deny' | string;
  matchKind: 'command_prefix' | 'tool_name' | 'path_glob' | 'domain' | string;
  pattern: string;
  note: string;
  createdAt: string;
}

export interface UpsertPermissionRuleRequest {
  id?: string | null;
  scope: 'global' | 'repo' | string;
  repoId?: string | null;
  action: 'allow' | 'deny' | string;
  matchKind: 'command_prefix' | 'tool_name' | 'path_glob' | 'domain' | string;
  pattern: string;
  note?: string;
}

export interface ExternalMcpServerRecord {
  id: string;
  name: string;
  transport: 'stdio' | 'http' | string;
  command: string;
  args: string[];
  url: string;
  headers: Record<string, string>;
  env: Record<string, string>;
  enabled: boolean;
  botId?: string | null;
  lastProbeOk?: boolean | null;
  lastProbeTools: string[];
  updatedAt: string;
}

export interface UpsertExternalMcpServerRequest {
  id?: string | null;
  name: string;
  transport: 'stdio' | 'http' | string;
  command?: string;
  args?: string[];
  url?: string;
  headers?: Record<string, string>;
  env?: Record<string, string>;
  enabled?: boolean;
  botId?: string | null;
}

export interface ExternalMcpProbeResult {
  id: string;
  name: string;
  ok: boolean;
  latencyMs: number;
  protocolVersion?: string | null;
  serverName?: string | null;
  serverVersion?: string | null;
  tools: string[];
  error?: string | null;
}

export interface ExternalMcpImportResult {
  imported: ExternalMcpServerRecord[];
  skipped: number;
  sourcesScanned: string[];
  warnings: string[];
}

export interface LegacyExternalMcpServerEntry {
  id: string;
  name: string;
  transport: string;
  commandOrUrl: string;
  args: string;
  enabled: boolean;
}

export interface ExtendedAppSettings {
  enginePermissions: Record<string, string>;
  enginePreferredModel: Record<string, string>;
  enginePreferredEffort: Record<string, string>;
  externalMcpServers: LegacyExternalMcpServerEntry[];
  maxConcurrentSubagents: number;
  defaultIsolation: string;
  proactiveDelegation: string;
  autoReviewAfterDiff: boolean;
  autoVerifyTests: boolean;
  parallelSplitPolicy: string;
  subagentModelPolicy: string;
  autoWakeupSummary: boolean;
  highRiskTwoStepConfirm: boolean;
  injectL1: boolean;
  injectL2: boolean;
  injectL3: boolean;
  botPrivateMemoryPolicy: string;
  crossProjectIsolationGuard: boolean;
  autoRedactSecretsInMemory: boolean;
  privateRelayUrl: string;
  preferLanDirect: boolean;
  clashFakeIpBypass: boolean;
  autoAdvertiseCapabilities: boolean;
  hostFreeFloorGb: number;
  warmCacheTtl: string;
  bareMirrorRetentionDays: number;
  extraShadowWipExcludes: string[];
  remoteControlledGuardMode: boolean;
  requireHumanApprovalForControl: boolean;
  auditRemoteExecLog: boolean;
  compactDensity: boolean;
  cjkImeEnterGuard: boolean;
  defaultWorkspaceDir: string;
  terminalShell: string;
  desktopNotificationsEnabled: boolean;
  keepAwakeWhileRunning: boolean;
  showMascotPet?: boolean;
  defaultBaseBranch: string;
  worktreeRootStrategy: string;
  dirtyWorktreeProtection: boolean;
  shadowWipRefNamespace: string;
  autoPruneStaleWorktrees: boolean;
  staleWorktreeDays: number;
}

/* ── Rules, Skills & Lifecycle Hooks Studio ── */

export interface RuleOrSkillEntry {
  id: string;
  name: string;
  kind: 'rule' | 'skill' | string;
  scope: 'workspace' | 'global' | string;
  path: string;
  relativePath: string;
  exists: boolean;
  description?: string | null;
  sizeBytes: number;
  modifiedAt?: string | null;
  sourceLabel: string;
}

export interface RulesAndSkillsInventory {
  repoPath: string | null;
  rules: RuleOrSkillEntry[];
  skills: RuleOrSkillEntry[];
}

export interface RuleOrSkillDocument {
  path: string;
  name: string;
  kind: 'rule' | 'skill' | string;
  scope: 'workspace' | 'global' | string;
  exists: boolean;
  content: string;
  sizeBytes: number;
  modifiedAt?: string | null;
}

export interface LifecycleHookRecord {
  id: string;
  event: 'PreToolUse' | 'PostToolUse' | 'OnTurnComplete' | string;
  name: string;
  matcher: string;
  command: string;
  enabled: boolean;
  repoId?: string | null;
  timeoutMs: number;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertLifecycleHookRequest {
  id?: string | null;
  event: 'PreToolUse' | 'PostToolUse' | 'OnTurnComplete' | string;
  name?: string;
  matcher?: string;
  command: string;
  enabled?: boolean;
  repoId?: string | null;
  timeoutMs?: number | null;
}

/* ── Global FTS5 Search, Thread Flags & Conversation Export ── */

export interface RebuildSearchIndexResult {
  threadsIndexed: number;
  messagesIndexed: number;
  durationMs: number;
}

export interface MessageSearchHit {
  threadId: string;
  slug: string;
  repo: string;
  role: string;
  msgIndex: number;
  snippet: string;
  score: number;
}

export interface ThreadFlagsRecord {
  threadId: string;
  pinned: boolean;
  archived: boolean;
  updatedAt: string;
}

export interface ExportedThreadDocument {
  threadId: string;
  slug: string;
  repo: string;
  format: 'markdown' | 'json' | string;
  filename: string;
  mimeType: string;
  content: string;
  messageCount: number;
  exportedAt: string;
}

/* ── Desktop Bot Scheduler & Native OS Notifications / Keep-Awake / Dock Badge ── */

export interface BotRunRecord {
  id: string;
  botId: string;
  botName: string;
  triggerKind: 'manual' | 'cron' | string;
  engine: string;
  hostNodeId: string;
  status: 'running' | 'ok' | 'error' | string;
  prompt: string;
  outputSummary: string;
  threadId: string | null;
  startedAt: string;
  finishedAt: string | null;
  durationMs: number | null;
}

export interface BotSchedulerStatus {
  running: boolean;
  pollIntervalSecs: number;
  scheduledBotCount: number;
  activeRunCount: number;
  activeBotIds: string[];
  totalTicks: number;
  totalRunsTriggered: number;
  startedAt: string | null;
  lastTickAt: string | null;
  lastFiredMinute: Record<string, string>;
}

export interface DesktopNotificationResult {
  sent: boolean;
  skippedFocused: boolean;
  backend: string;
  detail?: string | null;
}

export interface DesktopNotifyStatus {
  platform: string;
  notificationsSupported: boolean;
  notificationBackend: string;
  notificationsSent: number;
  lastNotificationAt: string | null;
  dockBadgeCount: number;
  mainWindowFocused: boolean | null;
  keepAwakeSupported: boolean;
  keepAwakeEnabled: boolean;
  keepAwakeActive: boolean;
  keepAwakeBackend: string;
  keepAwakePid: number | null;
  keepAwakeStartedAt: string | null;
}

/* ── Track M: Perf Store, Paginated Thread Streams & Async Engine Probe ── */

export interface ThreadStreamPage {
  threadId: string;
  items: StreamItem[];
  totalCount: number;
  hasMore: boolean;
  oldestSeq: number | null;
}

export interface ThreadMessageCount {
  threadId: string;
  messageCount: number;
  lastSeq: number;
  backfilled: boolean;
  slug?: string | null;
  repo?: string | null;
  updatedAt?: string | null;
}

export interface PerfDiagnostics {
  dbPath: string;
  dbSizeBytes: number;
  walSizeBytes: number;
  journalMode: string;
  totalThreads: number;
  backfilledThreads: number;
  totalMessages: number;
  activeAcpSessions: number;
  activePtys: number;
  pageCount: number;
  pageSize: number;
  freelistCount: number;
  collectedAt: string;
}

export interface EnginesProbedEvent {
  engines: EngineInfo[];
  probedAt: string;
  durationMs: number;
  fromCache: boolean;
}

/* ── Track L: Resilience, Fault Classification, Auth Health & Cross-Engine Handoff ── */

export type AcpTurnErrorKind =
  | { type: 'rate_limit'; retryAfterSec?: number | null }
  | { type: 'auth_expired'; providerHint: string }
  | { type: 'context_overflow'; approxTokens?: number | null }
  | { type: 'process_crashed'; exitCode?: number | null; stderrTail: string }
  | { type: 'idle_timeout'; idleSecs: number }
  | { type: 'network'; detail: string }
  | { type: 'cancelled' }
  | { type: 'unknown'; detail: string };

export interface AcpTurnError {
  kind: AcpTurnErrorKind;
  title: string;
  message: string;
  retryable: boolean;
  partialSaved: boolean;
  suggestedAction: string;
  rawStderrTail?: string | null;
}

export interface AcpTurnErrorEvent {
  threadId: string;
  sessionId?: string | null;
  engine?: EngineId | null;
  error: AcpTurnError;
}

export type EngineAuthStatus = 'authenticated' | 'unauthenticated' | 'unknown';

export interface EngineCapabilityFlags {
  supportsResume: boolean;
  supportsFork: boolean;
  supportsSetMode: boolean;
  supportsSlashCommands: boolean;
  supportsPlan: boolean;
  supportsImage: boolean;
}

export interface EngineHealthProbeResult {
  engineId: EngineId;
  installed: boolean;
  binaryPath?: string | null;
  version?: string | null;
  authStatus: EngineAuthStatus;
  ready: boolean;
  accountHint?: string | null;
  quotaHint?: string | null;
  capabilities: EngineCapabilityFlags;
  detail: string;
  loginCommandHint?: string | null;
}

export interface EngineLoginCommandSpec {
  engineId: EngineId;
  displayName: string;
  command: string;
  args: string[];
  envHints: string[];
  installCommand: string;
  instructions: string;
}

export interface EngineHandoffSummary {
  threadId: string;
  fromEngine: EngineId;
  toEngine: EngineId;
  turnCount: number;
  touchedFiles: string[];
  summaryMarkdown: string;
  promptPrefix: string;
  byteLen: number;
}

/* ── Track N: OS Sandbox, Command Risk Classifier, Secret Redactor & Tool Audit Log ── */

export type SandboxBackend = 'seatbelt' | 'bubblewrap' | 'unsupported';

export interface SandboxCapabilityStatus {
  platform: string;
  backend: SandboxBackend | string;
  supported: boolean;
  binaryPath: string | null;
  detail: string;
}

export interface SandboxPolicy {
  repoId: string;
  enabled: boolean;
  allowNetwork: boolean;
  extraWritableDirs: string[];
  hardBlockDestructiveInFullAccess: boolean;
  updatedAt: string;
}

export interface UpsertSandboxPolicyRequest {
  repoId: string;
  enabled: boolean;
  allowNetwork: boolean;
  extraWritableDirs: string[];
  hardBlockDestructiveInFullAccess: boolean;
}

export type CommandRiskLevel =
  | 'read_only'
  | 'workspace_write'
  | 'network_or_install'
  | 'destructive_or_privilege';

export interface CommandRiskAssessment {
  level: CommandRiskLevel;
  score: number;
  reasons: string[];
  segments: string[];
  requiresHardConfirmation: boolean;
  summary: string;
}

export interface RedactionResult {
  redactedText: string;
  findingsCount: number;
  categories: string[];
}

export interface ToolAuditEntry {
  id: string;
  threadId: string;
  repoId: string;
  engine: string;
  toolName: string;
  riskLevel: CommandRiskLevel | string;
  decision: string;
  decisionSource: string;
  redactedSummary: string;
  sandboxed: boolean;
  createdAt: string;
}

/* ── Track R: Forge PR/CI/Issues, Turn-Scoped Diff & Independent AI Self-Review ── */

export type ForgeKind = 'github' | 'gitlab' | 'gitea' | 'unknown';

export interface ForgeRepoInfo {
  kind: ForgeKind;
  host: string;
  owner: string;
  repo: string;
  remoteUrl: string;
  cliAvailable: boolean;
  cliName?: string | null;
  authConfigured: boolean;
  detail?: string | null;
  currentBranch?: string | null;
}

export interface ForgeCiCheck {
  id: string;
  name: string;
  status: string;
  conclusion?: string | null;
  detailsUrl?: string | null;
  startedAt?: string | null;
}

export interface ForgeReviewComment {
  id: string;
  author: string;
  path: string;
  line?: number | null;
  body: string;
  url?: string | null;
  createdAt?: string | null;
  resolved?: boolean;
}

export interface ForgePrStatus {
  number: number;
  title: string;
  body?: string | null;
  url: string;
  state: string;
  isDraft: boolean;
  headBranch: string;
  baseBranch: string;
  mergeable?: string | null;
  checks: ForgeCiCheck[];
  reviewComments: ForgeReviewComment[];
  updatedAt?: string | null;
}

export interface ForgeIssueItem {
  number: number;
  title: string;
  body?: string | null;
  url: string;
  state: string;
  labels: string[];
  author?: string | null;
  updatedAt?: string | null;
}

export type AiReviewSeverity = 'P0' | 'P1' | 'P2';

export interface AiReviewFinding {
  id: string;
  reportId: string;
  threadId: string;
  file: string;
  line?: number | null;
  severity: AiReviewSeverity;
  title: string;
  summary: string;
  suggestion?: string | null;
  codeSnippet?: string | null;
  dismissed: boolean;
  createdAt: string;
}

export interface AiSelfReviewReport {
  id: string;
  threadId: string;
  scope: string;
  engine: string;
  summary: string;
  reviewedFiles: number;
  reviewedFilePaths?: string[];
  findings: AiReviewFinding[];
  createdAt: string;
}

export interface AiSelfReviewRequest {
  threadId: string;
  repoPath: string;
  scope?: string | null;
  checkpointRef?: string | null;
  engine?: EngineId | null;
  baseBranch?: string | null;
}

/* ── Track Q: Plan/Artifact Annotations, Revision History & Structured Q&A ── */

export type AnnotationTargetType = 'plan' | 'artifact' | 'diff';

export interface DocumentAnnotation {
  id: string;
  threadId: string;
  targetType: AnnotationTargetType | string;
  targetId: string;
  blockId: string;
  quote: string;
  note: string;
  resolved: boolean;
  createdAt: string;
}

export interface AddDocumentAnnotationRequest {
  threadId: string;
  targetType: AnnotationTargetType | string;
  targetId: string;
  blockId: string;
  quote?: string;
  note: string;
}

export interface ArtifactRevision {
  id: string;
  threadId: string;
  artifactId: string;
  version: number;
  title: string;
  content: string;
  diffFromPrev?: string | null;
  createdAt: string;
}

export interface StructuredQuestionOption {
  id?: string;
  label: string;
  description?: string | null;
  recommended?: boolean;
}

export interface StructuredQuestionItem {
  id: string;
  question: string;
  description?: string | null;
  multiSelect?: boolean;
  allowFreeText?: boolean;
  required?: boolean;
  options: StructuredQuestionOption[];
}

export interface StructuredQuestionAnswer {
  questionId: string;
  selectedOptions: string[];
  freeText?: string | null;
}

export interface StructuredQuestionSet {
  id: string;
  threadId: string;
  title: string;
  contextMarkdown?: string | null;
  questions: StructuredQuestionItem[];
  answers?: StructuredQuestionAnswer[] | null;
  status: 'pending' | 'answered' | 'cancelled' | string;
  createdAt: string;
  answeredAt?: string | null;
  /** True when submitted answers were handed directly to an active in-turn MCP waiter. */
  deliveredInTurn?: boolean;
  /** Optional linked Bot Todo ID when mounted non-blockingly in the right-stage Todo panel. */
  todoId?: string | null;
  /** Presentation surface: `'chat_dock'` (blocking composer dock) or `'todo_sidebar'` (non-blocking right panel). */
  surface?: 'chat_dock' | 'todo_sidebar' | string;
}

export interface CreateStructuredQuestionsRequest {
  threadId: string;
  title: string;
  contextMarkdown?: string | null;
  questions: StructuredQuestionItem[];
}

/* ── Wave 3: Menu Bar Tray & Click-to-Thread Notifications ── */

export interface TrayThreadSummary {
  threadId: string;
  title: string;
  repo: string;
  status: 'running' | 'approval' | 'done' | 'error' | string;
}

export interface TraySummaryStatus {
  available: boolean;
  runningCount: number;
  pendingApprovalCount: number;
  lastNotifiedThreadId?: string | null;
}

export interface TrayFocusThreadPayload {
  threadId: string;
}

/* ── Wave 3: Live Workspace File Watcher & Lifecycle Hooks Runner ── */

export interface WorkspaceFilesChangedEvent {
  repoPath: string;
  changedPaths: string[];
  gitChanged: boolean;
  detectedAt: string;
}

export interface WatchedRepoInfo {
  repoPath: string;
  startedAt: string;
  scannedFiles: number;
  truncated: boolean;
  eventsEmitted: number;
  lastEventAt?: string | null;
}

export interface WorkspaceWatchStatus {
  active: boolean;
  watchedPaths: string[];
  pollIntervalMs: number;
  debounceMs: number;
  maxWatchedFiles: number;
  totalEventsEmitted: number;
  repos: WatchedRepoInfo[];
}

export interface HookRunRecord {
  id: string;
  hookId: string;
  hookName: string;
  event: string;
  threadId: string;
  toolName?: string | null;
  exitCode?: number | null;
  blocked: boolean;
  blockReason?: string | null;
  stdoutTail: string;
  stderrTail: string;
  durationMs: number;
  createdAt: string;
}

/* ── Wave 3: Workspace Full-Text Code Search & File Symbol Outline ── */

export interface CodeSearchRequest {
  rootPath: string;
  query: string;
  caseSensitive?: boolean;
  useRegex?: boolean;
  fileGlob?: string;
  maxResults?: number;
}

export interface CodeSearchMatch {
  line: number;
  column: number;
  lineText: string;
  matchStart: number;
  matchEnd: number;
}

export interface CodeSearchFileGroup {
  path: string;
  relativePath: string;
  matchCount: number;
  matches: CodeSearchMatch[];
}

export interface CodeSearchResponse {
  rootPath: string;
  query: string;
  engine: 'ripgrep' | 'builtin';
  totalMatches: number;
  truncated: boolean;
  durationMs: number;
  files: CodeSearchFileGroup[];
}

export type CodeSymbolKind =
  | 'function'
  | 'class'
  | 'struct'
  | 'enum'
  | 'trait'
  | 'interface'
  | 'type'
  | 'const'
  | 'heading';

export interface CodeSymbolItem {
  name: string;
  kind: CodeSymbolKind;
  line: number;
  detail: string;
}

/* ── System Permissions, Proxy Preflight & Onboarding ── */

export interface DetectedSystemProxy {
  enabled: boolean;
  httpProxy?: string | null;
  httpsProxy?: string | null;
  socksProxy?: string | null;
  noProxy: string[];
  source: 'env' | 'system' | 'shell' | 'none' | string;
}

export type SystemPermissionStatus = 'granted' | 'not_granted' | 'unknown' | 'not_applicable';

export interface SystemPermissionItem {
  id: string;
  title: string;
  description: string;
  status: SystemPermissionStatus | string;
  level: 'recommended' | 'optional' | string;
  requiresRestart: boolean;
  canOpenSettings: boolean;
  canTestAction: boolean;
  detail?: string | null;
}

export interface SystemSetupSnapshot {
  platform: 'macos' | 'windows' | 'linux' | string;
  proxy: DetectedSystemProxy;
  permissions: SystemPermissionItem[];
  needsAttentionCount: number;
  checkedAt: string;
}

/* ── Native Pixel Mascot Bot 「Keel (@keel)」 ── */

export type MascotActionKind =
  | 'update_extended_settings'
  | 'update_permission_mode'
  | 'add_permission_rule'
  | 'create_bot'
  | 'save_memory'
  | 'set_default_engine_effort'
  | string;

export interface MascotRepoStat {
  name: string;
  turns: number;
  sharePct: number;
}

export interface MascotModelStat {
  engine: string;
  model: string;
  effort: string;
  turns: number;
  avgDurationMs: number;
  avgTtftMs: number;
}

export interface MascotFrictionTool {
  toolName: string;
  count: number;
  deniedCount: number;
}

export interface UserHabitProfile {
  totalThreads: number;
  totalTurns: number;
  activeDays7d: number;
  topRepos: MascotRepoStat[];
  topModels: MascotModelStat[];
  avgDurationMs: number;
  avgTtftMs: number;
  longContextThreadCount: number;
  extraEffortSharePct: number;
  permissionFrictionTools: MascotFrictionTool[];
  botCount: number;
  memoryCount: number;
  headlineInsight: string;
  mood: 'calm' | 'tip' | 'busy' | 'alert' | string;
  defaultEngine: string;
  permissionMode: string;
  proactiveDelegation: string;
}

export interface MascotSuggestion {
  id: string;
  category: string;
  title: string;
  summary: string;
  impactTag: string;
  actionKind: MascotActionKind;
  actionPayload: Record<string, unknown>;
  source: 'local' | 'ai' | string;
  appliedHistoryId?: string | null;
}

export interface MascotAiInsight {
  summary: string;
  engine: string;
  model?: string | null;
  generatedAt: string;
  turnCountAtGen: number;
  stale: boolean;
  fromCache: boolean;
  fallbackReason?: string | null;
}

export interface MascotAdaptationRecord {
  id: string;
  suggestionId?: string | null;
  title: string;
  actionKind: MascotActionKind;
  appliedPayload: Record<string, unknown>;
  summary: string;
  createdAt: string;
  undone: boolean;
  undoneAt?: string | null;
}

export type MascotBotPresetId =
  | 'repo_patrol'
  | 'release_guard'
  | 'pr_reviewer'
  | 'habit_digest';

export interface MascotBotPreset {
  id: MascotBotPresetId | string;
  name: string;
  handle: string;
  summary: string;
  scheduleCron?: string | null;
  defaultRepo?: string | null;
}

export interface MascotDashboard {
  nativeBot: SharedBotRecord;
  petVisible: boolean;
  profile: UserHabitProfile;
  aiInsight?: MascotAiInsight | null;
  suggestions: MascotSuggestion[];
  recentHistory: MascotAdaptationRecord[];
  botPresets: MascotBotPreset[];
  computedInMs: number;
}

export interface MascotApplyRequest {
  suggestionId: string;
  title: string;
  actionKind: MascotActionKind;
  actionPayload: Record<string, unknown>;
}

export interface MascotApplyResult {
  record: MascotAdaptationRecord;
  dashboard: MascotDashboard;
}

export interface MascotUndoResult {
  undoneId: string;
  dashboard: MascotDashboard;
}

export interface MascotQuickBotRequest {
  presetId: MascotBotPresetId | string;
  repoName?: string | null;
  customName?: string | null;
}

export interface MascotQuickBotResult {
  bot: SharedBotRecord;
  historyRecord: MascotAdaptationRecord;
  dashboard: MascotDashboard;
}

/* ── Dynamic Context-Aware Chat Starter Prompts ── */

export type StarterPromptAction =
  | 'send_prompt'
  | 'fill_composer'
  | 'open_thread'
  | 'open_bot_chat'
  | 'open_repo_modal'
  | 'open_settings_providers'
  | 'open_bots'
  | string;

export interface GetStarterPromptsRequest {
  repoId: string;
  repoPath?: string | null;
  botId?: string | null;
  seed?: number;
  excludeIds?: string[];
  limit?: number;
  readyEngineCount?: number;
}

export interface StarterPromptItem {
  id: string;
  tag: string;
  title: string;
  meta?: string | null;
  action: StarterPromptAction;
  prompt?: string | null;
  targetRepoId?: string | null;
  targetThreadId?: string | null;
  targetBotId?: string | null;
  category: string;
  score: number;
}

export interface StarterPromptsResponse {
  contextHint?: string | null;
  items: StarterPromptItem[];
  totalCandidates: number;
  generatedAt: string;
}

/* ── Keel Account, Google OAuth & Zero-Knowledge Mesh Vault ── */

export interface AccountServerProviders {
  publicUrl: string;
  googleEnabled: boolean;
  emailAuthEnabled: boolean;
  devLoginEnabled: boolean;
  version: string;
}

export interface AccountUser {
  id: string;
  email: string;
  emailVerified: boolean;
  displayName: string;
  avatarUrl?: string | null;
  hasPassword: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface AccountLinkedProvider {
  provider: string;
  providerEmail?: string | null;
  providerName?: string | null;
  providerAvatar?: string | null;
  linkedAt: string;
}

export interface AccountSession {
  id: string;
  clientType: string;
  deviceName?: string | null;
  deviceOs?: string | null;
  meshNodeId?: string | null;
  createdAt: string;
  lastSeenAt: string;
  expiresAt: string;
  isCurrent: boolean;
}

export interface AccountMeshDevice {
  id: string;
  meshId: string;
  nodeId: string;
  deviceName: string;
  role: string;
  os?: string | null;
  arch?: string | null;
  relayUrl?: string | null;
  capabilities: string[];
  lastSeenAt: string;
  createdAt: string;
}

export interface AccountRecoveryVaultMeta {
  meshId: string;
  meshFingerprint: string;
  meshName: string;
  vaultVersion: number;
  kdfAlg: string;
  kdfIterations: number;
  cipherAlg: string;
  updatedAt: string;
}

export interface AccountOAuthStartResult {
  authUrl: string;
  callbackPort: number;
  pending: boolean;
}

export interface AccountStateSnapshot {
  serverUrl: string;
  serverReachable: boolean;
  authenticated: boolean;
  offlineCached: boolean;
  oauthPending: boolean;
  oauthAuthUrl?: string | null;
  serverProviders?: AccountServerProviders | null;
  user?: AccountUser | null;
  currentSessionId?: string | null;
  linkedProviders: AccountLinkedProvider[];
  sessions: AccountSession[];
  meshDevices: AccountMeshDevice[];
  recoveryVaultMeta?: AccountRecoveryVaultMeta | null;
  lastSyncedAt?: string | null;
  lastError?: string | null;
}

/* ── Authoritative Thread Message Queue & Mid-Turn Steering ── */

export type SteeringCapability =
  | 'concurrent_prompt'
  | 'extension_steer'
  | 'slash_steer_command'
  | 'queue_only';

export type QueuedMessageSource = 'user' | 'agent_wake' | 'automation' | 'remote';
export type QueuedDeliveryMode = 'queue' | 'steer';
export type QueuedMessageState = 'waiting' | 'dispatched' | 'returned' | 'withdrawn';
export type QueuePauseReason = 'stopped' | 'failed' | 'cleared' | 'restarted';
export type BatchBlockReason =
  | 'changed'
  | 'working'
  | 'stopping'
  | 'prompt'
  | 'editing'
  | 'held'
  | 'command'
  | 'separate'
  | 'settings'
  | 'limits';

export type PromptDeliveryPreference =
  | 'auto'
  | 'queue_if_active'
  | 'steer_now'
  | 'interrupt_and_send';

export type QueuedSendNowMode = 'auto' | 'steer' | 'interrupt' | 'send' | 'retry';
export type EditLeaseAction = 'acquire' | 'renew' | 'release';

export interface QueuedMessageCard {
  id: string;
  threadId: string;
  position: number;
  source: QueuedMessageSource;
  deliveryMode: QueuedDeliveryMode;
  state: QueuedMessageState;
  holdReason?: string | null;
  returnedReason?: string | null;
  engine: EngineId;
  customAgentId?: string | null;
  mention?: string | null;
  cwd?: string | null;
  agentHandle?: string | null;
  modelOverride?: string | null;
  effortOverride?: string | null;
  skipOrchestrationHint?: boolean;
  text: string;
  attachments: PromptAttachment[];
  bodyFingerprint: string;
  steerIntoTurnId?: string | null;
  queuedSeq: number;
  createdAt: string;
  updatedAt: string;
  editingBy?: string | null;
  editLeaseExpiresAtMs?: number | null;
}

export interface ThreadQueuePause {
  reason: QueuePauseReason;
  pauseSeq: number;
  updatedAt: string;
}

export interface ThreadQueueSnapshot {
  threadId: string;
  cards: QueuedMessageCard[];
  queuePause?: ThreadQueuePause | null;
  nextEligibleId?: string | null;
  blockedByInteraction: boolean;
  editingBlockedFromId?: string | null;
  batchRevision: number;
  batchBlock?: BatchBlockReason | null;
  steeringCapability: SteeringCapability;
  isBusy: boolean;
  activeTurnId?: string | null;
  activeModel?: string | null;
  activeEffort?: string | null;
}

export interface EnqueueThreadPromptRequest {
  threadId: string;
  engine: EngineId;
  text: string;
  clientOperationId?: string | null;
  source?: QueuedMessageSource;
  delivery?: PromptDeliveryPreference;
  mention?: string | null;
  cwd?: string | null;
  agentHandle?: string | null;
  customAgentId?: string | null;
  attachments?: PromptAttachment[];
  modelOverride?: string | null;
  effortOverride?: string | null;
  skipOrchestrationHint?: boolean;
  steerIntoTurnId?: string | null;
}

export interface EnqueueThreadPromptResponse {
  status: 'dispatched' | 'queued' | 'steered' | string;
  card?: QueuedMessageCard | null;
  turnId?: string | null;
  userItem?: StreamItem | null;
  snapshot: ThreadQueueSnapshot;
}

export interface UpdateQueuedMessageRequest {
  threadId: string;
  messageId: string;
  expectedFingerprint: string;
  text: string;
  attachments: PromptAttachment[];
  editorId?: string | null;
}

export interface UpdateQueuedMessageResponse {
  updated: boolean;
  conflictReason?: string | null;
  card?: QueuedMessageCard | null;
  snapshot: ThreadQueueSnapshot;
}

export interface ManageQueuedEditLeaseRequest {
  threadId: string;
  messageId: string;
  editorId: string;
  action: EditLeaseAction;
  expectedFingerprint?: string | null;
  ttlMs?: number | null;
}

export interface EditLeaseResult {
  ok: boolean;
  reason?: string | null;
  expiresAtMs?: number | null;
  snapshot: ThreadQueueSnapshot;
}

export interface MoveQueuedMessageRequest {
  threadId: string;
  messageId: string;
  beforeId?: string | null;
  afterId?: string | null;
}

export interface SendAllQueuedRequest {
  threadId: string;
  expectedRevision: number;
  messageIds: string[];
}

export interface SendAllQueuedResponse {
  ok: boolean;
  blockReason?: BatchBlockReason | null;
  dispatchedCardId?: string | null;
  splitCardIds: string[];
  snapshot: ThreadQueueSnapshot;
}

export type SteerStatusPhase =
  | 'waiting_read'
  | 'read'
  | 'answered'
  | 'not_answered_before_stop';

export interface AcpSteerStatusEvent {
  threadId: string;
  sessionId: string;
  messageId: string;
  phase: SteerStatusPhase;
  textPreview?: string | null;
}

export interface AcpTurnStartedEvent {
  threadId: string;
  turnId: string;
  cardId?: string | null;
  engine: EngineId;
  customAgentId?: string | null;
  source: QueuedMessageSource;
  userItem?: StreamItem | null;
  isSteer: boolean;
}

export interface AcpTurnFinishedEvent {
  threadId: string;
  turnId: string;
  cardId?: string | null;
  engine: EngineId;
  sessionId?: string | null;
  acpSessionId?: string | null;
  assistantItem?: StreamItem | null;
  cancelled: boolean;
  error?: string | null;
  isSteer: boolean;
}

/* ── Bot TodoList & Activity Timeline (v1.2) ── */

export type BotTodoStatus = 'todo' | 'in_progress' | 'waiting' | 'done' | 'cancelled';
export type BotTodoPriority = 'P0' | 'P1' | 'P2' | 'P3';
export type BotTodoActorKind = 'bot' | 'user' | 'system';
export type BotTodoActivityKind =
  | 'created'
  | 'status_changed'
  | 'delegated'
  | 'subtask_settled'
  | 'question_asked'
  | 'question_answered'
  | 'comment'
  | 'reassigned';

export interface LinkedSubtaskBrief {
  childThreadId: string;
  slug: string;
  role: string;
  status: string;
  engine?: EngineId | null;
}

export interface BotTodoActivity {
  id: string;
  todoId: string;
  actorKind: BotTodoActorKind;
  actorId?: string | null;
  actorName: string;
  actorHandle?: string | null;
  kind: BotTodoActivityKind;
  fromStatus?: BotTodoStatus | string | null;
  toStatus?: BotTodoStatus | string | null;
  body: string;
  threadId?: string | null;
  childThreadId?: string | null;
  questionSetId?: string | null;
  meta?: Record<string, unknown>;
  createdAt: string;
}

export interface BotTodoRecord {
  id: string;
  seq: number;
  botId: string;
  botHandle: string;
  botName: string;
  threadId: string;
  threadTitle?: string | null;
  repoId?: string | null;
  childThreadId?: string | null;
  linkedSubtasks?: LinkedSubtaskBrief[];
  questionSetId?: string | null;
  hasPendingDecision?: boolean;
  title: string;
  acceptanceCriteria: string;
  status: BotTodoStatus;
  priority?: BotTodoPriority | null;
  resolutionSummary?: string | null;
  createdBy: BotTodoActorKind;
  createdAt: string;
  updatedAt: string;
  closedAt?: string | null;
  activityCount?: number;
}

export interface BotTodoDetail {
  todo: BotTodoRecord;
  activities: BotTodoActivity[];
  activeQuestionSet?: StructuredQuestionSet | null;
}

export interface AddBotTodoCommentResponse {
  detail: BotTodoDetail;
  enqueuedMessageId?: string | null;
}

export interface DeleteBotTodoResponse {
  deletedId: string;
  seq: number;
}

export interface BotTodoUpdatedEvent {
  todo: BotTodoRecord;
  latestActivity?: BotTodoActivity | null;
}

export interface BotTodoDeletedEvent {
  todoId: string;
  seq: number;
  botId: string;
}

/* ── Active-Turn Live Progress Snapshot (Mid-Run Subthread Continuity) ── */

export interface AcpLiveTurnToolEvent {
  kind: 'tool_call' | 'tool_result' | 'status' | string;
  toolName?: string | null;
  text: string;
  time: string;
}

export interface AcpLiveTurnSnapshot {
  threadId: string;
  sessionId: string;
  engine: EngineId;
  author?: string | null;
  startedAtMs: number;
  ttftMs?: number | null;
  phase: 'thinking' | 'tool' | 'streaming' | 'cancelling' | string;
  text: string;
  thought: string;
  focusText?: string | null;
  activeToolName?: string | null;
  totalToolCalls: number;
  recentToolEvents: AcpLiveTurnToolEvent[];
  planEntries: AcpPlanEntry[];
}

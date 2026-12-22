import { invoke as tauriInvoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import {
  createSeedBootstrapState,
  INITIAL_ENGINES,
  INITIAL_MCP_HUB,
} from '../data/seed';
import { ENGINE_META } from '../components/VendorLogo';
import { APP_BUILD_VERSION } from './appVersion';
import { buildBrowserPreviewShellDoc } from './artifactPreview';
import {
  hasVisibleAssistantContent,
  sanitizeAssistantDisplayText,
} from './assistantSanitize';
import { summarizeNotificationText } from './notificationPreview';
import type {
  ApprovedOriginEntry,
  ExtApproveOriginRequest,
  ExtBundlePayload,
  ExtGrantsUpdatedEvent,
  ExtHostCallRequest,
  ExtHostCallResponse,
  ExtNavigateEvent,
  ExtOriginApprovalNeededEvent,
  ExtReadBundleRequest,
  ExtRegistryUpdatedEvent,
  ExtReloadResult,
  ExtReloadedEvent,
  ExtRemoveRequest,
  ExtRemoveResult,
  ExtRemovedEvent,
  ExtSettingsChangedEvent,
  ExtToggleRequest,
  ExtensionDescriptor,
  ExtensionGrantRecord,
  PendingOriginPrompt,
} from '../types/extensions';
import type {
  AcpConfigOption,
  AcpEngineConfigState,
  AcpPermissionRequestEvent,
  AcpPromptRequest,
  AcpPromptResponse,
  AcpSessionClosedEvent,
  AcpSessionInfo,
  AcpSessionUpdateEvent,
  AcpSteerStatusEvent,
  AcpTestRequest,
  AcpTestResult,
  AcpTurnFinishedEvent,
  AcpTurnStartedEvent,
  ActiveTunnelRecord,
  AddBotTodoCommentResponse,
  AgentMemoryItem,
  AppSettings,
  BatchBlockReason,
  BootstrapState,
  BotDiskProfile,
  BotTodoDeletedEvent,
  BotTodoDetail,
  BotTodoRecord,
  BotTodoStatus,
  BotTodoUpdatedEvent,
  MarkBotTodoDeliverableReadResponse,
  CreateGlobalAgentRequest,
  CreatePrRequest,
  CreatePrResponse,
  CreateThreadRequest,
  DelegateTaskRequest,
  DeleteBotTodoResponse,
  DesktopAuditEntry,
  DesktopConsentGrantRecord,
  DesktopConsentRequestRecord,
  DesktopCursorEventPayload,
  DesktopFrameEventPayload,
  DesktopMediaCapsInfo,
  DesktopMediaStatusSnapshot,
  DesktopViewportSessionRecord,
  DeviceScope,
  DiagnosticLogEntry,
  DiskBudgetStatusSnapshot,
  DiskGcResult,
  DispatchSwarmWorkerRequest,
  EditLeaseResult,
  EmergencyKillDesktopResult,
  EngineId,
  EngineInfo,
  EnqueueThreadPromptRequest,
  EnqueueThreadPromptResponse,
  EphemeralDiskEntry,
  GitDiffResponse,
  GlobalAgent,
  HandoffThreadRequest,
  InitLocalProjectRequest,
  InlineNote,
  KeelExtension,
  LivingArtifact,
  LocalFilePreviewResponse,
  LocalInboundPolicy,
  ManageQueuedEditLeaseRequest,
  McpHubInfo,
  MemoryQueryRequest,
  MemoryUpsertRequest,
  MeshConfigureNodeTransportRequest,
  MeshCreateEnrollTicketRequest,
  MeshEnrollDeviceRequest,
  MeshEnrollServerViaSshRequest,
  MeshEnrollServerViaSshResult,
  MeshEnrollTicketResult,
  MeshInitResult,
  MeshMailboxMode,
  MeshNodeRecord,
  MeshPrebindServerSshRequest,
  MeshProbeNodeTransportResult,
  MeshRevokeNodeRequest,
  MeshStatusSnapshot,
  MeshSyncNowRequest,
  MeshSyncStatusSnapshot,
  MeshTakeOverResult,
  MeshTakeOverThreadRequest,
  MoveQueuedMessageRequest,
  NodeCapabilityManifest,
  OpenTunnelRequest,
  OrchestrationChildUpdateEvent,
  OrchestrationHandoffCreatedEvent,
  OrchestrationQuiescenceEvent,
  P2pStatusInfo,
  PairedDevice,
  PairingTicketInfo,
  PendingDelegationQuestion,
  PendingUpdateRecord,
  ProjectRun,
  PromptAttachment,
  PtyExitEvent,
  PtyInfo,
  PtyOutputEvent,
  PtySpawnRequest,
  PushWebhookTestResult,
  QueuedMessageCard,
  QueuedSendNowMode,
  RemoteHostStatus,
  ReplyDelegatedQuestionRequest,
  RepoWorkspace,
  RequestDesktopConsentRequest,
  RespondDesktopConsentRequest,
  RuntimeDiagnostics,
  SelfCheckResult,
  SelfDebugInstanceInfo,
  SelfDebugLaunchResult,
  SendAllQueuedRequest,
  SendAllQueuedResponse,
  GetStarterPromptsRequest,
  StarterPromptItem,
  StarterPromptsResponse,
  SteeringCapability,
  ThreadQueuePause,
  ThreadQueueSnapshot,
  UpdateQueuedMessageRequest,
  UpdateQueuedMessageResponse,
  AcpLiveTurnSnapshot,
  AcpLoginResult,
  AcpPlanEntry,
  AcpSessionModeState,
  AcpSlashCommand,
  AgyDaemonStatus,
  BotRunRecord,
  BotSchedulerStatus,
  CheckpointDiffPreview,
  CheckpointRestoreResult,
  DesktopNotificationResult,
  DesktopNotifyStatus,
  DetectedSystemProxy,
  ExtendedAppSettings,
  SystemPermissionItem,
  SystemSetupSnapshot,
  ExternalMcpImportResult,
  ExternalMcpProbeResult,
  ExternalMcpServerRecord,
  ExportedThreadDocument,
  GitBranchInfo,
  GitCommitResult,
  GitPushResult,
  LifecycleHookRecord,
  MessageSearchHit,
  NativeSwarmSnapshot,
  PermissionRule,
  RebuildSearchIndexResult,
  RuleOrSkillDocument,
  RulesAndSkillsInventory,
  ScopedGitDiffResponse,
  SelfDebugLogLine,
  SendChildMessageRequest,
  SendDesktopInputRequest,
  SendDesktopInputResult,
  SetAcpConfigRequest,
  SharedBotRecord,
  SharedBotRunResult,
  StartDesktopStreamRequest,
  StreamItem,
  SummarizeThreadTitleRequest,
  SummarizeThreadTitleResponse,
  SwarmBoardPost,
  SwarmRunResponse,
  SwarmStartRequest,
  ThreadFlagsRecord,
  ThreadLeaseSummary,
  TurnCheckpointRecord,
  TurnMetrics,
  UpdateCheckResult,
  UpdateGlobalAgentRequest,
  UpdateInstallResult,
  UpdateProgressEvent,
  UpdateRelaunchRequest,
  UpdateRelaunchResult,
  UpdaterStateSnapshot,
  UpsertExternalMcpServerRequest,
  UpsertLifecycleHookRequest,
  UpsertPermissionRuleRequest,
  UpsertSharedBotRequest,
  WorkerNode,
  WorkspaceTreeNode,
  WorkspaceTreeResponse,
  WorktreeInfo,
  WorktreeMergeResult,
  WorktreePruneResult,
  WorktreeRichStatus,
  AcpTurnError,
  AddDocumentAnnotationRequest,
  AiReviewFinding,
  AiSelfReviewReport,
  AiSelfReviewRequest,
  ArtifactRevision,
  CommandRiskAssessment,
  CommandRiskLevel,
  CreateStructuredQuestionsRequest,
  DocumentAnnotation,
  EngineHandoffSummary,
  EngineHealthProbeResult,
  EngineLoginCommandSpec,
  EnginesProbedEvent,
  ForgeIssueItem,
  ForgePrStatus,
  ForgeRepoInfo,
  PerfDiagnostics,
  RedactionResult,
  SandboxCapabilityStatus,
  SandboxPolicy,
  StructuredQuestionAnswer,
  StructuredQuestionSet,
  ThreadStreamPage,
  ToolAuditEntry,
  UpsertSandboxPolicyRequest,
  TrayThreadSummary,
  TraySummaryStatus,
  TrayFocusThreadPayload,
  WorkspaceFilesChangedEvent,
  WorkspaceWatchStatus,
  HookRunRecord,
  CodeSearchRequest,
  CodeSearchResponse,
  CodeSymbolItem,
  AccountStateSnapshot,
  AccountServerProviders,
  AccountUser,
  AccountLinkedProvider,
  AccountSession,
  AccountMeshDevice,
  AccountRecoveryVaultMeta,
  AccountOAuthStartResult,
} from '../types/ipc';

const STORAGE_KEY = 'keel:browser-state:v6';

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

/* ── Local Event Bus for Browser Dev Fallback ── */
type EventHandler<T = unknown> = (payload: T) => void;
const localListeners = new Map<string, Set<EventHandler>>();

function emitLocal<T>(event: string, payload: T): void {
  const set = localListeners.get(event);
  if (!set) return;
  set.forEach((fn) => {
    try {
      fn(payload);
    } catch {
      // ignore listener errors in dev bus
    }
  });
}

let activeRemoteHostId: string | null = null;

export function setActiveRemoteHost(hostId: string | null): void {
  activeRemoteHostId = hostId;
}

export function getActiveRemoteHost(): string | null {
  return activeRemoteHostId;
}

const LOCAL_ONLY_COMMANDS = new Set([
  'toggle_devtools',
  'read_clipboard_text',
  'write_clipboard_text',
  'launch_self_debug_instance',
  'list_self_debug_instances',
  'get_self_debug_logs',
  'stop_self_debug_instance',
  'run_self_check',
  'p2p_status',
  'p2p_start_sharing',
  'p2p_stop_sharing',
  'p2p_create_pairing_ticket',
  'p2p_list_paired_devices',
  'p2p_revoke_device',
  'p2p_list_remote_hosts',
  'remote_list_hosts',
  'remote_pair_host',
  'remote_connect_host',
  'remote_disconnect_host',
  'remote_remove_host',
  'remote_rpc_call',
  'updater_check',
  'updater_install',
  'updater_get_state',
  'updater_mark_version_seen',
  'updater_relaunch',
  'updater_test_push_webhook',
  'mesh_get_status',
  'mesh_init_identity',
  'mesh_create_enroll_ticket',
  'mesh_enroll_device',
  'mesh_list_nodes',
  'mesh_revoke_node',
  'mesh_update_inbound_policy',
  'mesh_probe_capabilities',
  'mesh_configure_node_transport',
  'mesh_probe_node_transport',
  'mesh_enroll_server_via_ssh',
  'mesh_prebind_server_ssh',
  'mesh_list_tunnels',
  'mesh_open_tunnel',
  'mesh_close_tunnel',
  'mesh_sync_now',
  'mesh_take_over_thread',
  'mesh_disk_budget_status',
  'mesh_run_disk_gc',
  'list_shared_bots',
  'upsert_shared_bot',
  'delete_shared_bot',
  'run_shared_bot',
  'mesh_desktop_status',
  'mesh_request_desktop_consent',
  'mesh_respond_desktop_consent',
  'mesh_downgrade_desktop_consent',
  'mesh_start_desktop_stream',
  'mesh_stop_desktop_session',
  'mesh_send_desktop_input',
  'mesh_request_desktop_keyframe',
  'mesh_emergency_kill_desktop',
  'mesh_report_physical_input',
  'desktop_send_notification',
  'desktop_set_keep_awake',
  'desktop_notify_status',
  'desktop_set_dock_badge',
  'bot_scheduler_status',
  'list_bot_runs',
  'execute_shared_bot_live',
  'get_extended_settings',
  'update_extended_settings',
  'get_agy_daemon_status',
  'login_acp_engine',
  'get_acp_slash_commands',
  'set_acp_session_mode',
  'fork_acp_session',
  'get_acp_plan',
  'get_native_swarm_snapshot',
  'list_permission_rules',
  'upsert_permission_rule',
  'delete_permission_rule',
  'list_external_mcp_servers',
  'upsert_external_mcp_server',
  'delete_external_mcp_server',
  'probe_external_mcp_server',
  'import_external_mcp_configs',
  'list_rules_and_skills',
  'read_rule_or_skill',
  'save_rule_or_skill',
  'list_lifecycle_hooks',
  'upsert_lifecycle_hook',
  'delete_lifecycle_hook',
  'rebuild_message_search_index',
  'search_all_messages',
  'set_thread_flags',
  'list_thread_flags',
  'export_thread_document',
  'checkpoint_create',
  'checkpoint_list',
  'checkpoint_preview_restore',
  'checkpoint_restore',
  'git_diff_scoped',
  'git_stage_file',
  'git_unstage_file',
  'git_stage_hunk',
  'git_unstage_hunk',
  'git_discard_file',
  'git_discard_hunk',
  'git_commit_staged',
  'git_list_branches',
  'git_checkout_branch',
  'git_push_current_branch',
  'git_create_pr',
  'workspace_list_tree',
  'workspace_search_files',
  'workspace_write_file',
  'worktree_rich_status',
  'worktree_merge_back',
  'worktree_prune',
  // Wave 2 Perf Store (3)
  'load_thread_stream',
  'probe_engines_async',
  'get_perf_diagnostics',
  // Wave 2 Resilience (4)
  'probe_engine_health',
  'preview_engine_handoff',
  'get_engine_login_command',
  'classify_turn_error_preview',
  // Wave 2 Security & OS Sandbox (7)
  'security_probe_sandbox',
  'security_get_sandbox_policy',
  'security_upsert_sandbox_policy',
  'security_classify_command',
  'security_redact_text',
  'security_list_audit_log',
  'security_clear_audit_log',
  // Wave 2 Forge & AI Review (8)
  'forge_detect_repo',
  'forge_get_pr_status',
  'forge_get_check_log',
  'forge_list_issues',
  'git_diff_turn_scope',
  'run_independent_ai_review',
  'list_ai_review_findings',
  'dismiss_ai_review_finding',
  // Wave 2 Plan / Artifact / Q&A (9)
  'list_document_annotations',
  'add_document_annotation',
  'resolve_document_annotation',
  'delete_document_annotation',
  'build_annotation_revision_prompt',
  'list_artifact_revisions',
  'list_structured_questions',
  'list_pending_structured_questions',
  'create_structured_questions',
  'submit_structured_question_answers',
  'open_in_editor',
  'open_artifact_in_browser',
  // Wave 3 Tray Menu & Click-to-Thread (3)
  'tray_update_summary',
  'tray_notify_thread_event',
  'tray_consume_pending_focus_thread',
  // Wave 3 Workspace Watcher & Hooks Runner (4)
  'workspace_watch_start',
  'workspace_watch_stop',
  'workspace_watch_status',
  'hooks_list_recent_runs',
  // Wave 3 Code Search & File Symbols (2)
  'workspace_search_content',
  'workspace_file_symbols',
  // Keel Account, Google OAuth & Zero-Knowledge Mesh Vault (18)
  'account_get_state',
  'account_set_server_url',
  'account_probe_server',
  'account_start_google_login',
  'account_cancel_google_login',
  'account_login_email',
  'account_register_email',
  'account_dev_login',
  'account_logout',
  'account_refresh',
  'account_update_profile',
  'account_revoke_session',
  'account_unlink_provider',
  'account_sync_mesh_devices',
  'account_remove_mesh_device',
  'account_backup_mesh_vault',
  'account_restore_mesh_vault',
  'account_delete_mesh_vault',
  // External Extension Microkernel (9)
  'ext_list',
  'ext_toggle',
  'ext_link_dev_dir',
  'ext_install_archive',
  'ext_reload',
  'ext_remove',
  'ext_approve_origin',
  'ext_read_bundle',
  'ext_host_call',
]);

const LOCAL_ONLY_EVENTS = new Set([
  'remote:host_status',
  'remote:host_event',
  'remote:host_replay_gap',
  'remote:host_removed',
  'p2p:devices_updated',
  'updater:progress',
  'mesh:desktop-frame',
  'mesh:desktop-cursor',
  'mesh:desktop-status',
  'mesh:status_updated',
  'tray:focus_thread',
  'tray:new_thread',
  'tray:check_update',
  'tray:pending_focus',
  'account:changed',
  // External Extension Microkernel (7)
  'ext:registry_updated',
  'ext:reloaded',
  'ext:removed',
  'ext:grants_updated',
  'ext:settings_changed',
  'ext:origin_approval_needed',
  'ext:navigate',
]);

async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (activeRemoteHostId && !LOCAL_ONLY_COMMANDS.has(command)) {
    return tauriInvoke<T>('remote_rpc_call', {
      endpointId: activeRemoteHostId,
      method: command,
      params: args ?? {},
    });
  }
  return tauriInvoke<T>(command, args);
}

export async function subscribeEvent<T>(
  event: string,
  handler: (payload: T) => void,
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    if (LOCAL_ONLY_EVENTS.has(event)) {
      return listen<T>(event, (ev) => handler(ev.payload));
    }
    const unLocal = await listen<T>(event, (ev) => {
      if (activeRemoteHostId === null) {
        handler(ev.payload);
      }
    });
    const unRemote = await listen<{
      hostId: string;
      seq: number;
      event: string;
      payload: T;
    }>('remote:host_event', (ev) => {
      if (
        activeRemoteHostId !== null &&
        ev.payload.hostId === activeRemoteHostId &&
        ev.payload.event === event
      ) {
        handler(ev.payload.payload);
      }
    });
    return () => {
      unLocal();
      unRemote();
    };
  }
  let set = localListeners.get(event);
  if (!set) {
    set = new Set();
    localListeners.set(event, set);
  }
  const wrapped: EventHandler = (p) => handler(p as T);
  set.add(wrapped);
  return () => {
    set?.delete(wrapped);
  };
}

export async function openExternalUrl(rawUrl: string): Promise<void> {
  const trimmed = rawUrl.trim();
  if (!/^https?:\/\//i.test(trimmed)) {
    throw new Error('仅支持打开 http:// 或 https:// 链接');
  }
  if (isTauriRuntime()) {
    const mod = await import('@tauri-apps/plugin-shell');
    await mod.open(trimmed);
    return;
  }
  if (typeof window !== 'undefined') {
    window.open(trimmed, '_blank', 'noopener,noreferrer');
  }
}

/* ── Browser Preview Account HTTP Fallback Helpers ── */
const ACCOUNT_SERVER_URL_KEY = 'keel.account.serverUrl';
const ACCOUNT_PREVIEW_TOKEN_KEY = 'keel.account.previewToken';
const DEFAULT_ACCOUNT_SERVER_URL = 'http://127.0.0.1:8791';

let previewOauthPending = false;
let previewOauthAuthUrl: string | null = null;
let previewCachedAccount: AccountStateSnapshot | null = null;

function normalizeAccountUrl(raw: string): string {
  const cleaned = raw.trim().replace(/\/+$/, '');
  if (!/^https?:\/\//i.test(cleaned)) {
    throw new Error('服务器地址必须以 http:// 或 https:// 开头');
  }
  return cleaned;
}

function getPreviewServerUrl(): string {
  if (typeof window === 'undefined') return DEFAULT_ACCOUNT_SERVER_URL;
  const saved = window.localStorage.getItem(ACCOUNT_SERVER_URL_KEY)?.trim();
  return saved ? saved.replace(/\/+$/, '') : DEFAULT_ACCOUNT_SERVER_URL;
}

function setPreviewServerUrl(url: string): string {
  const normalized = normalizeAccountUrl(url);
  if (typeof window !== 'undefined') {
    window.localStorage.setItem(ACCOUNT_SERVER_URL_KEY, normalized);
  }
  return normalized;
}

function getPreviewToken(): string | null {
  if (typeof window === 'undefined') return null;
  const tok = window.localStorage.getItem(ACCOUNT_PREVIEW_TOKEN_KEY)?.trim();
  return tok || null;
}

function setPreviewToken(token: string | null): void {
  if (typeof window === 'undefined') return;
  if (token && token.trim()) {
    window.localStorage.setItem(ACCOUNT_PREVIEW_TOKEN_KEY, token.trim());
  } else {
    window.localStorage.removeItem(ACCOUNT_PREVIEW_TOKEN_KEY);
  }
}

function getPreviewDeviceOs(): string {
  if (typeof navigator === 'undefined') return 'web';
  const ua = `${navigator.platform} ${navigator.userAgent}`.toLowerCase();
  if (ua.includes('mac')) return 'macos';
  if (ua.includes('win')) return 'windows';
  if (ua.includes('linux')) return 'linux';
  return 'web';
}

interface PreviewApiError extends Error {
  status?: number;
}

async function previewAccountFetch<T>(
  serverUrl: string,
  path: string,
  init: RequestInit = {},
): Promise<T> {
  const token = getPreviewToken();
  const headers: Record<string, string> = {
    ...(init.body ? { 'Content-Type': 'application/json' } : {}),
    ...(token ? { Authorization: `Bearer ${token}` } : {}),
    ...((init.headers as Record<string, string> | undefined) ?? {}),
  };
  const res = await fetch(`${serverUrl}${path}`, {
    ...init,
    headers,
    credentials: 'include',
  });
  let body: Record<string, unknown> | null = null;
  try {
    body = (await res.json()) as Record<string, unknown>;
  } catch {
    body = null;
  }
  if (!res.ok) {
    const errMsg =
      (typeof body?.error === 'string' && body.error) ||
      (typeof body?.message === 'string' && body.message) ||
      `请求失败 (${res.status})`;
    const err = new Error(errMsg) as PreviewApiError;
    err.status = res.status;
    throw err;
  }
  return (body ?? {}) as T;
}

async function refreshPreviewAccountState(
  overrideError?: string | null,
): Promise<AccountStateSnapshot> {
  const serverUrl = getPreviewServerUrl();
  let serverReachable = false;
  let serverProviders: AccountServerProviders | null = null;
  let lastError: string | null = overrideError ?? null;

  try {
    const p = await previewAccountFetch<
      AccountServerProviders & { ok?: boolean }
    >(serverUrl, '/api/auth/providers', { method: 'GET' });
    serverReachable = true;
    serverProviders = {
      publicUrl: p.publicUrl || serverUrl,
      googleEnabled: Boolean(p.googleEnabled),
      emailAuthEnabled: p.emailAuthEnabled !== false,
      devLoginEnabled: Boolean(p.devLoginEnabled),
      version: p.version || 'dev',
    };
  } catch (err) {
    serverReachable = false;
    lastError =
      overrideError ??
      (err instanceof Error ? `无法连接账号服务器：${err.message}` : '无法连接账号服务器');
  }

  const token = getPreviewToken();
  if (!serverReachable) {
    const snap: AccountStateSnapshot = {
      serverUrl,
      serverReachable: false,
      authenticated: Boolean(previewCachedAccount?.authenticated && token),
      offlineCached: Boolean(previewCachedAccount?.authenticated && token),
      oauthPending: previewOauthPending,
      oauthAuthUrl: previewOauthAuthUrl,
      serverProviders: previewCachedAccount?.serverProviders ?? null,
      user: token ? previewCachedAccount?.user ?? null : null,
      currentSessionId: token ? previewCachedAccount?.currentSessionId ?? null : null,
      linkedProviders: token ? previewCachedAccount?.linkedProviders ?? [] : [],
      sessions: token ? previewCachedAccount?.sessions ?? [] : [],
      meshDevices: token ? previewCachedAccount?.meshDevices ?? [] : [],
      recoveryVaultMeta: token ? previewCachedAccount?.recoveryVaultMeta ?? null : null,
      lastSyncedAt: previewCachedAccount?.lastSyncedAt ?? null,
      lastError,
    };
    previewCachedAccount = snap;
    return snap;
  }

  let authenticated = false;
  let user: AccountUser | null = null;
  let currentSessionId: string | null = null;
  let linkedProviders: AccountLinkedProvider[] = [];
  let sessions: AccountSession[] = [];
  let meshDevices: AccountMeshDevice[] = [];
  let recoveryVaultMeta: AccountRecoveryVaultMeta | null = null;

  try {
    const me = await previewAccountFetch<{
      ok: boolean;
      user: AccountUser;
      currentSessionId: string | null;
      providers: AccountLinkedProvider[];
      recoveryVaultMeta?: AccountRecoveryVaultMeta | null;
    }>(serverUrl, '/api/account/me', { method: 'GET' });

    authenticated = Boolean(me.user);
    user = me.user ?? null;
    currentSessionId = me.currentSessionId ?? null;
    linkedProviders = Array.isArray(me.providers) ? me.providers : [];
    recoveryVaultMeta = me.recoveryVaultMeta ?? null;

    if (authenticated) {
      previewOauthPending = false;
      previewOauthAuthUrl = null;
      const [sessRes, devRes] = await Promise.all([
        previewAccountFetch<{ sessions?: AccountSession[] }>(
          serverUrl,
          '/api/account/sessions',
          { method: 'GET' },
        ).catch(() => ({ sessions: [] })),
        previewAccountFetch<{ devices?: AccountMeshDevice[] }>(
          serverUrl,
          '/api/account/mesh/devices',
          { method: 'GET' },
        ).catch(() => ({ devices: [] })),
      ]);
      sessions = Array.isArray(sessRes.sessions) ? sessRes.sessions : [];
      meshDevices = Array.isArray(devRes.devices) ? devRes.devices : [];
    }
  } catch (err) {
    const status = (err as PreviewApiError)?.status;
    if (status === 401 || status === 403) {
      setPreviewToken(null);
    }
  }

  const snap: AccountStateSnapshot = {
    serverUrl,
    serverReachable: true,
    authenticated,
    offlineCached: false,
    oauthPending: previewOauthPending,
    oauthAuthUrl: previewOauthAuthUrl,
    serverProviders,
    user,
    currentSessionId,
    linkedProviders,
    sessions,
    meshDevices,
    recoveryVaultMeta,
    lastSyncedAt: new Date().toISOString(),
    lastError,
  };
  previewCachedAccount = snap;
  return snap;
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary);
}

/* ── Browser Dev Persisted Store ── */
interface PersistedBrowserState {
  repos: RepoWorkspace[];
  projects: ProjectRun[];
  globalAgents: GlobalAgent[];
  extensions: KeelExtension[];
  settings: AppSettings;
}

let cachedBrowserState: PersistedBrowserState | null = null;
const browserPtys = new Map<string, PtyInfo>();
const browserSessions = new Map<string, AcpSessionInfo>();
const browserCancelThreads = new Set<string>();
const browserBusyThreads = new Set<string>();
interface BrowserThreadQueueState {
  cards: QueuedMessageCard[];
  seq: number;
  pause: ThreadQueuePause | null;
}
const browserThreadQueues = new Map<string, BrowserThreadQueueState>();

function getOrInitBrowserQueue(threadId: string): BrowserThreadQueueState {
  let q = browserThreadQueues.get(threadId);
  if (!q) {
    q = { cards: [], seq: 0, pause: null };
    browserThreadQueues.set(threadId, q);
  }
  return q;
}

function buildBrowserQueueSnapshot(threadId: string): ThreadQueueSnapshot {
  const bq = getOrInitBrowserQueue(threadId);
  const nowMs = Date.now();
  for (const c of bq.cards) {
    if (c.editLeaseExpiresAtMs && c.editLeaseExpiresAtMs <= nowMs) {
      c.editingBy = null;
      c.editLeaseExpiresAtMs = null;
    }
  }
  const isBusy = browserBusyThreads.has(threadId);
  const st = loadBrowserState();
  const thread = st.projects.find((p) => p.id === threadId);
  const engine = thread?.acpEngine ?? st.settings.defaultEngine ?? 'AGY';
  const steeringCapability: SteeringCapability =
    engine === 'AGY' ? 'concurrent_prompt' : 'queue_only';
  const editingBlockedFromId = bq.cards.find((c) => c.editingBy)?.id ?? null;
  const waiting = bq.cards.filter((c) => c.state === 'waiting');
  let batchBlock: BatchBlockReason | null = null;
  if (waiting.length > 0) {
    if (isBusy || bq.cards.some((c) => c.state === 'dispatched')) batchBlock = 'working';
    else if (editingBlockedFromId) batchBlock = 'editing';
    else if (bq.cards.some((c) => c.holdReason || c.state === 'returned')) batchBlock = 'held';
    else if (waiting.some((c) => c.source !== 'user')) batchBlock = 'separate';
    else if (waiting.some((c) => c.text.trim().startsWith('/'))) batchBlock = 'command';
  }
  let nextEligibleId: string | null = null;
  for (const c of bq.cards) {
    if (c.editingBy) break;
    if (c.state !== 'waiting' || c.holdReason) continue;
    if (bq.pause && c.queuedSeq <= bq.pause.pauseSeq) {
      if (bq.pause.reason !== 'stopped' || c.source !== 'agent_wake') continue;
    }
    if (isBusy && (c.deliveryMode !== 'steer' || steeringCapability === 'queue_only')) continue;
    nextEligibleId = c.id;
    break;
  }
  return {
    threadId,
    cards: bq.cards.map((c) => ({ ...c })),
    queuePause: bq.pause ? { ...bq.pause } : null,
    nextEligibleId,
    blockedByInteraction: false,
    editingBlockedFromId,
    batchRevision: bq.seq,
    batchBlock,
    steeringCapability,
    isBusy,
    activeTurnId: null,
    activeModel: null,
    activeEffort: null,
  };
}

function drainBrowserQueueNext(threadId: string) {
  const bq = getOrInitBrowserQueue(threadId);
  if (browserBusyThreads.has(threadId)) return;
  const snap = buildBrowserQueueSnapshot(threadId);
  if (!snap.nextEligibleId) return;
  const card = bq.cards.find((c) => c.id === snap.nextEligibleId);
  if (!card) return;
  card.state = 'dispatched';
  bq.seq += 1;
  const turnId = `turn-${Date.now()}`;
  const userItem: StreamItem = {
    id: `u-${card.id}`,
    type: 'user',
    time: new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }),
    text: card.text,
    mention: card.mention ?? undefined,
    attachments: card.attachments.length > 0 ? card.attachments : undefined,
  };
  emitLocal<ThreadQueueSnapshot>('acp:queue_updated', buildBrowserQueueSnapshot(threadId));
  void runBrowserQueuedCard(card, turnId, userItem);
}

async function runBrowserQueuedCard(
  card: QueuedMessageCard,
  turnId: string,
  userItem: StreamItem,
) {
  emitLocal<AcpTurnStartedEvent>('acp:turn_started', {
    threadId: card.threadId,
    turnId,
    cardId: card.id,
    engine: card.engine,
    customAgentId: card.customAgentId ?? null,
    source: card.source,
    userItem,
    isSteer: false,
  });
  try {
    const resp = await ipc.sendAcpPrompt({
      threadId: card.threadId,
      engine: card.engine,
      text: card.text,
      mention: card.mention ?? null,
      cwd: card.cwd ?? null,
      agentHandle: card.agentHandle ?? null,
      customAgentId: card.customAgentId ?? null,
      attachments: card.attachments,
      modelOverride: card.modelOverride ?? null,
      effortOverride: card.effortOverride ?? null,
      skipOrchestrationHint: card.skipOrchestrationHint ?? false,
    });
    const bq = getOrInitBrowserQueue(card.threadId);
    bq.cards = bq.cards.filter((c) => c.id !== card.id);
    bq.seq += 1;
    emitLocal<AcpTurnFinishedEvent>('acp:turn_finished', {
      threadId: card.threadId,
      turnId: resp.turnId,
      cardId: card.id,
      engine: card.engine,
      sessionId: resp.sessionId,
      acpSessionId: resp.acpSessionId ?? null,
      assistantItem: resp.assistantItem,
      cancelled: false,
      error: null,
      isSteer: false,
    });
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', buildBrowserQueueSnapshot(card.threadId));
    drainBrowserQueueNext(card.threadId);
  } catch (err) {
    const bq = getOrInitBrowserQueue(card.threadId);
    const target = bq.cards.find((c) => c.id === card.id);
    if (target) {
      target.state = 'returned';
      target.holdReason = 'send_failed';
      target.returnedReason = String(err);
    }
    bq.seq += 1;
    bq.pause = { reason: 'failed', pauseSeq: bq.seq, updatedAt: new Date().toISOString() };
    emitLocal<AcpTurnFinishedEvent>('acp:turn_finished', {
      threadId: card.threadId,
      turnId,
      cardId: card.id,
      engine: card.engine,
      cancelled: false,
      error: String(err),
      isSteer: false,
    });
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', buildBrowserQueueSnapshot(card.threadId));
  }
}
const browserPendingConfigByKey = new Map<string, boolean>();
const browserSwarmSummaryByThread = new Map<string, { summaryId: string; startedAt: number; goal: string }>();
interface BrowserEngineConfigRecord {
  modelOption: AcpConfigOption;
  effortByModel: Record<string, AcpConfigOption | null>;
}

const browserEngineConfigs = new Map<EngineId, BrowserEngineConfigRecord>();
const browserSessionModes = new Map<string, string>();
const browserPlansByThread = new Map<string, AcpPlanEntry[]>();
const browserWorkspaceFiles = new Map<string, string>();
const browserCheckpointsByThread = new Map<string, TurnCheckpointRecord[]>();
const browserCurrentBranchByRepo = new Map<string, string>();
const browserRuleDocs = new Map<string, string>();
const browserWatchedRepos = new Map<string, { startedAt: string; eventsEmitted: number; lastEventAt: string | null }>();
const browserHookRuns: HookRunRecord[] = [];
let browserPendingFocusThreadId: string | null = null;
let browserLastNotifiedThreadId: string | null = null;

const BROWSER_PERM_RULES_KEY = 'keel:browser:permission-rules:v1';
const BROWSER_EXT_MCP_KEY = 'keel:browser:external-mcp:v1';
const BROWSER_EXT_SETTINGS_KEY = 'keel:browser:extended-settings:v1';
const BROWSER_HOOKS_KEY = 'keel:browser:lifecycle-hooks:v1';
const BROWSER_THREAD_FLAGS_KEY = 'keel:browser:thread-flags:v1';
const BROWSER_BOT_RUNS_KEY = 'keel:browser:bot-runs:v1';
const BROWSER_SANDBOX_POLICIES_KEY = 'keel:browser:sandbox-policies:v1';
const BROWSER_TOOL_AUDIT_KEY = 'keel:browser:tool-audit:v1';
const BROWSER_ANNOTATIONS_KEY = 'keel:browser:doc-annotations:v1';
const BROWSER_ARTIFACT_REVISIONS_KEY = 'keel:browser:artifact-revisions:v1';
const BROWSER_STRUCTURED_QA_KEY = 'keel:browser:structured-qa:v1';
const BROWSER_AI_REVIEW_FINDINGS_KEY = 'keel:browser:ai-review-findings:v1';

const browserNotifyState: DesktopNotifyStatus = {
  platform: typeof navigator !== 'undefined' ? navigator.platform || 'web' : 'web',
  notificationsSupported: typeof window !== 'undefined' && 'Notification' in window,
  notificationBackend: 'web-notification',
  notificationsSent: 0,
  lastNotificationAt: null,
  dockBadgeCount: 0,
  mainWindowFocused: true,
  keepAwakeSupported: false,
  keepAwakeEnabled: false,
  keepAwakeActive: false,
  keepAwakeBackend: 'browser',
  keepAwakePid: null,
  keepAwakeStartedAt: null,
};

function loadBrowserJson<T>(key: string, fallback: T): T {
  if (typeof window === 'undefined') return fallback;
  try {
    const raw = window.localStorage.getItem(key);
    if (!raw) return fallback;
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

function saveBrowserJson<T>(key: string, value: T): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // ignore quota errors in browser dev mode
  }
}

function defaultBrowserExtendedSettings(): ExtendedAppSettings {
  return {
    enginePermissions: {},
    enginePreferredModel: {},
    enginePreferredEffort: {},
    externalMcpServers: [],
    maxConcurrentSubagents: 4,
    defaultIsolation: 'worktree',
    proactiveDelegation: 'ask',
    autoReviewAfterDiff: false,
    autoVerifyTests: false,
    parallelSplitPolicy: 'conservative',
    subagentModelPolicy: 'same_as_parent',
    autoWakeupSummary: true,
    highRiskTwoStepConfirm: true,
    injectL1: true,
    injectL2: true,
    injectL3: true,
    botPrivateMemoryPolicy: 'auto',
    crossProjectIsolationGuard: true,
    autoRedactSecretsInMemory: true,
    privateRelayUrl: '',
    preferLanDirect: true,
    clashFakeIpBypass: true,
    autoAdvertiseCapabilities: true,
    hostFreeFloorGb: 10,
    warmCacheTtl: '24h',
    bareMirrorRetentionDays: 14,
    extraShadowWipExcludes: [],
    remoteControlledGuardMode: true,
    requireHumanApprovalForControl: true,
    auditRemoteExecLog: true,
    compactDensity: false,
    cjkImeEnterGuard: true,
    defaultWorkspaceDir: '~/code',
    terminalShell: 'system',
    desktopNotificationsEnabled: true,
    keepAwakeWhileRunning: false,
    defaultBaseBranch: 'main',
    worktreeRootStrategy: 'repo_hidden',
    dirtyWorktreeProtection: true,
    shadowWipRefNamespace: 'refs/keel/wip/*',
    autoPruneStaleWorktrees: true,
    staleWorktreeDays: 14,
  };
}

function makeEffortOpt(
  id: string,
  name: string,
  currentValue: string,
  choices: Array<[string, string]>,
): AcpConfigOption {
  return {
    id,
    name,
    category: 'effort',
    currentValue,
    options: choices.map(([value, label]) => ({ value, name: label })),
  };
}

function defaultBrowserEngineConfigRecord(engine: EngineId): BrowserEngineConfigRecord | null {
  if (engine === 'AGY') {
    const fourTier: Array<[string, string]> = [
      ['low', 'Low'],
      ['medium', 'Medium'],
      ['high', 'High'],
      ['xhigh', 'Extra'],
    ];
    const threeTier: Array<[string, string]> = [
      ['low', 'Low'],
      ['medium', 'Medium'],
      ['high', 'High'],
    ];
    return {
      modelOption: {
        id: 'model',
        name: 'Model',
        category: 'model',
        currentValue: 'gemini-4-neon',
        options: [
          { value: 'gemini-4-neon', name: 'Gemini 4 Neon' },
          { value: 'gemini-4-carbon', name: 'Gemini 4 Carbon' },
          { value: 'gemini-4-hydrogen', name: 'Gemini 4 Hydrogen' },
          { value: 'gemini-pro-orchestrator-neon', name: 'Orchestrator (Neon)' },
          { value: 'claude-opus-5-5', name: 'Claude Opus 5.5' },
          { value: 'claude-sonnet-5-5', name: 'Claude Sonnet 5.5' },
        ],
      },
      effortByModel: {
        'gemini-4-neon': makeEffortOpt('thought_level', 'Thinking Level', 'high', fourTier),
        'gemini-4-carbon': makeEffortOpt('thought_level', 'Thinking Level', 'high', threeTier),
        'gemini-4-hydrogen': makeEffortOpt('thought_level', 'Thinking Level', 'high', fourTier),
        'gemini-pro-orchestrator-neon': null,
        'claude-opus-5-5': makeEffortOpt('thought_level', 'Thinking Level', 'medium', threeTier),
        'claude-sonnet-5-5': makeEffortOpt('thought_level', 'Thinking Level', 'medium', threeTier),
      },
    };
  }
  if (engine === 'OPENCODE') {
    return {
      modelOption: {
        id: 'model',
        name: 'Model',
        category: 'model',
        currentValue: 'opencode/big-pickle',
        options: [
          { value: 'opencode/big-pickle', name: 'opencode/big-pickle' },
          { value: 'google/gemini-3-flash-preview', name: 'google/gemini-3-flash-preview' },
          { value: 'google/gemini-2.5-flash-lite', name: 'google/gemini-2.5-flash-lite' },
          { value: 'google/gemini-3.1-pro-preview', name: 'google/gemini-3.1-pro-preview' },
          { value: 'anthropic/claude-sonnet-4-5', name: 'anthropic/claude-sonnet-4-5' },
        ],
      },
      effortByModel: {
        'opencode/big-pickle': null,
        'google/gemini-3-flash-preview': makeEffortOpt('effort', 'Effort', 'minimal', [
          ['minimal', 'Minimal'],
          ['low', 'Low'],
          ['medium', 'Medium'],
          ['high', 'High'],
          ['default', 'Default'],
        ]),
        'google/gemini-2.5-flash-lite': makeEffortOpt('effort', 'Effort', 'high', [
          ['high', 'High'],
          ['max', 'Max'],
          ['default', 'Default'],
        ]),
        'google/gemini-3.1-pro-preview': makeEffortOpt('effort', 'Effort', 'low', [
          ['low', 'Low'],
          ['medium', 'Medium'],
          ['high', 'High'],
          ['default', 'Default'],
        ]),
        'anthropic/claude-sonnet-4-5': null,
      },
    };
  }
  if (engine === 'CLAUDE') {
    return {
      modelOption: {
        id: 'model',
        name: 'Model',
        category: 'model',
        currentValue: 'claude-sonnet-4-5',
        options: [
          { value: 'claude-sonnet-4-5', name: 'Claude Sonnet 4.5' },
          { value: 'claude-opus-4-5', name: 'Claude Opus 4.5' },
        ],
      },
      effortByModel: {
        'claude-sonnet-4-5': null,
        'claude-opus-4-5': null,
      },
    };
  }
  if (engine === 'CDX') {
    return {
      modelOption: {
        id: 'model',
        name: 'Model',
        category: 'model',
        currentValue: 'gpt-5.2-codex',
        options: [
          { value: 'gpt-5.2-codex', name: 'GPT-5.2 Codex' },
          { value: 'gpt-5.1-codex-mini', name: 'GPT-5.1 Codex Mini' },
        ],
      },
      effortByModel: {
        'gpt-5.2-codex': makeEffortOpt('reasoning_effort', 'Reasoning Effort', 'medium', [
          ['low', 'Low'],
          ['medium', 'Medium'],
          ['high', 'High'],
        ]),
        'gpt-5.1-codex-mini': makeEffortOpt('reasoning_effort', 'Reasoning Effort', 'low', [
          ['low', 'Low'],
          ['medium', 'Medium'],
        ]),
      },
    };
  }
  return null;
}

function getOrInitBrowserEngineRecord(engine: EngineId): BrowserEngineConfigRecord | null {
  const existing = browserEngineConfigs.get(engine);
  if (existing) return existing;
  const fresh = defaultBrowserEngineConfigRecord(engine);
  if (fresh) browserEngineConfigs.set(engine, fresh);
  return fresh;
}

function buildBrowserEngineConfigState(
  engine: EngineId,
  threadId?: string | null,
): AcpEngineConfigState {
  const pendingKey = threadId ? `${engine}:${threadId}` : null;
  const pendingForNextTurn = Boolean(pendingKey && browserPendingConfigByKey.get(pendingKey));
  const rec = getOrInitBrowserEngineRecord(engine);
  if (!rec) {
    return {
      engine,
      threadId: threadId ?? null,
      sessionId: threadId ? `sim-${engine.toLowerCase()}-${threadId}` : null,
      options: [],
      effortByModel: {},
      supportsModel: false,
      supportsEffort: false,
      pendingForNextTurn,
    };
  }
  const activeEffort = rec.effortByModel[rec.modelOption.currentValue] ?? null;
  const options: AcpConfigOption[] = [structuredClone(rec.modelOption)];
  if (activeEffort) options.push(structuredClone(activeEffort));
  return {
    engine,
    threadId: threadId ?? null,
    sessionId: threadId ? `sim-${engine.toLowerCase()}-${threadId}` : null,
    options,
    effortByModel: structuredClone(rec.effortByModel),
    supportsModel: rec.modelOption.options.length > 0,
    supportsEffort: Boolean(activeEffort && activeEffort.options.length > 0),
    pendingForNextTurn,
  };
}
const browserDiagnosticLogs: DiagnosticLogEntry[] = [
  {
    timestamp: new Date().toISOString(),
    level: 'INFO',
    target: 'keel_lib::browser_preview',
    message: 'Keel 前端运行于浏览器开发模式（桌面内核诊断需通过 pnpm tauri dev 或 pnpm self:debug 启动）',
  },
];

function loadBrowserState(): PersistedBrowserState {
  if (cachedBrowserState) return cachedBrowserState;
  const seed = createSeedBootstrapState();
  if (typeof window !== 'undefined') {
    try {
      const raw = window.localStorage.getItem(STORAGE_KEY);
      if (raw) {
        const parsed = JSON.parse(raw) as Partial<PersistedBrowserState>;
        const filteredExtensions = Array.isArray(parsed.extensions)
          ? parsed.extensions.filter((ext) => ext?.id !== 'browser-stage')
          : [];
        cachedBrowserState = {
          repos: Array.isArray(parsed.repos) ? parsed.repos : seed.repos,
          projects: Array.isArray(parsed.projects) ? parsed.projects : seed.projects,
          globalAgents: Array.isArray(parsed.globalAgents) ? parsed.globalAgents : seed.globalAgents,
          extensions: filteredExtensions.length ? filteredExtensions : seed.extensions,
          settings: parsed.settings ? { ...seed.settings, ...parsed.settings } : seed.settings,
        };
        return cachedBrowserState;
      }
    } catch {
      // corrupt storage -> fall back to clean seed
    }
  }
  cachedBrowserState = {
    repos: seed.repos,
    projects: seed.projects,
    globalAgents: seed.globalAgents,
    extensions: seed.extensions,
    settings: seed.settings,
  };
  return cachedBrowserState;
}

function saveBrowserState(): void {
  if (!cachedBrowserState || typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(cachedBrowserState));
  } catch {
    // ignore storage quota errors
  }
}

const MESH_STORAGE_KEY = 'keel:browser-mesh:v3';
const GIB = 1024 * 1024 * 1024;

interface PersistedBrowserMeshState {
  status: MeshStatusSnapshot;
  bots: SharedBotRecord[];
  tunnels: ActiveTunnelRecord[];
  syncStatus: MeshSyncStatusSnapshot;
  diskEntries: EphemeralDiskEntry[];
}

function buildBrowserDiskBudgetSnapshot(
  budgetGb: number,
  entries: EphemeralDiskEntry[],
  hostFreeGb = 142.4,
): DiskBudgetStatusSnapshot {
  const safeBudgetGb = Math.max(1, Math.min(256, Math.round(budgetGb || 8)));
  const budgetBytes = safeBudgetGb * GIB;
  const usedBytes = entries.reduce((acc, item) => acc + Math.max(0, item.sizeBytes), 0);
  const usedGb = Number((usedBytes / GIB).toFixed(2));
  const usagePercent = budgetBytes > 0 ? Number(Math.min(100, (usedBytes / budgetBytes) * 100).toFixed(1)) : 0;
  const hostFreeFloorGb = 20;
  const pinnedCount = entries.filter((e) => e.tier === 'pinned' || e.tier === 'primary' || e.protected).length;
  const warmCount = entries.filter((e) => e.tier === 'warm' && !e.protected).length;
  return {
    ephemeralRoot: '~/.keel/ephemeral',
    budgetGb: safeBudgetGb,
    budgetBytes,
    usedBytes,
    usedGb,
    usagePercent,
    hostFreeGb,
    hostFreeFloorGb,
    pinnedCount,
    warmCount,
    entries: structuredClone(entries),
    needsGc: usedBytes > budgetBytes * 0.85 || hostFreeGb < hostFreeFloorGb,
    scannedAt: new Date().toISOString(),
  };
}

function defaultMailboxTargetForMode(mode: MeshMailboxMode | string, relayUrl?: string | null): string {
  if (mode === 'folder') return '~/Library/Mobile Documents/com~apple~CloudDocs/KeelSync';
  if (mode === 'super_node_hub') {
    const base = (relayUrl || 'https://relay.sg-oracle.keel.local').replace(/\/+$/, '');
    return `${base}/sync-hub`;
  }
  return 'origin (refs/keel/sync/*)';
}

function isStrictLoopbackHost(host: string): boolean {
  const clean = host.trim().replace(/^\[|\]$/g, '');
  return clean === '127.0.0.1' || clean === '::1';
}

let cachedBrowserMeshState: PersistedBrowserMeshState | null = null;

function createBrowserMeshSeed(): PersistedBrowserMeshState {
  const nowIso = new Date().toISOString();
  const selfNodeId = 'nd_7a2f4c89b103e5d2a9f4c7e0182b34f1';
  const winNodeId = 'nd_3c9e1b52d478a6f0e1c4b2a9d03f8210';
  const sgNodeId = 'nd_91b8e2f4c630a7d5e8f2c1b0a94d6721';
  const iosNodeId = 'nd_5d4a90c1f2e8b3a7c0d9e4f1a28b6513';

  const inboundPolicy: LocalInboundPolicy = {
    allowRemoteExec: true,
    allowTunnelPorts: [5173, 3000],
    allowDesktopView: false,
    allowDesktopControl: false,
    privacyMode: 'auto',
    ephemeralDiskBudgetGb: 8,
  };

  const selfCapabilities: NodeCapabilityManifest = {
    os: 'macos',
    arch: 'arm64',
    hostname: 'PCa · MacBook Pro',
    tools: ['xcodebuild', 'xcrun', 'cargo', 'rustc', 'pnpm', 'node', 'docker', 'git'],
    engines: ['agy', 'claude', 'codex', 'opencode'],
    boundRepos: ['keel', 'keel-ios'],
    freeDiskGb: 142,
    diskBudgetGb: 8,
    probedAt: nowIso,
  };

  const nodes: MeshNodeRecord[] = [
    {
      nodeId: selfNodeId,
      displayName: 'PCa · MacBook Pro',
      role: 'admin',
      platform: 'desktop',
      os: 'macos',
      arch: 'arm64',
      online: true,
      pathKind: 'local',
      rttMs: 0,
      scopes: ['read', 'interact', 'approve', 'exec', 'tunnel', 'repo_sync', 'mesh_admin'],
      capabilities: ['xcodebuild', 'cargo', 'docker', 'pnpm', 'agy', 'claude', 'codex'],
      boundRepos: ['keel', 'keel-ios'],
      isSelf: true,
      isRevoked: false,
      lastSeenAt: nowIso,
    },
    {
      nodeId: winNodeId,
      displayName: 'PCb · Win DevBox',
      role: 'workstation',
      platform: 'desktop',
      os: 'windows',
      arch: 'x86_64',
      online: true,
      pathKind: 'lan_direct',
      rttMs: 4,
      scopes: ['read', 'interact', 'approve', 'exec', 'tunnel', 'repo_sync'],
      capabilities: ['cargo', 'msvc', 'docker', 'wsl2', 'codex', 'claude'],
      boundRepos: ['keel'],
      isSelf: false,
      isRevoked: false,
      lastSeenAt: nowIso,
    },
    {
      nodeId: sgNodeId,
      displayName: 'SG-Oracle · Linux',
      role: 'super_node',
      platform: 'server',
      os: 'linux',
      arch: 'arm64',
      online: true,
      pathKind: 'private_relay',
      rttMs: 28,
      scopes: ['read', 'interact', 'exec', 'tunnel', 'repo_sync'],
      capabilities: ['docker', 'systemd', 'cargo', 'agy', 'opencode'],
      boundRepos: ['keel-ops'],
      isSelf: false,
      isRevoked: false,
      lastSeenAt: nowIso,
    },
    {
      nodeId: iosNodeId,
      displayName: 'iPhone 16 Pro',
      role: 'mobile',
      platform: 'mobile',
      os: 'ios',
      arch: 'arm64',
      online: false,
      pathKind: 'offline',
      rttMs: null,
      scopes: ['read', 'interact', 'approve', 'tunnel'],
      capabilities: ['biometric-approve', 'apns-push'],
      boundRepos: [],
      isSelf: false,
      isRevoked: false,
      lastSeenAt: nowIso,
    },
  ];

  // Fresh workspace carries zero pre-seeded default bots.
  const bots: SharedBotRecord[] = [];

  const tunnels: ActiveTunnelRecord[] = [
    {
      tunnelId: 'tun_preview_5173',
      nodeId: winNodeId,
      nodeName: 'PCb · Win DevBox',
      targetHost: '127.0.0.1',
      remotePort: 5173,
      localBindAddr: '127.0.0.1:15173',
      localPort: 15173,
      previewUrl: 'http://127.0.0.1:15173',
      label: 'Vite Dev Server',
      status: 'active',
      alpn: 'keel/tunnel/1',
      bytesTx: 49152,
      bytesRx: 218400,
      createdAt: nowIso,
    },
  ];

  const syncStatus: MeshSyncStatusSnapshot = {
    ok: true,
    mailboxMode: 'git_ref',
    mailboxTarget: defaultMailboxTargetForMode('git_ref', 'https://relay.sg-oracle.keel.local'),
    atomicCasLease: true,
    pushedEvents: 18,
    pulledEvents: 7,
    syncedThreads: 3,
    activeLeases: [],
    lastSyncedAt: nowIso,
    summary: '已通过 Git 隐式 Ref 信箱完成增量对齐（零污染工作分支）',
    error: null,
  };

  const diskEntries: EphemeralDiskEntry[] = [
    {
      id: 'eph-pinned-ios',
      name: 'keel-ios-xcframework',
      path: '~/.keel/ephemeral/pinned/keel-ios-xcframework',
      tier: 'pinned',
      protected: true,
      sizeBytes: Math.round(1.92 * GIB),
      lastAccessedAt: nowIso,
    },
    {
      id: 'eph-warm-cargo',
      name: 'keel-win-borrow-target',
      path: '~/.keel/ephemeral/warm/keel-win-borrow-target',
      tier: 'warm',
      protected: false,
      sizeBytes: Math.round(1.68 * GIB),
      lastAccessedAt: nowIso,
    },
    {
      id: 'eph-warm-vite',
      name: 'web-preview-worktree',
      path: '~/.keel/ephemeral/warm/web-preview-worktree',
      tier: 'warm',
      protected: false,
      sizeBytes: Math.round(0.74 * GIB),
      lastAccessedAt: nowIso,
    },
    {
      id: 'eph-tmp-derived',
      name: 'xcode-derived-scratch',
      path: '~/.keel/ephemeral/tmp/xcode-derived-scratch',
      tier: 'ephemeral',
      protected: false,
      sizeBytes: Math.round(0.56 * GIB),
      lastAccessedAt: nowIso,
    },
  ];

  return {
    status: {
      initialized: true,
      meshId: 'km_9f3a8c41b02e7d6a54f1c8e2a9b04d11',
      meshName: 'Personal Dev Mesh',
      selfNodeId,
      selfRole: 'admin',
      privacyMode: inboundPolicy.privacyMode,
      relayUrl: 'https://relay.sg-oracle.keel.local',
      onlineCount: nodes.filter((n) => n.online && !n.isRevoked).length,
      totalCount: nodes.filter((n) => !n.isRevoked).length,
      nodes,
      selfCapabilities,
      inboundPolicy,
    },
    bots,
    tunnels,
    syncStatus,
    diskEntries,
  };
}

function loadBrowserMeshState(): PersistedBrowserMeshState {
  if (cachedBrowserMeshState) return cachedBrowserMeshState;
  const seed = createBrowserMeshSeed();
  if (typeof window !== 'undefined') {
    try {
      const raw = window.localStorage.getItem(MESH_STORAGE_KEY);
      if (raw) {
        const parsed = JSON.parse(raw) as Partial<PersistedBrowserMeshState>;
        if (parsed.status && Array.isArray(parsed.bots)) {
          cachedBrowserMeshState = {
            status: parsed.status,
            bots: parsed.bots,
            tunnels: Array.isArray(parsed.tunnels) ? parsed.tunnels : seed.tunnels,
            syncStatus: parsed.syncStatus ?? seed.syncStatus,
            diskEntries: Array.isArray(parsed.diskEntries) ? parsed.diskEntries : seed.diskEntries,
          };
          return cachedBrowserMeshState;
        }
      }
    } catch {
      // fall back to fresh seed
    }
  }
  cachedBrowserMeshState = seed;
  return cachedBrowserMeshState;
}

function saveBrowserMeshState(): void {
  if (!cachedBrowserMeshState || typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(MESH_STORAGE_KEY, JSON.stringify(cachedBrowserMeshState));
  } catch {
    // ignore storage quota errors
  }
}

/* ── M4 Browser Dev Desktop Media (`keel/media/1`) & Triple-Lock Consent Simulation ── */
const DESKTOP_CONSENT_REQUEST_TTL_SECS = 45;
const DESKTOP_DEFAULT_GRANT_TTL_SECS = 15 * 60;
const DESKTOP_MAX_GRANT_TTL_SECS = 15 * 60;
const DESKTOP_CONTROL_IDLE_TIMEOUT_SECS = 10 * 60;
const DESKTOP_PHYSICAL_SUPPRESS_MS = 1_500;
const DESKTOP_MAX_AUDIT_ENTRIES = 80;
const DESKTOP_MAX_CLIPBOARD_BYTES = 1024 * 1024;

interface BrowserDesktopPendingRequest {
  record: DesktopConsentRequestRecord;
  expiresAtMs: number;
}

interface BrowserDesktopGrant {
  record: DesktopConsentGrantRecord;
  issuedAtMs: number;
  expiresAtMs: number;
  lastActivityAtMs: number;
}

interface BrowserDesktopStreamRuntime {
  session: DesktopViewportSessionRecord;
  frameTimer: ReturnType<typeof setInterval> | null;
  cursorTimer: ReturnType<typeof setInterval> | null;
  frameId: number;
  keyframeRequested: boolean;
  cursorPhase: number;
  lastPointerNorm: { x: number; y: number } | null;
}

const browserDesktopState = {
  pendingRequests: new Map<string, BrowserDesktopPendingRequest>(),
  grants: new Map<string, BrowserDesktopGrant>(),
  activeStream: null as BrowserDesktopStreamRuntime | null,
  physicalSuppressUntilMs: 0,
  lastInputSeqByGrant: new Map<string, number>(),
  auditLog: [] as DesktopAuditEntry[],
  nextSessionId: 1,
};

function shortNodeFingerprint(nodeId: string): string {
  const clean = nodeId.trim();
  if (clean.length <= 12) return clean;
  return `${clean.slice(0, 6)}…${clean.slice(-4)}`;
}

function encodeUtf8Base64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let binary = '';
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary);
}

function randomHexBytes(byteLen: number): string {
  let out = '';
  for (let i = 0; i < byteLen; i += 1) {
    out += Math.floor(Math.random() * 256)
      .toString(16)
      .padStart(2, '0');
  }
  return out;
}

function buildBrowserDesktopCaps(): DesktopMediaCapsInfo {
  const screenWidth =
    typeof window !== 'undefined' && window.screen?.width ? window.screen.width : 1920;
  const screenHeight =
    typeof window !== 'undefined' && window.screen?.height ? window.screen.height : 1080;
  return {
    os: 'macos',
    arch: 'arm64',
    screenWidth,
    screenHeight,
    captureBackend: 'Browser Preview Telemetry (keel/media/1)',
    screenPermissionGranted: true,
    hardwareH264Encode: false,
    hardwareHevcEncode: false,
    supportsInputInjection: true,
    supportedCodecs: ['telemetry'],
    lockWatchdogSupported: true,
  };
}

function recordBrowserDesktopAudit(
  action: string,
  peerNodeId: string | null,
  outcome: string,
  detail: string,
): void {
  const entry: DesktopAuditEntry = {
    id: `da-${Date.now().toString(36)}-${Math.random().toString(16).slice(2, 8)}`,
    timestamp: new Date().toISOString(),
    action,
    peerNodeId,
    outcome,
    detail,
  };
  browserDesktopState.auditLog.unshift(entry);
  if (browserDesktopState.auditLog.length > DESKTOP_MAX_AUDIT_ENTRIES) {
    browserDesktopState.auditLog.length = DESKTOP_MAX_AUDIT_ENTRIES;
  }
}

function stopBrowserDesktopStreamOnly(): number {
  const active = browserDesktopState.activeStream;
  if (!active) return 0;
  if (active.frameTimer !== null) {
    clearInterval(active.frameTimer);
    active.frameTimer = null;
  }
  if (active.cursorTimer !== null) {
    clearInterval(active.cursorTimer);
    active.cursorTimer = null;
  }
  browserDesktopState.activeStream = null;
  return 1;
}

function isBrowserDesktopGrantActive(grant: BrowserDesktopGrant, nowMs: number): boolean {
  if (grant.expiresAtMs <= nowMs) return false;
  if (
    grant.record.mode === 'control' &&
    nowMs - grant.lastActivityAtMs > DESKTOP_CONTROL_IDLE_TIMEOUT_SECS * 1000
  ) {
    return false;
  }
  return true;
}

function pruneExpiredBrowserDesktopState(): void {
  const nowMs = Date.now();
  for (const [reqId, pending] of browserDesktopState.pendingRequests.entries()) {
    if (pending.expiresAtMs <= nowMs) {
      browserDesktopState.pendingRequests.delete(reqId);
    }
  }
  let expiredAnyGrant = false;
  for (const [grantId, grant] of browserDesktopState.grants.entries()) {
    if (!isBrowserDesktopGrantActive(grant, nowMs)) {
      browserDesktopState.grants.delete(grantId);
      browserDesktopState.lastInputSeqByGrant.delete(grantId);
      expiredAnyGrant = true;
    }
  }
  if (expiredAnyGrant) {
    const active = browserDesktopState.activeStream;
    if (active && !browserDesktopState.grants.has(active.session.grantId)) {
      stopBrowserDesktopStreamOnly();
    }
    recordBrowserDesktopAudit('release_all_keys', null, 'ok', 'reason=grant_expired');
  }
}

function isBrowserGuardModeEngaged(): boolean {
  pruneExpiredBrowserDesktopState();
  const nowMs = Date.now();
  for (const grant of browserDesktopState.grants.values()) {
    if (
      isBrowserDesktopGrantActive(grant, nowMs) &&
      (grant.record.mode === 'control' || grant.record.grantedScopes.includes('desktop_control'))
    ) {
      return true;
    }
  }
  return false;
}

function enforceBrowserGuardMode(actionName: string): void {
  if (isBrowserGuardModeEngaged()) {
    const msg = `${actionName} is locked while an inbound DesktopControl session is active`;
    recordBrowserDesktopAudit('guard_mode_block', null, 'blocked', `${actionName}: ${msg}`);
    throw new Error(`GUARD_MODE_BLOCKED: ${msg}`);
  }
}

function buildBrowserDesktopStatusSnapshot(): DesktopMediaStatusSnapshot {
  pruneExpiredBrowserDesktopState();
  const nowMs = Date.now();

  const pendingRequests: DesktopConsentRequestRecord[] = [];
  for (const pending of browserDesktopState.pendingRequests.values()) {
    pendingRequests.push({
      ...structuredClone(pending.record),
      remainingSecs: Math.max(0, Math.ceil((pending.expiresAtMs - nowMs) / 1000)),
    });
  }

  const activeGrants: DesktopConsentGrantRecord[] = [];
  for (const grant of browserDesktopState.grants.values()) {
    if (!isBrowserDesktopGrantActive(grant, nowMs)) continue;
    const remainingSecs = Math.max(0, Math.ceil((grant.expiresAtMs - nowMs) / 1000));
    const idleRemainingSecs =
      grant.record.mode === 'control'
        ? Math.max(
            0,
            Math.ceil(
              (DESKTOP_CONTROL_IDLE_TIMEOUT_SECS * 1000 - (nowMs - grant.lastActivityAtMs)) / 1000,
            ),
          )
        : remainingSecs;
    activeGrants.push({
      ...structuredClone(grant.record),
      remainingSecs,
      idleRemainingSecs,
    });
  }

  return {
    caps: buildBrowserDesktopCaps(),
    guardModeEngaged: isBrowserGuardModeEngaged(),
    physicalInputSuppressedMs: Math.max(0, browserDesktopState.physicalSuppressUntilMs - nowMs),
    osScreenLocked: false,
    pendingRequests,
    activeGrants,
    activeViewport: browserDesktopState.activeStream
      ? structuredClone(browserDesktopState.activeStream.session)
      : null,
    auditLog: structuredClone(browserDesktopState.auditLog),
    updatedAt: new Date(nowMs).toISOString(),
  };
}

function emitBrowserDesktopStatus(): DesktopMediaStatusSnapshot {
  const snapshot = buildBrowserDesktopStatusSnapshot();
  emitLocal<DesktopMediaStatusSnapshot>('mesh:desktop-status', structuredClone(snapshot));
  return snapshot;
}

function emergencyKillBrowserDesktop(reason?: string | null): EmergencyKillDesktopResult {
  const t0 = typeof performance !== 'undefined' ? performance.now() : Date.now();
  const cleanReason = reason?.trim() || 'hotkey_kill_switch';

  const revokedGrants = browserDesktopState.grants.size;
  browserDesktopState.grants.clear();
  browserDesktopState.pendingRequests.clear();
  browserDesktopState.lastInputSeqByGrant.clear();

  const stoppedSessions = stopBrowserDesktopStreamOnly();
  recordBrowserDesktopAudit('release_all_keys', null, 'ok', `reason=${cleanReason}`);

  const elapsedMs = Math.max(
    0,
    Math.round((typeof performance !== 'undefined' ? performance.now() : Date.now()) - t0),
  );
  recordBrowserDesktopAudit(
    'emergency_kill',
    null,
    'killed',
    `reason=${cleanReason} revoked_grants=${revokedGrants} stopped_sessions=${stoppedSessions} elapsed=${elapsedMs}ms`,
  );
  emitBrowserDesktopStatus();

  return {
    ok: true,
    revokedGrants,
    stoppedSessions,
    releaseAllKeysDispatched: true,
    elapsedMs,
    reason: cleanReason,
  };
}

function revokeBrowserDesktopForNode(nodeId: string): void {
  const target = nodeId.trim();
  let removed = 0;
  for (const [reqId, pending] of browserDesktopState.pendingRequests.entries()) {
    if (pending.record.peerNodeId === target) {
      browserDesktopState.pendingRequests.delete(reqId);
    }
  }
  for (const [grantId, grant] of browserDesktopState.grants.entries()) {
    if (grant.record.peerNodeId === target) {
      browserDesktopState.grants.delete(grantId);
      browserDesktopState.lastInputSeqByGrant.delete(grantId);
      removed += 1;
    }
  }
  let stopped = 0;
  if (browserDesktopState.activeStream?.session.targetNodeId === target) {
    stopped = stopBrowserDesktopStreamOnly();
  }
  if (removed > 0 || stopped > 0) {
    recordBrowserDesktopAudit('release_all_keys', target, 'ok', 'reason=node_revoked');
    emitBrowserDesktopStatus();
  }
}

function nowTimeStr(): string {
  const d = new Date();
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

function buildBrowserEngines(settings: AppSettings): EngineInfo[] {
  return INITIAL_ENGINES.map((eng) => {
    const ov = settings.acpOverrides?.[eng.id];
    const enabled = ov?.enabled ?? true;
    if (!enabled) {
      return { ...eng, enabled: false, status: 'disabled' };
    }
    if (ov && ov.binaryPath.trim()) {
      return {
        ...eng,
        enabled: true,
        resolvedPath: ov.binaryPath.trim(),
        installed: true,
        supportsAcp: true,
        status: 'ready',
      };
    }
    return eng;
  });
}

async function simulateBrowserWorkerExecution(
  threadId: string,
  worker: WorkerNode,
  brief: string,
  buildSummary: (workers: WorkerNode[], finished?: boolean) => Extract<StreamItem, { type: 'auto_summary' }>,
): Promise<void> {
  const swarmTid = `${threadId}::swarm::${worker.slug}`;
  const sid = `sim-${worker.engine.toLowerCase()}-${swarmTid}`;
  const startedAt = Date.now();
  browserCancelThreads.delete(swarmTid);
  const isCancelled = () => browserCancelThreads.has(swarmTid);

  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: swarmTid,
    engine: worker.engine,
    kind: 'status',
    status: 'working',
    author: worker.slug,
  });

  await new Promise((r) => setTimeout(r, 260));
  if (isCancelled()) {
    emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
      sessionId: sid,
      threadId: swarmTid,
      engine: worker.engine,
      kind: 'done',
      status: 'cancelled',
      author: worker.slug,
    });
    return;
  }

  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: swarmTid,
    engine: worker.engine,
    kind: 'thought_delta',
    text: `正在梳理「${worker.group}」切片边界，准备针对「${brief.slice(0, 48)}」进行实现与自测。`,
    author: worker.slug,
  });

  await new Promise((r) => setTimeout(r, 420));
  if (isCancelled()) return;

  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: swarmTid,
    engine: worker.engine,
    kind: 'tool_call',
    toolName: 'edit_workspace',
    text: `更新 ${worker.group} 核心模块`,
    author: worker.slug,
  });

  await new Promise((r) => setTimeout(r, 480));
  if (isCancelled()) return;

  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: swarmTid,
    engine: worker.engine,
    kind: 'tool_result',
    toolName: 'edit_workspace',
    text: '构建与测试通过',
    author: worker.slug,
  });

  const reply = `已完成「${worker.group}」分工：${brief.slice(0, 80)}。边界检查与本地构建均通过。`;
  const chunks = reply.match(/.{1,18}/g) ?? [reply];
  for (const chunk of chunks) {
    if (isCancelled()) break;
    emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
      sessionId: sid,
      threadId: swarmTid,
      engine: worker.engine,
      kind: 'text_delta',
      text: chunk,
      author: worker.slug,
    });
    await new Promise((r) => setTimeout(r, 45));
  }

  const cancelled = isCancelled();
  browserCancelThreads.delete(swarmTid);
  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: swarmTid,
    engine: worker.engine,
    kind: 'done',
    status: cancelled ? 'cancelled' : 'end_turn',
    author: worker.slug,
  });

  const elapsedSec = Math.max(1, Math.round((Date.now() - startedAt) / 1000));
  const doneWorker: WorkerNode = {
    ...worker,
    status: cancelled ? 'gate' : 'done',
    elapsed: `${elapsedSec}s`,
    add: cancelled ? 0 : 28 + Math.floor(Math.random() * 44),
    del: cancelled ? 0 : 4 + Math.floor(Math.random() * 14),
  };

  const latestSt = loadBrowserState();
  const latestThread = latestSt.projects.find((x) => x.id === threadId);
  const donePost: SwarmBoardPost = {
    id: `bp-done-${worker.slug}-${Date.now()}-${Math.random().toString(36).slice(2, 5)}`,
    from: worker.slug,
    engine: worker.engine,
    time: nowTimeStr(),
    text: cancelled ? '已收到停止指令，当前切片暂停。' : reply,
  };
  if (latestThread) {
    latestThread.workers = latestThread.workers.map((w) =>
      w.id === doneWorker.id ? doneWorker : w,
    );
    latestThread.swarmBoard = [...(latestThread.swarmBoard ?? []), donePost];
    const allFinished = latestThread.workers.every(
      (w) => w.status === 'done' || w.status === 'gate',
    );
    const updatedSummary = buildSummary(latestThread.workers, allFinished);
    latestThread.stream = latestThread.stream.some((s) => s.id === updatedSummary.id)
      ? latestThread.stream.map((s) => (s.id === updatedSummary.id ? updatedSummary : s))
      : [...latestThread.stream, updatedSummary];
    saveBrowserState();
    emitLocal('swarm:worker_update', { threadId, worker: doneWorker });
    emitLocal('swarm:board_post', { threadId, post: donePost });
    emitLocal('swarm:summary_update', { threadId, item: updatedSummary });
  } else {
    emitLocal('swarm:worker_update', { threadId, worker: doneWorker });
    emitLocal('swarm:board_post', { threadId, post: donePost });
  }
}

function buildBrowserDelegationCard(
  child: ProjectRun,
  overrides: Partial<Extract<StreamItem, { type: 'delegation_card' }>> = {},
): Extract<StreamItem, { type: 'delegation_card' }> {
  const isWorktree = Boolean(child.worktreePath || (child.branchName && child.branchName !== 'main'));
  const totalAdd = child.files.reduce((acc, f) => acc + f.add, 0);
  const totalDel = child.files.reduce((acc, f) => acc + f.del, 0);
  return {
    id: `del-${child.id}`,
    type: 'delegation_card',
    childThreadId: child.id,
    role: child.delegatedRole || '子任务执行',
    slug: child.slug,
    engine: child.delegatedEngine ?? 'AGY',
    model: child.delegatedModel ?? null,
    effort: child.delegatedEffort ?? null,
    isolation: isWorktree ? 'worktree' : 'shared',
    branch: child.branchName ?? (isWorktree ? `keel/${child.slug}` : 'main'),
    worktreePath: child.worktreePath ?? null,
    status: child.delegatedStatus ?? 'running',
    summary: overrides.summary ?? '正在执行委派任务…',
    question: child.pendingQuestion?.question ?? null,
    questionId: child.pendingQuestion?.id ?? null,
    elapsed: overrides.elapsed ?? null,
    add: overrides.add ?? totalAdd,
    del: overrides.del ?? totalDel,
    time: nowTimeStr(),
    ...overrides,
  };
}

function upsertBrowserParentDelegationCard(
  parentThreadId: string,
  child: ProjectRun,
  card: Extract<StreamItem, { type: 'delegation_card' }>,
): void {
  const st = loadBrowserState();
  const childIdx = st.projects.findIndex((p) => p.id === child.id);
  if (childIdx >= 0) st.projects[childIdx] = structuredClone(child);
  else st.projects.push(structuredClone(child));

  const parent = st.projects.find((p) => p.id === parentThreadId);
  if (parent) {
    const idx = parent.stream.findIndex((s) => s.id === card.id);
    if (idx >= 0) parent.stream[idx] = structuredClone(card);
    else parent.stream.push(structuredClone(card));
  }
  saveBrowserState();
  emitLocal<OrchestrationChildUpdateEvent>('orchestration:child_update', {
    parentThreadId,
    childThread: structuredClone(child),
    card: structuredClone(card),
  });
}

function emitBrowserQuiescence(parentThreadId: string): void {
  const st = loadBrowserState();
  const pending = st.projects.filter(
    (p) =>
      p.parentThreadId === parentThreadId &&
      (p.delegatedStatus === 'running' || p.delegatedStatus === 'waiting_reply'),
  );
  emitLocal<OrchestrationQuiescenceEvent>('orchestration:quiescence', {
    parentThreadId,
    pendingCount: pending.length,
    pendingSlugs: pending.map((p) => p.slug),
  });
}

function makeBrowserTurnMetrics(
  engine: EngineId,
  startedAt: number,
  firstTokenAt: number,
  replyText: string,
  model?: string | null,
  effort?: string | null,
  priorTurns = 0,
): TurnMetrics {
  const finishedAt = Date.now();
  const ttftMs = Math.max(80, firstTokenAt - startedAt);
  const durationMs = Math.max(180, finishedAt - startedAt);
  const inputTokens = 14_200 + priorTurns * 1_900;
  const cachedReadTokens = Math.round(inputTokens * (priorTurns > 0 ? 0.84 : 0.68));
  const cacheHitRate = Number(((cachedReadTokens / Math.max(1, inputTokens)) * 100).toFixed(1));
  const thoughtTokens = 36;
  const outputTokens = Math.max(24, Math.round(replyText.length * 1.1));
  const totalTokens = inputTokens + outputTokens + thoughtTokens;
  const genWindowSec = Math.max(0.18, (finishedAt - firstTokenAt) / 1000);
  const tps = Number((outputTokens / genWindowSec).toFixed(1));
  const contextSize = engine === 'CLAUDE' ? 200_000 : engine === 'AGY' ? 1_048_576 : 256_000;
  return {
    ttftMs,
    durationMs,
    tps,
    inputTokens,
    outputTokens,
    cachedReadTokens,
    cachedWriteTokens: 0,
    thoughtTokens,
    totalTokens,
    cacheHitRate,
    contextUsed: totalTokens,
    contextSize,
    model: model ?? null,
    effort: effort ?? null,
  };
}

async function runBrowserChildTurn(params: {
  childThreadId: string;
  promptText: string;
  allowAskGate: boolean;
  wakeParentOnComplete: boolean;
}): Promise<void> {
  const { childThreadId, promptText, allowAskGate, wakeParentOnComplete } = params;
  const st0 = loadBrowserState();
  const child0 = st0.projects.find((p) => p.id === childThreadId);
  if (!child0) return;

  const engine = child0.delegatedEngine ?? 'AGY';
  const sid = `sim-sub-${engine.toLowerCase()}-${childThreadId}`;
  const startedAt = Date.now();
  browserCancelThreads.delete(childThreadId);
  const isCancelled = () => browserCancelThreads.has(childThreadId);

  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: childThreadId,
    engine,
    kind: 'status',
    status: 'working',
    author: child0.slug,
  });

  await new Promise((r) => setTimeout(r, 200));
  if (isCancelled()) return;

  const firstTokenAt = Date.now();
  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: childThreadId,
    engine,
    kind: 'thought_delta',
    text: `正在分析委派任务「${promptText.slice(0, 56)}」并在当前子线程上下文中规划最小改动方案。`,
    author: child0.slug,
  });

  await new Promise((r) => setTimeout(r, 340));
  if (isCancelled()) return;

  // Deterministic Orca ask_parent simulation when prompt mentions ask / 提问 / 确认
  if (allowAskGate && /ask|提问|确认/i.test(promptText)) {
    const q: PendingDelegationQuestion = {
      id: `q-${Date.now()}`,
      fromSlug: child0.slug,
      question: `在推进「${promptText.slice(0, 28)}」前需要你确认：是否保持现有接口兼容并增量扩展？`,
      options: ['保持兼容并增量扩展', '直接切换为新结构'],
      createdAt: nowTimeStr(),
    };
    const stQ = loadBrowserState();
    const curChild = stQ.projects.find((p) => p.id === childThreadId);
    if (!curChild) return;
    curChild.delegatedStatus = 'waiting_reply';
    curChild.projectState = 'decision';
    curChild.pendingQuestion = q;
    const pauseNote: StreamItem = {
      id: `a-q-${Date.now()}`,
      type: 'assistant',
      engine,
      author: curChild.slug,
      badge: curChild.delegatedRole ?? undefined,
      time: nowTimeStr(),
      text: `我需要先向父对话确认一个关键问题：\n> ${q.question}\n\n等待回复后将继续执行。`,
    };
    curChild.stream.push(pauseNote);
    emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
      sessionId: sid,
      threadId: childThreadId,
      engine,
      kind: 'done',
      status: 'end_turn',
      author: curChild.slug,
    });
    if (curChild.parentThreadId) {
      const card = buildBrowserDelegationCard(curChild, {
        status: 'waiting_reply',
        summary: '已提交待确认问题，等待父对话或用户回复…',
        question: q.question,
        questionId: q.id,
      });
      upsertBrowserParentDelegationCard(curChild.parentThreadId, curChild, card);
      emitBrowserQuiescence(curChild.parentThreadId);
    } else {
      saveBrowserState();
    }
    return;
  }

  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: childThreadId,
    engine,
    kind: 'tool_call',
    toolName: 'inspect_and_edit',
    text: `执行 ${child0.delegatedRole ?? child0.slug} 任务`,
    author: child0.slug,
  });

  await new Promise((r) => setTimeout(r, 380));
  if (isCancelled()) return;

  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: childThreadId,
    engine,
    kind: 'tool_result',
    toolName: 'inspect_and_edit',
    text: '校验通过',
    author: child0.slug,
  });

  const replyText = `已完成子任务 **@${child0.slug}**（${child0.delegatedRole || '专项执行'}）：针对「${promptText.slice(0, 64)}」完成了实现与边界检查，验证结果全部通过。`;
  const chunks = replyText.match(/.{1,18}/g) ?? [replyText];
  for (const chunk of chunks) {
    if (isCancelled()) break;
    emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
      sessionId: sid,
      threadId: childThreadId,
      engine,
      kind: 'text_delta',
      text: chunk,
      author: child0.slug,
    });
    await new Promise((r) => setTimeout(r, 28));
  }

  if (isCancelled()) return;

  const stDone = loadBrowserState();
  const curChild = stDone.projects.find((p) => p.id === childThreadId);
  if (!curChild) return;

  const priorTurns = curChild.stream.filter((s) => s.type === 'assistant').length;
  const metrics = makeBrowserTurnMetrics(
    engine,
    startedAt,
    firstTokenAt,
    replyText,
    curChild.delegatedModel,
    curChild.delegatedEffort,
    priorTurns,
  );
  const elapsedSec = Math.max(1, Math.round((Date.now() - startedAt) / 1000));
  const addLines = 34 + Math.floor(Math.random() * 48);
  const delLines = 6 + Math.floor(Math.random() * 14);
  const assistantItem: StreamItem = {
    id: `a-sub-${Date.now()}-${Math.random().toString(36).slice(2, 5)}`,
    type: 'assistant',
    engine,
    author: curChild.slug,
    badge: curChild.delegatedRole ?? undefined,
    time: nowTimeStr(),
    text: replyText,
    metrics,
  };
  curChild.stream.push(assistantItem);
  curChild.delegatedStatus = 'done';
  curChild.projectState = 'ready';
  curChild.pendingQuestion = null;

  emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
    sessionId: sid,
    threadId: childThreadId,
    engine,
    kind: 'done',
    status: 'end_turn',
    author: curChild.slug,
    metrics,
  });

  if (curChild.parentThreadId) {
    const card = buildBrowserDelegationCard(curChild, {
      status: 'done',
      summary: `已完成「${promptText.slice(0, 48)}」，校验通过。`,
      elapsed: `${elapsedSec}s`,
      add: addLines,
      del: delLines,
      question: null,
      questionId: null,
    });
    upsertBrowserParentDelegationCard(curChild.parentThreadId, curChild, card);
    emitBrowserQuiescence(curChild.parentThreadId);

    // Non-blocking reactive parent wake-up when delegated child settles
    if (wakeParentOnComplete && !browserCancelThreads.has(curChild.parentThreadId)) {
      const parentId = curChild.parentThreadId;
      await new Promise((r) => setTimeout(r, 240));
      if (browserCancelThreads.has(parentId)) return;
      const stParent = loadBrowserState();
      const parent = stParent.projects.find((p) => p.id === parentId);
      if (parent) {
        const wakeReplyText = `已收到子线程 **@${curChild.slug}**（${curChild.delegatedRole || '子任务'}）的完成回报：${card.summary}（+${addLines} -${delLines}，耗时 ${elapsedSec}s）。你可以在右侧「子线程」面板继续追问或验收改动。`;
        const wakeMetrics = makeBrowserTurnMetrics(
          parent.acpEngine ?? 'AGY',
          Date.now() - 420,
          Date.now() - 260,
          wakeReplyText,
          null,
          null,
          parent.stream.filter((s) => s.type === 'assistant').length,
        );
        const wakeItem: StreamItem = {
          id: `a-wake-${curChild.id}-${Date.now()}`,
          type: 'assistant',
          engine: parent.acpEngine ?? 'AGY',
          author: ENGINE_META[parent.acpEngine ?? 'AGY']?.name ?? 'Keel',
          badge: '自动唤醒汇总',
          time: nowTimeStr(),
          text: wakeReplyText,
          metrics: wakeMetrics,
        };
        parent.stream.push(wakeItem);
        saveBrowserState();
        emitLocal('swarm:stream_item', { threadId: parentId, item: wakeItem });
      }
    }
  } else {
    saveBrowserState();
  }
}

/* ── Browser Preview Fallback State for External Extensions ── */
const browserExtensionMap = new Map<string, ExtensionDescriptor>();
const browserExtSettingsMap = new Map<string, Record<string, unknown>>();
const browserExtStorageMap = new Map<string, Record<string, unknown>>();

function mapLegacyExtensionToDescriptor(ext: KeelExtension): ExtensionDescriptor {
  const isBuiltin = ext.id === 'swarm-orchestrator' || ext.id.startsWith('builtin-');
  return {
    id: ext.id,
    name: ext.name,
    version: '1.0.0',
    category: ext.category,
    author: ext.author,
    desc: ext.desc,
    vendorLogo: ext.vendorLogo ?? null,
    sourceKind: isBuiltin ? 'builtin' : 'directory',
    manifestFormat: isBuiltin ? 'builtin' : 'toml_legacy',
    sourcePath: null,
    isSymlink: false,
    hasShadowedDirectory: false,
    bundleSha256: null,
    lastReloadedAt: null,
    installed: ext.installed,
    connected: ext.connected ?? null,
    panelEnabled: ext.panelEnabled ?? null,
    grantStatus: isBuiltin ? 'not_required' : 'granted',
    capabilityFingerprint: null,
    grantedCapabilities: [],
    approvedOrigins: [],
    pendingOrigins: [],
    secretProtection: 'unavailable',
    manifest: null,
    loadError: null,
  };
}

function listBrowserExtensionDescriptors(): ExtensionDescriptor[] {
  const st = loadBrowserState();
  const byId = new Map<string, ExtensionDescriptor>();
  for (const legacy of st.extensions) {
    byId.set(legacy.id, mapLegacyExtensionToDescriptor(legacy));
  }
  for (const [id, desc] of browserExtensionMap.entries()) {
    byId.set(id, structuredClone(desc));
  }
  return Array.from(byId.values());
}

function upsertBrowserExtensionDescriptor(desc: ExtensionDescriptor): void {
  browserExtensionMap.set(desc.id, structuredClone(desc));
}

function normalizePreviewOrigin(raw: string): string {
  const parsed = new URL(raw.trim());
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('ERR_INVALID_PARAMS: origin must be http:// or https://');
  }
  return parsed.origin.toLowerCase();
}

function handleBrowserExtHostCall(req: ExtHostCallRequest): ExtHostCallResponse {
  const target = listBrowserExtensionDescriptors().find((e) => e.id === req.extId);
  if (!target) {
    return {
      ok: false,
      requestId: req.requestId,
      error: { code: 'ERR_EXT_NOT_FOUND', message: `Extension not found: ${req.extId}` },
    };
  }
  if (!target.installed) {
    return {
      ok: false,
      requestId: req.requestId,
      error: { code: 'ERR_EXT_DISABLED', message: `Extension disabled: ${req.extId}` },
    };
  }
  if (target.grantStatus === 'grant_pending') {
    return {
      ok: false,
      requestId: req.requestId,
      error: { code: 'ERR_CAPABILITY_RECONSENT_REQUIRED', message: 'Extension capabilities require re-consent' },
    };
  }
  if (req.caller === 'panel' && (req.method.startsWith('secrets.') || req.method === 'network.fetch')) {
    return {
      ok: false,
      requestId: req.requestId,
      error: { code: 'ERR_CAPABILITY_DENIED', message: `Panel cannot invoke ${req.method}` },
    };
  }

  const params = (req.params && typeof req.params === 'object' ? req.params : {}) as Record<string, unknown>;
  const defaults: Record<string, unknown> = {};
  for (const item of target.manifest?.settings ?? []) {
    defaults[item.key] = item.default;
  }

  if (req.method === 'settings.get') {
    const merged = { ...defaults, ...(browserExtSettingsMap.get(req.extId) ?? {}) };
    if (typeof params.key === 'string' && params.key.length > 0) {
      return { ok: true, requestId: req.requestId, result: { value: merged[params.key] ?? null } };
    }
    return { ok: true, requestId: req.requestId, result: merged };
  }

  if (req.method === 'settings.set') {
    const key = typeof params.key === 'string' ? params.key : '';
    if (!key) {
      return {
        ok: false,
        requestId: req.requestId,
        error: { code: 'ERR_INVALID_PARAMS', message: 'key is required' },
      };
    }
    const prev = browserExtSettingsMap.get(req.extId) ?? {};
    const next = { ...prev, [key]: params.value };
    browserExtSettingsMap.set(req.extId, next);
    const merged = { ...defaults, ...next };
    let pendingOrigin: PendingOriginPrompt | undefined;
    const schema = target.manifest?.settings?.find((s) => s.key === key);
    if (schema?.format === 'http-origin' && typeof params.value === 'string' && params.value.trim()) {
      try {
        const origin = normalizePreviewOrigin(params.value);
        const alreadyApproved = target.approvedOrigins.some((o) => o.origin === origin);
        if (!alreadyApproved) {
          const netCap = target.manifest?.capabilities.find((c) => c.kind === 'network:http');
          const methods = netCap && netCap.kind === 'network:http' ? [...netCap.methods] : ['GET'];
          pendingOrigin = { settingKey: key, origin, methods };
          const updatedPending = [
            ...target.pendingOrigins.filter((p) => p.settingKey !== key),
            pendingOrigin,
          ];
          upsertBrowserExtensionDescriptor({ ...target, pendingOrigins: updatedPending });
          emitLocal<ExtOriginApprovalNeededEvent>('ext:origin_approval_needed', {
            extId: target.id,
            extName: target.name,
            origin,
            settingKey: key,
            methods,
          });
        }
      } catch {
        // invalid URL handled by UI validator
      }
    }
    emitLocal<ExtSettingsChangedEvent>('ext:settings_changed', {
      extId: target.id,
      key,
      settings: merged,
    });
    return {
      ok: true,
      requestId: req.requestId,
      result: pendingOrigin ? { ok: true, pendingOrigin } : { ok: true },
    };
  }

  if (req.method === 'storage.get') {
    const key = typeof params.key === 'string' ? params.key : '';
    const store = browserExtStorageMap.get(req.extId) ?? {};
    return { ok: true, requestId: req.requestId, result: { value: key in store ? store[key] : null } };
  }

  if (req.method === 'storage.set') {
    const key = typeof params.key === 'string' ? params.key : '';
    const store = { ...(browserExtStorageMap.get(req.extId) ?? {}), [key]: params.value };
    const totalBytes = new TextEncoder().encode(JSON.stringify(store)).byteLength;
    if (totalBytes > 524_288) {
      return {
        ok: false,
        requestId: req.requestId,
        error: { code: 'ERR_QUOTA_EXCEEDED', message: 'storage:own quota exceeded (512 KiB)' },
      };
    }
    browserExtStorageMap.set(req.extId, store);
    return { ok: true, requestId: req.requestId, result: { ok: true, totalBytes } };
  }

  if (req.method === 'storage.delete') {
    const key = typeof params.key === 'string' ? params.key : '';
    const store = { ...(browserExtStorageMap.get(req.extId) ?? {}) };
    delete store[key];
    browserExtStorageMap.set(req.extId, store);
    return { ok: true, requestId: req.requestId, result: { ok: true } };
  }

  if (req.method === 'secrets.protection') {
    return { ok: true, requestId: req.requestId, result: { protection: 'unavailable' } };
  }

  if (req.method === 'navigation.open') {
    const navTarget = typeof params.target === 'string' ? params.target.trim() : '';
    if (!/^keel:\/\/(todo|thread|ext)\/[A-Za-z0-9_.:#-]{1,128}$/.test(navTarget)) {
      return {
        ok: false,
        requestId: req.requestId,
        error: { code: 'ERR_INVALID_PARAMS', message: 'Unsupported navigation target' },
      };
    }
    emitLocal<ExtNavigateEvent>('ext:navigate', { extId: target.id, target: navTarget });
    return { ok: true, requestId: req.requestId, result: { ok: true } };
  }

  if (req.method === 'shell.openExternal') {
    if (!req.userGesture) {
      return {
        ok: false,
        requestId: req.requestId,
        error: { code: 'ERR_USER_GESTURE_REQUIRED', message: 'User gesture required' },
      };
    }
    const url = typeof params.url === 'string' ? params.url.trim() : '';
    if (!/^https?:\/\//i.test(url)) {
      return {
        ok: false,
        requestId: req.requestId,
        error: { code: 'ERR_INVALID_PARAMS', message: 'Only http:// and https:// URLs are allowed' },
      };
    }
    void openExternalUrl(url).catch(() => {});
    return { ok: true, requestId: req.requestId, result: { ok: true } };
  }

  return {
    ok: false,
    requestId: req.requestId,
    error: { code: 'ERR_INVALID_PARAMS', message: `Unsupported preview host method: ${req.method}` },
  };
}

/* ── Unified IPC Facade (Tauri v2 invoke + Browser Dev Fallback) ── */
export const ipc = {
  async bootstrapState(): Promise<BootstrapState> {
    if (isTauriRuntime()) {
      return invoke<BootstrapState>('bootstrap_state');
    }
    const st = loadBrowserState();
    return {
      repos: structuredClone(st.repos),
      projects: structuredClone(st.projects),
      globalAgents: structuredClone(st.globalAgents),
      extensions: structuredClone(st.extensions),
      settings: structuredClone(st.settings),
      engines: buildBrowserEngines(st.settings),
      mcpHub: {
        ...structuredClone(INITIAL_MCP_HUB),
        connectedSessions: browserSessions.size,
      },
    };
  },

  async getSettings(): Promise<AppSettings> {
    if (isTauriRuntime()) return invoke<AppSettings>('get_settings');
    return structuredClone(loadBrowserState().settings);
  },

  async updateSettings(settings: AppSettings): Promise<AppSettings> {
    if (isTauriRuntime()) return invoke<AppSettings>('update_settings', { settings });
    const st = loadBrowserState();
    st.settings = structuredClone(settings);
    saveBrowserState();
    return structuredClone(st.settings);
  },

  async listRepos(): Promise<RepoWorkspace[]> {
    if (isTauriRuntime()) return invoke<RepoWorkspace[]>('list_repos');
    return structuredClone(loadBrowserState().repos);
  },

  async addRepo(name: string, path: string): Promise<RepoWorkspace> {
    const resolvedPath = path.includes('/') ? path : `~/code/${path}`;
    if (isTauriRuntime()) return invoke<RepoWorkspace>('add_repo', { name, path: resolvedPath });
    const st = loadBrowserState();
    const id = name.toLowerCase().replace(/[^a-z0-9-_]+/g, '-') || `repo-${Date.now()}`;
    const existing = st.repos.find((r) => r.id === id);
    if (existing) return structuredClone(existing);
    const palette = ['var(--accent-signal)', 'var(--warn-ink)', 'var(--ok-ink)', 'var(--danger-ink)'];
    const created: RepoWorkspace = {
      id,
      short: name.charAt(0).toUpperCase() || 'R',
      name,
      path: resolvedPath,
      accent: palette[st.repos.length % palette.length],
      defaultBranch: 'main',
      firewall: false,
    };
    st.repos.push(created);
    saveBrowserState();
    return structuredClone(created);
  },

  async removeRepo(repoId: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('remove_repo', { repoId });
    const st = loadBrowserState();
    st.repos = st.repos.filter((r) => r.id !== repoId);
    saveBrowserState();
  },

  async setRepoFirewall(repoId: string, firewall: boolean): Promise<RepoWorkspace> {
    if (isTauriRuntime()) return invoke<RepoWorkspace>('set_repo_firewall', { repoId, firewall });
    const st = loadBrowserState();
    const repo = st.repos.find((r) => r.id === repoId);
    if (!repo) throw new Error(`Repo not found: ${repoId}`);
    repo.firewall = firewall;
    saveBrowserState();
    return structuredClone(repo);
  },

  async initLocalProject(req: InitLocalProjectRequest): Promise<RepoWorkspace> {
    if (isTauriRuntime()) return invoke<RepoWorkspace>('init_local_project', { req });
    const slug = req.slug.toLowerCase().replace(/[^a-z0-9-_]+/g, '-') || 'new-project';
    const parent = (req.parentDir || '~/code').replace(/\/+$/, '');
    return ipc.addRepo(slug, `${parent}/${slug}`);
  },

  async pickLocalDirectory(): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    try {
      const mod = await import('@tauri-apps/plugin-dialog');
      const selected = await mod.open({ directory: true, multiple: false, title: '选择本地项目目录' });
      return typeof selected === 'string' ? selected : null;
    } catch {
      return null;
    }
  },

  async pickExtensionDevDir(): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    try {
      const mod = await import('@tauri-apps/plugin-dialog');
      const selected = await mod.open({
        directory: true,
        multiple: false,
        title: '选择本地扩展开发目录',
      });
      return typeof selected === 'string' ? selected : null;
    } catch {
      return null;
    }
  },

  async pickExtensionArchive(): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    try {
      const mod = await import('@tauri-apps/plugin-dialog');
      const selected = await mod.open({
        directory: false,
        multiple: false,
        title: '导入 .keel-ext 离线扩展包',
        filters: [{ name: 'Keel 扩展包', extensions: ['keel-ext', 'zip'] }],
      });
      return typeof selected === 'string' ? selected : null;
    } catch {
      return null;
    }
  },

  async pickLocalAttachmentPaths(opts?: {
    kind?: 'file' | 'image';
    directory?: boolean;
    defaultPath?: string | null;
  }): Promise<string[]> {
    if (!isTauriRuntime()) return [];
    try {
      const mod = await import('@tauri-apps/plugin-dialog');
      const isImage = opts?.kind === 'image';
      const selected = await mod.open({
        multiple: true,
        directory: Boolean(opts?.directory),
        defaultPath: opts?.defaultPath || undefined,
        title: opts?.directory
          ? '选择要引用路径的目录'
          : isImage
          ? '选择本地图片'
          : '选择要引用路径的文件',
        filters: isImage
          ? [{ name: '图片', extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp'] }]
          : undefined,
      });
      if (!selected) return [];
      return Array.isArray(selected) ? selected : [selected];
    } catch {
      return [];
    }
  },

  async inspectLocalPaths(paths: string[]): Promise<PromptAttachment[]> {
    if (isTauriRuntime()) {
      try {
        return await invoke<PromptAttachment[]>('inspect_local_paths', { paths });
      } catch (err) {
        if (!String(err).includes('not found')) throw err;
        // Graceful fallback when frontend HMR is newer than the running --no-watch Rust host kernel
      }
    }
    const seen = new Set<string>();
    const out: PromptAttachment[] = [];
    for (const raw of paths) {
      const trimmed = raw.trim();
      if (!trimmed || seen.has(trimmed)) continue;
      seen.add(trimmed);
      const norm = trimmed.replace(/\\/g, '/');
      const name = norm.split('/').filter(Boolean).pop() || trimmed;
      const ext = name.includes('.') ? name.split('.').pop()!.toLowerCase() : '';
      const mimeMap: Record<string, string> = {
        png: 'image/png',
        jpg: 'image/jpeg',
        jpeg: 'image/jpeg',
        webp: 'image/webp',
        gif: 'image/gif',
        bmp: 'image/bmp',
      };
      const mimeType = mimeMap[ext] ?? null;
      const isDirectory = trimmed.endsWith('/') || (!name.includes('.') && !mimeType);
      out.push({
        id: `att-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        kind: mimeType ? 'image' : 'file',
        path: trimmed,
        name,
        mimeType,
        isDirectory,
      });
    }
    return out;
  },

  async savePastedImage(base64Data: string, mimeType: string): Promise<PromptAttachment> {
    if (isTauriRuntime()) {
      try {
        return await invoke<PromptAttachment>('save_pasted_image', { base64Data, mimeType });
      } catch (err) {
        if (String(err).includes('not found')) {
          throw new Error('当前 Rust 内核尚未重新编译（缺少 save_pasted_image），请重启 pnpm self:host 后再试');
        }
        throw err;
      }
    }
    const ext =
      mimeType === 'image/jpeg'
        ? 'jpg'
        : mimeType === 'image/webp'
        ? 'webp'
        : mimeType === 'image/gif'
        ? 'gif'
        : 'png';
    const name = `paste-${Date.now().toString().slice(-6)}.${ext}`;
    const previewDataUrl = base64Data.startsWith('data:')
      ? base64Data
      : `data:${mimeType || 'image/png'};base64,${base64Data}`;
    return {
      id: `att-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      kind: 'image',
      path: `~/.keel/attachments/${name}`,
      name,
      mimeType: mimeType || 'image/png',
      isDirectory: false,
      previewDataUrl,
    };
  },

  async readImagePreview(path: string): Promise<string | null> {
    if (!isTauriRuntime()) return null;
    try {
      return await invoke<string>('read_image_preview', { path });
    } catch {
      return null;
    }
  },

  async listThreads(): Promise<ProjectRun[]> {
    if (isTauriRuntime()) return invoke<ProjectRun[]>('list_threads');
    return structuredClone(loadBrowserState().projects);
  },

  async createThread(req: CreateThreadRequest): Promise<ProjectRun> {
    if (isTauriRuntime()) return invoke<ProjectRun>('create_thread', { req });
    const st = loadBrowserState();
    const fresh: ProjectRun = {
      id: req.id ?? `chat-${Date.now()}`,
      slug: req.slug,
      titleSource: req.titleSource ?? (req.slug === '新对话' ? 'default' : 'auto_seed'),
      repo: req.repo,
      threadSource: req.threadSource ?? 'user',
      delegatedAgentHandle: req.delegatedAgentHandle ?? null,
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
    st.projects = [fresh, ...st.projects];
    saveBrowserState();
    return structuredClone(fresh);
  },

  async saveThread(thread: ProjectRun): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('save_thread', { thread });
    const st = loadBrowserState();
    const idx = st.projects.findIndex((p) => p.id === thread.id);
    if (idx >= 0) st.projects[idx] = structuredClone(thread);
    else st.projects.unshift(structuredClone(thread));
    saveBrowserState();
  },

  async deleteThread(threadId: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('delete_thread', { threadId });
    const st = loadBrowserState();
    st.projects = st.projects.filter((p) => p.id !== threadId);
    saveBrowserState();
  },

  async appendStreamItem(threadId: string, item: StreamItem): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('append_stream_item', { threadId, item });
    const st = loadBrowserState();
    const p = st.projects.find((x) => x.id === threadId);
    if (p) {
      p.stream.push(structuredClone(item));
      saveBrowserState();
    }
  },

  async publishArtifact(threadId: string, artifact: LivingArtifact): Promise<LivingArtifact> {
    if (isTauriRuntime()) return invoke<LivingArtifact>('publish_artifact', { threadId, artifact });
    const st = loadBrowserState();
    const p = st.projects.find((x) => x.id === threadId);
    if (p) {
      const idx = p.artifacts.findIndex((a) => a.id === artifact.id);
      if (idx >= 0) p.artifacts[idx] = structuredClone(artifact);
      else p.artifacts.unshift(structuredClone(artifact));
      saveBrowserState();
    }
    emitLocal('swarm:artifact_published', { threadId, artifact });
    return structuredClone(artifact);
  },

  async openArtifactInBrowser(params: {
    title: string;
    format: 'html' | 'svg';
    source: string;
    isLightTheme?: boolean;
  }): Promise<string> {
    if (isTauriRuntime()) {
      return invoke<string>('open_artifact_in_browser', {
        title: params.title,
        format: params.format,
        source: params.source,
        isLightTheme: params.isLightTheme ?? true,
      });
    }
    if (typeof window === 'undefined' || typeof Blob === 'undefined') {
      throw new Error('当前环境不支持在外部浏览器打开预览');
    }
    const shellDoc = buildBrowserPreviewShellDoc({
      title: params.title,
      format: params.format,
      source: params.source,
      isLightTheme: params.isLightTheme ?? true,
    });
    const blob = new Blob([shellDoc], { type: 'text/html;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const opened = window.open('', '_blank');
    if (!opened) {
      URL.revokeObjectURL(url);
      throw new Error('浏览器拦截了新标签页弹窗，请允许弹出窗口后重试');
    }
    try {
      opened.opener = null;
    } catch {
      // Ignore read-only opener in restricted browser contexts
    }
    opened.location.replace(url);
    window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
    return url;
  },

  async resolveDecision(threadId: string, decisionId: string, optionId: string): Promise<ProjectRun | null> {
    if (isTauriRuntime()) return invoke<ProjectRun | null>('resolve_decision', { threadId, decisionId, optionId });
    const st = loadBrowserState();
    const p = st.projects.find((x) => x.id === threadId);
    if (!p) return null;
    p.projectState = 'ready';
    p.ambient = 'emerald';
    p.workers = p.workers.map((w) => ({ ...w, status: 'done' }));
    p.stream = p.stream.map((s) =>
      s.id === decisionId && s.type === 'product_decision' ? { ...s, resolved: optionId } : s,
    );
    saveBrowserState();
    return structuredClone(p);
  },

  async addInlineNote(threadId: string, note: InlineNote): Promise<InlineNote> {
    if (isTauriRuntime()) return invoke<InlineNote>('add_inline_note', { threadId, note });
    const st = loadBrowserState();
    const p = st.projects.find((x) => x.id === threadId);
    if (p) {
      p.notes.push(structuredClone(note));
      saveBrowserState();
    }
    return structuredClone(note);
  },

  async markNotesDispatched(threadId: string): Promise<number> {
    if (isTauriRuntime()) return invoke<number>('mark_notes_dispatched', { threadId });
    const st = loadBrowserState();
    const p = st.projects.find((x) => x.id === threadId);
    if (!p) return 0;
    let count = 0;
    p.notes = p.notes.map((n) => {
      if (!n.dispatched) {
        count += 1;
        return { ...n, dispatched: true };
      }
      return n;
    });
    saveBrowserState();
    return count;
  },

  async listGlobalAgents(): Promise<GlobalAgent[]> {
    if (isTauriRuntime()) return invoke<GlobalAgent[]>('list_global_agents');
    return structuredClone(loadBrowserState().globalAgents);
  },

  async createGlobalAgent(req: CreateGlobalAgentRequest): Promise<GlobalAgent> {
    if (isTauriRuntime()) return invoke<GlobalAgent>('create_global_agent', { req });
    const st = loadBrowserState();
    const handle = req.handle.startsWith('@') ? req.handle : `@${req.handle}`;
    const scope = req.memoryScope ?? 'project';
    const created: GlobalAgent = {
      id: `agent-${Date.now()}`,
      handle,
      name: req.name,
      engine: req.engine,
      role: req.role,
      instructions: req.instructions,
      autoTrigger: req.autoTrigger ?? null,
      skills: [...req.skills],
      globalMemoryEnabled: req.globalMemoryEnabled ?? scope === 'global',
      memoryScope: scope,
      memoryProjects: req.memoryProjects ?? 'all',
      memoryItems: [],
    };
    st.globalAgents = [created, ...st.globalAgents];
    saveBrowserState();
    return structuredClone(created);
  },

  async updateGlobalAgent(req: UpdateGlobalAgentRequest): Promise<GlobalAgent> {
    if (isTauriRuntime()) return invoke<GlobalAgent>('update_global_agent', { req });
    const st = loadBrowserState();
    const idx = st.globalAgents.findIndex((a) => a.id === req.id);
    if (idx < 0) throw new Error(`Agent not found: ${req.id}`);
    const cur = st.globalAgents[idx];
    const nextScope = req.memoryScope ?? cur.memoryScope;
    const nextGlobalEnabled =
      req.memoryScope !== undefined
        ? req.memoryScope === 'global'
        : req.globalMemoryEnabled ?? cur.globalMemoryEnabled;
    const updated: GlobalAgent = {
      ...cur,
      name: req.name ?? cur.name,
      engine: req.engine ?? cur.engine,
      role: req.role ?? cur.role,
      instructions: req.instructions ?? cur.instructions,
      autoTrigger: req.clearAutoTrigger ? null : req.autoTrigger !== undefined ? req.autoTrigger : cur.autoTrigger,
      skills: req.skills ?? cur.skills,
      globalMemoryEnabled: nextGlobalEnabled,
      memoryScope: nextScope,
      memoryProjects: req.memoryProjects ?? cur.memoryProjects,
    };
    st.globalAgents[idx] = updated;
    saveBrowserState();
    return structuredClone(updated);
  },

  async deleteGlobalAgent(agentId: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('delete_global_agent', { agentId });
    const st = loadBrowserState();
    st.globalAgents = st.globalAgents.filter((a) => a.id !== agentId);
    saveBrowserState();
  },

  async queryMemories(req: MemoryQueryRequest): Promise<AgentMemoryItem[]> {
    if (isTauriRuntime()) return invoke<AgentMemoryItem[]>('query_memories', { req });
    const st = loadBrowserState();
    const all = st.globalAgents.flatMap((a) => a.memoryItems.map((m) => ({ ...m, agentId: m.agentId ?? a.id })));
    const q = (req.query ?? '').trim().toLowerCase();
    const filtered = all.filter((m) => {
      if (req.agentId && m.agentId !== req.agentId) return false;
      if (req.tier && m.tier !== req.tier) return false;
      if (req.repo && !req.includeCrossProject) {
        if (m.tier === 'L3' && m.sourceRepo && m.sourceRepo !== req.repo) return false;
      }
      if (q) {
        const hay = `${m.scope} ${m.text} ${(m.tags ?? []).join(' ')} ${m.sourceRepo ?? ''} ${m.targetRepo ?? ''}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    return structuredClone(req.limit ? filtered.slice(0, req.limit) : filtered);
  },

  async upsertMemory(req: MemoryUpsertRequest): Promise<AgentMemoryItem> {
    if (isTauriRuntime()) return invoke<AgentMemoryItem>('upsert_memory', { req });
    const st = loadBrowserState();
    const now = new Date().toISOString();
    const item: AgentMemoryItem = {
      id: req.id ?? `mem-${Date.now()}`,
      agentId: req.agentId ?? null,
      tier: req.tier,
      scope: req.scope,
      text: req.text,
      tags: req.tags ?? [],
      sourceRepo: req.sourceRepo ?? null,
      targetRepo: req.targetRepo ?? null,
      enabled: req.enabled ?? true,
      updatedAt: now,
    };
    const agent = st.globalAgents.find((a) => a.id === req.agentId) ?? st.globalAgents[0];
    if (agent) {
      const idx = agent.memoryItems.findIndex((m) => m.id === item.id);
      if (idx >= 0) agent.memoryItems[idx] = item;
      else agent.memoryItems.unshift(item);
    }
    saveBrowserState();
    return structuredClone(item);
  },

  async deleteMemory(memoryId: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('delete_memory', { memoryId });
    const st = loadBrowserState();
    st.globalAgents = st.globalAgents.map((a) => ({
      ...a,
      memoryItems: a.memoryItems.filter((m) => m.id !== memoryId),
    }));
    saveBrowserState();
  },

  async toggleMemory(memoryId: string, enabled: boolean): Promise<AgentMemoryItem> {
    if (isTauriRuntime()) return invoke<AgentMemoryItem>('toggle_memory', { memoryId, enabled });
    const st = loadBrowserState();
    let found: AgentMemoryItem | null = null;
    st.globalAgents = st.globalAgents.map((a) => ({
      ...a,
      memoryItems: a.memoryItems.map((m) => {
        if (m.id === memoryId) {
          found = { ...m, enabled };
          return found;
        }
        return m;
      }),
    }));
    saveBrowserState();
    if (!found) throw new Error(`Memory not found: ${memoryId}`);
    return structuredClone(found);
  },

  async listExtensions(): Promise<KeelExtension[]> {
    if (isTauriRuntime()) return invoke<KeelExtension[]>('list_extensions');
    return structuredClone(loadBrowserState().extensions);
  },

  async toggleExtensionInstall(extId: string, installed: boolean): Promise<KeelExtension> {
    if (isTauriRuntime()) return invoke<KeelExtension>('toggle_extension_install', { extId, installed });
    const st = loadBrowserState();
    const ext = st.extensions.find((e) => e.id === extId);
    if (!ext) throw new Error(`Extension not found: ${extId}`);
    ext.installed = installed;
    saveBrowserState();
    return structuredClone(ext);
  },

  async toggleExtensionConnect(extId: string, connected: boolean): Promise<KeelExtension> {
    if (isTauriRuntime()) return invoke<KeelExtension>('toggle_extension_connect', { extId, connected });
    const st = loadBrowserState();
    const ext = st.extensions.find((e) => e.id === extId);
    if (!ext) throw new Error(`Extension not found: ${extId}`);
    ext.installed = true;
    ext.connected = connected;
    saveBrowserState();
    return structuredClone(ext);
  },

  async extList(): Promise<ExtensionDescriptor[]> {
    if (isTauriRuntime()) {
      try {
        return await invoke<ExtensionDescriptor[]>('ext_list');
      } catch (err) {
        if (!/command\s+ext_list\s+not\s+found/i.test(String(err))) throw err;
        const legacy = await invoke<KeelExtension[]>('list_extensions');
        return legacy.map(mapLegacyExtensionToDescriptor);
      }
    }
    return listBrowserExtensionDescriptors();
  },

  async extToggle(req: ExtToggleRequest): Promise<ExtensionDescriptor> {
    if (isTauriRuntime()) {
      return invoke<ExtensionDescriptor>('ext_toggle', { req });
    }
    const list = listBrowserExtensionDescriptors();
    const target = list.find((item) => item.id === req.extId);
    if (!target) throw new Error(`ERR_EXT_NOT_FOUND: ${req.extId}`);
    if (
      req.installed &&
      target.sourceKind !== 'builtin' &&
      target.grantStatus === 'grant_pending' &&
      !req.approveCapabilities
    ) {
      throw new Error('ERR_CAPABILITY_RECONSENT_REQUIRED');
    }
    const next: ExtensionDescriptor = {
      ...target,
      installed: req.installed,
      grantStatus:
        req.installed && req.approveCapabilities && target.sourceKind !== 'builtin'
          ? 'granted'
          : target.grantStatus,
      grantedCapabilities:
        req.installed && req.approveCapabilities && target.manifest
          ? structuredClone(target.manifest.capabilities)
          : target.grantedCapabilities,
    };
    upsertBrowserExtensionDescriptor(next);
    const st = loadBrowserState();
    const legacy = st.extensions.find((e) => e.id === req.extId);
    if (legacy) {
      legacy.installed = req.installed;
      saveBrowserState();
    }
    emitLocal<ExtRegistryUpdatedEvent>('ext:registry_updated', {
      extId: next.id,
      installed: next.installed,
      sourceKind: next.sourceKind,
    });
    return structuredClone(next);
  },

  async extLinkDevDir(path: string): Promise<ExtensionDescriptor> {
    if (isTauriRuntime()) {
      return invoke<ExtensionDescriptor>('ext_link_dev_dir', { path });
    }
    const cleanPath = path.trim().replace(/\/+$/, '');
    if (!cleanPath) throw new Error('ERR_INVALID_PARAMS: path is required');
    const tail = cleanPath.split(/[\\/]/).filter(Boolean).pop() || 'dev-extension';
    const safeId = tail
      .toLowerCase()
      .replace(/[^a-z0-9-]+/g, '-')
      .replace(/^-+|-+$/g, '') || 'dev-ext';
    const descriptor: ExtensionDescriptor = {
      id: safeId.length >= 2 ? safeId : `ext-${safeId}`,
      name: tail,
      version: '0.1.0-dev',
      category: 'ADE 扩展',
      author: 'local',
      desc: '浏览器预览态本地开发链接扩展',
      vendorLogo: null,
      sourceKind: 'local_link',
      manifestFormat: 'bundle_v1',
      sourcePath: cleanPath,
      isSymlink: false,
      hasShadowedDirectory: false,
      bundleSha256: `preview-${Date.now().toString(16)}`,
      lastReloadedAt: new Date().toISOString(),
      installed: false,
      connected: null,
      panelEnabled: true,
      grantStatus: 'grant_pending',
      capabilityFingerprint: `preview-fp-${safeId}`,
      grantedCapabilities: [],
      approvedOrigins: [],
      pendingOrigins: [],
      secretProtection: 'unavailable',
      manifest: {
        manifestVersion: 1,
        id: safeId.length >= 2 ? safeId : `ext-${safeId}`,
        name: tail,
        version: '0.1.0-dev',
        execution: 'web-worker',
        entry: { panel: 'panel/index.html' },
        stageTab: { title: tail, icon: 'blocks' },
        capabilities: [{ kind: 'settings:own' }, { kind: 'storage:own' }],
      },
      loadError: null,
    };
    upsertBrowserExtensionDescriptor(descriptor);
    emitLocal<ExtRegistryUpdatedEvent>('ext:registry_updated', {
      extId: descriptor.id,
      installed: descriptor.installed,
      sourceKind: descriptor.sourceKind,
    });
    return structuredClone(descriptor);
  },

  async extInstallArchive(archivePath: string): Promise<ExtensionDescriptor> {
    if (isTauriRuntime()) {
      return invoke<ExtensionDescriptor>('ext_install_archive', { archivePath });
    }
    const cleanPath = archivePath.trim();
    if (!cleanPath) throw new Error('ERR_ARCHIVE_INVALID: archivePath is required');
    const fileName = cleanPath.split(/[\\/]/).filter(Boolean).pop() || 'ext-archive.keel-ext';
    const stem = fileName.replace(/\.(keel-ext|zip)$/i, '') || 'archive-ext';
    const safeId = stem
      .toLowerCase()
      .replace(/[^a-z0-9-]+/g, '-')
      .replace(/^-+|-+$/g, '') || 'archive-ext';
    const id = safeId.length >= 2 ? safeId : `ext-${safeId}`;
    const existing = listBrowserExtensionDescriptors().find((e) => e.id === id);
    if (existing?.sourceKind === 'local_link') {
      throw new Error('ERR_CONFLICT_LOCAL_LINK: 请先解除开发目录链接再导入正式包');
    }
    const descriptor: ExtensionDescriptor = {
      id,
      name: stem,
      version: '1.0.0',
      category: 'ADE 扩展',
      author: 'archive',
      desc: '浏览器预览态离线包扩展',
      vendorLogo: null,
      sourceKind: 'archive',
      manifestFormat: 'bundle_v1',
      sourcePath: `~/.keel/extensions/${id}`,
      isSymlink: false,
      hasShadowedDirectory: false,
      bundleSha256: `archive-${Date.now().toString(16)}`,
      lastReloadedAt: new Date().toISOString(),
      installed: false,
      connected: null,
      panelEnabled: true,
      grantStatus: 'grant_pending',
      capabilityFingerprint: `archive-fp-${id}`,
      grantedCapabilities: [],
      approvedOrigins: [],
      pendingOrigins: [],
      secretProtection: 'unavailable',
      manifest: {
        manifestVersion: 1,
        id,
        name: stem,
        version: '1.0.0',
        execution: 'web-worker',
        entry: { panel: 'panel/index.html' },
        stageTab: { title: stem, icon: 'blocks' },
        capabilities: [{ kind: 'settings:own' }],
      },
      loadError: null,
    };
    upsertBrowserExtensionDescriptor(descriptor);
    emitLocal<ExtRegistryUpdatedEvent>('ext:registry_updated', {
      extId: descriptor.id,
      installed: descriptor.installed,
      sourceKind: descriptor.sourceKind,
    });
    return structuredClone(descriptor);
  },

  async extReload(extId: string): Promise<ExtReloadResult> {
    if (isTauriRuntime()) {
      return invoke<ExtReloadResult>('ext_reload', { extId });
    }
    const target = listBrowserExtensionDescriptors().find((e) => e.id === extId);
    if (!target) throw new Error(`ERR_EXT_NOT_FOUND: ${extId}`);
    const nextSha = `reload-${Date.now().toString(16)}`;
    const updated: ExtensionDescriptor = {
      ...target,
      bundleSha256: nextSha,
      lastReloadedAt: new Date().toISOString(),
    };
    upsertBrowserExtensionDescriptor(updated);
    emitLocal<ExtReloadedEvent>('ext:reloaded', {
      extId: updated.id,
      version: updated.version,
      bundleSha256: nextSha,
      reconsentRequired: false,
    });
    return {
      descriptor: structuredClone(updated),
      bundleChanged: true,
      reconsentRequired: false,
      previousCapabilities: structuredClone(updated.grantedCapabilities),
    };
  },

  async extRemove(req: ExtRemoveRequest): Promise<ExtRemoveResult> {
    if (isTauriRuntime()) {
      return invoke<ExtRemoveResult>('ext_remove', { req });
    }
    const list = listBrowserExtensionDescriptors();
    const target = list.find((e) => e.id === req.extId);
    if (!target) throw new Error(`ERR_EXT_NOT_FOUND: ${req.extId}`);
    if (target.sourceKind === 'builtin') {
      throw new Error('ERR_BUILTIN_IMMUTABLE: 官方内置扩展不可移除');
    }
    browserExtensionMap.delete(req.extId);
    if (req.purgeDataAndSecrets) {
      browserExtSettingsMap.delete(req.extId);
      browserExtStorageMap.delete(req.extId);
    }
    emitLocal<ExtRemovedEvent>('ext:removed', {
      extId: req.extId,
      removedSourceKind: target.sourceKind,
      hasFallback: false,
    });
    return {
      extId: req.extId,
      removedSourceKind: target.sourceKind,
      filesDeleted: target.sourceKind !== 'local_link',
      dataPurged: Boolean(req.purgeDataAndSecrets),
      fallbackDescriptor: null,
    };
  },

  async extApproveOrigin(req: ExtApproveOriginRequest): Promise<ExtensionGrantRecord> {
    if (isTauriRuntime()) {
      return invoke<ExtensionGrantRecord>('ext_approve_origin', { req });
    }
    const target = listBrowserExtensionDescriptors().find((e) => e.id === req.extId);
    if (!target) throw new Error(`ERR_EXT_NOT_FOUND: ${req.extId}`);
    const normalizedOrigin = normalizePreviewOrigin(req.origin);
    const now = new Date().toISOString();
    let approvedOrigins: ApprovedOriginEntry[];
    if (req.revoke) {
      approvedOrigins = target.approvedOrigins.filter((entry) => entry.origin !== normalizedOrigin);
    } else {
      const nextEntry: ApprovedOriginEntry = {
        origin: normalizedOrigin,
        methods: req.methods?.length ? [...req.methods] : ['GET'],
        settingKey: req.settingKey ?? null,
        approvedAt: now,
      };
      approvedOrigins = [
        ...target.approvedOrigins.filter((entry) => entry.origin !== normalizedOrigin),
        nextEntry,
      ];
    }
    const pendingOrigins = target.pendingOrigins.filter((p) => p.origin !== normalizedOrigin);
    upsertBrowserExtensionDescriptor({ ...target, approvedOrigins, pendingOrigins });
    emitLocal<ExtGrantsUpdatedEvent>('ext:grants_updated', {
      extId: target.id,
      approvedOrigins,
    });
    return {
      extId: target.id,
      capabilityFingerprint: target.capabilityFingerprint ?? '',
      approvedOrigins,
      updatedAt: now,
    };
  },

  async extReadBundle(req: ExtReadBundleRequest): Promise<ExtBundlePayload> {
    if (isTauriRuntime()) {
      return invoke<ExtBundlePayload>('ext_read_bundle', { req });
    }
    const target = listBrowserExtensionDescriptors().find((e) => e.id === req.extId);
    if (!target) throw new Error(`ERR_EXT_NOT_FOUND: ${req.extId}`);
    if (!target.installed) throw new Error('ERR_EXT_DISABLED');
    if (target.grantStatus === 'grant_pending') {
      throw new Error('ERR_CAPABILITY_RECONSENT_REQUIRED');
    }
    if (req.target === 'panel') {
      const safeName = target.name
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;');
      return {
        extId: target.id,
        version: target.version,
        target: 'panel',
        entryPath: target.manifest?.entry.panel ?? 'panel/index.html',
        content: `<!doctype html><html><body style="font-family:var(--font-sans,sans-serif);color:var(--ink-primary,#111);background:var(--surface-panel,#fff);padding:16px;"><h3>${safeName}</h3><p>Browser preview sandbox panel</p></body></html>`,
        mimeType: 'text/html',
        sha256: target.bundleSha256 ?? 'preview-panel',
      };
    }
    return {
      extId: target.id,
      version: target.version,
      target: 'worker',
      entryPath: target.manifest?.entry.worker ?? 'worker.js',
      content: `self.postMessage({ channel: 'keel-ext-worker-v1', kind: 'worker.ready' });`,
      mimeType: 'application/javascript',
      sha256: target.bundleSha256 ?? 'preview-worker',
    };
  },

  async extHostCall(req: ExtHostCallRequest): Promise<ExtHostCallResponse> {
    if (isTauriRuntime()) {
      return invoke<ExtHostCallResponse>('ext_host_call', { req });
    }
    return handleBrowserExtHostCall(req);
  },

  async worktreeList(repoPath: string): Promise<WorktreeInfo[]> {
    if (isTauriRuntime()) return invoke<WorktreeInfo[]>('worktree_list', { repoPath });
    return [
      { path: repoPath, branch: 'main', head: 'HEAD', isMain: true, locked: false },
    ];
  },

  async worktreeCreate(repoPath: string, branch: string, baseRef?: string): Promise<WorktreeInfo> {
    if (isTauriRuntime()) return invoke<WorktreeInfo>('worktree_create', { repoPath, branch, baseRef });
    const safe = branch.replace(/[^a-zA-Z0-9_-]+/g, '-');
    return {
      path: `${repoPath}/.keel-worktrees/${safe}`,
      branch,
      head: baseRef ?? 'HEAD',
      isMain: false,
      locked: false,
    };
  },

  async worktreeRemove(repoPath: string, worktreePath: string, force = false): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('worktree_remove', { repoPath, worktreePath, force });
  },

  async gitDiffSummary(repoPath: string): Promise<GitDiffResponse> {
    if (isTauriRuntime()) return invoke<GitDiffResponse>('git_diff_summary', { repoPath });
    const st = loadBrowserState();
    const matching = st.projects.find((p) => p.files.length > 0);
    const files = matching?.files ?? [];
    return {
      files: structuredClone(files),
      totalAdd: files.reduce((acc, f) => acc + f.add, 0),
      totalDel: files.reduce((acc, f) => acc + f.del, 0),
      branch: 'main',
      isDirty: files.length > 0,
      repoPath,
    };
  },

  async gitCreatePr(req: CreatePrRequest): Promise<CreatePrResponse> {
    if (isTauriRuntime()) return invoke<CreatePrResponse>('git_create_pr', { req });
    const prNumber = 43 + Math.floor(Math.random() * 10);
    return {
      prNumber,
      url: `https://github.com/keel-dev/keel/pull/${prNumber}`,
      commandOutput: `[browser-dev] simulated gh pr create --title "${req.title}" -> #${prNumber}`,
      simulated: true,
    };
  },

  async openInEditor(path: string, editor: string): Promise<string> {
    if (isTauriRuntime()) return invoke<string>('open_in_editor', { path, editor });
    return `已在 ${editor} 中打开`;
  },

  async readLocalFile(path: string, baseDir?: string | null): Promise<LocalFilePreviewResponse> {
    if (isTauriRuntime()) {
      return invoke<LocalFilePreviewResponse>('read_local_file', {
        path,
        baseDir: baseDir ?? null,
      });
    }
    const clean = path.replace(/^file:\/\//i, '').split('#')[0];
    const parts = clean.split('/').filter(Boolean);
    const name = parts[parts.length - 1] || clean;
    const ext = name.includes('.') ? name.split('.').pop()!.toLowerCase() : '';
    const isMd = ['md', 'markdown', 'mdx'].includes(ext);
    return {
      path: clean,
      name,
      ext,
      kind: isMd ? 'markdown' : 'code',
      content: isMd
        ? `# ${name}\n\n浏览器开发预览模式无法直接读取本机文件系统。\n\n文件路径：\`${clean}\``
        : `// 浏览器开发预览模式无法直接读取本机文件\n// 路径：${clean}\n`,
      entries: [],
      size: 0,
      lineCount: 3,
      truncated: false,
      startLine: null,
      endLine: null,
    };
  },

  async getStarterPrompts(req: GetStarterPromptsRequest): Promise<StarterPromptsResponse> {
    if (isTauriRuntime()) {
      return invoke<StarterPromptsResponse>('get_starter_prompts', { req });
    }
    const st = loadBrowserState();
    const limit = Math.max(1, Math.min(6, req.limit ?? 4));
    const seed = req.seed ?? 0;
    const excluded = new Set(req.excludeIds ?? []);
    const candidates: StarterPromptItem[] = [];

    const repoObj = st.repos.find((r) => r.id === req.repoId);
    const repoName = repoObj?.name ?? req.repoId;
    const isGlobal = !req.repoId || req.repoId === '__global__';

    if (req.botId) {
      candidates.push(
        {
          id: `web:bot:exec:${req.botId}`,
          tag: '执行',
          title: '按职责立刻做一次只读巡检并汇报要点',
          meta: '立即触发',
          action: 'send_prompt',
          prompt: '请按照你的专属职责立刻执行一次只读检查，并按优先级输出简明结果与建议。',
          category: 'bot_exec',
          score: 88,
        },
        {
          id: `web:bot:tune:${req.botId}`,
          tag: '调优',
          title: '打磨职责边界、关注重点与输出模板',
          action: 'send_prompt',
          prompt: '请复述你当前的职责边界与默认输出格式，我们一起优化成更低噪音的版本。',
          category: 'bot_tune',
          score: 74,
        },
        {
          id: `web:bot:top3:${req.botId}`,
          tag: '优先',
          title: '列出你最建议我优先处理的 3 件事',
          meta: '只读',
          action: 'send_prompt',
          prompt: '先不要修改任何内容，只列出你最建议我当前优先处理的 3 件事及理由。',
          category: 'bot_readonly',
          score: 68,
        },
      );
    } else if (isGlobal) {
      if (req.readyEngineCount === 0) {
        candidates.push({
          id: 'web:global:providers',
          tag: '供应商',
          title: '配置本机可用 AI 供应商以开始对话',
          meta: '尚未就绪',
          action: 'open_settings_providers',
          category: 'setup',
          score: 100,
        });
      }
      if (st.repos.length === 0) {
        candidates.push({
          id: 'web:global:first-repo',
          tag: '项目',
          title: '打开一个本地代码仓库开始工作',
          action: 'open_repo_modal',
          category: 'setup_repo',
          score: 98,
        });
      }
      st.repos.slice(0, 3).forEach((r, idx) => {
        candidates.push({
          id: `web:global:repo:${r.id}`,
          tag: r.name.slice(0, 10),
          title: `进入 ${r.name} 审查近期改动与待收尾项`,
          meta: r.defaultBranch ?? 'main',
          action: 'send_prompt',
          prompt: `请检查 ${r.name} 当前的改动与最近提交，总结工作进度并指出潜在风险。`,
          targetRepoId: r.id,
          category: 'repo_activity',
          score: 86 - idx * 4,
        });
      });
      const recentThreads = st.projects.filter(
        (p) => p.stream.length > 0 && p.slug.trim() && p.slug.trim() !== '新对话',
      );
      if (recentThreads[0]) {
        candidates.push({
          id: `web:global:thread:${recentThreads[0].id}`,
          tag: '回到',
          title: `继续对话「${recentThreads[0].slug.slice(0, 24)}」`,
          action: 'open_thread',
          targetRepoId: recentThreads[0].repo,
          targetThreadId: recentThreads[0].id,
          category: 'recent_thread',
          score: 72,
        });
      }
      candidates.push(
        {
          id: 'web:global:design',
          tag: '推演',
          title: '一起推演一个新功能的技术方案与取舍',
          action: 'send_prompt',
          prompt: '我想快速推演一个技术方案。请先让我简述背景和约束，然后帮我对比 2–3 种方案的利弊。',
          category: 'time_workflow',
          score: 58,
        },
        {
          id: 'web:global:debug',
          tag: '排障',
          title: '粘贴报错堆栈或日志，快速定位根因',
          meta: '填充模板',
          action: 'fill_composer',
          prompt: '帮我分析这个报错的根因并给出修复方案：\n\n',
          category: 'debug',
          score: 52,
        },
        {
          id: 'web:global:script',
          tag: '脚本',
          title: '写一段一次性自动化脚本处理重复工作',
          meta: '填充模板',
          action: 'fill_composer',
          prompt: '帮我写一个简洁可靠的本地脚本来完成这件事：',
          category: 'script',
          score: 48,
        },
      );
    } else {
      const repoThreads = st.projects.filter(
        (p) => p.repo === req.repoId && p.stream.length > 0 && p.slug.trim() !== '新对话',
      );
      if (repoThreads[0]) {
        candidates.push({
          id: `web:repo:continue:${repoThreads[0].id}`,
          tag: '延续',
          title: `围绕近期「${repoThreads[0].slug.slice(0, 22)}」检查进度与下一步`,
          action: 'send_prompt',
          prompt: `结合仓库近期围绕「${repoThreads[0].slug}」的相关改动，请检查目前实现状态并规划下一步优化。`,
          category: 'recent_thread',
          score: 82,
        });
      }
      candidates.push(
        {
          id: `web:repo:review:${req.repoId}`,
          tag: '审查',
          title: `审查 ${repoName} 近期代码改动与边界风险`,
          meta: repoObj?.defaultBranch ?? 'main',
          action: 'send_prompt',
          prompt: '请结合 git diff 审查当前仓库的未提交改动，指出潜在 bug、边界条件与回归风险。',
          category: 'git_dirty_review',
          score: 86,
        },
        {
          id: `web:repo:test:${req.repoId}`,
          tag: '测试',
          title: `为 ${repoName} 核心改动补充单元/回归测试`,
          action: 'send_prompt',
          prompt: '请查看当前仓库核心改动，为关键逻辑补充针对性的单元测试并运行验证。',
          category: 'git_dirty_test',
          score: 74,
        },
        {
          id: `web:repo:perf:${req.repoId}`,
          tag: '性能',
          title: `排查 ${repoName} 关键路径的性能与资源开销`,
          action: 'send_prompt',
          prompt: `请结合 ${repoName} 的核心路径，排查可能的性能瓶颈或资源开销，按性价比给出优化建议。`,
          category: 'performance',
          score: 64,
        },
        {
          id: `web:repo:robust:${req.repoId}`,
          tag: '健壮',
          title: `巡检 ${repoName} 的错误处理与边界校验`,
          action: 'send_prompt',
          prompt: `请对 ${repoName} 的关键入口和状态流转做一次轻量健壮性巡检，列出高优先级隐患。`,
          category: 'robustness',
          score: 58,
        },
        {
          id: `web:repo:arch:${req.repoId}`,
          tag: '架构',
          title: `梳理 ${repoName} 核心模块边界、入口与数据流`,
          action: 'send_prompt',
          prompt: `请快速梳理 ${repoName} 的目录结构、核心入口与构建测试命令。`,
          category: 'architecture',
          score: repoThreads.length === 0 ? 78 : 46,
        },
        {
          id: 'web:repo:swarm',
          tag: '/swarm',
          title: `拆分子任务并用多智能体并行推进 ${repoName}`,
          meta: '填充指令',
          action: 'fill_composer',
          prompt: '/swarm ',
          category: 'swarm',
          score: 48,
        },
      );
    }

    const hashStr = (s: string) => {
      let h = 2166136261;
      for (let i = 0; i < s.length; i += 1) {
        h ^= s.charCodeAt(i);
        h = Math.imul(h, 16777619);
      }
      return (h >>> 0) % 15;
    };

    const ranked = candidates
      .map((item) => {
        let eff = item.score;
        if (excluded.has(item.id)) eff -= 36;
        if (seed > 0 && item.score < 95) eff += hashStr(`${seed}:${item.id}`);
        return { eff, item };
      })
      .sort((a, b) => b.eff - a.eff)
      .map((x) => x.item);

    return {
      contextHint: req.botId
        ? '实时 Bot 上下文'
        : isGlobal
        ? `${st.repos.length} 个本地仓库`
        : repoObj?.defaultBranch ?? null,
      items: ranked.slice(0, limit),
      totalCandidates: candidates.length,
      generatedAt: new Date().toISOString(),
    };
  },

  async ptySpawn(req: PtySpawnRequest): Promise<PtyInfo> {
    if (isTauriRuntime()) return invoke<PtyInfo>('pty_spawn', { req });
    const info: PtyInfo = {
      sessionKey: req.sessionKey,
      cwd: req.cwd,
      shell: req.shell ?? '/bin/zsh',
      alive: true,
    };
    browserPtys.set(req.sessionKey, info);
    setTimeout(() => {
      emitLocal<PtyOutputEvent>('pty:output', {
        sessionKey: req.sessionKey,
        data: `终端已就绪\n`,
      });
    }, 40);
    return info;
  },

  async ptyWrite(sessionKey: string, data: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('pty_write', { sessionKey, data });
    const cmd = data.trim();
    if (!cmd) return;
    setTimeout(() => {
      let out = '';
      if (cmd === 'git status' || cmd === 'git status -sb') {
        out = '## main...origin/main\n M src/App.tsx\n';
      } else if (cmd.startsWith('cargo test')) {
        out = '42 passed; 0 failed (1.4s)\n';
      } else if (cmd === 'ls') {
        out = 'README.md  package.json  src  src-tauri\n';
      } else {
        out = `exit 0\n`;
      }
      emitLocal<PtyOutputEvent>('pty:output', { sessionKey, data: out });
    }, 60);
  },

  async ptyResize(sessionKey: string, cols: number, rows: number): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('pty_resize', { sessionKey, cols, rows });
  },

  async ptyKill(sessionKey: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('pty_kill', { sessionKey });
    browserPtys.delete(sessionKey);
    emitLocal<PtyExitEvent>('pty:exit', { sessionKey, exitCode: 0 });
  },

  async ptySnapshot(sessionKey: string): Promise<string | null> {
    if (isTauriRuntime()) return invoke<string | null>('pty_snapshot', { sessionKey });
    return null;
  },

  async ptyList(): Promise<PtyInfo[]> {
    if (isTauriRuntime()) return invoke<PtyInfo[]>('pty_list');
    return Array.from(browserPtys.values());
  },

  async probeEngines(): Promise<EngineInfo[]> {
    if (isTauriRuntime()) return invoke<EngineInfo[]>('probe_engines');
    return buildBrowserEngines(loadBrowserState().settings);
  },

  async testAcpEngine(req: AcpTestRequest): Promise<AcpTestResult> {
    if (isTauriRuntime()) return invoke<AcpTestResult>('test_acp_engine', { req });
    return {
      ok: false,
      command: req.command ?? req.engineId ?? '',
      args: req.args ?? [],
      latencyMs: 0,
      protocolVersion: null,
      agentName: null,
      agentVersion: null,
      supportsHttpMcp: false,
      supportsLoadSession: false,
      authMethods: [],
      error: '请在 Keel 桌面客户端（pnpm tauri dev）中测试本地 ACP 进程握手。',
      stderr: null,
    };
  },

  async getAcpConfigOptions(
    engine: EngineId,
    threadId?: string | null,
    cwd?: string | null,
    refresh?: boolean,
  ): Promise<AcpEngineConfigState> {
    if (isTauriRuntime()) {
      return invoke<AcpEngineConfigState>('get_acp_config_options', {
        engine,
        threadId: threadId ?? null,
        cwd: cwd ?? null,
        refresh: Boolean(refresh),
      });
    }
    return buildBrowserEngineConfigState(engine, threadId);
  },

  async setAcpConfigOption(req: SetAcpConfigRequest): Promise<AcpEngineConfigState> {
    if (isTauriRuntime()) {
      return invoke<AcpEngineConfigState>('set_acp_config_option', { req });
    }
    const rec = getOrInitBrowserEngineRecord(req.engine);
    if (rec) {
      if (req.configId === rec.modelOption.id) {
        rec.modelOption.currentValue = req.value;
      } else {
        const curEffort = rec.effortByModel[rec.modelOption.currentValue];
        if (curEffort && curEffort.id === req.configId) {
          if (curEffort.options.some((c) => c.value === req.value)) {
            curEffort.currentValue = req.value;
          }
        }
      }
    }
    if (req.threadId && browserBusyThreads.has(req.threadId)) {
      browserPendingConfigByKey.set(`${req.engine}:${req.threadId}`, true);
    }
    const state = buildBrowserEngineConfigState(req.engine, req.threadId);
    emitLocal<AcpEngineConfigState>('acp:config_updated', state);
    return state;
  },

  async listAcpSessions(): Promise<AcpSessionInfo[]> {
    if (isTauriRuntime()) return invoke<AcpSessionInfo[]>('list_acp_sessions');
    return Array.from(browserSessions.values());
  },

  async startAcpSession(threadId: string, engine: EngineId, cwd: string): Promise<AcpSessionInfo> {
    if (isTauriRuntime()) return invoke<AcpSessionInfo>('start_acp_session', { threadId, engine, cwd });
    const sessionId = `sim-${engine.toLowerCase()}-${Date.now()}`;
    const info: AcpSessionInfo = {
      sessionId,
      engine,
      threadId,
      cwd,
      status: 'mock',
      pid: null,
      acpSessionId: `acp-${Date.now()}`,
      isSimulated: true,
    };
    browserSessions.set(sessionId, info);
    return info;
  },

  async summarizeThreadTitle(
    req: SummarizeThreadTitleRequest,
  ): Promise<SummarizeThreadTitleResponse> {
    if (isTauriRuntime()) {
      return invoke<SummarizeThreadTitleResponse>('summarize_thread_title', { req });
    }
    const st = loadBrowserState();
    const target = st.projects.find((p) => p.id === req.threadId);
    if (!req.force && target && (target.titleSource === 'user' || target.titleSource === 'ai_summary')) {
      return {
        threadId: req.threadId,
        title: target.slug,
        titleSource: target.titleSource,
        updated: false,
      };
    }
    const raw = (req.userMessage || req.assistantReply || req.attachmentNames?.[0] || '新对话')
      .replace(/^(请问一下|请问|帮我看一下|帮我看看|帮我|如果说是一个|你看看|为什么|怎么|如何)\s*/, '')
      .split(/[？?。!！\n]/)[0]
      .trim();
    const title = raw.length > 16 ? `${raw.slice(0, 14).trim()}…` : raw || '新对话';
    if (target) {
      target.slug = title;
      target.titleSource = 'ai_summary';
      saveBrowserState();
    }
    return {
      threadId: req.threadId,
      title,
      titleSource: 'ai_summary',
      updated: Boolean(target),
    };
  },

  async sendAcpPrompt(req: AcpPromptRequest): Promise<AcpPromptResponse> {
    if (isTauriRuntime()) return invoke<AcpPromptResponse>('send_acp_prompt', { req });
    const st = loadBrowserState();
    const sessionId = `sim-${req.engine.toLowerCase()}-${req.threadId}`;
    const turnId = `turn-${Date.now()}`;
    const agent = req.agentHandle
      ? st.globalAgents.find((a) => a.handle === req.agentHandle)
      : req.mention
      ? st.globalAgents.find((a) => a.handle === req.mention)
      : undefined;

    const thread = st.projects.find((p) => p.id === req.threadId);
    const repoObj = thread ? st.repos.find((r) => r.id === thread.repo) : undefined;
    const isFirewalled = Boolean(repoObj?.firewall);
    const repoAllowed =
      !agent ||
      agent.memoryProjects === 'all' ||
      !thread ||
      thread.repo === 'global' ||
      agent.memoryProjects.includes(thread.repo);

    const activeMemories = (() => {
      if (isFirewalled || !agent || agent.memoryScope === 'off') return [];
      if (agent.memoryScope === 'project') {
        return agent.memoryItems.filter((m) => m.enabled && (!m.sourceRepo || m.sourceRepo === thread?.repo));
      }
      if (!repoAllowed) return [];
      return agent.memoryItems.filter((m) => m.enabled);
    })();

    const engineMeta = ENGINE_META[req.engine] ?? ENGINE_META.AGY;
    const author = agent?.handle ?? engineMeta.name;
    const badge = agent?.name;
    browserCancelThreads.delete(req.threadId);
    browserBusyThreads.add(req.threadId);

    const turnStartedAt = Date.now();
    const initialRec = getOrInitBrowserEngineRecord(req.engine);
    const activeModelVal = initialRec?.modelOption.currentValue ?? null;
    const activeModelName =
      initialRec?.modelOption.options.find((o) => o.value === activeModelVal)?.name ??
      activeModelVal;
    const activeEffortOpt = activeModelVal ? initialRec?.effortByModel[activeModelVal] : null;
    const activeEffortName =
      activeEffortOpt?.options.find((o) => o.value === activeEffortOpt.currentValue)?.name ??
      activeEffortOpt?.currentValue ??
      null;
    const contextSize =
      req.engine === 'AGY' || req.engine === 'GEMINI'
        ? 1_048_576
        : req.engine === 'CLAUDE'
        ? 200_000
        : 256_000;
    const priorTurns = thread ? thread.stream.filter((s) => s.type === 'assistant').length : 0;

    const flushPendingBrowserConfigs = () => {
      browserBusyThreads.delete(req.threadId);
      const pendingEngines: EngineId[] = [];
      for (const key of Array.from(browserPendingConfigByKey.keys())) {
        if (key.endsWith(`:${req.threadId}`)) {
          browserPendingConfigByKey.delete(key);
          const eng = key.slice(0, key.indexOf(':')) as EngineId;
          pendingEngines.push(eng);
        }
      }
      for (const eng of pendingEngines) {
        const nextState = buildBrowserEngineConfigState(eng, req.threadId);
        emitLocal<AcpEngineConfigState>('acp:config_updated', nextState);
      }
    };

    const isCancelled = () => browserCancelThreads.has(req.threadId);

    try {
      // Emit realistic connecting -> thinking -> usage -> streaming lifecycle in browser dev mode
      await new Promise((r) => setTimeout(r, 120));
      if (!isCancelled()) {
        emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
          sessionId,
          threadId: req.threadId,
          engine: req.engine,
          kind: 'status',
          status: 'working',
          author,
        });
      }

      await new Promise((r) => setTimeout(r, 220));
      let firstTokenAt: number | null = null;
      if (!isCancelled()) {
        firstTokenAt = Date.now();
        emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
          sessionId,
          threadId: req.threadId,
          engine: req.engine,
          kind: 'thought_delta',
          text: '正在整理上下文并准备回复…',
          author,
        });
      }

      const inputTokens = 18_400 + priorTurns * 2_150 + Math.min(2_400, req.text.length * 4);
      const cachedReadTokens = priorTurns > 0 ? Math.round(inputTokens * 0.82) : Math.round(inputTokens * 0.64);
      const cacheHitRate = Number(((cachedReadTokens / Math.max(1, inputTokens)) * 100).toFixed(1));
      const initialContextUsed = inputTokens + 32;

      if (!isCancelled()) {
        emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
          sessionId,
          threadId: req.threadId,
          engine: req.engine,
          kind: 'usage',
          author,
          metrics: {
            inputTokens,
            cachedReadTokens,
            cacheHitRate,
            contextUsed: initialContextUsed,
            contextSize,
            model: activeModelName,
            effort: activeEffortName,
          },
        });
      }

      await new Promise((r) => setTimeout(r, 420));

      if (isCancelled()) {
        browserCancelThreads.delete(req.threadId);
        emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
          sessionId,
          threadId: req.threadId,
          engine: req.engine,
          kind: 'done',
          status: 'cancelled',
          author,
        });
        const cancelledItem: StreamItem = {
          id: `a-${Date.now()}`,
          type: 'assistant',
          engine: req.engine,
          author,
          badge,
          time: nowTimeStr(),
          text: '',
        };
        return {
          sessionId,
          turnId,
          assistantItem: cancelledItem,
          isSimulated: true,
          injectedMemoryCount: 0,
        };
      }

      let replyText: string;
      if (agent?.handle === '@reviewer') {
        replyText = '看完了：没有锁竞争和资源泄漏。建议给对外接口补一条超时测试，其余可以放行。';
      } else if (agent?.handle === '@designer') {
        replyText = '重出了一版更克制的设计稿，已在右侧打开。';
      } else if (agent?.handle === '@security') {
        replyText = '安全检查通过：没有发现密钥泄露或注入风险。';
      } else if (agent?.handle === '@architect') {
        replyText = '建议把这部分做成可选扩展，核心保持轻量。';
      } else {
        const attCount = req.attachments?.length ?? 0;
        const attSummary = attCount
          ? `（已接收 ${req.attachments!
              .map((a) => (a.kind === 'image' ? `图片 ${a.name}` : `路径 ${a.path}`))
              .join('、')}）`
          : '';
        const label = req.text.trim() ? `「${req.text.slice(0, 36)}」` : '附带内容';
        replyText = `方向清楚了：已按${label}${attSummary}整理好要点。需要时可敲 \`@\` 召唤智能体，或输入 \`/swarm\` 分工开工。`;
      }

      let emittedSoFar = '';
      let lastTokenAt = firstTokenAt ?? Date.now();
      const chunks = replyText.match(/.{1,16}/g) ?? [replyText];
      for (const chunk of chunks) {
        if (isCancelled()) break;
        if (firstTokenAt == null) firstTokenAt = Date.now();
        lastTokenAt = Date.now();
        emittedSoFar += chunk;
        emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
          sessionId,
          threadId: req.threadId,
          engine: req.engine,
          kind: 'text_delta',
          text: chunk,
          author,
        });
        await new Promise((r) => setTimeout(r, 34));
      }

      const wasCancelled = isCancelled();
      browserCancelThreads.delete(req.threadId);
      const finalReplyText = wasCancelled
        ? emittedSoFar
          ? `${emittedSoFar}\n\n*(已停止)*`
          : ''
        : replyText;

      const finishedAt = Date.now();
      const ttftMs = Math.max(40, (firstTokenAt ?? finishedAt) - turnStartedAt);
      const durationMs = Math.max(120, finishedAt - turnStartedAt);
      const thoughtTokens = activeEffortOpt ? 42 : 0;
      const outputTokens = Math.max(18, Math.round(finalReplyText.length * 1.15));
      const totalTokens = inputTokens + outputTokens + thoughtTokens;
      const genWindowMs = Math.max(120, lastTokenAt - (firstTokenAt ?? turnStartedAt));
      const tps = Number((outputTokens / (genWindowMs / 1000)).toFixed(1));
      const turnMetrics: TurnMetrics = {
        ttftMs,
        durationMs,
        tps,
        inputTokens,
        outputTokens,
        cachedReadTokens,
        cachedWriteTokens: 0,
        thoughtTokens,
        totalTokens,
        cacheHitRate,
        contextUsed: totalTokens,
        contextSize,
        model: activeModelName,
        effort: activeEffortName,
      };

      emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
        sessionId,
        threadId: req.threadId,
        engine: req.engine,
        kind: 'done',
        status: wasCancelled ? 'cancelled' : 'end_turn',
        author,
        metrics: turnMetrics,
      });

      const usedGlobalRefs =
        agent && agent.memoryScope === 'global' && !isFirewalled && activeMemories.length > 0
          ? activeMemories.slice(0, 2).map((m) => m.id)
          : undefined;

      const assistantItem: StreamItem = {
        id: `a-${Date.now()}`,
        type: 'assistant',
        engine: req.engine,
        author,
        badge,
        time: nowTimeStr(),
        text: finalReplyText,
        memoryRefs: usedGlobalRefs,
        metrics: turnMetrics,
      };

      if (thread && finalReplyText.trim()) {
        thread.stream.push(assistantItem);
        saveBrowserState();
      }

      return {
        sessionId,
        turnId,
        assistantItem,
        isSimulated: true,
        injectedMemoryCount: activeMemories.length,
      };
    } finally {
      flushPendingBrowserConfigs();
    }
  },

  async cancelAcpSession(sessionId: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('cancel_acp_session', { sessionId });
    const m = /^sim-[^-]+-(.+)$/.exec(sessionId);
    if (m) browserCancelThreads.add(m[1]);
    emitLocal<AcpSessionClosedEvent>('acp:session_closed', {
      sessionId,
      threadId: m?.[1] ?? '',
      engine: 'AGY',
      reason: 'cancelled_by_user',
    });
  },

  async cancelAcpThread(threadId: string): Promise<boolean> {
    if (isTauriRuntime()) return invoke<boolean>('cancel_acp_thread', { threadId });
    browserCancelThreads.add(threadId);
    const bq = browserThreadQueues.get(threadId);
    if (bq) {
      bq.seq += 1;
      bq.pause = { reason: 'stopped', pauseSeq: bq.seq, updatedAt: new Date().toISOString() };
      bq.cards = bq.cards.map((c) =>
        c.state === 'waiting' && c.deliveryMode === 'steer' ? { ...c, deliveryMode: 'queue' } : c,
      );
      emitLocal<ThreadQueueSnapshot>('acp:queue_updated', buildBrowserQueueSnapshot(threadId));
    }
    // Cascade-cancel active delegated child threads cleanly in browser preview mode
    const st = loadBrowserState();
    const activeChildren = st.projects.filter(
      (p) =>
        p.parentThreadId === threadId &&
        (p.delegatedStatus === 'running' || p.delegatedStatus === 'waiting_reply'),
    );
    for (const child of activeChildren) {
      await ipc.cancelDelegatedChild(child.id);
    }
    return true;
  },

  async getThreadQueueSnapshot(threadId: string): Promise<ThreadQueueSnapshot> {
    if (isTauriRuntime()) {
      return invoke<ThreadQueueSnapshot>('get_thread_queue_snapshot', { threadId });
    }
    return buildBrowserQueueSnapshot(threadId);
  },

  async enqueueThreadPrompt(
    req: EnqueueThreadPromptRequest,
  ): Promise<EnqueueThreadPromptResponse> {
    if (isTauriRuntime()) {
      return invoke<EnqueueThreadPromptResponse>('enqueue_thread_prompt', { req });
    }
    const bq = getOrInitBrowserQueue(req.threadId);
    const id = req.clientOperationId?.trim() || `q-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    const now = new Date().toISOString();
    bq.seq += 1;
    const isBusy = browserBusyThreads.has(req.threadId);
    const cap: SteeringCapability = req.engine === 'AGY' ? 'concurrent_prompt' : 'queue_only';
    const fp = `${req.text}|${req.mention ?? ''}|${JSON.stringify(req.attachments ?? [])}`;
    const card: QueuedMessageCard = {
      id,
      threadId: req.threadId,
      position: (bq.cards.reduce((m, c) => Math.max(m, c.position), 0) || 0) + 1024,
      source: req.source ?? 'user',
      deliveryMode: req.delivery === 'steer_now' && cap !== 'queue_only' ? 'steer' : 'queue',
      state: isBusy || bq.cards.length > 0 || req.delivery === 'queue_if_active' ? 'waiting' : 'dispatched',
      engine: req.engine,
      customAgentId: req.customAgentId ?? null,
      mention: req.mention ?? null,
      cwd: req.cwd ?? null,
      agentHandle: req.agentHandle ?? null,
      modelOverride: req.modelOverride ?? null,
      effortOverride: req.effortOverride ?? null,
      skipOrchestrationHint: req.skipOrchestrationHint ?? false,
      text: req.text,
      attachments: req.attachments ?? [],
      bodyFingerprint: fp,
      steerIntoTurnId: req.steerIntoTurnId ?? null,
      queuedSeq: bq.seq,
      createdAt: now,
      updatedAt: now,
    };
    bq.cards.push(card);
    if (card.state === 'dispatched') {
      const turnId = `turn-${Date.now()}`;
      const userItem: StreamItem = {
        id: `u-${card.id}`,
        type: 'user',
        time: new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }),
        text: card.text,
        mention: card.mention ?? undefined,
        attachments: card.attachments.length > 0 ? card.attachments : undefined,
      };
      const snap = buildBrowserQueueSnapshot(req.threadId);
      emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
      void runBrowserQueuedCard(card, turnId, userItem);
      return { status: 'dispatched', card, turnId, userItem, snapshot: snap };
    }
    const snap = buildBrowserQueueSnapshot(req.threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    return { status: card.deliveryMode === 'steer' && isBusy ? 'steered' : 'queued', card, snapshot: snap };
  },

  async sendQueuedMessageNow(
    threadId: string,
    messageId: string,
    mode: QueuedSendNowMode = 'auto',
  ): Promise<ThreadQueueSnapshot> {
    if (isTauriRuntime()) {
      return invoke<ThreadQueueSnapshot>('send_queued_message_now', {
        threadId,
        messageId,
        mode,
      });
    }
    const bq = getOrInitBrowserQueue(threadId);
    const target = bq.cards.find((c) => c.id === messageId);
    if (target) {
      const minPos = bq.cards.reduce((m, c) => Math.min(m, c.position), 1024);
      target.position = minPos - 1024;
      target.state = 'waiting';
      target.holdReason = null;
      target.returnedReason = null;
      bq.seq += 1;
      target.queuedSeq = bq.seq;
      bq.cards.sort((a, b) => a.position - b.position);
      if (browserBusyThreads.has(threadId)) {
        browserCancelThreads.add(threadId);
      } else {
        target.state = 'dispatched';
        const turnId = `turn-${Date.now()}`;
        const userItem: StreamItem = {
          id: `u-${target.id}`,
          type: 'user',
          time: new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }),
          text: target.text,
          mention: target.mention ?? undefined,
          attachments: target.attachments.length > 0 ? target.attachments : undefined,
        };
        void runBrowserQueuedCard(target, turnId, userItem);
      }
    }
    const snap = buildBrowserQueueSnapshot(threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    return snap;
  },

  async sendAllQueuedMessages(req: SendAllQueuedRequest): Promise<SendAllQueuedResponse> {
    if (isTauriRuntime()) {
      return invoke<SendAllQueuedResponse>('send_all_queued_messages', { req });
    }
    const bq = getOrInitBrowserQueue(req.threadId);
    const waiting = bq.cards.filter((c) => c.state === 'waiting');
    if (bq.seq !== req.expectedRevision || waiting.map((c) => c.id).join(',') !== req.messageIds.join(',')) {
      return { ok: false, blockReason: 'changed', splitCardIds: [], snapshot: buildBrowserQueueSnapshot(req.threadId) };
    }
    if (browserBusyThreads.has(req.threadId)) {
      return { ok: false, blockReason: 'working', splitCardIds: [], snapshot: buildBrowserQueueSnapshot(req.threadId) };
    }
    const mergedText =
      waiting.length === 1
        ? waiting[0].text
        : waiting.map((c, idx) => `Queued #${idx + 1}\n\n${c.text.trim()}`).join('\n\n---\n\n');
    const mergedAtts = waiting.flatMap((c) => c.attachments ?? []);
    const head = waiting[0];
    bq.cards = [];
    bq.pause = null;
    bq.seq += 1;
    const mergedCard: QueuedMessageCard = {
      ...head,
      id: `batch-${Date.now()}`,
      state: 'dispatched',
      text: mergedText,
      attachments: mergedAtts,
      queuedSeq: bq.seq,
    };
    bq.cards.push(mergedCard);
    const turnId = `turn-${Date.now()}`;
    const userItem: StreamItem = {
      id: `u-${mergedCard.id}`,
      type: 'user',
      time: new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }),
      text: mergedCard.text,
      attachments: mergedCard.attachments.length > 0 ? mergedCard.attachments : undefined,
    };
    const snap = buildBrowserQueueSnapshot(req.threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    void runBrowserQueuedCard(mergedCard, turnId, userItem);
    return { ok: true, dispatchedCardId: mergedCard.id, splitCardIds: [], snapshot: snap };
  },

  async resumeThreadQueue(threadId: string): Promise<ThreadQueueSnapshot> {
    if (isTauriRuntime()) {
      return invoke<ThreadQueueSnapshot>('resume_thread_queue', { threadId });
    }
    const bq = getOrInitBrowserQueue(threadId);
    bq.seq += 1;
    bq.pause = null;
    const snap = buildBrowserQueueSnapshot(threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    drainBrowserQueueNext(threadId);
    return snap;
  },

  async clearThreadQueue(threadId: string): Promise<ThreadQueueSnapshot> {
    if (isTauriRuntime()) {
      return invoke<ThreadQueueSnapshot>('clear_thread_queue', { threadId });
    }
    const bq = getOrInitBrowserQueue(threadId);
    bq.cards = bq.cards.filter((c) => c.state === 'dispatched');
    bq.pause = null;
    bq.seq += 1;
    const snap = buildBrowserQueueSnapshot(threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    return snap;
  },

  async updateQueuedMessage(
    req: UpdateQueuedMessageRequest,
  ): Promise<UpdateQueuedMessageResponse> {
    if (isTauriRuntime()) {
      return invoke<UpdateQueuedMessageResponse>('update_queued_message', { req });
    }
    const bq = getOrInitBrowserQueue(req.threadId);
    const card = bq.cards.find((c) => c.id === req.messageId);
    if (!card) {
      return { updated: false, conflictReason: 'not_found', snapshot: buildBrowserQueueSnapshot(req.threadId) };
    }
    if (card.state !== 'waiting' && card.state !== 'returned') {
      return { updated: false, conflictReason: 'already_sent', snapshot: buildBrowserQueueSnapshot(req.threadId) };
    }
    if (req.expectedFingerprint && card.bodyFingerprint !== req.expectedFingerprint) {
      return { updated: false, conflictReason: 'fingerprint_mismatch', card, snapshot: buildBrowserQueueSnapshot(req.threadId) };
    }
    card.text = req.text;
    card.attachments = req.attachments;
    card.bodyFingerprint = `${req.text}|${card.mention ?? ''}|${JSON.stringify(req.attachments)}`;
    card.editingBy = null;
    card.editLeaseExpiresAtMs = null;
    card.updatedAt = new Date().toISOString();
    bq.seq += 1;
    const snap = buildBrowserQueueSnapshot(req.threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    return { updated: true, card, snapshot: snap };
  },

  async manageQueuedEditLease(req: ManageQueuedEditLeaseRequest): Promise<EditLeaseResult> {
    if (isTauriRuntime()) {
      return invoke<EditLeaseResult>('manage_queued_edit_lease', { req });
    }
    const bq = getOrInitBrowserQueue(req.threadId);
    const card = bq.cards.find((c) => c.id === req.messageId);
    if (req.action === 'release') {
      if (card && card.editingBy === req.editorId) {
        card.editingBy = null;
        card.editLeaseExpiresAtMs = null;
        bq.seq += 1;
      }
      const snap = buildBrowserQueueSnapshot(req.threadId);
      emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
      return { ok: true, snapshot: snap };
    }
    if (!card || (card.state !== 'waiting' && card.state !== 'returned')) {
      return { ok: false, reason: 'already_sent', snapshot: buildBrowserQueueSnapshot(req.threadId) };
    }
    const expiresAtMs = Date.now() + (req.ttlMs ?? 120_000);
    card.editingBy = req.editorId;
    card.editLeaseExpiresAtMs = expiresAtMs;
    if (req.action === 'acquire') bq.seq += 1;
    const snap = buildBrowserQueueSnapshot(req.threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    return { ok: true, expiresAtMs, snapshot: snap };
  },

  async moveQueuedMessage(req: MoveQueuedMessageRequest): Promise<ThreadQueueSnapshot> {
    if (isTauriRuntime()) {
      return invoke<ThreadQueueSnapshot>('move_queued_message', { req });
    }
    const bq = getOrInitBrowserQueue(req.threadId);
    const idx = bq.cards.findIndex((c) => c.id === req.messageId);
    if (idx >= 0) {
      const [moved] = bq.cards.splice(idx, 1);
      let insertAt = bq.cards.length;
      if (req.beforeId) {
        const bi = bq.cards.findIndex((c) => c.id === req.beforeId);
        if (bi >= 0) insertAt = bi;
      } else if (req.afterId) {
        const ai = bq.cards.findIndex((c) => c.id === req.afterId);
        if (ai >= 0) insertAt = ai + 1;
      }
      bq.cards.splice(insertAt, 0, moved);
      bq.cards.forEach((c, i) => {
        c.position = (i + 1) * 1024;
      });
      bq.seq += 1;
    }
    const snap = buildBrowserQueueSnapshot(req.threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    return snap;
  },

  async deleteQueuedMessage(threadId: string, messageId: string): Promise<ThreadQueueSnapshot> {
    if (isTauriRuntime()) {
      return invoke<ThreadQueueSnapshot>('delete_queued_message', { threadId, messageId });
    }
    const bq = getOrInitBrowserQueue(threadId);
    bq.cards = bq.cards.filter((c) => c.id !== messageId || c.state === 'dispatched');
    bq.seq += 1;
    const snap = buildBrowserQueueSnapshot(threadId);
    emitLocal<ThreadQueueSnapshot>('acp:queue_updated', snap);
    return snap;
  },

  async respondAcpPermission(requestId: string, optionId: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('respond_acp_permission', { requestId, optionId });
  },

  async closeAcpSession(sessionId: string): Promise<void> {
    if (isTauriRuntime()) return invoke<void>('close_acp_session', { sessionId });
    browserSessions.delete(sessionId);
  },

  async getMcpHubInfo(): Promise<McpHubInfo> {
    if (isTauriRuntime()) return invoke<McpHubInfo>('get_mcp_hub_info');
    return { ...structuredClone(INITIAL_MCP_HUB), connectedSessions: browserSessions.size };
  },

  async startSwarmRun(req: SwarmStartRequest): Promise<SwarmRunResponse> {
    if (isTauriRuntime()) return invoke<SwarmRunResponse>('start_swarm_run', { req });
    const st = loadBrowserState();
    const thread = st.projects.find((x) => x.id === req.threadId);
    const runId = `swarm-${Date.now()}`;
    const summaryId = `sw-${Date.now()}`;
    const startedAt = Date.now();
    const hasExplicitSpecs = Array.isArray(req.workerSpecs) && req.workerSpecs.length > 0;
    const secondaryEngine: EngineId = req.leadEngine === 'CLAUDE' ? 'AGY' : 'CLAUDE';

    browserSwarmSummaryByThread.set(req.threadId, {
      summaryId,
      startedAt,
      goal: req.goal,
    });

    const buildSummaryItem = (
      workers: WorkerNode[],
      finished = false,
    ): Extract<StreamItem, { type: 'auto_summary' }> => {
      const elapsedSec = Math.max(1, Math.round((Date.now() - startedAt) / 1000));
      const headline = finished
        ? `Swarm 已完成 · ${workers.length} 个成员`
        : workers.length <= 1 && workers[0]?.slug === 'coordinator'
        ? 'Swarm 协同中 · 协调规划中'
        : `Swarm 协同中 · ${workers.length} 个成员`;
      return {
        id: summaryId,
        type: 'auto_summary',
        headline,
        duration: finished ? `已完成 ${elapsedSec}s` : '运行中',
        steps: workers.map((w) => ({
          id: `sws-${w.id}`,
          actors: [w.engine],
          tag: w.group,
          summary:
            w.status === 'done'
              ? `@${w.slug} 已完成${w.add || w.del ? ` (+${w.add} -${w.del})` : ''}`
              : w.status === 'gate'
              ? `@${w.slug} 需要关注`
              : w.status === 'wait'
              ? `@${w.slug} 等待上游完成`
              : `@${w.slug} 执行中`,
          time: w.elapsed || nowTimeStr(),
        })),
      };
    };

    if (!hasExplicitSpecs) {
      const coordinator: WorkerNode = {
        id: 'w-coordinator',
        stage: 1,
        group: '协调规划',
        slug: 'coordinator',
        engine: req.leadEngine,
        branch: 'main',
        status: 'run',
        elapsed: '0s',
        deps: [],
        add: 0,
        del: 0,
      };
      const kickoffPost: SwarmBoardPost = {
        id: `bp-kickoff-${Date.now()}`,
        from: 'coordinator',
        engine: req.leadEngine,
        time: nowTimeStr(),
        text: `已收到协同目标「${req.goal}」，正在拆解非重叠分工并派发并行成员…`,
      };
      const autoSummary = buildSummaryItem([coordinator], false);

      if (thread) {
        thread.projectState = 'running';
        thread.swarmGoal = req.goal;
        thread.workers = [coordinator];
        thread.selectedWorkerId = coordinator.id;
        thread.swarmBoard = [...(thread.swarmBoard ?? []), kickoffPost];
        thread.stream = [...thread.stream.filter((s) => s.id !== summaryId), autoSummary];
        saveBrowserState();
      }

      // Async Coordinator-driven simulation: plan -> dispatch 2 parallel workers -> synthesize summary
      void (async () => {
        const coordTid = `${req.threadId}::swarm::coordinator`;
        const coordSid = `sim-${req.leadEngine.toLowerCase()}-${coordTid}`;
        browserCancelThreads.delete(coordTid);
        const isCoordCancelled = () => browserCancelThreads.has(coordTid);

        emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
          sessionId: coordSid,
          threadId: coordTid,
          engine: req.leadEngine,
          kind: 'thought_delta',
          text: `正在分析目标「${req.goal}」，拆分为核心逻辑与界面联动两个非重叠切片，准备并行派发。`,
          author: 'coordinator',
        });
        await new Promise((r) => setTimeout(r, 420));
        if (isCoordCancelled()) return;

        emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
          sessionId: coordSid,
          threadId: coordTid,
          engine: req.leadEngine,
          kind: 'tool_call',
          toolName: 'dispatch_task',
          text: '派发 backend-impl 与 ui-impl 并行执行',
          author: 'coordinator',
        });

        await Promise.all([
          ipc.dispatchSwarmWorker({
            threadId: req.threadId,
            slug: 'backend-impl',
            group: '核心实现',
            engine: req.leadEngine,
            stage: 2,
            brief: `围绕「${req.goal}」完成核心逻辑与边界验证。`,
            isolatedWorktree: true,
            deps: ['w-coordinator'],
          }),
          ipc.dispatchSwarmWorker({
            threadId: req.threadId,
            slug: 'ui-impl',
            group: '界面协同',
            engine: secondaryEngine,
            stage: 2,
            brief: `围绕「${req.goal}」完成界面交互与状态联动。`,
            isolatedWorktree: true,
            deps: ['w-coordinator'],
          }),
        ]);

        // Wait for the simulated parallel workers to settle
        await new Promise((r) => setTimeout(r, 2300));
        if (isCoordCancelled()) return;

        const latestSt = loadBrowserState();
        const latestThread = latestSt.projects.find((x) => x.id === req.threadId);
        const doneCoord: WorkerNode = {
          ...coordinator,
          status: 'done',
          elapsed: `${Math.max(2, Math.round((Date.now() - startedAt) / 1000))}s`,
        };
        if (latestThread) {
          latestThread.workers = latestThread.workers.map((w) =>
            w.id === doneCoord.id ? doneCoord : w,
          );
          latestThread.projectState = 'ready';
          const finalSummary = buildSummaryItem(latestThread.workers, true);
          latestThread.stream = latestThread.stream.map((s) =>
            s.id === finalSummary.id ? finalSummary : s,
          );
          const coordReply: StreamItem = {
            id: `a-swarm-${Date.now()}`,
            type: 'assistant',
            engine: req.leadEngine,
            author: 'coordinator',
            badge: 'Swarm 汇总',
            time: nowTimeStr(),
            text: `Swarm 协同已完成「${req.goal}」：\n- **@backend-impl** 已完成核心逻辑与边界校验。\n- **@ui-impl** 已完成界面状态联动与交互验收。\n可在右侧 Swarm 面板查看各成员改动明细，或直接 @成员 继续微调。`,
          };
          latestThread.stream = [...latestThread.stream, coordReply];
          saveBrowserState();
          emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
            sessionId: coordSid,
            threadId: coordTid,
            engine: req.leadEngine,
            kind: 'done',
            status: 'end_turn',
            author: 'coordinator',
          });
          emitLocal('swarm:worker_update', { threadId: req.threadId, worker: doneCoord });
          emitLocal('swarm:summary_update', { threadId: req.threadId, item: finalSummary });
          emitLocal('swarm:stream_item', { threadId: req.threadId, item: coordReply });
        }
      })();

      return {
        runId,
        threadId: req.threadId,
        goal: req.goal,
        workers: [coordinator],
        board: [kickoffPost],
        autoSummary,
      };
    }

    // Explicit multi-worker DAG specs
    const specs = req.workerSpecs!;
    const workers: WorkerNode[] = specs.map((sp) => {
      const cleanSlug = sp.slug.replace(/^@/, '') || 'worker';
      return {
        id: `w-${cleanSlug}`,
        stage: sp.stage,
        group: sp.group || '并行执行',
        slug: cleanSlug,
        engine: sp.engine,
        branch: `swarm/${cleanSlug}`,
        status: sp.deps.length > 0 ? 'wait' : 'run',
        elapsed: sp.deps.length > 0 ? '等待中' : '0s',
        deps: sp.deps.map((d) => (d.startsWith('w-') ? d : `w-${d.replace(/^@/, '')}`)),
        add: 0,
        del: 0,
      };
    });
    const kickoffPost: SwarmBoardPost = {
      id: `bp-kickoff-${Date.now()}`,
      from: 'coordinator',
      engine: req.leadEngine,
      time: nowTimeStr(),
      text: `已按「${req.goal}」启动 ${workers.length} 个指定成员并行协作。`,
    };
    const autoSummary = buildSummaryItem(workers, false);

    if (thread) {
      thread.projectState = 'running';
      thread.swarmGoal = req.goal;
      thread.workers = workers;
      thread.selectedWorkerId = workers[0]?.id ?? '';
      thread.swarmBoard = [...(thread.swarmBoard ?? []), kickoffPost];
      thread.stream = [...thread.stream.filter((s) => s.id !== summaryId), autoSummary];
      saveBrowserState();
    }

    // Simulate stage-2 then stage-3 workers cleanly
    void (async () => {
      const stageRun = workers.filter((w) => w.status === 'run');
      await Promise.all(
        stageRun.map((w, idx) =>
          simulateBrowserWorkerExecution(req.threadId, w, specs[idx]?.prompt ?? req.goal, buildSummaryItem),
        ),
      );
      const stageWait = workers.filter((w) => w.status === 'wait');
      for (const w of stageWait) {
        const runningW: WorkerNode = { ...w, status: 'run', elapsed: '0s' };
        emitLocal('swarm:worker_update', { threadId: req.threadId, worker: runningW });
        await simulateBrowserWorkerExecution(req.threadId, runningW, req.goal, buildSummaryItem);
      }
      const latestSt = loadBrowserState();
      const latestThread = latestSt.projects.find((x) => x.id === req.threadId);
      if (latestThread) {
        latestThread.projectState = 'ready';
        const finalSummary = buildSummaryItem(latestThread.workers, true);
        latestThread.stream = latestThread.stream.map((s) =>
          s.id === finalSummary.id ? finalSummary : s,
        );
        saveBrowserState();
        emitLocal('swarm:summary_update', { threadId: req.threadId, item: finalSummary });
      }
    })();

    return {
      runId,
      threadId: req.threadId,
      goal: req.goal,
      workers,
      board: [kickoffPost],
      autoSummary,
    };
  },

  async dispatchSwarmWorker(req: DispatchSwarmWorkerRequest): Promise<WorkerNode> {
    if (isTauriRuntime()) {
      return invoke<WorkerNode>('dispatch_swarm_worker', { req });
    }
    const cleanSlug =
      req.slug
        .trim()
        .replace(/^@+/, '')
        .toLowerCase()
        .replace(/[^a-z0-9_-]+/g, '-')
        .replace(/^-|-$/g, '') || `worker-${Date.now().toString().slice(-4)}`;
    const stage: 1 | 2 | 3 = req.stage === 1 ? 1 : req.stage === 3 ? 3 : 2;
    const engine: EngineId = req.engine ?? 'AGY';
    const worker: WorkerNode = {
      id: `w-${cleanSlug}`,
      stage,
      group: req.group?.trim() || (stage === 3 ? '独立验收' : stage === 1 ? '规划调研' : '并行执行'),
      slug: cleanSlug,
      engine,
      branch: req.isolatedWorktree === false ? 'main' : `swarm/${cleanSlug}`,
      status: 'run',
      elapsed: '0s',
      deps: req.deps ?? [],
      add: 0,
      del: 0,
    };

    const st = loadBrowserState();
    const thread = st.projects.find((x) => x.id === req.threadId);
    const meta = browserSwarmSummaryByThread.get(req.threadId);
    const summaryId = meta?.summaryId ?? `sw-${Date.now()}`;
    const startedAt = meta?.startedAt ?? Date.now();
    if (!meta) {
      browserSwarmSummaryByThread.set(req.threadId, {
        summaryId,
        startedAt,
        goal: thread?.swarmGoal ?? req.brief.slice(0, 48),
      });
    }

    const buildSummary = (
      workers: WorkerNode[],
      finished = false,
    ): Extract<StreamItem, { type: 'auto_summary' }> => {
      const elapsedSec = Math.max(1, Math.round((Date.now() - startedAt) / 1000));
      return {
        id: summaryId,
        type: 'auto_summary',
        headline: finished
          ? `Swarm 已完成 · ${workers.length} 个成员`
          : `Swarm 协同中 · ${workers.length} 个成员`,
        duration: finished ? `已完成 ${elapsedSec}s` : '运行中',
        steps: workers.map((w) => ({
          id: `sws-${w.id}`,
          actors: [w.engine],
          tag: w.group,
          summary:
            w.status === 'done'
              ? `@${w.slug} 已完成${w.add || w.del ? ` (+${w.add} -${w.del})` : ''}`
              : w.status === 'gate'
              ? `@${w.slug} 需要关注`
              : w.status === 'wait'
              ? `@${w.slug} 等待上游完成`
              : `@${w.slug} 执行中`,
          time: w.elapsed || nowTimeStr(),
        })),
      };
    };

    const dispatchPost: SwarmBoardPost = {
      id: `bp-disp-${cleanSlug}-${Date.now()}`,
      from: 'coordinator',
      engine,
      time: nowTimeStr(),
      text: `已派发 @${cleanSlug}（${worker.group}）：${req.brief.slice(0, 120)}`,
    };

    if (thread) {
      const exists = thread.workers.some((w) => w.id === worker.id);
      thread.workers = exists
        ? thread.workers.map((w) => (w.id === worker.id ? worker : w))
        : [...thread.workers, worker];
      thread.projectState = 'running';
      thread.swarmBoard = [...(thread.swarmBoard ?? []), dispatchPost];
      const summary = buildSummary(thread.workers, false);
      const hasSummary = thread.stream.some((s) => s.id === summary.id);
      thread.stream = hasSummary
        ? thread.stream.map((s) => (s.id === summary.id ? summary : s))
        : [...thread.stream, summary];
      saveBrowserState();
      emitLocal('swarm:worker_update', { threadId: req.threadId, worker });
      emitLocal('swarm:board_post', { threadId: req.threadId, post: dispatchPost });
      emitLocal('swarm:summary_update', { threadId: req.threadId, item: summary });
    } else {
      emitLocal('swarm:worker_update', { threadId: req.threadId, worker });
      emitLocal('swarm:board_post', { threadId: req.threadId, post: dispatchPost });
    }

    void simulateBrowserWorkerExecution(req.threadId, worker, req.brief, buildSummary);
    return worker;
  },

  async postSwarmBoardMessage(
    threadId: string,
    from: string,
    engine: EngineId,
    text: string,
  ): Promise<SwarmBoardPost> {
    if (isTauriRuntime()) {
      return invoke<SwarmBoardPost>('post_swarm_board_message', { threadId, from, engine, text });
    }
    const post: SwarmBoardPost = {
      id: `bp-${Date.now()}-${Math.random().toString(36).slice(2, 5)}`,
      from,
      engine,
      time: nowTimeStr(),
      text,
    };
    const st = loadBrowserState();
    const p = st.projects.find((x) => x.id === threadId);
    if (p) {
      p.swarmBoard = [...(p.swarmBoard ?? []), post];
      saveBrowserState();
    }
    emitLocal('swarm:board_post', { threadId, post });

    // Mirror Rust interactive @mention routing in browser preview mode
    if (from === 'You' && p && p.workers.length > 0) {
      const mentions = Array.from(text.matchAll(/@([a-zA-Z0-9_-]+)/g)).map((m) =>
        m[1].toLowerCase(),
      );
      const targets = mentions.includes('all')
        ? p.workers
        : p.workers.filter((w) => mentions.includes(w.slug.replace(/^@/, '').toLowerCase()));
      for (const target of targets) {
        void (async () => {
          await new Promise((r) => setTimeout(r, 480));
          const reply: SwarmBoardPost = {
            id: `bp-ack-${target.slug}-${Date.now()}-${Math.random().toString(36).slice(2, 5)}`,
            from: target.slug,
            engine: target.engine,
            time: nowTimeStr(),
            text: `收到指示，已按「${text.replace(/@[a-zA-Z0-9_-]+/g, '').trim() || '最新要求'}」更新当前执行计划。`,
          };
          const latestSt = loadBrowserState();
          const latestP = latestSt.projects.find((x) => x.id === threadId);
          if (latestP) {
            latestP.swarmBoard = [...(latestP.swarmBoard ?? []), reply];
            saveBrowserState();
          }
          emitLocal('swarm:board_post', { threadId, post: reply });
        })();
      }
    }
    return post;
  },

  async steerSwarmWorker(
    threadId: string,
    workerSlug: string,
    instruction: string,
  ): Promise<SwarmBoardPost> {
    if (isTauriRuntime()) {
      return invoke<SwarmBoardPost>('steer_swarm_worker', { threadId, workerSlug, instruction });
    }
    const mention = workerSlug.startsWith('@') ? workerSlug : `@${workerSlug}`;
    return ipc.postSwarmBoardMessage(threadId, 'You', 'AGY', `${mention} ${instruction}`);
  },

  /* ── Unified Orchestration V2 Commands ── */
  async delegateChildTask(req: DelegateTaskRequest): Promise<ProjectRun> {
    if (isTauriRuntime()) {
      return invoke<ProjectRun>('delegate_child_task', { req });
    }
    const st = loadBrowserState();
    const parent = st.projects.find((p) => p.id === req.parentThreadId);
    const repo = parent?.repo ?? 'global';
    const rawSlug =
      req.slug
        ?.trim()
        .replace(/^@+/, '')
        .toLowerCase()
        .replace(/[^a-z0-9_-]+/g, '-')
        .replace(/^-|-$/g, '') || `sub-${Date.now().toString().slice(-4)}`;
    const childId = `sub-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 5)}`;
    const engine: EngineId = req.engine ?? parent?.acpEngine ?? 'AGY';
    const isolation = req.isolation ?? (repo !== 'global' ? 'worktree' : 'shared');
    const branchName = isolation === 'worktree' ? `keel/${rawSlug}` : 'main';
    const worktreePath = isolation === 'worktree' ? `.keel-worktrees/${rawSlug}` : null;
    const role = req.role?.trim() || '专项子任务';

    const userBrief: StreamItem = {
      id: `u-sub-${Date.now()}`,
      type: 'user',
      time: nowTimeStr(),
      text: req.prompt,
      ...(req.attachments && req.attachments.length > 0 ? { attachments: req.attachments } : {}),
    };

    const child: ProjectRun = {
      id: childId,
      slug: rawSlug,
      repo,
      projectState: 'running',
      ambient: 'emerald',
      selectedWorkerId: '',
      activeFileIdx: 0,
      prNumber: null,
      branchName,
      worktreePath,
      parentThreadId: req.parentThreadId,
      threadSource: 'subagent',
      delegatedRole: role,
      delegatedStatus: 'running',
      delegatedEngine: engine,
      delegatedModel: req.model ?? null,
      delegatedEffort: req.effort ?? null,
      delegatedAgentHandle: req.agentHandle ?? null,
      pendingQuestion: null,
      testsLabel: '运行中',
      testsLog: '',
      artifacts: [],
      workers: [],
      ptyMounted: {},
      ptyLogs: {},
      files: [],
      notes: [],
      stream: [userBrief],
    };

    const card = buildBrowserDelegationCard(child, {
      status: 'running',
      summary: req.prompt.length > 96 ? `${req.prompt.slice(0, 96)}…` : req.prompt,
    });
    upsertBrowserParentDelegationCard(req.parentThreadId, child, card);
    emitBrowserQuiescence(req.parentThreadId);

    void runBrowserChildTurn({
      childThreadId: childId,
      promptText: req.prompt,
      allowAskGate: req.wakeParent !== false,
      wakeParentOnComplete: req.wakeParent !== false,
    });
    return structuredClone(child);
  },

  async sendChildThreadMessage(req: SendChildMessageRequest): Promise<ProjectRun> {
    if (isTauriRuntime()) {
      return invoke<ProjectRun>('send_child_thread_message', { req });
    }
    const st = loadBrowserState();
    const child = st.projects.find((p) => p.id === req.childThreadId);
    if (!child) throw new Error(`Child thread not found: ${req.childThreadId}`);

    const userItem: StreamItem = {
      id: `u-sub-${Date.now()}-${Math.random().toString(36).slice(2, 5)}`,
      type: 'user',
      time: nowTimeStr(),
      text: req.text,
    };
    child.stream.push(userItem);
    child.delegatedStatus = 'running';
    child.projectState = 'running';
    child.pendingQuestion = null;

    if (child.parentThreadId) {
      const card = buildBrowserDelegationCard(child, {
        status: 'running',
        summary: `继续处理：${req.text.slice(0, 72)}`,
      });
      upsertBrowserParentDelegationCard(child.parentThreadId, child, card);
      emitBrowserQuiescence(child.parentThreadId);
    } else {
      saveBrowserState();
    }

    void runBrowserChildTurn({
      childThreadId: child.id,
      promptText: req.text,
      allowAskGate: false,
      wakeParentOnComplete: req.from !== 'You',
    });
    return structuredClone(child);
  },

  async replyDelegatedQuestion(req: ReplyDelegatedQuestionRequest): Promise<ProjectRun> {
    if (isTauriRuntime()) {
      return invoke<ProjectRun>('reply_delegated_question', { req });
    }
    const st = loadBrowserState();
    const child = st.projects.find((p) => p.id === req.childThreadId);
    if (!child) throw new Error(`Child thread not found: ${req.childThreadId}`);

    const replyItem: StreamItem = {
      id: `u-reply-${Date.now()}-${Math.random().toString(36).slice(2, 5)}`,
      type: 'user',
      time: nowTimeStr(),
      text: req.answer,
    };
    child.stream.push(replyItem);
    child.pendingQuestion = null;
    child.delegatedStatus = 'running';
    child.projectState = 'running';

    if (child.parentThreadId) {
      const card = buildBrowserDelegationCard(child, {
        status: 'running',
        summary: `已收到回复「${req.answer.slice(0, 48)}」，继续执行中…`,
        question: null,
        questionId: null,
      });
      upsertBrowserParentDelegationCard(child.parentThreadId, child, card);
      emitBrowserQuiescence(child.parentThreadId);
    } else {
      saveBrowserState();
    }

    void runBrowserChildTurn({
      childThreadId: child.id,
      promptText: req.answer,
      allowAskGate: false,
      wakeParentOnComplete: true,
    });
    return structuredClone(child);
  },

  async cancelDelegatedChild(childThreadId: string): Promise<ProjectRun> {
    if (isTauriRuntime()) {
      return invoke<ProjectRun>('cancel_delegated_child', { childThreadId });
    }
    browserCancelThreads.add(childThreadId);
    const st = loadBrowserState();
    const child = st.projects.find((p) => p.id === childThreadId);
    if (!child) throw new Error(`Child thread not found: ${childThreadId}`);
    const engine = child.delegatedEngine ?? 'AGY';
    emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
      sessionId: `sim-sub-${engine.toLowerCase()}-${childThreadId}`,
      threadId: childThreadId,
      engine,
      kind: 'done',
      status: 'cancelled',
      author: child.slug,
    });
    child.delegatedStatus = 'cancelled';
    child.projectState = 'ready';
    child.pendingQuestion = null;

    if (child.parentThreadId) {
      const card = buildBrowserDelegationCard(child, {
        status: 'cancelled',
        summary: '该子任务已由用户手动停止。',
        question: null,
        questionId: null,
      });
      upsertBrowserParentDelegationCard(child.parentThreadId, child, card);
      emitBrowserQuiescence(child.parentThreadId);
    } else {
      saveBrowserState();
    }
    return structuredClone(child);
  },

  async handoffThread(req: HandoffThreadRequest): Promise<ProjectRun> {
    if (isTauriRuntime()) {
      return invoke<ProjectRun>('handoff_thread', { req });
    }
    const st = loadBrowserState();
    const source = st.projects.find((p) => p.id === req.sourceThreadId);
    const repo = source?.repo ?? 'global';
    const engine: EngineId = req.engine ?? source?.acpEngine ?? 'AGY';
    const isolation = req.isolation ?? 'shared';
    const slug = req.goal.trim().length > 18 ? `${req.goal.trim().slice(0, 18)}…` : req.goal.trim() || '交接任务';
    const threadId = `handoff-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 5)}`;
    const branchName =
      isolation === 'worktree'
        ? req.branchName?.trim() || `handoff/${threadId.slice(-6)}`
        : 'main';
    const worktreePath = isolation === 'worktree' ? `.keel-worktrees/${branchName.replace(/\//g, '-')}` : null;

    const handoffText = req.summary?.trim()
      ? `${req.goal.trim()}\n\n${req.summary.trim()}`
      : req.goal.trim();
    const initialUser: StreamItem = {
      id: `u-ho-${Date.now()}`,
      type: 'user',
      time: nowTimeStr(),
      text: handoffText,
    };

    const thread: ProjectRun = {
      id: threadId,
      slug,
      repo,
      projectState: 'running',
      ambient: 'emerald',
      selectedWorkerId: '',
      activeFileIdx: 0,
      prNumber: null,
      branchName,
      worktreePath,
      acpEngine: engine,
      parentThreadId: null,
      threadSource: 'handoff',
      delegatedEngine: engine,
      delegatedModel: req.model ?? null,
      delegatedEffort: req.effort ?? null,
      testsLabel: '—',
      testsLog: '',
      artifacts: [],
      workers: [],
      ptyMounted: {},
      ptyLogs: {},
      files: [],
      notes: [],
      stream: [initialUser],
    };

    st.projects = [structuredClone(thread), ...st.projects];
    saveBrowserState();
    emitLocal<OrchestrationHandoffCreatedEvent>('orchestration:handoff_created', {
      sourceThreadId: req.sourceThreadId,
      thread: structuredClone(thread),
    });

    // Independent execution on the new handoff thread (ZERO wake back to sourceThreadId)
    void (async () => {
      const sid = `sim-ho-${engine.toLowerCase()}-${threadId}`;
      const startedAt = Date.now();
      const author = ENGINE_META[engine]?.name ?? engine;
      emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
        sessionId: sid,
        threadId,
        engine,
        kind: 'status',
        status: 'working',
        author,
      });
      await new Promise((r) => setTimeout(r, 180));
      const firstTokenAt = Date.now();
      emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
        sessionId: sid,
        threadId,
        engine,
        kind: 'thought_delta',
        text: `已接手独立交接任务「${req.goal.slice(0, 48)}」，开始按目标推进。`,
        author,
      });
      await new Promise((r) => setTimeout(r, 340));
      const replyText = `已在新线程接手任务「${req.goal.trim()}」${isolation === 'worktree' ? `（独立工作区分支 \`${branchName}\`）` : ''}。本线程与原对话完全独立，不会回传打扰原上下文。`;
      const chunks = replyText.match(/.{1,18}/g) ?? [replyText];
      for (const chunk of chunks) {
        emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
          sessionId: sid,
          threadId,
          engine,
          kind: 'text_delta',
          text: chunk,
          author,
        });
        await new Promise((r) => setTimeout(r, 26));
      }
      const metrics = makeBrowserTurnMetrics(engine, startedAt, firstTokenAt, replyText, req.model, req.effort, 0);
      const replyItem: StreamItem = {
        id: `a-ho-${Date.now()}`,
        type: 'assistant',
        engine,
        author,
        badge: '交接启动',
        time: nowTimeStr(),
        text: replyText,
        metrics,
      };
      const stLatest = loadBrowserState();
      const latestThread = stLatest.projects.find((p) => p.id === threadId);
      if (latestThread) {
        latestThread.stream.push(replyItem);
        latestThread.projectState = 'ready';
        saveBrowserState();
      }
      emitLocal<AcpSessionUpdateEvent>('acp:session_update', {
        sessionId: sid,
        threadId,
        engine,
        kind: 'done',
        status: 'end_turn',
        author,
        metrics,
      });
      emitLocal('swarm:stream_item', { threadId, item: replyItem });
    })();

    return structuredClone(thread);
  },

  async listChildThreads(parentThreadId: string): Promise<ProjectRun[]> {
    if (isTauriRuntime()) {
      return invoke<ProjectRun[]>('list_child_threads', { parentThreadId });
    }
    const st = loadBrowserState();
    return structuredClone(st.projects.filter((p) => p.parentThreadId === parentThreadId));
  },

  async getRuntimeDiagnostics(): Promise<RuntimeDiagnostics> {
    if (isTauriRuntime()) {
      return invoke<RuntimeDiagnostics>('get_runtime_diagnostics');
    }
    const st = loadBrowserState();
    const dataDir = st.settings.dataDir || '~/.keel';
    const origin = typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:5173';
    const port = typeof window !== 'undefined' ? window.location.port : '';
    const inferredLabel = port && port !== '5173' ? `WEB-PREVIEW :${port}` : null;
    return {
      pid: 0,
      version: APP_BUILD_VERSION,
      instanceLabel: inferredLabel,
      isDebugBuild: true,
      dataDir,
      dbPath: `${dataDir}/keel.db`,
      configPath: st.settings.configPath || `${dataDir}/config.toml`,
      devUrl: origin,
      mcpHub: {
        ...structuredClone(INITIAL_MCP_HUB),
        connectedSessions: browserSessions.size,
      },
      acpSessions: Array.from(browserSessions.values()),
      ptySessions: Array.from(browserPtys.values()),
      recentLogs: structuredClone(browserDiagnosticLogs),
      managedInstances: [],
      lastSelfCheck: null,
    };
  },

  async clearRuntimeLogs(): Promise<void> {
    if (isTauriRuntime()) {
      return invoke<void>('clear_runtime_logs');
    }
    browserDiagnosticLogs.length = 0;
  },

  async toggleDevtools(): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('toggle_devtools');
    }
    browserDiagnosticLogs.push({
      timestamp: new Date().toISOString(),
      level: 'INFO',
      target: 'keel_lib::diagnostics',
      message: '浏览器预览模式请直接使用浏览器开发者工具快捷键 (⌘⌥I / Ctrl+Shift+I)',
    });
    return false;
  },

  async readClipboardText(): Promise<string> {
    if (isTauriRuntime()) {
      try {
        return await invoke<string>('read_clipboard_text');
      } catch {
        // fall through to Web Clipboard API
      }
    }
    if (typeof navigator !== 'undefined' && navigator.clipboard?.readText) {
      return navigator.clipboard.readText();
    }
    return '';
  },

  async writeClipboardText(text: string): Promise<void> {
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      try {
        await navigator.clipboard.writeText(text);
        return;
      } catch {
        // fall through to native OS clipboard command when WebView blocks async clipboard writes
      }
    }
    if (isTauriRuntime()) {
      await invoke<void>('write_clipboard_text', { text });
      return;
    }
    throw new Error('Clipboard write unavailable');
  },

  async launchSelfDebugInstance(
    repoPath?: string | null,
    webOnly?: boolean,
  ): Promise<SelfDebugLaunchResult> {
    if (isTauriRuntime()) {
      return invoke<SelfDebugLaunchResult>('launch_self_debug_instance', {
        repoPath: repoPath ?? null,
        webOnly: Boolean(webOnly),
      });
    }
    const mode = webOnly ? 'web-only' : 'tauri-dev';
    browserDiagnosticLogs.push({
      timestamp: new Date().toISOString(),
      level: 'WARN',
      target: 'keel_lib::diagnostics',
      message: `浏览器预览模式无法直接拉起本地子进程，请在终端执行 pnpm ${webOnly ? 'self:web' : 'self:debug'}`,
    });
    return {
      instanceId: null,
      pid: null,
      mode,
      message: `浏览器预览模式不支持直接拉起桌面进程；请在终端运行 pnpm ${webOnly ? 'self:web' : 'self:debug'}。`,
    };
  },

  async listSelfDebugInstances(): Promise<SelfDebugInstanceInfo[]> {
    if (isTauriRuntime()) {
      return invoke<SelfDebugInstanceInfo[]>('list_self_debug_instances');
    }
    return [];
  },

  async getSelfDebugLogs(instanceId: string, limit?: number): Promise<SelfDebugLogLine[]> {
    if (isTauriRuntime()) {
      return invoke<SelfDebugLogLine[]>('get_self_debug_logs', {
        instanceId,
        limit: limit ?? null,
      });
    }
    return [];
  },

  async stopSelfDebugInstance(instanceId: string): Promise<SelfDebugInstanceInfo> {
    if (isTauriRuntime()) {
      return invoke<SelfDebugInstanceInfo>('stop_self_debug_instance', { instanceId });
    }
    throw new Error('浏览器预览模式无托管沙箱实例');
  },

  async runSelfCheck(
    repoPath?: string | null,
    scope: 'frontend' | 'rust' | 'all' = 'all',
  ): Promise<SelfCheckResult> {
    if (isTauriRuntime()) {
      return invoke<SelfCheckResult>('run_self_check', {
        repoPath: repoPath ?? null,
        scope,
      });
    }
    return {
      ok: true,
      scope,
      durationMs: 0,
      finishedAt: new Date().toISOString(),
      steps: [
        {
          name: '浏览器预览模式',
          command: 'pnpm self:check',
          ok: true,
          exitCode: 0,
          durationMs: 0,
          output: '浏览器预览模式无法调用本地编译器，请在桌面端运行自检或在终端执行 pnpm self:check。',
        },
      ],
    };
  },

  /* ── Multi-Device Co-Connection (Pure Rust iroh P2P) ── */
  async p2pStatus(): Promise<P2pStatusInfo> {
    if (isTauriRuntime()) {
      return invoke<P2pStatusInfo>('p2p_status');
    }
    return {
      running: false,
      endpointId: null,
      hostName: 'browser-preview',
      relayUrl: null,
      directAddrs: [],
      activeConnections: 0,
      pairedDeviceCount: 0,
      latestSeq: 0,
    };
  },

  async p2pStartSharing(hostName?: string | null, relayUrl?: string | null): Promise<P2pStatusInfo> {
    if (isTauriRuntime()) {
      return invoke<P2pStatusInfo>('p2p_start_sharing', {
        hostName: hostName ?? null,
        relayUrl: relayUrl ?? null,
      });
    }
    throw new Error('浏览器预览模式不支持启动本地 iroh P2P 共享节点');
  },

  async p2pStopSharing(): Promise<P2pStatusInfo> {
    if (isTauriRuntime()) {
      return invoke<P2pStatusInfo>('p2p_stop_sharing');
    }
    return this.p2pStatus();
  },

  async p2pCreatePairingTicket(
    ttlSecs = 600,
    scopes?: DeviceScope[] | null,
  ): Promise<PairingTicketInfo> {
    if (isTauriRuntime()) {
      return invoke<PairingTicketInfo>('p2p_create_pairing_ticket', {
        ttlSecs,
        scopes: scopes ?? null,
      });
    }
    throw new Error('浏览器预览模式不支持生成配对票据');
  },

  async p2pListPairedDevices(): Promise<PairedDevice[]> {
    if (isTauriRuntime()) {
      return invoke<PairedDevice[]>('p2p_list_paired_devices');
    }
    return [];
  },

  async p2pRevokeDevice(endpointId: string): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('p2p_revoke_device', { endpointId });
    }
    return false;
  },

  async remoteListHosts(): Promise<RemoteHostStatus[]> {
    if (isTauriRuntime()) {
      return invoke<RemoteHostStatus[]>('remote_list_hosts');
    }
    return [];
  },

  async remotePairHost(uri: string, deviceName?: string | null): Promise<RemoteHostStatus> {
    if (isTauriRuntime()) {
      return invoke<RemoteHostStatus>('remote_pair_host', {
        uri,
        deviceName: deviceName ?? null,
      });
    }
    throw new Error('浏览器预览模式不支持直连远端 iroh 主机');
  },

  async remoteConnectHost(endpointId: string): Promise<RemoteHostStatus> {
    if (isTauriRuntime()) {
      return invoke<RemoteHostStatus>('remote_connect_host', { endpointId });
    }
    throw new Error('浏览器预览模式不支持连接远端 iroh 主机');
  },

  async remoteDisconnectHost(endpointId: string): Promise<void> {
    if (isTauriRuntime()) {
      return invoke<void>('remote_disconnect_host', { endpointId });
    }
  },

  async remoteRemoveHost(endpointId: string): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('remote_remove_host', { endpointId });
    }
    return false;
  },

  /* ── Online Auto-Updater & Blind Push Webhook ── */
  async updaterCheck(force?: boolean, releaseTag?: string): Promise<UpdateCheckResult> {
    if (isTauriRuntime()) {
      return invoke<UpdateCheckResult>('updater_check', {
        req: { force: Boolean(force), releaseTag: releaseTag ?? null },
      });
    }
    const st = loadBrowserState();
    const baseUrl = (st.settings.updateGiteaUrl || 'https://github.com').replace(/\/+$/, '');
    const repo = (st.settings.updateGiteaRepo || 'langchou/keel').replace(/^\/+|\/+$/g, '');
    const releaseBase = /^https?:\/\/api\.github\.com$/i.test(baseUrl)
      ? 'https://github.com'
      : baseUrl;
    return {
      currentVersion: APP_BUILD_VERSION,
      latestVersion: APP_BUILD_VERSION,
      releaseTag: releaseTag || `v${APP_BUILD_VERSION}`,
      hasUpdate: false,
      releaseName: `Keel ${releaseTag || `v${APP_BUILD_VERSION}`}（浏览器预览）`,
      releaseNotes:
        '当前运行于浏览器预览模式，无法直接检查或安装桌面端更新；请在 Keel 桌面端检查在线更新。',
      publishedAt: null,
      htmlUrl: `${releaseBase}/${repo}/releases`,
      matchedAsset: null,
      allAssets: [],
      authSource: st.settings.updateGiteaToken?.trim() ? 'settings' : 'none',
      checkedAt: new Date().toISOString(),
      error: null,
    };
  },

  async updaterInstall(releaseTag?: string): Promise<UpdateInstallResult> {
    if (isTauriRuntime()) {
      return invoke<UpdateInstallResult>('updater_install', {
        req: { releaseTag: releaseTag ?? null },
      });
    }
    const cleanVer = (releaseTag ?? APP_BUILD_VERSION).replace(/^v/i, '');
    emitLocal<UpdateProgressEvent>('updater:progress', {
      stage: 'error',
      version: cleanVer,
      percent: null,
      downloadedBytes: null,
      totalBytes: null,
      message: '浏览器预览模式不支持下载并替换本地安装包',
    });
    return {
      ok: false,
      version: cleanVer,
      downloadedPath: '',
      installedPath: null,
      relaunchTriggered: false,
      readyToRestart: false,
      sha256Verified: false,
      message: '浏览器预览模式不支持下载并替换本地安装包，请在 Keel 桌面端执行在线更新。',
    };
  },

  async updaterGetState(): Promise<UpdaterStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<UpdaterStateSnapshot>('updater_get_state');
    }
    const fallback: UpdaterStateSnapshot = {
      currentVersion: APP_BUILD_VERSION,
      lastSeenVersion: null,
      pendingUpdate: null,
    };
    if (typeof window === 'undefined') return fallback;
    try {
      const raw = window.localStorage.getItem('keel:updater:state:v1');
      if (!raw) return fallback;
      const parsed = JSON.parse(raw) as Partial<UpdaterStateSnapshot>;
      return {
        // Always derive currentVersion from build metadata so localStorage never pins stale versions.
        currentVersion: APP_BUILD_VERSION,
        lastSeenVersion: typeof parsed.lastSeenVersion === 'string' ? parsed.lastSeenVersion : null,
        pendingUpdate: parsed.pendingUpdate ?? null,
      };
    } catch {
      return fallback;
    }
  },

  async updaterMarkVersionSeen(version?: string): Promise<UpdaterStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<UpdaterStateSnapshot>('updater_mark_version_seen', {
        version: version ?? null,
      });
    }
    const prev = await ipc.updaterGetState();
    const seen = (version || APP_BUILD_VERSION).replace(/^v/i, '');
    const next: UpdaterStateSnapshot = {
      ...prev,
      currentVersion: APP_BUILD_VERSION,
      lastSeenVersion: seen,
      pendingUpdate: prev.pendingUpdate
        ? { ...prev.pendingUpdate, readyToRestart: false }
        : null,
    };
    if (typeof window !== 'undefined') {
      try {
        window.localStorage.setItem('keel:updater:state:v1', JSON.stringify(next));
      } catch {
        // ignore storage quota errors in browser preview
      }
    }
    return next;
  },

  async updaterRelaunch(req?: UpdateRelaunchRequest): Promise<UpdateRelaunchResult> {
    if (isTauriRuntime()) {
      return invoke<UpdateRelaunchResult>('updater_relaunch', {
        req: req ?? null,
      });
    }
    return {
      ok: false,
      version: (req?.version ?? APP_BUILD_VERSION).replace(/^v/i, ''),
      relaunchTriggered: false,
      message: '浏览器预览模式不支持重启替换本地应用包，请在 Keel 桌面端操作。',
    };
  },

  async updaterTestPushWebhook(webhookUrl: string): Promise<PushWebhookTestResult> {
    const trimmed = webhookUrl.trim();
    if (!/^https?:\/\/\S+/i.test(trimmed)) {
      return {
        ok: false,
        message: '请输入以 http:// 或 https:// 开头的有效 Bark / Webhook 地址',
      };
    }
    if (isTauriRuntime()) {
      return invoke<PushWebhookTestResult>('updater_test_push_webhook', {
        webhookUrl: trimmed,
      });
    }
    return {
      ok: false,
      message: '浏览器预览模式无法直接下发后端盲推 Webhook，请在 Keel 桌面端点击测试推送。',
    };
  },

  /* ── Keel v2 Personal Mesh Topology, Governance & Shared BOTs ── */
  async meshGetStatus(): Promise<MeshStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<MeshStatusSnapshot>('mesh_get_status');
    }
    return structuredClone(loadBrowserMeshState().status);
  },

  async meshInitIdentity(meshName?: string | null): Promise<MeshInitResult> {
    if (isTauriRuntime()) {
      return invoke<MeshInitResult>('mesh_init_identity', {
        meshName: meshName ?? null,
      });
    }
    enforceBrowserGuardMode('UnlockMeshRootKey');
    const st = loadBrowserMeshState();
    const cleanName = meshName?.trim() || st.status.meshName || '我的个人算力网格';
    const nowIso = new Date().toISOString();
    const selfId =
      st.status.selfNodeId ||
      `nd_${Math.random().toString(16).slice(2, 10)}${Date.now().toString(16)}a4f1`;
    const meshId =
      st.status.meshId ||
      `km_${Math.random().toString(16).slice(2, 10)}${Date.now().toString(16)}c902`;

    const existingSelf = st.status.nodes.find((n) => n.isSelf);
    const selfNode: MeshNodeRecord = existingSelf ?? {
      nodeId: selfId,
      displayName: 'PCa · MacBook Pro',
      role: 'admin',
      platform: 'desktop',
      os: 'macos',
      arch: 'arm64',
      online: true,
      pathKind: 'local',
      rttMs: 0,
      scopes: ['read', 'interact', 'approve', 'exec', 'tunnel', 'repo_sync', 'mesh_admin'],
      capabilities: ['xcodebuild', 'cargo', 'docker', 'pnpm', 'agy', 'claude', 'codex'],
      boundRepos: ['keel', 'keel-ios'],
      isSelf: true,
      isRevoked: false,
      lastSeenAt: nowIso,
    };

    const nodes = existingSelf ? st.status.nodes : [selfNode, ...st.status.nodes];
    st.status = {
      ...st.status,
      initialized: true,
      meshId,
      meshName: cleanName,
      selfNodeId: selfNode.nodeId,
      selfRole: 'admin',
      nodes,
      onlineCount: nodes.filter((n) => n.online && !n.isRevoked).length,
      totalCount: nodes.filter((n) => !n.isRevoked).length,
    };
    saveBrowserMeshState();
    emitLocal('mesh:status_updated', { reason: 'identity_initialized' });
    return {
      status: structuredClone(st.status),
      recoveryPhrase: [
        'anchor',
        'timber',
        'harbor',
        'cobalt',
        'quartz',
        'signal',
        'beacon',
        'copper',
        'summit',
        'velvet',
        'horizon',
        'keel',
      ],
    };
  },

  async meshCreateEnrollTicket(
    req?: MeshCreateEnrollTicketRequest | null,
  ): Promise<MeshEnrollTicketResult> {
    if (isTauriRuntime()) {
      return invoke<MeshEnrollTicketResult>('mesh_create_enroll_ticket', {
        req: req ?? null,
      });
    }
    enforceBrowserGuardMode('CreateEnrollTicket');
    const st = loadBrowserMeshState();
    const targetRole = req?.targetRole || 'workstation';
    const ttlSecs = req?.ttlSecs ?? 600;
    const expiresAt = new Date(Date.now() + ttlSecs * 1000).toISOString();
    const nonce = Math.random().toString(36).slice(2, 10);
    const sasNum = String(100000 + Math.floor(Math.random() * 900000));
    const payload = {
      v: 2,
      meshId: st.status.meshId ?? 'km_preview_local',
      meshName: st.status.meshName,
      role: targetRole,
      relay: req?.relayUrl ?? st.status.relayUrl ?? null,
      nonce,
      exp: expiresAt,
    };
    const encoded = btoa(unescape(encodeURIComponent(JSON.stringify(payload))))
      .replace(/\+/g, '-')
      .replace(/\//g, '_')
      .replace(/=+$/, '');
    return {
      ticketUri: `keel://enroll?v=2&t=${encoded}`,
      sasCode: sasNum,
      expiresAt,
      targetRole,
    };
  },

  async meshEnrollDevice(req: MeshEnrollDeviceRequest): Promise<MeshStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<MeshStatusSnapshot>('mesh_enroll_device', { req });
    }
    const trimmed = req.ticketUri.trim();
    if (!trimmed.startsWith('keel://enroll')) {
      throw new Error('无效入网票据：应以 keel://enroll?v=2&t= 开头');
    }
    const st = loadBrowserMeshState();
    let role = 'workstation';
    try {
      const m = /[?&]t=([^&]+)/.exec(trimmed);
      if (m) {
        const b64 = m[1].replace(/-/g, '+').replace(/_/g, '/');
        const parsed = JSON.parse(decodeURIComponent(escape(atob(b64)))) as { role?: string };
        if (parsed.role) role = parsed.role;
      }
    } catch {
      // tolerate synthetic tickets in preview
    }
    const isSuperNode = role.toLowerCase().includes('super');
    const isMobile = role.toLowerCase().includes('mobile');
    const displayName =
      req.displayName?.trim() ||
      (isSuperNode ? 'Linux SuperNode' : isMobile ? 'iPhone Companion' : '新加入工作站');
    const platform = req.platform?.trim() || (isMobile ? 'mobile' : isSuperNode ? 'server' : 'desktop');
    const os = isMobile ? 'ios' : isSuperNode ? 'linux' : 'macos';
    const scopes = isSuperNode
      ? ['read', 'interact', 'exec', 'tunnel', 'repo_sync']
      : isMobile
      ? ['read', 'interact', 'approve', 'tunnel']
      : ['read', 'interact', 'approve', 'exec', 'tunnel', 'repo_sync'];

    const newNode: MeshNodeRecord = {
      nodeId: `nd_${Date.now().toString(16)}${Math.random().toString(16).slice(2, 8)}`,
      displayName,
      role,
      platform,
      os,
      arch: isSuperNode ? 'x86_64' : 'arm64',
      online: true,
      pathKind: isSuperNode ? 'private_relay' : 'wan_direct',
      rttMs: isSuperNode ? 26 : 16,
      scopes,
      capabilities: isSuperNode
        ? ['docker', 'systemd', 'cargo', 'agy']
        : isMobile
        ? ['biometric-approve', 'apns-push']
        : ['cargo', 'pnpm', 'docker', 'claude', 'codex'],
      boundRepos: [],
      isSelf: false,
      isRevoked: false,
      lastSeenAt: new Date().toISOString(),
    };
    st.status.initialized = true;
    st.status.nodes = [...st.status.nodes, newNode];
    st.status.onlineCount = st.status.nodes.filter((n) => n.online && !n.isRevoked).length;
    st.status.totalCount = st.status.nodes.filter((n) => !n.isRevoked).length;
    saveBrowserMeshState();
    emitLocal('mesh:status_updated', { reason: 'device_enrolled' });
    return structuredClone(st.status);
  },

  async meshListNodes(): Promise<MeshNodeRecord[]> {
    if (isTauriRuntime()) {
      return invoke<MeshNodeRecord[]>('mesh_list_nodes');
    }
    return structuredClone(loadBrowserMeshState().status.nodes);
  },

  async meshRevokeNode(req: MeshRevokeNodeRequest): Promise<MeshStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<MeshStatusSnapshot>('mesh_revoke_node', { req });
    }
    enforceBrowserGuardMode('RevokeNode');
    const st = loadBrowserMeshState();
    st.status.nodes = st.status.nodes.map((n) =>
      n.nodeId === req.nodeId && !n.isSelf
        ? { ...n, online: false, pathKind: 'offline', rttMs: null, isRevoked: true }
        : n,
    );
    st.tunnels = st.tunnels.filter((t) => t.nodeId !== req.nodeId);
    st.status.onlineCount = st.status.nodes.filter((n) => n.online && !n.isRevoked).length;
    st.status.totalCount = st.status.nodes.filter((n) => !n.isRevoked).length;
    saveBrowserMeshState();
    revokeBrowserDesktopForNode(req.nodeId);
    emitLocal('mesh:status_updated', { reason: 'node_revoked', nodeId: req.nodeId });
    return structuredClone(st.status);
  },

  async meshUpdateInboundPolicy(policy: LocalInboundPolicy): Promise<LocalInboundPolicy> {
    if (isTauriRuntime()) {
      return invoke<LocalInboundPolicy>('mesh_update_inbound_policy', { policy });
    }
    enforceBrowserGuardMode('ModifyInboundPolicy');
    const st = loadBrowserMeshState();
    const clampedBudget = Math.max(1, Math.min(256, Math.round(policy.ephemeralDiskBudgetGb || 8)));
    const nextPolicy: LocalInboundPolicy = {
      ...policy,
      allowDesktopControl: policy.allowDesktopView ? policy.allowDesktopControl : false,
      ephemeralDiskBudgetGb: clampedBudget,
    };
    st.status.inboundPolicy = nextPolicy;
    st.status.privacyMode = nextPolicy.privacyMode;
    if (st.status.selfCapabilities) {
      st.status.selfCapabilities = {
        ...st.status.selfCapabilities,
        diskBudgetGb: clampedBudget,
      };
    }
    saveBrowserMeshState();
    emitLocal('mesh:status_updated', { reason: 'inbound_policy_updated' });
    return structuredClone(nextPolicy);
  },

  async meshProbeCapabilities(): Promise<NodeCapabilityManifest> {
    if (isTauriRuntime()) {
      return invoke<NodeCapabilityManifest>('mesh_probe_capabilities');
    }
    const st = loadBrowserMeshState();
    const nowIso = new Date().toISOString();
    const manifest: NodeCapabilityManifest = {
      os: st.status.selfCapabilities?.os ?? 'macos',
      arch: st.status.selfCapabilities?.arch ?? 'arm64',
      hostname: st.status.selfCapabilities?.hostname ?? 'PCa · MacBook Pro',
      tools: ['xcodebuild', 'xcrun', 'cargo', 'rustc', 'pnpm', 'node', 'docker', 'git'],
      engines: ['agy', 'claude', 'codex', 'opencode'],
      boundRepos: loadBrowserState().repos.map((r) => r.name),
      freeDiskGb: 142,
      diskBudgetGb: st.status.inboundPolicy.ephemeralDiskBudgetGb,
      probedAt: nowIso,
    };
    st.status.selfCapabilities = manifest;
    st.status.nodes = st.status.nodes.map((n) =>
      n.isSelf ? { ...n, lastSeenAt: nowIso, boundRepos: manifest.boundRepos } : n,
    );
    saveBrowserMeshState();
    return structuredClone(manifest);
  },

  async meshConfigureNodeTransport(
    req: MeshConfigureNodeTransportRequest,
  ): Promise<MeshStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<MeshStatusSnapshot>('mesh_configure_node_transport', { req });
    }
    enforceBrowserGuardMode('ModifyInboundPolicy');
    const st = loadBrowserMeshState();
    const target = req.sshTarget?.trim() || null;
    st.status.nodes = st.status.nodes.map((n) => {
      if (n.nodeId !== req.nodeId || n.isSelf) return n;
      const isSshActive = req.transportMode !== 'p2p' && Boolean(target);
      return {
        ...n,
        transportMode: req.transportMode,
        sshTarget: target,
        sshPort: req.sshPort ?? null,
        sshIdentityFile: req.sshIdentityFile?.trim() || null,
        remoteApiPort: req.remoteApiPort ?? 8790,
        hostKeyPolicy: req.hostKeyPolicy ?? 'accept_new',
        online: isSshActive ? true : n.online,
        pathKind: isSshActive ? 'ssh_direct' : n.pathKind === 'ssh_direct' ? 'wan_direct' : n.pathKind,
        rttMs: isSshActive ? 24 : n.rttMs,
        transportDiagCode: null,
        transportWarning: null,
      };
    });
    st.status.onlineCount = st.status.nodes.filter((n) => n.online && !n.isRevoked).length;
    saveBrowserMeshState();
    emitLocal('mesh:status_updated', { reason: 'transport_configured', nodeId: req.nodeId });
    return structuredClone(st.status);
  },

  async meshProbeNodeTransport(nodeId: string): Promise<MeshProbeNodeTransportResult> {
    if (isTauriRuntime()) {
      return invoke<MeshProbeNodeTransportResult>('mesh_probe_node_transport', { nodeId });
    }
    const st = loadBrowserMeshState();
    const node = st.status.nodes.find((n) => n.nodeId === nodeId);
    const sshConfigured = Boolean(node?.sshTarget && node.transportMode !== 'p2p');
    return {
      nodeId,
      ok: Boolean(node?.online || sshConfigured),
      activePathKind: sshConfigured ? 'ssh_direct' : node?.pathKind ?? 'offline',
      rttMs: sshConfigured ? 24 : node?.rttMs ?? null,
      serverVersion: sshConfigured ? '0.4.18' : null,
      diagCode: null,
      message: sshConfigured ? 'SSH 直连正常 · 24ms · keel-server 0.4.18' : 'P2P 通道正常',
    };
  },

  async meshEnrollServerViaSsh(
    req: MeshEnrollServerViaSshRequest,
  ): Promise<MeshEnrollServerViaSshResult> {
    if (isTauriRuntime()) {
      return invoke<MeshEnrollServerViaSshResult>('mesh_enroll_server_via_ssh', { req });
    }
    enforceBrowserGuardMode('CreateEnrollTicket');
    const st = loadBrowserMeshState();
    const cleanTarget = req.sshTarget.trim();
    const displayName = req.hostName?.trim() || cleanTarget.replace(/^[^@]+@/, '') || 'linux-server';
    const nodeId = `ssh-${Date.now().toString(16)}`;
    const newNode: MeshNodeRecord = {
      nodeId,
      displayName,
      role: 'super_node',
      platform: 'linux',
      os: 'linux',
      arch: 'x86_64',
      online: true,
      pathKind: 'ssh_direct',
      rttMs: 26,
      scopes: ['read', 'interact', 'tunnel', 'repo_sync'],
      capabilities: ['super-node', 'ssh-enrolled'],
      boundRepos: [],
      isSelf: false,
      isRevoked: false,
      lastSeenAt: new Date().toISOString(),
      transportMode: req.transportMode ?? 'auto',
      sshTarget: cleanTarget,
      sshPort: req.sshPort ?? null,
      sshIdentityFile: req.sshIdentityFile?.trim() || null,
      remoteApiPort: req.remoteApiPort ?? 8790,
      hostKeyPolicy: req.hostKeyPolicy ?? 'accept_new',
      transportDiagCode: null,
      transportWarning: null,
    };
    st.status.nodes = [...st.status.nodes, newNode];
    st.status.onlineCount = st.status.nodes.filter((n) => n.online && !n.isRevoked).length;
    st.status.totalCount = st.status.nodes.filter((n) => !n.isRevoked).length;
    saveBrowserMeshState();
    emitLocal('mesh:status_updated', { reason: 'ssh_enrolled', nodeId });
    return {
      ok: true,
      nodeId,
      displayName,
      meshId: st.status.meshId ?? 'mock-mesh',
      sasCode: '482910',
      daemonReady: true,
      activePathKind: 'ssh_direct',
      rttMs: 26,
      serverVersion: '0.4.18',
      diagCode: null,
      message: `已完成纯 SSH 免 UDP 入网并连通节点「${displayName}」（SSH 直连 · 26ms）`,
      status: structuredClone(st.status),
    };
  },

  async meshPrebindServerSsh(req: MeshPrebindServerSshRequest): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('mesh_prebind_server_ssh', { req });
    }
    return Boolean(req.sshTarget.trim());
  },

  async listSharedBots(): Promise<SharedBotRecord[]> {
    if (isTauriRuntime()) {
      return invoke<SharedBotRecord[]>('list_shared_bots');
    }
    return structuredClone(loadBrowserMeshState().bots);
  },

  async upsertSharedBot(req: UpsertSharedBotRequest): Promise<SharedBotRecord> {
    if (isTauriRuntime()) {
      return invoke<SharedBotRecord>('upsert_shared_bot', { req });
    }
    const st = loadBrowserMeshState();
    const nowIso = new Date().toISOString();
    const normalizedHandle = req.handle.trim().startsWith('@')
      ? req.handle.trim()
      : `@${req.handle.trim()}`;
    const validEngine = Object.prototype.hasOwnProperty.call(ENGINE_META, req.engine)
      ? (req.engine as EngineId)
      : 'AGY';
    const hostNode =
      st.status.nodes.find((n) => n.nodeId === req.hostNodeId) ??
      st.status.nodes.find((n) => n.isSelf) ??
      st.status.nodes[0];

    const existing = req.id ? st.bots.find((b) => b.id === req.id) : undefined;
    const nextIsSupervisor =
      req.isSupervisor !== undefined
        ? Boolean(req.isSupervisor)
        : Boolean(existing?.isSupervisor);
    const record: SharedBotRecord = {
      id: existing?.id ?? `bot-${Date.now().toString(36)}`,
      name: req.name.trim(),
      handle: normalizedHandle,
      description: req.description?.trim() ?? existing?.description ?? '',
      hostNodeId: req.hostNodeId ?? hostNode?.nodeId ?? 'local',
      hostNodeName: req.hostNodeName ?? hostNode?.displayName ?? '本机',
      engine: validEngine,
      modelId: req.modelId !== undefined ? req.modelId : existing?.modelId ?? null,
      effort: req.effort !== undefined ? req.effort : existing?.effort ?? null,
      scheduleCron: req.scheduleCron !== undefined ? req.scheduleCron : existing?.scheduleCron ?? null,
      status: req.status ?? existing?.status ?? 'online',
      scopeSummary:
        req.scopeSummary?.trim() ||
        existing?.scopeSummary ||
        'Mesh 共享对话 · 需人类审批高危操作',
      threadId: req.threadId !== undefined ? req.threadId : existing?.threadId ?? null,
      lastRunAt: req.lastRunAt !== undefined ? req.lastRunAt : existing?.lastRunAt ?? '刚刚创建',
      lastSummary:
        req.lastSummary !== undefined
          ? req.lastSummary
          : existing?.lastSummary ?? '已在网格注册，随时可发起对话或按计划执行。',
      isNative: false,
      isSupervisor: nextIsSupervisor,
      createdAt: existing?.createdAt ?? nowIso,
      updatedAt: nowIso,
    };

    if (nextIsSupervisor) {
      st.bots = st.bots.map((b) => (b.id === record.id ? b : { ...b, isSupervisor: false }));
    }
    if (existing) {
      st.bots = st.bots.map((b) => (b.id === record.id ? record : b));
    } else {
      st.bots = [record, ...st.bots];
    }
    saveBrowserMeshState();
    return structuredClone(record);
  },

  async deleteSharedBot(botId: string): Promise<void> {
    if (isTauriRuntime()) {
      return invoke<void>('delete_shared_bot', { botId });
    }
    const st = loadBrowserMeshState();
    st.bots = st.bots.filter((b) => b.id !== botId);
    saveBrowserMeshState();
  },

  /* ── M3 Live Loopback Tunnels, Local-First Sync, Disk Budget GC & Shared BOT Execution ── */
  async meshListTunnels(): Promise<ActiveTunnelRecord[]> {
    if (isTauriRuntime()) {
      return invoke<ActiveTunnelRecord[]>('mesh_list_tunnels');
    }
    const st = loadBrowserMeshState();
    return structuredClone(st.tunnels.filter((t) => t.status === 'active'));
  },

  async meshOpenTunnel(req: OpenTunnelRequest): Promise<ActiveTunnelRecord> {
    if (isTauriRuntime()) {
      return invoke<ActiveTunnelRecord>('mesh_open_tunnel', { req });
    }
    const st = loadBrowserMeshState();
    const targetHost = (req.remoteHost?.trim() || '127.0.0.1');
    if (!isStrictLoopbackHost(targetHost)) {
      throw new Error(
        `SSRF 策略拦截：仅允许转发 127.0.0.1 或 ::1 环回地址，已拒绝目标主机「${targetHost}」`,
      );
    }
    const remotePort = Number(req.remotePort);
    if (!Number.isInteger(remotePort) || remotePort < 1 || remotePort > 65535) {
      throw new Error('远端端口必须是 1–65535 之间的合法端口号');
    }
    const allowlist = st.status.inboundPolicy.allowTunnelPorts;
    if (allowlist.length > 0 && !allowlist.includes(remotePort)) {
      throw new Error(
        `端口白名单拦截：远端端口 ${remotePort} 未在允许列表 (${allowlist.join(', ')}) 中，请先在「设备网格 → 端口白名单」放行`,
      );
    }
    const node = st.status.nodes.find((n) => n.nodeId === req.nodeId && !n.isRevoked);
    if (!node) {
      throw new Error(`未找到可用的目标网格节点：${req.nodeId}`);
    }
    if (!node.online) {
      throw new Error(`目标节点「${node.displayName}」当前离线，无法建立 keel/tunnel/1 隧道`);
    }

    const existing = st.tunnels.find(
      (t) =>
        t.nodeId === node.nodeId &&
        t.remotePort === remotePort &&
        t.targetHost === targetHost &&
        t.status === 'active',
    );
    if (existing) {
      return structuredClone(existing);
    }

    let localPort =
      req.localPort && Number.isInteger(req.localPort) && req.localPort >= 1024 && req.localPort <= 65535
        ? req.localPort
        : remotePort + 10000 <= 65535
        ? remotePort + 10000
        : 18000 + (remotePort % 1000);
    while (st.tunnels.some((t) => t.status === 'active' && t.localPort === localPort)) {
      localPort = localPort < 65000 ? localPort + 1 : 20000 + Math.floor(Math.random() * 20000);
    }

    const nowIso = new Date().toISOString();
    const record: ActiveTunnelRecord = {
      tunnelId: `tun_${Date.now().toString(36)}_${remotePort}`,
      nodeId: node.nodeId,
      nodeName: node.displayName,
      targetHost,
      remotePort,
      localBindAddr: `127.0.0.1:${localPort}`,
      localPort,
      previewUrl: `http://127.0.0.1:${localPort}`,
      label:
        req.label?.trim() ||
        (remotePort === 5173
          ? 'Vite Dev Server'
          : remotePort === 3000
          ? 'Web App Preview'
          : `Loopback :${remotePort}`),
      status: 'active',
      alpn: 'keel/tunnel/1',
      bytesTx: 0,
      bytesRx: 0,
      createdAt: nowIso,
    };
    st.tunnels = [...st.tunnels, record];
    saveBrowserMeshState();
    return structuredClone(record);
  },

  async meshCloseTunnel(tunnelId: string): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('mesh_close_tunnel', { tunnelId });
    }
    const st = loadBrowserMeshState();
    const before = st.tunnels.length;
    st.tunnels = st.tunnels.filter((t) => t.tunnelId !== tunnelId);
    saveBrowserMeshState();
    return st.tunnels.length < before;
  },

  async meshSyncNow(req?: MeshSyncNowRequest | null): Promise<MeshSyncStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<MeshSyncStatusSnapshot>('mesh_sync_now', { req: req ?? null });
    }
    const st = loadBrowserMeshState();
    const mode: MeshMailboxMode | string = req?.mailboxMode || st.syncStatus.mailboxMode || 'git_ref';
    const target =
      req?.mailboxPath?.trim() ||
      (mode === st.syncStatus.mailboxMode
        ? st.syncStatus.mailboxTarget
        : defaultMailboxTargetForMode(mode, st.status.relayUrl));
    const dryRun = Boolean(req?.dryRun);
    if (!dryRun) {
      await new Promise((r) => setTimeout(r, 220));
    }
    const nowIso = new Date().toISOString();
    const appProjects = loadBrowserState().projects;
    const pushedDelta = dryRun ? 0 : 2;
    const pulledDelta = dryRun ? 0 : 1;
    const modeLabel =
      mode === 'git_ref'
        ? 'Git 隐式 Ref 信箱'
        : mode === 'folder'
        ? '本地共享目录'
        : '自建 SuperNode Hub';
    const next: MeshSyncStatusSnapshot = {
      ok: true,
      mailboxMode: mode,
      mailboxTarget: target,
      atomicCasLease: mode !== 'folder',
      pushedEvents: st.syncStatus.pushedEvents + pushedDelta,
      pulledEvents: st.syncStatus.pulledEvents + pulledDelta,
      syncedThreads: Math.max(appProjects.length, st.syncStatus.syncedThreads),
      activeLeases: st.syncStatus.activeLeases,
      lastSyncedAt: dryRun ? st.syncStatus.lastSyncedAt : nowIso,
      summary: dryRun
        ? st.syncStatus.summary
        : `已通过 ${modeLabel} 完成增量同步（推送 +${pushedDelta} · 拉取 +${pulledDelta}）`,
      error: null,
    };
    st.syncStatus = next;
    saveBrowserMeshState();
    return structuredClone(next);
  },

  async meshTakeOverThread(req: MeshTakeOverThreadRequest): Promise<MeshTakeOverResult> {
    if (isTauriRuntime()) {
      return invoke<MeshTakeOverResult>('mesh_take_over_thread', { req });
    }
    await new Promise((r) => setTimeout(r, 280));
    const st = loadBrowserMeshState();
    const nowIso = new Date().toISOString();
    const selfNode = st.status.nodes.find((n) => n.isSelf);
    const selfNodeId = selfNode?.nodeId ?? st.status.selfNodeId ?? 'nd_local';
    const selfName = selfNode?.displayName ?? '本机';
    const prevLease = st.syncStatus.activeLeases.find((l) => l.threadId === req.threadId);
    const nextEpoch = (prevLease?.leaseEpoch ?? 1) + 1;
    const fencingToken = `fence_${nextEpoch}_${Date.now().toString(36)}`;
    const wipCommitOid = `${Math.random().toString(16).slice(2, 10)}${Date.now().toString(16).slice(-4)}`;
    const updatedLease: ThreadLeaseSummary = {
      threadId: req.threadId,
      holderNodeId: selfNodeId,
      holderNodeName: selfName,
      leaseEpoch: nextEpoch,
      fencingToken,
      isLocalHolder: true,
      released: false,
      wipCommitOid,
      updatedAt: nowIso,
    };
    st.syncStatus = {
      ...st.syncStatus,
      activeLeases: [
        ...st.syncStatus.activeLeases.filter((l) => l.threadId !== req.threadId),
        updatedLease,
      ],
      lastSyncedAt: nowIso,
    };
    saveBrowserMeshState();
    return {
      ok: true,
      threadId: req.threadId,
      previousHolderNodeId: prevLease?.holderNodeId ?? null,
      holderNodeId: selfNodeId,
      leaseEpoch: nextEpoch,
      fencingToken,
      wipRef: req.captureShadowWip === false ? null : `refs/keel/wip/${req.threadId}`,
      wipCommitOid,
      divergedRef: null,
      rehydrationPackBytes: 11840,
      rehydrationEstimatedTokens: 2960,
      rehydrationWasCompressed: false,
      rehydrationPreview: '已恢复最近 8 轮对话上下文、Shadow WIP 差异快照与已决决策项（<= 32 KiB 预算）。',
      skippedSecretFiles: [],
      takenOverAt: nowIso,
      message: `已在「${selfName}」接管单写租约 (epoch #${nextEpoch}) 并完成上下文水合`,
    };
  },

  async meshDiskBudgetStatus(): Promise<DiskBudgetStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<DiskBudgetStatusSnapshot>('mesh_disk_budget_status');
    }
    const st = loadBrowserMeshState();
    return buildBrowserDiskBudgetSnapshot(
      st.status.inboundPolicy.ephemeralDiskBudgetGb,
      st.diskEntries,
      st.status.selfCapabilities?.freeDiskGb ?? 142.4,
    );
  },

  async meshRunDiskGc(): Promise<DiskGcResult> {
    if (isTauriRuntime()) {
      return invoke<DiskGcResult>('mesh_run_disk_gc');
    }
    await new Promise((r) => setTimeout(r, 240));
    const st = loadBrowserMeshState();
    const kept: EphemeralDiskEntry[] = [];
    const evicted: EphemeralDiskEntry[] = [];
    for (const entry of st.diskEntries) {
      if (entry.protected || entry.tier === 'pinned' || entry.tier === 'primary') {
        kept.push(entry);
      } else {
        evicted.push(entry);
      }
    }
    const reclaimedBytes = evicted.reduce((acc, e) => acc + e.sizeBytes, 0);
    const reclaimedGb = Number((reclaimedBytes / GIB).toFixed(2));
    st.diskEntries = kept;
    const status = buildBrowserDiskBudgetSnapshot(
      st.status.inboundPolicy.ephemeralDiskBudgetGb,
      st.diskEntries,
      Number(((st.status.selfCapabilities?.freeDiskGb ?? 142.4) + reclaimedGb).toFixed(1)),
    );
    if (st.status.selfCapabilities) {
      st.status.selfCapabilities = {
        ...st.status.selfCapabilities,
        freeDiskGb: status.hostFreeGb,
      };
    }
    saveBrowserMeshState();
    return {
      ok: true,
      reclaimedBytes,
      reclaimedGb,
      evictedPaths: evicted.map((e) => e.path),
      preservedPinnedCount: status.pinnedCount,
      status,
      message:
        evicted.length > 0
          ? `已清理 ${evicted.length} 项借调缓存，回收 ${reclaimedGb.toFixed(2)} GB（保留 ${status.pinnedCount} 个 Pinned 工作区）`
          : `借调缓存已处于干净状态（保留 ${status.pinnedCount} 个 Pinned 工作区，未触碰主仓库）`,
    };
  },

  async runSharedBot(botId: string, prompt?: string | null): Promise<SharedBotRunResult> {
    if (isTauriRuntime()) {
      return invoke<SharedBotRunResult>('run_shared_bot', {
        botId,
        prompt: prompt ?? null,
      });
    }
    const startedAt = Date.now();
    await new Promise((r) => setTimeout(r, 420));
    const st = loadBrowserMeshState();
    const existing = st.bots.find((b) => b.id === botId);
    if (!existing) {
      throw new Error(`未找到共享 BOT：${botId}`);
    }
    const nowIso = new Date().toISOString();
    const ranLabel = `刚刚 · ${nowTimeStr()}`;
    const customSummary = prompt?.trim()
      ? `已完成手动指令「${prompt.trim().slice(0, 40)}」，节点 ${existing.hostNodeName} 返回状态正常。`
      : existing.id === 'bot-ops-watcher'
      ? `已核验 4 个容器与 TLS 证书有效（剩余 68 天），sg-api p99 延迟 27ms，零告警。`
      : existing.id === 'bot-ios-builder'
      ? `完成 KeelMobile.xcframework arm64 增量编译与签名校验，产物哈希已写入缓存（耗时 38s）。`
      : existing.id === 'bot-dep-auditor'
      ? `已完成 Cargo.lock 与 pnpm-lock.yaml 全量安全扫描：124 项依赖零高危漏洞，2 项次版本可平滑升级。`
      : `已在 ${existing.hostNodeName} 执行单次任务，返回健康状态（0 项告警）。`;

    const updatedBot: SharedBotRecord = {
      ...existing,
      status: 'online',
      lastRunAt: ranLabel,
      lastSummary: customSummary,
      threadId: existing.threadId ?? `bot-thread-${existing.id}`,
      updatedAt: nowIso,
    };
    st.bots = st.bots.map((b) => (b.id === updatedBot.id ? updatedBot : b));
    saveBrowserMeshState();
    const selfNodeId = st.status.selfNodeId;
    return {
      ok: true,
      bot: structuredClone(updatedBot),
      threadId: updatedBot.threadId!,
      executedLocally: Boolean(selfNodeId && updatedBot.hostNodeId === selfNodeId),
      summary: customSummary,
      ranAt: nowIso,
      durationMs: Math.max(120, Date.now() - startedAt),
    };
  },

  /* ── M4 In-App Remote Desktop Media (`keel/media/1`) & Triple-Lock Consent ── */
  async meshDesktopStatus(): Promise<DesktopMediaStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<DesktopMediaStatusSnapshot>('mesh_desktop_status');
    }
    return buildBrowserDesktopStatusSnapshot();
  },

  async meshRequestDesktopConsent(
    req: RequestDesktopConsentRequest,
  ): Promise<DesktopConsentRequestRecord> {
    if (isTauriRuntime()) {
      return invoke<DesktopConsentRequestRecord>('mesh_request_desktop_consent', { req });
    }
    pruneExpiredBrowserDesktopState();
    enforceBrowserGuardMode('ApproveNewConsent');

    const targetId = req.nodeId.trim();
    if (!targetId) {
      throw new Error('nodeId is required to request desktop consent');
    }

    const st = loadBrowserMeshState();
    const node = st.status.nodes.find((n) => n.nodeId === targetId);
    if (node?.isRevoked) {
      throw new Error(`NODE_REVOKED: cannot request desktop session for revoked node '${targetId}'`);
    }

    const peerRole = (node?.role ?? 'workstation').toLowerCase();
    if (peerRole === 'super_node' || peerRole === 'supernode' || peerRole === 'mobile') {
      recordBrowserDesktopAudit(
        'request_consent',
        targetId,
        'denied',
        `role ${peerRole} is protocol-barred from DesktopView/DesktopControl`,
      );
      throw new Error(
        `SCOPE_FORBIDDEN: ${peerRole} 角色在协议层永久禁止 DesktopView / DesktopControl`,
      );
    }

    const policy = st.status.inboundPolicy;
    if (!policy.allowDesktopView) {
      throw new Error(
        'POLICY_DISABLED: 本机未开启「允许远端观摩桌面 (DesktopView)」，请先在「设备网格」安全策略中开启。',
      );
    }
    const requestControl = Boolean(req.requestControl);
    if (requestControl && !policy.allowDesktopControl) {
      throw new Error(
        'POLICY_DISABLED: 本机未开启「允许远端键鼠控制 (DesktopControl)」，请先在「设备网格」安全策略中开启。',
      );
    }

    const requestedScopes = requestControl
      ? ['desktop_view', 'desktop_control']
      : ['desktop_view'];
    const ttlSecs = Math.max(
      30,
      Math.min(
        DESKTOP_MAX_GRANT_TTL_SECS,
        Math.round(req.ttlSecs ?? DESKTOP_DEFAULT_GRANT_TTL_SECS),
      ),
    );
    const nowMs = Date.now();
    const expiresAtMs = nowMs + DESKTOP_CONSENT_REQUEST_TTL_SECS * 1000;
    const requestId = `dcr-${randomHexBytes(12)}`;

    const record: DesktopConsentRequestRecord = {
      requestId,
      peerNodeId: targetId,
      peerDisplayName: node?.displayName ?? 'PCa · MacBook Pro',
      peerShortFingerprint: shortNodeFingerprint(targetId),
      peerRole: node?.role ?? 'workstation',
      peerPlatform: node ? `${node.os} ${node.arch}` : 'macos arm64',
      pathKind: node?.pathKind ?? 'local',
      rttMs: node?.rttMs ?? 1,
      requestedScopes,
      ttlSecs,
      allowClipboard: Boolean(req.allowClipboard),
      reason: req.reason?.trim() || '请求在 Keel 视口中实时观摩或协同调试桌面',
      createdAt: new Date(nowMs).toISOString(),
      expiresAt: new Date(expiresAtMs).toISOString(),
      remainingSecs: DESKTOP_CONSENT_REQUEST_TTL_SECS,
    };

    browserDesktopState.pendingRequests.set(requestId, {
      record,
      expiresAtMs,
    });
    recordBrowserDesktopAudit(
      'request_consent',
      targetId,
      'pending',
      `request_id=${requestId}, control=${requestControl}`,
    );
    emitBrowserDesktopStatus();
    return structuredClone(record);
  },

  async meshRespondDesktopConsent(
    req: RespondDesktopConsentRequest,
  ): Promise<DesktopMediaStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<DesktopMediaStatusSnapshot>('mesh_respond_desktop_consent', { req });
    }
    pruneExpiredBrowserDesktopState();
    const decision = req.decision.trim().toLowerCase();

    if (decision !== 'deny') {
      enforceBrowserGuardMode('ApproveNewConsent');
    }

    const requestId = req.requestId.trim();
    const pending = browserDesktopState.pendingRequests.get(requestId);
    if (!pending) {
      throw new Error('CONSENT_EXPIRED: 该确认请求已过期或已被处理（45 秒超时）');
    }
    browserDesktopState.pendingRequests.delete(requestId);

    const nowMs = Date.now();
    if (pending.expiresAtMs < nowMs) {
      throw new Error('CONSENT_EXPIRED: 确认窗口已超过 45 秒有效期，请重新发起申请');
    }

    if (decision === 'deny') {
      recordBrowserDesktopAudit(
        'respond_consent',
        pending.record.peerNodeId,
        'denied',
        '本机用户拒绝了远程桌面请求',
      );
      return emitBrowserDesktopStatus();
    }

    const st = loadBrowserMeshState();
    const policy = st.status.inboundPolicy;
    if (!policy.allowDesktopView) {
      throw new Error('POLICY_DISABLED: 本机未开启允许远端观摩桌面 (DesktopView)');
    }
    const grantControl = decision === 'control';
    if (grantControl && !policy.allowDesktopControl) {
      throw new Error('POLICY_DISABLED: 本机未开启允许远端键鼠控制 (DesktopControl)');
    }

    const peerRole = pending.record.peerRole.toLowerCase();
    if (peerRole === 'super_node' || peerRole === 'supernode' || peerRole === 'mobile') {
      throw new Error(
        `SCOPE_FORBIDDEN: ${peerRole} 角色在协议层永久禁止 DesktopView / DesktopControl`,
      );
    }

    const ttlSecs = Math.max(
      30,
      Math.min(DESKTOP_MAX_GRANT_TTL_SECS, Math.round(req.ttlSecs ?? pending.record.ttlSecs)),
    );
    const allowClipboard = req.allowClipboard ?? pending.record.allowClipboard;
    const grantId = randomHexBytes(16);
    const expiresAtMs = nowMs + ttlSecs * 1000;
    const mode = grantControl ? 'control' : 'view_only';
    const grantedScopes = grantControl ? ['desktop_view', 'desktop_control'] : ['desktop_view'];

    let mediaStreamActive = false;
    if (
      browserDesktopState.activeStream &&
      browserDesktopState.activeStream.session.targetNodeId === pending.record.peerNodeId
    ) {
      mediaStreamActive = true;
      browserDesktopState.activeStream.session.grantId = grantId;
      browserDesktopState.activeStream.session.mode = mode;
      browserDesktopState.activeStream.session.expiresAt = new Date(expiresAtMs).toISOString();
    }

    // Replace any older grant for the same peer so there is one canonical active grant per peer
    for (const [existingId, existing] of browserDesktopState.grants.entries()) {
      if (existing.record.peerNodeId === pending.record.peerNodeId) {
        browserDesktopState.grants.delete(existingId);
        browserDesktopState.lastInputSeqByGrant.delete(existingId);
      }
    }

    const grantRecord: DesktopConsentGrantRecord = {
      grantId,
      peerNodeId: pending.record.peerNodeId,
      peerDisplayName: pending.record.peerDisplayName,
      peerShortFingerprint: pending.record.peerShortFingerprint,
      mode,
      grantedScopes,
      mediaStreamActive,
      allowClipboard,
      issuedAt: new Date(nowMs).toISOString(),
      expiresAt: new Date(expiresAtMs).toISOString(),
      remainingSecs: ttlSecs,
      idleRemainingSecs: grantControl ? DESKTOP_CONTROL_IDLE_TIMEOUT_SECS : ttlSecs,
    };

    browserDesktopState.grants.set(grantId, {
      record: grantRecord,
      issuedAtMs: nowMs,
      expiresAtMs,
      lastActivityAtMs: nowMs,
    });

    recordBrowserDesktopAudit(
      'grant_consent',
      pending.record.peerNodeId,
      'approved',
      `grant_id=${grantId.slice(0, 8)} mode=${mode} ttl=${ttlSecs}s clipboard=${allowClipboard}`,
    );
    return emitBrowserDesktopStatus();
  },

  async meshDowngradeDesktopConsent(
    grantId?: string | null,
  ): Promise<DesktopMediaStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<DesktopMediaStatusSnapshot>('mesh_downgrade_desktop_consent', {
        grantId: grantId ?? null,
      });
    }
    const filterId = grantId?.trim() || null;
    for (const [gid, stored] of browserDesktopState.grants.entries()) {
      if (!filterId || filterId === gid) {
        stored.record.mode = 'view_only';
        stored.record.grantedScopes = ['desktop_view'];
      }
    }
    if (
      browserDesktopState.activeStream &&
      (!filterId || browserDesktopState.activeStream.session.grantId === filterId)
    ) {
      browserDesktopState.activeStream.session.mode = 'view_only';
    }
    recordBrowserDesktopAudit('release_all_keys', null, 'ok', 'reason=downgraded_to_view_only');
    recordBrowserDesktopAudit(
      'downgrade_consent',
      null,
      'ok',
      '已降级为仅观摩模式并释放全部按键，GuardMode 已解除',
    );
    return emitBrowserDesktopStatus();
  },

  async meshStartDesktopStream(
    req: StartDesktopStreamRequest,
  ): Promise<DesktopViewportSessionRecord> {
    if (isTauriRuntime()) {
      return invoke<DesktopViewportSessionRecord>('mesh_start_desktop_stream', { req });
    }
    pruneExpiredBrowserDesktopState();
    const targetNodeId = req.nodeId.trim();
    if (!targetNodeId) {
      throw new Error('nodeId is required to start keel/media/1 stream');
    }

    const nowMs = Date.now();
    let matchedGrant: BrowserDesktopGrant | null = null;
    for (const stored of browserDesktopState.grants.values()) {
      if (
        !isBrowserDesktopGrantActive(stored, nowMs) ||
        !stored.record.grantedScopes.includes('desktop_view')
      ) {
        continue;
      }
      if (req.grantId?.trim()) {
        if (stored.record.grantId === req.grantId.trim()) {
          matchedGrant = stored;
          break;
        }
      } else if (stored.record.peerNodeId === targetNodeId) {
        matchedGrant = stored;
        break;
      }
    }
    if (!matchedGrant) {
      throw new Error(
        'CONSENT_REQUIRED: 尚未获得目标节点的有效 DesktopView 会话授权（三重锁未就绪）',
      );
    }

    matchedGrant.record.mediaStreamActive = true;
    matchedGrant.lastActivityAtMs = nowMs;

    stopBrowserDesktopStreamOnly();

    const st = loadBrowserMeshState();
    const node = st.status.nodes.find((n) => n.nodeId === targetNodeId);
    const targetOs = node ? `${node.os} ${node.arch}` : 'macos arm64';
    const pathKind = node?.pathKind ?? 'local';
    const rttMs = node?.rttMs ?? 1;
    const width = Math.max(640, Math.min(2560, Math.round(req.maxWidth ?? 1280)));
    const height = Math.max(360, Math.min(1600, Math.round(req.maxHeight ?? 720)));
    const lossPermille = Math.max(0, Math.min(200, Math.round(req.simulatedLossPermille ?? 0)));
    const relayDegraded = pathKind === 'public_relay';
    const fecEnabled = lossPermille >= 10 && lossPermille <= 50;
    const targetFps = Math.max(10, Math.min(60, Math.round(req.maxFps ?? (relayDegraded ? 24 : 30))));
    const targetBitrateKbps = relayDegraded ? 2400 : lossPermille > 30 ? 4800 : 8400;
    const sessionId = browserDesktopState.nextSessionId++;
    const captureBackend = 'Browser Preview Telemetry (keel/media/1)';

    const session: DesktopViewportSessionRecord = {
      sessionId,
      grantId: matchedGrant.record.grantId,
      targetNodeId,
      targetDisplayName: matchedGrant.record.peerDisplayName,
      targetOs,
      mode: matchedGrant.record.mode,
      codec: 'telemetry',
      captureBackend,
      width,
      height,
      targetFps,
      currentFps: Math.min(targetFps, 20),
      targetBitrateKbps,
      pathKind,
      rttMs,
      lossPermille,
      fecEnabled,
      fecRecoveredShards: 0,
      framesSent: 0,
      framesDroppedEarly: 0,
      cursorHz: 120,
      relayDegraded,
      startedAt: new Date(nowMs).toISOString(),
      expiresAt: matchedGrant.record.expiresAt,
    };

    const runtime: BrowserDesktopStreamRuntime = {
      session,
      frameTimer: null,
      cursorTimer: null,
      frameId: 1,
      keyframeRequested: true,
      cursorPhase: 0,
      lastPointerNorm: null,
    };

    const frameIntervalMs = Math.max(50, Math.round(1000 / Math.min(targetFps, 20)));
    const effectiveFps = Math.round((1000 / frameIntervalMs) * 10) / 10;

    runtime.frameTimer = setInterval(() => {
      if (browserDesktopState.activeStream !== runtime) return;
      const grantEntry = browserDesktopState.grants.get(runtime.session.grantId);
      if (!grantEntry || !isBrowserDesktopGrantActive(grantEntry, Date.now())) {
        emergencyKillBrowserDesktop('consent_ttl_expired');
        return;
      }

      const isKeyframe = runtime.keyframeRequested || runtime.frameId % 60 === 1;
      runtime.keyframeRequested = false;
      const fecRecoveredThisFrame = runtime.session.fecEnabled && runtime.frameId % 3 === 0 ? 1 : 0;
      const captureTsMs = Date.now();

      runtime.session.framesSent += 1;
      runtime.session.currentFps = effectiveFps;
      runtime.session.fecRecoveredShards += fecRecoveredThisFrame;

      const telemetryJson = JSON.stringify({
        hostName: runtime.session.targetDisplayName,
        frameId: runtime.frameId,
        captureTsMs,
        width: runtime.session.width,
        height: runtime.session.height,
        bitrateKbps: runtime.session.targetBitrateKbps,
        fps: effectiveFps,
        lossPermille: runtime.session.lossPermille,
        fecEnabled: runtime.session.fecEnabled,
        pathKind: runtime.session.pathKind,
        backend: runtime.session.captureBackend,
      });

      const payload: DesktopFrameEventPayload = {
        sessionId: runtime.session.sessionId,
        frameId: runtime.frameId,
        codec: 'telemetry',
        isKeyframe,
        width: runtime.session.width,
        height: runtime.session.height,
        captureTsMs,
        spsPpsB64: null,
        dataB64: encodeUtf8Base64(telemetryJson),
        fecRecoveredShards: fecRecoveredThisFrame,
        bitrateKbps: runtime.session.targetBitrateKbps,
        fps: effectiveFps,
        lossPermille: runtime.session.lossPermille,
        fecEnabled: runtime.session.fecEnabled,
        relayDegraded: runtime.session.relayDegraded,
        hostName: runtime.session.targetDisplayName,
        captureBackend: runtime.session.captureBackend,
      };
      emitLocal<DesktopFrameEventPayload>('mesh:desktop-frame', payload);
      runtime.frameId += 1;
    }, frameIntervalMs);

    runtime.cursorTimer = setInterval(() => {
      if (browserDesktopState.activeStream !== runtime) return;
      let xNorm: number;
      let yNorm: number;
      if (runtime.lastPointerNorm) {
        xNorm = runtime.lastPointerNorm.x;
        yNorm = runtime.lastPointerNorm.y;
      } else {
        runtime.cursorPhase = (runtime.cursorPhase + 0.08) % (Math.PI * 2);
        xNorm = Math.round(32768 + Math.sin(runtime.cursorPhase) * 9000);
        yNorm = Math.round(32768 + Math.sin(runtime.cursorPhase * 2) * 5500);
      }
      const cursorPayload: DesktopCursorEventPayload = {
        sessionId: runtime.session.sessionId,
        displayId: 0,
        xNorm,
        yNorm,
        visible: true,
        captureTsUs: (Date.now() * 1000) >>> 0,
      };
      emitLocal<DesktopCursorEventPayload>('mesh:desktop-cursor', cursorPayload);
    }, 33);

    browserDesktopState.activeStream = runtime;
    recordBrowserDesktopAudit(
      'start_desktop_stream',
      targetNodeId,
      'ok',
      `session=${sessionId} codec=telemetry ${width}x${height}@${targetFps}fps`,
    );
    emitBrowserDesktopStatus();
    return structuredClone(session);
  },

  async meshStopDesktopSession(): Promise<DesktopMediaStatusSnapshot> {
    if (isTauriRuntime()) {
      return invoke<DesktopMediaStatusSnapshot>('mesh_stop_desktop_session');
    }
    const stopped = stopBrowserDesktopStreamOnly();
    for (const stored of browserDesktopState.grants.values()) {
      stored.record.mediaStreamActive = false;
    }
    if (stopped > 0) {
      recordBrowserDesktopAudit('release_all_keys', null, 'ok', 'reason=session_stopped');
      recordBrowserDesktopAudit('stop_desktop_session', null, 'ok', '已关闭 keel/media/1 视口流');
    }
    return emitBrowserDesktopStatus();
  },

  async meshSendDesktopInput(req: SendDesktopInputRequest): Promise<SendDesktopInputResult> {
    if (isTauriRuntime()) {
      return invoke<SendDesktopInputResult>('mesh_send_desktop_input', { req });
    }
    pruneExpiredBrowserDesktopState();
    const kind = req.kind.trim().toLowerCase();

    if (kind === 'release_all_keys') {
      recordBrowserDesktopAudit('release_all_keys', null, 'ok', 'reason=client_release_all_keys');
      return {
        accepted: true,
        suppressedByPhysicalInput: false,
        physicalSuppressRemainingMs: 0,
        detail: '已抬起全部修饰键',
      };
    }

    const nowMs = Date.now();
    const suppressMs = Math.max(0, browserDesktopState.physicalSuppressUntilMs - nowMs);
    if (suppressMs > 0) {
      return {
        accepted: false,
        suppressedByPhysicalInput: true,
        physicalSuppressRemainingMs: suppressMs,
        detail: `本机物理键鼠优先，远端输入抑制中（剩余 ${suppressMs}ms）`,
      };
    }

    const grantId = req.grantId.trim();
    const stored = browserDesktopState.grants.get(grantId);
    if (!stored || !isBrowserDesktopGrantActive(stored, nowMs)) {
      throw new Error('CONSENT_REVOKED: 未找到有效的 DesktopControl 会话授权');
    }

    const policy = loadBrowserMeshState().status.inboundPolicy;
    if (!policy.allowDesktopView || !policy.allowDesktopControl) {
      throw new Error('POLICY_DISABLED: 本机未开启允许远端键鼠控制 (DesktopControl)');
    }
    if (
      stored.record.mode !== 'control' ||
      !stored.record.grantedScopes.includes('desktop_control')
    ) {
      throw new Error('SCOPE_FORBIDDEN: 当前会话仅为只读观摩模式 (view_only)，拒绝远端输入注入');
    }
    if (!stored.record.mediaStreamActive) {
      throw new Error('MEDIA_STREAM_INACTIVE: 禁止盲注输入，请先建立 keel/media/1 实时视口流');
    }

    if (kind === 'clipboard_sync') {
      if (!stored.record.allowClipboard) {
        throw new Error('SCOPE_FORBIDDEN: 当前会话未开启剪贴板同步权限');
      }
      const b64 = req.clipboardB64 ?? '';
      if (Math.floor((b64.length * 3) / 4) > DESKTOP_MAX_CLIPBOARD_BYTES) {
        throw new Error('FRAME_TOO_LARGE: 剪贴板载荷超过 1 MiB 上限');
      }
    }

    const prevSeq = browserDesktopState.lastInputSeqByGrant.get(grantId);
    if (prevSeq !== undefined && req.inputSeq <= prevSeq) {
      return {
        accepted: false,
        suppressedByPhysicalInput: false,
        physicalSuppressRemainingMs: 0,
        detail: '丢弃过期或重复的 input_seq',
      };
    }
    browserDesktopState.lastInputSeqByGrant.set(grantId, req.inputSeq);
    stored.lastActivityAtMs = nowMs;

    if (
      kind === 'pointer_move_abs' &&
      browserDesktopState.activeStream &&
      req.xNorm !== undefined &&
      req.yNorm !== undefined
    ) {
      browserDesktopState.activeStream.lastPointerNorm = {
        x: Math.max(0, Math.min(65535, Math.round(req.xNorm))),
        y: Math.max(0, Math.min(65535, Math.round(req.yNorm))),
      };
    }

    return {
      accepted: true,
      suppressedByPhysicalInput: false,
      physicalSuppressRemainingMs: 0,
      detail: '已通过三层鉴权与媒体流绑定校验（浏览器预览模拟投递）',
    };
  },

  async meshRequestDesktopKeyframe(): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('mesh_request_desktop_keyframe');
    }
    if (browserDesktopState.activeStream) {
      browserDesktopState.activeStream.keyframeRequested = true;
      return true;
    }
    return false;
  },

  async meshEmergencyKillDesktop(reason?: string | null): Promise<EmergencyKillDesktopResult> {
    if (isTauriRuntime()) {
      return invoke<EmergencyKillDesktopResult>('mesh_emergency_kill_desktop', {
        reason: reason ?? null,
      });
    }
    return emergencyKillBrowserDesktop(reason);
  },

  async meshReportPhysicalInput(): Promise<number> {
    if (isTauriRuntime()) {
      return invoke<number>('mesh_report_physical_input');
    }
    browserDesktopState.physicalSuppressUntilMs = Date.now() + DESKTOP_PHYSICAL_SUPPRESS_MS;
    return DESKTOP_PHYSICAL_SUPPRESS_MS;
  },

  /* =========================================================================
   * AGY / ACP Unification Commands (7)
   * ========================================================================= */

  async getAcpSlashCommands(
    threadId?: string | null,
    engine?: EngineId | null,
  ): Promise<AcpSlashCommand[]> {
    if (isTauriRuntime()) {
      return invoke<AcpSlashCommand[]>('get_acp_slash_commands', {
        threadId: threadId ?? null,
        engine: engine ?? null,
      });
    }
    const base: AcpSlashCommand[] = [
      { name: 'compact', description: '压缩当前对话上下文', inputHint: '[保留重点]' },
      { name: 'plan', description: '进入只读规划与方案讨论模式', inputHint: '[目标]' },
      { name: 'review', description: '审查当前仓库 Git 变更', inputHint: '[范围]' },
    ];
    if (engine === 'AGY') {
      base.unshift(
        { name: 'swarm', description: '启动 Antigravity 原生 /swarm 多智能体协作', inputHint: '<任务目标>' },
        { name: 'grill-me', description: '通过交互式追问厘清设计决策' },
      );
    }
    return base;
  },

  async setAcpSessionMode(threadId: string, mode: string): Promise<AcpSessionModeState> {
    if (isTauriRuntime()) {
      return invoke<AcpSessionModeState>('set_acp_session_mode', { threadId, mode });
    }
    const normalized = mode.trim() || 'default';
    browserSessionModes.set(threadId, normalized);
    const res: AcpSessionModeState = {
      threadId,
      sessionId: browserSessions.get(threadId)?.sessionId ?? null,
      engine: browserSessions.get(threadId)?.engine ?? 'AGY',
      mode: normalized,
      appliedLive: true,
    };
    emitLocal('acp:mode_updated', {
      threadId: res.threadId,
      sessionId: res.sessionId,
      engine: res.engine,
      mode: res.mode,
    });
    return res;
  },

  async forkAcpSession(sourceThreadId: string, targetThreadId: string): Promise<AcpSessionInfo> {
    if (isTauriRuntime()) {
      return invoke<AcpSessionInfo>('fork_acp_session', {
        sourceThreadId,
        targetThreadId,
      });
    }
    const src = browserSessions.get(sourceThreadId);
    const forked: AcpSessionInfo = {
      sessionId: `fork-${Date.now().toString(36)}`,
      threadId: targetThreadId,
      engine: src?.engine ?? 'AGY',
      cwd: src?.cwd ?? '',
      status: 'ready',
      pid: null,
      acpSessionId: null,
      isSimulated: true,
    };
    browserSessions.set(targetThreadId, forked);
    return forked;
  },

  async getAgyDaemonStatus(): Promise<AgyDaemonStatus> {
    if (isTauriRuntime()) {
      return invoke<AgyDaemonStatus>('get_agy_daemon_status');
    }
    return {
      running: false,
      pid: null,
      activeSessions: Array.from(browserSessions.values()).filter((s) => s.engine === 'AGY').length,
      appDataDir: '~/.keel/agy-daemon',
      geminiDir: '~/.gemini',
      isolated: true,
    };
  },

  async loginAcpEngine(engine: EngineId): Promise<AcpLoginResult> {
    if (isTauriRuntime()) {
      return invoke<AcpLoginResult>('login_acp_engine', { engine });
    }
    const cmd = ENGINE_META[engine]?.cmd ?? String(engine).toLowerCase();
    return {
      ok: true,
      engine,
      authenticated: false,
      launched: false,
      command: `${cmd} login`,
      message: `浏览器预览模式：请在桌面端终端运行 \`${cmd} login\` 完成登录。`,
    };
  },

  async getAcpPlan(threadId: string): Promise<AcpPlanEntry[]> {
    if (isTauriRuntime()) {
      return invoke<AcpPlanEntry[]>('get_acp_plan', { threadId });
    }
    return browserPlansByThread.get(threadId) ?? [];
  },

  async getAcpLiveTurnSnapshot(threadId: string): Promise<AcpLiveTurnSnapshot | null> {
    if (isTauriRuntime()) {
      return invoke<AcpLiveTurnSnapshot | null>('get_acp_live_turn_snapshot', { threadId });
    }
    return null;
  },

  async getNativeSwarmSnapshot(threadId: string): Promise<NativeSwarmSnapshot> {
    if (isTauriRuntime()) {
      return invoke<NativeSwarmSnapshot>('get_native_swarm_snapshot', { threadId });
    }
    return {
      active: false,
      title: null,
      goalTitle: null,
      goalLine: null,
      threads: [],
      tasks: {},
      members: [],
      board: [],
      screenshots: [],
    };
  },

  /* =========================================================================
   * Workspace File Explorer & Confined Write Commands (3)
   * ========================================================================= */

  async workspaceListTree(
    rootPath: string,
    maxDepth?: number | null,
    maxEntries?: number | null,
  ): Promise<WorkspaceTreeResponse> {
    if (isTauriRuntime()) {
      return invoke<WorkspaceTreeResponse>('workspace_list_tree', {
        rootPath,
        maxDepth: maxDepth ?? null,
        maxEntries: maxEntries ?? null,
      });
    }
    const cleanRoot = rootPath.replace(/\/+$/, '') || '/workspace';
    const samplePaths = Array.from(browserWorkspaceFiles.keys());
    const nodes: WorkspaceTreeNode[] = [
      {
        name: 'src',
        path: `${cleanRoot}/src`,
        relativePath: 'src',
        isDirectory: true,
        size: 0,
        depth: 0,
      },
      {
        name: 'README.md',
        path: `${cleanRoot}/README.md`,
        relativePath: 'README.md',
        isDirectory: false,
        size: 512,
        depth: 0,
      },
      ...samplePaths.map((rel) => ({
        name: rel.split('/').pop() || rel,
        path: `${cleanRoot}/${rel}`,
        relativePath: rel,
        isDirectory: false,
        size: browserWorkspaceFiles.get(rel)?.length ?? 0,
        depth: Math.max(0, rel.split('/').length - 1),
      })),
    ];
    return {
      rootPath: cleanRoot,
      nodes,
      truncated: false,
    };
  },

  async workspaceSearchFiles(
    rootPath: string,
    query: string,
    limit?: number | null,
  ): Promise<WorkspaceTreeNode[]> {
    if (isTauriRuntime()) {
      return invoke<WorkspaceTreeNode[]>('workspace_search_files', {
        rootPath,
        query,
        limit: limit ?? null,
      });
    }
    const tree = await ipc.workspaceListTree(rootPath);
    const q = query.trim().toLowerCase();
    const files = tree.nodes.filter((n) => !n.isDirectory);
    const matched = q
      ? files.filter(
          (n) =>
            n.name.toLowerCase().includes(q) || n.relativePath.toLowerCase().includes(q),
        )
      : files;
    return matched.slice(0, limit ?? 40);
  },

  async workspaceWriteFile(
    path: string,
    content: string,
    repoRoot?: string | null,
  ): Promise<number> {
    if (isTauriRuntime()) {
      return invoke<number>('workspace_write_file', {
        path,
        content,
        repoRoot: repoRoot ?? null,
      });
    }
    const rel = repoRoot && path.startsWith(repoRoot)
      ? path.slice(repoRoot.length).replace(/^\/+/, '')
      : path;
    browserWorkspaceFiles.set(rel, content);
    return new TextEncoder().encode(content).length;
  },

  /* =========================================================================
   * Per-Turn Hidden Git Checkpoints, Scoped Diff, Staging, Branch & Worktree (18)
   * ========================================================================= */

  async checkpointCreate(
    repoPath: string,
    threadId: string,
    turnId: string,
    label?: string | null,
  ): Promise<TurnCheckpointRecord> {
    if (isTauriRuntime()) {
      return invoke<TurnCheckpointRecord>('checkpoint_create', {
        repoPath,
        threadId,
        turnId,
        label: label ?? null,
      });
    }
    const id = `${threadId}/${turnId}`;
    const rec: TurnCheckpointRecord = {
      checkpointId: id,
      threadId,
      turnId,
      refName: `refs/keel/checkpoints/${threadId}/${turnId}`,
      commitOid: `${Date.now().toString(16).padEnd(40, '0').slice(0, 40)}`,
      label: label?.trim() || `Turn ${turnId}`,
      filesChanged: 0,
      createdAt: new Date().toISOString(),
    };
    const existing = browserCheckpointsByThread.get(threadId) ?? [];
    browserCheckpointsByThread.set(threadId, [
      rec,
      ...existing.filter((c) => c.checkpointId !== id),
    ]);
    return rec;
  },

  async checkpointList(repoPath: string, threadId: string): Promise<TurnCheckpointRecord[]> {
    if (isTauriRuntime()) {
      return invoke<TurnCheckpointRecord[]>('checkpoint_list', { repoPath, threadId });
    }
    return browserCheckpointsByThread.get(threadId) ?? [];
  },

  async checkpointPreviewRestore(
    repoPath: string,
    checkpointRef: string,
  ): Promise<CheckpointDiffPreview> {
    if (isTauriRuntime()) {
      return invoke<CheckpointDiffPreview>('checkpoint_preview_restore', {
        repoPath,
        checkpointRef,
      });
    }
    return {
      checkpointId: checkpointRef,
      summary: '浏览器预览模式：无待恢复的本地工作区差异。',
      files: [],
    };
  },

  async checkpointRestore(
    repoPath: string,
    threadId: string,
    checkpointRef: string,
  ): Promise<CheckpointRestoreResult> {
    if (isTauriRuntime()) {
      return invoke<CheckpointRestoreResult>('checkpoint_restore', {
        repoPath,
        threadId,
        checkpointRef,
      });
    }
    const backup = await ipc.checkpointCreate(
      repoPath,
      threadId,
      `backup-${Date.now()}`,
      '自动回退前备份',
    );
    return {
      ok: true,
      checkpointId: checkpointRef,
      restoredFiles: [],
      backupCheckpointId: backup.checkpointId,
      message: '浏览器预览模式：已模拟回退检查点并生成自动备份。',
    };
  },

  async gitDiffScoped(
    repoPath: string,
    scope: string,
    baseBranch?: string | null,
  ): Promise<ScopedGitDiffResponse> {
    if (isTauriRuntime()) {
      return invoke<ScopedGitDiffResponse>('git_diff_scoped', {
        repoPath,
        scope,
        baseBranch: baseBranch ?? null,
      });
    }
    const summary = await ipc.gitDiffSummary(repoPath);
    return {
      ...summary,
      scope: scope || 'all',
      baseBranch: baseBranch ?? null,
      fileMeta: summary.files.map((f) => ({
        path: f.path,
        oldPath: null,
        status: 'modified',
        isUntracked: false,
        isBinary: false,
        hunks: [],
      })),
    };
  },

  async gitStageFile(repoPath: string, relPath: string): Promise<void> {
    if (isTauriRuntime()) {
      await invoke<void>('git_stage_file', { repoPath, relPath });
    }
  },

  async gitUnstageFile(repoPath: string, relPath: string): Promise<void> {
    if (isTauriRuntime()) {
      await invoke<void>('git_unstage_file', { repoPath, relPath });
    }
  },

  async gitStageHunk(repoPath: string, patchText: string): Promise<void> {
    if (isTauriRuntime()) {
      await invoke<void>('git_stage_hunk', { repoPath, patchText });
    }
  },

  async gitUnstageHunk(repoPath: string, patchText: string): Promise<void> {
    if (isTauriRuntime()) {
      await invoke<void>('git_unstage_hunk', { repoPath, patchText });
    }
  },

  async gitDiscardFile(
    repoPath: string,
    relPath: string,
    isUntracked?: boolean | null,
  ): Promise<void> {
    if (isTauriRuntime()) {
      await invoke<void>('git_discard_file', {
        repoPath,
        relPath,
        isUntracked: isUntracked ?? null,
      });
    }
  },

  async gitDiscardHunk(repoPath: string, patchText: string): Promise<void> {
    if (isTauriRuntime()) {
      await invoke<void>('git_discard_hunk', { repoPath, patchText });
    }
  },

  async gitCommitStaged(
    repoPath: string,
    message: string,
    stageAll?: boolean | null,
  ): Promise<GitCommitResult> {
    if (isTauriRuntime()) {
      return invoke<GitCommitResult>('git_commit_staged', {
        repoPath,
        message,
        stageAll: stageAll ?? null,
      });
    }
    const oid = Date.now().toString(16).padEnd(40, 'a').slice(0, 40);
    return {
      commitOid: oid,
      shortOid: oid.slice(0, 7),
      branch: browserCurrentBranchByRepo.get(repoPath) ?? 'main',
      summary: message.split('\n')[0] || 'commit',
      filesChanged: 1,
    };
  },

  async gitListBranches(repoPath: string): Promise<GitBranchInfo[]> {
    if (isTauriRuntime()) {
      return invoke<GitBranchInfo[]>('git_list_branches', { repoPath });
    }
    const current = browserCurrentBranchByRepo.get(repoPath) ?? 'main';
    const names = Array.from(new Set([current, 'main']));
    return names.map((name) => ({
      name,
      isCurrent: name === current,
      isRemote: false,
      upstream: `origin/${name}`,
      headOid: '0000000',
      ahead: 0,
      behind: 0,
      lastCommitSubject: 'Initial workspace snapshot',
    }));
  },

  async gitCheckoutBranch(
    repoPath: string,
    branch: string,
    createNew?: boolean | null,
  ): Promise<GitBranchInfo> {
    if (isTauriRuntime()) {
      return invoke<GitBranchInfo>('git_checkout_branch', {
        repoPath,
        branch,
        createNew: createNew ?? null,
      });
    }
    browserCurrentBranchByRepo.set(repoPath, branch);
    return {
      name: branch,
      isCurrent: true,
      isRemote: false,
      upstream: null,
      headOid: '0000000',
      ahead: 0,
      behind: 0,
      lastCommitSubject: createNew ? 'Created new branch' : 'Switched branch',
    };
  },

  async gitPushCurrentBranch(
    repoPath: string,
    remote?: string | null,
    setUpstream?: boolean | null,
  ): Promise<GitPushResult> {
    if (isTauriRuntime()) {
      return invoke<GitPushResult>('git_push_current_branch', {
        repoPath,
        remote: remote ?? null,
        setUpstream: setUpstream ?? null,
      });
    }
    const branch = browserCurrentBranchByRepo.get(repoPath) ?? 'main';
    return {
      ok: true,
      remote: remote?.trim() || 'origin',
      branch,
      output: '浏览器预览模式：已模拟推送到远端仓库。',
    };
  },

  async worktreeRichStatus(repoPath: string): Promise<WorktreeRichStatus[]> {
    if (isTauriRuntime()) {
      return invoke<WorktreeRichStatus[]>('worktree_rich_status', { repoPath });
    }
    const branch = browserCurrentBranchByRepo.get(repoPath) ?? 'main';
    return [
      {
        path: repoPath || '~/code/workspace',
        branch,
        head: '0000000',
        isMain: true,
        locked: false,
        prunable: false,
        missing: false,
        dirtyCount: 0,
        stagedCount: 0,
        unstagedCount: 0,
        untrackedCount: 0,
        ahead: 0,
        behind: 0,
        upstream: `origin/${branch}`,
      },
    ];
  },

  async worktreeMergeBack(
    repoPath: string,
    branch: string,
    targetBranch?: string | null,
  ): Promise<WorktreeMergeResult> {
    if (isTauriRuntime()) {
      return invoke<WorktreeMergeResult>('worktree_merge_back', {
        repoPath,
        branch,
        targetBranch: targetBranch ?? null,
      });
    }
    return {
      ok: true,
      sourceBranch: branch,
      targetBranch: targetBranch?.trim() || 'main',
      mergeCommitOid: null,
      fastForward: true,
      message: `浏览器预览模式：已模拟将 ${branch} 合并回 ${targetBranch?.trim() || 'main'}。`,
    };
  },

  async worktreePrune(repoPath: string): Promise<WorktreePruneResult> {
    if (isTauriRuntime()) {
      return invoke<WorktreePruneResult>('worktree_prune', { repoPath });
    }
    return {
      ok: true,
      prunedCount: 0,
      prunedEntries: [],
      output: '没有需要清理的失效 Worktree。',
    };
  },

  /* =========================================================================
   * Permission Rules, External MCP Servers & Extended Settings (10)
   * ========================================================================= */

  async listPermissionRules(repoId?: string | null): Promise<PermissionRule[]> {
    if (isTauriRuntime()) {
      return invoke<PermissionRule[]>('list_permission_rules', { repoId: repoId ?? null });
    }
    const all = loadBrowserJson<PermissionRule[]>(BROWSER_PERM_RULES_KEY, []);
    if (!repoId) return all;
    return all.filter((r) => r.scope === 'global' || r.repoId === repoId);
  },

  async upsertPermissionRule(req: UpsertPermissionRuleRequest): Promise<PermissionRule> {
    if (isTauriRuntime()) {
      return invoke<PermissionRule>('upsert_permission_rule', { req });
    }
    const all = loadBrowserJson<PermissionRule[]>(BROWSER_PERM_RULES_KEY, []);
    const id = req.id?.trim() || `perm-${Date.now().toString(36)}`;
    const existing = all.find((r) => r.id === id);
    const saved: PermissionRule = {
      id,
      scope: req.scope === 'repo' ? 'repo' : 'global',
      repoId: req.scope === 'repo' ? (req.repoId ?? null) : null,
      action: req.action === 'deny' ? 'deny' : 'allow',
      matchKind: req.matchKind,
      pattern: req.pattern.trim(),
      note: req.note?.trim() ?? '',
      createdAt: existing?.createdAt ?? new Date().toISOString(),
    };
    const next = existing
      ? all.map((r) => (r.id === id ? saved : r))
      : [saved, ...all];
    saveBrowserJson(BROWSER_PERM_RULES_KEY, next);
    return saved;
  },

  async deletePermissionRule(id: string): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('delete_permission_rule', { id });
    }
    const all = loadBrowserJson<PermissionRule[]>(BROWSER_PERM_RULES_KEY, []);
    const next = all.filter((r) => r.id !== id);
    saveBrowserJson(BROWSER_PERM_RULES_KEY, next);
    return next.length !== all.length;
  },

  async listExternalMcpServers(botId?: string | null): Promise<ExternalMcpServerRecord[]> {
    if (isTauriRuntime()) {
      return invoke<ExternalMcpServerRecord[]>('list_external_mcp_servers', {
        botId: botId ?? null,
      });
    }
    const all = loadBrowserJson<ExternalMcpServerRecord[]>(BROWSER_EXT_MCP_KEY, []);
    if (!botId) return all;
    return all.filter((s) => !s.botId || s.botId === botId);
  },

  async upsertExternalMcpServer(
    req: UpsertExternalMcpServerRequest,
  ): Promise<ExternalMcpServerRecord> {
    if (isTauriRuntime()) {
      return invoke<ExternalMcpServerRecord>('upsert_external_mcp_server', { req });
    }
    const all = loadBrowserJson<ExternalMcpServerRecord[]>(BROWSER_EXT_MCP_KEY, []);
    const id = req.id?.trim() || `mcp-${Date.now().toString(36)}`;
    const existing = all.find((s) => s.id === id);
    const saved: ExternalMcpServerRecord = {
      id,
      name: req.name.trim(),
      transport: req.transport === 'http' ? 'http' : 'stdio',
      command: req.command ?? '',
      args: req.args ?? [],
      url: req.url ?? '',
      headers: req.headers ?? {},
      env: req.env ?? {},
      enabled: req.enabled ?? true,
      botId: req.botId ?? null,
      lastProbeOk: existing?.lastProbeOk ?? null,
      lastProbeTools: existing?.lastProbeTools ?? [],
      updatedAt: new Date().toISOString(),
    };
    const next = existing
      ? all.map((s) => (s.id === id ? saved : s))
      : [...all, saved];
    saveBrowserJson(BROWSER_EXT_MCP_KEY, next);
    return saved;
  },

  async deleteExternalMcpServer(id: string): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('delete_external_mcp_server', { id });
    }
    const all = loadBrowserJson<ExternalMcpServerRecord[]>(BROWSER_EXT_MCP_KEY, []);
    const next = all.filter((s) => s.id !== id);
    saveBrowserJson(BROWSER_EXT_MCP_KEY, next);
    return next.length !== all.length;
  },

  async probeExternalMcpServer(id: string): Promise<ExternalMcpProbeResult> {
    if (isTauriRuntime()) {
      return invoke<ExternalMcpProbeResult>('probe_external_mcp_server', { id });
    }
    const all = loadBrowserJson<ExternalMcpServerRecord[]>(BROWSER_EXT_MCP_KEY, []);
    const srv = all.find((s) => s.id === id);
    return {
      id,
      name: srv?.name ?? id,
      ok: false,
      latencyMs: 0,
      protocolVersion: null,
      serverName: null,
      serverVersion: null,
      tools: [],
      error: '浏览器预览模式不支持直接探测本地 MCP 进程',
    };
  },

  async importExternalMcpConfigs(): Promise<ExternalMcpImportResult> {
    if (isTauriRuntime()) {
      return invoke<ExternalMcpImportResult>('import_external_mcp_configs');
    }
    return {
      imported: [],
      skipped: 0,
      sourcesScanned: [],
      warnings: ['浏览器预览模式无法扫描本机 ~/.gemini 或 ~/.claude.json 配置文件'],
    };
  },

  async getExtendedSettings(): Promise<ExtendedAppSettings> {
    if (isTauriRuntime()) {
      return invoke<ExtendedAppSettings>('get_extended_settings');
    }
    return loadBrowserJson<ExtendedAppSettings>(
      BROWSER_EXT_SETTINGS_KEY,
      defaultBrowserExtendedSettings(),
    );
  },

  async updateExtendedSettings(
    settings: Partial<ExtendedAppSettings>,
  ): Promise<ExtendedAppSettings> {
    if (isTauriRuntime()) {
      return invoke<ExtendedAppSettings>('update_extended_settings', { settings });
    }
    const cur = loadBrowserJson<ExtendedAppSettings>(
      BROWSER_EXT_SETTINGS_KEY,
      defaultBrowserExtendedSettings(),
    );
    const next: ExtendedAppSettings = { ...cur, ...settings };
    saveBrowserJson(BROWSER_EXT_SETTINGS_KEY, next);
    return next;
  },

  /* =========================================================================
   * Rules, Skills & Lifecycle Hooks Studio Commands (6)
   * ========================================================================= */

  async listRulesAndSkills(repoPath?: string | null): Promise<RulesAndSkillsInventory> {
    if (isTauriRuntime()) {
      return invoke<RulesAndSkillsInventory>('list_rules_and_skills', {
        repoPath: repoPath ?? null,
      });
    }
    const root = repoPath?.replace(/\/+$/, '') || null;
    const rules = root
      ? [
          {
            id: 'workspace:rule:AGENTS.md',
            name: 'AGENTS.md',
            kind: 'rule',
            scope: 'workspace',
            path: `${root}/AGENTS.md`,
            relativePath: 'AGENTS.md',
            exists: browserRuleDocs.has(`${root}/AGENTS.md`),
            description: '工作区智能体行为约定',
            sizeBytes: browserRuleDocs.get(`${root}/AGENTS.md`)?.length ?? 0,
            modifiedAt: null,
            sourceLabel: 'Workspace Root',
          },
        ]
      : [];
    return { repoPath: root, rules, skills: [] };
  },

  async readRuleOrSkill(
    path: string,
    repoPath?: string | null,
  ): Promise<RuleOrSkillDocument> {
    if (isTauriRuntime()) {
      return invoke<RuleOrSkillDocument>('read_rule_or_skill', {
        path,
        repoPath: repoPath ?? null,
      });
    }
    const content = browserRuleDocs.get(path) ?? '';
    return {
      path,
      name: path.split('/').pop() || path,
      kind: path.endsWith('SKILL.md') ? 'skill' : 'rule',
      scope: path.startsWith('~') ? 'global' : 'workspace',
      exists: browserRuleDocs.has(path),
      content,
      sizeBytes: content.length,
      modifiedAt: null,
    };
  },

  async saveRuleOrSkill(
    path: string,
    content: string,
    repoPath?: string | null,
  ): Promise<RuleOrSkillDocument> {
    if (isTauriRuntime()) {
      return invoke<RuleOrSkillDocument>('save_rule_or_skill', {
        path,
        content,
        repoPath: repoPath ?? null,
      });
    }
    browserRuleDocs.set(path, content);
    return {
      path,
      name: path.split('/').pop() || path,
      kind: path.endsWith('SKILL.md') ? 'skill' : 'rule',
      scope: path.startsWith('~') ? 'global' : 'workspace',
      exists: true,
      content,
      sizeBytes: content.length,
      modifiedAt: new Date().toISOString(),
    };
  },

  async listLifecycleHooks(repoId?: string | null): Promise<LifecycleHookRecord[]> {
    if (isTauriRuntime()) {
      return invoke<LifecycleHookRecord[]>('list_lifecycle_hooks', { repoId: repoId ?? null });
    }
    const all = loadBrowserJson<LifecycleHookRecord[]>(BROWSER_HOOKS_KEY, []);
    if (!repoId) return all;
    return all.filter((h) => !h.repoId || h.repoId === repoId);
  },

  async upsertLifecycleHook(req: UpsertLifecycleHookRequest): Promise<LifecycleHookRecord> {
    if (isTauriRuntime()) {
      return invoke<LifecycleHookRecord>('upsert_lifecycle_hook', { req });
    }
    const all = loadBrowserJson<LifecycleHookRecord[]>(BROWSER_HOOKS_KEY, []);
    const id = req.id?.trim() || `hook-${Date.now().toString(36)}`;
    const existing = all.find((h) => h.id === id);
    const now = new Date().toISOString();
    const saved: LifecycleHookRecord = {
      id,
      event: req.event,
      name: req.name?.trim() ?? '',
      matcher: req.matcher?.trim() ?? '',
      command: req.command.trim(),
      enabled: req.enabled ?? true,
      repoId: req.repoId ?? null,
      timeoutMs: req.timeoutMs ?? 10000,
      createdAt: existing?.createdAt ?? now,
      updatedAt: now,
    };
    const next = existing
      ? all.map((h) => (h.id === id ? saved : h))
      : [saved, ...all];
    saveBrowserJson(BROWSER_HOOKS_KEY, next);
    return saved;
  },

  async deleteLifecycleHook(id: string): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('delete_lifecycle_hook', { id });
    }
    const all = loadBrowserJson<LifecycleHookRecord[]>(BROWSER_HOOKS_KEY, []);
    const next = all.filter((h) => h.id !== id);
    saveBrowserJson(BROWSER_HOOKS_KEY, next);
    return next.length !== all.length;
  },

  /* =========================================================================
   * Global FTS5 Search, Thread Pin/Archive Flags & Conversation Export (5)
   * ========================================================================= */

  async rebuildMessageSearchIndex(): Promise<RebuildSearchIndexResult> {
    if (isTauriRuntime()) {
      return invoke<RebuildSearchIndexResult>('rebuild_message_search_index');
    }
    const st = loadBrowserState();
    const msgCount = st.projects.reduce((acc, p) => acc + p.stream.length, 0);
    return {
      threadsIndexed: st.projects.length,
      messagesIndexed: msgCount,
      durationMs: 2,
    };
  },

  async searchAllMessages(
    query: string,
    repo?: string | null,
    limit?: number | null,
  ): Promise<MessageSearchHit[]> {
    if (isTauriRuntime()) {
      return invoke<MessageSearchHit[]>('search_all_messages', {
        query,
        repo: repo ?? null,
        limit: limit ?? null,
      });
    }
    const q = query.trim().toLowerCase();
    if (!q) return [];
    const st = loadBrowserState();
    const maxHits = limit ?? 50;
    const hits: MessageSearchHit[] = [];
    for (const proj of st.projects) {
      if (repo && repo !== 'all' && proj.repo !== repo) continue;
      for (let i = 0; i < proj.stream.length; i += 1) {
        const item = proj.stream[i];
        const text =
          item.type === 'assistant'
            ? (() => {
                const clean = sanitizeAssistantDisplayText(item.text);
                if (clean.trim()) return clean;
                if (item.thought?.trim()) return item.thought;
                if (item.toolCalls?.length) {
                  return item.toolCalls
                    .map((tc) => [tc.toolName, tc.target].filter(Boolean).join(' '))
                    .join('\n');
                }
                return '';
              })()
            : item.type === 'user' || item.type === 'deliverable'
            ? item.text
            : item.type === 'plan_proposal'
            ? `${item.title}\n${item.summary}`
            : item.type === 'auto_summary'
            ? item.headline
            : '';
        if (!text) continue;
        const pos = text.toLowerCase().indexOf(q);
        if (pos < 0) continue;
        const start = Math.max(0, pos - 36);
        const end = Math.min(text.length, pos + q.length + 64);
        const snippet = `${start > 0 ? '…' : ''}${text.slice(start, pos)}<mark>${text.slice(
          pos,
          pos + q.length,
        )}</mark>${text.slice(pos + q.length, end)}${end < text.length ? '…' : ''}`;
        hits.push({
          threadId: proj.id,
          slug: proj.slug,
          repo: proj.repo,
          role: item.type,
          msgIndex: i,
          snippet,
          score: 1,
        });
        if (hits.length >= maxHits) return hits;
      }
    }
    return hits;
  },

  async setThreadFlags(
    threadId: string,
    pinned?: boolean | null,
    archived?: boolean | null,
  ): Promise<ThreadFlagsRecord> {
    if (isTauriRuntime()) {
      return invoke<ThreadFlagsRecord>('set_thread_flags', {
        threadId,
        pinned: pinned ?? null,
        archived: archived ?? null,
      });
    }
    const all = loadBrowserJson<ThreadFlagsRecord[]>(BROWSER_THREAD_FLAGS_KEY, []);
    const existing = all.find((f) => f.threadId === threadId);
    const saved: ThreadFlagsRecord = {
      threadId,
      pinned: pinned ?? existing?.pinned ?? false,
      archived: archived ?? existing?.archived ?? false,
      updatedAt: new Date().toISOString(),
    };
    const next = existing
      ? all.map((f) => (f.threadId === threadId ? saved : f))
      : [saved, ...all];
    saveBrowserJson(BROWSER_THREAD_FLAGS_KEY, next);
    return saved;
  },

  async listThreadFlags(): Promise<ThreadFlagsRecord[]> {
    if (isTauriRuntime()) {
      return invoke<ThreadFlagsRecord[]>('list_thread_flags');
    }
    return loadBrowserJson<ThreadFlagsRecord[]>(BROWSER_THREAD_FLAGS_KEY, []);
  },

  async exportThreadDocument(
    threadId: string,
    format: 'markdown' | 'json',
  ): Promise<ExportedThreadDocument> {
    if (isTauriRuntime()) {
      return invoke<ExportedThreadDocument>('export_thread_document', { threadId, format });
    }
    const st = loadBrowserState();
    const proj = st.projects.find((p) => p.id === threadId);
    if (!proj) throw new Error(`thread '${threadId}' not found`);
    const now = new Date().toISOString();
    const safeSlug = (proj.slug || 'thread').toLowerCase().replace(/[^a-z0-9-_]+/g, '-');
    if (format === 'json') {
      const cleanStream = proj.stream
        .filter((it) => it.type !== 'assistant' || hasVisibleAssistantContent(it))
        .map((it) =>
          it.type === 'assistant'
            ? { ...it, text: sanitizeAssistantDisplayText(it.text) }
            : it,
        );
      return {
        threadId: proj.id,
        slug: proj.slug,
        repo: proj.repo,
        format: 'json',
        filename: `keel-${safeSlug}.json`,
        mimeType: 'application/json; charset=utf-8',
        content: JSON.stringify(
          { schemaVersion: 1, exportedAt: now, thread: { ...proj, stream: cleanStream } },
          null,
          2,
        ),
        messageCount: cleanStream.length,
        exportedAt: now,
      };
    }
    const lines: string[] = [`# ${proj.slug}`, ''];
    let visibleIdx = 0;
    for (const it of proj.stream) {
      if (it.type === 'user') {
        visibleIdx += 1;
        lines.push(`### ${visibleIdx}. User (${it.time})\n\n${it.text}\n`);
      } else if (it.type === 'assistant') {
        if (!hasVisibleAssistantContent(it)) continue;
        visibleIdx += 1;
        const cleanText = sanitizeAssistantDisplayText(it.text).trim();
        const parts: string[] = [`### ${visibleIdx}. Assistant (${it.time})`];
        if (it.thought?.trim()) {
          parts.push(`<details>\n<summary>Thinking</summary>\n\n${it.thought.trim()}\n\n</details>`);
        }
        if (it.toolCalls && it.toolCalls.length > 0) {
          parts.push(
            `**Tools:**\n${it.toolCalls.map((tc) => `- \`${tc.toolName}\` (${tc.status})`).join('\n')}`,
          );
        }
        if (cleanText) {
          parts.push(cleanText);
        }
        lines.push(`${parts.join('\n\n')}\n`);
      }
    }
    return {
      threadId: proj.id,
      slug: proj.slug,
      repo: proj.repo,
      format: 'markdown',
      filename: `keel-${safeSlug}.md`,
      mimeType: 'text/markdown; charset=utf-8',
      content: lines.join('\n'),
      messageCount: visibleIdx,
      exportedAt: now,
    };
  },

  /* =========================================================================
   * Desktop Bot Scheduler & Native OS Notification / Keep-Awake / Dock Badge (7)
   * ========================================================================= */

  async botSchedulerStatus(): Promise<BotSchedulerStatus> {
    if (isTauriRuntime()) {
      return invoke<BotSchedulerStatus>('bot_scheduler_status');
    }
    return {
      running: false,
      pollIntervalSecs: 30,
      scheduledBotCount: 0,
      activeRunCount: 0,
      activeBotIds: [],
      totalTicks: 0,
      totalRunsTriggered: 0,
      startedAt: null,
      lastTickAt: null,
      lastFiredMinute: {},
    };
  },

  async readBotDiskProfile(botId: string, handle?: string): Promise<BotDiskProfile> {
    if (isTauriRuntime()) {
      return invoke<BotDiskProfile>('read_bot_disk_profile', {
        botId,
        handle: handle ?? null,
      });
    }
    const slug = (handle ?? botId).replace(/^@+/, '').trim().toLowerCase() || 'bot';
    return {
      botId,
      slug,
      soulPath: `~/.keel/bots/${slug}/SOUL.md`,
      memoryPath: `~/.keel/bots/${slug}/MEMORY.md`,
      soulMd: '',
      memoryMd: '',
      soulExists: false,
      memoryExists: false,
      timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC',
      consecutiveFailures: 0,
      configJson: '{}',
    };
  },

  async saveBotDiskProfile(params: {
    botId: string;
    handle: string;
    soulMd?: string;
    memoryMd?: string;
    timezone?: string;
    configJson?: string;
    resetCircuit?: boolean;
  }): Promise<BotDiskProfile> {
    if (isTauriRuntime()) {
      return invoke<BotDiskProfile>('save_bot_disk_profile', {
        botId: params.botId,
        handle: params.handle,
        soulMd: params.soulMd ?? null,
        memoryMd: params.memoryMd ?? null,
        timezone: params.timezone ?? null,
        configJson: params.configJson ?? null,
        resetCircuit: params.resetCircuit ?? null,
      });
    }
    const slug = params.handle.replace(/^@+/, '').trim().toLowerCase() || 'bot';
    return {
      botId: params.botId,
      slug,
      soulPath: `~/.keel/bots/${slug}/SOUL.md`,
      memoryPath: `~/.keel/bots/${slug}/MEMORY.md`,
      soulMd: params.soulMd ?? '',
      memoryMd: params.memoryMd ?? '',
      soulExists: Boolean(params.soulMd),
      memoryExists: Boolean(params.memoryMd),
      timezone: params.timezone ?? '',
      consecutiveFailures: params.resetCircuit ? 0 : 0,
      configJson: params.configJson ?? '{}',
    };
  },

  async listBotRuns(botId?: string | null, limit?: number | null): Promise<BotRunRecord[]> {
    if (isTauriRuntime()) {
      return invoke<BotRunRecord[]>('list_bot_runs', {
        botId: botId ?? null,
        limit: limit ?? null,
      });
    }
    const all = loadBrowserJson<BotRunRecord[]>(BROWSER_BOT_RUNS_KEY, []);
    const filtered = botId ? all.filter((r) => r.botId === botId) : all;
    return filtered.slice(0, limit ?? 50);
  },

  async executeSharedBotLive(botId: string, prompt?: string | null): Promise<BotRunRecord> {
    if (isTauriRuntime()) {
      return invoke<BotRunRecord>('execute_shared_bot_live', {
        botId,
        prompt: prompt ?? null,
      });
    }
    const res = await ipc.runSharedBot(botId, prompt ?? null);
    const run: BotRunRecord = {
      id: `run-${Date.now().toString(36)}`,
      botId: res.bot.id,
      botName: res.bot.name,
      triggerKind: 'manual',
      engine: res.bot.engine,
      hostNodeId: res.bot.hostNodeId,
      status: res.ok ? 'ok' : 'error',
      prompt: prompt ?? '',
      outputSummary: res.summary,
      threadId: res.threadId,
      startedAt: res.ranAt,
      finishedAt: res.ranAt,
      durationMs: res.durationMs,
    };
    const prev = loadBrowserJson<BotRunRecord[]>(BROWSER_BOT_RUNS_KEY, []);
    saveBrowserJson(BROWSER_BOT_RUNS_KEY, [run, ...prev].slice(0, 100));
    emitLocal('bot:run_completed', run);
    return run;
  },

  async desktopSendNotification(
    title: string,
    body: string,
    subtitle?: string | null,
    onlyWhenUnfocused?: boolean | null,
  ): Promise<DesktopNotificationResult> {
    const cleanTitle = summarizeNotificationText(title, { maxChars: 48, fallback: 'Keel' });
    const cleanBody = summarizeNotificationText(body, {
      maxChars: 64,
      fallback: '点击回到 Keel 查看详情',
    });
    const cleanSubtitle = subtitle
      ? summarizeNotificationText(subtitle, { maxChars: 48, fallback: '' }) || null
      : null;

    if (isTauriRuntime()) {
      return invoke<DesktopNotificationResult>('desktop_send_notification', {
        title: cleanTitle,
        body: cleanBody,
        subtitle: cleanSubtitle,
        onlyWhenUnfocused: onlyWhenUnfocused ?? null,
      });
    }
    if (onlyWhenUnfocused && typeof document !== 'undefined' && document.hasFocus()) {
      return {
        sent: false,
        skippedFocused: true,
        backend: 'web-notification',
        detail: 'skipped because window is focused',
      };
    }
    let delivered = false;
    if (typeof window !== 'undefined' && 'Notification' in window && Notification.permission === 'granted') {
      try {
        new Notification(cleanTitle, {
          body: cleanSubtitle ? `${cleanSubtitle} — ${cleanBody}` : cleanBody,
        });
        delivered = true;
      } catch {
        delivered = false;
      }
    }
    if (delivered) {
      browserNotifyState.notificationsSent += 1;
      browserNotifyState.lastNotificationAt = new Date().toISOString();
    }
    return {
      sent: delivered,
      skippedFocused: false,
      backend: 'web-notification',
      detail: delivered ? null : 'browser notification permission not granted',
    };
  },

  async desktopSetKeepAwake(enabled: boolean): Promise<DesktopNotifyStatus> {
    if (isTauriRuntime()) {
      return invoke<DesktopNotifyStatus>('desktop_set_keep_awake', { enabled });
    }
    browserNotifyState.keepAwakeEnabled = enabled;
    browserNotifyState.keepAwakeStartedAt = enabled ? new Date().toISOString() : null;
    return { ...browserNotifyState };
  },

  async desktopNotifyStatus(): Promise<DesktopNotifyStatus> {
    if (isTauriRuntime()) {
      return invoke<DesktopNotifyStatus>('desktop_notify_status');
    }
    return {
      ...browserNotifyState,
      mainWindowFocused: typeof document !== 'undefined' ? document.hasFocus() : true,
    };
  },

  async desktopSetDockBadge(count: number): Promise<DesktopNotifyStatus> {
    if (isTauriRuntime()) {
      return invoke<DesktopNotifyStatus>('desktop_set_dock_badge', { count });
    }
    browserNotifyState.dockBadgeCount = Math.max(0, Math.floor(count));
    return { ...browserNotifyState };
  },

  /* =========================================================================
   * Wave 2 Track M: Perf Store, Paginated Thread Streams & Async Probe (3)
   * ========================================================================= */

  async loadThreadStream(
    threadId: string,
    limit?: number | null,
    beforeSeq?: number | null,
  ): Promise<ThreadStreamPage> {
    if (isTauriRuntime()) {
      return invoke<ThreadStreamPage>('load_thread_stream', {
        threadId,
        limit: limit ?? null,
        beforeSeq: beforeSeq ?? null,
      });
    }
    const st = loadBrowserState();
    const proj = st.projects.find((p) => p.id === threadId);
    const all = proj?.stream ?? [];
    const pageSize = Math.max(1, Math.min(500, limit ?? 60));
    const endExclusive =
      beforeSeq != null && beforeSeq > 0 ? Math.min(all.length, beforeSeq - 1) : all.length;
    const startIdx = Math.max(0, endExclusive - pageSize);
    const slice = all.slice(startIdx, endExclusive);
    return {
      threadId,
      items: slice,
      totalCount: all.length,
      hasMore: startIdx > 0,
      oldestSeq: slice.length > 0 ? startIdx + 1 : null,
    };
  },

  async probeEnginesAsync(): Promise<EngineInfo[]> {
    if (isTauriRuntime()) {
      return invoke<EngineInfo[]>('probe_engines_async');
    }
    const probed = await ipc.probeEngines();
    const payload: EnginesProbedEvent = {
      engines: probed,
      probedAt: new Date().toISOString(),
      durationMs: 4,
      fromCache: false,
    };
    setTimeout(() => emitLocal('acp:engines_probed', payload), 0);
    return probed;
  },

  async getPerfDiagnostics(): Promise<PerfDiagnostics> {
    if (isTauriRuntime()) {
      return invoke<PerfDiagnostics>('get_perf_diagnostics');
    }
    const st = loadBrowserState();
    const totalMessages = st.projects.reduce((acc, p) => acc + p.stream.length, 0);
    return {
      dbPath: 'browser://localStorage/keel',
      dbSizeBytes: JSON.stringify(st).length,
      walSizeBytes: 0,
      journalMode: 'memory',
      totalThreads: st.projects.length,
      backfilledThreads: st.projects.length,
      totalMessages,
      activeAcpSessions: 0,
      activePtys: 0,
      pageCount: 1,
      pageSize: 4096,
      freelistCount: 0,
      collectedAt: new Date().toISOString(),
    };
  },

  /* =========================================================================
   * Wave 2 Track L: Resilience, Health Probing & Cross-Engine Handoff (4)
   * ========================================================================= */

  async probeEngineHealth(engine?: EngineId | null): Promise<EngineHealthProbeResult[]> {
    if (isTauriRuntime()) {
      return invoke<EngineHealthProbeResult[]>('probe_engine_health', {
        engine: engine ?? null,
      });
    }
    const list = INITIAL_ENGINES.filter((e) => !engine || e.id === engine);
    return list.map((info) => ({
      engineId: info.id,
      installed: info.installed,
      binaryPath: info.resolvedPath ?? null,
      version: info.version ?? null,
      authStatus: info.installed && info.supportsAcp ? 'authenticated' : 'unknown',
      ready: info.installed && info.enabled && info.supportsAcp,
      accountHint: info.installed ? '浏览器预览模式' : null,
      quotaHint: null,
      capabilities: {
        supportsResume: true,
        supportsFork: info.id === 'AGY' || info.id === 'CLAUDE',
        supportsSetMode: true,
        supportsSlashCommands: true,
        supportsPlan: true,
        supportsImage: true,
      },
      detail: info.installed ? '浏览器预览模式模拟就绪' : info.installHint || '未安装 CLI',
      loginCommandHint: info.binary ? `${info.binary} login` : null,
    }));
  },

  async previewEngineHandoff(
    threadId: string,
    targetEngine: EngineId,
  ): Promise<EngineHandoffSummary | null> {
    if (isTauriRuntime()) {
      return invoke<EngineHandoffSummary | null>('preview_engine_handoff', {
        threadId,
        targetEngine,
      });
    }
    const st = loadBrowserState();
    const proj = st.projects.find((p) => p.id === threadId);
    if (!proj || proj.stream.length === 0) return null;
    const fromEngine: EngineId =
      proj.acpEngine ??
      [...proj.stream].reverse().find((s) => s.type === 'assistant')?.engine ??
      st.settings.defaultEngine;
    const touchedFiles = proj.files.map((f) => f.path);
    const turnCount = proj.stream.filter((s) => s.type === 'user').length;
    const summaryMarkdown = `### 上下文承接摘要\n\n- 原引擎：${ENGINE_META[fromEngine]?.name ?? fromEngine}\n- 目标引擎：${ENGINE_META[targetEngine]?.name ?? targetEngine}\n- 历史轮次：${turnCount} 轮\n- 涉及文件：${touchedFiles.length} 个`;
    const promptPrefix = `[Cross-Engine Handoff Summary]\n${summaryMarkdown}\n`;
    return {
      threadId,
      fromEngine,
      toEngine: targetEngine,
      turnCount,
      touchedFiles,
      summaryMarkdown,
      promptPrefix,
      byteLen: new TextEncoder().encode(promptPrefix).length,
    };
  },

  async getEngineLoginCommand(engine: EngineId): Promise<EngineLoginCommandSpec> {
    if (isTauriRuntime()) {
      return invoke<EngineLoginCommandSpec>('get_engine_login_command', { engine });
    }
    const info = INITIAL_ENGINES.find((e) => e.id === engine);
    const displayName = info?.name ?? ENGINE_META[engine]?.name ?? engine;
    const binary = info?.binary ?? String(engine).toLowerCase();
    const args = engine === 'AGY' ? ['acp', '--login'] : ['login'];
    return {
      engineId: engine,
      displayName,
      command: binary,
      args,
      envHints: [],
      installCommand: info?.installHint || `npm i -g ${binary}`,
      instructions: `在终端运行 \`${[binary, ...args].join(' ')}\` 完成授权登录后重新探测。`,
    };
  },

  async classifyTurnErrorPreview(
    rawError: string,
    stderrTail?: string | null,
    partialSaved?: boolean | null,
  ): Promise<AcpTurnError> {
    if (isTauriRuntime()) {
      return invoke<AcpTurnError>('classify_turn_error_preview', {
        rawError,
        stderrTail: stderrTail ?? null,
        partialSaved: partialSaved ?? null,
      });
    }
    const lower = `${rawError}\n${stderrTail ?? ''}`.toLowerCase();
    const saved = Boolean(partialSaved);
    if (/(cancel|abort|已取消|手动停止)/.test(lower)) {
      return {
        kind: { type: 'cancelled' },
        title: '本轮对话已取消',
        message: saved ? '已中止当前回复，并保留已生成的部分输出。' : '已中止当前回复。',
        retryable: false,
        partialSaved: saved,
        suggestedAction: '可随时补充说明或重新发送请求',
        rawStderrTail: stderrTail ?? null,
      };
    }
    if (/(429|rate[_ ]?limit|too many requests|quota)/.test(lower)) {
      const m = /retry[- ]?after[:\s]+(\d+)/i.exec(rawError);
      const sec = m ? Number(m[1]) : 15;
      return {
        kind: { type: 'rate_limit', retryAfterSec: Number.isFinite(sec) ? sec : 15 },
        title: '触发频率限制 (429)',
        message: `上游模型服务暂时限流，建议等待 ${sec} 秒后重试。`,
        retryable: true,
        partialSaved: saved,
        suggestedAction: '稍后重试，或切换其他可用引擎续跑',
        rawStderrTail: stderrTail ?? null,
      };
    }
    if (/(401|403|unauth|invalid[_ ]?api[_ ]?key|login|expired|credential)/.test(lower)) {
      return {
        kind: { type: 'auth_expired', providerHint: '当前引擎' },
        title: '引擎认证已失效',
        message: '凭证无效、缺失或已过期，请重新登录或检查环境变量配置。',
        retryable: false,
        partialSaved: saved,
        suggestedAction: '点击「重新登录」完成授权后继续',
        rawStderrTail: stderrTail ?? null,
      };
    }
    if (/(context[_ ]?length|token limit|too long|maximum context|window)/.test(lower)) {
      return {
        kind: { type: 'context_overflow', approxTokens: null },
        title: '上下文窗口已满',
        message: '当前对话与附件内容超出模型单次上下文长度上限。',
        retryable: true,
        partialSaved: saved,
        suggestedAction: '执行 /compact 压缩上下文后重试',
        rawStderrTail: stderrTail ?? null,
      };
    }
    if (/(timeout|timed out|超时)/.test(lower)) {
      return {
        kind: { type: 'idle_timeout', idleSecs: 600 },
        title: '引擎响应超时',
        message: '长时间未收到引擎输出或工具活动，已中止本次等待。',
        retryable: true,
        partialSaved: saved,
        suggestedAction: '点击「续跑重试」继续当前任务',
        rawStderrTail: stderrTail ?? null,
      };
    }
    if (/(econn|enotfound|network|fetch failed|502|503|504|tls|dns)/.test(lower)) {
      return {
        kind: { type: 'network', detail: rawError.slice(0, 200) },
        title: '网络连接异常',
        message: rawError.slice(0, 240) || '与上游模型服务的网络连接中断。',
        retryable: true,
        partialSaved: saved,
        suggestedAction: '检查网络或代理设置后重试',
        rawStderrTail: stderrTail ?? null,
      };
    }
    return {
      kind: { type: 'unknown', detail: rawError.slice(0, 240) },
      title: '本轮执行失败',
      message: rawError.slice(0, 320) || '发生未知错误',
      retryable: true,
      partialSaved: saved,
      suggestedAction: '查看诊断详情后重试，或切换其他可用引擎续跑',
      rawStderrTail: stderrTail ?? null,
    };
  },

  /* =========================================================================
   * Wave 2 Track N: OS Sandbox, Risk Classifier, Secret Redactor & Audit (7)
   * ========================================================================= */

  async securityProbeSandbox(): Promise<SandboxCapabilityStatus> {
    if (isTauriRuntime()) {
      return invoke<SandboxCapabilityStatus>('security_probe_sandbox');
    }
    return {
      platform: typeof navigator !== 'undefined' ? navigator.platform || 'browser' : 'browser',
      backend: 'unsupported',
      supported: false,
      binaryPath: null,
      detail: '浏览器预览模式不支持调用本机 OS 沙箱（桌面端自动启用 Seatbelt / Bubblewrap）。',
    };
  },

  async securityGetSandboxPolicy(repoId: string): Promise<SandboxPolicy> {
    if (isTauriRuntime()) {
      return invoke<SandboxPolicy>('security_get_sandbox_policy', { repoId });
    }
    const all = loadBrowserJson<Record<string, SandboxPolicy>>(BROWSER_SANDBOX_POLICIES_KEY, {});
    return (
      all[repoId] ?? {
        repoId,
        enabled: false,
        allowNetwork: false,
        extraWritableDirs: [],
        hardBlockDestructiveInFullAccess: true,
        updatedAt: '',
      }
    );
  },

  async securityUpsertSandboxPolicy(req: UpsertSandboxPolicyRequest): Promise<SandboxPolicy> {
    if (isTauriRuntime()) {
      return invoke<SandboxPolicy>('security_upsert_sandbox_policy', { req });
    }
    const all = loadBrowserJson<Record<string, SandboxPolicy>>(BROWSER_SANDBOX_POLICIES_KEY, {});
    const saved: SandboxPolicy = {
      repoId: req.repoId,
      enabled: req.enabled,
      allowNetwork: req.allowNetwork,
      extraWritableDirs: req.extraWritableDirs,
      hardBlockDestructiveInFullAccess: req.hardBlockDestructiveInFullAccess,
      updatedAt: new Date().toISOString(),
    };
    all[req.repoId] = saved;
    saveBrowserJson(BROWSER_SANDBOX_POLICIES_KEY, all);
    return saved;
  },

  async securityClassifyCommand(
    command: string,
    toolName?: string | null,
  ): Promise<CommandRiskAssessment> {
    if (isTauriRuntime()) {
      return invoke<CommandRiskAssessment>('security_classify_command', {
        command,
        toolName: toolName ?? null,
      });
    }
    const clean = command.trim();
    const lower = clean.toLowerCase();
    let level: CommandRiskLevel = 'read_only';
    let score = 10;
    const reasons: string[] = [];
    if (
      /\b(rm\s+-[a-z]*[rf]|sudo|dd\s+if=|mkfs|shutdown|reboot|chmod\s+-r\s+777)\b/.test(lower) ||
      /git\s+(push\s+.*--force|reset\s+--hard|clean\s+-[a-z]*f)/.test(lower) ||
      /\b(curl|wget)\b.*\|\s*(sh|bash|zsh)\b/.test(lower)
    ) {
      level = 'destructive_or_privilege';
      score = 92;
      reasons.push('命中高危销毁或提权命令模式');
    } else if (/\b(curl|wget|npm\s+install|pnpm\s+(add|i|install)|pip\s+install|brew\s+install)\b/.test(lower)) {
      level = 'network_or_install';
      score = 65;
      reasons.push('涉及外部网络访问或依赖安装');
    } else if (/\b(pnpm\s+build|cargo\s+(build|test)|mv|cp|mkdir|touch|tee|git\s+(add|commit|checkout))\b/.test(lower)) {
      level = 'workspace_write';
      score = 40;
      reasons.push('会修改工作区文件或构建产物');
    } else {
      reasons.push('只读查询或状态检查命令');
    }
    return {
      level,
      score,
      reasons,
      segments: clean ? clean.split(/\s*(?:&&|\|\||;|\|)\s*/).filter(Boolean) : [],
      requiresHardConfirmation: level === 'destructive_or_privilege',
      summary: reasons[0] ?? '完成风险评估',
    };
  },

  async securityRedactText(text: string): Promise<RedactionResult> {
    if (isTauriRuntime()) {
      return invoke<RedactionResult>('security_redact_text', { text });
    }
    const categories = new Set<string>();
    let findingsCount = 0;
    const redactedText = text.replace(
      /\b(sk-(?:proj-|ant-)?[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16})\b/g,
      () => {
        findingsCount += 1;
        categories.add('secret_token');
        return '[REDACTED:secret_token]';
      },
    );
    return { redactedText, findingsCount, categories: Array.from(categories) };
  },

  async securityListAuditLog(
    threadId?: string | null,
    repoId?: string | null,
    riskLevel?: string | null,
    limit?: number | null,
  ): Promise<ToolAuditEntry[]> {
    if (isTauriRuntime()) {
      return invoke<ToolAuditEntry[]>('security_list_audit_log', {
        threadId: threadId ?? null,
        repoId: repoId ?? null,
        riskLevel: riskLevel ?? null,
        limit: limit ?? null,
      });
    }
    const all = loadBrowserJson<ToolAuditEntry[]>(BROWSER_TOOL_AUDIT_KEY, []);
    return all
      .filter((entry) => {
        if (threadId && entry.threadId !== threadId) return false;
        if (repoId && entry.repoId !== repoId) return false;
        if (riskLevel && entry.riskLevel !== riskLevel) return false;
        return true;
      })
      .slice(0, limit ?? 200);
  },

  async securityClearAuditLog(beforeIso?: string | null): Promise<number> {
    if (isTauriRuntime()) {
      return invoke<number>('security_clear_audit_log', {
        beforeIso: beforeIso ?? null,
      });
    }
    const all = loadBrowserJson<ToolAuditEntry[]>(BROWSER_TOOL_AUDIT_KEY, []);
    if (!beforeIso) {
      saveBrowserJson(BROWSER_TOOL_AUDIT_KEY, []);
      return all.length;
    }
    const kept = all.filter((e) => e.createdAt >= beforeIso);
    saveBrowserJson(BROWSER_TOOL_AUDIT_KEY, kept);
    return all.length - kept.length;
  },

  /* =========================================================================
   * Wave 2 Track R: Forge PR/CI/Issues, Turn-Scoped Diff & AI Self-Review (8)
   * ========================================================================= */

  async forgeDetectRepo(repoPath: string): Promise<ForgeRepoInfo> {
    if (isTauriRuntime()) {
      return invoke<ForgeRepoInfo>('forge_detect_repo', { repoPath });
    }
    const repoName = repoPath.split('/').filter(Boolean).pop() || 'workspace';
    return {
      kind: 'unknown',
      host: '',
      owner: '',
      repo: repoName,
      remoteUrl: '',
      cliAvailable: false,
      cliName: null,
      authConfigured: false,
      detail: '浏览器预览模式不支持调用本机 gh / glab / Git 远端探测',
      currentBranch: browserCurrentBranchByRepo.get(repoPath) ?? 'main',
    };
  },

  async forgeGetPrStatus(repoPath: string): Promise<ForgePrStatus | null> {
    if (isTauriRuntime()) {
      return invoke<ForgePrStatus | null>('forge_get_pr_status', { repoPath });
    }
    return null;
  },

  async forgeGetCheckLog(repoPath: string, checkIdOrUrl: string): Promise<string> {
    if (isTauriRuntime()) {
      return invoke<string>('forge_get_check_log', { repoPath, checkIdOrUrl });
    }
    return `浏览器预览模式：无法拉取远端 CI 日志（${checkIdOrUrl}）。`;
  },

  async forgeListIssues(repoPath: string, limit?: number | null): Promise<ForgeIssueItem[]> {
    if (isTauriRuntime()) {
      return invoke<ForgeIssueItem[]>('forge_list_issues', {
        repoPath,
        limit: limit ?? null,
      });
    }
    return [];
  },

  async gitDiffTurnScope(
    repoPath: string,
    threadId: string,
    checkpointRef: string,
  ): Promise<ScopedGitDiffResponse> {
    if (isTauriRuntime()) {
      return invoke<ScopedGitDiffResponse>('git_diff_turn_scope', {
        repoPath,
        threadId,
        checkpointRef,
      });
    }
    const scoped = await ipc.gitDiffScoped(repoPath, 'all');
    return { ...scoped, scope: `turn:${checkpointRef}` };
  },

  async runIndependentAiReview(req: AiSelfReviewRequest): Promise<AiSelfReviewReport> {
    if (isTauriRuntime()) {
      return invoke<AiSelfReviewReport>('run_independent_ai_review', { req });
    }
    const report: AiSelfReviewReport = {
      id: `air-${Date.now().toString(36)}`,
      threadId: req.threadId,
      scope: req.checkpointRef ? `turn:${req.checkpointRef}` : req.scope || 'all',
      engine: req.engine ?? 'AGY',
      summary: '浏览器预览模式：未发现阻塞性问题（请在实际桌面端运行真实只读 AI 自审）。',
      reviewedFiles: 0,
      reviewedFilePaths: [],
      findings: [],
      createdAt: new Date().toISOString(),
    };
    return report;
  },

  async listAiReviewFindings(threadId: string): Promise<AiReviewFinding[]> {
    if (isTauriRuntime()) {
      return invoke<AiReviewFinding[]>('list_ai_review_findings', { threadId });
    }
    const all = loadBrowserJson<AiReviewFinding[]>(BROWSER_AI_REVIEW_FINDINGS_KEY, []);
    return all.filter((f) => f.threadId === threadId);
  },

  async dismissAiReviewFinding(findingId: string, dismissed?: boolean | null): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('dismiss_ai_review_finding', {
        findingId,
        dismissed: dismissed ?? true,
      });
    }
    const all = loadBrowserJson<AiReviewFinding[]>(BROWSER_AI_REVIEW_FINDINGS_KEY, []);
    let updated = false;
    const next = all.map((f) => {
      if (f.id !== findingId) return f;
      updated = true;
      return { ...f, dismissed: dismissed ?? true };
    });
    saveBrowserJson(BROWSER_AI_REVIEW_FINDINGS_KEY, next);
    return updated;
  },

  /* =========================================================================
   * Wave 2 Track Q: Plan/Artifact Annotations, Revisions & Structured Q&A (9)
   * ========================================================================= */

  async listDocumentAnnotations(
    threadId: string,
    targetType?: string | null,
    targetId?: string | null,
  ): Promise<DocumentAnnotation[]> {
    if (isTauriRuntime()) {
      return invoke<DocumentAnnotation[]>('list_document_annotations', {
        threadId,
        targetType: targetType ?? null,
        targetId: targetId ?? null,
      });
    }
    const all = loadBrowserJson<DocumentAnnotation[]>(BROWSER_ANNOTATIONS_KEY, []);
    return all.filter((a) => {
      if (a.threadId !== threadId) return false;
      if (targetType && a.targetType !== targetType) return false;
      if (targetId && a.targetId !== targetId) return false;
      return true;
    });
  },

  async addDocumentAnnotation(req: AddDocumentAnnotationRequest): Promise<DocumentAnnotation> {
    if (isTauriRuntime()) {
      return invoke<DocumentAnnotation>('add_document_annotation', { req });
    }
    const all = loadBrowserJson<DocumentAnnotation[]>(BROWSER_ANNOTATIONS_KEY, []);
    const created: DocumentAnnotation = {
      id: `ann-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
      threadId: req.threadId,
      targetType: req.targetType,
      targetId: req.targetId,
      blockId: req.blockId,
      quote: req.quote?.trim() ?? '',
      note: req.note.trim(),
      resolved: false,
      createdAt: new Date().toISOString(),
    };
    saveBrowserJson(BROWSER_ANNOTATIONS_KEY, [...all, created]);
    return created;
  },

  async resolveDocumentAnnotation(id: string, resolved: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('resolve_document_annotation', { id, resolved });
    }
    const all = loadBrowserJson<DocumentAnnotation[]>(BROWSER_ANNOTATIONS_KEY, []);
    let found = false;
    const next = all.map((a) => {
      if (a.id !== id) return a;
      found = true;
      return { ...a, resolved };
    });
    saveBrowserJson(BROWSER_ANNOTATIONS_KEY, next);
    return found;
  },

  async deleteDocumentAnnotation(id: string): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('delete_document_annotation', { id });
    }
    const all = loadBrowserJson<DocumentAnnotation[]>(BROWSER_ANNOTATIONS_KEY, []);
    const next = all.filter((a) => a.id !== id);
    saveBrowserJson(BROWSER_ANNOTATIONS_KEY, next);
    return next.length !== all.length;
  },

  async buildAnnotationRevisionPrompt(
    threadId: string,
    targetType: string,
    targetId: string,
  ): Promise<string> {
    if (isTauriRuntime()) {
      return invoke<string>('build_annotation_revision_prompt', {
        threadId,
        targetType,
        targetId,
      });
    }
    const list = await ipc.listDocumentAnnotations(threadId, targetType, targetId);
    const unresolved = list.filter((a) => !a.resolved);
    if (unresolved.length === 0) return '';
    const kindLabel =
      targetType === 'plan'
        ? '执行方案（Plan）'
        : targetType === 'artifact'
        ? '文档产物（Artifact）'
        : '代码变更（Diff）';
    const body = unresolved
      .map((a, idx) => {
        const quote = a.quote ? `\n   原文摘录：\n   > ${a.quote.replace(/\n/g, '\n   > ')}` : '';
        return `${idx + 1}. 定位区块：\`${a.blockId}\`${quote}\n   修订意见：${a.note}`;
      })
      .join('\n\n');
    return `请根据以下 ${unresolved.length} 条行内批注，修订${kindLabel}（目标 \`${targetId}\`），逐条回应并更新对应内容：\n\n${body}\n\n请在保持未提及部分稳定的前提下完成修订，并简要总结每条批注的改动位置。`;
  },

  async listArtifactRevisions(threadId: string, artifactId: string): Promise<ArtifactRevision[]> {
    if (isTauriRuntime()) {
      return invoke<ArtifactRevision[]>('list_artifact_revisions', { threadId, artifactId });
    }
    const all = loadBrowserJson<ArtifactRevision[]>(BROWSER_ARTIFACT_REVISIONS_KEY, []);
    return all
      .filter((r) => r.threadId === threadId && r.artifactId === artifactId)
      .sort((a, b) => b.version - a.version);
  },

  async listStructuredQuestions(threadId: string): Promise<StructuredQuestionSet[]> {
    if (isTauriRuntime()) {
      return invoke<StructuredQuestionSet[]>('list_structured_questions', { threadId });
    }
    const all = loadBrowserJson<StructuredQuestionSet[]>(BROWSER_STRUCTURED_QA_KEY, []);
    return all.filter((q) => q.threadId === threadId);
  },

  async listPendingStructuredQuestions(): Promise<StructuredQuestionSet[]> {
    if (isTauriRuntime()) {
      return invoke<StructuredQuestionSet[]>('list_pending_structured_questions');
    }
    const all = loadBrowserJson<StructuredQuestionSet[]>(BROWSER_STRUCTURED_QA_KEY, []);
    return all.filter((q) => q.status === 'pending');
  },

  async createStructuredQuestions(
    req: CreateStructuredQuestionsRequest,
  ): Promise<StructuredQuestionSet> {
    if (isTauriRuntime()) {
      return invoke<StructuredQuestionSet>('create_structured_questions', { req });
    }
    const all = loadBrowserJson<StructuredQuestionSet[]>(BROWSER_STRUCTURED_QA_KEY, []);
    const created: StructuredQuestionSet = {
      id: `sqs-${Date.now().toString(36)}`,
      threadId: req.threadId,
      title: req.title.trim() || '需要确认的问题',
      contextMarkdown: req.contextMarkdown ?? null,
      questions: req.questions.map((q, qi) => ({
        ...q,
        id: q.id?.trim() || `q-${qi + 1}`,
        options: q.options.map((o, oi) => ({
          ...o,
          id: o.id?.trim() || `opt-${oi + 1}`,
        })),
      })),
      answers: null,
      status: 'pending',
      createdAt: new Date().toISOString(),
      answeredAt: null,
    };
    saveBrowserJson(BROWSER_STRUCTURED_QA_KEY, [created, ...all]);
    emitLocal('qa:questions_created', created);
    return created;
  },

  async submitStructuredQuestionAnswers(
    questionSetId: string,
    answers: StructuredQuestionAnswer[],
  ): Promise<StructuredQuestionSet> {
    if (isTauriRuntime()) {
      return invoke<StructuredQuestionSet>('submit_structured_question_answers', {
        questionSetId,
        answers,
      });
    }
    const all = loadBrowserJson<StructuredQuestionSet[]>(BROWSER_STRUCTURED_QA_KEY, []);
    const target = all.find((s) => s.id === questionSetId);
    if (!target) throw new Error(`structured question set '${questionSetId}' not found`);
    const updated: StructuredQuestionSet = {
      ...target,
      answers,
      status: 'answered',
      answeredAt: new Date().toISOString(),
    };
    saveBrowserJson(
      BROWSER_STRUCTURED_QA_KEY,
      all.map((s) => (s.id === questionSetId ? updated : s)),
    );
    return updated;
  },

  /* ── Wave 3: Menu Bar Tray & Click-to-Thread Notifications (3 commands) ── */

  async trayUpdateSummary(
    runningCount: number,
    pendingApprovalCount: number,
    items: TrayThreadSummary[],
  ): Promise<TraySummaryStatus> {
    if (isTauriRuntime()) {
      return invoke<TraySummaryStatus>('tray_update_summary', {
        runningCount,
        pendingApprovalCount,
        items,
      });
    }
    return {
      available: false,
      runningCount,
      pendingApprovalCount,
      lastNotifiedThreadId: browserLastNotifiedThreadId,
    };
  },

  async trayNotifyThreadEvent(
    threadId: string,
    title: string,
    body: string,
    subtitle?: string | null,
    onlyWhenUnfocused = true,
  ): Promise<DesktopNotificationResult> {
    const cleanTitle = summarizeNotificationText(title, { maxChars: 48, fallback: 'Keel' });
    const cleanBody = summarizeNotificationText(body, {
      maxChars: 64,
      fallback: '点击回到 Keel 查看详情',
    });
    const cleanSubtitle = subtitle
      ? summarizeNotificationText(subtitle, { maxChars: 48, fallback: '' }) || null
      : null;

    if (isTauriRuntime()) {
      return invoke<DesktopNotificationResult>('tray_notify_thread_event', {
        threadId,
        title: cleanTitle,
        body: cleanBody,
        subtitle: cleanSubtitle,
        onlyWhenUnfocused,
      });
    }
    if (onlyWhenUnfocused && typeof document !== 'undefined' && document.hasFocus()) {
      return {
        sent: false,
        skippedFocused: true,
        backend: 'web-notification',
        detail: 'skipped because window is focused',
      };
    }
    browserLastNotifiedThreadId = threadId;
    browserPendingFocusThreadId = threadId;
    emitLocal<TrayFocusThreadPayload>('tray:pending_focus', { threadId });
    return ipc.desktopSendNotification(cleanTitle, cleanBody, cleanSubtitle, onlyWhenUnfocused);
  },

  async trayConsumePendingFocusThread(): Promise<string | null> {
    if (isTauriRuntime()) {
      return invoke<string | null>('tray_consume_pending_focus_thread');
    }
    const tid = browserPendingFocusThreadId;
    browserPendingFocusThreadId = null;
    return tid;
  },

  /* ── Wave 3: Live Workspace File Watcher & Lifecycle Hooks Runner (4 commands) ── */

  async workspaceWatchStart(repoPath: string): Promise<WorkspaceWatchStatus> {
    if (isTauriRuntime()) {
      return invoke<WorkspaceWatchStatus>('workspace_watch_start', { repoPath });
    }
    const clean = repoPath.trim();
    if (clean && !browserWatchedRepos.has(clean)) {
      browserWatchedRepos.set(clean, {
        startedAt: new Date().toISOString(),
        eventsEmitted: 0,
        lastEventAt: null,
      });
    }
    return ipc.workspaceWatchStatus();
  },

  async workspaceWatchStop(repoPath?: string | null): Promise<WorkspaceWatchStatus> {
    if (isTauriRuntime()) {
      return invoke<WorkspaceWatchStatus>('workspace_watch_stop', {
        repoPath: repoPath ?? null,
      });
    }
    const clean = repoPath?.trim();
    if (!clean) {
      browserWatchedRepos.clear();
    } else {
      browserWatchedRepos.delete(clean);
    }
    return ipc.workspaceWatchStatus();
  },

  async workspaceWatchStatus(): Promise<WorkspaceWatchStatus> {
    if (isTauriRuntime()) {
      return invoke<WorkspaceWatchStatus>('workspace_watch_status');
    }
    const repos = Array.from(browserWatchedRepos.entries()).map(([path, meta]) => ({
      repoPath: path,
      startedAt: meta.startedAt,
      scannedFiles: 0,
      truncated: false,
      eventsEmitted: meta.eventsEmitted,
      lastEventAt: meta.lastEventAt,
    }));
    return {
      active: repos.length > 0,
      watchedPaths: repos.map((r) => r.repoPath),
      pollIntervalMs: 600,
      debounceMs: 350,
      maxWatchedFiles: 6000,
      totalEventsEmitted: repos.reduce((sum, r) => sum + r.eventsEmitted, 0),
      repos,
    };
  },

  async hooksListRecentRuns(limit?: number | null): Promise<HookRunRecord[]> {
    if (isTauriRuntime()) {
      return invoke<HookRunRecord[]>('hooks_list_recent_runs', {
        limit: limit ?? null,
      });
    }
    const cap = Math.max(0, Math.min(100, limit ?? 50));
    return browserHookRuns.slice(0, cap);
  },

  /* ── Wave 3: Workspace Full-Text Code Search & File Symbol Outline (2 commands) ── */

  async workspaceSearchContent(req: CodeSearchRequest): Promise<CodeSearchResponse> {
    if (isTauriRuntime()) {
      return invoke<CodeSearchResponse>('workspace_search_content', { req });
    }
    const started = performance.now();
    const q = req.query.trim();
    if (!q) {
      return {
        rootPath: req.rootPath,
        query: req.query,
        engine: 'builtin',
        totalMatches: 0,
        truncated: false,
        durationMs: 0,
        files: [],
      };
    }
    const caseSensitive = Boolean(req.caseSensitive);
    const needle = caseSensitive ? q : q.toLowerCase();
    const files: CodeSearchResponse['files'] = [];
    let totalMatches = 0;
    const maxResults = req.maxResults ?? 200;
    for (const [absPath, content] of browserWorkspaceFiles.entries()) {
      if (totalMatches >= maxResults) break;
      const lines = content.split('\n');
      const matches: CodeSearchResponse['files'][number]['matches'] = [];
      for (let i = 0; i < lines.length && totalMatches < maxResults; i += 1) {
        const lineText = lines[i];
        const hay = caseSensitive ? lineText : lineText.toLowerCase();
        const idx = hay.indexOf(needle);
        if (idx >= 0) {
          matches.push({
            line: i + 1,
            column: idx + 1,
            lineText: lineText.trimStart(),
            matchStart: Math.max(0, idx - (lineText.length - lineText.trimStart().length)),
            matchEnd: Math.max(0, idx - (lineText.length - lineText.trimStart().length) + q.length),
          });
          totalMatches += 1;
        }
      }
      if (matches.length > 0) {
        const rel = absPath.startsWith(req.rootPath)
          ? absPath.slice(req.rootPath.length).replace(/^[/\\]+/, '')
          : absPath;
        files.push({
          path: absPath,
          relativePath: rel || absPath,
          matchCount: matches.length,
          matches,
        });
      }
    }
    return {
      rootPath: req.rootPath,
      query: req.query,
      engine: 'builtin',
      totalMatches,
      truncated: totalMatches >= maxResults,
      durationMs: Math.round(performance.now() - started),
      files,
    };
  },

  async workspaceFileSymbols(path: string, repoRoot?: string | null): Promise<CodeSymbolItem[]> {
    if (isTauriRuntime()) {
      return invoke<CodeSymbolItem[]>('workspace_file_symbols', {
        path,
        repoRoot: repoRoot ?? null,
      });
    }
    const content = browserWorkspaceFiles.get(path);
    if (!content) return [];
    const out: CodeSymbolItem[] = [];
    const lines = content.split('\n');
    for (let i = 0; i < lines.length && out.length < 200; i += 1) {
      const line = lines[i];
      const fnMatch = line.match(/^\s*(?:export\s+)?(?:async\s+)?(?:function|fn|def)\s+([A-Za-z_][\w]*)/);
      if (fnMatch) {
        out.push({ name: fnMatch[1], kind: 'function', line: i + 1, detail: line.trim().slice(0, 80) });
        continue;
      }
      const clsMatch = line.match(/^\s*(?:export\s+)?(?:class|struct|interface|enum|type)\s+([A-Za-z_][\w]*)/);
      if (clsMatch) {
        const kindWord = line.match(/\b(class|struct|interface|enum|type)\b/)?.[1] as CodeSymbolItem['kind'] | undefined;
        out.push({
          name: clsMatch[1],
          kind: kindWord ?? 'type',
          line: i + 1,
          detail: line.trim().slice(0, 80),
        });
        continue;
      }
      const headingMatch = line.match(/^(#{1,4})\s+(.+)$/);
      if (headingMatch) {
        out.push({
          name: headingMatch[2].trim(),
          kind: 'heading',
          line: i + 1,
          detail: `H${headingMatch[1].length}`,
        });
      }
    }
    return out;
  },

  async systemSetupProbe(): Promise<SystemSetupSnapshot> {
    if (isTauriRuntime()) {
      return invoke<SystemSetupSnapshot>('system_setup_probe');
    }
    return {
      platform:
        typeof navigator !== 'undefined' && /mac/i.test(navigator.platform)
          ? 'macos'
          : typeof navigator !== 'undefined' && /win/i.test(navigator.platform)
          ? 'windows'
          : 'linux',
      proxy: {
        enabled: false,
        httpProxy: null,
        httpsProxy: null,
        socksProxy: null,
        noProxy: [],
        source: 'none',
      },
      permissions: [
        {
          id: 'full_disk_access',
          title: '完全磁盘访问',
          description: '让终端和 AI 工具顺畅读写桌面、文稿与项目目录，避免反复弹出系统权限框。',
          status: 'unknown',
          level: 'recommended',
          requiresRestart: true,
          canOpenSettings: true,
          canTestAction: false,
          detail: '预览模式（请在桌面端检测）',
        },
        {
          id: 'notifications',
          title: '系统通知',
          description: '后台任务完成或等待你确认操作时，通过系统横幅第一时间提醒。',
          status: 'unknown',
          level: 'recommended',
          requiresRestart: false,
          canOpenSettings: true,
          canTestAction: true,
          detail: '点击「测试通知」验证提醒效果',
        },
      ],
      needsAttentionCount: 0,
      checkedAt: new Date().toISOString(),
    };
  },

  async systemOpenPermissionSettings(permissionId: string): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>('system_open_permission_settings', { permissionId });
    }
    return false;
  },

  async systemRelaunchApp(): Promise<void> {
    if (isTauriRuntime()) {
      await invoke<void>('system_relaunch_app');
    }
  },

  /* ── Keel Account, Google OAuth & Zero-Knowledge Mesh Vault (18 commands) ── */

  async accountGetState(): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_get_state');
    }
    return refreshPreviewAccountState();
  },

  async accountSetServerUrl(serverUrl: string): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_set_server_url', { serverUrl });
    }
    setPreviewServerUrl(serverUrl);
    previewOauthPending = false;
    previewOauthAuthUrl = null;
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountProbeServer(serverUrl?: string | null): Promise<AccountServerProviders> {
    if (isTauriRuntime()) {
      return invoke<AccountServerProviders>('account_probe_server', {
        serverUrl: serverUrl ?? null,
      });
    }
    const target = serverUrl ? normalizeAccountUrl(serverUrl) : getPreviewServerUrl();
    const res = await previewAccountFetch<AccountServerProviders>(
      target,
      '/api/auth/providers',
      { method: 'GET' },
    );
    return {
      publicUrl: res.publicUrl || target,
      googleEnabled: Boolean(res.googleEnabled),
      emailAuthEnabled: res.emailAuthEnabled !== false,
      devLoginEnabled: Boolean(res.devLoginEnabled),
      version: res.version || 'dev',
    };
  },

  async accountStartGoogleLogin(
    serverUrl?: string | null,
  ): Promise<AccountOAuthStartResult> {
    if (isTauriRuntime()) {
      return invoke<AccountOAuthStartResult>('account_start_google_login', {
        serverUrl: serverUrl ?? null,
      });
    }
    const target = serverUrl ? setPreviewServerUrl(serverUrl) : getPreviewServerUrl();
    const authUrl = `${target}/api/auth/google/start?client=web&redirect_uri=${encodeURIComponent('/account')}`;
    previewOauthPending = true;
    previewOauthAuthUrl = authUrl;
    if (typeof window !== 'undefined') {
      window.open(authUrl, '_blank', 'noopener,noreferrer');
    }
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return {
      authUrl,
      callbackPort: 0,
      pending: true,
    };
  },

  async accountCancelGoogleLogin(): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_cancel_google_login');
    }
    previewOauthPending = false;
    previewOauthAuthUrl = null;
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountLoginEmail(email: string, password: string): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_login_email', { email, password });
    }
    const serverUrl = getPreviewServerUrl();
    const res = await previewAccountFetch<{ token?: string }>(serverUrl, '/api/auth/login', {
      method: 'POST',
      body: JSON.stringify({
        email,
        password,
        clientType: 'desktop',
        deviceName: 'Keel Preview',
        deviceOs: getPreviewDeviceOs(),
      }),
    });
    if (res.token) setPreviewToken(res.token);
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountRegisterEmail(
    email: string,
    password: string,
    displayName?: string | null,
  ): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_register_email', {
        email,
        password,
        displayName: displayName ?? null,
      });
    }
    const serverUrl = getPreviewServerUrl();
    const res = await previewAccountFetch<{ token?: string }>(serverUrl, '/api/auth/register', {
      method: 'POST',
      body: JSON.stringify({
        email,
        password,
        displayName: displayName?.trim() || undefined,
        clientType: 'desktop',
        deviceName: 'Keel Preview',
        deviceOs: getPreviewDeviceOs(),
      }),
    });
    if (res.token) setPreviewToken(res.token);
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountDevLogin(
    email?: string | null,
    displayName?: string | null,
    simulateGoogle = true,
  ): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_dev_login', {
        email: email ?? null,
        displayName: displayName ?? null,
        simulateGoogle,
      });
    }
    const serverUrl = getPreviewServerUrl();
    const res = await previewAccountFetch<{ token?: string }>(
      serverUrl,
      '/api/auth/dev-login',
      {
        method: 'POST',
        body: JSON.stringify({
          email: email?.trim() || undefined,
          displayName: displayName?.trim() || undefined,
          clientType: 'desktop',
          deviceName: 'Keel Preview',
          deviceOs: getPreviewDeviceOs(),
          simulateGoogle,
        }),
      },
    );
    if (res.token) setPreviewToken(res.token);
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountLogout(): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_logout');
    }
    const serverUrl = getPreviewServerUrl();
    await previewAccountFetch(serverUrl, '/api/auth/logout', { method: 'POST' }).catch(() => {});
    setPreviewToken(null);
    previewOauthPending = false;
    previewOauthAuthUrl = null;
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountRefresh(): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_refresh');
    }
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountUpdateProfile(displayName: string): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_update_profile', { displayName });
    }
    const serverUrl = getPreviewServerUrl();
    await previewAccountFetch(serverUrl, '/api/account/profile', {
      method: 'PATCH',
      body: JSON.stringify({ displayName: displayName.trim() }),
    });
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountRevokeSession(sessionId: string): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_revoke_session', { sessionId });
    }
    const serverUrl = getPreviewServerUrl();
    await previewAccountFetch(
      serverUrl,
      `/api/account/sessions/${encodeURIComponent(sessionId)}`,
      { method: 'DELETE' },
    );
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountUnlinkProvider(provider: string): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_unlink_provider', { provider });
    }
    const serverUrl = getPreviewServerUrl();
    await previewAccountFetch(
      serverUrl,
      `/api/account/providers/${encodeURIComponent(provider)}`,
      { method: 'DELETE' },
    );
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountSyncMeshDevices(): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_sync_mesh_devices');
    }
    const serverUrl = getPreviewServerUrl();
    const mesh = await this.meshGetStatus().catch(() => null);
    if (mesh?.initialized && mesh.meshId && mesh.selfNodeId) {
      await previewAccountFetch(serverUrl, '/api/account/mesh/devices/register', {
        method: 'POST',
        body: JSON.stringify({
          meshId: mesh.meshId,
          nodeId: mesh.selfNodeId,
          deviceName: mesh.meshName || 'Keel Preview Device',
          role: mesh.selfRole || 'workstation',
          os: getPreviewDeviceOs(),
          arch: 'web',
          relayUrl: mesh.relayUrl ?? null,
          capabilities: ['chat', 'mesh'],
        }),
      });
    }
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountRemoveMeshDevice(nodeId: string): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_remove_mesh_device', { nodeId });
    }
    const serverUrl = getPreviewServerUrl();
    await previewAccountFetch(
      serverUrl,
      `/api/account/mesh/devices/${encodeURIComponent(nodeId)}`,
      { method: 'DELETE' },
    );
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountBackupMeshVault(passphrase: string): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_backup_mesh_vault', { passphrase });
    }
    if (passphrase.length < 8) {
      throw new Error('恢复口令至少需要 8 个字符');
    }
    const serverUrl = getPreviewServerUrl();
    const mesh = await this.meshGetStatus().catch(() => null);
    const meshId = mesh?.meshId || 'preview-mesh-local';
    const meshName = mesh?.meshName || 'Personal Dev Mesh';
    const salt = new Uint8Array(16);
    const nonce = new Uint8Array(24);
    crypto.getRandomValues(salt);
    crypto.getRandomValues(nonce);
    const payload = new TextEncoder().encode(
      JSON.stringify({ meshId, meshName, preview: true, ts: Date.now() }),
    );
    await previewAccountFetch(serverUrl, '/api/account/mesh/recovery-vault', {
      method: 'PUT',
      body: JSON.stringify({
        meshId,
        meshFingerprint: `kmesh#${meshId.slice(0, 8)}`,
        meshName,
        vaultVersion: 1,
        kdfAlg: 'pbkdf2-hmac-sha256-v1',
        kdfIterations: 200000,
        kdfSaltB64: bytesToBase64(salt),
        cipherAlg: 'xchacha20-poly1305',
        nonceB64: bytesToBase64(nonce),
        ciphertextB64: bytesToBase64(payload),
      }),
    });
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountRestoreMeshVault(passphrase: string): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_restore_mesh_vault', { passphrase });
    }
    if (passphrase.length < 8) {
      throw new Error('恢复口令至少需要 8 个字符');
    }
    const serverUrl = getPreviewServerUrl();
    const res = await previewAccountFetch<{ vault?: unknown }>(
      serverUrl,
      '/api/account/mesh/recovery-vault',
      { method: 'GET' },
    );
    if (!res.vault) {
      throw new Error('云端暂无可恢复的加密备份');
    }
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  async accountDeleteMeshVault(): Promise<AccountStateSnapshot> {
    if (isTauriRuntime()) {
      return invoke<AccountStateSnapshot>('account_delete_mesh_vault');
    }
    const serverUrl = getPreviewServerUrl();
    await previewAccountFetch(serverUrl, '/api/account/mesh/recovery-vault', {
      method: 'DELETE',
    });
    const snap = await refreshPreviewAccountState();
    emitLocal('account:changed', snap);
    return snap;
  },

  /* ── Bot TodoList & Activity Timeline (v1.2 — 6 commands) ── */

  async listBotTodos(params?: {
    botId?: string;
    threadId?: string;
    statusFilter?: 'active' | 'closed' | 'all';
    limit?: number;
  }): Promise<BotTodoRecord[]> {
    if (isTauriRuntime()) {
      return invoke<BotTodoRecord[]>('list_bot_todos', {
        botId: params?.botId ?? null,
        threadId: params?.threadId ?? null,
        statusFilter: params?.statusFilter ?? null,
        limit: params?.limit ?? null,
      });
    }
    const all = loadBrowserJson<BotTodoDetail[]>('keel.browser.botTodos.v1', []);
    return all
      .map((d) => d.todo)
      .filter((t) => (!params?.botId || t.botId === params.botId) && (!params?.threadId || t.threadId === params.threadId))
      .slice(0, params?.limit ?? 50);
  },

  async getBotTodoDetail(todoRef: string, botId?: string): Promise<BotTodoDetail | null> {
    if (isTauriRuntime()) {
      return invoke<BotTodoDetail | null>('get_bot_todo_detail', {
        todoRef,
        botId: botId ?? null,
      });
    }
    const all = loadBrowserJson<BotTodoDetail[]>('keel.browser.botTodos.v1', []);
    const norm = todoRef.trim().replace(/^#/, '');
    return (
      all.find((d) => d.todo.id === todoRef.trim() || String(d.todo.seq) === norm) ?? null
    );
  },

  async createBotTodo(params: {
    botId: string;
    threadId: string;
    title: string;
    acceptanceCriteria?: string;
    status?: BotTodoStatus;
    priority?: string;
  }): Promise<BotTodoDetail> {
    if (isTauriRuntime()) {
      return invoke<BotTodoDetail>('create_bot_todo', {
        botId: params.botId,
        threadId: params.threadId,
        title: params.title,
        acceptanceCriteria: params.acceptanceCriteria ?? null,
        status: params.status ?? null,
        priority: params.priority ?? null,
      });
    }
    const all = loadBrowserJson<BotTodoDetail[]>('keel.browser.botTodos.v1', []);
    const nextSeq = all.reduce((m, d) => Math.max(m, d.todo.seq), 0) + 1;
    const now = new Date().toISOString();
    const id = `todo_${Date.now().toString(36)}`;
    const detail: BotTodoDetail = {
      todo: {
        id,
        seq: nextSeq,
        botId: params.botId,
        botHandle: '@bot',
        botName: 'Bot',
        threadId: params.threadId,
        title: params.title.replace(/^#\d+[\s:：.-]*/, '').trim(),
        acceptanceCriteria: params.acceptanceCriteria ?? '',
        status: params.status ?? 'todo',
        createdBy: 'user',
        createdAt: now,
        updatedAt: now,
        activityCount: 1,
      },
      activities: [
        {
          id: `act_${Date.now().toString(36)}`,
          todoId: id,
          actorKind: 'user',
          actorName: '你',
          kind: 'created',
          toStatus: params.status ?? 'todo',
          body: '',
          createdAt: now,
        },
      ],
    };
    saveBrowserJson('keel.browser.botTodos.v1', [detail, ...all]);
    emitLocal<BotTodoUpdatedEvent>('todo:updated', {
      todo: detail.todo,
      latestActivity: detail.activities[0],
    });
    return detail;
  },

  async updateBotTodo(params: {
    todoRef: string;
    status?: BotTodoStatus;
    title?: string;
    acceptanceCriteria?: string;
    assigneeBotId?: string;
    body?: string;
    forceReason?: string;
    expectedVersion?: number;
    waitingNote?: string;
  }): Promise<BotTodoDetail> {
    if (isTauriRuntime()) {
      return invoke<BotTodoDetail>('update_bot_todo', {
        todoRef: params.todoRef,
        status: params.status ?? null,
        title: params.title ?? null,
        acceptanceCriteria: params.acceptanceCriteria ?? null,
        assigneeBotId: params.assigneeBotId ?? null,
        body: params.body ?? null,
        forceReason: params.forceReason ?? null,
        expectedVersion: params.expectedVersion ?? null,
        waitingNote: params.waitingNote ?? null,
      });
    }
    const all = loadBrowserJson<BotTodoDetail[]>('keel.browser.botTodos.v1', []);
    const norm = params.todoRef.trim().replace(/^#/, '');
    const target = all.find(
      (d) => d.todo.id === params.todoRef.trim() || String(d.todo.seq) === norm,
    );
    if (!target) throw new Error(`未找到事项 ${params.todoRef}`);
    const now = new Date().toISOString();
    const nextTodo: BotTodoRecord = {
      ...target.todo,
      status: params.status ?? target.todo.status,
      title: params.title ?? target.todo.title,
      acceptanceCriteria: params.acceptanceCriteria ?? target.todo.acceptanceCriteria,
      botId: params.assigneeBotId ?? target.todo.botId,
      waitingNote: params.waitingNote ?? target.todo.waitingNote,
      version: (target.todo.version ?? 1) + 1,
      updatedAt: now,
    };
    const nextDetail: BotTodoDetail = { ...target, todo: nextTodo };
    saveBrowserJson(
      'keel.browser.botTodos.v1',
      all.map((d) => (d.todo.id === target.todo.id ? nextDetail : d)),
    );
    emitLocal<BotTodoUpdatedEvent>('todo:updated', { todo: nextTodo });
    return nextDetail;
  },

  async markBotTodoDeliverableRead(
    todoRef: string,
    botId?: string,
  ): Promise<MarkBotTodoDeliverableReadResponse> {
    if (isTauriRuntime()) {
      return invoke<MarkBotTodoDeliverableReadResponse>('mark_bot_todo_deliverable_read', {
        todoRef,
        botId: botId ?? null,
      });
    }
    const all = loadBrowserJson<BotTodoDetail[]>('keel.browser.botTodos.v1', []);
    const cleanRef = todoRef.trim();
    const norm = cleanRef.replace(/^#/, '');
    const isAll = cleanRef.toLowerCase() === 'all';
    const updatedTodos: BotTodoRecord[] = [];
    const nextAll = all.map((d) => {
      const matched = isAll
        ? Boolean(d.todo.deliverableUnread) && (!botId || d.todo.botId === botId)
        : d.todo.id === cleanRef || String(d.todo.seq) === norm;
      if (!matched) return d;
      const nextTodo: BotTodoRecord = { ...d.todo, deliverableUnread: false };
      updatedTodos.push(nextTodo);
      return { ...d, todo: nextTodo };
    });
    saveBrowserJson('keel.browser.botTodos.v1', nextAll);
    for (const todo of updatedTodos) {
      emitLocal<BotTodoUpdatedEvent>('todo:updated', { todo, latestActivity: null });
    }
    return { updatedCount: updatedTodos.length, updatedTodos };
  },

  async wakeBotTodo(todoRef: string, note?: string): Promise<AddBotTodoCommentResponse> {
    if (isTauriRuntime()) {
      return invoke<AddBotTodoCommentResponse>('wake_bot_todo', {
        todoRef,
        note: note ?? null,
      });
    }
    const detail = await ipc.getBotTodoDetail(todoRef);
    if (!detail) throw new Error(`未找到事项 ${todoRef}`);
    return { detail, enqueuedMessageId: null };
  },

  async retryDelegatedChild(childThreadId: string, prompt?: string): Promise<ProjectRun> {
    if (isTauriRuntime()) {
      return invoke<ProjectRun>('retry_delegated_child', {
        childThreadId,
        prompt: prompt ?? null,
      });
    }
    throw new Error('当前环境不支持原址重试子任务');
  },

  async addBotTodoComment(params: {
    todoRef: string;
    body: string;
    wakeBot?: boolean;
  }): Promise<AddBotTodoCommentResponse> {
    if (isTauriRuntime()) {
      return invoke<AddBotTodoCommentResponse>('add_bot_todo_comment', {
        todoRef: params.todoRef,
        body: params.body,
        wakeBot: params.wakeBot ?? null,
      });
    }
    const all = loadBrowserJson<BotTodoDetail[]>('keel.browser.botTodos.v1', []);
    const norm = params.todoRef.trim().replace(/^#/, '');
    const target = all.find(
      (d) => d.todo.id === params.todoRef.trim() || String(d.todo.seq) === norm,
    );
    if (!target) throw new Error(`未找到事项 ${params.todoRef}`);
    const now = new Date().toISOString();
    const act = {
      id: `act_${Date.now().toString(36)}`,
      todoId: target.todo.id,
      actorKind: 'user' as const,
      actorName: '你',
      kind: 'comment' as const,
      body: params.body,
      createdAt: now,
    };
    const nextDetail: BotTodoDetail = {
      ...target,
      todo: { ...target.todo, updatedAt: now },
      activities: [...target.activities, act],
    };
    saveBrowserJson(
      'keel.browser.botTodos.v1',
      all.map((d) => (d.todo.id === target.todo.id ? nextDetail : d)),
    );
    emitLocal<BotTodoUpdatedEvent>('todo:updated', {
      todo: nextDetail.todo,
      latestActivity: act,
    });
    return { detail: nextDetail, enqueuedMessageId: null };
  },

  async deleteBotTodo(todoRef: string): Promise<DeleteBotTodoResponse> {
    if (isTauriRuntime()) {
      return invoke<DeleteBotTodoResponse>('delete_bot_todo', { todoRef });
    }
    const all = loadBrowserJson<BotTodoDetail[]>('keel.browser.botTodos.v1', []);
    const norm = todoRef.trim().replace(/^#/, '');
    const target = all.find((d) => d.todo.id === todoRef.trim() || String(d.todo.seq) === norm);
    if (!target) throw new Error(`未找到事项 ${todoRef}`);
    saveBrowserJson(
      'keel.browser.botTodos.v1',
      all.filter((d) => d.todo.id !== target.todo.id),
    );
    emitLocal<BotTodoDeletedEvent>('todo:deleted', {
      todoId: target.todo.id,
      seq: target.todo.seq,
      botId: target.todo.botId,
    });
    return { deletedId: target.todo.id, seq: target.todo.seq };
  },
};

export function updaterCheck(force?: boolean, releaseTag?: string): Promise<UpdateCheckResult> {
  return ipc.updaterCheck(force, releaseTag);
}

export function updaterInstall(releaseTag?: string): Promise<UpdateInstallResult> {
  return ipc.updaterInstall(releaseTag);
}

export function updaterGetState(): Promise<UpdaterStateSnapshot> {
  return ipc.updaterGetState();
}

export function updaterMarkVersionSeen(version?: string): Promise<UpdaterStateSnapshot> {
  return ipc.updaterMarkVersionSeen(version);
}

export function updaterRelaunch(req?: UpdateRelaunchRequest): Promise<UpdateRelaunchResult> {
  return ipc.updaterRelaunch(req);
}

export function updaterTestPushWebhook(webhookUrl: string): Promise<PushWebhookTestResult> {
  return ipc.updaterTestPushWebhook(webhookUrl);
}

export type {
  AcpPermissionRequestEvent,
  AcpSessionClosedEvent,
  AcpSessionUpdateEvent,
  AcpSteerStatusEvent,
  AcpTurnFinishedEvent,
  AcpTurnStartedEvent,
  ThreadQueueSnapshot,
  DesktopAuditEntry,
  DesktopConsentGrantRecord,
  DesktopConsentRequestRecord,
  DesktopCursorEventPayload,
  DesktopFrameEventPayload,
  DesktopMediaCapsInfo,
  DesktopMediaStatusSnapshot,
  DesktopViewportSessionRecord,
  EmergencyKillDesktopResult,
  PtyExitEvent,
  PtyOutputEvent,
  RequestDesktopConsentRequest,
  RespondDesktopConsentRequest,
  SendDesktopInputRequest,
  SendDesktopInputResult,
  StartDesktopStreamRequest,
  UpdateProgressEvent,
  TrayFocusThreadPayload,
  WorkspaceFilesChangedEvent,
  HookRunRecord,
  DetectedSystemProxy,
  SystemPermissionItem,
  SystemSetupSnapshot,
  AccountStateSnapshot,
  AccountServerProviders,
  AccountUser,
  AccountLinkedProvider,
  AccountSession,
  AccountMeshDevice,
  AccountRecoveryVaultMeta,
  AccountOAuthStartResult,
  ExtensionDescriptor,
  ExtRegistryUpdatedEvent,
  ExtReloadedEvent,
  ExtRemovedEvent,
  ExtGrantsUpdatedEvent,
  ExtSettingsChangedEvent,
  ExtOriginApprovalNeededEvent,
  ExtNavigateEvent,
};

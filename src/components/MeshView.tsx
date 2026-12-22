import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  BrushCleaning,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  Folder,
  GitBranch,
  Laptop,
  Link,
  LoaderCircle,
  Monitor,
  MonitorPlay,
  Plus,
  QrCode,
  RotateCw,
  Server,
  ShieldAlert,
  ShieldLock,
  Smartphone,
  Sparkles,
  Sync,
  Terminal,
  Waypoints,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import {
  formatMeshNetworkChannelSummary,
  formatMeshNodePathTelemetry,
  formatMeshTransportFallbackBadge,
  formatMeshTransportModeBadge,
  formatMeshTransportModeLabel,
  hasConfiguredSshTarget,
} from '../lib/meshDisplay';
import type {
  DiskBudgetStatusSnapshot,
  DiskGcResult,
  LocalInboundPolicy,
  MeshConfigureNodeTransportRequest,
  MeshCreateEnrollTicketRequest,
  MeshEnrollDeviceRequest,
  MeshEnrollServerViaSshRequest,
  MeshEnrollServerViaSshResult,
  MeshEnrollTicketResult,
  MeshMailboxMode,
  MeshNodeRecord,
  MeshPrebindServerSshRequest,
  MeshPrivacyMode,
  MeshProbeNodeTransportResult,
  MeshRevokeNodeRequest,
  MeshStatusSnapshot,
  MeshSyncNowRequest,
  MeshSyncStatusSnapshot,
  MeshTransportMode,
  SshHostKeyPolicy,
} from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { DiskBudgetSlider } from './DiskBudgetSlider';
import { QrCodeSvg } from './QrCodeSvg';

export interface MeshViewProps {
  meshStatus: MeshStatusSnapshot | null;
  syncStatus: MeshSyncStatusSnapshot | null;
  diskBudget: DiskBudgetStatusSnapshot | null;
  loading?: boolean;
  probing?: boolean;
  syncing?: boolean;
  runningGc?: boolean;
  onBackToChat: () => void;
  onRefreshMesh: () => Promise<void>;
  onInitIdentity: (meshName?: string) => Promise<string[]>;
  onCreateEnrollTicket: (req: MeshCreateEnrollTicketRequest) => Promise<MeshEnrollTicketResult>;
  onEnrollDevice: (req: MeshEnrollDeviceRequest) => Promise<void>;
  onRevokeNode: (req: MeshRevokeNodeRequest) => Promise<void>;
  onUpdateInboundPolicy: (policy: LocalInboundPolicy) => Promise<void>;
  onSyncNow: (req?: MeshSyncNowRequest) => Promise<MeshSyncStatusSnapshot | null>;
  onRefreshDiskBudget: () => Promise<void>;
  onRunDiskGc: () => Promise<DiskGcResult | null>;
  onOpenRemoteDebug: (nodeId: string) => void;
  onNotify: (text: string, tone?: 'emerald' | 'amber') => void;
  guardModeEngaged?: boolean;
  onEmergencyKillDesktop?: () => Promise<void>;
  updateGiteaUrl?: string;
  updateGiteaRepo?: string;
  onStartAgentServerOnboarding?: (opts: { sshTarget?: string }) => void;
  onConfigureNodeTransport?: (
    req: MeshConfigureNodeTransportRequest,
  ) => Promise<MeshStatusSnapshot | null>;
  onProbeNodeTransport?: (nodeId: string) => Promise<MeshProbeNodeTransportResult | null>;
  onEnrollServerViaSsh?: (
    req: MeshEnrollServerViaSshRequest,
  ) => Promise<MeshEnrollServerViaSshResult | null>;
  onPrebindServerSsh?: (req: MeshPrebindServerSshRequest) => Promise<boolean>;
}

const DEFAULT_UPDATE_URL = 'https://github.com';
const DEFAULT_UPDATE_REPO = 'langchou/keel';

function shellSingleQuote(raw: string): string {
  return `'${raw.replace(/'/g, "'\\''")}'`;
}

function isSafeUnquotedUrl(raw: string): boolean {
  return raw.length > 0 && /^[A-Za-z0-9:\/.\-_~]+$/.test(raw);
}

function classifyInstallSource(rawUrl: string): 'github' | 'github_mirror' | 'gitea' {
  try {
    const parsed = new URL(rawUrl.trim());
    const host = parsed.hostname.toLowerCase();
    const pathLower = parsed.pathname.replace(/\/+$/, '').toLowerCase();
    if (
      (host === 'github.com' || host === 'www.github.com' || host === 'api.github.com') &&
      pathLower === ''
    ) {
      return 'github';
    }
    if (
      pathLower.endsWith('/latest.json') ||
      pathLower === '/https://github.com' ||
      pathLower === '/http://github.com' ||
      pathLower === '/https:/github.com' ||
      pathLower === '/http:/github.com' ||
      pathLower === '/github.com'
    ) {
      return 'github_mirror';
    }
    return 'gitea';
  } catch {
    return 'gitea';
  }
}

function buildHeadlessOneLineCommand(
  ticketUri: string,
  updateUrl?: string,
  updateRepo?: string,
): { scriptUrl: string; oneLineCommand: string; manualCommands: string } {
  const base = (updateUrl || DEFAULT_UPDATE_URL).trim().replace(/\/+$/, '') || DEFAULT_UPDATE_URL;
  const repo = (updateRepo || DEFAULT_UPDATE_REPO).trim().replace(/^\/+|\/+$/g, '') || DEFAULT_UPDATE_REPO;
  const sourceKind = classifyInstallSource(base);
  const envParts = [`KEEL_ENROLL_TICKET=${shellSingleQuote(ticketUri)}`];

  let scriptUrl: string;
  if (sourceKind === 'github') {
    scriptUrl = `https://github.com/${repo}/releases/latest/download/install-keel-server.sh`;
    if (repo !== DEFAULT_UPDATE_REPO) {
      envParts.push(`KEEL_REPO=${shellSingleQuote(repo)}`);
    }
  } else if (sourceKind === 'github_mirror') {
    if (base.toLowerCase().endsWith('/latest.json')) {
      scriptUrl = `https://github.com/${repo}/releases/latest/download/install-keel-server.sh`;
    } else {
      scriptUrl = `${base}/${repo}/releases/latest/download/install-keel-server.sh`;
      envParts.push(`KEEL_GITHUB_URL=${shellSingleQuote(base)}`);
    }
    if (repo !== DEFAULT_UPDATE_REPO) {
      envParts.push(`KEEL_REPO=${shellSingleQuote(repo)}`);
    }
  } else {
    scriptUrl = `${base}/${repo}/raw/branch/main/scripts/install-keel-server.sh`;
    envParts.push(`KEEL_SOURCE='gitea'`);
    envParts.push(`KEEL_GITEA_URL=${shellSingleQuote(base)}`);
    if (repo !== DEFAULT_UPDATE_REPO) {
      envParts.push(`KEEL_GITEA_REPO=${shellSingleQuote(repo)}`);
    }
  }

  const urlArg = isSafeUnquotedUrl(scriptUrl) ? scriptUrl : shellSingleQuote(scriptUrl);
  const oneLineCommand = `curl -fsSL ${urlArg} | ${envParts.join(' ')} bash`;
  const manualCommands = `keel-server init --host-name "$(hostname)"\nprintf '%s\\n' ${shellSingleQuote(ticketUri)} | keel-server enroll --ticket-stdin\nkeel-server run`;
  return { scriptUrl, oneLineCommand, manualCommands };
}

const GUARD_LOCK_TOOLTIP = '远程控制进行中，请先断开再修改设置';

const PRIVACY_MODES: ReadonlyArray<{
  id: MeshPrivacyMode;
  label: string;
  hint: string;
}> = [
  {
    id: 'auto',
    label: '自动（推荐）',
    hint: '优先局域网与 P2P 直连，不通时自动走加密中继（类似 Tailscale）。',
  },
  {
    id: 'direct_or_private_relay',
    label: '仅直连与自建中继',
    hint: '不经过公共中继，仅走直连或自建服务器中继。',
  },
  {
    id: 'lan_only',
    label: '仅局域网',
    hint: '仅在当前局域网内互通，不连接外网。',
  },
];

const MAILBOX_MODES: ReadonlyArray<{
  id: MeshMailboxMode;
  label: string;
  placeholder: string;
  hint: string;
}> = [
  {
    id: 'git_ref',
    label: 'Git 自动同步',
    placeholder: '远端名称（留空默认 origin）',
    hint: '离线时通过隐藏 Git 引用同步，不干扰代码分支。',
  },
  {
    id: 'folder',
    label: '云盘目录',
    placeholder: '同步目录路径（如 iCloud Drive 文件夹）',
    hint: '通过 iCloud / NAS / Syncthing 目录同步加密记录。',
  },
  {
    id: 'super_node_hub',
    label: '自建中继节点',
    placeholder: '自建服务地址（留空使用默认中继）',
    hint: '通过自己的 Linux 服务器保持实时同步。',
  },
];

function formatCompactTime(iso?: string | null): string {
  if (!iso) return '尚未同步';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

function normalizeMailboxMode(mode?: string | null): MeshMailboxMode {
  if (mode === 'folder' || mode === 'super_node_hub' || mode === 'git_ref') return mode;
  return 'git_ref';
}

function formatRoleLabel(role: string): string {
  const r = role.toLowerCase();
  if (r === 'admin' || r === 'workstation') return '电脑';
  if (r === 'super_node' || r === 'supernode' || r === 'runner') return '服务器';
  if (r === 'mobile') return '手机';
  return role;
}

function formatOsBadge(os: string, arch: string): string {
  const lower = os.toLowerCase();
  const osName =
    lower === 'macos' || lower === 'darwin'
      ? 'macOS'
      : lower === 'windows' || lower === 'win32'
      ? 'Windows'
      : lower === 'linux'
      ? 'Linux'
      : lower === 'ios'
      ? 'iPhone'
      : os;
  return arch ? `${osName} · ${arch}` : osName;
}

const TRANSPORT_MODES: ReadonlyArray<{
  id: MeshTransportMode;
  label: string;
}> = [
  { id: 'auto', label: '自动 (SSH 优先)' },
  { id: 'ssh', label: '仅 SSH' },
  { id: 'p2p', label: '仅 P2P' },
];

const HOST_KEY_POLICIES: ReadonlyArray<{
  id: SshHostKeyPolicy;
  label: string;
}> = [
  { id: 'accept_new', label: '首次信任 (accept-new)' },
  { id: 'strict', label: '严格校验 (strict)' },
];

interface NodeSshDraft {
  transportMode: MeshTransportMode;
  sshTarget: string;
  sshPort: string;
  remoteApiPort: string;
  sshIdentityFile: string;
  hostKeyPolicy: SshHostKeyPolicy;
  showMore: boolean;
}

interface NodeSshFeedback {
  tone: 'ok' | 'warn' | 'danger';
  text: string;
}

function parsePortField(raw: string): { ok: true; value: number | null } | { ok: false } {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: true, value: null };
  if (!/^\d{1,5}$/.test(trimmed)) return { ok: false };
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isInteger(parsed) || parsed < 1 || parsed > 65535) return { ok: false };
  return { ok: true, value: parsed };
}

function buildInitialNodeSshDraft(node: MeshNodeRecord): NodeSshDraft {
  const hasTarget = Boolean(node.sshTarget?.trim());
  const mode: MeshTransportMode = hasTarget
    ? node.transportMode ?? 'auto'
    : node.transportMode === 'ssh'
    ? 'ssh'
    : 'auto';
  return {
    transportMode: mode,
    sshTarget: node.sshTarget ?? '',
    sshPort: node.sshPort ? String(node.sshPort) : '',
    remoteApiPort: String(node.remoteApiPort && node.remoteApiPort > 0 ? node.remoteApiPort : 8790),
    sshIdentityFile: node.sshIdentityFile ?? '',
    hostKeyPolicy: node.hostKeyPolicy === 'strict' ? 'strict' : 'accept_new',
    showMore: Boolean(
      node.sshPort ||
        node.sshIdentityFile ||
        (node.remoteApiPort && node.remoteApiPort !== 8790) ||
        node.hostKeyPolicy === 'strict',
    ),
  };
}

function formatPathTelemetry(node: MeshNodeRecord) {
  return formatMeshNodePathTelemetry(node);
}

function formatTransportFallbackBadge(node: MeshNodeRecord) {
  return formatMeshTransportFallbackBadge(node);
}

function formatSasDisplay(code: string): string {
  const clean = code.replace(/\D/g, '');
  if (clean.length === 6) return `${clean.slice(0, 3)} ${clean.slice(3)}`;
  return code;
}

function NodeDeviceIcon({ node }: { node: MeshNodeRecord }) {
  const role = node.role.toLowerCase();
  const os = node.os.toLowerCase();
  if (role === 'mobile' || os === 'ios' || os === 'android') {
    return <Smartphone size={15} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />;
  }
  if (role.includes('super') || role === 'runner' || node.platform === 'server') {
    return <Server size={15} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />;
  }
  if (os === 'windows') {
    return <Monitor size={15} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />;
  }
  return <Laptop size={15} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />;
}

export function MeshView({
  meshStatus,
  syncStatus,
  diskBudget,
  loading = false,
  probing = false,
  syncing = false,
  runningGc = false,
  onBackToChat,
  onRefreshMesh,
  onInitIdentity,
  onCreateEnrollTicket,
  onEnrollDevice,
  onRevokeNode,
  onUpdateInboundPolicy,
  onSyncNow,
  onRefreshDiskBudget,
  onRunDiskGc,
  onOpenRemoteDebug,
  onNotify,
  guardModeEngaged = false,
  onEmergencyKillDesktop,
  updateGiteaUrl,
  updateGiteaRepo,
  onStartAgentServerOnboarding,
  onConfigureNodeTransport,
  onProbeNodeTransport,
  onEnrollServerViaSsh,
  onPrebindServerSsh,
}: MeshViewProps) {
  const joinIme = useImeGuard();
  const portIme = useImeGuard();
  const syncPathIme = useImeGuard();
  const sshIme = useImeGuard();

  const autoInitTriedRef = useRef(false);
  const [initializing, setInitializing] = useState(false);

  const [enrollPanelOpen, setEnrollPanelOpen] = useState(false);
  const [targetRole, setTargetRole] = useState<string>('workstation');
  const [creatingTicket, setCreatingTicket] = useState(false);
  const [activeTicket, setActiveTicket] = useState<MeshEnrollTicketResult | null>(null);
  const [sshTargetDraft, setSshTargetDraft] = useState('');
  const [showManualServerCmds, setShowManualServerCmds] = useState(false);
  const [showPureSshAdvanced, setShowPureSshAdvanced] = useState(false);
  const [pureSshPortDraft, setPureSshPortDraft] = useState('');
  const [pureSshRemoteApiPortDraft, setPureSshRemoteApiPortDraft] = useState('8790');
  const [pureSshIdentityDraft, setPureSshIdentityDraft] = useState('');
  const [pureSshHostNameDraft, setPureSshHostNameDraft] = useState('');
  const [pureSshHostKeyPolicy, setPureSshHostKeyPolicy] = useState<SshHostKeyPolicy>('accept_new');
  const [pureSshEnrolling, setPureSshEnrolling] = useState(false);
  const [pureSshFeedback, setPureSshFeedback] = useState<NodeSshFeedback | null>(null);

  const [expandedSshNodeId, setExpandedSshNodeId] = useState<string | null>(null);
  const [sshDraftsByNode, setSshDraftsByNode] = useState<Record<string, NodeSshDraft>>({});
  const [savingSshNodeId, setSavingSshNodeId] = useState<string | null>(null);
  const [sshFeedbackByNode, setSshFeedbackByNode] = useState<Record<string, NodeSshFeedback>>({});

  const [joinPanelOpen, setJoinPanelOpen] = useState(false);
  const [joinUriDraft, setJoinUriDraft] = useState('');
  const [enrolling, setEnrolling] = useState(false);

  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [confirmRevokeId, setConfirmRevokeId] = useState<string | null>(null);
  const [revokingId, setRevokingId] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [portDraft, setPortDraft] = useState('');
  const [savingPolicy, setSavingPolicy] = useState(false);
  const [killingDesktop, setKillingDesktop] = useState(false);

  const [mailboxModeDraft, setMailboxModeDraft] = useState<MeshMailboxMode>(() =>
    normalizeMailboxMode(syncStatus?.mailboxMode),
  );
  const [mailboxPathDraft, setMailboxPathDraft] = useState(() => syncStatus?.mailboxTarget ?? '');
  const [lastGcSummary, setLastGcSummary] = useState<string | null>(null);

  const initialized = Boolean(meshStatus?.initialized);

  // Zero-friction auto-init: opening Keel Connect automatically prepares local identity
  useEffect(() => {
    if (initialized || loading || initializing || guardModeEngaged || autoInitTriedRef.current) {
      return;
    }
    autoInitTriedRef.current = true;
    setInitializing(true);
    void onInitIdentity('Keel Connect')
      .catch(() => {
        // User can retry via button if auto-init failed
      })
      .finally(() => {
        setInitializing(false);
      });
  }, [initialized, loading, initializing, guardModeEngaged, onInitIdentity]);

  useEffect(() => {
    if (guardModeEngaged) {
      setConfirmRevokeId(null);
    }
  }, [guardModeEngaged]);

  useEffect(() => {
    if (!syncStatus) return;
    setMailboxModeDraft(normalizeMailboxMode(syncStatus.mailboxMode));
    if (syncStatus.mailboxTarget) {
      setMailboxPathDraft((cur) => (cur.trim() ? cur : syncStatus.mailboxTarget));
    }
  }, [syncStatus?.mailboxMode, syncStatus?.mailboxTarget]);

  const nodes = meshStatus?.nodes ?? [];
  const policy: LocalInboundPolicy = meshStatus?.inboundPolicy ?? {
    allowRemoteExec: false,
    allowTunnelPorts: [],
    allowDesktopView: false,
    allowDesktopControl: false,
    privacyMode: 'auto',
    ephemeralDiskBudgetGb: 8,
  };

  const activePrivacyMode: MeshPrivacyMode =
    policy.privacyMode === 'direct_or_private_relay' || policy.privacyMode === 'lan_only'
      ? policy.privacyMode
      : 'auto';

  const currentPrivacyMeta =
    PRIVACY_MODES.find((m) => m.id === activePrivacyMode) ?? PRIVACY_MODES[0];

  const sortedNodes = useMemo(() => {
    return [...nodes]
      .filter((n) => !n.isRevoked)
      .sort((a, b) => {
        if (a.isSelf !== b.isSelf) return a.isSelf ? -1 : 1;
        if (a.online !== b.online) return a.online ? -1 : 1;
        return a.displayName.localeCompare(b.displayName);
      });
  }, [nodes]);

  const networkChannelBadge = useMemo(
    () => formatMeshNetworkChannelSummary(sortedNodes),
    [sortedNodes],
  );

  const copyText = (key: string, value: string, label: string) => {
    navigator.clipboard?.writeText(value).catch(() => {});
    setCopiedKey(key);
    onNotify(`已复制${label}`, 'emerald');
    window.setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1500);
  };

  const handleEmergencyKill = async () => {
    if (!onEmergencyKillDesktop || killingDesktop) return;
    setKillingDesktop(true);
    try {
      await onEmergencyKillDesktop();
    } finally {
      setKillingDesktop(false);
    }
  };

  const handleGenerateTicket = async (roleOverride?: string) => {
    if (guardModeEngaged || creatingTicket) return;
    const role = roleOverride ?? targetRole;
    if (roleOverride) {
      setTargetRole(roleOverride);
    }
    setCreatingTicket(true);
    try {
      const ticket = await onCreateEnrollTicket({
        targetRole: role,
        ttlSecs: 600,
        relayUrl: meshStatus?.relayUrl ?? null,
      });
      setActiveTicket(ticket);
      setEnrollPanelOpen(true);
      setJoinPanelOpen(false);
    } catch {
      // onCreateEnrollTicket already surfaces user-visible notification
    } finally {
      setCreatingTicket(false);
    }
  };

  const handleJoinSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (joinIme.isComposingOrRecent() || enrolling) return;
    const uri = joinUriDraft.trim();
    if (!uri) return;
    const digitsOnly = uri.replace(/[\s-]+/g, '');
    if (/^\d{6}$/.test(digitsOnly)) {
      onNotify(
        '这是 6 位安全核对码，不是配对码。请在另一台电脑点击「复制配对码」，粘贴 keel://enroll?v=2&t=... 完整配对码。',
        'amber',
      );
      return;
    }
    if (uri.startsWith('keel://pair?')) {
      onNotify(
        '这是旧版配对链接，请在另一台电脑的「Keel Connect → 添加设备 → 电脑 / 手机」点击「复制配对码」。',
        'amber',
      );
      return;
    }
    setEnrolling(true);
    try {
      await onEnrollDevice({ ticketUri: uri });
      setJoinUriDraft('');
      setJoinPanelOpen(false);
    } catch {
      // onEnrollDevice already surfaces detailed user-visible notification
    } finally {
      setEnrolling(false);
    }
  };

  const handleRevokeConfirm = async (node: MeshNodeRecord) => {
    if (guardModeEngaged) return;
    setRevokingId(node.nodeId);
    try {
      await onRevokeNode({
        nodeId: node.nodeId,
        reason: 'user_revoked',
        cascade: true,
      });
      setConfirmRevokeId(null);
    } finally {
      setRevokingId(null);
    }
  };

  const patchPolicy = async (patch: Partial<LocalInboundPolicy>) => {
    if (guardModeEngaged || savingPolicy) return;
    const next: LocalInboundPolicy = { ...policy, ...patch };
    if (!next.allowDesktopView) {
      next.allowDesktopControl = false;
    }
    setSavingPolicy(true);
    try {
      await onUpdateInboundPolicy(next);
    } finally {
      setSavingPolicy(false);
    }
  };

  const handleAddTunnelPort = async (e: React.FormEvent) => {
    e.preventDefault();
    if (guardModeEngaged || portIme.isComposingOrRecent()) return;
    const parsed = Number.parseInt(portDraft.trim(), 10);
    if (!Number.isInteger(parsed) || parsed < 1024 || parsed > 65535) {
      onNotify('请输入 1024–65535 之间的本地端口', 'amber');
      return;
    }
    if (policy.allowTunnelPorts.includes(parsed)) {
      setPortDraft('');
      return;
    }
    const nextPorts = [...policy.allowTunnelPorts, parsed].sort((a, b) => a - b);
    setPortDraft('');
    await patchPolicy({ allowTunnelPorts: nextPorts });
  };

  const handleRemoveTunnelPort = async (port: number) => {
    if (guardModeEngaged) return;
    await patchPolicy({
      allowTunnelPorts: policy.allowTunnelPorts.filter((p) => p !== port),
    });
  };

  const currentMailboxMeta =
    MAILBOX_MODES.find((m) => m.id === mailboxModeDraft) ?? MAILBOX_MODES[0];

  const handleSelectMailboxMode = (mode: MeshMailboxMode) => {
    setMailboxModeDraft(mode);
    if (syncStatus && normalizeMailboxMode(syncStatus.mailboxMode) === mode) {
      setMailboxPathDraft(syncStatus.mailboxTarget);
    } else {
      setMailboxPathDraft('');
    }
  };

  const handleTriggerSync = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (syncPathIme.isComposingOrRecent() || syncing) return;
    const res = await onSyncNow({
      mailboxMode: mailboxModeDraft,
      mailboxPath: mailboxPathDraft.trim() || null,
      dryRun: false,
    });
    if (res?.mailboxTarget) {
      setMailboxPathDraft(res.mailboxTarget);
    }
  };

  const handleTriggerDiskGc = async () => {
    if (runningGc) return;
    const res = await onRunDiskGc();
    if (res?.message) {
      setLastGcSummary(res.message);
    }
  };

  const diskUsedGb = diskBudget?.usedGb ?? 0;
  const diskBudgetGb = diskBudget?.budgetGb ?? policy.ephemeralDiskBudgetGb;
  const diskUsagePercent = Math.max(0, Math.min(100, diskBudget?.usagePercent ?? 0));
  const diskTone: 'ok' | 'warn' | 'danger' =
    diskBudget?.needsGc || diskUsagePercent >= 90
      ? 'danger'
      : diskUsagePercent >= 75
      ? 'warn'
      : 'ok';

  const headlessCmds = useMemo(() => {
    if (!activeTicket) return null;
    return buildHeadlessOneLineCommand(
      activeTicket.ticketUri,
      updateGiteaUrl,
      updateGiteaRepo,
    );
  }, [activeTicket, updateGiteaUrl, updateGiteaRepo]);

  const handleStartAgentSsh = (e?: React.FormEvent) => {
    e?.preventDefault();
    if (sshIme.isComposingOrRecent() || guardModeEngaged || !onStartAgentServerOnboarding) return;
    const target = sshTargetDraft.trim();
    if (target && onPrebindServerSsh) {
      const portParsed = parsePortField(pureSshPortDraft);
      const apiPortParsed = parsePortField(pureSshRemoteApiPortDraft);
      void onPrebindServerSsh({
        sshTarget: target,
        sshPort: portParsed.ok ? portParsed.value : null,
        sshIdentityFile: pureSshIdentityDraft.trim() || null,
        remoteApiPort: apiPortParsed.ok ? apiPortParsed.value : null,
        hostKeyPolicy: pureSshHostKeyPolicy,
      }).catch(() => {});
    }
    onStartAgentServerOnboarding({ sshTarget: target || undefined });
  };

  const handlePureSshEnroll = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (sshIme.isComposingOrRecent() || guardModeEngaged || pureSshEnrolling || !onEnrollServerViaSsh) {
      return;
    }
    const target = sshTargetDraft.trim();
    if (!target) {
      onNotify('请先填写 SSH 目标（如 ubuntu@1.2.3.4 或 ~/.ssh/config 别名）', 'amber');
      return;
    }
    const portParsed = parsePortField(pureSshPortDraft);
    if (!portParsed.ok) {
      onNotify('SSH 端口需为 1–65535 之间的整数', 'amber');
      return;
    }
    const apiPortParsed = parsePortField(pureSshRemoteApiPortDraft);
    if (!apiPortParsed.ok) {
      onNotify('远端服务端口需为 1–65535 之间的整数', 'amber');
      return;
    }

    setPureSshEnrolling(true);
    setPureSshFeedback(null);
    try {
      const res = await onEnrollServerViaSsh({
        sshTarget: target,
        sshPort: portParsed.value,
        sshIdentityFile: pureSshIdentityDraft.trim() || null,
        remoteApiPort: apiPortParsed.value ?? 8790,
        hostKeyPolicy: pureSshHostKeyPolicy,
        transportMode: 'auto',
        hostName: pureSshHostNameDraft.trim() || null,
      });
      if (res) {
        setPureSshFeedback({
          tone: res.ok
            ? 'ok'
            : res.diagCode === 'HOST_KEY_VERIFICATION_FAILED'
            ? 'danger'
            : 'warn',
          text: res.message,
        });
      }
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '');
      setPureSshFeedback({
        tone: msg.includes('HOST_KEY_VERIFICATION_FAILED') ? 'danger' : 'warn',
        text: msg,
      });
    } finally {
      setPureSshEnrolling(false);
    }
  };

  const toggleNodeSshPanel = (node: MeshNodeRecord) => {
    if (expandedSshNodeId === node.nodeId) {
      setExpandedSshNodeId(null);
      return;
    }
    setSshDraftsByNode((prev) => ({
      ...prev,
      [node.nodeId]: buildInitialNodeSshDraft(node),
    }));
    setExpandedSshNodeId(node.nodeId);
  };

  const patchNodeSshDraft = (node: MeshNodeRecord, patch: Partial<NodeSshDraft>) => {
    setSshDraftsByNode((prev) => {
      const base = prev[node.nodeId] ?? buildInitialNodeSshDraft(node);
      return { ...prev, [node.nodeId]: { ...base, ...patch } };
    });
  };

  const handleSaveNodeSshTransport = async (node: MeshNodeRecord, e: React.FormEvent) => {
    e.preventDefault();
    if (
      guardModeEngaged ||
      sshIme.isComposingOrRecent() ||
      savingSshNodeId === node.nodeId ||
      !onConfigureNodeTransport
    ) {
      return;
    }
    const draft = sshDraftsByNode[node.nodeId] ?? buildInitialNodeSshDraft(node);
    const trimmedTarget = draft.sshTarget.trim();
    if (draft.transportMode !== 'p2p' && !trimmedTarget) {
      setSshFeedbackByNode((prev) => ({
        ...prev,
        [node.nodeId]: {
          tone: 'warn',
          text: '启用 SSH 隧道时请填写 SSH 目标（如 root@1.2.3.4 或 ~/.ssh/config 别名）',
        },
      }));
      return;
    }
    const sshPortParsed = parsePortField(draft.sshPort);
    if (!sshPortParsed.ok) {
      setSshFeedbackByNode((prev) => ({
        ...prev,
        [node.nodeId]: { tone: 'warn', text: 'SSH 端口需为 1–65535 之间的整数' },
      }));
      return;
    }
    const remoteApiPortParsed = parsePortField(draft.remoteApiPort);
    if (!remoteApiPortParsed.ok) {
      setSshFeedbackByNode((prev) => ({
        ...prev,
        [node.nodeId]: { tone: 'warn', text: '远端 API 端口需为 1–65535 之间的整数' },
      }));
      return;
    }

    setSavingSshNodeId(node.nodeId);
    setSshFeedbackByNode((prev) => {
      const next = { ...prev };
      delete next[node.nodeId];
      return next;
    });
    try {
      await onConfigureNodeTransport({
        nodeId: node.nodeId,
        transportMode: draft.transportMode,
        sshTarget: trimmedTarget || null,
        sshPort: sshPortParsed.value,
        sshIdentityFile: draft.sshIdentityFile.trim() || null,
        remoteApiPort: remoteApiPortParsed.value ?? 8790,
        hostKeyPolicy: draft.hostKeyPolicy,
      });

      if (draft.transportMode === 'p2p') {
        setSshFeedbackByNode((prev) => ({
          ...prev,
          [node.nodeId]: { tone: 'ok', text: '已切换为仅 P2P 通道并关闭 SSH 隧道' },
        }));
      } else if (onProbeNodeTransport) {
        const probe = await onProbeNodeTransport(node.nodeId);
        if (probe) {
          setSshFeedbackByNode((prev) => ({
            ...prev,
            [node.nodeId]: {
              tone: probe.ok
                ? probe.diagCode
                  ? 'warn'
                  : 'ok'
                : probe.diagCode === 'HOST_KEY_VERIFICATION_FAILED'
                ? 'danger'
                : 'warn',
              text: probe.message,
            },
          }));
        }
      } else {
        setSshFeedbackByNode((prev) => ({
          ...prev,
          [node.nodeId]: { tone: 'ok', text: '已保存 SSH 通道配置' },
        }));
      }
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, '');
      setSshFeedbackByNode((prev) => ({
        ...prev,
        [node.nodeId]: {
          tone: msg.includes('HOST_KEY_VERIFICATION_FAILED') ? 'danger' : 'warn',
          text: msg,
        },
      }));
    } finally {
      setSavingSshNodeId(null);
    }
  };

  return (
    <section className="main-panel" aria-label="Keel Connect 多设备互联">
      <header className="panel-head">
        <div className="panel-head-left">
          <Waypoints size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
          <h1 className="panel-title">Keel Connect</h1>
          {initialized && meshStatus ? (
            <span className="mesh-count-meta mono">
              {meshStatus.onlineCount}/{sortedNodes.length} 在线
            </span>
          ) : (
            <span className="mesh-count-meta">{initializing ? '准备中…' : '未连接'}</span>
          )}
        </div>
        <div className="panel-head-right">
          <button
            type="button"
            className="btn secondary sm"
            disabled={probing || loading}
            onClick={() => void onRefreshMesh()}
          >
            <RotateCw
              size={13}
              strokeWidth={1.6}
              className={probing || loading ? 'run-icon' : ''}
              trigger="none"
            />
            <span>{probing ? '刷新中…' : '刷新'}</span>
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
          {guardModeEngaged && (
            <div className="mesh-guard-locked-banner" role="alert">
              <div className="mesh-guard-locked-body">
                <div className="mesh-guard-locked-head">
                  <ShieldLock size={15} strokeWidth={1.7} color="var(--danger-ink)" trigger="none" />
                  <span className="mesh-guard-locked-title">正在被其他设备远程控制</span>
                </div>
                <p className="mesh-guard-locked-desc">
                  受控期间已暂时锁定设备配对和安全设置。随时按 Cmd+Shift+Esc 可立即断开。
                </p>
              </div>
              {onEmergencyKillDesktop && (
                <div className="mesh-guard-locked-actions">
                  <button
                    type="button"
                    className="btn danger-solid sm"
                    disabled={killingDesktop}
                    onClick={() => void handleEmergencyKill()}
                  >
                    {killingDesktop ? (
                      <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" trigger="none" />
                    ) : (
                      <ShieldAlert size={13} strokeWidth={1.7} trigger="none" />
                    )}
                    <span>{killingDesktop ? '断开中…' : '立即断开 (⌘⇧Esc)'}</span>
                  </button>
                </div>
              )}
            </div>
          )}

          {/* 1. Simple Pairing Header Card */}
          <div className="mesh-surface">
            <div className="mesh-identity-row">
              <div className="mesh-identity-main">
                <div className="mesh-identity-title-row">
                  <h2 className="mesh-identity-name">我的设备网络</h2>
                  <span className={`tag ${networkChannelBadge.tone}`}>
                    {networkChannelBadge.label}
                  </span>
                </div>
                <div className="mesh-identity-meta">
                  <span className="setting-row-hint">
                    支持 P2P 加密直连与 SSH 隧道双通道（SSH 直连优先，受限时自动回退 P2P）。手机扫码或服务器纯 SSH 免 UDP 即可互联。
                  </span>
                </div>
              </div>

              <div className="mesh-identity-actions">
                <button
                  type="button"
                  className="btn primary sm"
                  disabled={creatingTicket || initializing || guardModeEngaged}
                  title={guardModeEngaged ? GUARD_LOCK_TOOLTIP : undefined}
                  onClick={() => {
                    if (enrollPanelOpen && activeTicket) {
                      setEnrollPanelOpen(false);
                    } else {
                      void handleGenerateTicket('workstation');
                    }
                  }}
                >
                  {creatingTicket ? (
                    <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                  ) : (
                    <QrCode size={13} strokeWidth={1.6} trigger="none" />
                  )}
                  <span>添加设备</span>
                </button>
                <button
                  type="button"
                  className={`btn secondary sm ${joinPanelOpen ? 'active-chip' : ''}`}
                  onClick={() => {
                    setJoinPanelOpen((v) => !v);
                    setEnrollPanelOpen(false);
                  }}
                >
                  <Link size={13} strokeWidth={1.6} trigger="none" />
                  <span>输入配对码</span>
                </button>
              </div>
            </div>

            {/* Pair QR + One-Click Pairing Code (Desktop/Mobile or Headless Linux Server) */}
            <CollapseRegion open={enrollPanelOpen}>
              <div className="mesh-subpanel">
                <div className="mesh-subpanel-head">
                  <div className="mesh-role-switch" role="tablist" aria-label="选择要添加的设备类型">
                    <button
                      type="button"
                      role="tab"
                      aria-selected={targetRole !== 'super_node'}
                      className={`mesh-role-tab ${targetRole !== 'super_node' ? 'active' : ''}`}
                      disabled={creatingTicket || guardModeEngaged}
                      onClick={() => {
                        setTargetRole('workstation');
                        void handleGenerateTicket('workstation');
                      }}
                    >
                      <Laptop size={12} strokeWidth={1.6} trigger="none" />
                      <span>电脑 / 手机</span>
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={targetRole === 'super_node'}
                      className={`mesh-role-tab ${targetRole === 'super_node' ? 'active' : ''}`}
                      disabled={creatingTicket || guardModeEngaged}
                      onClick={() => {
                        setTargetRole('super_node');
                        void handleGenerateTicket('super_node');
                      }}
                    >
                      <Server size={12} strokeWidth={1.6} trigger="none" />
                      <span>无头 Linux 服务器</span>
                    </button>
                  </div>

                  <div className="mesh-subpanel-actions">
                    <button
                      type="button"
                      className="btn ghost xs"
                      disabled={creatingTicket || guardModeEngaged}
                      onClick={() => void handleGenerateTicket(targetRole)}
                    >
                      <RotateCw
                        size={12}
                        strokeWidth={1.6}
                        className={creatingTicket ? 'run-icon' : ''}
                        trigger="none"
                      />
                      <span>换一个</span>
                    </button>
                    <button
                      type="button"
                      className="icon-btn xs"
                      aria-label="收起配对码"
                      onClick={() => setEnrollPanelOpen(false)}
                    >
                      <X size={13} strokeWidth={1.6} trigger="none" />
                    </button>
                  </div>
                </div>

                {targetRole === 'super_node' ? (
                  activeTicket && activeTicket.targetRole === 'super_node' && headlessCmds ? (
                    <div className="mesh-headless-guide">
                      <div className="mesh-sas-row">
                        <div className="mesh-sas-block">
                          <span className="mesh-sas-label">服务器安全核对码</span>
                          <span className="mesh-sas-code mono">
                            {formatSasDisplay(activeTicket.sasCode)}
                          </span>
                        </div>
                        <span className="mesh-ticket-exp mono">
                          10 分钟内有效 · 一次使用即失效 · 请保持本机 Keel 在线
                        </span>
                      </div>

                      <p className="setting-row-hint">
                        在 Linux 服务器终端执行下面这一行命令，自动完成 <code>keel-server</code> 安装、注册入网与后台常驻（无需桌面环境）：
                      </p>

                      <div className="mesh-cli-box">
                        <pre className="mesh-cli-pre mono">{headlessCmds.oneLineCommand}</pre>
                      </div>

                      <div className="mesh-headless-actions">
                        <button
                          type="button"
                          className="btn primary xs"
                          disabled={guardModeEngaged || creatingTicket}
                          onClick={() =>
                            copyText(
                              'headlessCmd',
                              headlessCmds.oneLineCommand,
                              '一行安装入网命令',
                            )
                          }
                        >
                          {copiedKey === 'headlessCmd' ? (
                            <Check size={12} strokeWidth={1.7} trigger="none" />
                          ) : (
                            <Copy size={12} strokeWidth={1.6} trigger="none" />
                          )}
                          <span>{copiedKey === 'headlessCmd' ? '已复制一行命令' : '一键复制安装入网命令'}</span>
                        </button>
                        <button
                          type="button"
                          className="btn secondary xs"
                          disabled={guardModeEngaged || creatingTicket}
                          onClick={() => copyText('enrollTicket', activeTicket.ticketUri, '服务器配对码')}
                        >
                          {copiedKey === 'enrollTicket' ? (
                            <Check size={12} strokeWidth={1.7} trigger="none" />
                          ) : (
                            <Copy size={12} strokeWidth={1.6} trigger="none" />
                          )}
                          <span>{copiedKey === 'enrollTicket' ? '已复制配对码' : '仅复制配对码'}</span>
                        </button>
                        <button
                          type="button"
                          className="btn ghost xs"
                          onClick={() => setShowManualServerCmds((v) => !v)}
                        >
                          {showManualServerCmds ? (
                            <ChevronDown size={12} strokeWidth={1.6} trigger="none" />
                          ) : (
                            <ChevronRight size={12} strokeWidth={1.6} trigger="none" />
                          )}
                          <span>已安装？手动 3 步命令</span>
                        </button>
                      </div>

                      <CollapseRegion open={showManualServerCmds}>
                        <div className="mesh-manual-cmds-wrap">
                          <div className="mesh-cli-box">
                            <pre className="mesh-cli-pre mono">{headlessCmds.manualCommands}</pre>
                          </div>
                          <div className="mesh-headless-actions">
                            <button
                              type="button"
                              className="btn secondary xs"
                              disabled={guardModeEngaged || creatingTicket}
                              onClick={() =>
                                copyText(
                                  'headlessManualCmd',
                                  headlessCmds.manualCommands,
                                  '手动 3 步入网命令',
                                )
                              }
                            >
                              {copiedKey === 'headlessManualCmd' ? (
                                <Check size={12} strokeWidth={1.7} trigger="none" />
                              ) : (
                                <Copy size={12} strokeWidth={1.6} trigger="none" />
                              )}
                              <span>{copiedKey === 'headlessManualCmd' ? '已复制手动命令' : '复制手动 3 步命令'}</span>
                            </button>
                          </div>
                        </div>
                      </CollapseRegion>

                      {(onEnrollServerViaSsh || onStartAgentServerOnboarding) && (
                        <form
                          className="mesh-agent-ssh-box"
                          onSubmit={(e) => {
                            if (onEnrollServerViaSsh && sshTargetDraft.trim()) {
                              void handlePureSshEnroll(e);
                            } else {
                              handleStartAgentSsh(e);
                            }
                          }}
                        >
                          <div className="mesh-agent-ssh-head">
                            <Terminal size={13} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                            <span className="mesh-agent-ssh-title">纯 SSH 免 UDP 直连入网 / Agent 自动部署</span>
                          </div>
                          <p className="setting-row-hint">
                            填写 SSH 目标（如 <code>ubuntu@1.2.3.4</code> 或 <code>~/.ssh/config</code> 别名）。已装 <code>keel-server</code> 时可不依赖 UDP 一键纯 SSH 入网并自动绑定 SSH 优先通道；全新机器可交给 Agent 自动安装。
                          </p>
                          <div className="mesh-agent-ssh-row">
                            <input
                              type="text"
                              className="field-input mono mesh-agent-ssh-input"
                              value={sshTargetDraft}
                              {...sshIme.compositionProps}
                              onKeyDown={sshIme.handleImeKeyDown}
                              onChange={(e) => setSshTargetDraft(e.target.value)}
                              placeholder="例如 root@hk-server 或 ~/.ssh/config 别名"
                              aria-label="SSH 目标地址或别名"
                              disabled={guardModeEngaged || pureSshEnrolling}
                            />
                            <div className="mesh-agent-ssh-actions">
                              {onEnrollServerViaSsh && (
                                <button
                                  type="submit"
                                  className="btn primary sm"
                                  disabled={guardModeEngaged || pureSshEnrolling || !sshTargetDraft.trim()}
                                >
                                  {pureSshEnrolling ? (
                                    <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                                  ) : (
                                    <Terminal size={13} strokeWidth={1.6} trigger="none" />
                                  )}
                                  <span>{pureSshEnrolling ? 'SSH 入网中…' : '纯 SSH 入网（免 UDP）'}</span>
                                </button>
                              )}
                              {onStartAgentServerOnboarding && (
                                <button
                                  type="button"
                                  className="btn secondary sm"
                                  disabled={guardModeEngaged || pureSshEnrolling}
                                  onClick={() => handleStartAgentSsh()}
                                >
                                  <Sparkles size={13} strokeWidth={1.6} trigger="none" />
                                  <span>交给 Agent 自动连接</span>
                                </button>
                              )}
                            </div>
                          </div>

                          <div className="mesh-ssh-more-row">
                            <button
                              type="button"
                              className="btn ghost xs"
                              onClick={() => setShowPureSshAdvanced((v) => !v)}
                            >
                              {showPureSshAdvanced ? (
                                <ChevronDown size={12} strokeWidth={1.6} trigger="none" />
                              ) : (
                                <ChevronRight size={12} strokeWidth={1.6} trigger="none" />
                              )}
                              <span>更多 SSH 参数（端口 / 私钥 / HostKey）</span>
                            </button>
                          </div>

                          <CollapseRegion open={showPureSshAdvanced}>
                            <div className="mesh-agent-ssh-more-grid">
                              <label className="mesh-field">
                                <span>节点名称（可选）</span>
                                <input
                                  type="text"
                                  className="field-input"
                                  value={pureSshHostNameDraft}
                                  onChange={(e) => setPureSshHostNameDraft(e.target.value)}
                                  placeholder="留空使用远端 hostname"
                                  disabled={guardModeEngaged || pureSshEnrolling}
                                />
                              </label>
                              <label className="mesh-field">
                                <span>SSH 端口（留空默认 22）</span>
                                <input
                                  type="text"
                                  inputMode="numeric"
                                  className="field-input mono"
                                  value={pureSshPortDraft}
                                  onChange={(e) => setPureSshPortDraft(e.target.value.replace(/\D/g, '').slice(0, 5))}
                                  placeholder="22"
                                  disabled={guardModeEngaged || pureSshEnrolling}
                                />
                              </label>
                              <label className="mesh-field">
                                <span>远端服务端口（默认 8790）</span>
                                <input
                                  type="text"
                                  inputMode="numeric"
                                  className="field-input mono"
                                  value={pureSshRemoteApiPortDraft}
                                  onChange={(e) =>
                                    setPureSshRemoteApiPortDraft(e.target.value.replace(/\D/g, '').slice(0, 5))
                                  }
                                  placeholder="8790"
                                  disabled={guardModeEngaged || pureSshEnrolling}
                                />
                              </label>
                              <label className="mesh-field">
                                <span>私钥路径（可选）</span>
                                <input
                                  type="text"
                                  className="field-input mono"
                                  value={pureSshIdentityDraft}
                                  onChange={(e) => setPureSshIdentityDraft(e.target.value)}
                                  placeholder="~/.ssh/id_ed25519"
                                  disabled={guardModeEngaged || pureSshEnrolling}
                                />
                              </label>
                              <div className="mesh-field">
                                <span>HostKey 校验策略</span>
                                <div className="seg" role="radiogroup" aria-label="纯 SSH 入网 HostKey 校验策略">
                                  {HOST_KEY_POLICIES.map((opt) => {
                                    const active = pureSshHostKeyPolicy === opt.id;
                                    return (
                                      <button
                                        key={opt.id}
                                        type="button"
                                        role="radio"
                                        aria-checked={active}
                                        className={`seg-btn ${active ? 'on' : ''}`}
                                        disabled={guardModeEngaged || pureSshEnrolling}
                                        onClick={() => setPureSshHostKeyPolicy(opt.id)}
                                      >
                                        <span>{opt.label}</span>
                                      </button>
                                    );
                                  })}
                                </div>
                              </div>
                            </div>
                          </CollapseRegion>

                          {pureSshFeedback && (
                            <div className={`mesh-ssh-feedback ${pureSshFeedback.tone}`} role="status">
                              {pureSshFeedback.text}
                            </div>
                          )}
                        </form>
                      )}
                    </div>
                  ) : (
                    <div className="mesh-headless-guide">
                      <span className="setting-row-hint">正在生成无头 Linux 服务器专用入网票据…</span>
                    </div>
                  )
                ) : activeTicket && activeTicket.targetRole !== 'super_node' ? (
                  <div className="mesh-ticket-layout">
                    <div className="remote-ticket-qr-frame" title="使用 iPhone 端 Keel 扫码配对">
                      <QrCodeSvg
                        value={activeTicket.ticketUri}
                        size={144}
                        ecc="M"
                        quietZone={4}
                        label="Keel Connect 配对二维码"
                        className="remote-ticket-qr-svg"
                      />
                    </div>

                    <div className="mesh-ticket-info">
                      <div className="mesh-sas-row">
                        <div className="mesh-sas-block">
                          <span className="mesh-sas-label">安全核对码</span>
                          <span className="mesh-sas-code mono">
                            {formatSasDisplay(activeTicket.sasCode)}
                          </span>
                        </div>
                        <span className="mesh-ticket-exp mono">
                          10 分钟内有效 · 一次使用即失效 · 请保持本机 Keel 在线
                        </span>
                      </div>

                      <div className="mesh-ticket-uri-row">
                        <code className="mesh-ticket-uri mono">{activeTicket.ticketUri}</code>
                        <button
                          type="button"
                          className="btn primary xs"
                          disabled={guardModeEngaged}
                          onClick={() => copyText('enrollTicket', activeTicket.ticketUri, '配对码')}
                        >
                          {copiedKey === 'enrollTicket' ? (
                            <Check size={12} strokeWidth={1.7} trigger="none" />
                          ) : (
                            <Copy size={12} strokeWidth={1.6} trigger="none" />
                          )}
                          <span>{copiedKey === 'enrollTicket' ? '已复制' : '复制配对码'}</span>
                        </button>
                      </div>
                    </div>
                  </div>
                ) : creatingTicket ? (
                  <div className="mesh-headless-guide">
                    <span className="setting-row-hint">正在生成设备配对二维码…</span>
                  </div>
                ) : null}
              </div>
            </CollapseRegion>

            {/* Paste Pairing Code to Join */}
            <CollapseRegion open={joinPanelOpen}>
              <form className="mesh-subpanel mesh-join-form" onSubmit={(e) => void handleJoinSubmit(e)}>
                <div className="mesh-subpanel-head">
                  <span className="setting-row-label">粘贴另一台设备「复制配对码」得到的完整链接</span>
                  <button
                    type="button"
                    className="icon-btn xs"
                    aria-label="收起输入框"
                    onClick={() => setJoinPanelOpen(false)}
                  >
                    <X size={13} strokeWidth={1.6} trigger="none" />
                  </button>
                </div>
                <div className="mesh-join-inputs">
                  <input
                    type="text"
                    className="field-input mono mesh-join-uri"
                    value={joinUriDraft}
                    {...joinIme.compositionProps}
                    onKeyDown={joinIme.handleImeKeyDown}
                    onChange={(e) => setJoinUriDraft(e.target.value)}
                    placeholder="粘贴 keel://enroll?v=2&t=...（不是 6 位安全核对码）"
                    aria-label="配对码"
                    required
                  />
                  <button
                    type="submit"
                    className="btn primary sm"
                    disabled={enrolling || !joinUriDraft.trim()}
                  >
                    {enrolling ? (
                      <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                    ) : (
                      <Link size={13} strokeWidth={1.6} trigger="none" />
                    )}
                    <span>{enrolling ? '配对中…' : '立即配对'}</span>
                  </button>
                </div>
              </form>
            </CollapseRegion>
          </div>

          {/* 2. Connected Devices List */}
          <div className="mesh-section-wrap">
            <div className="mesh-section-header">
              <h2 className="mesh-section-title">已连接设备</h2>
              <button
                type="button"
                className="btn ghost xs"
                disabled={syncing}
                onClick={() => void handleTriggerSync()}
              >
                {syncing ? (
                  <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
                ) : (
                  <Sync size={12} strokeWidth={1.6} trigger="none" />
                )}
                <span>
                  {syncing
                    ? '同步中…'
                    : syncStatus?.lastSyncedAt
                    ? `上次同步 ${formatCompactTime(syncStatus.lastSyncedAt)}`
                    : '立即同步对话'}
                </span>
              </button>
            </div>

            <div className="mesh-surface mesh-row-list" role="list" aria-label="已连接设备列表">
              {sortedNodes.length === 0 ? (
                <div className="mesh-empty-inline">
                  点击右上角「添加设备」扫码或复制配对码，即可连接你的其他电脑或 iPhone。
                </div>
              ) : (
                sortedNodes.map((node) => {
                  const pathInfo = formatPathTelemetry(node);
                  const modeBadge = formatMeshTransportModeBadge(node);
                  const fallbackBadge = formatTransportFallbackBadge(node);
                  const hasSsh = hasConfiguredSshTarget(node);
                  const modeLabel = formatMeshTransportModeLabel(node.transportMode, hasSsh);
                  const isConfirmingRevoke = confirmRevokeId === node.nodeId;
                  const isRevoking = revokingId === node.nodeId;
                  const canConfigureSsh =
                    !node.isSelf &&
                    !node.isRevoked &&
                    node.role.toLowerCase() !== 'mobile' &&
                    Boolean(onConfigureNodeTransport);
                  const isSshOpen = canConfigureSsh && expandedSshNodeId === node.nodeId;
                  const sshDraft = sshDraftsByNode[node.nodeId] ?? buildInitialNodeSshDraft(node);
                  const isSavingSsh = savingSshNodeId === node.nodeId;
                  const sshFeedback = sshFeedbackByNode[node.nodeId];
                  const canOpenRemote =
                    !node.isSelf &&
                    !node.isRevoked &&
                    node.online &&
                    node.role.toLowerCase() !== 'mobile';

                  return (
                    <div key={node.nodeId} role="listitem" className="mesh-node-item">
                      <div className="mesh-node-row">
                        <div className="mesh-node-leading">
                          <span
                            className={`mesh-dot ${pathInfo.category !== 'offline' ? 'ok' : 'muted'}`}
                            aria-hidden="true"
                          />
                          <span className="mesh-node-icon">
                            <NodeDeviceIcon node={node} />
                          </span>
                        </div>

                        <div className="mesh-node-body">
                          <div className="mesh-node-top">
                            <span className="mesh-node-name">{node.displayName}</span>
                            {node.isSelf ? (
                              <span className="tag accent">本机</span>
                            ) : (
                              <span className="tag">{formatRoleLabel(node.role)}</span>
                            )}
                            <span className="mesh-node-os mono">
                              {formatOsBadge(node.os, node.arch)}
                            </span>
                            {!node.isSelf && (
                              <span
                                className={`mesh-rtt-pill mono ${pathInfo.tone}`}
                                title={pathInfo.title}
                              >
                                {pathInfo.label}
                              </span>
                            )}
                            {modeBadge && (
                              <span className="tag" title={modeBadge.title}>
                                {modeBadge.label}
                              </span>
                            )}
                            {fallbackBadge && (
                              <span
                                className={`mesh-rtt-pill ${fallbackBadge.tone}`}
                                title={fallbackBadge.title}
                              >
                                {fallbackBadge.label}
                              </span>
                            )}
                          </div>
                        </div>

                        <div className="mesh-node-actions">
                          {canConfigureSsh && (
                            <button
                              type="button"
                              className={`btn ghost sm mesh-node-ssh-btn ${isSshOpen ? 'active-chip' : ''}`}
                              disabled={guardModeEngaged}
                              aria-expanded={isSshOpen}
                              title={
                                guardModeEngaged
                                  ? GUARD_LOCK_TOOLTIP
                                  : node.sshTarget
                                  ? `传输策略：${modeLabel} · SSH 目标：${node.sshTarget}`
                                  : '配置 SSH 直连隧道'
                              }
                              onClick={() => toggleNodeSshPanel(node)}
                            >
                              <Terminal size={13} strokeWidth={1.6} trigger="none" />
                              <span
                                className={
                                  node.sshTarget && node.transportMode !== 'p2p' ? 'mono' : undefined
                                }
                              >
                                {node.sshTarget && node.transportMode !== 'p2p'
                                  ? `SSH · ${node.sshTarget}`
                                  : 'SSH 通道'}
                              </span>
                            </button>
                          )}

                          {canOpenRemote && (
                            <button
                              type="button"
                              className="btn secondary sm"
                              onClick={() => onOpenRemoteDebug(node.nodeId)}
                            >
                              <MonitorPlay size={13} strokeWidth={1.6} trigger="none" />
                              <span>远程桌面</span>
                            </button>
                          )}

                          {!node.isSelf &&
                            (isConfirmingRevoke ? (
                              <div className="mesh-confirm-inline">
                                <button
                                  type="button"
                                  className="btn danger-solid xs"
                                  disabled={isRevoking || guardModeEngaged}
                                  onClick={() => void handleRevokeConfirm(node)}
                                >
                                  {isRevoking ? '移除中…' : '确认移除'}
                                </button>
                                <button
                                  type="button"
                                  className="btn ghost xs"
                                  disabled={isRevoking}
                                  onClick={() => setConfirmRevokeId(null)}
                                >
                                  取消
                                </button>
                              </div>
                            ) : (
                              <button
                                type="button"
                                className="btn ghost sm mesh-revoke-btn"
                                disabled={guardModeEngaged}
                                title={guardModeEngaged ? GUARD_LOCK_TOOLTIP : undefined}
                                onClick={() => setConfirmRevokeId(node.nodeId)}
                              >
                                移除
                              </button>
                            ))}
                        </div>
                      </div>

                      {canConfigureSsh && (
                        <CollapseRegion open={isSshOpen}>
                          <form
                            className="mesh-node-ssh-panel"
                            onSubmit={(e) => void handleSaveNodeSshTransport(node, e)}
                          >
                            <div className="mesh-ssh-live-strip">
                              <span>
                                当前生效通道：
                                <strong className="mono">{pathInfo.label}</strong>
                              </span>
                              <span aria-hidden="true">·</span>
                              <span>当前策略：{modeLabel}</span>
                            </div>
                            <div className="mesh-ssh-form-row">
                              <div className="seg" role="radiogroup" aria-label="节点传输通道模式">
                                {TRANSPORT_MODES.map((opt) => {
                                  const active = sshDraft.transportMode === opt.id;
                                  return (
                                    <button
                                      key={opt.id}
                                      type="button"
                                      role="radio"
                                      aria-checked={active}
                                      className={`seg-btn ${active ? 'on' : ''}`}
                                      disabled={isSavingSsh || guardModeEngaged}
                                      onClick={() => patchNodeSshDraft(node, { transportMode: opt.id })}
                                    >
                                      <span>{opt.label}</span>
                                    </button>
                                  );
                                })}
                              </div>

                              <input
                                type="text"
                                className="field-input mono mesh-ssh-target-input"
                                value={sshDraft.sshTarget}
                                {...sshIme.compositionProps}
                                onKeyDown={sshIme.handleImeKeyDown}
                                onChange={(e) => patchNodeSshDraft(node, { sshTarget: e.target.value })}
                                placeholder="root@hk-server 或 ~/.ssh/config 别名"
                                aria-label="SSH 目标"
                                disabled={isSavingSsh || guardModeEngaged || sshDraft.transportMode === 'p2p'}
                              />

                              <button
                                type="submit"
                                className="btn primary sm"
                                disabled={
                                  isSavingSsh ||
                                  guardModeEngaged ||
                                  (sshDraft.transportMode !== 'p2p' && !sshDraft.sshTarget.trim())
                                }
                              >
                                {isSavingSsh && (
                                  <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                                )}
                                <span>
                                  {isSavingSsh
                                    ? '检测中…'
                                    : sshDraft.transportMode === 'p2p'
                                    ? '保存配置'
                                    : '测试并保存'}
                                </span>
                              </button>
                            </div>

                            {sshDraft.transportMode !== 'p2p' && (
                              <>
                                <div className="mesh-ssh-more-row">
                                  <button
                                    type="button"
                                    className="btn ghost xs"
                                    onClick={() =>
                                      patchNodeSshDraft(node, { showMore: !sshDraft.showMore })
                                    }
                                  >
                                    {sshDraft.showMore ? (
                                      <ChevronDown size={12} strokeWidth={1.6} trigger="none" />
                                    ) : (
                                      <ChevronRight size={12} strokeWidth={1.6} trigger="none" />
                                    )}
                                    <span>更多 SSH 参数</span>
                                  </button>
                                  <span className="mesh-muted-note">
                                    仅经本机 127.0.0.1 隧道转发，并校验双向 Ed25519 节点证书
                                  </span>
                                </div>

                                <CollapseRegion open={sshDraft.showMore}>
                                  <div className="mesh-ssh-more-grid">
                                    <label className="mesh-field">
                                      <span>SSH 端口（留空默认 22）</span>
                                      <input
                                        type="text"
                                        inputMode="numeric"
                                        className="field-input mono"
                                        value={sshDraft.sshPort}
                                        onChange={(e) =>
                                          patchNodeSshDraft(node, {
                                            sshPort: e.target.value.replace(/\D/g, '').slice(0, 5),
                                          })
                                        }
                                        placeholder="22"
                                        disabled={isSavingSsh || guardModeEngaged}
                                      />
                                    </label>
                                    <label className="mesh-field">
                                      <span>远端 API 端口（默认 8790）</span>
                                      <input
                                        type="text"
                                        inputMode="numeric"
                                        className="field-input mono"
                                        value={sshDraft.remoteApiPort}
                                        onChange={(e) =>
                                          patchNodeSshDraft(node, {
                                            remoteApiPort: e.target.value.replace(/\D/g, '').slice(0, 5),
                                          })
                                        }
                                        placeholder="8790"
                                        disabled={isSavingSsh || guardModeEngaged}
                                      />
                                    </label>
                                    <label className="mesh-field">
                                      <span>私钥路径（留空使用 ssh-agent / 默认私钥）</span>
                                      <input
                                        type="text"
                                        className="field-input mono"
                                        value={sshDraft.sshIdentityFile}
                                        onChange={(e) =>
                                          patchNodeSshDraft(node, { sshIdentityFile: e.target.value })
                                        }
                                        placeholder="~/.ssh/id_ed25519"
                                        disabled={isSavingSsh || guardModeEngaged}
                                      />
                                    </label>
                                    <div className="mesh-field">
                                      <span>HostKey 校验策略</span>
                                      <div className="seg" role="radiogroup" aria-label="HostKey 校验策略">
                                        {HOST_KEY_POLICIES.map((opt) => {
                                          const active = sshDraft.hostKeyPolicy === opt.id;
                                          return (
                                            <button
                                              key={opt.id}
                                              type="button"
                                              role="radio"
                                              aria-checked={active}
                                              className={`seg-btn ${active ? 'on' : ''}`}
                                              disabled={isSavingSsh || guardModeEngaged}
                                              onClick={() =>
                                                patchNodeSshDraft(node, { hostKeyPolicy: opt.id })
                                              }
                                            >
                                              <span>{opt.label}</span>
                                            </button>
                                          );
                                        })}
                                      </div>
                                    </div>
                                  </div>
                                </CollapseRegion>
                              </>
                            )}

                            {sshFeedback && (
                              <div className={`mesh-ssh-feedback ${sshFeedback.tone}`} role="status">
                                {sshFeedback.text}
                              </div>
                            )}
                          </form>
                        </CollapseRegion>
                      )}
                    </div>
                  );
                })
              )}
            </div>
          </div>

          {/* 3. Collapsed Advanced Options (Hidden by default so main view stays effortless) */}
          <div className="mesh-section-wrap">
            <div className="mesh-surface">
              <button
                type="button"
                className="ks-collapse-trigger"
                aria-expanded={advancedOpen}
                onClick={() => setAdvancedOpen((v) => !v)}
              >
                <span className="ks-collapse-left">
                  <ChevronRight
                    size={14}
                    strokeWidth={1.6}
                    className={`ks-collapse-chev ${advancedOpen ? 'open' : ''}`}
                    trigger="none"
                  />
                  <span className="setting-row-label">高级选项</span>
                </span>
                <span className="setting-row-hint">远程权限、端口转发、网络模式与缓存</span>
              </button>

              <CollapseRegion open={advancedOpen}>
                <div className="mesh-policy-list">
                  {/* Remote Permissions */}
                  <div className="mesh-policy-row">
                    <div className="setting-row-copy">
                      <span className="setting-row-label">允许其他设备查看本机屏幕</span>
                      <span className="setting-row-hint">仅画面只读，每次连接仍需本机确认。</span>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={policy.allowDesktopView}
                      aria-label="允许其他设备查看本机屏幕"
                      disabled={savingPolicy || guardModeEngaged}
                      className={`switch ${policy.allowDesktopView ? 'on' : ''}`}
                      onClick={() =>
                        void patchPolicy({
                          allowDesktopView: !policy.allowDesktopView,
                          allowDesktopControl: !policy.allowDesktopView
                            ? policy.allowDesktopControl
                            : false,
                        })
                      }
                    >
                      <span />
                    </button>
                  </div>

                  <div className="mesh-policy-row">
                    <div className="setting-row-copy">
                      <span className="setting-row-label">允许远程键鼠控制</span>
                      <span className="setting-row-hint">
                        需先开启查看屏幕；受控时动一下本机鼠标即可接管，Cmd+Shift+Esc 立即断开。
                      </span>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={policy.allowDesktopControl}
                      aria-label="允许远程键鼠控制"
                      disabled={savingPolicy || guardModeEngaged || !policy.allowDesktopView}
                      className={`switch ${policy.allowDesktopControl ? 'on' : ''}`}
                      onClick={() =>
                        void patchPolicy({ allowDesktopControl: !policy.allowDesktopControl })
                      }
                    >
                      <span />
                    </button>
                  </div>

                  <div className="mesh-policy-row">
                    <div className="setting-row-copy">
                      <span className="setting-row-label">允许其他电脑调用本机环境编译</span>
                      <span className="setting-row-hint">
                        例如在 Windows 电脑上调用这台 Mac 的 Xcode 帮忙构建。
                      </span>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={policy.allowRemoteExec}
                      aria-label="允许其他电脑调用本机环境编译"
                      disabled={savingPolicy || guardModeEngaged}
                      className={`switch ${policy.allowRemoteExec ? 'on' : ''}`}
                      onClick={() => void patchPolicy({ allowRemoteExec: !policy.allowRemoteExec })}
                    >
                      <span />
                    </button>
                  </div>

                  {/* Network Mode */}
                  <div className="mesh-policy-row">
                    <div className="setting-row-copy">
                      <span className="setting-row-label">网络连接模式</span>
                      <span className="setting-row-hint">{currentPrivacyMeta.hint}</span>
                    </div>
                    <div className="seg" role="radiogroup" aria-label="网络连接模式">
                      {PRIVACY_MODES.map((mode) => {
                        const active = activePrivacyMode === mode.id;
                        return (
                          <button
                            key={mode.id}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            className={`seg-btn ${active ? 'on' : ''}`}
                            disabled={savingPolicy || guardModeEngaged}
                            onClick={() => void patchPolicy({ privacyMode: mode.id })}
                          >
                            {active && <SlidingIndicator layoutId="mesh-privacy-mode" />}
                            <span>{mode.label}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  {/* Local Port Forwarding */}
                  <div className="mesh-policy-row mesh-ports-row">
                    <div className="setting-row-copy">
                      <span className="setting-row-label">允许转发的本地开发端口</span>
                      <span className="setting-row-hint">
                        仅放行本机 127.0.0.1 列表内的开发服务端口（如 3000、5173）。
                      </span>
                    </div>
                    <div className="mesh-ports-control">
                      <div className="mesh-port-chips">
                        {policy.allowTunnelPorts.length === 0 ? (
                          <span className="mesh-muted-note">未放行端口</span>
                        ) : (
                          policy.allowTunnelPorts.map((port) => (
                            <span key={port} className="mesh-port-chip mono">
                              <span>:{port}</span>
                              <button
                                type="button"
                                className="mesh-port-del"
                                aria-label={`移除端口 ${port}`}
                                disabled={savingPolicy || guardModeEngaged}
                                onClick={() => void handleRemoveTunnelPort(port)}
                              >
                                <X size={10} strokeWidth={1.7} trigger="none" />
                              </button>
                            </span>
                          ))
                        )}
                      </div>
                      <form className="mesh-port-add-form" onSubmit={(e) => void handleAddTunnelPort(e)}>
                        <input
                          type="text"
                          inputMode="numeric"
                          className="field-input mono mesh-port-input"
                          value={portDraft}
                          disabled={savingPolicy || guardModeEngaged}
                          {...portIme.compositionProps}
                          onKeyDown={portIme.handleImeKeyDown}
                          onChange={(e) => setPortDraft(e.target.value.replace(/\D/g, '').slice(0, 5))}
                          placeholder="端口如 5173"
                          aria-label="添加端口"
                        />
                        <button
                          type="submit"
                          className="btn secondary xs"
                          disabled={!portDraft.trim() || savingPolicy || guardModeEngaged}
                        >
                          <Plus size={12} strokeWidth={1.7} trigger="none" />
                          <span>添加</span>
                        </button>
                      </form>
                    </div>
                  </div>

                  {/* Remote Build Cache Budget */}
                  <div className="mesh-policy-row mesh-budget-row">
                    <div className="setting-row-copy">
                      <span className="setting-row-label">远程编译临时缓存上限</span>
                      <span className="setting-row-hint">
                        仅其他电脑调用本机编译时产生的临时缓存（已用 {diskUsedGb.toFixed(1)} / {diskBudgetGb} GB），超限自动清理。
                      </span>
                    </div>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                      <DiskBudgetSlider
                        valueGb={policy.ephemeralDiskBudgetGb}
                        disabled={savingPolicy || guardModeEngaged}
                        onCommit={(nextGb) => patchPolicy({ ephemeralDiskBudgetGb: nextGb })}
                      />
                      <button
                        type="button"
                        className="btn secondary xs"
                        disabled={runningGc}
                        onClick={() => void handleTriggerDiskGc()}
                      >
                        <BrushCleaning size={12} strokeWidth={1.6} trigger="none" />
                        <span>{runningGc ? '清理中' : '清理'}</span>
                      </button>
                    </div>
                  </div>
                  {lastGcSummary && (
                    <div className="mesh-policy-row">
                      <span className={`mesh-disk-used ${diskTone}`}>{lastGcSummary}</span>
                      <button
                        type="button"
                        className="btn ghost xs"
                        onClick={() => void onRefreshDiskBudget()}
                      >
                        刷新占用
                      </button>
                    </div>
                  )}

                  {/* Offline Sync Fallback */}
                  <div className="mesh-policy-row mesh-sync-mode-row">
                    <div className="setting-row-copy">
                      <span className="setting-row-label">离线同步方式</span>
                      <span className="setting-row-hint">{currentMailboxMeta.hint}</span>
                    </div>
                    <div className="seg" role="radiogroup" aria-label="离线同步方式">
                      {MAILBOX_MODES.map((mode) => {
                        const active = mailboxModeDraft === mode.id;
                        return (
                          <button
                            key={mode.id}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            className={`seg-btn ${active ? 'on' : ''}`}
                            onClick={() => handleSelectMailboxMode(mode.id)}
                          >
                            {active && <SlidingIndicator layoutId="mesh-sync-mailbox-mode" />}
                            <span>{mode.label}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <form className="mesh-policy-row mesh-sync-target-row" onSubmit={(e) => void handleTriggerSync(e)}>
                    <div className="mesh-sync-input-wrap">
                      <span className="mesh-sync-input-icon" aria-hidden="true">
                        {mailboxModeDraft === 'git_ref' ? (
                          <GitBranch size={13} strokeWidth={1.6} trigger="none" />
                        ) : mailboxModeDraft === 'folder' ? (
                          <Folder size={13} strokeWidth={1.6} trigger="none" />
                        ) : (
                          <Server size={13} strokeWidth={1.6} trigger="none" />
                        )}
                      </span>
                      <input
                        type="text"
                        className="field-input mono mesh-sync-path-input"
                        value={mailboxPathDraft}
                        {...syncPathIme.compositionProps}
                        onKeyDown={syncPathIme.handleImeKeyDown}
                        onChange={(e) => setMailboxPathDraft(e.target.value)}
                        placeholder={currentMailboxMeta.placeholder}
                        aria-label="同步路径或地址"
                      />
                    </div>
                    <button type="submit" className="btn secondary sm" disabled={syncing}>
                      <span>{syncing ? '同步中…' : '保存并同步'}</span>
                    </button>
                  </form>
                </div>
              </CollapseRegion>
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}

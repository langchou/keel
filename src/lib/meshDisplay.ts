import type { MeshNodeRecord, MeshTransportMode } from '../types/ipc';

export type MeshPathTone = 'ok' | 'accent' | 'warn' | 'muted';
export type MeshFallbackTone = 'accent' | 'warn' | 'danger';
export type MeshChannelCategory = 'local' | 'ssh' | 'lan' | 'p2p' | 'relay' | 'offline';

export interface MeshPathDisplay {
  label: string;
  shortLabel: string;
  tone: MeshPathTone;
  category: MeshChannelCategory;
}

export interface MeshNodePathDisplay extends MeshPathDisplay {
  title: string;
}

export interface MeshTransportModeBadge {
  label: string;
  title: string;
}

export interface MeshTransportFallbackBadge {
  label: string;
  tone: MeshFallbackTone;
  title: string;
}

export function normalizeMeshPathKind(raw?: string | null): string {
  return (raw ?? '').trim().toLowerCase();
}

export function hasConfiguredSshTarget(
  node: Pick<MeshNodeRecord, 'sshTarget'>,
): boolean {
  return Boolean(node.sshTarget?.trim());
}

export function formatMeshTransportModeLabel(
  mode?: MeshTransportMode | string | null,
  hasSshTarget = false,
): string {
  switch ((mode ?? '').trim().toLowerCase()) {
    case 'ssh':
      return '仅 SSH';
    case 'p2p':
      return '仅 P2P';
    case 'auto':
      return hasSshTarget ? '自动 (SSH 优先)' : '自动';
    default:
      // Aligns with backend `node.transport_mode.unwrap_or(MeshTransportMode::P2p)`
      return '仅 P2P';
  }
}

export function formatMeshPathKindLabel(
  pathKind: string,
  opts?: {
    online?: boolean;
    isRevoked?: boolean;
    rttMs?: number | null;
    separator?: string;
    localLabel?: string;
    showLocalRtt?: boolean;
    publicRelayTone?: MeshPathTone;
  },
): MeshPathDisplay {
  if (opts?.isRevoked) {
    return { label: '已移除', shortLabel: '已移除', tone: 'muted', category: 'offline' };
  }
  const kind = normalizeMeshPathKind(pathKind);
  if (opts?.online === false || kind === 'offline') {
    return { label: '离线', shortLabel: '离线', tone: 'muted', category: 'offline' };
  }
  const sep = opts?.separator ?? ' ';
  const hasRtt = typeof opts?.rttMs === 'number' && Number.isFinite(opts.rttMs);
  const rttSuffix = hasRtt ? `${sep}${Math.round(opts.rttMs!)}ms` : '';

  switch (kind) {
    case 'local': {
      const shortLabel = opts?.localLabel ?? '本机';
      return {
        label: opts?.showLocalRtt && hasRtt ? `${shortLabel}${rttSuffix}` : shortLabel,
        shortLabel,
        tone: 'ok',
        category: 'local',
      };
    }
    case 'ssh_direct':
      return {
        label: `SSH 直连${rttSuffix}`,
        shortLabel: 'SSH 直连',
        tone: 'ok',
        category: 'ssh',
      };
    case 'lan_direct':
      return {
        label: `局域网直连${rttSuffix}`,
        shortLabel: '局域网直连',
        tone: 'ok',
        category: 'lan',
      };
    case 'wan_direct':
      return {
        label: `P2P 直连${rttSuffix}`,
        shortLabel: 'P2P 直连',
        tone: 'ok',
        category: 'p2p',
      };
    case 'private_relay':
      return {
        label: `私有中继${rttSuffix}`,
        shortLabel: '私有中继',
        tone: 'accent',
        category: 'relay',
      };
    case 'public_relay':
      return {
        label: `加密中继${rttSuffix}`,
        shortLabel: '加密中继',
        tone: opts?.publicRelayTone ?? 'warn',
        category: 'relay',
      };
    default:
      return {
        label: hasRtt ? `在线${rttSuffix}` : '在线',
        shortLabel: '在线',
        tone: 'ok',
        category: 'p2p',
      };
  }
}

export function formatMeshNodePathTelemetry(
  node: Pick<
    MeshNodeRecord,
    'online' | 'isRevoked' | 'isSelf' | 'pathKind' | 'rttMs' | 'transportMode' | 'sshTarget'
  >,
  opts?: {
    separator?: string;
    localLabel?: string;
    showLocalRtt?: boolean;
    publicRelayTone?: MeshPathTone;
  },
): MeshNodePathDisplay {
  const base = formatMeshPathKindLabel(node.pathKind, {
    online: node.online,
    isRevoked: node.isRevoked,
    rttMs: node.rttMs,
    separator: opts?.separator,
    localLabel: opts?.localLabel,
    showLocalRtt: opts?.showLocalRtt,
    publicRelayTone: opts?.publicRelayTone,
  });

  if (node.isSelf) {
    return { ...base, title: '本机节点' };
  }

  const hasSsh = hasConfiguredSshTarget(node);
  const modeLabel = formatMeshTransportModeLabel(node.transportMode, hasSsh);
  const parts = [`当前生效通道：${base.label}`, `传输策略：${modeLabel}`];
  if (hasSsh && node.sshTarget) {
    parts.push(`SSH 目标：${node.sshTarget.trim()}`);
  }
  return {
    ...base,
    title: parts.join(' · '),
  };
}

export function formatMeshTransportModeBadge(
  node: Pick<
    MeshNodeRecord,
    'isSelf' | 'isRevoked' | 'transportMode' | 'sshTarget'
  >,
): MeshTransportModeBadge | null {
  if (node.isSelf || node.isRevoked) return null;
  const hasSsh = hasConfiguredSshTarget(node);
  const mode = (node.transportMode ?? '').trim().toLowerCase();
  if (mode === 'ssh') {
    return {
      label: '仅 SSH',
      title: '传输策略：仅 SSH（禁用 P2P 回退）',
    };
  }
  if (mode === 'auto' && hasSsh) {
    return {
      label: '自动 · SSH 优先',
      title: '传输策略：自动 (SSH 优先)，SSH 不可达时自动回退 P2P',
    };
  }
  if (mode === 'p2p' && hasSsh) {
    return {
      label: '仅 P2P',
      title: '传输策略：仅 P2P（已停用 SSH 隧道，保留目标配置）',
    };
  }
  return null;
}

export function formatMeshTransportFallbackBadge(
  node: Pick<
    MeshNodeRecord,
    'isSelf' | 'isRevoked' | 'online' | 'pathKind' | 'transportMode' | 'transportDiagCode' | 'transportWarning'
  >,
): MeshTransportFallbackBadge | null {
  if (node.isSelf || node.isRevoked) return null;
  const code = node.transportDiagCode?.trim();
  if (!code) return null;
  const kind = normalizeMeshPathKind(node.pathKind);
  const isOnline = node.online && kind !== 'offline';
  if (kind === 'ssh_direct' && isOnline) return null;
  const mode = (node.transportMode ?? '').trim().toLowerCase();
  const warning = node.transportWarning?.trim();

  if (code === 'SSH_CONNECTING') {
    if (mode === 'auto' && isOnline) {
      return {
        label: 'SSH 建连中',
        tone: 'accent',
        title: warning || '正在建立 SSH 隧道，连通后将自动切换为 SSH 直连',
      };
    }
    return {
      label: 'SSH 连接中…',
      tone: 'accent',
      title: warning || '正在建立 SSH 隧道连接…',
    };
  }
  if (code === 'HOST_KEY_VERIFICATION_FAILED') {
    return {
      label: 'SSH 公钥变更已阻断',
      tone: 'danger',
      title: warning || '远端 SSH HostKey 发生变更，为防止中间人攻击已阻断连接',
    };
  }
  if (code === 'SERVER_UPGRADE_REQUIRED') {
    return {
      label: isOnline ? '旧版服务端 · 已回退 P2P' : '需升级 keel-server',
      tone: 'warn',
      title: warning || '远端 keel-server 缺少 /v1/mesh/rpc 接口，请升级后启用 SSH 隧道',
    };
  }
  if (code === 'SSH_AUTH_FAILED') {
    return {
      label: isOnline ? 'SSH 鉴权失败 · 已回退 P2P' : 'SSH 鉴权失败',
      tone: 'warn',
      title: warning || 'SSH 免密鉴权失败，请检查密钥或 ~/.ssh/config',
    };
  }
  if (code === 'REMOTE_FORWARD_REJECTED') {
    return {
      label: isOnline ? 'SSH 转发受限 · 已回退 P2P' : 'SSH 端口转发被拒绝',
      tone: 'warn',
      title: warning || '远端 sshd 拒绝端口转发（请检查 AllowTcpForwarding 配置）',
    };
  }
  if (code === 'SSH_BINARY_NOT_FOUND') {
    return {
      label: isOnline ? '缺少 OpenSSH · 已回退 P2P' : '本机未安装 OpenSSH',
      tone: 'warn',
      title: warning || '未找到系统 OpenSSH 客户端 (ssh)，请安装后重试',
    };
  }
  if (code === 'KEEL_SERVER_NOT_FOUND') {
    return {
      label: isOnline ? '未检测到 keel-server · 已回退 P2P' : '远端未安装 keel-server',
      tone: 'warn',
      title: warning || '远端未检测到 keel-server 可执行文件',
    };
  }
  if (mode === 'auto' && isOnline) {
    return {
      label: 'SSH 受限 · 已回退 P2P',
      tone: 'warn',
      title: warning || 'SSH 隧道暂不可达，已自动回退 P2P 通道',
    };
  }
  if ((mode === 'ssh' || mode === 'auto') && !isOnline) {
    return {
      label: 'SSH 通道未连通',
      tone: 'warn',
      title: warning || 'SSH 隧道暂未连通，请检查网络、SSH 配置或远端 keel-server 状态',
    };
  }
  return null;
}

export function formatMeshNetworkChannelSummary(
  nodes: ReadonlyArray<
    Pick<MeshNodeRecord, 'isSelf' | 'isRevoked' | 'online' | 'pathKind' | 'transportMode' | 'sshTarget'>
  >,
): { label: string; tone: MeshPathTone } {
  const remoteOnline = nodes.filter(
    (n) => !n.isSelf && !n.isRevoked && n.online && normalizeMeshPathKind(n.pathKind) !== 'offline',
  );
  if (remoteOnline.length === 0) {
    return { label: 'SSH / P2P 双通道', tone: 'ok' };
  }

  let hasSsh = false;
  let hasP2p = false;
  let hasRelay = false;
  for (const node of remoteOnline) {
    const kind = normalizeMeshPathKind(node.pathKind);
    if (kind === 'ssh_direct') {
      hasSsh = true;
    } else if (kind === 'private_relay' || kind === 'public_relay') {
      hasRelay = true;
    } else if (kind === 'lan_direct' || kind === 'wan_direct') {
      hasP2p = true;
    }
  }

  if (hasSsh && !hasP2p && !hasRelay) {
    return { label: 'SSH 隧道直连', tone: 'ok' };
  }
  if (hasSsh && !hasP2p && hasRelay) {
    return { label: 'SSH / 加密中继', tone: 'ok' };
  }
  if (hasSsh && hasP2p) {
    return { label: 'SSH / P2P 双通道', tone: 'ok' };
  }
  if (!hasSsh && hasP2p && !hasRelay) {
    return { label: 'P2P 加密直连', tone: 'ok' };
  }
  if (!hasSsh && hasP2p && hasRelay) {
    return { label: 'P2P / 加密中继', tone: 'ok' };
  }
  if (!hasSsh && !hasP2p && hasRelay) {
    return { label: '加密中继', tone: 'accent' };
  }
  return { label: 'SSH / P2P 双通道', tone: 'ok' };
}

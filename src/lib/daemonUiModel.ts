import type { AcpPermissionRequestEvent } from '../types/ipc.ts';
import type { DaemonRuntimeSnapshot } from './transport/types.ts';

export type DaemonBannerKind = 'hidden' | 'reconnecting' | 'draining';

export interface DaemonBannerView {
  visible: boolean;
  kind: DaemonBannerKind;
  text: string;
  tooltip: string;
  canForceSwitch: boolean;
  versionLabel: string | null;
  activeTurns: number;
  activePtys: number;
}

export function formatCleanDaemonVersion(raw?: string | null): string | null {
  if (!raw) return null;
  const cleaned = raw.trim().replace(/^v/i, '');
  return cleaned.length > 0 ? `v${cleaned}` : null;
}

/**
 * Derives the non-intrusive top-bar pill presentation from the live `DaemonRuntimeSnapshot`.
 *
 * Strictly obeys the calm canvas rule:
 * - Completely hidden (`visible: false`) when connected & not draining, or in embedded mode.
 * - Shows a restrained 1px capsule while reconnecting/disconnected in daemon mode.
 * - Shows a restrained single-line DrainMode upgrade capsule with force-switch affordance when draining.
 */
export function deriveDaemonBannerView(
  snapshot: DaemonRuntimeSnapshot,
): DaemonBannerView {
  const activeTurns = Math.max(0, Math.floor(snapshot.activeTurns || 0));
  const activePtys = Math.max(0, Math.floor(snapshot.activePtys || 0));
  const versionLabel = formatCleanDaemonVersion(snapshot.pendingUpgradeVersion);

  if (snapshot.draining) {
    const versionPrefix = versionLabel ? `新内核 ${versionLabel}` : '新内核';
    const text =
      activeTurns > 0
        ? `${versionPrefix} 就绪，待当前 ${activeTurns} 个任务结束后自动切换`
        : `${versionPrefix} 就绪，即将自动切换`;
    const tooltip =
      activeTurns > 0
        ? `${text}（活跃终端 ${activePtys}）`
        : `${versionPrefix} 已排空，正在切换至新后台引擎`;
    return {
      visible: true,
      kind: 'draining',
      text,
      tooltip,
      canForceSwitch: true,
      versionLabel,
      activeTurns,
      activePtys,
    };
  }

  if (
    snapshot.mode === 'daemon' &&
    (snapshot.connectionState === 'reconnecting' ||
      snapshot.connectionState === 'disconnected')
  ) {
    const tooltip = snapshot.lastError
      ? `本地引擎连接中断，正在自动重连（${snapshot.lastError}）`
      : '本地引擎连接中断，正在自动重连并追帧';
    return {
      visible: true,
      kind: 'reconnecting',
      text: '正在重连本地引擎…',
      tooltip,
      canForceSwitch: false,
      versionLabel: null,
      activeTurns,
      activePtys,
    };
  }

  return {
    visible: false,
    kind: 'hidden',
    text: '',
    tooltip: '',
    canForceSwitch: false,
    versionLabel: null,
    activeTurns,
    activePtys,
  };
}

/**
 * Builds the single-line read-only runtime summary shown in Settings -> Account & System -> Advanced.
 */
export function formatDaemonRuntimeSummary(
  snapshot: DaemonRuntimeSnapshot,
): string {
  const status = snapshot.daemonStatus;
  const protocolVersion = status?.protocolVersion ?? 1;
  const activeTurns = Math.max(0, Math.floor(snapshot.activeTurns || 0));

  if (snapshot.mode === 'daemon') {
    const pidLabel = status?.pid != null ? `PID ${status.pid}` : '运行中';
    const base = `独立常驻 keeld (${pidLabel}) · 协议 v${protocolVersion} · 活跃任务 ${activeTurns}`;
    if (snapshot.draining) {
      const nextVer = formatCleanDaemonVersion(snapshot.pendingUpgradeVersion);
      return nextVer ? `${base} · 待切 ${nextVer}` : `${base} · 排空切换中`;
    }
    if (snapshot.reconnecting) {
      return `${base} · 重连中`;
    }
    return base;
  }

  return `单进程内嵌模式 · 协议 v${protocolVersion} · 活跃任务 ${activeTurns}`;
}

/**
 * Reconciles pending permission approval cards across `hello` frames and `ReplayGap` recovery.
 * Preserves deterministic order and never duplicates or drops active approvals.
 */
export function mergeHydratedPendingApprovals(
  current: readonly AcpPermissionRequestEvent[],
  incoming: readonly AcpPermissionRequestEvent[],
  opts?: { replace?: boolean },
): AcpPermissionRequestEvent[] {
  const seen = new Set<string>();
  const out: AcpPermissionRequestEvent[] = [];

  if (opts?.replace) {
    for (const item of incoming) {
      if (!item?.requestId || seen.has(item.requestId)) continue;
      seen.add(item.requestId);
      out.push(item);
    }
    if (
      out.length === current.length &&
      out.every((item, idx) => current[idx]?.requestId === item.requestId)
    ) {
      return current as AcpPermissionRequestEvent[];
    }
    return out;
  }

  for (const item of current) {
    if (!item?.requestId || seen.has(item.requestId)) continue;
    seen.add(item.requestId);
    out.push(item);
  }
  let added = false;
  for (const item of incoming) {
    if (!item?.requestId || seen.has(item.requestId)) continue;
    seen.add(item.requestId);
    out.push(item);
    added = true;
  }
  return added ? out : (current as AcpPermissionRequestEvent[]);
}

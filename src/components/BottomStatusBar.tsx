import React, { useMemo } from 'react';
import { Cable, Download, GitFork, HardDrive } from 'kubai-icons-react/line';
import { formatMeshNetworkChannelSummary } from '../lib/meshDisplay';
import type { ExtensionStatusBarPillProps } from '../types/extensions';
import type { MeshStatusSnapshot } from '../types/ipc';
import '../styles/composer-orca.css';
import '../styles/extensions-stage.css';

export interface BottomStatusBarProps {
  /** Whether to display the full telemetry strip (default true for backward compatibility). */
  showTelemetry?: boolean;
  /** Optional single compact summary capsule published by an active external extension. */
  extensionPill?: ExtensionStatusBarPillProps | null;
  /** Optional full Mesh snapshot (used as fallback when onlineCount / bestRttMs are omitted). */
  meshStatus?: MeshStatusSnapshot | null;
  /** Live online mesh node count (including self). */
  onlineCount?: number;
  /** Lowest active RTT in milliseconds among online peers. */
  bestRttMs?: number | null;
  /** Borrowed ephemeral build cache currently used (GB). */
  diskUsedGb?: number | null;
  /** Configured ephemeral borrowed disk budget cap (GB). */
  diskBudgetGb?: number | null;
  /** Count of active keel/tunnel/1 loopback port tunnels. */
  tunnelCount?: number;
  /** Count of currently running sub-agents / child threads. */
  activeSubAgentCount?: number;
  /** Whether a newer Keel desktop release is available. */
  updateAvailable?: boolean;
  /** Optional version label for the available update (e.g. "0.2.1"). */
  updateVersion?: string | null;
  /** Click handlers for interactive telemetry controls. */
  onOpenMesh?: () => void;
  onOpenDiskSettings?: () => void;
  onOpenTunnels?: () => void;
  onOpenSubAgents?: () => void;
  onOpenUpdates?: () => void;
  className?: string;
}

function formatGbCompact(value: number): string {
  const safe = Math.max(0, value);
  if (Math.abs(safe - Math.round(safe)) < 0.05) {
    return String(Math.round(safe));
  }
  return safe.toFixed(1);
}

export function BottomStatusBar({
  showTelemetry = true,
  extensionPill = null,
  meshStatus,
  onlineCount: explicitOnlineCount,
  bestRttMs: explicitBestRttMs,
  diskUsedGb,
  diskBudgetGb: explicitDiskBudgetGb,
  tunnelCount = 0,
  activeSubAgentCount = 0,
  updateAvailable = false,
  updateVersion,
  onOpenMesh,
  onOpenDiskSettings,
  onOpenTunnels,
  onOpenSubAgents,
  onOpenUpdates,
  className,
}: BottomStatusBarProps) {
  const derivedMesh = useMemo(() => {
    const nodes = meshStatus?.nodes ?? [];
    const onlineNodes = nodes.filter((n) => n.online && !n.isRevoked);
    const count =
      explicitOnlineCount ??
      meshStatus?.onlineCount ??
      (onlineNodes.length > 0 ? onlineNodes.length : 1);

    let rtt = explicitBestRttMs;
    if (rtt === undefined) {
      const peerRtts = onlineNodes
        .filter((n) => !n.isSelf && typeof n.rttMs === 'number' && Number.isFinite(n.rttMs))
        .map((n) => n.rttMs as number);
      if (peerRtts.length > 0) {
        rtt = Math.min(...peerRtts);
      } else {
        const anyRtt = onlineNodes
          .filter((n) => typeof n.rttMs === 'number' && Number.isFinite(n.rttMs))
          .map((n) => n.rttMs as number);
        rtt = anyRtt.length > 0 ? Math.min(...anyRtt) : null;
      }
    }

    return { onlineCount: Math.max(0, count), bestRttMs: rtt };
  }, [meshStatus, explicitOnlineCount, explicitBestRttMs]);

  const resolvedBudgetGb =
    explicitDiskBudgetGb ?? meshStatus?.inboundPolicy?.ephemeralDiskBudgetGb ?? null;
  const showDiskBudget =
    diskUsedGb != null &&
    Number.isFinite(diskUsedGb) &&
    resolvedBudgetGb != null &&
    resolvedBudgetGb > 0;

  const diskRatio = showDiskBudget ? diskUsedGb! / resolvedBudgetGb! : 0;
  const diskToneClass =
    diskRatio >= 0.95 ? 'tone-danger' : diskRatio >= 0.8 ? 'tone-warn' : '';

  const meshChannelLabel = useMemo(
    () => (meshStatus?.nodes?.length ? formatMeshNetworkChannelSummary(meshStatus.nodes).label : null),
    [meshStatus],
  );

  const meshLabel =
    derivedMesh.bestRttMs != null
      ? `${derivedMesh.onlineCount} 节点 · ${Math.round(derivedMesh.bestRttMs)}ms`
      : `${derivedMesh.onlineCount} 节点`;

  const meshAriaLabel = meshChannelLabel
    ? `Keel Connect：${meshLabel} · ${meshChannelLabel}`
    : `Keel Connect：${meshLabel}`;

  const meshTitle = `${meshAriaLabel} · 点击管理已连接设备`;

  const updateLabel = updateVersion
    ? `v${updateVersion.replace(/^v/i, '')}`
    : '有更新';

  if (!showTelemetry && !extensionPill) {
    return null;
  }

  const extPillToneClass =
    extensionPill?.tone && extensionPill.tone !== 'neutral'
      ? `tone-${extensionPill.tone}`
      : '';

  if (!showTelemetry && extensionPill) {
    return (
      <footer
        className={
          className
            ? `keel-bottom-bar ext-only ${className}`
            : 'keel-bottom-bar ext-only'
        }
        aria-label="扩展状态栏"
      >
        <div className="keel-bottom-right">
          <button
            type="button"
            className={`keel-sbar-ext-pill ${extPillToneClass}`.trim()}
            title={extensionPill.tooltip || extensionPill.text}
            aria-label={extensionPill.tooltip || extensionPill.text}
            data-ext-pill-id={extensionPill.id}
            onClick={extensionPill.onClick}
          >
            {extensionPill.tone === 'accent' && (
              <span className="keel-sbar-dot accent" aria-hidden="true" />
            )}
            <span>{extensionPill.text}</span>
          </button>
        </div>
      </footer>
    );
  }

  return (
    <footer
      className={className ? `keel-bottom-bar ${className}` : 'keel-bottom-bar'}
      aria-label="Keel 运行态遥测栏"
    >
      <div className="keel-bottom-left">
        <button
          type="button"
          className="keel-sbar-item"
          title={meshTitle}
          aria-label={meshAriaLabel}
          onClick={onOpenMesh}
        >
          <span
            className={`keel-sbar-dot ${derivedMesh.onlineCount > 0 ? 'online' : ''}`}
            aria-hidden="true"
          />
          <span>{meshLabel}</span>
        </button>

        {showDiskBudget && (
          <>
            <span className="keel-sbar-sep" aria-hidden="true" />
            <button
              type="button"
              className={`keel-sbar-item ${diskToneClass}`}
              title={`远程编译缓存：已用 ${formatGbCompact(diskUsedGb!)} GB / 上限 ${formatGbCompact(resolvedBudgetGb!)} GB`}
              aria-label={`远程缓存 ${formatGbCompact(diskUsedGb!)}/${formatGbCompact(resolvedBudgetGb!)}G`}
              onClick={onOpenDiskSettings ?? onOpenMesh}
            >
              <HardDrive size={11} strokeWidth={1.65} trigger="none" />
              <span>
                借调 {formatGbCompact(diskUsedGb!)}/{formatGbCompact(resolvedBudgetGb!)}G
              </span>
            </button>
          </>
        )}
      </div>

      <div className="keel-bottom-right">
        <button
          type="button"
          className={`keel-sbar-item ${tunnelCount > 0 ? 'active' : ''}`}
          title={`活跃 Loopback 端口隧道：${tunnelCount}`}
          aria-label={`活跃 Loopback 端口隧道 ${tunnelCount}`}
          onClick={onOpenTunnels ?? onOpenMesh}
        >
          <Cable size={11} strokeWidth={1.65} trigger="none" />
          <span className="keel-sbar-num">{tunnelCount}</span>
        </button>

        <button
          type="button"
          className={`keel-sbar-item ${activeSubAgentCount > 0 ? 'active' : ''}`}
          title={`活跃子智能体：${activeSubAgentCount}`}
          aria-label={`活跃子智能体 ${activeSubAgentCount}`}
          onClick={onOpenSubAgents}
        >
          {activeSubAgentCount > 0 && (
            <span className="keel-sbar-dot accent" aria-hidden="true" />
          )}
          <GitFork size={11} strokeWidth={1.65} trigger="none" />
          <span className="keel-sbar-num">{activeSubAgentCount}</span>
        </button>

        {updateAvailable && (
          <>
            <span className="keel-sbar-sep" aria-hidden="true" />
            <button
              type="button"
              className="keel-sbar-item active"
              title={`发现 Keel 新版本${updateVersion ? ` (${updateVersion})` : ''} · 点击前往设置更新`}
              aria-label={`发现新版本 ${updateLabel}`}
              onClick={onOpenUpdates}
            >
              <span className="keel-sbar-dot accent" aria-hidden="true" />
              <Download size={11} strokeWidth={1.65} trigger="none" />
              <span>{updateLabel}</span>
            </button>
          </>
        )}
        {extensionPill && (
          <>
            <span className="keel-sbar-sep" aria-hidden="true" />
            <button
              type="button"
              className={`keel-sbar-ext-pill ${extPillToneClass}`.trim()}
              title={extensionPill.tooltip || extensionPill.text}
              aria-label={extensionPill.tooltip || extensionPill.text}
              data-ext-pill-id={extensionPill.id}
              onClick={extensionPill.onClick}
            >
              <span>{extensionPill.text}</span>
            </button>
          </>
        )}
      </div>
    </footer>
  );
}

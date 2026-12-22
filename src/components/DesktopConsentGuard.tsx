import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Clock,
  Eye,
  LoaderCircle,
  Power,
  ShieldAlert,
  ShieldCheck,
  ShieldLock,
  X,
} from 'kubai-icons-react/line';
import { ipc } from '../lib/ipc';
import { formatMeshPathKindLabel } from '../lib/meshDisplay';
import type {
  DesktopConsentGrantRecord,
  DesktopConsentRequestRecord,
  DesktopMediaStatusSnapshot,
} from '../types/ipc';

export interface DesktopConsentGuardProps {
  status: DesktopMediaStatusSnapshot | null;
  modKey?: '⌘' | 'Ctrl';
  onStatusChange: (next: DesktopMediaStatusSnapshot) => void;
  onNotify: (text: string, tone?: 'emerald' | 'amber') => void;
}

function isKillSwitchHotkey(e: KeyboardEvent): boolean {
  return (
    (e.metaKey || e.ctrlKey) &&
    e.shiftKey &&
    (e.key === 'Escape' || e.code === 'Escape')
  );
}

function cleanIpcError(err: unknown): string {
  return String(err ?? '未知错误')
    .replace(/^Error:\s*/i, '')
    .trim();
}

function formatMmSs(totalSecs: number): string {
  const clamped = Math.max(0, Math.floor(totalSecs));
  const mins = Math.floor(clamped / 60);
  const secs = clamped % 60;
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

function computeRemainingSecs(
  expiresAt: string,
  fallbackRemainingSecs: number,
  syncedAtMs: number,
  nowMs: number,
): number {
  const parsed = Date.parse(expiresAt);
  if (Number.isFinite(parsed)) {
    return Math.max(0, Math.ceil((parsed - nowMs) / 1000));
  }
  const elapsedSecs = Math.max(0, Math.floor((nowMs - syncedAtMs) / 1000));
  return Math.max(0, fallbackRemainingSecs - elapsedSecs);
}

function formatPeerRole(role: string): string {
  switch (role.toLowerCase()) {
    case 'admin':
      return '管理员节点 (Admin)';
    case 'workstation':
      return '工作站 (Workstation)';
    case 'super_node':
      return '公网中继节点 (SuperNode)';
    case 'mobile':
      return '移动终端 (Mobile)';
    case 'runner':
      return '执行节点 (Runner)';
    default:
      return role || '工作站';
  }
}

function formatPathKind(pathKind: string, rttMs: number | null): string {
  const normalized = pathKind.trim().toLowerCase();
  if (
    normalized === 'local' ||
    normalized === 'ssh_direct' ||
    normalized === 'lan_direct' ||
    normalized === 'wan_direct' ||
    normalized === 'private_relay' ||
    normalized === 'public_relay' ||
    normalized === 'offline'
  ) {
    return formatMeshPathKindLabel(normalized, {
      online: normalized !== 'offline',
      rttMs,
      separator: ' · ',
      localLabel: '本机直连',
    }).label;
  }
  const rtt = rttMs != null ? ` · ${rttMs}ms` : '';
  return `${pathKind || '加密通道'}${rtt}`;
}

function formatScopeTag(scope: string): string {
  switch (scope.toLowerCase()) {
    case 'desktop_view':
    case 'desktop:view':
      return '桌面观摩 (DesktopView)';
    case 'desktop_control':
    case 'desktop:control':
      return '键鼠控制 (DesktopControl)';
    default:
      return scope;
  }
}

function hasControlScope(scopes: string[]): boolean {
  return scopes.some((s) => {
    const low = s.toLowerCase();
    return low === 'desktop_control' || low === 'desktop:control';
  });
}

export function DesktopConsentGuard({
  status,
  modKey = '⌘',
  onStatusChange,
  onNotify,
}: DesktopConsentGuardProps) {
  const [nowMs, setNowMs] = useState<number>(() => Date.now());
  const [statusSyncedAtMs, setStatusSyncedAtMs] = useState<number>(() => Date.now());
  const [localSuppressUntilMs, setLocalSuppressUntilMs] = useState<number>(0);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [modalError, setModalError] = useState<string | null>(null);

  const killInFlightRef = useRef(false);
  const lastPhysicalReportMsRef = useRef(0);
  const expiredRefreshIdRef = useRef<string | null>(null);

  const hotkeyLabel = modKey === 'Ctrl' ? 'Ctrl+Shift+Esc' : '⌘⇧Esc';

  // Only inbound requests (remote peer requesting to view/control THIS machine) trigger
  // the local confirmation modal & host-side guard banner; outbound requests wait on the peer.
  const activeGrants = useMemo(
    () => (status?.activeGrants ?? []).filter((g) => g.direction !== 'outbound'),
    [status?.activeGrants],
  );
  const pendingRequests = useMemo(
    () => (status?.pendingRequests ?? []).filter((r) => r.direction !== 'outbound'),
    [status?.pendingRequests],
  );
  const guardModeEngaged = Boolean(status?.guardModeEngaged);

  // Sync wall-clock baseline & physical suppression deadline whenever snapshot updates
  useEffect(() => {
    const now = Date.now();
    setStatusSyncedAtMs(now);
    setNowMs(now);
    if (status && status.physicalInputSuppressedMs > 0) {
      const targetUntil = now + status.physicalInputSuppressedMs;
      setLocalSuppressUntilMs((prev) => Math.max(prev, targetUntil));
    } else if (!status || !status.guardModeEngaged) {
      setLocalSuppressUntilMs(0);
    }
  }, [status]);

  // Clear stale modal error when switching pending request
  const topPending: DesktopConsentRequestRecord | null = pendingRequests[0] ?? null;
  useEffect(() => {
    setModalError(null);
  }, [topPending?.requestId]);

  const primaryGrant: DesktopConsentGrantRecord | null = useMemo(() => {
    if (activeGrants.length === 0) return null;
    return activeGrants.find((g) => g.mode === 'control') ?? activeGrants[0];
  }, [activeGrants]);

  const isBannerVisible = primaryGrant !== null;
  const isModalVisible = topPending !== null;
  const isPhysicallySuppressed = localSuppressUntilMs > nowMs;

  // Live ticker: 200ms while physical suppression badge is counting down, 1000ms for MM:SS / 45s timers
  useEffect(() => {
    if (!isBannerVisible && !isModalVisible && !isPhysicallySuppressed) {
      return;
    }
    const intervalMs = isPhysicallySuppressed ? 200 : 1000;
    const timer = window.setInterval(() => {
      setNowMs(Date.now());
    }, intervalMs);
    return () => window.clearInterval(timer);
  }, [isBannerVisible, isModalVisible, isPhysicallySuppressed]);

  const grantRemainingSecs = primaryGrant
    ? computeRemainingSecs(
        primaryGrant.expiresAt,
        primaryGrant.remainingSecs,
        statusSyncedAtMs,
        nowMs,
      )
    : 0;

  const pendingRemainingSecs = topPending
    ? computeRemainingSecs(
        topPending.expiresAt,
        topPending.remainingSecs,
        statusSyncedAtMs,
        nowMs,
      )
    : 0;

  // Refresh backend status once a pending consent request reaches 0s so expired prompts dismiss cleanly
  useEffect(() => {
    if (!topPending || pendingRemainingSecs > 0) return;
    if (expiredRefreshIdRef.current === topPending.requestId) return;
    expiredRefreshIdRef.current = topPending.requestId;
    ipc
      .meshDesktopStatus()
      .then((next) => {
        onStatusChange(next);
      })
      .catch(() => {});
  }, [topPending, pendingRemainingSecs, onStatusChange]);

  const handleEmergencyKill = useCallback(
    async (reason: string) => {
      if (killInFlightRef.current) return;
      killInFlightRef.current = true;
      setBusyAction('kill');
      const startedAt = performance.now();
      try {
        const res = await ipc.meshEmergencyKillDesktop(reason);
        const elapsedMs =
          typeof res.elapsedMs === 'number' && Number.isFinite(res.elapsedMs)
            ? res.elapsedMs
            : Math.max(1, Math.round(performance.now() - startedAt));
        setLocalSuppressUntilMs(0);
        try {
          const next = await ipc.meshDesktopStatus();
          onStatusChange(next);
        } catch {
          // status event stream will reconcile if immediate query fails
        }
        if (res.revokedGrants > 0 || res.stoppedSessions > 0) {
          onNotify(
            `已触发紧急熔断（${elapsedMs}ms）：撤销 ${res.revokedGrants} 项授权、终止 ${res.stoppedSessions} 路视口流并释放全部按键。`,
            'amber',
          );
        } else {
          onNotify(
            `紧急熔断已执行（${elapsedMs}ms）：当前无活跃远控会话，已确认释放全部修饰键。`,
            'emerald',
          );
        }
      } catch (err) {
        onNotify(`紧急熔断执行异常：${cleanIpcError(err)}`, 'amber');
      } finally {
        killInFlightRef.current = false;
        setBusyAction((cur) => (cur === 'kill' ? null : cur));
      }
    },
    [onNotify, onStatusChange],
  );

  // Global capture-phase panic kill-switch: Cmd+Shift+Esc (macOS) / Ctrl+Shift+Esc (Win/Linux)
  useEffect(() => {
    const onGlobalKeyDown = (e: KeyboardEvent) => {
      if (!isKillSwitchHotkey(e)) return;
      e.preventDefault();
      e.stopPropagation();
      e.stopImmediatePropagation();
      void handleEmergencyKill('hotkey_kill_switch');
    };
    window.addEventListener('keydown', onGlobalKeyDown, true);
    return () => {
      window.removeEventListener('keydown', onGlobalKeyDown, true);
    };
  }, [handleEmergencyKill]);

  // Physical local input priority while GuardMode is engaged (throttled every 400ms -> 1.5s suppression)
  useEffect(() => {
    if (!guardModeEngaged) return;

    const triggerPhysicalInput = (e: Event) => {
      if (!e.isTrusted) return;
      if (e instanceof KeyboardEvent && isKillSwitchHotkey(e)) return;

      // Avoid self-suppressing outgoing control actions when interacting with our own live viewport canvas
      const target = e.target as HTMLElement | null;
      if (target && typeof target.closest === 'function' && target.closest('.remote-live-canvas-wrap')) {
        return;
      }

      const now = Date.now();
      if (now - lastPhysicalReportMsRef.current < 400) return;
      lastPhysicalReportMsRef.current = now;

      ipc
        .meshReportPhysicalInput()
        .then((suppressMs) => {
          const duration = typeof suppressMs === 'number' && suppressMs > 0 ? suppressMs : 1500;
          setLocalSuppressUntilMs(Date.now() + duration);
        })
        .catch(() => {});
    };

    window.addEventListener('pointerdown', triggerPhysicalInput, true);
    window.addEventListener('keydown', triggerPhysicalInput, true);
    return () => {
      window.removeEventListener('pointerdown', triggerPhysicalInput, true);
      window.removeEventListener('keydown', triggerPhysicalInput, true);
    };
  }, [guardModeEngaged]);

  const handleDowngradeControl = async (grant: DesktopConsentGrantRecord) => {
    if (busyAction) return;
    setBusyAction('downgrade');
    try {
      const next = await ipc.meshDowngradeDesktopConsent(grant.grantId);
      setLocalSuppressUntilMs(0);
      onStatusChange(next);
      onNotify(
        `已暂停 ${grant.peerDisplayName} 的键鼠控制并退回仅观摩模式（敏感操作锁已解除）。`,
        'emerald',
      );
    } catch (err) {
      onNotify(`暂停控制失败：${cleanIpcError(err)}`, 'amber');
    } finally {
      setBusyAction(null);
    }
  };

  const handleRespondConsent = async (
    request: DesktopConsentRequestRecord,
    decision: 'deny' | 'view_only' | 'control',
  ) => {
    if (busyAction) return;
    setBusyAction(`consent-${decision}`);
    setModalError(null);
    try {
      const next = await ipc.meshRespondDesktopConsent({
        requestId: request.requestId,
        decision,
        ttlSecs: request.ttlSecs,
        allowClipboard: decision === 'deny' ? false : request.allowClipboard,
      });
      onStatusChange(next);
      if (decision === 'deny') {
        onNotify(`已拒绝 ${request.peerDisplayName} 的远程桌面请求。`, 'emerald');
      } else if (decision === 'control') {
        onNotify(
          `已授权 ${request.peerDisplayName} 观摩与键鼠控制（≤${Math.max(1, Math.round(request.ttlSecs / 60))}m，GuardMode 已锁定敏感操作）。`,
          'amber',
        );
      } else {
        onNotify(
          `已授权 ${request.peerDisplayName} 仅观摩桌面（不授予键鼠输入权限）。`,
          'emerald',
        );
      }
    } catch (err) {
      const msg = cleanIpcError(err);
      setModalError(msg);
      onNotify(`处理远程桌面授权失败：${msg}`, 'amber');
    } finally {
      setBusyAction(null);
    }
  };

  const effectiveSuppressMs = Math.max(
    0,
    localSuppressUntilMs - nowMs,
    status?.physicalInputSuppressedMs && nowMs - statusSyncedAtMs < status.physicalInputSuppressedMs
      ? status.physicalInputSuppressedMs - (nowMs - statusSyncedAtMs)
      : 0,
  );

  const isControlMode = primaryGrant?.mode === 'control';
  const pendingRequestsControl = topPending ? hasControlScope(topPending.requestedScopes) : false;

  if (!isBannerVisible && !isModalVisible) {
    return null;
  }

  return (
    <>
      {/* 1. Unhideable Top Security Guard Banner (always visible across all views) */}
      {primaryGrant && (
        <div
          className={`desktop-guard-banner ${isControlMode ? 'control' : 'view'}`}
          role="region"
          aria-label="远程桌面实时安全守卫条"
          aria-live="polite"
        >
          <div className="desktop-guard-left">
            <div className="desktop-guard-title">
              {isControlMode ? (
                <ShieldAlert size={14} strokeWidth={1.8} trigger="none" />
              ) : (
                <Eye size={14} strokeWidth={1.8} trigger="none" />
              )}
              <span>
                {isControlMode ? '远程控制中 · 敏感操作已锁定' : '仅观摩模式'}
              </span>
            </div>

            <div className="desktop-guard-meta">
              <span>{primaryGrant.peerDisplayName}</span>
              <span className="desktop-guard-pill mono" title={primaryGrant.peerNodeId}>
                {primaryGrant.peerShortFingerprint}
              </span>
              <span className="desktop-guard-pill mono" title="本次会话授权剩余有效期">
                <Clock size={11} strokeWidth={1.7} trigger="none" />
                <span>{formatMmSs(grantRemainingSecs)}</span>
              </span>

              {activeGrants.length > 1 && (
                <span className="desktop-guard-pill mono">
                  +{activeGrants.length - 1} 会话
                </span>
              )}

              {effectiveSuppressMs > 0 && (
                <span className="desktop-guard-pill warn">
                  物理键鼠优先抑制中 ({(effectiveSuppressMs / 1000).toFixed(1)}s)
                </span>
              )}

              {status?.osScreenLocked && (
                <span className="desktop-guard-pill warn">系统锁屏 · 已触发熔断保护</span>
              )}
            </div>
          </div>

          <div className="desktop-guard-actions">
            {isControlMode && (
              <button
                type="button"
                className="btn secondary xs"
                disabled={Boolean(busyAction)}
                onClick={() => void handleDowngradeControl(primaryGrant)}
                title="立即收回键鼠控制权限，退回只读观摩并解除 GuardMode"
              >
                {busyAction === 'downgrade' ? (
                  <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
                ) : (
                  <Eye size={12} strokeWidth={1.7} trigger="none" />
                )}
                <span>暂停控制</span>
              </button>
            )}

            <button
              type="button"
              className="btn danger-solid xs"
              disabled={busyAction === 'kill'}
              onClick={() => void handleEmergencyKill('banner_kill_switch')}
              title={`立即撤销全部远程桌面授权、切断媒体流并释放按键（全局快捷键 ${hotkeyLabel}）`}
            >
              {busyAction === 'kill' ? (
                <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
              ) : (
                <Power size={12} strokeWidth={1.8} trigger="none" />
              )}
              <span>立即断开 ({hotkeyLabel})</span>
            </button>
          </div>
        </div>
      )}

      {/* 2. Unforgeable Local Human Consent Confirmation Modal (45s TTL) */}
      {topPending && (
        <div
          className="desktop-consent-backdrop"
          role="dialog"
          aria-modal="true"
          aria-labelledby="desktop-consent-modal-title"
        >
          <div className="desktop-consent-modal">
            <div className="desktop-consent-head">
              <div className="desktop-consent-title" id="desktop-consent-modal-title">
                <ShieldLock size={16} strokeWidth={1.7} trigger="none" />
                <span>本机三重锁确认 · 远程桌面请求</span>
                {pendingRequests.length > 1 && (
                  <span className="desktop-guard-pill mono">1 / {pendingRequests.length}</span>
                )}
              </div>
              <span className="desktop-consent-timer mono">
                <Clock size={12} strokeWidth={1.7} trigger="none" />
                <span>{pendingRemainingSecs > 0 ? `${pendingRemainingSecs}s` : '已超时'}</span>
              </span>
            </div>

            <div className="desktop-consent-grid">
              <div className="desktop-consent-row">
                <span>已验证设备</span>
                <strong>{topPending.peerDisplayName}</strong>
              </div>
              <div className="desktop-consent-row">
                <span>节点指纹 (NodeId)</span>
                <span className="mono" title={topPending.peerNodeId}>
                  {topPending.peerShortFingerprint}
                </span>
              </div>
              <div className="desktop-consent-row">
                <span>节点角色</span>
                <span>{formatPeerRole(topPending.peerRole)}</span>
              </div>
              <div className="desktop-consent-row">
                <span>运行平台</span>
                <span>{topPending.peerPlatform}</span>
              </div>
              <div className="desktop-consent-row">
                <span>连接路径与延迟</span>
                <span className="mono">
                  {formatPathKind(topPending.pathKind, topPending.rttMs)}
                </span>
              </div>
              <div className="desktop-consent-row">
                <span>请求权限范围</span>
                <span>{topPending.requestedScopes.map(formatScopeTag).join(' · ')}</span>
              </div>
              <div className="desktop-consent-row">
                <span>剪贴板同步</span>
                <span>
                  {topPending.allowClipboard
                    ? '允许文本剪贴板同步（上限 1 MiB）'
                    : '禁用（仅画面/输入，不同步剪贴板）'}
                </span>
              </div>
              <div className="desktop-consent-row">
                <span>单次授权上限</span>
                <span className="mono">
                  ≤ {Math.max(1, Math.round(topPending.ttlSecs / 60))} 分钟 · 5 分钟无操作自动降级
                </span>
              </div>
            </div>

            <div className="desktop-consent-reason">
              <div>
                <strong>申请说明：</strong>
                <span>{topPending.reason || '请求在应用内建立实时远端调试视口'}</span>
              </div>
              <div>
                授权生效后，顶部安全守卫条将全程置顶且不可隐藏；如授予键鼠控制，本机根密钥与节点策略修改将自动锁定，随时可按{' '}
                <span className="mono">{hotkeyLabel}</span> 在 100ms 内瞬断。
              </div>
            </div>

            {modalError && (
              <div
                className="remote-tunnel-error"
                role="alert"
                style={{ margin: '10px 18px 0', borderRadius: 'var(--r-ctl)' }}
              >
                <ShieldAlert size={13} strokeWidth={1.7} className="remote-tunnel-err-icon" trigger="none" />
                <div className="remote-tunnel-err-body">
                  <span>{modalError}</span>
                </div>
                <button
                  type="button"
                  className="icon-btn xs"
                  aria-label="关闭提示"
                  onClick={() => setModalError(null)}
                >
                  <X size={11} strokeWidth={1.7} trigger="none" />
                </button>
              </div>
            )}

            <div className="desktop-consent-actions">
              <button
                type="button"
                className="btn ghost sm"
                disabled={Boolean(busyAction)}
                onClick={() => void handleRespondConsent(topPending, 'deny')}
              >
                {busyAction === 'consent-deny' ? (
                  <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" trigger="none" />
                ) : (
                  <X size={13} strokeWidth={1.7} trigger="none" />
                )}
                <span>拒绝</span>
              </button>

              <button
                type="button"
                className="btn secondary sm"
                disabled={Boolean(busyAction) || pendingRemainingSecs <= 0}
                onClick={() => void handleRespondConsent(topPending, 'view_only')}
              >
                {busyAction === 'consent-view_only' ? (
                  <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" trigger="none" />
                ) : (
                  <Eye size={13} strokeWidth={1.7} trigger="none" />
                )}
                <span>仅允许观摩</span>
              </button>

              {pendingRequestsControl && (
                <button
                  type="button"
                  className="btn primary sm"
                  disabled={Boolean(busyAction) || pendingRemainingSecs <= 0}
                  onClick={() => void handleRespondConsent(topPending, 'control')}
                >
                  {busyAction === 'consent-control' ? (
                    <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" trigger="none" />
                  ) : (
                    <ShieldCheck size={13} strokeWidth={1.7} trigger="none" />
                  )}
                  <span>允许观摩与控制 (≤15m)</span>
                </button>
              )}
            </div>
          </div>
        </div>
      )}
    </>
  );
}

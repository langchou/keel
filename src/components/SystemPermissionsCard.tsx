import React, { useCallback, useEffect, useState } from 'react';
import {
  Bell,
  CircleCheck,
  ExternalLink,
  Globe,
  HardDrive,
  Monitor,
  RotateCw,
  Shield,
  ShieldCheck,
} from 'kubai-icons-react/line';
import { ipc } from '../lib/ipc';
import type { SystemPermissionItem, SystemSetupSnapshot } from '../types/ipc';

export interface SystemPermissionsCardProps {
  /** Compact variant used inside Settings -> 系统权限与网络 */
  compact?: boolean;
  onStatusLoaded?: (snapshot: SystemSetupSnapshot) => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

function renderPermissionIcon(id: string) {
  switch (id) {
    case 'full_disk_access':
      return <HardDrive size={15} strokeWidth={1.6} trigger="none" />;
    case 'notifications':
      return <Bell size={15} strokeWidth={1.6} trigger="none" />;
    case 'screen_recording':
      return <Monitor size={15} strokeWidth={1.6} trigger="none" />;
    case 'accessibility':
      return <ShieldCheck size={15} strokeWidth={1.6} trigger="none" />;
    default:
      return <Shield size={15} strokeWidth={1.6} trigger="none" />;
  }
}

function getStatusPill(
  item: SystemPermissionItem,
  testedNotification: boolean,
): { label: string; tone: 'ok' | 'warn' | 'muted' } {
  if (item.status === 'granted') {
    return { label: '已授权', tone: 'ok' };
  }
  if (item.status === 'denied') {
    return { label: '已拒绝', tone: 'warn' };
  }
  if (item.status === 'not_determined') {
    return { label: '待授权', tone: 'warn' };
  }
  if (item.level === 'recommended' && item.status === 'not_granted') {
    return { label: '建议开启', tone: 'warn' };
  }
  if (item.id === 'notifications' && testedNotification && item.status === 'unknown') {
    return { label: '已测试', tone: 'ok' };
  }
  if (item.level === 'optional') {
    return { label: '按需开启', tone: 'muted' };
  }
  return { label: '待确认', tone: 'muted' };
}

export function SystemPermissionsCard({
  compact = false,
  onStatusLoaded,
  onNotify,
}: SystemPermissionsCardProps) {
  const [snapshot, setSnapshot] = useState<SystemSetupSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [openingId, setOpeningId] = useState<string | null>(null);
  const [testingNotify, setTestingNotify] = useState(false);
  const [testedNotify, setTestedNotify] = useState(false);
  const [openedRestartPermission, setOpenedRestartPermission] = useState(false);
  const [relaunching, setRelaunching] = useState(false);

  const probe = useCallback(async (): Promise<SystemSetupSnapshot | null> => {
    setLoading(true);
    try {
      const next = await ipc.systemSetupProbe();
      setSnapshot(next);
      onStatusLoaded?.(next);
      return next;
    } catch {
      // Keep previous snapshot on transient errors
      return null;
    } finally {
      setLoading(false);
    }
  }, [onStatusLoaded]);

  useEffect(() => {
    void probe();
  }, [probe]);

  // Automatically refresh permission status whenever user switches back from System Settings
  useEffect(() => {
    const onFocus = () => {
      void probe();
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [probe]);

  const handleOpenSettings = async (item: SystemPermissionItem) => {
    setOpeningId(item.id);
    try {
      const ok = await ipc.systemOpenPermissionSettings(item.id);
      const refreshed = await probe();
      if (item.id === 'notifications') {
        const refreshedNotify = refreshed?.permissions.find((p) => p.id === 'notifications');
        if (refreshedNotify?.status === 'granted') {
          onNotify?.('已获得系统通知授权，Keel 已注册到「系统设置 → 通知」', 'emerald');
        } else if (refreshedNotify?.status === 'denied') {
          onNotify?.(
            '系统通知权限已拒绝，点击「前往设置」可在「系统设置 → 通知 → Keel」中重新开启',
            'amber',
          );
        } else if (ok) {
          onNotify?.('已打开系统通知设置，开启 Keel 通知后切回将自动刷新状态', 'emerald');
        } else {
          onNotify?.('当前系统不支持自动跳转，请在系统设置中手动授权', 'amber');
        }
      } else if (ok) {
        if (item.requiresRestart) {
          setOpenedRestartPermission(true);
        }
        onNotify?.(
          item.requiresRestart
            ? `已打开系统设置，勾选 Keel 后点击「重启生效」即可`
            : `已打开系统设置，授权后切回 Keel 会自动刷新`,
          'emerald',
        );
      } else {
        onNotify?.('当前系统不支持自动跳转，请在系统设置中手动授权', 'amber');
      }
    } catch (err) {
      onNotify?.(`打开系统设置失败：${String(err)}`, 'amber');
    } finally {
      setOpeningId(null);
    }
  };

  const handleTestNotification = async () => {
    if (testingNotify) return;
    setTestingNotify(true);
    try {
      const res = await ipc.desktopSendNotification(
        'Keel 通知测试',
        '任务完成或需要你确认时，会像这样提醒你。',
        null,
        false,
      );
      const refreshed = await probe();
      const refreshedNotify = refreshed?.permissions.find((p) => p.id === 'notifications');
      if (res.sent) {
        setTestedNotify(true);
        onNotify?.(
          refreshedNotify?.status === 'granted'
            ? '已发送系统通知，通知权限已授权'
            : '已发送测试通知，如未弹出请检查系统通知权限',
          'emerald',
        );
      } else {
        onNotify?.(res.detail || '当前环境未能发送系统通知，请检查系统通知设置', 'amber');
      }
    } catch (err) {
      onNotify?.(`测试通知失败：${String(err)}`, 'amber');
    } finally {
      setTestingNotify(false);
    }
  };

  const handleRelaunch = async () => {
    if (relaunching) return;
    setRelaunching(true);
    try {
      await ipc.systemRelaunchApp();
    } catch (err) {
      setRelaunching(false);
      onNotify?.(`重启失败，请手动退出并重新打开 Keel：${String(err)}`, 'amber');
    }
  };

  const proxyDisplay =
    snapshot?.proxy.httpsProxy || snapshot?.proxy.httpProxy || snapshot?.proxy.socksProxy || null;

  return (
    <div className={`spc-root ${compact ? 'compact' : ''}`}>
      {/* Network proxy summary strip */}
      <div className="spc-proxy-bar">
        <div className="spc-proxy-left">
          <span className={`spc-icon-box ${snapshot?.proxy.enabled ? 'ok' : ''}`}>
            <Globe size={14} strokeWidth={1.6} trigger="none" />
          </span>
          <div className="spc-proxy-copy">
            <div className="spc-row-title-line">
              <span className="spc-row-title">网络代理</span>
              {snapshot?.proxy.enabled ? (
                <span className="obw-count-pill ok">已自动接管</span>
              ) : (
                <span className="obw-count-pill muted">直连</span>
              )}
            </div>
            <span className="spc-row-desc">
              {snapshot?.proxy.enabled && proxyDisplay
                ? `已识别本机代理 ${proxyDisplay}，所有 AI 工具将自动沿用该代理联网。`
                : '当前使用直连网络；如开启系统代理软件，Keel 会自动识别并注入给 AI 工具。'}
            </span>
          </div>
        </div>
        <button
          type="button"
          className="obw-ghost-btn"
          disabled={loading}
          onClick={() => void probe()}
          title="重新检测系统权限与代理"
        >
          <RotateCw
            size={12.5}
            strokeWidth={1.7}
            className={loading ? 'vsl-spin' : undefined}
            trigger="none"
          />
          <span>{loading ? '检测中' : '重新检测'}</span>
        </button>
      </div>

      {/* OS Permissions list */}
      <div className="spc-list" role="list" aria-label="系统权限列表">
        {(snapshot?.permissions ?? []).map((item) => {
          const pill = getStatusPill(item, testedNotify);
          const isGranted = item.status === 'granted';
          return (
            <div
              key={item.id}
              role="listitem"
              className={`spc-row ${isGranted ? 'granted' : ''}`}
            >
              <span className={`spc-icon-box ${isGranted ? 'ok' : ''}`}>
                {isGranted ? (
                  <CircleCheck size={15} strokeWidth={1.7} trigger="none" />
                ) : (
                  renderPermissionIcon(item.id)
                )}
              </span>

              <div className="spc-row-copy">
                <div className="spc-row-title-line">
                  <span className="spc-row-title">{item.title}</span>
                  <span className={`obw-count-pill ${pill.tone}`}>{pill.label}</span>
                  {item.requiresRestart && !isGranted && (
                    <span className="spc-restart-hint">授权后需重启</span>
                  )}
                </div>
                <span className="spc-row-desc">{item.description}</span>
                {item.detail && <span className="spc-restart-hint">{item.detail}</span>}
              </div>

              <div className="spc-row-actions">
                {item.canTestAction && (
                  <button
                    type="button"
                    className="obw-secondary-btn sm"
                    disabled={testingNotify}
                    onClick={() => void handleTestNotification()}
                  >
                    <span>{testingNotify ? '发送中…' : '测试通知'}</span>
                  </button>
                )}
                {item.canOpenSettings && !isGranted && (
                  <button
                    type="button"
                    className={
                      item.level === 'recommended' ? 'obw-primary-btn sm' : 'obw-secondary-btn sm'
                    }
                    disabled={openingId === item.id}
                    onClick={() => void handleOpenSettings(item)}
                  >
                    {item.id === 'notifications' && item.status === 'not_determined' ? (
                      <span>{openingId === item.id ? '授权中…' : '请求授权'}</span>
                    ) : (
                      <>
                        <span>{openingId === item.id ? '打开中…' : '前往设置'}</span>
                        <ExternalLink size={11.5} strokeWidth={1.7} trigger="none" />
                      </>
                    )}
                  </button>
                )}
              </div>
            </div>
          );
        })}
      </div>

      {/* Restart helper banner if user just opened Full Disk Access or Screen Recording */}
      {openedRestartPermission && (
        <div className="spc-relaunch-banner">
          <span>在系统设置中勾选 Keel 后，重启应用即可让新权限立即生效。</span>
          <button
            type="button"
            className="obw-primary-btn sm"
            disabled={relaunching}
            onClick={() => void handleRelaunch()}
          >
            <span>{relaunching ? '正在重启…' : '立即重启生效'}</span>
          </button>
        </div>
      )}
    </div>
  );
}

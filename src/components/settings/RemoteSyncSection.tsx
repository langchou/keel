import React, { useCallback, useEffect, useState } from 'react';
import {
  Check,
  Copy,
  KeyRound,
  Laptop,
  Link,
  LoaderCircle,
  Power,
  QrCode,
  Radio,
  RotateCw,
  Server,
  Shield,
  Smartphone,
  Trash,
  Unplug,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../../lib/ime';
import { ipc } from '../../lib/ipc';
import type {
  DeviceScope,
  P2pStatusInfo,
  PairedDevice,
  PairingTicketInfo,
  RemoteHostStatus,
} from '../../types/ipc';
import { QrCodeSvg } from '../QrCodeSvg';

const SCOPE_LABELS: Record<DeviceScope, string> = {
  read: '只读',
  chat: '对话',
  approve: '审批',
  write: '编辑',
  terminal: '终端',
  admin: '管理',
  'desktop:view': '看屏',
  'desktop:control': '远控',
};

function shortEndpoint(id: string): string {
  if (id.length <= 16) return id;
  return `${id.slice(0, 8)}…${id.slice(-6)}`;
}

export interface RemoteSyncSectionProps {
  activeHostId: string | null;
  remoteHosts: RemoteHostStatus[];
  switchingHost: boolean;
  onSwitchHost: (hostId: string | null) => Promise<void>;
  onRefreshRemoteHosts: () => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function RemoteSyncSection({
  activeHostId,
  remoteHosts,
  switchingHost,
  onSwitchHost,
  onRefreshRemoteHosts,
  onNotify,
}: RemoteSyncSectionProps) {
  const [p2pStatus, setP2pStatus] = useState<P2pStatusInfo | null>(null);
  const [pairedDevices, setPairedDevices] = useState<PairedDevice[]>([]);
  const [loadingP2p, setLoadingP2p] = useState(false);
  const [togglingShare, setTogglingShare] = useState(false);

  const [hostNameDraft, setHostNameDraft] = useState('');
  const [relayUrlDraft, setRelayUrlDraft] = useState('');
  const [ticket, setTicket] = useState<PairingTicketInfo | null>(null);
  const [creatingTicket, setCreatingTicket] = useState(false);

  const [pairUriDraft, setPairUriDraft] = useState('');
  const [deviceNameDraft, setDeviceNameDraft] = useState('');
  const [pairingBusy, setPairingBusy] = useState(false);
  const [connectingId, setConnectingId] = useState<string | null>(null);

  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [confirmRevokeId, setConfirmRevokeId] = useState<string | null>(null);
  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);
  const pairIme = useImeGuard();

  const refreshLocalP2p = useCallback(async () => {
    setLoadingP2p(true);
    try {
      const [status, devices] = await Promise.all([
        ipc.p2pStatus(),
        ipc.p2pListPairedDevices(),
      ]);
      setP2pStatus(status);
      setPairedDevices(devices);
      setHostNameDraft((cur) => cur || status.hostName || '');
    } catch {
      // ignore in browser preview
    } finally {
      setLoadingP2p(false);
    }
  }, []);

  useEffect(() => {
    void refreshLocalP2p();
    void onRefreshRemoteHosts();
  }, [refreshLocalP2p, onRefreshRemoteHosts]);

  const copyText = (key: string, text: string, label: string) => {
    navigator.clipboard?.writeText(text).catch(() => {});
    setCopiedKey(key);
    onNotify?.(`已复制${label}`, 'emerald');
    window.setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1400);
  };

  const handleToggleSharing = async () => {
    setTogglingShare(true);
    try {
      if (p2pStatus?.running) {
        const next = await ipc.p2pStopSharing();
        setP2pStatus(next);
        setTicket(null);
        onNotify?.('已停止本机多端共享服务', 'emerald');
      } else {
        const next = await ipc.p2pStartSharing(
          hostNameDraft.trim() || null,
          relayUrlDraft.trim() || null,
        );
        setP2pStatus(next);
        onNotify?.('本机 iroh P2P 共享服务已启动', 'emerald');
      }
    } catch (err) {
      onNotify?.(`切换共享服务失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setTogglingShare(false);
    }
  };

  const handleGenerateTicket = async () => {
    setCreatingTicket(true);
    try {
      const info = await ipc.p2pCreatePairingTicket(600);
      setTicket(info);
      onNotify?.('已生成 10 分钟一次性配对票据', 'emerald');
    } catch (err) {
      onNotify?.(`生成配对票据失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setCreatingTicket(false);
    }
  };

  const handleRevokeDevice = async (dev: PairedDevice) => {
    try {
      await ipc.p2pRevokeDevice(dev.endpointId);
      setConfirmRevokeId(null);
      await refreshLocalP2p();
      onNotify?.(`已吊销设备「${dev.deviceName}」并断开其连接`, 'amber');
    } catch (err) {
      onNotify?.(`吊销失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  };

  const handlePairRemote = async (e: React.FormEvent) => {
    e.preventDefault();
    if (pairIme.isComposingOrRecent()) return;
    const uri = pairUriDraft.trim();
    if (!uri) return;
    setPairingBusy(true);
    try {
      const paired = await ipc.remotePairHost(uri, deviceNameDraft.trim() || null);
      setPairUriDraft('');
      await onRefreshRemoteHosts();
      onNotify?.(`已配对并连接到「${paired.hostName}」`, 'emerald');
    } catch (err) {
      onNotify?.(`配对失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setPairingBusy(false);
    }
  };

  const handleConnectRemote = async (host: RemoteHostStatus) => {
    setConnectingId(host.endpointId);
    try {
      await ipc.remoteConnectHost(host.endpointId);
      await onRefreshRemoteHosts();
      onNotify?.(`已连接到「${host.hostName}」`, 'emerald');
    } catch (err) {
      onNotify?.(`连接失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
      await onRefreshRemoteHosts();
    } finally {
      setConnectingId(null);
    }
  };

  const handleDisconnectRemote = async (host: RemoteHostStatus) => {
    try {
      if (activeHostId === host.endpointId) {
        await onSwitchHost(null);
      }
      await ipc.remoteDisconnectHost(host.endpointId);
      await onRefreshRemoteHosts();
      onNotify?.(`已断开「${host.hostName}」`, 'emerald');
    } catch (err) {
      onNotify?.(`断开失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  };

  const handleRemoveRemote = async (host: RemoteHostStatus) => {
    try {
      if (activeHostId === host.endpointId) {
        await onSwitchHost(null);
      }
      await ipc.remoteRemoveHost(host.endpointId);
      setConfirmRemoveId(null);
      await onRefreshRemoteHosts();
      onNotify?.(`已移除常驻主机「${host.hostName}」`, 'emerald');
    } catch (err) {
      onNotify?.(`移除失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  };

  const activeDevices = pairedDevices.filter((d) => !d.revokedAt);

  return (
    <div className="settings-pane-stack">
      {/* 1. Remote Permanent Hosts (Client Control Room) */}
      <div className="setting-group">
        <div className="setting-group-head">
          <div className="setting-group-title">已配对的常驻主机（多主机控制室）</div>
          <button
            type="button"
            className="btn ghost xs"
            onClick={() => void onRefreshRemoteHosts()}
          >
            <RotateCw size={12} strokeWidth={1.6} trigger="none" />
            <span>刷新状态</span>
          </button>
        </div>

        <div className="studio-card">
          <form className="remote-pair-form" onSubmit={(e) => void handlePairRemote(e)}>
            <div className="remote-pair-inputs">
              <input
                type="text"
                className="field-input mono"
                value={pairUriDraft}
                {...pairIme.compositionProps}
                onKeyDown={pairIme.handleImeKeyDown}
                onChange={(e) => setPairUriDraft(e.target.value)}
                placeholder="粘贴常驻机配对票据：keel://pair?v=1&t=..."
                aria-label="常驻机配对票据"
              />
              <input
                type="text"
                className="field-input remote-device-name-in"
                value={deviceNameDraft}
                {...pairIme.compositionProps}
                onKeyDown={pairIme.handleImeKeyDown}
                onChange={(e) => setDeviceNameDraft(e.target.value)}
                placeholder="本设备备注名（可选）"
                aria-label="本设备备注名"
              />
              <button
                type="submit"
                className="btn primary sm"
                disabled={pairingBusy || !pairUriDraft.trim()}
              >
                {pairingBusy ? (
                  <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                ) : (
                  <Link size={13} strokeWidth={1.6} trigger="none" />
                )}
                <span>{pairingBusy ? '配对中…' : '配对连接'}</span>
              </button>
            </div>
            <div className="setting-row-hint">
              在 Mac Mini 或 Linux VPS 上运行 <code className="mono">keel-server --print-pair</code> 即可获取一次性加密票据（纯 Rust iroh QUIC 打洞，无需外部 VPN）。
            </div>
          </form>

          <div className="setting-divider" />

          {/* Always show Local Host row first */}
          <div className="remote-host-list">
            <div className={`remote-host-row ${activeHostId === null ? 'active' : ''}`}>
              <div className="remote-host-main">
                <span className="remote-host-dot ok" aria-hidden="true" />
                <Laptop size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                <div className="remote-host-copy">
                  <div className="remote-host-name-row">
                    <span className="remote-host-name">本机</span>
                    <span className="tag mono">Local</span>
                    {activeHostId === null && <span className="tag ok">当前控制中</span>}
                  </div>
                  <div className="remote-host-meta mono">直连本机 Tauri 内核</div>
                </div>
              </div>
              <div className="remote-host-actions">
                {activeHostId !== null && (
                  <button
                    type="button"
                    className="btn secondary sm"
                    disabled={switchingHost}
                    onClick={() => void onSwitchHost(null)}
                  >
                    切回本机
                  </button>
                )}
              </div>
            </div>

            {remoteHosts.length === 0 ? (
              <div className="remote-empty-hint">
                尚未配对常驻主机。粘贴上方配对票据后，即可从侧栏一键切换控制多台 7×24 主机。
              </div>
            ) : (
              remoteHosts.map((host) => {
                const isActive = activeHostId === host.endpointId;
                const isConnected = host.state === 'connected';
                const isBusy = connectingId === host.endpointId || host.state === 'connecting';
                return (
                  <div
                    key={host.endpointId}
                    className={`remote-host-row ${isActive ? 'active' : ''}`}
                  >
                    <div className="remote-host-main">
                      <span
                        className={`remote-host-dot ${
                          isConnected ? 'ok' : isBusy ? 'warn' : 'offline'
                        }`}
                        aria-hidden="true"
                      />
                      <Server size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                      <div className="remote-host-copy">
                        <div className="remote-host-name-row">
                          <span className="remote-host-name">{host.hostName}</span>
                          <span className={`tag ${isConnected ? 'ok' : isBusy ? 'warn' : ''}`}>
                            {isConnected ? '已连接' : isBusy ? '连接中…' : '离线'}
                          </span>
                          {isActive && <span className="tag ok">当前控制中</span>}
                        </div>
                        <div className="remote-host-meta mono">
                          {shortEndpoint(host.endpointId)} · seq #{host.lastSeq}
                          {host.error ? ` · ${host.error}` : ''}
                        </div>
                      </div>
                    </div>

                    <div className="remote-host-actions">
                      {!isActive && (
                        <button
                          type="button"
                          className="btn primary sm"
                          disabled={switchingHost || isBusy}
                          onClick={() => void onSwitchHost(host.endpointId)}
                        >
                          切换到此主机
                        </button>
                      )}
                      {isConnected ? (
                        <button
                          type="button"
                          className="btn ghost sm"
                          onClick={() => void handleDisconnectRemote(host)}
                        >
                          <Unplug size={13} strokeWidth={1.6} trigger="none" />
                          <span>断开</span>
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn secondary sm"
                          disabled={isBusy}
                          onClick={() => void handleConnectRemote(host)}
                        >
                          <RotateCw
                            size={13}
                            strokeWidth={1.6}
                            className={isBusy ? 'run-icon' : ''}
                            trigger="none"
                          />
                          <span>重连</span>
                        </button>
                      )}
                      {confirmRemoveId === host.endpointId ? (
                        <button
                          type="button"
                          className="btn danger-solid xs"
                          onClick={() => void handleRemoveRemote(host)}
                        >
                          确认移除
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="icon-btn sm danger"
                          title="移除该主机"
                          aria-label={`移除 ${host.hostName}`}
                          onClick={() => {
                            setConfirmRemoveId(host.endpointId);
                            window.setTimeout(() => {
                              setConfirmRemoveId((cur) => (cur === host.endpointId ? null : cur));
                            }, 3500);
                          }}
                        >
                          <Trash size={13} strokeWidth={1.6} trigger="none" />
                        </button>
                      )}
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </div>
      </div>

      {/* 2. Share This Computer (iroh P2P Host Mode) */}
      <div className="setting-group">
        <div className="setting-group-head">
          <div className="setting-group-title">共享本机（作为可被接入的宿主机）</div>
          <span className={`tag ${p2pStatus?.running ? 'ok' : ''}`}>
            <Radio size={11} strokeWidth={1.6} trigger="none" />
            <span>{p2pStatus?.running ? '共享运行中' : '未开启'}</span>
          </span>
        </div>

        <div className="studio-card">
          <div className="setting-row">
            <div className="setting-row-copy">
              <span className="setting-row-label">启用本机 iroh P2P 共享</span>
              <span className="setting-row-hint">
                开启后，其他已配对的 Keel 桌面端或原生手机 App 可端到端加密直连本机对话、审批与文件。
              </span>
            </div>
            <button
              type="button"
              className={`btn sm ${p2pStatus?.running ? 'secondary' : 'primary'}`}
              disabled={togglingShare || loadingP2p}
              onClick={() => void handleToggleSharing()}
            >
              {togglingShare ? (
                <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
              ) : (
                <Power size={13} strokeWidth={1.6} trigger="none" />
              )}
              <span>{p2pStatus?.running ? '停止共享' : '开启共享'}</span>
            </button>
          </div>

          {!p2pStatus?.running && (
            <>
              <div className="setting-divider" />
              <div className="remote-host-config-grid">
                <label className="remote-field">
                  <span>本机显示名称</span>
                  <input
                    type="text"
                    className="field-input"
                    value={hostNameDraft}
                    onChange={(e) => setHostNameDraft(e.target.value)}
                    placeholder="例如 Mac-Mini-Home"
                  />
                </label>
                <label className="remote-field">
                  <span>自托管 Relay URL（留空使用默认 iroh 中继）</span>
                  <input
                    type="text"
                    className="field-input mono"
                    value={relayUrlDraft}
                    onChange={(e) => setRelayUrlDraft(e.target.value)}
                    placeholder="https://relay.example.com（可选）"
                  />
                </label>
              </div>
            </>
          )}

          {p2pStatus?.running && (
            <>
              <div className="setting-divider" />
              <div className="remote-node-meta">
                <div className="remote-node-kv">
                  <span className="remote-node-label">节点 Endpoint ID</span>
                  <div className="remote-node-val-row">
                    <code className="mono">{p2pStatus.endpointId}</code>
                    {p2pStatus.endpointId && (
                      <button
                        type="button"
                        className="icon-btn xs"
                        title="复制 Endpoint ID"
                        onClick={() => copyText('eid', p2pStatus.endpointId!, 'Endpoint ID')}
                      >
                        {copiedKey === 'eid' ? (
                          <Check size={12} strokeWidth={1.7} color="var(--ok-ink)" trigger="none" />
                        ) : (
                          <Copy size={12} strokeWidth={1.6} trigger="none" />
                        )}
                      </button>
                    )}
                  </div>
                </div>
                <div className="remote-node-stats mono">
                  活跃连接：{p2pStatus.activeConnections} · 已信任设备：{activeDevices.length} · 事件游标：seq #{p2pStatus.latestSeq}
                  {p2pStatus.relayUrl ? ` · Relay: ${p2pStatus.relayUrl}` : ''}
                </div>
              </div>

              <div className="setting-divider" />

              <div className="setting-row">
                <div className="setting-row-copy">
                  <span className="setting-row-label">生成一次性配对票据</span>
                  <span className="setting-row-hint">
                    10 分钟有效、单次消费即失效；在另一台设备的「多端共联」中粘贴即可完成双向公钥绑定。
                  </span>
                </div>
                <button
                  type="button"
                  className="btn secondary sm"
                  disabled={creatingTicket}
                  onClick={() => void handleGenerateTicket()}
                >
                  <KeyRound size={13} strokeWidth={1.6} trigger="none" />
                  <span>{creatingTicket ? '生成中…' : ticket ? '重新生成' : '生成配对票据'}</span>
                </button>
              </div>

              {ticket && (
                <div className="remote-ticket-box">
                  <div className="remote-ticket-head">
                    <span className="tag ok">一次性有效</span>
                    <span className="remote-ticket-exp mono">
                      过期时间：{new Date(ticket.expiresAt).toLocaleTimeString()}
                    </span>
                    <button
                      type="button"
                      className="btn primary xs"
                      onClick={() => copyText('ticket', ticket.uri, '配对票据')}
                    >
                      {copiedKey === 'ticket' ? (
                        <Check size={12} strokeWidth={1.7} trigger="none" />
                      ) : (
                        <Copy size={12} strokeWidth={1.6} trigger="none" />
                      )}
                      <span>{copiedKey === 'ticket' ? '已复制' : '复制票据'}</span>
                    </button>
                  </div>
                  <div className="remote-ticket-body">
                    <div className="remote-ticket-qr-frame" title="使用 iPhone Keel 扫码完成配对">
                      <QrCodeSvg
                        value={ticket.uri}
                        size={148}
                        ecc="M"
                        quietZone={4}
                        label="Keel 一次性配对二维码"
                        className="remote-ticket-qr-svg"
                      />
                    </div>
                    <div className="remote-ticket-details">
                      <div className="remote-ticket-scan-hint">
                        <QrCode size={13} strokeWidth={1.6} trigger="none" />
                        <span>使用 iPhone Keel 扫码直连，或复制下方一次性票据粘贴配对</span>
                      </div>
                      <code className="remote-ticket-uri mono">{ticket.uri}</code>
                      <div className="remote-ticket-meta mono">
                        主机：{ticket.hostName} · 权限：{ticket.defaultScopes.map((s) => SCOPE_LABELS[s] ?? s).join(' / ')}
                      </div>
                    </div>
                  </div>
                </div>
              )}
            </>
          )}
        </div>
      </div>

      {/* 3. Paired Devices Trust List */}
      <div className="setting-group">
        <div className="setting-group-head">
          <div className="setting-group-title">已信任接入本机的设备（{activeDevices.length}）</div>
        </div>

        <div className="studio-card">
          {pairedDevices.length === 0 ? (
            <div className="remote-empty-hint">
              暂无已配对设备。通过一次性票据配对后，设备公钥会记录在这里，随时可一键吊销。
            </div>
          ) : (
            <div className="remote-host-list">
              {pairedDevices.map((dev) => {
                const isRevoked = Boolean(dev.revokedAt);
                return (
                  <div key={dev.endpointId} className={`remote-host-row ${isRevoked ? 'revoked' : ''}`}>
                    <div className="remote-host-main">
                      {dev.platform === 'ios' || dev.platform === 'android' ? (
                        <Smartphone size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                      ) : (
                        <Shield size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                      )}
                      <div className="remote-host-copy">
                        <div className="remote-host-name-row">
                          <span className="remote-host-name">{dev.deviceName}</span>
                          <span className="tag mono">{dev.platform}</span>
                          {isRevoked && <span className="tag warn">已吊销</span>}
                        </div>
                        <div className="remote-host-meta mono">
                          {shortEndpoint(dev.endpointId)} · 权限：
                          {dev.scopes.map((s) => SCOPE_LABELS[s] ?? s).join(' / ')}
                        </div>
                      </div>
                    </div>

                    {!isRevoked && (
                      <div className="remote-host-actions">
                        {confirmRevokeId === dev.endpointId ? (
                          <button
                            type="button"
                            className="btn danger-solid xs"
                            onClick={() => void handleRevokeDevice(dev)}
                          >
                            确认吊销
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="btn ghost sm danger"
                            onClick={() => {
                              setConfirmRevokeId(dev.endpointId);
                              window.setTimeout(() => {
                                setConfirmRevokeId((cur) => (cur === dev.endpointId ? null : cur));
                              }, 3500);
                            }}
                          >
                            吊销权限
                          </button>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  Check,
  Copy,
  Globe,
  Info,
  Laptop,
  RotateCw,
  Server,
  Smartphone,
  Waypoints,
} from 'kubai-icons-react/line';
import { ipc, subscribeEvent } from '../../lib/ipc';
import { formatMeshNodePathTelemetry } from '../../lib/meshDisplay';
import type { MeshPrivacyMode, MeshStatusSnapshot } from '../../types/ipc';
import { matchesSearchQuery, useExtSettings } from './extSettings';
import { SettingsDisclosure } from './SettingsDisclosure';

export interface MeshSettingsSectionProps {
  searchQuery?: string;
  meshStatus?: MeshStatusSnapshot | null;
  onRefreshMeshStatus?: () => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const PRIVACY_TIERS: ReadonlyArray<{
  id: MeshPrivacyMode;
  label: string;
  desc: string;
}> = [
  {
    id: 'auto',
    label: '自动直连 / 中继',
    desc: '优先局域网与公网 QUIC 打洞直连，对称 NAT 受限时自动回退加密中继。',
  },
  {
    id: 'direct_or_private_relay',
    label: '仅直连与自建中继',
    desc: '严禁经过任何公共中继服务器；仅允许 P2P 直连或下方配置的自托管 iroh-relay。',
  },
  {
    id: 'lan_only',
    label: '仅局域网',
    desc: '完全关闭广域网穿透与中继，仅在当前内网网段发现并互联你的设备。',
  },
];

export function MeshSettingsSection({
  searchQuery = '',
  meshStatus: externalMeshStatus,
  onRefreshMeshStatus,
  onNotify,
}: MeshSettingsSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [localMesh, setLocalMesh] = useState<MeshStatusSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [savingPolicy, setSavingPolicy] = useState(false);
  const [relayDraft, setRelayDraft] = useState(() => ext.privateRelayUrl);
  const [copiedId, setCopiedId] = useState(false);

  const hasExternalMesh = externalMeshStatus !== undefined;
  const mesh = hasExternalMesh ? externalMeshStatus : localMesh;

  const relayDirtyRef = useRef(false);
  const privateRelayUrlRef = useRef(ext.privateRelayUrl);
  privateRelayUrlRef.current = ext.privateRelayUrl;
  const loadSeqRef = useRef(0);
  const loadInFlightRef = useRef(false);
  const loadQueuedRef = useRef(false);

  const seedRelayDraftFromStatus = useCallback((snap: MeshStatusSnapshot | null) => {
    if (!snap?.relayUrl || privateRelayUrlRef.current || relayDirtyRef.current) return;
    setRelayDraft((prev) => (prev.trim() ? prev : snap.relayUrl!));
  }, []);

  useEffect(() => {
    if (hasExternalMesh) {
      seedRelayDraftFromStatus(externalMeshStatus ?? null);
    }
  }, [hasExternalMesh, externalMeshStatus, seedRelayDraftFromStatus]);

  const loadMesh = useCallback(
    async (quiet = false) => {
      if (hasExternalMesh) {
        if (!onRefreshMeshStatus) return;
        if (!quiet) setLoading(true);
        try {
          await onRefreshMeshStatus();
        } finally {
          if (!quiet) setLoading(false);
        }
        return;
      }
      if (loadInFlightRef.current) {
        loadQueuedRef.current = true;
        return;
      }
      loadInFlightRef.current = true;
      if (!quiet) setLoading(true);
      try {
        do {
          loadQueuedRef.current = false;
          const seq = ++loadSeqRef.current;
          const snap = await ipc.meshGetStatus();
          if (seq === loadSeqRef.current) {
            setLocalMesh(snap);
            seedRelayDraftFromStatus(snap);
          }
        } while (loadQueuedRef.current);
      } catch {
        // ignore in restricted env
      } finally {
        loadInFlightRef.current = false;
        if (!quiet) setLoading(false);
      }
    },
    [hasExternalMesh, onRefreshMeshStatus, seedRelayDraftFromStatus],
  );

  useEffect(() => {
    if (hasExternalMesh) return;
    void loadMesh();
  }, [hasExternalMesh, loadMesh]);

  useEffect(() => {
    if (hasExternalMesh) return;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void subscribeEvent('mesh:status_updated', () => {
      if (!disposed) {
        void loadMesh(true);
      }
    })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [hasExternalMesh, loadMesh]);

  const currentPrivacy: MeshPrivacyMode =
    (mesh?.inboundPolicy?.privacyMode as MeshPrivacyMode) ||
    (mesh?.privacyMode as MeshPrivacyMode) ||
    'auto';

  const handleSetPrivacyMode = async (mode: MeshPrivacyMode) => {
    if (!mesh) return;
    setSavingPolicy(true);
    try {
      const saved = await ipc.meshUpdateInboundPolicy({
        ...mesh.inboundPolicy,
        privacyMode: mode,
      });
      if (hasExternalMesh) {
        void onRefreshMeshStatus?.();
      } else {
        setLocalMesh((prev) =>
          prev ? { ...prev, privacyMode: saved.privacyMode, inboundPolicy: saved } : prev,
        );
      }
      const label = PRIVACY_TIERS.find((t) => t.id === mode)?.label ?? mode;
      onNotify?.(`网格传输隐私已切换为「${label}」`, 'emerald');
    } catch (err) {
      onNotify?.(`更新隐私模式失败：${String(err)}`, 'amber');
    } finally {
      setSavingPolicy(false);
    }
  };

  const handleSaveRelay = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = relayDraft.trim().replace(/\/+$/, '');
    // If the user explicitly cleared the relay input, keep `relayDirtyRef` true so subsequent
    // background `meshStatus` updates do not re-populate the cleared input with `snap.relayUrl`.
    relayDirtyRef.current = !trimmed;
    updateExt({ privateRelayUrl: trimmed });
    onNotify?.(
      trimmed ? '已保存自建 iroh-relay 中继地址' : '已清除自定义中继地址，将使用默认策略',
      'emerald',
    );
  };

  const copyMeshId = () => {
    if (!mesh?.meshId) return;
    navigator.clipboard?.writeText(mesh.meshId).catch(() => {});
    setCopiedId(true);
    onNotify?.('已复制 Mesh ID', 'emerald');
    window.setTimeout(() => setCopiedId(false), 1400);
  };

  const summaryMatch = matchesSearchQuery(searchQuery, 'mesh 网格 节点 node 拓扑 mesh_id online');
  const privacyMatch = matchesSearchQuery(
    searchQuery,
    '隐私 privacy 直连 中继 局域网 lan_only direct_or_private_relay auto',
  );
  const relayMatch = matchesSearchQuery(
    searchQuery,
    'relay iroh-relay sg-oracle clash fake-ip 198.18.0.0/15 tun 旁路',
  );

  const activeNodes = (mesh?.nodes ?? []).filter((n) => !n.isRevoked);

  return (
    <div className="ks-stack">
      {/* 1. Live Personal Mesh Summary */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">Keel Connect 网络状态</h3>
              <span className={`ks-count-pill ${mesh?.initialized ? 'ok' : ''}`}>
                {mesh?.initialized ? `${mesh.onlineCount}/${mesh.totalCount} 台在线` : '待连接'}
              </span>
            </div>
            <p className="ks-section-sub">
              端到端加密的设备互联网络，支持 SSH 隧道直连、P2P 直连与加密中继自动切换
            </p>
          </div>
          <button
            type="button"
            className="ks-action-link"
            disabled={loading}
            onClick={() => void loadMesh()}
          >
            <RotateCw size={13} strokeWidth={1.6} className={loading ? 'run-icon' : undefined} trigger="none" />
            <span>刷新拓扑</span>
          </button>
        </div>

        <div className={`ks-card ${summaryMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Waypoints size={16} strokeWidth={1.6} trigger="none" />
              </span>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">{mesh?.meshName || 'Personal Dev Mesh'}</span>
                  {mesh?.selfRole && <span className="ks-count-pill mono">{mesh.selfRole}</span>}
                </div>
                <span className="ks-engine-cmd" title={mesh?.meshId || '尚未初始化'}>
                  {mesh?.meshId ? `mesh_id: ${mesh.meshId}` : '可在左侧「设备网格」初始化并生成恢复短语'}
                </span>
              </div>
            </div>
            {mesh?.meshId && (
              <button type="button" className="btn ghost xs" onClick={copyMeshId}>
                {copiedId ? (
                  <Check size={12} strokeWidth={1.8} trigger="none" />
                ) : (
                  <Copy size={12} strokeWidth={1.6} trigger="none" />
                )}
                <span>{copiedId ? '已复制' : '复制 ID'}</span>
              </button>
            )}
          </div>

          <div className="ks-kv-grid">
            <div className="ks-kv-cell">
              <span className="ks-kv-label">在线节点</span>
              <span className="ks-kv-val mono">
                {mesh ? `${mesh.onlineCount} / ${mesh.totalCount} 台` : '—'}
              </span>
            </div>
            <div className="ks-kv-cell">
              <span className="ks-kv-label">当前中继</span>
              <span className="ks-kv-val mono" title={mesh?.relayUrl || ext.privateRelayUrl || '自动'}>
                {ext.privateRelayUrl || mesh?.relayUrl || '默认加密中继'}
              </span>
            </div>
            <div className="ks-kv-cell">
              <span className="ks-kv-label">本机磁盘余量</span>
              <span className="ks-kv-val mono">
                {mesh?.selfCapabilities ? `${mesh.selfCapabilities.freeDiskGb} GB 可用` : '—'}
              </span>
            </div>
          </div>

          {activeNodes.length > 0 && (
            <div className="ks-row column">
              <span className="ks-field-label">已入网设备快照（完整管理请前往主界面「设备网格」）</span>
              <div className="ks-chip-list">
                {activeNodes.slice(0, 6).map((node) => {
                  const pathInfo = formatMeshNodePathTelemetry(node);
                  const isOnlinePath = pathInfo.category !== 'offline';
                  return (
                    <span
                      className={`ks-chip mono ${isOnlinePath ? 'ok' : ''}`}
                      key={node.nodeId}
                      title={pathInfo.title}
                    >
                      {node.platform === 'mobile' ? (
                        <Smartphone size={11} strokeWidth={1.6} trigger="none" />
                      ) : node.role === 'super_node' ? (
                        <Server size={11} strokeWidth={1.6} trigger="none" />
                      ) : (
                        <Laptop size={11} strokeWidth={1.6} trigger="none" />
                      )}
                      <span>{node.displayName}</span>
                      <span>· {pathInfo.label}</span>
                    </span>
                  );
                })}
              </div>
            </div>
          )}
        </div>
      </section>

      {/* 2. 3-Tier Privacy Mode */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">3 级传输隐私模式</h3>
            <p className="ks-section-sub">控制 iroh QUIC 在局域网、公网打洞与中继之间的路由边界</p>
          </div>
        </div>

        <div className={`ks-card ${privacyMatch ? 'search-match' : ''}`}>
          <div className="ks-row column">
            <div className="ks-segmented" role="radiogroup" aria-label="传输隐私等级">
              {PRIVACY_TIERS.map((tier) => (
                <button
                  key={tier.id}
                  type="button"
                  role="radio"
                  aria-checked={currentPrivacy === tier.id}
                  disabled={savingPolicy || !mesh}
                  className={`ks-seg-btn ${currentPrivacy === tier.id ? 'active' : ''}`}
                  onClick={() => void handleSetPrivacyMode(tier.id)}
                >
                  {tier.label}
                </button>
              ))}
            </div>
            <span className="ks-row-desc">
              {PRIVACY_TIERS.find((t) => t.id === currentPrivacy)?.desc}
            </span>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">自动广播本机工具链能力清单</span>
              <span className="ks-row-desc">
                向同网格设备声明本机已安装的构建工具（如 xcodebuild / cargo / docker）与可用预算，供智能体自动匹配。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.autoAdvertiseCapabilities}
              aria-label="自动广播本机工具链能力清单"
              className={`ks-switch ${ext.autoAdvertiseCapabilities ? 'on' : ''}`}
              onClick={() => updateExt({ autoAdvertiseCapabilities: !ext.autoAdvertiseCapabilities })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>

      {/* 3. Private Relay & Clash Fake-IP Compatibility (collapsed disclosure) */}
      <SettingsDisclosure
        title="自建中继与代理网络兼容"
        subtitle="自定义 iroh-relay 节点与 Clash / Mihomo Fake-IP 旁路"
        badge={ext.privateRelayUrl ? <span className="ks-count-pill ok">自定义中继</span> : undefined}
        forceOpen={relayMatch}
        highlighted={relayMatch}
      >
        <div className="ks-card">
          <form className="ks-row column" onSubmit={handleSaveRelay}>
            <div className="ks-row-copy">
              <span className="ks-row-label">自建私有中继地址 (iroh-relay / SG-Oracle)</span>
              <span className="ks-row-desc">
                填写自托管轻量 <code className="mono">iroh-relay</code> HTTPS 地址。所有流量仍为端到端 TLS/QUIC 密文，中继无法解密任何字节。
              </span>
            </div>
            <div className="ks-inline-form">
              <input
                type="url"
                className="ks-input mono"
                value={relayDraft}
                onChange={(e) => {
                  relayDirtyRef.current = true;
                  setRelayDraft(e.target.value);
                }}
                placeholder="https://relay.sg-oracle.example:3340"
                aria-label="自建私有中继地址"
              />
              <button type="submit" className="btn primary sm">
                <Globe size={13} strokeWidth={1.6} trigger="none" />
                <span>保存中继</span>
              </button>
            </div>
          </form>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">Clash / Mihomo 198.18.0.0/15 Fake-IP 自动旁路</span>
              <span className="ks-row-desc">
                自动忽略代理 TUN 注入的 Fake-IP 网段候选地址，确保直连与自建中继稳定不掉线。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.clashFakeIpBypass}
              aria-label="Clash Fake-IP 自动旁路"
              className={`ks-switch ${ext.clashFakeIpBypass ? 'on' : ''}`}
              onClick={() => updateExt({ clashFakeIpBypass: !ext.clashFakeIpBypass })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row column">
            <div className="ks-callout">
              <Info size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
              <span>
                开启系统代理或 Clash TUN（<code className="mono">198.18.0.0/15</code>）时，建议在代理规则中将自建 <code className="mono">iroh-relay</code> 域名与局域网 CIDR 设为 <code className="mono">DIRECT</code>，以获得最低 UDP QUIC 延迟。
              </span>
            </div>
          </div>
        </div>
      </SettingsDisclosure>
    </div>
  );
}

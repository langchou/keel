import React, { useCallback, useEffect, useState } from 'react';
import {
  Lock,
  Monitor,
  Plus,
  ShieldAlert,
  ShieldCheck,
  ShieldLock,
  X,
} from 'kubai-icons-react/line';
import { ipc } from '../../lib/ipc';
import type { LocalInboundPolicy, MeshStatusSnapshot } from '../../types/ipc';
import { matchesSearchQuery, useExtSettings } from './extSettings';

export interface RemoteSecuritySectionProps {
  searchQuery?: string;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function RemoteSecuritySection({ searchQuery = '', onNotify }: RemoteSecuritySectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [mesh, setMesh] = useState<MeshStatusSnapshot | null>(null);
  const [saving, setSaving] = useState(false);
  const [portDraft, setPortDraft] = useState('');

  const loadMesh = useCallback(async () => {
    try {
      const snap = await ipc.meshGetStatus();
      setMesh(snap);
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    void loadMesh();
  }, [loadMesh]);

  const policy: LocalInboundPolicy = mesh?.inboundPolicy ?? {
    allowRemoteExec: false,
    allowTunnelPorts: [3000, 5173, 8080],
    allowDesktopView: false,
    allowDesktopControl: false,
    privacyMode: 'auto',
    ephemeralDiskBudgetGb: 8,
  };

  const patchInboundPolicy = async (
    patch: Partial<LocalInboundPolicy>,
    toastMsg: string,
    tone: 'emerald' | 'amber' = 'emerald',
  ) => {
    setSaving(true);
    try {
      const next: LocalInboundPolicy = {
        ...policy,
        ...patch,
      };
      if (!next.allowDesktopView) {
        next.allowDesktopControl = false;
      }
      const saved = await ipc.meshUpdateInboundPolicy(next);
      setMesh((prev) => (prev ? { ...prev, inboundPolicy: saved } : prev));
      onNotify?.(toastMsg, tone);
    } catch (err) {
      onNotify?.(`保存入站安全策略失败：${String(err)}`, 'amber');
    } finally {
      setSaving(false);
    }
  };

  const handleAddPort = async (e: React.FormEvent) => {
    e.preventDefault();
    const num = Number.parseInt(portDraft.trim(), 10);
    if (!Number.isInteger(num) || num < 1024 || num > 65535) {
      onNotify?.('请输入 1024–65535 范围内的本地开发端口', 'amber');
      return;
    }
    if (policy.allowTunnelPorts.includes(num)) {
      setPortDraft('');
      return;
    }
    const nextPorts = [...policy.allowTunnelPorts, num].sort((a, b) => a - b);
    setPortDraft('');
    await patchInboundPolicy({ allowTunnelPorts: nextPorts }, `已放行回环隧道端口 :${num}`);
  };

  const handleRemovePort = async (port: number) => {
    const nextPorts = policy.allowTunnelPorts.filter((p) => p !== port);
    await patchInboundPolicy({ allowTunnelPorts: nextPorts }, `已移除端口 :${port}`);
  };

  const inboundMatch = matchesSearchQuery(
    searchQuery,
    'allowRemoteExec DesktopView DesktopControl 远端 执行 看屏 键鼠 控制 端口 白名单 tunnel port',
  );
  const guardMatch = matchesSearchQuery(
    searchQuery,
    'loopback ssrf 127.0.0.1 ::1 RemoteControlledGuardMode Cmd+Shift+Esc 急停 物理接管',
  );
  const superNodeMatch = matchesSearchQuery(
    searchQuery,
    'supernode 协议 权限 上限 不变量 privilege ceiling mesh_admin desktop:control',
  );

  return (
    <div className="ks-stack">
      {/* 1. Local Inbound Execution & Remote Desktop Defaults */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">远程访问权限</h3>
            <p className="ks-section-sub">控制你的其他已配对设备接入本机时的权限，高敏能力默认关闭</p>
          </div>
        </div>

        <div className={`ks-card ${inboundMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">允许其他电脑调用本机环境编译</span>
              </div>
              <span className="ks-row-desc">
                允许其他已配对的电脑在本机临时目录中运行构建和测试（例如用 Windows 调 Mac 编译 iOS）。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={policy.allowRemoteExec}
              aria-label="允许其他电脑调用本机环境编译"
              disabled={saving}
              className={`ks-switch ${policy.allowRemoteExec ? 'on' : ''}`}
              onClick={() =>
                void patchInboundPolicy(
                  { allowRemoteExec: !policy.allowRemoteExec },
                  !policy.allowRemoteExec ? '已允许其他电脑调用本机编译' : '已关闭远程编译权限',
                  !policy.allowRemoteExec ? 'emerald' : 'amber',
                )
              }
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">允许远程查看本机屏幕</span>
              </div>
              <span className="ks-row-desc">
                开启后，其他已配对设备可在 Keel 内只读查看本机画面（不能操作键鼠）。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={policy.allowDesktopView}
              aria-label="允许远程查看本机屏幕"
              disabled={saving}
              className={`ks-switch ${policy.allowDesktopView ? 'on' : ''}`}
              onClick={() =>
                void patchInboundPolicy(
                  {
                    allowDesktopView: !policy.allowDesktopView,
                    allowDesktopControl: !policy.allowDesktopView ? policy.allowDesktopControl : false,
                  },
                  !policy.allowDesktopView ? '已允许远程查看屏幕' : '已关闭远程看屏与控制',
                )
              }
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">允许远程键鼠控制</span>
              </div>
              <span className="ks-row-desc">
                需先开启「允许远程查看本机屏幕」。受控时移动本机鼠标即可接管，Cmd+Shift+Esc 一键断开。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={policy.allowDesktopControl}
              aria-label="允许远端键鼠控制"
              disabled={saving || !policy.allowDesktopView}
              className={`ks-switch ${policy.allowDesktopControl ? 'on' : ''}`}
              onClick={() =>
                void patchInboundPolicy(
                  { allowDesktopControl: !policy.allowDesktopControl },
                  !policy.allowDesktopControl ? '已开启远端键鼠控制（受急停护栏保护）' : '已关闭远端键鼠控制',
                  !policy.allowDesktopControl ? 'amber' : 'emerald',
                )
              }
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          {/* Allowed Loopback Tunnel Ports */}
          <div className="ks-row column">
            <div className="ks-row-copy">
              <span className="ks-row-label">回环端口隧道白名单 (allowTunnelPorts)</span>
              <span className="ks-row-desc">
                仅白名单内的本机回环开发端口允许被同网格设备通过 <code className="mono">keel/tunnel/1</code> 转发访问。
              </span>
            </div>
            <div className="ks-chip-list">
              {policy.allowTunnelPorts.map((port) => (
                <span className="ks-chip mono" key={port}>
                  <span>127.0.0.1:{port}</span>
                  <button
                    type="button"
                    className="ks-chip-remove"
                    aria-label={`移除端口 ${port}`}
                    disabled={saving}
                    onClick={() => void handleRemovePort(port)}
                  >
                    <X size={11} strokeWidth={1.8} trigger="none" />
                  </button>
                </span>
              ))}
            </div>
            <form className="ks-inline-form" onSubmit={(e) => void handleAddPort(e)}>
              <input
                type="number"
                min={1024}
                max={65535}
                className="ks-input mono"
                value={portDraft}
                onChange={(e) => setPortDraft(e.target.value)}
                placeholder="输入端口号（1024–65535，例如 5173）"
                aria-label="新增白名单端口"
              />
              <button type="submit" className="btn secondary sm" disabled={saving || !portDraft.trim()}>
                <Plus size={13} strokeWidth={1.6} trigger="none" />
                <span>添加端口</span>
              </button>
            </form>
          </div>
        </div>
      </section>

      {/* 2. Loopback-Only SSRF Guard & RemoteControlledGuardMode */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">回环 SSRF 铁律与物理急停护栏</h3>
            <p className="ks-section-sub">防止端口隧道越权探测内网，并在远端控制期间始终把物理主权留在本机用户手中</p>
          </div>
        </div>

        <div className={`ks-card ${guardMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <ShieldLock size={15} strokeWidth={1.7} className="ks-shield-auto" trigger="none" />
              </span>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">Loopback-Only SSRF 强制护栏</span>
                  <span className="ks-count-pill ok mono">127.0.0.1 / ::1</span>
                </div>
                <span className="ks-row-desc">
                  隧道层硬拒绝所有非回环目标（含局域网 IP、云元数据 <code className="mono">169.254.169.254</code> 与 <code className="mono">0.0.0.0</code> 暴露）。
                </span>
              </div>
            </div>
            <span className="ks-count-pill ok">不可关闭</span>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <Monitor size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                <span className="ks-row-label">RemoteControlledGuardMode 受控护栏</span>
              </div>
              <span className="ks-row-desc">
                远控会话活跃时在标题栏显示醒目红色边框指示；移动本机物理鼠标立即抢占输入焦点，随时按{' '}
                <kbd className="ks-keycap">⌘</kbd> <kbd className="ks-keycap">⇧</kbd>{' '}
                <kbd className="ks-keycap">Esc</kbd>（<code className="mono">Cmd+Shift+Esc</code>）在 50ms 内硬切断远控通道。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.remoteControlledGuardMode}
              aria-label="开启 RemoteControlledGuardMode"
              className={`ks-switch ${ext.remoteControlledGuardMode ? 'on' : ''}`}
              onClick={() => updateExt({ remoteControlledGuardMode: !ext.remoteControlledGuardMode })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">记录全部入站远端执行与隧道审计日志</span>
              <span className="ks-row-desc">
                将调用节点、执行命令与隧道起止时间写入本地内核诊断缓冲区供追溯。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.auditRemoteExecLog}
              aria-label="记录远端执行审计日志"
              className={`ks-switch ${ext.auditRemoteExecLog ? 'on' : ''}`}
              onClick={() => updateExt({ auditRemoteExecLog: !ext.auditRemoteExecLog })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>

      {/* 3. SuperNode Protocol Privilege Ceiling Invariant */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">SuperNode 协议权限上限不变量</h3>
              <span className="ks-count-pill">协议层硬约束</span>
            </div>
            <p className="ks-section-sub">即使公网 VPS SuperNode 被攻破，也无法越权审批、签发新节点或接管你的桌面</p>
          </div>
        </div>

        <div className={`ks-card ${superNodeMatch ? 'search-match' : ''}`}>
          <div className="ks-row column">
            <div className="ks-callout">
              <Lock size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
              <div className="ks-row-copy">
                <span>
                  公网 Linux <code className="mono">SuperNode</code> 在协议握手层被永久钳制于受限能力集合，永不持有根密钥：
                </span>
                <div className="ks-chip-list">
                  <span className="ks-chip mono ok">
                    <ShieldCheck size={11} strokeWidth={1.7} trigger="none" />
                    <span>允许：read · interact · exec · tunnel · repo_sync</span>
                  </span>
                  <span className="ks-chip mono danger">
                    <ShieldAlert size={11} strokeWidth={1.7} trigger="none" />
                    <span>永拒：mesh_admin · approve · desktop:control</span>
                  </span>
                </div>
              </div>
            </div>
          </div>
        </div>
      </section>
    </div>
  );
}

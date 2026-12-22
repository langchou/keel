import React, { useEffect, useState } from 'react';
import {
  Check,
  CloudDownload,
  CloudUpload,
  ExternalLink,
  Globe,
  Laptop,
  LoaderCircle,
  Lock,
  LogIn,
  LogOut,
  RotateCw,
  Server,
  ShieldCheck,
  Smartphone,
  Sparkles,
  Trash,
  TriangleAlert,
  Unlink,
  User,
  Waypoints,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../../lib/ime';
import { ipc, openExternalUrl } from '../../lib/ipc';
import type { AccountServerProviders, AccountStateSnapshot } from '../../types/ipc';
import { VendorLogo } from '../VendorLogo';
import { matchesSearchQuery } from './extSettings';

export interface AccountSectionProps {
  account: AccountStateSnapshot | null;
  accountBusy?: boolean;
  searchQuery?: string;
  onAccountUpdated: (next: AccountStateSnapshot) => void;
  onOpenAccountModal: () => void;
  onStartGoogleLogin: () => Promise<void>;
  onCancelGoogleLogin: () => Promise<void>;
  onLogout: () => Promise<void>;
  onOpenMesh?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const SERVER_PRESETS = [
  { label: '本机服务 (127.0.0.1:8791)', url: 'http://127.0.0.1:8791' },
] as const;

function getInitial(name?: string | null, email?: string | null): string {
  const source = name?.trim() || email?.trim() || 'K';
  return source.charAt(0).toUpperCase();
}

function formatDateTime(raw?: string | null): string {
  if (!raw) return '—';
  const ts = Date.parse(raw);
  if (Number.isNaN(ts)) return raw;
  const d = new Date(ts);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function clientIcon(clientType?: string | null, os?: string | null) {
  const ct = (clientType ?? '').toLowerCase();
  const osL = (os ?? '').toLowerCase();
  if (ct === 'ios' || osL.includes('ios') || osL.includes('iphone')) {
    return <Smartphone size={15} strokeWidth={1.6} trigger="none" />;
  }
  if (ct === 'web') {
    return <Globe size={15} strokeWidth={1.6} trigger="none" />;
  }
  if (osL.includes('linux') || ct === 'server') {
    return <Server size={15} strokeWidth={1.6} trigger="none" />;
  }
  return <Laptop size={15} strokeWidth={1.6} trigger="none" />;
}

function clientLabel(clientType?: string | null, os?: string | null): string {
  const ct = (clientType ?? '').toLowerCase();
  const osL = (os ?? '').toLowerCase();
  if (ct === 'web') return 'Web 门户';
  if (ct === 'ios' || osL.includes('ios')) return 'iOS 客户端';
  if (osL.includes('mac')) return 'macOS 桌面端';
  if (osL.includes('win')) return 'Windows 桌面端';
  if (osL.includes('linux')) return 'Linux 节点';
  return clientType || '桌面端';
}

export function AccountSection({
  account,
  accountBusy = false,
  searchQuery = '',
  onAccountUpdated,
  onOpenAccountModal,
  onStartGoogleLogin,
  onCancelGoogleLogin,
  onLogout,
  onOpenMesh,
  onNotify,
}: AccountSectionProps) {
  const ime = useImeGuard();
  const user = account?.authenticated ? account.user ?? null : null;
  const googleProvider =
    account?.linkedProviders.find((p) => p.provider.toLowerCase() === 'google') ?? null;
  const canUnlinkGoogle = Boolean(
    user &&
      googleProvider &&
      (user.hasPassword || (account?.linkedProviders.length ?? 0) > 1),
  );

  // Profile editing
  const [nameDraft, setNameDraft] = useState(user?.displayName ?? '');
  const [savingName, setSavingName] = useState(false);

  // Server URL editing & live probe
  const [serverDraft, setServerDraft] = useState(
    account?.serverUrl || 'http://127.0.0.1:8791',
  );
  const [savingServer, setSavingServer] = useState(false);
  const [probing, setProbing] = useState(false);
  const [probeInfo, setProbeInfo] = useState<{
    ok: boolean;
    providers?: AccountServerProviders;
    error?: string;
  } | null>(null);

  // Action busy flags
  const [refreshing, setRefreshing] = useState(false);
  const [revokingSessionId, setRevokingSessionId] = useState<string | null>(null);
  const [unlinkingGoogle, setUnlinkingGoogle] = useState(false);
  const [syncingDevices, setSyncingDevices] = useState(false);
  const [removingNodeId, setRemovingNodeId] = useState<string | null>(null);
  const [devLoggingIn, setDevLoggingIn] = useState(false);

  // Zero-knowledge recovery vault forms
  const [backupPass, setBackupPass] = useState('');
  const [backupConfirm, setBackupConfirm] = useState('');
  const [backingUp, setBackingUp] = useState(false);
  const [restorePass, setRestorePass] = useState('');
  const [restoring, setRestoring] = useState(false);
  const [confirmDeleteVault, setConfirmDeleteVault] = useState(false);
  const [deletingVault, setDeletingVault] = useState(false);
  const [vaultError, setVaultError] = useState<string | null>(null);

  useEffect(() => {
    setNameDraft(user?.displayName ?? '');
  }, [user?.displayName]);

  useEffect(() => {
    if (account?.serverUrl) {
      setServerDraft(account.serverUrl);
    }
  }, [account?.serverUrl]);

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      const next = await ipc.accountRefresh();
      onAccountUpdated(next);
      onNotify?.('已刷新账号状态', 'emerald');
    } catch (err) {
      onNotify?.(`刷新失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setRefreshing(false);
    }
  };

  const handleSaveName = async (e: React.FormEvent) => {
    e.preventDefault();
    if (ime.isComposingOrRecent()) return;
    const trimmed = nameDraft.trim();
    if (!trimmed) {
      onNotify?.('显示名称不能为空', 'amber');
      return;
    }
    setSavingName(true);
    try {
      const next = await ipc.accountUpdateProfile(trimmed);
      onAccountUpdated(next);
      onNotify?.('已更新个人资料', 'emerald');
    } catch (err) {
      onNotify?.(`保存资料失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setSavingName(false);
    }
  };

  const handleUnlinkGoogle = async () => {
    if (!canUnlinkGoogle) return;
    setUnlinkingGoogle(true);
    try {
      const next = await ipc.accountUnlinkProvider('google');
      onAccountUpdated(next);
      onNotify?.('已解除 Google 账号关联', 'emerald');
    } catch (err) {
      onNotify?.(`解绑失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setUnlinkingGoogle(false);
    }
  };

  const handleSaveServerUrl = async (targetUrl?: string) => {
    const cleaned = (targetUrl ?? serverDraft).trim().replace(/\/+$/, '');
    if (!/^https?:\/\//i.test(cleaned)) {
      onNotify?.('服务器地址需以 http:// 或 https:// 开头', 'amber');
      return;
    }
    setServerDraft(cleaned);
    setSavingServer(true);
    setProbeInfo(null);
    try {
      const next = await ipc.accountSetServerUrl(cleaned);
      onAccountUpdated(next);
      if (next.serverReachable && next.serverProviders) {
        setProbeInfo({ ok: true, providers: next.serverProviders });
      }
      onNotify?.('已切换账号服务器地址', 'emerald');
    } catch (err) {
      onNotify?.(`保存服务器地址失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setSavingServer(false);
    }
  };

  const handleProbeServer = async () => {
    const cleaned = serverDraft.trim().replace(/\/+$/, '');
    if (!/^https?:\/\//i.test(cleaned)) {
      setProbeInfo({ ok: false, error: '地址需以 http:// 或 https:// 开头' });
      return;
    }
    setProbing(true);
    setProbeInfo(null);
    try {
      const res = await ipc.accountProbeServer(cleaned);
      setProbeInfo({ ok: true, providers: res });
    } catch (err) {
      setProbeInfo({ ok: false, error: String(err).replace(/^Error:\s*/, '') });
    } finally {
      setProbing(false);
    }
  };

  const handleDevLogin = async () => {
    setDevLoggingIn(true);
    try {
      const next = await ipc.accountDevLogin(null, null, true);
      onAccountUpdated(next);
      onNotify?.('已通过本地开发模式登录', 'emerald');
    } catch (err) {
      onNotify?.(`开发登录失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setDevLoggingIn(false);
    }
  };

  const handleRevokeSession = async (sessionId: string) => {
    setRevokingSessionId(sessionId);
    try {
      const next = await ipc.accountRevokeSession(sessionId);
      onAccountUpdated(next);
      onNotify?.('已吊销该设备会话', 'emerald');
    } catch (err) {
      onNotify?.(`吊销会话失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setRevokingSessionId(null);
    }
  };

  const handleSyncDevices = async () => {
    setSyncingDevices(true);
    try {
      const next = await ipc.accountSyncMeshDevices();
      onAccountUpdated(next);
      onNotify?.('已将本机 Mesh 节点同步到账号', 'emerald');
    } catch (err) {
      onNotify?.(`同步设备失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setSyncingDevices(false);
    }
  };

  const handleRemoveDevice = async (nodeId: string) => {
    setRemovingNodeId(nodeId);
    try {
      const next = await ipc.accountRemoveMeshDevice(nodeId);
      onAccountUpdated(next);
      onNotify?.('已从账号列表移除该设备', 'emerald');
    } catch (err) {
      onNotify?.(`移除设备失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setRemovingNodeId(null);
    }
  };

  const handleBackupVault = async (e: React.FormEvent) => {
    e.preventDefault();
    setVaultError(null);
    if (backupPass.length < 8) {
      setVaultError('恢复口令至少需要 8 个字符');
      return;
    }
    if (backupPass !== backupConfirm) {
      setVaultError('两次输入的恢复口令不一致');
      return;
    }
    setBackingUp(true);
    try {
      const next = await ipc.accountBackupMeshVault(backupPass);
      onAccountUpdated(next);
      setBackupPass('');
      setBackupConfirm('');
      onNotify?.('Mesh 根身份已端到端加密并备份到账号', 'emerald');
    } catch (err) {
      setVaultError(String(err).replace(/^Error:\s*/, ''));
    } finally {
      setBackingUp(false);
    }
  };

  const handleRestoreVault = async (e: React.FormEvent) => {
    e.preventDefault();
    setVaultError(null);
    if (restorePass.length < 8) {
      setVaultError('请输入至少 8 位的恢复口令');
      return;
    }
    setRestoring(true);
    try {
      const next = await ipc.accountRestoreMeshVault(restorePass);
      onAccountUpdated(next);
      setRestorePass('');
      onNotify?.('已从云端保险库解密并恢复本机 Mesh 身份', 'emerald');
    } catch (err) {
      setVaultError(String(err).replace(/^Error:\s*/, ''));
    } finally {
      setRestoring(false);
    }
  };

  const handleDeleteVault = async () => {
    setVaultError(null);
    setDeletingVault(true);
    try {
      const next = await ipc.accountDeleteMeshVault();
      onAccountUpdated(next);
      setConfirmDeleteVault(false);
      onNotify?.('已删除云端加密备份', 'emerald');
    } catch (err) {
      setVaultError(String(err).replace(/^Error:\s*/, ''));
    } finally {
      setDeletingVault(false);
    }
  };

  const profileMatch = matchesSearchQuery(
    searchQuery,
    'account 账号 个人资料 google oauth 登录 头像 昵称 邮箱',
  );
  const serverMatch = matchesSearchQuery(
    searchQuery,
    'server endpoint 服务器 地址 自托管 keel.example.com 8791 检测',
  );
  const sessionsMatch = matchesSearchQuery(
    searchQuery,
    'session 会话 登录态 设备 吊销 web macos windows ios',
  );
  const meshVaultMatch = matchesSearchQuery(
    searchQuery,
    'mesh device vault 恢复 保险库 零知识 加密 备份 同步 xchacha20',
  );

  const vaultMeta = account?.recoveryVaultMeta ?? null;
  const sessions = account?.sessions ?? [];
  const devices = account?.meshDevices ?? [];

  return (
    <div className="ks-stack">
      {/* 1. Profile & Identity Card */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">账号与身份</h3>
              {user ? (
                <span className={`ks-count-pill ${account?.offlineCached ? 'warn' : 'ok'}`}>
                  {account?.offlineCached ? '离线缓存' : '已登录'}
                </span>
              ) : (
                <span className="ks-count-pill">本地模式</span>
              )}
            </div>
            <p className="ks-section-sub">
              使用 Google OAuth 或邮箱登录以跨设备同步 Personal Mesh 与加密恢复保险库
            </p>
          </div>
          <button
            type="button"
            className="ks-action-link"
            disabled={refreshing}
            onClick={() => void handleRefresh()}
          >
            <RotateCw
              size={13}
              strokeWidth={1.6}
              className={refreshing ? 'run-icon' : undefined}
              trigger="none"
            />
            <span>刷新状态</span>
          </button>
        </div>

        <div className={`ks-card ${profileMatch ? 'search-match' : ''}`}>
          {account?.oauthPending ? (
            <div className="ks-row">
              <div className="ac-profile-row">
                <span className="ks-engine-tile">
                  <LoaderCircle className="run-icon" size={16} strokeWidth={1.7} trigger="none" />
                </span>
                <div className="ks-row-copy">
                  <span className="ks-row-label">等待浏览器完成 Google 授权…</span>
                  <span className="ks-row-desc">
                    完成后桌面端会自动同步账号信息，你也可以重新打开授权链接或取消。
                  </span>
                </div>
              </div>
              <div style={{ display: 'flex', gap: 8, flexShrink: 0 }}>
                {account.oauthAuthUrl && (
                  <button
                    type="button"
                    className="btn secondary xs"
                    onClick={() => {
                      if (account.oauthAuthUrl) {
                        void openExternalUrl(account.oauthAuthUrl).catch(() => {});
                      }
                    }}
                  >
                    <ExternalLink size={12} strokeWidth={1.6} trigger="none" />
                    <span>打开链接</span>
                  </button>
                )}
                <button
                  type="button"
                  className="btn ghost xs"
                  disabled={accountBusy}
                  onClick={() => void onCancelGoogleLogin()}
                >
                  <span>取消</span>
                </button>
              </div>
            </div>
          ) : !user ? (
            <div className="ks-row column">
              <div className="ac-profile-row">
                <span className="ks-engine-tile">
                  <User size={16} strokeWidth={1.6} trigger="none" />
                </span>
                <div className="ks-row-copy">
                  <span className="ks-row-label">当前处于本地优先模式（未登录）</span>
                  <span className="ks-row-desc">
                    不登录也能完整使用全部本地功能；登录后可绑定 Personal Mesh 设备并开启零知识云端恢复。
                  </span>
                </div>
              </div>
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="ha-google-btn"
                  disabled={accountBusy}
                  onClick={() => void onStartGoogleLogin()}
                >
                  <VendorLogo vendor="google" size={16} />
                  <span>使用 Google 登录</span>
                </button>
                <button
                  type="button"
                  className="btn secondary sm"
                  onClick={onOpenAccountModal}
                >
                  <LogIn size={13} strokeWidth={1.6} trigger="none" />
                  <span>邮箱登录 / 注册</span>
                </button>
                {account?.serverProviders?.devLoginEnabled && (
                  <button
                    type="button"
                    className="btn ghost sm"
                    disabled={devLoggingIn}
                    onClick={() => void handleDevLogin()}
                  >
                    <Sparkles size={13} strokeWidth={1.6} trigger="none" />
                    <span>{devLoggingIn ? '登录中…' : '本地开发一键登录'}</span>
                  </button>
                )}
              </div>
            </div>
          ) : (
            <>
              <div className="ks-row">
                <div className="ac-profile-row">
                  <span className="ha-avatar lg" aria-hidden="true">
                    {user.avatarUrl ? (
                      <img src={user.avatarUrl} alt={user.displayName} />
                    ) : (
                      getInitial(user.displayName, user.email)
                    )}
                  </span>
                  <div className="ks-row-copy">
                    <div className="ks-row-title-line">
                      <span className="ks-row-label">{user.displayName || user.email}</span>
                      {user.emailVerified && <span className="ks-count-pill ok">邮箱已验证</span>}
                    </div>
                    <span className="ks-row-desc">{user.email}</span>
                  </div>
                </div>
                <button
                  type="button"
                  className="btn ghost xs"
                  disabled={accountBusy}
                  onClick={() => void onLogout()}
                >
                  <LogOut size={12} strokeWidth={1.6} trigger="none" />
                  <span>退出登录</span>
                </button>
              </div>

              <form className="ks-row column" onSubmit={(e) => void handleSaveName(e)}>
                <div className="ks-row-copy">
                  <span className="ks-row-label">显示名称</span>
                  <span className="ks-row-desc">用于在桌面端主页、官网门户与多端会话中展示。</span>
                </div>
                <div className="ks-inline-form">
                  <input
                    type="text"
                    className="ks-input"
                    value={nameDraft}
                    onChange={(e) => setNameDraft(e.target.value)}
                    placeholder="输入显示名称"
                    aria-label="显示名称"
                    {...ime.compositionProps}
                    onKeyDown={(e) => ime.handleImeKeyDown(e)}
                  />
                  <button
                    type="submit"
                    className="btn secondary sm"
                    disabled={savingName || nameDraft.trim() === (user.displayName ?? '')}
                  >
                    <Check size={13} strokeWidth={1.7} trigger="none" />
                    <span>{savingName ? '保存中…' : '保存资料'}</span>
                  </button>
                </div>
              </form>

              <div className="ks-row">
                <div className="ks-engine-head-left">
                  <span className="ks-engine-tile">
                    <VendorLogo vendor="google" size={16} />
                  </span>
                  <div className="ks-row-copy">
                    <div className="ks-row-title-line">
                      <span className="ks-row-label">Google 账号</span>
                      <span className={`ks-count-pill ${googleProvider ? 'ok' : ''}`}>
                        {googleProvider ? '已关联' : '未关联'}
                      </span>
                    </div>
                    <span className="ks-row-desc">
                      {googleProvider
                        ? googleProvider.providerEmail || '已通过 Google OAuth 关联'
                        : '可使用与当前账号相同的 Google 邮箱一键登录关联'}
                    </span>
                  </div>
                </div>
                {googleProvider ? (
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={!canUnlinkGoogle || unlinkingGoogle}
                    title={
                      canUnlinkGoogle
                        ? '解除 Google 账号关联'
                        : '当前账号未设置密码，无法解绑唯一的登录方式'
                    }
                    onClick={() => void handleUnlinkGoogle()}
                  >
                    <Unlink size={12} strokeWidth={1.6} trigger="none" />
                    <span>{unlinkingGoogle ? '解绑中…' : '解除关联'}</span>
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn secondary xs"
                    disabled={accountBusy}
                    onClick={() => void onStartGoogleLogin()}
                  >
                    <span>立即关联</span>
                  </button>
                )}
              </div>
            </>
          )}
        </div>
      </section>

      {/* 2. Server Endpoint Card */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">账号服务器地址</h3>
              <span className={`ks-count-pill ${account?.serverReachable ? 'ok' : ''}`}>
                {account?.serverReachable ? '服务可达' : '未连通'}
              </span>
            </div>
            <p className="ks-section-sub">
              支持连接本机开发服务或自托管 HTTPS 域名（如自建 Linux Super-Node）
            </p>
          </div>
          <button
            type="button"
            className="ks-action-link"
            onClick={() => {
              void openExternalUrl(account?.serverUrl || serverDraft).catch((err) => {
                onNotify?.(`打开官网失败：${String(err)}`, 'amber');
              });
            }}
          >
            <ExternalLink size={13} strokeWidth={1.6} trigger="none" />
            <span>打开官网门户</span>
          </button>
        </div>

        <div className={`ks-card ${serverMatch ? 'search-match' : ''}`}>
          <div className="ks-row column">
            <div className="ac-preset-row">
              {SERVER_PRESETS.map((preset) => (
                <button
                  key={preset.url}
                  type="button"
                  className={`ac-preset-chip ${
                    serverDraft.replace(/\/+$/, '') === preset.url ? 'active' : ''
                  }`}
                  onClick={() => void handleSaveServerUrl(preset.url)}
                >
                  {preset.label}
                </button>
              ))}
            </div>

            <div className="ks-inline-form">
              <input
                type="url"
                className="ks-input mono"
                value={serverDraft}
                onChange={(e) => setServerDraft(e.target.value)}
                placeholder="http://127.0.0.1:8791"
                aria-label="账号服务器地址"
              />
              <button
                type="button"
                className="btn secondary sm"
                disabled={savingServer}
                onClick={() => void handleSaveServerUrl()}
              >
                <Check size={13} strokeWidth={1.7} trigger="none" />
                <span>{savingServer ? '保存中…' : '保存'}</span>
              </button>
              <button
                type="button"
                className="btn ghost sm"
                disabled={probing}
                onClick={() => void handleProbeServer()}
              >
                <Globe size={13} strokeWidth={1.6} trigger="none" />
                <span>{probing ? '检测中…' : '连接检测'}</span>
              </button>
            </div>

            {probeInfo && (
              <div className={`ha-banner ${probeInfo.ok ? 'ok' : 'danger'}`} role="status">
                <span className="ha-banner-icon" aria-hidden="true">
                  {probeInfo.ok ? (
                    <ShieldCheck size={14} strokeWidth={1.6} trigger="none" />
                  ) : (
                    <TriangleAlert size={14} strokeWidth={1.6} trigger="none" />
                  )}
                </span>
                <span>
                  {probeInfo.ok && probeInfo.providers
                    ? `服务可达 (v${probeInfo.providers.version}) · Google OAuth：${
                        probeInfo.providers.googleEnabled ? '已启用' : '未配置'
                      }${probeInfo.providers.devLoginEnabled ? ' · 本地开发登录已开启' : ''}`
                    : `检测失败：${probeInfo.error}`}
                </span>
              </div>
            )}
          </div>
        </div>
      </section>

      {/* 3. Active Sessions */}
      {user && (
        <section className="ks-section">
          <div className="ks-section-head">
            <div className="ks-section-head-copy">
              <div className="ks-section-title-row">
                <h3 className="ks-section-title">活跃登录会话</h3>
                <span className="ks-count-pill">{sessions.length}</span>
              </div>
              <p className="ks-section-sub">
                查看 Web、macOS、Windows 与 iOS 设备的登录状态，可随时单独吊销
              </p>
            </div>
          </div>

          <div className={`ks-card ${sessionsMatch ? 'search-match' : ''}`}>
            {sessions.length === 0 ? (
              <div className="ks-row">
                <span className="ks-row-desc">暂无会话记录，点击上方「刷新状态」获取最新列表。</span>
              </div>
            ) : (
              sessions.map((s) => (
                <div key={s.id} className="ac-list-row">
                  <div className="ac-list-left">
                    <span className="ks-engine-tile">
                      {clientIcon(s.clientType, s.deviceOs)}
                    </span>
                    <div className="ac-list-meta">
                      <div className="ks-row-title-line">
                        <span className="ks-row-label">
                          {s.deviceName || clientLabel(s.clientType, s.deviceOs)}
                        </span>
                        {s.isCurrent && <span className="ha-pill ok">当前会话</span>}
                      </div>
                      <span className="ks-row-desc">
                        {clientLabel(s.clientType, s.deviceOs)} · 最近活跃 {formatDateTime(s.lastSeenAt)}
                      </span>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={revokingSessionId === s.id}
                    onClick={() => void handleRevokeSession(s.id)}
                  >
                    <span>
                      {revokingSessionId === s.id
                        ? '吊销中…'
                        : s.isCurrent
                        ? '退出本机'
                        : '吊销'}
                    </span>
                  </button>
                </div>
              ))
            )}
          </div>
        </section>
      )}

      {/* 4. Personal Mesh Integration & Zero-Knowledge Recovery Vault */}
      {user && (
        <section className="ks-section">
          <div className="ks-section-head">
            <div className="ks-section-head-copy">
              <div className="ks-section-title-row">
                <h3 className="ks-section-title">Personal Mesh 账号联动</h3>
                <span className="ks-count-pill">{devices.length} 台设备</span>
              </div>
              <p className="ks-section-sub">
                关联账号下的多端 Mesh 节点，并通过零知识加密保险库安全备份 Mesh 根身份
              </p>
            </div>
            <div style={{ display: 'flex', gap: 6 }}>
              {onOpenMesh && (
                <button type="button" className="ks-action-link" onClick={onOpenMesh}>
                  <Waypoints size={13} strokeWidth={1.6} trigger="none" />
                  <span>设备网格</span>
                </button>
              )}
              <button
                type="button"
                className="btn secondary xs"
                disabled={syncingDevices}
                onClick={() => void handleSyncDevices()}
              >
                <RotateCw
                  size={12}
                  strokeWidth={1.6}
                  className={syncingDevices ? 'run-icon' : undefined}
                  trigger="none"
                />
                <span>{syncingDevices ? '同步中…' : '同步本机设备到账号'}</span>
              </button>
            </div>
          </div>

          {/* Account-linked Mesh Devices */}
          <div className={`ks-card ${meshVaultMatch ? 'search-match' : ''}`}>
            {devices.length === 0 ? (
              <div className="ks-row">
                <div className="ks-row-copy">
                  <span className="ks-row-label">尚未同步任何 Mesh 设备</span>
                  <span className="ks-row-desc">
                    点击右上角「同步本机设备到账号」，即可在其他登录同一账号的设备中快速发现本机。
                  </span>
                </div>
              </div>
            ) : (
              devices.map((dev) => (
                <div key={dev.nodeId} className="ac-list-row">
                  <div className="ac-list-left">
                    <span className="ks-engine-tile">
                      {clientIcon(dev.role, dev.os)}
                    </span>
                    <div className="ac-list-meta">
                      <div className="ks-row-title-line">
                        <span className="ks-row-label">{dev.deviceName}</span>
                        <span className="ks-count-pill mono">{dev.role}</span>
                      </div>
                      <span className="ks-row-desc">
                        {[dev.os, dev.arch].filter(Boolean).join(' / ') || '设备节点'} · 更新于{' '}
                        {formatDateTime(dev.lastSeenAt)}
                      </span>
                      {dev.capabilities.length > 0 && (
                        <div className="ac-cap-list">
                          {dev.capabilities.slice(0, 6).map((cap) => (
                            <span key={cap} className="ac-cap-tag">
                              {cap}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={removingNodeId === dev.nodeId}
                    onClick={() => void handleRemoveDevice(dev.nodeId)}
                  >
                    <Trash size={12} strokeWidth={1.6} trigger="none" />
                    <span>{removingNodeId === dev.nodeId ? '移除中…' : '移除'}</span>
                  </button>
                </div>
              ))
            )}
          </div>

          {/* Zero-Knowledge MeshRootKey Recovery Vault */}
          <div className={`ks-card ${meshVaultMatch ? 'search-match' : ''}`}>
            <div className="ks-row">
              <div className="ks-engine-head-left">
                <span className="ks-engine-tile">
                  <Lock size={15} strokeWidth={1.6} trigger="none" />
                </span>
                <div className="ks-row-copy">
                  <div className="ks-row-title-line">
                    <span className="ks-row-label">零知识 Mesh 恢复保险库</span>
                    <span className={`ks-count-pill ${vaultMeta ? 'ok' : ''}`}>
                      {vaultMeta ? '已加密备份' : '尚未备份'}
                    </span>
                  </div>
                  <span className="ks-row-desc">
                    {vaultMeta ? (
                      <>
                        指纹 <span className="mono">{vaultMeta.meshFingerprint}</span> ·{' '}
                        <span className="mono">{vaultMeta.cipherAlg}</span> · 更新于{' '}
                        {formatDateTime(vaultMeta.updatedAt)}
                      </>
                    ) : (
                      '你的 Mesh 根身份仅在本机使用恢复口令端到端加密后上传，服务端始终无法解密。'
                    )}
                  </span>
                </div>
              </div>
            </div>

            <div className="ks-row column">
              <div className="ac-vault-forms">
                {vaultError && (
                  <div className="ha-banner danger" role="alert">
                    <span className="ha-banner-icon" aria-hidden="true">
                      <TriangleAlert size={14} strokeWidth={1.6} trigger="none" />
                    </span>
                    <span>{vaultError}</span>
                  </div>
                )}

                {/* Encrypt & Backup Form */}
                <form className="ac-vault-form-box" onSubmit={(e) => void handleBackupVault(e)}>
                  <div className="ks-row-copy">
                    <span className="ks-row-label">
                      {vaultMeta ? '更新云端加密备份' : '加密备份到账号'}
                    </span>
                    <span className="ks-row-desc">
                      设置至少 8 位的恢复口令（本机 PBKDF2-HMAC-SHA256 派生密钥 + XChaCha20-Poly1305 加密，口令不会上传）。
                    </span>
                  </div>
                  <div className="ac-vault-inputs">
                    <input
                      type="password"
                      minLength={8}
                      className="ks-input"
                      value={backupPass}
                      onChange={(e) => setBackupPass(e.target.value)}
                      placeholder="输入恢复口令（至少 8 位）"
                      autoComplete="new-password"
                    />
                    <input
                      type="password"
                      minLength={8}
                      className="ks-input"
                      value={backupConfirm}
                      onChange={(e) => setBackupConfirm(e.target.value)}
                      placeholder="再次确认恢复口令"
                      autoComplete="new-password"
                    />
                  </div>
                  <div className="ac-vault-actions">
                    <span className="ks-row-desc">请妥善牢记口令，遗忘后任何人都无法找回。</span>
                    <button
                      type="submit"
                      className="btn secondary sm"
                      disabled={backingUp || backupPass.length < 8 || backupConfirm.length < 8}
                    >
                      <CloudUpload size={13} strokeWidth={1.6} trigger="none" />
                      <span>{backingUp ? '加密上传中…' : '加密备份到账号'}</span>
                    </button>
                  </div>
                </form>

                {/* Restore & Delete Form (when backup exists) */}
                {vaultMeta && (
                  <form className="ac-vault-form-box" onSubmit={(e) => void handleRestoreVault(e)}>
                    <div className="ks-row-copy">
                      <span className="ks-row-label">从云端恢复 Mesh 身份</span>
                      <span className="ks-row-desc">
                        在新设备上输入你的恢复口令，解密并恢复「{vaultMeta.meshName}」根身份。
                      </span>
                    </div>
                    <div className="ks-inline-form">
                      <input
                        type="password"
                        minLength={8}
                        className="ks-input"
                        value={restorePass}
                        onChange={(e) => setRestorePass(e.target.value)}
                        placeholder="输入恢复口令以解密恢复"
                        autoComplete="current-password"
                      />
                      <button
                        type="submit"
                        className="btn secondary sm"
                        disabled={restoring || restorePass.length < 8}
                      >
                        <CloudDownload size={13} strokeWidth={1.6} trigger="none" />
                        <span>{restoring ? '解密恢复中…' : '恢复身份'}</span>
                      </button>
                    </div>

                    <div className="ac-vault-actions">
                      <span className="ks-row-desc">
                        删除云端密文不会影响本机已有的 Mesh 身份。
                      </span>
                      {!confirmDeleteVault ? (
                        <button
                          type="button"
                          className="btn ghost xs"
                          onClick={() => setConfirmDeleteVault(true)}
                        >
                          <Trash size={12} strokeWidth={1.6} trigger="none" />
                          <span>删除云端备份</span>
                        </button>
                      ) : (
                        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                          <button
                            type="button"
                            className="btn ghost xs"
                            onClick={() => setConfirmDeleteVault(false)}
                          >
                            取消
                          </button>
                          <button
                            type="button"
                            className="btn danger xs"
                            disabled={deletingVault}
                            onClick={() => void handleDeleteVault()}
                          >
                            <span>{deletingVault ? '删除中…' : '确认删除备份'}</span>
                          </button>
                        </div>
                      )}
                    </div>
                  </form>
                )}
              </div>
            </div>
          </div>
        </section>
      )}
    </div>
  );
}

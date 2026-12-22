import React, { useEffect, useState } from 'react';
import {
  Check,
  ChevronRight,
  CloudDownload,
  CloudUpload,
  ExternalLink,
  Globe,
  Laptop,
  LoaderCircle,
  Lock,
  LogIn,
  LogOut,
  Pencil,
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
  X,
} from 'lucide-react';
import { useImeGuard } from '../../lib/ime';
import { ipc, openExternalUrl } from '../../lib/ipc';
import type { AccountServerProviders, AccountStateSnapshot } from '../../types/ipc';
import { CollapseRegion } from '../motion/CollapseRegion';
import { VendorLogo } from '../VendorLogo';
import { matchesSearchQuery } from './extSettings';
import { ADVANCED_SEARCH_HAYSTACKS } from './settingsRoutes';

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
    return <Smartphone size={14} strokeWidth={1.6} />;
  }
  if (ct === 'web') {
    return <Globe size={14} strokeWidth={1.6} />;
  }
  if (osL.includes('linux') || ct === 'server') {
    return <Server size={14} strokeWidth={1.6} />;
  }
  return <Laptop size={14} strokeWidth={1.6} />;
}

function clientLabel(clientType?: string | null, os?: string | null): string {
  const ct = (clientType ?? '').toLowerCase();
  const osL = (os ?? '').toLowerCase();
  if (ct === 'web') return 'Web 门户';
  if (ct === 'ios' || osL.includes('ios')) return 'iOS 客户端';
  if (osL.includes('mac')) return 'macOS';
  if (osL.includes('win')) return 'Windows';
  if (osL.includes('linux')) return 'Linux';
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

  // Inline profile name edit
  const [editingName, setEditingName] = useState(false);
  const [nameDraft, setNameDraft] = useState(user?.displayName ?? '');
  const [savingName, setSavingName] = useState(false);

  // Collapsible Server URL & Sessions drawers inside the compact account card
  const [serverOpen, setServerOpen] = useState(false);
  const [sessionsOpen, setSessionsOpen] = useState(false);
  const [vaultMode, setVaultMode] = useState<'none' | 'backup' | 'restore'>('none');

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

  const serverMatch = matchesSearchQuery(searchQuery, ADVANCED_SEARCH_HAYSTACKS.systemAccountServer);
  const sessionsMatch = matchesSearchQuery(
    searchQuery,
    ADVANCED_SEARCH_HAYSTACKS.systemAccountSessions,
  );
  const profileMatch = matchesSearchQuery(
    searchQuery,
    'account 账号 个人资料 google oauth 登录 头像 昵称 邮箱 vault 保险库 恢复 零知识',
  );

  useEffect(() => {
    if (serverMatch) setServerOpen(true);
  }, [serverMatch]);

  useEffect(() => {
    if (sessionsMatch) setSessionsOpen(true);
  }, [sessionsMatch]);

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
      setEditingName(false);
      onNotify?.('已更新显示名称', 'emerald');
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
      setVaultMode('none');
      onNotify?.('Mesh 根身份已端到端加密备份', 'emerald');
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
      setVaultMode('none');
      onNotify?.('已解密恢复本机 Mesh 身份', 'emerald');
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
      setVaultMode('none');
      onNotify?.('已删除云端加密备份', 'emerald');
    } catch (err) {
      setVaultError(String(err).replace(/^Error:\s*/, ''));
    } finally {
      setDeletingVault(false);
    }
  };

  const vaultMeta = account?.recoveryVaultMeta ?? null;
  const sessions = account?.sessions ?? [];
  const devices = account?.meshDevices ?? [];

  return (
    <section className="ks-section">
      <div className="ks-section-head">
        <div className="ks-section-head-copy">
          <div className="ks-section-title-row">
            <h3 className="ks-section-title">账号与恢复保险库</h3>
            {user ? (
              <span className={`ks-count-pill ${account?.offlineCached ? 'warn' : 'ok'}`}>
                {account?.offlineCached ? '离线缓存' : '已登录'}
              </span>
            ) : (
              <span className="ks-count-pill">本地模式</span>
            )}
          </div>
        </div>

        <div className="ks-row-control">
          {onOpenMesh && (
            <button type="button" className="ks-action-link" onClick={onOpenMesh}>
              <Waypoints size={13} strokeWidth={1.6} />
              <span>打开 Keel Connect</span>
            </button>
          )}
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
            />
            <span>刷新</span>
          </button>
        </div>
      </div>

      <div className={`ks-card ${profileMatch || serverMatch || sessionsMatch ? 'search-match' : ''}`}>
        {/* 1. Primary Account Row */}
        {account?.oauthPending ? (
          <div className="ks-row">
            <div className="ac-profile-row">
              <span className="ks-engine-tile">
                <LoaderCircle className="run-icon" size={16} strokeWidth={1.7} />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">等待浏览器完成 Google 授权…</span>
                <span className="ks-row-desc">授权完成后桌面端自动同步登录状态。</span>
              </div>
            </div>
            <div className="ks-row-control">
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
                  <ExternalLink size={12} strokeWidth={1.6} />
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
                <User size={16} strokeWidth={1.6} />
              </span>
              <div className="ks-row-copy">
                <span className="ks-row-label">本地优先模式（未登录）</span>
                <span className="ks-row-desc">
                  不登录可完整使用本地功能；登录后可同步 Mesh 与零知识备份。
                </span>
              </div>
            </div>
            <div className="ks-chip-list">
              <button
                type="button"
                className="ha-google-btn"
                disabled={accountBusy}
                onClick={() => void onStartGoogleLogin()}
              >
                <VendorLogo vendor="google" size={16} />
                <span>Google 登录</span>
              </button>
              <button
                type="button"
                className="btn secondary sm"
                onClick={onOpenAccountModal}
              >
                <LogIn size={13} strokeWidth={1.6} />
                <span>邮箱登录 / 注册</span>
              </button>
              {account?.serverProviders?.devLoginEnabled && (
                <button
                  type="button"
                  className="btn ghost sm"
                  disabled={devLoggingIn}
                  onClick={() => void handleDevLogin()}
                >
                  <Sparkles size={13} strokeWidth={1.6} />
                  <span>{devLoggingIn ? '登录中…' : '开发模式登录'}</span>
                </button>
              )}
            </div>
          </div>
        ) : (
          <>
            {/* Logged-in Identity with inline display name editing */}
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
                  {editingName ? (
                    <form className="ks-inline-form" onSubmit={(e) => void handleSaveName(e)}>
                      <input
                        type="text"
                        className="ks-input"
                        value={nameDraft}
                        onChange={(e) => setNameDraft(e.target.value)}
                        placeholder="显示名称"
                        aria-label="显示名称"
                        autoFocus
                        {...ime.compositionProps}
                        onKeyDown={(e) => {
                          if (ime.handleImeKeyDown(e)) return;
                          if (e.key === 'Escape') {
                            setEditingName(false);
                            setNameDraft(user.displayName ?? '');
                          }
                        }}
                      />
                      <button
                        type="submit"
                        className="btn primary xs"
                        disabled={savingName || !nameDraft.trim()}
                      >
                        <Check size={12} strokeWidth={1.8} />
                        <span>保存</span>
                      </button>
                      <button
                        type="button"
                        className="icon-btn xs"
                        aria-label="取消编辑"
                        onClick={() => {
                          setEditingName(false);
                          setNameDraft(user.displayName ?? '');
                        }}
                      >
                        <X size={12} strokeWidth={1.7} />
                      </button>
                    </form>
                  ) : (
                    <div className="ks-row-title-line">
                      <span className="ks-row-label">{user.displayName || user.email}</span>
                      <button
                        type="button"
                        className="icon-btn xs"
                        aria-label="修改显示名称"
                        title="修改显示名称"
                        onClick={() => setEditingName(true)}
                      >
                        <Pencil size={11} strokeWidth={1.6} />
                      </button>
                      {googleProvider && (
                        <span className="ks-count-pill ok">Google 已关联</span>
                      )}
                    </div>
                  )}
                  <span className="ks-row-desc">{user.email}</span>
                </div>
              </div>

              <div className="ks-row-control">
                {googleProvider ? (
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={!canUnlinkGoogle || unlinkingGoogle}
                    title={canUnlinkGoogle ? '解除 Google 关联' : '未设密码时无法解绑唯一登录方式'}
                    onClick={() => void handleUnlinkGoogle()}
                  >
                    <Unlink size={12} strokeWidth={1.6} />
                    <span>解绑 Google</span>
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn secondary xs"
                    disabled={accountBusy}
                    onClick={() => void onStartGoogleLogin()}
                  >
                    <span>关联 Google</span>
                  </button>
                )}
                <button
                  type="button"
                  className="btn ghost xs"
                  disabled={accountBusy}
                  onClick={() => void onLogout()}
                >
                  <LogOut size={12} strokeWidth={1.6} />
                  <span>退出</span>
                </button>
              </div>
            </div>

            {/* 2. Compact Zero-Knowledge Recovery Vault Row (on-demand form expansion) */}
            <div className="ks-row column">
              <div className="ks-inline-row" style={{ width: '100%' }}>
                <div className="ks-engine-head-left">
                  <span className="ks-engine-tile">
                    <Lock size={15} strokeWidth={1.6} />
                  </span>
                  <div className="ks-row-copy">
                    <div className="ks-row-title-line">
                      <span className="ks-row-label">零知识 Mesh 恢复保险库</span>
                      <span className={`ks-count-pill ${vaultMeta ? 'ok' : ''}`}>
                        {vaultMeta ? '已加密备份' : '未备份'}
                      </span>
                    </div>
                    <span className="ks-row-desc">
                      {vaultMeta
                        ? `指纹 ${vaultMeta.meshFingerprint} · 更新于 ${formatDateTime(vaultMeta.updatedAt)}`
                        : '仅在本机端到端加密上传，服务端无法解密根密钥。'}
                    </span>
                  </div>
                </div>

                <div className="ks-row-control">
                  <button
                    type="button"
                    className="btn secondary xs"
                    onClick={() => {
                      setVaultError(null);
                      setVaultMode((m) => (m === 'backup' ? 'none' : 'backup'));
                    }}
                  >
                    <CloudUpload size={12} strokeWidth={1.6} />
                    <span>{vaultMeta ? '更新备份' : '加密备份'}</span>
                  </button>
                  {vaultMeta && (
                    <button
                      type="button"
                      className="btn ghost xs"
                      onClick={() => {
                        setVaultError(null);
                        setVaultMode((m) => (m === 'restore' ? 'none' : 'restore'));
                      }}
                    >
                      <CloudDownload size={12} strokeWidth={1.6} />
                      <span>恢复身份</span>
                    </button>
                  )}
                </div>
              </div>

              <CollapseRegion open={vaultMode !== 'none'}>
                <div className="ac-vault-forms" style={{ paddingTop: 6 }}>
                  {vaultError && (
                    <div className="ha-banner danger" role="alert">
                      <span className="ha-banner-icon" aria-hidden="true">
                        <TriangleAlert size={14} strokeWidth={1.6} />
                      </span>
                      <span>{vaultError}</span>
                    </div>
                  )}

                  {vaultMode === 'backup' && (
                    <form className="ac-vault-form-box" onSubmit={(e) => void handleBackupVault(e)}>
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
                        <span className="ks-row-desc">口令不上传且无法找回，请妥善保管。</span>
                        <div className="ks-row-control">
                          <button
                            type="button"
                            className="btn ghost xs"
                            onClick={() => setVaultMode('none')}
                          >
                            取消
                          </button>
                          <button
                            type="submit"
                            className="btn primary xs"
                            disabled={backingUp || backupPass.length < 8 || backupConfirm.length < 8}
                          >
                            <CloudUpload size={12} strokeWidth={1.6} />
                            <span>{backingUp ? '加密上传中…' : '确认备份'}</span>
                          </button>
                        </div>
                      </div>
                    </form>
                  )}

                  {vaultMode === 'restore' && vaultMeta && (
                    <form className="ac-vault-form-box" onSubmit={(e) => void handleRestoreVault(e)}>
                      <div className="ks-inline-form">
                        <input
                          type="password"
                          minLength={8}
                          className="ks-input"
                          value={restorePass}
                          onChange={(e) => setRestorePass(e.target.value)}
                          placeholder={`输入口令恢复「${vaultMeta.meshName}」`}
                          autoComplete="current-password"
                        />
                        <button
                          type="submit"
                          className="btn primary sm"
                          disabled={restoring || restorePass.length < 8}
                        >
                          <CloudDownload size={13} strokeWidth={1.6} />
                          <span>{restoring ? '解密中…' : '解密恢复'}</span>
                        </button>
                      </div>
                      <div className="ac-vault-actions">
                        <span className="ks-row-desc">删除云端密文不影响本机已有身份。</span>
                        {!confirmDeleteVault ? (
                          <button
                            type="button"
                            className="btn ghost xs"
                            onClick={() => setConfirmDeleteVault(true)}
                          >
                            <Trash size={12} strokeWidth={1.6} />
                            <span>删除云端备份</span>
                          </button>
                        ) : (
                          <div className="ks-row-control">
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
                              <span>{deletingVault ? '删除中…' : '确认删除'}</span>
                            </button>
                          </div>
                        )}
                      </div>
                    </form>
                  )}
                </div>
              </CollapseRegion>
            </div>
          </>
        )}

        {/* 3. Folded Inline Row: Self-Host Account Server URL */}
        <div className="ks-row column">
          <div className="ks-inline-row" style={{ width: '100%' }}>
            <button
              type="button"
              className="ks-inline-disclosure-btn"
              aria-expanded={serverOpen}
              onClick={() => setServerOpen((v) => !v)}
            >
              <ChevronRight
                size={13}
                strokeWidth={1.8}
                className={`ks-collapse-chev ${serverOpen ? 'open' : ''}`}
              />
              <span className="ks-row-label">自托管账号服务器地址</span>
              <span className={`ks-count-pill ${account?.serverReachable ? 'ok' : ''}`}>
                {account?.serverReachable ? '可达' : '未连通'}
              </span>
            </button>
            <span className="ks-engine-cmd" title={account?.serverUrl || serverDraft}>
              {account?.serverUrl || serverDraft}
            </span>
          </div>

          <CollapseRegion open={serverOpen}>
            <div className="ks-stack" style={{ gap: 10, paddingTop: 6 }}>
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
                <button
                  type="button"
                  className="btn ghost xs"
                  onClick={() => {
                    void openExternalUrl(account?.serverUrl || serverDraft).catch((err) => {
                      onNotify?.(`打开门户失败：${String(err)}`, 'amber');
                    });
                  }}
                >
                  <ExternalLink size={11} strokeWidth={1.6} />
                  <span>打开门户</span>
                </button>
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
                  <Check size={13} strokeWidth={1.7} />
                  <span>{savingServer ? '保存中…' : '保存'}</span>
                </button>
                <button
                  type="button"
                  className="btn ghost sm"
                  disabled={probing}
                  onClick={() => void handleProbeServer()}
                >
                  <Globe size={13} strokeWidth={1.6} />
                  <span>{probing ? '检测中…' : '检测'}</span>
                </button>
              </div>

              {probeInfo && (
                <div className={`ha-banner ${probeInfo.ok ? 'ok' : 'danger'}`} role="status">
                  <span className="ha-banner-icon" aria-hidden="true">
                    {probeInfo.ok ? (
                      <ShieldCheck size={14} strokeWidth={1.6} />
                    ) : (
                      <TriangleAlert size={14} strokeWidth={1.6} />
                    )}
                  </span>
                  <span>
                    {probeInfo.ok && probeInfo.providers
                      ? `可达 (v${probeInfo.providers.version}) · Google OAuth：${
                          probeInfo.providers.googleEnabled ? '已启用' : '未配置'
                        }`
                      : `检测失败：${probeInfo.error}`}
                  </span>
                </div>
              )}
            </div>
          </CollapseRegion>
        </div>

        {/* 4. Folded Inline Row: Active Sessions & Linked Mesh Devices (authenticated only) */}
        {user && (
          <div className="ks-row column">
            <div className="ks-inline-row" style={{ width: '100%' }}>
              <button
                type="button"
                className="ks-inline-disclosure-btn"
                aria-expanded={sessionsOpen}
                onClick={() => setSessionsOpen((v) => !v)}
              >
                <ChevronRight
                  size={13}
                  strokeWidth={1.8}
                  className={`ks-collapse-chev ${sessionsOpen ? 'open' : ''}`}
                />
                <span className="ks-row-label">活跃会话与已同步设备</span>
                <span className="ks-count-pill">
                  {sessions.length} 会话 · {devices.length} 设备
                </span>
              </button>
              <button
                type="button"
                className="btn ghost xs"
                disabled={syncingDevices}
                onClick={() => void handleSyncDevices()}
              >
                <RotateCw
                  size={11}
                  strokeWidth={1.6}
                  className={syncingDevices ? 'run-icon' : undefined}
                />
                <span>{syncingDevices ? '同步中…' : '同步本机'}</span>
              </button>
            </div>

            <CollapseRegion open={sessionsOpen}>
              <div className="ks-stack" style={{ gap: 8, paddingTop: 6 }}>
                {sessions.map((s) => (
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
                          {s.isCurrent && <span className="ha-pill ok">当前</span>}
                        </div>
                        <span className="ks-row-desc">
                          {clientLabel(s.clientType, s.deviceOs)} · {formatDateTime(s.lastSeenAt)}
                        </span>
                      </div>
                    </div>
                    <button
                      type="button"
                      className="btn ghost xs"
                      disabled={revokingSessionId === s.id}
                      onClick={() => void handleRevokeSession(s.id)}
                    >
                      <span>{revokingSessionId === s.id ? '吊销中…' : s.isCurrent ? '退出本机' : '吊销'}</span>
                    </button>
                  </div>
                ))}

                {devices.map((dev) => (
                  <div key={dev.nodeId} className="ac-list-row">
                    <div className="ac-list-left">
                      <span className="ks-engine-tile">{clientIcon(dev.role, dev.os)}</span>
                      <div className="ac-list-meta">
                        <div className="ks-row-title-line">
                          <span className="ks-row-label">{dev.deviceName}</span>
                          <span className="ks-count-pill mono">{dev.role}</span>
                        </div>
                        <span className="ks-row-desc">
                          {[dev.os, dev.arch].filter(Boolean).join(' / ') || 'Mesh 节点'} ·{' '}
                          {formatDateTime(dev.lastSeenAt)}
                        </span>
                      </div>
                    </div>
                    <button
                      type="button"
                      className="btn ghost xs"
                      disabled={removingNodeId === dev.nodeId}
                      onClick={() => void handleRemoveDevice(dev.nodeId)}
                    >
                      <Trash size={12} strokeWidth={1.6} />
                      <span>{removingNodeId === dev.nodeId ? '移除中…' : '移除'}</span>
                    </button>
                  </div>
                ))}

                {sessions.length === 0 && devices.length === 0 && (
                  <span className="ks-row-desc">暂无活跃会话或已同步设备记录。</span>
                )}
              </div>
            </CollapseRegion>
          </div>
        )}
      </div>
    </section>
  );
}

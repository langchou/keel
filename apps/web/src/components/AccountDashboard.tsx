import { useCallback, useEffect, useState, type FormEvent } from 'react';
import {
  accountApi,
  ApiError,
  buildGoogleAuthStartUrl,
  type AccountMeResponse,
  type AccountSession,
  type AuthProvidersResponse,
  type LinkedProvider,
  type MeshDevice,
} from '../api';
import { GoogleLogo } from './KeelLogo';

export interface AccountDashboardProps {
  me: AccountMeResponse | null;
  authLoading: boolean;
  providers: AuthProvidersResponse | null;
  welcomeNotice: string | null;
  onDismissWelcome: () => void;
  onRefreshMe: () => Promise<AccountMeResponse | null>;
  onLoggedOut: () => void;
  onNavigate: (to: string, hash?: string) => void;
}

function formatDateTime(iso: string | null | undefined): string {
  if (!iso) return '—';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const now = Date.now();
  const diffSec = Math.floor((now - date.getTime()) / 1000);
  if (diffSec >= 0 && diffSec < 60) return '刚刚';
  if (diffSec >= 60 && diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec >= 3600 && diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  return date.toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  });
}

function formatClientTypeLabel(clientType: string): string {
  const lower = clientType.toLowerCase();
  if (lower === 'web') return 'Web 门户';
  if (lower === 'desktop') return '桌面客户端';
  if (lower === 'ios' || lower === 'mobile') return 'iPhone Companion';
  return clientType;
}

function formatRoleLabel(role: string): string {
  const lower = role.toLowerCase();
  if (lower === 'admin') return 'Admin';
  if (lower === 'supernode' || lower === 'super_node' || lower === 'super-node') return 'Super-Node';
  if (lower === 'workstation') return 'Workstation';
  if (lower === 'companion') return 'Companion';
  return role;
}

function shortenId(id: string, keep = 8): string {
  if (id.length <= keep * 2 + 3) return id;
  return `${id.slice(0, keep)}…${id.slice(-keep)}`;
}

function getUserInitial(displayName: string, email: string): string {
  const src = (displayName || email || 'K').trim();
  return src.charAt(0).toUpperCase();
}

export function AccountDashboard({
  me,
  authLoading,
  providers,
  welcomeNotice,
  onDismissWelcome,
  onRefreshMe,
  onLoggedOut,
  onNavigate,
}: AccountDashboardProps) {
  const [displayName, setDisplayName] = useState('');
  const [savingProfile, setSavingProfile] = useState(false);
  const [profileNotice, setProfileNotice] = useState<{
    kind: 'ok' | 'danger';
    text: string;
  } | null>(null);

  const [sessions, setSessions] = useState<AccountSession[]>([]);
  const [currentSessionId, setCurrentSessionId] = useState<string>('');
  const [devices, setDevices] = useState<MeshDevice[]>([]);
  const [linkedProviders, setLinkedProviders] = useState<LinkedProvider[]>([]);
  const [dataLoading, setDataLoading] = useState(false);
  const [globalError, setGlobalError] = useState<string | null>(null);

  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [confirmDeviceId, setConfirmDeviceId] = useState<string | null>(null);
  const [confirmVaultDelete, setConfirmVaultDelete] = useState(false);
  const [confirmUnlinkGoogle, setConfirmUnlinkGoogle] = useState(false);

  const loadAccountDetails = useCallback(async () => {
    setDataLoading(true);
    setGlobalError(null);
    try {
      const [freshMe, sessionsRes, devicesRes] = await Promise.all([
        onRefreshMe(),
        accountApi.getSessions(),
        accountApi.getMeshDevices(),
      ]);
      if (freshMe) {
        setDisplayName(freshMe.user.displayName);
        setLinkedProviders(freshMe.providers);
      }
      setSessions(sessionsRes.sessions);
      setCurrentSessionId(sessionsRes.currentSessionId || freshMe?.currentSessionId || '');
      setDevices(devicesRes.devices);
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        onLoggedOut();
        onNavigate('/login');
        return;
      }
      setGlobalError(err instanceof Error ? err.message : '加载账号数据时出现异常。');
    } finally {
      setDataLoading(false);
    }
  }, [onRefreshMe, onLoggedOut, onNavigate]);

  useEffect(() => {
    if (!authLoading && !me) {
      onNavigate('/login');
    }
  }, [authLoading, me, onNavigate]);

  useEffect(() => {
    if (me) {
      setDisplayName(me.user.displayName);
      setLinkedProviders(me.providers);
      setCurrentSessionId(me.currentSessionId);
      void loadAccountDetails();
    }
    // Load full details once authenticated user id changes
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [me?.user.id]);

  if (authLoading) {
    return (
      <main className="account-main">
        <div className="container account-container">
          <div className="account-loading-card">正在验证登录状态…</div>
        </div>
      </main>
    );
  }

  if (!me) {
    return null;
  }

  const user = me.user;
  const googleProvider = linkedProviders.find((p) => p.provider.toLowerCase() === 'google') || null;
  const unlinkBlockedByLockout =
    Boolean(googleProvider) && !user.hasPassword && linkedProviders.length <= 1;

  const handleSaveProfile = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = displayName.trim();
    if (!trimmed) {
      setProfileNotice({ kind: 'danger', text: '显示名称不能为空。' });
      return;
    }
    setSavingProfile(true);
    setProfileNotice(null);
    try {
      await accountApi.updateProfile(trimmed);
      await onRefreshMe();
      setProfileNotice({ kind: 'ok', text: '个人资料已更新。' });
    } catch (err) {
      setProfileNotice({
        kind: 'danger',
        text: err instanceof Error ? err.message : '更新资料失败，请稍后重试。',
      });
    } finally {
      setSavingProfile(false);
    }
  };

  const handleUnlinkGoogle = async () => {
    if (unlinkBlockedByLockout) return;
    setBusyAction('unlink-google');
    setProfileNotice(null);
    try {
      const res = await accountApi.unlinkProvider('google');
      setLinkedProviders(res.providers);
      setConfirmUnlinkGoogle(false);
      await onRefreshMe();
      setProfileNotice({ kind: 'ok', text: '已解除 Google OAuth 关联。' });
    } catch (err) {
      setProfileNotice({
        kind: 'danger',
        text: err instanceof Error ? err.message : '解除关联失败。',
      });
    } finally {
      setBusyAction(null);
    }
  };

  const handleRevokeSession = async (session: AccountSession) => {
    setBusyAction(`session:${session.id}`);
    setGlobalError(null);
    try {
      await accountApi.revokeSession(session.id);
      if (session.isCurrent || session.id === currentSessionId) {
        onLoggedOut();
        onNavigate('/login');
        return;
      }
      setSessions((prev) => prev.filter((item) => item.id !== session.id));
    } catch (err) {
      setGlobalError(err instanceof Error ? err.message : '吊销会话失败。');
    } finally {
      setBusyAction(null);
    }
  };

  const handleRemoveDevice = async (nodeId: string) => {
    setBusyAction(`device:${nodeId}`);
    setGlobalError(null);
    try {
      await accountApi.removeMeshDevice(nodeId);
      setDevices((prev) => prev.filter((item) => item.nodeId !== nodeId));
      setConfirmDeviceId(null);
      await onRefreshMe();
    } catch (err) {
      setGlobalError(err instanceof Error ? err.message : '移除设备失败。');
    } finally {
      setBusyAction(null);
    }
  };

  const handleDeleteVault = async () => {
    setBusyAction('delete-vault');
    setGlobalError(null);
    try {
      await accountApi.deleteRecoveryVault();
      setConfirmVaultDelete(false);
      await onRefreshMe();
    } catch (err) {
      setGlobalError(err instanceof Error ? err.message : '删除云端恢复保险库失败。');
    } finally {
      setBusyAction(null);
    }
  };

  const handleSignOut = async () => {
    setBusyAction('logout');
    try {
      await accountApi.logout();
    } finally {
      setBusyAction(null);
      onLoggedOut();
      onNavigate('/');
    }
  };

  return (
    <main className="account-main">
      <div className="container account-container">
        {/* Top Account Header */}
        <header className="account-head">
          <div className="account-head-left">
            <div className="account-eyebrow mono">KEEL ACCOUNT PORTAL</div>
            <h1 className="account-title">账号中心</h1>
            <p className="account-sub">
              管理你的身份关联、多端登录态、Personal Mesh 设备目录与零知识加密恢复保险库。
            </p>
          </div>
          <div className="account-head-actions">
            <button
              type="button"
              className="btn btn-surface btn-sm"
              onClick={() => void loadAccountDetails()}
              disabled={dataLoading}
            >
              {dataLoading ? '刷新中…' : '刷新状态'}
            </button>
            <button
              type="button"
              className="btn btn-danger-ghost btn-sm"
              onClick={() => void handleSignOut()}
              disabled={busyAction === 'logout'}
            >
              {busyAction === 'logout' ? '正在退出…' : '退出登录'}
            </button>
          </div>
        </header>

        {welcomeNotice && (
          <div className="info-banner ok dismissible">
            <span>{welcomeNotice}</span>
            <button
              type="button"
              className="banner-close"
              onClick={onDismissWelcome}
              aria-label="关闭提示"
            >
              ×
            </button>
          </div>
        )}

        {globalError && (
          <div className="info-banner danger" role="alert">
            <span>{globalError}</span>
          </div>
        )}

        {/* Quick Overview Metrics Strip */}
        <section className="account-metrics" aria-label="账号概览">
          <div className="metric-tile">
            <span className="metric-label">多端活跃会话</span>
            <span className="metric-value mono">{sessions.length}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-label">Personal Mesh 设备</span>
            <span className="metric-value mono">{devices.length}</span>
          </div>
          <div className="metric-tile">
            <span className="metric-label">Google OAuth</span>
            <span className={`metric-status ${googleProvider ? 'ok' : 'muted'}`}>
              {googleProvider ? '已关联' : '未关联'}
            </span>
          </div>
          <div className="metric-tile">
            <span className="metric-label">零知识恢复保险库</span>
            <span className={`metric-status ${me.hasRecoveryVault ? 'ok' : 'muted'}`}>
              {me.hasRecoveryVault ? '已加密备份' : '未备份'}
            </span>
          </div>
        </section>

        {/* ==================== 1. Profile & Linked Identity ==================== */}
        <section className="dash-card">
          <div className="dash-card-head">
            <div>
              <h2 className="dash-card-title">个人资料与关联身份</h2>
              <p className="dash-card-desc">你的昵称与头像将同步显示在 Keel Web 门户及各桌面端侧边栏。</p>
            </div>
          </div>

          <div className="profile-layout">
            <div className="profile-identity">
              {user.avatarUrl ? (
                <img
                  src={user.avatarUrl}
                  alt={user.displayName}
                  className="avatar-img-lg"
                  referrerPolicy="no-referrer"
                />
              ) : (
                <div className="avatar-initial-lg">
                  {getUserInitial(user.displayName, user.email)}
                </div>
              )}
              <div className="profile-meta">
                <div className="profile-email-row">
                  <span className="profile-email">{user.email}</span>
                  {user.emailVerified && <span className="pill pill-ok">已验证</span>}
                </div>
                <div className="profile-dates mono">
                  创建于 {formatDateTime(user.createdAt)} · 密码登录：
                  {user.hasPassword ? '已启用' : '仅第三方授权'}
                </div>
              </div>
            </div>

            <form className="profile-form" onSubmit={(e) => void handleSaveProfile(e)}>
              <div className="profile-input-group">
                <label htmlFor="profile-display-name" className="field-label">
                  显示名称
                </label>
                <div className="inline-input-row">
                  <input
                    id="profile-display-name"
                    type="text"
                    className="field-input"
                    value={displayName}
                    onChange={(e) => setDisplayName(e.target.value)}
                    disabled={savingProfile}
                    placeholder="输入显示名称"
                  />
                  <button
                    type="submit"
                    className="btn btn-primary btn-sm"
                    disabled={savingProfile || displayName.trim() === user.displayName}
                  >
                    {savingProfile ? '保存中…' : '保存更改'}
                  </button>
                </div>
              </div>
            </form>
          </div>

          {profileNotice && (
            <div className={`inline-feedback ${profileNotice.kind}`}>{profileNotice.text}</div>
          )}

          {/* Linked Google OAuth Row */}
          <div className="identity-provider-box">
            <div className="provider-left">
              <div className="provider-icon-plate">
                <GoogleLogo size={18} />
              </div>
              <div>
                <div className="provider-title-row">
                  <span className="provider-name">Google OAuth</span>
                  <span className={`pill ${googleProvider ? 'pill-ok' : 'pill-muted'}`}>
                    {googleProvider ? '已关联' : '未关联'}
                  </span>
                </div>
                <div className="provider-sub">
                  {googleProvider
                    ? `${googleProvider.providerEmail || user.email} · 关联于 ${formatDateTime(googleProvider.linkedAt)}`
                    : '关联 Google 账号后，可在 macOS / Windows / Linux / iPhone 上一键快速登录并同步设备目录。'}
                </div>
              </div>
            </div>

            <div className="provider-right">
              {googleProvider ? (
                unlinkBlockedByLockout ? (
                  <span className="lockout-hint">
                    未设置本地密码，保留唯一 Google 登录方式以防锁定
                  </span>
                ) : confirmUnlinkGoogle ? (
                  <div className="confirm-inline">
                    <button
                      type="button"
                      className="btn btn-danger btn-xs"
                      onClick={() => void handleUnlinkGoogle()}
                      disabled={busyAction === 'unlink-google'}
                    >
                      {busyAction === 'unlink-google' ? '解除中…' : '确认解除'}
                    </button>
                    <button
                      type="button"
                      className="btn btn-ghost btn-xs"
                      onClick={() => setConfirmUnlinkGoogle(false)}
                    >
                      取消
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="btn btn-surface btn-xs"
                    onClick={() => setConfirmUnlinkGoogle(true)}
                  >
                    解除关联
                  </button>
                )
              ) : providers?.googleEnabled ? (
                <a
                  href={buildGoogleAuthStartUrl({ client: 'web', redirectUri: '/account' })}
                  className="btn btn-surface btn-xs"
                >
                  关联 Google
                </a>
              ) : (
                <span className="muted-caption">服务端未启用 Google OAuth</span>
              )}
            </div>
          </div>
        </section>

        {/* ==================== 2. Active Sessions ==================== */}
        <section className="dash-card">
          <div className="dash-card-head">
            <div>
              <h2 className="dash-card-title">多端登录态</h2>
              <p className="dash-card-desc">
                查看当前账号在 Web、桌面客户端与 iPhone 上的所有活跃会话，随时吊销不再使用的设备授权。
              </p>
            </div>
            <span className="count-badge mono">{sessions.length} 个会话</span>
          </div>

          {sessions.length === 0 ? (
            <div className="empty-state">暂无活跃会话记录。</div>
          ) : (
            <div className="item-list">
              {sessions.map((session) => {
                const isCurrent = session.isCurrent || session.id === currentSessionId;
                const isBusy = busyAction === `session:${session.id}`;
                return (
                  <div key={session.id} className="item-row">
                    <div className="item-main">
                      <div className="item-title-row">
                        <span className="item-title">
                          {session.deviceName || formatClientTypeLabel(session.clientType)}
                        </span>
                        <span className="pill pill-muted mono">
                          {formatClientTypeLabel(session.clientType)}
                        </span>
                        {isCurrent && <span className="pill pill-accent">当前会话</span>}
                      </div>
                      <div className="item-meta mono">
                        <span>系统：{session.deviceOs || '未知'}</span>
                        <span>·</span>
                        <span>最近活跃：{formatDateTime(session.lastSeenAt)}</span>
                        {session.meshNodeId && (
                          <>
                            <span>·</span>
                            <span>Mesh 节点：{shortenId(session.meshNodeId, 6)}</span>
                          </>
                        )}
                      </div>
                    </div>

                    <div className="item-actions">
                      <button
                        type="button"
                        className="btn btn-danger-ghost btn-xs"
                        onClick={() => void handleRevokeSession(session)}
                        disabled={isBusy}
                      >
                        {isBusy ? '吊销中…' : isCurrent ? '退出当前会话' : '吊销'}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* ==================== 3. Personal Mesh Devices ==================== */}
        <section className="dash-card">
          <div className="dash-card-head">
            <div>
              <h2 className="dash-card-title">我的个人网格设备</h2>
              <p className="dash-card-desc">
                通过同一账号自动同步的 Personal Mesh 节点目录（Mac / Windows / Linux / iOS）。
              </p>
            </div>
            <span className="count-badge mono">{devices.length} 台设备</span>
          </div>

          {devices.length === 0 ? (
            <div className="empty-state">
              <div className="empty-state-title">尚未登记 Personal Mesh 设备</div>
              <p className="empty-state-desc">
                在 macOS / Windows / Linux 的 Keel 桌面客户端中使用相同的 Google
                账号登录后，客户端将自动上报设备角色、系统架构与能力标签到此目录，方便多端发现与管理。
              </p>
            </div>
          ) : (
            <div className="item-list">
              {devices.map((device) => {
                const isConfirming = confirmDeviceId === device.nodeId;
                const isBusy = busyAction === `device:${device.nodeId}`;
                return (
                  <div key={device.id || device.nodeId} className="item-row device-row">
                    <div className="item-main">
                      <div className="item-title-row">
                        <span className="item-title">{device.deviceName}</span>
                        <span className="pill pill-accent mono">
                          {formatRoleLabel(device.role)}
                        </span>
                        {(device.os || device.arch) && (
                          <span className="pill pill-muted mono">
                            {[device.os, device.arch].filter(Boolean).join(' · ')}
                          </span>
                        )}
                      </div>
                      <div className="item-meta mono">
                        <span>Node ID：{shortenId(device.nodeId, 8)}</span>
                        <span>·</span>
                        <span>最近在线：{formatDateTime(device.lastSeenAt)}</span>
                      </div>
                      {device.capabilities && device.capabilities.length > 0 && (
                        <div className="capability-pills">
                          {device.capabilities.map((cap) => (
                            <span key={cap} className="cap-chip mono">
                              {cap}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>

                    <div className="item-actions">
                      {isConfirming ? (
                        <div className="confirm-inline">
                          <button
                            type="button"
                            className="btn btn-danger btn-xs"
                            onClick={() => void handleRemoveDevice(device.nodeId)}
                            disabled={isBusy}
                          >
                            {isBusy ? '移除中…' : '确认移除'}
                          </button>
                          <button
                            type="button"
                            className="btn btn-ghost btn-xs"
                            onClick={() => setConfirmDeviceId(null)}
                          >
                            取消
                          </button>
                        </div>
                      ) : (
                        <button
                          type="button"
                          className="btn btn-surface btn-xs"
                          onClick={() => setConfirmDeviceId(device.nodeId)}
                        >
                          移除设备
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}

          <div className="dash-foot-tip">
            提示：在新设备上下载 Keel Desktop 并登录同一 Google 账号，即可快速加入现有个人网格。
          </div>
        </section>

        {/* ==================== 4. Zero-Knowledge Recovery Vault ==================== */}
        <section className="dash-card">
          <div className="dash-card-head">
            <div>
              <h2 className="dash-card-title">零知识恢复保险库</h2>
              <p className="dash-card-desc">
                端到端加密存储 <code className="mono">MeshRootKey</code>{' '}
                根身份快照，仅在客户端使用你的独立恢复口令加解密，服务器永不接触明文。
              </p>
            </div>
            <span className={`pill ${me.hasRecoveryVault ? 'pill-ok' : 'pill-muted'}`}>
              {me.hasRecoveryVault ? '已加密备份' : '未启用'}
            </span>
          </div>

          {me.hasRecoveryVault && me.recoveryVaultMeta ? (
            <div className="vault-box">
              <div className="vault-grid">
                <div className="vault-field">
                  <span className="vault-label">Mesh 根指纹</span>
                  <span className="vault-value mono">
                    {me.recoveryVaultMeta.meshFingerprint}
                  </span>
                </div>
                <div className="vault-field">
                  <span className="vault-label">网格名称</span>
                  <span className="vault-value">
                    {me.recoveryVaultMeta.meshName || 'Personal Mesh'}
                  </span>
                </div>
                <div className="vault-field">
                  <span className="vault-label">加密套件</span>
                  <span className="vault-value mono">
                    {me.recoveryVaultMeta.cipherAlg || 'XChaCha20-Poly1305'}
                  </span>
                </div>
                <div className="vault-field">
                  <span className="vault-label">密钥派生（KDF）</span>
                  <span className="vault-value mono">
                    {me.recoveryVaultMeta.kdfAlg} ·{' '}
                    {me.recoveryVaultMeta.kdfIterations.toLocaleString('en-US')} 次
                  </span>
                </div>
                <div className="vault-field">
                  <span className="vault-label">最近更新时间</span>
                  <span className="vault-value mono">
                    {formatDateTime(me.recoveryVaultMeta.updatedAt)}
                  </span>
                </div>
              </div>

              <div className="vault-footer">
                <p className="vault-explain">
                  零知识保证：密文使用你的个人口令通过 PBKDF2-HMAC-SHA256 派生密钥并经 XChaCha20-Poly1305
                  认证加密后上传。即使服务端存储泄露，也无法反推你的 Mesh 根身份。
                </p>

                {confirmVaultDelete ? (
                  <div className="confirm-inline">
                    <button
                      type="button"
                      className="btn btn-danger btn-xs"
                      onClick={() => void handleDeleteVault()}
                      disabled={busyAction === 'delete-vault'}
                    >
                      {busyAction === 'delete-vault' ? '删除中…' : '确认删除云端备份'}
                    </button>
                    <button
                      type="button"
                      className="btn btn-ghost btn-xs"
                      onClick={() => setConfirmVaultDelete(false)}
                    >
                      取消
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="btn btn-danger-ghost btn-xs"
                    onClick={() => setConfirmVaultDelete(true)}
                  >
                    删除云端备份
                  </button>
                )}
              </div>
            </div>
          ) : (
            <div className="empty-state">
              <div className="empty-state-title">尚未上传加密恢复保险库</div>
              <p className="empty-state-desc">
                在 Keel Desktop 打开「设置 → 账号与同步」，输入独立恢复口令即可将本地{' '}
                <code className="mono">MeshRootKey</code> 通过{' '}
                <code className="mono">XChaCha20-Poly1305</code> 零知识加密备份到此账号，日后更换电脑可一键恢复整个个人网格。
              </p>
            </div>
          )}
        </section>
      </div>
    </main>
  );
}

import React, { useEffect, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Globe,
  Info,
  LoaderCircle,
  Sparkles,
  TriangleAlert,
  User,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import { ipc, openExternalUrl } from '../lib/ipc';
import type { AccountServerProviders, AccountStateSnapshot } from '../types/ipc';
import { DialogShell } from './motion/Overlays';
import { VendorLogo } from './VendorLogo';

export interface AccountModalProps {
  open: boolean;
  account: AccountStateSnapshot | null;
  busy?: boolean;
  onClose: () => void;
  onAccountUpdated: (next: AccountStateSnapshot) => void;
  onStartGoogleLogin: (serverUrlOverride?: string) => Promise<void>;
  onCancelGoogleLogin: () => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function AccountModal({
  open,
  account,
  busy = false,
  onClose,
  onAccountUpdated,
  onStartGoogleLogin,
  onCancelGoogleLogin,
  onNotify,
}: AccountModalProps) {
  const [mode, setMode] = useState<'login' | 'register'>('login');
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [googleHint, setGoogleHint] = useState<string | null>(null);

  const [serverOpen, setServerOpen] = useState(false);
  const [serverDraft, setServerDraft] = useState(
    () => account?.serverUrl || 'http://127.0.0.1:8791',
  );
  const [probingServer, setProbingServer] = useState(false);
  const [probeResult, setProbeResult] = useState<{
    ok: boolean;
    providers?: AccountServerProviders;
    error?: string;
  } | null>(null);

  const ime = useImeGuard();

  useEffect(() => {
    if (!open) return;
    setErrorMsg(null);
    setGoogleHint(null);
    if (account?.serverUrl) {
      setServerDraft(account.serverUrl);
    }
  }, [open, account?.serverUrl]);

  // Auto-close modal once authenticated
  useEffect(() => {
    if (open && account?.authenticated) {
      onClose();
    }
  }, [open, account?.authenticated, onClose]);

  const providers = probeResult?.providers ?? account?.serverProviders ?? null;
  const googleExplicitlyDisabled = providers ? !providers.googleEnabled : false;
  const devLoginEnabled = Boolean(providers?.devLoginEnabled);
  const isWorking = busy || submitting;

  const handleGoogleClick = async () => {
    setErrorMsg(null);
    setGoogleHint(null);
    if (googleExplicitlyDisabled) {
      setGoogleHint(
        '当前账号服务器尚未启用 Google OAuth。你可以先使用下方邮箱登录、本地开发一键登录，或展开「账号服务器设置」切换已配置 Google OAuth 的服务地址。',
      );
      return;
    }
    try {
      await onStartGoogleLogin();
    } catch (err) {
      setErrorMsg(String(err).replace(/^Error:\s*/, ''));
    }
  };

  const handleEmailSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (ime.isComposingOrRecent() || isWorking) return;
    const cleanEmail = email.trim();
    if (!cleanEmail || !cleanEmail.includes('@')) {
      setErrorMsg('请输入有效的邮箱地址');
      return;
    }
    if (password.length < 6) {
      setErrorMsg('密码长度至少为 6 位');
      return;
    }

    setSubmitting(true);
    setErrorMsg(null);
    try {
      const next =
        mode === 'register'
          ? await ipc.accountRegisterEmail(cleanEmail, password, displayName.trim() || null)
          : await ipc.accountLoginEmail(cleanEmail, password);
      onAccountUpdated(next);
      setPassword('');
      onNotify?.(mode === 'register' ? '账号注册并登录成功' : '已登录 Keel 账号', 'emerald');
      onClose();
    } catch (err) {
      setErrorMsg(String(err).replace(/^Error:\s*/, ''));
    } finally {
      setSubmitting(false);
    }
  };

  const handleDevLogin = async () => {
    if (isWorking) return;
    setSubmitting(true);
    setErrorMsg(null);
    try {
      const next = await ipc.accountDevLogin(null, null, true);
      onAccountUpdated(next);
      onNotify?.('已通过本地开发模式登录（模拟 Google 账号）', 'emerald');
      onClose();
    } catch (err) {
      setErrorMsg(String(err).replace(/^Error:\s*/, ''));
    } finally {
      setSubmitting(false);
    }
  };

  const handleProbeAndSaveServer = async (saveUrl: boolean) => {
    const trimmed = serverDraft.trim().replace(/\/+$/, '');
    if (!/^https?:\/\//i.test(trimmed)) {
      setProbeResult({ ok: false, error: '地址需以 http:// 或 https:// 开头' });
      return;
    }
    setProbingServer(true);
    setProbeResult(null);
    setGoogleHint(null);
    try {
      if (saveUrl) {
        const next = await ipc.accountSetServerUrl(trimmed);
        onAccountUpdated(next);
      }
      const res = await ipc.accountProbeServer(trimmed);
      setProbeResult({ ok: true, providers: res });
      if (saveUrl) {
        onNotify?.('已保存账号服务器地址', 'emerald');
      }
    } catch (err) {
      setProbeResult({
        ok: false,
        error: String(err).replace(/^Error:\s*/, ''),
      });
    } finally {
      setProbingServer(false);
    }
  };

  return (
    <DialogShell open={open} onClose={onClose} width={440} ariaLabel="登录 Keel 账号">
      <div className="modal-head">
        <span className="modal-head-title">
          <User size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
          <span>登录 Keel 账号</span>
        </span>
        <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>

      <div className="am-body">
        <p className="am-sub">
          登录账号后可在多台设备间同步 Personal Mesh 设备列表，并加密备份零知识恢复保险库。
        </p>

        {account?.oauthPending ? (
          <div className="am-oauth-wait" role="status">
            <div className="am-oauth-wait-head">
              <LoaderCircle className="run-icon" size={16} strokeWidth={1.8} trigger="none" />
              <span>请在浏览器中完成 Google 授权…</span>
            </div>
            <p className="am-sub">
              授权完成后将自动回传登录态并关闭此窗口。
            </p>
            <div className="am-oauth-wait-actions">
              {account.oauthAuthUrl && (
                <button
                  type="button"
                  className="btn secondary sm"
                  onClick={() => {
                    if (account.oauthAuthUrl) {
                      void openExternalUrl(account.oauthAuthUrl).catch(() => {});
                    }
                  }}
                >
                  <ExternalLink size={13} strokeWidth={1.6} trigger="none" />
                  <span>重新打开浏览器链接</span>
                </button>
              )}
              <button
                type="button"
                className="btn ghost sm"
                disabled={isWorking}
                onClick={() => void onCancelGoogleLogin()}
              >
                <span>取消等待</span>
              </button>
            </div>
          </div>
        ) : (
          <>
            <button
              type="button"
              className="ha-google-btn full"
              disabled={isWorking}
              onClick={() => void handleGoogleClick()}
            >
              <VendorLogo vendor="google" size={16} />
              <span>使用 Google 登录</span>
              {googleExplicitlyDisabled && (
                <span className="ha-pill">未配置</span>
              )}
            </button>

            {googleHint && (
              <div className="ha-banner warn" role="status">
                <span className="ha-banner-icon" aria-hidden="true">
                  <Info size={14} strokeWidth={1.6} trigger="none" />
                </span>
                <span>{googleHint}</span>
              </div>
            )}

            {devLoginEnabled && (
              <div className="am-dev-card">
                <div className="am-dev-copy">
                  <span className="am-dev-title">本地开发模式已就绪</span>
                  <span className="am-dev-sub">一键创建测试会话并关联模拟 Google 身份</span>
                </div>
                <button
                  type="button"
                  className="btn secondary sm"
                  disabled={isWorking}
                  onClick={() => void handleDevLogin()}
                >
                  <Sparkles size={13} strokeWidth={1.6} trigger="none" />
                  <span>本地开发一键登录（模拟 Google 账号）</span>
                </button>
              </div>
            )}

            <div className="am-divider">或使用邮箱账号</div>

            <div className="am-tabs" role="tablist" aria-label="登录或注册">
              <button
                type="button"
                role="tab"
                aria-selected={mode === 'login'}
                className={`am-tab ${mode === 'login' ? 'active' : ''}`}
                onClick={() => {
                  setMode('login');
                  setErrorMsg(null);
                }}
              >
                登录
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={mode === 'register'}
                className={`am-tab ${mode === 'register' ? 'active' : ''}`}
                onClick={() => {
                  setMode('register');
                  setErrorMsg(null);
                }}
              >
                注册
              </button>
            </div>

            <form className="am-form" onSubmit={(e) => void handleEmailSubmit(e)}>
              {mode === 'register' && (
                <label className="am-field">
                  <span className="am-field-label">昵称（可选）</span>
                  <input
                    type="text"
                    className="field-input"
                    value={displayName}
                    onChange={(e) => setDisplayName(e.target.value)}
                    placeholder="你在 Keel 中的显示名称"
                    {...ime.compositionProps}
                    onKeyDown={(e) => ime.handleImeKeyDown(e)}
                  />
                </label>
              )}

              <label className="am-field">
                <span className="am-field-label">邮箱地址</span>
                <input
                  type="email"
                  required
                  className="field-input"
                  value={email}
                  onChange={(e) => setEmail(e.target.value)}
                  placeholder="name@example.com"
                  autoComplete="email"
                  {...ime.compositionProps}
                  onKeyDown={(e) => ime.handleImeKeyDown(e)}
                />
              </label>

              <label className="am-field">
                <span className="am-field-label">密码</span>
                <input
                  type="password"
                  required
                  minLength={6}
                  className="field-input"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  placeholder={mode === 'register' ? '设置至少 6 位密码' : '输入账号密码'}
                  autoComplete={mode === 'register' ? 'new-password' : 'current-password'}
                />
              </label>

              {errorMsg && (
                <div className="ha-banner danger" role="alert">
                  <span className="ha-banner-icon" aria-hidden="true">
                    <TriangleAlert size={14} strokeWidth={1.6} trigger="none" />
                  </span>
                  <span>{errorMsg}</span>
                </div>
              )}

              <button
                type="submit"
                className="btn primary"
                disabled={isWorking}
                style={{ width: '100%', justifyContent: 'center', marginTop: 2 }}
              >
                {submitting ? (
                  <>
                    <LoaderCircle className="run-icon" size={14} strokeWidth={1.7} trigger="none" />
                    <span>{mode === 'register' ? '注册中…' : '登录中…'}</span>
                  </>
                ) : (
                  <span>{mode === 'register' ? '创建账号并登录' : '邮箱登录'}</span>
                )}
              </button>
            </form>
          </>
        )}

        {/* Collapsible Account Server Settings */}
        <div>
          <button
            type="button"
            className="am-server-toggle"
            aria-expanded={serverOpen}
            onClick={() => setServerOpen((v) => !v)}
          >
            <span className="am-server-toggle-left">
              <Globe size={13} strokeWidth={1.6} trigger="none" />
              <span>账号服务器设置</span>
            </span>
            <span className="am-server-toggle-left">
              {account?.serverReachable ? (
                <span className="ha-pill ok">已连通</span>
              ) : (
                <span className="ha-pill">未检测</span>
              )}
              {serverOpen ? (
                <ChevronDown size={13} strokeWidth={1.6} trigger="none" />
              ) : (
                <ChevronRight size={13} strokeWidth={1.6} trigger="none" />
              )}
            </span>
          </button>

          {serverOpen && (
            <div className="am-server-panel" style={{ marginTop: 8 }}>
              <div className="am-server-row">
                <input
                  type="url"
                  className="field-input mono"
                  value={serverDraft}
                  onChange={(e) => setServerDraft(e.target.value)}
                  placeholder="http://127.0.0.1:8791"
                  aria-label="账号服务器地址"
                />
                <button
                  type="button"
                  className="btn secondary sm"
                  disabled={probingServer}
                  onClick={() => void handleProbeAndSaveServer(true)}
                >
                  {probingServer ? (
                    <LoaderCircle className="run-icon" size={13} strokeWidth={1.7} trigger="none" />
                  ) : (
                    <Check size={13} strokeWidth={1.7} trigger="none" />
                  )}
                  <span>连接检测</span>
                </button>
              </div>

              {probeResult && (
                <div className={`ha-banner ${probeResult.ok ? 'ok' : 'danger'}`} role="status">
                  <span className="ha-banner-icon" aria-hidden="true">
                    {probeResult.ok ? (
                      <Check size={14} strokeWidth={1.7} trigger="none" />
                    ) : (
                      <TriangleAlert size={14} strokeWidth={1.6} trigger="none" />
                    )}
                  </span>
                  <span>
                    {probeResult.ok && probeResult.providers
                      ? `服务器已连通 (v${probeResult.providers.version}) · Google OAuth：${
                          probeResult.providers.googleEnabled ? '已启用' : '未配置'
                        }${probeResult.providers.devLoginEnabled ? ' · 支持开发登录' : ''}`
                      : `连接失败：${probeResult.error || '无法访问该地址'}`}
                  </span>
                </div>
              )}
            </div>
          )}
        </div>

        <p className="am-foot-note">
          Keel 保持本地优先，不登录也可在本地免费、完整地使用全部核心功能。
        </p>
      </div>
    </DialogShell>
  );
}

import { useEffect, useMemo, useState, type FormEvent } from 'react';
import {
  accountApi,
  ApiError,
  buildGoogleAuthStartUrl,
  type AccountUser,
  type AuthProvidersResponse,
} from '../api';
import { GoogleLogo, KeelLogo } from './KeelLogo';

export interface LoginPageProps {
  search: string;
  user: AccountUser | null;
  authLoading: boolean;
  providers: AuthProvidersResponse | null;
  providersError: string | null;
  onAuthSuccess: () => Promise<void>;
  onNavigate: (to: string, hash?: string) => void;
}

type AuthMode = 'login' | 'register';

function formatQueryError(raw: string | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/access_denied/i.test(trimmed)) return '已取消 Google 账号授权，你可以随时重新尝试。';
  if (/invalid_state|expired/i.test(trimmed)) return '授权会话已过期，请重新点击 Google 登录。';
  return trimmed;
}

export function LoginPage({
  search,
  user,
  authLoading,
  providers,
  providersError,
  onAuthSuccess,
  onNavigate,
}: LoginPageProps) {
  const [mode, setMode] = useState<AuthMode>('login');
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [devSubmitting, setDevSubmitting] = useState(false);
  const [showGoogleGuide, setShowGoogleGuide] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const queryParams = useMemo(() => {
    const params = new URLSearchParams(search);
    const client = params.get('client') || undefined;
    const redirectUri = params.get('redirect_uri') || undefined;
    const deviceName = params.get('device_name') || undefined;
    const deviceOs = params.get('device_os') || undefined;
    const meshNodeId = params.get('mesh_node_id') || undefined;
    const queryError = formatQueryError(params.get('error'));
    return { client, redirectUri, deviceName, deviceOs, meshNodeId, queryError };
  }, [search]);

  const isExternalClientFlow =
    queryParams.client === 'desktop' || queryParams.client === 'ios';

  useEffect(() => {
    if (queryParams.queryError) {
      setErrorMessage(queryParams.queryError);
    }
  }, [queryParams.queryError]);

  useEffect(() => {
    if (!authLoading && user && !isExternalClientFlow) {
      const target =
        queryParams.redirectUri &&
        queryParams.redirectUri.startsWith('/') &&
        !queryParams.redirectUri.startsWith('//')
          ? queryParams.redirectUri
          : '/account';
      onNavigate(target);
    }
  }, [authLoading, user, isExternalClientFlow, queryParams.redirectUri, onNavigate]);

  const googleStartUrl = buildGoogleAuthStartUrl({
    client: queryParams.client || 'web',
    redirectUri: queryParams.redirectUri || '/account',
    deviceName: queryParams.deviceName,
    deviceOs: queryParams.deviceOs,
    meshNodeId: queryParams.meshNodeId,
  });

  const handleGoogleClick = () => {
    setErrorMessage(null);
    if (providers?.googleEnabled) {
      window.location.assign(googleStartUrl);
    } else {
      setShowGoogleGuide(true);
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setErrorMessage(null);

    const normalizedEmail = email.trim();
    if (!normalizedEmail || !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(normalizedEmail)) {
      setErrorMessage('请输入有效的电子邮箱地址。');
      return;
    }
    if (!password) {
      setErrorMessage('请输入登录密码。');
      return;
    }
    if (mode === 'register' && password.length < 8) {
      setErrorMessage('为保障账号安全，注册密码至少需要 8 位字符。');
      return;
    }

    setSubmitting(true);
    try {
      if (mode === 'register') {
        await accountApi.register({
          email: normalizedEmail,
          password,
          displayName: displayName.trim() || undefined,
        });
      } else {
        await accountApi.login({
          email: normalizedEmail,
          password,
        });
      }
      await onAuthSuccess();
      const target =
        queryParams.redirectUri &&
        queryParams.redirectUri.startsWith('/') &&
        !queryParams.redirectUri.startsWith('//')
          ? queryParams.redirectUri
          : '/account';
      onNavigate(target);
    } catch (err) {
      if (err instanceof ApiError) {
        setErrorMessage(err.message);
      } else {
        setErrorMessage('登录失败，请稍后重试。');
      }
    } finally {
      setSubmitting(false);
    }
  };

  const handleDevLogin = async () => {
    setErrorMessage(null);
    setDevSubmitting(true);
    try {
      await accountApi.devLogin({
        displayName: 'Keel Local Developer',
        simulateGoogle: true,
      });
      await onAuthSuccess();
      onNavigate('/account');
    } catch (err) {
      if (err instanceof ApiError) {
        setErrorMessage(err.message);
      } else {
        setErrorMessage('本地开发模拟登录失败，请检查 keel-server 日志。');
      }
    } finally {
      setDevSubmitting(false);
    }
  };

  const googleNotConfigured = providers !== null && !providers.googleEnabled;

  return (
    <main className="auth-main">
      <div className="auth-shell">
        <div className="auth-card">
          <div className="auth-header">
            <div className="auth-brand-row">
              <KeelLogo size={28} />
            </div>
            <h1 className="auth-title">
              {mode === 'login' ? '登录 Keel 账号' : '创建 Keel 账号'}
            </h1>
            <p className="auth-subtitle">
              统一管理多端登录态、Personal Mesh 个人设备目录与零知识加密恢复保险库。
            </p>
          </div>

          {isExternalClientFlow && (
            <div className="info-banner accent">
              <span className="banner-title">
                正在为 Keel {queryParams.client === 'ios' ? 'iPhone Companion' : '桌面客户端'}完成登录授权
              </span>
              <span className="banner-desc">
                点击下方 Google 授权后将自动回跳至客户端并建立独立设备会话。
              </span>
            </div>
          )}

          {providersError && (
            <div className="info-banner warn">
              <span className="banner-title">暂未检测到运行中的本地账号服务</span>
              <span className="banner-desc">
                开发模式下请先启动 <code className="mono">keel-server account-serve</code>（默认监听{' '}
                <code className="mono">127.0.0.1:8791</code>）。
              </span>
            </div>
          )}

          {errorMessage && (
            <div className="info-banner danger" role="alert">
              <span>{errorMessage}</span>
            </div>
          )}

          {/* Primary Google OAuth Button */}
          <div className="google-auth-block">
            <button
              type="button"
              className="btn-google-oauth"
              onClick={handleGoogleClick}
              disabled={submitting || devSubmitting}
            >
              <GoogleLogo size={18} />
              <span>使用 Google 账号继续</span>
              {providers?.googleEnabled && (
                <span className="google-pill-ready mono">OAuth 2.0</span>
              )}
            </button>

            {(googleNotConfigured || showGoogleGuide) && (
              <div className="google-config-note">
                <div className="google-config-title">
                  当前实例尚未配置 Google OAuth 凭证（不影响邮箱与本地开发登录）
                </div>
                <p>
                  如需启用正式 Google OAuth 2.0 / OIDC，请在 <code className="mono">keel-server</code>{' '}
                  环境变量中设置 <code className="mono">KEEL_GOOGLE_CLIENT_ID</code> 与{' '}
                  <code className="mono">KEEL_GOOGLE_CLIENT_SECRET</code>，并将回调地址配置为{' '}
                  <code className="mono">
                    {(providers?.publicUrl || window.location.origin).replace(/\/$/, '')}
                    /api/auth/google/callback
                  </code>
                  。
                </p>
              </div>
            )}
          </div>

          {/* Local Dev Simulated Google Login Card */}
          {providers?.devLoginEnabled && (
            <div className="dev-login-card">
              <div className="dev-login-copy">
                <div className="dev-login-badge mono">DEV MODE</div>
                <div className="dev-login-title">本地开发体验 · 模拟 Google 一键登录</div>
                <p className="dev-login-desc">
                  自动签发本地测试会话并挂载模拟 Google 关联身份，立即体验完整账号中心与设备面板。
                </p>
              </div>
              <button
                type="button"
                className="btn btn-surface btn-sm"
                onClick={() => void handleDevLogin()}
                disabled={devSubmitting || submitting}
              >
                <GoogleLogo size={14} />
                <span>{devSubmitting ? '正在登录…' : '一键模拟 Google 登录'}</span>
              </button>
            </div>
          )}

          <div className="auth-divider">
            <span>或使用邮箱密码</span>
          </div>

          {/* Segmented Login / Register Switch */}
          <div className="segmented-control" role="tablist" aria-label="登录或注册方式">
            <button
              type="button"
              role="tab"
              aria-selected={mode === 'login'}
              className={`segmented-item ${mode === 'login' ? 'active' : ''}`}
              onClick={() => {
                setMode('login');
                setErrorMessage(null);
              }}
            >
              邮箱登录
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={mode === 'register'}
              className={`segmented-item ${mode === 'register' ? 'active' : ''}`}
              onClick={() => {
                setMode('register');
                setErrorMessage(null);
              }}
            >
              注册新账号
            </button>
          </div>

          <form className="auth-form" onSubmit={(e) => void handleSubmit(e)} noValidate>
            {mode === 'register' && (
              <div className="field">
                <label htmlFor="auth-display-name" className="field-label">
                  显示名称 <span className="field-opt">（可选）</span>
                </label>
                <input
                  id="auth-display-name"
                  type="text"
                  className="field-input"
                  placeholder="例如：Alex"
                  autoComplete="name"
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  disabled={submitting}
                />
              </div>
            )}

            <div className="field">
              <label htmlFor="auth-email" className="field-label">
                电子邮箱
              </label>
              <input
                id="auth-email"
                type="email"
                className="field-input"
                placeholder="you@example.com"
                autoComplete="email"
                required
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                disabled={submitting}
              />
            </div>

            <div className="field">
              <label htmlFor="auth-password" className="field-label">
                密码 {mode === 'register' && <span className="field-opt">（至少 8 位）</span>}
              </label>
              <input
                id="auth-password"
                type="password"
                className="field-input"
                placeholder={mode === 'register' ? '设置 8 位以上高强度密码' : '输入账号密码'}
                autoComplete={mode === 'register' ? 'new-password' : 'current-password'}
                required
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                disabled={submitting}
              />
            </div>

            <button
              type="submit"
              className="btn btn-primary btn-block"
              disabled={submitting || devSubmitting}
            >
              {submitting
                ? mode === 'register'
                  ? '正在创建账号…'
                  : '正在登录…'
                : mode === 'register'
                  ? '创建账号并登录'
                  : '使用邮箱登录'}
            </button>
          </form>

          <div className="auth-local-notice">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" />
            </svg>
            <span>Keel 保持本地优先，不登录也可免费在本地完整使用。</span>
          </div>
        </div>
      </div>
    </main>
  );
}

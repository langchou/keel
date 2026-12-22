import type { AccountUser, AuthProvidersResponse } from '../api';
import { buildGoogleAuthStartUrl } from '../api';
import { GoogleLogo, KeelLogo } from './KeelLogo';

export type ThemeMode = 'geist' | 'linear';

export interface NavbarProps {
  pathname: string;
  theme: ThemeMode;
  onToggleTheme: () => void;
  onNavigate: (to: string, hash?: string) => void;
  user: AccountUser | null;
  authLoading: boolean;
  providers: AuthProvidersResponse | null;
}

function getInitial(user: AccountUser): string {
  const source = (user.displayName || user.email || 'K').trim();
  return source.charAt(0).toUpperCase();
}

export function Navbar({
  pathname,
  theme,
  onToggleTheme,
  onNavigate,
  user,
  authLoading,
  providers,
}: NavbarProps) {
  const handleGoogleCta = () => {
    if (providers?.googleEnabled) {
      window.location.assign(buildGoogleAuthStartUrl({ client: 'web', redirectUri: '/account' }));
    } else {
      onNavigate('/login');
    }
  };

  return (
    <header className="site-nav">
      <div className="container nav-inner">
        <div className="nav-left">
          <a
            href="/"
            className="nav-brand"
            onClick={(e) => {
              e.preventDefault();
              onNavigate('/');
            }}
          >
            <KeelLogo size={24} />
            <span className="nav-brand-name">Keel</span>
          </a>

          <nav className="nav-links" aria-label="主导航">
            <a
              href="/#features"
              className="nav-link"
              onClick={(e) => {
                e.preventDefault();
                onNavigate('/', 'features');
              }}
            >
              特性
            </a>
            <a
              href="/#mesh"
              className="nav-link"
              onClick={(e) => {
                e.preventDefault();
                onNavigate('/', 'mesh');
              }}
            >
              Personal Mesh
            </a>
            <a
              href="/download"
              className={`nav-link ${pathname === '/download' ? 'active' : ''}`}
              onClick={(e) => {
                e.preventDefault();
                onNavigate('/download', 'download');
              }}
            >
              下载
            </a>
          </nav>
        </div>

        <div className="nav-right">
          <button
            type="button"
            className="icon-toggle-btn"
            onClick={onToggleTheme}
            aria-label={theme === 'geist' ? '切换到深色模式' : '切换到浅色模式'}
            title={theme === 'geist' ? '切换到 Linear 深色主题' : '切换到 Geist 浅色主题'}
          >
            {theme === 'geist' ? (
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
              </svg>
            ) : (
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                <circle cx="12" cy="12" r="4" />
                <path d="M12 2v2" />
                <path d="M12 20v2" />
                <path d="m4.93 4.93 1.41 1.41" />
                <path d="m17.66 17.66 1.41 1.41" />
                <path d="M2 12h2" />
                <path d="M20 12h2" />
                <path d="m6.34 17.66-1.41 1.41" />
                <path d="m19.07 4.93-1.41 1.41" />
              </svg>
            )}
          </button>

          {authLoading ? (
            <div className="nav-auth-skeleton" aria-hidden="true" />
          ) : user ? (
            <button
              type="button"
              className={`nav-user-pill ${pathname === '/account' ? 'active' : ''}`}
              onClick={() => onNavigate('/account')}
            >
              {user.avatarUrl ? (
                <img
                  src={user.avatarUrl}
                  alt={user.displayName}
                  className="avatar-img-sm"
                  referrerPolicy="no-referrer"
                />
              ) : (
                <span className="avatar-initial-sm">{getInitial(user)}</span>
              )}
              <span className="nav-user-name">{user.displayName || user.email}</span>
            </button>
          ) : (
            <>
              <button
                type="button"
                className={`btn btn-ghost btn-sm ${pathname === '/login' ? 'active' : ''}`}
                onClick={() => onNavigate('/login')}
              >
                登录
              </button>
              {pathname === '/login' ? (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  onClick={() => onNavigate('/download', 'download')}
                >
                  下载 Keel
                </button>
              ) : (
                <button
                  type="button"
                  className="btn btn-primary btn-sm nav-google-cta"
                  onClick={handleGoogleCta}
                >
                  <GoogleLogo size={14} />
                  <span>使用 Google 登录</span>
                </button>
              )}
            </>
          )}
        </div>
      </div>
    </header>
  );
}

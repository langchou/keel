import { useCallback, useEffect, useState } from 'react';
import {
  accountApi,
  type AccountMeResponse,
  type AuthProvidersResponse,
} from './api';
import { AccountDashboard } from './components/AccountDashboard';
import { LandingPage } from './components/LandingPage';
import { LoginPage } from './components/LoginPage';
import { Navbar, type ThemeMode } from './components/Navbar';

const THEME_STORAGE_KEY = 'keel.web.theme';

function readInitialTheme(): ThemeMode {
  try {
    const saved = localStorage.getItem(THEME_STORAGE_KEY);
    if (saved === 'linear' || saved === 'geist') return saved;
  } catch {
    // ignore storage access issues
  }
  return 'geist';
}

function normalizePathname(raw: string): string {
  const trimmed = raw.replace(/\/+$/, '');
  return trimmed || '/';
}

export function App() {
  const [pathname, setPathname] = useState<string>(() =>
    normalizePathname(window.location.pathname),
  );
  const [search, setSearch] = useState<string>(() => window.location.search);
  const [theme, setTheme] = useState<ThemeMode>(readInitialTheme);

  const [providers, setProviders] = useState<AuthProvidersResponse | null>(null);
  const [providersError, setProvidersError] = useState<string | null>(null);
  const [me, setMe] = useState<AccountMeResponse | null>(null);
  const [authLoading, setAuthLoading] = useState<boolean>(true);
  const [welcomeNotice, setWelcomeNotice] = useState<string | null>(null);

  // Sync theme to document root & localStorage
  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    try {
      localStorage.setItem(THEME_STORAGE_KEY, theme);
    } catch {
      // ignore storage errors
    }
  }, [theme]);

  const toggleTheme = useCallback(() => {
    setTheme((prev) => (prev === 'geist' ? 'linear' : 'geist'));
  }, []);

  const refreshMe = useCallback(async (): Promise<AccountMeResponse | null> => {
    try {
      const data = await accountApi.getMe();
      setMe(data);
      return data;
    } catch {
      setMe(null);
      return null;
    }
  }, []);

  // Bootstrap auth providers + current session once on mount
  useEffect(() => {
    let cancelled = false;

    const bootstrap = async () => {
      const [providersResult, meResult] = await Promise.allSettled([
        accountApi.getProviders(),
        accountApi.getMe(),
      ]);

      if (cancelled) return;

      if (providersResult.status === 'fulfilled') {
        setProviders(providersResult.value);
        setProvidersError(null);
      } else {
        setProviders(null);
        setProvidersError(
          providersResult.reason instanceof Error
            ? providersResult.reason.message
            : '无法连接账号服务',
        );
      }

      if (meResult.status === 'fulfilled') {
        setMe(meResult.value);
      } else {
        setMe(null);
      }

      setAuthLoading(false);
    };

    void bootstrap();
    return () => {
      cancelled = true;
    };
  }, []);

  // Detect ?loggedIn=google arrival on /account and strip query param cleanly
  useEffect(() => {
    const params = new URLSearchParams(search);
    const loggedIn = params.get('loggedIn');
    if (loggedIn) {
      setWelcomeNotice(
        loggedIn === 'google'
          ? '已通过 Google 账号安全登录 Keel 账号中心。'
          : '已成功登录 Keel 账号中心。',
      );
      params.delete('loggedIn');
      const nextSearch = params.toString();
      const nextUrl = `${pathname}${nextSearch ? `?${nextSearch}` : ''}${window.location.hash}`;
      window.history.replaceState(null, '', nextUrl);
      setSearch(nextSearch ? `?${nextSearch}` : '');
    }
  }, [pathname, search]);

  // Listen to browser back/forward navigation
  useEffect(() => {
    const onPopState = () => {
      setPathname(normalizePathname(window.location.pathname));
      setSearch(window.location.search);
    };
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, []);

  // Scroll to target anchor on /download or hash routes
  useEffect(() => {
    const hashId = window.location.hash.replace(/^#/, '');
    if (pathname === '/download') {
      window.requestAnimationFrame(() => {
        document.getElementById('download')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
      });
      return;
    }
    if (hashId) {
      window.requestAnimationFrame(() => {
        document.getElementById(hashId)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
      });
    }
  }, [pathname]);

  const navigate = useCallback((to: string, hash?: string) => {
    const url = new URL(to, window.location.origin);
    const nextPath = normalizePathname(url.pathname);
    const nextSearch = url.search;
    const targetHash = hash ? `#${hash}` : url.hash;
    const fullUrl = `${nextPath}${nextSearch}${targetHash}`;

    const currentFull = `${normalizePathname(window.location.pathname)}${window.location.search}${window.location.hash}`;
    if (fullUrl !== currentFull) {
      window.history.pushState(null, '', fullUrl);
    }

    setPathname(nextPath);
    setSearch(nextSearch);

    if (hash) {
      window.requestAnimationFrame(() => {
        document.getElementById(hash)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
      });
    } else if (nextPath === '/download') {
      window.requestAnimationFrame(() => {
        document.getElementById('download')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
      });
    } else {
      window.scrollTo({ top: 0, behavior: 'smooth' });
    }
  }, []);

  const handleAuthSuccess = useCallback(async () => {
    await refreshMe();
  }, [refreshMe]);

  const handleLoggedOut = useCallback(() => {
    setMe(null);
    setWelcomeNotice(null);
  }, []);

  // Update document title per route
  useEffect(() => {
    if (pathname === '/login') {
      document.title = '登录 · Keel 账号中心';
    } else if (pathname === '/account') {
      document.title = '账号中心 · Keel';
    } else if (pathname === '/download') {
      document.title = '下载 Keel · Local-First Personal Mesh ADE';
    } else {
      document.title = 'Keel — 一个工作台，连通你的所有智能体与设备';
    }
  }, [pathname]);

  return (
    <div className="app-shell">
      <Navbar
        pathname={pathname}
        theme={theme}
        onToggleTheme={toggleTheme}
        onNavigate={navigate}
        user={me?.user ?? null}
        authLoading={authLoading}
        providers={providers}
      />

      {pathname === '/login' ? (
        <LoginPage
          search={search}
          user={me?.user ?? null}
          authLoading={authLoading}
          providers={providers}
          providersError={providersError}
          onAuthSuccess={handleAuthSuccess}
          onNavigate={navigate}
        />
      ) : pathname === '/account' ? (
        <AccountDashboard
          me={me}
          authLoading={authLoading}
          providers={providers}
          welcomeNotice={welcomeNotice}
          onDismissWelcome={() => setWelcomeNotice(null)}
          onRefreshMe={refreshMe}
          onLoggedOut={handleLoggedOut}
          onNavigate={navigate}
        />
      ) : (
        <LandingPage
          user={me?.user ?? null}
          providers={providers}
          onNavigate={navigate}
          highlightDownload={pathname === '/download'}
        />
      )}
    </div>
  );
}

export default App;

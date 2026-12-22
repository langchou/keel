import { useEffect, useState } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { isTauriRuntime } from './ipc';
import type { ThemeId } from '../types/ipc';

export type ResizeDirection =
  | 'East'
  | 'North'
  | 'NorthEast'
  | 'NorthWest'
  | 'South'
  | 'SouthEast'
  | 'SouthWest'
  | 'West';

export type WindowPlatform = 'macos' | 'windows' | 'linux' | 'web';

export interface WindowChromeState {
  isDesktop: boolean;
  platform: WindowPlatform;
  isFocused: boolean;
  isMaximized: boolean;
  isFullscreen: boolean;
  modKey: '⌘' | 'Ctrl';
}

const THEME_CANVAS_HEX: Record<ThemeId, string> = {
  geist: '#F3F3F5',
  linear: '#0B0C0E',
  vesper: '#0A0A0A',
  flexoki: '#100F0F',
};

export function detectPlatform(isDesktop: boolean): WindowPlatform {
  if (!isDesktop) return 'web';
  if (typeof navigator === 'undefined') return 'macos';
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const raw = (nav.userAgentData?.platform || navigator.platform || navigator.userAgent || '').toLowerCase();
  if (/mac|iphone|ipad|ipod/.test(raw)) return 'macos';
  if (/win/.test(raw)) return 'windows';
  return 'linux';
}

export function detectModKey(): '⌘' | 'Ctrl' {
  if (typeof navigator === 'undefined') return '⌘';
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const platform = nav.userAgentData?.platform || navigator.platform || navigator.userAgent || '';
  return /mac|iphone|ipad|ipod/i.test(platform) ? '⌘' : 'Ctrl';
}

export async function minimizeWindow(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await getCurrentWindow().minimize();
  } catch {
    // ignore in non-desktop or restricted runtime
  }
}

export async function toggleMaximizeWindow(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await getCurrentWindow().toggleMaximize();
  } catch {
    // ignore
  }
}

export async function closeWindow(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await getCurrentWindow().close();
  } catch {
    // ignore
  }
}

export async function startWindowDrag(): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await getCurrentWindow().startDragging();
  } catch {
    // ignore
  }
}

export async function startWindowResize(dir: ResizeDirection): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await getCurrentWindow().startResizeDragging(dir);
  } catch {
    // ignore
  }
}

export async function syncWindowBackgroundColor(themeId: ThemeId): Promise<void> {
  if (!isTauriRuntime()) return;
  const color = THEME_CANVAS_HEX[themeId] ?? THEME_CANVAS_HEX.geist;
  const nativeTheme = themeId === 'geist' ? 'light' : 'dark';
  const win = getCurrentWindow();
  try {
    await win.setTheme(nativeTheme);
  } catch {
    // ignore if unsupported on current platform
  }
  try {
    await win.setBackgroundColor(color);
  } catch {
    // ignore if unsupported on current platform
  }
}

export function useWindowChromeState(): WindowChromeState {
  const isDesktop = isTauriRuntime();
  const [platform] = useState<WindowPlatform>(() => detectPlatform(isDesktop));
  const [isFocused, setIsFocused] = useState<boolean>(() =>
    typeof document !== 'undefined' ? document.hasFocus() : true,
  );
  const [isMaximized, setIsMaximized] = useState<boolean>(false);
  const [isFullscreen, setIsFullscreen] = useState<boolean>(false);
  const [modKey] = useState<'⌘' | 'Ctrl'>(() => detectModKey());

  useEffect(() => {
    if (!isDesktop) {
      if (typeof window === 'undefined') return;
      const onFocus = () => setIsFocused(true);
      const onBlur = () => setIsFocused(false);
      window.addEventListener('focus', onFocus);
      window.addEventListener('blur', onBlur);
      return () => {
        window.removeEventListener('focus', onFocus);
        window.removeEventListener('blur', onBlur);
      };
    }

    let disposed = false;
    const unlisteners: UnlistenFn[] = [];
    const win = getCurrentWindow();

    const syncWindowFlags = () => {
      void win
        .isMaximized()
        .then((maximized) => {
          if (!disposed) setIsMaximized(maximized);
        })
        .catch(() => {});
      void win
        .isFullscreen()
        .then((fs) => {
          if (!disposed) setIsFullscreen(fs);
        })
        .catch(() => {});
    };

    void win
      .isFocused()
      .then((focused) => {
        if (!disposed) setIsFocused(focused);
      })
      .catch(() => {});

    syncWindowFlags();

    const bind = async () => {
      try {
        const uFocus = await win.onFocusChanged(({ payload }) => {
          if (!disposed) setIsFocused(payload);
        });
        if (disposed) {
          uFocus();
          return;
        }
        unlisteners.push(uFocus);

        const uResize = await win.onResized(() => {
          if (disposed) return;
          syncWindowFlags();
        });
        if (disposed) {
          uResize();
          return;
        }
        unlisteners.push(uResize);
      } catch {
        // ignore listener setup failures
      }
    };

    void bind();

    return () => {
      disposed = true;
      unlisteners.forEach((fn) => {
        try {
          fn();
        } catch {
          // ignore
        }
      });
    };
  }, [isDesktop]);

  return { isDesktop, platform, isFocused, isMaximized, isFullscreen, modKey };
}

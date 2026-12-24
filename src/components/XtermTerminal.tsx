import React, { useEffect, useRef } from 'react';
import { FitAddon } from '@xterm/addon-fit';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { Terminal, type ITheme } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { ipc, isTauriRuntime, watchPty } from '../lib/ipc';
import type { ThemeId } from '../types/ipc';

interface XtermTerminalProps {
  sessionKey: string;
  theme: ThemeId;
  active: boolean;
  onReady?: (dims: { cols: number; rows: number }) => void;
  onExit?: (exitCode: number | null) => void;
}

const TERMINAL_THEMES: Record<ThemeId, ITheme> = {
  geist: {
    background: '#111214',
    foreground: '#ECEEF2',
    cursor: '#F4F5F7',
    cursorAccent: '#111214',
    selectionBackground: 'rgba(255, 255, 255, 0.2)',
    black: '#1A1B1E',
    red: '#F16A6A',
    green: '#4CC38A',
    yellow: '#E8B955',
    blue: '#6BA4FF',
    magenta: '#C08BFF',
    cyan: '#56C8D8',
    white: '#E4E6EB',
    brightBlack: '#666A73',
    brightRed: '#FF8A8A',
    brightGreen: '#70DBA6',
    brightYellow: '#FFD27A',
    brightBlue: '#93BEFF',
    brightMagenta: '#D8B4FF',
    brightCyan: '#85E2EE',
    brightWhite: '#FFFFFF',
  },
  linear: {
    background: '#0F1013',
    foreground: '#EDEFF3',
    cursor: '#E5E7EB',
    cursorAccent: '#0F1013',
    selectionBackground: 'rgba(130, 148, 255, 0.25)',
    black: '#1A1C22',
    red: '#F26D6D',
    green: '#4CC38A',
    yellow: '#E8B955',
    blue: '#7C8CFF',
    magenta: '#C28EFF',
    cyan: '#59C7D6',
    white: '#E6E8EE',
    brightBlack: '#676C78',
    brightRed: '#FF8F8F',
    brightGreen: '#72DBA7',
    brightYellow: '#FFD47B',
    brightBlue: '#A0ADFF',
    brightMagenta: '#DAB5FF',
    brightCyan: '#8AE2EE',
    brightWhite: '#FFFFFF',
  },
  vesper: {
    background: '#101010',
    foreground: '#EAEAEA',
    cursor: '#FFC799',
    cursorAccent: '#101010',
    selectionBackground: 'rgba(255, 199, 153, 0.22)',
    black: '#1C1C1C',
    red: '#FF8080',
    green: '#99FFE4',
    yellow: '#FFC799',
    blue: '#82AAFF',
    magenta: '#C792EA',
    cyan: '#89DDFF',
    white: '#E0E0E0',
    brightBlack: '#666666',
    brightRed: '#FFA3A3',
    brightGreen: '#B8FFEC',
    brightYellow: '#FFD9B8',
    brightBlue: '#A6C4FF',
    brightMagenta: '#DDB6F5',
    brightCyan: '#B3EAFF',
    brightWhite: '#FFFFFF',
  },
  flexoki: {
    background: '#141311',
    foreground: '#CECDC3',
    cursor: '#DA702C',
    cursorAccent: '#141311',
    selectionBackground: 'rgba(218, 112, 44, 0.24)',
    black: '#282726',
    red: '#D14D41',
    green: '#879A39',
    yellow: '#D0A215',
    blue: '#4385BE',
    magenta: '#CE5D97',
    cyan: '#3AA99F',
    white: '#CECDC3',
    brightBlack: '#6F6E69',
    brightRed: '#E36B60',
    brightGreen: '#A2B653',
    brightYellow: '#E8BC38',
    brightBlue: '#66A3D6',
    brightMagenta: '#E082B2',
    brightCyan: '#5DC2B8',
    brightWhite: '#FFFCF0',
  },
};

const activeXtermInstances = new Map<string, Terminal>();

export function getXtermSelectionText(sessionKey: string): string {
  const term = activeXtermInstances.get(sessionKey);
  if (!term) return '';
  try {
    return term.getSelection() || '';
  } catch {
    return '';
  }
}

export function clearXtermInstance(sessionKey: string): void {
  const term = activeXtermInstances.get(sessionKey);
  if (!term) return;
  try {
    term.clear();
    term.focus();
  } catch {
    // ignore
  }
}

/**
 * Genuine VT100 / xterm-256color / 24-bit TrueColor terminal emulator backed by
 * Rust `portable-pty` (`pty:output` / `pty:exit` / `pty_write` / `pty_resize` / `pty_snapshot`).
 *
 * Streams raw ANSI bytes directly into xterm.js with zero React state re-renders per chunk.
 */
export const XtermTerminal = React.memo(function XtermTerminal({
  sessionKey,
  theme,
  active,
  onReady,
  onExit,
}: XtermTerminalProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const onReadyRef = useRef(onReady);
  onReadyRef.current = onReady;
  const onExitRef = useRef(onExit);
  onExitRef.current = onExit;

  // Update terminal theme live without recreating the PTY/xterm instance
  useEffect(() => {
    if (termRef.current) {
      termRef.current.options.theme = TERMINAL_THEMES[theme] ?? TERMINAL_THEMES.geist;
    }
  }, [theme]);

  // Refit & focus whenever panel becomes visible
  useEffect(() => {
    if (!active) return;
    const raf = requestAnimationFrame(() => {
      try {
        fitRef.current?.fit();
        const term = termRef.current;
        if (term && term.cols > 0 && term.rows > 0 && isTauriRuntime()) {
          void ipc.ptyResize(sessionKey, term.cols, term.rows).catch(() => {});
        }
        term?.focus();
      } catch {
        // ignore if host is temporarily hidden
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [active, sessionKey]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;

    let disposed = false;
    const term = new Terminal({
      fontFamily: '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace',
      fontSize: 12.5,
      lineHeight: 1.28,
      letterSpacing: 0,
      cursorBlink: true,
      cursorStyle: 'block',
      scrollback: 5000,
      convertEol: false,
      allowTransparency: false,
      theme: TERMINAL_THEMES[theme] ?? TERMINAL_THEMES.geist,
    });

    const fitAddon = new FitAddon();
    const linksAddon = new WebLinksAddon();
    term.loadAddon(fitAddon);
    term.loadAddon(linksAddon);
    term.open(host);

    termRef.current = term;
    fitRef.current = fitAddon;
    activeXtermInstances.set(sessionKey, term);

    const performFit = (): { cols: number; rows: number } => {
      try {
        fitAddon.fit();
      } catch {
        // container may still be laying out
      }
      return {
        cols: Math.max(40, term.cols || 96),
        rows: Math.max(12, term.rows || 28),
      };
    };

    const dataDisp = term.onData((data) => {
      if (!disposed) {
        void ipc.ptyWrite(sessionKey, data).catch(() => {});
      }
    });

    let snapshotLoaded = false;
    let lagRecovering = false;
    const queuedChunks: string[] = [];
    const lagQueue: string[] = [];
    const unlisteners: Array<() => void> = [];

    const setupSubscriptions = async () => {
      const uWatch = await watchPty(sessionKey, {
        onOutput: (data) => {
          if (disposed) return;
          if (!snapshotLoaded) {
            queuedChunks.push(data);
            return;
          }
          if (lagRecovering) {
            lagQueue.push(data);
            return;
          }
          term.write(data);
        },
        onExit: (exitCode) => {
          if (disposed) return;
          const codeLabel = exitCode != null ? ` (code ${exitCode})` : '';
          term.writeln(`\r\n\x1b[2m[进程已退出${codeLabel}]\x1b[0m`);
          onExitRef.current?.(exitCode ?? null);
        },
        onLagged: () => {
          if (disposed || !snapshotLoaded || lagRecovering) return;
          lagRecovering = true;
          lagQueue.length = 0;
          void ipc
            .ptySnapshot(sessionKey)
            .then((snap) => {
              if (disposed) return;
              if (snap) {
                term.reset();
                term.write(snap);
              }
              for (const chunk of lagQueue.splice(0)) {
                term.write(chunk);
              }
            })
            .catch(() => {
              if (disposed) return;
              for (const chunk of lagQueue.splice(0)) {
                term.write(chunk);
              }
            })
            .finally(() => {
              lagRecovering = false;
            });
        },
      });

      unlisteners.push(uWatch);
      if (disposed) {
        unlisteners.forEach((fn) => fn());
        return;
      }

      // Replay existing live scrollback if re-attaching after a tab switch
      try {
        const snap = await ipc.ptySnapshot(sessionKey);
        if (!disposed && snap) {
          term.write(snap);
        }
      } catch {
        // fresh PTY has no snapshot yet
      }

      if (disposed) return;
      snapshotLoaded = true;
      for (const chunk of queuedChunks.splice(0)) {
        term.write(chunk);
      }

      // Measure actual container size and notify parent to spawn/attach PTY at exact cols × rows
      requestAnimationFrame(() => {
        if (disposed) return;
        const dims = performFit();
        onReadyRef.current?.(dims);
        if (active) term.focus();
      });
    };

    void setupSubscriptions().catch(() => {});

    let resizeRaf: number | null = null;
    let lastCols = term.cols;
    let lastRows = term.rows;
    const ro =
      typeof ResizeObserver !== 'undefined'
        ? new ResizeObserver(() => {
            if (disposed || resizeRaf != null) return;
            resizeRaf = requestAnimationFrame(() => {
              resizeRaf = null;
              if (disposed) return;
              const dims = performFit();
              if (dims.cols !== lastCols || dims.rows !== lastRows) {
                lastCols = dims.cols;
                lastRows = dims.rows;
                if (isTauriRuntime()) {
                  void ipc.ptyResize(sessionKey, dims.cols, dims.rows).catch(() => {});
                }
              }
            });
          })
        : null;
    ro?.observe(host);

    return () => {
      disposed = true;
      if (resizeRaf != null) cancelAnimationFrame(resizeRaf);
      ro?.disconnect();
      dataDisp.dispose();
      unlisteners.forEach((fn) => fn());
      term.dispose();
      if (activeXtermInstances.get(sessionKey) === term) {
        activeXtermInstances.delete(sessionKey);
      }
      if (termRef.current === term) termRef.current = null;
      if (fitRef.current === fitAddon) fitRef.current = null;
    };
  }, [sessionKey]);

  return (
    <div
      className="xterm-host"
      data-pty-session={sessionKey}
      ref={hostRef}
      onClick={() => termRef.current?.focus()}
      aria-label="交互式原生终端"
    />
  );
});

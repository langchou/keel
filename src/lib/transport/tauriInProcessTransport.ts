import type { PtyExitEvent, PtyOutputEvent } from '../../types/ipc.ts';
import { isDesktopTauriRuntime } from './hostCapabilities.ts';
import type {
  KeelTransport,
  PtyLaggedEvent,
  PtyWatchHandlers,
  TransportCallOptions,
  TransportConnectionDetail,
  TransportConnectionState,
  TransportUnlistenFn,
} from './types.ts';

export interface TauriInProcessTransportDeps {
  isTauriRuntime?: () => boolean;
  tauriInvoke?: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
  tauriListen?: <T>(
    event: string,
    handler: (ev: { payload: T }) => void,
  ) => Promise<TransportUnlistenFn>;
}

async function defaultTauriInvoke<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const mod = await import('@tauri-apps/api/core');
  return mod.invoke<T>(command, args);
}

async function defaultTauriListen<T>(
  event: string,
  handler: (ev: { payload: T }) => void,
): Promise<TransportUnlistenFn> {
  const mod = await import('@tauri-apps/api/event');
  return mod.listen<T>(event, handler);
}

function createAbortError(): Error {
  const err = new Error('The operation was aborted');
  err.name = 'AbortError';
  return err;
}

/**
 * Default zero-overhead in-process desktop transport wrapping Tauri v2 `invoke` and `listen`.
 * Preserves 100% behavior parity with direct Tauri IPC while conforming to `KeelTransport`.
 */
export function createTauriInProcessTransport(
  deps: TauriInProcessTransportDeps = {},
): KeelTransport {
  const checkTauri = deps.isTauriRuntime ?? isDesktopTauriRuntime;
  const invokeNative = deps.tauriInvoke ?? defaultTauriInvoke;
  const listenNative = deps.tauriListen ?? defaultTauriListen;

  const stateListeners = new Set<
    (state: TransportConnectionState, detail: TransportConnectionDetail) => void
  >();

  // Reference-counted PTY watcher dispatch so multiple components watching the same
  // session share one underlying `pty:output` / `pty:exit` / `pty:lagged` subscription set.
  const ptyWatchers = new Map<string, Set<PtyWatchHandlers>>();
  let sharedPtyUnlisten: (() => void) | null = null;
  let sharedPtySetupPromise: Promise<void> | null = null;

  const ensureSharedPtyListeners = async (): Promise<void> => {
    if (sharedPtyUnlisten) return;
    if (sharedPtySetupPromise) return sharedPtySetupPromise;
    sharedPtySetupPromise = (async () => {
      const registered: TransportUnlistenFn[] = [];
      try {
        registered.push(
          await listenNative<PtyOutputEvent>('pty:output', (ev) => {
            const set = ptyWatchers.get(ev.payload.sessionKey);
            if (!set) return;
            for (const h of set) {
              try {
                h.onOutput(ev.payload.data);
              } catch {
                // Isolate individual watcher failures
              }
            }
          }),
        );
        registered.push(
          await listenNative<PtyExitEvent>('pty:exit', (ev) => {
            const set = ptyWatchers.get(ev.payload.sessionKey);
            if (!set) return;
            for (const h of set) {
              try {
                h.onExit?.(ev.payload.exitCode);
              } catch {
                // Isolate individual watcher failures
              }
            }
          }),
        );
        registered.push(
          await listenNative<PtyLaggedEvent>('pty:lagged', (ev) => {
            const set = ptyWatchers.get(ev.payload.sessionKey);
            if (!set) return;
            for (const h of set) {
              try {
                h.onLagged?.(ev.payload);
              } catch {
                // Isolate individual watcher failures
              }
            }
          }),
        );
      } catch (err) {
        for (const fn of registered) {
          try {
            fn();
          } catch {
            // Best-effort cleanup of partial registrations
          }
        }
        throw err;
      }
      sharedPtyUnlisten = () => {
        for (const fn of registered) {
          try {
            fn();
          } catch {
            // Best-effort unlisten
          }
        }
      };
      if (ptyWatchers.size === 0) {
        sharedPtyUnlisten();
        sharedPtyUnlisten = null;
      }
    })().finally(() => {
      sharedPtySetupPromise = null;
    });
    return sharedPtySetupPromise;
  };

  const maybeTearDownSharedPtyListeners = () => {
    if (ptyWatchers.size === 0 && sharedPtyUnlisten) {
      const cleanup = sharedPtyUnlisten;
      sharedPtyUnlisten = null;
      cleanup();
    }
  };

  const getConnectionState = (): TransportConnectionState =>
    checkTauri() ? 'connected' : 'disconnected';

  const getDetail = (): TransportConnectionDetail => ({
    kind: 'tauri-in-process',
    attempt: 0,
    lastSeq: 0,
    lastError: null,
    connectedAt: checkTauri() ? 0 : null,
  });

  return {
    kind: 'tauri-in-process',

    async call<T>(
      method: string,
      params?: Record<string, unknown>,
      opts?: TransportCallOptions,
    ): Promise<T> {
      const signal = opts?.signal;
      if (signal?.aborted) {
        throw createAbortError();
      }
      if (!signal) {
        return invokeNative<T>(method, params);
      }
      return new Promise<T>((resolve, reject) => {
        const onAbort = () => reject(createAbortError());
        signal.addEventListener('abort', onAbort, { once: true });
        invokeNative<T>(method, params).then(
          (value) => {
            signal.removeEventListener('abort', onAbort);
            if (!signal.aborted) resolve(value);
          },
          (err) => {
            signal.removeEventListener('abort', onAbort);
            if (!signal.aborted) reject(err);
          },
        );
      });
    },

    async subscribe<T = unknown>(
      event: string,
      handler: (payload: T) => void,
    ): Promise<TransportUnlistenFn> {
      return listenNative<T>(event, (ev) => handler(ev.payload));
    },

    async watchPty(
      sessionKey: string,
      on: PtyWatchHandlers,
    ): Promise<TransportUnlistenFn> {
      let set = ptyWatchers.get(sessionKey);
      if (!set) {
        set = new Set();
        ptyWatchers.set(sessionKey, set);
      }
      set.add(on);
      try {
        await ensureSharedPtyListeners();
      } catch (err) {
        set.delete(on);
        if (set.size === 0) ptyWatchers.delete(sessionKey);
        throw err;
      }
      let active = true;
      return () => {
        if (!active) return;
        active = false;
        const cur = ptyWatchers.get(sessionKey);
        if (cur) {
          cur.delete(on);
          if (cur.size === 0) {
            ptyWatchers.delete(sessionKey);
          }
        }
        maybeTearDownSharedPtyListeners();
      };
    },

    getConnectionState,

    onConnectionStateChange(listener): TransportUnlistenFn {
      stateListeners.add(listener);
      // Emit current snapshot on next microtask only if state transitions occur; keep subscription pure
      void getDetail;
      return () => {
        stateListeners.delete(listener);
      };
    },

    destroy() {
      ptyWatchers.clear();
      maybeTearDownSharedPtyListeners();
      stateListeners.clear();
    },
  };
}

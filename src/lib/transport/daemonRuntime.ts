import {
  createDaemonHttpWsTransport,
  type DaemonHttpWsTransport,
  type DaemonTransportOptions,
} from './daemonHttpWsTransport.ts';
import {
  HostCapabilityUnavailableError,
  createHostShellBridge,
} from './hostCapabilities.ts';
import { createTauriInProcessTransport } from './tauriInProcessTransport.ts';
import type {
  DaemonRuntimeSnapshot,
  HostDaemonStatus,
  HostShellBridge,
  KeelTransport,
  PtyWatchHandlers,
  ReplayGapEvent,
  TransportCallOptions,
  TransportConnectionDetail,
  TransportConnectionState,
  TransportKind,
  TransportUnlistenFn,
} from './types.ts';

export const HOST_DAEMON_STATE_CHANGED_EVENT = 'host:daemon_state_changed';
export const DEFAULT_DAEMON_ENSURE_TIMEOUT_MS = 8_000;

/**
 * Events emitted directly by the thin desktop Tauri host shell (`keel-desktop`) rather than
 * by `keeld` over `/api/v1/ws`. Keeping them routed to the native Tauri listener ensures tray
 * navigation, updater download progress, self-debug sandbox logs, and daemon supervisor
 * notifications continue working seamlessly while control-plane events flow over WS.
 */
export const HOST_ONLY_EVENTS: ReadonlySet<string> = new Set([
  HOST_DAEMON_STATE_CHANGED_EVENT,
  'updater:progress',
  'tray:focus_thread',
  'tray:new_thread',
  'tray:check_update',
  'tray:pending_focus',
  'keel-self-debug-status',
  'keel-self-debug-log',
  'keel:auth_deep_link',
]);

export function isHostOnlyEvent(event: string): boolean {
  return HOST_ONLY_EVENTS.has(event);
}

export interface DaemonRuntimeOptions {
  /** Fallback in-process Tauri transport used in embedded mode and for host-only events. */
  fallbackTransport?: KeelTransport;
  /** HostShellBridge getter (defaults to the active bridge). */
  getHostBridge?: () => HostShellBridge;
  /** Optional custom factory for `DaemonHttpWsTransport` (used by unit tests). */
  createDaemonTransport?: (opts: DaemonTransportOptions) => DaemonHttpWsTransport;
  /** Optional base options forwarded to `createDaemonHttpWsTransport`. */
  daemonTransportBaseOptions?: Partial<
    Omit<DaemonTransportOptions, 'baseUrl' | 'wsUrl' | 'token'>
  >;
  /** Optional listener override for `host:daemon_state_changed` (defaults to fallbackTransport.subscribe). */
  listenHostDaemonState?: (
    handler: (status: HostDaemonStatus) => void,
  ) => Promise<TransportUnlistenFn>;
  /** Timeout for startup `host_daemon_ensure` call before graceful embedded fallback. */
  ensureTimeoutMs?: number;
  /** Injectable clock and timers for deterministic tests. */
  now?: () => number;
  setTimeoutImpl?: typeof setTimeout;
  clearTimeoutImpl?: typeof clearTimeout;
}

export interface DaemonRuntime {
  /** Switchable proxy transport that preserves all event & PTY subscriptions across hot-swaps. */
  readonly transport: KeelTransport;
  /** Idempotent startup bootstrap: subscribes to `host:daemon_state_changed` and calls `host_daemon_ensure()`. */
  initialize(): Promise<DaemonRuntimeSnapshot>;
  /** Queries `host_daemon_status()` and synchronizes runtime state (swallowing errors cleanly). */
  refreshStatus(): Promise<HostDaemonStatus | null>;
  /** Requests `host_daemon_ensure()` and synchronizes runtime state (propagating errors to caller). */
  requestEnsure(): Promise<HostDaemonStatus>;
  /** Requests `host_daemon_status()` and synchronizes runtime state (propagating errors to caller). */
  requestStatus(): Promise<HostDaemonStatus>;
  /** Requests `host_daemon_drain_restart({ force })` and synchronizes runtime state immediately. */
  requestDrainRestart(force?: boolean): Promise<HostDaemonStatus>;
  /** Requests `host_daemon_stop({ force })` and cleanly tears down any active daemon transport. */
  requestStop(force?: boolean): Promise<void>;
  /** Applies an incoming `HostDaemonStatus` snapshot (from ensure/status/event) and hot-swaps if endpoint changed. */
  applyDaemonStatus(rawStatus: HostDaemonStatus | null | undefined): Promise<DaemonRuntimeSnapshot>;
  /** Records bootstrap completion for the 10s cold-start anti-storm window on the active daemon transport. */
  markBootstrapCompleted(nowMs?: number): void;
  /** Triggers a wake probe on the active daemon transport (if any). */
  triggerWakeProbe(): void;
  /** Returns an immutable, referentially stable (token-redacted) snapshot for React `useSyncExternalStore`. */
  getSnapshot(): DaemonRuntimeSnapshot;
  /** Subscribes to `DaemonRuntimeSnapshot` transitions. */
  subscribeSnapshot(listener: () => void): TransportUnlistenFn;
  /** Resets runtime state back to embedded fallback (primarily for test isolation). */
  reset(): void;
  /** Permanently destroys daemon transport and host event listeners. */
  destroy(): void;
}

interface ControlEventSubEntry {
  id: number;
  event: string;
  handler: (payload: unknown) => void;
  active: boolean;
  boundGen: number;
  bindingGen: number | null;
  backendUnlisten: TransportUnlistenFn | null;
}

interface PtySubEntry {
  id: number;
  sessionKey: string;
  handlers: PtyWatchHandlers;
  active: boolean;
  boundGen: number;
  bindingGen: number | null;
  backendUnlisten: TransportUnlistenFn | null;
}

function safeNonNegInt(value: unknown, fallback = 0): number {
  if (typeof value === 'number' && Number.isFinite(value) && value >= 0) {
    return Math.floor(value);
  }
  return fallback;
}

function cleanOptionalString(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export function normalizeHostDaemonStatus(
  raw: HostDaemonStatus | null | undefined,
): HostDaemonStatus {
  if (!raw || typeof raw !== 'object') {
    return {
      mode: 'embedded',
      running: false,
      pid: null,
      version: '',
      protocolVersion: 1,
      httpBaseUrl: null,
      wsUrl: null,
      authToken: null,
      draining: false,
      pendingUpgradeVersion: null,
      activeTurns: 0,
      activePtys: 0,
      latestSeq: 0,
      socketPath: null,
    };
  }
  const mode: 'daemon' | 'embedded' = raw.mode === 'daemon' ? 'daemon' : 'embedded';
  const pid =
    typeof raw.pid === 'number' && Number.isFinite(raw.pid) && raw.pid > 0
      ? Math.floor(raw.pid)
      : null;
  return {
    mode,
    running: Boolean(raw.running),
    pid,
    version: typeof raw.version === 'string' ? raw.version : '',
    protocolVersion: safeNonNegInt(raw.protocolVersion, 1),
    httpBaseUrl: cleanOptionalString(raw.httpBaseUrl),
    wsUrl: cleanOptionalString(raw.wsUrl),
    authToken: cleanOptionalString(raw.authToken),
    draining: Boolean(raw.draining),
    pendingUpgradeVersion: cleanOptionalString(raw.pendingUpgradeVersion),
    activeTurns: safeNonNegInt(raw.activeTurns, 0),
    activePtys: safeNonNegInt(raw.activePtys, 0),
    latestSeq: safeNonNegInt(raw.latestSeq, 0),
    socketPath: cleanOptionalString(raw.socketPath),
  };
}

/**
 * Strips the sensitive `authToken` before exposing `HostDaemonStatus` to React state,
 * DevTools, or UI diagnostic snapshots.
 */
function redactDaemonStatusForSnapshot(
  status: HostDaemonStatus | null,
): HostDaemonStatus | null {
  if (!status) return null;
  if (status.authToken === null) return status;
  return { ...status, authToken: null };
}

export function isActivatableDaemonStatus(status: HostDaemonStatus): boolean {
  return (
    status.mode === 'daemon' &&
    status.running &&
    Boolean(status.httpBaseUrl) &&
    Boolean(status.wsUrl) &&
    Boolean(status.authToken)
  );
}

export function buildDaemonEndpointKey(status: HostDaemonStatus): string | null {
  if (!isActivatableDaemonStatus(status)) return null;
  const pidPart = status.pid != null ? String(status.pid) : 'nopid';
  const httpPart = (status.httpBaseUrl ?? '').replace(/\/+$/, '');
  const wsPart = (status.wsUrl ?? '').replace(/\/+$/, '');
  const tokenPart = status.authToken ?? '';
  return `${pidPart}|${httpPart}|${wsPart}|${tokenPart}`;
}

function sameDaemonStatus(a: HostDaemonStatus | null, b: HostDaemonStatus | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.mode === b.mode &&
    a.running === b.running &&
    (a.pid ?? null) === (b.pid ?? null) &&
    a.version === b.version &&
    a.protocolVersion === b.protocolVersion &&
    (a.httpBaseUrl ?? null) === (b.httpBaseUrl ?? null) &&
    (a.wsUrl ?? null) === (b.wsUrl ?? null) &&
    (a.authToken ?? null) === (b.authToken ?? null) &&
    a.draining === b.draining &&
    (a.pendingUpgradeVersion ?? null) === (b.pendingUpgradeVersion ?? null) &&
    a.activeTurns === b.activeTurns &&
    a.activePtys === b.activePtys &&
    a.latestSeq === b.latestSeq &&
    (a.socketPath ?? null) === (b.socketPath ?? null)
  );
}

function sameSnapshot(a: DaemonRuntimeSnapshot, b: DaemonRuntimeSnapshot): boolean {
  return (
    a.initialized === b.initialized &&
    a.initializing === b.initializing &&
    a.mode === b.mode &&
    a.activeTransportKind === b.activeTransportKind &&
    a.connectionState === b.connectionState &&
    a.reconnecting === b.reconnecting &&
    a.draining === b.draining &&
    a.pendingUpgradeVersion === b.pendingUpgradeVersion &&
    a.activeTurns === b.activeTurns &&
    a.activePtys === b.activePtys &&
    a.lastError === b.lastError &&
    a.lastSwitchAt === b.lastSwitchAt &&
    a.generation === b.generation &&
    sameDaemonStatus(a.daemonStatus, b.daemonStatus)
  );
}

function safeCallUnlisten(fn: TransportUnlistenFn | null | undefined): void {
  if (!fn) return;
  try {
    fn();
  } catch {
    // Ignore cleanup errors on stale listeners
  }
}

export function createDaemonRuntime(options: DaemonRuntimeOptions = {}): DaemonRuntime {
  const fallbackTransport: KeelTransport =
    options.fallbackTransport ?? createTauriInProcessTransport();
  const resolveHostBridge =
    options.getHostBridge ?? (() => createHostShellBridge());
  const daemonFactory =
    options.createDaemonTransport ?? createDaemonHttpWsTransport;
  const ensureTimeoutMs =
    options.ensureTimeoutMs ?? DEFAULT_DAEMON_ENSURE_TIMEOUT_MS;
  const nowFn = options.now ?? (() => Date.now());
  const setTimer = options.setTimeoutImpl ?? globalThis.setTimeout.bind(globalThis);
  const clearTimer =
    options.clearTimeoutImpl ?? globalThis.clearTimeout.bind(globalThis);

  let currentBackend: KeelTransport = fallbackTransport;
  let activeDaemonTransport: DaemonHttpWsTransport | null = null;
  let activeEndpointKey: string | null = null;
  let daemonDesired = false;
  let hasActivatedDaemonSession = false;
  let swapGen = 0;
  let resetEpoch = 0;
  let nextSubId = 1;
  let destroyed = false;
  let initialized = false;
  let initializing = false;
  let initPromise: Promise<DaemonRuntimeSnapshot> | null = null;
  let pendingApplyPromise: Promise<DaemonRuntimeSnapshot> | null = null;
  let hostEventUnlisten: TransportUnlistenFn | null = null;
  let backendStateUnlisten: TransportUnlistenFn | null = null;
  let backendReplayGapUnlisten: TransportUnlistenFn | null = null;
  let lastBootstrapAt: number | null = null;
  let receivedHostEventCount = 0;

  let currentDaemonStatus: HostDaemonStatus | null = null;
  let currentConnectionState: TransportConnectionState =
    fallbackTransport.getConnectionState();
  let lastError: string | null = null;
  let lastSwitchAt: number | null = null;

  const controlEventSubs = new Map<number, ControlEventSubEntry>();
  const ptySubs = new Map<number, PtySubEntry>();
  const connectionListeners = new Set<
    (state: TransportConnectionState, detail: TransportConnectionDetail) => void
  >();
  const replayGapListeners = new Set<(event: ReplayGapEvent) => void>();
  const snapshotListeners = new Set<() => void>();

  const buildSnapshot = (): DaemonRuntimeSnapshot => {
    const mode: 'daemon' | 'embedded' =
      activeDaemonTransport !== null || daemonDesired ? 'daemon' : 'embedded';
    const isTransientDaemonOutage =
      mode === 'daemon' && activeDaemonTransport === null;
    const effectiveConnectionState: TransportConnectionState = isTransientDaemonOutage
      ? 'reconnecting'
      : currentConnectionState;
    const reconnecting =
      mode === 'daemon' &&
      (isTransientDaemonOutage ||
        effectiveConnectionState === 'reconnecting' ||
        effectiveConnectionState === 'disconnected');
    return {
      initialized,
      initializing,
      mode,
      activeTransportKind: currentBackend.kind,
      connectionState: effectiveConnectionState,
      reconnecting,
      draining: Boolean(currentDaemonStatus?.draining),
      pendingUpgradeVersion: currentDaemonStatus?.pendingUpgradeVersion ?? null,
      activeTurns: currentDaemonStatus?.activeTurns ?? 0,
      activePtys: currentDaemonStatus?.activePtys ?? 0,
      daemonStatus: redactDaemonStatusForSnapshot(currentDaemonStatus),
      lastError,
      lastSwitchAt,
      generation: swapGen,
    };
  };

  let snapshot: DaemonRuntimeSnapshot = buildSnapshot();

  const publishSnapshot = () => {
    const next = buildSnapshot();
    if (sameSnapshot(snapshot, next)) return;
    snapshot = next;
    for (const listener of Array.from(snapshotListeners)) {
      try {
        listener();
      } catch {
        // Isolate subscriber exceptions
      }
    }
  };

  const emitConnectionChange = (
    st: TransportConnectionState,
    detail: TransportConnectionDetail,
  ) => {
    currentConnectionState = st;
    if (detail.lastError !== undefined) {
      lastError = detail.lastError;
    }
    publishSnapshot();
    for (const listener of Array.from(connectionListeners)) {
      try {
        listener(st, detail);
      } catch {
        // Isolate listener exceptions
      }
    }
  };

  const emitReplayGap = (info: ReplayGapEvent) => {
    for (const listener of Array.from(replayGapListeners)) {
      try {
        listener(info);
      } catch {
        // Isolate listener exceptions
      }
    }
    for (const entry of Array.from(controlEventSubs.values())) {
      if (entry.active && entry.event === 'transport:replay_gap') {
        try {
          entry.handler(info);
        } catch {
          // Isolate handler exceptions
        }
      }
    }
  };

  const bindControlEventSub = async (
    entry: ControlEventSubEntry,
    backend: KeelTransport,
    gen: number,
  ): Promise<void> => {
    if (
      !entry.active ||
      entry.backendUnlisten !== null ||
      entry.bindingGen === gen ||
      gen !== swapGen ||
      destroyed
    ) {
      return;
    }
    entry.bindingGen = gen;
    try {
      const unlisten = await backend.subscribe(entry.event, entry.handler);
      if (
        !entry.active ||
        gen !== swapGen ||
        destroyed ||
        entry.backendUnlisten !== null
      ) {
        safeCallUnlisten(unlisten);
        return;
      }
      entry.boundGen = gen;
      entry.backendUnlisten = unlisten;
    } catch {
      // Best-effort subscription; next swap or reconnect will re-attempt
    } finally {
      if (entry.bindingGen === gen) {
        entry.bindingGen = null;
      }
    }
  };

  const bindPtySub = async (
    entry: PtySubEntry,
    backend: KeelTransport,
    gen: number,
  ): Promise<void> => {
    if (
      !entry.active ||
      entry.backendUnlisten !== null ||
      entry.bindingGen === gen ||
      gen !== swapGen ||
      destroyed
    ) {
      return;
    }
    entry.bindingGen = gen;
    try {
      const unlisten = await backend.watchPty(entry.sessionKey, entry.handlers);
      if (
        !entry.active ||
        gen !== swapGen ||
        destroyed ||
        entry.backendUnlisten !== null
      ) {
        safeCallUnlisten(unlisten);
        return;
      }
      entry.boundGen = gen;
      entry.backendUnlisten = unlisten;
    } catch {
      // Best-effort PTY watch; next swap or reconnect will re-attempt
    } finally {
      if (entry.bindingGen === gen) {
        entry.bindingGen = null;
      }
    }
  };

  const bindUnboundSubscriptions = async (gen: number): Promise<void> => {
    const tasks: Promise<void>[] = [];
    for (const entry of Array.from(controlEventSubs.values())) {
      if (entry.active && entry.backendUnlisten === null) {
        tasks.push(bindControlEventSub(entry, currentBackend, gen));
      }
    }
    for (const entry of Array.from(ptySubs.values())) {
      if (entry.active && entry.backendUnlisten === null) {
        tasks.push(bindPtySub(entry, currentBackend, gen));
      }
    }
    if (tasks.length > 0) {
      await Promise.all(tasks);
    }
  };

  const detachBackendLifecycleListeners = () => {
    safeCallUnlisten(backendStateUnlisten);
    backendStateUnlisten = null;
    safeCallUnlisten(backendReplayGapUnlisten);
    backendReplayGapUnlisten = null;
  };

  const attachBackendLifecycleListeners = (
    backend: KeelTransport,
    gen: number,
    opts?: { emitHotSwapReplayGapOnConnect?: boolean; hotSwapLatestSeq?: number },
  ) => {
    detachBackendLifecycleListeners();
    let hotSwapReplayPending = Boolean(opts?.emitHotSwapReplayGapOnConnect);

    backendStateUnlisten = backend.onConnectionStateChange((st, detail) => {
      if (gen !== swapGen || destroyed) return;
      emitConnectionChange(st, detail);
      if (st === 'connected' && hotSwapReplayPending) {
        hotSwapReplayPending = false;
        emitReplayGap({
          expectedSeq: 0,
          latestSeq: opts?.hotSwapLatestSeq ?? detail.lastSeq,
          reason: 'daemon_hot_swap',
        });
      }
    });

    if (backend.onReplayGap) {
      backendReplayGapUnlisten = backend.onReplayGap((ev) => {
        if (gen !== swapGen || destroyed) return;
        // Forward strictly to replayGapListeners; `daemonHttpWsTransport` already
        // dispatches `'transport:replay_gap'` to its event subscribers directly.
        for (const listener of Array.from(replayGapListeners)) {
          try {
            listener(ev);
          } catch {
            // Isolate listener errors
          }
        }
      });
    }
  };

  // Wire initial fallback backend listeners
  attachBackendLifecycleListeners(fallbackTransport, swapGen);

  const swapBackend = async (
    nextBackend: KeelTransport,
    nextDaemonTransport: DaemonHttpWsTransport | null,
    nextEndpointKey: string | null,
    opts: {
      isHotSwap: boolean;
      targetStatus: HostDaemonStatus | null;
      transientOutage?: boolean;
    },
  ): Promise<void> => {
    const gen = ++swapGen;
    const prevBackend = currentBackend;
    const prevDaemon = activeDaemonTransport;

    // Detach old backend listeners BEFORE rebinding to avoid duplicate delivery
    const oldUnlistens: TransportUnlistenFn[] = [];
    for (const entry of controlEventSubs.values()) {
      entry.bindingGen = null;
      if (entry.backendUnlisten) {
        oldUnlistens.push(entry.backendUnlisten);
        entry.backendUnlisten = null;
      }
    }
    for (const entry of ptySubs.values()) {
      entry.bindingGen = null;
      if (entry.backendUnlisten) {
        oldUnlistens.push(entry.backendUnlisten);
        entry.backendUnlisten = null;
      }
    }
    for (const fn of oldUnlistens) {
      safeCallUnlisten(fn);
    }

    // Tear down superseded daemon transport immediately so stale sockets close before new handshake
    if (prevDaemon && prevDaemon !== nextDaemonTransport) {
      try {
        prevDaemon.destroy();
      } catch {
        // Ignore teardown errors on superseded daemon transport
      }
    } else if (prevBackend !== fallbackTransport && prevBackend !== nextBackend) {
      try {
        prevBackend.destroy?.();
      } catch {
        // Ignore teardown errors
      }
    }

    currentBackend = nextBackend;
    activeDaemonTransport = nextDaemonTransport;
    activeEndpointKey = nextEndpointKey;
    lastSwitchAt = nowFn();

    attachBackendLifecycleListeners(nextBackend, gen, {
      emitHotSwapReplayGapOnConnect: opts.isHotSwap && nextDaemonTransport !== null,
      hotSwapLatestSeq: opts.targetStatus?.latestSeq,
    });

    if (nextDaemonTransport && lastBootstrapAt !== null && !opts.isHotSwap) {
      nextDaemonTransport.markBootstrapCompleted(lastBootstrapAt);
    }

    // During a transient daemon outage (`mode: 'daemon', running: false`), keep subscriptions
    // registered in memory without binding them to embedded fallback until the new PID arrives.
    if (!opts.transientOutage) {
      const rebindTasks: Promise<void>[] = [];
      for (const entry of Array.from(controlEventSubs.values())) {
        if (entry.active) {
          rebindTasks.push(bindControlEventSub(entry, nextBackend, gen));
        }
      }
      for (const entry of Array.from(ptySubs.values())) {
        if (entry.active) {
          rebindTasks.push(bindPtySub(entry, nextBackend, gen));
        }
      }
      await Promise.all(rebindTasks);
    }

    if (gen !== swapGen || destroyed) {
      if (nextDaemonTransport && nextDaemonTransport !== activeDaemonTransport) {
        try {
          nextDaemonTransport.destroy();
        } catch {
          // Ignore cleanup errors
        }
      }
      return;
    }

    if (nextDaemonTransport) {
      // Initiate WS connect BEFORE publishing snapshot so `connectionState` starts at
      // `'connecting'` rather than flashing a spurious `'disconnected'` reconnect pill.
      void nextDaemonTransport.connect().catch(() => {
        // Reconnect state machine inside daemonHttpWsTransport handles retries & snapshot updates
      });
      currentConnectionState = nextDaemonTransport.getConnectionState();
    } else {
      currentConnectionState = opts.transientOutage
        ? 'reconnecting'
        : nextBackend.getConnectionState();
    }

    publishSnapshot();
  };

  const applyDaemonStatusInner = async (
    rawStatus: HostDaemonStatus | null | undefined,
  ): Promise<DaemonRuntimeSnapshot> => {
    if (destroyed) return snapshot;
    const status = normalizeHostDaemonStatus(rawStatus);

    if (status.mode === 'daemon') {
      const nextEndpointKey = buildDaemonEndpointKey(status);
      if (nextEndpointKey && status.httpBaseUrl && status.wsUrl && status.authToken) {
        if (activeDaemonTransport !== null && activeEndpointKey === nextEndpointKey) {
          // Same daemon instance & credentials (e.g., draining flag or activeTurns updated):
          // update snapshot in place without tearing down the live WebSocket connection.
          currentDaemonStatus = status;
          daemonDesired = true;
          publishSnapshot();
          return snapshot;
        }

        // Validate URLs & construct next daemon transport BEFORE mutating closure state
        // so malformed/non-loopback URLs never leave dirty `mode: 'daemon'` state behind.
        let nextDaemon: DaemonHttpWsTransport;
        try {
          nextDaemon = daemonFactory({
            ...(options.daemonTransportBaseOptions ?? {}),
            baseUrl: status.httpBaseUrl,
            wsUrl: status.wsUrl,
            token: status.authToken,
            autoConnectOnSubscribe: false,
          });
        } catch (err) {
          lastError = err instanceof Error ? err.message : String(err);
          publishSnapshot();
          return snapshot;
        }

        const isHotSwap =
          activeDaemonTransport !== null || hasActivatedDaemonSession || daemonDesired;
        currentDaemonStatus = status;
        daemonDesired = true;
        hasActivatedDaemonSession = true;
        lastError = null;

        await swapBackend(nextDaemon, nextDaemon, nextEndpointKey, {
          isHotSwap,
          targetStatus: status,
        });
        return snapshot;
      }

      // Transient daemon restart / outage (`mode: 'daemon', running: false` or endpoint pending):
      // tear down stale WS, keep `mode: 'daemon'` + `reconnecting: true` so the calm reconnect
      // capsule stays visible and the next PID still triggers `daemon_hot_swap` replay recovery.
      currentDaemonStatus = status;
      daemonDesired = true;
      if (activeDaemonTransport !== null) {
        await swapBackend(fallbackTransport, null, null, {
          isHotSwap: false,
          targetStatus: status,
          transientOutage: true,
        });
      } else {
        currentConnectionState = 'reconnecting';
        publishSnapshot();
      }
      return snapshot;
    }

    // Explicit `mode: 'embedded'` -> switch cleanly to in-process Tauri transport
    currentDaemonStatus = status;
    daemonDesired = false;
    hasActivatedDaemonSession = false;
    if (activeDaemonTransport !== null || currentBackend !== fallbackTransport) {
      await swapBackend(fallbackTransport, null, null, {
        isHotSwap: false,
        targetStatus: status,
      });
    } else {
      const gen = swapGen;
      await bindUnboundSubscriptions(gen);
      if (gen !== swapGen || destroyed) return snapshot;
      currentConnectionState = fallbackTransport.getConnectionState();
      publishSnapshot();
    }
    return snapshot;
  };

  const applyDaemonStatus = (
    rawStatus: HostDaemonStatus | null | undefined,
  ): Promise<DaemonRuntimeSnapshot> => {
    const epoch = resetEpoch;
    const prev = pendingApplyPromise;
    const run = (prev ? prev.catch(() => {}) : Promise.resolve()).then(() => {
      if (destroyed || epoch !== resetEpoch) return snapshot;
      return applyDaemonStatusInner(rawStatus);
    });
    const tracked = run.finally(() => {
      if (pendingApplyPromise === tracked) {
        pendingApplyPromise = null;
      }
    });
    pendingApplyPromise = tracked;
    return tracked;
  };

  const waitForPendingApply = async (): Promise<void> => {
    while (pendingApplyPromise && !destroyed) {
      const current = pendingApplyPromise;
      await current.catch(() => {});
      if (pendingApplyPromise === current) {
        break;
      }
    }
  };

  const subscribeHostDaemonState = async (): Promise<void> => {
    if (hostEventUnlisten || destroyed) return;
    const onStateChanged = (payload: HostDaemonStatus) => {
      if (destroyed || !payload || typeof payload !== 'object') return;
      receivedHostEventCount += 1;
      void applyDaemonStatus(payload).catch((err) => {
        if (destroyed) return;
        lastError = err instanceof Error ? err.message : String(err);
        publishSnapshot();
      });
    };
    try {
      const unlisten = options.listenHostDaemonState
        ? await options.listenHostDaemonState(onStateChanged)
        : await fallbackTransport.subscribe<HostDaemonStatus>(
            HOST_DAEMON_STATE_CHANGED_EVENT,
            onStateChanged,
          );
      if (destroyed) {
        safeCallUnlisten(unlisten);
        return;
      }
      hostEventUnlisten = unlisten;
    } catch {
      // Non-Tauri or test runtime without host event bridge -> degrade cleanly
    }
  };

  const invokeWithTimeout = <T>(promise: Promise<T>, timeoutMs: number): Promise<T> => {
    if (!Number.isFinite(timeoutMs) || timeoutMs <= 0) return promise;
    return new Promise<T>((resolve, reject) => {
      let settled = false;
      const timer = setTimer(() => {
        if (settled) return;
        settled = true;
        reject(new Error(`host_daemon_ensure timed out after ${timeoutMs}ms`));
      }, timeoutMs);
      promise.then(
        (val) => {
          if (settled) return;
          settled = true;
          clearTimer(timer);
          resolve(val);
        },
        (err) => {
          if (settled) return;
          settled = true;
          clearTimer(timer);
          reject(err);
        },
      );
    });
  };

  const initialize = async (): Promise<DaemonRuntimeSnapshot> => {
    if (destroyed) return snapshot;
    if (initialized) return snapshot;
    if (initPromise) return initPromise;

    const hostBridge = resolveHostBridge();
    if (!hostBridge.isDesktopHost()) {
      initialized = true;
      initializing = false;
      currentConnectionState = fallbackTransport.getConnectionState();
      publishSnapshot();
      return snapshot;
    }

    initializing = true;
    publishSnapshot();

    const run = (async (): Promise<DaemonRuntimeSnapshot> => {
      const eventCountBeforeEnsure = receivedHostEventCount;
      await subscribeHostDaemonState();
      try {
        const status = await invokeWithTimeout(
          hostBridge.invokeHost<HostDaemonStatus>('host_daemon_ensure'),
          ensureTimeoutMs,
        );
        if (destroyed) return snapshot;
        await waitForPendingApply();
        if (destroyed) return snapshot;
        const normalizedEnsure = normalizeHostDaemonStatus(status);
        // Never overwrite a fresher live daemon or explicit embedded event, but DO recover if
        // an earlier transient `{ mode: 'daemon', running: false }` event arrived before `ensure` succeeded.
        if (
          receivedHostEventCount === eventCountBeforeEnsure ||
          (isActivatableDaemonStatus(normalizedEnsure) &&
            activeDaemonTransport === null &&
            daemonDesired)
        ) {
          await applyDaemonStatus(normalizedEnsure);
        }
      } catch (err) {
        if (destroyed) return snapshot;
        await waitForPendingApply();
        if (destroyed) return snapshot;
        if (!(err instanceof HostCapabilityUnavailableError)) {
          lastError = err instanceof Error ? err.message : String(err);
        }
        // Only fall back to embedded if no fresher `host:daemon_state_changed` event already took over
        if (receivedHostEventCount === eventCountBeforeEnsure) {
          daemonDesired = false;
          hasActivatedDaemonSession = false;
          if (activeDaemonTransport !== null || currentBackend !== fallbackTransport) {
            await swapBackend(fallbackTransport, null, null, {
              isHotSwap: false,
              targetStatus: null,
            });
          } else {
            currentConnectionState = fallbackTransport.getConnectionState();
          }
        }
      } finally {
        await waitForPendingApply();
        initialized = true;
        initializing = false;
        if (!destroyed) {
          // Bind any control/PTY subscriptions registered while `initialize()` was in flight
          // whenever a usable backend is active (both daemon and embedded modes).
          if (!(daemonDesired && activeDaemonTransport === null)) {
            await bindUnboundSubscriptions(swapGen);
          }
          publishSnapshot();
        }
      }
      return snapshot;
    })().finally(() => {
      if (initPromise === run) {
        initPromise = null;
      }
    });

    initPromise = run;
    return run;
  };

  const requestStatus = async (): Promise<HostDaemonStatus> => {
    const hostBridge = resolveHostBridge();
    const raw = await hostBridge.invokeHost<HostDaemonStatus>('host_daemon_status');
    const normalized = normalizeHostDaemonStatus(raw);
    await applyDaemonStatus(normalized);
    return redactDaemonStatusForSnapshot(normalized)!;
  };

  const requestEnsure = async (): Promise<HostDaemonStatus> => {
    const hostBridge = resolveHostBridge();
    const raw = await hostBridge.invokeHost<HostDaemonStatus>('host_daemon_ensure');
    const normalized = normalizeHostDaemonStatus(raw);
    await applyDaemonStatus(normalized);
    return redactDaemonStatusForSnapshot(normalized)!;
  };

  const refreshStatus = async (): Promise<HostDaemonStatus | null> => {
    if (destroyed) return redactDaemonStatusForSnapshot(currentDaemonStatus);
    const hostBridge = resolveHostBridge();
    if (!hostBridge.isDesktopHost()) {
      return redactDaemonStatusForSnapshot(currentDaemonStatus);
    }
    try {
      await requestStatus();
      return redactDaemonStatusForSnapshot(currentDaemonStatus);
    } catch (err) {
      if (err instanceof HostCapabilityUnavailableError) {
        return redactDaemonStatusForSnapshot(currentDaemonStatus);
      }
      lastError = err instanceof Error ? err.message : String(err);
      publishSnapshot();
      return redactDaemonStatusForSnapshot(currentDaemonStatus);
    }
  };

  const requestDrainRestart = async (force = false): Promise<HostDaemonStatus> => {
    const hostBridge = resolveHostBridge();
    const raw = await hostBridge.invokeHost<HostDaemonStatus>(
      'host_daemon_drain_restart',
      { force: Boolean(force) },
    );
    const normalized = normalizeHostDaemonStatus(raw);
    await applyDaemonStatus(normalized);
    return redactDaemonStatusForSnapshot(normalized)!;
  };

  const requestStop = async (force = false): Promise<void> => {
    const hostBridge = resolveHostBridge();
    const eventsBeforeStop = receivedHostEventCount;
    await hostBridge.invokeHost<void>('host_daemon_stop', { force: Boolean(force) });
    await waitForPendingApply();
    if (destroyed) return;
    // If the host did not emit a fresher `host:daemon_state_changed` event during stop,
    // converge through the serialized `applyDaemonStatus` queue with cleared endpoint fields.
    if (receivedHostEventCount === eventsBeforeStop) {
      const stoppedStatus: HostDaemonStatus = currentDaemonStatus
        ? {
            ...currentDaemonStatus,
            running: false,
            pid: null,
            httpBaseUrl: null,
            wsUrl: null,
            authToken: null,
            draining: false,
            pendingUpgradeVersion: null,
            activeTurns: 0,
            activePtys: 0,
          }
        : normalizeHostDaemonStatus(null);
      await applyDaemonStatus(stoppedStatus);
    }
  };

  const transport: KeelTransport = {
    get kind(): TransportKind {
      return currentBackend.kind;
    },

    async call<T>(
      method: string,
      params?: Record<string, unknown>,
      opts?: TransportCallOptions,
    ): Promise<T> {
      // Ensure desktop startup initialization resolves before dispatching the first
      // control-plane RPC so early sibling effects never hit embedded Tauri prematurely.
      if (!initialized && !destroyed && resolveHostBridge().isDesktopHost()) {
        await initialize().catch(() => {});
      }
      if (daemonDesired && activeDaemonTransport === null) {
        throw new Error('Local keeld daemon is reconnecting');
      }
      return currentBackend.call<T>(method, params, opts);
    },

    async subscribe<T = unknown>(
      event: string,
      handler: (payload: T) => void,
    ): Promise<TransportUnlistenFn> {
      if (destroyed) return () => {};
      if (isHostOnlyEvent(event)) {
        return fallbackTransport.subscribe<T>(event, handler);
      }
      const id = nextSubId++;
      const entry: ControlEventSubEntry = {
        id,
        event,
        handler: (payload: unknown) => handler(payload as T),
        active: true,
        boundGen: swapGen,
        bindingGen: null,
        backendUnlisten: null,
      };
      controlEventSubs.set(id, entry);
      // Defer binding only while no daemon transport is active yet during startup or transient outage;
      // once a daemon transport is active, bind immediately (with `bindingGen` idempotency guard).
      const shouldDeferBind =
        activeDaemonTransport === null && (initializing || daemonDesired);
      if (!shouldDeferBind) {
        await bindControlEventSub(entry, currentBackend, swapGen);
      }
      return () => {
        if (!entry.active) return;
        entry.active = false;
        entry.bindingGen = null;
        controlEventSubs.delete(id);
        const fn = entry.backendUnlisten;
        entry.backendUnlisten = null;
        safeCallUnlisten(fn);
      };
    },

    async watchPty(
      sessionKey: string,
      on: PtyWatchHandlers,
    ): Promise<TransportUnlistenFn> {
      if (destroyed) return () => {};
      const id = nextSubId++;
      const entry: PtySubEntry = {
        id,
        sessionKey,
        handlers: on,
        active: true,
        boundGen: swapGen,
        bindingGen: null,
        backendUnlisten: null,
      };
      ptySubs.set(id, entry);
      const shouldDeferBind =
        activeDaemonTransport === null && (initializing || daemonDesired);
      if (!shouldDeferBind) {
        await bindPtySub(entry, currentBackend, swapGen);
      }
      return () => {
        if (!entry.active) return;
        entry.active = false;
        entry.bindingGen = null;
        ptySubs.delete(id);
        const fn = entry.backendUnlisten;
        entry.backendUnlisten = null;
        safeCallUnlisten(fn);
      };
    },

    getConnectionState(): TransportConnectionState {
      return snapshot.connectionState;
    },

    onConnectionStateChange(listener): TransportUnlistenFn {
      if (destroyed) return () => {};
      connectionListeners.add(listener);
      return () => {
        connectionListeners.delete(listener);
      };
    },

    onReplayGap(listener): TransportUnlistenFn {
      if (destroyed) return () => {};
      replayGapListeners.add(listener);
      return () => {
        replayGapListeners.delete(listener);
      };
    },

    async connect(): Promise<void> {
      await currentBackend.connect?.();
    },

    disconnect(): void {
      currentBackend.disconnect?.();
    },

    destroy(): void {
      destroy();
    },
  };

  const reset = () => {
    swapGen += 1;
    resetEpoch += 1;
    initPromise = null;
    pendingApplyPromise = null;
    initialized = false;
    initializing = false;
    daemonDesired = false;
    hasActivatedDaemonSession = false;
    receivedHostEventCount = 0;
    lastBootstrapAt = null;
    lastError = null;
    lastSwitchAt = null;
    currentDaemonStatus = null;

    safeCallUnlisten(hostEventUnlisten);
    hostEventUnlisten = null;

    for (const entry of controlEventSubs.values()) {
      safeCallUnlisten(entry.backendUnlisten);
      entry.backendUnlisten = null;
    }
    controlEventSubs.clear();

    for (const entry of ptySubs.values()) {
      safeCallUnlisten(entry.backendUnlisten);
      entry.backendUnlisten = null;
    }
    ptySubs.clear();

    if (activeDaemonTransport) {
      try {
        activeDaemonTransport.destroy();
      } catch {
        // Ignore teardown errors
      }
      activeDaemonTransport = null;
    }
    activeEndpointKey = null;
    currentBackend = fallbackTransport;
    currentConnectionState = fallbackTransport.getConnectionState();
    attachBackendLifecycleListeners(fallbackTransport, swapGen);
    publishSnapshot();
  };

  const destroy = () => {
    if (destroyed) return;
    destroyed = true;
    reset();
    detachBackendLifecycleListeners();
    connectionListeners.clear();
    replayGapListeners.clear();
    snapshotListeners.clear();
  };

  return {
    transport,
    initialize,
    refreshStatus,
    requestEnsure,
    requestStatus,
    requestDrainRestart,
    requestStop,
    applyDaemonStatus,
    markBootstrapCompleted(nowMs?: number) {
      const ts = nowMs ?? nowFn();
      lastBootstrapAt = ts;
      activeDaemonTransport?.markBootstrapCompleted(ts);
    },
    triggerWakeProbe() {
      activeDaemonTransport?.triggerWakeProbe();
    },
    getSnapshot: () => snapshot,
    subscribeSnapshot(listener: () => void): TransportUnlistenFn {
      if (destroyed) return () => {};
      snapshotListeners.add(listener);
      return () => {
        snapshotListeners.delete(listener);
      };
    },
    reset,
    destroy,
  };
}

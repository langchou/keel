import type {
  KeelTransport,
  PtyLaggedEvent,
  PtyWatchHandlers,
  ReplayGapEvent,
  TransportCallOptions,
  TransportConnectionDetail,
  TransportConnectionState,
  TransportUnlistenFn,
} from './types.ts';

export const DEFAULT_WS_TICKET_TIMEOUT_MS = 8_000;
export const DEFAULT_WS_CONNECT_TIMEOUT_MS = 8_000;
export const DEFAULT_RECONNECT_MIN_DELAY_MS = 500;
export const DEFAULT_RECONNECT_MAX_DELAY_MS = 15_000;
export const DEFAULT_STABLE_CONNECTION_MS = 10_000;
export const DEFAULT_HEARTBEAT_INTERVAL_MS = 25_000;
export const DEFAULT_HEARTBEAT_TIMEOUT_MS = 4_000;
export const DEFAULT_SLEEP_JUMP_MS = 35_000;
export const DEFAULT_WAKE_PROBE_IDLE_MS = 15_000;
export const DEFAULT_COLD_START_STORM_WINDOW_MS = 10_000;
export const DEFAULT_RPC_TIMEOUT_MS = 30_000;
export const DEFAULT_IDEMPOTENT_RETRY_DELAY_MS = 300;
export const DEFAULT_MAX_IDEMPOTENT_RETRIES = 1;

const READ_ONLY_RPC_PREFIXES = [
  'get_',
  'list_',
  'query_',
  'search_',
  'probe_',
  'read_',
  'load_',
  'preview_',
  'classify_',
  'inspect_',
  'git_diff_',
  'git_list_',
  'worktree_list',
  'worktree_rich_status',
  'checkpoint_list',
  'checkpoint_preview_',
  'workspace_list_',
  'workspace_search_',
  'workspace_file_symbols',
  'workspace_watch_status',
  'forge_detect_',
  'forge_get_',
  'forge_list_',
  'hooks_list_',
  'security_probe_',
  'security_get_',
  'security_classify_',
  'security_redact_',
  'security_list_',
  'account_get_',
  'account_probe_',
  'mesh_get_',
  'mesh_list_',
  'mesh_probe_',
  'mesh_disk_budget_status',
  'mesh_desktop_status',
  'p2p_status',
  'p2p_list_',
  'remote_list_',
  'ext_list',
  'ext_read_bundle',
  'pty_snapshot',
  'pty_list',
  'bot_scheduler_status',
  'export_thread_document',
  'build_annotation_revision_prompt',
];

const READ_ONLY_RPC_EXACT = new Set<string>([
  'ping',
  'host_info',
  'bootstrap_state',
  'run_self_check',
  'updater_get_state',
]);

export function isWriteRpcMethod(
  method: string,
  extraReadOnly?: ReadonlySet<string>,
): boolean {
  if (extraReadOnly?.has(method) || READ_ONLY_RPC_EXACT.has(method)) {
    return false;
  }
  for (const prefix of READ_ONLY_RPC_PREFIXES) {
    if (method.startsWith(prefix)) return false;
  }
  return true;
}

export function generateIdempotencyKey(
  randomBytes?: (length: number) => Uint8Array,
): string {
  const bytes = randomBytes
    ? randomBytes(16)
    : (() => {
        const buf = new Uint8Array(16);
        if (typeof globalThis.crypto?.getRandomValues === 'function') {
          globalThis.crypto.getRandomValues(buf);
        } else {
          for (let i = 0; i < 16; i += 1) {
            buf[i] = Math.floor(Math.random() * 256);
          }
        }
        return buf;
      })();
  if (bytes.length !== 16) {
    throw new Error(`Idempotency key requires exactly 16 random bytes, got ${bytes.length}`);
  }
  let hex = '';
  for (let i = 0; i < bytes.length; i += 1) {
    hex += bytes[i].toString(16).padStart(2, '0');
  }
  return hex;
}

export interface WebSocketLike {
  readonly readyState: number;
  onopen: ((ev: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  onerror: ((ev: unknown) => void) | null;
  onclose: ((ev: { code?: number; reason?: string }) => void) | null;
  send(data: string): void;
  close(code?: number, reason?: string): void;
}

export type WebSocketConstructorLike = new (url: string) => WebSocketLike;

const WS_READY_STATE_OPEN = 1;

export interface DaemonTransportOptions {
  /** Base HTTP URL of `keeld`, e.g. `http://127.0.0.1:7890` */
  baseUrl: string;
  /** Optional explicit WebSocket URL from `HostDaemonStatus.wsUrl` (defaults to `<wsBaseUrl>/api/v1/ws`) */
  wsUrl?: string | null;
  /** Allow non-loopback `baseUrl`/`wsUrl` hosts (default `false`; loopback-only per Spec §3.7) */
  allowNonLoopback?: boolean;
  /** Optional Bearer token from `<data_dir>/run/keeld.token` */
  token?: string | null;
  /** Fetch credentials policy (defaults to `'omit'` when Bearer token is present, `'include'` for cookie mode) */
  credentials?: RequestCredentials;
  /** Attach `X-Keel-CSRF: 1` header on POST requests (default `true`) */
  useCsrfHeader?: boolean;
  /** Auto-connect WebSocket on first `subscribe`/`watchPty` or explicit `connect()` (default `true`) */
  autoConnectOnSubscribe?: boolean;
  ticketTimeoutMs?: number;
  connectTimeoutMs?: number;
  reconnectMinDelayMs?: number;
  reconnectMaxDelayMs?: number;
  stableConnectionMs?: number;
  heartbeatIntervalMs?: number;
  heartbeatTimeoutMs?: number;
  sleepJumpMs?: number;
  wakeProbeIdleMs?: number;
  coldStartStormWindowMs?: number;
  rpcTimeoutMs?: number;
  idempotentRetryDelayMs?: number;
  maxIdempotentRetries?: number;
  readOnlyMethods?: ReadonlySet<string>;
  onReplayGap?: (event: ReplayGapEvent) => void;
  /* Injectable primitives for deterministic unit testing */
  fetchImpl?: typeof fetch;
  WebSocketImpl?: WebSocketConstructorLike;
  now?: () => number;
  randomBytes?: (length: number) => Uint8Array;
  randomJitter?: () => number;
  setTimeoutImpl?: typeof setTimeout;
  clearTimeoutImpl?: typeof clearTimeout;
  setIntervalImpl?: typeof setInterval;
  clearIntervalImpl?: typeof clearInterval;
}

interface DaemonRpcError extends Error {
  status?: number;
  retryable?: boolean;
}

interface WsServerFrame {
  type?: string;
  seq?: number;
  event?: string;
  payload?: unknown;
  protocolVersion?: number;
  latestSeq?: number;
  pendingApprovals?: unknown[];
  expectedSeq?: number;
  oldestAvailableSeq?: number;
  reason?: string;
  sessionKey?: string;
  data?: string;
  exitCode?: number | null;
  droppedBytes?: number;
  droppedFrames?: number;
  message?: string;
}

export interface DaemonHttpWsTransportDiagnostics {
  reconnectAttempt: number;
  lastSeq: number;
  suppressedColdStartReplayGaps: number;
  activePtyWatches: string[];
  sleepJumpProbesSent: number;
}

export interface DaemonHttpWsTransport extends KeelTransport {
  connect(): Promise<void>;
  disconnect(): void;
  destroy(): void;
  triggerWakeProbe(): void;
  markBootstrapCompleted(nowMs?: number): void;
  getDiagnostics(): DaemonHttpWsTransportDiagnostics;
  onReplayGap(listener: (event: ReplayGapEvent) => void): TransportUnlistenFn;
}

export function isLoopbackHostname(hostname: string): boolean {
  const lower = hostname.trim().toLowerCase();
  return lower === '127.0.0.1' || lower === 'localhost' || lower === '::1' || lower === '[::1]';
}

function normalizeBaseHttpUrl(raw: string, allowNonLoopback = false): string {
  const cleaned = raw.trim().replace(/\/+$/, '');
  if (!/^https?:\/\//i.test(cleaned)) {
    throw new Error('keeld baseUrl must start with http:// or https://');
  }
  let parsed: URL;
  try {
    parsed = new URL(cleaned);
  } catch {
    throw new Error('keeld baseUrl is not a valid URL');
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error('keeld baseUrl must use http:// or https://');
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash) {
    throw new Error('keeld baseUrl must not include credentials, query params, or hash');
  }
  if (!allowNonLoopback && !isLoopbackHostname(parsed.hostname)) {
    throw new Error('keeld baseUrl must target a loopback host (127.0.0.1, localhost, or ::1)');
  }
  return parsed.origin + parsed.pathname.replace(/\/+$/, '');
}

function toWsBaseUrl(httpBaseUrl: string): string {
  return httpBaseUrl.replace(/^http/i, 'ws');
}

function normalizeWsEndpointUrl(
  rawWsUrl: string | null | undefined,
  httpBaseUrl: string,
  allowNonLoopback = false,
): string {
  const raw = rawWsUrl?.trim();
  if (!raw) {
    return `${toWsBaseUrl(httpBaseUrl)}/api/v1/ws`;
  }
  const cleaned = raw.replace(/\/+$/, '');
  if (!/^wss?:\/\//i.test(cleaned)) {
    throw new Error('keeld wsUrl must start with ws:// or wss://');
  }
  let parsed: URL;
  try {
    parsed = new URL(cleaned);
  } catch {
    throw new Error('keeld wsUrl is not a valid URL');
  }
  if (parsed.protocol !== 'ws:' && parsed.protocol !== 'wss:') {
    throw new Error('keeld wsUrl must use ws:// or wss://');
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash) {
    throw new Error('keeld wsUrl must not include credentials, query params, or hash');
  }
  if (!allowNonLoopback && !isLoopbackHostname(parsed.hostname)) {
    throw new Error('keeld wsUrl must target a loopback host (127.0.0.1, localhost, or ::1)');
  }
  const httpParsed = new URL(httpBaseUrl);
  const expectedWsProtocol = httpParsed.protocol === 'https:' ? 'wss:' : 'ws:';
  if (parsed.protocol !== expectedWsProtocol) {
    throw new Error(`keeld wsUrl protocol must match httpBaseUrl (${expectedWsProtocol})`);
  }
  if (parsed.host.toLowerCase() !== httpParsed.host.toLowerCase()) {
    throw new Error('keeld wsUrl host:port must match httpBaseUrl host:port');
  }
  if (!parsed.pathname || parsed.pathname === '/') {
    parsed.pathname = '/api/v1/ws';
  }
  return parsed.toString();
}

function createAbortError(): Error {
  const err = new Error('The operation was aborted');
  err.name = 'AbortError';
  return err;
}

function isAbortError(err: unknown): boolean {
  return Boolean(err && typeof err === 'object' && (err as { name?: string }).name === 'AbortError');
}

const RPC_ENVELOPE_KEYS = new Set(['ok', 'result', 'error', 'code', 'id']);

function isRpcResponseEnvelope(
  value: unknown,
): value is { ok: boolean; result?: unknown; error?: string; code?: string; id?: string } {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  const obj = value as Record<string, unknown>;
  if (typeof obj.ok !== 'boolean') return false;
  const keys = Object.keys(obj);
  if (keys.length === 0) return false;
  return keys.every((k) => RPC_ENVELOPE_KEYS.has(k));
}

function isTransientHttpStatus(status: number): boolean {
  return status === 502 || status === 503 || status === 504;
}

/**
 * HTTP + WebSocket client transport for Phase 2/3 `keeld` Control Plane v1.
 *
 * Implements the full Oryn-benchmarked connection lifecycle:
 * - Two-step `POST /api/v1/ws-ticket` -> `GET /api/v1/ws?ticket=...&since_seq=...`
 * - `0.5s .. 15s` exponential backoff with `10s` stable-connection reset
 * - `25s` application heartbeat `ping` + `35s` wall-clock sleep-jump fast probe (`4s` pong timeout)
 * - Automatic 16-byte random `X-Keel-Idempotency-Key` generation & disconnect-safe write resend
 * - `10s` cold-start anti-double-pull storm suppression window
 * - Monotonic `since_seq` deduplication & `ReplayGap` lightweight re-hydration notifications
 * - Reference-counted on-demand `watchPty(sessionKey)` with `pty:lagged` notifications
 */
export function createDaemonHttpWsTransport(
  options: DaemonTransportOptions,
): DaemonHttpWsTransport {
  const allowNonLoopback = Boolean(options.allowNonLoopback);
  const baseUrl = normalizeBaseHttpUrl(options.baseUrl, allowNonLoopback);
  const wsEndpointUrl = normalizeWsEndpointUrl(
    options.wsUrl,
    baseUrl,
    allowNonLoopback,
  );
  const token = options.token?.trim() || null;
  const credentials: RequestCredentials =
    options.credentials ?? (token ? 'omit' : 'include');
  const useCsrfHeader = options.useCsrfHeader !== false;
  const autoConnectOnSubscribe = options.autoConnectOnSubscribe !== false;

  const ticketTimeoutMs = options.ticketTimeoutMs ?? DEFAULT_WS_TICKET_TIMEOUT_MS;
  const connectTimeoutMs = options.connectTimeoutMs ?? DEFAULT_WS_CONNECT_TIMEOUT_MS;
  const reconnectMinDelayMs =
    options.reconnectMinDelayMs ?? DEFAULT_RECONNECT_MIN_DELAY_MS;
  const reconnectMaxDelayMs =
    options.reconnectMaxDelayMs ?? DEFAULT_RECONNECT_MAX_DELAY_MS;
  const stableConnectionMs =
    options.stableConnectionMs ?? DEFAULT_STABLE_CONNECTION_MS;
  const heartbeatIntervalMs =
    options.heartbeatIntervalMs ?? DEFAULT_HEARTBEAT_INTERVAL_MS;
  const heartbeatTimeoutMs =
    options.heartbeatTimeoutMs ?? DEFAULT_HEARTBEAT_TIMEOUT_MS;
  const sleepJumpMs = options.sleepJumpMs ?? DEFAULT_SLEEP_JUMP_MS;
  const wakeProbeIdleMs = options.wakeProbeIdleMs ?? DEFAULT_WAKE_PROBE_IDLE_MS;
  const coldStartStormWindowMs =
    options.coldStartStormWindowMs ?? DEFAULT_COLD_START_STORM_WINDOW_MS;
  const rpcTimeoutMs = options.rpcTimeoutMs ?? DEFAULT_RPC_TIMEOUT_MS;
  const idempotentRetryDelayMs =
    options.idempotentRetryDelayMs ?? DEFAULT_IDEMPOTENT_RETRY_DELAY_MS;
  const maxIdempotentRetries =
    options.maxIdempotentRetries ?? DEFAULT_MAX_IDEMPOTENT_RETRIES;

  const fetchFn = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
  const WsCtor: WebSocketConstructorLike =
    options.WebSocketImpl ??
    (globalThis.WebSocket as unknown as WebSocketConstructorLike);
  const nowFn = options.now ?? (() => Date.now());
  const jitterFn = options.randomJitter ?? (() => Math.random());
  const setTimer = options.setTimeoutImpl ?? globalThis.setTimeout.bind(globalThis);
  const clearTimer =
    options.clearTimeoutImpl ?? globalThis.clearTimeout.bind(globalThis);
  const setInt = options.setIntervalImpl ?? globalThis.setInterval.bind(globalThis);
  const clearInt =
    options.clearIntervalImpl ?? globalThis.clearInterval.bind(globalThis);

  let state: TransportConnectionState = 'disconnected';
  let disposed = false;
  let intentionalDisconnect = false;
  let socket: WebSocketLike | null = null;
  let connectGen = 0;
  let reconnectAttempt = 0;
  let lastSeq = 0;
  let lastError: string | null = null;
  let connectedAt: number | null = null;
  let lastInboundAt = 0;
  let lastHeartbeatTickAt = 0;
  let coldStartAt = nowFn();
  let hasEverConnected = false;
  let hasDisconnectedAfterOpen = false;
  let suppressedColdStartReplayGaps = 0;
  let sleepJumpProbesSent = 0;

  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let stableTimer: ReturnType<typeof setTimeout> | null = null;
  let connectTimer: ReturnType<typeof setTimeout> | null = null;
  let heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  let pongTimer: ReturnType<typeof setTimeout> | null = null;
  let ticketAbort: AbortController | null = null;
  let activeConnectPromise: Promise<void> | null = null;
  let cancelPendingConnect: (() => void) | null = null;
  const pendingRetryCleanups = new Set<() => void>();
  const activeRpcControllers = new Set<AbortController>();

  const eventListeners = new Map<string, Set<(payload: unknown) => void>>();
  const ptyWatchers = new Map<string, Set<PtyWatchHandlers>>();
  const stateListeners = new Set<
    (st: TransportConnectionState, detail: TransportConnectionDetail) => void
  >();
  const replayGapListeners = new Set<(event: ReplayGapEvent) => void>();
  if (options.onReplayGap) {
    replayGapListeners.add(options.onReplayGap);
  }
  const reconnectWaiters = new Set<() => void>();

  const buildDetail = (): TransportConnectionDetail => ({
    kind: 'daemon-http-ws',
    attempt: reconnectAttempt,
    lastSeq,
    lastError,
    connectedAt,
  });

  const setState = (next: TransportConnectionState, errMsg?: string | null) => {
    if (errMsg !== undefined) {
      lastError = errMsg;
    }
    if (state === next && errMsg === undefined) return;
    state = next;
    const detail = buildDetail();
    for (const listener of stateListeners) {
      try {
        listener(state, detail);
      } catch {
        // Isolate state listener errors
      }
    }
  };

  const dispatchEvent = (event: string, payload: unknown) => {
    const set = eventListeners.get(event);
    if (!set) return;
    for (const handler of set) {
      try {
        handler(payload);
      } catch {
        // Isolate subscriber errors
      }
    }
  };

  const emitReplayGap = (info: ReplayGapEvent) => {
    for (const listener of replayGapListeners) {
      try {
        listener(info);
      } catch {
        // Isolate replay gap listener errors
      }
    }
    dispatchEvent('transport:replay_gap', info);
  };

  const sendWsJson = (payload: Record<string, unknown>): boolean => {
    if (!socket || socket.readyState !== WS_READY_STATE_OPEN) return false;
    try {
      socket.send(JSON.stringify(payload));
      return true;
    } catch {
      return false;
    }
  };

  const clearConnectionTimers = () => {
    if (stableTimer !== null) {
      clearTimer(stableTimer);
      stableTimer = null;
    }
    if (connectTimer !== null) {
      clearTimer(connectTimer);
      connectTimer = null;
    }
    if (heartbeatTimer !== null) {
      clearInt(heartbeatTimer);
      heartbeatTimer = null;
    }
    if (pongTimer !== null) {
      clearTimer(pongTimer);
      pongTimer = null;
    }
  };

  const clearReconnectTimer = () => {
    if (reconnectTimer !== null) {
      clearTimer(reconnectTimer);
      reconnectTimer = null;
    }
  };

  const computeReconnectDelayMs = (attemptIdx: number): number => {
    const exp = Math.min(
      reconnectMaxDelayMs,
      reconnectMinDelayMs * Math.pow(2, Math.max(0, attemptIdx)),
    );
    const jitterRatio = Math.max(0, Math.min(1, jitterFn())) * 0.15;
    return Math.min(reconnectMaxDelayMs, Math.round(exp * (1 + jitterRatio)));
  };

  const detachSocket = (ws: WebSocketLike | null) => {
    if (!ws) return;
    ws.onopen = null;
    ws.onmessage = null;
    ws.onerror = null;
    ws.onclose = null;
  };

  /**
   * Immediately abandons a dead/half-open socket without waiting 30-75s for a black-holed
   * TCP FIN/RST handshake to fire `ws.onclose`, guaranteeing 4s sleep-jump recovery SLA.
   */
  const forceReconnectSocket = (reason: string) => {
    if (!socket) return;
    const old = socket;
    socket = null;
    connectGen += 1;
    activeConnectPromise = null;
    cancelPendingConnect = null;
    clearConnectionTimers();
    if (connectedAt !== null) {
      hasDisconnectedAfterOpen = true;
    }
    connectedAt = null;
    lastError = reason;
    detachSocket(old);
    try {
      old.close(4000, reason);
    } catch {
      // Ignore close errors on dead socket
    }
    if (!disposed && !intentionalDisconnect) {
      scheduleReconnect(reason);
    } else {
      setState('disconnected');
    }
  };

  const sendPing = (reason: 'heartbeat' | 'sleep_jump' | 'wake_probe') => {
    if (!socket || socket.readyState !== WS_READY_STATE_OPEN) return;
    if (reason === 'sleep_jump') {
      sleepJumpProbesSent += 1;
    }
    const gen = connectGen;
    const sent = sendWsJson({ type: 'ping', ts: nowFn(), reason });
    if (!sent) {
      forceReconnectSocket('ping_send_failed');
      return;
    }
    if (pongTimer !== null) {
      clearTimer(pongTimer);
    }
    pongTimer = setTimer(() => {
      pongTimer = null;
      if (gen !== connectGen || disposed || intentionalDisconnect) return;
      forceReconnectSocket(`pong_timeout:${reason}`);
    }, heartbeatTimeoutMs);
  };

  const startHeartbeat = (gen: number) => {
    lastHeartbeatTickAt = nowFn();
    heartbeatTimer = setInt(() => {
      if (gen !== connectGen || disposed || intentionalDisconnect) return;
      const nowMs = nowFn();
      const wallElapsed = nowMs - lastHeartbeatTickAt;
      lastHeartbeatTickAt = nowMs;
      if (wallElapsed > sleepJumpMs) {
        sendPing('sleep_jump');
      } else {
        sendPing('heartbeat');
      }
    }, heartbeatIntervalMs);
  };

  const scheduleReconnect = (reason: string) => {
    if (disposed || intentionalDisconnect) return;
    clearReconnectTimer();
    const delay = computeReconnectDelayMs(reconnectAttempt);
    reconnectAttempt += 1;
    setState('reconnecting', reason);
    reconnectTimer = setTimer(() => {
      reconnectTimer = null;
      if (disposed || intentionalDisconnect) return;
      void openConnection().catch(() => {
        // Reconnect errors are already handled & rescheduled inside openConnection
      });
    }, delay);
  };

  const handleServerFrame = (rawData: unknown) => {
    lastInboundAt = nowFn();
    if (pongTimer !== null) {
      clearTimer(pongTimer);
      pongTimer = null;
    }
    if (typeof rawData !== 'string') return;
    let frame: WsServerFrame;
    try {
      frame = JSON.parse(rawData) as WsServerFrame;
    } catch {
      return;
    }

    switch (frame.type) {
      case 'hello': {
        // Seed initial cursor on fresh connect only; never clobber an active reconnect `since_seq`
        // cursor before catch-up `event` frames finish streaming.
        if (lastSeq === 0 && typeof frame.latestSeq === 'number' && frame.latestSeq > 0) {
          lastSeq = frame.latestSeq;
        }
        if (Array.isArray(frame.pendingApprovals)) {
          dispatchEvent('acp:pending_approvals_hydrated', frame.pendingApprovals);
        }
        return;
      }
      case 'pong':
        return;
      case 'event': {
        if (typeof frame.seq === 'number') {
          if (frame.seq <= lastSeq) return;
          lastSeq = frame.seq;
        }
        if (typeof frame.event === 'string') {
          dispatchEvent(frame.event, frame.payload);
        }
        return;
      }
      case 'replay_gap': {
        const expectedSeq =
          typeof frame.expectedSeq === 'number' ? frame.expectedSeq : lastSeq;
        if (typeof frame.latestSeq === 'number' && frame.latestSeq > lastSeq) {
          lastSeq = frame.latestSeq;
        }
        const withinColdStartWindow =
          !hasDisconnectedAfterOpen &&
          nowFn() - coldStartAt < coldStartStormWindowMs;
        if (withinColdStartWindow) {
          suppressedColdStartReplayGaps += 1;
          return;
        }
        emitReplayGap({
          expectedSeq,
          oldestAvailableSeq:
            typeof frame.oldestAvailableSeq === 'number'
              ? frame.oldestAvailableSeq
              : undefined,
          latestSeq:
            typeof frame.latestSeq === 'number' ? frame.latestSeq : undefined,
          reason: typeof frame.reason === 'string' ? frame.reason : undefined,
        });
        return;
      }
      case 'pty_output': {
        const sessionKey = frame.sessionKey;
        const data = typeof frame.data === 'string' ? frame.data : '';
        if (!sessionKey) return;
        const set = ptyWatchers.get(sessionKey);
        if (set) {
          for (const h of set) {
            try {
              h.onOutput(data);
            } catch {
              // Isolate watcher failure
            }
          }
        }
        if (eventListeners.has('pty:output')) {
          dispatchEvent('pty:output', { sessionKey, data });
        }
        return;
      }
      case 'pty_exit': {
        const sessionKey = frame.sessionKey;
        if (!sessionKey) return;
        const exitCode = frame.exitCode ?? null;
        const set = ptyWatchers.get(sessionKey);
        if (set) {
          for (const h of set) {
            try {
              h.onExit?.(exitCode);
            } catch {
              // Isolate watcher failure
            }
          }
        }
        if (eventListeners.has('pty:exit')) {
          dispatchEvent('pty:exit', { sessionKey, exitCode });
        }
        return;
      }
      case 'pty_lagged': {
        const sessionKey = frame.sessionKey;
        if (!sessionKey) return;
        const lagEvent: PtyLaggedEvent = {
          sessionKey,
          droppedBytes:
            typeof frame.droppedBytes === 'number'
              ? frame.droppedBytes
              : undefined,
          droppedFrames:
            typeof frame.droppedFrames === 'number'
              ? frame.droppedFrames
              : undefined,
        };
        const set = ptyWatchers.get(sessionKey);
        if (set) {
          for (const h of set) {
            try {
              h.onLagged?.(lagEvent);
            } catch {
              // Isolate watcher failure
            }
          }
        }
        if (eventListeners.has('pty:lagged')) {
          dispatchEvent('pty:lagged', lagEvent);
        }
        return;
      }
      case 'error': {
        if (typeof frame.message === 'string') {
          lastError = frame.message;
        }
        return;
      }
      default:
        return;
    }
  };

  const fetchWsTicket = async (gen: number): Promise<string> => {
    if (ticketAbort) {
      ticketAbort.abort();
    }
    const ctrl = new AbortController();
    ticketAbort = ctrl;
    const timer = setTimer(() => ctrl.abort(), ticketTimeoutMs);
    try {
      const headers: Record<string, string> = {};
      if (token) headers.Authorization = `Bearer ${token}`;
      if (useCsrfHeader) headers['X-Keel-CSRF'] = '1';

      const res = await fetchFn(`${baseUrl}/api/v1/ws-ticket`, {
        method: 'POST',
        headers,
        credentials,
        signal: ctrl.signal,
      });
      if (!res.ok) {
        const err = new Error(`WS ticket request failed (${res.status})`) as DaemonRpcError;
        err.status = res.status;
        throw err;
      }
      const body = (await res.json()) as { ticket?: string; wsTicket?: string };
      const ticket = (body.ticket ?? body.wsTicket ?? '').trim();
      if (!ticket) {
        throw new Error('WS ticket response missing ticket token');
      }
      if (gen !== connectGen || disposed || intentionalDisconnect) {
        throw createAbortError();
      }
      return ticket;
    } finally {
      clearTimer(timer);
      if (ticketAbort === ctrl) {
        ticketAbort = null;
      }
    }
  };

  const openConnection = async (): Promise<void> => {
    if (disposed) return;
    if (socket && socket.readyState === WS_READY_STATE_OPEN) return;
    if (activeConnectPromise) return activeConnectPromise;

    intentionalDisconnect = false;
    clearReconnectTimer();
    clearConnectionTimers();

    const gen = ++connectGen;
    setState(hasEverConnected ? 'reconnecting' : 'connecting', null);

    let tracked: Promise<void> | null = null;
    const run = (async () => {
      let ticket: string;
      try {
        ticket = await fetchWsTicket(gen);
      } catch (err) {
        if (activeConnectPromise === tracked) {
          activeConnectPromise = null;
        }
        if (gen !== connectGen || disposed || intentionalDisconnect) {
          throw createAbortError();
        }
        const msg = err instanceof Error ? err.message : String(err);
        scheduleReconnect(msg);
        throw err;
      }

      // Guard against disconnect()/destroy() racing in a microtask right after fetchWsTicket resolved
      if (gen !== connectGen || disposed || intentionalDisconnect) {
        if (activeConnectPromise === tracked) {
          activeConnectPromise = null;
        }
        throw createAbortError();
      }

      const wsUrlObj = new URL(wsEndpointUrl);
      wsUrlObj.searchParams.set('ticket', ticket);
      if (lastSeq > 0) {
        wsUrlObj.searchParams.set('since_seq', String(lastSeq));
      } else {
        wsUrlObj.searchParams.delete('since_seq');
      }
      const wsUrl = wsUrlObj.toString();

      await new Promise<void>((resolve, reject) => {
        let settled = false;
        let ws: WebSocketLike;
        try {
          ws = new WsCtor(wsUrl);
        } catch {
          if (activeConnectPromise === tracked) {
            activeConnectPromise = null;
          }
          const err = new Error('WebSocket constructor failed');
          if (!disposed && !intentionalDisconnect) {
            scheduleReconnect('ws_construct_failed');
          } else {
            setState('disconnected');
          }
          reject(err);
          return;
        }
        socket = ws;

        const settleReject = (err: Error) => {
          if (settled) return;
          settled = true;
          cancelPendingConnect = null;
          reject(err);
        };

        const settleResolve = () => {
          if (settled) return;
          settled = true;
          cancelPendingConnect = null;
          resolve();
        };

        cancelPendingConnect = () => {
          clearConnectionTimers();
          if (socket === ws) {
            socket = null;
          }
          detachSocket(ws);
          try {
            ws.close(1000, 'client_disconnect');
          } catch {
            // ignore
          }
          settleReject(createAbortError());
        };

        connectTimer = setTimer(() => {
          connectTimer = null;
          if (gen !== connectGen || settled) return;
          if (activeConnectPromise === tracked) {
            activeConnectPromise = null;
          }
          detachSocket(ws);
          try {
            ws.close(4001, 'connect_timeout');
          } catch {
            // ignore
          }
          if (socket === ws) {
            socket = null;
          }
          const err = new Error('WebSocket handshake timeout');
          scheduleReconnect(err.message);
          settleReject(err);
        }, connectTimeoutMs);

        ws.onopen = () => {
          if (gen !== connectGen || disposed || intentionalDisconnect) {
            detachSocket(ws);
            try {
              ws.close(1000, 'stale_connection');
            } catch {
              // ignore
            }
            settleReject(createAbortError());
            return;
          }
          if (connectTimer !== null) {
            clearTimer(connectTimer);
            connectTimer = null;
          }
          if (activeConnectPromise === tracked) {
            activeConnectPromise = null;
          }
          hasEverConnected = true;
          connectedAt = nowFn();
          lastInboundAt = connectedAt;
          setState('connected', null);

          // Reset backoff ONLY after remaining stably connected for >= stableConnectionMs (10s)
          stableTimer = setTimer(() => {
            stableTimer = null;
            if (gen === connectGen && state === 'connected' && !disposed) {
              reconnectAttempt = 0;
            }
          }, stableConnectionMs);

          startHeartbeat(gen);

          // Re-subscribe all active ref-counted PTY sessions on open/reconnect
          for (const sessionKey of ptyWatchers.keys()) {
            sendWsJson({ type: 'pty.watch', sessionKey, watch: true });
          }

          // Wake any idempotent write retries waiting for reconnection
          for (const wake of Array.from(reconnectWaiters)) {
            wake();
          }

          settleResolve();
        };

        ws.onmessage = (ev) => {
          if (gen !== connectGen || disposed) return;
          handleServerFrame(ev.data);
        };

        ws.onerror = () => {
          if (gen !== connectGen || disposed) return;
          lastError = 'WebSocket transport error';
        };

        ws.onclose = (ev) => {
          if (gen !== connectGen) return;
          clearConnectionTimers();
          if (activeConnectPromise === tracked) {
            activeConnectPromise = null;
          }
          if (socket === ws) {
            socket = null;
          }
          detachSocket(ws);
          const wasOpen = connectedAt !== null;
          connectedAt = null;
          if (wasOpen) {
            hasDisconnectedAfterOpen = true;
          }
          const closeReason = ev?.reason || `ws_closed_${ev?.code ?? 1006}`;
          if (!settled) {
            if (!disposed && !intentionalDisconnect) {
              scheduleReconnect(closeReason);
            } else {
              setState('disconnected');
            }
            settleReject(new Error(closeReason));
            return;
          }
          if (!disposed && !intentionalDisconnect) {
            scheduleReconnect(closeReason);
          } else {
            setState('disconnected');
          }
        };
      });
    })();

    tracked = run.finally(() => {
      if (activeConnectPromise === tracked) {
        activeConnectPromise = null;
      }
    });
    activeConnectPromise = tracked;

    return tracked;
  };

  const waitForReconnectOrDelay = (
    delayMs: number,
    signal?: AbortSignal,
  ): Promise<void> =>
    new Promise<void>((resolve, reject) => {
      if (signal?.aborted) {
        reject(createAbortError());
        return;
      }
      let done = false;
      const cleanup = () => {
        if (done) return;
        done = true;
        clearTimer(timer);
        reconnectWaiters.delete(onReconnect);
        signal?.removeEventListener('abort', onAbort);
        pendingRetryCleanups.delete(onDestroy);
      };
      const onReconnect = () => {
        cleanup();
        resolve();
      };
      const onAbort = () => {
        cleanup();
        reject(createAbortError());
      };
      const onDestroy = () => {
        cleanup();
        reject(createAbortError());
      };
      const timer = setTimer(() => {
        cleanup();
        resolve();
      }, delayMs);
      reconnectWaiters.add(onReconnect);
      pendingRetryCleanups.add(onDestroy);
      signal?.addEventListener('abort', onAbort, { once: true });
    });

  const executeRpcAttempt = async <T>(
    method: string,
    params: Record<string, unknown> | undefined,
    idempotencyKey: string | undefined,
    timeoutMs: number,
    callerSignal?: AbortSignal,
  ): Promise<T> => {
    if (callerSignal?.aborted || disposed) {
      throw createAbortError();
    }
    const ctrl = new AbortController();
    activeRpcControllers.add(ctrl);
    const onCallerAbort = () => ctrl.abort();
    callerSignal?.addEventListener('abort', onCallerAbort, { once: true });
    const timer = setTimer(() => ctrl.abort(), timeoutMs);
    try {
      const headers: Record<string, string> = {
        'Content-Type': 'application/json',
      };
      if (token) headers.Authorization = `Bearer ${token}`;
      if (useCsrfHeader) headers['X-Keel-CSRF'] = '1';
      if (idempotencyKey) headers['X-Keel-Idempotency-Key'] = idempotencyKey;

      const res = await fetchFn(
        `${baseUrl}/api/v1/rpc/${encodeURIComponent(method)}`,
        {
          method: 'POST',
          headers,
          body: JSON.stringify(params ?? {}),
          credentials,
          signal: ctrl.signal,
        },
      );

      let parsed: unknown = null;
      const contentType = res.headers?.get?.('content-type') ?? '';
      if (res.status !== 204) {
        try {
          if (!contentType || contentType.includes('application/json')) {
            parsed = await res.json();
          } else {
            parsed = await res.text();
          }
        } catch {
          parsed = null;
        }
      }

      if (!res.ok) {
        const errObj =
          parsed && typeof parsed === 'object'
            ? (parsed as Record<string, unknown>)
            : null;
        const msg =
          (typeof errObj?.error === 'string' && errObj.error) ||
          (typeof errObj?.message === 'string' && errObj.message) ||
          `RPC "${method}" failed (${res.status})`;
        const err = new Error(msg) as DaemonRpcError;
        err.status = res.status;
        err.retryable = isTransientHttpStatus(res.status);
        throw err;
      }

      if (isRpcResponseEnvelope(parsed)) {
        if (!parsed.ok) {
          const err = new Error(
            (typeof parsed.error === 'string' && parsed.error) ||
              `RPC "${method}" returned error envelope`,
          ) as DaemonRpcError;
          err.retryable = false;
          throw err;
        }
        return parsed.result as T;
      }
      return parsed as T;
    } catch (err) {
      if (callerSignal?.aborted) {
        throw createAbortError();
      }
      if (
        err &&
        typeof err === 'object' &&
        ('status' in err || typeof (err as DaemonRpcError).retryable === 'boolean')
      ) {
        throw err;
      }
      const wrapped = (
        err instanceof Error ? err : new Error(String(err))
      ) as DaemonRpcError;
      wrapped.retryable = !isAbortError(err);
      throw wrapped;
    } finally {
      clearTimer(timer);
      activeRpcControllers.delete(ctrl);
      callerSignal?.removeEventListener('abort', onCallerAbort);
    }
  };

  const triggerWakeProbe = () => {
    if (disposed || intentionalDisconnect) return;
    if (!socket || socket.readyState !== WS_READY_STATE_OPEN) {
      if (state === 'reconnecting' || state === 'idle') {
        clearReconnectTimer();
        void openConnection().catch(() => {});
      }
      return;
    }
    const nowMs = nowFn();
    const idleMs = nowMs - lastInboundAt;
    const tickJumpMs = nowMs - lastHeartbeatTickAt;
    if (tickJumpMs > sleepJumpMs) {
      lastHeartbeatTickAt = nowMs;
      sendPing('sleep_jump');
    } else if (idleMs > wakeProbeIdleMs) {
      lastHeartbeatTickAt = nowMs;
      sendPing('wake_probe');
    }
  };

  // Optional browser visibility listener for wake-from-sleep fast probing
  let detachVisibilityListener: (() => void) | null = null;
  if (
    typeof document !== 'undefined' &&
    typeof document.addEventListener === 'function'
  ) {
    const onVisibility = () => {
      if (document.visibilityState === 'visible') {
        triggerWakeProbe();
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    detachVisibilityListener = () => {
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }

  return {
    kind: 'daemon-http-ws',

    async connect(): Promise<void> {
      await openConnection();
    },

    disconnect(): void {
      intentionalDisconnect = true;
      connectGen += 1;
      activeConnectPromise = null;
      clearReconnectTimer();
      clearConnectionTimers();
      if (ticketAbort) {
        ticketAbort.abort();
        ticketAbort = null;
      }
      if (cancelPendingConnect) {
        const cancel = cancelPendingConnect;
        cancelPendingConnect = null;
        cancel();
      }
      if (socket) {
        const ws = socket;
        socket = null;
        detachSocket(ws);
        try {
          ws.close(1000, 'client_disconnect');
        } catch {
          // ignore
        }
      }
      connectedAt = null;
      setState('disconnected');
    },

    destroy(): void {
      if (disposed) return;
      disposed = true;
      this.disconnect();
      for (const ctrl of Array.from(activeRpcControllers)) {
        ctrl.abort();
      }
      activeRpcControllers.clear();
      for (const cancelRetry of Array.from(pendingRetryCleanups)) {
        cancelRetry();
      }
      pendingRetryCleanups.clear();
      reconnectWaiters.clear();
      eventListeners.clear();
      ptyWatchers.clear();
      replayGapListeners.clear();
      stateListeners.clear();
      detachVisibilityListener?.();
      detachVisibilityListener = null;
    },

    async call<T>(
      method: string,
      params?: Record<string, unknown>,
      opts?: TransportCallOptions,
    ): Promise<T> {
      if (disposed) {
        throw new Error('Daemon transport has been destroyed');
      }
      const timeoutMs = opts?.timeoutMs ?? rpcTimeoutMs;
      const isWrite = isWriteRpcMethod(method, options.readOnlyMethods);
      const idempotencyKey =
        opts?.idempotencyKey ??
        (isWrite ? generateIdempotencyKey(options.randomBytes) : undefined);

      let attempt = 0;
      const maxAttempts = idempotencyKey ? 1 + Math.max(0, maxIdempotentRetries) : 1;

      while (true) {
        attempt += 1;
        try {
          return await executeRpcAttempt<T>(
            method,
            params,
            idempotencyKey,
            timeoutMs,
            opts?.signal,
          );
        } catch (err) {
          const retryable = Boolean((err as DaemonRpcError)?.retryable);
          const canRetry =
            Boolean(idempotencyKey) &&
            retryable &&
            attempt < maxAttempts &&
            !disposed &&
            !opts?.signal?.aborted;
          if (!canRetry) {
            throw err;
          }
          await waitForReconnectOrDelay(idempotentRetryDelayMs, opts?.signal);
        }
      }
    },

    async subscribe<T = unknown>(
      event: string,
      handler: (payload: T) => void,
    ): Promise<TransportUnlistenFn> {
      if (disposed) return () => {};
      let set = eventListeners.get(event);
      if (!set) {
        set = new Set();
        eventListeners.set(event, set);
      }
      const wrapped = (payload: unknown) => handler(payload as T);
      set.add(wrapped);
      if (autoConnectOnSubscribe && state === 'disconnected' && !disposed) {
        void openConnection().catch(() => {});
      }
      let active = true;
      return () => {
        if (!active) return;
        active = false;
        const cur = eventListeners.get(event);
        if (cur) {
          cur.delete(wrapped);
          if (cur.size === 0) eventListeners.delete(event);
        }
      };
    },

    async watchPty(
      sessionKey: string,
      on: PtyWatchHandlers,
    ): Promise<TransportUnlistenFn> {
      if (disposed) return () => {};
      let set = ptyWatchers.get(sessionKey);
      const isFirst = !set || set.size === 0;
      if (!set) {
        set = new Set();
        ptyWatchers.set(sessionKey, set);
      }
      set.add(on);
      if (isFirst) {
        if (socket && socket.readyState === WS_READY_STATE_OPEN) {
          sendWsJson({ type: 'pty.watch', sessionKey, watch: true });
        } else if (autoConnectOnSubscribe && state === 'disconnected' && !disposed) {
          void openConnection().catch(() => {});
        }
      }
      let active = true;
      return () => {
        if (!active) return;
        active = false;
        const cur = ptyWatchers.get(sessionKey);
        if (!cur) return;
        cur.delete(on);
        if (cur.size === 0) {
          ptyWatchers.delete(sessionKey);
          sendWsJson({ type: 'pty.watch', sessionKey, watch: false });
        }
      };
    },

    getConnectionState(): TransportConnectionState {
      return state;
    },

    onConnectionStateChange(listener): TransportUnlistenFn {
      if (disposed) return () => {};
      stateListeners.add(listener);
      return () => {
        stateListeners.delete(listener);
      };
    },

    onReplayGap(listener): TransportUnlistenFn {
      if (disposed) return () => {};
      replayGapListeners.add(listener);
      return () => {
        replayGapListeners.delete(listener);
      };
    },

    triggerWakeProbe,

    markBootstrapCompleted(nowMs?: number): void {
      coldStartAt = nowMs ?? nowFn();
    },

    getDiagnostics(): DaemonHttpWsTransportDiagnostics {
      return {
        reconnectAttempt,
        lastSeq,
        suppressedColdStartReplayGaps,
        activePtyWatches: Array.from(ptyWatchers.keys()),
        sleepJumpProbesSent,
      };
    },
  };
}

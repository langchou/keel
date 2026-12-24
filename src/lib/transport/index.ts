export type {
  DaemonRuntimeSnapshot,
  HostDaemonStatus,
  HostShellBridge,
  KeelTransport,
  OpenArtifactBrowserParams,
  PtyLaggedEvent,
  PtyWatchHandlers,
  ReplayGapEvent,
  SendDesktopNotificationParams,
  TrayNotifyThreadEventParams,
  TransportCallOptions,
  TransportConnectionDetail,
  TransportConnectionState,
  TransportKind,
  TransportUnlistenFn,
} from './types.ts';

export {
  HOST_ONLY_COMMANDS,
  HOST_ONLY_COMMAND_LIST,
  HostCapabilityUnavailableError,
  MAX_HOST_ONLY_COMMANDS,
  createHostShellBridge,
  isDesktopTauriRuntime,
  isHostOnlyCommand,
  type HostOnlyCommand,
  type HostShellBridgeDeps,
} from './hostCapabilities.ts';

export {
  createTauriInProcessTransport,
  type TauriInProcessTransportDeps,
} from './tauriInProcessTransport.ts';

export {
  DEFAULT_COLD_START_STORM_WINDOW_MS,
  DEFAULT_HEARTBEAT_INTERVAL_MS,
  DEFAULT_HEARTBEAT_TIMEOUT_MS,
  DEFAULT_IDEMPOTENT_RETRY_DELAY_MS,
  DEFAULT_MAX_IDEMPOTENT_RETRIES,
  DEFAULT_RECONNECT_MAX_DELAY_MS,
  DEFAULT_RECONNECT_MIN_DELAY_MS,
  DEFAULT_RPC_TIMEOUT_MS,
  DEFAULT_SLEEP_JUMP_MS,
  DEFAULT_STABLE_CONNECTION_MS,
  DEFAULT_WAKE_PROBE_IDLE_MS,
  DEFAULT_WS_CONNECT_TIMEOUT_MS,
  DEFAULT_WS_TICKET_TIMEOUT_MS,
  createDaemonHttpWsTransport,
  generateIdempotencyKey,
  isLoopbackHostname,
  isWriteRpcMethod,
  type DaemonHttpWsTransport,
  type DaemonHttpWsTransportDiagnostics,
  type DaemonTransportOptions,
  type WebSocketConstructorLike,
  type WebSocketLike,
} from './daemonHttpWsTransport.ts';

export {
  DEFAULT_DAEMON_ENSURE_TIMEOUT_MS,
  HOST_DAEMON_STATE_CHANGED_EVENT,
  HOST_ONLY_EVENTS,
  buildDaemonEndpointKey,
  createDaemonRuntime,
  isActivatableDaemonStatus,
  isHostOnlyEvent,
  normalizeHostDaemonStatus,
  type DaemonRuntime,
  type DaemonRuntimeOptions,
} from './daemonRuntime.ts';

import { createDaemonRuntime, type DaemonRuntime } from './daemonRuntime.ts';
import { createHostShellBridge } from './hostCapabilities.ts';
import { createTauriInProcessTransport } from './tauriInProcessTransport.ts';
import type { HostShellBridge, KeelTransport } from './types.ts';

const defaultTauriTransport: KeelTransport = createTauriInProcessTransport();
const defaultHostShellBridge: HostShellBridge = createHostShellBridge();

let activeHostShellBridge: HostShellBridge = defaultHostShellBridge;

const defaultDaemonRuntime: DaemonRuntime = createDaemonRuntime({
  fallbackTransport: defaultTauriTransport,
  getHostBridge: () => activeHostShellBridge,
});

let activeDaemonRuntime: DaemonRuntime = defaultDaemonRuntime;
let activeTransport: KeelTransport = defaultDaemonRuntime.transport;

export function getDaemonRuntime(): DaemonRuntime {
  return activeDaemonRuntime;
}

export function setDaemonRuntime(runtime: DaemonRuntime): void {
  activeDaemonRuntime = runtime;
  activeTransport = runtime.transport;
}

export function resetDaemonRuntime(): void {
  defaultDaemonRuntime.reset();
  activeDaemonRuntime = defaultDaemonRuntime;
  activeTransport = defaultDaemonRuntime.transport;
}

export function getActiveTransport(): KeelTransport {
  return activeTransport;
}

export function setActiveTransport(transport: KeelTransport): void {
  activeTransport = transport;
}

export function resetActiveTransport(): void {
  activeTransport = activeDaemonRuntime.transport;
}

export function isUsingDaemonTransport(): boolean {
  return activeTransport.kind === 'daemon-http-ws';
}

export function hasCustomActiveTransport(): boolean {
  return activeTransport !== defaultDaemonRuntime.transport;
}

export function getHostShellBridge(): HostShellBridge {
  return activeHostShellBridge;
}

export function setHostShellBridge(bridge: HostShellBridge): void {
  activeHostShellBridge = bridge;
}

export function resetHostShellBridge(): void {
  activeHostShellBridge = defaultHostShellBridge;
}

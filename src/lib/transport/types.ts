import type {
  DesktopNotificationResult,
  DesktopNotifyStatus,
  HostDaemonStatus,
} from '../../types/ipc.ts';

export type { HostDaemonStatus };

export type TransportUnlistenFn = () => void;

export type TransportKind = 'tauri-in-process' | 'daemon-http-ws';

export type TransportConnectionState =
  | 'disconnected'
  | 'connecting'
  | 'connected'
  | 'reconnecting'
  | 'idle';

export interface TransportConnectionDetail {
  kind: TransportKind;
  attempt: number;
  lastSeq: number;
  lastError: string | null;
  connectedAt: number | null;
}

export interface TransportCallOptions {
  /** 16-byte random hex idempotency key for safe write retries across disconnects. */
  idempotencyKey?: string;
  /** Optional abort signal to cancel an in-flight RPC call. */
  signal?: AbortSignal;
  /** Per-call timeout override in milliseconds. */
  timeoutMs?: number;
}

export interface PtyLaggedEvent {
  sessionKey: string;
  droppedBytes?: number;
  droppedFrames?: number;
}

export interface PtyWatchHandlers {
  onOutput: (data: string) => void;
  onExit?: (exitCode?: number | null) => void;
  onLagged?: (event: PtyLaggedEvent) => void;
}

export interface ReplayGapEvent {
  expectedSeq: number;
  oldestAvailableSeq?: number;
  latestSeq?: number;
  reason?: string;
}

export interface DaemonRuntimeSnapshot {
  initialized: boolean;
  initializing: boolean;
  mode: 'daemon' | 'embedded';
  activeTransportKind: TransportKind;
  connectionState: TransportConnectionState;
  reconnecting: boolean;
  draining: boolean;
  pendingUpgradeVersion: string | null;
  activeTurns: number;
  activePtys: number;
  daemonStatus: HostDaemonStatus | null;
  lastError: string | null;
  lastSwitchAt: number | null;
  generation: number;
}

export interface KeelTransport {
  readonly kind: TransportKind;
  call<T>(
    method: string,
    params?: Record<string, unknown>,
    opts?: TransportCallOptions,
  ): Promise<T>;
  subscribe<T = unknown>(
    event: string,
    handler: (payload: T) => void,
  ): Promise<TransportUnlistenFn>;
  watchPty(
    sessionKey: string,
    on: PtyWatchHandlers,
  ): Promise<TransportUnlistenFn>;
  getConnectionState(): TransportConnectionState;
  onConnectionStateChange(
    listener: (
      state: TransportConnectionState,
      detail: TransportConnectionDetail,
    ) => void,
  ): TransportUnlistenFn;
  onReplayGap?(listener: (event: ReplayGapEvent) => void): TransportUnlistenFn;
  connect?(): Promise<void>;
  disconnect?(): void;
  destroy?(): void;
}

export interface OpenArtifactBrowserParams {
  title: string;
  format: 'html' | 'svg';
  source: string;
  isLightTheme?: boolean;
}

export interface SendDesktopNotificationParams {
  title: string;
  body: string;
  subtitle?: string | null;
  onlyWhenUnfocused?: boolean | null;
}

export interface TrayNotifyThreadEventParams extends SendDesktopNotificationParams {
  threadId: string;
}

export interface HostShellBridge {
  isDesktopHost(): boolean;
  isHostOnlyCommand(command: string): boolean;
  invokeHost<T>(
    command: string,
    args?: Record<string, unknown>,
  ): Promise<T>;
  readClipboardText(): Promise<string>;
  writeClipboardText(text: string): Promise<void>;
  openExternalUrl(rawUrl: string): Promise<void>;
  openInEditor(path: string, editor: string): Promise<string>;
  openArtifactInBrowser(params: OpenArtifactBrowserParams): Promise<string>;
  sendDesktopNotification(
    params: SendDesktopNotificationParams,
  ): Promise<DesktopNotificationResult>;
  trayNotifyThreadEvent(
    params: TrayNotifyThreadEventParams,
  ): Promise<DesktopNotificationResult>;
  setDockBadge(count: number): Promise<DesktopNotifyStatus>;
  setKeepAwake(enabled: boolean): Promise<DesktopNotifyStatus>;
  getNotifyStatus(): Promise<DesktopNotifyStatus>;
  toggleDevtools(): Promise<boolean>;
  relaunchApp(): Promise<void>;
}

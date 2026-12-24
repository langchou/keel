import type {
  DesktopNotificationResult,
  DesktopNotifyStatus,
  SelfDebugInstanceInfo,
  SelfDebugLaunchResult,
  SelfDebugLogLine,
  SystemSetupSnapshot,
  TraySummaryStatus,
  UpdateCheckResult,
  UpdateInstallResult,
  UpdateRelaunchResult,
} from '../../types/ipc.ts';
import { buildBrowserPreviewShellDoc } from '../artifactPreview.ts';
import { summarizeNotificationText } from '../notificationPreview.ts';
import type {
  HostShellBridge,
  OpenArtifactBrowserParams,
  SendDesktopNotificationParams,
  TrayNotifyThreadEventParams,
} from './types.ts';

/**
 * Frozen HostShell command boundary (strictly <= 26 pure desktop OS bridge commands).
 *
 * Aligns with Spec Section 4.2 (`keel-desktop` thin host shell):
 * - Daemon supervision & window/app lifecycle (6)
 * - Native OS desktop bridge: editor, browser preview, clipboard, macOS permissions (6)
 * - System tray, native notifications, Dock badge & keep-awake (7)
 * - Desktop app bundle updater actions (3)
 * - Self-debug secondary GUI instance process manager (4)
 *
 * Strictly excludes all Store / AcpRouter / McpHub / Workspace / BotTodos / Mesh control-plane RPCs.
 */
export const HOST_ONLY_COMMAND_LIST = [
  // 1. Daemon supervision & window/app lifecycle (6)
  'host_daemon_status',
  'host_daemon_ensure',
  'host_daemon_drain_restart',
  'host_daemon_stop',
  'toggle_devtools',
  'system_relaunch_app',
  // 2. Native OS bridge (6)
  'open_in_editor',
  'open_artifact_in_browser',
  'read_clipboard_text',
  'write_clipboard_text',
  'system_setup_probe',
  'system_open_permission_settings',
  // 3. System tray, native notifications, Dock & keep-awake (7)
  'tray_update_summary',
  'tray_notify_thread_event',
  'tray_consume_pending_focus_thread',
  'desktop_send_notification',
  'desktop_set_keep_awake',
  'desktop_notify_status',
  'desktop_set_dock_badge',
  // 4. Desktop app bundle updater actions (3)
  'updater_check',
  'updater_install',
  'updater_relaunch',
  // 5. Self-debug secondary GUI process supervisor (4)
  'launch_self_debug_instance',
  'list_self_debug_instances',
  'get_self_debug_logs',
  'stop_self_debug_instance',
] as const;

export type HostOnlyCommand = (typeof HOST_ONLY_COMMAND_LIST)[number];

export const MAX_HOST_ONLY_COMMANDS = 26;

export const HOST_ONLY_COMMANDS: ReadonlySet<string> = new Set<string>(
  HOST_ONLY_COMMAND_LIST,
);

export function isHostOnlyCommand(command: string): command is HostOnlyCommand {
  return HOST_ONLY_COMMANDS.has(command);
}

export function isDesktopTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export class HostCapabilityUnavailableError extends Error {
  readonly command: string;

  constructor(command: string, message?: string) {
    super(message ?? `Desktop host capability "${command}" is unavailable in Web runtime`);
    this.name = 'HostCapabilityUnavailableError';
    this.command = command;
  }
}

export interface HostShellBridgeDeps {
  isDesktopHost?: () => boolean;
  tauriInvoke?: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
  openShellUrl?: (url: string) => Promise<void>;
  clipboard?: {
    readText?: () => Promise<string>;
    writeText?: (text: string) => Promise<void>;
  } | null;
  openWindow?: (
    url?: string,
    target?: string,
    features?: string,
  ) => { opener: unknown; location: { replace: (url: string) => void } } | null;
  createObjectUrl?: (blob: Blob) => string;
  revokeObjectUrl?: (url: string) => void;
  NotificationCtor?: {
    permission: string;
    new (title: string, options?: { body?: string }): unknown;
  } | null;
  hasDocumentFocus?: () => boolean;
  setAppBadge?: (count: number) => Promise<void> | void;
  clearAppBadge?: () => Promise<void> | void;
  scheduleTimer?: (fn: () => void, ms: number) => unknown;
}

async function defaultTauriInvoke<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const mod = await import('@tauri-apps/api/core');
  return mod.invoke<T>(command, args);
}

async function defaultOpenShellUrl(url: string): Promise<void> {
  const mod = await import('@tauri-apps/plugin-shell');
  await mod.open(url);
}

export function createHostShellBridge(
  deps: HostShellBridgeDeps = {},
): HostShellBridge {
  const checkDesktop = deps.isDesktopHost ?? isDesktopTauriRuntime;
  const invokeNative = deps.tauriInvoke ?? defaultTauriInvoke;
  const openNativeUrl = deps.openShellUrl ?? defaultOpenShellUrl;

  const webNotifyState: DesktopNotifyStatus = {
    platform: 'web',
    notificationsSupported:
      typeof window !== 'undefined' && 'Notification' in window,
    notificationBackend: 'web-notification',
    notificationsSent: 0,
    lastNotificationAt: null,
    dockBadgeCount: 0,
    mainWindowFocused: true,
    keepAwakeSupported: false,
    keepAwakeEnabled: false,
    keepAwakeActive: false,
    keepAwakeBackend: 'web-noop',
    keepAwakePid: null,
    keepAwakeStartedAt: null,
  };

  const getClipboard = () => {
    if (deps.clipboard !== undefined) return deps.clipboard;
    return typeof navigator !== 'undefined' ? navigator.clipboard ?? null : null;
  };

  const getNotificationCtor = () => {
    if (deps.NotificationCtor !== undefined) return deps.NotificationCtor;
    if (typeof window !== 'undefined' && 'Notification' in window) {
      return window.Notification as unknown as HostShellBridgeDeps['NotificationCtor'];
    }
    return null;
  };

  const isDocFocused = (): boolean => {
    if (deps.hasDocumentFocus) return deps.hasDocumentFocus();
    if (typeof document !== 'undefined' && typeof document.hasFocus === 'function') {
      return document.hasFocus();
    }
    return true;
  };

  const openWebWindow = (url?: string, target?: string, features?: string) => {
    if (deps.openWindow) return deps.openWindow(url, target, features);
    if (typeof window !== 'undefined' && typeof window.open === 'function') {
      return window.open(url, target, features) as {
        opener: unknown;
        location: { replace: (u: string) => void };
      } | null;
    }
    return null;
  };

  const readClipboardText = async (): Promise<string> => {
    if (checkDesktop()) {
      try {
        return await invokeNative<string>('read_clipboard_text');
      } catch {
        // Fall through to Web Clipboard API when native bridge fails
      }
    }
    const clip = getClipboard();
    if (clip?.readText) {
      return clip.readText();
    }
    return '';
  };

  const writeClipboardText = async (text: string): Promise<void> => {
    const clip = getClipboard();
    if (clip?.writeText) {
      try {
        await clip.writeText(text);
        return;
      } catch {
        // Fall through to native OS clipboard command when WebView blocks async writes
      }
    }
    if (checkDesktop()) {
      await invokeNative<void>('write_clipboard_text', { text });
      return;
    }
    throw new HostCapabilityUnavailableError(
      'write_clipboard_text',
      'Clipboard write unavailable',
    );
  };

  const openExternalUrl = async (rawUrl: string): Promise<void> => {
    const trimmed = rawUrl.trim();
    if (!trimmed || /[\r\n\0]/.test(trimmed)) {
      throw new Error('仅支持打开合法的 http:// 或 https:// 链接');
    }
    let parsed: URL;
    try {
      parsed = new URL(trimmed);
    } catch {
      throw new Error('仅支持打开合法的 http:// 或 https:// 链接');
    }
    if (
      (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') ||
      !parsed.hostname
    ) {
      throw new Error('仅支持打开 http:// 或 https:// 链接');
    }
    if (checkDesktop()) {
      await openNativeUrl(parsed.href);
      return;
    }
    openWebWindow(parsed.href, '_blank', 'noopener,noreferrer');
  };

  const openInEditor = async (path: string, editor: string): Promise<string> => {
    if (checkDesktop()) {
      return invokeNative<string>('open_in_editor', { path, editor });
    }
    return `Web 模式下无法直接拉起本地编辑器 (${editor})：${path}`;
  };

  const openArtifactInBrowser = async (
    params: OpenArtifactBrowserParams,
  ): Promise<string> => {
    if (checkDesktop()) {
      return invokeNative<string>('open_artifact_in_browser', {
        title: params.title,
        format: params.format,
        source: params.source,
        isLightTheme: params.isLightTheme ?? true,
      });
    }
    if (typeof Blob === 'undefined') {
      throw new HostCapabilityUnavailableError(
        'open_artifact_in_browser',
        '当前环境不支持在外部浏览器打开预览',
      );
    }
    const shellDoc = buildBrowserPreviewShellDoc({
      title: params.title,
      format: params.format,
      source: params.source,
      isLightTheme: params.isLightTheme ?? true,
    });
    const blob = new Blob([shellDoc], { type: 'text/html;charset=utf-8' });
    const createUrl =
      deps.createObjectUrl ?? ((b: Blob) => URL.createObjectURL(b));
    const revokeUrl =
      deps.revokeObjectUrl ?? ((u: string) => URL.revokeObjectURL(u));
    const url = createUrl(blob);
    const opened = openWebWindow('', '_blank');
    if (!opened) {
      revokeUrl(url);
      throw new Error('浏览器拦截了新标签页弹窗，请允许弹出窗口后重试');
    }
    try {
      opened.opener = null;
    } catch {
      // Ignore read-only opener in restricted browser contexts
    }
    opened.location.replace(url);
    const schedule =
      deps.scheduleTimer ??
      ((fn: () => void, ms: number) => globalThis.setTimeout(fn, ms));
    schedule(() => revokeUrl(url), 60_000);
    return url;
  };

  const sendDesktopNotification = async (
    params: SendDesktopNotificationParams,
  ): Promise<DesktopNotificationResult> => {
    const cleanTitle = summarizeNotificationText(params.title, {
      maxChars: 48,
      fallback: 'Keel',
    });
    const cleanBody = summarizeNotificationText(params.body, {
      maxChars: 64,
      fallback: '点击回到 Keel 查看详情',
    });
    const cleanSubtitle = params.subtitle
      ? summarizeNotificationText(params.subtitle, {
          maxChars: 48,
          fallback: '',
        }) || null
      : null;

    if (checkDesktop()) {
      return invokeNative<DesktopNotificationResult>('desktop_send_notification', {
        title: cleanTitle,
        body: cleanBody,
        subtitle: cleanSubtitle,
        onlyWhenUnfocused: params.onlyWhenUnfocused ?? null,
      });
    }

    if (params.onlyWhenUnfocused && isDocFocused()) {
      return {
        sent: false,
        skippedFocused: true,
        backend: 'web-notification',
        detail: 'skipped because window is focused',
      };
    }

    let delivered = false;
    const NotificationCtor = getNotificationCtor();
    if (NotificationCtor && NotificationCtor.permission === 'granted') {
      try {
        new NotificationCtor(cleanTitle, {
          body: cleanSubtitle ? `${cleanSubtitle} — ${cleanBody}` : cleanBody,
        });
        delivered = true;
      } catch {
        delivered = false;
      }
    }
    if (delivered) {
      webNotifyState.notificationsSent += 1;
      webNotifyState.lastNotificationAt = new Date().toISOString();
    }
    return {
      sent: delivered,
      skippedFocused: false,
      backend: 'web-notification',
      detail: delivered ? null : 'browser notification permission not granted',
    };
  };

  const trayNotifyThreadEvent = async (
    params: TrayNotifyThreadEventParams,
  ): Promise<DesktopNotificationResult> => {
    const cleanTitle = summarizeNotificationText(params.title, {
      maxChars: 48,
      fallback: 'Keel',
    });
    const cleanBody = summarizeNotificationText(params.body, {
      maxChars: 64,
      fallback: '点击回到 Keel 查看详情',
    });
    const cleanSubtitle = params.subtitle
      ? summarizeNotificationText(params.subtitle, {
          maxChars: 48,
          fallback: '',
        }) || null
      : null;

    if (checkDesktop()) {
      return invokeNative<DesktopNotificationResult>('tray_notify_thread_event', {
        threadId: params.threadId,
        title: cleanTitle,
        body: cleanBody,
        subtitle: cleanSubtitle,
        onlyWhenUnfocused: params.onlyWhenUnfocused ?? true,
      });
    }
    return sendDesktopNotification({
      title: cleanTitle,
      body: cleanBody,
      subtitle: cleanSubtitle,
      onlyWhenUnfocused: params.onlyWhenUnfocused ?? true,
    });
  };

  const setDockBadge = async (count: number): Promise<DesktopNotifyStatus> => {
    const normalized = Math.max(0, Math.floor(count));
    if (checkDesktop()) {
      return invokeNative<DesktopNotifyStatus>('desktop_set_dock_badge', {
        count: normalized,
      });
    }
    webNotifyState.dockBadgeCount = normalized;
    try {
      const nav =
        typeof navigator !== 'undefined'
          ? (navigator as Navigator & {
              setAppBadge?: (c: number) => Promise<void>;
              clearAppBadge?: () => Promise<void>;
            })
          : null;
      if (normalized > 0) {
        if (deps.setAppBadge) {
          await deps.setAppBadge(normalized);
        } else if (nav && typeof nav.setAppBadge === 'function') {
          await nav.setAppBadge(normalized);
        }
      } else if (deps.clearAppBadge) {
        await deps.clearAppBadge();
      } else if (nav && typeof nav.clearAppBadge === 'function') {
        await nav.clearAppBadge();
      }
    } catch {
      // App Badging API is optional in browsers
    }
    return { ...webNotifyState, mainWindowFocused: isDocFocused() };
  };

  const setKeepAwake = async (enabled: boolean): Promise<DesktopNotifyStatus> => {
    if (checkDesktop()) {
      return invokeNative<DesktopNotifyStatus>('desktop_set_keep_awake', {
        enabled,
      });
    }
    webNotifyState.keepAwakeEnabled = enabled;
    webNotifyState.keepAwakeStartedAt = enabled ? new Date().toISOString() : null;
    return { ...webNotifyState, mainWindowFocused: isDocFocused() };
  };

  const getNotifyStatus = async (): Promise<DesktopNotifyStatus> => {
    if (checkDesktop()) {
      return invokeNative<DesktopNotifyStatus>('desktop_notify_status');
    }
    return {
      ...webNotifyState,
      mainWindowFocused: isDocFocused(),
    };
  };

  const toggleDevtools = async (): Promise<boolean> => {
    if (checkDesktop()) {
      return invokeNative<boolean>('toggle_devtools');
    }
    return false;
  };

  const relaunchApp = async (): Promise<void> => {
    if (checkDesktop()) {
      await invokeNative<void>('system_relaunch_app');
      return;
    }
    if (typeof window !== 'undefined' && window.location?.reload) {
      window.location.reload();
    }
  };

  const invokeHost = async <T>(
    command: string,
    args?: Record<string, unknown>,
  ): Promise<T> => {
    if (!isHostOnlyCommand(command)) {
      throw new Error(
        `Command "${command}" is not a HostShell command; route it through KeelTransport.call()`,
      );
    }
    // Always route commands with cross-platform normalization/sanitization through typed handlers
    switch (command) {
      case 'read_clipboard_text':
        return (await readClipboardText()) as T;
      case 'write_clipboard_text':
        await writeClipboardText(String(args?.text ?? ''));
        return undefined as T;
      case 'open_in_editor':
        return (await openInEditor(
          String(args?.path ?? ''),
          String(args?.editor ?? 'VS Code'),
        )) as T;
      case 'open_artifact_in_browser':
        return (await openArtifactInBrowser({
          title: String(args?.title ?? 'Preview'),
          format: args?.format === 'svg' ? 'svg' : 'html',
          source: String(args?.source ?? ''),
          isLightTheme: args?.isLightTheme !== false,
        })) as T;
      case 'desktop_send_notification':
        return (await sendDesktopNotification({
          title: String(args?.title ?? 'Keel'),
          body: String(args?.body ?? ''),
          subtitle: typeof args?.subtitle === 'string' ? args.subtitle : null,
          onlyWhenUnfocused:
            typeof args?.onlyWhenUnfocused === 'boolean'
              ? args.onlyWhenUnfocused
              : null,
        })) as T;
      case 'tray_notify_thread_event':
        return (await trayNotifyThreadEvent({
          threadId: String(args?.threadId ?? ''),
          title: String(args?.title ?? 'Keel'),
          body: String(args?.body ?? ''),
          subtitle: typeof args?.subtitle === 'string' ? args.subtitle : null,
          onlyWhenUnfocused:
            typeof args?.onlyWhenUnfocused === 'boolean'
              ? args.onlyWhenUnfocused
              : true,
        })) as T;
      case 'desktop_set_dock_badge':
        return (await setDockBadge(Number(args?.count ?? 0))) as T;
      case 'desktop_set_keep_awake':
        return (await setKeepAwake(Boolean(args?.enabled))) as T;
      case 'desktop_notify_status':
        return (await getNotifyStatus()) as T;
      case 'toggle_devtools':
        return (await toggleDevtools()) as T;
      case 'system_relaunch_app':
        await relaunchApp();
        return undefined as T;
      default:
        break;
    }
    if (checkDesktop()) {
      return invokeNative<T>(command, args);
    }

    // Graceful Web fallbacks for remaining desktop OS bridge commands
    switch (command) {
      case 'tray_update_summary': {
        const running =
          typeof args?.runningCount === 'number'
            ? args.runningCount
            : Array.isArray(args?.items)
            ? (args.items as Array<{ busy?: boolean }>).filter((t) => t.busy).length
            : 0;
        const summary: TraySummaryStatus = {
          available: false,
          runningCount: running,
          pendingApprovalCount: Number(args?.pendingApprovalCount ?? 0),
          lastNotifiedThreadId: null,
        };
        return summary as T;
      }
      case 'tray_consume_pending_focus_thread':
        return null as T;
      case 'system_setup_probe': {
        const snap: SystemSetupSnapshot = {
          platform: 'web',
          permissions: [],
          proxy: {
            enabled: false,
            httpProxy: null,
            httpsProxy: null,
            socksProxy: null,
            noProxy: [],
            source: 'none',
          },
          needsAttentionCount: 0,
          checkedAt: new Date().toISOString(),
        };
        return snap as T;
      }
      case 'system_open_permission_settings':
        return false as T;
      case 'list_self_debug_instances':
        return ([] as SelfDebugInstanceInfo[]) as T;
      case 'get_self_debug_logs':
        return ([] as SelfDebugLogLine[]) as T;
      case 'launch_self_debug_instance': {
        const res: SelfDebugLaunchResult = {
          instanceId: null,
          pid: null,
          mode: args?.webOnly ? 'web-only' : 'tauri-dev',
          message: 'Web 模式下不支持启动桌面自举子进程',
        };
        return res as T;
      }
      case 'stop_self_debug_instance':
      case 'updater_check':
      case 'updater_install':
      case 'updater_relaunch':
      case 'host_daemon_status':
      case 'host_daemon_ensure':
      case 'host_daemon_drain_restart':
      case 'host_daemon_stop': {
        // Explicit degraded result or error for non-Web capabilities
        if (command === 'updater_check') {
          const res: UpdateCheckResult = {
            currentVersion: 'web',
            latestVersion: 'web',
            releaseTag: '',
            hasUpdate: false,
            releaseName: '',
            releaseNotes: '',
            publishedAt: null,
            htmlUrl: null,
            matchedAsset: null,
            allAssets: [],
            authSource: 'none',
            checkedAt: new Date().toISOString(),
            error: 'Web 模式不支持桌面安装包更新',
          };
          return res as T;
        }
        if (command === 'updater_install') {
          const res: UpdateInstallResult = {
            ok: false,
            version: '',
            downloadedPath: '',
            installedPath: null,
            relaunchTriggered: false,
            readyToRestart: false,
            sha256Verified: false,
            releaseTag: null,
            releaseName: null,
            releaseNotes: null,
            publishedAt: null,
            htmlUrl: null,
            message: 'Web 模式不支持桌面安装包更新',
          };
          return res as T;
        }
        if (command === 'updater_relaunch') {
          const res: UpdateRelaunchResult = {
            ok: false,
            version: '',
            relaunchTriggered: false,
            message: 'Web 模式不支持桌面安装包重启',
          };
          return res as T;
        }
        throw new HostCapabilityUnavailableError(command);
      }
      default:
        throw new HostCapabilityUnavailableError(command);
    }
  };

  return {
    isDesktopHost: checkDesktop,
    isHostOnlyCommand,
    invokeHost,
    readClipboardText,
    writeClipboardText,
    openExternalUrl,
    openInEditor,
    openArtifactInBrowser,
    sendDesktopNotification,
    trayNotifyThreadEvent,
    setDockBadge,
    setKeepAwake,
    getNotifyStatus,
    toggleDevtools,
    relaunchApp,
  };
}

import type { PluginCategory, ThemeId, VendorLogoId } from './ipc';

export type ExtensionSourceKind =
  | 'builtin'
  | 'directory'
  | 'local_link'
  | 'archive'
  | 'git_url';

export type ExtensionManifestFormat = 'builtin' | 'toml_legacy' | 'bundle_v1';

export type ExtensionGrantStatus = 'not_required' | 'granted' | 'grant_pending';

export type SecretProtectionKind = 'os-keyring' | 'unavailable';

export type ExtBundleTarget = 'worker' | 'panel';

export type ExtCallerSurface = 'worker' | 'panel';

export type ExtDispatchMode = 'todo_and_wake' | 'todo_only' | 'chat_message';

export type ExtensionStageTabIcon =
  | 'layers'
  | 'blocks'
  | 'plug'
  | 'kanban'
  | 'globe'
  | 'terminal'
  | 'book-open';

export type ExtensionStatusBarTone = 'neutral' | 'accent' | 'warning' | 'danger';

export type ExtensionCommandAction = 'open_stage_tab' | 'open_settings' | 'worker_command';

export type ExtensionSettingType = 'string' | 'integer' | 'number' | 'boolean';

export type ExtensionSettingFormat = 'text' | 'http-origin' | 'regex';

export type ExtensionHttpMethod = 'GET' | 'HEAD' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

export type ManifestSimpleCapabilityKind =
  | 'storage:own'
  | 'secrets:own'
  | 'settings:own'
  | 'notifications:show'
  | 'shell:openExternal'
  | 'navigation:open'
  | 'bots:list';

export type ManifestCapability =
  | { kind: ManifestSimpleCapabilityKind }
  | {
      kind: 'network:http';
      allowSettingOrigins?: string[];
      allowStaticOrigins?: string[];
      methods: ExtensionHttpMethod[];
    }
  | {
      kind: 'bots:dispatch';
      allowTodoCreate?: boolean;
    };

export interface ExtensionStageTabSchema {
  title: string;
  icon?: ExtensionStageTabIcon;
}

export interface ExtensionStatusBarSchema {
  id: string;
  text: string;
  tooltip?: string;
  tone?: ExtensionStatusBarTone;
  command?: string;
}

export interface ExtensionCommandSchema {
  id: string;
  title: string;
  keywords?: string;
  keybinding?: string;
  action?: ExtensionCommandAction;
}

export interface ExtensionSettingSchema {
  key: string;
  title: string;
  description?: string;
  placeholder?: string;
  type: ExtensionSettingType;
  format?: ExtensionSettingFormat;
  enum?: string[];
  enumLabels?: string[];
  minimum?: number;
  maximum?: number;
  default: string | number | boolean;
}

export interface ExtensionManifestV1 {
  manifestVersion: 1;
  id: string;
  name: string;
  version: string;
  description?: string;
  category?: PluginCategory;
  author?: string;
  vendorLogo?: string;
  execution: 'web-worker';
  entry: {
    worker?: string;
    panel?: string;
  };
  stageTab?: ExtensionStageTabSchema;
  statusBar?: ExtensionStatusBarSchema;
  commands?: ExtensionCommandSchema[];
  settings?: ExtensionSettingSchema[];
  capabilities: ManifestCapability[];
}

export interface ApprovedOriginEntry {
  origin: string;
  methods: string[];
  settingKey?: string | null;
  approvedAt: string;
}

export interface PendingOriginPrompt {
  settingKey: string;
  origin: string;
  methods: string[];
}

export interface ExtensionDescriptor {
  id: string;
  name: string;
  version: string;
  category: PluginCategory | string;
  author: string;
  desc: string;
  vendorLogo?: VendorLogoId | string | null;
  sourceKind: ExtensionSourceKind;
  manifestFormat: ExtensionManifestFormat;
  sourcePath?: string | null;
  isSymlink: boolean;
  hasShadowedDirectory: boolean;
  bundleSha256?: string | null;
  lastReloadedAt?: string | null;
  installed: boolean;
  connected?: boolean | null;
  panelEnabled?: boolean | null;
  grantStatus: ExtensionGrantStatus;
  capabilityFingerprint?: string | null;
  grantedCapabilities: ManifestCapability[];
  approvedOrigins: ApprovedOriginEntry[];
  pendingOrigins: PendingOriginPrompt[];
  secretProtection: SecretProtectionKind;
  manifest?: ExtensionManifestV1 | null;
  loadError?: string | null;
}

export interface ExtToggleRequest {
  extId: string;
  installed: boolean;
  approveCapabilities?: boolean;
}

export interface ExtReloadResult {
  descriptor: ExtensionDescriptor;
  bundleChanged: boolean;
  reconsentRequired: boolean;
  previousCapabilities: ManifestCapability[];
}

export interface ExtRemoveRequest {
  extId: string;
  purgeDataAndSecrets?: boolean;
}

export interface ExtRemoveResult {
  extId: string;
  removedSourceKind: ExtensionSourceKind;
  filesDeleted: boolean;
  dataPurged: boolean;
  fallbackDescriptor?: ExtensionDescriptor | null;
}

export interface ExtApproveOriginRequest {
  extId: string;
  origin: string;
  settingKey?: string | null;
  methods?: string[];
  revoke?: boolean;
}

export interface ExtensionGrantRecord {
  extId: string;
  capabilityFingerprint: string;
  approvedOrigins: ApprovedOriginEntry[];
  updatedAt: string;
}

export interface ExtReadBundleRequest {
  extId: string;
  target: ExtBundleTarget;
}

export interface ExtBundlePayload {
  extId: string;
  version: string;
  target: ExtBundleTarget;
  entryPath: string;
  content: string;
  mimeType: string;
  sha256: string;
}

export interface ExtHostCallRequest {
  extId: string;
  caller: ExtCallerSurface;
  requestId: string;
  method: string;
  params?: unknown;
  userGesture?: boolean;
}

export interface ExtHostError {
  code: string;
  message: string;
  detail?: unknown;
}

export interface ExtHostCallResponse {
  ok: boolean;
  requestId: string;
  result?: unknown;
  error?: ExtHostError;
}

export interface ExtRegistryUpdatedEvent {
  extId: string;
  installed: boolean;
  sourceKind: ExtensionSourceKind;
}

export interface ExtReloadedEvent {
  extId: string;
  version: string;
  bundleSha256: string;
  reconsentRequired: boolean;
  previousCapabilities?: ManifestCapability[];
  currentCapabilities?: ManifestCapability[];
}

export interface ExtRemovedEvent {
  extId: string;
  removedSourceKind: ExtensionSourceKind;
  hasFallback: boolean;
}

export interface ExtGrantsUpdatedEvent {
  extId: string;
  approvedOrigins: ApprovedOriginEntry[];
}

export interface ExtSettingsChangedEvent {
  extId: string;
  key: string;
  settings: Record<string, unknown>;
}

export interface ExtOriginApprovalNeededEvent {
  extId: string;
  extName: string;
  origin: string;
  settingKey: string;
  methods: string[];
}

export interface ExtNavigateEvent {
  extId?: string;
  target: string;
}

/* ── Dual-Sandbox Messaging Protocol Envelopes (Spec 4.4.1) ── */

export const EXTENSION_PANEL_CHANNEL = 'keel-ext-panel-v1' as const;
export const EXTENSION_WORKER_CHANNEL = 'keel-ext-worker-v1' as const;

export type PanelAllowedHostMethod =
  | 'settings.get'
  | 'settings.set'
  | 'storage.get'
  | 'storage.set'
  | 'storage.delete'
  | 'shell.openExternal'
  | 'navigation.open';

export type PanelToHostEnvelope =
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'panel.ready';
      panelId: string;
    }
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'plugin.request';
      requestId: string;
      name: string;
      input?: unknown;
    }
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'host.call';
      requestId: string;
      method: PanelAllowedHostMethod;
      params?: unknown;
      userGesture?: boolean;
    }
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'ui.openSettings';
    };

export type HostToPanelEnvelope =
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'host.init';
      extId: string;
      panelId: string;
      grantedCapabilities: string[];
      themeId: ThemeId;
      cssVars: Record<string, string>;
      settings: Record<string, unknown>;
    }
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'theme.sync';
      themeId: ThemeId;
      cssVars: Record<string, string>;
    }
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'settings.changed';
      key: string;
      value: unknown;
      settings: Record<string, unknown>;
    }
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'worker.event';
      event: string;
      payload?: unknown;
    }
  | {
      channel: typeof EXTENSION_PANEL_CHANNEL;
      nonce: string;
      kind: 'rpc.response';
      requestId: string;
      ok: boolean;
      result?: unknown;
      error?: ExtHostError;
    };

export interface ExtensionStatusBarItemPayload {
  id: string;
  text: string;
  tooltip?: string;
  tone?: ExtensionStatusBarTone;
  command?: string;
  visible?: boolean;
}

export type WorkerToHostEnvelope =
  | { channel: typeof EXTENSION_WORKER_CHANNEL; kind: 'worker.ready' }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'host.call';
      requestId: string;
      method: string;
      params?: unknown;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'panel.response';
      requestId: string;
      ok: boolean;
      result?: unknown;
      error?: { code: string; message: string };
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'panel.event';
      event: string;
      payload?: unknown;
      targetPanelId?: string;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'command.response';
      requestId: string;
      ok: boolean;
      result?: unknown;
      error?: { code: string; message: string };
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'statusBar.update';
      item: ExtensionStatusBarItemPayload;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'worker.log';
      level: 'info' | 'warn' | 'error';
      message: string;
    };

export type HostToWorkerEnvelope =
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'worker.init';
      extId: string;
      version: string;
      grantedCapabilities: string[];
      settings: Record<string, unknown>;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'rpc.response';
      requestId: string;
      ok: boolean;
      result?: unknown;
      error?: ExtHostError;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'panel.request';
      requestId: string;
      panelId: string;
      name: string;
      input?: unknown;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'panel.closed';
      panelId: string;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'command.invoke';
      requestId: string;
      commandId: string;
      args?: unknown;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'settings.changed';
      key: string;
      value: unknown;
      settings: Record<string, unknown>;
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'grants.changed';
      approvedOrigins: ApprovedOriginEntry[];
    }
  | {
      channel: typeof EXTENSION_WORKER_CHANNEL;
      kind: 'worker.deactivate';
    };

export interface ExtensionStatusBarState extends ExtensionStatusBarItemPayload {
  extId: string;
  extName: string;
  updatedAtMs: number;
}

export interface ExtensionStatusBarPillProps {
  id: string;
  text: string;
  tooltip?: string;
  tone?: ExtensionStatusBarTone;
  onClick: () => void;
}

export const EXT_ERROR_CODES = {
  EXT_NOT_FOUND: 'ERR_EXT_NOT_FOUND',
  EXT_DISABLED: 'ERR_EXT_DISABLED',
  RESERVED_EXTENSION_ID: 'ERR_RESERVED_EXTENSION_ID',
  BUILTIN_IMMUTABLE: 'ERR_BUILTIN_IMMUTABLE',
  CONFLICT_LOCAL_LINK: 'ERR_CONFLICT_LOCAL_LINK',
  ARCHIVE_INVALID: 'ERR_ARCHIVE_INVALID',
  SOURCE_KIND_UNSUPPORTED: 'ERR_SOURCE_KIND_UNSUPPORTED',
  INVALID_BUNDLE_PATH: 'ERR_INVALID_BUNDLE_PATH',
  CAPABILITY_DENIED: 'ERR_CAPABILITY_DENIED',
  CAPABILITY_RECONSENT_REQUIRED: 'ERR_CAPABILITY_RECONSENT_REQUIRED',
  ORIGIN_APPROVAL_REQUIRED: 'ERR_ORIGIN_APPROVAL_REQUIRED',
  SSRF_BLOCKED: 'ERR_SSRF_BLOCKED',
  METHOD_NOT_ALLOWED: 'ERR_METHOD_NOT_ALLOWED',
  KEYRING_UNAVAILABLE: 'ERR_KEYRING_UNAVAILABLE',
  QUOTA_EXCEEDED: 'ERR_QUOTA_EXCEEDED',
  RATE_LIMITED: 'ERR_RATE_LIMITED',
  USER_GESTURE_REQUIRED: 'ERR_USER_GESTURE_REQUIRED',
  INVALID_PARAMS: 'ERR_INVALID_PARAMS',
  BOT_NOT_FOUND: 'ERR_BOT_NOT_FOUND',
  NODE_REVOKED: 'ERR_NODE_REVOKED',
  NETWORK_TIMEOUT: 'ERR_NETWORK_TIMEOUT',
  UPSTREAM_HTTP: 'ERR_UPSTREAM_HTTP',
  INTERNAL: 'ERR_INTERNAL',
} as const;

export type ExtErrorCode = (typeof EXT_ERROR_CODES)[keyof typeof EXT_ERROR_CODES];

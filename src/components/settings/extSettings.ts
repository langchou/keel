import { useCallback, useEffect, useState } from 'react';
import { ipc } from '../../lib/ipc';
import type { ExtendedAppSettings, PermissionMode } from '../../types/ipc';

export const EXT_SETTINGS_STORAGE_KEY = 'keel:settings:ext:v1';

export type EnginePermissionOverride = 'inherit' | PermissionMode;
export type EffortPreference = 'auto' | 'low' | 'medium' | 'high';
export type SubagentIsolation = 'shared' | 'worktree';
export type ProactiveDelegationMode = 'auto' | 'ask' | 'manual';
export type ParallelSplitPolicy = 'conservative' | 'auto' | 'aggressive';
export type SubagentModelPolicy = 'main_agent' | 'same_as_parent' | 'fast_preferred';
export type BotMemoryPolicy = 'auto' | 'read_only' | 'isolated';
export type WarmCacheTtl = 'ephemeral' | '24h' | '72h';
export type WorktreeRootStrategy = 'repo_hidden' | 'keel_data_dir' | 'sibling';
export type TerminalShellPref = 'system' | '/bin/zsh' | '/bin/bash' | 'fish' | 'pwsh';

export interface ExternalMcpServer {
  id: string;
  name: string;
  transport: 'stdio' | 'http';
  commandOrUrl: string;
  args: string;
  enabled: boolean;
}

export interface KeelExtSettings {
  /* AI Engines per-engine preferences */
  enginePermissions: Record<string, EnginePermissionOverride>;
  enginePreferredModel: Record<string, string>;
  enginePreferredEffort: Record<string, EffortPreference>;

  /* External MCP server registry */
  externalMcpServers: ExternalMcpServer[];

  /* Orchestration & Sub-threads */
  maxConcurrentSubagents: number;
  defaultIsolation: SubagentIsolation;
  proactiveDelegation: ProactiveDelegationMode;
  autoReviewAfterDiff: boolean;
  autoVerifyTests: boolean;
  parallelSplitPolicy: ParallelSplitPolicy;
  subagentModelPolicy: SubagentModelPolicy;
  autoWakeupSummary: boolean;
  highRiskTwoStepConfirm: boolean;

  /* Memory & Firewall */
  injectL1: boolean;
  injectL2: boolean;
  injectL3: boolean;
  botPrivateMemoryPolicy: BotMemoryPolicy;
  crossProjectIsolationGuard: boolean;
  autoRedactSecretsInMemory: boolean;

  /* Personal Mesh & Privacy */
  privateRelayUrl: string;
  preferLanDirect: boolean;
  clashFakeIpBypass: boolean;
  autoAdvertiseCapabilities: boolean;

  /* Storage & Workspace Cleanup */
  hostFreeFloorGb: number;
  warmCacheTtl: WarmCacheTtl;
  bareMirrorRetentionDays: number;
  extraShadowWipExcludes: string[];

  /* Remote Viewport & Port Security */
  remoteControlledGuardMode: boolean;
  requireHumanApprovalForControl: boolean;
  auditRemoteExecLog: boolean;

  /* Appearance & General */
  compactDensity: boolean;
  cjkImeEnterGuard: boolean;
  defaultWorkspaceDir: string;
  terminalShell: TerminalShellPref;
  desktopNotificationsEnabled: boolean;
  keepAwakeWhileRunning: boolean;
  showMascotPet: boolean;

  /* Git & Worktree */
  defaultBaseBranch: string;
  worktreeRootStrategy: WorktreeRootStrategy;
  dirtyWorktreeProtection: boolean;
  shadowWipRefNamespace: string;
  autoPruneStaleWorktrees: boolean;
  staleWorktreeDays: number;
}

export const DEFAULT_EXT_SETTINGS: KeelExtSettings = {
  enginePermissions: {},
  enginePreferredModel: {},
  enginePreferredEffort: {},

  externalMcpServers: [],

  maxConcurrentSubagents: 4,
  defaultIsolation: 'worktree',
  proactiveDelegation: 'ask',
  autoReviewAfterDiff: false,
  autoVerifyTests: false,
  parallelSplitPolicy: 'conservative',
  subagentModelPolicy: 'same_as_parent',
  autoWakeupSummary: true,
  highRiskTwoStepConfirm: true,

  injectL1: true,
  injectL2: true,
  injectL3: true,
  botPrivateMemoryPolicy: 'auto',
  crossProjectIsolationGuard: true,
  autoRedactSecretsInMemory: true,

  privateRelayUrl: '',
  preferLanDirect: true,
  clashFakeIpBypass: true,
  autoAdvertiseCapabilities: true,

  hostFreeFloorGb: 10,
  warmCacheTtl: '24h',
  bareMirrorRetentionDays: 14,
  extraShadowWipExcludes: [],

  remoteControlledGuardMode: true,
  requireHumanApprovalForControl: true,
  auditRemoteExecLog: true,

  compactDensity: false,
  cjkImeEnterGuard: true,
  defaultWorkspaceDir: '~/code',
  terminalShell: 'system',
  desktopNotificationsEnabled: true,
  keepAwakeWhileRunning: false,
  showMascotPet: true,

  defaultBaseBranch: 'main',
  worktreeRootStrategy: 'repo_hidden',
  dirtyWorktreeProtection: true,
  shadowWipRefNamespace: 'refs/keel/wip/*',
  autoPruneStaleWorktrees: true,
  staleWorktreeDays: 14,
};

const listeners = new Set<() => void>();
let backendHydrationStarted = false;

function notifyListeners() {
  for (const fn of listeners) fn();
}

function mergeExtSettings(parsed: Partial<KeelExtSettings> | Partial<ExtendedAppSettings>): KeelExtSettings {
  return {
    ...DEFAULT_EXT_SETTINGS,
    ...(parsed as Partial<KeelExtSettings>),
    enginePermissions: {
      ...DEFAULT_EXT_SETTINGS.enginePermissions,
      ...((parsed.enginePermissions as Record<string, EnginePermissionOverride> | undefined) ?? {}),
    },
    enginePreferredModel: {
      ...DEFAULT_EXT_SETTINGS.enginePreferredModel,
      ...(parsed.enginePreferredModel ?? {}),
    },
    enginePreferredEffort: {
      ...DEFAULT_EXT_SETTINGS.enginePreferredEffort,
      ...((parsed.enginePreferredEffort as Record<string, EffortPreference> | undefined) ?? {}),
    },
    externalMcpServers: Array.isArray(parsed.externalMcpServers)
      ? (parsed.externalMcpServers as ExternalMcpServer[])
      : DEFAULT_EXT_SETTINGS.externalMcpServers,
    extraShadowWipExcludes: Array.isArray(parsed.extraShadowWipExcludes)
      ? parsed.extraShadowWipExcludes
      : DEFAULT_EXT_SETTINGS.extraShadowWipExcludes,
    desktopNotificationsEnabled:
      typeof parsed.desktopNotificationsEnabled === 'boolean'
        ? parsed.desktopNotificationsEnabled
        : DEFAULT_EXT_SETTINGS.desktopNotificationsEnabled,
    keepAwakeWhileRunning:
      typeof parsed.keepAwakeWhileRunning === 'boolean'
        ? parsed.keepAwakeWhileRunning
        : DEFAULT_EXT_SETTINGS.keepAwakeWhileRunning,
    showMascotPet:
      typeof parsed.showMascotPet === 'boolean'
        ? parsed.showMascotPet
        : DEFAULT_EXT_SETTINGS.showMascotPet,
  };
}

export function loadExtSettings(): KeelExtSettings {
  if (typeof window === 'undefined') return { ...DEFAULT_EXT_SETTINGS };
  try {
    const raw = window.localStorage.getItem(EXT_SETTINGS_STORAGE_KEY);
    if (!raw) return { ...DEFAULT_EXT_SETTINGS };
    const parsed = JSON.parse(raw) as Partial<KeelExtSettings>;
    return mergeExtSettings(parsed);
  } catch {
    return { ...DEFAULT_EXT_SETTINGS };
  }
}

export function saveExtSettings(
  next: KeelExtSettings,
  opts?: { syncBackend?: boolean; patch?: Partial<ExtendedAppSettings> },
): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(EXT_SETTINGS_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // ignore storage quota failures in restricted contexts
  }
  applyExtSettingsSideEffects(next);
  notifyListeners();
  if (opts?.syncBackend !== false) {
    const payload = (opts?.patch ?? next) as Partial<ExtendedAppSettings>;
    void ipc.updateExtendedSettings(payload).catch(() => {
      // keep localStorage warm cache on non-Tauri or transient error
    });
  }
}

export async function hydrateExtSettingsFromBackend(): Promise<KeelExtSettings> {
  backendHydrationStarted = true;
  const localCurrent = loadExtSettings();
  try {
    const remote = await ipc.getExtendedSettings();
    const merged = mergeExtSettings({ ...localCurrent, ...remote });
    saveExtSettings(merged, { syncBackend: false });
    return merged;
  } catch {
    return localCurrent;
  }
}

export function applyExtSettingsSideEffects(settings: KeelExtSettings): void {
  if (typeof document === 'undefined') return;
  if (settings.compactDensity) {
    document.documentElement.setAttribute('data-density', 'compact');
  } else {
    document.documentElement.removeAttribute('data-density');
  }
}

export function useExtSettings(): [
  KeelExtSettings,
  (patch: Partial<KeelExtSettings> | ((prev: KeelExtSettings) => KeelExtSettings)) => void,
] {
  const [state, setState] = useState<KeelExtSettings>(() => {
    const initial = loadExtSettings();
    applyExtSettingsSideEffects(initial);
    return initial;
  });

  useEffect(() => {
    const sync = () => setState(loadExtSettings());
    listeners.add(sync);
    const onStorage = (e: StorageEvent) => {
      if (e.key === EXT_SETTINGS_STORAGE_KEY) sync();
    };
    window.addEventListener('storage', onStorage);
    if (!backendHydrationStarted) {
      void hydrateExtSettingsFromBackend();
    }
    return () => {
      listeners.delete(sync);
      window.removeEventListener('storage', onStorage);
    };
  }, []);

  const update = useCallback(
    (patch: Partial<KeelExtSettings> | ((prev: KeelExtSettings) => KeelExtSettings)) => {
      const current = loadExtSettings();
      const next = typeof patch === 'function' ? patch(current) : { ...current, ...patch };
      saveExtSettings(next, {
        syncBackend: true,
        patch: typeof patch === 'function' ? (next as Partial<ExtendedAppSettings>) : (patch as Partial<ExtendedAppSettings>),
      });
      setState(next);
    },
    [],
  );

  return [state, update];
}

export function matchesSearchQuery(query: string, ...haystacks: Array<string | undefined | null>): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return false;
  const combined = haystacks.filter(Boolean).join(' ').toLowerCase();
  return q.split(/\s+/).every((token) => combined.includes(token));
}

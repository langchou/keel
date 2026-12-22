import { useCallback, useEffect, useState } from 'react';
import { ipc } from '../../lib/ipc';
import type { ExtendedAppSettings } from '../../types/ipc';

export const EXT_SETTINGS_STORAGE_KEY = 'keel:settings:ext:v1';

export type ProactiveDelegationMode = 'auto' | 'ask' | 'manual';
export type SubagentModelPolicy = 'main_agent' | 'same_as_parent' | 'fast_preferred';
export type TerminalShellPref = 'system' | '/bin/zsh' | '/bin/bash' | 'fish' | 'pwsh';

const VALID_PROACTIVE_MODES = new Set<ProactiveDelegationMode>(['auto', 'ask', 'manual']);
const VALID_SUBAGENT_POLICIES = new Set<SubagentModelPolicy>([
  'main_agent',
  'same_as_parent',
  'fast_preferred',
]);
const VALID_TERMINAL_SHELLS = new Set<TerminalShellPref>([
  'system',
  '/bin/zsh',
  '/bin/bash',
  'fish',
  'pwsh',
]);

/** Strictly the 12 runtime-wired extended settings fields (zero placebo fields). */
export interface KeelExtSettings {
  /* Orchestration & Sub-threads (4) */
  proactiveDelegation: ProactiveDelegationMode;
  autoReviewAfterDiff: boolean;
  autoVerifyTests: boolean;
  subagentModelPolicy: SubagentModelPolicy;

  /* Layered Memory Injection (3) */
  injectL1: boolean;
  injectL2: boolean;
  injectL3: boolean;

  /* Appearance, Terminal & Notifications (4) */
  compactDensity: boolean;
  terminalShell: TerminalShellPref;
  desktopNotificationsEnabled: boolean;
  keepAwakeWhileRunning: boolean;

  /* Git Base Branch (1) */
  defaultBaseBranch: string;
}

export const ACTIVE_EXT_SETTINGS_KEYS: ReadonlyArray<keyof KeelExtSettings> = [
  'proactiveDelegation',
  'autoReviewAfterDiff',
  'autoVerifyTests',
  'subagentModelPolicy',
  'injectL1',
  'injectL2',
  'injectL3',
  'compactDensity',
  'terminalShell',
  'desktopNotificationsEnabled',
  'keepAwakeWhileRunning',
  'defaultBaseBranch',
];

export const DEFAULT_EXT_SETTINGS: KeelExtSettings = {
  proactiveDelegation: 'ask',
  autoReviewAfterDiff: false,
  autoVerifyTests: false,
  subagentModelPolicy: 'same_as_parent',

  injectL1: true,
  injectL2: true,
  injectL3: true,

  compactDensity: false,
  terminalShell: 'system',
  desktopNotificationsEnabled: true,
  keepAwakeWhileRunning: false,

  defaultBaseBranch: 'main',
};

const listeners = new Set<() => void>();
let backendHydrationStarted = false;

function notifyListeners() {
  for (const fn of listeners) fn();
}

function pickCleanPatch(
  patch: Partial<KeelExtSettings>,
): Partial<ExtendedAppSettings> {
  const clean: Partial<KeelExtSettings> = {};
  for (const key of ACTIVE_EXT_SETTINGS_KEYS) {
    if (Object.prototype.hasOwnProperty.call(patch, key) && patch[key] !== undefined) {
      (clean as Record<string, unknown>)[key] = patch[key];
    }
  }
  return clean as Partial<ExtendedAppSettings>;
}

export function mergeExtSettings(
  parsed: Partial<KeelExtSettings> | Partial<ExtendedAppSettings> | null | undefined,
): KeelExtSettings {
  const src = (parsed ?? {}) as Partial<KeelExtSettings>;
  const proactiveDelegation = VALID_PROACTIVE_MODES.has(src.proactiveDelegation as ProactiveDelegationMode)
    ? (src.proactiveDelegation as ProactiveDelegationMode)
    : DEFAULT_EXT_SETTINGS.proactiveDelegation;
  const subagentModelPolicy = VALID_SUBAGENT_POLICIES.has(src.subagentModelPolicy as SubagentModelPolicy)
    ? (src.subagentModelPolicy as SubagentModelPolicy)
    : DEFAULT_EXT_SETTINGS.subagentModelPolicy;
  const terminalShell = VALID_TERMINAL_SHELLS.has(src.terminalShell as TerminalShellPref)
    ? (src.terminalShell as TerminalShellPref)
    : DEFAULT_EXT_SETTINGS.terminalShell;
  const defaultBaseBranch =
    typeof src.defaultBaseBranch === 'string' && src.defaultBaseBranch.trim().length > 0
      ? src.defaultBaseBranch.trim()
      : DEFAULT_EXT_SETTINGS.defaultBaseBranch;

  return {
    proactiveDelegation,
    autoReviewAfterDiff:
      typeof src.autoReviewAfterDiff === 'boolean'
        ? src.autoReviewAfterDiff
        : DEFAULT_EXT_SETTINGS.autoReviewAfterDiff,
    autoVerifyTests:
      typeof src.autoVerifyTests === 'boolean'
        ? src.autoVerifyTests
        : DEFAULT_EXT_SETTINGS.autoVerifyTests,
    subagentModelPolicy,

    injectL1:
      typeof src.injectL1 === 'boolean' ? src.injectL1 : DEFAULT_EXT_SETTINGS.injectL1,
    injectL2:
      typeof src.injectL2 === 'boolean' ? src.injectL2 : DEFAULT_EXT_SETTINGS.injectL2,
    injectL3:
      typeof src.injectL3 === 'boolean' ? src.injectL3 : DEFAULT_EXT_SETTINGS.injectL3,

    compactDensity:
      typeof src.compactDensity === 'boolean'
        ? src.compactDensity
        : DEFAULT_EXT_SETTINGS.compactDensity,
    terminalShell,
    desktopNotificationsEnabled:
      typeof src.desktopNotificationsEnabled === 'boolean'
        ? src.desktopNotificationsEnabled
        : DEFAULT_EXT_SETTINGS.desktopNotificationsEnabled,
    keepAwakeWhileRunning:
      typeof src.keepAwakeWhileRunning === 'boolean'
        ? src.keepAwakeWhileRunning
        : DEFAULT_EXT_SETTINGS.keepAwakeWhileRunning,

    defaultBaseBranch,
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
  opts?: { syncBackend?: boolean; patch?: Partial<KeelExtSettings> },
): void {
  const cleanNext = mergeExtSettings(next);
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(EXT_SETTINGS_STORAGE_KEY, JSON.stringify(cleanNext));
  } catch {
    // ignore storage quota failures in restricted contexts
  }
  applyExtSettingsSideEffects(cleanNext);
  notifyListeners();
  if (opts?.syncBackend !== false) {
    const payload = pickCleanPatch(opts?.patch ?? cleanNext);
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
      const next = mergeExtSettings(
        typeof patch === 'function' ? patch(current) : { ...current, ...patch },
      );
      saveExtSettings(next, {
        syncBackend: true,
        patch: typeof patch === 'function' ? next : patch,
      });
      setState(next);
    },
    [],
  );

  return [state, update];
}

export function matchesSearchQuery(
  query: string,
  ...haystacks: Array<string | undefined | null>
): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return false;
  const combined = haystacks.filter(Boolean).join(' ').toLowerCase();
  return q.split(/\s+/).every((token) => combined.includes(token));
}

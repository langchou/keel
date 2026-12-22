import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  Copy,
  Eye,
  EyeOff,
  KeyRound,
  LoaderCircle,
  Plus,
  RotateCw,
  Shield,
  ShieldAlert,
  ShieldCheck,
  Terminal,
  Trash,
  Zap,
} from 'kubai-icons-react/line';
import { ipc } from '../../lib/ipc';
import type {
  AcpLoginResult,
  AcpTestResult,
  AgyDaemonStatus,
  AppSettings,
  CustomAcpAgent,
  EngineId,
  EngineInfo,
  PermissionMode,
} from '../../types/ipc';
import { CollapseRegion } from '../motion/CollapseRegion';
import { ENGINE_META, ENGINE_ORDER, EngineLogo } from '../VendorLogo';
import {
  matchesSearchQuery,
  useExtSettings,
  type EffortPreference,
  type EnginePermissionOverride,
} from './extSettings';

export interface ProvidersSectionProps {
  settings: AppSettings;
  engines: EngineInfo[];
  probing?: boolean;
  searchQuery?: string;
  initialExpandedEngine?: EngineId | null;
  onUpdateSettings: (next: AppSettings, toastMsg?: string) => Promise<void>;
  onRefreshEngines: () => Promise<void>;
  onReopenOnboarding?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

interface EnvEntry {
  key: string;
  value: string;
}

interface EngineDraft {
  binaryPath: string;
  extraArgsText: string;
  envEntries: EnvEntry[];
}

const PERMISSION_OPTIONS: ReadonlyArray<{
  id: PermissionMode;
  label: string;
  shortDesc: string;
}> = [
  { id: 'supervised', label: '每次询问', shortDesc: '每次写入文件或执行命令前请求确认' },
  { id: 'auto_edits', label: '仅高危询问', shortDesc: '自动批准常规编辑，仅高危操作二次确认' },
  { id: 'full_access', label: '完全访问', shortDesc: '自动批准全部常规工具操作' },
];

const EFFORT_OPTIONS: ReadonlyArray<{ id: EffortPreference; label: string }> = [
  { id: 'auto', label: '自动' },
  { id: 'low', label: '低' },
  { id: 'medium', label: '中' },
  { id: 'high', label: '高' },
];

function parseArgsText(raw: string): string[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  const matches = trimmed.match(/(?:[^\s"']+|"[^"]*"|'[^']*')+/g) ?? [];
  return matches.map((tok) => tok.replace(/^(['"])(.*)\1$/, '$2'));
}

function envRecordToEntries(env?: Record<string, string>): EnvEntry[] {
  if (!env) return [];
  return Object.entries(env).map(([key, value]) => ({ key, value }));
}

function envEntriesToRecord(entries: EnvEntry[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const row of entries) {
    const k = row.key.trim();
    if (k) out[k] = row.value;
  }
  return out;
}

function isSecretKey(key: string): boolean {
  return /(key|token|secret|password|auth)/i.test(key);
}

function renderPermissionShield(mode: PermissionMode) {
  if (mode === 'full_access') {
    return <ShieldAlert size={14} strokeWidth={1.7} className="ks-shield-full" trigger="none" />;
  }
  if (mode === 'auto_edits') {
    return <ShieldCheck size={14} strokeWidth={1.7} className="ks-shield-auto" trigger="none" />;
  }
  return <Shield size={14} strokeWidth={1.7} className="ks-shield-supervised" trigger="none" />;
}

function getPermissionLabel(mode: PermissionMode): string {
  return PERMISSION_OPTIONS.find((p) => p.id === mode)?.label ?? '仅高危询问';
}

export function ProvidersSection({
  settings,
  engines,
  probing = false,
  searchQuery = '',
  initialExpandedEngine,
  onUpdateSettings,
  onRefreshEngines,
  onReopenOnboarding,
  onNotify,
}: ProvidersSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [expandedEngine, setExpandedEngine] = useState<string | null>(initialExpandedEngine ?? null);
  const [uninstalledOpen, setUninstalledOpen] = useState(false);

  // Sleek popover dropdowns for Default Engine & Global Permission
  const [engineMenuOpen, setEngineMenuOpen] = useState(false);
  const [permMenuOpen, setPermMenuOpen] = useState(false);
  const engineMenuRef = useRef<HTMLDivElement | null>(null);
  const permMenuRef = useRef<HTMLDivElement | null>(null);

  const engineById = useMemo(() => new Map(engines.map((e) => [e.id, e])), [engines]);

  // Dynamically combine ENGINE_ORDER and any extra engines discovered by backend (future-proof for 18+ engines)
  const allEngineIds = useMemo(() => {
    const seen = new Set<string>();
    const list: EngineId[] = [];
    for (const eid of ENGINE_ORDER) {
      if (!seen.has(eid)) {
        seen.add(eid);
        list.push(eid);
      }
    }
    for (const info of engines) {
      if (!seen.has(info.id)) {
        seen.add(info.id);
        list.push(info.id);
      }
    }
    return list;
  }, [engines]);

  const getEngineMeta = (eid: EngineId) => {
    const known = ENGINE_META[eid];
    const info = engineById.get(eid);
    if (known) {
      return {
        id: eid,
        name: info?.name || known.name,
        cmd: info?.defaultArgs?.length
          ? `${info.binary} ${info.defaultArgs.join(' ')}`
          : info?.binary || known.cmd,
        defaultBinary: info?.binary || known.defaultBinary,
      };
    }
    return {
      id: eid,
      name: info?.name || eid,
      cmd: info?.defaultArgs?.length
        ? `${info.binary} ${info.defaultArgs.join(' ')}`
        : info?.binary || String(eid).toLowerCase(),
      defaultBinary: info?.binary || String(eid).toLowerCase(),
    };
  };

  const [drafts, setDrafts] = useState<Record<string, EngineDraft>>(() => {
    const map: Record<string, EngineDraft> = {};
    for (const eid of allEngineIds) {
      const ov = settings.acpOverrides?.[eid];
      map[eid] = {
        binaryPath: ov?.binaryPath ?? '',
        extraArgsText: (ov?.extraArgs ?? []).join(' '),
        envEntries: envRecordToEntries(ov?.env),
      };
    }
    return map;
  });

  const [testingKey, setTestingKey] = useState<string | null>(null);
  const [testResults, setTestResults] = useState<Record<string, AcpTestResult>>({});
  const [revealedSecrets, setRevealedSecrets] = useState<Record<string, boolean>>({});
  const [agyDaemon, setAgyDaemon] = useState<AgyDaemonStatus | null>(null);
  const [loadingAgyDaemon, setLoadingAgyDaemon] = useState(false);
  const [loggingInKey, setLoggingInKey] = useState<string | null>(null);
  const [loginResults, setLoginResults] = useState<Record<string, AcpLoginResult>>({});

  const refreshAgyDaemon = useCallback(
    async (silent = false) => {
      setLoadingAgyDaemon(true);
      try {
        const snap = await ipc.getAgyDaemonStatus();
        setAgyDaemon(snap);
      } catch (err) {
        if (!silent) {
          onNotify?.(`刷新 Antigravity Daemon 状态失败：${String(err)}`, 'amber');
        }
      } finally {
        setLoadingAgyDaemon(false);
      }
    },
    [onNotify],
  );

  useEffect(() => {
    void refreshAgyDaemon(true);
  }, [refreshAgyDaemon]);

  const runEngineLogin = useCallback(
    async (eid: EngineId) => {
      setLoggingInKey(eid);
      try {
        const res = await ipc.loginAcpEngine(eid);
        setLoginResults((prev) => ({ ...prev, [eid]: res }));
        onNotify?.(
          res.ok
            ? res.message || `${getEngineMeta(eid).name} 登录流程已启动`
            : res.message || `${getEngineMeta(eid).name} 登录未完成`,
          res.ok ? 'emerald' : 'amber',
        );
        if (eid === 'AGY') {
          void refreshAgyDaemon(true);
        }
      } catch (err) {
        onNotify?.(`启动登录失败：${String(err)}`, 'amber');
      } finally {
        setLoggingInKey(null);
      }
    },
    [onNotify, refreshAgyDaemon],
  );

  // Custom local ACP agent creator
  const [addingCustom, setAddingCustom] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [customName, setCustomName] = useState('');
  const [customCmd, setCustomCmd] = useState('');
  const [customArgsText, setCustomArgsText] = useState('');
  const [customEnvEntries, setCustomEnvEntries] = useState<EnvEntry[]>([]);

  useEffect(() => {
    const onDocClick = (e: MouseEvent) => {
      if (engineMenuRef.current && !engineMenuRef.current.contains(e.target as Node)) {
        setEngineMenuOpen(false);
      }
      if (permMenuRef.current && !permMenuRef.current.contains(e.target as Node)) {
        setPermMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setEngineMenuOpen(false);
        setPermMenuOpen(false);
      }
    };
    document.addEventListener('mousedown', onDocClick);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDocClick);
      document.removeEventListener('keydown', onKey);
    };
  }, []);

  useEffect(() => {
    if (!initialExpandedEngine) return;
    setExpandedEngine(initialExpandedEngine);
    const info = engineById.get(initialExpandedEngine);
    if (info && !info.installed && !info.supportsAcp) {
      setUninstalledOpen(true);
    }
    const raf = requestAnimationFrame(() => {
      const row = document.querySelector(`[data-settings-engine="${initialExpandedEngine}"]`);
      if (row && typeof row.scrollIntoView === 'function') {
        row.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [initialExpandedEngine, engineById]);

  const { installedEngines, uninstalledEngines } = useMemo(() => {
    const installed: EngineId[] = [];
    const uninstalled: EngineId[] = [];
    for (const eid of allEngineIds) {
      const info = engineById.get(eid);
      const ov = settings.acpOverrides?.[eid];
      const hasCustom = Boolean(ov?.binaryPath);
      if (info?.installed || info?.supportsAcp || info?.resolvedPath || hasCustom) {
        installed.push(eid);
      } else {
        uninstalled.push(eid);
      }
    }
    return { installedEngines: installed, uninstalledEngines: uninstalled };
  }, [allEngineIds, engineById, settings.acpOverrides]);

  // Auto-open uninstalled drawer when no installed engines exist or search matches an uninstalled engine
  useEffect(() => {
    if (installedEngines.length === 0 && uninstalledEngines.length > 0) {
      setUninstalledOpen(true);
      return;
    }
    if (!searchQuery.trim()) return;
    const hitUninstalled = uninstalledEngines.some((eid) => {
      const meta = getEngineMeta(eid);
      const info = engineById.get(eid);
      return matchesSearchQuery(searchQuery, eid, meta.name, meta.cmd, info?.description, info?.installHint);
    });
    if (hitUninstalled) setUninstalledOpen(true);
  }, [searchQuery, installedEngines.length, uninstalledEngines, engineById]);

  const currentPermMode: PermissionMode =
    settings.permissionMode ?? (settings.autoInternalAlign ? 'auto_edits' : 'supervised');

  const customAgents = settings.customAcpAgents ?? [];

  const getDraft = (eid: EngineId): EngineDraft => {
    if (drafts[eid]) return drafts[eid];
    const ov = settings.acpOverrides?.[eid];
    return {
      binaryPath: ov?.binaryPath ?? '',
      extraArgsText: (ov?.extraArgs ?? []).join(' '),
      envEntries: envRecordToEntries(ov?.env),
    };
  };

  const patchDraft = (eid: EngineId, updater: (prev: EngineDraft) => EngineDraft) => {
    setDrafts((prev) => ({
      ...prev,
      [eid]: updater(prev[eid] ?? getDraft(eid)),
    }));
  };

  const handleToggleEngineEnabled = async (eid: EngineId) => {
    const curOv = settings.acpOverrides?.[eid];
    const nextEnabled = !(curOv?.enabled ?? true);
    const nextOverrides = {
      ...(settings.acpOverrides ?? {}),
      [eid]: {
        engineId: eid,
        enabled: nextEnabled,
        binaryPath: curOv?.binaryPath ?? '',
        extraArgs: curOv?.extraArgs ?? [],
        env: curOv?.env ?? {},
      },
    };
    const meta = getEngineMeta(eid);
    await onUpdateSettings(
      { ...settings, acpOverrides: nextOverrides },
      nextEnabled ? `已启用 ${meta.name}` : `已停用 ${meta.name}`,
    );
    await onRefreshEngines();
  };

  const saveOverride = async (eid: EngineId) => {
    const d = getDraft(eid);
    const binaryPath = d.binaryPath.trim();
    const extraArgs = parseArgsText(d.extraArgsText);
    const env = envEntriesToRecord(d.envEntries);
    const curEnabled = settings.acpOverrides?.[eid]?.enabled ?? true;
    const nextOverrides = { ...(settings.acpOverrides ?? {}) };

    if (!binaryPath && extraArgs.length === 0 && Object.keys(env).length === 0 && curEnabled) {
      delete nextOverrides[eid];
    } else {
      nextOverrides[eid] = {
        engineId: eid,
        enabled: curEnabled,
        binaryPath,
        extraArgs,
        env,
      };
    }

    const meta = getEngineMeta(eid);
    await onUpdateSettings(
      { ...settings, acpOverrides: nextOverrides },
      `已保存 ${meta.name} 启动配置`,
    );
    await onRefreshEngines();
  };

  const resetOverride = async (eid: EngineId) => {
    const nextOverrides = { ...(settings.acpOverrides ?? {}) };
    delete nextOverrides[eid];
    setDrafts((prev) => ({
      ...prev,
      [eid]: { binaryPath: '', extraArgsText: '', envEntries: [] },
    }));
    updateExt((prev) => {
      const nextPerm = { ...prev.enginePermissions };
      const nextModel = { ...prev.enginePreferredModel };
      const nextEffort = { ...prev.enginePreferredEffort };
      delete nextPerm[eid];
      delete nextModel[eid];
      delete nextEffort[eid];
      return {
        ...prev,
        enginePermissions: nextPerm,
        enginePreferredModel: nextModel,
        enginePreferredEffort: nextEffort,
      };
    });
    const meta = getEngineMeta(eid);
    await onUpdateSettings(
      { ...settings, acpOverrides: nextOverrides },
      `已恢复 ${meta.name} 默认配置`,
    );
    await onRefreshEngines();
  };

  const runHandshakeTest = async (eid: EngineId) => {
    setTestingKey(eid);
    const d = getDraft(eid);
    const binaryPath = d.binaryPath.trim();
    const extraArgs = parseArgsText(d.extraArgsText);
    const env = envEntriesToRecord(d.envEntries);
    const meta = getEngineMeta(eid);

    try {
      const res = await ipc.testAcpEngine({
        engineId: eid,
        command: binaryPath || undefined,
        args: extraArgs.length > 0 ? extraArgs : undefined,
        env: Object.keys(env).length > 0 ? env : undefined,
      });
      setTestResults((prev) => ({ ...prev, [eid]: res }));
      if (res.ok) {
        onNotify?.(`${meta.name} ACP 握手成功 (${res.latencyMs}ms)`, 'emerald');
      } else {
        onNotify?.(`${meta.name} ACP 握手未通过`, 'amber');
      }
    } catch (err) {
      setTestResults((prev) => ({
        ...prev,
        [eid]: {
          ok: false,
          command: binaryPath || eid,
          args: extraArgs,
          latencyMs: 0,
          supportsHttpMcp: false,
          supportsLoadSession: false,
          authMethods: [],
          error: String(err),
        },
      }));
    } finally {
      setTestingKey(null);
    }
  };

  const runCustomHandshakeTest = async (agent: CustomAcpAgent) => {
    setTestingKey(agent.id);
    try {
      const res = await ipc.testAcpEngine({
        command: agent.command,
        args: agent.args,
        env: agent.env,
      });
      setTestResults((prev) => ({ ...prev, [agent.id]: res }));
      onNotify?.(
        res.ok ? `${agent.name} ACP 握手成功 (${res.latencyMs}ms)` : `${agent.name} 握手未通过`,
        res.ok ? 'emerald' : 'amber',
      );
    } finally {
      setTestingKey(null);
    }
  };

  const handleAddCustomAgent = async (e: React.FormEvent) => {
    e.preventDefault();
    const name = customName.trim();
    const command = customCmd.trim();
    if (!name || !command) return;

    const slug =
      name
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-|-$/g, '') || 'agent';
    const created: CustomAcpAgent = {
      id: `custom-${slug}-${Date.now().toString(36)}`,
      name,
      command,
      args: parseArgsText(customArgsText),
      env: envEntriesToRecord(customEnvEntries),
      enabled: true,
    };

    await onUpdateSettings(
      {
        ...settings,
        customAcpAgents: [...(settings.customAcpAgents ?? []), created],
      },
      `已添加自定义 ACP 智能体「${name}」`,
    );
    setCustomName('');
    setCustomCmd('');
    setCustomArgsText('');
    setCustomEnvEntries([]);
    setAddingCustom(false);
  };

  const handleDeleteCustomAgent = async (id: string, name: string) => {
    await onUpdateSettings(
      {
        ...settings,
        customAcpAgents: (settings.customAcpAgents ?? []).filter((a) => a.id !== id),
      },
      `已移除「${name}」`,
    );
  };

  const handleToggleCustomEnabled = async (id: string) => {
    await onUpdateSettings({
      ...settings,
      customAcpAgents: (settings.customAcpAgents ?? []).map((a) =>
        a.id === id ? { ...a, enabled: !a.enabled } : a,
      ),
    });
  };

  const renderTestResultBanner = (res: AcpTestResult | undefined) => {
    if (!res) return null;
    if (res.ok) {
      const identity = [res.agentName, res.agentVersion].filter(Boolean).join(' ');
      return (
        <div className="ks-callout ok">
          <CircleCheck size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
          <div className="ks-row-copy">
            <span>
              ACP 握手通过 · {identity || res.command}
              {res.protocolVersion != null ? ` (v${res.protocolVersion})` : ''} · {res.latencyMs}ms
            </span>
            {(res.supportsHttpMcp || res.supportsLoadSession || res.authMethods.length > 0) && (
              <div className="ks-chip-list">
                {res.supportsHttpMcp && <span className="ks-chip mono ok">HTTP MCP</span>}
                {res.supportsLoadSession && <span className="ks-chip mono ok">Session Resume</span>}
                {res.authMethods.length > 0 && (
                  <span className="ks-chip">认证：{res.authMethods.join(' · ')}</span>
                )}
              </div>
            )}
          </div>
        </div>
      );
    }
    return (
      <div className="ks-callout warn">
        <CircleAlert size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
        <div className="ks-row-copy">
          <span>{res.error || 'ACP 握手失败'}</span>
          {res.stderr && <pre className="acp-probe-stderr">{res.stderr}</pre>}
        </div>
      </div>
    );
  };

  const renderEngineAccordionRow = (eid: EngineId, isInstalledGroup: boolean) => {
    const meta = getEngineMeta(eid);
    const info = engineById.get(eid);
    const enabled = info?.enabled ?? (settings.acpOverrides?.[eid]?.enabled ?? true);
    const isExpanded = expandedEngine === eid;
    const ov = settings.acpOverrides?.[eid];
    const enginePerm: EnginePermissionOverride = ext.enginePermissions[eid] ?? 'inherit';
    const engineModel = ext.enginePreferredModel[eid] ?? '';
    const engineEffort: EffortPreference = ext.enginePreferredEffort[eid] ?? 'auto';
    const hasCustomConfig = Boolean(
      (ov && (ov.binaryPath || ov.extraArgs.length > 0 || Object.keys(ov.env ?? {}).length > 0)) ||
        enginePerm !== 'inherit' ||
        engineModel.trim() !== '' ||
        engineEffort !== 'auto',
    );
    const draft = getDraft(eid);
    const isTesting = testingKey === eid;
    const isLoggingIn = loggingInKey === eid;
    const probeRes = testResults[eid];
    const loginRes = loginResults[eid];
    const supportsLogin =
      eid === 'AGY' ||
      eid === 'CLAUDE' ||
      eid === 'CDX' ||
      eid === 'GEMINI' ||
      eid === 'COPILOT' ||
      eid === 'CURSOR' ||
      eid === 'AMP' ||
      eid === 'KIRO' ||
      eid === 'OPENCODE';

    const effectiveCommand = ov?.binaryPath
      ? [ov.binaryPath, ...(ov.extraArgs.length ? ov.extraArgs : info?.defaultArgs ?? [])].join(' ')
      : info?.resolvedPath
      ? `${info.binary}${info.defaultArgs.length ? ` ${info.defaultArgs.join(' ')}` : ''}`
      : meta.cmd;

    const searchMatch = matchesSearchQuery(
      searchQuery,
      eid,
      meta.name,
      effectiveCommand,
      info?.description,
      info?.installHint,
    );

    return (
      <div
        className={`ks-engine-row ${isExpanded ? 'expanded' : ''} ${!enabled ? 'disabled' : ''}`}
        key={eid}
        data-settings-engine={eid}
      >
        <div
          className="ks-engine-head"
          role="button"
          tabIndex={0}
          aria-expanded={isExpanded}
          onClick={() => setExpandedEngine((cur) => (cur === eid ? null : eid))}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              setExpandedEngine((cur) => (cur === eid ? null : eid));
            }
          }}
        >
          <div className="ks-engine-head-left">
            <span className="ks-engine-tile">
              <EngineLogo engine={eid} size={18} />
            </span>
            <div className="ks-engine-copy">
              <div className="ks-engine-title-row">
                <span className="ks-engine-name">{meta.name}</span>
                {info?.version && <span className="ks-count-pill mono">{info.version}</span>}
                {eid === 'AGY' && agyDaemon && (
                  <span className={`ks-count-pill ${agyDaemon.running ? 'ok' : ''}`}>
                    {agyDaemon.running ? '后台就绪' : '待机'}
                  </span>
                )}
                {info?.adapterRequired && <span className="ks-count-pill warn">待配置</span>}
                {hasCustomConfig && <span className="ks-count-pill">已自定义</span>}
                {searchMatch && <span className="ks-count-pill ok">匹配</span>}
              </div>
              <span className="ks-engine-cmd" title={effectiveCommand}>
                {isInstalledGroup ? effectiveCommand : info?.installHint || info?.description || effectiveCommand}
              </span>
            </div>
          </div>

          <div className="ks-engine-head-right" onClick={(e) => e.stopPropagation()}>
            {!isInstalledGroup && info?.installHint && (
              <button
                type="button"
                className="btn ghost xs"
                title="复制安装命令"
                onClick={() => {
                  navigator.clipboard?.writeText(info.installHint).catch(() => {});
                  onNotify?.(`已复制 ${meta.name} 安装命令`, 'emerald');
                }}
              >
                <Copy size={12} strokeWidth={1.6} trigger="none" />
                <span>复制安装</span>
              </button>
            )}

            <button
              type="button"
              role="switch"
              aria-checked={enabled}
              aria-label={`启用 ${meta.name}`}
              className={`ks-switch ${enabled ? 'on' : ''}`}
              onClick={() => void handleToggleEngineEnabled(eid)}
            >
              <span className="ks-switch-thumb" />
            </button>

            <button
              type="button"
              className="ks-engine-chev"
              aria-label={isExpanded ? `收起 ${meta.name} 配置` : `展开 ${meta.name} 配置`}
              aria-expanded={isExpanded}
              onClick={() => setExpandedEngine((cur) => (cur === eid ? null : eid))}
            >
              <ChevronRight size={15} strokeWidth={1.6} trigger="none" />
            </button>
          </div>
        </div>

        <CollapseRegion open={isExpanded}>
          <div className="ks-engine-panel">
            {/* Per-engine permission override */}
            <div className="ks-inline-row">
              <span className="ks-inline-label">权限</span>
              <div className="ks-select-wrap">
                <select
                  className="ks-native-select"
                  aria-label={`${meta.name} 权限策略`}
                  value={enginePerm}
                  onChange={(e) => {
                    const nextVal = e.target.value as EnginePermissionOverride;
                    updateExt((prev) => ({
                      ...prev,
                      enginePermissions: { ...prev.enginePermissions, [eid]: nextVal },
                    }));
                    onNotify?.(
                      nextVal === 'inherit'
                        ? `${meta.name} 已设为与全局权限一致`
                        : `${meta.name} 权限已设为「${getPermissionLabel(nextVal)}」`,
                      'emerald',
                    );
                  }}
                >
                  <option value="inherit">与全局一致 · {getPermissionLabel(currentPermMode)}</option>
                  <option value="supervised">每次询问</option>
                  <option value="auto_edits">仅高危询问</option>
                  <option value="full_access">完全访问</option>
                </select>
                <span className="ks-native-select-chev" aria-hidden="true">
                  <ChevronDown size={13} strokeWidth={1.6} trigger="none" />
                </span>
              </div>
            </div>

            {/* Custom executable command / path */}
            <label className="ks-field-block">
              <span className="ks-field-label">命令</span>
              <input
                type="text"
                className="ks-input mono"
                value={draft.binaryPath}
                onChange={(e) => patchDraft(eid, (p) => ({ ...p, binaryPath: e.target.value }))}
                placeholder={info?.resolvedPath || meta.defaultBinary}
              />
              <span className="ks-field-help">
                如可执行文件不在系统 PATH 中，可在此填写本机绝对路径；如使用中转代理，可在下方添加 BASE_URL / API_KEY 环境变量。
              </span>
            </label>

            {/* Launch Args & Preferred Model */}
            <div className="ks-field-grid-2">
              <label className="ks-field-block">
                <span className="ks-field-label">启动参数（空格分隔）</span>
                <input
                  type="text"
                  className="ks-input mono"
                  value={draft.extraArgsText}
                  onChange={(e) => patchDraft(eid, (p) => ({ ...p, extraArgsText: e.target.value }))}
                  placeholder={info?.defaultArgs.join(' ') || 'acp --stdio'}
                />
              </label>

              <label className="ks-field-block">
                <span className="ks-field-label">默认模型偏好（可选）</span>
                <input
                  type="text"
                  className="ks-input mono"
                  value={engineModel}
                  onChange={(e) =>
                    updateExt((prev) => ({
                      ...prev,
                      enginePreferredModel: { ...prev.enginePreferredModel, [eid]: e.target.value },
                    }))
                  }
                  placeholder="留空跟随会话默认模型"
                />
              </label>
            </div>

            {/* Default Thinking Effort */}
            <div className="ks-inline-row">
              <span className="ks-inline-label">默认思考强度</span>
              <div className="ks-segmented" role="radiogroup" aria-label={`${meta.name} 默认思考强度`}>
                {EFFORT_OPTIONS.map((opt) => (
                  <button
                    key={opt.id}
                    type="button"
                    role="radio"
                    aria-checked={engineEffort === opt.id}
                    className={`ks-seg-btn ${engineEffort === opt.id ? 'active' : ''}`}
                    onClick={() =>
                      updateExt((prev) => ({
                        ...prev,
                        enginePreferredEffort: { ...prev.enginePreferredEffort, [eid]: opt.id },
                      }))
                    }
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
            </div>

            {/* Environment Variables */}
            <div className="ks-field-block">
              <div className="ks-inline-row">
                <span className="ks-field-label">环境变量（API Key / Base URL）</span>
                <button
                  type="button"
                  className="btn ghost xs"
                  onClick={() =>
                    patchDraft(eid, (p) => ({
                      ...p,
                      envEntries: [...p.envEntries, { key: '', value: '' }],
                    }))
                  }
                >
                  <Plus size={12} strokeWidth={1.6} trigger="none" />
                  <span>添加变量</span>
                </button>
              </div>
              {draft.envEntries.map((row, idx) => {
                const secretKeyId = `${eid}-${idx}`;
                const masked = isSecretKey(row.key) && !revealedSecrets[secretKeyId];
                return (
                  <div className="acp-env-row" key={idx}>
                    <input
                      className="ks-input mono"
                      value={row.key}
                      onChange={(e) =>
                        patchDraft(eid, (p) => ({
                          ...p,
                          envEntries: p.envEntries.map((it, i) =>
                            i === idx ? { ...it, key: e.target.value } : it,
                          ),
                        }))
                      }
                      placeholder="OPENAI_API_KEY"
                    />
                    <div className="acp-env-val-wrap">
                      <input
                        type={masked ? 'password' : 'text'}
                        className="ks-input mono"
                        value={row.value}
                        onChange={(e) =>
                          patchDraft(eid, (p) => ({
                            ...p,
                            envEntries: p.envEntries.map((it, i) =>
                              i === idx ? { ...it, value: e.target.value } : it,
                            ),
                          }))
                        }
                        placeholder="值"
                      />
                      {isSecretKey(row.key) && (
                        <button
                          type="button"
                          className="icon-btn sm"
                          aria-label={masked ? '显示' : '隐藏'}
                          onClick={() =>
                            setRevealedSecrets((prev) => ({
                              ...prev,
                              [secretKeyId]: !prev[secretKeyId],
                            }))
                          }
                        >
                          {masked ? (
                            <Eye size={12} strokeWidth={1.6} trigger="none" />
                          ) : (
                            <EyeOff size={12} strokeWidth={1.6} trigger="none" />
                          )}
                        </button>
                      )}
                    </div>
                    <button
                      type="button"
                      className="icon-btn sm danger"
                      aria-label="删除变量"
                      onClick={() =>
                        patchDraft(eid, (p) => ({
                          ...p,
                          envEntries: p.envEntries.filter((_, i) => i !== idx),
                        }))
                      }
                    >
                      <Trash size={12} strokeWidth={1.6} trigger="none" />
                    </button>
                  </div>
                );
              })}
            </div>

            {info?.installHint && (
              <div className="acp-install-hint">
                <Terminal size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                <span className="mono">{info.installHint}</span>
                <button
                  type="button"
                  className="icon-btn sm"
                  title="复制安装命令"
                  aria-label="复制安装命令"
                  onClick={() => {
                    navigator.clipboard?.writeText(info.installHint).catch(() => {});
                    onNotify?.('已复制安装命令', 'emerald');
                  }}
                >
                  <Copy size={12} strokeWidth={1.6} trigger="none" />
                </button>
              </div>
            )}

            {eid === 'AGY' && agyDaemon && (
              <div className={`ks-callout ${agyDaemon.running ? 'ok' : ''}`}>
                {agyDaemon.running ? (
                  <CircleCheck size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
                ) : (
                  <CircleAlert size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
                )}
                <div className="ks-row-copy">
                  <span>
                    Antigravity Daemon：{agyDaemon.running ? '运行中' : '未运行'}
                    {agyDaemon.pid != null ? ` · PID ${agyDaemon.pid}` : ''}
                    {agyDaemon.activeSessions > 0 ? ` · ${agyDaemon.activeSessions} 个活跃会话` : ''}
                    {agyDaemon.isolated ? ' · 隔离模式' : ''}
                  </span>
                  {(agyDaemon.appDataDir || agyDaemon.geminiDir) && (
                    <span className="ks-field-help mono">
                      数据目录：{agyDaemon.appDataDir || agyDaemon.geminiDir}
                    </span>
                  )}
                </div>
                <button
                  type="button"
                  className="btn ghost xs"
                  disabled={loadingAgyDaemon}
                  onClick={() => void refreshAgyDaemon()}
                >
                  <RotateCw
                    size={12}
                    strokeWidth={1.6}
                    className={loadingAgyDaemon ? 'run-icon' : undefined}
                    trigger="none"
                  />
                  <span>刷新</span>
                </button>
              </div>
            )}

            {loginRes && (
              <div className={`ks-callout ${loginRes.ok ? 'ok' : 'warn'}`}>
                {loginRes.ok ? (
                  <CircleCheck size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
                ) : (
                  <CircleAlert size={14} strokeWidth={1.7} className="ks-callout-icon" trigger="none" />
                )}
                <div className="ks-row-copy">
                  <span>{loginRes.message}</span>
                  {loginRes.command && (
                    <span className="ks-field-help mono">命令：{loginRes.command}</span>
                  )}
                </div>
              </div>
            )}

            {renderTestResultBanner(probeRes)}

            <div className="ks-engine-panel-foot">
              {hasCustomConfig ? (
                <button
                  type="button"
                  className="btn ghost sm"
                  onClick={() => void resetOverride(eid)}
                >
                  恢复默认
                </button>
              ) : (
                <span className="ks-field-help">
                  {info?.resolvedPath ? `已解析路径：${info.resolvedPath}` : '未覆盖，使用自动探测'}
                </span>
              )}
              <div className="ks-engine-panel-foot-right">
                {supportsLogin && (
                  <button
                    type="button"
                    className="btn secondary sm"
                    disabled={isLoggingIn}
                    title={`一键触发 ${meta.name} CLI 登录认证`}
                    onClick={() => void runEngineLogin(eid)}
                  >
                    {isLoggingIn ? (
                      <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                    ) : (
                      <KeyRound size={13} strokeWidth={1.6} trigger="none" />
                    )}
                    <span>{isLoggingIn ? '启动登录…' : '一键登录'}</span>
                  </button>
                )}
                <button
                  type="button"
                  className="btn secondary sm"
                  disabled={isTesting}
                  onClick={() => void runHandshakeTest(eid)}
                >
                  {isTesting ? (
                    <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
                  ) : (
                    <Zap size={13} strokeWidth={1.6} trigger="none" />
                  )}
                  <span>{isTesting ? '检测中…' : '测试连接'}</span>
                </button>
                <button
                  type="button"
                  className="btn primary sm"
                  onClick={() => void saveOverride(eid)}
                >
                  <Check size={13} strokeWidth={1.7} trigger="none" />
                  <span>保存</span>
                </button>
              </div>
            </div>
          </div>
        </CollapseRegion>
      </div>
    );
  };

  const defaultEngineMeta = getEngineMeta(settings.defaultEngine);
  const defaultsCardMatch = matchesSearchQuery(
    searchQuery,
    '默认 智能体 权限 permission default agent supervised auto_edits full_access 完全访问 每次询问 仅高危询问',
  );
  const installedCardMatch = matchesSearchQuery(
    searchQuery,
    '已安装 installed 引擎 acp 探测 probe 命令 command',
    ...installedEngines.map((e) => getEngineMeta(e).name),
  );

  return (
    <div className="ks-stack">
      {/* 1. Default Agent & Global Permission */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">默认供应商与权限</h3>
            <p className="ks-section-sub">新建对话时默认使用的 AI 供应商与操作审批方式</p>
          </div>
          {onReopenOnboarding && (
            <button
              type="button"
              className="btn ghost xs"
              onClick={onReopenOnboarding}
              title="重新打开权限与供应商引导向导"
            >
              <Zap size={12.5} strokeWidth={1.6} trigger="none" />
              <span>启动引导</span>
            </button>
          )}
        </div>

        <div className={`ks-card ${defaultsCardMatch ? 'search-match' : ''}`}>
          {/* Default Agent Selector */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">默认 AI 供应商</span>
              <span className="ks-row-desc">新建对话时默认选中的供应商（随时可在输入框切换）</span>
            </div>
            <div className="ks-select-wrap" ref={engineMenuRef}>
              <button
                type="button"
                className="ks-select-trigger"
                aria-haspopup="listbox"
                aria-expanded={engineMenuOpen}
                onClick={() => {
                  setPermMenuOpen(false);
                  setEngineMenuOpen((v) => !v);
                }}
              >
                <span className="ks-select-trigger-left">
                  <EngineLogo engine={settings.defaultEngine} size={15} />
                  <span>{defaultEngineMeta.name}</span>
                </span>
                <ChevronDown size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
              </button>

              {engineMenuOpen && (
                <div className="ks-select-menu" role="listbox" aria-label="选择默认智能体">
                  {allEngineIds.map((eid) => {
                    const meta = getEngineMeta(eid);
                    const info = engineById.get(eid);
                    const active = settings.defaultEngine === eid;
                    return (
                      <button
                        key={eid}
                        type="button"
                        role="option"
                        aria-selected={active}
                        className={`ks-select-option ${active ? 'active' : ''}`}
                        onClick={() => {
                          setEngineMenuOpen(false);
                          void onUpdateSettings(
                            { ...settings, defaultEngine: eid },
                            `默认智能体已设为 ${meta.name}`,
                          );
                        }}
                      >
                        <span className="ks-select-option-main">
                          <EngineLogo engine={eid} size={15} />
                          <span>{meta.name}</span>
                        </span>
                        <span className="ks-select-option-hint">
                          {active ? (
                            <Check size={13} strokeWidth={1.8} trigger="none" />
                          ) : info?.installed ? (
                            '已安装'
                          ) : (
                            '未检测'
                          )}
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          </div>

          {/* Global Permission Policy Selector */}
          <div className="ks-row align-start">
            <div className="ks-row-copy">
              <span className="ks-row-label">权限</span>
              <span className="ks-row-desc">
                每个智能体无需询问即可执行的操作。你可以在下方为单个智能体单独覆盖权限策略。
              </span>
            </div>
            <div className="ks-select-wrap" ref={permMenuRef}>
              <button
                type="button"
                className="ks-select-trigger"
                aria-haspopup="listbox"
                aria-expanded={permMenuOpen}
                onClick={() => {
                  setEngineMenuOpen(false);
                  setPermMenuOpen((v) => !v);
                }}
              >
                <span className="ks-select-trigger-left">
                  {renderPermissionShield(currentPermMode)}
                  <span>{getPermissionLabel(currentPermMode)}</span>
                </span>
                <ChevronDown size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
              </button>

              {permMenuOpen && (
                <div className="ks-select-menu" role="listbox" aria-label="选择全局权限策略">
                  {PERMISSION_OPTIONS.map((opt) => {
                    const active = currentPermMode === opt.id;
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        role="option"
                        aria-selected={active}
                        className={`ks-select-option ${active ? 'active' : ''}`}
                        onClick={() => {
                          setPermMenuOpen(false);
                          void onUpdateSettings(
                            {
                              ...settings,
                              permissionMode: opt.id,
                              autoInternalAlign: opt.id !== 'supervised',
                            },
                            `全局权限已设为「${opt.label}」`,
                          );
                        }}
                      >
                        <span className="ks-select-option-main">
                          {renderPermissionShield(opt.id)}
                          <span>{opt.label}</span>
                        </span>
                        {active && <Check size={13} strokeWidth={1.8} trigger="none" />}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        </div>
      </section>

      {/* 2. Installed Engines Accordion Card */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">已安装</h3>
              <span className="ks-count-pill">{installedEngines.length} 已检测</span>
            </div>
          </div>
          <button
            type="button"
            className="ks-action-link"
            disabled={probing}
            onClick={() => void onRefreshEngines()}
          >
            <RotateCw size={13} strokeWidth={1.6} className={probing ? 'run-icon' : undefined} trigger="none" />
            <span>{probing ? '探测中…' : '刷新'}</span>
          </button>
        </div>

        <div className={`ks-card ${installedCardMatch ? 'search-match' : ''}`}>
          {installedEngines.length === 0 ? (
            <div className="ks-row">
              <span className="ks-row-desc">
                暂未检测到已安装的 AI 供应商。可在下方「更多供应商」查看安装命令或手动指定路径。
              </span>
            </div>
          ) : (
            installedEngines.map((eid) => renderEngineAccordionRow(eid, true))
          )}
        </div>
      </section>

      {/* 3. More Available Engines (Collapsible) */}
      {uninstalledEngines.length > 0 && (
        <section className="ks-section">
          <div className="ks-card">
            <button
              type="button"
              className="ks-collapse-trigger"
              aria-expanded={uninstalledOpen}
              onClick={() => setUninstalledOpen((v) => !v)}
            >
              <span className="ks-collapse-left">
                <ChevronRight
                  size={14}
                  strokeWidth={1.6}
                  className={`ks-collapse-chev ${uninstalledOpen ? 'open' : ''}`}
                  trigger="none"
                />
                <span className="ks-section-title">更多供应商</span>
                <span className="ks-count-pill">{uninstalledEngines.length} 未安装</span>
              </span>
              <span className="ks-row-desc">查看安装方式或手动指定路径</span>
            </button>

            <CollapseRegion open={uninstalledOpen}>
              <div className="setting-divider" />
              {uninstalledEngines.map((eid) => renderEngineAccordionRow(eid, false))}
            </CollapseRegion>
          </div>
        </section>
      )}

      {/* 4. Custom Local Providers */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">自定义供应商</h3>
              {customAgents.length > 0 && <span className="ks-count-pill">{customAgents.length} 项</span>}
            </div>
            <p className="ks-section-sub">添加其他本机 AI CLI 工具或自建代理命令</p>
          </div>
          <button
            type="button"
            className="btn secondary sm"
            onClick={() => setAddingCustom((v) => !v)}
          >
            <Plus size={13} strokeWidth={1.6} trigger="none" />
            <span>{addingCustom ? '取消' : '添加供应商'}</span>
          </button>
        </div>

        <div className="ks-card">
          {customAgents.length === 0 && !addingCustom ? (
            <div className="ks-row">
              <span className="ks-row-desc">暂无自定义供应商。点击右上角「添加供应商」即可接入其他工具或代理。</span>
            </div>
          ) : (
            customAgents.map((ca) => {
              const isTesting = testingKey === ca.id;
              const res = testResults[ca.id];
              return (
                <div className={`ks-engine-row ${!ca.enabled ? 'disabled' : ''}`} key={ca.id}>
                  <div className="ks-row">
                    <div className="ks-engine-head-left">
                      <span className="ks-engine-tile">
                        <Terminal size={15} strokeWidth={1.6} trigger="none" />
                      </span>
                      <div className="ks-engine-copy">
                        <div className="ks-engine-title-row">
                          <span className="ks-engine-name">{ca.name}</span>
                          <span className="ks-count-pill mono">ACP</span>
                        </div>
                        <span className="ks-engine-cmd">
                          {ca.command} {ca.args.join(' ')}
                        </span>
                      </div>
                    </div>

                    <div className="ks-engine-head-right">
                      <button
                        type="button"
                        className="btn ghost xs"
                        disabled={isTesting}
                        onClick={() => void runCustomHandshakeTest(ca)}
                      >
                        {isTesting ? (
                          <LoaderCircle size={12} strokeWidth={1.6} className="run-icon" trigger="none" />
                        ) : (
                          <Zap size={12} strokeWidth={1.6} trigger="none" />
                        )}
                        <span>{isTesting ? '探测中…' : '探测'}</span>
                      </button>

                      <button
                        type="button"
                        role="switch"
                        aria-checked={ca.enabled}
                        aria-label={`启用 ${ca.name}`}
                        className={`ks-switch ${ca.enabled ? 'on' : ''}`}
                        onClick={() => void handleToggleCustomEnabled(ca.id)}
                      >
                        <span className="ks-switch-thumb" />
                      </button>

                      {confirmDeleteId === ca.id ? (
                        <button
                          type="button"
                          className="btn danger-solid xs"
                          onClick={() => {
                            setConfirmDeleteId(null);
                            void handleDeleteCustomAgent(ca.id, ca.name);
                          }}
                        >
                          确认移除
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="icon-btn sm danger"
                          title="移除"
                          aria-label={`移除 ${ca.name}`}
                          onClick={() => {
                            setConfirmDeleteId(ca.id);
                            window.setTimeout(() => {
                              setConfirmDeleteId((cur) => (cur === ca.id ? null : cur));
                            }, 3500);
                          }}
                        >
                          <Trash size={13} strokeWidth={1.6} trigger="none" />
                        </button>
                      )}
                    </div>
                  </div>
                  {res && <div className="ks-engine-panel">{renderTestResultBanner(res)}</div>}
                </div>
              );
            })
          )}

          <CollapseRegion open={addingCustom}>
            <form className="ks-row column" onSubmit={(e) => void handleAddCustomAgent(e)}>
              <div className="ks-field-grid-2">
                <label className="ks-field-block">
                  <span className="ks-field-label">名称</span>
                  <input
                    required
                    className="ks-input"
                    value={customName}
                    onChange={(e) => setCustomName(e.target.value)}
                    placeholder="例如 DeepSeek Harness / Kimi ACP"
                  />
                </label>
                <label className="ks-field-block">
                  <span className="ks-field-label">可执行命令</span>
                  <input
                    required
                    className="ks-input mono"
                    value={customCmd}
                    onChange={(e) => setCustomCmd(e.target.value)}
                    placeholder="例如 dsh 或 /usr/local/bin/my-acp"
                  />
                </label>
              </div>
              <label className="ks-field-block">
                <span className="ks-field-label">启动参数（可选）</span>
                <input
                  className="ks-input mono"
                  value={customArgsText}
                  onChange={(e) => setCustomArgsText(e.target.value)}
                  placeholder="例如 --profile acp"
                />
              </label>
              <div className="ks-engine-panel-foot">
                <button
                  type="button"
                  className="btn ghost xs"
                  onClick={() => setCustomEnvEntries((prev) => [...prev, { key: '', value: '' }])}
                >
                  <Plus size={12} strokeWidth={1.6} trigger="none" />
                  <span>添加环境变量</span>
                </button>
                <div className="ks-engine-panel-foot-right">
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => setAddingCustom(false)}
                  >
                    取消
                  </button>
                  <button type="submit" className="btn primary sm">
                    <Check size={13} strokeWidth={1.7} trigger="none" />
                    <span>添加智能体</span>
                  </button>
                </div>
              </div>
              {customEnvEntries.map((row, idx) => (
                <div className="acp-env-row" key={idx}>
                  <input
                    className="ks-input mono"
                    value={row.key}
                    onChange={(e) =>
                      setCustomEnvEntries((prev) =>
                        prev.map((it, i) => (i === idx ? { ...it, key: e.target.value } : it)),
                      )
                    }
                    placeholder="API_KEY"
                  />
                  <input
                    type={isSecretKey(row.key) ? 'password' : 'text'}
                    className="ks-input mono"
                    value={row.value}
                    onChange={(e) =>
                      setCustomEnvEntries((prev) =>
                        prev.map((it, i) => (i === idx ? { ...it, value: e.target.value } : it)),
                      )
                    }
                    placeholder="值"
                  />
                  <button
                    type="button"
                    className="icon-btn sm danger"
                    aria-label="删除变量"
                    onClick={() => setCustomEnvEntries((prev) => prev.filter((_, i) => i !== idx))}
                  >
                    <Trash size={12} strokeWidth={1.6} trigger="none" />
                  </button>
                </div>
              ))}
            </form>
          </CollapseRegion>
        </div>
      </section>
    </div>
  );
}

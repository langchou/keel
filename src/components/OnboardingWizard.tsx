import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowRight,
  Check,
  ChevronRight,
  CircleCheck,
  Copy,
  Folder,
  FolderGit,
  FolderPlus,
  KeyRound,
  LoaderCircle,
  RotateCw,
  Sparkles,
  Terminal,
} from 'kubai-icons-react/line';
import type { EngineId, SystemSetupSnapshot } from '../types/ipc';
import { SystemPermissionsCard } from './SystemPermissionsCard';
import {
  ENGINE_META,
  ENGINE_ORDER,
  EngineLogo,
  KeelBrandMark,
  PRIMARY_ENGINE_ORDER,
} from './VendorLogo';
import '../styles/resilience-perf-orca.css';

/* ============================================================================
   Rust-Aligned DTOs (`src-tauri/src/acp/resilience.rs`, camelCase)
   ============================================================================ */

export type EngineAuthStatus = 'authenticated' | 'unauthenticated' | 'unknown';

export interface EngineCapabilityFlags {
  supportsResume: boolean;
  supportsFork: boolean;
  supportsSetMode: boolean;
  supportsSlashCommands: boolean;
  supportsPlan: boolean;
  supportsImage: boolean;
}

export interface EngineHealthProbeResult {
  engineId: EngineId;
  installed: boolean;
  binaryPath?: string | null;
  version?: string | null;
  authStatus: EngineAuthStatus;
  ready: boolean;
  accountHint?: string | null;
  quotaHint?: string | null;
  capabilities?: EngineCapabilityFlags | null;
  detail?: string | null;
  loginCommandHint?: string | null;
}

export interface EngineLoginCommandSpec {
  engineId: EngineId;
  displayName: string;
  command: string;
  args: string[];
  envHints: string[];
  installCommand: string;
  instructions: string;
}

export interface OnboardingWorkspaceOption {
  id?: string;
  name: string;
  path: string;
  defaultBranch?: string | null;
}

export type OnboardingStep = 1 | 2 | 3;

export interface OnboardingWizardProps {
  /** Live scanned engine probe results from `probe_engine_health` */
  probes: readonly EngineHealthProbeResult[];
  /** True while `probe_engine_health` is refreshing */
  scanning?: boolean;
  /** Optional pre-fetched login command specs keyed by EngineId */
  loginSpecs?: Partial<Record<EngineId, EngineLoginCommandSpec>>;
  /** Optional async loader for a single engine's login spec (`get_engine_login_command`) */
  onLoadLoginCommand?: (engineId: EngineId) => Promise<EngineLoginCommandSpec | null>;
  /** Registered workspace repositories (compatible with `RepoWorkspace[]`) */
  workspaces?: readonly OnboardingWorkspaceOption[];
  /** Optional pre-selected engine */
  initialEngine?: EngineId | null;
  /** Optional pre-selected workspace path */
  initialRepoPath?: string | null;
  /** Initial wizard step (defaults to 1) */
  initialStep?: OnboardingStep;
  /** True while a terminal login command is launching */
  runningLoginCommand?: boolean;
  className?: string;
  onRescan?: () => void | Promise<void>;
  onRunLoginCommand?: (
    spec: EngineLoginCommandSpec,
    mode?: 'login' | 'install',
  ) => void | Promise<void>;
  onAddWorkspace?: () => void | string | null | Promise<string | null | void>;
  onComplete: (selectedEngine: EngineId, selectedRepoPath: string | null) => void | Promise<void>;
  onSkip?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

/* ============================================================================
   Built-in Fallback Recipes & Helpers
   ============================================================================ */

const FALLBACK_LOGIN_RECIPES: Partial<
  Record<
    EngineId,
    {
      command: string;
      args: string[];
      envHints: string[];
      instructions: string;
    }
  >
> = {
  AGY: {
    command: 'agy',
    args: ['acp', '--login'],
    envHints: [],
    instructions: '在内置终端完成浏览器 OAuth 授权后，点击「重新扫描」即可就绪。',
  },
  CLAUDE: {
    command: 'claude',
    args: ['login'],
    envHints: ['ANTHROPIC_API_KEY'],
    instructions: '支持 Claude Pro/Max 账号登录，或在设置中配置 ANTHROPIC_API_KEY。',
  },
  CDX: {
    command: 'codex',
    args: ['login'],
    envHints: ['OPENAI_API_KEY'],
    instructions: '支持 ChatGPT / OpenAI 账号交互登录，或设置 OPENAI_API_KEY 环境变量。',
  },
  GEMINI: {
    command: 'gemini',
    args: [],
    envHints: ['GEMINI_API_KEY', 'GOOGLE_API_KEY'],
    instructions: '首次启动 Gemini CLI 将引导 Google OAuth 授权，也支持 GEMINI_API_KEY。',
  },
  OPENCODE: {
    command: 'opencode',
    args: ['auth', 'login'],
    envHints: ['ANTHROPIC_API_KEY', 'OPENAI_API_KEY'],
    instructions: '通过 opencode auth login 绑定模型服务商凭据，随后即可通过 ACP 接入。',
  },
  GOOSE: {
    command: 'goose',
    args: ['configure'],
    envHints: ['ANTHROPIC_API_KEY', 'OPENAI_API_KEY'],
    instructions: '在内置终端按向导配置 Goose Provider 凭据。',
  },
  CURSOR: {
    command: 'cursor-agent',
    args: ['login'],
    envHints: ['CURSOR_API_KEY'],
    instructions: '使用 Cursor 账号登录 CLI 或配置 CURSOR_API_KEY。',
  },
  COPILOT: {
    command: 'copilot',
    args: ['auth', 'login'],
    envHints: ['GITHUB_TOKEN'],
    instructions: '完成 GitHub Copilot CLI 设备授权登录。',
  },
  KIRO: {
    command: 'kiro-cli',
    args: ['login'],
    envHints: [],
    instructions: '完成 Kiro CLI 账号登录后点击重新扫描。',
  },
  QWEN: {
    command: 'qwen',
    args: ['auth'],
    envHints: ['DASHSCOPE_API_KEY', 'OPENAI_API_KEY'],
    instructions: '使用 Qwen OAuth 登录或配置 DASHSCOPE_API_KEY。',
  },
  KIMI: {
    command: 'kimi',
    args: ['login'],
    envHints: ['MOONSHOT_API_KEY'],
    instructions: '登录 Kimi 账号或设置 MOONSHOT_API_KEY。',
  },
  DSH: {
    command: 'dsh',
    args: ['login'],
    envHints: ['DEEPSEEK_API_KEY'],
    instructions: '配置 DeepSeek Harness 认证或设置 DEEPSEEK_API_KEY。',
  },
};

function buildFallbackLoginSpec(
  engineId: EngineId,
  probe?: EngineHealthProbeResult,
): EngineLoginCommandSpec {
  const meta = ENGINE_META[engineId] ?? ENGINE_META.AGY;
  const recipe = FALLBACK_LOGIN_RECIPES[engineId];
  const hinted = probe?.loginCommandHint?.trim();

  if (recipe) {
    return {
      engineId,
      displayName: meta.name,
      command: recipe.command,
      args: [...recipe.args],
      envHints: [...recipe.envHints],
      installCommand: meta.installHint,
      instructions: recipe.instructions,
    };
  }

  if (hinted) {
    const parts = hinted.split(/\s+/).filter(Boolean);
    return {
      engineId,
      displayName: meta.name,
      command: parts[0] ?? meta.defaultBinary,
      args: parts.slice(1),
      envHints: [],
      installCommand: meta.installHint,
      instructions: `在内置终端执行登录命令后，点击「重新扫描」验证 ${meta.name} 状态。`,
    };
  }

  return {
    engineId,
    displayName: meta.name,
    command: meta.defaultBinary,
    args: ['login'],
    envHints: [],
    installCommand: meta.installHint,
    instructions: `安装并完成 ${meta.name} 认证后，点击「重新扫描」即可在 Keel 中使用。`,
  };
}

function formatCommandLine(command: string, args: readonly string[]): string {
  return [command, ...args].filter(Boolean).join(' ').trim();
}

type ProbeState = 'ready' | 'needs_login' | 'missing';

function getProbeState(probe: EngineHealthProbeResult): ProbeState {
  if (probe.ready) return 'ready';
  if (probe.installed) return 'needs_login';
  return 'missing';
}

function getProbeBadgeLabel(state: ProbeState): string {
  switch (state) {
    case 'ready':
      return '已就绪';
    case 'needs_login':
      return '已安装待登录';
    case 'missing':
    default:
      return '未安装';
  }
}

function formatProbeMetaLine(probe: EngineHealthProbeResult): string {
  const parts: string[] = [];
  if (probe.version?.trim()) {
    const v = probe.version.trim();
    parts.push(v.startsWith('v') || /^\d/.test(v) ? v : v);
  }
  if (probe.accountHint?.trim()) {
    parts.push(probe.accountHint.trim());
  } else if (probe.quotaHint?.trim()) {
    parts.push(probe.quotaHint.trim());
  } else if (probe.detail?.trim()) {
    parts.push(probe.detail.trim());
  } else if (!probe.installed) {
    parts.push('未在系统 PATH 中检测到');
  } else if (!probe.ready) {
    parts.push('已安装，尚未完成登录');
  } else {
    parts.push('已就绪，可直接使用');
  }
  return parts.join(' · ');
}

const STEP_META: ReadonlyArray<{ id: OnboardingStep; title: string; short: string }> = [
  { id: 1, title: '系统权限与网络', short: '系统权限' },
  { id: 2, title: 'AI 供应商', short: 'AI 供应商' },
  { id: 3, title: '选择工作区', short: '选择工作区' },
];

/* ============================================================================
   OnboardingWizard Component
   ============================================================================ */

export const OnboardingWizard = React.memo(function OnboardingWizard({
  probes,
  scanning = false,
  loginSpecs,
  onLoadLoginCommand,
  workspaces = [],
  initialEngine = null,
  initialRepoPath = null,
  initialStep = 1,
  runningLoginCommand = false,
  className,
  onRescan,
  onRunLoginCommand,
  onAddWorkspace,
  onComplete,
  onSkip,
  onNotify,
}: OnboardingWizardProps) {
  const [step, setStep] = useState<OnboardingStep>(initialStep);
  const [systemSetup, setSystemSetup] = useState<SystemSetupSnapshot | null>(null);
  const [showAllEngines, setShowAllEngines] = useState<boolean>(false);
  const [fetchedSpecs, setFetchedSpecs] = useState<Partial<Record<EngineId, EngineLoginCommandSpec>>>({});
  const [loadingSpecEngine, setLoadingSpecEngine] = useState<EngineId | null>(null);
  const [copiedTarget, setCopiedTarget] = useState<'login' | 'install' | null>(null);
  const [addingWorkspace, setAddingWorkspace] = useState<boolean>(false);
  const [completing, setCompleting] = useState<boolean>(false);

  const copyTimerRef = useRef<number | null>(null);

  // Merge provided probes with canonical ENGINE_ORDER so Step 1 never looks empty
  const orderedProbes = useMemo<EngineHealthProbeResult[]>(() => {
    const byId = new Map<EngineId, EngineHealthProbeResult>();
    for (const p of probes) {
      byId.set(p.engineId, p);
    }
    const ordered: EngineHealthProbeResult[] = [];
    for (const id of ENGINE_ORDER) {
      const existing = byId.get(id);
      if (existing) {
        ordered.push(existing);
        byId.delete(id);
      } else if (PRIMARY_ENGINE_ORDER.includes(id)) {
        ordered.push({
          engineId: id,
          installed: false,
          binaryPath: null,
          version: null,
          authStatus: 'unknown',
          ready: false,
          accountHint: null,
          quotaHint: null,
          capabilities: null,
          detail: null,
          loginCommandHint: null,
        });
      }
    }
    for (const extra of byId.values()) {
      ordered.push(extra);
    }
    return ordered;
  }, [probes]);

  const probeById = useMemo(() => {
    const map = new Map<EngineId, EngineHealthProbeResult>();
    for (const p of orderedProbes) {
      map.set(p.engineId, p);
    }
    return map;
  }, [orderedProbes]);

  const counts = useMemo(() => {
    let ready = 0;
    let needsLogin = 0;
    let missing = 0;
    for (const p of orderedProbes) {
      const s = getProbeState(p);
      if (s === 'ready') ready += 1;
      else if (s === 'needs_login') needsLogin += 1;
      else missing += 1;
    }
    return { ready, needsLogin, missing };
  }, [orderedProbes]);

  const defaultSelectedEngine = useMemo<EngineId>(() => {
    if (initialEngine) return initialEngine;
    const firstReady = orderedProbes.find((p) => p.ready);
    if (firstReady) return firstReady.engineId;
    const firstInstalled = orderedProbes.find((p) => p.installed);
    if (firstInstalled) return firstInstalled.engineId;
    return PRIMARY_ENGINE_ORDER[0] ?? 'AGY';
  }, [initialEngine, orderedProbes]);

  const [selectedEngine, setSelectedEngine] = useState<EngineId>(defaultSelectedEngine);
  const [selectedRepoPath, setSelectedRepoPath] = useState<string | null>(
    () => initialRepoPath ?? workspaces[0]?.path ?? null,
  );

  // Sync default workspace if workspaces load asynchronously and none chosen yet
  useEffect(() => {
    if (selectedRepoPath === null && initialRepoPath) {
      setSelectedRepoPath(initialRepoPath);
    }
  }, [initialRepoPath, selectedRepoPath]);

  // Cleanup copy timer
  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  // Load engine login spec on demand when viewing Step 2
  useEffect(() => {
    if (step !== 2 || !onLoadLoginCommand) return undefined;
    if (loginSpecs?.[selectedEngine] || fetchedSpecs[selectedEngine]) return undefined;

    let cancelled = false;
    setLoadingSpecEngine(selectedEngine);
    void onLoadLoginCommand(selectedEngine)
      .then((spec) => {
        if (cancelled || !spec) return;
        setFetchedSpecs((prev) => ({ ...prev, [selectedEngine]: spec }));
      })
      .catch(() => {})
      .finally(() => {
        if (!cancelled) {
          setLoadingSpecEngine((cur) => (cur === selectedEngine ? null : cur));
        }
      });

    return () => {
      cancelled = true;
    };
  }, [step, selectedEngine, onLoadLoginCommand, loginSpecs, fetchedSpecs]);

  const visibleStep1Probes = useMemo(() => {
    if (showAllEngines) return orderedProbes;
    return orderedProbes.filter(
      (p) => PRIMARY_ENGINE_ORDER.includes(p.engineId) || p.installed || p.ready,
    );
  }, [orderedProbes, showAllEngines]);

  const activeProbe = useMemo<EngineHealthProbeResult>(() => {
    return (
      probeById.get(selectedEngine) ?? {
        engineId: selectedEngine,
        installed: false,
        authStatus: 'unknown',
        ready: false,
      }
    );
  }, [probeById, selectedEngine]);

  const activeLoginSpec = useMemo<EngineLoginCommandSpec>(() => {
    return (
      loginSpecs?.[selectedEngine] ??
      fetchedSpecs[selectedEngine] ??
      buildFallbackLoginSpec(selectedEngine, activeProbe)
    );
  }, [loginSpecs, fetchedSpecs, selectedEngine, activeProbe]);

  const handleCopyCommand = useCallback((text: string, target: 'login' | 'install') => {
    if (!text.trim()) return;
    void navigator.clipboard?.writeText(text).catch(() => {});
    setCopiedTarget(target);
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => {
      setCopiedTarget(null);
      copyTimerRef.current = null;
    }, 1800);
  }, []);

  const handleSelectEngineInStep2 = useCallback((probe: EngineHealthProbeResult) => {
    setSelectedEngine(probe.engineId);
  }, []);

  const handleAddWorkspaceClick = useCallback(async () => {
    if (!onAddWorkspace || addingWorkspace) return;
    setAddingWorkspace(true);
    try {
      const picked = await onAddWorkspace();
      if (typeof picked === 'string' && picked.trim()) {
        setSelectedRepoPath(picked.trim());
      }
    } finally {
      setAddingWorkspace(false);
    }
  }, [onAddWorkspace, addingWorkspace]);

  const handleCompleteClick = useCallback(async () => {
    if (completing) return;
    setCompleting(true);
    try {
      await onComplete(selectedEngine, selectedRepoPath);
    } finally {
      setCompleting(false);
    }
  }, [completing, onComplete, selectedEngine, selectedRepoPath]);

  const activeState = getProbeState(activeProbe);
  const loginCommandLine = formatCommandLine(activeLoginSpec.command, activeLoginSpec.args);
  const installCommandLine = activeLoginSpec.installCommand?.trim() ?? '';

  return (
    <div className={['obw-shell', className ?? ''].filter(Boolean).join(' ')}>
      <section className="obw-card" aria-label="Keel 快速上手引导">
        {/* Card Header */}
        <header className="obw-header">
          <div className="obw-brand-row">
            <KeelBrandMark size={26} />
            <div className="obw-brand-copy">
              <h2 className="obw-title">欢迎使用 Keel</h2>
              <p className="obw-subtitle">
                完成系统权限检查与 AI 供应商确认，即可顺畅开始编程协作。
              </p>
            </div>
          </div>

          {onSkip && (
            <button type="button" className="obw-skip-btn" onClick={onSkip}>
              稍后设置
            </button>
          )}
        </header>

        {/* 3-Step Indicator Bar */}
        <nav className="obw-stepper" aria-label="引导步骤">
          {STEP_META.map((item) => {
            const isActive = step === item.id;
            const isDone =
              (item.id === 1 && (step > 1 || (systemSetup != null && systemSetup.needsAttentionCount === 0))) ||
              (item.id === 2 && (step > 2 || counts.ready > 0));
            return (
              <button
                key={item.id}
                type="button"
                className={`obw-step-tab ${isActive ? 'active' : ''} ${isDone ? 'done' : ''}`}
                aria-current={isActive ? 'step' : undefined}
                onClick={() => setStep(item.id)}
              >
                <span className="obw-step-num mono">
                  {isDone && !isActive ? (
                    <Check size={11} strokeWidth={2.1} trigger="none" />
                  ) : (
                    item.id
                  )}
                </span>
                <span className="obw-step-label">{item.title}</span>
              </button>
            );
          })}
        </nav>

        {/* ================================================================
            Step 1: 系统权限与网络代理
           ================================================================ */}
        {step === 1 && (
          <div className="obw-body">
            <SystemPermissionsCard
              onStatusLoaded={setSystemSetup}
              onNotify={onNotify}
            />

            <footer className="obw-footer">
              <span className="obw-footer-hint">
                {systemSetup && systemSetup.needsAttentionCount > 0
                  ? `还有 ${systemSetup.needsAttentionCount} 项推荐权限未开启，也可稍后在「设置 → 系统权限与网络」中随时补全。`
                  : '基础环境检查就绪，可继续确认本机 AI 供应商。'}
              </span>
              <div className="obw-footer-actions">
                <button
                  type="button"
                  className="obw-primary-btn"
                  onClick={() => setStep(2)}
                >
                  <span>下一步：AI 供应商</span>
                  <ArrowRight size={13} strokeWidth={1.8} trigger="none" />
                </button>
              </div>
            </footer>
          </div>
        )}

        {/* ================================================================
            Step 2: 扫描与连接本机 AI 供应商
           ================================================================ */}
        {step === 2 && (
          <div className="obw-body">
            <div className="obw-toolbar">
              <div className="obw-summary-pills">
                <span className="obw-count-pill ok mono">已就绪 {counts.ready}</span>
                <span className="obw-count-pill warn mono">待登录 {counts.needsLogin}</span>
                <span className="obw-count-pill muted mono">未安装 {counts.missing}</span>
              </div>

              <div className="obw-toolbar-actions">
                <button
                  type="button"
                  className="obw-ghost-btn"
                  onClick={() => setShowAllEngines((prev) => !prev)}
                >
                  {showAllEngines
                    ? '仅看常用供应商'
                    : `展开全部 (${orderedProbes.length})`}
                </button>
                {onRescan && (
                  <button
                    type="button"
                    className="obw-secondary-btn"
                    disabled={scanning}
                    onClick={() => void onRescan()}
                  >
                    <RotateCw
                      size={12.5}
                      strokeWidth={1.7}
                      className={scanning ? 'vsl-spin' : undefined}
                      trigger="none"
                    />
                    <span>{scanning ? '正在扫描…' : '重新扫描'}</span>
                  </button>
                )}
              </div>
            </div>

            <div className="obw-engine-grid" role="list" aria-label="本机 AI 供应商列表">
              {visibleStep1Probes.map((probe) => {
                const meta = ENGINE_META[probe.engineId];
                const state = getProbeState(probe);
                const isSelected = probe.engineId === selectedEngine;
                return (
                  <button
                    key={probe.engineId}
                    type="button"
                    role="listitem"
                    className={`obw-engine-card ${state} ${isSelected ? 'selected' : ''}`}
                    onClick={() => handleSelectEngineInStep2(probe)}
                  >
                    <div className="obw-engine-card-top">
                      <span className="obw-engine-plate">
                        <EngineLogo engine={probe.engineId} size={18} />
                      </span>
                      <div className="obw-engine-ident">
                        <span className="obw-engine-name">
                          {meta?.name ?? probe.engineId}
                        </span>
                        <span className={`obw-state-badge ${state}`}>
                          {getProbeBadgeLabel(state)}
                        </span>
                      </div>
                      <ChevronRight
                        size={14}
                        strokeWidth={1.6}
                        className="obw-engine-arrow"
                        trigger="none"
                      />
                    </div>
                    <div className="obw-engine-meta">{formatProbeMetaLine(probe)}</div>
                  </button>
                );
              })}
            </div>

            {/* Inline install / login helper when selected provider isn't ready */}
            {activeState === 'ready' ? (
              <div className="obw-ready-banner">
                <CircleCheck size={16} strokeWidth={1.8} trigger="none" />
                <div className="obw-ready-copy">
                  <strong>{activeLoginSpec.displayName} 已就绪</strong>
                  <span>可直接进入下一步选择工作目录，或点击上方卡片切换默认供应商。</span>
                </div>
              </div>
            ) : (
              <div className="obw-inline-setup">
                {loadingSpecEngine === selectedEngine && (
                  <div className="obw-loading-note">
                    <LoaderCircle size={13} strokeWidth={1.7} className="vsl-spin" trigger="none" />
                    <span>正在获取 {activeLoginSpec.displayName} 登录与安装指令…</span>
                  </div>
                )}

                {activeState === 'missing' && installCommandLine && (
                  <div className="obw-cmd-panel highlighted">
                    <div className="obw-cmd-head">
                      <span className="obw-cmd-label">安装 {activeLoginSpec.displayName}</span>
                      <div className="obw-cmd-head-actions">
                        <button
                          type="button"
                          className="obw-copy-btn"
                          onClick={() => handleCopyCommand(installCommandLine, 'install')}
                        >
                          {copiedTarget === 'install' ? (
                            <>
                              <Check size={12} strokeWidth={1.8} trigger="none" />
                              <span>已复制</span>
                            </>
                          ) : (
                            <>
                              <Copy size={12} strokeWidth={1.7} trigger="none" />
                              <span>复制</span>
                            </>
                          )}
                        </button>
                        {onRunLoginCommand && (
                          <button
                            type="button"
                            className="obw-secondary-btn sm"
                            disabled={runningLoginCommand}
                            onClick={() => void onRunLoginCommand(activeLoginSpec, 'install')}
                          >
                            <Terminal size={12} strokeWidth={1.7} trigger="none" />
                            <span>在终端安装</span>
                          </button>
                        )}
                      </div>
                    </div>
                    <pre className="obw-cmd-code mono">{installCommandLine}</pre>
                  </div>
                )}

                <div className={`obw-cmd-panel ${activeState === 'needs_login' ? 'highlighted' : ''}`}>
                  <div className="obw-cmd-head">
                    <span className="obw-cmd-label">登录授权命令</span>
                    <div className="obw-cmd-head-actions">
                      <button
                        type="button"
                        className="obw-copy-btn"
                        onClick={() => handleCopyCommand(loginCommandLine, 'login')}
                      >
                        {copiedTarget === 'login' ? (
                          <>
                            <Check size={12} strokeWidth={1.8} trigger="none" />
                            <span>已复制</span>
                          </>
                        ) : (
                          <>
                            <Copy size={12} strokeWidth={1.7} trigger="none" />
                            <span>复制</span>
                          </>
                        )}
                      </button>
                      {onRunLoginCommand && (
                        <button
                          type="button"
                          className="obw-primary-btn sm"
                          disabled={runningLoginCommand}
                          onClick={() => void onRunLoginCommand(activeLoginSpec, 'login')}
                        >
                          {runningLoginCommand ? (
                            <LoaderCircle size={12.5} strokeWidth={1.7} className="vsl-spin" trigger="none" />
                          ) : (
                            <Terminal size={12.5} strokeWidth={1.7} trigger="none" />
                          )}
                          <span>在终端登录</span>
                        </button>
                      )}
                    </div>
                  </div>
                  <pre className="obw-cmd-code mono">{loginCommandLine}</pre>
                  {activeLoginSpec.instructions && (
                    <p className="obw-cmd-instructions">{activeLoginSpec.instructions}</p>
                  )}
                  {activeLoginSpec.envHints.length > 0 && (
                    <div className="obw-env-row">
                      <KeyRound size={11.5} strokeWidth={1.7} trigger="none" />
                      <span className="obw-env-caption">或通过环境变量配置：</span>
                      {activeLoginSpec.envHints.map((envName) => (
                        <code key={envName} className="obw-env-chip mono">
                          {envName}
                        </code>
                      ))}
                    </div>
                  )}
                </div>
              </div>
            )}

            <footer className="obw-footer">
              <button
                type="button"
                className="obw-ghost-btn"
                onClick={() => setStep(1)}
              >
                上一步
              </button>
              <div className="obw-footer-actions">
                <button
                  type="button"
                  className="obw-primary-btn"
                  onClick={() => setStep(3)}
                >
                  <span>下一步：选择工作区</span>
                  <ArrowRight size={13} strokeWidth={1.8} trigger="none" />
                </button>
              </div>
            </footer>
          </div>
        )}

        {/* ================================================================
            Step 3: 选择默认工作区并开始
           ================================================================ */}
        {step === 3 && (
          <div className="obw-body">
            {/* Selected Default Engine Summary */}
            <div className="obw-choice-section">
              <div className="obw-section-head">
                <span className="obw-section-title">默认 AI 供应商</span>
                <button
                  type="button"
                  className="obw-link-action"
                  onClick={() => setStep(2)}
                >
                  更换供应商
                </button>
              </div>
              <div className="obw-selected-engine-bar">
                <span className="obw-engine-plate">
                  <EngineLogo engine={selectedEngine} size={18} />
                </span>
                <div className="obw-selected-engine-copy">
                  <span className="obw-engine-name">
                    {ENGINE_META[selectedEngine]?.name ?? selectedEngine}
                  </span>
                  <span className="obw-engine-meta">{formatProbeMetaLine(activeProbe)}</span>
                </div>
                <span className={`obw-state-badge ${activeState}`}>
                  {getProbeBadgeLabel(activeState)}
                </span>
              </div>
            </div>

            {/* Workspace Selection */}
            <div className="obw-choice-section">
              <div className="obw-section-head">
                <span className="obw-section-title">选择默认工作区</span>
                {onAddWorkspace && (
                  <button
                    type="button"
                    className="obw-secondary-btn sm"
                    disabled={addingWorkspace}
                    onClick={() => void handleAddWorkspaceClick()}
                  >
                    {addingWorkspace ? (
                      <LoaderCircle size={12} strokeWidth={1.7} className="vsl-spin" trigger="none" />
                    ) : (
                      <FolderPlus size={12.5} strokeWidth={1.7} trigger="none" />
                    )}
                    <span>添加本地项目目录</span>
                  </button>
                )}
              </div>

              <div className="obw-workspace-list" role="radiogroup" aria-label="默认工作区列表">
                {workspaces.map((repo) => {
                  const selected = selectedRepoPath === repo.path;
                  return (
                    <button
                      key={repo.id ?? repo.path}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      className={`obw-workspace-row ${selected ? 'selected' : ''}`}
                      onClick={() => setSelectedRepoPath(repo.path)}
                    >
                      <span className="obw-workspace-icon">
                        <FolderGit size={15} strokeWidth={1.65} trigger="none" />
                      </span>
                      <span className="obw-workspace-copy">
                        <span className="obw-workspace-name-row">
                          <span className="obw-workspace-name">{repo.name}</span>
                          {repo.defaultBranch && (
                            <span className="obw-branch-pill mono">{repo.defaultBranch}</span>
                          )}
                        </span>
                        <span className="obw-workspace-path mono">{repo.path}</span>
                      </span>
                      <span className={`obw-radio-ring ${selected ? 'checked' : ''}`} aria-hidden="true">
                        {selected && <Check size={10.5} strokeWidth={2.2} trigger="none" />}
                      </span>
                    </button>
                  );
                })}

                <button
                  type="button"
                  role="radio"
                  aria-checked={selectedRepoPath === null}
                  className={`obw-workspace-row ${selectedRepoPath === null ? 'selected' : ''}`}
                  onClick={() => setSelectedRepoPath(null)}
                >
                  <span className="obw-workspace-icon">
                    <Folder size={15} strokeWidth={1.65} trigger="none" />
                  </span>
                  <span className="obw-workspace-copy">
                    <span className="obw-workspace-name">全局工作区（暂不绑定代码仓库）</span>
                    <span className="obw-workspace-path">随时可在左侧边栏添加或拖入本地 Git 仓库</span>
                  </span>
                  <span
                    className={`obw-radio-ring ${selectedRepoPath === null ? 'checked' : ''}`}
                    aria-hidden="true"
                  >
                    {selectedRepoPath === null && (
                      <Check size={10.5} strokeWidth={2.2} trigger="none" />
                    )}
                  </span>
                </button>
              </div>
            </div>

            <footer className="obw-footer">
              <button
                type="button"
                className="obw-ghost-btn"
                onClick={() => setStep(2)}
              >
                返回上一步
              </button>
              <div className="obw-footer-actions">
                <button
                  type="button"
                  className="obw-primary-btn"
                  disabled={completing}
                  onClick={() => void handleCompleteClick()}
                >
                  {completing ? (
                    <LoaderCircle size={13.5} strokeWidth={1.7} className="vsl-spin" trigger="none" />
                  ) : (
                    <Sparkles size={13.5} strokeWidth={1.7} trigger="none" />
                  )}
                  <span>开始第一次对话</span>
                </button>
              </div>
            </footer>
          </div>
        )}
      </section>
    </div>
  );
});

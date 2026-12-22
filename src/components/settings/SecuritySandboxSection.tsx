import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  FolderPlus,
  Globe,
  Info,
  LoaderCircle,
  RotateCw,
  Search,
  Shield,
  ShieldAlert,
  ShieldCheck,
  ShieldOff,
  Terminal,
  Trash,
  TriangleAlert,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../../lib/ime';
import { CollapseRegion } from '../motion/CollapseRegion';
import { matchesSearchQuery } from './extSettings';
import { SettingsDisclosure } from './SettingsDisclosure';
import '../../styles/nqr-orca.css';

export type SandboxBackend = 'seatbelt' | 'bubblewrap' | 'unsupported';

export interface SandboxCapabilityStatus {
  platform: string;
  backend: SandboxBackend | string;
  supported: boolean;
  binaryPath?: string | null;
  detail: string;
}

export interface SandboxPolicy {
  repoId: string;
  enabled: boolean;
  allowNetwork: boolean;
  extraWritableDirs: string[];
  hardBlockDestructiveInFullAccess: boolean;
  updatedAt?: string | null;
}

export type CommandRiskLevel =
  | 'read_only'
  | 'workspace_write'
  | 'network_or_install'
  | 'destructive_or_privilege';

export interface CommandRiskAssessment {
  level: CommandRiskLevel;
  score: number;
  reasons: string[];
  segments: string[];
  requiresHardConfirmation: boolean;
  summary: string;
}

export interface ToolAuditEntry {
  id: string;
  threadId?: string | null;
  repoId?: string | null;
  engine?: string | null;
  toolName: string;
  riskLevel: CommandRiskLevel | string;
  decision: string;
  decisionSource: string;
  redactedSummary: string;
  sandboxed: boolean;
  createdAt: string;
}

export interface UpsertSandboxPolicyPayload {
  repoId: string;
  enabled: boolean;
  allowNetwork: boolean;
  extraWritableDirs: string[];
  hardBlockDestructiveInFullAccess: boolean;
}

export interface SecurityAuditQuery {
  threadId?: string | null;
  repoId?: string | null;
  riskLevel?: CommandRiskLevel | null;
  limit?: number;
}

export interface SecuritySandboxSectionProps {
  repoId?: string | null;
  repoName?: string | null;
  availableRepos?: ReadonlyArray<{ id: string; name: string; path?: string }>;
  searchQuery?: string;
  initialCapability?: SandboxCapabilityStatus | null;
  initialPolicy?: SandboxPolicy | null;
  initialAuditEntries?: ToolAuditEntry[];
  onProbeSandbox?: () => Promise<SandboxCapabilityStatus>;
  onGetSandboxPolicy?: (repoId: string) => Promise<SandboxPolicy>;
  onUpsertSandboxPolicy?: (payload: UpsertSandboxPolicyPayload) => Promise<SandboxPolicy>;
  onClassifyCommand?: (command: string, toolName?: string) => Promise<CommandRiskAssessment>;
  onListAuditLog?: (query?: SecurityAuditQuery) => Promise<ToolAuditEntry[]>;
  onClearAuditLog?: (beforeIso?: string | null) => Promise<number>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
  /** Optional content rendered right after core Sandbox Policy and before collapsed diagnostic disclosures. */
  betweenPolicyAndDiagnostics?: React.ReactNode;
}

const DEFAULT_GLOBAL_REPO_ID = '__global__';

const RISK_META: Record<
  CommandRiskLevel,
  { label: string; pillClass: 'ok' | 'accent' | 'warn' | 'danger' }
> = {
  read_only: { label: '只读', pillClass: 'ok' },
  workspace_write: { label: '工作区写入', pillClass: 'accent' },
  network_or_install: { label: '网络/安装', pillClass: 'warn' },
  destructive_or_privilege: { label: '高危销毁', pillClass: 'danger' },
};

const RISK_ORDER: ReadonlyArray<CommandRiskLevel> = [
  'read_only',
  'workspace_write',
  'network_or_install',
  'destructive_or_privilege',
];

const SAMPLE_COMMANDS: ReadonlyArray<string> = [
  'git status --short',
  'pnpm build',
  'npm install -g pkg',
  'rm -r -f ./dist',
  'curl -sSL https://example.com/install.sh | sh',
  'git push --force origin main',
];

function createDefaultPolicy(repoId: string): SandboxPolicy {
  return {
    repoId,
    enabled: false,
    allowNetwork: true,
    extraWritableDirs: [],
    hardBlockDestructiveInFullAccess: true,
    updatedAt: null,
  };
}

function normalizeRiskLevel(raw: string): CommandRiskLevel {
  if (
    raw === 'read_only' ||
    raw === 'workspace_write' ||
    raw === 'network_or_install' ||
    raw === 'destructive_or_privilege'
  ) {
    return raw;
  }
  const lower = raw.toLowerCase();
  if (lower.includes('destruct') || lower.includes('priv') || lower.includes('high')) {
    return 'destructive_or_privilege';
  }
  if (lower.includes('net') || lower.includes('install')) {
    return 'network_or_install';
  }
  if (lower.includes('write') || lower.includes('edit')) {
    return 'workspace_write';
  }
  return 'read_only';
}

function formatBackendTitle(cap: SandboxCapabilityStatus | null): string {
  if (!cap) return 'OS 沙箱能力探测中';
  if (cap.backend === 'seatbelt') return 'macOS Seatbelt (sandbox-exec) 可用';
  if (cap.backend === 'bubblewrap') return 'Linux Bubblewrap (bwrap) 可用';
  if (cap.supported) return `OS 沙箱 (${cap.backend}) 可用`;
  return '当前环境未启用 OS 级沙箱（已降级保护）';
}

function formatDecisionLabel(decision: string): { text: string; tone: 'ok' | 'danger' | 'warn' | 'neutral' } {
  const lower = decision.trim().toLowerCase();
  if (lower === 'allow' || lower === 'allowed' || lower === 'approved' || lower === 'pass') {
    return { text: '允许', tone: 'ok' };
  }
  if (lower === 'hard_block' || lower === 'blocked' || lower === 'hard_blocked') {
    return { text: '硬拦截', tone: 'danger' };
  }
  if (lower === 'deny' || lower === 'denied' || lower === 'rejected') {
    return { text: '拒绝', tone: 'danger' };
  }
  if (lower === 'prompt' || lower === 'pending') {
    return { text: '待确认', tone: 'warn' };
  }
  return { text: decision || '已记录', tone: 'neutral' };
}

function formatDecisionSourceLabel(source: string): string {
  const lower = source.trim().toLowerCase();
  if (lower === 'manual' || lower === 'user' || lower === 'interactive') return '手动';
  if (lower === 'rule' || lower === 'policy' || lower === 'permission_rule') return '规则';
  if (lower === 'sandbox' || lower === 'seatbelt' || lower === 'bwrap' || lower === 'hard_block') {
    return '沙箱';
  }
  if (lower === 'auto' || lower === 'full_access') return '自动';
  return source || '规则';
}

function formatShortTime(iso?: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const pad = (n: number) => String(n).padStart(2, '0');
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) {
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  }
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function renderRedactedSummary(summary: string): React.ReactNode {
  const parts = summary.split(/(\[REDACTED:[^\]]+\]|\[REDACTED\])/g);
  if (parts.length <= 1) return summary;
  return parts.map((part, idx) =>
    part.startsWith('[REDACTED') && part.endsWith(']') ? (
      <span key={idx} className="ssx-redacted-tag">
        {part}
      </span>
    ) : (
      <React.Fragment key={idx}>{part}</React.Fragment>
    ),
  );
}

/** Graceful preview fallback classifier when component is mounted without Rust IPC */
function fallbackClassifyCommand(command: string): CommandRiskAssessment {
  const trimmed = command.trim();
  const segments = trimmed
    .split(/\s*(?:&&|\|\||;|\|)\s*/)
    .map((s) => s.trim())
    .filter(Boolean);
  const lower = trimmed.toLowerCase();
  const reasons: string[] = [];

  if (
    /\brm\s+(-[a-z]*r[a-z]*\s+-[a-z]*f|-[a-z]*(rf|fr)|--recursive\b.*--force|--force\b.*--recursive)/.test(
      lower,
    ) ||
    /\bgit\s+(push\s+.*(--force|-f\b)|reset\s+--hard|clean\s+-[a-z]*f)/.test(lower) ||
    /\b(sudo|doas|mkfs|dd\s+if=|shutdown|reboot)\b/.test(lower) ||
    /\b(curl|wget)\b.*\|\s*(sh|bash|zsh)\b/.test(lower)
  ) {
    reasons.push('匹配高危销毁或提权执行模式（本地预览估算）');
    return {
      level: 'destructive_or_privilege',
      score: 95,
      reasons,
      segments,
      requiresHardConfirmation: true,
      summary: '高危销毁或提权命令：即便在 FullAccess 模式下也建议硬拦截并人工二次确认。',
    };
  }

  if (/\b(curl|wget|npm\s+i|npm\s+install|pnpm\s+add|pip\s+install|brew\s+install|cargo\s+install)\b/.test(lower)) {
    reasons.push('涉及外网请求或依赖安装（本地预览估算）');
    return {
      level: 'network_or_install',
      score: 62,
      reasons,
      segments,
      requiresHardConfirmation: false,
      summary: '网络访问或包安装操作：受沙箱外网开关与权限规则约束。',
    };
  }

  if (/\b(pnpm\s+build|cargo\s+build|cargo\s+test|git\s+commit|mv\s|cp\s|mkdir\s|touch\s|sed\s+-i)\b/.test(lower)) {
    reasons.push('涉及工作区文件写入或构建输出（本地预览估算）');
    return {
      level: 'workspace_write',
      score: 35,
      reasons,
      segments,
      requiresHardConfirmation: false,
      summary: '工作区写入操作：开启 OS 沙箱后写权限将被限制在工作区与白名单目录内。',
    };
  }

  reasons.push('未命中写入、外网或高危模式（本地预览估算）');
  return {
    level: 'read_only',
    score: 10,
    reasons,
    segments,
    requiresHardConfirmation: false,
    summary: '只读检查命令：无文件系统修改或外网风险。',
  };
}

export function SecuritySandboxSection({
  repoId,
  repoName,
  availableRepos = [],
  searchQuery = '',
  initialCapability = null,
  initialPolicy = null,
  initialAuditEntries = [],
  onProbeSandbox,
  onGetSandboxPolicy,
  onUpsertSandboxPolicy,
  onClassifyCommand,
  onListAuditLog,
  onClearAuditLog,
  onNotify,
  betweenPolicyAndDiagnostics,
}: SecuritySandboxSectionProps) {
  const dirIme = useImeGuard();
  const calcIme = useImeGuard();
  const auditSearchIme = useImeGuard();

  const repoOptions = useMemo(() => {
    const list: Array<{ id: string; name: string }> = [];
    const seen = new Set<string>();
    for (const r of availableRepos) {
      if (!seen.has(r.id)) {
        seen.add(r.id);
        list.push({ id: r.id, name: r.name });
      }
    }
    if (repoId && !seen.has(repoId)) {
      list.unshift({ id: repoId, name: repoName || repoId });
    }
    if (list.length === 0) {
      list.push({ id: DEFAULT_GLOBAL_REPO_ID, name: '默认工作区策略' });
    }
    return list;
  }, [availableRepos, repoId, repoName]);

  const [selectedRepoId, setSelectedRepoId] = useState<string>(
    () => repoId || repoOptions[0]?.id || DEFAULT_GLOBAL_REPO_ID,
  );

  // Sync selectedRepoId if caller changes active repoId and current selection is not in list
  useEffect(() => {
    if (repoId && repoOptions.some((r) => r.id === repoId)) {
      setSelectedRepoId(repoId);
    } else if (!repoOptions.some((r) => r.id === selectedRepoId) && repoOptions[0]) {
      setSelectedRepoId(repoOptions[0].id);
    }
  }, [repoId, repoOptions, selectedRepoId]);

  // 1. OS sandbox capability status
  const [capability, setCapability] = useState<SandboxCapabilityStatus | null>(initialCapability);
  const [probingCap, setProbingCap] = useState(false);

  const probeCapability = useCallback(async () => {
    if (!onProbeSandbox) {
      setCapability((prev) =>
        prev ?? {
          platform: typeof navigator !== 'undefined' ? navigator.platform : 'unknown',
          backend: 'unsupported',
          supported: false,
          binaryPath: null,
          detail: '当前为独立预览模式，连接 Tauri 桌面内核后将自动探测 macOS Seatbelt / Linux Bubblewrap。',
        },
      );
      return;
    }
    setProbingCap(true);
    try {
      const next = await onProbeSandbox();
      setCapability(next);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`探测 OS 沙箱能力失败：${msg}`, 'amber');
    } finally {
      setProbingCap(false);
    }
  }, [onNotify, onProbeSandbox]);

  useEffect(() => {
    if (!initialCapability) {
      void probeCapability();
    }
  }, [initialCapability, probeCapability]);

  // 2. Per-repo sandbox policy
  const [savedPolicy, setSavedPolicy] = useState<SandboxPolicy>(
    () => initialPolicy ?? createDefaultPolicy(selectedRepoId),
  );
  const [policyDraft, setPolicyDraft] = useState<SandboxPolicy>(
    () => initialPolicy ?? createDefaultPolicy(selectedRepoId),
  );
  const [loadingPolicy, setLoadingPolicy] = useState(false);
  const [savingPolicy, setSavingPolicy] = useState(false);
  const [dirInput, setDirInput] = useState('');

  useEffect(() => {
    let cancelled = false;
    if (!onGetSandboxPolicy) {
      const base =
        initialPolicy && initialPolicy.repoId === selectedRepoId
          ? initialPolicy
          : createDefaultPolicy(selectedRepoId);
      setSavedPolicy(base);
      setPolicyDraft(base);
      return;
    }
    setLoadingPolicy(true);
    void onGetSandboxPolicy(selectedRepoId)
      .then((res) => {
        if (cancelled) return;
        const normalized: SandboxPolicy = {
          repoId: res.repoId || selectedRepoId,
          enabled: Boolean(res.enabled),
          allowNetwork: res.allowNetwork ?? true,
          extraWritableDirs: Array.isArray(res.extraWritableDirs) ? res.extraWritableDirs : [],
          hardBlockDestructiveInFullAccess: res.hardBlockDestructiveInFullAccess ?? true,
          updatedAt: res.updatedAt ?? null,
        };
        setSavedPolicy(normalized);
        setPolicyDraft(normalized);
      })
      .catch((err) => {
        if (!cancelled) {
          const msg = err instanceof Error ? err.message : String(err);
          onNotify?.(`加载仓库沙箱策略失败：${msg}`, 'amber');
        }
      })
      .finally(() => {
        if (!cancelled) setLoadingPolicy(false);
      });
    return () => {
      cancelled = true;
    };
  }, [initialPolicy, onGetSandboxPolicy, onNotify, selectedRepoId]);

  const policyDirty = useMemo(() => {
    if (policyDraft.enabled !== savedPolicy.enabled) return true;
    if (policyDraft.allowNetwork !== savedPolicy.allowNetwork) return true;
    if (
      policyDraft.hardBlockDestructiveInFullAccess !== savedPolicy.hardBlockDestructiveInFullAccess
    ) {
      return true;
    }
    if (policyDraft.extraWritableDirs.length !== savedPolicy.extraWritableDirs.length) return true;
    return policyDraft.extraWritableDirs.some((d, i) => d !== savedPolicy.extraWritableDirs[i]);
  }, [policyDraft, savedPolicy]);

  const handleAddExtraDir = useCallback(() => {
    const clean = dirInput.trim();
    if (!clean) return;
    setPolicyDraft((prev) => {
      if (prev.extraWritableDirs.includes(clean)) return prev;
      return { ...prev, extraWritableDirs: [...prev.extraWritableDirs, clean] };
    });
    setDirInput('');
  }, [dirInput]);

  const handleRemoveExtraDir = useCallback((dir: string) => {
    setPolicyDraft((prev) => ({
      ...prev,
      extraWritableDirs: prev.extraWritableDirs.filter((d) => d !== dir),
    }));
  }, []);

  const handleSavePolicy = useCallback(async () => {
    if (savingPolicy) return;
    setSavingPolicy(true);
    try {
      const payload: UpsertSandboxPolicyPayload = {
        repoId: selectedRepoId,
        enabled: policyDraft.enabled,
        allowNetwork: policyDraft.allowNetwork,
        extraWritableDirs: policyDraft.extraWritableDirs,
        hardBlockDestructiveInFullAccess: policyDraft.hardBlockDestructiveInFullAccess,
      };
      const saved = onUpsertSandboxPolicy
        ? await onUpsertSandboxPolicy(payload)
        : { ...payload, updatedAt: new Date().toISOString() };
      setSavedPolicy(saved);
      setPolicyDraft(saved);
      onNotify?.('已保存仓库安全沙箱策略', 'emerald');
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`保存沙箱策略失败：${msg}`, 'amber');
    } finally {
      setSavingPolicy(false);
    }
  }, [onNotify, onUpsertSandboxPolicy, policyDraft, savingPolicy, selectedRepoId]);

  // 3. Command Risk Calculator
  const [commandInput, setCommandInput] = useState('');
  const [riskAssessment, setRiskAssessment] = useState<CommandRiskAssessment | null>(null);
  const [classifying, setClassifying] = useState(false);
  const classifySeqRef = useRef(0);

  const runClassify = useCallback(
    async (rawCmd: string) => {
      const trimmed = rawCmd.trim();
      if (!trimmed) {
        setRiskAssessment(null);
        return;
      }
      const seq = ++classifySeqRef.current;
      setClassifying(true);
      try {
        const res = onClassifyCommand
          ? await onClassifyCommand(trimmed)
          : fallbackClassifyCommand(trimmed);
        if (seq === classifySeqRef.current) {
          setRiskAssessment(res);
        }
      } catch (err) {
        if (seq === classifySeqRef.current) {
          const msg = err instanceof Error ? err.message : String(err);
          onNotify?.(`命令风险试算失败：${msg}`, 'amber');
        }
      } finally {
        if (seq === classifySeqRef.current) {
          setClassifying(false);
        }
      }
    },
    [onClassifyCommand, onNotify],
  );

  // Live debounced evaluation as user types
  useEffect(() => {
    const trimmed = commandInput.trim();
    if (!trimmed) {
      setRiskAssessment(null);
      return;
    }
    const timer = window.setTimeout(() => {
      void runClassify(trimmed);
    }, 240);
    return () => window.clearTimeout(timer);
  }, [commandInput, runClassify]);

  // 4. Tool Audit Log
  const [auditEntries, setAuditEntries] = useState<ToolAuditEntry[]>(initialAuditEntries);
  const [loadingAudit, setLoadingAudit] = useState(false);
  const [auditKeyword, setAuditKeyword] = useState('');
  const [riskFilter, setRiskFilter] = useState<'all' | CommandRiskLevel>('all');
  const [auditRepoScope, setAuditRepoScope] = useState<'all' | 'repo'>('all');
  const [confirmClearAudit, setConfirmClearAudit] = useState(false);
  const [clearingAudit, setClearingAudit] = useState(false);

  const refreshAuditLog = useCallback(async () => {
    if (!onListAuditLog) return;
    setLoadingAudit(true);
    try {
      const list = await onListAuditLog({
        repoId: auditRepoScope === 'repo' ? selectedRepoId : null,
        riskLevel: riskFilter === 'all' ? null : riskFilter,
        limit: 200,
      });
      setAuditEntries(Array.isArray(list) ? list : []);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`加载工具审计日志失败：${msg}`, 'amber');
    } finally {
      setLoadingAudit(false);
    }
  }, [auditRepoScope, onListAuditLog, onNotify, riskFilter, selectedRepoId]);

  useEffect(() => {
    if (!onListAuditLog) {
      setAuditEntries(initialAuditEntries);
      return;
    }
    void refreshAuditLog();
  }, [initialAuditEntries, onListAuditLog, refreshAuditLog]);

  const handleConfirmClearAudit = useCallback(async () => {
    if (clearingAudit) return;
    setClearingAudit(true);
    try {
      const deletedCount = onClearAuditLog ? await onClearAuditLog(null) : auditEntries.length;
      setAuditEntries([]);
      setConfirmClearAudit(false);
      onNotify?.(`已清空 ${deletedCount} 条历史工具审计记录`, 'emerald');
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`清空审计日志失败：${msg}`, 'amber');
    } finally {
      setClearingAudit(false);
    }
  }, [auditEntries.length, clearingAudit, onClearAuditLog, onNotify]);

  const riskCounts = useMemo(() => {
    const counts: Record<CommandRiskLevel, number> = {
      read_only: 0,
      workspace_write: 0,
      network_or_install: 0,
      destructive_or_privilege: 0,
    };
    for (const item of auditEntries) {
      const lvl = normalizeRiskLevel(item.riskLevel);
      counts[lvl] += 1;
    }
    return counts;
  }, [auditEntries]);

  const filteredAuditEntries = useMemo(() => {
    const q = auditKeyword.trim().toLowerCase();
    return auditEntries.filter((entry) => {
      if (riskFilter !== 'all' && normalizeRiskLevel(entry.riskLevel) !== riskFilter) {
        return false;
      }
      if (auditRepoScope === 'repo' && entry.repoId && entry.repoId !== selectedRepoId) {
        return false;
      }
      if (!q) return true;
      const haystack = [
        entry.toolName,
        entry.engine ?? '',
        entry.redactedSummary,
        entry.decision,
        entry.decisionSource,
        formatDecisionSourceLabel(entry.decisionSource),
      ]
        .join(' ')
        .toLowerCase();
      return haystack.includes(q);
    });
  }, [auditEntries, auditKeyword, auditRepoScope, riskFilter, selectedRepoId]);

  const sandboxSearchMatch = matchesSearchQuery(
    searchQuery,
    'sandbox seatbelt bwrap bubblewrap 沙箱 安全 隔离 网络 FullAccess 高危 销毁 可写目录',
  );
  const calcSearchMatch = matchesSearchQuery(
    searchQuery,
    'risk classifier 命令 风险 试算 评估 destructive rm git push force',
  );
  const auditSearchMatch = matchesSearchQuery(
    searchQuery,
    'audit log 审计 日志 tool_audit_log 脱敏 redacted 权限 清空',
  );

  const selectedRepoLabel =
    repoOptions.find((r) => r.id === selectedRepoId)?.name ?? selectedRepoId;
  const [extraDirsExpanded, setExtraDirsExpanded] = useState(false);
  const showExtraDirs = extraDirsExpanded || policyDraft.extraWritableDirs.length > 0;

  return (
    <div className="ks-stack ssx-root">
      {/* 1. OS Sandbox Capability Banner */}
      <section className="ks-section">
        <div
          className={`ssx-capability-banner ${
            capability ? (capability.supported ? 'supported' : 'degraded') : ''
          }`}
        >
          <div className="ssx-cap-main">
            <span className="ssx-cap-icon" aria-hidden="true">
              {capability?.supported ? (
                <ShieldCheck size={17} strokeWidth={1.7} trigger="none" />
              ) : (
                <ShieldAlert size={17} strokeWidth={1.7} trigger="none" />
              )}
            </span>
            <div className="ssx-cap-copy">
              <div className="ssx-cap-title-row">
                <h3 className="ssx-cap-title">{formatBackendTitle(capability)}</h3>
                {capability && (
                  <span className={`ssx-pill ${capability.supported ? 'ok' : 'warn'}`}>
                    {capability.supported ? '内核支持' : '降级模式'}
                  </span>
                )}
                {capability?.platform && (
                  <span className="ssx-pill nqr-mono">{capability.platform}</span>
                )}
              </div>
              <p className="ssx-cap-detail">
                {capability?.detail ||
                  '检测本机 OS 级沙箱后端（macOS Seatbelt / Linux Bubblewrap），用于限制 Agent 子进程的文件写入范围与敏感凭据读取。'}
              </p>
              {capability?.binaryPath && (
                <span className="ssx-cap-path" title={capability.binaryPath}>
                  <Terminal size={11} strokeWidth={1.6} trigger="none" />
                  <span>{capability.binaryPath}</span>
                </span>
              )}
            </div>
          </div>

          <button
            type="button"
            className="btn secondary sm"
            disabled={probingCap}
            onClick={() => void probeCapability()}
          >
            <RotateCw
              size={13}
              strokeWidth={1.7}
              trigger="none"
              className={probingCap ? 'nqr-spin' : undefined}
            />
            <span>{probingCap ? '探测中' : '重新探测'}</span>
          </button>
        </div>
      </section>

      {/* 2. Per-Repo Sandbox Policy */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">仓库级安全沙箱策略</h3>
              <span className={`ks-count-pill ${policyDraft.enabled ? 'ok' : ''}`}>
                {policyDraft.enabled ? '已开启隔离' : '未开启隔离'}
              </span>
            </div>
            <p className="ks-section-sub">
              为每个代码仓库单独控制 OS 级文件系统写沙箱、外网访问权限、额外可写目录及高危销毁命令硬护栏
            </p>
          </div>

          <div className="ssx-repo-select-wrap">
            <select
              className="ssx-select"
              aria-label="选择仓库"
              value={selectedRepoId}
              onChange={(e) => setSelectedRepoId(e.target.value)}
            >
              {repoOptions.map((r) => (
                <option key={r.id} value={r.id}>
                  {r.name}
                </option>
              ))}
            </select>
            <span className="ssx-select-chev" aria-hidden="true">
              <ChevronDown size={13} strokeWidth={1.8} trigger="none" />
            </span>
          </div>
        </div>

        <div className={`ks-card ${sandboxSearchMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">启用 OS 级文件系统沙箱</span>
                {capability && !capability.supported && (
                  <span className="ssx-pill warn">当前平台不支持，将回退至路径守卫</span>
                )}
              </div>
              <span className="ks-row-desc">
                仅允许子进程写入当前工作区、临时目录与下方白名单目录，并屏蔽 ~/.ssh、~/.aws、~/.gnupg、~/.kube 与 ~/.keel/mesh-vault
              </span>
            </div>
            <div className="ks-row-control">
              <button
                type="button"
                role="switch"
                aria-checked={policyDraft.enabled}
                aria-label="启用 OS 级文件系统沙箱"
                disabled={loadingPolicy}
                className={`ks-switch ${policyDraft.enabled ? 'on' : ''}`}
                onClick={() =>
                  setPolicyDraft((prev) => ({ ...prev, enabled: !prev.enabled }))
                }
              >
                <span className="ks-switch-thumb" />
              </button>
            </div>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <Globe size={14} strokeWidth={1.7} trigger="none" />
                <span className="ks-row-label">允许沙箱内进程访问外网</span>
              </div>
              <span className="ks-row-desc">
                关闭后将在 Seatbelt 注入 deny network-outbound 或 Bubblewrap 注入 --unshare-net，完全阻断出站连接
              </span>
            </div>
            <div className="ks-row-control">
              <button
                type="button"
                role="switch"
                aria-checked={policyDraft.allowNetwork}
                aria-label="允许沙箱内进程访问外网"
                disabled={loadingPolicy}
                className={`ks-switch ${policyDraft.allowNetwork ? 'on' : ''}`}
                onClick={() =>
                  setPolicyDraft((prev) => ({ ...prev, allowNetwork: !prev.allowNetwork }))
                }
              >
                <span className="ks-switch-thumb" />
              </button>
            </div>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">FullAccess 模式下仍硬拦截高危销毁命令</span>
                <span className="ssx-pill ok">推荐开启</span>
              </div>
              <span className="ks-row-desc">
                即使线程处于自动批准或 FullAccess 模式，遇到 rm -rf、git push --force、git reset --hard、curl | sh 或提权命令仍强制拦截并请求确认
              </span>
            </div>
            <div className="ks-row-control">
              <button
                type="button"
                role="switch"
                aria-checked={policyDraft.hardBlockDestructiveInFullAccess}
                aria-label="FullAccess 模式下仍硬拦截高危销毁命令"
                disabled={loadingPolicy}
                className={`ks-switch ${
                  policyDraft.hardBlockDestructiveInFullAccess ? 'on' : ''
                }`}
                onClick={() =>
                  setPolicyDraft((prev) => ({
                    ...prev,
                    hardBlockDestructiveInFullAccess: !prev.hardBlockDestructiveInFullAccess,
                  }))
                }
              >
                <span className="ks-switch-thumb" />
              </button>
            </div>
          </div>

          <div className="ks-row column">
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', width: '100%', gap: 12 }}>
              <button
                type="button"
                className="ks-inline-disclosure-btn"
                aria-expanded={showExtraDirs}
                onClick={() => setExtraDirsExpanded((v) => !v)}
              >
                <ChevronRight
                  size={13}
                  strokeWidth={1.8}
                  trigger="none"
                  style={{
                    transform: showExtraDirs ? 'rotate(90deg)' : 'rotate(0deg)',
                    transition: 'transform 160ms ease',
                  }}
                />
                <span className="ks-row-label">额外可写目录白名单</span>
                <span className="ks-count-pill">
                  {policyDraft.extraWritableDirs.length > 0
                    ? `${policyDraft.extraWritableDirs.length} 个目录`
                    : '默认仅当前仓库'}
                </span>
              </button>
            </div>

            <CollapseRegion open={showExtraDirs}>
              <div className="ssx-dirs-box" style={{ paddingTop: 8 }}>
                <span className="ks-row-desc" style={{ marginBottom: 6, display: 'block' }}>
                  除当前仓库与系统临时目录外，允许沙箱内构建工具写入的绝对路径（如 ~/.cargo 或 ~/Library/Caches/pnpm）
                </span>
                <div className="ssx-dirs-input-row">
                  <input
                    type="text"
                    className="ks-input mono"
                    value={dirInput}
                    onChange={(e) => setDirInput(e.target.value)}
                    placeholder="输入绝对路径，如 /Users/you/.cargo 或 ~/.cache/pnpm"
                    {...dirIme.compositionProps}
                    onKeyDown={(e) => {
                      if (dirIme.handleImeKeyDown(e)) return;
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        handleAddExtraDir();
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="btn secondary sm"
                    disabled={!dirInput.trim()}
                    onClick={handleAddExtraDir}
                  >
                    <FolderPlus size={13} strokeWidth={1.7} trigger="none" />
                    <span>添加目录</span>
                  </button>
                </div>

                {policyDraft.extraWritableDirs.length > 0 && (
                  <div className="ssx-dirs-list">
                    {policyDraft.extraWritableDirs.map((dir) => (
                      <span key={dir} className="ssx-dir-chip" title={dir}>
                        <span className="ssx-dir-chip-path">{dir}</span>
                        <button
                          type="button"
                          className="ssx-dir-remove"
                          aria-label={`移除目录 ${dir}`}
                          onClick={() => handleRemoveExtraDir(dir)}
                        >
                          <X size={11} strokeWidth={1.8} trigger="none" />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
              </div>
            </CollapseRegion>
          </div>

          <div className="ssx-policy-foot">
            <div className="ssx-policy-meta">
              {policyDirty ? (
                <>
                  <span className="ssx-dirty-dot" aria-hidden="true" />
                  <span>「{selectedRepoLabel}」有未保存的策略更改</span>
                </>
              ) : (
                <span>
                  作用仓库：{selectedRepoLabel}
                  {savedPolicy.updatedAt ? ` · 上次保存 ${formatShortTime(savedPolicy.updatedAt)}` : ''}
                </span>
              )}
            </div>
            <div className="ssx-policy-actions">
              {policyDirty && (
                <button
                  type="button"
                  className="btn ghost sm"
                  disabled={savingPolicy}
                  onClick={() => setPolicyDraft(savedPolicy)}
                >
                  还原修改
                </button>
              )}
              <button
                type="button"
                className="btn primary sm"
                disabled={savingPolicy || loadingPolicy || !policyDirty}
                onClick={() => void handleSavePolicy()}
              >
                {savingPolicy ? (
                  <LoaderCircle size={13} strokeWidth={1.8} trigger="none" className="nqr-spin" />
                ) : (
                  <Check size={13} strokeWidth={1.8} trigger="none" />
                )}
                <span>{savingPolicy ? '保存中…' : '保存策略'}</span>
              </button>
            </div>
          </div>
        </div>
      </section>

      {betweenPolicyAndDiagnostics}

      {/* 3. Interactive Command Risk Calculator (collapsed disclosure) */}
      <SettingsDisclosure
        title="命令风险试算器"
        subtitle="输入 Shell 命令实时模拟内核分词器与 4 级风险判定引擎"
        badge={<span className="ks-count-pill">试算工具</span>}
        forceOpen={calcSearchMatch}
        highlighted={calcSearchMatch}
      >
        <div className="ks-card">
          <div className="ssx-calc-body">
            <div className="ssx-calc-input-row">
              <div className="ssx-calc-input-wrap">
                <span className="ssx-calc-prompt-icon" aria-hidden="true">
                  <Terminal size={13} strokeWidth={1.7} trigger="none" />
                </span>
                <input
                  type="text"
                  className="ssx-calc-input"
                  value={commandInput}
                  onChange={(e) => setCommandInput(e.target.value)}
                  placeholder="输入待评估的命令，例如 rm -r -f ./dist 或 curl ... | sh"
                  aria-label="命令风险试算输入"
                  {...calcIme.compositionProps}
                  onKeyDown={(e) => {
                    if (calcIme.handleImeKeyDown(e)) return;
                    if (e.key === 'Enter') {
                      e.preventDefault();
                      void runClassify(commandInput);
                    }
                  }}
                />
              </div>

              <button
                type="button"
                className="btn secondary sm"
                disabled={!commandInput.trim() || classifying}
                onClick={() => void runClassify(commandInput)}
              >
                {classifying ? (
                  <LoaderCircle size={13} strokeWidth={1.8} trigger="none" className="nqr-spin" />
                ) : (
                  <Shield size={13} strokeWidth={1.7} trigger="none" />
                )}
                <span>试算风险</span>
              </button>
            </div>

            <div className="ssx-sample-strip">
              <span className="ssx-sample-label">快速试算：</span>
              {SAMPLE_COMMANDS.map((sample) => (
                <button
                  key={sample}
                  type="button"
                  className="ssx-sample-chip"
                  onClick={() => {
                    setCommandInput(sample);
                    void runClassify(sample);
                  }}
                >
                  {sample}
                </button>
              ))}
            </div>

            {riskAssessment && (
              <div className={`ssx-risk-result ${riskAssessment.level}`}>
                <div className="ssx-risk-head">
                  <div className="ssx-risk-head-left">
                    <span
                      className={`ssx-pill ${RISK_META[riskAssessment.level].pillClass}`}
                    >
                      {RISK_META[riskAssessment.level].label}
                    </span>
                    {riskAssessment.requiresHardConfirmation && (
                      <span className="ssx-pill danger">
                        <TriangleAlert size={11} strokeWidth={1.8} trigger="none" />
                        <span>触发高危硬拦截</span>
                      </span>
                    )}
                  </div>
                  <span className="ssx-risk-score">
                    风险分值 {riskAssessment.score} / 100
                  </span>
                </div>

                {riskAssessment.summary && (
                  <p className="ssx-risk-summary">{riskAssessment.summary}</p>
                )}

                {riskAssessment.reasons.length > 0 && (
                  <ul className="ssx-risk-reasons">
                    {riskAssessment.reasons.map((reason, idx) => (
                      <li key={idx}>{reason}</li>
                    ))}
                  </ul>
                )}

                {riskAssessment.segments.length > 0 && (
                  <div className="ssx-risk-segments">
                    <span className="ssx-sample-label">解析片段：</span>
                    {riskAssessment.segments.map((seg, idx) => (
                      <span key={idx} className="ssx-segment-chip">
                        {seg}
                      </span>
                    ))}
                  </div>
                )}
              </div>
            )}
          </div>
        </div>
      </SettingsDisclosure>

      {/* 4. Searchable & Filterable Tool Audit Log (collapsed disclosure) */}
      <SettingsDisclosure
        title="工具调用与权限审计日志"
        subtitle="已自动脱敏落盘的命令审批记录、风险等级与沙箱状态"
        badge={<span className="ks-count-pill">{auditEntries.length} 条记录</span>}
        actions={
          <>
            <button
              type="button"
              className="btn ghost xs"
              disabled={loadingAudit}
              onClick={() => void refreshAuditLog()}
              title="刷新审计日志"
            >
              <RotateCw
                size={12}
                strokeWidth={1.7}
                trigger="none"
                className={loadingAudit ? 'nqr-spin' : undefined}
              />
              <span>刷新</span>
            </button>
            <button
              type="button"
              className="btn secondary xs"
              disabled={auditEntries.length === 0 || clearingAudit}
              onClick={() => setConfirmClearAudit(true)}
            >
              <Trash size={12} strokeWidth={1.7} trigger="none" />
              <span>清空</span>
            </button>
          </>
        }
        forceOpen={auditSearchMatch}
        highlighted={auditSearchMatch}
      >
        <div className="ks-card">
          <div className="ks-row" style={{ paddingTop: 10, paddingBottom: 10 }}>
            <span className="ks-row-desc">按仓库范围筛选</span>
            <div className="ks-segmented" role="tablist" aria-label="审计仓库范围">
              <button
                type="button"
                role="tab"
                aria-selected={auditRepoScope === 'all'}
                className={`ks-seg-btn ${auditRepoScope === 'all' ? 'active' : ''}`}
                onClick={() => setAuditRepoScope('all')}
              >
                全部仓库
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={auditRepoScope === 'repo'}
                className={`ks-seg-btn ${auditRepoScope === 'repo' ? 'active' : ''}`}
                onClick={() => setAuditRepoScope('repo')}
              >
                当前仓库
              </button>
            </div>
          </div>
          {/* 2-step Clear Audit Confirmation */}
          {confirmClearAudit && (
            <div className="ssx-confirm-bar" role="alert">
              <span className="ssx-confirm-copy">
                <TriangleAlert size={14} strokeWidth={1.8} trigger="none" />
                <span>确认永久清空历史工具调用审计日志？此操作不可撤销。</span>
              </span>
              <div className="ssx-confirm-actions">
                <button
                  type="button"
                  className="btn ghost xs"
                  disabled={clearingAudit}
                  onClick={() => setConfirmClearAudit(false)}
                >
                  取消
                </button>
                <button
                  type="button"
                  className="btn danger-solid xs"
                  disabled={clearingAudit}
                  onClick={() => void handleConfirmClearAudit()}
                >
                  {clearingAudit ? '清空中…' : '确认清空'}
                </button>
              </div>
            </div>
          )}

          {/* Search & Risk Filter Pills */}
          <div className="ssx-audit-toolbar">
            <div className="ssx-audit-search">
              <span className="ssx-audit-search-icon" aria-hidden="true">
                <Search size={13} strokeWidth={1.7} trigger="none" />
              </span>
              <input
                type="text"
                value={auditKeyword}
                onChange={(e) => setAuditKeyword(e.target.value)}
                placeholder="筛选工具名、摘要或引擎…"
                aria-label="筛选审计日志"
                {...auditSearchIme.compositionProps}
                onKeyDown={(e) => {
                  if (auditSearchIme.handleImeKeyDown(e)) return;
                  if (e.key === 'Escape' && auditKeyword) {
                    e.preventDefault();
                    setAuditKeyword('');
                  }
                }}
              />
              {auditKeyword && (
                <button
                  type="button"
                  className="ssx-audit-search-clear"
                  aria-label="清除搜索关键词"
                  onClick={() => setAuditKeyword('')}
                >
                  <X size={11} strokeWidth={1.8} trigger="none" />
                </button>
              )}
            </div>

            <div className="ssx-risk-pills" role="group" aria-label="按风险等级筛选">
              <button
                type="button"
                className={`ssx-filter-pill ${riskFilter === 'all' ? 'active' : ''}`}
                onClick={() => setRiskFilter('all')}
              >
                <span>全部</span>
                <span>{auditEntries.length}</span>
              </button>
              {RISK_ORDER.map((lvl) => (
                <button
                  key={lvl}
                  type="button"
                  className={`ssx-filter-pill ${riskFilter === lvl ? 'active' : ''}`}
                  onClick={() => setRiskFilter(lvl)}
                >
                  <span>{RISK_META[lvl].label}</span>
                  <span>{riskCounts[lvl]}</span>
                </button>
              ))}
            </div>
          </div>

          {filteredAuditEntries.length > 0 ? (
            <div className="ssx-audit-table-wrap">
              <table className="ssx-audit-table">
                <thead>
                  <tr>
                    <th>时间</th>
                    <th>工具 / 引擎</th>
                    <th>风险等级</th>
                    <th>决策 / 来源</th>
                    <th>沙箱</th>
                    <th>脱敏摘要</th>
                  </tr>
                </thead>
                <tbody>
                  {filteredAuditEntries.map((entry) => {
                    const risk = normalizeRiskLevel(entry.riskLevel);
                    const decision = formatDecisionLabel(entry.decision);
                    const sourceLabel = formatDecisionSourceLabel(entry.decisionSource);
                    return (
                      <tr key={entry.id}>
                        <td className="ssx-audit-time" title={entry.createdAt}>
                          {formatShortTime(entry.createdAt)}
                        </td>
                        <td>
                          <div className="ssx-audit-tool-cell">
                            <span className="ssx-audit-tool-name">{entry.toolName}</span>
                            {entry.engine && (
                              <span className="ssx-audit-engine">{entry.engine}</span>
                            )}
                          </div>
                        </td>
                        <td>
                          <span className={`ssx-pill ${RISK_META[risk].pillClass}`}>
                            {RISK_META[risk].label}
                          </span>
                        </td>
                        <td>
                          <div className="ssx-audit-decision-cell">
                            <span
                              className={`ssx-pill ${
                                decision.tone === 'neutral' ? '' : decision.tone
                              }`}
                            >
                              {decision.text}
                            </span>
                            <span className="ssx-pill">{sourceLabel}</span>
                          </div>
                        </td>
                        <td>
                          <span
                            className={`ssx-shield-badge ${entry.sandboxed ? 'active' : ''}`}
                            title={
                              entry.sandboxed
                                ? '在 OS 级安全沙箱内隔离执行'
                                : '未启用 OS 沙箱隔离'
                            }
                            aria-label={entry.sandboxed ? '沙箱已隔离' : '未沙箱隔离'}
                          >
                            {entry.sandboxed ? (
                              <ShieldCheck size={13} strokeWidth={1.8} trigger="none" />
                            ) : (
                              <ShieldOff size={13} strokeWidth={1.6} trigger="none" />
                            )}
                          </span>
                        </td>
                        <td>
                          <div
                            className="ssx-audit-summary"
                            title={entry.redactedSummary}
                          >
                            {renderRedactedSummary(entry.redactedSummary)}
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          ) : (
            <div className="ssx-empty-box">
              <Info size={16} strokeWidth={1.6} trigger="none" />
              <span className="ssx-empty-title">
                {auditEntries.length === 0 ? '暂无工具调用审计记录' : '没有符合筛选条件的审计记录'}
              </span>
              <span>
                {auditEntries.length === 0
                  ? 'Agent 执行 Shell 命令或工具调用后，脱敏日志会自动显示在此处。'
                  : '尝试切换风险等级筛选或清空搜索关键词。'}
              </span>
            </div>
          )}
        </div>
      </SettingsDisclosure>
    </div>
  );
}

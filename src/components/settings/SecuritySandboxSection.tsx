import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronDown,
  FolderPlus,
  Globe,
  Info,
  RotateCw,
  Search,
  Shield,
  ShieldAlert,
  ShieldCheck,
  ShieldOff,
  Trash,
  TriangleAlert,
  X,
} from 'lucide-react';
import { useImeGuard } from '../../lib/ime';
import type { AppSettings, PermissionMode } from '../../types/ipc';
import { CollapseRegion } from '../motion/CollapseRegion';
import { matchesSearchQuery } from './extSettings';
import { ADVANCED_SEARCH_HAYSTACKS } from './settingsRoutes';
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
  settings: AppSettings;
  onUpdateSettings: (next: AppSettings, toastMsg?: string) => Promise<void>;
  repoId?: string | null;
  repoName?: string | null;
  availableRepos?: ReadonlyArray<{ id: string; name: string; path?: string }>;
  searchQuery?: string;
  forceOpenAdvanced?: boolean;
  initialCapability?: SandboxCapabilityStatus | null;
  initialPolicy?: SandboxPolicy | null;
  initialAuditEntries?: ToolAuditEntry[];
  onProbeSandbox?: () => Promise<SandboxCapabilityStatus>;
  onGetSandboxPolicy?: (repoId: string) => Promise<SandboxPolicy>;
  onUpsertSandboxPolicy?: (payload: UpsertSandboxPolicyPayload) => Promise<SandboxPolicy>;
  onListAuditLog?: (query?: SecurityAuditQuery) => Promise<ToolAuditEntry[]>;
  onClearAuditLog?: (beforeIso?: string | null) => Promise<number>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
  /** Rendered between Card 1 (execution approval) and Card 3 (OS sandbox). */
  permissionRulesNode?: React.ReactNode;
  /** Rendered inside the bottom Advanced disclosure before the audit log. */
  systemPermissionsNode?: React.ReactNode;
}

const DEFAULT_GLOBAL_REPO_ID = '__global__';
const EMPTY_REPOS: ReadonlyArray<{ id: string; name: string; path?: string }> = [];
const EMPTY_AUDIT_ENTRIES: ToolAuditEntry[] = [];

const PERMISSION_OPTIONS: ReadonlyArray<{
  id: PermissionMode;
  label: string;
}> = [
  { id: 'supervised', label: '每次询问' },
  { id: 'auto_edits', label: '自动编辑' },
  { id: 'full_access', label: '完全访问' },
];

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

function formatBackendPill(cap: SandboxCapabilityStatus | null): string {
  if (!cap) return '探测中';
  if (cap.backend === 'seatbelt' && cap.supported) return 'Seatbelt 就绪';
  if (cap.backend === 'bubblewrap' && cap.supported) return 'Bubblewrap 就绪';
  if (cap.supported) return `${cap.backend} 就绪`;
  return '降级路径守卫';
}

function formatDecisionLabel(decision: string): {
  text: string;
  tone: 'ok' | 'danger' | 'warn' | 'neutral';
} {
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

function renderPermissionShield(mode: PermissionMode) {
  if (mode === 'full_access') {
    return <ShieldAlert size={13} strokeWidth={1.7} className="ks-shield-full" />;
  }
  if (mode === 'auto_edits') {
    return <ShieldCheck size={13} strokeWidth={1.7} className="ks-shield-auto" />;
  }
  return <Shield size={13} strokeWidth={1.7} className="ks-shield-supervised" />;
}

export function SecuritySandboxSection({
  settings,
  onUpdateSettings,
  repoId,
  repoName,
  availableRepos = EMPTY_REPOS,
  searchQuery = '',
  forceOpenAdvanced = false,
  initialCapability = null,
  initialPolicy = null,
  initialAuditEntries = EMPTY_AUDIT_ENTRIES,
  onProbeSandbox,
  onGetSandboxPolicy,
  onUpsertSandboxPolicy,
  onListAuditLog,
  onClearAuditLog,
  onNotify,
  permissionRulesNode,
  systemPermissionsNode,
}: SecuritySandboxSectionProps) {
  const dirIme = useImeGuard();
  const auditSearchIme = useImeGuard();

  const currentPermMode: PermissionMode =
    settings.permissionMode ?? (settings.autoInternalAlign ? 'auto_edits' : 'supervised');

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
  const selectedRepoIdRef = useRef(selectedRepoId);
  selectedRepoIdRef.current = selectedRepoId;
  const prevRepoIdPropRef = useRef(repoId);

  useEffect(() => {
    if (repoId !== prevRepoIdPropRef.current) {
      prevRepoIdPropRef.current = repoId;
      if (repoId && repoOptions.some((r) => r.id === repoId)) {
        setSelectedRepoId(repoId);
        return;
      }
    }
    if (!repoOptions.some((r) => r.id === selectedRepoId) && repoOptions[0]) {
      setSelectedRepoId(repoOptions[0].id);
    }
  }, [repoId, repoOptions, selectedRepoId]);

  // 1. OS sandbox capability status (compact header capsule)
  const [capability, setCapability] = useState<SandboxCapabilityStatus | null>(initialCapability);
  const [probingCap, setProbingCap] = useState(false);

  const probeCapability = useCallback(async () => {
    if (!onProbeSandbox) {
      setCapability(
        (prev) =>
          prev ?? {
            platform: typeof navigator !== 'undefined' ? navigator.platform : 'unknown',
            backend: 'unsupported',
            supported: false,
            binaryPath: null,
            detail: '独立预览模式下未连接桌面沙箱后端',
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

  // 2. Per-repo sandbox policy (immediate save on every toggle/edit with cross-repo & race protection)
  const [policy, setPolicy] = useState<SandboxPolicy>(
    () => initialPolicy ?? createDefaultPolicy(selectedRepoId),
  );
  const policyRef = useRef<SandboxPolicy>(policy);
  const committedPolicyRef = useRef<SandboxPolicy>(policy);
  const saveSeqRef = useRef(0);
  const saveQueueRef = useRef<Promise<void>>(Promise.resolve());
  const [loadingPolicy, setLoadingPolicy] = useState(false);
  const loadingPolicyRef = useRef(false);
  const [dirInput, setDirInput] = useState('');

  useEffect(() => {
    let cancelled = false;
    // Invalidate any in-flight save from the previously selected repo
    saveSeqRef.current += 1;

    if (!onGetSandboxPolicy) {
      const base =
        initialPolicy && initialPolicy.repoId === selectedRepoId
          ? initialPolicy
          : createDefaultPolicy(selectedRepoId);
      policyRef.current = base;
      committedPolicyRef.current = base;
      loadingPolicyRef.current = false;
      setLoadingPolicy(false);
      setPolicy(base);
      return;
    }
    loadingPolicyRef.current = true;
    setLoadingPolicy(true);
    void onGetSandboxPolicy(selectedRepoId)
      .then((res) => {
        if (cancelled) return;
        const loaded: SandboxPolicy = {
          repoId: res.repoId || selectedRepoId,
          enabled: Boolean(res.enabled),
          allowNetwork: res.allowNetwork ?? true,
          extraWritableDirs: Array.isArray(res.extraWritableDirs) ? res.extraWritableDirs : [],
          hardBlockDestructiveInFullAccess: res.hardBlockDestructiveInFullAccess ?? true,
          updatedAt: res.updatedAt ?? null,
        };
        policyRef.current = loaded;
        committedPolicyRef.current = loaded;
        setPolicy(loaded);
      })
      .catch((err) => {
        if (!cancelled) {
          const msg = err instanceof Error ? err.message : String(err);
          onNotify?.(`加载仓库沙箱策略失败：${msg}`, 'amber');
        }
      })
      .finally(() => {
        if (!cancelled) {
          loadingPolicyRef.current = false;
          setLoadingPolicy(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [initialPolicy, onGetSandboxPolicy, onNotify, selectedRepoId]);

  const persistPolicyImmediate = useCallback(
    async (updater: (cur: SandboxPolicy) => SandboxPolicy, toastMsg?: string) => {
      const targetRepoId = selectedRepoIdRef.current;
      if (loadingPolicyRef.current || policyRef.current.repoId !== targetRepoId) {
        return;
      }
      const next: SandboxPolicy = { ...updater(policyRef.current), repoId: targetRepoId };
      const seq = ++saveSeqRef.current;
      policyRef.current = next;
      setPolicy(next);

      if (!onUpsertSandboxPolicy) {
        committedPolicyRef.current = next;
        if (toastMsg) onNotify?.(toastMsg, 'emerald');
        return;
      }

      const runSave = async () => {
        try {
          const saved = await onUpsertSandboxPolicy({
            repoId: targetRepoId,
            enabled: next.enabled,
            allowNetwork: next.allowNetwork,
            extraWritableDirs: next.extraWritableDirs,
            hardBlockDestructiveInFullAccess: next.hardBlockDestructiveInFullAccess,
          });
          if (targetRepoId === selectedRepoIdRef.current) {
            committedPolicyRef.current = saved;
            if (seq === saveSeqRef.current) {
              policyRef.current = saved;
              setPolicy(saved);
              if (toastMsg) onNotify?.(toastMsg, 'emerald');
            }
          }
        } catch (err) {
          if (seq === saveSeqRef.current && targetRepoId === selectedRepoIdRef.current) {
            const rollback = committedPolicyRef.current;
            policyRef.current = rollback;
            setPolicy(rollback);
          }
          const msg = err instanceof Error ? err.message : String(err);
          onNotify?.(`保存沙箱策略失败：${msg}`, 'amber');
        }
      };

      const queued = saveQueueRef.current.then(runSave, runSave);
      saveQueueRef.current = queued;
      await queued;
    },
    [onNotify, onUpsertSandboxPolicy],
  );

  const handleAddExtraDir = useCallback(() => {
    if (loadingPolicyRef.current) return;
    const clean = dirInput.trim();
    if (!clean) return;
    if (policyRef.current.extraWritableDirs.includes(clean)) {
      setDirInput('');
      return;
    }
    setDirInput('');
    void persistPolicyImmediate(
      (cur) => ({
        ...cur,
        extraWritableDirs: cur.extraWritableDirs.includes(clean)
          ? cur.extraWritableDirs
          : [...cur.extraWritableDirs, clean],
      }),
      '已添加沙箱可写目录',
    );
  }, [dirInput, persistPolicyImmediate]);

  const handleRemoveExtraDir = useCallback(
    (dir: string) => {
      if (loadingPolicyRef.current) return;
      void persistPolicyImmediate(
        (cur) => ({
          ...cur,
          extraWritableDirs: cur.extraWritableDirs.filter((d) => d !== dir),
        }),
        '已移除沙箱可写目录',
      );
    },
    [persistPolicyImmediate],
  );

  // 3. Tool Audit Log (inside bottom Advanced disclosure)
  const [auditEntries, setAuditEntries] = useState<ToolAuditEntry[]>(initialAuditEntries);
  const [loadingAudit, setLoadingAudit] = useState(false);
  const [auditKeyword, setAuditKeyword] = useState('');
  const [riskFilter, setRiskFilter] = useState<'all' | CommandRiskLevel>('all');
  const [auditRepoScope, setAuditRepoScope] = useState<'all' | 'repo'>('all');
  const [confirmClearAudit, setConfirmClearAudit] = useState(false);
  const [clearingAudit, setClearingAudit] = useState(false);
  const auditSeqRef = useRef(0);
  const effectiveAuditRepoId = auditRepoScope === 'repo' ? selectedRepoId : null;

  const refreshAuditLog = useCallback(async () => {
    if (!onListAuditLog) return;
    const seq = ++auditSeqRef.current;
    setLoadingAudit(true);
    try {
      const list = await onListAuditLog({
        repoId: effectiveAuditRepoId,
        riskLevel: riskFilter === 'all' ? null : riskFilter,
        limit: 200,
      });
      if (seq === auditSeqRef.current) {
        setAuditEntries(Array.isArray(list) ? list : []);
      }
    } catch (err) {
      if (seq === auditSeqRef.current) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`加载工具审计日志失败：${msg}`, 'amber');
      }
    } finally {
      if (seq === auditSeqRef.current) {
        setLoadingAudit(false);
      }
    }
  }, [effectiveAuditRepoId, onListAuditLog, onNotify, riskFilter]);

  useEffect(() => {
    if (!onListAuditLog) return;
    void refreshAuditLog();
  }, [onListAuditLog, refreshAuditLog]);

  useEffect(() => {
    if (onListAuditLog) return;
    setAuditEntries(initialAuditEntries);
  }, [initialAuditEntries, onListAuditLog]);

  const handleConfirmClearAudit = useCallback(async () => {
    if (clearingAudit) return;
    setClearingAudit(true);
    try {
      const deletedCount = onClearAuditLog ? await onClearAuditLog(null) : auditEntries.length;
      setAuditEntries([]);
      setConfirmClearAudit(false);
      onNotify?.(`已清空 ${deletedCount} 条审计记录`, 'emerald');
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

  const approvalMatch = matchesSearchQuery(
    searchQuery,
    'permission supervised auto_edits full_access 权限 审批 每次询问 自动编辑 完全访问 高危 销毁 硬拦截',
  );
  const sandboxSearchMatch = matchesSearchQuery(
    searchQuery,
    'sandbox seatbelt bwrap bubblewrap 沙箱 安全 隔离 网络 可写目录',
  );
  const advancedMatch = matchesSearchQuery(searchQuery, ADVANCED_SEARCH_HAYSTACKS.securityAdvanced);

  return (
    <div className="ks-stack ssx-root">
      {/* Card 1: Global Execution Permission & Destructive Hard Block (2 first-screen controls) */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">执行审批</h3>
          </div>
        </div>

        <div className={`ks-card ${approvalMatch ? 'search-match' : ''}`}>
          {/* 1. Global permission mode */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">全局默认工具执行权限</span>
              <span className="ks-row-desc">控制工具写入与命令执行的默认审批门槛。</span>
            </div>
            <div className="ks-segmented" role="radiogroup" aria-label="全局默认工具执行权限">
              {PERMISSION_OPTIONS.map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={currentPermMode === opt.id}
                  className={`ks-seg-btn ${currentPermMode === opt.id ? 'active' : ''}`}
                  onClick={() => {
                    if (currentPermMode === opt.id) return;
                    void onUpdateSettings(
                      {
                        ...settings,
                        permissionMode: opt.id,
                        autoInternalAlign: opt.id !== 'supervised',
                      },
                      `全局执行权限已设为「${opt.label}」`,
                    );
                  }}
                >
                  {renderPermissionShield(opt.id)}
                  <span>{opt.label}</span>
                </button>
              ))}
            </div>
          </div>

          {/* 2. Hard block destructive commands in FullAccess */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <span className="ks-row-label">高危销毁命令硬拦截</span>
                <span className="ks-count-pill ok">推荐</span>
              </div>
              <span className="ks-row-desc">
                完全访问模式下仍拦截 rm -rf、强推与提权等高危命令。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={policy.hardBlockDestructiveInFullAccess}
              aria-label="高危销毁命令硬拦截"
              disabled={loadingPolicy}
              className={`ks-switch ${policy.hardBlockDestructiveInFullAccess ? 'on' : ''}`}
              onClick={() => {
                const nextVal = !policyRef.current.hardBlockDestructiveInFullAccess;
                void persistPolicyImmediate(
                  (cur) => ({ ...cur, hardBlockDestructiveInFullAccess: nextVal }),
                  nextVal ? '已开启高危销毁命令硬拦截' : '已关闭高危销毁命令硬拦截',
                );
              }}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>

      {/* Card 2: Persistent Allow/Deny Permission Rules */}
      {permissionRulesNode}

      {/* Card 3: Per-Repo OS Filesystem Write Sandbox (1 first-screen toggle + progressive expand) */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">仓库级 OS 文件写沙箱</h3>
              <span
                className={`ks-count-pill ${capability?.supported ? 'ok' : 'warn'}`}
                title={capability?.detail || 'OS 级沙箱后端探测状态'}
              >
                {formatBackendPill(capability)}
              </span>
              <button
                type="button"
                className="icon-btn xs"
                disabled={probingCap}
                onClick={() => void probeCapability()}
                title="重新探测 OS 沙箱后端"
                aria-label="重新探测 OS 沙箱后端"
              >
                <RotateCw
                  size={11}
                  strokeWidth={1.7}
                  className={probingCap ? 'nqr-spin' : undefined}
                />
              </button>
            </div>
          </div>

          <div className="ssx-repo-select-wrap">
            <select
              className="ssx-select"
              aria-label="选择沙箱策略仓库"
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
              <ChevronDown size={13} strokeWidth={1.8} />
            </span>
          </div>
        </div>

        <div className={`ks-card ${sandboxSearchMatch ? 'search-match' : ''}`}>
          {/* Primary immediate-save sandbox toggle */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">启用 OS 级文件系统写沙箱</span>
              <span className="ks-row-desc">
                仅允许写入当前仓库与白名单目录，并屏蔽 ~/.ssh 等凭据。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={policy.enabled}
              aria-label="启用 OS 级文件系统写沙箱"
              disabled={loadingPolicy}
              className={`ks-switch ${policy.enabled ? 'on' : ''}`}
              onClick={() => {
                const nextEnabled = !policyRef.current.enabled;
                void persistPolicyImmediate(
                  (cur) => ({ ...cur, enabled: nextEnabled }),
                  nextEnabled ? '已开启 OS 文件写沙箱' : '已关闭 OS 文件写沙箱',
                );
              }}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          {/* Progressive disclosure: only shown when OS sandbox is enabled */}
          <CollapseRegion open={policy.enabled}>
            <div className="ks-row" style={{ borderTop: '1px solid var(--line-soft)' }}>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <Globe size={13} strokeWidth={1.7} />
                  <span className="ks-row-label">允许沙箱内进程访问外网</span>
                </div>
                <span className="ks-row-desc">关闭后完全阻断沙箱内子进程的出站网络连接。</span>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={policy.allowNetwork}
                aria-label="允许沙箱内进程访问外网"
                disabled={loadingPolicy}
                className={`ks-switch ${policy.allowNetwork ? 'on' : ''}`}
                onClick={() => {
                  const nextNet = !policyRef.current.allowNetwork;
                  void persistPolicyImmediate(
                    (cur) => ({ ...cur, allowNetwork: nextNet }),
                    nextNet ? '已允许沙箱内访问外网' : '已禁止沙箱内访问外网',
                  );
                }}
              >
                <span className="ks-switch-thumb" />
              </button>
            </div>

            <div className="ks-row column" style={{ borderTop: '1px solid var(--line-soft)' }}>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">额外可写目录白名单</span>
                  <span className="ks-count-pill">
                    {policy.extraWritableDirs.length > 0
                      ? `${policy.extraWritableDirs.length} 个目录`
                      : '仅当前仓库'}
                  </span>
                </div>
                <span className="ks-row-desc">允许构建工具写入的额外绝对路径，增删即时生效。</span>
              </div>

              <div className="ssx-dirs-box">
                <div className="ssx-dirs-input-row">
                  <input
                    type="text"
                    className="ks-input mono"
                    value={dirInput}
                    disabled={loadingPolicy}
                    onChange={(e) => setDirInput(e.target.value)}
                    placeholder="例如 ~/.cargo 或 ~/Library/Caches/pnpm"
                    aria-label="额外可写目录路径"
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
                    disabled={loadingPolicy || !dirInput.trim()}
                    onClick={handleAddExtraDir}
                  >
                    <FolderPlus size={13} strokeWidth={1.7} />
                    <span>添加目录</span>
                  </button>
                </div>

                {policy.extraWritableDirs.length > 0 && (
                  <div className="ssx-dirs-list">
                    {policy.extraWritableDirs.map((dir) => (
                      <span key={dir} className="ssx-dir-chip" title={dir}>
                        <span className="ssx-dir-chip-path">{dir}</span>
                        <button
                          type="button"
                          className="ssx-dir-remove"
                          disabled={loadingPolicy}
                          aria-label={`移除目录 ${dir}`}
                          onClick={() => handleRemoveExtraDir(dir)}
                        >
                          <X size={11} strokeWidth={1.8} />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
              </div>
            </div>
          </CollapseRegion>
        </div>
      </section>

      {/* Bottom Disclosure: Advanced (System Permissions & Tool Audit Log) */}
      <SettingsDisclosure
        id="ks-anchor-security-advanced"
        title="高级：系统权限与工具审计日志"
        subtitle="macOS 授权检测、本机代理状态与脱敏命令审计记录"
        badge={
          auditEntries.length > 0 ? (
            <span className="ks-count-pill">{auditEntries.length} 条审计</span>
          ) : undefined
        }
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
              <Trash size={12} strokeWidth={1.7} />
              <span>清空</span>
            </button>
          </>
        }
        forceOpen={forceOpenAdvanced || advancedMatch}
        highlighted={advancedMatch}
      >
        <div className="ks-stack">
          {systemPermissionsNode}

          <div className="ks-card">
            <div className="ks-row" style={{ paddingTop: 10, paddingBottom: 10 }}>
              <span className="ks-row-label">工具调用与权限审计日志</span>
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

            {confirmClearAudit && (
              <div className="ssx-confirm-bar" role="alert">
                <span className="ssx-confirm-copy">
                  <TriangleAlert size={14} strokeWidth={1.8} />
                  <span>确认永久清空历史工具调用审计日志？</span>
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

            <div className="ssx-audit-toolbar">
              <div className="ssx-audit-search">
                <span className="ssx-audit-search-icon" aria-hidden="true">
                  <Search size={13} strokeWidth={1.7} />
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
                    <X size={11} strokeWidth={1.8} />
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
                              title={entry.sandboxed ? 'OS 沙箱已隔离' : '未启用 OS 沙箱'}
                              aria-label={entry.sandboxed ? '沙箱已隔离' : '未沙箱隔离'}
                            >
                              {entry.sandboxed ? (
                                <ShieldCheck size={13} strokeWidth={1.8} />
                              ) : (
                                <ShieldOff size={13} strokeWidth={1.6} />
                              )}
                            </span>
                          </td>
                          <td>
                            <div className="ssx-audit-summary" title={entry.redactedSummary}>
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
                <Info size={16} strokeWidth={1.6} />
                <span className="ssx-empty-title">
                  {auditEntries.length === 0 ? '暂无工具调用审计记录' : '没有符合条件的记录'}
                </span>
              </div>
            )}
          </div>
        </div>
      </SettingsDisclosure>
    </div>
  );
}

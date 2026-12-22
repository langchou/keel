import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Check,
  Folder,
  Globe,
  Info,
  Plus,
  ShieldBan,
  ShieldCheck,
  Trash,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../../lib/ime';
import { CollapseRegion } from '../motion/CollapseRegion';
import { matchesSearchQuery } from './extSettings';
import '../../styles/terminal-rules-orca.css';

export type PermissionRuleScope = 'global' | 'repo';
export type PermissionRuleAction = 'allow' | 'deny';
export type PermissionRuleMatchKind = 'command_prefix' | 'tool_name' | 'path_glob' | 'domain';

export interface PermissionRuleRecord {
  id: string;
  scope: PermissionRuleScope;
  repoId?: string | null;
  action: PermissionRuleAction;
  matchKind: PermissionRuleMatchKind;
  pattern: string;
  note?: string;
  createdAt?: string;
}

export type PermissionRuleInput = Omit<PermissionRuleRecord, 'id' | 'createdAt'> & {
  id?: string;
};

export interface PermissionRulesSectionProps {
  repoId?: string | null;
  repoName?: string | null;
  availableRepos?: ReadonlyArray<{ id: string; name: string }>;
  searchQuery?: string;
  /* Persistent Permission Rules backend callbacks (graceful local fallback when omitted) */
  onListRules?: (repoId?: string | null) => Promise<PermissionRuleRecord[]>;
  onUpsertRule?: (rule: PermissionRuleInput) => Promise<PermissionRuleRecord>;
  onDeleteRule?: (id: string) => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const LOCAL_RULES_STORAGE_KEY = 'keel:permission-rules:v1';

interface PresetRuleChip {
  pattern: string;
  matchKind: PermissionRuleMatchKind;
  action: PermissionRuleAction;
  note: string;
}

const PRESET_SAFE_DEV_RULES: ReadonlyArray<PresetRuleChip> = [
  {
    pattern: 'cargo test',
    matchKind: 'command_prefix',
    action: 'allow',
    note: '允许运行 Rust 单元测试',
  },
  {
    pattern: 'pnpm typecheck',
    matchKind: 'command_prefix',
    action: 'allow',
    note: '允许执行 TypeScript 类型检查',
  },
  {
    pattern: 'git status',
    matchKind: 'command_prefix',
    action: 'allow',
    note: '允许查看只读 Git 工作区状态',
  },
  {
    pattern: 'pnpm build',
    matchKind: 'command_prefix',
    action: 'allow',
    note: '允许运行前端构建验证',
  },
  {
    pattern: 'cargo check',
    matchKind: 'command_prefix',
    action: 'allow',
    note: '允许运行 Rust 快速编译检查',
  },
];

const MATCH_KIND_META: Record<
  PermissionRuleMatchKind,
  { label: string; short: string; placeholder: string }
> = {
  command_prefix: {
    label: '命令前缀 (command_prefix)',
    short: 'command_prefix',
    placeholder: '例如：cargo test / pnpm build / git status',
  },
  tool_name: {
    label: '工具名称 (tool_name)',
    short: 'tool_name',
    placeholder: '例如：read_file / search_web / bash',
  },
  path_glob: {
    label: '路径通配 (path_glob)',
    short: 'path_glob',
    placeholder: '例如：src/**/*.ts 或 **/.env*',
  },
  domain: {
    label: '网络域名 (domain)',
    short: 'domain',
    placeholder: '例如：api.github.com 或 docs.rs',
  },
};

function loadLocalRules(): PermissionRuleRecord[] {
  if (typeof window === 'undefined') return [];
  try {
    const raw = window.localStorage.getItem(LOCAL_RULES_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as PermissionRuleRecord[]) : [];
  } catch {
    return [];
  }
}

function saveLocalRules(rules: PermissionRuleRecord[]): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(LOCAL_RULES_STORAGE_KEY, JSON.stringify(rules));
  } catch {
    // ignore storage quota errors
  }
}

export function PermissionRulesSection({
  repoId,
  repoName,
  availableRepos = [],
  searchQuery = '',
  onListRules,
  onUpsertRule,
  onDeleteRule,
  onNotify,
}: PermissionRulesSectionProps) {
  const formIme = useImeGuard();

  // Persistent permission rules state
  const [rules, setRules] = useState<PermissionRuleRecord[]>(() =>
    onListRules ? [] : loadLocalRules(),
  );
  const [scopeFilter, setScopeFilter] = useState<'all' | PermissionRuleScope>('all');
  const [addingRule, setAddingRule] = useState(false);
  const [savingRule, setSavingRule] = useState(false);

  // Add-rule form state
  const [actionDraft, setActionDraft] = useState<PermissionRuleAction>('allow');
  const [scopeDraft, setScopeDraft] = useState<PermissionRuleScope>('global');
  const [repoDraft, setRepoDraft] = useState<string>(repoId ?? availableRepos[0]?.id ?? '');
  const [matchKindDraft, setMatchKindDraft] = useState<PermissionRuleMatchKind>('command_prefix');
  const [patternDraft, setPatternDraft] = useState('');
  const [noteDraft, setNoteDraft] = useState('');

  // Sync default repo draft when active repo prop changes
  useEffect(() => {
    if (repoId) setRepoDraft(repoId);
  }, [repoId]);

  // Initial load of rules
  useEffect(() => {
    let cancelled = false;
    if (!onListRules) {
      setRules(loadLocalRules());
      return;
    }
    void onListRules(repoId)
      .then((list) => {
        if (!cancelled && Array.isArray(list)) setRules(list);
      })
      .catch((err) => {
        if (!cancelled) {
          const msg = err instanceof Error ? err.message : String(err);
          onNotify?.(`加载权限规则失败：${msg}`, 'amber');
        }
      });
    return () => {
      cancelled = true;
    };
  }, [onListRules, onNotify, repoId]);

  const repoNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const r of availableRepos) map.set(r.id, r.name);
    if (repoId && repoName) map.set(repoId, repoName);
    return map;
  }, [availableRepos, repoId, repoName]);

  const upsertRule = useCallback(
    async (input: PermissionRuleInput) => {
      const cleanPattern = input.pattern.trim();
      if (!cleanPattern) return;

      const normalized: PermissionRuleInput = {
        ...input,
        pattern: cleanPattern,
        repoId: input.scope === 'repo' ? input.repoId?.trim() || repoId || null : null,
        note: input.note?.trim() || undefined,
      };

      setSavingRule(true);
      try {
        let saved: PermissionRuleRecord;
        if (onUpsertRule) {
          saved = await onUpsertRule(normalized);
        } else {
          saved = {
            ...normalized,
            id:
              normalized.id ??
              `perm-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
            createdAt: new Date().toISOString(),
          };
        }

        setRules((prev) => {
          const exists = prev.some((r) => r.id === saved.id);
          const next = exists ? prev.map((r) => (r.id === saved.id ? saved : r)) : [saved, ...prev];
          if (!onUpsertRule) saveLocalRules(next);
          return next;
        });

        onNotify?.(
          `已添加${saved.action === 'allow' ? '允许' : '拒绝'}规则「${saved.pattern}」`,
          'emerald',
        );
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`保存权限规则失败：${msg}`, 'amber');
      } finally {
        setSavingRule(false);
      }
    },
    [onNotify, onUpsertRule, repoId],
  );

  const handleSubmitRule = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!patternDraft.trim()) return;
    await upsertRule({
      scope: scopeDraft,
      repoId: scopeDraft === 'repo' ? repoDraft || repoId || null : null,
      action: actionDraft,
      matchKind: matchKindDraft,
      pattern: patternDraft,
      note: noteDraft,
    });
    setPatternDraft('');
    setNoteDraft('');
    setAddingRule(false);
  };

  const handleDeleteRule = useCallback(
    async (rule: PermissionRuleRecord) => {
      try {
        if (onDeleteRule) {
          await onDeleteRule(rule.id);
        }
        setRules((prev) => {
          const next = prev.filter((r) => r.id !== rule.id);
          if (!onDeleteRule) saveLocalRules(next);
          return next;
        });
        onNotify?.(`已删除规则「${rule.pattern}」`, 'emerald');
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`删除规则失败：${msg}`, 'amber');
      }
    },
    [onDeleteRule, onNotify],
  );

  const hasPresetRule = useCallback(
    (preset: PresetRuleChip) =>
      rules.some(
        (r) =>
          r.action === preset.action &&
          r.matchKind === preset.matchKind &&
          r.pattern.trim().toLowerCase() === preset.pattern.toLowerCase(),
      ),
    [rules],
  );

  // Derived metrics & filtered rows
  const allowCount = useMemo(() => rules.filter((r) => r.action === 'allow').length, [rules]);
  const denyCount = useMemo(() => rules.filter((r) => r.action === 'deny').length, [rules]);

  const visibleRules = useMemo(() => {
    return rules.filter((r) => {
      if (scopeFilter === 'global' && r.scope !== 'global') return false;
      if (scopeFilter === 'repo' && r.scope !== 'repo') return false;
      return true;
    });
  }, [rules, scopeFilter]);

  const rulesSearchMatch = matchesSearchQuery(
    searchQuery,
    'permission allow deny rule 权限 规则 白名单 黑名单 command_prefix tool_name path_glob domain cargo test pnpm build git status',
  );

  const currentKindMeta = MATCH_KIND_META[matchKindDraft];

  return (
    <div className="ks-stack prm-stack">
      {/* 1. Persistent Global & Per-Repo Allow/Deny Permission Rules */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">持久化权限规则 (Allow / Deny)</h3>
              <span className="ks-count-pill ok">{allowCount} 条允许</span>
              <span className="ks-count-pill prm-count-danger">{denyCount} 条拒绝</span>
            </div>
            <p className="ks-section-sub">
              按命令前缀、工具名、路径通配或域名持久化自动放行与拦截策略，跨会话永久生效
            </p>
          </div>

          <div className="ks-row-control">
            <div className="ks-segmented" role="tablist" aria-label="规则作用域筛选">
              {(
                [
                  { id: 'all', label: '全部' },
                  { id: 'global', label: '全局' },
                  { id: 'repo', label: '仓库级' },
                ] as const
              ).map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  role="tab"
                  aria-selected={scopeFilter === tab.id}
                  className={`ks-seg-btn ${scopeFilter === tab.id ? 'active' : ''}`}
                  onClick={() => setScopeFilter(tab.id)}
                >
                  {tab.label}
                </button>
              ))}
            </div>

            <button
              type="button"
              className="btn primary sm"
              onClick={() => setAddingRule((v) => !v)}
            >
              <Plus size={13} strokeWidth={1.8} trigger="none" />
              <span>{addingRule ? '收起表单' : '添加规则'}</span>
            </button>
          </div>
        </div>

        <div className={`ks-card ${rulesSearchMatch ? 'search-match' : ''}`}>
          {/* Preset Safe Dev Rule Chips */}
          <div className="prm-preset-strip">
            <div className="prm-preset-copy">
              <span className="ks-row-label">常用安全开发预设</span>
              <span className="ks-row-desc">一键放行高频只读与测试构建命令，减少重复审批打断</span>
            </div>
            <div className="prm-preset-chips">
              {PRESET_SAFE_DEV_RULES.map((preset) => {
                const added = hasPresetRule(preset);
                return (
                  <button
                    key={preset.pattern}
                    type="button"
                    disabled={added || savingRule}
                    className={`prm-preset-chip ${added ? 'added' : ''}`}
                    onClick={() =>
                      void upsertRule({
                        scope: 'global',
                        repoId: null,
                        action: preset.action,
                        matchKind: preset.matchKind,
                        pattern: preset.pattern,
                        note: preset.note,
                      })
                    }
                    title={added ? '已添加此预设规则' : `一键允许 ${preset.pattern}`}
                  >
                    {added ? (
                      <Check size={11} strokeWidth={2} trigger="none" />
                    ) : (
                      <Plus size={11} strokeWidth={1.8} trigger="none" />
                    )}
                    <span>{preset.pattern}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {/* Collapsible + 添加规则 Form */}
          <CollapseRegion open={addingRule}>
            <form className="prm-form-box" onSubmit={handleSubmitRule}>
              <div className="prm-form-grid">
                <div className="ks-field-block">
                  <span className="ks-field-label">执行策略</span>
                  <div className="ks-segmented" role="radiogroup" aria-label="权限执行策略">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={actionDraft === 'allow'}
                      className={`ks-seg-btn ${actionDraft === 'allow' ? 'active' : ''}`}
                      onClick={() => setActionDraft('allow')}
                    >
                      <ShieldCheck size={12} strokeWidth={1.7} trigger="none" />
                      <span>允许 Allow</span>
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={actionDraft === 'deny'}
                      className={`ks-seg-btn ${actionDraft === 'deny' ? 'active' : ''}`}
                      onClick={() => setActionDraft('deny')}
                    >
                      <ShieldBan size={12} strokeWidth={1.7} trigger="none" />
                      <span>拒绝 Deny</span>
                    </button>
                  </div>
                </div>

                <div className="ks-field-block">
                  <span className="ks-field-label">作用域</span>
                  <div className="ks-segmented" role="radiogroup" aria-label="规则作用域">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={scopeDraft === 'global'}
                      className={`ks-seg-btn ${scopeDraft === 'global' ? 'active' : ''}`}
                      onClick={() => setScopeDraft('global')}
                    >
                      <Globe size={12} strokeWidth={1.7} trigger="none" />
                      <span>全局 Global</span>
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={scopeDraft === 'repo'}
                      className={`ks-seg-btn ${scopeDraft === 'repo' ? 'active' : ''}`}
                      onClick={() => setScopeDraft('repo')}
                    >
                      <Folder size={12} strokeWidth={1.7} trigger="none" />
                      <span>按仓库 Repo</span>
                    </button>
                  </div>
                </div>
              </div>

              <div className="prm-form-grid">
                <label className="ks-field-block">
                  <span className="ks-field-label">匹配维度</span>
                  <select
                    className="rsh-select"
                    value={matchKindDraft}
                    onChange={(e) => setMatchKindDraft(e.target.value as PermissionRuleMatchKind)}
                  >
                    {(Object.keys(MATCH_KIND_META) as PermissionRuleMatchKind[]).map((kind) => (
                      <option key={kind} value={kind}>
                        {MATCH_KIND_META[kind].label}
                      </option>
                    ))}
                  </select>
                </label>

                {scopeDraft === 'repo' ? (
                  <label className="ks-field-block">
                    <span className="ks-field-label">目标仓库</span>
                    {availableRepos.length > 0 ? (
                      <select
                        className="rsh-select"
                        value={repoDraft}
                        onChange={(e) => setRepoDraft(e.target.value)}
                      >
                        {availableRepos.map((r) => (
                          <option key={r.id} value={r.id}>
                            {r.name}
                          </option>
                        ))}
                      </select>
                    ) : (
                      <input
                        className="ks-input mono"
                        value={repoDraft}
                        onChange={(e) => setRepoDraft(e.target.value)}
                        placeholder={repoName || repoId || '输入仓库 ID'}
                        {...formIme.compositionProps}
                      />
                    )}
                  </label>
                ) : (
                  <label className="ks-field-block">
                    <span className="ks-field-label">备注（可选）</span>
                    <input
                      className="ks-input"
                      value={noteDraft}
                      onChange={(e) => setNoteDraft(e.target.value)}
                      placeholder="例如：放行本机单元测试或阻断危险命令"
                      {...formIme.compositionProps}
                    />
                  </label>
                )}
              </div>

              <div className="prm-form-grid">
                <label className="ks-field-block">
                  <span className="ks-field-label">匹配模式 (Pattern)</span>
                  <input
                    required
                    className="ks-input mono"
                    value={patternDraft}
                    onChange={(e) => setPatternDraft(e.target.value)}
                    placeholder={currentKindMeta.placeholder}
                    {...formIme.compositionProps}
                  />
                </label>

                {scopeDraft === 'repo' && (
                  <label className="ks-field-block">
                    <span className="ks-field-label">备注（可选）</span>
                    <input
                      className="ks-input"
                      value={noteDraft}
                      onChange={(e) => setNoteDraft(e.target.value)}
                      placeholder="说明此仓库规则用途"
                      {...formIme.compositionProps}
                    />
                  </label>
                )}
              </div>

              <div className="ks-engine-panel-foot">
                <span className="ks-field-help">
                  规则立即写入持久化存储，并在下一次工具权限审批时自动评估。
                </span>
                <div className="ks-engine-panel-foot-right">
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => setAddingRule(false)}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    className="btn primary sm"
                    disabled={!patternDraft.trim() || savingRule}
                  >
                    <Check size={13} strokeWidth={1.8} trigger="none" />
                    <span>{savingRule ? '保存中…' : '保存规则'}</span>
                  </button>
                </div>
              </div>
            </form>
          </CollapseRegion>

          {/* Persistent Rules Table */}
          {visibleRules.length === 0 ? (
            <div className="prm-rule-empty">
              {rules.length === 0
                ? '尚未配置自定义权限规则。可点击上方安全预设一键添加，或点击「+ 添加规则」自定义。'
                : '当前筛选作用域下暂无权限规则。'}
            </div>
          ) : (
            <div className="prm-table-wrap">
              <table className="prm-table">
                <thead>
                  <tr>
                    <th>策略</th>
                    <th>匹配类型</th>
                    <th>规则模式</th>
                    <th>作用域</th>
                    <th style={{ width: 56, textAlign: 'right' }}>操作</th>
                  </tr>
                </thead>
                <tbody>
                  {visibleRules.map((rule) => {
                    const resolvedRepoLabel =
                      rule.scope === 'repo'
                        ? (rule.repoId && repoNameById.get(rule.repoId)) || rule.repoId || '当前仓库'
                        : '全局';
                    return (
                      <tr key={rule.id}>
                        <td>
                          <span className={`prm-action-pill ${rule.action}`}>
                            {rule.action === 'allow' ? (
                              <ShieldCheck size={11} strokeWidth={1.9} trigger="none" />
                            ) : (
                              <ShieldBan size={11} strokeWidth={1.9} trigger="none" />
                            )}
                            <span>{rule.action === 'allow' ? '允许' : '拒绝'}</span>
                          </span>
                        </td>
                        <td>
                          <span className="prm-kind-tag">{MATCH_KIND_META[rule.matchKind]?.short ?? rule.matchKind}</span>
                        </td>
                        <td>
                          <div className="prm-pattern-cell">
                            <code className="prm-pattern-code">{rule.pattern}</code>
                            {rule.note && <span className="prm-pattern-note">{rule.note}</span>}
                          </div>
                        </td>
                        <td>
                          <span className={`prm-scope-pill ${rule.scope}`}>
                            {rule.scope === 'repo' ? (
                              <Folder size={10} strokeWidth={1.7} trigger="none" />
                            ) : (
                              <Globe size={10} strokeWidth={1.7} trigger="none" />
                            )}
                            <span>{resolvedRepoLabel}</span>
                          </span>
                        </td>
                        <td style={{ textAlign: 'right' }}>
                          <button
                            type="button"
                            className="icon-btn sm danger"
                            onClick={() => void handleDeleteRule(rule)}
                            aria-label={`删除规则 ${rule.pattern}`}
                            title="一键删除规则"
                          >
                            <Trash size={13} strokeWidth={1.6} trigger="none" />
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}

          <div className="prm-precedence-foot">
            <Info size={13} strokeWidth={1.7} trigger="none" />
            <span>评估优先级：拒绝 (Deny) 规则始终优先于允许 (Allow) 规则，仓库级规则覆盖同维度全局规则。</span>
          </div>
        </div>
      </section>
    </div>
  );
}

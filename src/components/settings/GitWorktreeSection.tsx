import React, { useState } from 'react';
import {
  Check,
  ChevronDown,
  GitBranch,
  ShieldCheck,
} from 'kubai-icons-react/line';
import {
  matchesSearchQuery,
  useExtSettings,
  type WorktreeRootStrategy,
} from './extSettings';

export interface GitWorktreeSectionProps {
  searchQuery?: string;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const BRANCH_PRESETS = ['main', 'master', 'develop'] as const;

export function GitWorktreeSection({ searchQuery = '', onNotify }: GitWorktreeSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [branchDraft, setBranchDraft] = useState(() => ext.defaultBaseBranch);
  const [refDraft, setRefDraft] = useState(() => ext.shadowWipRefNamespace);

  const handleSaveBranch = (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = branchDraft.trim() || 'main';
    setBranchDraft(cleaned);
    updateExt({ defaultBaseBranch: cleaned });
    onNotify?.(`默认基准分支已设为 ${cleaned}`, 'emerald');
  };

  const handleSaveRefNamespace = (e: React.FormEvent) => {
    e.preventDefault();
    let cleaned = refDraft.trim() || 'refs/keel/wip/*';
    if (!cleaned.startsWith('refs/')) {
      cleaned = `refs/${cleaned.replace(/^\/+/, '')}`;
    }
    setRefDraft(cleaned);
    updateExt({ shadowWipRefNamespace: cleaned });
    onNotify?.(`Shadow WIP 命名空间已设为 ${cleaned}`, 'emerald');
  };

  const branchMatch = matchesSearchQuery(
    searchQuery,
    'git branch 分支 main worktree 根路径 工作树 strategy',
  );
  const protectMatch = matchesSearchQuery(
    searchQuery,
    'dirty worktree reset --hard 保护 shadow wip refs/keel/wip 隐藏引用',
  );
  const pruneMatch = matchesSearchQuery(searchQuery, 'prune 清理 过期 worktree stale');

  return (
    <div className="ks-stack">
      {/* 1. Base Branch & Worktree Root Strategy */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">默认分支与工作树目录</h3>
            <p className="ks-section-sub">设置新建隔离任务分支的默认起点和存放目录</p>
          </div>
        </div>

        <div className={`ks-card ${branchMatch ? 'search-match' : ''}`}>
          <form className="ks-row column" onSubmit={handleSaveBranch}>
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <GitBranch size={14} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                <span className="ks-row-label">默认基准分支</span>
              </div>
              <span className="ks-row-desc">
                当仓库未单独配置默认分支时，新建 Worktree 与 PR 对比所参照的基线分支。
              </span>
            </div>
            <div className="ks-inline-form">
              <input
                type="text"
                className="ks-input mono"
                value={branchDraft}
                onChange={(e) => setBranchDraft(e.target.value)}
                placeholder="main"
                aria-label="默认基准分支"
              />
              <button type="submit" className="btn primary sm">
                <Check size={13} strokeWidth={1.7} trigger="none" />
                <span>保存</span>
              </button>
            </div>
            <div className="ks-chip-list">
              {BRANCH_PRESETS.map((b) => (
                <button
                  key={b}
                  type="button"
                  className={`ks-search-chip mono ${ext.defaultBaseBranch === b ? 'active' : ''}`}
                  onClick={() => {
                    setBranchDraft(b);
                    updateExt({ defaultBaseBranch: b });
                    onNotify?.(`默认基准分支已设为 ${b}`, 'emerald');
                  }}
                >
                  {b}
                </button>
              ))}
            </div>
          </form>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">Worktree 根目录策略</span>
              <span className="ks-row-desc">
                选择并行子线程创建隔离工作树时的物理存放目录，避免污染主工作区。
              </span>
            </div>
            <div className="ks-select-wrap">
              <select
                className="ks-native-select"
                aria-label="Worktree 根目录策略"
                value={ext.worktreeRootStrategy}
                onChange={(e) => {
                  const val = e.target.value as WorktreeRootStrategy;
                  updateExt({ worktreeRootStrategy: val });
                  onNotify?.('已更新 Worktree 根目录策略', 'emerald');
                }}
              >
                <option value="repo_hidden">仓库内隐藏目录 (.keel-worktrees)</option>
                <option value="keel_data_dir">Keel 数据目录 (~/.keel/worktrees)</option>
                <option value="sibling">同级兄弟目录 (../&lt;repo&gt;-wt)</option>
              </select>
              <span className="ks-native-select-chev" aria-hidden="true">
                <ChevronDown size={13} strokeWidth={1.6} trigger="none" />
              </span>
            </div>
          </div>
        </div>
      </section>

      {/* 2. Dirty Worktree Protection & Shadow WIP Namespace */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">未提交代码保护</h3>
            <p className="ks-section-sub">防止误覆盖当前未提交的本地修改，自动保留安全快照</p>
          </div>
        </div>

        <div className={`ks-card ${protectMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <ShieldCheck size={14} strokeWidth={1.7} className="ks-shield-auto" trigger="none" />
                <span className="ks-row-label">脏工作树零破坏保护（禁止 git reset --hard）</span>
              </div>
              <span className="ks-row-desc">
                当主工作区存在未提交改动时，严禁自动执行 <code className="mono">git reset --hard</code> 或强制切分支；所有隔离执行均自动创建新 Worktree。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.dirtyWorktreeProtection}
              aria-label="脏工作树零破坏保护"
              className={`ks-switch ${ext.dirtyWorktreeProtection ? 'on' : ''}`}
              onClick={() => updateExt({ dirtyWorktreeProtection: !ext.dirtyWorktreeProtection })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <form className="ks-row column" onSubmit={handleSaveRefNamespace}>
            <div className="ks-row-copy">
              <span className="ks-row-label">Shadow WIP 隐藏引用命名空间</span>
              <span className="ks-row-desc">
                跨设备接力未提交进度时使用的隐藏 Git Ref 前缀，不会出现在 <code className="mono">git branch</code> 列表或 PR 中。
              </span>
            </div>
            <div className="ks-inline-form">
              <input
                type="text"
                className="ks-input mono"
                value={refDraft}
                onChange={(e) => setRefDraft(e.target.value)}
                placeholder="refs/keel/wip/*"
                aria-label="Shadow WIP 隐藏引用命名空间"
              />
              <button type="submit" className="btn secondary sm">
                <Check size={13} strokeWidth={1.7} trigger="none" />
                <span>保存前缀</span>
              </button>
            </div>
          </form>
        </div>
      </section>

      {/* 3. Automatic Stale Worktree Pruning */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">自动清理已完成的工作树</h3>
            <p className="ks-section-sub">定期清理已合并或闲置的临时工作树</p>
          </div>
        </div>

        <div className={`ks-card ${pruneMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">自动执行过期 Worktree 回收 (git worktree prune)</span>
              <span className="ks-row-desc">
                仅清理已合并且无未提交改动的闲置子线程 Worktree，绝不删除包含脏文件的目录。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.autoPruneStaleWorktrees}
              aria-label="自动清理过期 Worktree"
              className={`ks-switch ${ext.autoPruneStaleWorktrees ? 'on' : ''}`}
              onClick={() => updateExt({ autoPruneStaleWorktrees: !ext.autoPruneStaleWorktrees })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          {ext.autoPruneStaleWorktrees && (
            <div className="ks-row">
              <div className="ks-row-copy">
                <span className="ks-row-label">闲置判定阈值</span>
                <span className="ks-row-desc">超过该天数未活跃且工作区干净的隔离工作树将被自动清理。</span>
              </div>
              <div className="ks-select-wrap">
                <select
                  className="ks-native-select"
                  aria-label="闲置 Worktree 清理阈值"
                  value={ext.staleWorktreeDays}
                  onChange={(e) => updateExt({ staleWorktreeDays: Number(e.target.value) })}
                >
                  <option value={3}>3 天</option>
                  <option value={7}>7 天</option>
                  <option value={14}>14 天（推荐）</option>
                  <option value={30}>30 天</option>
                </select>
                <span className="ks-native-select-chev" aria-hidden="true">
                  <ChevronDown size={13} strokeWidth={1.6} trigger="none" />
                </span>
              </div>
            </div>
          )}
        </div>
      </section>
    </div>
  );
}

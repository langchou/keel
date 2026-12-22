import React, { useEffect, useId, useMemo, useRef, useState } from 'react';
import {
  ArrowUpFromLine,
  BroomSparkles,
  Check,
  CircleAlert,
  CircleCheck,
  FolderGit,
  GitBranch,
  GitBranchPlus,
  GitCommit,
  GitMerge,
  LoaderCircle,
  Plus,
  RotateCw,
  Search,
  Sparkles,
  Trash,
  X,
} from 'kubai-icons-react/line';
import { AnimatePresence, m } from 'motion/react';
import { useImeGuard } from '../lib/ime';
import { FAST_EXIT, SPRING_POPOVER } from '../lib/motion';
import type { WorktreeInfo } from '../types/ipc';
import { AnchoredPopover, type PopoverOrigin } from './motion/Overlays';
import { SlidingIndicator } from './motion/SlidingIndicator';
import '../styles/git-diff-orca.css';

export type GitPopoverTab = 'commit' | 'branch' | 'worktrees';
export type GitPopoverPlacement = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right';

export interface GitBranchItem {
  name: string;
  isCurrent?: boolean;
  isRemote?: boolean;
  upstream?: string | null;
  ahead?: number;
  behind?: number;
  lastCommitSubject?: string | null;
  lastCommitTime?: string | null;
}

export interface RichWorktreeItem extends WorktreeInfo {
  dirtyCount?: number;
  isDirty?: boolean;
  ahead?: number;
  behind?: number;
  prunable?: boolean;
  statusSummary?: string | null;
}

export interface GitChangedFileItem {
  path: string;
  add?: number;
  del?: number;
  staged?: boolean;
  untracked?: boolean;
}

export interface GitCommitSummary {
  stagedCount: number;
  unstagedCount: number;
  untrackedCount?: number;
  totalAdd?: number;
  totalDel?: number;
  changedFiles?: GitChangedFileItem[];
}

export interface GitCommitActionResult {
  ok?: boolean;
  commitOid?: string;
  pushed?: boolean;
  message?: string;
}

export interface GitCommitPopoverProps {
  open: boolean;
  onClose: () => void;
  initialTab?: GitPopoverTab;
  /** Render as an anchored popover above/below a trigger pill, or as a floating side drawer */
  mode?: 'popover' | 'drawer';
  placement?: GitPopoverPlacement;
  repoName?: string;
  repoPath?: string;
  currentBranch: string;
  defaultBaseBranch?: string;
  ahead?: number;
  behind?: number;
  summary?: GitCommitSummary;
  branches?: GitBranchItem[];
  worktrees?: RichWorktreeItem[];
  loading?: boolean;
  onRefresh?: () => Promise<void>;
  onGenerateCommitMessage?: () => Promise<string>;
  onCommit?: (opts: {
    message: string;
    stageAll: boolean;
    push: boolean;
  }) => Promise<GitCommitActionResult | void>;
  onCheckoutBranch?: (branch: string) => Promise<void>;
  onCreateBranch?: (branch: string, baseBranch?: string) => Promise<void>;
  onCreateWorktree?: (branch: string, baseBranch?: string) => Promise<void>;
  onMergeWorktree?: (
    branch: string,
    targetBranch?: string,
  ) => Promise<{ ok?: boolean; message?: string } | void>;
  onRemoveWorktree?: (worktreePath: string, force?: boolean) => Promise<void>;
  onPruneWorktrees?: () => Promise<{ prunedCount?: number; message?: string } | void>;
  onSelectWorktree?: (wt: RichWorktreeItem) => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const POPOVER_ORIGIN_BY_PLACEMENT: Record<GitPopoverPlacement, PopoverOrigin> = {
  'top-left': 'bottom left',
  'top-right': 'bottom right',
  'bottom-left': 'top left',
  'bottom-right': 'top right',
};

function sanitizeBranchDraft(raw: string): string {
  return raw
    .trim()
    .replace(/\s+/g, '-')
    .replace(/[~^:?*[\]\\]+/g, '-')
    .replace(/\.{2,}/g, '.')
    .replace(/\/{2,}/g, '/')
    .replace(/^[-./]+|[-./]+$/g, '');
}

function shortenPath(rawPath: string): string {
  const norm = rawPath.replace(/\\/g, '/');
  const parts = norm.split('/').filter(Boolean);
  if (parts.length <= 3) return norm;
  return `…/${parts.slice(-3).join('/')}`;
}

function synthesizeLocalCommitMessage(
  branch: string,
  summary?: GitCommitSummary,
): string {
  const files = summary?.changedFiles ?? [];
  const totalCount =
    files.length ||
    (summary?.stagedCount ?? 0) +
      (summary?.unstagedCount ?? 0) +
      (summary?.untrackedCount ?? 0);

  if (files.length === 0) {
    const cleanBranch = branch.replace(/^(feat|fix|chore|refactor|docs)\//i, '');
    return totalCount > 0
      ? `chore: update ${totalCount} file${totalCount > 1 ? 's' : ''} on ${cleanBranch || 'workspace'}`
      : `chore: checkpoint ${cleanBranch || 'workspace'} changes`;
  }

  const allDocs = files.every((f) => /\.(md|txt|mdx)$/i.test(f.path));
  const allStyles = files.every((f) => /\.(css|scss|less)$/i.test(f.path));
  const hasNew = files.some((f) => f.untracked);
  const branchPrefixMatch = /^(feat|fix|refactor|docs|style|test|chore)\//i.exec(branch);
  const kind = branchPrefixMatch
    ? branchPrefixMatch[1].toLowerCase()
    : allDocs
      ? 'docs'
      : allStyles
        ? 'style'
        : hasNew
          ? 'feat'
          : 'chore';

  const basenames = files
    .slice(0, 3)
    .map((f) => f.path.split('/').pop() || f.path);
  const scopeRaw = files[0].path.includes('/') ? files[0].path.split('/')[0] : '';
  const scope =
    scopeRaw && scopeRaw !== 'src'
      ? scopeRaw
      : files[0].path.split('/')[1] && files[0].path.split('/').length > 2
        ? files[0].path.split('/')[1]
        : '';

  const subjectTarget =
    files.length === 1
      ? basenames[0]
      : files.length <= 3
        ? basenames.join(', ')
        : `${basenames[0]} and ${files.length - 1} more files`;

  const prefix = scope ? `${kind}(${scope})` : kind;
  const verb = hasNew ? 'add' : 'update';
  return `${prefix}: ${verb} ${subjectTarget}`;
}

export function GitCommitPopover({
  open,
  onClose,
  initialTab = 'commit',
  mode = 'popover',
  placement = 'top-left',
  repoName,
  repoPath,
  currentBranch,
  defaultBaseBranch = 'main',
  ahead = 0,
  behind = 0,
  summary,
  branches = [],
  worktrees = [],
  loading = false,
  onRefresh,
  onGenerateCommitMessage,
  onCommit,
  onCheckoutBranch,
  onCreateBranch,
  onCreateWorktree,
  onMergeWorktree,
  onRemoveWorktree,
  onPruneWorktrees,
  onSelectWorktree,
  onNotify,
}: GitCommitPopoverProps) {
  const tabsLayoutId = useId();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);
  const onRefreshRef = useRef(onRefresh);
  onCloseRef.current = onClose;
  onRefreshRef.current = onRefresh;

  const [activeTab, setActiveTab] = useState<GitPopoverTab>(initialTab);
  const [commitMessage, setCommitMessage] = useState('');
  const [stageAll, setStageAll] = useState(true);
  const [generatingMsg, setGeneratingMsg] = useState(false);
  const [committingMode, setCommittingMode] = useState<'commit' | 'push' | null>(null);

  const [branchSearch, setBranchSearch] = useState('');
  const [newBranchOpen, setNewBranchOpen] = useState(false);
  const [newBranchName, setNewBranchName] = useState('');
  const [newBranchBase, setNewBranchBase] = useState(currentBranch || defaultBaseBranch);
  const [busyBranch, setBusyBranch] = useState<string | null>(null);

  const [newWtOpen, setNewWtOpen] = useState(false);
  const [newWtBranch, setNewWtBranch] = useState('');
  const [newWtBase, setNewWtBase] = useState(currentBranch || defaultBaseBranch);
  const [confirmMergeBranch, setConfirmMergeBranch] = useState<string | null>(null);
  const [confirmRemovePath, setConfirmRemovePath] = useState<string | null>(null);
  const [busyWtKey, setBusyWtKey] = useState<string | null>(null);

  const [refreshing, setRefreshing] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [okBanner, setOkBanner] = useState<string | null>(null);

  const commitIme = useImeGuard();
  const searchIme = useImeGuard();
  const newBranchIme = useImeGuard();
  const newWtIme = useImeGuard();

  const stagedCount = summary?.stagedCount ?? 0;
  const unstagedCount = summary?.unstagedCount ?? 0;
  const untrackedCount = summary?.untrackedCount ?? 0;
  const totalChanged = stagedCount + unstagedCount + untrackedCount;
  const totalAdd = summary?.totalAdd ?? 0;
  const totalDel = summary?.totalDel ?? 0;
  const changedFiles = summary?.changedFiles ?? [];

  // Reset transient state & optionally refresh when opening
  const prevOpenRef = useRef(false);
  useEffect(() => {
    const justOpened = open && !prevOpenRef.current;
    prevOpenRef.current = open;
    if (!justOpened) return;

    setActiveTab(initialTab);
    setErrorMsg(null);
    setOkBanner(null);
    setConfirmMergeBranch(null);
    setConfirmRemovePath(null);
    setNewBranchBase(currentBranch || defaultBaseBranch);
    setNewWtBase(currentBranch || defaultBaseBranch);
    // Smart default: if user already staged files, respect their staged selection; otherwise stage all
    setStageAll(stagedCount === 0);

    if (onRefreshRef.current) {
      setRefreshing(true);
      void onRefreshRef.current()
        .catch(() => {
          // caller surfaces errors via props/toast
        })
        .finally(() => setRefreshing(false));
    }
  }, [open, initialTab, currentBranch, defaultBaseBranch, stagedCount]);

  // Dismiss on Escape and outside click (in popover mode)
  useEffect(() => {
    if (!open) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current();
      }
    };

    const handlePointerDown = (e: MouseEvent) => {
      if (mode !== 'popover') return;
      const el = rootRef.current;
      if (el && !el.contains(e.target as Node)) {
        onCloseRef.current();
      }
    };

    window.addEventListener('keydown', handleKeyDown, true);
    if (mode === 'popover') {
      document.addEventListener('mousedown', handlePointerDown);
    }
    return () => {
      window.removeEventListener('keydown', handleKeyDown, true);
      if (mode === 'popover') {
        document.removeEventListener('mousedown', handlePointerDown);
      }
    };
  }, [open, mode]);

  const normalizedBranches = useMemo<GitBranchItem[]>(() => {
    const list = branches.length > 0
      ? branches
      : currentBranch
        ? [{ name: currentBranch, isCurrent: true, ahead, behind }]
        : [];
    // Put current branch first, then local branches, then remote branches
    return [...list].sort((a, b) => {
      const aCur = a.isCurrent || a.name === currentBranch ? 1 : 0;
      const bCur = b.isCurrent || b.name === currentBranch ? 1 : 0;
      if (aCur !== bCur) return bCur - aCur;
      const aRem = a.isRemote ? 1 : 0;
      const bRem = b.isRemote ? 1 : 0;
      if (aRem !== bRem) return aRem - bRem;
      return a.name.localeCompare(b.name);
    });
  }, [branches, currentBranch, ahead, behind]);

  const filteredBranches = useMemo(() => {
    const q = branchSearch.trim().toLowerCase();
    if (!q) return normalizedBranches;
    return normalizedBranches.filter(
      (b) =>
        b.name.toLowerCase().includes(q) ||
        (b.lastCommitSubject?.toLowerCase().includes(q) ?? false),
    );
  }, [normalizedBranches, branchSearch]);

  const normalizedWorktrees = useMemo<RichWorktreeItem[]>(() => {
    if (worktrees.length > 0) return worktrees;
    if (!repoPath) return [];
    return [
      {
        path: repoPath,
        branch: currentBranch || defaultBaseBranch,
        head: '',
        isMain: true,
        locked: false,
        dirtyCount: totalChanged,
        isDirty: totalChanged > 0,
        ahead,
        behind,
      },
    ];
  }, [worktrees, repoPath, currentBranch, defaultBaseBranch, totalChanged, ahead, behind]);

  const subjectLineLength = useMemo(() => {
    const first = commitMessage.split('\n')[0] ?? '';
    return first.trim().length;
  }, [commitMessage]);

  const canCommitNow =
    Boolean(commitMessage.trim()) &&
    committingMode === null &&
    (stageAll ? totalChanged > 0 || !summary : stagedCount > 0 || !summary);

  const handleManualRefresh = async () => {
    if (!onRefresh || refreshing) return;
    setRefreshing(true);
    setErrorMsg(null);
    try {
      await onRefresh();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  };

  const handleGenerateMessage = async () => {
    if (generatingMsg) return;
    setGeneratingMsg(true);
    setErrorMsg(null);
    try {
      const generated = onGenerateCommitMessage
        ? await onGenerateCommitMessage()
        : synthesizeLocalCommitMessage(currentBranch, summary);
      if (generated && generated.trim()) {
        setCommitMessage(generated.trim());
      } else {
        setCommitMessage(synthesizeLocalCommitMessage(currentBranch, summary));
      }
    } catch (err) {
      const fallback = synthesizeLocalCommitMessage(currentBranch, summary);
      setCommitMessage(fallback);
      onNotify?.(
        `AI 生成失败，已填入本地草稿：${err instanceof Error ? err.message : String(err)}`,
        'amber',
      );
    } finally {
      setGeneratingMsg(false);
    }
  };

  const handleExecuteCommit = async (push: boolean) => {
    const msg = commitMessage.trim();
    if (!msg || committingMode !== null) return;
    if (!onCommit) {
      onNotify?.('当前环境未连接 Git 提交接口', 'amber');
      return;
    }
    setCommittingMode(push ? 'push' : 'commit');
    setErrorMsg(null);
    setOkBanner(null);
    try {
      const res = await onCommit({ message: msg, stageAll, push });
      setCommitMessage('');
      const feedback =
        res?.message ||
        (push
          ? `已提交并推送至 ${currentBranch}`
          : res?.commitOid
            ? `已提交 (${res.commitOid.slice(0, 7)})`
            : '提交成功');
      setOkBanner(feedback);
      onNotify?.(feedback, 'emerald');
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setCommittingMode(null);
    }
  };

  const handleCheckout = async (branch: string) => {
    if (!onCheckoutBranch || busyBranch || branch === currentBranch) return;
    setBusyBranch(branch);
    setErrorMsg(null);
    setOkBanner(null);
    try {
      await onCheckoutBranch(branch);
      setOkBanner(`已切换到分支 ${branch}`);
      onNotify?.(`已切换到分支 ${branch}`, 'emerald');
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyBranch(null);
    }
  };

  const handleCreateBranchSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (newBranchIme.isComposingOrRecent()) return;
    const clean = sanitizeBranchDraft(newBranchName);
    if (!clean || !onCreateBranch || busyBranch) return;
    setBusyBranch(`create:${clean}`);
    setErrorMsg(null);
    setOkBanner(null);
    try {
      await onCreateBranch(clean, newBranchBase.trim() || undefined);
      setNewBranchName('');
      setNewBranchOpen(false);
      setOkBanner(`已创建并切换到 ${clean}`);
      onNotify?.(`已创建并切换到分支 ${clean}`, 'emerald');
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyBranch(null);
    }
  };

  const handleCreateWorktreeSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (newWtIme.isComposingOrRecent()) return;
    const clean = sanitizeBranchDraft(newWtBranch);
    if (!clean || !onCreateWorktree || busyWtKey) return;
    setBusyWtKey(`create:${clean}`);
    setErrorMsg(null);
    setOkBanner(null);
    try {
      await onCreateWorktree(clean, newWtBase.trim() || undefined);
      setNewWtBranch('');
      setNewWtOpen(false);
      setOkBanner(`已创建隔离工作树 ${clean}`);
      onNotify?.(`已创建隔离 Worktree（${clean}）`, 'emerald');
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyWtKey(null);
    }
  };

  const handleConfirmMergeWorktree = async (branch: string) => {
    if (!onMergeWorktree || busyWtKey) return;
    const target = defaultBaseBranch || 'main';
    setBusyWtKey(`merge:${branch}`);
    setErrorMsg(null);
    setOkBanner(null);
    try {
      const res = await onMergeWorktree(branch, target);
      setConfirmMergeBranch(null);
      const feedback = res?.message || `已将 ${branch} 合并回 ${target}`;
      setOkBanner(feedback);
      onNotify?.(feedback, 'emerald');
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyWtKey(null);
    }
  };

  const handleConfirmRemoveWorktree = async (wtPath: string) => {
    if (!onRemoveWorktree || busyWtKey) return;
    setBusyWtKey(`remove:${wtPath}`);
    setErrorMsg(null);
    setOkBanner(null);
    try {
      await onRemoveWorktree(wtPath, false);
      setConfirmRemovePath(null);
      setOkBanner('已移除工作树');
      onNotify?.('已移除工作树', 'emerald');
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyWtKey(null);
    }
  };

  const handlePruneWorktrees = async () => {
    if (!onPruneWorktrees || busyWtKey) return;
    setBusyWtKey('prune');
    setErrorMsg(null);
    setOkBanner(null);
    try {
      const res = await onPruneWorktrees();
      const feedback =
        res?.message ||
        (typeof res?.prunedCount === 'number'
          ? `已清理 ${res.prunedCount} 个过期 Worktree 引用`
          : '已清理过期 Worktree');
      setOkBanner(feedback);
      onNotify?.(feedback, 'emerald');
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyWtKey(null);
    }
  };

  const copyWorktreePath = async (wtPath: string) => {
    try {
      await navigator.clipboard.writeText(wtPath);
      onNotify?.(`已复制路径 ${wtPath}`);
    } catch {
      onNotify?.('复制路径失败', 'amber');
    }
  };

  const innerContent = (
    <>
      {/* Header */}
      <div className="gdo-git-head">
        <div className="gdo-git-head-ident">
          <GitBranch size={15} strokeWidth={1.65} color="var(--ink-secondary)" trigger="none" />
          <span className="gdo-git-head-title">{repoName || 'Git 工作区'}</span>
          <span className="gdo-git-head-branch" title={currentBranch}>
            {currentBranch || 'main'}
          </span>
        </div>
        <div className="gdo-git-head-actions">
          {onRefresh && (
            <button
              type="button"
              className="icon-btn xs"
              disabled={refreshing || loading}
              title="刷新 Git 状态"
              aria-label="刷新 Git 状态"
              onClick={() => void handleManualRefresh()}
            >
              <RotateCw
                size={13}
                strokeWidth={1.6}
                className={refreshing || loading ? 'gdo-spin' : undefined}
                trigger="none"
              />
            </button>
          )}
          <button
            type="button"
            className="icon-btn xs"
            title="关闭"
            aria-label="关闭 Git 面板"
            onClick={onClose}
          >
            <X size={14} strokeWidth={1.6} trigger="none" />
          </button>
        </div>
      </div>

      {/* 3 Compact Tabs: Commit | Branch | Worktrees */}
      <div className="gdo-git-tabs-wrap">
        <div className="gdo-seg gdo-git-tabs" role="tablist" aria-label="Git 功能切换">
          {(
            [
              {
                id: 'commit',
                label: '提交',
                sub: totalChanged > 0 ? String(totalChanged) : undefined,
                icon: <GitCommit size={12} strokeWidth={1.65} trigger="none" />,
              },
              {
                id: 'branch',
                label: '分支',
                sub: normalizedBranches.length > 0 ? String(normalizedBranches.length) : undefined,
                icon: <GitBranch size={12} strokeWidth={1.65} trigger="none" />,
              },
              {
                id: 'worktrees',
                label: '工作树',
                sub: normalizedWorktrees.length > 0 ? String(normalizedWorktrees.length) : undefined,
                icon: <FolderGit size={12} strokeWidth={1.65} trigger="none" />,
              },
            ] as const
          ).map((tab) => {
            const active = activeTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                className={`gdo-seg-btn ${active ? 'active' : ''}`}
                onClick={() => {
                  setActiveTab(tab.id);
                  setErrorMsg(null);
                }}
              >
                {active && <SlidingIndicator layoutId={`gdo-git-tab-${tabsLayoutId}`} />}
                {tab.icon}
                <span>{tab.label}</span>
                {tab.sub && <span className="gdo-seg-sub">{tab.sub}</span>}
              </button>
            );
          })}
        </div>
      </div>

      {/* Tab Body */}
      <div className="gdo-git-body">
        {errorMsg && (
          <div className="gdo-git-error" role="alert">
            <CircleAlert size={14} strokeWidth={1.65} style={{ flexShrink: 0, marginTop: 1 }} trigger="none" />
            <span>{errorMsg}</span>
          </div>
        )}

        {okBanner && (
          <div className="gdo-git-banner-ok" role="status">
            <CircleCheck size={14} strokeWidth={1.65} style={{ flexShrink: 0 }} trigger="none" />
            <span>{okBanner}</span>
          </div>
        )}

        {/* ── TAB 1: COMMIT ── */}
        {activeTab === 'commit' && (
          <>
            <div className="gdo-summary-card">
              <div className="gdo-summary-metrics">
                <span className="gdo-metric-item" title="已暂存文件数">
                  <span className="gdo-metric-dot staged" />
                  <span>已暂存 {stagedCount}</span>
                </span>
                <span className="gdo-metric-item" title="未暂存修改文件数">
                  <span className="gdo-metric-dot unstaged" />
                  <span>未暂存 {unstagedCount}</span>
                </span>
                {untrackedCount > 0 && (
                  <span className="gdo-metric-item" title="未跟踪新文件数">
                    <span className="gdo-metric-dot untracked" />
                    <span>新文件 {untrackedCount}</span>
                  </span>
                )}
              </div>
              <span className="diffstat">
                <span className="add">+{totalAdd}</span>
                <span className="del">−{totalDel}</span>
              </span>
            </div>

            {changedFiles.length > 0 && (
              <div className="gdo-commit-files-preview" aria-label="本次改动文件摘要">
                {changedFiles.slice(0, 12).map((f) => (
                  <div className="gdo-commit-file-row" key={`${f.path}-${f.staged ? 's' : 'u'}`}>
                    <span className="gdo-commit-file-path" title={f.path}>
                      {f.path}
                    </span>
                    <span className="diff-row-stat">
                      {f.untracked && <span className="gdo-untracked-pill">新</span>}
                      {f.staged && !f.untracked && <span className="gdo-staged-pill">暂存</span>}
                      {(f.add ?? 0) > 0 && <span className="add">+{f.add}</span>}
                      {(f.del ?? 0) > 0 && <span className="del">−{f.del}</span>}
                    </span>
                  </div>
                ))}
                {changedFiles.length > 12 && (
                  <div className="gdo-commit-file-row" style={{ color: 'var(--ink-muted)' }}>
                    <span>其余 {changedFiles.length - 12} 个文件…</span>
                  </div>
                )}
              </div>
            )}

            <div className="modal-field" style={{ gap: 6 }}>
              <div className="gdo-commit-label-row">
                <span className="gdo-field-label">提交信息</span>
                <button
                  type="button"
                  className="gdo-ai-btn"
                  disabled={generatingMsg || committingMode !== null}
                  onClick={() => void handleGenerateMessage()}
                >
                  {generatingMsg ? (
                    <LoaderCircle size={12} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                  ) : (
                    <Sparkles size={12} strokeWidth={1.7} trigger="none" />
                  )}
                  <span>{generatingMsg ? '生成中…' : 'AI 生成提交信息'}</span>
                </button>
              </div>

              <textarea
                className="gdo-commit-textarea"
                rows={4}
                value={commitMessage}
                {...commitIme.compositionProps}
                onKeyDown={(e) => {
                  if (commitIme.handleImeKeyDown(e)) return;
                  if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                    e.preventDefault();
                    if (canCommitNow) {
                      void handleExecuteCommit(false);
                    }
                  }
                }}
                onChange={(e) => setCommitMessage(e.target.value)}
                placeholder="feat(diff): 描述本次改动要点…（⌘↵ 提交）"
                aria-label="提交信息"
              />

              <div className="gdo-commit-meta-row">
                <label className="gdo-checkbox-label">
                  <input
                    type="checkbox"
                    checked={stageAll}
                    onChange={(e) => setStageAll(e.target.checked)}
                  />
                  <span>暂存全部改动（含新文件）</span>
                </label>
                <span
                  className={`gdo-char-count ${subjectLineLength > 72 ? 'warn' : ''}`}
                  title="首行建议不超过 72 个字符"
                >
                  {subjectLineLength}/72
                </span>
              </div>

              {summary && !stageAll && stagedCount === 0 && totalChanged > 0 && (
                <div className="gdo-commit-meta-row" style={{ color: 'var(--warn-ink)' }}>
                  <span>当前暂存区为空，请勾选「暂存全部」或在 Diff 中先暂存文件。</span>
                </div>
              )}
            </div>

            <div className="gdo-commit-actions">
              <button
                type="button"
                className="btn secondary sm"
                disabled={!canCommitNow}
                onClick={() => void handleExecuteCommit(false)}
              >
                {committingMode === 'commit' ? (
                  <LoaderCircle size={13} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                ) : (
                  <GitCommit size={13} strokeWidth={1.65} trigger="none" />
                )}
                <span>{committingMode === 'commit' ? '提交中…' : '提交'}</span>
              </button>

              <button
                type="button"
                className="btn primary sm"
                disabled={!canCommitNow}
                onClick={() => void handleExecuteCommit(true)}
              >
                {committingMode === 'push' ? (
                  <LoaderCircle size={13} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                ) : (
                  <ArrowUpFromLine size={13} strokeWidth={1.65} trigger="none" />
                )}
                <span>{committingMode === 'push' ? '推送中…' : '提交并推送'}</span>
              </button>
            </div>
          </>
        )}

        {/* ── TAB 2: BRANCH ── */}
        {activeTab === 'branch' && (
          <>
            <div className="gdo-summary-card">
              <div className="gdo-branch-left">
                <GitBranch size={14} strokeWidth={1.65} color="var(--accent-signal)" trigger="none" />
                <div className="gdo-branch-copy">
                  <span className="gdo-branch-name">{currentBranch || 'main'}</span>
                  <span className="gdo-branch-sub">当前检出分支</span>
                </div>
              </div>
              <div className="gdo-ab-badges">
                {ahead > 0 && <span className="gdo-ab-pill ahead">↑{ahead}</span>}
                {behind > 0 && <span className="gdo-ab-pill behind">↓{behind}</span>}
                {ahead === 0 && behind === 0 && <span className="gdo-ab-pill">已同步</span>}
              </div>
            </div>

            <div className="gdo-wt-toolbar">
              <div className="gdo-search-box" style={{ flex: 1 }}>
                <Search size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                <input
                  type="text"
                  value={branchSearch}
                  {...searchIme.compositionProps}
                  onKeyDown={(e) => {
                    searchIme.handleImeKeyDown(e);
                  }}
                  onChange={(e) => setBranchSearch(e.target.value)}
                  placeholder="搜索分支…"
                  aria-label="搜索分支"
                />
                {branchSearch && (
                  <button
                    type="button"
                    className="diff-filter-clear"
                    aria-label="清空搜索"
                    onClick={() => setBranchSearch('')}
                  >
                    <X size={11} strokeWidth={1.6} trigger="none" />
                  </button>
                )}
              </div>

              <button
                type="button"
                className="btn secondary sm"
                onClick={() => setNewBranchOpen((v) => !v)}
              >
                <GitBranchPlus size={13} strokeWidth={1.65} trigger="none" />
                <span>新建分支</span>
              </button>
            </div>

            {newBranchOpen && (
              <form className="gdo-inline-form-card" onSubmit={(e) => void handleCreateBranchSubmit(e)}>
                <div className="gdo-field-label">新建并切换分支</div>
                <input
                  autoFocus
                  type="text"
                  className="field-input sm mono"
                  value={newBranchName}
                  {...newBranchIme.compositionProps}
                  onKeyDown={(e) => {
                    newBranchIme.handleImeKeyDown(e);
                  }}
                  onChange={(e) => setNewBranchName(e.target.value)}
                  placeholder="feat/diff-split-view"
                  aria-label="新分支名称"
                />
                <div className="gdo-inline-form-row">
                  <input
                    type="text"
                    className="field-input sm mono"
                    value={newBranchBase}
                    onChange={(e) => setNewBranchBase(e.target.value)}
                    placeholder={`基于 ${defaultBaseBranch}`}
                    aria-label="起点分支"
                    style={{ flex: 1 }}
                  />
                  <button
                    type="button"
                    className="btn ghost xs"
                    onClick={() => setNewBranchOpen(false)}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    className="btn primary xs"
                    disabled={!sanitizeBranchDraft(newBranchName) || busyBranch !== null || !onCreateBranch}
                  >
                    {busyBranch?.startsWith('create:') ? (
                      <LoaderCircle size={11} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                    ) : (
                      <Plus size={11} strokeWidth={1.8} trigger="none" />
                    )}
                    <span>创建</span>
                  </button>
                </div>
              </form>
            )}

            <div className="gdo-list-stack" role="list" aria-label="分支列表">
              {filteredBranches.length === 0 ? (
                <div className="diff-filter-empty">
                  <span>{branchSearch ? `未找到匹配「${branchSearch}」的分支` : '暂无可用分支'}</span>
                </div>
              ) : (
                filteredBranches.map((b) => {
                  const isCurrent = Boolean(b.isCurrent || b.name === currentBranch);
                  const isSwitching = busyBranch === b.name;
                  return (
                    <button
                      key={`${b.isRemote ? 'r:' : 'l:'}${b.name}`}
                      type="button"
                      role="listitem"
                      className={`gdo-branch-row ${isCurrent ? 'current' : ''}`}
                      disabled={busyBranch !== null || isCurrent || !onCheckoutBranch}
                      title={isCurrent ? '当前所在分支' : `点击切换到 ${b.name}`}
                      onClick={() => void handleCheckout(b.name)}
                    >
                      <div className="gdo-branch-left">
                        {isSwitching ? (
                          <LoaderCircle size={13} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                        ) : isCurrent ? (
                          <Check size={13} strokeWidth={1.8} color="var(--accent-signal)" trigger="none" />
                        ) : (
                          <GitBranch size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                        )}
                        <div className="gdo-branch-copy">
                          <span className="gdo-branch-name">{b.name}</span>
                          {(b.lastCommitSubject || b.upstream) && (
                            <span className="gdo-branch-sub">
                              {b.lastCommitSubject || b.upstream}
                            </span>
                          )}
                        </div>
                      </div>
                      <div className="gdo-ab-badges">
                        {b.isRemote && <span className="gdo-ab-pill">远端</span>}
                        {(b.ahead ?? 0) > 0 && <span className="gdo-ab-pill ahead">↑{b.ahead}</span>}
                        {(b.behind ?? 0) > 0 && <span className="gdo-ab-pill behind">↓{b.behind}</span>}
                      </div>
                    </button>
                  );
                })
              )}
            </div>
          </>
        )}

        {/* ── TAB 3: WORKTREES ── */}
        {activeTab === 'worktrees' && (
          <>
            <div className="gdo-wt-toolbar">
              <button
                type="button"
                className="btn secondary sm"
                onClick={() => setNewWtOpen((v) => !v)}
              >
                <Plus size={13} strokeWidth={1.7} trigger="none" />
                <span>新建隔离工作树</span>
              </button>

              <button
                type="button"
                className="btn ghost sm"
                disabled={busyWtKey !== null || !onPruneWorktrees}
                title="清理已失效或孤立的 Git Worktree 管理记录"
                onClick={() => void handlePruneWorktrees()}
              >
                {busyWtKey === 'prune' ? (
                  <LoaderCircle size={13} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                ) : (
                  <BroomSparkles size={13} strokeWidth={1.6} trigger="none" />
                )}
                <span>清理过期 Worktree</span>
              </button>
            </div>

            {newWtOpen && (
              <form className="gdo-inline-form-card" onSubmit={(e) => void handleCreateWorktreeSubmit(e)}>
                <div className="gdo-field-label">创建隔离工作树（不污染主工作区）</div>
                <input
                  autoFocus
                  type="text"
                  className="field-input sm mono"
                  value={newWtBranch}
                  {...newWtIme.compositionProps}
                  onKeyDown={(e) => {
                    newWtIme.handleImeKeyDown(e);
                  }}
                  onChange={(e) => setNewWtBranch(e.target.value)}
                  placeholder="新工作树分支名（如 feat/perf-tune）"
                  aria-label="新隔离工作树分支名"
                />
                <div className="gdo-inline-form-row">
                  <input
                    type="text"
                    className="field-input sm mono"
                    value={newWtBase}
                    onChange={(e) => setNewWtBase(e.target.value)}
                    placeholder={`基准分支（默认 ${defaultBaseBranch}）`}
                    aria-label="Worktree 基准分支"
                    style={{ flex: 1 }}
                  />
                  <button
                    type="button"
                    className="btn ghost xs"
                    onClick={() => setNewWtOpen(false)}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    className="btn primary xs"
                    disabled={!sanitizeBranchDraft(newWtBranch) || busyWtKey !== null || !onCreateWorktree}
                  >
                    {busyWtKey?.startsWith('create:') ? (
                      <LoaderCircle size={11} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                    ) : (
                      <FolderGit size={11} strokeWidth={1.7} trigger="none" />
                    )}
                    <span>创建</span>
                  </button>
                </div>
              </form>
            )}

            <div className="gdo-list-stack" role="list" aria-label="活跃 Worktree 列表">
              {normalizedWorktrees.length === 0 ? (
                <div className="diff-filter-empty">
                  <span>暂无活跃的 Git Worktree</span>
                </div>
              ) : (
                normalizedWorktrees.map((wt) => {
                  const dirtyCount = wt.dirtyCount ?? (wt.isDirty ? 1 : 0);
                  const isDirty = Boolean(wt.isDirty || dirtyCount > 0);
                  const wtAhead = wt.ahead ?? 0;
                  const wtBehind = wt.behind ?? 0;
                  const isConfirmingMerge = confirmMergeBranch === wt.branch;
                  const isConfirmingRemove = confirmRemovePath === wt.path;

                  return (
                    <div
                      key={wt.path}
                      role="listitem"
                      className={`gdo-wt-card ${wt.isMain ? 'is-main' : ''}`}
                    >
                      <div className="gdo-wt-head">
                        <span className="gdo-wt-branch" title={wt.branch}>
                          <FolderGit size={13} strokeWidth={1.65} color={wt.isMain ? 'var(--accent-signal)' : 'var(--ink-secondary)'} trigger="none" />
                          <span className="gdo-wt-branch-text">{wt.branch}</span>
                        </span>
                        {wt.isMain ? (
                          <span className="tag accent">主工作区</span>
                        ) : (
                          wt.head && <span className="tag">{wt.head.slice(0, 7)}</span>
                        )}
                      </div>

                      <button
                        type="button"
                        className="gdo-wt-path"
                        title={`点击复制完整路径：${wt.path}`}
                        onClick={() => void copyWorktreePath(wt.path)}
                      >
                        {shortenPath(wt.path)}
                      </button>

                      <div className="gdo-wt-foot">
                        <div className="gdo-wt-badges">
                          {isDirty ? (
                            <span className="tag warn">
                              {dirtyCount > 0 ? `${dirtyCount} 处未提交` : '有未提交改动'}
                            </span>
                          ) : (
                            <span className="tag ok">干净</span>
                          )}
                          {wtAhead > 0 && <span className="gdo-ab-pill ahead">↑{wtAhead}</span>}
                          {wtBehind > 0 && <span className="gdo-ab-pill behind">↓{wtBehind}</span>}
                          {wt.locked && <span className="tag">已锁定</span>}
                        </div>

                        {!wt.isMain && (
                          <div className="gdo-action-group">
                            {onSelectWorktree && (
                              <button
                                type="button"
                                className="gdo-mini-btn"
                                onClick={() => onSelectWorktree(wt)}
                              >
                                <span>切换</span>
                              </button>
                            )}

                            {onMergeWorktree && !isConfirmingMerge && (
                              <button
                                type="button"
                                className="gdo-mini-btn ok"
                                disabled={busyWtKey !== null || wt.branch === '(detached)'}
                                title={`将 ${wt.branch} 合并回 ${defaultBaseBranch}`}
                                onClick={() => {
                                  setConfirmRemovePath(null);
                                  setConfirmMergeBranch(wt.branch);
                                }}
                              >
                                <GitMerge size={11} strokeWidth={1.7} trigger="none" />
                                <span>合并回主干</span>
                              </button>
                            )}

                            {onRemoveWorktree && !isConfirmingRemove && (
                              <button
                                type="button"
                                className="gdo-mini-btn danger"
                                disabled={busyWtKey !== null || wt.locked}
                                title="移除此工作树"
                                aria-label={`移除工作树 ${wt.branch}`}
                                onClick={() => {
                                  setConfirmMergeBranch(null);
                                  setConfirmRemovePath(wt.path);
                                }}
                              >
                                <Trash size={11} strokeWidth={1.7} trigger="none" />
                              </button>
                            )}
                          </div>
                        )}
                      </div>

                      {/* 2-Step Merge Confirmation */}
                      {isConfirmingMerge && (
                        <div className="gdo-wt-merge-confirm" role="alert">
                          <span>
                            确认将 <strong className="mono">{wt.branch}</strong> 合并回{' '}
                            <strong className="mono">{defaultBaseBranch}</strong>？
                          </span>
                          <div className="gdo-action-group">
                            <button
                              type="button"
                              className="gdo-mini-btn"
                              onClick={() => setConfirmMergeBranch(null)}
                            >
                              取消
                            </button>
                            <button
                              type="button"
                              className="btn primary xs"
                              disabled={busyWtKey !== null}
                              onClick={() => void handleConfirmMergeWorktree(wt.branch)}
                            >
                              {busyWtKey === `merge:${wt.branch}` ? (
                                <LoaderCircle size={11} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                              ) : (
                                <GitMerge size={11} strokeWidth={1.7} trigger="none" />
                              )}
                              <span>确认合并</span>
                            </button>
                          </div>
                        </div>
                      )}

                      {/* 2-Step Remove Confirmation */}
                      {isConfirmingRemove && (
                        <div className="gdo-wt-merge-confirm" role="alert">
                          <span>确认移除此 Worktree 目录？</span>
                          <div className="gdo-action-group">
                            <button
                              type="button"
                              className="gdo-mini-btn"
                              onClick={() => setConfirmRemovePath(null)}
                            >
                              取消
                            </button>
                            <button
                              type="button"
                              className="gdo-mini-btn danger-solid"
                              disabled={busyWtKey !== null}
                              onClick={() => void handleConfirmRemoveWorktree(wt.path)}
                            >
                              {busyWtKey === `remove:${wt.path}` ? (
                                <LoaderCircle size={11} strokeWidth={1.7} className="gdo-spin" trigger="none" />
                              ) : (
                                <span>确认移除</span>
                              )}
                            </button>
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })
              )}
            </div>
          </>
        )}
      </div>
    </>
  );

  if (mode === 'drawer') {
    return (
      <AnimatePresence>
        {open && (
          <m.div
            className="gdo-git-drawer-backdrop"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1, transition: { duration: 0.16 } }}
            exit={{ opacity: 0, transition: FAST_EXIT }}
            onClick={onClose}
          >
            <m.div
              ref={rootRef}
              role="dialog"
              aria-modal="true"
              aria-label="Git 提交、分支与工作树管理"
              className="gdo-git-drawer"
              initial={{ opacity: 0, x: 18, scale: 0.985 }}
              animate={{ opacity: 1, x: 0, scale: 1, transition: SPRING_POPOVER }}
              exit={{ opacity: 0, x: 12, scale: 0.985, transition: FAST_EXIT }}
              onClick={(e) => e.stopPropagation()}
            >
              {innerContent}
            </m.div>
          </m.div>
        )}
      </AnimatePresence>
    );
  }

  return (
    <div ref={rootRef}>
      <AnchoredPopover
        open={open}
        origin={POPOVER_ORIGIN_BY_PLACEMENT[placement]}
        role="dialog"
        ariaLabel="Git 提交、分支与工作树管理"
        className={`gdo-git-popover place-${placement}`}
        onClick={(e) => e.stopPropagation()}
      >
        {innerContent}
      </AnchoredPopover>
    </div>
  );
}

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowUpRight,
  ChevronDown,
  ChevronUp,
  CircleAlert,
  CircleCheck,
  CircleDot,
  CircleX,
  Clock,
  FileCode,
  GitBranch,
  GitMerge,
  GitPullRequest,
  GitPullRequestClosed,
  GitPullRequestDraft,
  Import,
  LoaderCircle,
  MessageSquareText,
  RotateCw,
  Search,
  Send,
  Wrench,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import { CollapseRegion } from './motion/CollapseRegion';
import { AnchoredPopover } from './motion/Overlays';
import '../styles/nqr-orca.css';

export type ForgeKind = 'github' | 'gitlab' | 'gitea' | 'unknown';

export interface ForgeRepoInfo {
  kind: ForgeKind | string;
  host: string;
  owner: string;
  repo: string;
  remoteUrl: string;
  cliAvailable?: boolean;
  cliName?: string | null;
  authConfigured?: boolean;
  detail?: string | null;
}

export interface ForgeCiCheck {
  id: string;
  name: string;
  status: string;
  conclusion?: string | null;
  detailsUrl?: string | null;
  startedAt?: string | null;
}

export interface ForgeReviewComment {
  id: string;
  author: string;
  path: string;
  line?: number | null;
  body: string;
  url?: string | null;
  createdAt?: string | null;
  resolved?: boolean;
}

export interface ForgePrStatus {
  number: number;
  title: string;
  body?: string | null;
  url: string;
  state: string;
  isDraft: boolean;
  headBranch: string;
  baseBranch: string;
  mergeable?: string | boolean | null;
  checks: ForgeCiCheck[];
  reviewComments: ForgeReviewComment[];
  updatedAt?: string | null;
}

export interface ForgeIssueItem {
  number: number;
  title: string;
  body?: string | null;
  url: string;
  state: string;
  labels: string[];
  author?: string | null;
  updatedAt?: string | null;
}

export interface PrChecksBannerProps {
  repoInfo?: ForgeRepoInfo | null;
  prStatus?: ForgePrStatus | null;
  loading?: boolean;
  error?: string | null;
  fixingCheckId?: string | null;
  addressingCommentId?: string | null;
  onRefresh?: () => Promise<void> | void;
  onOpenUrl?: (url: string) => void;
  onFixFailedCheck?: (check: ForgeCiCheck) => Promise<void> | void;
  onAddressReviewComment?: (comment: ForgeReviewComment) => Promise<void> | void;
  onJumpToFileLine?: (path: string, line?: number | null) => void;
  onListIssues?: (limit?: number) => Promise<ForgeIssueItem[]>;
  onImportIssueAsTask?: (issue: ForgeIssueItem) => Promise<void> | void;
  className?: string;
}

type CheckBucket = 'pass' | 'fail' | 'pending';

function classifyCheck(check: ForgeCiCheck): CheckBucket {
  const conclusion = (check.conclusion ?? '').toLowerCase();
  const status = (check.status ?? '').toLowerCase();

  if (
    conclusion === 'failure' ||
    conclusion === 'failed' ||
    conclusion === 'error' ||
    conclusion === 'timed_out' ||
    conclusion === 'action_required' ||
    status === 'failure' ||
    status === 'failed' ||
    status === 'error'
  ) {
    return 'fail';
  }

  if (
    conclusion === 'success' ||
    conclusion === 'passed' ||
    conclusion === 'neutral' ||
    conclusion === 'skipped' ||
    status === 'success' ||
    status === 'passed'
  ) {
    return 'pass';
  }

  return 'pending';
}

function formatForgeName(kind?: string | null): string {
  switch ((kind ?? '').toLowerCase()) {
    case 'github':
      return 'GitHub';
    case 'gitlab':
      return 'GitLab';
    case 'gitea':
      return 'Gitea';
    default:
      return 'Git Forge';
  }
}

function formatPrState(pr: ForgePrStatus): {
  label: string;
  tone: 'ok' | 'accent' | 'warn' | 'danger' | 'neutral';
  icon: React.ReactNode;
} {
  const lower = pr.state.toLowerCase();
  if (lower === 'merged') {
    return {
      label: '已合并',
      tone: 'accent',
      icon: <GitMerge size={11} strokeWidth={1.8} trigger="none" />,
    };
  }
  if (lower === 'closed') {
    return {
      label: '已关闭',
      tone: 'danger',
      icon: <GitPullRequestClosed size={11} strokeWidth={1.8} trigger="none" />,
    };
  }
  if (pr.isDraft) {
    return {
      label: '草稿',
      tone: 'neutral',
      icon: <GitPullRequestDraft size={11} strokeWidth={1.8} trigger="none" />,
    };
  }
  return {
    label: 'Open',
    tone: 'ok',
    icon: <GitPullRequest size={11} strokeWidth={1.8} trigger="none" />,
  };
}

function formatMergeable(
  mergeable?: string | boolean | null,
): { label: string; tone: 'ok' | 'danger' } | null {
  if (mergeable === true) return { label: '可合并', tone: 'ok' };
  if (mergeable === false) return { label: '有冲突', tone: 'danger' };
  if (typeof mergeable === 'string') {
    const upper = mergeable.toUpperCase();
    if (upper === 'MERGEABLE' || upper === 'CLEAN') return { label: '可合并', tone: 'ok' };
    if (upper === 'CONFLICTING' || upper === 'DIRTY') return { label: '有冲突', tone: 'danger' };
  }
  return null;
}

export function PrChecksBanner({
  repoInfo = null,
  prStatus = null,
  loading = false,
  error = null,
  fixingCheckId = null,
  addressingCommentId = null,
  onRefresh,
  onOpenUrl,
  onFixFailedCheck,
  onAddressReviewComment,
  onJumpToFileLine,
  onListIssues,
  onImportIssueAsTask,
  className,
}: PrChecksBannerProps) {
  const issueFilterIme = useImeGuard();
  const [expandedPanel, setExpandedPanel] = useState<'none' | 'checks' | 'comments'>('none');

  // Compact Issue Import Popover state
  const [issueOpen, setIssueOpen] = useState(false);
  const [issues, setIssues] = useState<ForgeIssueItem[]>([]);
  const [loadingIssues, setLoadingIssues] = useState(false);
  const [issueError, setIssueError] = useState<string | null>(null);
  const [issueFilter, setIssueFilter] = useState('');
  const [importingIssueNum, setImportingIssueNum] = useState<number | null>(null);
  const issueWrapRef = useRef<HTMLDivElement | null>(null);

  const loadIssues = useCallback(async () => {
    if (!onListIssues) return;
    setLoadingIssues(true);
    setIssueError(null);
    try {
      const list = await onListIssues(20);
      setIssues(Array.isArray(list) ? list : []);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setIssueError(msg);
    } finally {
      setLoadingIssues(false);
    }
  }, [onListIssues]);

  const toggleIssuePopover = useCallback(() => {
    setIssueOpen((prev) => {
      const next = !prev;
      if (next && issues.length === 0 && !loadingIssues) {
        void loadIssues();
      }
      return next;
    });
  }, [issues.length, loadIssues, loadingIssues]);

  // Close popover on outside click or Escape
  useEffect(() => {
    if (!issueOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (issueWrapRef.current && !issueWrapRef.current.contains(e.target as Node)) {
        setIssueOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setIssueOpen(false);
    };
    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [issueOpen]);

  const handleImportIssue = useCallback(
    async (issue: ForgeIssueItem) => {
      if (!onImportIssueAsTask || importingIssueNum !== null) return;
      setImportingIssueNum(issue.number);
      try {
        await onImportIssueAsTask(issue);
        setIssueOpen(false);
      } finally {
        setImportingIssueNum(null);
      }
    },
    [importingIssueNum, onImportIssueAsTask],
  );

  const filteredIssues = useMemo(() => {
    const q = issueFilter.trim().toLowerCase();
    if (!q) return issues;
    return issues.filter(
      (item) =>
        `#${item.number}`.includes(q) ||
        item.title.toLowerCase().includes(q) ||
        item.labels.some((l) => l.toLowerCase().includes(q)),
    );
  }, [issueFilter, issues]);

  const checkSummary = useMemo(() => {
    const list = prStatus?.checks ?? [];
    let pass = 0;
    let fail = 0;
    let pending = 0;
    for (const c of list) {
      const b = classifyCheck(c);
      if (b === 'pass') pass += 1;
      else if (b === 'fail') fail += 1;
      else pending += 1;
    }
    const sorted = [...list].sort((a, b) => {
      const order: Record<CheckBucket, number> = { fail: 0, pending: 1, pass: 2 };
      return order[classifyCheck(a)] - order[classifyCheck(b)];
    });
    return { total: list.length, pass, fail, pending, sorted };
  }, [prStatus?.checks]);

  const reviewComments = prStatus?.reviewComments ?? [];
  const unresolvedCommentsCount = useMemo(
    () => reviewComments.filter((c) => !c.resolved).length,
    [reviewComments],
  );

  const canShowIssueImport = Boolean(onListIssues && onImportIssueAsTask);
  const forgeLabel = formatForgeName(repoInfo?.kind);

  const renderIssueTrigger = () => {
    if (!canShowIssueImport) return null;
    return (
      <div className="prb-issue-wrap" ref={issueWrapRef}>
        <button
          type="button"
          className={`prb-trigger-pill ${issueOpen ? 'active' : ''}`}
          onClick={toggleIssuePopover}
          title="从远程仓库导入 Issue 为任务"
        >
          <Import size={12} strokeWidth={1.7} trigger="none" />
          <span>导入 Issue</span>
        </button>

        <AnchoredPopover
          open={issueOpen}
          origin="top right"
          className="prb-issue-popover"
          role="dialog"
          ariaLabel="导入远程 Issue"
        >
            <div className="prb-issue-pop-head">
              <span className="prb-issue-pop-title">
                {forgeLabel} Issues
                {repoInfo ? ` · ${repoInfo.owner}/${repoInfo.repo}` : ''}
              </span>
              <div className="paa-note-actions">
                <button
                  type="button"
                  className="paa-note-act-btn"
                  disabled={loadingIssues}
                  onClick={() => void loadIssues()}
                  title="刷新 Issue 列表"
                >
                  <RotateCw
                    size={11}
                    strokeWidth={1.8}
                    trigger="none"
                    className={loadingIssues ? 'nqr-spin' : undefined}
                  />
                </button>
                <button
                  type="button"
                  className="paa-note-act-btn"
                  onClick={() => setIssueOpen(false)}
                  aria-label="关闭 Issue 浮窗"
                >
                  <X size={12} strokeWidth={1.8} trigger="none" />
                </button>
              </div>
            </div>

            <div className="prb-issue-search-row">
              <div className="ssx-audit-search">
                <span className="ssx-audit-search-icon" aria-hidden="true">
                  <Search size={12} strokeWidth={1.7} trigger="none" />
                </span>
                <input
                  type="text"
                  value={issueFilter}
                  onChange={(e) => setIssueFilter(e.target.value)}
                  placeholder="搜索编号、标题或标签…"
                  {...issueFilterIme.compositionProps}
                  onKeyDown={(e) => {
                    if (issueFilterIme.handleImeKeyDown(e)) return;
                    if (e.key === 'Escape') {
                      e.preventDefault();
                      setIssueOpen(false);
                    }
                  }}
                />
              </div>
            </div>

            <div className="prb-issue-list">
              {loadingIssues ? (
                <div className="ssx-empty-box">
                  <LoaderCircle size={15} strokeWidth={1.7} trigger="none" className="nqr-spin" />
                  <span>正在拉取 Issue…</span>
                </div>
              ) : issueError ? (
                <div className="ssx-empty-box">
                  <span className="prb-error-text">{issueError}</span>
                </div>
              ) : filteredIssues.length === 0 ? (
                <div className="ssx-empty-box">
                  <span>没有可导入的 Open Issue</span>
                </div>
              ) : (
                filteredIssues.map((issue) => (
                  <div key={issue.number} className="prb-issue-item">
                    <div className="prb-issue-item-top">
                      <span className="prb-issue-item-title">
                        <span className="prb-pr-num">#{issue.number} </span>
                        {issue.title}
                      </span>
                      <button
                        type="button"
                        className="btn secondary xs"
                        disabled={importingIssueNum !== null}
                        onClick={() => void handleImportIssue(issue)}
                      >
                        {importingIssueNum === issue.number ? (
                          <LoaderCircle
                            size={11}
                            strokeWidth={1.8}
                            trigger="none"
                            className="nqr-spin"
                          />
                        ) : (
                          <span>导入</span>
                        )}
                      </button>
                    </div>
                    {issue.labels.length > 0 && (
                      <div className="prb-issue-labels">
                        {issue.labels.slice(0, 4).map((lbl) => (
                          <span key={lbl} className="prb-issue-label">
                            {lbl}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                ))
              )}
            </div>
        </AnchoredPopover>
      </div>
    );
  };

  // Quiet compact empty state when branch has no PR yet
  if (!prStatus) {
    return (
      <div className={`prb-shell ${className ?? ''}`}>
        <div className="prb-bar">
          <div className="prb-bar-left">
            {repoInfo && repoInfo.kind !== 'unknown' && (
              <span className="prb-forge-badge">
                <GitBranch size={11} strokeWidth={1.7} trigger="none" />
                <span>
                  {forgeLabel} · {repoInfo.owner}/{repoInfo.repo}
                </span>
              </span>
            )}
            {error ? (
              <span className="prb-error-text">{error}</span>
            ) : (
              <span className="prb-empty-text">当前分支暂无关联 PR / MR</span>
            )}
          </div>

          <div className="prb-bar-right">
            {renderIssueTrigger()}
            {onRefresh && (
              <button
                type="button"
                className="prb-trigger-pill"
                disabled={loading}
                onClick={() => void onRefresh()}
              >
                <RotateCw
                  size={11}
                  strokeWidth={1.8}
                  trigger="none"
                  className={loading ? 'nqr-spin' : undefined}
                />
                <span>{loading ? '刷新中…' : '刷新 PR 状态'}</span>
              </button>
            )}
          </div>
        </div>
      </div>
    );
  }

  const stateMeta = formatPrState(prStatus);
  const mergeMeta = formatMergeable(prStatus.mergeable);

  return (
    <div className={`prb-shell ${className ?? ''}`}>
      {/* Compact Header Strip */}
      <div className="prb-bar">
        <div className="prb-bar-left">
          <span className="prb-forge-badge">{forgeLabel}</span>

          <button
            type="button"
            className="prb-pr-link"
            onClick={() => {
              if (prStatus.url) onOpenUrl?.(prStatus.url);
            }}
            title={`在系统浏览器中打开 #${prStatus.number} ${prStatus.title}`}
          >
            <span className="prb-pr-num">#{prStatus.number}</span>
            <span className="prb-pr-title">{prStatus.title}</span>
            {prStatus.url && onOpenUrl && (
              <ArrowUpRight size={12} strokeWidth={1.7} trigger="none" />
            )}
          </button>

          <span className={`ssx-pill ${stateMeta.tone === 'neutral' ? '' : stateMeta.tone}`}>
            {stateMeta.icon}
            <span>{stateMeta.label}</span>
          </span>

          {mergeMeta && (
            <span className={`ssx-pill ${mergeMeta.tone}`}>{mergeMeta.label}</span>
          )}
        </div>

        <div className="prb-bar-right">
          {/* CI Checks Trigger */}
          <button
            type="button"
            className={`prb-trigger-pill ${expandedPanel === 'checks' ? 'active' : ''} ${
              checkSummary.fail > 0 ? 'has-fail' : ''
            }`}
            aria-expanded={expandedPanel === 'checks'}
            onClick={() =>
              setExpandedPanel((p) => (p === 'checks' ? 'none' : 'checks'))
            }
          >
            <span>CI</span>
            {checkSummary.total === 0 ? (
              <span>0</span>
            ) : (
              <>
                {checkSummary.pass > 0 && (
                  <span className="prb-stat-ok">✓{checkSummary.pass}</span>
                )}
                {checkSummary.fail > 0 && (
                  <span className="prb-stat-fail">✕{checkSummary.fail}</span>
                )}
                {checkSummary.pending > 0 && (
                  <span className="prb-stat-pend">◌{checkSummary.pending}</span>
                )}
              </>
            )}
            {expandedPanel === 'checks' ? (
              <ChevronUp size={11} strokeWidth={1.8} trigger="none" />
            ) : (
              <ChevronDown size={11} strokeWidth={1.8} trigger="none" />
            )}
          </button>

          {/* Review Comments Trigger */}
          <button
            type="button"
            className={`prb-trigger-pill ${expandedPanel === 'comments' ? 'active' : ''}`}
            aria-expanded={expandedPanel === 'comments'}
            onClick={() =>
              setExpandedPanel((p) => (p === 'comments' ? 'none' : 'comments'))
            }
          >
            <MessageSquareText size={11} strokeWidth={1.7} trigger="none" />
            <span>
              评论 {unresolvedCommentsCount > 0 ? unresolvedCommentsCount : reviewComments.length}
            </span>
            {expandedPanel === 'comments' ? (
              <ChevronUp size={11} strokeWidth={1.8} trigger="none" />
            ) : (
              <ChevronDown size={11} strokeWidth={1.8} trigger="none" />
            )}
          </button>

          {renderIssueTrigger()}

          {onRefresh && (
            <button
              type="button"
              className="prb-trigger-pill"
              disabled={loading}
              onClick={() => void onRefresh()}
              title="刷新 PR 与 CI 状态"
              aria-label="刷新 PR 状态"
            >
              <RotateCw
                size={11}
                strokeWidth={1.8}
                trigger="none"
                className={loading ? 'nqr-spin' : undefined}
              />
            </button>
          )}
        </div>
      </div>

      {/* Expandable CI Checks Panel */}
      <CollapseRegion open={expandedPanel === 'checks'}>
        <div className="prb-panel">
          {checkSummary.sorted.length === 0 ? (
            <div className="ssx-empty-box">
              <span>此 PR 暂无 CI Checks 记录</span>
            </div>
          ) : (
            checkSummary.sorted.map((check) => {
              const bucket = classifyCheck(check);
              const isFixing = fixingCheckId === check.id;

              return (
                <div
                  key={check.id}
                  className={`prb-check-row ${bucket === 'fail' ? 'fail' : ''}`}
                >
                  <div className="prb-check-left">
                    {bucket === 'pass' ? (
                      <CircleCheck size={13} strokeWidth={1.8} color="var(--ok-ink)" trigger="none" />
                    ) : bucket === 'fail' ? (
                      <CircleX size={13} strokeWidth={1.8} color="var(--danger-ink)" trigger="none" />
                    ) : (
                      <Clock size={13} strokeWidth={1.8} color="var(--warn-ink)" trigger="none" />
                    )}
                    <span className="prb-check-name" title={check.name}>
                      {check.name}
                    </span>
                    <span className="ssx-pill">
                      {check.conclusion || check.status}
                    </span>
                  </div>

                  <div className="prb-check-actions">
                    {check.detailsUrl && onOpenUrl && (
                      <button
                        type="button"
                        className="btn ghost xs"
                        onClick={() => onOpenUrl(check.detailsUrl as string)}
                      >
                        <span>详情</span>
                        <ArrowUpRight size={11} strokeWidth={1.7} trigger="none" />
                      </button>
                    )}

                    {bucket === 'fail' && onFixFailedCheck && (
                      <button
                        type="button"
                        className="btn primary xs"
                        disabled={Boolean(fixingCheckId)}
                        onClick={() => void onFixFailedCheck(check)}
                      >
                        {isFixing ? (
                          <LoaderCircle
                            size={11}
                            strokeWidth={1.8}
                            trigger="none"
                            className="nqr-spin"
                          />
                        ) : (
                          <Wrench size={11} strokeWidth={1.7} trigger="none" />
                        )}
                        <span>
                          {isFixing ? '正在拉取日志…' : '将失败日志发给 Agent 修复'}
                        </span>
                      </button>
                    )}
                  </div>
                </div>
              );
            })
          )}
        </div>
      </CollapseRegion>

      {/* Expandable Review Comments Panel */}
      <CollapseRegion open={expandedPanel === 'comments'}>
        <div className="prb-panel">
          {reviewComments.length === 0 ? (
            <div className="ssx-empty-box">
              <span>此 PR 暂无行级 Review 评论</span>
            </div>
          ) : (
            reviewComments.map((comment) => {
              const isAddressing = addressingCommentId === comment.id;
              const loc = comment.line ? `${comment.path}:${comment.line}` : comment.path;

              return (
                <div key={comment.id} className="prb-comment-card">
                  <div className="prb-comment-head">
                    <div className="prb-comment-meta">
                      <span className="prb-comment-author">@{comment.author}</span>
                      <button
                        type="button"
                        className="prb-file-badge"
                        title={`跳转到 ${loc}`}
                        onClick={() => onJumpToFileLine?.(comment.path, comment.line)}
                      >
                        <FileCode size={11} strokeWidth={1.7} trigger="none" />
                        <span>{loc}</span>
                      </button>
                      {comment.resolved && (
                        <span className="ssx-pill ok">
                          <CircleDot size={10} strokeWidth={1.8} trigger="none" />
                          <span>已解决</span>
                        </span>
                      )}
                    </div>

                    <div className="prb-check-actions">
                      {comment.url && onOpenUrl && (
                        <button
                          type="button"
                          className="btn ghost xs"
                          onClick={() => onOpenUrl(comment.url as string)}
                          title="在系统浏览器中查看评论"
                        >
                          <ArrowUpRight size={11} strokeWidth={1.7} trigger="none" />
                        </button>
                      )}
                      {onAddressReviewComment && (
                        <button
                          type="button"
                          className="btn secondary xs"
                          disabled={Boolean(addressingCommentId)}
                          onClick={() => void onAddressReviewComment(comment)}
                        >
                          {isAddressing ? (
                            <LoaderCircle
                              size={11}
                              strokeWidth={1.8}
                              trigger="none"
                              className="nqr-spin"
                            />
                          ) : (
                            <Send size={11} strokeWidth={1.7} trigger="none" />
                          )}
                          <span>{isAddressing ? '派发中…' : '派给 Agent 处理'}</span>
                        </button>
                      )}
                    </div>
                  </div>

                  <div className="prb-comment-body">{comment.body}</div>
                </div>
              );
            })
          )}
        </div>
      </CollapseRegion>

      {error && (
        <div className="prb-panel">
          <div className="prb-check-row fail">
            <div className="prb-check-left">
              <CircleAlert size={13} strokeWidth={1.8} color="var(--danger-ink)" trigger="none" />
              <span className="prb-error-text">{error}</span>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

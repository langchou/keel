import { useMemo, useState } from 'react';
import {
  Bot,
  ChevronDown,
  ChevronUp,
  CircleAlert,
  CircleCheck,
  Eye,
  EyeOff,
  FileCode,
  LoaderCircle,
  RotateCcw,
  Send,
  ShieldSearch,
  Sparkles,
  X,
} from 'kubai-icons-react/line';
import { CollapseRegion } from './motion/CollapseRegion';
import '../styles/nqr-orca.css';

export type AiReviewSeverity = 'P0' | 'P1' | 'P2';

export interface AiReviewFinding {
  id: string;
  reportId: string;
  threadId: string;
  file: string;
  line?: number | null;
  severity: AiReviewSeverity;
  title: string;
  summary: string;
  suggestion?: string | null;
  codeSnippet?: string | null;
  dismissed: boolean;
  createdAt: string;
}

export interface AiSelfReviewReport {
  id: string;
  threadId: string;
  scope: string;
  engine?: string | null;
  summary: string;
  reviewedFiles: number;
  findings: AiReviewFinding[];
  createdAt: string;
}

export interface TurnScopeOption {
  id: string;
  label: string;
  scope: 'working' | 'turn' | 'branch' | string;
  checkpointRef?: string | null;
  turnNumber?: number | null;
  detail?: string | null;
}

export interface AiReviewFindingsStripProps {
  report?: AiSelfReviewReport | null;
  findings?: AiReviewFinding[];
  scopeOptions?: TurnScopeOption[];
  selectedScopeId?: string;
  onSelectScope?: (option: TurnScopeOption) => void;
  running?: boolean;
  fixingFindingId?: string | null;
  error?: string | null;
  onRunSelfReview?: (scopeOption?: TurnScopeOption) => Promise<void> | void;
  onJumpToFileLine?: (file: string, line?: number | null) => void;
  onFixFinding?: (finding: AiReviewFinding) => Promise<void> | void;
  onDismissFinding?: (findingId: string, dismissed?: boolean) => Promise<void> | void;
  className?: string;
}

const SEVERITY_ORDER: Record<AiReviewSeverity, number> = {
  P0: 0,
  P1: 1,
  P2: 2,
};

const SEVERITY_LABEL: Record<AiReviewSeverity, string> = {
  P0: 'P0 阻断',
  P1: 'P1 重要',
  P2: 'P2 建议',
};

function severityKey(sev: AiReviewSeverity): 'p0' | 'p1' | 'p2' {
  if (sev === 'P0') return 'p0';
  if (sev === 'P1') return 'p1';
  return 'p2';
}

export function AiReviewFindingsStrip({
  report = null,
  findings,
  scopeOptions = [],
  selectedScopeId,
  onSelectScope,
  running = false,
  fixingFindingId = null,
  error = null,
  onRunSelfReview,
  onJumpToFileLine,
  onFixFinding,
  onDismissFinding,
  className,
}: AiReviewFindingsStripProps) {
  const [expanded, setExpanded] = useState(true);
  const [severityFilter, setSeverityFilter] = useState<'all' | AiReviewSeverity>('all');
  const [showDismissed, setShowDismissed] = useState(false);

  const allFindings = useMemo(
    () => (findings !== undefined ? findings : report?.findings ?? []),
    [findings, report?.findings],
  );

  const selectedScope = useMemo(() => {
    if (scopeOptions.length === 0) return undefined;
    if (selectedScopeId) {
      return scopeOptions.find((o) => o.id === selectedScopeId) ?? scopeOptions[0];
    }
    return scopeOptions[0];
  }, [scopeOptions, selectedScopeId]);

  const { activeFindings, dismissedCount, counts } = useMemo(() => {
    const active: AiReviewFinding[] = [];
    let dismissed = 0;
    const tally: Record<AiReviewSeverity, number> = { P0: 0, P1: 0, P2: 0 };

    for (const f of allFindings) {
      if (f.dismissed) {
        dismissed += 1;
      } else {
        active.push(f);
        if (f.severity === 'P0' || f.severity === 'P1' || f.severity === 'P2') {
          tally[f.severity] += 1;
        }
      }
    }
    return { activeFindings: active, dismissedCount: dismissed, counts: tally };
  }, [allFindings]);

  const visibleFindings = useMemo(() => {
    const pool = showDismissed ? allFindings : activeFindings;
    const filtered =
      severityFilter === 'all' ? pool : pool.filter((f) => f.severity === severityFilter);
    return [...filtered].sort((a, b) => {
      if (a.dismissed !== b.dismissed) return a.dismissed ? 1 : -1;
      return (SEVERITY_ORDER[a.severity] ?? 9) - (SEVERITY_ORDER[b.severity] ?? 9);
    });
  }, [activeFindings, allFindings, severityFilter, showDismissed]);

  const hasContent = Boolean(report || allFindings.length > 0 || error);

  const toggleSeverityFilter = (sev: AiReviewSeverity) => {
    setSeverityFilter((prev) => (prev === sev ? 'all' : sev));
    setExpanded(true);
  };

  return (
    <div className={`arf-shell ${className ?? ''}`}>
      {/* Header Bar */}
      <div className="arf-header">
        <div className="arf-header-left">
          <span className="arf-brand-pill">
            <span className="arf-brand-icon" aria-hidden="true">
              <ShieldSearch size={12} strokeWidth={1.8} trigger="none" />
            </span>
            <span>AI 自审</span>
          </span>

          {scopeOptions.length > 0 && (
            <div className="ssx-repo-select-wrap">
              <select
                className="arf-scope-select"
                aria-label="审查范围"
                value={selectedScope?.id ?? ''}
                onChange={(e) => {
                  const found = scopeOptions.find((o) => o.id === e.target.value);
                  if (found) onSelectScope?.(found);
                }}
              >
                {scopeOptions.map((opt) => (
                  <option key={opt.id} value={opt.id}>
                    {opt.label}
                  </option>
                ))}
              </select>
              <span className="ssx-select-chev" aria-hidden="true">
                <ChevronDown size={11} strokeWidth={1.8} trigger="none" />
              </span>
            </div>
          )}

          {/* Severity Tally Pills */}
          {(['P0', 'P1', 'P2'] as const).map((sev) => {
            const count = counts[sev];
            const active = severityFilter === sev;
            return (
              <button
                key={sev}
                type="button"
                className={`arf-sev-pill ${severityKey(sev)} ${active ? 'active' : ''} ${
                  count === 0 ? 'zero' : ''
                }`}
                onClick={() => toggleSeverityFilter(sev)}
                title={`按 ${SEVERITY_LABEL[sev]} 筛选`}
              >
                <span>{sev}</span>
                <span>{count}</span>
              </button>
            );
          })}
        </div>

        <div className="arf-header-right">
          {dismissedCount > 0 && (
            <button
              type="button"
              className="btn ghost xs"
              onClick={() => setShowDismissed((v) => !v)}
              title={showDismissed ? '隐藏已忽略问题' : '显示已忽略问题'}
            >
              {showDismissed ? (
                <EyeOff size={11} strokeWidth={1.7} trigger="none" />
              ) : (
                <Eye size={11} strokeWidth={1.7} trigger="none" />
              )}
              <span className="nqr-num">已忽略 {dismissedCount}</span>
            </button>
          )}

          {onRunSelfReview && (
            <button
              type="button"
              className="btn secondary xs"
              disabled={running}
              onClick={() => void onRunSelfReview(selectedScope)}
            >
              {running ? (
                <LoaderCircle size={12} strokeWidth={1.8} trigger="none" className="nqr-spin" />
              ) : (
                <Sparkles size={12} strokeWidth={1.7} trigger="none" />
              )}
              <span>{running ? '独立自审中…' : '独立 AI 自审'}</span>
            </button>
          )}

          {hasContent && (
            <button
              type="button"
              className="paa-note-act-btn"
              onClick={() => setExpanded((v) => !v)}
              aria-expanded={expanded}
              aria-label={expanded ? '收起自审结果' : '展开自审结果'}
            >
              {expanded ? (
                <ChevronUp size={13} strokeWidth={1.8} trigger="none" />
              ) : (
                <ChevronDown size={13} strokeWidth={1.8} trigger="none" />
              )}
            </button>
          )}
        </div>
      </div>

      {/* Findings / Summary / Error body */}
      <CollapseRegion open={hasContent && expanded}>
        <div className="arf-list-wrap">
          {error && (
            <div className="prb-check-row fail" role="alert">
              <div className="prb-check-left">
                <CircleAlert size={13} strokeWidth={1.8} color="var(--danger-ink)" trigger="none" />
                <span className="prb-error-text">{error}</span>
              </div>
              {onRunSelfReview && (
                <button
                  type="button"
                  className="btn ghost xs"
                  disabled={running}
                  onClick={() => void onRunSelfReview(selectedScope)}
                >
                  重试
                </button>
              )}
            </div>
          )}

          {report && (
            <div
              className={`arf-report-summary ${activeFindings.length === 0 ? 'clean' : ''}`}
            >
              <div className="arf-finding-title-row">
                {activeFindings.length === 0 ? (
                  <CircleCheck size={13} strokeWidth={1.8} trigger="none" />
                ) : (
                  <Bot size={13} strokeWidth={1.7} trigger="none" />
                )}
                <span>
                  {report.summary ||
                    (activeFindings.length === 0
                      ? `独立上下文审查通过，已检查 ${report.reviewedFiles} 个文件，未发现待处理问题。`
                      : `已检查 ${report.reviewedFiles} 个文件，发现 ${activeFindings.length} 项待关注问题。`)}
                </span>
              </div>
              <span className="ssx-pill nqr-num">
                {report.reviewedFiles} 个文件{report.engine ? ` · ${report.engine}` : ''}
              </span>
            </div>
          )}

          {visibleFindings.length === 0 && activeFindings.length > 0 && (
            <div className="ssx-empty-box">
              <span>当前筛选条件下没有 {severityFilter} 级别问题</span>
              <button
                type="button"
                className="link-btn"
                onClick={() => setSeverityFilter('all')}
              >
                查看全部 {activeFindings.length} 条问题
              </button>
            </div>
          )}

          {visibleFindings.map((finding) => {
            const sevCls = severityKey(finding.severity);
            const loc = finding.line ? `${finding.file}:${finding.line}` : finding.file;
            const isFixing = fixingFindingId === finding.id;

            return (
              <article
                key={finding.id}
                className={`arf-finding-card ${sevCls} ${finding.dismissed ? 'dismissed' : ''}`}
              >
                <div className="arf-finding-head">
                  <div className="arf-finding-title-row">
                    <span className={`arf-sev-stripe ${sevCls}`} aria-hidden="true" />
                    <span className="arf-bot-tag">
                      <Bot size={11} strokeWidth={1.7} trigger="none" />
                      <span>AI 自审</span>
                    </span>
                    <span className={`arf-sev-pill ${sevCls}`}>
                      {SEVERITY_LABEL[finding.severity]}
                    </span>
                    <span className="arf-finding-title">{finding.title}</span>
                  </div>

                  <button
                    type="button"
                    className="prb-file-badge"
                    onClick={() => onJumpToFileLine?.(finding.file, finding.line)}
                    title={`定位到 ${loc}`}
                  >
                    <FileCode size={11} strokeWidth={1.7} trigger="none" />
                    <span>{loc}</span>
                  </button>
                </div>

                <p className="arf-finding-summary">{finding.summary}</p>

                {finding.suggestion && finding.suggestion.trim().length > 0 && (
                  <div className="arf-suggestion-box">
                    <span className="arf-suggestion-label">修改建议</span>
                    <span className="arf-suggestion-text">{finding.suggestion}</span>
                  </div>
                )}

                {finding.codeSnippet && finding.codeSnippet.trim().length > 0 && (
                  <pre className="arf-code-snippet">{finding.codeSnippet}</pre>
                )}

                <div className="arf-finding-foot">
                  <span className="paa-editor-hint">
                    {finding.dismissed ? '已忽略此条建议' : '来源：独立上下文只读审查'}
                  </span>

                  <div className="arf-finding-actions">
                    {onDismissFinding && (
                      <button
                        type="button"
                        className="btn ghost xs"
                        onClick={() => void onDismissFinding(finding.id, !finding.dismissed)}
                      >
                        {finding.dismissed ? (
                          <>
                            <RotateCcw size={11} strokeWidth={1.7} trigger="none" />
                            <span>恢复</span>
                          </>
                        ) : (
                          <>
                            <X size={11} strokeWidth={1.8} trigger="none" />
                            <span>忽略</span>
                          </>
                        )}
                      </button>
                    )}

                    {!finding.dismissed && onFixFinding && (
                      <button
                        type="button"
                        className="btn primary xs"
                        disabled={Boolean(fixingFindingId)}
                        onClick={() => void onFixFinding(finding)}
                      >
                        {isFixing ? (
                          <LoaderCircle
                            size={11}
                            strokeWidth={1.8}
                            trigger="none"
                            className="nqr-spin"
                          />
                        ) : (
                          <Send size={11} strokeWidth={1.7} trigger="none" />
                        )}
                        <span>{isFixing ? '派发修复中…' : '派给当前线程修复'}</span>
                      </button>
                    )}
                  </div>
                </div>
              </article>
            );
          })}
        </div>
      </CollapseRegion>
    </div>
  );
}

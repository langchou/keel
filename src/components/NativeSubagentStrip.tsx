import React, { useCallback, useMemo, useState } from 'react';
import {
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CircleStop,
  Clock,
  LoaderCircle,
} from 'lucide-react';
import { EntityMonogram } from './EntityMonogram';
import '../styles/task-swarm-orca.css';

export interface NativeSubagentRun {
  id: string;
  role: string;
  slug?: string;
  title?: string;
  typeName?: string;
  model?: string;
  status: 'running' | 'done' | 'failed' | 'waiting' | string;
  promptPreview?: string;
  resultPreview?: string;
  elapsedLabel?: string;
}

export interface NativeSubagentStripProps {
  runs: NativeSubagentRun[];
  onSelectRun?: (run: NativeSubagentRun) => void;
}

type NormalizedSubagentStatus = 'running' | 'waiting' | 'done' | 'failed' | 'cancelled' | 'neutral';

function normalizeSubagentStatus(raw: string): {
  tone: NormalizedSubagentStatus;
  label: string;
} {
  const s = (raw || '').trim().toLowerCase();
  if (s === 'running' || s === 'in_progress' || s === 'working' || s === 'active') {
    return { tone: 'running', label: '执行中' };
  }
  if (s === 'waiting' || s === 'pending' || s === 'queued') {
    return { tone: 'waiting', label: '等待中' };
  }
  if (s === 'done' || s === 'completed' || s === 'success') {
    return { tone: 'done', label: '已完成' };
  }
  if (s === 'failed' || s === 'error') {
    return { tone: 'failed', label: '失败' };
  }
  if (s === 'cancelled' || s === 'canceled' || s === 'stopped') {
    return { tone: 'cancelled', label: '已取消' };
  }
  return { tone: 'neutral', label: raw || '未知' };
}

function compactSingleLine(text?: string): string {
  if (!text) return '';
  return text.replace(/\s+/g, ' ').trim();
}

/**
 * Slim single-row list for native engine tool-call subagents (zero `.nsub-grid` 2-column card walls).
 */
export const NativeSubagentStrip = React.memo(function NativeSubagentStrip({
  runs,
  onSelectRun,
}: NativeSubagentStripProps) {
  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});

  const toggleExpand = useCallback((id: string) => {
    setExpandedIds((prev) => ({ ...prev, [id]: !prev[id] }));
  }, []);

  const visibleRuns = useMemo(() => runs, [runs]);

  if (visibleRuns.length === 0) {
    return null;
  }

  return (
    <section className="nsub-slim-list" aria-label="子任务调用">
      {visibleRuns.map((run) => {
        const { tone, label } = normalizeSubagentStatus(run.status);
        const isExpanded = Boolean(expandedIds[run.id]);
        const previewText =
          tone === 'done' || tone === 'failed'
            ? compactSingleLine(run.resultPreview) || compactSingleLine(run.promptPreview)
            : compactSingleLine(run.promptPreview) || compactSingleLine(run.resultPreview);
        const title = run.title || run.role || run.slug || '子任务';

        return (
          <div key={run.id} className={`del-slim-wrap ${tone}`}>
            <div
              className="del-slim-row"
              role="button"
              tabIndex={0}
              onClick={(e) => {
                if (typeof window !== 'undefined' && window.getSelection()?.toString()) return;
                if (onSelectRun) {
                  onSelectRun(run);
                } else if (previewText) {
                  toggleExpand(run.id);
                }
              }}
              onKeyDown={(e) => {
                if (e.target !== e.currentTarget) return;
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault();
                  if (onSelectRun) onSelectRun(run);
                  else if (previewText) toggleExpand(run.id);
                }
              }}
            >
              <button
                type="button"
                className="del-slim-chev"
                aria-expanded={isExpanded}
                disabled={!previewText}
                onClick={(e) => {
                  e.stopPropagation();
                  if (previewText) toggleExpand(run.id);
                }}
              >
                {isExpanded ? (
                  <ChevronDown size={12} strokeWidth={1.8} />
                ) : (
                  <ChevronRight size={12} strokeWidth={1.8} />
                )}
              </button>

              <EntityMonogram
                seed={run.slug || run.role || run.id}
                label={run.role || run.title || run.slug}
                size={16}
                status={
                  tone === 'running'
                    ? 'working'
                    : tone === 'done'
                      ? 'done'
                      : tone === 'failed'
                        ? 'error'
                        : 'idle'
                }
              />
              <span className="del-slim-prefix">子任务</span>
              <span className="del-slim-handle">{title}</span>
              {previewText && (
                <>
                  <span className="del-slim-dot" aria-hidden="true">·</span>
                  <span className="del-slim-title">{previewText}</span>
                </>
              )}

              <div className="del-slim-right">
                <span className={`del-slim-status ${tone}`}>
                  {tone === 'running' ? (
                    <LoaderCircle size={11} strokeWidth={1.85} className="run-icon" />
                  ) : tone === 'waiting' ? (
                    <Clock size={11} strokeWidth={1.7} />
                  ) : tone === 'done' ? (
                    <CircleCheck size={11} strokeWidth={1.7} />
                  ) : tone === 'failed' ? (
                    <CircleAlert size={11} strokeWidth={1.7} />
                  ) : tone === 'cancelled' ? (
                    <CircleStop size={11} strokeWidth={1.7} />
                  ) : null}
                  <span>
                    {label}
                    {run.elapsedLabel ? ` ${run.elapsedLabel}` : ''}
                  </span>
                </span>
                {onSelectRun && (
                  <ArrowUpRight size={12} strokeWidth={1.7} className="del-slim-arrow" />
                )}
              </div>
            </div>

            {isExpanded && previewText && (
              <div className="del-slim-preview" onClick={(e) => e.stopPropagation()}>
                {previewText}
              </div>
            )}
          </div>
        );
      })}
    </section>
  );
});

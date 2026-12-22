import React, { useId, useMemo, useState } from 'react';
import {
  ChevronDown,
  Circle,
  CircleAlert,
  CircleCheck,
  CircleMinus,
  LoaderCircle,
  X,
} from 'kubai-icons-react/line';
import { CollapseRegion } from './motion/CollapseRegion';
import '../styles/task-swarm-orca.css';

export interface TaskChecklistItem {
  content: string;
  status: 'pending' | 'in_progress' | 'completed' | 'done' | 'failed' | 'skipped' | string;
  priority?: 'high' | 'medium' | 'low' | string | null;
}

export interface TaskChecklistBarProps {
  items: TaskChecklistItem[];
  title?: string;
  defaultExpanded?: boolean;
  onDismiss?: () => void;
}

type NormalizedTaskStatus = 'done' | 'in_progress' | 'failed' | 'skipped' | 'pending';
type NormalizedPriority = 'high' | 'medium' | 'low';

function normalizeStatus(raw: string): NormalizedTaskStatus {
  const s = (raw || '').trim().toLowerCase();
  if (s === 'completed' || s === 'done') return 'done';
  if (s === 'in_progress' || s === 'in-progress' || s === 'running' || s === 'working' || s === 'active') {
    return 'in_progress';
  }
  if (s === 'failed' || s === 'error') return 'failed';
  if (s === 'skipped' || s === 'cancelled' || s === 'canceled') return 'skipped';
  return 'pending';
}

function normalizePriority(raw?: string | null): { level: NormalizedPriority; label: string } | null {
  const p = (raw || '').trim().toLowerCase();
  if (p === 'high' || p === 'p0' || p === 'p1') return { level: 'high', label: '高优先级' };
  if (p === 'medium' || p === 'normal' || p === 'p2') return { level: 'medium', label: '中优先级' };
  if (p === 'low' || p === 'p3') return { level: 'low', label: '低优先级' };
  return null;
}

function statusLabel(status: NormalizedTaskStatus): string {
  switch (status) {
    case 'done':
      return '已完成';
    case 'in_progress':
      return '进行中';
    case 'failed':
      return '失败';
    case 'skipped':
      return '已跳过';
    default:
      return '待执行';
  }
}

function TaskStepIcon({ status }: { status: NormalizedTaskStatus }) {
  if (status === 'done') {
    return <CircleCheck size={14} strokeWidth={1.75} trigger="none" />;
  }
  if (status === 'in_progress') {
    return <LoaderCircle size={14} strokeWidth={1.85} trigger="none" className="tcb-spin" />;
  }
  if (status === 'failed') {
    return <CircleAlert size={14} strokeWidth={1.75} trigger="none" />;
  }
  if (status === 'skipped') {
    return <CircleMinus size={14} strokeWidth={1.6} trigger="none" />;
  }
  return <Circle size={13} strokeWidth={1.6} trigger="none" />;
}

export const TaskChecklistBar = React.memo(function TaskChecklistBar({
  items,
  title,
  defaultExpanded = false,
  onDismiss,
}: TaskChecklistBarProps) {
  const [expanded, setExpanded] = useState(defaultExpanded);
  const listId = useId();

  const summary = useMemo(() => {
    const normalized = items.map((item) => ({
      item,
      status: normalizeStatus(item.status),
      priority: normalizePriority(item.priority),
    }));

    const total = normalized.length;
    let doneCount = 0;
    let skippedCount = 0;
    let failedCount = 0;
    const activeItems: typeof normalized = [];
    let firstFailed: (typeof normalized)[number] | null = null;
    let firstPending: (typeof normalized)[number] | null = null;

    for (const entry of normalized) {
      if (entry.status === 'done') doneCount += 1;
      else if (entry.status === 'skipped') skippedCount += 1;
      else if (entry.status === 'failed') {
        failedCount += 1;
        if (!firstFailed) firstFailed = entry;
      } else if (entry.status === 'in_progress') {
        activeItems.push(entry);
      } else if (!firstPending) {
        firstPending = entry;
      }
    }

    const allDone = total > 0 && doneCount + skippedCount === total && failedCount === 0;
    const donePct = total > 0 ? Math.round((doneCount / total) * 100) : 0;
    const settledPct = total > 0 ? Math.round(((doneCount + skippedCount) / total) * 100) : 0;

    let tone: 'active' | 'done' | 'failed' | 'idle' = 'idle';
    if (activeItems.length > 0) tone = 'active';
    else if (failedCount > 0) tone = 'failed';
    else if (allDone) tone = 'done';

    let headline = title || '任务清单';
    if (activeItems.length > 0) {
      headline = activeItems[0].item.content;
    } else if (allDone) {
      headline = '全部任务已完成';
    } else if (firstFailed) {
      headline = firstFailed.item.content;
    } else if (firstPending) {
      headline = firstPending.item.content;
    }

    return {
      normalized,
      total,
      doneCount,
      skippedCount,
      failedCount,
      activeCount: activeItems.length,
      allDone,
      donePct,
      settledPct,
      tone,
      headline,
    };
  }, [items, title]);

  if (items.length === 0) {
    return null;
  }

  return (
    <section
      className={`tcb-shell tone-${summary.tone} ${expanded ? 'is-expanded' : ''}`}
      aria-label={title || '任务进度清单'}
    >
      <div className="tcb-bar">
        <button
          type="button"
          className="tcb-toggle"
          aria-expanded={expanded}
          aria-controls={listId}
          onClick={() => setExpanded((prev) => !prev)}
        >
          <span className={`tcb-status-dot tone-${summary.tone}`} aria-hidden="true">
            {summary.tone === 'active' ? (
              <LoaderCircle size={13} strokeWidth={1.9} trigger="none" className="tcb-spin" />
            ) : summary.tone === 'done' ? (
              <CircleCheck size={13} strokeWidth={1.85} trigger="none" />
            ) : summary.tone === 'failed' ? (
              <CircleAlert size={13} strokeWidth={1.85} trigger="none" />
            ) : (
              <span className="tcb-idle-ring" />
            )}
          </span>

          {title && (
            <span className="tcb-title-tag" title={title}>
              {title}
            </span>
          )}

          <span className="tcb-headline" title={summary.headline}>
            {summary.headline}
          </span>

          {summary.activeCount > 1 && (
            <span className="tcb-extra-badge mono" title={`共 ${summary.activeCount} 个步骤进行中`}>
              +{summary.activeCount - 1}
            </span>
          )}

          <span className="tcb-meta">
            <span
              className="tcb-progress-track"
              role="progressbar"
              aria-label="任务完成进度"
              aria-valuemin={0}
              aria-valuemax={summary.total}
              aria-valuenow={summary.doneCount}
            >
              {summary.settledPct > summary.donePct && (
                <span
                  className="tcb-progress-skipped"
                  style={{ width: `${summary.settledPct}%` }}
                />
              )}
              <span
                className={`tcb-progress-fill tone-${summary.tone}`}
                style={{ width: `${summary.donePct}%` }}
              />
            </span>

            <span className="tcb-counter mono">
              {summary.doneCount}/{summary.total}
            </span>

            <span className={`tcb-chevron ${expanded ? 'open' : ''}`} aria-hidden="true">
              <ChevronDown size={13} strokeWidth={1.7} trigger="none" />
            </span>
          </span>
        </button>

        {onDismiss && (
          <button
            type="button"
            className="tcb-dismiss"
            title="隐藏任务清单"
            aria-label="隐藏任务清单"
            onClick={onDismiss}
          >
            <X size={12} strokeWidth={1.7} trigger="none" />
          </button>
        )}
      </div>

      <CollapseRegion open={expanded} className="tcb-drawer">
        <ol id={listId} className="tcb-list">
          {summary.normalized.map(({ item, status, priority }, idx) => (
            <li
              key={`${idx}-${item.content.slice(0, 32)}`}
              className={`tcb-item is-${status}`}
            >
              <span
                className={`tcb-item-icon is-${status}`}
                title={statusLabel(status)}
                aria-label={statusLabel(status)}
              >
                <TaskStepIcon status={status} />
              </span>

              <span className="tcb-item-text" title={item.content}>
                {item.content}
              </span>

              {priority && (
                <span
                  className={`tcb-prio-dot prio-${priority.level}`}
                  title={priority.label}
                  aria-label={priority.label}
                />
              )}
            </li>
          ))}
        </ol>
      </CollapseRegion>
    </section>
  );
});

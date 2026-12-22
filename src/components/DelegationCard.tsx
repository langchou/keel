import React, { useMemo, useState } from 'react';
import {
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CircleStop,
  LoaderCircle,
  MessageCircleQuestion,
  Send,
} from 'lucide-react';
import { sanitizeAssistantDisplayText } from '../lib/assistantSanitize';
import { useImeGuard } from '../lib/ime';
import type { ProjectRun, StreamItem } from '../types/ipc';
import { ENGINE_META, EngineLogo } from './VendorLogo';
import '../styles/bot-todo-orca.css';

export type DelegationCardItem = Extract<StreamItem, { type: 'delegation_card' }>;

interface DelegationCardProps {
  item: DelegationCardItem;
  childThread?: ProjectRun;
  active?: boolean;
  onOpenSide: (childThreadId: string) => void;
  onOpenMain: (childThreadId: string) => void;
  onReplyQuestion: (childThreadId: string, questionId: string, answer: string) => Promise<void>;
  onCancelChild: (childThreadId: string) => void;
}

function compactSingleLine(raw?: string | null): string {
  if (!raw) return '';
  return raw.replace(/\s+/g, ' ').trim();
}

/**
 * Slim single-row (28–32px) inline citation bar for delegated subagent runs (AC-4).
 * - Clicking the row opens the corresponding child session in RightStage `子任务` tab (`Cmd/Ctrl+Click` opens in main).
 * - Clicking the leading disclosure chevron expands a compact `<= 3`-line clamped summary preview.
 */
export const DelegationCard = React.memo(function DelegationCard({
  item,
  childThread,
  active = false,
  onOpenSide,
  onOpenMain,
  onReplyQuestion,
  onCancelChild,
}: DelegationCardProps) {
  const [replyDraft, setReplyDraft] = useState('');
  const [replyBusy, setReplyBusy] = useState(false);
  const [summaryOpen, setSummaryOpen] = useState(false);
  const replyIme = useImeGuard();

  const status = item.status || childThread?.delegatedStatus || 'running';
  const isRunning = status === 'running';
  const isWaitingReply = status === 'waiting_reply';
  const isDone = status === 'done';
  const isCancelled = status === 'cancelled';
  const isFailed = status === 'failed';
  const isActiveRun = isRunning || isWaitingReply;

  const latestReplyText = useMemo(() => {
    const stream = childThread?.stream;
    if (!stream || stream.length === 0) return '';
    for (let i = stream.length - 1; i >= 0; i -= 1) {
      const entry = stream[i];
      if (entry.type === 'assistant') {
        const clean = sanitizeAssistantDisplayText(entry.text ?? '').trim();
        if (clean) return clean;
      }
    }
    return '';
  }, [childThread?.stream]);

  const cleanSlug = item.slug.replace(/^@/, '');
  const handleLabel = childThread?.delegatedAgentHandle
    ? childThread.delegatedAgentHandle.replace(/^@?/, '@')
    : `@${cleanSlug}`;
  const headlineText = useMemo(() => {
    const roleClean = item.role?.trim() ?? '';
    const sumClean = compactSingleLine(item.summary);
    if (roleClean && roleClean.replace(/^@/, '').toLowerCase() !== cleanSlug.toLowerCase()) {
      return sumClean ? `${roleClean} · ${sumClean}` : roleClean;
    }
    return sumClean || cleanSlug;
  }, [cleanSlug, item.role, item.summary]);

  const expandableText = useMemo(() => {
    if (isDone && latestReplyText) return latestReplyText;
    return item.summary?.trim() || '';
  }, [isDone, item.summary, latestReplyText]);

  const engine = item.engine || childThread?.delegatedEngine || 'AGY';
  const engineName = ENGINE_META[engine]?.name ?? engine;

  const pendingQ = childThread?.pendingQuestion ?? null;
  const questionText = item.question || pendingQ?.question || null;
  const questionId = item.questionId || pendingQ?.id || `q-${item.childThreadId}`;
  const questionOptions = pendingQ?.options ?? [];

  const totalAdd =
    typeof item.add === 'number' && item.add > 0
      ? item.add
      : childThread?.files.reduce((sum, f) => sum + f.add, 0) ?? 0;
  const totalDel =
    typeof item.del === 'number' && item.del > 0
      ? item.del
      : childThread?.files.reduce((sum, f) => sum + f.del, 0) ?? 0;
  const hasDiff = totalAdd > 0 || totalDel > 0;

  const handleReplySubmit = async (answerText: string) => {
    const clean = answerText.trim();
    if (!clean || replyBusy) return;
    setReplyBusy(true);
    try {
      await onReplyQuestion(item.childThreadId, questionId, clean);
      setReplyDraft('');
    } finally {
      setReplyBusy(false);
    }
  };

  const handleRowClick = (e: React.MouseEvent<HTMLDivElement>) => {
    if (typeof window !== 'undefined' && window.getSelection()?.toString()) return;
    if (e.metaKey || e.ctrlKey) {
      onOpenMain(item.childThreadId);
    } else {
      onOpenSide(item.childThreadId);
    }
  };

  const tooltipTitle = [
    `${handleLabel} (${engineName})`,
    item.repoName ? `仓库: ${item.repoName}` : null,
    item.branch ? `分支: ${item.branch}` : null,
    '点击在右栏「子任务」查看完整过程',
  ]
    .filter(Boolean)
    .join(' · ');

  return (
    <div
      className={`del-slim-wrap ${status} ${active ? 'selected' : ''}`}
      data-child-thread-id={item.childThreadId}
    >
      <div
        className="del-slim-row"
        role="button"
        tabIndex={0}
        title={tooltipTitle}
        aria-label={`子任务 ${handleLabel} ${headlineText}`}
        onClick={handleRowClick}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            if (e.metaKey || e.ctrlKey) onOpenMain(item.childThreadId);
            else onOpenSide(item.childThreadId);
          }
        }}
      >
        <button
          type="button"
          className="del-slim-chev"
          aria-expanded={summaryOpen}
          aria-label={summaryOpen ? '收起摘要' : '展开摘要'}
          disabled={!expandableText}
          onClick={(e) => {
            e.stopPropagation();
            if (expandableText) setSummaryOpen((v) => !v);
          }}
        >
          {summaryOpen ? (
            <ChevronDown size={12} strokeWidth={1.8} />
          ) : (
            <ChevronRight size={12} strokeWidth={1.8} />
          )}
        </button>

        <span className="del-slim-engine" aria-hidden="true">
          <EngineLogo engine={engine} size={12} />
        </span>

        <span className="del-slim-prefix">已派发</span>
        <span className="del-slim-handle mono">{handleLabel}</span>
        <span className="del-slim-dot" aria-hidden="true">·</span>
        <span className="del-slim-title">{headlineText}</span>

        <div className="del-slim-right">
          {hasDiff && (
            <span className="diffstat del-slim-diff">
              <span className="add">+{totalAdd}</span>
              <span className="del">−{totalDel}</span>
            </span>
          )}

          {isRunning ? (
            <span className="del-slim-status running">
              <LoaderCircle size={11} strokeWidth={1.85} className="run-icon" aria-hidden="true" />
              <span>执行中</span>
            </span>
          ) : isWaitingReply ? (
            <span className="del-slim-status waiting">
              <MessageCircleQuestion size={11} strokeWidth={1.7} />
              <span>待回复</span>
            </span>
          ) : isDone ? (
            <span className="del-slim-status done">
              <CircleCheck size={11} strokeWidth={1.7} />
              <span>已完成{item.elapsed ? ` ${item.elapsed}` : ''}</span>
            </span>
          ) : isCancelled ? (
            <span className="del-slim-status cancelled">
              <span>已取消</span>
            </span>
          ) : isFailed ? (
            <span className="del-slim-status failed">
              <CircleAlert size={11} strokeWidth={1.7} />
              <span>需关注</span>
            </span>
          ) : (
            <span className="del-slim-status">
              <span>{status}</span>
            </span>
          )}

          {isActiveRun && (
            <button
              type="button"
              className="del-slim-stop"
              title="停止该子任务"
              aria-label="停止该子任务"
              onClick={(e) => {
                e.stopPropagation();
                onCancelChild(item.childThreadId);
              }}
            >
              <CircleStop size={12} strokeWidth={1.6} />
            </button>
          )}

          <ArrowUpRight size={12} strokeWidth={1.7} className="del-slim-arrow" />
        </div>
      </div>

      {summaryOpen && expandableText && (
        <div
          className="del-slim-preview"
          onClick={(e) => e.stopPropagation()}
        >
          {expandableText}
        </div>
      )}

      {isWaitingReply && questionText && (
        <div
          className="del-question-box del-slim-question"
          onClick={(e) => e.stopPropagation()}
          onKeyDown={(e) => e.stopPropagation()}
        >
          <div className="del-question-head">
            <MessageCircleQuestion size={12} strokeWidth={1.7} />
            <span className="del-question-label">子任务请求确认</span>
          </div>
          <div className="del-question-text">{questionText}</div>
          {questionOptions.length > 0 && (
            <div className="del-question-options">
              {questionOptions.map((opt, idx) => (
                <button
                  key={`${questionId}-opt-${idx}`}
                  type="button"
                  className={`btn xs ${idx === 0 ? 'primary' : 'secondary'}`}
                  disabled={replyBusy}
                  onClick={() => void handleReplySubmit(opt)}
                >
                  {opt}
                </button>
              ))}
            </div>
          )}
          <div className="del-question-form">
            <input
              type="text"
              className="field-input sm del-question-input"
              value={replyDraft}
              disabled={replyBusy}
              placeholder="输入回复并回车确认…"
              onChange={(e) => setReplyDraft(e.target.value)}
              {...replyIme.compositionProps}
              onKeyDown={(e) => {
                if (replyIme.handleImeKeyDown(e)) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  void handleReplySubmit(replyDraft);
                }
              }}
            />
            <button
              type="button"
              className="btn primary xs"
              disabled={replyBusy || !replyDraft.trim()}
              onClick={() => void handleReplySubmit(replyDraft)}
            >
              <Send size={11} strokeWidth={1.7} />
              <span>{replyBusy ? '发送中' : '回复'}</span>
            </button>
          </div>
        </div>
      )}
    </div>
  );
});

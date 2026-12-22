import React, { useEffect, useMemo, useState } from 'react';
import {
  ArrowLeft,
  ArrowUp,
  EyeOff,
  LoaderCircle,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import { DEFAULT_MASCOT_BOT_PRESETS, NATIVE_MASCOT_NAME } from '../lib/mascotIpc';
import type {
  MascotApplyRequest,
  MascotBotPreset,
  MascotDashboard,
  MascotQuickBotRequest,
  MascotSuggestion,
  PermissionMode,
} from '../types/ipc';
import { AnchoredPopover } from './motion/Overlays';
import type { KeelExtSettings } from './settings/extSettings';
import {
  KeelMascotSvg,
  MascotBubbleTail,
  formatSuggestionQuestion,
  selectPendingSuggestions,
} from './KeelMascotPet';

type BubbleView = 'default' | 'bot';

type BubbleFeedback =
  | { kind: 'applied'; suggestionId: string; prevTopHistoryId: string | null }
  | { kind: 'bot'; label: string; prevTopHistoryId: string | null };

export interface MascotPopoverProps {
  open: boolean;
  dashboard: MascotDashboard | null;
  loading?: boolean;
  refreshingAi?: boolean;
  currentRepoName?: string | null;
  extSettings: KeelExtSettings;
  permissionMode: PermissionMode;
  onClose: () => void;
  onRefreshAi: (force?: boolean) => Promise<void>;
  onApplySuggestion: (req: MascotApplyRequest) => Promise<void>;
  onUndoAdaptation: (historyId: string) => Promise<void>;
  onQuickCreateBot: (req: MascotQuickBotRequest) => Promise<void>;
  onHidePet: () => Promise<void>;
  onOpenMascotChat: (initialMessage?: string) => void;
  /** Optional shared dismissed suggestion IDs managed by KeelMascotPet */
  dismissedIds?: ReadonlySet<string>;
  onDismissSuggestion?: (suggestionId: string) => void;
  onResetDismissed?: () => void;
}

const BOT_SHORT_LABELS: Record<string, string> = {
  repo_patrol: '每日巡检',
  release_guard: '发版自审',
  pr_reviewer: 'PR 审查',
  habit_digest: '效率周报',
};

function getBotChipLabel(preset: MascotBotPreset): string {
  return BOT_SHORT_LABELS[preset.id] ?? preset.name;
}

export function MascotPopover({
  open,
  dashboard,
  loading = false,
  refreshingAi = false,
  currentRepoName = null,
  extSettings: _extSettings,
  permissionMode: _permissionMode,
  onClose,
  onRefreshAi,
  onApplySuggestion,
  onUndoAdaptation,
  onQuickCreateBot,
  onHidePet,
  onOpenMascotChat,
  dismissedIds: externalDismissedIds,
  onDismissSuggestion: externalOnDismiss,
  onResetDismissed: externalOnResetDismissed,
}: MascotPopoverProps) {
  const chatIme = useImeGuard();
  const [view, setView] = useState<BubbleView>('default');
  const [activeIndex, setActiveIndex] = useState(0);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [localAnalyzing, setLocalAnalyzing] = useState(false);
  const [feedback, setFeedback] = useState<BubbleFeedback | null>(null);
  const [chatDraft, setChatDraft] = useState('');
  const [localDismissedIds, setLocalDismissedIds] = useState<Set<string>>(() => new Set());

  const effectiveDismissedIds = externalDismissedIds ?? localDismissedIds;

  // Reset transient sub-view & confirmation whenever bubble closes
  useEffect(() => {
    if (!open) {
      setView('default');
      setFeedback(null);
    }
  }, [open]);

  const pendingSuggestions = useMemo(
    () => selectPendingSuggestions(dashboard?.suggestions, effectiveDismissedIds),
    [dashboard?.suggestions, effectiveDismissedIds],
  );

  const safeIndex =
    pendingSuggestions.length > 0 ? activeIndex % pendingSuggestions.length : 0;
  const activeSuggestion = pendingSuggestions[safeIndex] ?? null;

  const botPresets = useMemo(
    () =>
      dashboard?.botPresets && dashboard.botPresets.length > 0
        ? dashboard.botPresets.slice(0, 4)
        : [...DEFAULT_MASCOT_BOT_PRESETS].slice(0, 4),
    [dashboard?.botPresets],
  );

  const normalizedRepoName = useMemo(() => {
    const clean = currentRepoName?.trim();
    if (!clean || clean === '自由空间' || clean === '__global__') return null;
    return clean;
  }, [currentRepoName]);

  const calmInsight =
    dashboard?.aiInsight?.summary?.trim() ||
    dashboard?.profile?.headlineInsight?.trim() ||
    '当前配置挺顺手的，有需要随时叫我。';

  const latestUndoableHistory = useMemo(() => {
    const first = dashboard?.recentHistory?.[0];
    return first && !first.undone ? first : null;
  }, [dashboard?.recentHistory]);

  const feedbackHistoryId = useMemo(() => {
    if (!feedback || !dashboard) return null;
    if (feedback.kind === 'applied') {
      const fromSug = dashboard.suggestions.find(
        (s) => s.id === feedback.suggestionId,
      )?.appliedHistoryId;
      if (fromSug) return fromSug;
      const fromMatch = dashboard.recentHistory.find(
        (h) => !h.undone && h.suggestionId === feedback.suggestionId,
      )?.id;
      if (fromMatch) return fromMatch;
    }
    const top = dashboard.recentHistory[0];
    if (top && !top.undone && top.id !== feedback.prevTopHistoryId) {
      return top.id;
    }
    if (feedback.kind === 'bot') {
      return (
        dashboard.recentHistory.find((h) => !h.undone && h.actionKind === 'create_bot')?.id ??
        null
      );
    }
    return null;
  }, [dashboard, feedback]);

  const isAnalyzing = refreshingAi || localAnalyzing || (loading && !dashboard);

  const handleDismiss = (suggestionId: string) => {
    if (externalOnDismiss) {
      externalOnDismiss(suggestionId);
    } else {
      setLocalDismissedIds((prev) => {
        const next = new Set(prev);
        next.add(suggestionId);
        return next;
      });
    }
    setActiveIndex(0);
  };

  const handleApply = async (sug: MascotSuggestion) => {
    if (busyKey) return;
    const prevTopHistoryId = dashboard?.recentHistory?.[0]?.id ?? null;
    setBusyKey(`apply:${sug.id}`);
    try {
      await onApplySuggestion({
        suggestionId: sug.id,
        title: sug.title,
        actionKind: sug.actionKind,
        actionPayload: sug.actionPayload,
      });
      setFeedback({
        kind: 'applied',
        suggestionId: sug.id,
        prevTopHistoryId,
      });
    } finally {
      setBusyKey(null);
    }
  };

  const handleUndo = async (historyId: string, clearFeedback = false) => {
    if (busyKey) return;
    setBusyKey(`undo:${historyId}`);
    try {
      await onUndoAdaptation(historyId);
      if (clearFeedback) {
        setFeedback(null);
      }
    } finally {
      setBusyKey(null);
    }
  };

  const handlePickBotPreset = async (preset: MascotBotPreset) => {
    if (busyKey) return;
    const prevTopHistoryId = dashboard?.recentHistory?.[0]?.id ?? null;
    const shortLabel = getBotChipLabel(preset);
    setBusyKey(`bot:${preset.id}`);
    try {
      await onQuickCreateBot({
        presetId: preset.id,
        repoName: normalizedRepoName ?? preset.defaultRepo ?? null,
        customName: null,
      });
      setView('default');
      setFeedback({
        kind: 'bot',
        label: shortLabel,
        prevTopHistoryId,
      });
    } finally {
      setBusyKey(null);
    }
  };

  const handleReanalyze = async () => {
    if (isAnalyzing || busyKey) return;
    setView('default');
    setFeedback(null);
    if (externalOnResetDismissed) {
      externalOnResetDismissed();
    } else {
      setLocalDismissedIds(new Set());
    }
    setActiveIndex(0);
    setLocalAnalyzing(true);
    try {
      await onRefreshAi(true);
    } finally {
      setLocalAnalyzing(false);
      setActiveIndex(0);
    }
  };

  const handleSubmitChat = (e: React.FormEvent) => {
    e.preventDefault();
    if (chatIme.isComposingOrRecent()) return;
    const text = chatDraft.trim();
    setChatDraft('');
    onClose();
    onOpenMascotChat(text || undefined);
  };

  return (
    <AnchoredPopover
      open={open}
      origin="bottom right"
      className="km-bubble km-bubble-dialog"
      role="dialog"
      ariaLabel="Keel 对话气泡"
      onClick={(e) => e.stopPropagation()}
    >
      {/* 1. Quiet Header */}
      <div className="km-dlg-head">
        <div className="km-dlg-ident">
          <KeelMascotSvg size={18} />
          <span className="km-dlg-name">
            {dashboard?.nativeBot?.name?.trim() || NATIVE_MASCOT_NAME}
          </span>
        </div>

        <div className="km-dlg-tools">
          <button
            type="button"
            className="km-icon-btn"
            title="隐藏挂件（可在设置中重新开启）"
            aria-label="隐藏 Keel 挂件"
            onClick={() => {
              onClose();
              void onHidePet();
            }}
          >
            <EyeOff size={13} strokeWidth={1.6} trigger="none" />
          </button>

          <button
            type="button"
            className="km-icon-btn"
            title="关闭 (Esc)"
            aria-label="关闭 Keel 气泡"
            onClick={onClose}
          >
            <X size={13} strokeWidth={1.7} trigger="none" />
          </button>
        </div>
      </div>

      {/* 2. Swappable Single-Focus Body */}
      <div className="km-dlg-body">
        {isAnalyzing ? (
          <div className="km-analyzing" role="status" aria-live="polite">
            <span className="km-pulse-dot" aria-hidden="true" />
            <span>Keel 正在看看你的使用习惯…</span>
          </div>
        ) : view === 'bot' ? (
          <div className="km-bot-view">
            <div className="km-bot-head">
              <span className="km-q-title">想建哪种专属小助手？</span>
              <button
                type="button"
                className="km-back-link"
                disabled={Boolean(busyKey)}
                onClick={() => setView('default')}
              >
                <ArrowLeft size={11} strokeWidth={1.8} trigger="none" />
                <span>返回</span>
              </button>
            </div>

            <div className="km-bot-chips">
              {botPresets.map((preset) => {
                const label = getBotChipLabel(preset);
                const isCreating = busyKey === `bot:${preset.id}`;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    className="km-bot-chip"
                    title={preset.summary}
                    disabled={Boolean(busyKey)}
                    onClick={() => void handlePickBotPreset(preset)}
                  >
                    {isCreating && (
                      <LoaderCircle
                        size={11}
                        strokeWidth={1.9}
                        className="run-icon"
                        trigger="none"
                      />
                    )}
                    <span>{label}</span>
                  </button>
                );
              })}
            </div>
          </div>
        ) : feedback ? (
          <div className="km-dlg-feedback" role="status" aria-live="polite">
            <div className="km-feedback-line">
              <span className="km-feedback-ok">
                {feedback.kind === 'bot' ? `已创建「${feedback.label}」✓` : '已生效 ✓'}
              </span>
              {feedbackHistoryId && (
                <button
                  type="button"
                  className="km-inline-undo"
                  disabled={Boolean(busyKey)}
                  onClick={() => void handleUndo(feedbackHistoryId, true)}
                >
                  {busyKey === `undo:${feedbackHistoryId}` ? '撤销中…' : '撤销'}
                </button>
              )}
              {pendingSuggestions.length > 0 && (
                <button
                  type="button"
                  className="km-next-link"
                  disabled={Boolean(busyKey)}
                  onClick={() => {
                    setFeedback(null);
                    setActiveIndex(0);
                  }}
                >
                  下一条
                </button>
              )}
            </div>
          </div>
        ) : activeSuggestion ? (
          <div className="km-sug-single">
            <p className="km-q-title">{formatSuggestionQuestion(activeSuggestion.title)}</p>
            {activeSuggestion.summary && (
              <p className="km-q-desc" title={activeSuggestion.summary}>
                {activeSuggestion.summary}
              </p>
            )}
            <div className="km-q-actions">
              <button
                type="button"
                className="km-btn-accept"
                disabled={Boolean(busyKey)}
                onClick={() => void handleApply(activeSuggestion)}
              >
                {busyKey === `apply:${activeSuggestion.id}` && (
                  <LoaderCircle size={11} strokeWidth={2} className="run-icon" trigger="none" />
                )}
                <span>好的，应用</span>
              </button>

              {pendingSuggestions.length > 1 && (
                <button
                  type="button"
                  className="km-btn-skip"
                  disabled={Boolean(busyKey)}
                  title={`查看下一条建议 (${safeIndex + 1}/${pendingSuggestions.length})`}
                  onClick={() =>
                    setActiveIndex((prev) => (prev + 1) % pendingSuggestions.length)
                  }
                >
                  换一条
                </button>
              )}

              <button
                type="button"
                className="km-btn-skip"
                disabled={Boolean(busyKey)}
                onClick={() => handleDismiss(activeSuggestion.id)}
              >
                先不用
              </button>
            </div>
          </div>
        ) : (
          <div className="km-calm-view">
            <p className="km-calm-text" title={calmInsight}>
              {calmInsight}
            </p>
            {latestUndoableHistory && (
              <div className="km-last-change">
                <span className="km-last-change-text" title={latestUndoableHistory.title}>
                  上次已改「{latestUndoableHistory.title}」
                </span>
                <span className="km-dot-sep" aria-hidden="true">
                  ·
                </span>
                <button
                  type="button"
                  className="km-inline-undo"
                  disabled={Boolean(busyKey)}
                  onClick={() => void handleUndo(latestUndoableHistory.id)}
                >
                  {busyKey === `undo:${latestUndoableHistory.id}` ? '撤销中…' : '撤销'}
                </button>
              </div>
            )}
          </div>
        )}
      </div>

      {/* 3. Ultra-Light Action Row */}
      <div className="km-dlg-links">
        <button
          type="button"
          className={`km-quiet-link ${view === 'bot' ? 'active' : ''}`}
          disabled={isAnalyzing || Boolean(busyKey)}
          onClick={() => {
            setFeedback(null);
            setView((prev) => (prev === 'bot' ? 'default' : 'bot'));
          }}
        >
          建个 Bot
        </button>
        <span className="km-dot-sep" aria-hidden="true">
          ·
        </span>
        <button
          type="button"
          className="km-quiet-link"
          disabled={isAnalyzing || Boolean(busyKey)}
          onClick={() => void handleReanalyze()}
        >
          重新分析
        </button>
        <span className="km-dot-sep" aria-hidden="true">
          ·
        </span>
        <button
          type="button"
          className="km-quiet-link"
          onClick={() => {
            const text = chatDraft.trim();
            setChatDraft('');
            onClose();
            onOpenMascotChat(text || undefined);
          }}
        >
          进入对话
        </button>
      </div>

      {/* 4. Minimal 1-Line Whisper Chat Footer */}
      <form className="km-dlg-foot" onSubmit={handleSubmitChat}>
        <div className="km-whisper-bar">
          <input
            type="text"
            className="km-whisper-input"
            value={chatDraft}
            {...chatIme.compositionProps}
            onKeyDown={chatIme.handleImeKeyDown}
            onChange={(e) => setChatDraft(e.target.value)}
            placeholder="跟 Keel 说一句…"
            aria-label="跟 Keel 说一句"
          />
          <button
            type="submit"
            className={`km-whisper-send ${chatDraft.trim() ? 'has-text' : ''}`}
            title="发送给 Keel (@keel)"
            aria-label="发送给 Keel"
          >
            <ArrowUp size={13} strokeWidth={2} trigger="none" />
          </button>
        </div>
      </form>

      <MascotBubbleTail />
    </AnchoredPopover>
  );
}

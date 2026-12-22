import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import {
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  CircleCheck,
  LoaderCircle,
  MessageCircleQuestion,
  Pencil,
  Send,
  Sparkles,
} from 'kubai-icons-react/line';
import { AnimatePresence, m } from 'motion/react';
import { useImeGuard } from '../lib/ime';
import { FAST_EXIT, THREAD_TRANSITION } from '../lib/motion';
import { MarkdownContent } from './MarkdownContent';
import '../styles/nqr-orca.css';

export interface StructuredQuestionOption {
  id?: string;
  label: string;
  description?: string | null;
  recommended?: boolean;
}

export interface StructuredQuestionItem {
  id: string;
  question: string;
  description?: string | null;
  multiSelect?: boolean;
  allowFreeText?: boolean;
  required?: boolean;
  options: StructuredQuestionOption[];
}

export interface StructuredQuestionAnswer {
  questionId: string;
  selectedOptions: string[];
  freeText?: string | null;
}

export interface StructuredQuestionSet {
  id: string;
  threadId: string;
  title: string;
  contextMarkdown?: string | null;
  questions: StructuredQuestionItem[];
  answers?: StructuredQuestionAnswer[] | null;
  status: 'pending' | 'answered' | 'dismissed' | 'cancelled' | string;
  createdAt: string;
  answeredAt?: string | null;
  deliveredInTurn?: boolean;
  todoId?: string | null;
  surface?: 'chat_dock' | 'todo_sidebar' | string;
}

export interface AskQuestionsCardProps {
  questionSet: StructuredQuestionSet;
  /** `'dock'` renders compactly inside the Composer slot strictly one question at a time. */
  variant?: 'card' | 'dock';
  /** 1-based position when multiple pending question sets are queued. */
  queueIndex?: number;
  queueTotal?: number;
  submitting?: boolean;
  onSubmitAnswers: (
    questionSetId: string,
    answers: StructuredQuestionAnswer[],
  ) => Promise<void> | void;
  /** Optional minimize callback (dock mode) to reveal normal freeform chat input. */
  onMinimize?: () => void;
  onOpenFile?: (localPath: string) => void;
  onOpenUrl?: (url: string) => void;
  className?: string;
}

interface DraftAnswerState {
  selectedOptions: string[];
  freeText: string;
}

interface PersistedQuestionDraftSnapshot {
  drafts: Record<string, DraftAnswerState>;
  stepIndex: number;
}

// Preserves in-progress multi-step answers across view/thread switches and minimize/expand toggles.
const inProgressQuestionDrafts = new Map<string, PersistedQuestionDraftSnapshot>();

export function getQuestionSetDraftProgress(questionSet: StructuredQuestionSet): {
  stepIndex: number;
  answeredCount: number;
  total: number;
} {
  const questions = questionSet.questions ?? [];
  const saved = inProgressQuestionDrafts.get(questionSet.id);
  const total = questions.length;
  if (!saved || total === 0) {
    return { stepIndex: 0, answeredCount: 0, total };
  }
  let answeredCount = 0;
  for (const q of questions) {
    const d = saved.drafts[q.id];
    if (d && (d.selectedOptions.length > 0 || d.freeText.trim().length > 0)) {
      answeredCount += 1;
    }
  }
  const stepIndex = Math.min(Math.max(saved.stepIndex, 0), Math.max(0, total - 1));
  return { stepIndex, answeredCount, total };
}

const RECOMMENDED_PREFIX_RE = /^\s*(?:\(recommended\)|\[recommended\]|recommended:|（推荐）|\(推荐\)|【推荐】)\s*/i;
const RECOMMENDED_SUFFIX_RE = /\s*(?:\(recommended\)|\[recommended\]|（推荐）|\(推荐\)|【推荐】)\s*$/i;
const AUTO_ADVANCE_DELAY_MS = 160;

function getOptionValue(opt: StructuredQuestionOption): string {
  return opt.id && opt.id.trim().length > 0 ? opt.id : opt.label;
}

function isOptionRecommended(opt: StructuredQuestionOption): boolean {
  if (opt.recommended) return true;
  return RECOMMENDED_PREFIX_RE.test(opt.label) || RECOMMENDED_SUFFIX_RE.test(opt.label);
}

function displayOptionLabel(opt: StructuredQuestionOption): string {
  const cleaned = opt.label
    .replace(RECOMMENDED_PREFIX_RE, '')
    .replace(RECOMMENDED_SUFFIX_RE, '')
    .trim();
  return cleaned.length > 0 ? cleaned : opt.label.trim();
}

function truncateText(text: string, maxChars: number): string {
  const trimmed = text.trim();
  if (trimmed.length <= maxChars) return trimmed;
  return `${trimmed.slice(0, maxChars - 1)}…`;
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  return target.isContentEditable;
}

function formatAnsweredTime(iso?: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function buildInitialDrafts(questionSet: StructuredQuestionSet): Record<string, DraftAnswerState> {
  const saved = inProgressQuestionDrafts.get(questionSet.id);
  const init: Record<string, DraftAnswerState> = {};
  for (const q of questionSet.questions ?? []) {
    const fromSaved = saved?.drafts[q.id];
    if (fromSaved) {
      init[q.id] = {
        selectedOptions: [...fromSaved.selectedOptions],
        freeText: fromSaved.freeText,
      };
      continue;
    }
    const existing = questionSet.answers?.find((a) => a.questionId === q.id);
    init[q.id] = {
      selectedOptions: existing?.selectedOptions ? [...existing.selectedOptions] : [],
      freeText: existing?.freeText ?? '',
    };
  }
  return init;
}

function buildInitialStepIndex(questionSet: StructuredQuestionSet): number {
  const total = questionSet.questions?.length ?? 0;
  if (total <= 1) return 0;
  const saved = inProgressQuestionDrafts.get(questionSet.id);
  if (!saved) return 0;
  return Math.min(Math.max(saved.stepIndex, 0), total - 1);
}

export function AskQuestionsCard({
  questionSet,
  variant = 'card',
  queueIndex = 0,
  queueTotal = 1,
  submitting = false,
  onSubmitAnswers,
  onMinimize,
  onOpenFile,
  onOpenUrl,
  className,
}: AskQuestionsCardProps) {
  const freeTextIme = useImeGuard();
  const isDock = variant === 'dock';
  const isAnswered = questionSet.status === 'answered';
  const isPending =
    questionSet.status === 'pending' ||
    (!isAnswered && questionSet.status !== 'dismissed' && questionSet.status !== 'cancelled');
  const questions = questionSet.questions ?? [];
  // In Composer dock mode, ALWAYS step strictly one question at a time when > 1 question.
  const isSteppedMode = isDock ? questions.length > 1 : questions.length > 4;
  const isSingleQuickPick = questions.length === 1 && !questions[0]?.multiSelect;

  const cardRef = useRef<HTMLDivElement | null>(null);
  const submittingRef = useRef(false);
  const autoAdvanceTimerRef = useRef<number | null>(null);

  const [stepIndex, setStepIndex] = useState<number>(() => buildInitialStepIndex(questionSet));
  const [stepDirection, setStepDirection] = useState<1 | -1>(1);
  const [expandAllSteps, setExpandAllSteps] = useState(!isSteppedMode);
  const [contextExpanded, setContextExpanded] = useState(false);
  const [focusedQuestionId, setFocusedQuestionId] = useState<string | null>(
    () => questions[buildInitialStepIndex(questionSet)]?.id ?? questions[0]?.id ?? null,
  );
  const [localBusy, setLocalBusy] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);

  const [drafts, setDrafts] = useState<Record<string, DraftAnswerState>>(() =>
    buildInitialDrafts(questionSet),
  );

  const clearAutoAdvanceTimer = useCallback(() => {
    if (autoAdvanceTimerRef.current !== null) {
      window.clearTimeout(autoAdvanceTimerRef.current);
      autoAdvanceTimerRef.current = null;
    }
  }, []);

  useEffect(() => {
    return () => {
      clearAutoAdvanceTimer();
    };
  }, [clearAutoAdvanceTimer]);

  // Reset/restore when active questionSet changes
  const prevQuestionSetIdRef = useRef<string>(questionSet.id);
  useEffect(() => {
    if (prevQuestionSetIdRef.current === questionSet.id && !isAnswered) {
      return;
    }
    prevQuestionSetIdRef.current = questionSet.id;
    clearAutoAdvanceTimer();
    const nextDrafts = buildInitialDrafts(questionSet);
    const nextStep = buildInitialStepIndex(questionSet);
    const nextQuestions = questionSet.questions ?? [];
    setDrafts(nextDrafts);
    setStepIndex(nextStep);
    setStepDirection(1);
    setExpandAllSteps(isDock ? false : nextQuestions.length <= 4);
    setContextExpanded(false);
    setFocusedQuestionId(nextQuestions[nextStep]?.id ?? nextQuestions[0]?.id ?? null);
    setSubmitError(null);
  }, [clearAutoAdvanceTimer, isAnswered, isDock, questionSet]);

  // Persist in-progress drafts & step position for pending question sets
  useEffect(() => {
    if (!isPending) return;
    inProgressQuestionDrafts.set(questionSet.id, {
      drafts,
      stepIndex,
    });
  }, [drafts, isPending, questionSet.id, stepIndex]);

  const busy = submitting || localBusy;

  const getDraft = useCallback(
    (questionId: string, source: Record<string, DraftAnswerState> = drafts): DraftAnswerState =>
      source[questionId] ?? { selectedOptions: [], freeText: '' },
    [drafts],
  );

  const isQuestionAnsweredIn = useCallback(
    (q: StructuredQuestionItem, source: Record<string, DraftAnswerState> = drafts): boolean => {
      const d = getDraft(q.id, source);
      return d.selectedOptions.length > 0 || d.freeText.trim().length > 0;
    },
    [drafts, getDraft],
  );

  const countMissingRequired = useCallback(
    (source: Record<string, DraftAnswerState> = drafts): number => {
      let missing = 0;
      for (const q of questions) {
        const required = q.required !== false;
        if (required && !isQuestionAnsweredIn(q, source)) {
          missing += 1;
        }
      }
      return missing;
    },
    [drafts, isQuestionAnsweredIn, questions],
  );

  const safeStepIdx = Math.min(Math.max(stepIndex, 0), Math.max(0, questions.length - 1));
  const useSingleStepView = isDock ? questions.length > 0 : isSteppedMode && !expandAllSteps;

  const navigateToStep = useCallback(
    (nextIdx: number) => {
      clearAutoAdvanceTimer();
      const clamped = Math.min(Math.max(nextIdx, 0), Math.max(0, questions.length - 1));
      setStepDirection(clamped >= safeStepIdx ? 1 : -1);
      setStepIndex(clamped);
      setFocusedQuestionId(questions[clamped]?.id ?? null);
    },
    [clearAutoAdvanceTimer, questions, safeStepIdx],
  );

  const findNextUnansweredStep = useCallback(
    (afterIdx: number, source: Record<string, DraftAnswerState>): number | null => {
      for (let i = afterIdx + 1; i < questions.length; i += 1) {
        if (!isQuestionAnsweredIn(questions[i], source)) return i;
      }
      for (let i = 0; i < afterIdx; i += 1) {
        if (!isQuestionAnsweredIn(questions[i], source)) return i;
      }
      return null;
    },
    [isQuestionAnsweredIn, questions],
  );

  const handleSelectOption = useCallback(
    (q: StructuredQuestionItem, optionValue: string) => {
      if (isAnswered || busy) return;
      clearAutoAdvanceTimer();
      setSubmitError(null);
      setFocusedQuestionId(q.id);

      const cur = drafts[q.id] ?? { selectedOptions: [], freeText: '' };
      let nextSelected: string[];
      if (q.multiSelect) {
        nextSelected = cur.selectedOptions.includes(optionValue)
          ? cur.selectedOptions.filter((v) => v !== optionValue)
          : [...cur.selectedOptions, optionValue];
      } else {
        nextSelected = [optionValue];
      }

      const nextDrafts: Record<string, DraftAnswerState> = {
        ...drafts,
        [q.id]: { ...cur, selectedOptions: nextSelected },
      };
      setDrafts(nextDrafts);

      // In stepped single-select mode, glide cleanly to the next unanswered question
      // after a brief tactile confirmation beat so multi-question interviews flow 1-by-1.
      if (useSingleStepView && !q.multiSelect && questions.length > 1) {
        const nextUnanswered = findNextUnansweredStep(safeStepIdx, nextDrafts);
        if (nextUnanswered !== null) {
          autoAdvanceTimerRef.current = window.setTimeout(() => {
            autoAdvanceTimerRef.current = null;
            setStepDirection(nextUnanswered >= safeStepIdx ? 1 : -1);
            setStepIndex(nextUnanswered);
            setFocusedQuestionId(questions[nextUnanswered]?.id ?? null);
          }, AUTO_ADVANCE_DELAY_MS);
        }
      }
    },
    [
      busy,
      clearAutoAdvanceTimer,
      drafts,
      findNextUnansweredStep,
      isAnswered,
      questions,
      safeStepIdx,
      useSingleStepView,
    ],
  );

  const handleFreeTextChange = useCallback(
    (questionId: string, value: string) => {
      if (isAnswered || busy) return;
      clearAutoAdvanceTimer();
      setSubmitError(null);
      setFocusedQuestionId(questionId);
      setDrafts((prev) => {
        const cur = prev[questionId] ?? { selectedOptions: [], freeText: '' };
        return {
          ...prev,
          [questionId]: { ...cur, freeText: value },
        };
      });
    },
    [busy, clearAutoAdvanceTimer, isAnswered],
  );

  const missingRequiredCount = useMemo(
    () => countMissingRequired(drafts),
    [countMissingRequired, drafts],
  );

  const answeredDraftCount = useMemo(
    () => questions.filter((q) => isQuestionAnsweredIn(q, drafts)).length,
    [drafts, isQuestionAnsweredIn, questions],
  );

  const submitWithDrafts = useCallback(
    async (overrideDrafts?: Record<string, DraftAnswerState>) => {
      clearAutoAdvanceTimer();
      const effectiveDrafts = overrideDrafts ?? drafts;
      if (
        isAnswered ||
        busy ||
        submittingRef.current ||
        countMissingRequired(effectiveDrafts) > 0
      ) {
        return;
      }
      submittingRef.current = true;
      setSubmitError(null);
      setLocalBusy(true);
      try {
        const answers: StructuredQuestionAnswer[] = questions.map((q) => {
          const d = getDraft(q.id, effectiveDrafts);
          const cleanFree = d.freeText.trim();
          return {
            questionId: q.id,
            selectedOptions: d.selectedOptions,
            freeText: cleanFree.length > 0 ? cleanFree : null,
          };
        });
        await onSubmitAnswers(questionSet.id, answers);
        inProgressQuestionDrafts.delete(questionSet.id);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        setSubmitError(`提交回答失败：${msg}`);
      } finally {
        submittingRef.current = false;
        setLocalBusy(false);
      }
    },
    [
      busy,
      clearAutoAdvanceTimer,
      countMissingRequired,
      drafts,
      getDraft,
      isAnswered,
      onSubmitAnswers,
      questionSet.id,
      questions,
    ],
  );

  const handleQuickSubmitOption = useCallback(
    async (q: StructuredQuestionItem, optionValue: string) => {
      if (isAnswered || busy || submittingRef.current || !isSingleQuickPick) return;
      clearAutoAdvanceTimer();
      const cur = drafts[q.id] ?? { selectedOptions: [], freeText: '' };
      const nextDrafts: Record<string, DraftAnswerState> = {
        ...drafts,
        [q.id]: { ...cur, selectedOptions: [optionValue] },
      };
      setDrafts(nextDrafts);
      setFocusedQuestionId(q.id);
      await submitWithDrafts(nextDrafts);
    },
    [busy, clearAutoAdvanceTimer, drafts, isAnswered, isSingleQuickPick, submitWithDrafts],
  );

  const visibleQuestions = useMemo(
    () =>
      useSingleStepView
        ? questions.slice(safeStepIdx, safeStepIdx + 1)
        : questions,
    [questions, safeStepIdx, useSingleStepView],
  );

  const activeQuestion = visibleQuestions[0] ?? null;

  const singleSelectedLabel = useMemo(() => {
    if (!isSingleQuickPick || !questions[0]) return null;
    const q = questions[0];
    const d = getDraft(q.id);
    if (d.selectedOptions.length > 0) {
      const val = d.selectedOptions[0];
      const matched = q.options.find((o) => getOptionValue(o) === val || o.label === val);
      return matched ? displayOptionLabel(matched) : val;
    }
    if (d.freeText.trim().length > 0) {
      return d.freeText.trim();
    }
    return null;
  }, [getDraft, isSingleQuickPick, questions]);

  const summarizeAnswerForTooltip = useCallback(
    (q: StructuredQuestionItem, idx: number): string => {
      const d = getDraft(q.id);
      const parts: string[] = [];
      for (const val of d.selectedOptions) {
        const matched = q.options.find((o) => getOptionValue(o) === val || o.label === val);
        parts.push(matched ? displayOptionLabel(matched) : val);
      }
      if (d.freeText.trim()) parts.push(d.freeText.trim());
      const qHead = `Q${idx + 1}: ${truncateText(q.question, 42)}`;
      return parts.length > 0 ? `${qHead} → ${truncateText(parts.join('、'), 40)}` : qHead;
    },
    [getDraft],
  );

  const handleCardKeyDown = useCallback(
    (e: KeyboardEvent<HTMLDivElement>) => {
      if (isAnswered || busy) return;

      // Cmd/Ctrl + Enter submits from anywhere inside the card
      if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
        if (missingRequiredCount === 0) {
          e.preventDefault();
          void submitWithDrafts();
        }
        return;
      }

      if (e.key === 'Escape' && isDock && onMinimize && !isEditableElement(e.target)) {
        e.preventDefault();
        onMinimize();
        return;
      }

      if (e.metaKey || e.ctrlKey || e.altKey) return;
      if (isEditableElement(e.target)) return;

      // Number keys 1–9 quickly select/toggle options on the active visible question
      if (e.key >= '1' && e.key <= '9') {
        const optIdx = Number(e.key) - 1;
        const targetQ =
          visibleQuestions.find((q) => q.id === focusedQuestionId) ??
          visibleQuestions.find((q) => !isQuestionAnsweredIn(q)) ??
          visibleQuestions[0];
        if (targetQ && optIdx < targetQ.options.length) {
          e.preventDefault();
          handleSelectOption(targetQ, getOptionValue(targetQ.options[optIdx]));
        }
        return;
      }

      // Enter advances stepped questions or submits when ready
      if (e.key === 'Enter' && !e.shiftKey) {
        if (missingRequiredCount === 0) {
          e.preventDefault();
          void submitWithDrafts();
        } else if (
          useSingleStepView &&
          safeStepIdx < questions.length - 1 &&
          activeQuestion &&
          isQuestionAnsweredIn(activeQuestion)
        ) {
          e.preventDefault();
          navigateToStep(safeStepIdx + 1);
        }
        return;
      }

      // Left / Right arrows navigate stepper pages
      if (useSingleStepView && questions.length > 1) {
        if (e.key === 'ArrowLeft' && safeStepIdx > 0) {
          e.preventDefault();
          navigateToStep(safeStepIdx - 1);
        } else if (e.key === 'ArrowRight' && safeStepIdx < questions.length - 1) {
          e.preventDefault();
          navigateToStep(safeStepIdx + 1);
        }
      }
    },
    [
      activeQuestion,
      busy,
      focusedQuestionId,
      handleSelectOption,
      isAnswered,
      isDock,
      isQuestionAnsweredIn,
      missingRequiredCount,
      navigateToStep,
      onMinimize,
      questions.length,
      safeStepIdx,
      submitWithDrafts,
      useSingleStepView,
      visibleQuestions,
    ],
  );

  // Read-only summary view once answered
  if (isAnswered) {
    const answerByQid = new Map<string, StructuredQuestionAnswer>();
    for (const a of questionSet.answers ?? []) {
      answerByQid.set(a.questionId, a);
    }
    const timeStr = formatAnsweredTime(questionSet.answeredAt);

    return (
      <div className={`aqc-card answered ${className ?? ''}`}>
        <div className="aqc-head">
          <div className="aqc-head-left">
            <span className="aqc-head-icon" aria-hidden="true">
              <CircleCheck size={14} strokeWidth={1.8} trigger="none" />
            </span>
            <h4 className="aqc-title">{questionSet.title || '决策确认'}</h4>
          </div>
          <span className="ssx-pill ok">
            已回答{timeStr ? ` · ${timeStr}` : ''}
          </span>
        </div>

        <div className="aqc-summary-list">
          {questions.map((q, idx) => {
            const ans = answerByQid.get(q.id);
            const selectedLabels = (ans?.selectedOptions ?? []).map((val) => {
              const found = q.options.find(
                (o) => getOptionValue(o) === val || o.label === val,
              );
              return found ? displayOptionLabel(found) : val;
            });
            const freeText = ans?.freeText?.trim() ?? '';

            return (
              <div key={q.id} className="aqc-summary-row">
                <span className="aqc-summary-q">
                  {questions.length > 1 ? `${idx + 1}. ` : ''}
                  {q.question}
                </span>
                <div className="aqc-summary-vals">
                  {selectedLabels.map((lbl, i) => (
                    <span key={`${lbl}-${i}`} className="aqc-answer-chip">
                      <Check size={11} strokeWidth={2} trigger="none" />
                      <span>{lbl}</span>
                    </span>
                  ))}
                  {freeText && <span className="aqc-answer-free">{freeText}</span>}
                  {selectedLabels.length === 0 && !freeText && (
                    <span className="aqc-footer-hint">未填写</span>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      </div>
    );
  }

  const primaryShortcutMax = Math.min(
    9,
    (
      visibleQuestions.find((q) => q.id === focusedQuestionId) ??
      visibleQuestions[0]
    )?.options.length ?? 0,
  );
  const allReady = missingRequiredCount === 0;
  const isLastStep = safeStepIdx >= questions.length - 1;
  const activeStepAnswered = activeQuestion ? isQuestionAnsweredIn(activeQuestion) : false;
  const hasContext = Boolean(questionSet.contextMarkdown && questionSet.contextMarkdown.trim().length > 0);
  const contextText = questionSet.contextMarkdown?.trim() ?? '';
  const isLongContext = contextText.length > 140 || contextText.includes('\n');

  const renderQuestionBlock = (q: StructuredQuestionItem) => {
    const originalIdx = questions.findIndex((item) => item.id === q.id);
    const draft = getDraft(q.id);
    const allowFree = q.allowFreeText !== false;
    const isActiveQuestion = questions.length > 1 && focusedQuestionId === q.id;

    return (
      <div
        key={q.id}
        className={`aqc-q-block ${isActiveQuestion ? 'active-q' : ''}`}
        onFocusCapture={() => setFocusedQuestionId(q.id)}
        onMouseEnter={() => {
          if (questions.length > 1) setFocusedQuestionId(q.id);
        }}
      >
        <div className="aqc-q-head">
          <div className="aqc-q-text">
            {questions.length > 1 && (
              <span className="aqc-q-num">Q{originalIdx + 1}</span>
            )}
            <span>{q.question}</span>
          </div>
          {q.multiSelect && <span className="ssx-pill">可多选</span>}
        </div>

        {q.description && <p className="aqc-q-desc">{q.description}</p>}

        {q.options.length > 0 && (
          <div
            className="aqc-options"
            role={q.multiSelect ? 'group' : 'radiogroup'}
            aria-label={q.question}
          >
            {q.options.map((opt, optIdx) => {
              const value = getOptionValue(opt);
              const selected = draft.selectedOptions.includes(value);
              const recommended = isOptionRecommended(opt);
              const labelText = displayOptionLabel(opt);
              const shortcutDigit = optIdx < 9 ? String(optIdx + 1) : null;

              return (
                <div
                  key={`${value}-${optIdx}`}
                  className={`aqc-option-row ${selected ? 'selected' : ''} ${
                    recommended ? 'recommended' : ''
                  }`}
                >
                  <button
                    type="button"
                    role={q.multiSelect ? 'checkbox' : 'radio'}
                    aria-checked={selected}
                    disabled={busy}
                    className={`aqc-option ${selected ? 'selected' : ''}`}
                    onClick={() => handleSelectOption(q, value)}
                    onDoubleClick={() => {
                      if (isSingleQuickPick) {
                        void handleQuickSubmitOption(q, value);
                      }
                    }}
                  >
                    <span className="aqc-option-leading" aria-hidden="true">
                      {q.multiSelect && (
                        <span className="aqc-indicator checkbox">
                          {selected && <Check size={11} strokeWidth={2.4} trigger="none" />}
                        </span>
                      )}
                      {shortcutDigit ? (
                        <span className="aqc-opt-num">{shortcutDigit}</span>
                      ) : (
                        !q.multiSelect && (
                          <span className="aqc-indicator radio">
                            {selected && <span className="aqc-radio-dot" />}
                          </span>
                        )
                      )}
                    </span>

                    <span className="aqc-option-copy">
                      <span className="aqc-option-title-row">
                        <span className="aqc-option-label">{labelText}</span>
                        {recommended && (
                          <span className="aqc-rec-pill">
                            <Sparkles size={10} strokeWidth={2} trigger="none" />
                            <span>推荐</span>
                          </span>
                        )}
                      </span>
                      {opt.description && (
                        <span className="aqc-option-desc">{opt.description}</span>
                      )}
                    </span>

                    {!isSingleQuickPick && selected && !q.multiSelect && (
                      <span className="aqc-option-check" aria-hidden="true">
                        <Check size={13} strokeWidth={2.4} trigger="none" />
                      </span>
                    )}
                  </button>

                  {isSingleQuickPick && !busy && (
                    <button
                      type="button"
                      className={`aqc-quick-send-btn ${selected ? 'visible' : ''}`}
                      disabled={busy}
                      title={`直接选择「${labelText}」并提交`}
                      onClick={() => void handleQuickSubmitOption(q, value)}
                    >
                      {selected ? (
                        <>
                          <span>提交</span>
                          <span className="aqc-quick-enter" aria-hidden="true">↵</span>
                        </>
                      ) : (
                        <>
                          <Send size={11} strokeWidth={2} trigger="none" />
                          <span>直接选</span>
                        </>
                      )}
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {allowFree && (
          <div className="aqc-freetext-wrap">
            <label
              className="aqc-sr-only"
              htmlFor={`aqc-free-${questionSet.id}-${q.id}`}
            >
              其他补充说明（可选）
            </label>
            <div
              className={`aqc-freetext-box ${
                draft.freeText.trim().length > 0 ? 'has-value' : ''
              }`}
            >
              <span className="aqc-freetext-icon" aria-hidden="true">
                <Pencil size={12} strokeWidth={1.8} trigger="none" />
              </span>
              <input
                id={`aqc-free-${questionSet.id}-${q.id}`}
                type="text"
                className="aqc-freetext-input"
                disabled={busy}
                value={draft.freeText}
                onFocus={clearAutoAdvanceTimer}
                onChange={(e) => handleFreeTextChange(q.id, e.target.value)}
                placeholder={
                  q.options.length > 0
                    ? '其他补充（可选）— 直接输入自定义方案或约束…'
                    : '请输入你的回答，按 Enter 继续…'
                }
                {...freeTextIme.compositionProps}
                onKeyDown={(e) => {
                  if (freeTextIme.handleImeKeyDown(e)) return;
                  if (e.key === 'Enter' && !e.shiftKey) {
                    if ((e.metaKey || e.ctrlKey) && missingRequiredCount === 0) {
                      e.preventDefault();
                      void submitWithDrafts();
                    } else if (
                      useSingleStepView &&
                      !isLastStep &&
                      isQuestionAnsweredIn(q)
                    ) {
                      e.preventDefault();
                      navigateToStep(safeStepIdx + 1);
                    } else if (missingRequiredCount === 0) {
                      e.preventDefault();
                      void submitWithDrafts();
                    }
                  }
                }}
              />
            </div>
          </div>
        )}
      </div>
    );
  };

  return (
    <div
      ref={cardRef}
      tabIndex={0}
      role="region"
      aria-label={questionSet.title || '需要你的选择'}
      onKeyDown={handleCardKeyDown}
      className={`${isDock ? 'aqc-dock' : 'aqc-card'} ${isPending ? 'pending' : ''} ${
        isSingleQuickPick ? 'quick-pick' : ''
      } ${allReady ? 'ready' : ''} ${className ?? ''}`}
    >
      <div className="aqc-head">
        <div className="aqc-head-left">
          <span className="aqc-head-icon" aria-hidden="true">
            <MessageCircleQuestion size={14} strokeWidth={1.8} trigger="none" />
          </span>
          <div className="aqc-head-copy">
            <h4 className="aqc-title">{questionSet.title || '需要你的选择'}</h4>
          </div>
          {queueTotal > 1 && (
            <span className="ssx-pill aqc-queue-pill" title="当前还有其他待确认问题排队中">
              待确认 {queueIndex + 1}/{queueTotal}
            </span>
          )}
        </div>

        <div className="aqc-head-right">
          {isDock && questions.length > 1 ? (
            <div className="aqc-dock-progress" role="tablist" aria-label="问题进度">
              {questions.map((q, idx) => {
                const filled = isQuestionAnsweredIn(q);
                const active = idx === safeStepIdx;
                return (
                  <button
                    key={q.id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    title={summarizeAnswerForTooltip(q, idx)}
                    className={`aqc-step-dot ${active ? 'active' : ''} ${filled ? 'filled' : ''}`}
                    onClick={() => navigateToStep(idx)}
                  >
                    {filled && !active && <Check size={9} strokeWidth={2.4} trigger="none" />}
                    <span>{idx + 1}</span>
                  </button>
                );
              })}
              <span className="aqc-step-counter mono">
                {safeStepIdx + 1}/{questions.length}
              </span>
            </div>
          ) : (
            isPending && (
              <span
                className={`ssx-pill ${allReady ? 'ok' : 'accent'} aqc-status-pill`}
              >
                <span className="aqc-live-dot" aria-hidden="true" />
                <span>
                  {isSingleQuickPick
                    ? allReady
                      ? '已选择'
                      : '等待选择'
                    : `${answeredDraftCount}/${questions.length} 已填`}
                </span>
              </span>
            )
          )}

          {isDock && onMinimize && (
            <button
              type="button"
              className="aqc-minimize-btn"
              title="暂时收起并切换回自由输入框（Esc）"
              onClick={onMinimize}
            >
              <span>自由输入</span>
              <ChevronDown size={12} strokeWidth={1.8} trigger="none" />
            </button>
          )}
        </div>
      </div>

      {hasContext && (
        <div className={`aqc-context ${isDock ? 'dock' : ''} ${contextExpanded ? 'expanded' : ''}`}>
          <div className="aqc-context-inner">
            <MarkdownContent
              text={contextText}
              onOpenFile={onOpenFile}
              onOpenUrl={onOpenUrl}
            />
          </div>
          {isDock && isLongContext && (
            <button
              type="button"
              className="aqc-context-toggle"
              onClick={() => setContextExpanded((v) => !v)}
            >
              {contextExpanded ? '收起背景' : '展开背景'}
            </button>
          )}
        </div>
      )}

      {/* Legacy card mode stepper when > 4 questions */}
      {!isDock && isSteppedMode && (
        <div className="aqc-stepper">
          <div className="aqc-step-pills" role="tablist" aria-label="问题步骤导航">
            {questions.map((q, idx) => {
              const filled = isQuestionAnsweredIn(q);
              const active = !expandAllSteps && idx === safeStepIdx;
              return (
                <button
                  key={q.id}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  title={summarizeAnswerForTooltip(q, idx)}
                  className={`aqc-step-dot ${active ? 'active' : ''} ${filled ? 'filled' : ''}`}
                  onClick={() => {
                    setExpandAllSteps(false);
                    navigateToStep(idx);
                  }}
                >
                  {filled && <Check size={10} strokeWidth={2.2} trigger="none" />}
                  <span>{idx + 1}</span>
                </button>
              );
            })}
          </div>
          <button
            type="button"
            className="link-btn"
            onClick={() => setExpandAllSteps((v) => !v)}
          >
            {expandAllSteps ? '分步浏览' : '展开全部'}
          </button>
        </div>
      )}

      <div className={`aqc-questions ${isDock ? 'dock' : ''}`}>
        {useSingleStepView && activeQuestion ? (
          <AnimatePresence mode="wait" initial={false}>
            <m.div
              key={`${questionSet.id}:${activeQuestion.id}`}
              initial={{ opacity: 0, x: stepDirection * 16 }}
              animate={{
                opacity: 1,
                x: 0,
                transition: THREAD_TRANSITION,
              }}
              exit={{
                opacity: 0,
                x: stepDirection * -12,
                transition: FAST_EXIT,
              }}
            >
              {renderQuestionBlock(activeQuestion)}
            </m.div>
          </AnimatePresence>
        ) : (
          visibleQuestions.map((q) => renderQuestionBlock(q))
        )}
      </div>

      {submitError && (
        <div className="aqc-error" role="alert">
          {submitError}
        </div>
      )}

      <div className={`aqc-footer ${allReady ? 'ready' : ''}`}>
        <div className="aqc-footer-hint">
          {allReady ? (
            <span className="aqc-ready-hint">
              <Check size={12} strokeWidth={2.2} trigger="none" />
              <span>
                {isSingleQuickPick && singleSelectedLabel
                  ? `已选「${truncateText(singleSelectedLabel, 24)}」`
                  : questions.length > 1
                    ? `全部 ${questions.length} 题已就绪`
                    : '已就绪，提交后立即继续'}
              </span>
              <span className="aqc-shortcut-inline">
                <kbd className="aqc-kbd">Enter</kbd> 提交
              </span>
            </span>
          ) : (
            <span className="aqc-shortcut-legend">
              {primaryShortcutMax > 0 && (
                <span className="aqc-shortcut-inline">
                  <kbd className="aqc-kbd">
                    {primaryShortcutMax === 1 ? '1' : `1–${primaryShortcutMax}`}
                  </kbd>{' '}
                  快选
                </span>
              )}
              {useSingleStepView && questions.length > 1 ? (
                <>
                  <span className="aqc-shortcut-inline">
                    <kbd className="aqc-kbd">←</kbd>
                    <kbd className="aqc-kbd">→</kbd> 切题
                  </span>
                  <span>· 还剩 {missingRequiredCount} 题</span>
                </>
              ) : (
                <span className="aqc-shortcut-inline">
                  <kbd className="aqc-kbd">Enter</kbd> 提交
                </span>
              )}
            </span>
          )}
        </div>

        <div className="aqc-footer-actions">
          {useSingleStepView && questions.length > 1 && (
            <>
              <button
                type="button"
                className="btn ghost sm"
                disabled={safeStepIdx === 0 || busy}
                onClick={() => navigateToStep(safeStepIdx - 1)}
              >
                <ChevronLeft size={13} strokeWidth={1.8} trigger="none" />
                <span>上一题</span>
              </button>
              {!isLastStep && (
                <button
                  type="button"
                  className={`btn sm ${!allReady && activeStepAnswered ? 'primary' : 'secondary'}`}
                  disabled={busy}
                  onClick={() => navigateToStep(safeStepIdx + 1)}
                >
                  <span>{activeQuestion?.required === false && !activeStepAnswered ? '跳过' : '下一题'}</span>
                  <ChevronRight size={13} strokeWidth={1.8} trigger="none" />
                </button>
              )}
            </>
          )}

          {(isLastStep || allReady || !useSingleStepView) && (
            <button
              type="button"
              className={`btn primary sm aqc-submit-btn ${allReady ? 'is-ready' : ''}`}
              disabled={busy || !allReady}
              onClick={() => void submitWithDrafts()}
            >
              {busy ? (
                <LoaderCircle size={13} strokeWidth={1.8} trigger="none" className="nqr-spin" />
              ) : (
                <Send size={12} strokeWidth={1.8} trigger="none" />
              )}
              <span>
                {busy
                  ? '提交中…'
                  : isSingleQuickPick && allReady
                    ? '确认并继续'
                    : '提交回答'}
              </span>
              {!busy && allReady && (
                <span className="aqc-btn-kbd" aria-hidden="true">
                  ↵
                </span>
              )}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

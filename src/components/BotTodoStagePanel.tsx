import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowUp,
  ArrowUpRight,
  Bell,
  BellOff,
  ChevronDown,
  ChevronLeft,
  ChevronUp,
  CircleAlert,
  CircleCheck,
  CircleDot,
  CircleStop,
  Clock,
  GitFork,
  LoaderCircle,
  MessageCircleQuestion,
  MessageSquare,
  Plus,
  Trash,
  UserRound,
  X,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import { ipc } from '../lib/ipc';
import {
  filterBotTodosByStatus,
  filterTodosByBotScope,
  isLightweightTodoActivity,
  isLongDelegatedActivityBody,
  isPendingDecisionTodo,
  resolveTodoActorAvatar,
  sortBotTodos,
  summarizeBotTodos,
  type TodoBotScopeFilter,
  type TodoStatusFilterKey,
} from '../lib/subthreadLiveProgress';
import type {
  BotTodoActivity,
  BotTodoDetail,
  BotTodoRecord,
  BotTodoStatus,
  LinkedSubtaskBrief,
  SharedBotRecord,
  StructuredQuestionAnswer,
} from '../types/ipc';
import { AskQuestionsCard } from './AskQuestionsCard';
import { KeelDinoAvatar } from './KeelDinoAvatar';
import { KeelMascotSvg } from './KeelMascotPet';
import { MarkdownContent } from './MarkdownContent';
import '../styles/bot-todo-orca.css';

export interface BotTodoStagePanelProps {
  /** Owning Shared Bot ID (when viewing a Bot chat or BotDetailPane). */
  botId?: string | null;
  /** Current thread ID (used when manually creating a new todo or scoping non-bot todos). */
  threadId?: string | null;
  /** Optional list of Shared Bots for deterministic avatar matching across assignees & timeline actors. */
  bots?: SharedBotRecord[];
  /** Optional externally managed list of todos; if omitted, panel fetches its own via IPC. */
  todos?: BotTodoRecord[];
  /** Currently selected todo ref (`id` or `#seq` / `seq`); `null` displays list view. */
  selectedTodoRef: string | null;
  /** Incrementing nonce to trigger detail/list reload on `todo:updated` / `qa:questions_*` events. */
  refreshNonce?: number;
  /** Submitting state for embedded AskQuestionsCard. */
  submittingQuestionSetId?: string | null;
  /** Compact mode when embedded inside `BotDetailPane`. */
  embeddedInBotDetail?: boolean;
  /** Global cross-Bot board mode (default true in RightStage, false in single-Bot BotDetailPane). */
  globalScope?: boolean;
  onSelectTodo: (todoRef: string | null) => void;
  /** Jump to the owning main chat thread without losing right-panel context. */
  onOpenThread?: (threadId: string) => void;
  /** Jump to a linked child subtask in RightStage `子任务` tab (`1:N` navigation). */
  onOpenSubtask?: (childThreadId: string) => void;
  /** Submit answers on an embedded non-blocking `todo_sidebar` decision card. */
  onSubmitQuestionAnswers?: (
    questionSetId: string,
    answers: StructuredQuestionAnswer[],
  ) => Promise<void> | void;
  onOpenFile?: (localPath: string) => void;
  onOpenUrl?: (url: string) => void;
  onTodosChanged?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

type StatusFilterKey = TodoStatusFilterKey;

const STATUS_OPTIONS: Array<{
  value: BotTodoStatus;
  label: string;
  tone: 'muted' | 'accent' | 'warn' | 'ok' | 'danger';
}> = [
  { value: 'todo', label: '待办', tone: 'muted' },
  { value: 'in_progress', label: '进行中', tone: 'accent' },
  { value: 'waiting', label: '等待中', tone: 'warn' },
  { value: 'done', label: '已完成', tone: 'ok' },
  { value: 'cancelled', label: '已取消', tone: 'muted' },
];

export function getBotTodoStatusMeta(status: string) {
  return (
    STATUS_OPTIONS.find((s) => s.value === status) ?? {
      value: 'todo' as BotTodoStatus,
      label: status || '待办',
      tone: 'muted' as const,
    }
  );
}

function StatusIcon({ status, size = 13 }: { status: string; size?: number }) {
  if (status === 'done') {
    return <CircleCheck size={size} strokeWidth={1.8} className="bt-ico-ok" trigger="none" />;
  }
  if (status === 'waiting') {
    return <Clock size={size} strokeWidth={1.8} className="bt-ico-warn" trigger="none" />;
  }
  if (status === 'in_progress') {
    return <CircleDot size={size} strokeWidth={1.8} className="bt-ico-accent" trigger="none" />;
  }
  if (status === 'cancelled') {
    return <CircleStop size={size} strokeWidth={1.7} className="bt-ico-muted" trigger="none" />;
  }
  return <CircleDot size={size} strokeWidth={1.6} className="bt-ico-muted" trigger="none" />;
}

function formatClockTime(iso?: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) {
    return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function formatActivityActionHeadline(act: BotTodoActivity): React.ReactNode {
  switch (act.kind) {
    case 'created':
      return <span className="bt-act-verb">添加了此事项</span>;
    case 'status_changed': {
      const targetMeta = getBotTodoStatusMeta(act.toStatus || 'in_progress');
      if (act.toStatus === 'done') {
        return (
          <span className="bt-act-verb">
            将此事项标记为已完成{' '}
            <StatusIcon status="done" size={12} />
          </span>
        );
      }
      return (
        <span className="bt-act-verb">
          将此事项移至{' '}
          <span className={`bt-inline-status tone-${targetMeta.tone}`}>
            <StatusIcon status={targetMeta.value} size={11} />
            {targetMeta.label}
          </span>
        </span>
      );
    }
    case 'delegated':
      return (
        <span className="bt-act-verb">
          派发子任务并移至{' '}
          <span className="bt-inline-status tone-warn">
            <StatusIcon status="waiting" size={11} />
            等待中
          </span>
        </span>
      );
    case 'subtask_settled':
      return <span className="bt-act-verb">子任务已回执</span>;
    case 'question_asked':
      return null;
    case 'question_answered':
      return null;
    case 'reassigned':
      return <span className="bt-act-verb">调整了负责人</span>;
    default:
      return null;
  }
}

function subtaskStatusLabel(status: string): string {
  if (status === 'running') return '执行中';
  if (status === 'waiting_reply') return '待回复';
  if (status === 'done') return '已完成';
  if (status === 'failed') return '需关注';
  if (status === 'cancelled') return '已取消';
  return status;
}

const TodoActorAvatar = React.memo(function TodoActorAvatar({
  actorKind,
  actorId,
  actorHandle,
  actorName,
  fallbackBotId,
  fallbackBotHandle,
  bots,
  size = 20,
}: {
  actorKind: 'bot' | 'user' | 'system' | string;
  actorId?: string | null;
  actorHandle?: string | null;
  actorName?: string | null;
  fallbackBotId?: string | null;
  fallbackBotHandle?: string | null;
  bots?: SharedBotRecord[];
  size?: number;
}) {
  const desc = useMemo(
    () =>
      resolveTodoActorAvatar({
        actorKind,
        actorId,
        actorHandle,
        actorName,
        fallbackBotId,
        fallbackBotHandle,
        bots,
      }),
    [actorKind, actorId, actorHandle, actorName, fallbackBotId, fallbackBotHandle, bots],
  );

  const style = useMemo<React.CSSProperties>(
    () => ({ width: size, height: size }),
    [size],
  );

  if (desc.kind === 'user') {
    return (
      <span className="bt-avatar bt-avatar-user" style={style} aria-hidden="true">
        <UserRound size={Math.max(11, size - 8)} strokeWidth={1.85} trigger="none" />
      </span>
    );
  }

  if (desc.kind === 'system') {
    return (
      <span className="bt-avatar bt-avatar-system" style={style} aria-hidden="true">
        <GitFork size={Math.max(11, size - 9)} strokeWidth={1.8} trigger="none" />
      </span>
    );
  }

  if (desc.kind === 'native_bot') {
    return (
      <span className="bt-avatar bt-avatar-bot" style={style} aria-hidden="true">
        <KeelMascotSvg size={Math.max(14, size - 4)} />
      </span>
    );
  }

  return (
    <span className="bt-avatar bt-avatar-bot" style={style} aria-hidden="true">
      <KeelDinoAvatar seed={desc.seed} size={Math.max(16, size - 2)} state="idle" />
    </span>
  );
});

const TodoActivityRow = React.memo(function TodoActivityRow({
  act,
  todoBotId,
  todoBotHandle,
  linkedSubtasks,
  bots,
  onSelectTodo,
  onOpenSubtask,
  onOpenFile,
  onOpenUrl,
}: {
  act: BotTodoActivity;
  todoBotId: string;
  todoBotHandle: string;
  linkedSubtasks?: LinkedSubtaskBrief[];
  bots?: SharedBotRecord[];
  onSelectTodo: (todoRef: string | null) => void;
  onOpenSubtask?: (childThreadId: string) => void;
  onOpenFile?: (localPath: string) => void;
  onOpenUrl?: (url: string) => void;
}) {
  const headline = formatActivityActionHeadline(act);
  const promptQuote =
    typeof act.meta?.promptQuote === 'string' && act.meta.promptQuote.trim()
      ? act.meta.promptQuote.trim()
      : null;
  const isQuestionPending =
    act.kind === 'question_asked' && act.body.startsWith('待拍板');
  const isEventRow = isLightweightTodoActivity(act);
  const isDelegated = act.kind === 'delegated';

  const [expanded, setExpanded] = useState(false);
  const [canExpand, setCanExpand] = useState(() =>
    isLongDelegatedActivityBody(act.kind, act.body),
  );
  const bodyRef = useRef<HTMLDivElement | null>(null);

  useLayoutEffect(() => {
    if (!isDelegated) {
      setCanExpand(false);
      return;
    }
    const heuristic = isLongDelegatedActivityBody(act.kind, act.body);
    if (expanded) {
      setCanExpand(true);
      return;
    }
    const el = bodyRef.current;
    if (!el) {
      setCanExpand(heuristic);
      return;
    }
    const measure = () => {
      const overflows =
        el.clientHeight > 0 ? el.scrollHeight > el.clientHeight + 2 : heuristic;
      setCanExpand(overflows);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [act.id, act.body, act.kind, isDelegated, expanded]);

  const cleanActorHandle = act.actorHandle?.trim() || '';
  const showInlineHandle =
    Boolean(cleanActorHandle) &&
    act.actorKind !== 'user' &&
    (!headline ||
      cleanActorHandle.replace(/^@+/, '').toLowerCase() !==
        todoBotHandle.replace(/^@+/, '').toLowerCase());

  const linkedSubtask = act.childThreadId
    ? linkedSubtasks?.find((st) => st.childThreadId === act.childThreadId)
    : undefined;

  const isClamped = isDelegated && !expanded;

  return (
    <div
      className={`bt-activity-item bt-activity-card ${
        isEventRow ? 'is-event' : 'is-card'
      } kind-${act.kind} actor-${act.actorKind}`}
    >
      <div className="bt-act-head">
        <div className="bt-act-actor-wrap">
          <TodoActorAvatar
            actorKind={act.actorKind}
            actorId={act.actorId}
            actorHandle={act.actorHandle}
            actorName={act.actorName}
            fallbackBotId={todoBotId}
            fallbackBotHandle={todoBotHandle}
            bots={bots}
            size={20}
          />
          <span className="bt-act-actor">{act.actorName}</span>
          {showInlineHandle && (
            <span className="bt-act-handle mono">{cleanActorHandle}</span>
          )}
          {headline}
        </div>
        <span className="bt-act-time mono">{formatClockTime(act.createdAt)}</span>
      </div>

      {promptQuote && (
        <div className="bt-act-quote">
          <span aria-hidden="true">↳</span> {promptQuote}
        </div>
      )}

      {act.body?.trim() && (
        <div
          ref={bodyRef}
          className={`bt-act-body bot-todo-activity-body ${
            isQuestionPending ? 'is-pending-qa' : ''
          } ${isClamped ? 'is-delegated-clamp' : ''} ${
            isClamped && canExpand ? 'has-clamp-fade' : ''
          }`}
        >
          <MarkdownContent
            text={act.body}
            className="bt-act-md"
            onOpenFile={onOpenFile}
            onOpenUrl={onOpenUrl}
            onOpenTodo={onSelectTodo}
          />
        </div>
      )}

      {(canExpand || (act.childThreadId && onOpenSubtask)) && (
        <div className="bt-act-footer">
          {act.childThreadId && onOpenSubtask && (
            <button
              type="button"
              className="bt-act-subtask-link"
              title={
                linkedSubtask
                  ? `在右栏「子任务」Tab 查看 @${linkedSubtask.slug.replace(/^@/, '')}`
                  : '在右栏「子任务」Tab 查看'
              }
              onClick={() => onOpenSubtask(act.childThreadId!)}
            >
              <GitFork size={11} strokeWidth={1.6} trigger="none" />
              <span>
                {linkedSubtask
                  ? `查看子任务 · @${linkedSubtask.slug.replace(/^@/, '')}`
                  : '查看子任务'}
              </span>
              <ArrowUpRight size={10} strokeWidth={1.7} trigger="none" />
            </button>
          )}
          {canExpand && (
            <button
              type="button"
              className="bt-act-expand-btn"
              aria-expanded={expanded}
              onClick={() => setExpanded((v) => !v)}
            >
              {expanded ? '收起' : '展开全文'}
            </button>
          )}
        </div>
      )}
    </div>
  );
});

export function BotTodoStagePanel({
  botId,
  threadId,
  bots,
  todos: externalTodos,
  selectedTodoRef,
  refreshNonce = 0,
  submittingQuestionSetId = null,
  embeddedInBotDetail = false,
  globalScope = false,
  onSelectTodo,
  onOpenThread,
  onOpenSubtask,
  onSubmitQuestionAnswers,
  onOpenFile,
  onOpenUrl,
  onTodosChanged,
  onNotify,
}: BotTodoStagePanelProps) {
  const [statusFilter, setStatusFilter] = useState<StatusFilterKey>('all');
  const [botScope, setBotScope] = useState<TodoBotScopeFilter>('all');
  const [internalTodos, setInternalTodos] = useState<BotTodoRecord[]>([]);
  const [loadingList, setLoadingList] = useState(false);

  const [detail, setDetail] = useState<BotTodoDetail | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [missingRef, setMissingRef] = useState<string | null>(null);
  const detailFetchSeqRef = useRef<number>(0);

  // Inline quick-create form
  const [createOpen, setCreateOpen] = useState(false);
  const [createTitle, setCreateTitle] = useState('');
  const [createAc, setCreateAc] = useState('');
  const [creating, setCreating] = useState(false);
  const createIme = useImeGuard();

  // Status dropdown & delete confirmation
  const [statusMenuOpen, setStatusMenuOpen] = useState(false);
  const [updatingStatus, setUpdatingStatus] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const statusMenuRef = useRef<HTMLDivElement | null>(null);

  // Bottom comment input
  const [commentDraft, setCommentDraft] = useState('');
  const [silentComment, setSilentComment] = useState(false);
  const [sendingComment, setSendingComment] = useState(false);
  const commentIme = useImeGuard();
  const detailScrollRef = useRef<HTMLDivElement | null>(null);

  const rawTodos = externalTodos ?? internalTodos;

  const listBotId = globalScope ? undefined : botId ?? undefined;
  const listThreadId = globalScope ? undefined : !botId ? threadId ?? undefined : undefined;

  // Fetch list when not externally controlled
  const fetchList = useCallback(async () => {
    if (externalTodos !== undefined) return;
    if (!globalScope && !listBotId && !listThreadId) {
      setInternalTodos([]);
      return;
    }
    setLoadingList(true);
    try {
      const rows = await ipc.listBotTodos({
        botId: listBotId,
        threadId: listThreadId,
        statusFilter: 'all',
        limit: globalScope ? 120 : 80,
      });
      setInternalTodos(rows);
    } catch {
      // keep existing list
    } finally {
      setLoadingList(false);
    }
  }, [externalTodos, globalScope, listBotId, listThreadId]);

  useEffect(() => {
    void fetchList();
  }, [fetchList, refreshNonce]);

  const detailBotId = globalScope ? undefined : botId ?? undefined;

  // Fetch selected detail with monotonic request-id guard (prevents stale responses on rapid 1/N stepping)
  const fetchDetail = useCallback(
    async (todoRef: string, opts?: { background?: boolean }) => {
      const reqId = ++detailFetchSeqRef.current;
      if (!opts?.background) {
        setLoadingDetail(true);
        setMissingRef(null);
      }
      try {
        const res = await ipc.getBotTodoDetail(todoRef, detailBotId);
        if (detailFetchSeqRef.current !== reqId) return;
        if (!res) {
          setDetail(null);
          setMissingRef(todoRef.replace(/^#/, ''));
        } else {
          setDetail(res);
          setMissingRef(null);
        }
      } catch {
        if (detailFetchSeqRef.current !== reqId) return;
        if (!opts?.background) {
          setDetail(null);
          setMissingRef(todoRef.replace(/^#/, ''));
        }
      } finally {
        if (detailFetchSeqRef.current === reqId) {
          setLoadingDetail(false);
        }
      }
    },
    [detailBotId],
  );

  const prevSelectedRef = useRef<string | null>(null);
  useEffect(() => {
    const refChanged = prevSelectedRef.current !== selectedTodoRef;
    prevSelectedRef.current = selectedTodoRef;
    if (refChanged) {
      setStatusMenuOpen(false);
      setConfirmDelete(false);
    }
    if (!selectedTodoRef) {
      detailFetchSeqRef.current += 1;
      setDetail(null);
      setMissingRef(null);
      return;
    }
    void fetchDetail(selectedTodoRef, { background: !refChanged });
  }, [selectedTodoRef, refreshNonce, fetchDetail]);

  // Close status dropdown on outside click
  useEffect(() => {
    if (!statusMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (statusMenuRef.current && !statusMenuRef.current.contains(e.target as Node)) {
        setStatusMenuOpen(false);
      }
    };
    window.addEventListener('mousedown', onDown, true);
    return () => window.removeEventListener('mousedown', onDown, true);
  }, [statusMenuOpen]);

  useEffect(() => {
    if (globalScope && !botId) {
      setBotScope('all');
    }
  }, [globalScope, botId]);

  const effectiveBotScope: TodoBotScopeFilter = globalScope && botId ? botScope : 'all';

  const activeScopeBot = useMemo(
    () => (globalScope && botId ? bots?.find((b) => b.id === botId) ?? null : null),
    [globalScope, botId, bots],
  );

  const currentBotTodoCount = useMemo(
    () => (globalScope && botId ? rawTodos.filter((t) => t.botId === botId).length : 0),
    [globalScope, botId, rawTodos],
  );

  const scopedTodos = useMemo(
    () => sortBotTodos(filterTodosByBotScope(rawTodos, effectiveBotScope, botId)),
    [rawTodos, effectiveBotScope, botId],
  );

  const scopedCounts = useMemo(
    () => summarizeBotTodos(scopedTodos),
    [scopedTodos],
  );

  const globalPendingDecisionCount = useMemo(
    () => (globalScope && botId ? summarizeBotTodos(rawTodos).pendingDecision : 0),
    [globalScope, botId, rawTodos],
  );

  const filteredTodos = useMemo(
    () => filterBotTodosByStatus(scopedTodos, statusFilter),
    [scopedTodos, statusFilter],
  );

  const activeCount = scopedCounts.active;
  const closedCount = scopedCounts.closed;
  const pendingDecisionCount = scopedCounts.pendingDecision;

  // Compute `1 / N` navigation list & index respecting active filter (e.g. `待拍板`),
  // gracefully falling back to `scopedTodos` when viewing a todo outside the active filter.
  const navTodos = useMemo(() => {
    if (!detail) return filteredTodos;
    const inFiltered = filteredTodos.some(
      (t) => t.id === detail.todo.id || t.seq === detail.todo.seq,
    );
    return inFiltered ? filteredTodos : scopedTodos;
  }, [detail, filteredTodos, scopedTodos]);

  const navIndex = useMemo(() => {
    if (!detail) return -1;
    return navTodos.findIndex((t) => t.id === detail.todo.id || t.seq === detail.todo.seq);
  }, [detail, navTodos]);

  const handleStepTodo = useCallback(
    (delta: -1 | 1) => {
      if (navTodos.length === 0) return;
      const cur = navIndex >= 0 ? navIndex : 0;
      const nextIdx = (cur + delta + navTodos.length) % navTodos.length;
      const next = navTodos[nextIdx];
      if (next) {
        onSelectTodo(String(next.seq));
      }
    },
    [navIndex, navTodos, onSelectTodo],
  );

  const handleStatusChange = async (nextStatus: BotTodoStatus) => {
    if (!detail || updatingStatus) return;
    setStatusMenuOpen(false);
    if (nextStatus === detail.todo.status) return;
    setUpdatingStatus(true);
    try {
      const updated = await ipc.updateBotTodo({
        todoRef: detail.todo.id,
        status: nextStatus,
      });
      setDetail(updated);
      onTodosChanged?.();
      void fetchList();
    } catch (err) {
      onNotify?.(`更新事项状态失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setUpdatingStatus(false);
    }
  };

  const handleCreateSubmit = async () => {
    const cleanTitle = createTitle.trim();
    if (!cleanTitle || creating) return;
    const effectiveBotId = botId || 'bot-manual';
    const effectiveThreadId = threadId || '';
    setCreating(true);
    try {
      const created = await ipc.createBotTodo({
        botId: effectiveBotId,
        threadId: effectiveThreadId,
        title: cleanTitle,
        acceptanceCriteria: createAc.trim() || undefined,
        status: 'todo',
      });
      setCreateTitle('');
      setCreateAc('');
      setCreateOpen(false);
      setDetail(created);
      onSelectTodo(String(created.todo.seq));
      onTodosChanged?.();
      void fetchList();
      onNotify?.(`已创建事项 #${created.todo.seq}`, 'emerald');
    } catch (err) {
      onNotify?.(`创建事项失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setCreating(false);
    }
  };

  const handleCommentSubmit = async (forceSilent?: boolean) => {
    if (!detail || sendingComment) return;
    const cleanBody = commentDraft.trim();
    if (!cleanBody) return;
    const isSilent = forceSilent ?? silentComment;
    setSendingComment(true);
    try {
      const resp = await ipc.addBotTodoComment({
        todoRef: detail.todo.id,
        body: cleanBody,
        wakeBot: !isSilent,
      });
      setDetail(resp.detail);
      setCommentDraft('');
      onTodosChanged?.();
      void fetchList();
      if (isSilent) {
        onNotify?.('已记录静默备注（未唤醒 Bot）', 'emerald');
      }
      requestAnimationFrame(() => {
        if (detailScrollRef.current) {
          detailScrollRef.current.scrollTop = detailScrollRef.current.scrollHeight;
        }
      });
    } catch (err) {
      onNotify?.(`发送评论失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setSendingComment(false);
    }
  };

  const handleDeleteTodo = async () => {
    if (!detail) return;
    try {
      const res = await ipc.deleteBotTodo(detail.todo.id);
      setConfirmDelete(false);
      setDetail(null);
      onSelectTodo(null);
      onTodosChanged?.();
      void fetchList();
      onNotify?.(`已删除事项 #${res.seq}`, 'emerald');
    } catch (err) {
      onNotify?.(`删除事项失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    }
  };

  const handleEmbeddedSubmitAnswers = async (
    questionSetId: string,
    answers: StructuredQuestionAnswer[],
  ) => {
    if (onSubmitQuestionAnswers) {
      await onSubmitQuestionAnswers(questionSetId, answers);
    } else {
      await ipc.submitStructuredQuestionAnswers(questionSetId, answers);
    }
    if (selectedTodoRef) {
      await fetchDetail(selectedTodoRef);
    }
    onTodosChanged?.();
    void fetchList();
  };

  /* ========================================================================
   * View 1: Missing / Deleted Todo Empty State (AC-7 Layer 5)
   * ======================================================================== */
  if (selectedTodoRef && missingRef && !loadingDetail) {
    return (
      <div className={`bt-stage ${embeddedInBotDetail ? 'is-embedded' : ''}`}>
        <div className="bt-detail-topbar">
          <button
            type="button"
            className="bt-back-btn"
            onClick={() => onSelectTodo(null)}
          >
            <ChevronLeft size={14} strokeWidth={1.7} trigger="none" />
            <span>列表</span>
          </button>
        </div>
        <div className="bt-empty-state">
          <CircleAlert size={20} strokeWidth={1.6} className="bt-ico-muted" trigger="none" />
          <div className="bt-empty-title">未找到事项 #{missingRef}</div>
          <div className="bt-empty-sub">该事项可能已被删除，或编号无效。</div>
          <button
            type="button"
            className="btn secondary xs"
            onClick={() => onSelectTodo(null)}
          >
            返回事项列表
          </button>
        </div>
      </div>
    );
  }

  /* ========================================================================
   * View 2: Todo Detail View (Orca Reference Layout)
   * ======================================================================== */
  if (selectedTodoRef) {
    const todo = detail?.todo;
    const activities = detail?.activities ?? [];
    const activeQuestionSet = detail?.activeQuestionSet ?? null;
    const hasPendingCard = Boolean(activeQuestionSet && activeQuestionSet.status === 'pending');
    const statusMeta = todo ? getBotTodoStatusMeta(todo.status) : null;

    return (
      <div className={`bt-stage ${embeddedInBotDetail ? 'is-embedded' : ''}`}>
        <div className="bt-detail-topbar">
          <button
            type="button"
            className="bt-back-btn"
            onClick={() => onSelectTodo(null)}
          >
            <ChevronLeft size={14} strokeWidth={1.7} trigger="none" />
            <span>列表</span>
          </button>

          {todo && (
            <div className="bt-detail-topbar-actions">
              {confirmDelete ? (
                <div className="bt-confirm-del">
                  <button
                    type="button"
                    className="btn danger xs"
                    onClick={() => void handleDeleteTodo()}
                  >
                    确认删除
                  </button>
                  <button
                    type="button"
                    className="btn ghost xs"
                    onClick={() => setConfirmDelete(false)}
                  >
                    取消
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  className="icon-btn xs"
                  title={`删除事项 #${todo.seq}`}
                  aria-label={`删除事项 #${todo.seq}`}
                  onClick={() => setConfirmDelete(true)}
                >
                  <Trash size={13} strokeWidth={1.6} trigger="none" />
                </button>
              )}
            </div>
          )}
        </div>

        {loadingDetail && !todo ? (
          <div className="bt-empty-state">
            <LoaderCircle size={18} strokeWidth={1.7} className="spin" trigger="none" />
            <div className="bt-empty-sub">正在加载事项详情…</div>
          </div>
        ) : todo ? (
          <>
            <div className="bt-detail-scroll" ref={detailScrollRef}>
              {/* Title + Status Pill + Meta Line */}
              <div className="bt-detail-header">
                <h3 className="bt-detail-title">
                  <span className="bt-seq-hash mono">#{todo.seq}</span> {todo.title}
                </h3>

                <div className="bt-detail-status-row">
                  <div className="bt-status-picker" ref={statusMenuRef}>
                    <button
                      type="button"
                      className={`bt-status-pill tone-${statusMeta?.tone ?? 'muted'}`}
                      aria-haspopup="menu"
                      aria-expanded={statusMenuOpen}
                      disabled={updatingStatus}
                      onClick={() => setStatusMenuOpen((v) => !v)}
                    >
                      <StatusIcon status={todo.status} size={13} />
                      <span>{statusMeta?.label}</span>
                      <ChevronDown size={11} strokeWidth={1.8} trigger="none" />
                    </button>

                    {statusMenuOpen && (
                      <div className="bt-status-menu" role="menu" aria-label="切换事项状态">
                        {STATUS_OPTIONS.map((opt) => (
                          <button
                            key={opt.value}
                            type="button"
                            role="menuitem"
                            className={`bt-status-menu-item ${
                              todo.status === opt.value ? 'active' : ''
                            }`}
                            onClick={() => void handleStatusChange(opt.value)}
                          >
                            <StatusIcon status={opt.value} size={12} />
                            <span>{opt.label}</span>
                          </button>
                        ))}
                      </div>
                    )}
                  </div>

                  {isPendingDecisionTodo(todo) && (
                    <span className="bt-decision-badge">
                      <MessageCircleQuestion size={11} strokeWidth={1.8} trigger="none" />
                      <span>待拍板</span>
                    </span>
                  )}

                  <span className="bt-detail-submeta">
                    事项 {todo.seq} · {todo.threadTitle || '主聊天'} · {formatClockTime(todo.createdAt)}
                  </span>
                </div>
              </div>

              {/* Compact 2-Column Metadata Grid (Orca Style) */}
              <div className="bt-meta-grid">
                <div className="bt-meta-label">负责人</div>
                <div className="bt-meta-value">
                  <span className="bt-assignee-chip">
                    <TodoActorAvatar
                      actorKind="bot"
                      actorId={todo.botId}
                      actorHandle={todo.botHandle}
                      actorName={todo.botName}
                      fallbackBotId={todo.botId}
                      fallbackBotHandle={todo.botHandle}
                      bots={bots}
                      size={20}
                    />
                    <span className="bt-assignee-name">{todo.botName}</span>
                    {todo.botHandle && (
                      <span className="bt-assignee-handle mono">{todo.botHandle}</span>
                    )}
                  </span>
                </div>

                <div className="bt-meta-label">聊天</div>
                <div className="bt-meta-value">
                  {todo.threadId && onOpenThread ? (
                    <button
                      type="button"
                      className="bt-thread-link"
                      onClick={() => onOpenThread(todo.threadId)}
                    >
                      <MessageSquare size={12} strokeWidth={1.65} trigger="none" />
                      <span>{todo.threadTitle || '主聊天'}</span>
                      <ArrowUpRight size={11} strokeWidth={1.7} trigger="none" />
                    </button>
                  ) : (
                    <span className="bt-meta-plain">{todo.threadTitle || '主聊天'}</span>
                  )}
                </div>

                {todo.acceptanceCriteria?.trim() && (
                  <>
                    <div className="bt-meta-label">完成标准</div>
                    <div className="bt-meta-value bt-meta-ac">
                      <MarkdownContent
                        text={todo.acceptanceCriteria}
                        className="bt-ac-md"
                        onOpenFile={onOpenFile}
                        onOpenUrl={onOpenUrl}
                        onOpenTodo={onSelectTodo}
                      />
                    </div>
                  </>
                )}

                {todo.linkedSubtasks && todo.linkedSubtasks.length > 0 && (
                  <>
                    <div className="bt-meta-label">子任务</div>
                    <div className="bt-meta-value bt-subtask-pills">
                      {todo.linkedSubtasks.map((st) => (
                        <button
                          key={st.childThreadId}
                          type="button"
                          className={`bt-subtask-pill tone-${st.status}`}
                          title={`在右栏「子任务」Tab 查看 @${st.slug.replace(/^@/, '')}`}
                          onClick={() => onOpenSubtask?.(st.childThreadId)}
                        >
                          <span className={`bt-subtask-dot tone-${st.status}`} aria-hidden="true" />
                          <GitFork size={11} strokeWidth={1.6} trigger="none" />
                          <span className="mono">@{st.slug.replace(/^@/, '')}</span>
                          <span className="bt-subtask-pill-st">{subtaskStatusLabel(st.status)}</span>
                          <ArrowUpRight size={10} strokeWidth={1.7} trigger="none" />
                        </button>
                      ))}
                    </div>
                  </>
                )}
              </div>

              {/* Embedded Non-Blocking Sidebar Decision Card (AC-3) */}
              {hasPendingCard && activeQuestionSet && (
                <div className="bt-decision-embed">
                  <div className="bt-decision-embed-head">
                    <span className="bt-decision-embed-dot" aria-hidden="true" />
                    <span>待拍板决策 · 不阻塞主聊天</span>
                  </div>
                  <AskQuestionsCard
                    key={activeQuestionSet.id}
                    variant="card"
                    questionSet={activeQuestionSet}
                    submitting={submittingQuestionSetId === activeQuestionSet.id}
                    onSubmitAnswers={handleEmbeddedSubmitAnswers}
                    onOpenFile={onOpenFile}
                    onOpenUrl={onOpenUrl}
                  />
                </div>
              )}

              {/* Activity Timeline */}
              <div className="bt-section-title">活动</div>
              <div className="bt-activity-list">
                {activities.map((act) => (
                  <TodoActivityRow
                    key={act.id}
                    act={act}
                    todoBotId={todo.botId}
                    todoBotHandle={todo.botHandle}
                    linkedSubtasks={todo.linkedSubtasks}
                    bots={bots}
                    onSelectTodo={onSelectTodo}
                    onOpenSubtask={onOpenSubtask}
                    onOpenFile={onOpenFile}
                    onOpenUrl={onOpenUrl}
                  />
                ))}
              </div>
            </div>

            {/* Bottom Docked Comment Composer + `1 / N` Stepper (AC-7) */}
            <div className="bt-comment-dock">
              <div className="bt-comment-box">
                <textarea
                  className="bt-comment-input"
                  rows={1}
                  value={commentDraft}
                  disabled={sendingComment}
                  placeholder={silentComment ? '+ 添加备注...' : '+ 添加评论...'}
                  onChange={(e) => setCommentDraft(e.target.value)}
                  {...commentIme.compositionProps}
                  onKeyDown={(e) => {
                    if (commentIme.handleImeKeyDown(e)) return;
                    if (e.key === 'Enter' && !e.shiftKey) {
                      e.preventDefault();
                      void handleCommentSubmit(e.altKey ? true : undefined);
                    }
                  }}
                />
                <div className="bt-comment-actions">
                  {navTodos.length > 0 && navIndex >= 0 && (
                    <div className="bt-nav-stepper" aria-label="上下条事项切换">
                      <span className="bt-nav-count mono">
                        {navIndex + 1} / {navTodos.length}
                      </span>
                      <button
                        type="button"
                        className="icon-btn xs"
                        title="上一条事项"
                        aria-label="上一条事项"
                        disabled={navTodos.length <= 1}
                        onClick={() => handleStepTodo(-1)}
                      >
                        <ChevronUp size={13} strokeWidth={1.7} trigger="none" />
                      </button>
                      <button
                        type="button"
                        className="icon-btn xs"
                        title="下一条事项"
                        aria-label="下一条事项"
                        disabled={navTodos.length <= 1}
                        onClick={() => handleStepTodo(1)}
                      >
                        <ChevronDown size={13} strokeWidth={1.7} trigger="none" />
                      </button>
                    </div>
                  )}

                  <button
                    type="button"
                    className={`bt-silent-toggle ${silentComment ? 'active is-silent' : 'is-wake'}`}
                    data-mode={silentComment ? 'silent' : 'wake'}
                    title={
                      silentComment
                        ? '静默备注模式（不唤醒 Bot；点击切换回默认：Enter 唤醒 Bot，Alt+Enter 仅备注）'
                        : 'Enter 唤醒 Bot，Alt+Enter 仅备注（点击切换为静默备注模式）'
                    }
                    aria-label={
                      silentComment
                        ? '当前静默备注模式，点击切换为唤醒 Bot'
                        : '当前唤醒 Bot 模式，点击切换为静默备注'
                    }
                    aria-pressed={silentComment}
                    onClick={() => setSilentComment((v) => !v)}
                  >
                    {silentComment ? (
                      <BellOff size={13} strokeWidth={1.75} trigger="none" />
                    ) : (
                      <Bell size={13} strokeWidth={1.75} trigger="none" />
                    )}
                  </button>

                  <button
                    type="button"
                    className="bt-comment-send"
                    disabled={sendingComment || !commentDraft.trim()}
                    title={
                      silentComment
                        ? '保存静默备注（不唤醒 Bot）'
                        : '发送评论并唤醒 Bot（Alt+Enter 仅备注）'
                    }
                    aria-label="发送评论"
                    onClick={() => void handleCommentSubmit()}
                  >
                    <ArrowUp size={13} strokeWidth={2} trigger="none" />
                  </button>
                </div>
              </div>
            </div>
          </>
        ) : null}
      </div>
    );
  }

  /* ========================================================================
   * View 3: Todo List View
   * ======================================================================== */
  return (
    <div className={`bt-stage ${embeddedInBotDetail ? 'is-embedded' : ''}`}>
      <div className="bt-list-head">
        <div className="bt-filter-pills" role="tablist" aria-label="事项筛选">
          <button
            type="button"
            role="tab"
            aria-selected={statusFilter === 'all'}
            className={`bt-filter-pill ${statusFilter === 'all' ? 'active' : ''}`}
            onClick={() => setStatusFilter('all')}
          >
            全部 <span className="mono">{scopedTodos.length}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={statusFilter === 'decision'}
            className={`bt-filter-pill bt-filter-pill-decision ${
              statusFilter === 'decision' ? 'active' : ''
            } ${pendingDecisionCount > 0 ? 'has-pending' : ''}`}
            title={
              pendingDecisionCount > 0
                ? `${pendingDecisionCount} 项事项待拍板`
                : '筛选待拍板事项'
            }
            onClick={() => setStatusFilter('decision')}
          >
            {pendingDecisionCount > 0 && (
              <span className="bt-filter-decision-dot" aria-hidden="true" />
            )}
            <span>待拍板</span>
            <span className="bt-filter-decision-count mono">{pendingDecisionCount}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={statusFilter === 'active'}
            className={`bt-filter-pill ${statusFilter === 'active' ? 'active' : ''}`}
            onClick={() => setStatusFilter('active')}
          >
            进行中 <span className="mono">{activeCount}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={statusFilter === 'closed'}
            className={`bt-filter-pill ${statusFilter === 'closed' ? 'active' : ''}`}
            onClick={() => setStatusFilter('closed')}
          >
            已完成 <span className="mono">{closedCount}</span>
          </button>
        </div>

        <button
          type="button"
          className="btn ghost xs bt-new-btn"
          onClick={() => setCreateOpen((v) => !v)}
        >
          {createOpen ? (
            <>
              <X size={12} strokeWidth={1.7} trigger="none" />
              <span>收起</span>
            </>
          ) : (
            <>
              <Plus size={12} strokeWidth={1.7} trigger="none" />
              <span>新建</span>
            </>
          )}
        </button>
      </div>

      {globalScope && botId && (
        <div className="bt-scope-bar" role="group" aria-label="事项范围">
          <button
            type="button"
            className={`bt-scope-pill ${effectiveBotScope === 'all' ? 'active' : ''}`}
            title={
              globalPendingDecisionCount > 0
                ? `全部事项（含 ${globalPendingDecisionCount} 项待拍板）`
                : '查看全部 Bot 的事项'
            }
            aria-pressed={effectiveBotScope === 'all'}
            onClick={() => setBotScope('all')}
          >
            <span>全部事项</span>
            {effectiveBotScope === 'current_bot' &&
              globalPendingDecisionCount > pendingDecisionCount && (
                <span className="bt-scope-decision-dot" aria-hidden="true" />
              )}
            <span className="mono">{rawTodos.length}</span>
          </button>
          <button
            type="button"
            className={`bt-scope-pill ${effectiveBotScope === 'current_bot' ? 'active' : ''}`}
            title={
              activeScopeBot
                ? `仅查看当前 Bot（${activeScopeBot.name}）的事项`
                : '仅查看当前 Bot 的事项'
            }
            aria-pressed={effectiveBotScope === 'current_bot'}
            onClick={() => setBotScope('current_bot')}
          >
            <span>当前 Bot{activeScopeBot ? ` · ${activeScopeBot.name}` : ''}</span>
            <span className="mono">{currentBotTodoCount}</span>
          </button>
        </div>
      )}

      {createOpen && (
        <div className="bt-create-form">
          <input
            type="text"
            className="field-input sm"
            value={createTitle}
            disabled={creating}
            placeholder="输入事项标题…"
            onChange={(e) => setCreateTitle(e.target.value)}
            {...createIme.compositionProps}
            onKeyDown={(e) => {
              if (createIme.handleImeKeyDown(e)) return;
              if (e.key === 'Enter') {
                e.preventDefault();
                void handleCreateSubmit();
              } else if (e.key === 'Escape') {
                setCreateOpen(false);
              }
            }}
          />
          <textarea
            className="field-input sm bt-create-ac"
            rows={2}
            value={createAc}
            disabled={creating}
            placeholder="可选：完成标准（AC）…"
            onChange={(e) => setCreateAc(e.target.value)}
          />
          <div className="bt-create-actions">
            <button
              type="button"
              className="btn primary xs"
              disabled={creating || !createTitle.trim()}
              onClick={() => void handleCreateSubmit()}
            >
              {creating ? '创建中…' : '创建事项'}
            </button>
          </div>
        </div>
      )}

      <div className="bt-list-scroll">
        {loadingList && filteredTodos.length === 0 ? (
          <div className="bt-empty-state">
            <LoaderCircle size={16} strokeWidth={1.7} className="spin" trigger="none" />
            <div className="bt-empty-sub">正在加载事项…</div>
          </div>
        ) : filteredTodos.length === 0 ? (
          <div className="bt-empty-state">
            <CircleCheck size={20} strokeWidth={1.5} className="bt-ico-muted" trigger="none" />
            <div className="bt-empty-title">
              {statusFilter === 'decision' ? '当前没有待拍板事项' : '暂无事项'}
            </div>
            <div className="bt-empty-sub">
              {statusFilter === 'decision'
                ? effectiveBotScope === 'current_bot' && globalPendingDecisionCount > 0
                  ? `当前 Bot 无待拍板项，全局还有 ${globalPendingDecisionCount} 项待拍板事项。`
                  : '所有待决策问题均已处理，可切回「全部」或「进行中」查看其余事项。'
                : 'Bot 处理复杂任务或发起侧栏拍板时会自动在此建单追踪，也可点右上角「新建」。'}
            </div>
            {statusFilter === 'decision' && (
              <div className="bt-empty-actions">
                {effectiveBotScope === 'current_bot' && globalPendingDecisionCount > 0 && (
                  <button
                    type="button"
                    className="btn secondary xs"
                    onClick={() => setBotScope('all')}
                  >
                    查看全部 Bot（{globalPendingDecisionCount} 项待拍板）
                  </button>
                )}
                <button
                  type="button"
                  className="btn ghost xs"
                  onClick={() => setStatusFilter('all')}
                >
                  查看全部事项
                </button>
              </div>
            )}
          </div>
        ) : (
          filteredTodos.map((item) => {
            const meta = getBotTodoStatusMeta(item.status);
            const hasPending = isPendingDecisionTodo(item);
            return (
              <button
                key={item.id}
                type="button"
                className={`bt-list-row ${hasPending ? 'has-decision' : ''}`}
                onClick={() => onSelectTodo(String(item.seq))}
              >
                <span className="bt-list-row-ico">
                  <StatusIcon status={item.status} size={14} />
                </span>
                <div className="bt-list-row-body">
                  <div className="bt-list-row-top">
                    <span className="bt-list-row-seq mono">#{item.seq}</span>
                    <span className="bt-list-row-title">{item.title}</span>
                  </div>
                  <div className="bt-list-row-meta">
                    {!embeddedInBotDetail && (item.botName || item.botHandle) && (
                      <span
                        className="bt-list-owner"
                        title={`${item.botName || ''}${item.botHandle ? ` ${item.botHandle}` : ''}`.trim()}
                      >
                        <TodoActorAvatar
                          actorKind="bot"
                          actorId={item.botId}
                          actorHandle={item.botHandle}
                          actorName={item.botName}
                          fallbackBotId={item.botId}
                          fallbackBotHandle={item.botHandle}
                          bots={bots}
                          size={16}
                        />
                        <span className="bt-list-owner-name">
                          {item.botName || item.botHandle}
                        </span>
                      </span>
                    )}
                    <span className={`bt-list-status tone-${meta.tone}`}>{meta.label}</span>
                    {hasPending && (
                      <span className="bt-decision-badge compact">待拍板</span>
                    )}
                    {item.linkedSubtasks && item.linkedSubtasks.length > 0 && (
                      <span className="bt-list-subcount mono">
                        <GitFork size={10} strokeWidth={1.6} trigger="none" />
                        {item.linkedSubtasks.length}
                      </span>
                    )}
                    <span className="bt-list-time mono">{formatClockTime(item.updatedAt)}</span>
                  </div>
                </div>
              </button>
            );
          })
        )}
      </div>
    </div>
  );
}

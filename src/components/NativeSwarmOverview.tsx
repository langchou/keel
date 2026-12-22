import React, { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import {
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CircleMinus,
  CirclePause,
  CircleStop,
  GitBranch,
  Image as ImageIcon,
  LoaderCircle,
  MessageSquare,
  Send,
  Users,
  Waypoints,
  X,
} from 'lucide-react';
import { useImeGuard } from '../lib/ime';
import { ipc } from '../lib/ipc';
import type { DiffFile, EngineId, GitDiffResponse, WorktreeRichStatus } from '../types/ipc';
import {
  EntityMonogram,
  EntityMonogramStack,
  type EntityMonogramStackItem,
  type EntityMonogramStatus,
} from './EntityMonogram';
import { SlidingIndicator } from './motion/SlidingIndicator';
import {
  SwarmWorkerInspector,
  type SwarmInspectableWorker,
  type SwarmInspectorBoardPost,
  type SwarmWorkerActionResult,
} from './SwarmWorkerInspector';
import { ModelLogo, VendorLogo } from './VendorLogo';
import '../styles/task-swarm-orca.css';

export interface SwarmOverviewThreadGroup {
  id: string;
  title: string;
  goal?: string;
  tasks: string[];
}

export interface SwarmOverviewMember {
  id?: string;
  name: string;
  role?: string;
  engine?: EngineId | null;
  model?: string;
  state:
    | 'working'
    | 'waiting'
    | 'blocked'
    | 'starting'
    | 'stopped'
    | 'killed'
    | 'done'
    | 'run'
    | 'gate'
    | 'wait'
    | string;
  summary?: string;
  workspace?: string;
  worktreePath?: string | null;
  branch?: string | null;
  baseBranch?: string | null;
  isMainWorktree?: boolean;
  dirtyCount?: number | null;
  isDirty?: boolean | null;
  ahead?: number | null;
  behind?: number | null;
  add?: number | null;
  del?: number | null;
  elapsed?: string | null;
  logs?: string[];
}

export interface SwarmOverviewBoardPost {
  seq: number;
  agent: string;
  text: string;
  time?: string;
  kind?: string;
}

export interface SwarmOverviewScreenshot {
  path: string;
  caption: string;
  agent?: string;
  seq?: number;
}

export interface NativeSwarmOverviewProps {
  source: 'native_agy' | 'keel_mcp';
  title?: string;
  goalTitle?: string;
  goalLine?: string;
  repoPath?: string;
  tasksMap?: Record<string, string>;
  threads?: SwarmOverviewThreadGroup[];
  members: SwarmOverviewMember[];
  board: SwarmOverviewBoardPost[];
  screenshots?: SwarmOverviewScreenshot[];
  onSelectMember?: (memberName: string) => void;
  onPostBoardMessage?: (text: string) => Promise<void>;
  onInspectorOpenChange?: (open: boolean) => void;
  onLoadWorkerDiff?: (
    worktreePath: string,
  ) => Promise<GitDiffResponse | DiffFile[] | null | undefined>;
  onMergeWorker?: (
    worktreePath: string,
    branch: string,
  ) => Promise<SwarmWorkerActionResult> | SwarmWorkerActionResult;
  onDiscardWorker?: (
    worktreePath: string,
  ) => Promise<SwarmWorkerActionResult> | SwarmWorkerActionResult;
}

type SwarmTabId = 'overview' | 'roster' | 'board';

type NormalizedMemberTone =
  | 'working'
  | 'starting'
  | 'waiting'
  | 'blocked'
  | 'done'
  | 'stopped'
  | 'killed'
  | 'failed'
  | 'neutral';

interface MemberStateMeta {
  tone: NormalizedMemberTone;
  label: string;
  raw: string;
}

function normalizeMemberState(raw: string): MemberStateMeta {
  const s = (raw || '').trim().toLowerCase();
  if (s === 'working' || s === 'run' || s === 'running' || s === 'active') {
    return { tone: 'working', label: '运行中', raw: s || 'working' };
  }
  if (s === 'starting' || s === 'booting' || s === 'spawning') {
    return { tone: 'starting', label: '启动中', raw: s };
  }
  if (s === 'waiting' || s === 'wait' || s === 'idle') {
    return { tone: 'waiting', label: '待命', raw: s };
  }
  if (s === 'blocked' || s === 'gate' || s === 'waiting_reply') {
    return { tone: 'blocked', label: '待确认', raw: s };
  }
  if (s === 'done' || s === 'completed' || s === 'finished') {
    return { tone: 'done', label: '已完成', raw: s };
  }
  if (s === 'stopped' || s === 'paused') {
    return { tone: 'stopped', label: '已停止', raw: s };
  }
  if (s === 'killed' || s === 'terminated' || s === 'cancelled') {
    return { tone: 'killed', label: '已结束', raw: s };
  }
  if (s === 'failed' || s === 'error') {
    return { tone: 'failed', label: '异常', raw: s };
  }
  return { tone: 'neutral', label: raw || '未知', raw: s || 'unknown' };
}

function memberToneToMonogramStatus(tone: NormalizedMemberTone): EntityMonogramStatus {
  if (tone === 'working') return 'working';
  if (tone === 'starting') return 'starting';
  if (tone === 'waiting') return 'waiting';
  if (tone === 'blocked') return 'blocked';
  if (tone === 'done') return 'done';
  if (tone === 'failed') return 'error';
  return 'idle';
}

function isCoordinatorAgent(name: string, role?: string): boolean {
  const clean = (name || '').trim().toLowerCase().replace(/^@+/, '');
  if (clean === 'coordinator' || clean.startsWith('coordinator-')) return true;
  const cleanRole = (role || '').trim().toLowerCase();
  return cleanRole === 'coordinator' || cleanRole === '总控';
}

function formatBoardKind(kind?: string): string | null {
  if (!kind) return null;
  const k = kind.trim().toLowerCase();
  if (!k || k === 'message' || k === 'post') return null;
  if (k === 'brief') return '任务分配';
  if (k === 'decision') return '决策';
  if (k === 'done' || k === 'result') return '结果';
  if (k === 'system' || k === 'status') return '系统';
  if (k === 'blocker' || k === 'alert') return '阻塞';
  return kind;
}

function basenameOfPath(rawPath: string): string {
  const norm = rawPath.replace(/\\/g, '/').replace(/\/+$/, '');
  const idx = norm.lastIndexOf('/');
  return idx >= 0 ? norm.slice(idx + 1) : norm;
}

function isDirectImageUrl(path: string): boolean {
  return /^(data:|https?:\/\/|blob:|asset:\/\/)/i.test(path);
}

const screenshotPreviewCache = new Map<string, string>();

function SwarmStatePill({ state, compact = false }: { state: string; compact?: boolean }) {
  const meta = normalizeMemberState(state);
  return (
    <span
      className={`nsw-state-pill tone-${meta.tone} ${compact ? 'is-compact' : ''}`}
      title={meta.raw}
    >
      {meta.tone === 'working' ? (
        <LoaderCircle size={11} strokeWidth={1.85} className="run-icon" />
      ) : meta.tone === 'starting' ? (
        <LoaderCircle size={11} strokeWidth={1.85} className="tcb-spin" />
      ) : meta.tone === 'done' ? (
        <CircleCheck size={11} strokeWidth={1.8} />
      ) : meta.tone === 'blocked' || meta.tone === 'failed' ? (
        <CircleAlert size={11} strokeWidth={1.8} />
      ) : meta.tone === 'stopped' ? (
        <CirclePause size={11} strokeWidth={1.7} />
      ) : meta.tone === 'killed' ? (
        <CircleStop size={11} strokeWidth={1.7} />
      ) : meta.tone === 'waiting' ? (
        <span className="nsw-wait-dot" aria-hidden="true" />
      ) : (
        <CircleMinus size={11} strokeWidth={1.6} />
      )}
      <span>{meta.label}</span>
    </span>
  );
}

function SwarmScreenshotThumb({
  shot,
  onOpen,
}: {
  shot: SwarmOverviewScreenshot;
  onOpen: (shot: SwarmOverviewScreenshot, resolvedSrc: string | null) => void;
}) {
  const direct = isDirectImageUrl(shot.path) ? shot.path : null;
  const cached = direct ?? screenshotPreviewCache.get(shot.path) ?? null;
  const [src, setSrc] = useState<string | null>(cached);

  useEffect(() => {
    if (direct) {
      setSrc(direct);
      return;
    }
    const hit = screenshotPreviewCache.get(shot.path);
    if (hit) {
      setSrc(hit);
      return;
    }
    setSrc(null);
    let alive = true;
    void ipc.readImagePreview(shot.path).then((url) => {
      if (!alive || !url) return;
      screenshotPreviewCache.set(shot.path, url);
      setSrc(url);
    });
    return () => {
      alive = false;
    };
  }, [direct, shot.path]);

  const fileName = basenameOfPath(shot.path);

  return (
    <button
      type="button"
      className="nsw-shot-card"
      title={shot.caption || fileName}
      onClick={() => onOpen(shot, src)}
    >
      <div className="nsw-shot-media">
        {src ? (
          <img src={src} alt={shot.caption || fileName} loading="lazy" draggable={false} />
        ) : (
          <div className="nsw-shot-placeholder" aria-hidden="true">
            <ImageIcon size={18} strokeWidth={1.5} />
            <span className="mono">{fileName}</span>
          </div>
        )}
      </div>
      <div className="nsw-shot-info">
        <div className="nsw-shot-caption">{shot.caption || fileName}</div>
        {(shot.agent || typeof shot.seq === 'number') && (
          <div className="nsw-shot-meta mono">
            {shot.agent && <span className="nsw-shot-agent">@{shot.agent}</span>}
            {typeof shot.seq === 'number' && <span className="nsw-shot-seq">#{shot.seq}</span>}
          </div>
        )}
      </div>
    </button>
  );
}

function renderBoardPostRichText(
  text: string,
  options: {
    knownMembers: Set<string>;
    existingSeqs: Set<number>;
    onSelectMember?: (memberName: string) => void;
    onJumpSeq: (seq: number) => void;
  },
): React.ReactNode {
  const tokenRegex = /(`[^`\n]+`|@[a-zA-Z0-9_-]+|\[done\]|#[0-9]+\b)/g;
  const parts = text.split(tokenRegex);
  return parts.map((part, idx) => {
    if (!part) return null;
    if (part.startsWith('`') && part.endsWith('`') && part.length >= 2) {
      return (
        <code key={idx} className="nsw-inline-code">
          {part.slice(1, -1)}
        </code>
      );
    }
    if (part === '[done]') {
      return (
        <span key={idx} className="nsw-done-tag mono">
          [done]
        </span>
      );
    }
    if (/^@[a-zA-Z0-9_-]+$/.test(part)) {
      const prev = idx > 0 ? parts[idx - 1] : '';
      if (prev && /[a-zA-Z0-9_.-]$/.test(prev)) {
        return <React.Fragment key={idx}>{part}</React.Fragment>;
      }
      const targetName = part.slice(1);
      const isAll = targetName === 'all';
      const clickable = !isAll && Boolean(options.onSelectMember) && options.knownMembers.has(targetName);
      if (clickable && options.onSelectMember) {
        return (
          <button
            key={idx}
            type="button"
            className="swarm-mention-pill is-clickable"
            onClick={() => options.onSelectMember?.(targetName)}
          >
            {part}
          </button>
        );
      }
      return (
        <span key={idx} className={`swarm-mention-pill ${isAll ? 'is-broadcast' : ''}`}>
          {part}
        </span>
      );
    }
    if (/^#[0-9]+$/.test(part)) {
      const prev = idx > 0 ? parts[idx - 1] : '';
      const seqNum = Number.parseInt(part.slice(1), 10);
      if ((!prev || !/[a-zA-Z0-9_]$/.test(prev)) && options.existingSeqs.has(seqNum)) {
        return (
          <button
            key={idx}
            type="button"
            className="nsw-seq-ref mono"
            title={`跳转到消息 #${seqNum}`}
            onClick={() => options.onJumpSeq(seqNum)}
          >
            {part}
          </button>
        );
      }
      return <React.Fragment key={idx}>{part}</React.Fragment>;
    }
    return <React.Fragment key={idx}>{part}</React.Fragment>;
  });
}

export const NativeSwarmOverview = React.memo(function NativeSwarmOverview({
  source,
  title,
  goalTitle,
  goalLine,
  repoPath,
  tasksMap,
  threads,
  members,
  board,
  screenshots,
  onSelectMember,
  onPostBoardMessage,
  onInspectorOpenChange,
  onLoadWorkerDiff,
  onMergeWorker,
  onDiscardWorker,
}: NativeSwarmOverviewProps) {
  const [activeTab, setActiveTab] = useState<SwarmTabId>('overview');
  const [draft, setDraft] = useState('');
  const [posting, setPosting] = useState(false);
  const [postError, setPostError] = useState<string | null>(null);
  const [highlightedSeq, setHighlightedSeq] = useState<number | null>(null);
  const [inspectedMemberName, setInspectedMemberName] = useState<string | null>(null);
  const [richWorktrees, setRichWorktrees] = useState<WorktreeRichStatus[]>([]);
  const [lightbox, setLightbox] = useState<{
    shot: SwarmOverviewScreenshot;
    src: string | null;
  } | null>(null);

  const instanceId = useId();
  const ime = useImeGuard();
  const postRefs = useRef<Map<number, HTMLDivElement>>(new Map());
  const highlightTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (highlightTimerRef.current !== null) {
        window.clearTimeout(highlightTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (!lightbox) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setLightbox(null);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [lightbox]);

  const memberMap = useMemo(() => {
    const map = new Map<string, SwarmOverviewMember>();
    for (const m of members) {
      map.set(m.name, m);
    }
    return map;
  }, [members]);

  const knownMembers = useMemo(() => new Set(members.map((m) => m.name)), [members]);
  const existingSeqs = useMemo(() => new Set(board.map((p) => p.seq)), [board]);

  const handleInspectMember = useCallback(
    (memberName: string) => {
      const clean = memberName.replace(/^@/, '');
      setInspectedMemberName(clean);
      onSelectMember?.(clean);
    },
    [onSelectMember],
  );

  // Hydrate live Git worktree rich status when inspecting a worker
  useEffect(() => {
    const cleanRepo = repoPath?.trim();
    if (!inspectedMemberName || !cleanRepo) return;
    let cancelled = false;
    void ipc
      .worktreeRichStatus(cleanRepo)
      .then((list) => {
        if (!cancelled && Array.isArray(list)) {
          setRichWorktrees(list);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [inspectedMemberName, repoPath]);

  const inspectedWorker = useMemo<SwarmInspectableWorker | null>(() => {
    if (!inspectedMemberName) return null;
    const member = memberMap.get(inspectedMemberName);
    if (!member) return null;

    const looksLikePath = (val?: string | null): boolean =>
      Boolean(val && (/^[/~]/.test(val.trim()) || /^[A-Za-z]:[\\/]/.test(val.trim())));

    const explicitWtPath =
      member.worktreePath?.trim() ||
      (looksLikePath(member.workspace) ? member.workspace?.trim() || null : null);
    const explicitBranch =
      member.branch?.trim() ||
      (!looksLikePath(member.workspace) &&
      member.workspace &&
      !['inherit', 'share', 'branch'].includes(member.workspace.trim().toLowerCase())
        ? member.workspace.trim()
        : null);

    const matchedWt =
      richWorktrees.find((wt) => {
        if (explicitWtPath && wt.path === explicitWtPath) return true;
        if (explicitBranch && wt.branch === explicitBranch) return true;
        const lowerName = member.name.toLowerCase();
        const lowerBranch = wt.branch.toLowerCase();
        const lowerPath = wt.path.toLowerCase();
        return (
          lowerBranch.includes(lowerName) ||
          lowerPath.includes(`swarm-${lowerName}`) ||
          lowerPath.endsWith(`/${lowerName}`)
        );
      }) ?? null;

    return {
      id: member.id ?? member.name,
      name: member.name,
      role: member.role ?? null,
      engine: member.engine ?? null,
      model: member.model ?? null,
      state: member.state,
      summary: member.summary ?? tasksMap?.[member.name] ?? null,
      worktreePath: explicitWtPath ?? matchedWt?.path ?? (repoPath?.trim() || null),
      branch: explicitBranch ?? matchedWt?.branch ?? null,
      baseBranch: member.baseBranch ?? null,
      isMainWorktree: member.isMainWorktree ?? matchedWt?.isMain ?? false,
      dirtyCount: member.dirtyCount ?? matchedWt?.dirtyCount ?? null,
      isDirty: member.isDirty ?? (matchedWt ? matchedWt.dirtyCount > 0 : null),
      ahead: member.ahead ?? matchedWt?.ahead ?? null,
      behind: member.behind ?? matchedWt?.behind ?? null,
      add: member.add ?? null,
      del: member.del ?? null,
      elapsed: member.elapsed ?? null,
      logs: member.logs,
    };
  }, [inspectedMemberName, memberMap, repoPath, richWorktrees, tasksMap]);

  useEffect(() => {
    onInspectorOpenChange?.(Boolean(inspectedWorker));
    return () => {
      onInspectorOpenChange?.(false);
    };
  }, [inspectedWorker, onInspectorOpenChange]);

  const inspectorBoardPosts = useMemo<SwarmInspectorBoardPost[]>(
    () =>
      board.map((p) => ({
        seq: p.seq,
        agent: p.agent,
        text: p.text,
        time: p.time ?? null,
        kind: p.kind ?? null,
      })),
    [board],
  );

  const defaultLoadWorkerDiff = useCallback(
    async (wtPath: string) => {
      if (onLoadWorkerDiff) return onLoadWorkerDiff(wtPath);
      return ipc.gitDiffScoped(wtPath, 'all');
    },
    [onLoadWorkerDiff],
  );

  const defaultMergeWorker = useCallback(
    async (wtPath: string, branch: string): Promise<SwarmWorkerActionResult> => {
      if (onMergeWorker) return onMergeWorker(wtPath, branch);
      const targetRepo = repoPath?.trim() || wtPath;
      const res = await ipc.worktreeMergeBack(targetRepo, branch);
      return { ok: res.ok, message: res.message };
    },
    [onMergeWorker, repoPath],
  );

  const defaultDiscardWorker = useCallback(
    async (wtPath: string): Promise<SwarmWorkerActionResult> => {
      if (onDiscardWorker) return onDiscardWorker(wtPath);
      const targetRepo = repoPath?.trim() || wtPath;
      await ipc.worktreeRemove(targetRepo, wtPath, true);
      setRichWorktrees((prev) => prev.filter((w) => w.path !== wtPath));
      setInspectedMemberName(null);
      return { ok: true, message: '已丢弃改动并清理 Worktree' };
    },
    [onDiscardWorker, repoPath],
  );

  const stats = useMemo(() => {
    let working = 0;
    let blocked = 0;
    let done = 0;
    for (const m of members) {
      const tone = normalizeMemberState(m.state).tone;
      if (tone === 'working' || tone === 'starting') working += 1;
      else if (tone === 'blocked' || tone === 'failed') blocked += 1;
      else if (tone === 'done') done += 1;
    }
    return { working, blocked, done, total: members.length };
  }, [members]);

  const groupedOverview = useMemo(() => {
    const hasExplicitThreads = Boolean(threads && threads.length > 0);
    if (hasExplicitThreads && threads) {
      const assigned = new Set<string>();
      for (const group of threads) {
        for (const name of group.tasks) {
          assigned.add(name);
        }
      }
      const extras = members.filter((m) => !assigned.has(m.name)).map((m) => m.name);
      return extras.length > 0
        ? [...threads, { id: '__unassigned__', title: '其他成员', tasks: extras }]
        : threads;
    }

    const fallbackNames: string[] = [];
    const seen = new Set<string>();
    for (const m of members) {
      if (!seen.has(m.name)) {
        seen.add(m.name);
        fallbackNames.push(m.name);
      }
    }
    if (tasksMap) {
      for (const name of Object.keys(tasksMap)) {
        if (!seen.has(name)) {
          seen.add(name);
          fallbackNames.push(name);
        }
      }
    }
    return fallbackNames.length > 0
      ? [{ id: '__all__', title: '任务成员', tasks: fallbackNames }]
      : [];
  }, [members, tasksMap, threads]);

  const groupStackItemsById = useMemo(() => {
    const map = new Map<string, ReadonlyArray<EntityMonogramStackItem>>();
    for (const group of groupedOverview) {
      if (group.tasks.length <= 1) continue;
      map.set(
        group.id,
        group.tasks.map((memberName) => {
          const m = memberMap.get(memberName);
          const isCoordMember = isCoordinatorAgent(memberName, m?.role);
          return {
            id: memberName,
            seed: memberName,
            label: memberName,
            variant: isCoordMember ? 'coordinator' : 'default',
            title: `@${memberName}`,
          };
        }),
      );
    }
    return map;
  }, [groupedOverview, memberMap]);

  useEffect(() => {
    if (activeTab !== 'board' || highlightedSeq === null) return;
    const el = postRefs.current.get(highlightedSeq);
    if (el) {
      el.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
    }
  }, [activeTab, highlightedSeq]);

  const handleJumpSeq = useCallback((seq: number) => {
    setActiveTab('board');
    setHighlightedSeq(seq);
    if (highlightTimerRef.current !== null) {
      window.clearTimeout(highlightTimerRef.current);
    }
    highlightTimerRef.current = window.setTimeout(() => {
      setHighlightedSeq((curr) => (curr === seq ? null : curr));
      highlightTimerRef.current = null;
    }, 1800);
  }, []);

  const handlePostSubmit = async () => {
    if (!onPostBoardMessage || posting) return;
    const clean = draft.trim();
    if (!clean) return;
    setPosting(true);
    setPostError(null);
    try {
      await onPostBoardMessage(clean);
      setDraft('');
    } catch (err) {
      setPostError(err instanceof Error ? err.message : '发送失败，请重试');
    } finally {
      setPosting(false);
    }
  };

  const resolvedGoalTitle = goalTitle || title || '协同任务概览';
  const sourceLabel = source === 'native_agy' ? 'Antigravity Swarm' : 'Keel Swarm';

  return (
    <div className="nsw-root" data-source={source}>
      {/* Top Bar: Title + Orca Segmented Switcher */}
      <div className="nsw-topbar">
        <div className="nsw-seg" role="tablist" aria-label="协同视图切换">
          {(
            [
              { id: 'overview' as const, zh: '概览', en: 'Overview', count: null },
              { id: 'roster' as const, zh: '成员', en: 'Roster', count: members.length },
              { id: 'board' as const, zh: '讨论板', en: 'Board', count: board.length },
            ] as const
          ).map((tab) => {
            const active = activeTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                id={`${instanceId}-tab-${tab.id}`}
                aria-selected={active}
                aria-controls={`${instanceId}-panel-${tab.id}`}
                className={`nsw-seg-btn ${active ? 'is-active' : ''}`}
                onClick={() => setActiveTab(tab.id)}
              >
                {active && <SlidingIndicator layoutId={`${instanceId}-seg-pill`} className="nsw-seg-pill" />}
                <span className="nsw-seg-label">
                  <span>{tab.zh}</span>
                  <span className="nsw-seg-en">{tab.en}</span>
                  {tab.count !== null && (
                    <span className="nsw-seg-count mono">({tab.count})</span>
                  )}
                </span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Overview Tab */}
      {activeTab === 'overview' && (
        <div
          id={`${instanceId}-panel-overview`}
          role="tabpanel"
          aria-labelledby={`${instanceId}-tab-overview`}
          className="nsw-body"
        >
          {/* Goal Header Card */}
          <div className="nsw-goal-card">
            <div className="nsw-goal-head">
              <div className="nsw-goal-badges">
                <span className={`nsw-source-badge is-${source}`}>
                  {source === 'native_agy' ? (
                    <VendorLogo vendor="antigravity" size={13} title="Antigravity Swarm" />
                  ) : (
                    <Waypoints size={13} strokeWidth={1.7} />
                  )}
                  <span>{sourceLabel}</span>
                </span>
                {title && goalTitle && title !== goalTitle && (
                  <span className="nsw-swarm-eyebrow" title={title}>
                    {title}
                  </span>
                )}
              </div>

              <div className="nsw-goal-stats mono">
                {stats.working > 0 && (
                  <span className="nsw-stat-chip is-working">
                    <span className="nsw-live-dot" aria-hidden="true" />
                    {stats.working} 运行中
                  </span>
                )}
                {stats.blocked > 0 && (
                  <span className="nsw-stat-chip is-blocked">{stats.blocked} 待确认</span>
                )}
                <span className="nsw-stat-chip is-muted">
                  {stats.working > 0 && stats.done === 0
                    ? `共 ${stats.total} 成员`
                    : `${stats.done}/${stats.total} 成员完成`}
                </span>
              </div>
            </div>

            <h3 className="nsw-goal-title">{resolvedGoalTitle}</h3>
            {goalLine && <p className="nsw-goal-line">{goalLine}</p>}
          </div>

          {/* Outcome-Grouped Thread Cards */}
          {groupedOverview.length === 0 ? (
            <div className="nsw-empty">
              <Users size={18} strokeWidth={1.5} />
              <div className="nsw-empty-title">暂无分组线程</div>
              <div className="nsw-empty-sub">分配任务成员后将在此按目标归类展示进度</div>
            </div>
          ) : (
            <div className="nsw-threads">
              {groupedOverview.map((group) => {
                let workingInGroup = 0;
                let blockedInGroup = 0;
                let doneInGroup = 0;
                for (const name of group.tasks) {
                  const tone = normalizeMemberState(memberMap.get(name)?.state ?? '').tone;
                  if (tone === 'working' || tone === 'starting') workingInGroup += 1;
                  else if (tone === 'blocked' || tone === 'failed') blockedInGroup += 1;
                  else if (tone === 'done') doneInGroup += 1;
                }
                const allDoneInGroup = group.tasks.length > 0 && doneInGroup === group.tasks.length;
                const stackItems = groupStackItemsById.get(group.id);

                return (
                  <section key={group.id} className="nsw-thread-card">
                    <header className="nsw-thread-head">
                      <div className="nsw-thread-title-row">
                        <h4 className="nsw-thread-title">{group.title}</h4>
                        <span className="nsw-thread-stats mono">
                          {stackItems && (
                            <EntityMonogramStack
                              size={16}
                              maxVisible={4}
                              items={stackItems}
                            />
                          )}
                          {workingInGroup > 0 && (
                            <span className="nsw-thread-working">
                              <span className="nsw-live-dot" aria-hidden="true" />
                              {workingInGroup} 运行中
                            </span>
                          )}
                          {blockedInGroup > 0 && (
                            <span className="nsw-thread-blocked">{blockedInGroup} 待确认</span>
                          )}
                          {doneInGroup > 0 ? (
                            <span className={allDoneInGroup ? 'nsw-thread-done' : 'nsw-thread-count'}>
                              {doneInGroup}/{group.tasks.length} 完成
                            </span>
                          ) : workingInGroup === 0 && blockedInGroup === 0 ? (
                            <span className="nsw-thread-count">
                              {doneInGroup}/{group.tasks.length}
                            </span>
                          ) : group.tasks.length > workingInGroup + blockedInGroup ? (
                            <span className="nsw-thread-count">共 {group.tasks.length}</span>
                          ) : null}
                        </span>
                      </div>
                      {group.goal && <p className="nsw-thread-goal">{group.goal}</p>}
                    </header>

                    <div className="nsw-thread-tasks">
                      {group.tasks.map((memberName) => {
                        const member = memberMap.get(memberName);
                        const stateStr = member?.state ?? 'waiting';
                        const memberMeta = normalizeMemberState(stateStr);
                        const isCoord = isCoordinatorAgent(memberName, member?.role);
                        const taskDesc = tasksMap?.[memberName] ?? member?.summary ?? '';
                        const clickable = Boolean(member || onSelectMember);
                        const content = (
                          <>
                            <span className="nsw-task-leading">
                              <EntityMonogram
                                seed={memberName}
                                label={memberName}
                                size={24}
                                status={memberToneToMonogramStatus(memberMeta.tone)}
                                variant={isCoord ? 'coordinator' : 'default'}
                                showDoneCheck
                                title={`@${memberName}`}
                              />
                            </span>
                            <div className="nsw-task-main">
                              <div className="nsw-task-ident">
                                <span className="nsw-member-name mono">{memberName}</span>
                                {isCoord && <span className="nsw-coord-badge">总控</span>}
                                {member?.role && member.role !== memberName && !isCoord && (
                                  <span className="nsw-member-role">{member.role}</span>
                                )}
                              </div>
                              {taskDesc && (
                                <div className="nsw-task-desc" title={taskDesc}>
                                  {taskDesc}
                                </div>
                              )}
                            </div>
                            <div className="nsw-task-right">
                              <SwarmStatePill state={stateStr} compact />
                              {clickable && (
                                <ChevronRight
                                  size={13}
                                  strokeWidth={1.65}
                                  className="nsw-row-chevron"
                                />
                              )}
                            </div>
                          </>
                        );

                        return clickable ? (
                          <button
                            key={memberName}
                            type="button"
                            className="nsw-task-row is-clickable"
                            title={`检视 @${memberName} 工作区 Diff 与动态`}
                            onClick={() => handleInspectMember(memberName)}
                          >
                            {content}
                          </button>
                        ) : (
                          <div key={memberName} className="nsw-task-row">
                            {content}
                          </div>
                        );
                      })}
                    </div>
                  </section>
                );
              })}
            </div>
          )}

          {/* Optional Screenshot Timeline Strip */}
          {screenshots && screenshots.length > 0 && (
            <section className="nsw-shots-section" aria-label="执行快照">
              <div className="nsw-section-head">
                <span className="nsw-section-title">
                  <ImageIcon size={13} strokeWidth={1.65} />
                  <span>执行快照</span>
                </span>
                <span className="nsw-section-count mono">{screenshots.length}</span>
              </div>
              <div className="nsw-shot-strip">
                {screenshots.map((shot, idx) => (
                  <SwarmScreenshotThumb
                    key={`${shot.path}-${shot.seq ?? idx}`}
                    shot={shot}
                    onOpen={(s, resolvedSrc) => setLightbox({ shot: s, src: resolvedSrc })}
                  />
                ))}
              </div>
            </section>
          )}
        </div>
      )}

      {/* Roster Tab */}
      {activeTab === 'roster' && (
        <div
          id={`${instanceId}-panel-roster`}
          role="tabpanel"
          aria-labelledby={`${instanceId}-tab-roster`}
          className="nsw-body"
        >
          {members.length === 0 ? (
            <div className="nsw-empty">
              <Users size={18} strokeWidth={1.5} />
              <div className="nsw-empty-title">暂无成员</div>
              <div className="nsw-empty-sub">成员加入协同后将在此显示模型、工作区与最新摘要</div>
            </div>
          ) : (
            <div className="nsw-roster-list">
              {members.map((member) => {
                const summary = member.summary || tasksMap?.[member.name] || '';
                const memberMeta = normalizeMemberState(member.state);
                const isCoord = isCoordinatorAgent(member.name, member.role);
                const clickable = true;
                const rowInner = (
                  <div className="nsw-roster-row-flex">
                    <span className="nsw-task-leading">
                      <EntityMonogram
                        seed={member.name}
                        label={member.name}
                        size={28}
                        status={memberToneToMonogramStatus(memberMeta.tone)}
                        variant={isCoord ? 'coordinator' : 'default'}
                        showDoneCheck
                        title={`@${member.name}`}
                      />
                    </span>

                    <div className="nsw-roster-body">
                      <div className="nsw-member-top">
                        <div className="nsw-member-ident">
                          <span className="nsw-member-name mono">{member.name}</span>
                          {isCoord && <span className="nsw-coord-badge">总控</span>}
                          {member.role && member.role !== member.name && !isCoord && (
                            <span className="nsw-member-role">{member.role}</span>
                          )}
                          {member.model && (
                            <span className="nsw-model-pill mono" title={member.model}>
                              <ModelLogo modelId={member.model} size={11} />
                              <span className="nsw-model-pill-text">{member.model}</span>
                            </span>
                          )}
                          {member.workspace && (
                            <span className="nsw-ws-pill mono" title={`工作区：${member.workspace}`}>
                              <GitBranch size={11} strokeWidth={1.6} />
                              <span>{member.workspace}</span>
                            </span>
                          )}
                        </div>

                        <div className="nsw-member-right">
                          <SwarmStatePill state={member.state} />
                          {clickable && (
                            <ChevronRight
                              size={13}
                              strokeWidth={1.65}
                              className="nsw-row-chevron"
                            />
                          )}
                        </div>
                      </div>

                      {summary && (
                        <div className="nsw-member-summary" title={summary}>
                          {summary}
                        </div>
                      )}
                    </div>
                  </div>
                );

                return clickable ? (
                  <button
                    key={member.name}
                    type="button"
                    className="nsw-member-row is-clickable"
                    title={`检视 @${member.name} 工作区 Diff 与动态`}
                    onClick={() => handleInspectMember(member.name)}
                  >
                    {rowInner}
                  </button>
                ) : (
                  <div key={member.name} className="nsw-member-row">
                    {rowInner}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      {/* Board Tab */}
      {activeTab === 'board' && (
        <div
          id={`${instanceId}-panel-board`}
          role="tabpanel"
          aria-labelledby={`${instanceId}-tab-board`}
          className="nsw-board-wrap"
        >
          <div className="nsw-board-feed">
            {board.length === 0 ? (
              <div className="nsw-empty">
                <MessageSquare size={18} strokeWidth={1.5} />
                <div className="nsw-empty-title">讨论板暂无消息</div>
                <div className="nsw-empty-sub">成员间的任务分配、提问与完成汇报会实时汇聚在此</div>
              </div>
            ) : (
              board.map((post) => {
                const kindLabel = formatBoardKind(post.kind);
                const agentClickable = knownMembers.has(post.agent);
                const isHighlighted = highlightedSeq === post.seq;
                const authorMember = memberMap.get(post.agent);
                const isCoord = isCoordinatorAgent(post.agent, authorMember?.role);
                const postMarkedDone =
                  post.kind?.trim().toLowerCase() === 'done' || post.text.includes('[done]');
                const authorStatus: EntityMonogramStatus = authorMember
                  ? memberToneToMonogramStatus(normalizeMemberState(authorMember.state).tone)
                  : postMarkedDone
                    ? 'done'
                    : 'idle';
                const avatarNode = (
                  <EntityMonogram
                    seed={post.agent}
                    label={post.agent}
                    size={22}
                    status={authorStatus}
                    variant={isCoord ? 'coordinator' : 'default'}
                    showDoneCheck
                    title={`@${post.agent}`}
                  />
                );

                return (
                  <div
                    key={post.seq}
                    ref={(node) => {
                      if (node) postRefs.current.set(post.seq, node);
                      else postRefs.current.delete(post.seq);
                    }}
                    className={`nsw-post ${isHighlighted ? 'is-highlighted' : ''}`}
                  >
                    <div className="nsw-post-head">
                      <div className="nsw-post-ident">
                        {agentClickable ? (
                          <button
                            type="button"
                            className="nsw-post-avatar-btn"
                            title={`检视 @${post.agent}`}
                            onClick={() => handleInspectMember(post.agent)}
                          >
                            {avatarNode}
                          </button>
                        ) : (
                          avatarNode
                        )}
                        <span className="nsw-post-seq mono">#{post.seq}</span>
                        {agentClickable ? (
                          <button
                            type="button"
                            className="nsw-post-agent is-clickable mono"
                            onClick={() => handleInspectMember(post.agent)}
                          >
                            {post.agent}
                          </button>
                        ) : (
                          <span className="nsw-post-agent mono">{post.agent}</span>
                        )}
                        {isCoord && <span className="nsw-coord-badge">总控</span>}
                        {kindLabel && <span className="nsw-post-kind">{kindLabel}</span>}
                      </div>
                      {post.time && <span className="nsw-post-time mono">{post.time}</span>}
                    </div>

                    <div className="nsw-post-body">
                      {renderBoardPostRichText(post.text, {
                        knownMembers,
                        existingSeqs,
                        onSelectMember: handleInspectMember,
                        onJumpSeq: handleJumpSeq,
                      })}
                    </div>
                  </div>
                );
              })
            )}
          </div>

          {onPostBoardMessage && (
            <div className="nsw-board-composer-wrap">
              {postError && <div className="nsw-board-error">{postError}</div>}
              <div className="nsw-board-composer">
                <input
                  type="text"
                  className="nsw-board-input"
                  value={draft}
                  disabled={posting}
                  placeholder={
                    source === 'native_agy'
                      ? '向 Antigravity Swarm 发送指令或留言（如 @成员名 调整方案）…'
                      : '发送消息到讨论板（使用 @成员名 唤醒指定成员）…'
                  }
                  aria-label="讨论板消息输入"
                  onChange={(e) => {
                    setDraft(e.target.value);
                    if (postError) setPostError(null);
                  }}
                  {...ime.compositionProps}
                  onKeyDown={(e) => {
                    if (ime.handleImeKeyDown(e)) return;
                    if (e.key === 'Enter' && !e.shiftKey) {
                      e.preventDefault();
                      void handlePostSubmit();
                    }
                  }}
                />
                <button
                  type="button"
                  className="nsw-board-send"
                  disabled={posting || !draft.trim()}
                  title="发送到讨论板"
                  aria-label="发送到讨论板"
                  onClick={() => void handlePostSubmit()}
                >
                  {posting ? (
                    <LoaderCircle size={13} strokeWidth={1.85} className="tcb-spin" />
                  ) : (
                    <Send size={13} strokeWidth={1.7} />
                  )}
                  <span>{posting ? '发送中' : '发送'}</span>
                </button>
              </div>
            </div>
          )}
        </div>
      )}

      {/* Single-Worker Worktree Diff / Merge / Discard Inspector Drawer */}
      <SwarmWorkerInspector
        worker={inspectedWorker}
        open={Boolean(inspectedWorker)}
        boardPosts={inspectorBoardPosts}
        onLoadWorkerDiff={defaultLoadWorkerDiff}
        onMergeWorker={defaultMergeWorker}
        onDiscardWorker={defaultDiscardWorker}
        onClose={() => setInspectedMemberName(null)}
      />

      {/* Lightweight Screenshot Lightbox */}
      {lightbox && (
        <div
          className="nsw-lightbox-scrim"
          role="dialog"
          aria-modal="true"
          aria-label={lightbox.shot.caption || '截图预览'}
          onClick={() => setLightbox(null)}
        >
          <div className="nsw-lightbox-card" onClick={(e) => e.stopPropagation()}>
            <div className="nsw-lightbox-head">
              <div className="nsw-lightbox-meta">
                <span className="nsw-lightbox-caption">
                  {lightbox.shot.caption || basenameOfPath(lightbox.shot.path)}
                </span>
                {(lightbox.shot.agent || typeof lightbox.shot.seq === 'number') && (
                  <span className="nsw-lightbox-sub mono">
                    {lightbox.shot.agent ? `@${lightbox.shot.agent}` : ''}
                    {lightbox.shot.agent && typeof lightbox.shot.seq === 'number' ? ' · ' : ''}
                    {typeof lightbox.shot.seq === 'number' ? `#${lightbox.shot.seq}` : ''}
                  </span>
                )}
              </div>
              <button
                type="button"
                className="nsw-lightbox-close"
                aria-label="关闭预览"
                onClick={() => setLightbox(null)}
              >
                <X size={14} strokeWidth={1.75} />
              </button>
            </div>

            <div className="nsw-lightbox-body">
              {lightbox.src ? (
                <img src={lightbox.src} alt={lightbox.shot.caption} />
              ) : (
                <div className="nsw-lightbox-fallback">
                  <ImageIcon size={24} strokeWidth={1.5} />
                  <span className="mono">{lightbox.shot.path}</span>
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
});

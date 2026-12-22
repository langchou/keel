import React, { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowUpRight, RotateCw } from 'kubai-icons-react/line';
import { ipc } from '../lib/ipc';
import type { StarterPromptItem, StarterPromptsResponse } from '../types/ipc';

export interface ChatStarterListProps {
  repoId: string;
  repoPath?: string | null;
  botId?: string | null;
  threadId: string;
  readyEngineCount: number;
  /** Bumped when workspace files / git state changes on disk */
  refreshSignal?: number;
  limit?: number;
  onSelectStarter: (item: StarterPromptItem) => void;
}

function getTagToneClass(category: string): string {
  if (category === 'git_conflict') return 'is-danger';
  if (category === 'pending_attention' || category === 'review_finding') return 'is-warn';
  return '';
}

const SESSION_INITIAL_SEED = (Math.floor(Date.now() / 1000) % 997) + 1;

export function ChatStarterList({
  repoId,
  repoPath = null,
  botId = null,
  threadId,
  readyEngineCount,
  refreshSignal = 0,
  limit = 4,
  onSelectStarter,
}: ChatStarterListProps) {
  const [data, setData] = useState<StarterPromptsResponse | null>(null);
  const [loading, setLoading] = useState(false);

  // Per-component request sequence to prevent stale responses across fast repo/bot switches
  const reqSeqRef = useRef(0);
  const seedRef = useRef(SESSION_INITIAL_SEED);
  const shownIdsRef = useRef<string[]>([]);
  const lastContextKeyRef = useRef<string>('');
  const lastThreadIdRef = useRef<string>('');

  const fetchStarters = useCallback(
    async (opts: { seed: number; excludeIds: string[] }) => {
      const seq = ++reqSeqRef.current;
      setLoading(true);
      try {
        const res = await ipc.getStarterPrompts({
          repoId,
          repoPath: repoPath ?? null,
          botId: botId ?? null,
          seed: opts.seed,
          excludeIds: opts.excludeIds,
          limit,
          readyEngineCount,
        });
        if (seq !== reqSeqRef.current) return;
        setData(res);
        shownIdsRef.current = res.items.map((i) => i.id);
      } catch {
        if (seq !== reqSeqRef.current) return;
        // Keep last valid snapshot on transient error
      } finally {
        if (seq === reqSeqRef.current) {
          setLoading(false);
        }
      }
    },
    [botId, limit, readyEngineCount, repoId, repoPath],
  );

  // Re-fetch live starters whenever repo/bot/thread/workspace changes
  useEffect(() => {
    const contextKey = `${repoId}::${repoPath ?? ''}::${botId ?? ''}`;
    const isSameContext = lastContextKeyRef.current === contextKey;
    const isNewThread = lastThreadIdRef.current !== '' && lastThreadIdRef.current !== threadId;
    lastContextKeyRef.current = contextKey;
    lastThreadIdRef.current = threadId;

    if (!isSameContext) {
      // Fresh repo or bot: prioritize highest-signal real state with per-session variety
      seedRef.current = SESSION_INITIAL_SEED;
      shownIdsRef.current = [];
    } else if (isNewThread && shownIdsRef.current.length > 0) {
      // User explicitly opened another fresh draft in the same repo: rotate smoothly
      seedRef.current += 1;
    }

    // On passive workspace file-watcher updates (`refreshSignal`), keep the same seed
    // so live git/TODO signals update accurately without randomly reshuffling under the cursor.
    void fetchStarters({
      seed: seedRef.current,
      excludeIds: isNewThread ? shownIdsRef.current : [],
    });
  }, [botId, fetchStarters, readyEngineCount, refreshSignal, repoId, repoPath, threadId]);

  const handleShuffle = useCallback(() => {
    if (loading) return;
    seedRef.current += 1;
    void fetchStarters({
      seed: seedRef.current,
      excludeIds: shownIdsRef.current,
    });
  }, [fetchStarters, loading]);

  const items = data?.items ?? [];
  const hasMoreToRotate = (data?.totalCandidates ?? 0) > items.length;

  return (
    <div className="starter-list">
      <div className="starter-header">
        <span className="starter-context-hint" title={data?.contextHint ?? undefined}>
          {data?.contextHint || (loading ? '正在感知工作区状态…' : '基于当前上下文')}
        </span>
        <button
          type="button"
          className={`starter-refresh-btn ${loading ? 'is-loading' : ''}`}
          data-starter-refresh="true"
          disabled={loading}
          title={
            hasMoreToRotate
              ? `换一批建议（共感知 ${data?.totalCandidates ?? 0} 条实时线索）`
              : '重新感知当前仓库与对话状态'
          }
          aria-label="换一批建议"
          onClick={handleShuffle}
        >
          <RotateCw
            size={11}
            strokeWidth={1.7}
            className={loading ? 'run-icon' : undefined}
            trigger="none"
          />
          <span>{hasMoreToRotate ? '换一批' : '刷新'}</span>
        </button>
      </div>

      {items.length === 0 && loading ? (
        <div className="starter-skeleton-list" aria-hidden="true">
          <div className="starter-skeleton-row" />
          <div className="starter-skeleton-row" />
          <div className="starter-skeleton-row" />
        </div>
      ) : (
        <div className={`starter-items ${loading ? 'is-refreshing' : ''}`}>
          {items.map((st) => {
            const toneClass = getTagToneClass(st.category);
            return (
              <button
                key={st.id}
                type="button"
                className="starter-item"
                data-starter-title={st.title}
                data-starter-prompt={st.prompt}
                title={st.prompt ? `${st.title}\n\n${st.prompt}` : st.title}
                onClick={() => onSelectStarter(st)}
              >
                <span className={`starter-handle ${toneClass}`}>{st.tag}</span>
                <span className="starter-text">{st.title}</span>
                {st.meta ? (
                  <span className="starter-meta">{st.meta}</span>
                ) : (
                  <span className="starter-meta-spacer" aria-hidden="true" />
                )}
                <ArrowUpRight
                  size={14}
                  strokeWidth={1.6}
                  color="var(--ink-muted)"
                  trigger="none"
                />
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

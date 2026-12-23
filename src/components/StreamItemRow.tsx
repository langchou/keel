import React, { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  Brain,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  CircleCheck,
  FileDiff,
  GitPullRequest,
} from 'lucide-react';
import {
  isLeakedSystemWakeUserText,
  sanitizeAssistantDisplayText,
} from '../lib/assistantSanitize';
import type {
  DiffFile,
  EngineId,
  GlobalAgent,
  LivingArtifact,
  ProjectRun,
  PromptAttachment,
  StageTab,
  StreamItem,
} from '../types/ipc';
import { ArtifactCard, DiffBar } from './ArtifactPreview';
import { DelegationCard } from './DelegationCard';
import { EntityMonogram } from './EntityMonogram';
import {
  ThoughtDisclosure,
  ToolCallRows,
  WorkGroupDisclosure,
  shouldCollapseTurnToWorkGroup,
} from './LiveStreamView';
import { MarkdownContent } from './MarkdownContent';
import { CollapseRegion } from './motion/CollapseRegion';
import { MessageAttachmentsRow, renderUserTextWithImageRefs } from './PromptAttachments';
import { TurnActionBar } from './TurnActionBar';
import { ENGINE_META, EngineLogo, KeelBrandMark } from './VendorLogo';
import {
  STREAM_ROW_FLAG_NEXT_SAME_USER,
  STREAM_ROW_FLAG_OMIT_AGENT_HEAD,
  STREAM_ROW_FLAG_PREV_SAME_USER,
  useStreamRowMeta,
} from './VirtualizedStreamList';

export const USER_BUBBLE_COLLAPSE_MAX_HEIGHT = 280;
export const USER_BUBBLE_COLLAPSE_MAX_LINES = 12;

export function isUserTextLineCollapsible(text: string): boolean {
  if (!text) return false;
  let newlines = 0;
  for (let i = 0; i < text.length; i += 1) {
    if (text.charCodeAt(i) === 10) {
      newlines += 1;
      if (newlines >= USER_BUBBLE_COLLAPSE_MAX_LINES) return true;
    }
  }
  return false;
}

const UserBubbleBody = React.memo(function UserBubbleBody({
  text,
  mention,
  attachments,
  onPreviewImage,
}: {
  text: string;
  mention?: string;
  attachments?: PromptAttachment[];
  onPreviewImage: (att: PromptAttachment) => void;
}) {
  const textWrapRef = useRef<HTMLDivElement | null>(null);
  const lineCollapsible = useMemo(() => isUserTextLineCollapsible(text), [text]);
  const [heightCollapsible, setHeightCollapsible] = useState(false);
  const [expanded, setExpanded] = useState(false);

  useLayoutEffect(() => {
    if (lineCollapsible) return undefined;
    // Short single-line prompts (< 40 chars, no line breaks) cannot physically exceed 280px height;
    // skip ResizeObserver registration to keep long-thread observer count minimal.
    if (text.length < 40 && !text.includes('\n')) {
      setHeightCollapsible((prev) => (prev ? false : prev));
      return undefined;
    }
    const el = textWrapRef.current;
    if (!el) return undefined;

    const measure = () => {
      // `scrollHeight` reports full unclipped height even when `max-height: 280px; overflow: hidden;` is active.
      const overflow = el.scrollHeight > USER_BUBBLE_COLLAPSE_MAX_HEIGHT;
      setHeightCollapsible((prev) => (prev === overflow ? prev : overflow));
    };

    measure();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => {
      ro.disconnect();
    };
  }, [text, lineCollapsible]);

  const isCollapsible = lineCollapsible || heightCollapsible;
  const isCollapsed = isCollapsible && !expanded;

  return (
    <>
      <div
        ref={textWrapRef}
        className={`msg-user-text-wrap${isCollapsed ? ' is-collapsed' : ''}`}
      >
        <div className="msg-user-text">
          {mention && <span className="mention-ink">{mention} </span>}
          {renderUserTextWithImageRefs(text, attachments, onPreviewImage)}
        </div>
      </div>
      {isCollapsible && (
        <button
          type="button"
          className="msg-user-expand-btn"
          aria-expanded={expanded}
          onClick={() => {
            if (window.getSelection()?.toString()) return;
            setExpanded((prev) => !prev);
          }}
        >
          {expanded ? (
            <>
              <ChevronUp size={12} strokeWidth={1.75} />
              <span>收起</span>
            </>
          ) : (
            <>
              <ChevronDown size={12} strokeWidth={1.75} />
              <span>展开全文</span>
            </>
          )}
        </button>
      )}
    </>
  );
});

export interface StreamItemRowActions {
  onOpenFile: (localPath: string) => void;
  onOpenUrl: (url: string) => void;
  onOpenTodo?: (todoRef: string) => void;
  onPreviewImage: (att: PromptAttachment) => void;
  onEditResend: (turnId: string, text: string) => void;
  onRestoreCheckpoint: (checkpointId: string) => void;
  onFork: (turnId: string) => void;
  onRetry: (turnId: string) => void;
  onToggleMemLine: (itemId: string) => void;
  onUpdateStreamItem: (itemId: string, patch: Partial<StreamItem>) => void;
  onDeleteMemory: (memoryId: string, toastMsg: string) => void;
  onOpenArtifact: (artifactId: string) => void;
  onToggleCapsule: (itemId: string) => void;
  onOpenRightTab: (tab: StageTab) => void;
  onSelectDiffFile: (fileIdx: number) => void;
  onShipPr: () => void;
  onOpenChildInSide: (childThreadId: string) => void;
  onOpenChildInMain: (childThreadId: string) => void;
  onReplyDelegatedQuestion: (childThreadId: string, questionId: string, answer: string) => Promise<void>;
  onCancelDelegatedChild: (childThreadId: string) => void;
  onNotify: (text: string, tone?: 'emerald' | 'amber') => void;
}

export interface StreamItemRowProps {
  item: StreamItem;
  msgIdx: number;
  isRecent: boolean;
  repoPath?: string;
  repoFirewall?: boolean;
  projArtifacts: readonly LivingArtifact[];
  projFiles: readonly DiffFile[];
  projPrNumber?: number | null;
  activeArtifactIdForRow: string | null;
  isChildActive: boolean;
  checkpointId: string | null;
  checkpointLabel: string | null;
  isBusy: boolean;
  globalAgents: readonly GlobalAgent[];
  childProj?: ProjectRun;
  swarmInstalled: boolean;
  memOpen: boolean;
  capsuleOpen: boolean;
  actionsRef: React.RefObject<StreamItemRowActions>;
}

/**
 * React.memo-wrapped historical chat row rendered inside `<VirtualizedStreamList />`.
 * Receives only row-relevant primitives & a stable `actionsRef` so typing in Composer,
 * hovering the sidebar, or toggling unrelated RightStage tabs never re-renders chat history.
 */
export const StreamItemRow = React.memo(function StreamItemRow({
  item,
  msgIdx,
  isRecent,
  repoPath,
  repoFirewall = false,
  projArtifacts,
  projFiles,
  projPrNumber,
  activeArtifactIdForRow,
  isChildActive,
  checkpointId,
  checkpointLabel,
  isBusy,
  globalAgents,
  childProj,
  swarmInstalled,
  memOpen,
  capsuleOpen,
  actionsRef,
}: StreamItemRowProps) {
  const enterCls = isRecent ? ' msg-enter' : '';
  const rowMetaFlags = useStreamRowMeta();
  const prevSameUser = Boolean(rowMetaFlags & STREAM_ROW_FLAG_PREV_SAME_USER);
  const nextSameUser = Boolean(rowMetaFlags & STREAM_ROW_FLAG_NEXT_SAME_USER);
  const omitAgentHead = Boolean(rowMetaFlags & STREAM_ROW_FLAG_OMIT_AGENT_HEAD);
  const handleOpenFile = useCallback(
    (localPath: string) => actionsRef.current?.onOpenFile(localPath),
    [actionsRef],
  );
  const handleSelectDiffFile = useCallback(
    (fileIdx: number) => actionsRef.current?.onSelectDiffFile(fileIdx),
    [actionsRef],
  );
  const handlePreviewImage = useCallback(
    (att: PromptAttachment) => actionsRef.current?.onPreviewImage(att),
    [actionsRef],
  );
  const handleOpenUrl = useCallback(
    (url: string) => actionsRef.current?.onOpenUrl(url),
    [actionsRef],
  );
  const handleOpenTodo = useCallback(
    (todoRef: string) => actionsRef.current?.onOpenTodo?.(todoRef),
    [actionsRef],
  );
  const handleEditResend = useCallback(
    (tid: string, txt: string) => actionsRef.current?.onEditResend(tid, txt),
    [actionsRef],
  );
  const handleRestoreCheckpoint = useCallback(
    (ckptId: string) => actionsRef.current?.onRestoreCheckpoint(ckptId),
    [actionsRef],
  );
  const handleFork = useCallback(
    (tid: string) => actionsRef.current?.onFork(tid),
    [actionsRef],
  );
  const handleRetry = useCallback(
    (tid: string) => actionsRef.current?.onRetry(tid),
    [actionsRef],
  );
  const assistantDisplayText = useMemo(
    () => (item.type === 'assistant' ? sanitizeAssistantDisplayText(item.text) : ''),
    [item.type, item.type === 'assistant' ? item.text : ''],
  );

  if (item.type === 'user') {
    // Legacy/safety guard (AC-2): never render raw `[系统唤醒 · ...]` wake messages as user bubbles.
    if (item.text.trimStart().startsWith('[系统唤醒 · ') || isLeakedSystemWakeUserText(item.text)) {
      return null;
    }
    const userGroupCls = [
      'msg-user',
      enterCls.trim(),
      prevSameUser ? 'has-prev-user' : '',
      nextSameUser ? 'has-next-user' : '',
    ]
      .filter(Boolean)
      .join(' ');
    return (
      <div
        className={userGroupCls}
        data-turn-id={item.id}
        data-msg-index={msgIdx}
      >
        <div className="msg-bubble">
          <MessageAttachmentsRow
            attachments={item.attachments}
            repoPath={repoPath}
            onOpenFile={handleOpenFile}
            onPreviewImage={handlePreviewImage}
          />
          {(item.mention || item.text) && (
            <UserBubbleBody
              text={item.text}
              mention={item.mention}
              attachments={item.attachments}
              onPreviewImage={handlePreviewImage}
            />
          )}
        </div>
        <TurnActionBar
          role="user"
          turnId={item.id}
          text={item.text}
          checkpointId={checkpointId}
          checkpointLabel={checkpointLabel}
          disabled={isBusy}
          onEditResend={handleEditResend}
          onRestoreCheckpoint={handleRestoreCheckpoint}
          onFork={handleFork}
        />
      </div>
    );
  }

  if (item.type === 'assistant') {
    const displayText = assistantDisplayText;
    const hasDisplayText = displayText.trim().length > 0;
    const hasThought = Boolean(item.thought?.trim());
    const hasToolCalls = Boolean(item.toolCalls && item.toolCalls.length > 0);
    const ids = item.artifactIds ?? (item.artifactId ? [item.artifactId] : []);
    const arts = ids
      .map((id) => projArtifacts.find((a) => a.id === id))
      .filter((a): a is LivingArtifact => Boolean(a));

    const agent = !repoFirewall ? globalAgents.find((g) => g.handle === item.author) : undefined;
    const agentScope = agent
      ? agent.memoryScope ?? (agent.globalMemoryEnabled ? 'global' : 'project')
      : 'off';
    const memRefs =
      agent && agentScope === 'global'
        ? (item.memoryRefs ?? [])
            .map((id) => agent.memoryItems.find((m) => m.id === id))
            .filter((m): m is NonNullable<typeof m> => Boolean(m))
        : [];
    const showMemWrite = Boolean(
      agent && agentScope !== 'off' && item.memoryWrite && !item.memoryWrite.undone,
    );
    const hasVisibleMemory = memRefs.length > 0 || showMemWrite;

    if (!hasDisplayText && !hasThought && !hasToolCalls && arts.length === 0 && !hasVisibleMemory) {
      return null;
    }

    const toolCount = item.toolCalls?.length ?? 0;
    const useWorkGroup = shouldCollapseTurnToWorkGroup({
      hasDisplayText,
      hasThought,
      toolCount,
    });
    const engineDisplayName = ENGINE_META[item.engine]?.name ?? item.engine;
    const authorLabel = item.author ?? engineDisplayName;
    const useMonogramHead =
      Boolean(agent) ||
      (Boolean(item.author) &&
        item.author !== item.engine &&
        item.author !== engineDisplayName);

    return (
      <div
        className={`msg-agent${enterCls}${omitAgentHead ? ' is-head-omitted' : ''}`}
        data-turn-id={item.id}
        data-msg-index={msgIdx}
      >
        {!omitAgentHead && (
          <div className="msg-agent-head">
            {useMonogramHead ? (
              <EntityMonogram
                seed={agent?.id ?? item.author ?? item.engine}
                label={authorLabel}
                size={16}
              />
            ) : (
              <EngineLogo engine={item.engine} size={14} />
            )}
            <span className="msg-author">{authorLabel}</span>
            {item.badge && <span className="msg-role">{item.badge}</span>}
            <span className="msg-time">{item.time}</span>
          </div>
        )}
        {useWorkGroup ? (
          <WorkGroupDisclosure
            thought={item.thought}
            thoughtSec={item.thoughtSec}
            calls={item.toolCalls}
            projFiles={projFiles}
            repoPath={repoPath}
            onSelectDiffFile={handleSelectDiffFile}
            onOpenFile={handleOpenFile}
          />
        ) : (
          <>
            <ThoughtDisclosure thought={item.thought} elapsedSec={item.thoughtSec} />
            <ToolCallRows
              calls={item.toolCalls}
              projFiles={projFiles}
              repoPath={repoPath}
              onSelectDiffFile={handleSelectDiffFile}
              onOpenFile={handleOpenFile}
            />
          </>
        )}
        {hasDisplayText && (
          <div className="msg-body">
            <MarkdownContent
              text={displayText}
              onOpenFile={handleOpenFile}
              onOpenUrl={handleOpenUrl}
              onOpenTodo={handleOpenTodo}
            />
          </div>
        )}
        {hasVisibleMemory && agent && (
          <>
            {memRefs.length > 0 && (
              <div className="mem-disclosure">
                <button
                  type="button"
                  className="mem-line"
                  aria-expanded={memOpen}
                  onClick={() => {
                    if (window.getSelection()?.toString()) return;
                    actionsRef.current?.onToggleMemLine(item.id);
                  }}
                >
                  <Brain size={14} strokeWidth={1.6} />
                  <span>引用了 {memRefs.length} 条跨项目记忆</span>
                  {memOpen ? (
                    <ChevronDown size={14} strokeWidth={1.6} />
                  ) : (
                    <ChevronRight size={14} strokeWidth={1.6} />
                  )}
                </button>
                <CollapseRegion open={memOpen}>
                  <ul className="mem-refs">
                    {memRefs.map((m) => (
                      <li key={m.id}>
                        <span className="mem-ref-scope">{m.scope}</span>
                        <span className="mem-ref-text">{m.text}</span>
                        <button
                          type="button"
                          className="link-btn"
                          onClick={() => {
                            actionsRef.current?.onUpdateStreamItem(item.id, {
                              memoryRefs: (item.memoryRefs ?? []).filter((x) => x !== m.id),
                            });
                            actionsRef.current?.onNotify('这次对话不再使用这条记忆', 'emerald');
                          }}
                        >
                          这次不用
                        </button>
                        <button
                          type="button"
                          className="link-btn danger"
                          onClick={() =>
                            actionsRef.current?.onDeleteMemory(m.id, `${agent.handle} 已忘记这条记忆`)
                          }
                        >
                          忘记
                        </button>
                      </li>
                    ))}
                  </ul>
                </CollapseRegion>
              </div>
            )}
            {showMemWrite && item.memoryWrite && (
              <div className="mem-line static">
                <Brain size={14} strokeWidth={1.6} />
                <span>记住了：{item.memoryWrite.text}</span>
                <button
                  type="button"
                  className="link-btn"
                  onClick={() => {
                    const mw = item.memoryWrite!;
                    actionsRef.current?.onUpdateStreamItem(item.id, {
                      memoryWrite: { ...mw, undone: true },
                    });
                    actionsRef.current?.onDeleteMemory(mw.id, '已撤销这条记忆');
                  }}
                >
                  撤销
                </button>
              </div>
            )}
          </>
        )}
        {arts.length > 0 && (
          <div className="artifact-grid">
            {arts.map((a) => (
              <ArtifactCard
                key={a.id}
                art={a}
                active={activeArtifactIdForRow === a.id}
                onOpen={() => actionsRef.current?.onOpenArtifact(a.id)}
              />
            ))}
          </div>
        )}
        <TurnActionBar
          role="assistant"
          turnId={item.id}
          text={displayText}
          metrics={item.metrics}
          disabled={isBusy}
          onRetry={handleRetry}
          onFork={handleFork}
        />
      </div>
    );
  }

  if (item.type === 'plan_proposal') {
    if (!item.launched) return null;
    return (
      <div className={`sys-line${enterCls}`}>
        <CircleCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" />
        <span>已开工 · {item.suggestedSlug}</span>
      </div>
    );
  }

  if (item.type === 'auto_summary') {
    if (item.id === 'live-progress' && isBusy) {
      return null;
    }
    const actors = Array.from(new Set(item.steps.flatMap((st) => st.actors)));
    const stackActors: EngineId[] = actors.length ? actors : ['AGY', 'CDX'];
    return (
      <div className={`activity-wrap${enterCls}`}>
        <button
          type="button"
          className={`activity-head ${capsuleOpen ? 'open' : ''}`}
          aria-expanded={capsuleOpen}
          onClick={() => {
            if (window.getSelection()?.toString()) return;
            actionsRef.current?.onToggleCapsule(item.id);
          }}
        >
          <span className="logo-stack">
            {stackActors.map((a) => (
              <span className="logo-stack-item" key={a}>
                <EngineLogo engine={a} size={13} />
              </span>
            ))}
          </span>
          <span className="activity-text">{item.headline}</span>
          <span className="activity-meta">{item.duration}</span>
          <span className="activity-chev" aria-hidden="true">
            <ChevronRight size={14} strokeWidth={1.6} />
          </span>
        </button>
        <CollapseRegion open={capsuleOpen}>
          <ol className="activity-steps">
            {item.steps.map((st) => (
              <li key={st.id}>
                <span className="activity-tag">{st.tag}</span>
                <span>{st.summary}</span>
                <span className="activity-meta">{st.time}</span>
              </li>
            ))}
            {swarmInstalled && (
              <li className="activity-link">
                <button
                  type="button"
                  className="link-btn"
                  onClick={() => actionsRef.current?.onOpenRightTab('swarm')}
                >
                  在 Swarm 面板查看全部
                </button>
              </li>
            )}
          </ol>
        </CollapseRegion>
      </div>
    );
  }

  if (item.type === 'deliverable') {
    const linkedArt = item.artifactId ? projArtifacts.find((a) => a.id === item.artifactId) : undefined;
    return (
      <div
        className={`msg-agent${enterCls}`}
        data-turn-id={item.id}
        data-msg-index={msgIdx}
      >
        <div className="msg-agent-head">
          <KeelBrandMark size={18} />
          <span className="msg-author">Keel</span>
          <span className="msg-time">{item.time}</span>
        </div>
        <div className="msg-body">
          <MarkdownContent
            text={item.text}
            onOpenFile={handleOpenFile}
            onOpenUrl={handleOpenUrl}
            onOpenTodo={handleOpenTodo}
          />
        </div>

        <div className="change-card">
          <div className="change-head">
            <span className="change-title">{item.filesCount} 个文件</span>
            <span className="diffstat">
              <span className="add">+{item.add}</span>
              <span className="del">−{item.del}</span>
            </span>
            <span className="change-check">
              <CircleCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" />
              <span>{item.testsSummary} 测试通过</span>
            </span>
          </div>
          {projFiles.length > 0 && (
            <div className="change-files">
              {projFiles.map((f, fIdx) => (
                <button
                  key={f.path}
                  type="button"
                  className="change-file"
                  onClick={() => actionsRef.current?.onSelectDiffFile(fIdx)}
                >
                  <span className="change-path">
                    <span className="dir">{f.path.slice(0, f.path.length - f.short.length)}</span>
                    {f.short}
                  </span>
                  <span className="diffstat">
                    <span className="add">+{f.add}</span>
                    <span className="del">−{f.del}</span>
                  </span>
                  <DiffBar add={f.add} del={f.del} />
                </button>
              ))}
            </div>
          )}
          <div className="change-foot">
            <button
              type="button"
              className="btn secondary sm"
              onClick={() => actionsRef.current?.onOpenRightTab('review')}
            >
              <FileDiff size={14} strokeWidth={1.6} />
              <span>查看改动</span>
            </button>
            <button
              type="button"
              className="btn primary sm"
              data-primary-action="ship"
              disabled={Boolean(projPrNumber)}
              onClick={() => actionsRef.current?.onShipPr()}
            >
              <GitPullRequest size={14} strokeWidth={1.6} />
              <span>{projPrNumber ? `PR #${projPrNumber}` : '创建 PR'}</span>
            </button>
          </div>
        </div>

        {linkedArt && (
          <div className="artifact-grid">
            <ArtifactCard
              art={linkedArt}
              active={activeArtifactIdForRow === linkedArt.id}
              onOpen={() => actionsRef.current?.onOpenArtifact(linkedArt.id)}
            />
          </div>
        )}
      </div>
    );
  }

  if (item.type === 'delegation_card') {
    return (
      <div className={`del-card-wrap${enterCls}`}>
        <DelegationCard
          item={item}
          childThread={childProj}
          active={isChildActive}
          onOpenSide={(cid) => actionsRef.current?.onOpenChildInSide(cid)}
          onOpenMain={(cid) => actionsRef.current?.onOpenChildInMain(cid)}
          onReplyQuestion={(cid, qid, ans) =>
            actionsRef.current?.onReplyDelegatedQuestion(cid, qid, ans) ?? Promise.resolve()
          }
          onCancelChild={(cid) => actionsRef.current?.onCancelDelegatedChild(cid)}
        />
      </div>
    );
  }

  if (item.type === 'product_decision') {
    if (!item.resolved) return null;
    return (
      <div className={`sys-line${enterCls}`}>
        <CircleCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" />
        <span>你选择了「{item.resolved}」</span>
      </div>
    );
  }

  return null;
});

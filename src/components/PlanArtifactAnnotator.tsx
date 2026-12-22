import React, { useCallback, useMemo, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronRight,
  CircleCheck,
  Clock,
  FileText,
  History,
  LoaderCircle,
  MessageSquarePlus,
  Play,
  RotateCcw,
  Send,
  Trash,
} from 'kubai-icons-react/line';
import { useImeGuard } from '../lib/ime';
import { MarkdownContent } from './MarkdownContent';
import '../styles/nqr-orca.css';

export type AnnotationTargetType = 'plan' | 'artifact' | 'diff';

export interface DocumentAnnotation {
  id: string;
  threadId: string;
  targetType: AnnotationTargetType | string;
  targetId: string;
  blockId: string;
  quote: string;
  note: string;
  resolved: boolean;
  createdAt: string;
}

export interface ArtifactRevision {
  id: string;
  threadId: string;
  artifactId: string;
  version: number;
  title: string;
  content: string;
  diffFromPrev?: string | null;
  createdAt: string;
}

export type MarkdownSemanticBlockKind =
  | 'heading'
  | 'paragraph'
  | 'list_item'
  | 'code'
  | 'blockquote'
  | 'table'
  | 'hr';

export interface MarkdownSemanticBlock {
  blockId: string;
  kind: MarkdownSemanticBlockKind;
  markdown: string;
  quote: string;
  lineStart: number;
  lineEnd: number;
}

export interface AddDocumentAnnotationInput {
  threadId: string;
  targetType: AnnotationTargetType;
  targetId: string;
  blockId: string;
  quote: string;
  note: string;
}

export interface PlanArtifactAnnotatorProps {
  threadId: string;
  targetType: AnnotationTargetType;
  targetId: string;
  title?: string;
  markdown: string;
  annotations: DocumentAnnotation[];
  revisions?: ArtifactRevision[];
  loadingRevisions?: boolean;
  revising?: boolean;
  approving?: boolean;
  onAddAnnotation: (input: AddDocumentAnnotationInput) => Promise<DocumentAnnotation | void>;
  onResolveAnnotation?: (id: string, resolved: boolean) => Promise<void> | void;
  onDeleteAnnotation?: (id: string) => Promise<void> | void;
  onReviseWithAnnotations?: (unresolved: DocumentAnnotation[]) => Promise<void> | void;
  onApproveAndExecute?: () => Promise<void> | void;
  onOpenFile?: (localPath: string) => void;
  onOpenUrl?: (url: string) => void;
  hideHeaderTitle?: boolean;
  className?: string;
}

function hashShort(input: string): string {
  let h = 2166136261;
  for (let i = 0; i < input.length; i += 1) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0).toString(36).slice(0, 6);
}

function buildQuoteSnippet(markdown: string, kind: MarkdownSemanticBlockKind): string {
  const cleaned = markdown
    .replace(/^```[^\n]*\n?/, '')
    .replace(/```\s*$/, '')
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/^>\s?/gm, '')
    .replace(/^\s*(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?/, '')
    .replace(/\s+/g, ' ')
    .trim();
  const base = cleaned || (kind === 'code' ? '代码块' : '文档段落');
  return base.length > 110 ? `${base.slice(0, 107)}…` : base;
}

function isTableSeparatorLine(line: string): boolean {
  return /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)+\|?\s*$/.test(line);
}

function isTopLevelListStart(line: string): boolean {
  return /^(?:[-*+]|\d+[.)])\s+\S/.test(line);
}

function isHorizontalRule(trimmed: string): boolean {
  return /^([-*_])\s*\1\s*\1[\s\-*_]*$/.test(trimmed) && !/^[-*+]\s+\S/.test(trimmed);
}

/**
 * Splits Plan / Artifact Markdown into addressable semantic blocks:
 * headings, paragraphs, individual list items, fenced code blocks, blockquotes, tables, and hr.
 */
export function splitMarkdownIntoBlocks(markdown: string): MarkdownSemanticBlock[] {
  const normalized = (markdown ?? '').replace(/\r\n/g, '\n');
  const lines = normalized.split('\n');
  const blocks: MarkdownSemanticBlock[] = [];
  let i = 0;

  const pushBlock = (
    kind: MarkdownSemanticBlockKind,
    rawLines: string[],
    lineStart: number,
    lineEnd: number,
  ) => {
    const text = rawLines.join('\n').trimEnd();
    if (!text.trim()) return;
    const idx = blocks.length;
    const blockId = `blk-${idx}-${kind}-${hashShort(`${kind}:${text.trim()}`)}`;
    blocks.push({
      blockId,
      kind,
      markdown: text,
      quote: buildQuoteSnippet(text, kind),
      lineStart,
      lineEnd,
    });
  };

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i += 1;
      continue;
    }

    // 1. Fenced code block (``` or ~~~)
    const fenceMatch = trimmed.match(/^(`{3,}|~{3,})/);
    if (fenceMatch) {
      const marker = fenceMatch[1];
      const fenceChar = marker[0];
      const fenceLen = marker.length;
      const start = i;
      const buf = [line];
      i += 1;
      while (i < lines.length) {
        buf.push(lines[i]);
        const curTrim = lines[i].trim();
        i += 1;
        if (
          curTrim.length >= fenceLen &&
          curTrim.split('').every((ch) => ch === fenceChar)
        ) {
          break;
        }
      }
      pushBlock('code', buf, start + 1, i);
      continue;
    }

    // 2. Horizontal rule
    if (isHorizontalRule(trimmed)) {
      pushBlock('hr', [trimmed], i + 1, i + 1);
      i += 1;
      continue;
    }

    // 3. ATX heading (# .. ######)
    if (/^#{1,6}\s+\S/.test(trimmed)) {
      pushBlock('heading', [trimmed], i + 1, i + 1);
      i += 1;
      continue;
    }

    // 4. Blockquote (> ...)
    if (trimmed.startsWith('>')) {
      const start = i;
      const buf: string[] = [];
      while (i < lines.length && lines[i].trim().startsWith('>')) {
        buf.push(lines[i]);
        i += 1;
      }
      pushBlock('blockquote', buf, start + 1, i);
      continue;
    }

    // 5. Markdown table
    if (line.includes('|') && i + 1 < lines.length && isTableSeparatorLine(lines[i + 1])) {
      const start = i;
      const buf: string[] = [line, lines[i + 1]];
      i += 2;
      while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
        buf.push(lines[i]);
        i += 1;
      }
      pushBlock('table', buf, start + 1, i);
      continue;
    }

    // 6. Individual addressable list item (including indented continuation / nested lines)
    if (isTopLevelListStart(line)) {
      const start = i;
      const buf: string[] = [line];
      i += 1;
      while (i < lines.length) {
        const nextLine = lines[i];
        const nextTrim = nextLine.trim();
        if (!nextTrim) break;
        if (isTopLevelListStart(nextLine)) break;
        if (/^(`{3,}|~{3,})/.test(nextTrim) || /^#{1,6}\s+\S/.test(nextTrim)) break;
        // Indented continuation or nested bullet belongs to this list item block
        if (/^\s+/.test(nextLine)) {
          buf.push(nextLine);
          i += 1;
          continue;
        }
        break;
      }
      pushBlock('list_item', buf, start + 1, i);
      continue;
    }

    // 7. Paragraph
    const start = i;
    const buf: string[] = [line];
    i += 1;
    while (i < lines.length) {
      const nextLine = lines[i];
      const nextTrim = nextLine.trim();
      if (!nextTrim) break;
      if (
        /^(`{3,}|~{3,})/.test(nextTrim) ||
        /^#{1,6}\s+\S/.test(nextTrim) ||
        nextTrim.startsWith('>') ||
        isHorizontalRule(nextTrim) ||
        isTopLevelListStart(nextLine) ||
        (nextLine.includes('|') && i + 1 < lines.length && isTableSeparatorLine(lines[i + 1]))
      ) {
        break;
      }
      buf.push(nextLine);
      i += 1;
    }
    pushBlock('paragraph', buf, start + 1, i);
  }

  return blocks;
}

function formatRevisionTime(iso?: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function renderUnifiedDiff(diffText: string): React.ReactNode {
  const lines = diffText.replace(/\r\n/g, '\n').split('\n');
  return (
    <pre className="paa-diff-pre">
      {lines.map((line, idx) => {
        let cls = 'paa-diff-line';
        if (line.startsWith('@@')) {
          cls += ' hunk';
        } else if (line.startsWith('+') && !line.startsWith('+++')) {
          cls += ' add';
        } else if (line.startsWith('-') && !line.startsWith('---')) {
          cls += ' del';
        }
        return (
          <span key={idx} className={cls}>
            {line || ' '}
          </span>
        );
      })}
    </pre>
  );
}

export function PlanArtifactAnnotator({
  threadId,
  targetType,
  targetId,
  title,
  markdown,
  annotations,
  revisions = [],
  loadingRevisions = false,
  revising = false,
  approving = false,
  onAddAnnotation,
  onResolveAnnotation,
  onDeleteAnnotation,
  onReviseWithAnnotations,
  onApproveAndExecute,
  onOpenFile,
  onOpenUrl,
  hideHeaderTitle = false,
  className,
}: PlanArtifactAnnotatorProps) {
  const noteIme = useImeGuard();
  const [activeTab, setActiveTab] = useState<'document' | 'history'>('document');
  const [editingBlockId, setEditingBlockId] = useState<string | null>(null);
  const [noteDraft, setNoteDraft] = useState('');
  const [submittingNote, setSubmittingNote] = useState(false);
  const [hideResolved, setHideResolved] = useState(false);

  // Expanded revision cards & diff/full mode per revision id (null => auto-expand newest)
  const [expandedRevIds, setExpandedRevIds] = useState<Set<string> | null>(null);
  const [revViewMode, setRevViewMode] = useState<Record<string, 'diff' | 'full'>>({});

  const blocks = useMemo(() => splitMarkdownIntoBlocks(markdown), [markdown]);

  const sortedRevisions = useMemo(
    () => [...revisions].sort((a, b) => b.version - a.version),
    [revisions],
  );

  const unresolvedAnnotations = useMemo(
    () => annotations.filter((a) => !a.resolved),
    [annotations],
  );
  const resolvedCount = annotations.length - unresolvedAnnotations.length;

  // Map annotations onto blocks cleanly (exact blockId first, quote substring fallback, orphans preserved)
  const { annotationsByBlock, orphanAnnotations } = useMemo(() => {
    const map = new Map<string, DocumentAnnotation[]>();
    const orphans: DocumentAnnotation[] = [];
    const blockIds = new Set(blocks.map((b) => b.blockId));

    for (const ann of annotations) {
      if (hideResolved && ann.resolved) continue;
      if (blockIds.has(ann.blockId)) {
        const list = map.get(ann.blockId) ?? [];
        list.push(ann);
        map.set(ann.blockId, list);
        continue;
      }
      // Try gentle quote match if document was edited slightly
      const quoteKey = ann.quote.trim().slice(0, 32);
      const matchedBlock =
        quoteKey.length >= 6
          ? blocks.find((b) => b.quote.includes(quoteKey) || b.markdown.includes(quoteKey))
          : undefined;
      if (matchedBlock) {
        const list = map.get(matchedBlock.blockId) ?? [];
        list.push(ann);
        map.set(matchedBlock.blockId, list);
      } else {
        orphans.push(ann);
      }
    }
    return { annotationsByBlock: map, orphanAnnotations: orphans };
  }, [annotations, blocks, hideResolved]);

  const openEditorForBlock = useCallback((blockId: string) => {
    setEditingBlockId((prev) => (prev === blockId ? null : blockId));
    setNoteDraft('');
  }, []);

  const handleSubmitNote = useCallback(
    async (block: MarkdownSemanticBlock) => {
      const clean = noteDraft.trim();
      if (!clean || submittingNote) return;
      setSubmittingNote(true);
      try {
        await onAddAnnotation({
          threadId,
          targetType,
          targetId,
          blockId: block.blockId,
          quote: block.quote,
          note: clean,
        });
        setNoteDraft('');
        setEditingBlockId(null);
      } finally {
        setSubmittingNote(false);
      }
    },
    [noteDraft, onAddAnnotation, submittingNote, targetId, targetType, threadId],
  );

  const toggleRevisionExpanded = useCallback(
    (revId: string) => {
      setExpandedRevIds((prev) => {
        const base =
          prev === null
            ? new Set(sortedRevisions[0] ? [sortedRevisions[0].id] : [])
            : new Set(prev);
        if (base.has(revId)) base.delete(revId);
        else base.add(revId);
        return base;
      });
    },
    [sortedRevisions],
  );

  const renderAnnotationCard = (ann: DocumentAnnotation) => (
    <div key={ann.id} className={`paa-note-card ${ann.resolved ? 'resolved' : ''}`}>
      <div className="paa-note-head">
        <div className="paa-note-meta">
          <span className="paa-note-status">
            {ann.resolved ? (
              <>
                <CircleCheck size={12} strokeWidth={1.8} trigger="none" />
                <span>已解决</span>
              </>
            ) : (
              <span>待修订批注</span>
            )}
          </span>
          <span>·</span>
          <span>{formatRevisionTime(ann.createdAt)}</span>
        </div>

        <div className="paa-note-actions">
          {onResolveAnnotation && (
            <button
              type="button"
              className="paa-note-act-btn"
              onClick={() => void onResolveAnnotation(ann.id, !ann.resolved)}
              title={ann.resolved ? '重新标记为待处理' : '标记为已解决'}
            >
              {ann.resolved ? (
                <>
                  <RotateCcw size={11} strokeWidth={1.7} trigger="none" />
                  <span>重开</span>
                </>
              ) : (
                <>
                  <Check size={11} strokeWidth={1.8} trigger="none" />
                  <span>解决</span>
                </>
              )}
            </button>
          )}
          {onDeleteAnnotation && (
            <button
              type="button"
              className="paa-note-act-btn danger"
              onClick={() => void onDeleteAnnotation(ann.id)}
              title="删除这条批注"
              aria-label="删除批注"
            >
              <Trash size={11} strokeWidth={1.7} trigger="none" />
            </button>
          )}
        </div>
      </div>

      <div className="paa-note-body">{ann.note}</div>
    </div>
  );

  const showFooter =
    activeTab === 'document' &&
    Boolean(onReviseWithAnnotations || onApproveAndExecute || annotations.length > 0);

  return (
    <div className={`paa-shell ${className ?? ''}`}>
      {/* Compact Header + Tab Toggle */}
      <div className={`paa-header ${hideHeaderTitle ? 'paa-header-compact' : ''}`}>
        {!hideHeaderTitle && (
          <div className="paa-header-left">
            <FileText size={14} strokeWidth={1.7} trigger="none" />
            <span className="paa-title">
              {title || (targetType === 'plan' ? '执行方案' : '产物文档')}
            </span>
            {unresolvedAnnotations.length > 0 && (
              <span className="ssx-pill warn">{unresolvedAnnotations.length} 条待修订</span>
            )}
          </div>
        )}

        <div className="paa-tabs" role="tablist" aria-label="文档与版本历史切换">
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'document'}
            className={`paa-tab ${activeTab === 'document' ? 'active' : ''}`}
            onClick={() => setActiveTab('document')}
          >
            <MessageSquarePlus size={12} strokeWidth={1.7} trigger="none" />
            <span>文档与批注</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === 'history'}
            className={`paa-tab ${activeTab === 'history' ? 'active' : ''}`}
            onClick={() => setActiveTab('history')}
          >
            <History size={12} strokeWidth={1.7} trigger="none" />
            <span>版本历史 ({revisions.length})</span>
          </button>
        </div>

        {hideHeaderTitle && unresolvedAnnotations.length > 0 && (
          <span className="ssx-pill warn">{unresolvedAnnotations.length} 条待修订</span>
        )}
      </div>

      {/* Main Scroll Body */}
      <div className="paa-body">
        {activeTab === 'document' ? (
          <>
            {blocks.length === 0 ? (
              <div className="ssx-empty-box">
                <span className="ssx-empty-title">暂无文档内容</span>
                <span>方案或产物生成后，可悬停任意段落添加行内批注。</span>
              </div>
            ) : (
              blocks.map((block) => {
                const blockNotes = annotationsByBlock.get(block.blockId) ?? [];
                const isEditing = editingBlockId === block.blockId;
                const annotatable = block.kind !== 'hr';

                return (
                  <div
                    key={block.blockId}
                    className={`paa-block-wrap ${blockNotes.length > 0 ? 'has-notes' : ''} ${
                      isEditing ? 'editing' : ''
                    }`}
                  >
                    <div className="paa-block-content">
                      <MarkdownContent
                        text={block.markdown}
                        onOpenFile={onOpenFile}
                        onOpenUrl={onOpenUrl}
                      />
                    </div>

                    {annotatable && (
                      <button
                        type="button"
                        className="paa-annotate-btn"
                        onClick={() => openEditorForBlock(block.blockId)}
                        title="对此段落添加行内批注"
                      >
                        <MessageSquarePlus size={11} strokeWidth={1.8} trigger="none" />
                        <span>+ 批注</span>
                      </button>
                    )}

                    {/* Anchored inline editor */}
                    {isEditing && (
                      <div className="paa-editor">
                        <div className="paa-editor-quote" title={block.quote}>
                          引用：{block.quote}
                        </div>
                        <textarea
                          autoFocus
                          className="paa-textarea"
                          value={noteDraft}
                          onChange={(e) => setNoteDraft(e.target.value)}
                          placeholder="输入针对这段方案/产物的修改意见或追问…"
                          {...noteIme.compositionProps}
                          onKeyDown={(e) => {
                            if (noteIme.handleImeKeyDown(e)) return;
                            if (e.key === 'Escape') {
                              e.preventDefault();
                              setEditingBlockId(null);
                            } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                              e.preventDefault();
                              void handleSubmitNote(block);
                            }
                          }}
                        />
                        <div className="paa-editor-foot">
                          <span className="paa-editor-hint">⌘↵ 保存批注 · Esc 取消</span>
                          <div className="paa-editor-actions">
                            <button
                              type="button"
                              className="btn ghost xs"
                              disabled={submittingNote}
                              onClick={() => setEditingBlockId(null)}
                            >
                              取消
                            </button>
                            <button
                              type="button"
                              className="btn primary xs"
                              disabled={!noteDraft.trim() || submittingNote}
                              onClick={() => void handleSubmitNote(block)}
                            >
                              {submittingNote ? (
                                <LoaderCircle
                                  size={11}
                                  strokeWidth={1.8}
                                  trigger="none"
                                  className="nqr-spin"
                                />
                              ) : (
                                <Check size={11} strokeWidth={1.8} trigger="none" />
                              )}
                              <span>添加批注</span>
                            </button>
                          </div>
                        </div>
                      </div>
                    )}

                    {/* Anchored existing annotations */}
                    {blockNotes.length > 0 && (
                      <div className="paa-notes-stack">
                        {blockNotes.map((ann) => renderAnnotationCard(ann))}
                      </div>
                    )}
                  </div>
                );
              })
            )}

            {/* Preserved orphan annotations whose block changed */}
            {orphanAnnotations.length > 0 && (
              <div className="paa-orphan-section">
                <span className="paa-orphan-label">
                  其他历史批注（原段落已更新 · {orphanAnnotations.length} 条）
                </span>
                <div className="paa-notes-stack">
                  {orphanAnnotations.map((ann) => renderAnnotationCard(ann))}
                </div>
              </div>
            )}
          </>
        ) : (
          <div className="paa-rev-list">
            {loadingRevisions ? (
              <div className="ssx-empty-box">
                <LoaderCircle size={16} strokeWidth={1.7} trigger="none" className="nqr-spin" />
                <span>正在加载版本历史…</span>
              </div>
            ) : sortedRevisions.length === 0 ? (
              <div className="ssx-empty-box">
                <History size={16} strokeWidth={1.6} trigger="none" />
                <span className="ssx-empty-title">暂无版本历史</span>
                <span>每次发布或修订产物后，系统会自动保存快照与相对上一版的行级 Diff。</span>
              </div>
            ) : (
              sortedRevisions.map((rev, idx) => {
                const isOpen =
                  expandedRevIds === null ? idx === 0 : expandedRevIds.has(rev.id);
                const hasDiff = Boolean(rev.diffFromPrev && rev.diffFromPrev.trim().length > 0);
                const mode = revViewMode[rev.id] ?? (hasDiff ? 'diff' : 'full');

                return (
                  <div key={rev.id} className="paa-rev-card">
                    <button
                      type="button"
                      className="paa-rev-head"
                      onClick={() => toggleRevisionExpanded(rev.id)}
                      aria-expanded={isOpen}
                    >
                      <div className="paa-rev-head-left">
                        {isOpen ? (
                          <ChevronDown size={13} strokeWidth={1.8} trigger="none" />
                        ) : (
                          <ChevronRight size={13} strokeWidth={1.8} trigger="none" />
                        )}
                        <span className="paa-rev-ver">v{rev.version}</span>
                        <span className="paa-rev-title">{rev.title}</span>
                        {idx === 0 && <span className="ssx-pill ok">最新</span>}
                      </div>

                      <span className="paa-rev-time">
                        <Clock size={11} strokeWidth={1.6} trigger="none" />
                        <span>{formatRevisionTime(rev.createdAt)}</span>
                      </span>
                    </button>

                    {isOpen && (
                      <div className="paa-rev-body">
                        <div className="paa-rev-mode-bar">
                          <span className="paa-editor-hint">
                            {hasDiff ? '支持查看与上一版本的行级差异或完整内容' : '初始版本快照'}
                          </span>
                          <div className="paa-tabs">
                            {hasDiff && (
                              <button
                                type="button"
                                className={`paa-tab ${mode === 'diff' ? 'active' : ''}`}
                                onClick={() =>
                                  setRevViewMode((prev) => ({ ...prev, [rev.id]: 'diff' }))
                                }
                              >
                                行级 Diff
                              </button>
                            )}
                            <button
                              type="button"
                              className={`paa-tab ${mode === 'full' ? 'active' : ''}`}
                              onClick={() =>
                                setRevViewMode((prev) => ({ ...prev, [rev.id]: 'full' }))
                              }
                            >
                              完整快照
                            </button>
                          </div>
                        </div>

                        {mode === 'diff' && rev.diffFromPrev ? (
                          renderUnifiedDiff(rev.diffFromPrev)
                        ) : (
                          <MarkdownContent
                            text={rev.content}
                            onOpenFile={onOpenFile}
                            onOpenUrl={onOpenUrl}
                          />
                        )}
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>
        )}
      </div>

      {/* Sticky Compact Bottom Action Bar */}
      {showFooter && (
        <div className="paa-footer">
          <div className="paa-footer-info">
            {unresolvedAnnotations.length > 0 ? (
              <span>{unresolvedAnnotations.length} 条待处理批注</span>
            ) : (
              <span>悬停任意段落点击「+ 批注」添加修订意见</span>
            )}
            {resolvedCount > 0 && (
              <button
                type="button"
                className="link-btn"
                onClick={() => setHideResolved((v) => !v)}
              >
                {hideResolved ? `显示已解决 (${resolvedCount})` : `隐藏已解决 (${resolvedCount})`}
              </button>
            )}
          </div>

          <div className="paa-footer-actions">
            {unresolvedAnnotations.length > 0 && onReviseWithAnnotations && (
              <button
                type="button"
                className={onApproveAndExecute ? 'btn secondary sm' : 'btn primary sm'}
                disabled={revising || approving}
                onClick={() => void onReviseWithAnnotations(unresolvedAnnotations)}
              >
                {revising ? (
                  <LoaderCircle size={13} strokeWidth={1.8} trigger="none" className="nqr-spin" />
                ) : (
                  <Send size={12} strokeWidth={1.8} trigger="none" />
                )}
                <span>
                  {revising
                    ? '正在发送修订…'
                    : `带 ${unresolvedAnnotations.length} 条批注修订方案`}
                </span>
              </button>
            )}

            {onApproveAndExecute && (
              <button
                type="button"
                className="btn primary sm"
                disabled={approving || revising}
                onClick={() => void onApproveAndExecute()}
              >
                {approving ? (
                  <LoaderCircle size={13} strokeWidth={1.8} trigger="none" className="nqr-spin" />
                ) : (
                  <Play size={12} strokeWidth={1.8} trigger="none" />
                )}
                <span>{approving ? '执行中…' : '批准并执行'}</span>
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

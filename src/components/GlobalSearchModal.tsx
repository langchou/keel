import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ChevronDown,
  CornerDownLeft,
  Download,
  Folder,
  MessageSquareText,
  Search,
  SearchX,
  User,
  X,
} from 'lucide-react';
import { GLOBAL_SPACE_ID } from '../data/seed';
import {
  hasVisibleAssistantContent,
  sanitizeAssistantDisplayText,
} from '../lib/assistantSanitize';
import { useImeGuard } from '../lib/ime';
import { detectModKey } from '../lib/window';
import type { EngineId, ProjectRun, RepoWorkspace, StreamItem } from '../types/ipc';
import { DialogShell } from './motion/Overlays';
import { ENGINE_META, EngineLogo } from './VendorLogo';

export interface MessageSearchHit {
  threadId: string;
  slug: string;
  repo: string;
  msgIndex: number;
  role: 'user' | 'assistant' | 'deliverable' | 'plan' | string;
  snippet: string;
  time?: string | null;
  score?: number | null;
  engine?: EngineId | null;
  messageId?: string | null;
}

export type ThreadExportFormat = 'markdown' | 'json';

export interface ThreadExportPayload {
  filename: string;
  format: ThreadExportFormat;
  mimeType: string;
  content: string;
  bytes: number;
}

export interface GlobalSearchModalProps {
  open: boolean;
  onClose: () => void;
  projects: ProjectRun[];
  repos?: RepoWorkspace[];
  activeRepoId?: string | null;
  modKey?: '⌘' | 'Ctrl';
  onJumpToThread: (threadId: string, msgIndex: number) => void;
  onSearchMessages?: (
    query: string,
    repo: string | null,
    limit?: number,
  ) => Promise<MessageSearchHit[]>;
  onExportThread?: (threadId: string, format: ThreadExportFormat) => void | Promise<void>;
}

type RoleFilter = 'all' | 'user' | 'assistant';

const SEARCH_DEBOUNCE_MS = 150;
const MAX_SEARCH_RESULTS = 40;
const SNIPPET_WINDOW = 148;

/* ── Thread Export Helpers (Markdown / JSON) ── */

function sanitizeExportSlug(raw: string): string {
  const cleaned = raw
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}_-]+/gu, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 48);
  return cleaned || 'thread';
}

function formatExportTimestamp(date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(date.getMinutes())}`;
}

function describeStreamRole(item: StreamItem): string {
  switch (item.type) {
    case 'user':
      return '用户';
    case 'assistant': {
      const name = item.author || ENGINE_META[item.engine]?.name || item.engine;
      return `助手 · ${name}`;
    }
    case 'deliverable':
      return '交付摘要';
    case 'plan_proposal':
      return '执行计划';
    case 'auto_summary':
      return '协同进展';
    case 'product_decision':
      return '决策项';
    case 'delegation_card':
      return `子任务 · ${item.role || item.slug}`;
  }
}

export function formatThreadAsMarkdown(project: ProjectRun, repoName?: string): string {
  const exportedAt = new Date().toISOString();
  const repoLabel =
    project.repo === GLOBAL_SPACE_ID
      ? '自由空间'
      : repoName || project.repo;

  const headerCountIdx =
    3 + (project.branchName ? 1 : 0) + (project.acpEngine ? 1 : 0) + 1;
  const lines: string[] = [
    `# ${project.slug || project.id}`,
    '',
    `- **线程 ID**: \`${project.id}\``,
    `- **工作空间**: ${repoLabel}`,
    ...(project.branchName ? [`- **分支**: \`${project.branchName}\``] : []),
    ...(project.acpEngine ? [`- **引擎**: ${ENGINE_META[project.acpEngine]?.name ?? project.acpEngine}`] : []),
    '- **消息条数**: 0',
    `- **导出时间**: ${exportedAt}`,
    '',
    '---',
    '',
  ];

  let visibleIdx = 0;
  project.stream.forEach((item) => {
    if (item.type === 'assistant' && !hasVisibleAssistantContent(item)) {
      return;
    }
    visibleIdx += 1;
    const heading = describeStreamRole(item);
    const timeStr = 'time' in item && item.time ? ` · ${item.time}` : '';
    lines.push(`## #${visibleIdx} ${heading}${timeStr}`, '');

    switch (item.type) {
      case 'user': {
        if (item.mention) {
          lines.push(`> 提及：\`${item.mention}\``, '');
        }
        if (item.attachments && item.attachments.length > 0) {
          lines.push(
            `> 附件：${item.attachments.map((a) => `\`${a.name || a.path}\``).join('、')}`,
            '',
          );
        }
        lines.push(item.text || '', '');
        break;
      }
      case 'assistant': {
        if (item.thought && item.thought.trim()) {
          lines.push(
            '<details>',
            `<summary>思考过程${item.thoughtSec ? ` (${item.thoughtSec}s)` : ''}</summary>`,
            '',
            item.thought.trim(),
            '',
            '</details>',
            '',
          );
        }
        if (item.toolCalls && item.toolCalls.length > 0) {
          lines.push('**工具调用**：');
          for (const tc of item.toolCalls) {
            const target = tc.target ? ` \`${tc.target}\`` : '';
            const summary = tc.summary ? ` — ${tc.summary}` : '';
            lines.push(`- \`${tc.toolName}\`${target} (${tc.status})${summary}`);
          }
          lines.push('');
        }
        const cleanText = sanitizeAssistantDisplayText(item.text || '').trim();
        if (cleanText) {
          lines.push(cleanText, '');
        }
        break;
      }
      case 'deliverable': {
        lines.push(item.text || '', '');
        lines.push(
          `> 变更：${item.filesCount} 个文件 (+${item.add} / -${item.del}) · 验证：${item.testsSummary || '无'}`,
          '',
        );
        break;
      }
      case 'plan_proposal': {
        lines.push(`**${item.title}**`, '', item.summary || '', '');
        break;
      }
      case 'auto_summary': {
        lines.push(`**${item.headline}** (${item.duration})`, '');
        for (const step of item.steps) {
          lines.push(`- [${step.tag}] ${step.summary} (${step.time})`);
        }
        lines.push('');
        break;
      }
      case 'product_decision': {
        lines.push(`**${item.title}**`, '');
        for (const opt of item.options) {
          const mark = item.resolved === opt.id ? 'x' : ' ';
          lines.push(`- [${mark}] ${opt.label}`);
        }
        lines.push('');
        break;
      }
      case 'delegation_card': {
        lines.push(
          `- **角色**: ${item.role} (\`${item.slug}\`)`,
          `- **状态**: ${item.status}`,
          ...(item.branch ? [`- **分支**: \`${item.branch}\``] : []),
          '',
          item.summary || '',
          '',
        );
        break;
      }
    }
  });

  lines[headerCountIdx] = `- **消息条数**: ${visibleIdx}`;

  return lines.join('\n').trimEnd() + '\n';
}

export function formatThreadAsJson(project: ProjectRun, repoName?: string): string {
  const cleanStream = project.stream
    .filter((item) => item.type !== 'assistant' || hasVisibleAssistantContent(item))
    .map((item) =>
      item.type === 'assistant'
        ? { ...item, text: sanitizeAssistantDisplayText(item.text) }
        : item,
    );
  const payload = {
    schemaVersion: 1,
    exportedAt: new Date().toISOString(),
    app: 'Keel',
    thread: {
      id: project.id,
      slug: project.slug,
      repo: project.repo,
      repoName: project.repo === GLOBAL_SPACE_ID ? '自由空间' : repoName || project.repo,
      branchName: project.branchName ?? null,
      worktreePath: project.worktreePath ?? null,
      acpEngine: project.acpEngine ?? null,
      projectState: project.projectState,
      streamCount: cleanStream.length,
      stream: cleanStream,
    },
  };
  return JSON.stringify(payload, null, 2) + '\n';
}

export function buildThreadExportPayload(
  project: ProjectRun,
  format: ThreadExportFormat = 'markdown',
  repoName?: string,
): ThreadExportPayload {
  const content =
    format === 'json'
      ? formatThreadAsJson(project, repoName)
      : formatThreadAsMarkdown(project, repoName);
  const ext = format === 'json' ? 'json' : 'md';
  const mimeType =
    format === 'json' ? 'application/json;charset=utf-8' : 'text/markdown;charset=utf-8';
  const filename = `keel-${sanitizeExportSlug(project.slug || project.id)}-${formatExportTimestamp()}.${ext}`;
  const bytes =
    typeof TextEncoder !== 'undefined'
      ? new TextEncoder().encode(content).byteLength
      : content.length;
  return { filename, format, mimeType, content, bytes };
}

export function downloadThreadExport(
  project: ProjectRun,
  format: ThreadExportFormat = 'markdown',
  repoName?: string,
): ThreadExportPayload {
  const payload = buildThreadExportPayload(project, format, repoName);
  if (typeof window !== 'undefined' && typeof document !== 'undefined') {
    try {
      const blob = new Blob([payload.content], { type: payload.mimeType });
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = url;
      anchor.download = payload.filename;
      anchor.style.display = 'none';
      document.body.appendChild(anchor);
      anchor.click();
      document.body.removeChild(anchor);
      window.setTimeout(() => URL.revokeObjectURL(url), 1500);
    } catch {
      // Ignore download errors in headless/restricted contexts
    }
  }
  return payload;
}

export async function copyThreadAsMarkdown(
  project: ProjectRun,
  repoName?: string,
): Promise<boolean> {
  if (typeof navigator === 'undefined' || !navigator.clipboard?.writeText) return false;
  try {
    await navigator.clipboard.writeText(formatThreadAsMarkdown(project, repoName));
    return true;
  } catch {
    return false;
  }
}

/* ── Client-Side Fallback Full-Text Search ── */

function extractSearchableStreamEntry(item: StreamItem): {
  role: 'user' | 'assistant' | 'deliverable' | 'plan';
  text: string;
  time?: string | null;
  engine?: EngineId | null;
} | null {
  switch (item.type) {
    case 'user':
      return {
        role: 'user',
        text: [item.mention, item.text].filter(Boolean).join(' '),
        time: item.time,
      };
    case 'assistant': {
      const cleanText = sanitizeAssistantDisplayText(item.text || '');
      const toolBits = (item.toolCalls ?? [])
        .map((t) => [t.toolName, t.target, t.summary].filter(Boolean).join(' '))
        .join(' ');
      const joined = [cleanText, item.thought, toolBits].filter(Boolean).join('\n');
      if (!joined.trim()) return null;
      return {
        role: 'assistant',
        text: joined,
        time: item.time,
        engine: item.engine,
      };
    }
    case 'deliverable':
      return {
        role: 'assistant',
        text: [item.text, item.testsSummary].filter(Boolean).join('\n'),
        time: item.time,
      };
    case 'plan_proposal':
      return {
        role: 'assistant',
        text: [item.title, item.summary].filter(Boolean).join(' — '),
      };
    case 'auto_summary':
      return {
        role: 'assistant',
        text: [item.headline, ...item.steps.map((s) => `${s.tag} ${s.summary}`)].join(' · '),
      };
    case 'product_decision':
      return {
        role: 'assistant',
        text: [item.title, ...item.options.map((o) => o.label)].join(' · '),
      };
    case 'delegation_card':
      return {
        role: 'assistant',
        text: [item.role, item.slug, item.summary, item.question].filter(Boolean).join(' — '),
        time: item.time,
        engine: item.engine,
      };
  }
}

function normalizeWhitespace(input: string): string {
  return input.replace(/\s+/g, ' ').trim();
}

function buildSnippetWindow(rawText: string, tokens: string[]): string {
  const flat = normalizeWhitespace(rawText);
  if (!flat) return '';
  if (flat.length <= SNIPPET_WINDOW) return flat;

  const lower = flat.toLowerCase();
  let firstPos = -1;
  for (const tok of tokens) {
    const idx = lower.indexOf(tok);
    if (idx !== -1 && (firstPos === -1 || idx < firstPos)) {
      firstPos = idx;
    }
  }
  if (firstPos === -1) {
    return `${flat.slice(0, SNIPPET_WINDOW - 1)}…`;
  }

  const lead = 42;
  const start = Math.max(0, firstPos - lead);
  const end = Math.min(flat.length, start + SNIPPET_WINDOW);
  const prefix = start > 0 ? '…' : '';
  const suffix = end < flat.length ? '…' : '';
  return `${prefix}${flat.slice(start, end)}${suffix}`;
}

export function searchProjectsClientSide(
  projects: ProjectRun[],
  query: string,
  options?: { repo?: string | null; limit?: number },
): MessageSearchHit[] {
  const trimmed = query.trim();
  if (!trimmed) return [];

  const lowerQuery = trimmed.toLowerCase();
  const tokens = Array.from(new Set(lowerQuery.split(/\s+/).filter(Boolean)));
  if (tokens.length === 0) return [];

  const repoScope = options?.repo ?? null;
  const limit = options?.limit ?? MAX_SEARCH_RESULTS;

  const scored: Array<MessageSearchHit & { _rank: number }> = [];

  for (let pIdx = 0; pIdx < projects.length; pIdx += 1) {
    const proj = projects[pIdx];
    if (repoScope && proj.repo !== repoScope) continue;

    const slugLower = (proj.slug || '').toLowerCase();
    const slugMatchesAll = tokens.every((tok) => slugLower.includes(tok));
    let projHasMessageHit = false;

    for (let msgIndex = 0; msgIndex < proj.stream.length; msgIndex += 1) {
      const extracted = extractSearchableStreamEntry(proj.stream[msgIndex]);
      if (!extracted) continue;
      const text = extracted.text.trim();
      if (!text) continue;

      const combinedLower = `${slugLower}\n${text.toLowerCase()}`;
      if (!tokens.every((tok) => combinedLower.includes(tok))) continue;

      const textLower = text.toLowerCase();
      let score = 0;
      if (textLower.includes(lowerQuery)) score += 90;
      if (slugLower.includes(lowerQuery)) score += 45;

      let matchedCount = 0;
      for (const tok of tokens) {
        let pos = textLower.indexOf(tok);
        if (pos !== -1) {
          score += 28;
          // Early occurrence bonus
          score += Math.max(0, 14 - Math.floor(pos / 40));
          // Count up to 3 extra occurrences
          let extra = 0;
          while (extra < 3) {
            pos = textLower.indexOf(tok, pos + tok.length);
            if (pos === -1) break;
            extra += 1;
            score += 6;
          }
          matchedCount += 1;
        } else if (slugLower.includes(tok)) {
          score += 12;
        }
      }

      if (matchedCount === 0 && !slugMatchesAll) continue;
      projHasMessageHit = true;

      // Slight recency boost for newer messages and earlier projects in list
      const recencyBonus = (msgIndex / Math.max(1, proj.stream.length)) * 8 + Math.max(0, 10 - pIdx * 0.25);

      scored.push({
        threadId: proj.id,
        slug: proj.slug || proj.id,
        repo: proj.repo,
        msgIndex,
        role: extracted.role,
        snippet: buildSnippetWindow(text, tokens),
        time: extracted.time ?? null,
        score: Math.round(score + recencyBonus),
        engine: extracted.engine ?? proj.acpEngine ?? null,
        messageId: proj.stream[msgIndex].id,
        _rank: score + recencyBonus,
      });
    }

    // If only the thread title matched and stream was empty, still surface the thread cleanly
    if (!projHasMessageHit && slugMatchesAll) {
      scored.push({
        threadId: proj.id,
        slug: proj.slug || proj.id,
        repo: proj.repo,
        msgIndex: 0,
        role: 'assistant',
        snippet: proj.stream.length > 0 ? `${proj.stream.length} 条消息` : '空对话线程（标题匹配）',
        time: null,
        score: 36,
        engine: proj.acpEngine ?? null,
        _rank: 36,
      });
    }
  }

  scored.sort((a, b) => b._rank - a._rank);
  return scored.slice(0, limit).map(({ _rank: _unused, ...hit }) => hit);
}

/* ── Safe React Snippet Highlighter (Supports FTS5 <b>/<mark> markers AND raw query terms) ── */

function renderHighlightedSnippet(snippet: string, query: string): React.ReactNode {
  if (!snippet) return null;

  // 1) If backend FTS5 returned explicit <b>...</b> or <mark>...</mark> markers, parse safely without innerHTML
  const tagRegex = /<(?:b|mark)>([\s\S]*?)<\/(?:b|mark)>/gi;
  if (tagRegex.test(snippet)) {
    tagRegex.lastIndex = 0;
    const nodes: React.ReactNode[] = [];
    let lastIdx = 0;
    let match: RegExpExecArray | null;
    let keyIdx = 0;
    while ((match = tagRegex.exec(snippet)) !== null) {
      if (match.index > lastIdx) {
        nodes.push(snippet.slice(lastIdx, match.index));
      }
      nodes.push(
        <mark key={`m-${keyIdx++}`} className="gs-mark">
          {match[1]}
        </mark>,
      );
      lastIdx = match.index + match[0].length;
    }
    if (lastIdx < snippet.length) {
      nodes.push(snippet.slice(lastIdx));
    }
    return nodes;
  }

  // 2) Otherwise highlight query tokens directly in plain text
  const tokens = Array.from(
    new Set(
      query
        .trim()
        .split(/\s+/)
        .filter((t) => t.length > 0),
    ),
  ).sort((a, b) => b.length - a.length);

  if (tokens.length === 0) return snippet;

  const escaped = tokens.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  const re = new RegExp(`(${escaped.join('|')})`, 'gi');
  const parts = snippet.split(re);

  return parts.map((part, idx) =>
    idx % 2 === 1 ? (
      <mark key={`q-${idx}`} className="gs-mark">
        {part}
      </mark>
    ) : (
      <React.Fragment key={`t-${idx}`}>{part}</React.Fragment>
    ),
  );
}

function normalizeHitRole(role: string): 'user' | 'assistant' {
  return role.toLowerCase() === 'user' ? 'user' : 'assistant';
}

/* ── Scoped Orca-Caliber Styles (@layer components) ── */
const GLOBAL_SEARCH_CSS = `
@layer components {
  .gs-modal {
    display: flex;
    flex-direction: column;
    max-height: min(76vh, 620px);
  }

  .gs-head {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 11px 12px 11px 14px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface-elevated);
  }

  .gs-input {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    background: transparent;
    font-size: var(--t-read);
    color: var(--ink-primary);
    line-height: 1.4;
  }

  .gs-input::placeholder {
    color: var(--ink-muted);
  }

  .gs-clear-btn {
    width: 22px;
    height: 22px;
    border-radius: var(--r-sm);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: var(--ink-muted);
    flex-shrink: 0;
    transition: background var(--dur-fast) var(--ease-fast), color var(--dur-fast) var(--ease-fast);
  }

  .gs-clear-btn:hover {
    background: var(--hover);
    color: var(--ink-primary);
  }

  .gs-repo-select-wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
    flex-shrink: 0;
  }

  .gs-repo-select {
    appearance: none;
    -webkit-appearance: none;
    height: 26px;
    max-width: 152px;
    padding: 0 22px 0 9px;
    border-radius: var(--r-sm);
    border: 1px solid var(--line-soft);
    background: var(--surface-recessed);
    color: var(--ink-secondary);
    font-size: var(--t-small);
    font-weight: 500;
    cursor: pointer;
    text-overflow: ellipsis;
    transition: border-color var(--dur-fast) var(--ease-fast), color var(--dur-fast) var(--ease-fast), background var(--dur-fast) var(--ease-fast);
  }

  .gs-repo-select:hover {
    border-color: var(--line-mid);
    color: var(--ink-primary);
  }

  .gs-repo-select:focus-visible {
    outline: none;
    border-color: var(--accent-border);
    box-shadow: 0 0 0 2px var(--accent-bg);
    color: var(--ink-primary);
  }

  .gs-repo-chev {
    position: absolute;
    right: 6px;
    pointer-events: none;
    color: var(--ink-muted);
    display: inline-flex;
    align-items: center;
  }

  .gs-meta-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 7px 14px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface-panel);
    font-size: var(--t-meta);
    color: var(--ink-muted);
  }

  .gs-meta-left {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    font-variant-numeric: tabular-nums;
  }

  .gs-role-pills {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 2px;
    border-radius: var(--r-sm);
    background: var(--surface-recessed);
    box-shadow: inset 0 0 0 1px var(--line-soft);
  }

  .gs-role-pill {
    height: 20px;
    padding: 0 7px;
    border-radius: 4px;
    font-size: var(--t-meta);
    font-weight: 500;
    color: var(--ink-muted);
    transition: background var(--dur-fast) var(--ease-fast), color var(--dur-fast) var(--ease-fast);
  }

  .gs-role-pill:hover {
    color: var(--ink-primary);
  }

  .gs-role-pill.active {
    background: var(--surface-elevated);
    color: var(--ink-primary);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08), inset 0 0 0 1px var(--line-soft);
  }

  .gs-source-badge {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-family: var(--font-mono);
    font-size: 10.5px;
    color: var(--ink-muted);
    white-space: nowrap;
  }

  .gs-pulse-dot {
    width: 6px;
    height: 6px;
    border-radius: var(--r-pill);
    background: var(--accent-signal);
    opacity: 0.8;
  }

  .gs-list {
    flex: 1;
    min-height: 160px;
    max-height: 410px;
    overflow-y: auto;
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    background: var(--surface-elevated);
  }

  .gs-section-label {
    padding: 4px 8px 3px;
    font-size: var(--t-meta);
    font-weight: 600;
    color: var(--ink-muted);
    letter-spacing: 0.01em;
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .gs-hit-card {
    width: 100%;
    text-align: left;
    padding: 9px 11px;
    border-radius: var(--r-ctl);
    background: transparent;
    border: 1px solid transparent;
    display: flex;
    flex-direction: column;
    gap: 5px;
    transition: background var(--dur-fast) var(--ease-fast), border-color var(--dur-fast) var(--ease-fast);
    cursor: pointer;
  }

  .gs-hit-card:hover {
    background: var(--hover);
  }

  .gs-hit-card.selected {
    background: var(--selected);
    border-color: var(--line-mid);
  }

  .gs-hit-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    min-width: 0;
  }

  .gs-hit-ident {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex: 1;
  }

  .gs-role-tag {
    height: 18px;
    padding: 0 6px;
    border-radius: var(--r-pill);
    font-size: 10.5px;
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .gs-role-tag.user {
    background: var(--surface-recessed);
    box-shadow: inset 0 0 0 1px var(--line-soft);
    color: var(--ink-secondary);
  }

  .gs-role-tag.assistant {
    background: var(--accent-bg);
    box-shadow: inset 0 0 0 1px var(--accent-border);
    color: var(--accent-ink);
  }

  .gs-hit-slug {
    font-size: var(--t-ui);
    font-weight: 500;
    color: var(--ink-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .gs-repo-badge {
    height: 18px;
    padding: 0 6px;
    border-radius: 4px;
    background: var(--surface-recessed);
    box-shadow: inset 0 0 0 1px var(--line-soft);
    color: var(--ink-muted);
    font-family: var(--font-mono);
    font-size: 10.5px;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    flex-shrink: 0;
    max-width: 132px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .gs-hit-right {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
    font-family: var(--font-mono);
    font-size: 10.5px;
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }

  .gs-snippet {
    font-size: var(--t-small);
    line-height: 1.56;
    color: var(--ink-secondary);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    word-break: break-word;
  }

  .gs-hit-card.selected .gs-snippet {
    color: var(--ink-primary);
  }

  .gs-mark {
    background: var(--accent-bg);
    color: var(--accent-ink);
    font-weight: 600;
    padding: 0 2px;
    border-radius: 3px;
  }

  .gs-empty {
    flex: 1;
    min-height: 180px;
    padding: 28px 20px;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
    text-align: center;
    color: var(--ink-muted);
  }

  .gs-empty-title {
    font-size: var(--t-ui);
    font-weight: 500;
    color: var(--ink-secondary);
  }

  .gs-empty-sub {
    font-size: var(--t-small);
    color: var(--ink-muted);
    max-width: 380px;
    line-height: 1.5;
  }

  .gs-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 14px;
    border-top: 1px solid var(--line-soft);
    background: var(--surface-panel);
    font-size: var(--t-meta);
    color: var(--ink-muted);
  }

  .gs-foot-hints {
    display: inline-flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }

  .gs-hint-item {
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }

  .gs-keycap {
    min-width: 18px;
    height: 18px;
    padding: 0 5px;
    border-radius: 4px;
    background: var(--surface-elevated);
    box-shadow: inset 0 -1px 0 var(--line-mid), 0 0 0 1px var(--line-soft);
    font-family: var(--font-mono);
    font-size: 10px;
    font-weight: 500;
    color: var(--ink-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  .gs-foot-actions {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .gs-export-btn {
    height: 22px;
    padding: 0 8px;
    border-radius: var(--r-sm);
    border: 1px solid var(--line-soft);
    background: var(--surface-elevated);
    color: var(--ink-secondary);
    font-size: var(--t-meta);
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    transition: background var(--dur-fast) var(--ease-fast), color var(--dur-fast) var(--ease-fast), border-color var(--dur-fast) var(--ease-fast);
  }

  .gs-export-btn:hover {
    background: var(--hover);
    border-color: var(--line-mid);
    color: var(--ink-primary);
  }
}
`;

export function GlobalSearchModal({
  open,
  onClose,
  projects,
  repos = [],
  activeRepoId = null,
  modKey,
  onJumpToThread,
  onSearchMessages,
  onExportThread,
}: GlobalSearchModalProps) {
  const resolvedModKey = modKey ?? detectModKey();
  const [query, setQuery] = useState('');
  const [repoScope, setRepoScope] = useState<string>('all');
  const [roleFilter, setRoleFilter] = useState<RoleFilter>('all');
  const [activeIdx, setActiveIdx] = useState(0);
  const [backendHits, setBackendHits] = useState<MessageSearchHit[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [usedFtsBackend, setUsedFtsBackend] = useState(false);
  const [compositionTick, setCompositionTick] = useState(0);

  const ime = useImeGuard();
  const { isComposingNow } = ime;
  const inputRef = useRef<HTMLInputElement | null>(null);
  const rowRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const requestSeqRef = useRef(0);
  const onSearchMessagesRef = useRef(onSearchMessages);
  onSearchMessagesRef.current = onSearchMessages;
  const hasBackendSearch = Boolean(onSearchMessages);

  // Build repo display lookup + selector options
  const repoLabelMap = useMemo(() => {
    const map = new Map<string, string>();
    map.set(GLOBAL_SPACE_ID, '自由空间');
    for (const r of repos) {
      map.set(r.id, r.short || r.name || r.id);
    }
    return map;
  }, [repos]);

  const repoOptions = useMemo(() => {
    const seen = new Set<string>();
    const opts: Array<{ id: string; label: string }> = [
      { id: 'all', label: '全部空间' },
      { id: GLOBAL_SPACE_ID, label: '自由空间' },
    ];
    seen.add('all');
    seen.add(GLOBAL_SPACE_ID);

    if (activeRepoId && !seen.has(activeRepoId)) {
      seen.add(activeRepoId);
      const baseLabel = repoLabelMap.get(activeRepoId) ?? activeRepoId;
      opts.push({ id: activeRepoId, label: `${baseLabel} (当前)` });
    }
    for (const r of repos) {
      if (seen.has(r.id)) continue;
      seen.add(r.id);
      opts.push({ id: r.id, label: r.short || r.name || r.id });
    }
    for (const p of projects) {
      if (!p.repo || seen.has(p.repo)) continue;
      seen.add(p.repo);
      opts.push({ id: p.repo, label: repoLabelMap.get(p.repo) ?? p.repo });
    }
    return opts;
  }, [repos, projects, repoLabelMap, activeRepoId]);

  const projectById = useMemo(() => {
    const map = new Map<string, ProjectRun>();
    for (const p of projects) map.set(p.id, p);
    return map;
  }, [projects]);

  const totalMessageCount = useMemo(
    () => projects.reduce((sum, p) => sum + p.stream.length, 0),
    [projects],
  );

  // Reset transient selection on open and focus input
  useEffect(() => {
    if (!open) return;
    setActiveIdx(0);
    const raf = requestAnimationFrame(() => {
      inputRef.current?.focus({ preventScroll: true });
      inputRef.current?.select();
    });
    return () => cancelAnimationFrame(raf);
  }, [open]);

  const trimmedQuery = query.trim();
  const effectiveRepo = repoScope === 'all' ? null : repoScope;

  // Instant client-side fallback search over in-memory projects
  const clientHits = useMemo(() => {
    if (!trimmedQuery) return [];
    return searchProjectsClientSide(projects, trimmedQuery, {
      repo: effectiveRepo,
      limit: MAX_SEARCH_RESULTS,
    });
  }, [projects, trimmedQuery, effectiveRepo]);

  const clientHitsCountRef = useRef(clientHits.length);
  clientHitsCountRef.current = clientHits.length;

  // Debounced backend FTS5 search when onSearchMessages is provided (pauses during active IME composition)
  useEffect(() => {
    if (!open) return;
    if (!trimmedQuery || !hasBackendSearch) {
      requestSeqRef.current += 1;
      setBackendHits(null);
      setUsedFtsBackend(false);
      setSearching(false);
      return;
    }

    if (isComposingNow()) {
      return;
    }

    const seq = ++requestSeqRef.current;
    setSearching(true);

    const timer = window.setTimeout(() => {
      const searchFn = onSearchMessagesRef.current;
      if (!searchFn || isComposingNow() || requestSeqRef.current !== seq) return;
      void Promise.resolve(searchFn(trimmedQuery, effectiveRepo, MAX_SEARCH_RESULTS))
        .then((hits) => {
          if (requestSeqRef.current !== seq) return;
          if (Array.isArray(hits) && (hits.length > 0 || clientHitsCountRef.current === 0)) {
            setBackendHits(hits);
            setUsedFtsBackend(true);
          } else {
            // Backend returned empty while local in-memory stream has hits -> seamlessly keep local hits
            setBackendHits(null);
            setUsedFtsBackend(false);
          }
        })
        .catch(() => {
          if (requestSeqRef.current !== seq) return;
          setBackendHits(null);
          setUsedFtsBackend(false);
        })
        .finally(() => {
          if (requestSeqRef.current === seq) {
            setSearching(false);
          }
        });
    }, SEARCH_DEBOUNCE_MS);

    return () => {
      window.clearTimeout(timer);
    };
  }, [open, trimmedQuery, effectiveRepo, hasBackendSearch, compositionTick, isComposingNow]);

  // Recent thread preview hits when query is empty
  const recentThreadHits = useMemo<MessageSearchHit[]>(() => {
    if (trimmedQuery) return [];
    const filtered = effectiveRepo
      ? projects.filter((p) => p.repo === effectiveRepo)
      : projects;

    return filtered.slice(0, 8).map((p) => {
      let lastMsgIdx = Math.max(0, p.stream.length - 1);
      let role: 'user' | 'assistant' = 'assistant';
      let snippet = '暂无消息，点击进入对话';
      let time: string | null = null;
      let engine: EngineId | null = p.acpEngine ?? null;

      for (let i = p.stream.length - 1; i >= 0; i -= 1) {
        const ext = extractSearchableStreamEntry(p.stream[i]);
        if (ext && ext.text.trim()) {
          lastMsgIdx = i;
          role = ext.role === 'user' ? 'user' : 'assistant';
          snippet = normalizeWhitespace(ext.text).slice(0, SNIPPET_WINDOW);
          if (normalizeWhitespace(ext.text).length > SNIPPET_WINDOW) snippet += '…';
          time = ext.time ?? null;
          engine = ext.engine ?? engine;
          break;
        }
      }

      return {
        threadId: p.id,
        slug: p.slug || p.id,
        repo: p.repo,
        msgIndex: lastMsgIdx,
        role,
        snippet,
        time,
        engine,
      };
    });
  }, [trimmedQuery, effectiveRepo, projects]);

  const rawHits = trimmedQuery ? (backendHits ?? clientHits) : recentThreadHits;

  const visibleHits = useMemo(() => {
    if (!trimmedQuery || roleFilter === 'all') return rawHits;
    return rawHits.filter((h) => normalizeHitRole(h.role) === roleFilter);
  }, [rawHits, trimmedQuery, roleFilter]);

  const safeIdx = visibleHits.length > 0 ? Math.min(activeIdx, visibleHits.length - 1) : 0;
  const activeHit = visibleHits[safeIdx] ?? null;

  useEffect(() => {
    setActiveIdx(0);
  }, [trimmedQuery, repoScope, roleFilter]);

  useEffect(() => {
    rowRefs.current.length = visibleHits.length;
    if (!open) return;
    const el = rowRefs.current[safeIdx];
    el?.scrollIntoView({ block: 'nearest' });
  }, [open, safeIdx, visibleHits.length]);

  const commitJump = useCallback(
    (hit: MessageSearchHit) => {
      onJumpToThread(hit.threadId, hit.msgIndex);
      onClose();
    },
    [onJumpToThread, onClose],
  );

  const handleExportActiveHit = useCallback(() => {
    if (!activeHit) return;
    if (onExportThread) {
      void onExportThread(activeHit.threadId, 'markdown');
      return;
    }
    const targetProj = projectById.get(activeHit.threadId);
    if (targetProj) {
      downloadThreadExport(targetProj, 'markdown', repoLabelMap.get(targetProj.repo));
    }
  }, [activeHit, onExportThread, projectById, repoLabelMap]);

  const canExportActiveHit = Boolean(
    activeHit && (onExportThread || projectById.has(activeHit.threadId)),
  );

  const shortcutHint = resolvedModKey === '⌘' ? '⌘⇧F' : 'Ctrl+Shift+F';

  return (
    <DialogShell
      open={open}
      onClose={onClose}
      width={640}
      ariaLabel="全局消息检索"
      className="gs-modal"
    >
      <style>{GLOBAL_SEARCH_CSS}</style>

      {/* Top Search Bar + Repo Scope Dropdown */}
      <div className="gs-head">
        <Search size={16} strokeWidth={1.65} color="var(--ink-muted)" />
        <input
          ref={inputRef}
          autoFocus
          className="gs-input"
          value={query}
          {...ime.compositionProps}
          onCompositionEnd={() => {
            ime.compositionProps.onCompositionEnd();
            setCompositionTick((t) => t + 1);
          }}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (ime.handleImeKeyDown(e)) return;
            if (e.key === 'ArrowDown') {
              e.preventDefault();
              if (visibleHits.length > 0) {
                setActiveIdx((prev) => (prev + 1) % visibleHits.length);
              }
            } else if (e.key === 'ArrowUp') {
              e.preventDefault();
              if (visibleHits.length > 0) {
                setActiveIdx((prev) => (prev - 1 + visibleHits.length) % visibleHits.length);
              }
            } else if (e.key === 'Enter' && activeHit) {
              e.preventDefault();
              commitJump(activeHit);
            }
          }}
          placeholder="跨线程检索全部对话内容、代码片段或结论…"
          aria-label="全局消息搜索关键词"
        />

        {query && (
          <button
            type="button"
            className="gs-clear-btn"
            aria-label="清空搜索词"
            onClick={() => {
              setQuery('');
              inputRef.current?.focus();
            }}
          >
            <X size={13} strokeWidth={1.8} />
          </button>
        )}

        <div className="gs-repo-select-wrap">
          <select
            className="gs-repo-select"
            value={repoScope}
            aria-label="按工作区范围筛选"
            onChange={(e) => setRepoScope(e.target.value)}
          >
            {repoOptions.map((opt) => (
              <option key={opt.id} value={opt.id}>
                {opt.label}
              </option>
            ))}
          </select>
          <span className="gs-repo-chev" aria-hidden="true">
            <ChevronDown size={12} strokeWidth={1.7} />
          </span>
        </div>

        <span className="gs-keycap">ESC</span>
      </div>

      {/* Meta & Role Filter Bar */}
      <div className="gs-meta-bar">
        <div className="gs-meta-left">
          {trimmedQuery ? (
            <>
              <span>
                {searching
                  ? '正在检索…'
                  : `找到 ${visibleHits.length} 条匹配`}
              </span>
              <div className="gs-role-pills" role="radiogroup" aria-label="按发言角色筛选">
                {(
                  [
                    { id: 'all', label: '全部' },
                    { id: 'user', label: '用户' },
                    { id: 'assistant', label: '助手' },
                  ] as const
                ).map((opt) => (
                  <button
                    key={opt.id}
                    type="button"
                    role="radio"
                    aria-checked={roleFilter === opt.id}
                    className={`gs-role-pill ${roleFilter === opt.id ? 'active' : ''}`}
                    onClick={() => setRoleFilter(opt.id)}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>
            </>
          ) : (
            <span>
              共索引 {projects.length} 条线程 · {totalMessageCount} 条消息
            </span>
          )}
        </div>

        <span className="gs-source-badge">
          {searching && <span className="gs-pulse-dot" aria-hidden="true" />}
          <span>
            {usedFtsBackend
              ? 'FTS5 全文索引'
              : onSearchMessages
                ? 'FTS5 · 本地瞬时'
                : '本地瞬时检索'}
          </span>
        </span>
      </div>

      {/* Results List */}
      <div className="gs-list" role="listbox" aria-label="全局消息检索结果">
        {visibleHits.length === 0 ? (
          <div className="gs-empty">
            {trimmedQuery ? (
              <>
                <SearchX size={22} strokeWidth={1.5} color="var(--ink-muted)" />
                <div className="gs-empty-title">
                  未找到与「{trimmedQuery}」匹配的消息
                </div>
                <div className="gs-empty-sub">
                  尝试缩短关键词、用空格拆分多个词条，或切换回「全部空间」扩大检索范围。
                </div>
                {(repoScope !== 'all' || roleFilter !== 'all') && (
                  <button
                    type="button"
                    className="btn secondary sm"
                    style={{ marginTop: 4 }}
                    onClick={() => {
                      setRepoScope('all');
                      setRoleFilter('all');
                    }}
                  >
                    重置为全部空间与角色
                  </button>
                )}
              </>
            ) : (
              <>
                <MessageSquareText size={22} strokeWidth={1.5} color="var(--ink-muted)" />
                <div className="gs-empty-title">暂无可检索的对话记录</div>
                <div className="gs-empty-sub">
                  发起对话后，可随时按 {shortcutHint} 跨项目全文检索历史消息与结论。
                </div>
              </>
            )}
          </div>
        ) : (
          <>
            {!trimmedQuery && (
              <div className="gs-section-label">
                <span>最近对话线程</span>
                <span>输入关键词全文检索</span>
              </div>
            )}
            {visibleHits.map((hit, idx) => {
              const selected = idx === safeIdx;
              const roleKind = normalizeHitRole(hit.role);
              const repoLabel = repoLabelMap.get(hit.repo) ?? hit.repo;
              const resolvedEngine = hit.engine ?? projectById.get(hit.threadId)?.acpEngine ?? null;

              return (
                <button
                  key={`${hit.threadId}-${hit.msgIndex}-${idx}`}
                  ref={(el) => {
                    rowRefs.current[idx] = el;
                  }}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  className={`gs-hit-card ${selected ? 'selected' : ''}`}
                  onMouseEnter={() => {
                    if (activeIdx !== idx) setActiveIdx(idx);
                  }}
                  onClick={() => commitJump(hit)}
                >
                  <div className="gs-hit-top">
                    <div className="gs-hit-ident">
                      <span className={`gs-role-tag ${roleKind}`}>
                        {roleKind === 'user' ? (
                          <User size={10} strokeWidth={1.8} />
                        ) : resolvedEngine ? (
                          <EngineLogo engine={resolvedEngine} size={11} />
                        ) : (
                          <MessageSquareText size={10} strokeWidth={1.8} />
                        )}
                        <span>{roleKind === 'user' ? '用户' : '助手'}</span>
                      </span>

                      <span className="gs-hit-slug" title={hit.slug}>
                        {trimmedQuery
                          ? renderHighlightedSnippet(hit.slug, trimmedQuery)
                          : hit.slug}
                      </span>

                      <span className="gs-repo-badge" title={repoLabel}>
                        <Folder size={10} strokeWidth={1.6} />
                        <span>{repoLabel}</span>
                      </span>
                    </div>

                    <span className="gs-hit-right">
                      <span>#{hit.msgIndex + 1}</span>
                      {hit.time && <span>{hit.time}</span>}
                      {selected && (
                        <CornerDownLeft size={11} strokeWidth={1.7} color="var(--ink-secondary)" />
                      )}
                    </span>
                  </div>

                  <div className="gs-snippet">
                    {trimmedQuery
                      ? renderHighlightedSnippet(hit.snippet, trimmedQuery)
                      : hit.snippet}
                  </div>
                </button>
              );
            })}
          </>
        )}
      </div>

      {/* Compact Footer */}
      <div className="gs-foot">
        <div className="gs-foot-hints">
          <span className="gs-hint-item">
            <span className="gs-keycap">↑</span>
            <span className="gs-keycap">↓</span>
            <span>切换</span>
          </span>
          <span className="gs-hint-item">
            <span className="gs-keycap">↵</span>
            <span>跳转定位</span>
          </span>
          <span className="gs-hint-item">
            <span className="gs-keycap">Esc</span>
            <span>关闭</span>
          </span>
        </div>

        <div className="gs-foot-actions">
          {canExportActiveHit && (
            <button
              type="button"
              className="gs-export-btn"
              title="将当前选中线程导出为 Markdown 文件"
              onClick={handleExportActiveHit}
            >
              <Download size={11} strokeWidth={1.7} />
              <span>导出 MD</span>
            </button>
          )}
          <span className="gs-keycap">{shortcutHint}</span>
        </div>
      </div>
    </DialogShell>
  );
}

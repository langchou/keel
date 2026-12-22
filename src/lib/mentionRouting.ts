import type { EngineId, GlobalAgent, SharedBotRecord, WorkerNode } from '../types/ipc';

export type RoutedMentionKind = 'bot' | 'agent' | 'worker';

export interface RoutedMentionTarget {
  /** Normalized handle with leading `@`, e.g. `@repo-patrol` */
  handle: string;
  /** Lowercase handle without leading `@`, used for deduplication */
  key: string;
  kind: RoutedMentionKind;
  /** Human-readable display name */
  name: string;
  /** Role / subtitle shown on delegation cards & tooltips */
  role: string;
  engine: EngineId;
  model?: string | null;
  effort?: string | null;
  botId?: string;
  agentId?: string;
  workerSlug?: string;
}

export interface MentionRoutingCatalog {
  bots?: readonly SharedBotRecord[];
  globalAgents?: readonly GlobalAgent[];
  workers?: readonly WorkerNode[];
}

interface TextSpan {
  start: number;
  end: number;
  isCode: boolean;
}

/**
 * Splits text into plain-text spans and code spans (fenced ``` blocks and inline `...` spans)
 * so `@handles` inside pasted code snippets are never misinterpreted as routing targets.
 */
function splitCodeSpans(text: string): TextSpan[] {
  const spans: TextSpan[] = [];
  const len = text.length;
  let i = 0;
  let plainStart = 0;

  while (i < len) {
    if (text[i] === '`') {
      let tickCount = 1;
      while (i + tickCount < len && text[i + tickCount] === '`') {
        tickCount += 1;
      }
      const fence = '`'.repeat(tickCount);
      const closeIdx = text.indexOf(fence, i + tickCount);
      if (closeIdx >= 0) {
        if (i > plainStart) {
          spans.push({ start: plainStart, end: i, isCode: false });
        }
        const end = closeIdx + tickCount;
        spans.push({ start: i, end, isCode: true });
        i = end;
        plainStart = end;
        continue;
      }
      i += tickCount;
      continue;
    }
    i += 1;
  }

  if (plainStart < len) {
    spans.push({ start: plainStart, end: len, isCode: false });
  }
  return spans;
}

function normalizeHandle(raw: string): string {
  const clean = raw.trim().replace(/^@+/, '');
  return clean ? `@${clean}` : '';
}

function normalizeKey(raw: string): string {
  return raw.trim().replace(/^@+/, '').toLowerCase();
}

/** Characters that indicate an email local-part or identifier immediately before `@`. */
const EMAIL_LOCAL_CHAR_RE = /[a-zA-Z0-9._+-]/;
const ASCII_HANDLE_RE = /^[a-z0-9._-]+$/i;
const ASCII_HANDLE_CONT_RE = /[a-zA-Z0-9_-]/;
const NON_ASCII_BOUNDARY_RE = /[\s.,，。;；:：!！?？()（）[\]【】「」《》、/\\]/;
const CONTEXT_MENTION_PREFIXES = new Set(['file', 'folder', 'dir', 'diff', 'git', 'commit', 'log', 'terminal', 'term', 'pty']);

function hasValidTrailingBoundary(text: string, endIdx: number, key: string): boolean {
  if (endIdx >= text.length) return true;
  const next = text[endIdx];
  if (next === ':' && CONTEXT_MENTION_PREFIXES.has(key)) {
    return false;
  }
  if (ASCII_HANDLE_RE.test(key)) {
    return !ASCII_HANDLE_CONT_RE.test(next);
  }
  return NON_ASCII_BOUNDARY_RE.test(next);
}

function buildSortedCatalog(catalog: MentionRoutingCatalog): RoutedMentionTarget[] {
  const map = new Map<string, RoutedMentionTarget>();

  // Priority 1: Shared Bots (`shared_bots`)
  for (const bot of catalog.bots ?? []) {
    const handle = normalizeHandle(bot.handle);
    const key = normalizeKey(bot.handle);
    if (!key || map.has(key)) continue;
    map.set(key, {
      handle,
      key,
      kind: 'bot',
      name: bot.name?.trim() || handle,
      role: bot.name?.trim() || handle,
      engine: bot.engine,
      model: bot.modelId ?? null,
      effort: bot.effort ?? null,
      botId: bot.id,
    });
  }

  // Priority 2: Global Specialist Agents (`global_agents`)
  for (const agent of catalog.globalAgents ?? []) {
    const handle = normalizeHandle(agent.handle);
    const key = normalizeKey(agent.handle);
    if (!key || map.has(key)) continue;
    map.set(key, {
      handle,
      key,
      kind: 'agent',
      name: agent.name?.trim() || handle,
      role: agent.role?.trim() || agent.name?.trim() || handle,
      engine: agent.engine,
      model: null,
      effort: null,
      agentId: agent.id,
    });
  }

  // Priority 3: Active Swarm Workers in current thread
  for (const worker of catalog.workers ?? []) {
    const handle = normalizeHandle(worker.slug);
    const key = normalizeKey(worker.slug);
    if (!key || map.has(key)) continue;
    map.set(key, {
      handle,
      key,
      kind: 'worker',
      name: worker.group?.trim() || handle,
      role: worker.group?.trim() || handle,
      engine: worker.engine,
      model: null,
      effort: null,
      workerSlug: worker.slug.replace(/^@+/, ''),
    });
  }

  // Sort longest handle first so `@repo-patrol-v2` matches before `@repo-patrol`
  return Array.from(map.values()).sort((a, b) => b.key.length - a.key.length);
}

/**
 * Extracts all known Bot / GlobalAgent / Swarm Worker `@mentions` from `text` in order of
 * first appearance (deduplicated, ignoring code spans and email addresses, supporting both
 * space-separated mentions and CJK-adjacent mentions like `请@repo-patrol帮我看一下`).
 */
export function extractRoutedTargets(
  text: string,
  catalog: MentionRoutingCatalog,
): RoutedMentionTarget[] {
  if (!text || !text.includes('@')) return [];
  const candidates = buildSortedCatalog(catalog);
  if (candidates.length === 0) return [];

  const lowerText = text.toLowerCase();
  const spans = splitCodeSpans(text);
  const seen = new Set<string>();
  const results: RoutedMentionTarget[] = [];

  for (const span of spans) {
    if (span.isCode) continue;
    let i = span.start;
    while (i < span.end) {
      const atIdx = text.indexOf('@', i);
      if (atIdx < 0 || atIdx >= span.end) break;

      if (atIdx > 0 && EMAIL_LOCAL_CHAR_RE.test(text[atIdx - 1])) {
        i = atIdx + 1;
        continue;
      }

      let matchedTarget: RoutedMentionTarget | null = null;
      for (const candidate of candidates) {
        const endIdx = atIdx + 1 + candidate.key.length;
        if (endIdx > span.end) continue;
        if (
          lowerText.startsWith(candidate.key, atIdx + 1) &&
          hasValidTrailingBoundary(text, endIdx, candidate.key)
        ) {
          matchedTarget = candidate;
          break;
        }
      }

      if (matchedTarget) {
        if (!seen.has(matchedTarget.key)) {
          seen.add(matchedTarget.key);
          results.push(matchedTarget);
        }
        i = atIdx + 1 + matchedTarget.key.length;
      } else {
        i = atIdx + 1;
      }
    }
  }

  return results;
}

/**
 * Removes all non-code occurrences of `@handle` from `draft` while preserving surrounding
 * text, punctuation, and newlines cleanly.
 */
export function removeMentionFromDraft(draft: string, rawHandle: string): string {
  const targetKey = normalizeKey(rawHandle);
  if (!draft || !targetKey) return draft;

  const lowerDraft = draft.toLowerCase();
  const spans = splitCodeSpans(draft);
  let out = '';

  for (const span of spans) {
    if (span.isCode) {
      out += draft.slice(span.start, span.end);
      continue;
    }

    let cursor = span.start;
    let i = span.start;
    let rebuilt = '';

    while (i < span.end) {
      const atIdx = draft.indexOf('@', i);
      if (atIdx < 0 || atIdx >= span.end) break;

      const endIdx = atIdx + 1 + targetKey.length;
      const isMatch =
        endIdx <= span.end &&
        !(atIdx > 0 && EMAIL_LOCAL_CHAR_RE.test(draft[atIdx - 1])) &&
        lowerDraft.startsWith(targetKey, atIdx + 1) &&
        hasValidTrailingBoundary(draft, endIdx, targetKey);

      if (!isMatch) {
        i = atIdx + 1;
        continue;
      }

      const before = draft.slice(cursor, atIdx);
      let afterStart = endIdx;
      if (afterStart < span.end && (draft[afterStart] === ' ' || draft[afterStart] === '\t')) {
        afterStart += 1;
      } else if (before.endsWith(' ') || before.endsWith('\t')) {
        rebuilt += before.slice(0, -1);
        cursor = afterStart;
        i = afterStart;
        continue;
      }

      rebuilt += before;
      cursor = afterStart;
      i = afterStart;
    }

    rebuilt += draft.slice(cursor, span.end);
    out += rebuilt;
  }

  return out
    .replace(/[ \t]{2,}/g, ' ')
    .replace(/^[ \t]+/gm, (lead) => (lead.length <= 1 ? '' : lead))
    .trimEnd();
}

/**
 * Builds the task prompt sent to a routed child target.
 * Keeps the user's original message at the top so delegation cards & child streams stay clean,
 * and appends a focused multi-target coordination footnote when routing to 2+ targets in parallel.
 */
export function buildRoutedPromptForTarget(
  fullText: string,
  target: RoutedMentionTarget,
  allTargets: readonly RoutedMentionTarget[],
): string {
  const clean = fullText.trim();
  if (allTargets.length <= 1) {
    return clean;
  }
  const handlesList = allTargets.map((t) => t.handle).join('、');
  return `${clean}\n\n[多目标并行路由：用户在这条消息中同时 @ 了 ${handlesList}。请你作为 ${target.handle}（${target.name}）专注完成与你相关的部分并直接回复，无需代其他并行目标作答。]`;
}

import type { ProjectRun, StreamItem, ThreadUiMetaPatch } from '../types/ipc.ts';

/**
 * Bulk array / heavy map keys that must NEVER be sent through `patch_thread_ui_meta`.
 */
export const FORBIDDEN_THREAD_UI_META_KEYS = new Set<string>([
  'stream',
  'files',
  'ptyLogs',
  'ptyMounted',
  'workers',
  'notes',
  'artifacts',
  'swarmBoard',
  'swarmSnapshots',
  'testsLog',
  'projectState',
  'delegatedStatus',
  'pendingQuestion',
]);

/**
 * Allowed scalar keys in `ThreadUiMetaPatch`.
 * Core 6 fields match M1-A `Store::patch_thread_ui_meta`; narrow scalar extensions
 * cover remaining UI-only metadata updates that have no dedicated RPC yet.
 */
export const ALLOWED_THREAD_UI_META_KEYS = new Set<string>([
  'selectedWorkerId',
  'activeFileIdx',
  'ambient',
  'prNumber',
  'prUrl',
  'testsLabel',
  'slug',
  'titleSource',
  'branchName',
  'worktreePath',
  'acpSessionId',
  'acpEngine',
  'threadSource',
  'delegatedAgentHandle',
]);

/**
 * Validates and normalizes a `ThreadUiMetaPatch` with strict tri-state semantics:
 * - `undefined` entries are omitted (leave unchanged on backend)
 * - `null` entries are preserved explicitly (clear field on backend)
 * - forbidden bulk fields throw immediately to prevent accidental full-row overwrites
 */
export function sanitizeThreadUiMetaPatch(patch: ThreadUiMetaPatch): ThreadUiMetaPatch {
  const clean: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(patch as Record<string, unknown>)) {
    if (FORBIDDEN_THREAD_UI_META_KEYS.has(key)) {
      throw new Error(
        `patch_thread_ui_meta forbids bulk/kernel-owned field "${key}"; use a dedicated RPC instead`,
      );
    }
    if (!ALLOWED_THREAD_UI_META_KEYS.has(key)) {
      throw new Error(`patch_thread_ui_meta received unknown field "${key}"`);
    }
    if (value === undefined) continue;
    if (key === 'slug' && value === null) continue;
    if (key === 'activeFileIdx') {
      if (typeof value !== 'number' || !Number.isFinite(value)) {
        throw new Error('patch_thread_ui_meta.activeFileIdx must be a finite number');
      }
      clean[key] = Math.max(0, Math.floor(value));
      continue;
    }
    clean[key] = value;
  }
  return clean as ThreadUiMetaPatch;
}

/**
 * Builds the exact wire params `{ threadId, patch }` for `patch_thread_ui_meta`,
 * or returns `null` when the sanitized patch has no fields to update (no-op).
 */
export function buildPatchThreadUiMetaArgs(
  threadId: string,
  patch: ThreadUiMetaPatch,
): { threadId: string; patch: ThreadUiMetaPatch } | null {
  const cleanPatch = sanitizeThreadUiMetaPatch(patch);
  if (Object.keys(cleanPatch).length === 0) return null;
  return { threadId, patch: cleanPatch };
}

/**
 * Builds wire params for `workspace_write_file`, omitting `expectedEtag` when
 * `undefined` to stay 100% backward-compatible across M1-A merge boundaries.
 */
export function buildWorkspaceWriteFileArgs(
  path: string,
  content: string,
  repoRoot?: string | null,
  expectedEtag?: string | null,
): Record<string, unknown> {
  const params: Record<string, unknown> = {
    path,
    content,
    repoRoot: repoRoot ?? null,
  };
  if (expectedEtag !== undefined) {
    params.expectedEtag = expectedEtag;
  }
  return params;
}

/**
 * Applies a sanitized `ThreadUiMetaPatch` to a `ProjectRun` in-memory (browser fallback & tests),
 * strictly preserving `stream`, `files`, `ptyLogs`, `workers`, `notes`, and `artifacts`.
 */
export function applyThreadUiMetaPatchToProject(
  thread: ProjectRun,
  patch: ThreadUiMetaPatch,
): ProjectRun {
  const clean = sanitizeThreadUiMetaPatch(patch);
  if (Object.keys(clean).length === 0) return thread;

  const next: ProjectRun = { ...thread };
  if ('selectedWorkerId' in clean) {
    next.selectedWorkerId = clean.selectedWorkerId ?? '';
  }
  if ('activeFileIdx' in clean && typeof clean.activeFileIdx === 'number') {
    next.activeFileIdx = clean.activeFileIdx;
  }
  if ('ambient' in clean) {
    next.ambient = clean.ambient ?? 'emerald';
  }
  if ('prNumber' in clean) {
    next.prNumber = clean.prNumber ?? null;
  }
  if ('prUrl' in clean) {
    next.prUrl = clean.prUrl ?? null;
  }
  if ('testsLabel' in clean) {
    next.testsLabel = clean.testsLabel ?? '—';
  }
  if ('slug' in clean) {
    next.slug = clean.slug ?? '新对话';
  }
  if ('titleSource' in clean) {
    next.titleSource = clean.titleSource ?? null;
  }
  if ('branchName' in clean) {
    next.branchName = clean.branchName ?? null;
  }
  if ('worktreePath' in clean) {
    next.worktreePath = clean.worktreePath ?? null;
  }
  if ('acpSessionId' in clean) {
    next.acpSessionId = clean.acpSessionId ?? null;
  }
  if ('acpEngine' in clean) {
    next.acpEngine = clean.acpEngine ?? null;
  }
  if ('threadSource' in clean) {
    next.threadSource = clean.threadSource ?? null;
  }
  if ('delegatedAgentHandle' in clean) {
    next.delegatedAgentHandle = clean.delegatedAgentHandle ?? null;
  }
  return next;
}

function userAttachmentSignature(item: Extract<StreamItem, { type: 'user' }>): string {
  if (!item.attachments?.length) return '';
  return item.attachments.map((a) => `${a.kind}:${a.path || a.name}`).join('|');
}

function isMatchingUserBubble(
  a: StreamItem,
  b: StreamItem,
): boolean {
  if (a.type !== 'user' || b.type !== 'user') return false;
  if (a.text.trim() !== b.text.trim()) return false;
  if ((a.mention ?? '') !== (b.mention ?? '')) return false;
  return userAttachmentSignature(a) === userAttachmentSignature(b);
}

function areStreamItemsEquivalent(a: StreamItem, b: StreamItem): boolean {
  if (a === b) return true;
  if (a.id !== b.id || a.type !== b.type) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

/**
 * Deduplicating stream append/upsert helper:
 * 1. Exact ID match updates the item in place (returning the original array reference when unchanged
 *    to preserve React memo/state bailout with zero allocation).
 * 2. When an authoritative user item arrives right after an optimistic local user bubble with a
 *    different ID, inspects ONLY contiguous trailing unanswered `user` items (stops immediately at
 *    any non-user item so repeated prompts or Turn Retry never overwrite an earlier turn).
 */
export function dedupeAppendStreamItem(
  stream: StreamItem[],
  item: StreamItem,
): StreamItem[] {
  if (!item?.id) return stream;
  const exactIdx = stream.findIndex((s) => s.id === item.id);
  if (exactIdx >= 0) {
    if (areStreamItemsEquivalent(stream[exactIdx], item)) {
      return stream;
    }
    const next = [...stream];
    next[exactIdx] = item;
    return next;
  }

  if (item.type === 'user' && stream.length > 0) {
    const windowStart = Math.max(0, stream.length - 3);
    for (let i = stream.length - 1; i >= windowStart; i -= 1) {
      const candidate = stream[i];
      // Never cross an assistant/summary/delegation boundary into a prior completed turn
      if (candidate.type !== 'user') break;
      if (isMatchingUserBubble(candidate, item)) {
        const next = [...stream];
        next[i] = item;
        return next;
      }
    }
  }

  return [...stream, item];
}

function hasTrailingMatchingUserBubble(
  stream: StreamItem[],
  item: Extract<StreamItem, { type: 'user' }>,
): boolean {
  const windowStart = Math.max(0, stream.length - 4);
  for (let i = stream.length - 1; i >= windowStart; i -= 1) {
    const candidate = stream[i];
    if (candidate.type !== 'user') break;
    if (isMatchingUserBubble(candidate, item)) return true;
  }
  return false;
}

export interface MergeHydratedStreamOptions {
  /**
   * True when `currentStream` already represents a hydrated historical window (e.g. during
   * reconnect/`replay_gap`). When there is zero ID overlap against a new tail page (e.g. >60
   * missed messages), replacing with the authoritative tail prevents inverting old pre-gap
   * history after the newly hydrated tail window.
   */
  currentWasHydrated?: boolean;
}

/** Returns true when `hydratedItems` shares at least one item ID with `currentStream`. */
export function hasStreamOverlap(
  hydratedItems: StreamItem[],
  currentStream: StreamItem[],
): boolean {
  if (hydratedItems.length === 0 || currentStream.length === 0) return false;
  const hydratedIds = new Set(hydratedItems.map((it) => it.id));
  for (let i = 0; i < currentStream.length; i += 1) {
    if (hydratedIds.has(currentStream[i].id)) return true;
  }
  return false;
}

/**
 * Merges a hydrated historical tail page from `load_thread_stream` with any
 * items already present in memory:
 * - Preserves already-loaded older pages before the overlap window (e.g. after "Load older messages" + reconnect).
 * - Places authoritative `hydratedItems` in backend order.
 * - On zero overlap: if `currentWasHydrated` is true (disjoint >60-msg replay_gap), adopts the
 *   authoritative tail `hydratedItems` without appending stale pre-gap history at the end;
 *   if cold-start unhydrated, appends unseen in-flight live items at the tail.
 * - Appends only newer unseen live items after the overlap window in O(N+M) without inner spreads.
 * - Returns `currentStream` unchanged (exact reference) when the merged result is equivalent.
 */
export function mergeHydratedThreadStream(
  hydratedItems: StreamItem[],
  currentStream: StreamItem[],
  opts?: MergeHydratedStreamOptions,
): StreamItem[] {
  if (hydratedItems.length === 0) return currentStream;
  if (currentStream.length === 0) return hydratedItems;

  const hydratedIds = new Set(hydratedItems.map((it) => it.id));
  let firstOverlapIdx = -1;
  let lastOverlapIdx = -1;
  for (let i = 0; i < currentStream.length; i += 1) {
    if (hydratedIds.has(currentStream[i].id)) {
      if (firstOverlapIdx < 0) firstOverlapIdx = i;
      lastOverlapIdx = i;
    }
  }

  // Disjoint replay_gap (> page limit) on an already-hydrated thread: replace with authoritative tail
  if (firstOverlapIdx < 0 && opts?.currentWasHydrated) {
    return hydratedItems;
  }

  const olderPrefix =
    firstOverlapIdx > 0 ? currentStream.slice(0, firstOverlapIdx) : [];
  const newerTail =
    lastOverlapIdx >= 0 ? currentStream.slice(lastOverlapIdx + 1) : currentStream;

  const seenIds = new Set<string>();
  const merged: StreamItem[] = [];
  for (const oldItem of olderPrefix) {
    if (!oldItem?.id || seenIds.has(oldItem.id)) continue;
    seenIds.add(oldItem.id);
    merged.push(oldItem);
  }
  for (const hItem of hydratedItems) {
    if (!hItem?.id || seenIds.has(hItem.id)) continue;
    seenIds.add(hItem.id);
    merged.push(hItem);
  }
  for (const liveItem of newerTail) {
    if (!liveItem?.id || seenIds.has(liveItem.id)) continue;
    if (liveItem.type === 'user' && hasTrailingMatchingUserBubble(merged, liveItem)) {
      continue;
    }
    seenIds.add(liveItem.id);
    merged.push(liveItem);
  }

  if (
    merged.length === currentStream.length &&
    merged.every((it, idx) => areStreamItemsEquivalent(it, currentStream[idx]))
  ) {
    return currentStream;
  }
  return merged;
}

export interface StreamPageMetaLike {
  hasMore: boolean;
  oldestSeq: number | null;
  totalCount: number;
  loading: boolean;
  loadFailed?: boolean;
}

/**
 * Protects unhydrated lightweight `list_threads` projections (`stream: []`) from being
 * mistaken for empty disposable drafts and deleted on thread switch.
 *
 * A thread is only safe to auto-prune/reuse as an empty draft when:
 * - It has no local stream items and no ACP session binding, AND
 * - Either `loadThreadStream` explicitly succeeded with `totalCount === 0` (never on `loadFailed`), OR
 *   this client session created it blank and has not appended any message yet.
 */
export function isConfirmedEmptyThread(
  thread: ProjectRun,
  pageMeta: StreamPageMetaLike | undefined,
  sessionCreatedEmptyIds: ReadonlySet<string>,
): boolean {
  if (thread.stream.length > 0) return false;
  if (thread.acpSessionId) return false;
  if (thread.projectState !== 'chat') return false;
  if (pageMeta != null) {
    if (pageMeta.loadFailed) return false;
    return !pageMeta.loading && pageMeta.totalCount === 0;
  }
  return sessionCreatedEmptyIds.has(thread.id);
}

/**
 * Merges a lightweight `list_threads` / `bootstrap_state` thread projection into
 * an already-hydrated in-memory `ProjectRun`, preserving hydrated `stream`, `files`,
 * `ptyLogs`, `artifacts`, and `swarmSnapshots` whenever the incoming projection omits them.
 */
export function mergeLightweightThreadMeta(
  existing: ProjectRun | undefined,
  incoming: ProjectRun,
): ProjectRun {
  if (!existing) return incoming;
  return {
    ...existing,
    ...incoming,
    stream: incoming.stream.length > 0 ? incoming.stream : existing.stream,
    files: incoming.files.length > 0 ? incoming.files : existing.files,
    ptyLogs:
      incoming.ptyLogs && Object.keys(incoming.ptyLogs).length > 0
        ? incoming.ptyLogs
        : existing.ptyLogs,
    artifacts: incoming.artifacts.length > 0 ? incoming.artifacts : existing.artifacts,
    swarmSnapshots:
      incoming.swarmSnapshots && incoming.swarmSnapshots.length > 0
        ? incoming.swarmSnapshots
        : existing.swarmSnapshots,
  };
}

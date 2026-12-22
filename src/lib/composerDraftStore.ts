import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { PastedSnippetItem } from '../components/PastedSnippetChips';
import type { PromptAttachment } from '../types/ipc';
import {
  assignImageIndices,
  isValidImageIndex,
  MAX_IMAGE_INDEX,
  normalizeAttachmentsWithImageIndices,
  removeAttachmentAndSyncSeq,
  type AssignImageIndicesResult,
  type RemoveAttachmentResult,
} from './imagePlaceholders';
import { isTauriRuntime } from './ipc';

export interface ComposerDraftRecord {
  text: string;
  pastedSnippets: PastedSnippetItem[];
  attachments: PromptAttachment[];
  activeMention: string | null;
  imageSeq: number;
  updatedAt: number;
}

const STORAGE_KEY = 'keel:composer:drafts:v1';
const MAX_STORED_DRAFTS = 80;
const MAX_STORED_TEXT_CHARS = 100_000;
const MAX_STORED_SNIPPET_CHARS = 120_000;
const MAX_STORED_SNIPPETS = 20;
const FLUSH_DEBOUNCE_MS = 250;

const EMPTY_SNIPPETS: PastedSnippetItem[] = [];
const EMPTY_ATTACHMENTS: PromptAttachment[] = [];
const EMPTY_RECORD: ComposerDraftRecord = Object.freeze({
  text: '',
  pastedSnippets: EMPTY_SNIPPETS,
  attachments: EMPTY_ATTACHMENTS,
  activeMention: null,
  imageSeq: 0,
  updatedAt: 0,
});

const drafts = new Map<string, ComposerDraftRecord>();
const attachmentListeners = new Set<() => void>();
const mentionListeners = new Set<() => void>();

let hydrated = false;
let dirty = false;
let flushTimer: number | null = null;
let lifecycleHooked = false;

function normalizeKey(key: string | null | undefined): string | null {
  if (!key) return null;
  const clean = key.trim();
  return clean.length > 0 ? clean : null;
}

function isRecordEmpty(rec: ComposerDraftRecord): boolean {
  return (
    rec.text.length === 0 &&
    rec.pastedSnippets.length === 0 &&
    rec.attachments.length === 0 &&
    !rec.activeMention
  );
}

function sanitizeAttachmentForPersistence(att: PromptAttachment): PromptAttachment {
  const keepPreview =
    !isTauriRuntime() &&
    typeof att.previewDataUrl === 'string' &&
    att.previewDataUrl.length < 180_000;
  return {
    id: att.id,
    kind: att.kind,
    path: att.path,
    name: att.name,
    mimeType: att.mimeType ?? null,
    isDirectory: Boolean(att.isDirectory),
    ...(att.kind === 'image' && isValidImageIndex(att.imageIndex)
      ? { imageIndex: att.imageIndex }
      : {}),
    ...(keepPreview ? { previewDataUrl: att.previewDataUrl } : {}),
  };
}

function isValidSnippet(raw: unknown): raw is PastedSnippetItem {
  if (!raw || typeof raw !== 'object') return false;
  const s = raw as Partial<PastedSnippetItem>;
  return (
    typeof s.id === 'string' &&
    typeof s.index === 'number' &&
    typeof s.label === 'string' &&
    typeof s.content === 'string' &&
    typeof s.kind === 'string' &&
    typeof s.lineCount === 'number' &&
    typeof s.byteSize === 'number' &&
    typeof s.previewLine === 'string' &&
    typeof s.createdAt === 'number'
  );
}

function isValidAttachment(raw: unknown): raw is PromptAttachment {
  if (!raw || typeof raw !== 'object') return false;
  const a = raw as Partial<PromptAttachment>;
  return (
    typeof a.id === 'string' &&
    (a.kind === 'file' || a.kind === 'image') &&
    typeof a.path === 'string' &&
    a.path.length > 0 &&
    typeof a.name === 'string'
  );
}

function installLifecycleFlushHooks(): void {
  if (lifecycleHooked || typeof window === 'undefined') return;
  lifecycleHooked = true;
  const onFlush = () => {
    flushComposerDrafts();
  };
  window.addEventListener('pagehide', onFlush);
  window.addEventListener('beforeunload', onFlush);
  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'hidden') {
        flushComposerDrafts();
      }
    });
  }
}

function ensureHydrated(): void {
  if (hydrated) return;
  hydrated = true;
  installLifecycleFlushHooks();
  if (typeof window === 'undefined') return;
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return;
    for (const [key, val] of Object.entries(parsed as Record<string, unknown>)) {
      const cleanKey = normalizeKey(key);
      if (!cleanKey || !val || typeof val !== 'object' || Array.isArray(val)) continue;
      const obj = val as Record<string, unknown>;
      const text = typeof obj.text === 'string' ? obj.text : '';
      const pastedSnippets = Array.isArray(obj.pastedSnippets)
        ? obj.pastedSnippets.filter(isValidSnippet)
        : EMPTY_SNIPPETS;
      const rawAttachments = Array.isArray(obj.attachments)
        ? obj.attachments.filter(isValidAttachment)
        : EMPTY_ATTACHMENTS;
      const rawImageSeq =
        typeof obj.imageSeq === 'number' &&
        Number.isInteger(obj.imageSeq) &&
        obj.imageSeq >= 0 &&
        obj.imageSeq <= MAX_IMAGE_INDEX
          ? obj.imageSeq
          : 0;
      const { attachments: normalizedAttachments, nextSeq: imageSeq } =
        normalizeAttachmentsWithImageIndices(rawAttachments, rawImageSeq);
      const activeMention =
        typeof obj.activeMention === 'string' && obj.activeMention.trim().length > 0
          ? obj.activeMention
          : null;
      const updatedAt =
        typeof obj.updatedAt === 'number' && Number.isFinite(obj.updatedAt)
          ? obj.updatedAt
          : Date.now();
      const rec: ComposerDraftRecord = {
        text,
        pastedSnippets: pastedSnippets.length > 0 ? pastedSnippets : EMPTY_SNIPPETS,
        attachments: normalizedAttachments.length > 0 ? normalizedAttachments : EMPTY_ATTACHMENTS,
        activeMention,
        imageSeq,
        updatedAt,
      };
      if (!isRecordEmpty(rec)) {
        drafts.set(cleanKey, rec);
      }
    }
  } catch {
    // Ignore corrupt or unavailable localStorage gracefully
  }
}

function notifyAttachments(): void {
  for (const fn of attachmentListeners) {
    fn();
  }
}

function notifyMentions(): void {
  for (const fn of mentionListeners) {
    fn();
  }
}

function scheduleFlush(): void {
  dirty = true;
  if (typeof window === 'undefined') return;
  if (flushTimer !== null) return;
  flushTimer = window.setTimeout(() => {
    flushTimer = null;
    flushComposerDrafts();
  }, FLUSH_DEBOUNCE_MS);
}

/**
 * Persist all dirty unsent drafts to localStorage immediately (called on unmount,
 * pagehide/beforeunload, visibilitychange, and explicit clear/send).
 */
export function flushComposerDrafts(): void {
  if (flushTimer !== null && typeof window !== 'undefined') {
    window.clearTimeout(flushTimer);
    flushTimer = null;
  }
  if (!dirty || typeof window === 'undefined') return;
  dirty = false;
  try {
    if (drafts.size === 0) {
      window.localStorage.removeItem(STORAGE_KEY);
      return;
    }
    const entries = Array.from(drafts.entries())
      .filter(([, rec]) => !isRecordEmpty(rec))
      .sort((a, b) => b[1].updatedAt - a[1].updatedAt)
      .slice(0, MAX_STORED_DRAFTS);

    const payload: Record<string, ComposerDraftRecord> = {};
    for (const [key, rec] of entries) {
      const serializedSnippets = rec.pastedSnippets
        .slice(0, MAX_STORED_SNIPPETS)
        .filter((s) => s.content.length <= MAX_STORED_SNIPPET_CHARS);
      const serializedAttachments = rec.attachments.map(sanitizeAttachmentForPersistence);
      const serializedText =
        rec.text.length > MAX_STORED_TEXT_CHARS
          ? rec.text.slice(0, MAX_STORED_TEXT_CHARS)
          : rec.text;
      if (
        serializedText.length === 0 &&
        serializedSnippets.length === 0 &&
        serializedAttachments.length === 0 &&
        !rec.activeMention
      ) {
        continue;
      }
      payload[key] = {
        text: serializedText,
        pastedSnippets: serializedSnippets,
        attachments: serializedAttachments,
        activeMention: rec.activeMention,
        imageSeq: rec.imageSeq,
        updatedAt: rec.updatedAt,
      };
    }

    if (Object.keys(payload).length === 0) {
      window.localStorage.removeItem(STORAGE_KEY);
    } else {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(payload));
    }
  } catch {
    // Ignore quota errors gracefully; in-memory drafts remain intact
  }
}

function upsertDraft(
  key: string | null | undefined,
  mutate: (prev: ComposerDraftRecord) => ComposerDraftRecord,
  opts?: {
    notifyAttachmentSubs?: boolean;
    notifyMentionSubs?: boolean;
    immediateFlush?: boolean;
    skipAttachmentNormalize?: boolean;
  },
): void {
  ensureHydrated();
  const cleanKey = normalizeKey(key);
  if (!cleanKey) return;
  const prev = drafts.get(cleanKey) ?? EMPTY_RECORD;
  const next = mutate(prev);
  if (next === prev) return;
  const needsAttachmentNormalize =
    !opts?.skipAttachmentNormalize && next.attachments !== prev.attachments;
  const { attachments: normalizedAttachments, nextSeq: normalizedImageSeq } =
    needsAttachmentNormalize
      ? normalizeAttachmentsWithImageIndices(next.attachments, next.imageSeq)
      : { attachments: next.attachments, nextSeq: next.imageSeq };
  const nextNormalized: ComposerDraftRecord = {
    text: next.text,
    pastedSnippets: next.pastedSnippets.length > 0 ? next.pastedSnippets : EMPTY_SNIPPETS,
    attachments: normalizedAttachments.length > 0 ? normalizedAttachments : EMPTY_ATTACHMENTS,
    activeMention: next.activeMention?.trim() ? next.activeMention : null,
    imageSeq: normalizedImageSeq,
    updatedAt: Date.now(),
  };

  if (isRecordEmpty(nextNormalized)) {
    if (!drafts.has(cleanKey)) return;
    drafts.delete(cleanKey);
  } else {
    drafts.set(cleanKey, nextNormalized);
  }

  if (opts?.notifyAttachmentSubs) notifyAttachments();
  if (opts?.notifyMentionSubs) notifyMentions();
  if (opts?.immediateFlush) {
    dirty = true;
    flushComposerDrafts();
  } else {
    scheduleFlush();
  }
}

export function getComposerDraft(key: string | null | undefined): ComposerDraftRecord {
  ensureHydrated();
  const cleanKey = normalizeKey(key);
  if (!cleanKey) return EMPTY_RECORD;
  return drafts.get(cleanKey) ?? EMPTY_RECORD;
}

export function getComposerDraftText(key: string | null | undefined): string {
  return getComposerDraft(key).text;
}

export function getComposerDraftSnippets(key: string | null | undefined): PastedSnippetItem[] {
  return getComposerDraft(key).pastedSnippets;
}

export function getComposerDraftAttachments(key: string | null | undefined): PromptAttachment[] {
  return getComposerDraft(key).attachments;
}

export function getComposerDraftMention(key: string | null | undefined): string | null {
  return getComposerDraft(key).activeMention;
}

export function hasComposerDraft(key: string | null | undefined): boolean {
  const rec = getComposerDraft(key);
  return (
    rec.text.trim().length > 0 ||
    rec.pastedSnippets.length > 0 ||
    rec.attachments.length > 0 ||
    Boolean(rec.activeMention)
  );
}

export function setComposerDraftText(key: string | null | undefined, text: string): void {
  upsertDraft(key, (prev) => (prev.text === text ? prev : { ...prev, text }));
}

export function setComposerDraftSnippets(
  key: string | null | undefined,
  pastedSnippets: PastedSnippetItem[],
): void {
  upsertDraft(key, (prev) => ({ ...prev, pastedSnippets }));
}

export function setComposerDraftAttachments(
  key: string | null | undefined,
  attachments: PromptAttachment[],
): void {
  upsertDraft(
    key,
    (prev) => {
      const { attachments: normalized, nextSeq } = normalizeAttachmentsWithImageIndices(
        attachments,
        prev.imageSeq,
      );
      return { ...prev, attachments: normalized, imageSeq: nextSeq };
    },
    { notifyAttachmentSubs: true, skipAttachmentNormalize: true },
  );
}

/**
 * Atomically append attachments to a draft, deduplicating by path and assigning
 * stable monotonic 1-based `imageIndex` values to newly attached images.
 */
export function appendComposerDraftAttachments(
  key: string | null | undefined,
  incoming: readonly PromptAttachment[],
): AssignImageIndicesResult {
  ensureHydrated();
  const cleanKey = normalizeKey(key);
  if (!cleanKey || incoming.length === 0) {
    const existing = getComposerDraft(cleanKey);
    return {
      nextAttachments: existing.attachments,
      added: [],
      addedImages: [],
      nextSeq: existing.imageSeq,
    };
  }
  const prev = drafts.get(cleanKey) ?? EMPTY_RECORD;
  const result = assignImageIndices(prev.attachments, incoming, prev.imageSeq);
  if (result.added.length === 0 && result.nextAttachments === prev.attachments) {
    return result;
  }
  upsertDraft(
    cleanKey,
    (cur) => ({
      ...cur,
      attachments: result.nextAttachments,
      imageSeq: result.nextSeq,
    }),
    { notifyAttachmentSubs: true, skipAttachmentNormalize: true },
  );
  return result;
}

/**
 * Atomically remove an attachment by ID from a draft without renumbering remaining images.
 */
export function removeComposerDraftAttachment(
  key: string | null | undefined,
  attId: string,
): RemoveAttachmentResult {
  ensureHydrated();
  const cleanKey = normalizeKey(key);
  if (!cleanKey) {
    return {
      nextAttachments: EMPTY_ATTACHMENTS,
      removedAttachment: null,
      removedImageIndex: null,
      nextSeq: 0,
    };
  }
  const prev = drafts.get(cleanKey) ?? EMPTY_RECORD;
  const result = removeAttachmentAndSyncSeq(prev.attachments, attId, prev.imageSeq);
  if (!result.removedAttachment) {
    return result;
  }
  upsertDraft(
    cleanKey,
    (cur) => ({
      ...cur,
      attachments: result.nextAttachments,
      imageSeq: result.nextSeq,
    }),
    { notifyAttachmentSubs: true, skipAttachmentNormalize: true },
  );
  return result;
}

export function setComposerDraftMention(
  key: string | null | undefined,
  activeMention: string | null,
): void {
  upsertDraft(
    key,
    (prev) => (prev.activeMention === activeMention ? prev : { ...prev, activeMention }),
    { notifyMentionSubs: true },
  );
}

export function clearComposerDraft(key: string | null | undefined): void {
  ensureHydrated();
  const cleanKey = normalizeKey(key);
  if (!cleanKey) return;
  const prev = drafts.get(cleanKey);
  if (!prev) return;
  const hadAttachments = prev.attachments.length > 0;
  const hadMention = Boolean(prev.activeMention);
  drafts.delete(cleanKey);
  if (hadAttachments) notifyAttachments();
  if (hadMention) notifyMentions();
  dirty = true;
  flushComposerDrafts();
}

export function moveComposerDraft(
  fromKey: string | null | undefined,
  toKey: string | null | undefined,
): void {
  ensureHydrated();
  const src = normalizeKey(fromKey);
  const dst = normalizeKey(toKey);
  if (!src || !dst || src === dst) return;
  const existing = drafts.get(src);
  if (!existing) return;
  drafts.delete(src);
  drafts.set(dst, { ...existing, updatedAt: Date.now() });
  if (existing.attachments.length > 0) notifyAttachments();
  if (existing.activeMention) notifyMentions();
  dirty = true;
  flushComposerDrafts();
}

function subscribeAttachments(listener: () => void): () => void {
  attachmentListeners.add(listener);
  return () => {
    attachmentListeners.delete(listener);
  };
}

function subscribeMentions(listener: () => void): () => void {
  mentionListeners.add(listener);
  return () => {
    mentionListeners.delete(listener);
  };
}

/**
 * Reactive subscription to ONLY attachment changes for a draft key.
 * Typing text in the Composer never triggers re-renders on subscribers.
 */
export function useComposerDraftAttachments(key: string | null | undefined): PromptAttachment[] {
  return useSyncExternalStore(
    subscribeAttachments,
    () => getComposerDraftAttachments(key),
    () => EMPTY_ATTACHMENTS,
  );
}

/**
 * Reactive subscription to ONLY @mention chip changes for a draft key.
 * Typing text in the Composer never triggers re-renders on subscribers.
 */
export function useComposerDraftMention(key: string | null | undefined): string | null {
  return useSyncExternalStore(
    subscribeMentions,
    () => getComposerDraftMention(key),
    () => null,
  );
}

/**
 * Lightweight persisted text draft hook for auxiliary composers (subthread drawer,
 * browser fullscreen dock, bot quick-chat) keyed by stable entity id.
 */
export function usePersistedDraftText(
  key: string | null | undefined,
): [string, (next: string | ((prev: string) => string)) => void] {
  const cleanKey = normalizeKey(key);
  const keyRef = useRef<string | null>(cleanKey);
  keyRef.current = cleanKey;

  const [value, setValue] = useState<string>(() => getComposerDraftText(cleanKey));
  const valueRef = useRef<string>(value);
  valueRef.current = value;

  const prevKeyRef = useRef<string | null>(cleanKey);
  useLayoutEffect(() => {
    if (prevKeyRef.current === cleanKey) return;
    prevKeyRef.current = cleanKey;
    const restored = getComposerDraftText(cleanKey);
    valueRef.current = restored;
    setValue(restored);
  }, [cleanKey]);

  useEffect(() => {
    return () => {
      flushComposerDrafts();
    };
  }, []);

  const setPersistedValue = useCallback(
    (next: string | ((prev: string) => string)) => {
      const resolved = typeof next === 'function' ? next(valueRef.current) : next;
      valueRef.current = resolved;
      setValue(resolved);
      if (keyRef.current) {
        setComposerDraftText(keyRef.current, resolved);
      }
    },
    [],
  );

  return [value, setPersistedValue];
}

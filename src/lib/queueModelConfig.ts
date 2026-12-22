import type { AcpConfigOption, QueuedMessageCard, ThreadQueueSnapshot } from '../types/ipc';

export interface ActiveSessionModelConfig {
  model?: string | null;
  effort?: string | null;
}

export function normalizeConfigValue(raw?: string | null): string | null {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  return trimmed.length > 0 ? trimmed : null;
}

export function extractConfigOptionValue(
  options: ReadonlyArray<Pick<AcpConfigOption, 'id' | 'category' | 'currentValue'>> | undefined,
  kind: 'model' | 'effort',
): string | null {
  if (!options?.length) return null;
  const matched = options.find((opt) => {
    const cat = (opt.category || '').trim().toLowerCase();
    const id = (opt.id || '').trim().toLowerCase();
    if (kind === 'model') {
      return cat === 'model' || cat === 'models' || id === 'model' || id === '__legacy_model__';
    }
    return (
      cat === 'effort' ||
      cat === 'thought_level' ||
      cat === 'thoughtlevel' ||
      cat === 'thinking_level' ||
      cat === 'thinkinglevel' ||
      cat === 'reasoning_effort' ||
      cat === 'reasoningeffort' ||
      cat === 'reasoning' ||
      id === 'effort' ||
      id === 'thought_level' ||
      id === 'thinking_level' ||
      id === 'reasoning_effort'
    );
  });
  return normalizeConfigValue(matched?.currentValue);
}

export function resolveActiveSessionModelConfig(params: {
  snapshotModel?: string | null;
  snapshotEffort?: string | null;
  boundBotModel?: string | null;
  boundBotEffort?: string | null;
  engineConfigOptions?: ReadonlyArray<Pick<AcpConfigOption, 'id' | 'category' | 'currentValue'>>;
}): ActiveSessionModelConfig {
  return {
    model:
      normalizeConfigValue(params.snapshotModel) ??
      normalizeConfigValue(params.boundBotModel) ??
      extractConfigOptionValue(params.engineConfigOptions, 'model'),
    effort:
      normalizeConfigValue(params.snapshotEffort) ??
      normalizeConfigValue(params.boundBotEffort) ??
      extractConfigOptionValue(params.engineConfigOptions, 'effort'),
  };
}

/**
 * Returns `true` only when the queued card targets a model or reasoning effort
 * that genuinely differs from the thread's current active session configuration.
 */
export function hasQueuedCardConfigChange(
  card: Pick<QueuedMessageCard, 'modelOverride' | 'effortOverride'>,
  activeConfig?: ActiveSessionModelConfig | null,
): boolean {
  const cardModel = normalizeConfigValue(card.modelOverride);
  const cardEffort = normalizeConfigValue(card.effortOverride);
  if (!cardModel && !cardEffort) return false;

  const activeModel = normalizeConfigValue(activeConfig?.model);
  const activeEffort = normalizeConfigValue(activeConfig?.effort);

  const modelDiffers = Boolean(
    cardModel && (!activeModel || cardModel.toLowerCase() !== activeModel.toLowerCase()),
  );
  const effortDiffers = Boolean(
    cardEffort && (!activeEffort || cardEffort.toLowerCase() !== activeEffort.toLowerCase()),
  );
  return modelDiffers || effortDiffers;
}

/**
 * Monotonic snapshot merge: rejects strictly stale IPC/event snapshots whose `batchRevision`
 * is older than what the UI already received for the same thread (prevents e.g. an in-flight
 * `sendQueuedMessageNow` return value from rolling a `dispatched` card back to `waiting`).
 * Equal-revision snapshots are accepted so runtime-only flags (`isBusy`, `activeModel`,
 * `blockedByInteraction`) still refresh cleanly.
 */
export function mergeQueueSnapshot(
  prev: ThreadQueueSnapshot | undefined,
  incoming: ThreadQueueSnapshot,
): ThreadQueueSnapshot {
  if (
    prev &&
    prev.threadId === incoming.threadId &&
    incoming.batchRevision < prev.batchRevision
  ) {
    return prev;
  }
  return incoming;
}

/**
 * Filter queue cards for display in the conversation feed:
 * - Never render `withdrawn` cards.
 * - Never render background `agent_wake` cards (subtask progress reports, todo decision receipts,
 *   or sidebar comment wakes stay invisible in main chat while still feeding the owning Bot).
 * - Hide any non-returned/non-held card whose formal user bubble (`u-${card.id}`) has already
 *   been persisted into the conversation stream (prevents duplicate queued bubble even during
 *   sub-frame gaps between `acp:turn_started` and `acp:queue_updated`).
 * - Always keep `returned` / `send_failed` cards visible so the user can retry or edit them.
 */
export function filterVisibleQueuedCards(
  cards: ReadonlyArray<QueuedMessageCard> | undefined,
  renderedUserItemIds: ReadonlySet<string>,
): QueuedMessageCard[] {
  if (!cards?.length) return [];
  return cards.filter((c) => {
    if (c.state === 'withdrawn') return false;
    if (c.source === 'agent_wake') return false;
    if (
      c.state !== 'returned' &&
      !c.holdReason &&
      renderedUserItemIds.has(`u-${c.id}`)
    ) {
      return false;
    }
    return true;
  });
}

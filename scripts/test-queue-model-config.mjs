import test from 'node:test';
import assert from 'node:assert/strict';
import {
  extractConfigOptionValue,
  filterVisibleQueuedCards,
  hasQueuedCardConfigChange,
  mergeQueueSnapshot,
  resolveActiveSessionModelConfig,
} from '../src/lib/queueModelConfig.ts';

test('bot standalone chat without model switch does not show new model config badge', () => {
  const active = resolveActiveSessionModelConfig({
    snapshotModel: 'gemini-3-pro',
    snapshotEffort: 'high',
    boundBotModel: 'gemini-3-pro',
    boundBotEffort: 'high',
    engineConfigOptions: [
      { id: 'model', category: 'model', currentValue: 'claude-sonnet-4-5' },
      { id: 'thought_level', category: 'effort', currentValue: 'medium' },
    ],
  });

  assert.deepEqual(active, { model: 'gemini-3-pro', effort: 'high' });
  assert.equal(
    hasQueuedCardConfigChange(
      { modelOverride: 'gemini-3-pro', effortOverride: 'high' },
      active,
    ),
    false,
  );
  // Case-insensitive and whitespace-trimmed equality
  assert.equal(
    hasQueuedCardConfigChange(
      { modelOverride: '  GEMINI-3-PRO ', effortOverride: ' High ' },
      active,
    ),
    false,
  );
});

test('bot chat before live snapshot falls back to bound bot default config', () => {
  const active = resolveActiveSessionModelConfig({
    snapshotModel: null,
    snapshotEffort: null,
    boundBotModel: 'gpt-5.4',
    boundBotEffort: 'xhigh',
    engineConfigOptions: [
      { id: 'model', category: 'model', currentValue: 'gpt-5.3' },
      { id: 'reasoning_effort', category: 'effort', currentValue: 'medium' },
    ],
  });

  assert.deepEqual(active, { model: 'gpt-5.4', effort: 'xhigh' });
  assert.equal(
    hasQueuedCardConfigChange({ modelOverride: 'gpt-5.4', effortOverride: 'xhigh' }, active),
    false,
  );
});

test('shows badge when queued card targets a genuinely different model or effort', () => {
  const active = resolveActiveSessionModelConfig({
    snapshotModel: 'gemini-3-pro',
    snapshotEffort: 'high',
    boundBotModel: 'claude-opus-4-6',
    boundBotEffort: 'high',
  });

  // Live snapshot takes precedence over updated bot config -> card targeting claude-opus-4-6 WILL switch model
  assert.deepEqual(active, { model: 'gemini-3-pro', effort: 'high' });
  assert.equal(
    hasQueuedCardConfigChange({ modelOverride: 'claude-opus-4-6', effortOverride: 'high' }, active),
    true,
  );
  // Same model, genuinely different effort -> shows badge
  assert.equal(
    hasQueuedCardConfigChange({ modelOverride: 'gemini-3-pro', effortOverride: 'low' }, active),
    true,
  );
});

test('regular thread with null/blank overrides never shows badge', () => {
  const active = resolveActiveSessionModelConfig({
    engineConfigOptions: [
      { id: '__legacy_model__', category: 'model', currentValue: 'claude-sonnet-4-5' },
      { id: 'thinking_level', category: 'thinking_level', currentValue: 'medium' },
    ],
  });

  assert.deepEqual(active, { model: 'claude-sonnet-4-5', effort: 'medium' });
  assert.equal(hasQueuedCardConfigChange({ modelOverride: null, effortOverride: null }, active), false);
  assert.equal(hasQueuedCardConfigChange({ modelOverride: '   ', effortOverride: '' }, active), false);
  assert.equal(
    hasQueuedCardConfigChange({ modelOverride: 'claude-opus-4-6', effortOverride: null }, active),
    true,
  );
});

test('extractConfigOptionValue handles empty arrays and category aliases', () => {
  assert.equal(extractConfigOptionValue([], 'model'), null);
  assert.equal(
    extractConfigOptionValue(
      [{ id: 'reasoning_effort', category: '', currentValue: 'max' }],
      'effort',
    ),
    'max',
  );
});

test('mergeQueueSnapshot prevents stale interrupt-and-send IPC response from reverting dispatched card to waiting', () => {
  const rev7Dispatched = {
    threadId: 'bot-chat-chief',
    cards: [{ id: 'c2', state: 'dispatched' }],
    blockedByInteraction: false,
    batchRevision: 7,
    steeringCapability: 'concurrent_prompt',
    isBusy: true,
  };
  const rev6StaleWaiting = {
    threadId: 'bot-chat-chief',
    cards: [{ id: 'c2', state: 'waiting' }],
    blockedByInteraction: false,
    batchRevision: 6,
    steeringCapability: 'concurrent_prompt',
    isBusy: true,
  };
  // Stale rev 6 IPC return value must be rejected when rev 7 event already arrived
  assert.equal(mergeQueueSnapshot(rev7Dispatched, rev6StaleWaiting), rev7Dispatched);

  // Equal revision with refreshed runtime flag (`isBusy: false`) is accepted
  const rev7Idle = { ...rev7Dispatched, isBusy: false };
  assert.equal(mergeQueueSnapshot(rev7Dispatched, rev7Idle), rev7Idle);

  // Newer revision (`batchRevision: 8`, empty queue) supersedes cleanly
  const rev8Empty = { ...rev7Dispatched, cards: [], batchRevision: 8, isBusy: false };
  assert.equal(mergeQueueSnapshot(rev7Idle, rev8Empty), rev8Empty);
});

test('filterVisibleQueuedCards hides already-rendered dispatched/waiting cards while keeping returned retry cards', () => {
  const rendered = new Set(['u-c1', 'u-c2', 'u-c3']);
  const cards = [
    { id: 'c1', state: 'dispatched', holdReason: null },
    { id: 'c2', state: 'waiting', holdReason: null },
    { id: 'c3', state: 'returned', holdReason: 'send_failed' },
    { id: 'c4', state: 'waiting', holdReason: null },
    { id: 'c5', state: 'withdrawn', holdReason: null },
  ];
  const visible = filterVisibleQueuedCards(cards, rendered);
  assert.deepEqual(
    visible.map((c) => c.id),
    ['c3', 'c4'],
  );
});

test('filterVisibleQueuedCards completely hides all agent_wake cards regardless of state (AC-2)', () => {
  const rendered = new Set();
  const cards = [
    { id: 'w1', source: 'agent_wake', state: 'waiting', holdReason: null },
    { id: 'w2', source: 'agent_wake', state: 'dispatched', holdReason: null },
    { id: 'w3', source: 'agent_wake', state: 'returned', holdReason: 'send_failed' },
    { id: 'u1', source: 'user', state: 'waiting', holdReason: null },
  ];
  const visible = filterVisibleQueuedCards(cards, rendered);
  assert.deepEqual(
    visible.map((c) => c.id),
    ['u1'],
  );
});

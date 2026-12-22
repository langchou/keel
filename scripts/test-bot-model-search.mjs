import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { performance } from 'node:perf_hooks';
import {
  createBotModelSearchIndex,
  dedupeBotModelChoices,
  doesDefaultModelOptionMatchQuery,
  filterBotModelChoices,
  filterIndexedBotModelChoices,
} from '../src/data/botTemplates.ts';

const SAMPLE_MODELS = [
  {
    value: 'acme-gateway/provider-a/deepseek-v4-pro-ga-260813',
    name: 'acme-gateway/DeepSeek V4 Pro · 云端网关',
    description: 'DeepSeek flagship reasoning model via Provider-A gateway',
  },
  {
    value: 'acme-gateway/provider-a/glm-5-3-flash-260828',
    name: 'acme-gateway/GLM-5.3-Flash · 云端网关',
    description: null,
  },
  {
    value: 'acme-gateway/provider-a/deepseek-flash',
    name: 'acme-gateway/DeepSeek V4.1 Flash · 云端网关',
    description: null,
  },
  {
    value: 'acme-gateway/provider-b/claude-3-5-haiku-20241022',
    name: 'acme-gateway/Claude 3.5 Haiku · provider-b',
    description: 'Fast Anthropic model',
  },
  {
    value: 'acme-gateway/provider-b/claude-3-5-sonnet-20241022',
    name: 'acme-gateway/Claude-Sonnet-3.5 · provider-b',
    description: null,
  },
  {
    value: 'openai/gpt-5.2-codex',
    name: 'GPT-5.2 Codex',
    description: 'Coding specialist',
  },
];

test('filterBotModelChoices filters case-insensitively by display name, model ID, provider, and description', () => {
  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'deepseek').map((m) => m.value),
    [
      'acme-gateway/provider-a/deepseek-v4-pro-ga-260813',
      'acme-gateway/provider-a/deepseek-flash',
    ],
  );

  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'CLAUDE').map((m) => m.value),
    [
      'acme-gateway/provider-b/claude-3-5-haiku-20241022',
      'acme-gateway/provider-b/claude-3-5-sonnet-20241022',
    ],
  );

  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'provider-a').map((m) => m.value),
    [
      'acme-gateway/provider-a/deepseek-v4-pro-ga-260813',
      'acme-gateway/provider-a/glm-5-3-flash-260828',
      'acme-gateway/provider-a/deepseek-flash',
    ],
  );

  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'anthropic').map((m) => m.value),
    ['acme-gateway/provider-b/claude-3-5-haiku-20241022'],
  );
});

test('filterBotModelChoices supports multi-token AND, separator-insensitive and fullwidth punctuation queries', () => {
  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'provider-a flash').map((m) => m.value),
    [
      'acme-gateway/provider-a/glm-5-3-flash-260828',
      'acme-gateway/provider-a/deepseek-flash',
    ],
  );

  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, '云端网关 deepseek').map((m) => m.value),
    [
      'acme-gateway/provider-a/deepseek-v4-pro-ga-260813',
      'acme-gateway/provider-a/deepseek-flash',
    ],
  );

  // Separator-insensitive & fullwidth punctuation matching
  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'deepseekv4').map((m) => m.value),
    [
      'acme-gateway/provider-a/deepseek-v4-pro-ga-260813',
      'acme-gateway/provider-a/deepseek-flash',
    ],
  );
  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'claude35').map((m) => m.value),
    [
      'acme-gateway/provider-b/claude-3-5-haiku-20241022',
      'acme-gateway/provider-b/claude-3-5-sonnet-20241022',
    ],
  );
  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'claude－3．5').map((m) => m.value),
    [
      'acme-gateway/provider-b/claude-3-5-haiku-20241022',
      'acme-gateway/provider-b/claude-3-5-sonnet-20241022',
    ],
  );
  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'acme-gateway／provider-b').map((m) => m.value),
    [
      'acme-gateway/provider-b/claude-3-5-haiku-20241022',
      'acme-gateway/provider-b/claude-3-5-sonnet-20241022',
    ],
  );
  assert.deepEqual(
    filterBotModelChoices(SAMPLE_MODELS, 'gpt52').map((m) => m.value),
    ['openai/gpt-5.2-codex'],
  );

  // No cross-field false positive gluing name tail + value head
  const gluedGuard = [{ name: 'provider-cl', value: 'aude-mini' }];
  assert.deepEqual(filterBotModelChoices(gluedGuard, 'claude'), []);

  // Pure separator query does not match everything
  assert.deepEqual(filterBotModelChoices(SAMPLE_MODELS, '---'), []);
  assert.deepEqual(filterBotModelChoices(SAMPLE_MODELS, 'nonexistent-xyz'), []);
});

test('dedupeBotModelChoices, dirty empty-query filtering, and pre-indexed high-frequency performance', () => {
  // Deduplicates by model value while preserving first occurrence
  const deduped = dedupeBotModelChoices([
    null,
    { value: '', name: 'empty' },
    { value: 'm1', name: 'Model One' },
    { value: 'm1', name: 'Model One Duplicate' },
    { value: 'm2', name: 'Model Two' },
  ]);
  assert.deepEqual(
    deduped.map((m) => m.name),
    ['Model One', 'Model Two'],
  );

  // Empty query consistently strips null/non-object dirty entries just like non-empty queries
  const dirtyList = [null, undefined, 'bad', { name: 123, value: 'ok/deepseek-v4' }];
  assert.equal(filterBotModelChoices(dirtyList, '').length, 1);
  assert.equal(filterBotModelChoices(dirtyList, '   ').length, 1);
  assert.deepEqual(
    filterBotModelChoices(dirtyList, 'deepseek').map((m) => m.value),
    ['ok/deepseek-v4'],
  );
  assert.deepEqual(filterBotModelChoices(null, 'deepseek'), []);
  assert.deepEqual(filterBotModelChoices(undefined, 'deepseek'), []);

  // Pre-indexed + WeakMap cached performance: lazy compact fields populate once and stay fast
  const largeList = Array.from({ length: 1000 }, (_, i) => ({
    value: `acme-gateway/provider-${i % 10}/model-series-${i}-flash`,
    name: `Model Series ${i} · Provider ${i % 10}`,
    description: i % 3 === 0 ? 'fast reasoning' : null,
  }));
  const index = createBotModelSearchIndex(largeList);
  // Warm up lazy compact fields & verify caching contract deterministically
  assert.equal(index[0].nameCompact, null);
  const warmCount = filterIndexedBotModelChoices(index, 'series99').length;
  assert.ok(warmCount > 0);
  assert.equal(typeof index[0].nameCompact, 'string');
  assert.equal(typeof index[0].valueCompact, 'string');

  const t0 = performance.now();
  let total = 0;
  for (let i = 0; i < 100; i += 1) {
    total += filterIndexedBotModelChoices(
      index,
      i % 2 === 0 ? 'provider-3 flash' : 'series99',
    ).length;
  }
  const indexedElapsedMs = performance.now() - t0;
  assert.ok(total > 0);
  assert.ok(
    indexedElapsedMs < 120,
    `Expected 100x1000 indexed model filtering under 120ms, got ${indexedElapsedMs.toFixed(2)}ms`,
  );

  // WeakMap-backed direct filterBotModelChoices matches same results and reuses cached index
  filterBotModelChoices(largeList, 'series99');
  const t1 = performance.now();
  let directTotal = 0;
  for (let i = 0; i < 100; i += 1) {
    directTotal += filterBotModelChoices(
      largeList,
      i % 2 === 0 ? 'provider-3 flash' : 'series99',
    ).length;
  }
  const directElapsedMs = performance.now() - t1;
  assert.equal(directTotal, total);
  assert.ok(
    directElapsedMs < 120,
    `Expected 100x1000 cached direct filtering under 120ms, got ${directElapsedMs.toFixed(2)}ms`,
  );
});

test('doesDefaultModelOptionMatchQuery shows default row on empty/default queries and hides on specific model queries', () => {
  assert.equal(doesDefaultModelOptionMatchQuery(''), true);
  assert.equal(doesDefaultModelOptionMatchQuery('   '), true);
  assert.equal(doesDefaultModelOptionMatchQuery(null), true);
  assert.equal(doesDefaultModelOptionMatchQuery('默认'), true);
  assert.equal(doesDefaultModelOptionMatchQuery('default'), true);
  assert.equal(doesDefaultModelOptionMatchQuery('主机 默认'), true);
  assert.equal(doesDefaultModelOptionMatchQuery('deepseek'), false);
  assert.equal(doesDefaultModelOptionMatchQuery('provider-a'), false);
});

test('BotDetailPane, BotCreateModal, BotModelList, DialogShell, and bots-orca.css invariants', () => {
  const modelListSrc = fs.readFileSync('src/components/BotModelList.tsx', 'utf8');
  assert.ok(modelListSrc.includes('memo(function BotModelList'), 'BotModelList must be React.memo isolated');
  assert.ok(modelListSrc.includes('memo(function BotModelRow'), 'BotModelRow must be React.memo isolated');
  assert.ok(
    modelListSrc.includes('role="listbox"') &&
      modelListSrc.includes('role="option"') &&
      modelListSrc.includes('role="status"'),
    'BotModelList must separate listbox/option rows from role="status" empty state',
  );
  assert.ok(
    modelListSrc.includes('未找到匹配「{emptyQuery.trim()}」的模型'),
    'BotModelList must render empty match message with clear button',
  );

  const detailSrc = fs.readFileSync('src/components/BotDetailPane.tsx', 'utf8');
  assert.ok(detailSrc.includes('placeholder="搜索模型…"'), 'BotDetailPane must render 搜索模型… input');
  assert.ok(detailSrc.includes('createBotModelSearchIndex'), 'BotDetailPane must pre-index model choices');
  assert.ok(detailSrc.includes('<BotModelList'), 'BotDetailPane must delegate list rendering to memoized BotModelList');
  assert.ok(detailSrc.includes('aria-label="清空模型搜索"'), 'BotDetailPane must provide clear button for model search');
  assert.ok(
    detailSrc.includes("setModelFilter('')") &&
      detailSrc.includes('searchIme.isComposingNow()') &&
      detailSrc.includes('engineTriggerRef.current?.focus'),
    'BotDetailPane must reset modelFilter, guard active IME Escape without 280ms postLatch swallow, and restore trigger focus',
  );
  assert.equal(
    detailSrc.includes("e.key === 'Process'"),
    false,
    'BotDetailPane Escape guard must not retain dead Process key check',
  );

  const createSrc = fs.readFileSync('src/components/BotCreateModal.tsx', 'utf8');
  assert.ok(createSrc.includes('placeholder="搜索模型…"'), 'BotCreateModal must render 搜索模型… input');
  assert.ok(createSrc.includes('createBotModelSearchIndex'), 'BotCreateModal must pre-index model choices');
  assert.ok(createSrc.includes('<BotModelList'), 'BotCreateModal must delegate list rendering to memoized BotModelList');
  assert.ok(createSrc.includes('aria-label="清空模型搜索"'), 'BotCreateModal must provide clear button for model search');
  assert.ok(
    createSrc.includes('isImeEscape={handleIsModalImeEscape}') &&
      createSrc.includes('onBeforeEscape={handleBeforeModalEscape}'),
    'BotCreateModal must wire separate isImeEscape and onBeforeEscape hooks to DialogShell',
  );
  assert.ok(
    createSrc.includes('searchIme.isComposingOrRecent()') &&
      createSrc.includes('activeEl === modelSearchInputRef.current') &&
      createSrc.includes('onBlurCapture'),
    'BotCreateModal must guard handleSubmit against search box Enter/IME submits and reset IME on blur',
  );

  const overlaysSrc = fs.readFileSync('src/components/motion/Overlays.tsx', 'utf8');
  assert.ok(
    overlaysSrc.includes('isImeEscape?: (e: KeyboardEvent) => boolean') &&
      overlaysSrc.includes('onBeforeEscape?: (e: KeyboardEvent) => boolean'),
    'DialogShell must separate active IME Escape pass-through from non-IME onBeforeEscape interception',
  );
  assert.equal(
    overlaysSrc.includes("e.key === 'Process'"),
    false,
    'DialogShell Escape guard must not retain dead Process key check',
  );

  const cssSrc = fs.readFileSync('src/styles/bots-orca.css', 'utf8');
  const cssWithoutComments = cssSrc.replace(/\/\*[\s\S]*?\*\//g, '');
  assert.equal(
    cssWithoutComments.includes('!important'),
    false,
    'bots-orca.css must not introduce !important rules',
  );
  for (const selector of [
    '.bots-popover-search',
    '.bots-search-clear',
    '.bots-popover-empty',
    '.bots-modal-model-list',
  ]) {
    assert.ok(cssSrc.includes(selector), `bots-orca.css must define ${selector}`);
  }
  assert.equal(
    cssSrc.includes('.bots-model-select'),
    false,
    'bots-orca.css should not leave unused legacy .bots-model-select styles behind',
  );
});

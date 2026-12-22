import test from 'node:test';
import assert from 'node:assert/strict';
import {
  formatCacheTooltip,
  formatMetricsBreakdownTooltip,
  resolveTotalInputTokens,
} from '../src/lib/telemetry.ts';

test('resolveTotalInputTokens disambiguates AGY exclusive vs OpenAI/Codex inclusive tokens', () => {
  // Real AGY multi-step turn: cachedRead <= input, total == input + output + cachedRead
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: 283718,
      outputTokens: 1564,
      cachedReadTokens: 277304,
      cachedWriteTokens: 0,
      thoughtTokens: 1009,
      totalTokens: 562586,
    }),
    561022,
  );

  // Real AGY steady-state cached turn: cachedRead >> input
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: 2349,
      outputTokens: 835,
      cachedReadTokens: 282420,
      cachedWriteTokens: 0,
      thoughtTokens: 474,
      totalTokens: 285604,
    }),
    284769,
  );

  // Real AGY cold miss
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: 20742,
      outputTokens: 23,
      cachedReadTokens: 0,
      cachedWriteTokens: 0,
      totalTokens: 20765,
    }),
    20742,
  );

  // 100% cache hit (uncached input == 0, cachedRead > 0)
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: 0,
      outputTokens: 100,
      cachedReadTokens: 50000,
      totalTokens: 50100,
    }),
    50000,
  );

  // OpenAI / Codex inclusive payload: total == input + output
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: 10000,
      outputTokens: 250,
      cachedReadTokens: 8200,
      cachedWriteTokens: 500,
      thoughtTokens: 60,
      totalTokens: 10250,
    }),
    10000,
  );

  // Anthropic native payload without totalTokens where cachedRead + cachedWrite > input
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: 3000,
      outputTokens: 200,
      cachedReadTokens: 2000,
      cachedWriteTokens: 5000,
      totalTokens: null,
    }),
    10000,
  );

  // Guard against unrelated cumulative session totalTokens on an inclusive turn
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: 10000,
      outputTokens: 200,
      cachedReadTokens: 8000,
      totalTokens: 1000000,
    }),
    10000,
  );

  // Non-finite inputs (NaN / Infinity) are safely sanitized and never yield NaN or Infinity
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: 1000,
      outputTokens: Number.NaN,
      cachedReadTokens: Number.POSITIVE_INFINITY,
      cachedWriteTokens: Number.NaN,
      totalTokens: Number.POSITIVE_INFINITY,
    }),
    1000,
  );
  assert.equal(
    resolveTotalInputTokens({
      inputTokens: Number.NaN,
      cachedReadTokens: 5000,
    }),
    null,
  );
});

test('formatCacheTooltip and formatMetricsBreakdownTooltip both display resolved total input consistently', () => {
  const agyTurn = {
    inputTokens: 2349,
    outputTokens: 835,
    cachedReadTokens: 282420,
    cachedWriteTokens: 0,
    totalTokens: 285604,
    cacheHitRate: 99.2,
  };
  const cacheTip = formatCacheTooltip(agyTurn);
  assert.match(cacheTip, /99\.2%/);
  assert.match(cacheTip, /282,420/);
  assert.match(cacheTip, /284,769/);
  assert.doesNotMatch(cacheTip, /\/ Input 2,349/);

  const breakdownTip = formatMetricsBreakdownTooltip(agyTurn);
  assert.match(breakdownTip, /Input 284,769/);
  assert.match(breakdownTip, /Cache Read 282,420 \(99%\)/);
  assert.doesNotMatch(breakdownTip, /Input 2,349/);
});

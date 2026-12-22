import type { TurnMetrics } from '../types/ipc';

export function formatTtft(ms: number): string {
  const safe = Math.max(0, ms);
  if (safe < 1000) return `${Math.round(safe)}ms`;
  return `${(safe / 1000).toFixed(1)}s`;
}

export function formatDurationMs(ms: number): string {
  const safe = Math.max(0, ms);
  if (safe < 1000) return `${Math.round(safe)}ms`;
  if (safe < 60_000) return `${(safe / 1000).toFixed(1)}s`;
  const mins = Math.floor(safe / 60_000);
  const secs = Math.round((safe % 60_000) / 1000);
  return `${mins}m ${String(secs).padStart(2, '0')}s`;
}

export function formatTps(tps: number): string {
  if (!Number.isFinite(tps) || tps <= 0) return '';
  const num = tps >= 100 ? String(Math.round(tps)) : tps.toFixed(1);
  return `${num} tok/s`;
}

export function formatCompactTokens(n: number): string {
  const safe = Math.max(0, n);
  if (safe >= 1_000_000) {
    if (Math.abs(safe - 1_048_576) <= 1024) return '1M';
    if (Math.abs(safe - 2_097_152) <= 2048) return '2M';
    const m = safe / 1_000_000;
    return Math.abs(m - Math.round(m)) < 0.05 ? `${Math.round(m)}M` : `${m.toFixed(1)}M`;
  }
  if (safe >= 10_000) {
    return `${Math.round(safe / 1000)}K`;
  }
  if (safe >= 1_000) {
    const k = safe / 1000;
    return Math.abs(k - Math.round(k)) < 0.05 ? `${Math.round(k)}K` : `${k.toFixed(1)}K`;
  }
  return String(Math.round(safe));
}

export function hasVisibleTurnMetrics(m?: TurnMetrics | null): m is TurnMetrics {
  if (!m) return false;
  return (
    m.ttftMs != null ||
    (m.tps != null && m.tps > 0) ||
    m.cacheHitRate != null ||
    (m.durationMs != null && m.durationMs > 0) ||
    (m.outputTokens != null && m.outputTokens > 0)
  );
}

function nonNegInt(v?: number | null): number {
  return v != null && Number.isFinite(v) ? Math.max(0, Math.round(v)) : 0;
}

/**
 * Resolve total input token pool (uncached + cached read + cached write) from `TurnMetrics`.
 * Mirrors Rust `resolve_total_input_tokens` so AGY/Anthropic exclusive `inputTokens`
 * (where `totalTokens ≈ input + output + cachedRead + cachedWrite`) and OpenAI/Codex inclusive
 * `inputTokens` (where `totalTokens ≈ input + output`) produce identical denominators everywhere.
 */
export function resolveTotalInputTokens(
  m?: Pick<
    TurnMetrics,
    | 'inputTokens'
    | 'outputTokens'
    | 'cachedReadTokens'
    | 'cachedWriteTokens'
    | 'thoughtTokens'
    | 'totalTokens'
  > | null,
): number | null {
  if (!m || m.inputTokens == null || !Number.isFinite(m.inputTokens)) return null;
  const input = Math.max(0, Math.round(m.inputTokens));
  const cachedRead = nonNegInt(m.cachedReadTokens);
  const cachedWrite = nonNegInt(m.cachedWriteTokens);
  const cachedTotal = cachedRead + cachedWrite;

  if (cachedTotal === 0) return input;
  if (cachedTotal > input) return input + cachedTotal;

  if (m.totalTokens != null && Number.isFinite(m.totalTokens) && m.totalTokens >= 0) {
    const total = Math.round(m.totalTokens);
    const output = nonNegInt(m.outputTokens);
    const thought = nonNegInt(m.thoughtTokens);

    const incA = input + output;
    const incB = incA + thought;
    const incErr = Math.min(Math.abs(total - incA), Math.abs(total - incB));

    const excA = incA + cachedTotal;
    const excB = excA + thought;
    const excErr = Math.min(Math.abs(total - excA), Math.abs(total - excB));

    if (excErr < incErr && excErr <= Math.floor(cachedTotal / 4) && excErr * 20 <= Math.max(1, total)) {
      return input + cachedTotal;
    }
  }

  return input;
}

export function formatCacheTooltip(m: TurnMetrics): string {
  const parts: string[] = [];
  if (m.cacheHitRate != null && Number.isFinite(m.cacheHitRate)) {
    parts.push(`缓存命中率 ${m.cacheHitRate.toFixed(1)}%`);
  }
  const totalInput = resolveTotalInputTokens(m);
  if (m.cachedReadTokens != null && totalInput != null && totalInput > 0) {
    parts.push(
      `Cache Read ${m.cachedReadTokens.toLocaleString()} / Input ${totalInput.toLocaleString()} tokens`,
    );
  } else if (m.cachedReadTokens != null) {
    parts.push(`Cache Read ${m.cachedReadTokens.toLocaleString()} tokens`);
  }
  if (m.cachedWriteTokens != null && m.cachedWriteTokens > 0) {
    parts.push(`Cache Write ${m.cachedWriteTokens.toLocaleString()} tokens`);
  }
  return parts.join(' · ');
}

export function formatMetricsBreakdownTooltip(m: TurnMetrics): string {
  const lines: string[] = [];
  if (m.model) {
    lines.push(m.effort ? `Model: ${m.model} (${m.effort})` : `Model: ${m.model}`);
  }
  const tokParts: string[] = [];
  const totalInput = resolveTotalInputTokens(m);
  if (totalInput != null) tokParts.push(`Input ${totalInput.toLocaleString()}`);
  if (m.outputTokens != null) tokParts.push(`Output ${m.outputTokens.toLocaleString()}`);
  if (m.thoughtTokens != null && m.thoughtTokens > 0) {
    tokParts.push(`Thought ${m.thoughtTokens.toLocaleString()}`);
  }
  if (m.cachedReadTokens != null) {
    const pct = m.cacheHitRate != null ? ` (${Math.round(m.cacheHitRate)}%)` : '';
    tokParts.push(`Cache Read ${m.cachedReadTokens.toLocaleString()}${pct}`);
  }
  if (m.cachedWriteTokens != null && m.cachedWriteTokens > 0) {
    tokParts.push(`Cache Write ${m.cachedWriteTokens.toLocaleString()}`);
  }
  if (tokParts.length > 0) {
    lines.push(tokParts.join(' · '));
  }
  if (m.contextUsed != null && m.contextSize != null && m.contextSize > 0) {
    const pct = Math.min(100, (m.contextUsed / m.contextSize) * 100);
    lines.push(
      `Context: ${formatCompactTokens(m.contextUsed)} / ${formatCompactTokens(m.contextSize)} (${pct.toFixed(1)}%)`,
    );
  }
  return lines.join('\n');
}

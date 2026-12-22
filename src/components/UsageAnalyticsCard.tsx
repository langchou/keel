import { useMemo, useState } from 'react';
import {
  Activity,
  ChartBar,
  Coins,
  Gauge,
  Shrink,
  Zap,
} from 'kubai-icons-react/line';
import type { ThreadContextUsage } from '../lib/streamStore';
import {
  formatCompactTokens,
  formatTps,
  formatTtft,
  resolveTotalInputTokens,
} from '../lib/telemetry';
import type {
  EngineId,
  ProjectRun,
  StreamItem,
  TurnMetrics,
} from '../types/ipc';
import { AnchoredPopover, type PopoverOrigin } from './motion/Overlays';
import { ENGINE_META, EngineLogo, ModelLogo } from './VendorLogo';
import '../styles/composer-chat-orca.css';

/* ============================================================================
   Pricing Heuristic & Pure Aggregation Engine
   ============================================================================ */

export interface ModelPricingRate {
  /** USD per 1M uncached input tokens */
  input: number;
  /** USD per 1M output/thought tokens */
  output: number;
  /** USD per 1M cache-read tokens */
  cacheRead: number;
  /** USD per 1M cache-write tokens */
  cacheWrite: number;
}

const DEFAULT_PRICING_RATE: ModelPricingRate = {
  input: 2.0,
  output: 8.0,
  cacheRead: 0.25,
  cacheWrite: 2.5,
};

export function resolveModelPricingRate(
  model?: string | null,
  engine?: EngineId,
): ModelPricingRate {
  const m = (model ?? '').toLowerCase();

  if (m.includes('opus')) {
    return { input: 15.0, output: 75.0, cacheRead: 1.5, cacheWrite: 18.75 };
  }
  if (m.includes('sonnet')) {
    return { input: 3.0, output: 15.0, cacheRead: 0.3, cacheWrite: 3.75 };
  }
  if (m.includes('haiku')) {
    return { input: 0.8, output: 4.0, cacheRead: 0.08, cacheWrite: 1.0 };
  }
  if (m.includes('gpt-5') || m.includes('codex')) {
    return { input: 1.25, output: 10.0, cacheRead: 0.125, cacheWrite: 1.25 };
  }
  if (/\b(o3|o1)\b/.test(m) && !m.includes('mini')) {
    return { input: 10.0, output: 40.0, cacheRead: 2.5, cacheWrite: 10.0 };
  }
  if (m.includes('mini') || m.includes('nano')) {
    return { input: 0.4, output: 1.6, cacheRead: 0.1, cacheWrite: 0.4 };
  }
  if (m.includes('gpt-4')) {
    return { input: 2.0, output: 8.0, cacheRead: 0.5, cacheWrite: 2.0 };
  }
  if (m.includes('gemini') && m.includes('flash')) {
    return { input: 0.15, output: 0.6, cacheRead: 0.0375, cacheWrite: 0.15 };
  }
  if (m.includes('gemini')) {
    return { input: 1.25, output: 10.0, cacheRead: 0.31, cacheWrite: 1.25 };
  }
  if (m.includes('deepseek')) {
    return { input: 0.27, output: 1.1, cacheRead: 0.07, cacheWrite: 0.27 };
  }
  if (m.includes('qwen')) {
    return { input: 0.4, output: 1.2, cacheRead: 0.1, cacheWrite: 0.4 };
  }
  if (m.includes('kimi') || m.includes('moonshot')) {
    return { input: 0.6, output: 2.5, cacheRead: 0.15, cacheWrite: 0.6 };
  }
  if (m.includes('mistral') || m.includes('devstral') || m.includes('codestral')) {
    return { input: 0.3, output: 0.9, cacheRead: 0.08, cacheWrite: 0.3 };
  }

  switch (engine) {
    case 'CLAUDE':
      return { input: 3.0, output: 15.0, cacheRead: 0.3, cacheWrite: 3.75 };
    case 'CDX':
      return { input: 1.25, output: 10.0, cacheRead: 0.125, cacheWrite: 1.25 };
    case 'GEMINI':
    case 'AGY':
      return { input: 1.25, output: 10.0, cacheRead: 0.31, cacheWrite: 1.25 };
    case 'DSH':
      return { input: 0.27, output: 1.1, cacheRead: 0.07, cacheWrite: 0.27 };
    case 'QWEN':
      return { input: 0.4, output: 1.2, cacheRead: 0.1, cacheWrite: 0.4 };
    case 'KIMI':
      return { input: 0.6, output: 2.5, cacheRead: 0.15, cacheWrite: 0.6 };
    default:
      return DEFAULT_PRICING_RATE;
  }
}

function nonNegFinite(v?: number | null): number {
  return v != null && Number.isFinite(v) ? Math.max(0, v) : 0;
}

export function estimateTurnCostUsd(
  metrics: TurnMetrics | null | undefined,
  engine?: EngineId,
): { costUsd: number; cacheSavingsUsd: number } {
  if (!metrics) return { costUsd: 0, cacheSavingsUsd: 0 };
  const rate = resolveModelPricingRate(metrics.model, engine);
  const inputTokens = nonNegFinite(metrics.inputTokens);
  const outputTokens = nonNegFinite(metrics.outputTokens);
  const thoughtTokens = nonNegFinite(metrics.thoughtTokens);
  const cachedReadTokens = nonNegFinite(metrics.cachedReadTokens);
  const cachedWriteTokens = nonNegFinite(metrics.cachedWriteTokens);

  const totalInputPool =
    resolveTotalInputTokens(metrics) ??
    Math.max(inputTokens, cachedReadTokens + cachedWriteTokens);
  const uncachedInput = Math.max(0, totalInputPool - cachedReadTokens - cachedWriteTokens);

  const costUsd =
    (uncachedInput / 1_000_000) * rate.input +
    (cachedReadTokens / 1_000_000) * rate.cacheRead +
    (cachedWriteTokens / 1_000_000) * rate.cacheWrite +
    ((outputTokens + thoughtTokens) / 1_000_000) * rate.output;

  const cacheSavingsUsd =
    (cachedReadTokens / 1_000_000) * Math.max(0, rate.input - rate.cacheRead);

  return { costUsd, cacheSavingsUsd };
}

export function formatUsd(amount: number): string {
  if (!Number.isFinite(amount) || amount <= 0) return '$0.00';
  if (amount < 0.005) return '<$0.01';
  if (amount < 10) return `$${amount.toFixed(3).replace(/0$/, '')}`;
  return `$${amount.toFixed(2)}`;
}

export interface UsageBucket {
  key: string;
  label: string;
  engine: EngineId;
  model?: string;
  turns: number;
  inputTokens: number;
  outputTokens: number;
  thoughtTokens: number;
  cachedReadTokens: number;
  cachedWriteTokens: number;
  totalTokens: number;
  cacheSavingsPct: number | null;
  avgTtftMs: number | null;
  avgTps: number | null;
  estimatedCostUsd: number;
  cacheSavingsUsd: number;
}

export interface UsageAnalyticsSummary {
  totalThreadsWithMetrics: number;
  totalTurns: number;
  inputTokens: number;
  outputTokens: number;
  thoughtTokens: number;
  cachedReadTokens: number;
  cachedWriteTokens: number;
  totalTokens: number;
  cacheSavingsPct: number | null;
  avgTtftMs: number | null;
  avgTps: number | null;
  estimatedCostUsd: number;
  cacheSavingsUsd: number;
  byEngine: UsageBucket[];
  byModel: UsageBucket[];
}

interface MutableAcc {
  key: string;
  label: string;
  engine: EngineId;
  model?: string;
  turns: number;
  inputTokens: number;
  inputPoolTokens: number;
  outputTokens: number;
  thoughtTokens: number;
  cachedReadTokens: number;
  cachedWriteTokens: number;
  totalTokens: number;
  hitRateSum: number;
  hitRateCount: number;
  ttftSum: number;
  ttftCount: number;
  tpsSum: number;
  tpsCount: number;
  estimatedCostUsd: number;
  cacheSavingsUsd: number;
}

function createAcc(
  key: string,
  label: string,
  engine: EngineId,
  model?: string,
): MutableAcc {
  return {
    key,
    label,
    engine,
    model,
    turns: 0,
    inputTokens: 0,
    inputPoolTokens: 0,
    outputTokens: 0,
    thoughtTokens: 0,
    cachedReadTokens: 0,
    cachedWriteTokens: 0,
    totalTokens: 0,
    hitRateSum: 0,
    hitRateCount: 0,
    ttftSum: 0,
    ttftCount: 0,
    tpsSum: 0,
    tpsCount: 0,
    estimatedCostUsd: 0,
    cacheSavingsUsd: 0,
  };
}

function addMetricsToAcc(acc: MutableAcc, m: TurnMetrics, engine: EngineId): void {
  const input = nonNegFinite(m.inputTokens);
  const output = nonNegFinite(m.outputTokens);
  const thought = nonNegFinite(m.thoughtTokens);
  const cachedRead = nonNegFinite(m.cachedReadTokens);
  const cachedWrite = nonNegFinite(m.cachedWriteTokens);
  const inputPool =
    resolveTotalInputTokens(m) ?? Math.max(input, cachedRead + cachedWrite);
  const computedTotal = Math.max(
    nonNegFinite(m.totalTokens),
    inputPool + output + thought,
  );
  const { costUsd, cacheSavingsUsd } = estimateTurnCostUsd(m, engine);

  acc.turns += 1;
  acc.inputTokens += inputPool;
  acc.inputPoolTokens += inputPool;
  acc.outputTokens += output;
  acc.thoughtTokens += thought;
  acc.cachedReadTokens += cachedRead;
  acc.cachedWriteTokens += cachedWrite;
  acc.totalTokens += computedTotal;
  acc.estimatedCostUsd += costUsd;
  acc.cacheSavingsUsd += cacheSavingsUsd;

  if (m.cacheHitRate != null && Number.isFinite(m.cacheHitRate)) {
    acc.hitRateSum += Math.max(0, Math.min(100, m.cacheHitRate));
    acc.hitRateCount += 1;
  }
  if (m.ttftMs != null && Number.isFinite(m.ttftMs) && m.ttftMs >= 0) {
    acc.ttftSum += m.ttftMs;
    acc.ttftCount += 1;
  }
  if (m.tps != null && Number.isFinite(m.tps) && m.tps > 0) {
    acc.tpsSum += m.tps;
    acc.tpsCount += 1;
  }
}

function finalizeAcc(acc: MutableAcc): UsageBucket {
  const cacheSavingsPct =
    acc.inputPoolTokens > 0 && acc.cachedReadTokens > 0
      ? Math.min(100, (acc.cachedReadTokens / acc.inputPoolTokens) * 100)
      : acc.hitRateCount > 0
      ? acc.hitRateSum / acc.hitRateCount
      : null;

  return {
    key: acc.key,
    label: acc.label,
    engine: acc.engine,
    model: acc.model,
    turns: acc.turns,
    inputTokens: acc.inputTokens,
    outputTokens: acc.outputTokens,
    thoughtTokens: acc.thoughtTokens,
    cachedReadTokens: acc.cachedReadTokens,
    cachedWriteTokens: acc.cachedWriteTokens,
    totalTokens: acc.totalTokens,
    cacheSavingsPct,
    avgTtftMs: acc.ttftCount > 0 ? acc.ttftSum / acc.ttftCount : null,
    avgTps: acc.tpsCount > 0 ? acc.tpsSum / acc.tpsCount : null,
    estimatedCostUsd: acc.estimatedCostUsd,
    cacheSavingsUsd: acc.cacheSavingsUsd,
  };
}

function hasAnyMetricsData(m?: TurnMetrics | null): m is TurnMetrics {
  if (!m) return false;
  return (
    (m.totalTokens ?? 0) > 0 ||
    (m.inputTokens ?? 0) > 0 ||
    (m.outputTokens ?? 0) > 0 ||
    (m.cachedReadTokens ?? 0) > 0 ||
    m.ttftMs != null ||
    (m.tps ?? 0) > 0 ||
    m.cacheHitRate != null
  );
}

export function aggregateUsageAnalytics(
  projects: readonly ProjectRun[],
  options?: { threadId?: string | null; repo?: string | null },
): UsageAnalyticsSummary {
  const totalAcc = createAcc('total', '总计', 'AGY');
  const engineMap = new Map<EngineId, MutableAcc>();
  const modelMap = new Map<string, MutableAcc>();
  let totalThreadsWithMetrics = 0;

  for (const proj of projects) {
    if (options?.threadId && proj.id !== options.threadId) continue;
    if (options?.repo && proj.repo !== options.repo) continue;

    let threadHasMetric = false;
    for (const item of proj.stream) {
      if (item.type !== 'assistant' || !hasAnyMetricsData(item.metrics)) continue;
      threadHasMetric = true;
      const engine = item.engine;
      const m = item.metrics;

      addMetricsToAcc(totalAcc, m, engine);

      let engAcc = engineMap.get(engine);
      if (!engAcc) {
        const meta = ENGINE_META[engine];
        engAcc = createAcc(engine, meta?.name ?? engine, engine);
        engineMap.set(engine, engAcc);
      }
      addMetricsToAcc(engAcc, m, engine);

      const modelName = m.model?.trim() || `${ENGINE_META[engine]?.name ?? engine} (默认模型)`;
      const modelKey = `${engine}::${modelName}`;
      let modAcc = modelMap.get(modelKey);
      if (!modAcc) {
        modAcc = createAcc(modelKey, modelName, engine, modelName);
        modelMap.set(modelKey, modAcc);
      }
      addMetricsToAcc(modAcc, m, engine);
    }

    if (threadHasMetric) {
      totalThreadsWithMetrics += 1;
    }
  }

  const totalFinal = finalizeAcc(totalAcc);
  const byEngine = Array.from(engineMap.values())
    .map(finalizeAcc)
    .sort((a, b) => b.totalTokens - a.totalTokens || b.turns - a.turns);
  const byModel = Array.from(modelMap.values())
    .map(finalizeAcc)
    .sort((a, b) => b.totalTokens - a.totalTokens || b.turns - a.turns);

  return {
    totalThreadsWithMetrics,
    totalTurns: totalFinal.turns,
    inputTokens: totalFinal.inputTokens,
    outputTokens: totalFinal.outputTokens,
    thoughtTokens: totalFinal.thoughtTokens,
    cachedReadTokens: totalFinal.cachedReadTokens,
    cachedWriteTokens: totalFinal.cachedWriteTokens,
    totalTokens: totalFinal.totalTokens,
    cacheSavingsPct: totalFinal.cacheSavingsPct,
    avgTtftMs: totalFinal.avgTtftMs,
    avgTps: totalFinal.avgTps,
    estimatedCostUsd: totalFinal.estimatedCostUsd,
    cacheSavingsUsd: totalFinal.cacheSavingsUsd,
    byEngine,
    byModel,
  };
}

/* ============================================================================
   UsageAnalyticsCard Component (Settings / Diagnostics)
   ============================================================================ */

export interface UsageAnalyticsCardProps {
  projects: readonly ProjectRun[];
  /** Optional currently focused thread id to allow 1-click "仅当前会话" scope toggle */
  activeThreadId?: string | null;
  title?: string;
  subtitle?: string;
  className?: string;
}

export function UsageAnalyticsCard({
  projects,
  activeThreadId = null,
  title = 'Token 用量与费用估算',
  subtitle = '基于已持久化会话轮次指标汇总各引擎与模型的消耗、缓存命中与生成速度。',
  className,
}: UsageAnalyticsCardProps) {
  const [groupBy, setGroupBy] = useState<'engine' | 'model'>('engine');
  const [scope, setScope] = useState<'all' | 'active'>('all');

  const summary = useMemo(
    () =>
      aggregateUsageAnalytics(projects, {
        threadId: scope === 'active' && activeThreadId ? activeThreadId : null,
      }),
    [projects, scope, activeThreadId],
  );

  const rows = groupBy === 'engine' ? summary.byEngine : summary.byModel;
  const maxRowTokens = useMemo(
    () => Math.max(1, ...rows.map((r) => r.totalTokens)),
    [rows],
  );

  return (
    <section
      className={className ? `usage-card ${className}` : 'usage-card'}
      aria-label={title}
    >
      {/* Card Header */}
      <div className="usage-card-head">
        <div className="usage-card-ident">
          <span className="agent-plate">
            <ChartBar size={15} strokeWidth={1.6} trigger="none" />
          </span>
          <div className="usage-card-title-wrap">
            <h3 className="usage-card-title">{title}</h3>
            <p className="usage-card-sub">{subtitle}</p>
          </div>
        </div>

        <div className="usage-card-controls">
          {activeThreadId && (
            <div className="usage-seg" role="tablist" aria-label="统计范围">
              <button
                type="button"
                role="tab"
                aria-selected={scope === 'all'}
                className={`usage-seg-btn ${scope === 'all' ? 'active' : ''}`}
                onClick={() => setScope('all')}
              >
                全部会话
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={scope === 'active'}
                className={`usage-seg-btn ${scope === 'active' ? 'active' : ''}`}
                onClick={() => setScope('active')}
              >
                当前会话
              </button>
            </div>
          )}

          <div className="usage-seg" role="tablist" aria-label="聚合维度">
            <button
              type="button"
              role="tab"
              aria-selected={groupBy === 'engine'}
              className={`usage-seg-btn ${groupBy === 'engine' ? 'active' : ''}`}
              onClick={() => setGroupBy('engine')}
            >
              按引擎
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={groupBy === 'model'}
              className={`usage-seg-btn ${groupBy === 'model' ? 'active' : ''}`}
              onClick={() => setGroupBy('model')}
            >
              按模型
            </button>
          </div>
        </div>
      </div>

      {/* 4-Column KPI Summary Strip */}
      <div className="usage-kpi-grid">
        <div className="usage-kpi-tile">
          <span className="usage-kpi-label">
            <Activity size={12} strokeWidth={1.6} trigger="none" />
            <span>总 Token 消耗</span>
          </span>
          <span className="usage-kpi-value">
            {summary.totalTokens > 0 ? formatCompactTokens(summary.totalTokens) : '0'}
          </span>
          <span className="usage-kpi-sub">
            输入 {formatCompactTokens(summary.inputTokens)} · 输出{' '}
            {formatCompactTokens(summary.outputTokens)}
            {summary.thoughtTokens > 0
              ? ` · 思考 ${formatCompactTokens(summary.thoughtTokens)}`
              : ''}
          </span>
        </div>

        <div className="usage-kpi-tile">
          <span className="usage-kpi-label">
            <Zap size={12} strokeWidth={1.6} trigger="none" />
            <span>缓存读取节省</span>
          </span>
          <span
            className={`usage-kpi-value ${
              summary.cacheSavingsPct != null && summary.cacheSavingsPct >= 30 ? 'ok' : ''
            }`}
          >
            {summary.cacheSavingsPct != null
              ? `${summary.cacheSavingsPct.toFixed(1)}%`
              : '—'}
          </span>
          <span className="usage-kpi-sub">
            {summary.cachedReadTokens > 0
              ? `命中 ${formatCompactTokens(summary.cachedReadTokens)} · 省 ${formatUsd(
                  summary.cacheSavingsUsd,
                )}`
              : '暂无缓存命中数据'}
          </span>
        </div>

        <div className="usage-kpi-tile">
          <span className="usage-kpi-label">
            <Gauge size={12} strokeWidth={1.6} trigger="none" />
            <span>平均 TTFT / TPS</span>
          </span>
          <span className="usage-kpi-value">
            {summary.avgTtftMs != null ? formatTtft(summary.avgTtftMs) : '—'}
          </span>
          <span className="usage-kpi-sub">
            {summary.avgTps != null
              ? `均速 ${formatTps(summary.avgTps)}`
              : '暂无生成速率采样'}
          </span>
        </div>

        <div className="usage-kpi-tile">
          <span className="usage-kpi-label">
            <Coins size={12} strokeWidth={1.6} trigger="none" />
            <span>估算总费用</span>
          </span>
          <span className="usage-kpi-value">{formatUsd(summary.estimatedCostUsd)}</span>
          <span className="usage-kpi-sub">
            {summary.totalTurns} 轮回复 · {summary.totalThreadsWithMetrics} 个线程
          </span>
        </div>
      </div>

      {/* Per-Engine / Per-Model Breakdown Table */}
      {rows.length === 0 ? (
        <div className="usage-empty">
          当前范围内尚无已记录的 Token 指标。发送任意对话后，Keel 会自动统计各引擎与模型的 Token、缓存节省比例、TTFT/TPS 与估算费用。
        </div>
      ) : (
        <div className="usage-table-wrap">
          <table className="usage-table">
            <thead>
              <tr>
                <th>{groupBy === 'engine' ? '引擎' : '模型'}</th>
                <th className="num">轮次</th>
                <th className="num">输入 / 输出</th>
                <th className="num">缓存节省</th>
                <th className="num">平均 TTFT</th>
                <th className="num">平均 TPS</th>
                <th className="num">估算费用</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => {
                const sharePct = Math.max(
                  4,
                  Math.min(100, Math.round((row.totalTokens / maxRowTokens) * 100)),
                );
                const engMeta = ENGINE_META[row.engine];
                return (
                  <tr key={row.key}>
                    <td>
                      <div className="usage-entity-cell">
                        <span className="agent-plate xs">
                          {groupBy === 'engine' ? (
                            <EngineLogo engine={row.engine} size={13} />
                          ) : (
                            <ModelLogo
                              modelId={row.model}
                              modelName={row.label}
                              engine={row.engine}
                              size={13}
                            />
                          )}
                        </span>
                        <div className="usage-entity-copy">
                          <span className="usage-entity-name" title={row.label}>
                            {row.label}
                          </span>
                          <span className="usage-entity-meta">
                            {groupBy === 'model'
                              ? `${engMeta?.shortLabel ?? row.engine} · `
                              : ''}
                            共 {formatCompactTokens(row.totalTokens)} tok
                          </span>
                          <div className="usage-bar-track" aria-hidden="true">
                            <div
                              className="usage-bar-fill"
                              style={{ width: `${sharePct}%` }}
                            />
                          </div>
                        </div>
                      </div>
                    </td>
                    <td className="num">{row.turns}</td>
                    <td
                      className="num"
                      title={`Input ${row.inputTokens.toLocaleString()} / Output ${row.outputTokens.toLocaleString()}${
                        row.thoughtTokens > 0
                          ? ` / Thought ${row.thoughtTokens.toLocaleString()}`
                          : ''
                      }`}
                    >
                      {formatCompactTokens(row.inputTokens)} /{' '}
                      {formatCompactTokens(row.outputTokens)}
                    </td>
                    <td className="num">
                      {row.cacheSavingsPct != null ? (
                        <span
                          className={`usage-cache-pill ${
                            row.cacheSavingsPct >= 30 ? 'high' : ''
                          }`}
                          title={
                            row.cachedReadTokens > 0
                              ? `Cache Read ${row.cachedReadTokens.toLocaleString()} tokens (约省 ${formatUsd(
                                  row.cacheSavingsUsd,
                                )})`
                              : undefined
                          }
                        >
                          {row.cacheSavingsPct.toFixed(0)}%
                        </span>
                      ) : (
                        '—'
                      )}
                    </td>
                    <td className="num">
                      {row.avgTtftMs != null ? formatTtft(row.avgTtftMs) : '—'}
                    </td>
                    <td className="num">
                      {row.avgTps != null ? formatTps(row.avgTps) : '—'}
                    </td>
                    <td className="num">{formatUsd(row.estimatedCostUsd)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      <div className="usage-footnote">
        <span>费用按公开 API 单价（含 Cache Read 折扣）估算，订阅制 CLI 仅作参考。</span>
        {summary.cachedWriteTokens > 0 && (
          <span className="kbd">
            Cache Write {formatCompactTokens(summary.cachedWriteTokens)}
          </span>
        )}
      </div>
    </section>
  );
}

/* ============================================================================
   ContextBudgetPopover Component (Click ContextRingMeter -> Breakdown + /compact)
   ============================================================================ */

export interface ContextBudgetPopoverProps {
  open: boolean;
  onClose?: () => void;
  usage?: ThreadContextUsage | null;
  /** Optional current thread stream to compute cached/output breakdown & session spend */
  stream?: readonly StreamItem[];
  /** Optional latest TurnMetrics override */
  latestMetrics?: TurnMetrics | null;
  engine?: EngineId;
  model?: string | null;
  /** 1-click `/compact` action */
  onCompact?: () => void | Promise<void>;
  compacting?: boolean;
  origin?: PopoverOrigin;
  className?: string;
}

export function ContextBudgetPopover({
  open,
  onClose,
  usage = null,
  stream,
  latestMetrics = null,
  engine,
  model,
  onCompact,
  compacting = false,
  origin = 'bottom right',
  className,
}: ContextBudgetPopoverProps) {
  const stats = useMemo(() => {
    let lastMetric: TurnMetrics | null = latestMetrics;
    let lastEngine: EngineId | undefined = engine;
    let sessionCostUsd = 0;
    let sessionSavedUsd = 0;

    if (stream?.length) {
      for (const item of stream) {
        if (item.type === 'assistant' && item.metrics) {
          lastMetric = item.metrics;
          lastEngine = item.engine;
          const est = estimateTurnCostUsd(item.metrics, item.engine);
          sessionCostUsd += est.costUsd;
          sessionSavedUsd += est.cacheSavingsUsd;
        }
      }
    } else if (lastMetric) {
      const est = estimateTurnCostUsd(lastMetric, lastEngine);
      sessionCostUsd = est.costUsd;
      sessionSavedUsd = est.cacheSavingsUsd;
    }

    const size = Math.max(
      0,
      usage?.size ?? lastMetric?.contextSize ?? 0,
    );
    const used = Math.max(
      0,
      usage?.used ?? lastMetric?.contextUsed ?? 0,
    );
    const ratio = size > 0 ? Math.min(1, used / size) : 0;
    const pct = ratio * 100;

    // Derive clean non-overlapping visual breakdown inside the used window
    const rawCache = Math.max(0, lastMetric?.cachedReadTokens ?? 0);
    const rawOut = Math.max(
      0,
      (lastMetric?.outputTokens ?? 0) + (lastMetric?.thoughtTokens ?? 0),
    );
    const cachedInWindow = Math.min(used, rawCache);
    const outputInWindow = Math.min(Math.max(0, used - cachedInWindow), rawOut);
    const uncachedInputInWindow = Math.max(0, used - cachedInWindow - outputInWindow);
    const remaining = Math.max(0, size - used);

    return {
      size,
      used,
      pct,
      remaining,
      cachedInWindow,
      outputInWindow,
      uncachedInputInWindow,
      inputBarPct: size > 0 ? (uncachedInputInWindow / size) * 100 : 0,
      cacheBarPct: size > 0 ? (cachedInWindow / size) * 100 : 0,
      outputBarPct: size > 0 ? (outputInWindow / size) * 100 : 0,
      sessionCostUsd,
      sessionSavedUsd,
      modelLabel: model ?? lastMetric?.model ?? null,
    };
  }, [usage, stream, latestMetrics, engine, model]);

  const toneClass =
    stats.pct >= 90 ? 'tone-danger' : stats.pct >= 75 ? 'tone-warn' : '';
  const hasWindow = stats.size > 0;
  const pctLabel =
    !hasWindow || stats.used === 0
      ? '0%'
      : stats.pct < 1
      ? '<1%'
      : `${Math.round(stats.pct)}%`;

  return (
    <AnchoredPopover
      open={open}
      origin={origin}
      className={className ? `ctx-budget-popover ${className}` : 'ctx-budget-popover'}
      role="dialog"
      ariaLabel="上下文窗口预算明细"
      onClick={(e) => e.stopPropagation()}
    >
      <div className="ctx-budget-head">
        <span className="ctx-budget-title">上下文窗口预算</span>
        <span className={`ctx-budget-pct ${toneClass}`}>{pctLabel}</span>
      </div>

      {/* Multi-band usage bar */}
      <div
        className="ctx-budget-bar"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={stats.size || 100}
        aria-valuenow={stats.used}
        aria-label={`上下文已占用 ${pctLabel}`}
      >
        {stats.inputBarPct > 0 && (
          <div
            className="ctx-budget-seg-input"
            style={{ width: `${Math.max(1.5, stats.inputBarPct)}%` }}
          />
        )}
        {stats.cacheBarPct > 0 && (
          <div
            className="ctx-budget-seg-cache"
            style={{ width: `${Math.max(1.5, stats.cacheBarPct)}%` }}
          />
        )}
        {stats.outputBarPct > 0 && (
          <div
            className="ctx-budget-seg-output"
            style={{ width: `${Math.max(1.5, stats.outputBarPct)}%` }}
          />
        )}
      </div>

      {/* Breakdown Rows */}
      <div className="ctx-budget-rows">
        <div className="ctx-budget-row">
          <span className="ctx-budget-row-label">
            <span className="ctx-budget-swatch input" aria-hidden="true" />
            <span>常规输入与历史</span>
          </span>
          <span
            className="ctx-budget-row-val"
            title={stats.uncachedInputInWindow.toLocaleString()}
          >
            {formatCompactTokens(stats.uncachedInputInWindow)}
          </span>
        </div>

        <div className="ctx-budget-row">
          <span className="ctx-budget-row-label">
            <span className="ctx-budget-swatch cache" aria-hidden="true" />
            <span>缓存命中读取</span>
          </span>
          <span
            className="ctx-budget-row-val"
            title={stats.cachedInWindow.toLocaleString()}
          >
            {formatCompactTokens(stats.cachedInWindow)}
          </span>
        </div>

        <div className="ctx-budget-row">
          <span className="ctx-budget-row-label">
            <span className="ctx-budget-swatch output" aria-hidden="true" />
            <span>最近输出与思考</span>
          </span>
          <span
            className="ctx-budget-row-val"
            title={stats.outputInWindow.toLocaleString()}
          >
            {formatCompactTokens(stats.outputInWindow)}
          </span>
        </div>

        <div className="ctx-budget-row">
          <span className="ctx-budget-row-label">
            <span className="ctx-budget-swatch free" aria-hidden="true" />
            <span>剩余窗口容量</span>
          </span>
          <span className="ctx-budget-row-val">
            {hasWindow
              ? `${formatCompactTokens(stats.remaining)} / ${formatCompactTokens(stats.size)}`
              : '等待首轮回报'}
          </span>
        </div>
      </div>

      {/* Footer with Cost & 1-click /compact */}
      <div className="ctx-budget-foot">
        <span
          className="ctx-budget-cost"
          title={stats.modelLabel ? `模型：${stats.modelLabel}` : undefined}
        >
          {stats.sessionCostUsd > 0
            ? `本会话 ~${formatUsd(stats.sessionCostUsd)}`
            : stats.modelLabel || '实时预算'}
        </span>

        {onCompact && (
          <button
            type="button"
            className="ctx-budget-compact-btn"
            disabled={compacting}
            onClick={() => {
              onClose?.();
              void onCompact();
            }}
          >
            <Shrink size={12} strokeWidth={1.7} trigger="none" />
            <span>{compacting ? '压缩中…' : '/compact 压缩'}</span>
          </button>
        )}
      </div>
    </AnchoredPopover>
  );
}

import React from 'react';
import { ChevronDown, ShieldCheck } from 'kubai-icons-react/line';
import {
  matchesSearchQuery,
  useExtSettings,
  type ParallelSplitPolicy,
  type ProactiveDelegationMode,
  type SubagentIsolation,
  type SubagentModelPolicy,
} from './extSettings';

export interface OrchestrationSectionProps {
  searchQuery?: string;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function OrchestrationSection({ searchQuery = '', onNotify }: OrchestrationSectionProps) {
  const [ext, updateExt] = useExtSettings();

  const setConcurrency = (next: number) => {
    const clamped = Math.max(2, Math.min(8, Math.round(next)));
    if (clamped === ext.maxConcurrentSubagents) return;
    updateExt({ maxConcurrentSubagents: clamped });
    onNotify?.(`最大并发子智能体已设为 ${clamped} 个`, 'emerald');
  };

  const concurrencyMatch = matchesSearchQuery(
    searchQuery,
    '并发 子智能体 worktree 隔离 共享目录 模型 思考强度 subagent concurrency isolation',
  );
  const delegationMatch = matchesSearchQuery(
    searchQuery,
    '主动 委派 审查 验证 并行拆分 reviewer auto review verification parallel split',
  );
  const safetyMatch = matchesSearchQuery(
    searchQuery,
    '唤醒 汇总 高危 二次确认 wakeup summary high risk confirmation',
  );

  return (
    <div className="ks-stack">
      {/* 1. Concurrency & Workspace Isolation */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">多任务并行</h3>
            <p className="ks-section-sub">控制同时运行的子任务数量与工作目录隔离方式</p>
          </div>
        </div>

        <div className={`ks-card ${concurrencyMatch ? 'search-match' : ''}`}>
          {/* Max concurrent delegated sub-agents */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">最大并发委派子智能体数</span>
              <span className="ks-row-desc">
                同时处于活跃执行状态的子线程上限（范围 2–8），超出任务自动进入队列等待空位。
              </span>
            </div>
            <div className="ks-stepper" aria-label="最大并发子智能体数">
              <button
                type="button"
                className="ks-stepper-btn"
                aria-label="减少并发数"
                disabled={ext.maxConcurrentSubagents <= 2}
                onClick={() => setConcurrency(ext.maxConcurrentSubagents - 1)}
              >
                −
              </button>
              <span className="ks-stepper-val">{ext.maxConcurrentSubagents} 个</span>
              <button
                type="button"
                className="ks-stepper-btn"
                aria-label="增加并发数"
                disabled={ext.maxConcurrentSubagents >= 8}
                onClick={() => setConcurrency(ext.maxConcurrentSubagents + 1)}
              >
                +
              </button>
            </div>
          </div>

          {/* Default isolation policy */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">默认隔离策略</span>
              <span className="ks-row-desc">
                只读检索适合共享目录；并行修改代码推荐独立 Git Worktree，彻底杜绝文件覆盖冲突。
              </span>
            </div>
            <div className="ks-segmented" role="radiogroup" aria-label="默认隔离策略">
              {(
                [
                  { id: 'shared', label: '共享目录' },
                  { id: 'worktree', label: '独立 Git Worktree' },
                ] as ReadonlyArray<{ id: SubagentIsolation; label: string }>
              ).map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={ext.defaultIsolation === opt.id}
                  className={`ks-seg-btn ${ext.defaultIsolation === opt.id ? 'active' : ''}`}
                  onClick={() => {
                    updateExt({ defaultIsolation: opt.id });
                    onNotify?.(`默认隔离策略已设为「${opt.label}」`, 'emerald');
                  }}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          {/* Subagent model & effort delegation rule */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">子线程模型与思考强度规则</span>
              <span className="ks-row-desc">
                默认始终继承主对话已授权的模型与思考强度，避免子任务私自调用其他模型或消耗额外订阅额度。
              </span>
            </div>
            <div className="ks-select-wrap">
              <select
                className="ks-native-select"
                aria-label="子线程模型与思考强度规则"
                value={ext.subagentModelPolicy}
                onChange={(e) => {
                  const val = e.target.value as SubagentModelPolicy;
                  updateExt({ subagentModelPolicy: val });
                  onNotify?.('已更新子线程模型委派规则', 'emerald');
                }}
              >
                <option value="same_as_parent">始终继承主对话模型与强度（推荐）</option>
                <option value="fast_preferred">同引擎优先选用轻量高速档位</option>
                <option value="main_agent">允许主 Agent 自主选择其他可用模型</option>
              </select>
              <span className="ks-native-select-chev" aria-hidden="true">
                <ChevronDown size={13} strokeWidth={1.6} trigger="none" />
              </span>
            </div>
          </div>
        </div>
      </section>

      {/* 2. Proactive Specialist Delegation Policy */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">自动分工协作</h3>
            <p className="ks-section-sub">在代码评审、构建验证与多模块修改时自动分配助手协作</p>
          </div>
        </div>

        <div className={`ks-card ${delegationMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">主动委派触发方式</span>
              <span className="ks-row-desc">
                默认先询问，避免未经确认自动拉起子线程消耗订阅额度；仅在设为自动模式后才由主 Agent 按需派发专家子线程。
              </span>
            </div>
            <div className="ks-segmented" role="radiogroup" aria-label="主动委派触发方式">
              {(
                [
                  { id: 'auto', label: '自动委派' },
                  { id: 'ask', label: '先询问' },
                  { id: 'manual', label: '仅手动 @' },
                ] as ReadonlyArray<{ id: ProactiveDelegationMode; label: string }>
              ).map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={ext.proactiveDelegation === opt.id}
                  className={`ks-seg-btn ${ext.proactiveDelegation === opt.id ? 'active' : ''}`}
                  onClick={() => updateExt({ proactiveDelegation: opt.id })}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">改动后自动发起代码审查 (@reviewer)</span>
              <span className="ks-row-desc">
                完成非平凡 Diff 后自动拉起独立审查线程检查并发安全、边界异常与回归风险。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.autoReviewAfterDiff}
              aria-label="改动后自动发起代码审查"
              className={`ks-switch ${ext.autoReviewAfterDiff ? 'on' : ''}`}
              onClick={() => updateExt({ autoReviewAfterDiff: !ext.autoReviewAfterDiff })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">自动委派构建与测试验证</span>
              <span className="ks-row-desc">
                在隔离 Worktree 或借算节点中运行类型检查、单元测试与编译门禁。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.autoVerifyTests}
              aria-label="自动委派构建与测试验证"
              className={`ks-switch ${ext.autoVerifyTests ? 'on' : ''}`}
              onClick={() => updateExt({ autoVerifyTests: !ext.autoVerifyTests })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">多模块任务并行拆分倾向</span>
              <span className="ks-row-desc">
                控制面对跨前后端或多文件任务时的并行扇出粒度。
              </span>
            </div>
            <div className="ks-segmented" role="radiogroup" aria-label="多模块任务并行拆分倾向">
              {(
                [
                  { id: 'conservative', label: '保守' },
                  { id: 'auto', label: '均衡' },
                  { id: 'aggressive', label: '积极并行' },
                ] as ReadonlyArray<{ id: ParallelSplitPolicy; label: string }>
              ).map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={ext.parallelSplitPolicy === opt.id}
                  className={`ks-seg-btn ${ext.parallelSplitPolicy === opt.id ? 'active' : ''}`}
                  onClick={() => updateExt({ parallelSplitPolicy: opt.id })}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>

      {/* 3. Wake-up Summary & High-Risk Guard */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <h3 className="ks-section-title">结果汇总与安全确认</h3>
            <p className="ks-section-sub">子任务完成后的自动提醒与高风险操作二次确认</p>
          </div>
        </div>

        <div className={`ks-card ${safetyMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">子线程完成自动唤醒并汇总</span>
              <span className="ks-row-desc">
                所有异步子任务进入静默完成态后，自动唤醒主对话生成变更摘要与待办决策。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.autoWakeupSummary}
              aria-label="子线程完成自动唤醒并汇总"
              className={`ks-switch ${ext.autoWakeupSummary ? 'on' : ''}`}
              onClick={() => updateExt({ autoWakeupSummary: !ext.autoWakeupSummary })}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>

          <div className="ks-row">
            <div className="ks-row-copy">
              <div className="ks-row-title-line">
                <ShieldCheck size={14} strokeWidth={1.7} className="ks-shield-auto" trigger="none" />
                <span className="ks-row-label">高危编排动作二次确认</span>
              </div>
              <span className="ks-row-desc">
                涉及强制推送、批量删除文件、跨节点远端命令或合并主分支时，强制弹出 2 步人类确认门禁。
              </span>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={ext.highRiskTwoStepConfirm}
              aria-label="高危编排动作二次确认"
              className={`ks-switch ${ext.highRiskTwoStepConfirm ? 'on' : ''}`}
              onClick={() => {
                const next = !ext.highRiskTwoStepConfirm;
                updateExt({ highRiskTwoStepConfirm: next });
                onNotify?.(next ? '已开启高危动作二次确认' : '已关闭高危动作二次确认', next ? 'emerald' : 'amber');
              }}
            >
              <span className="ks-switch-thumb" />
            </button>
          </div>
        </div>
      </section>
    </div>
  );
}

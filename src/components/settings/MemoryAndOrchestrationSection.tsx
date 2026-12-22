import React from 'react';
import { Check, ChevronDown } from 'lucide-react';
import {
  matchesSearchQuery,
  useExtSettings,
  type ProactiveDelegationMode,
  type SubagentModelPolicy,
} from './extSettings';
import { ADVANCED_SEARCH_HAYSTACKS } from './settingsRoutes';
import { SettingsDisclosure } from './SettingsDisclosure';

export interface MemoryAndOrchestrationSectionProps {
  searchQuery?: string;
  forceOpenAdvanced?: boolean;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const MEMORY_TIERS: ReadonlyArray<{
  key: 'injectL1' | 'injectL2' | 'injectL3';
  code: string;
  label: string;
  title: string;
}> = [
  { key: 'injectL1', code: 'L1', label: '个人规范', title: '注入全局个人偏好与编码规范' },
  { key: 'injectL2', code: 'L2', label: '项目架构', title: '注入当前仓库架构与模块约定' },
  { key: 'injectL3', code: 'L3', label: '排障经验', title: '按语义召回历史排障经验（受跨仓隔离保护）' },
];

export function MemoryAndOrchestrationSection({
  searchQuery = '',
  forceOpenAdvanced = false,
  onNotify,
}: MemoryAndOrchestrationSectionProps) {
  const [ext, updateExt] = useExtSettings();

  const enabledTiersCount = [ext.injectL1, ext.injectL2, ext.injectL3].filter(Boolean).length;

  const coreMatch = matchesSearchQuery(
    searchQuery,
    'memory l1 l2 l3 记忆 注入 偏好 架构 排障 主动 委派 协作 子线程 模型 delegation subagent',
  );
  const advancedMatch = matchesSearchQuery(searchQuery, ADVANCED_SEARCH_HAYSTACKS.toolsAdvanced);

  return (
    <div className="ks-stack">
      {/* First-Screen Card 2: Layered Memory & Multi-Agent Collaboration (3 controls) */}
      <section className="ks-section" id="ks-anchor-memory">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">记忆与多智能体协作</h3>
              <span className="ks-count-pill mono">{enabledTiersCount}/3 层记忆</span>
            </div>
          </div>
        </div>

        <div className={`ks-card ${coreMatch ? 'search-match' : ''}`}>
          {/* 1. Single-row [L1] [L2] [L3] capsule toggles */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">跨会话分层记忆注入</span>
              <span className="ks-row-desc">控制新建对话自动注入的记忆层级，隔离与脱敏恒开启。</span>
            </div>
            <div className="ks-tier-pills" role="group" aria-label="分层记忆注入">
              {MEMORY_TIERS.map((tier) => {
                const active = ext[tier.key];
                return (
                  <button
                    key={tier.key}
                    type="button"
                    aria-pressed={active}
                    title={tier.title}
                    className={`ks-tier-pill ${active ? 'active' : ''}`}
                    onClick={() => updateExt({ [tier.key]: !active })}
                  >
                    {active && <Check size={11} strokeWidth={2.2} />}
                    <span className="mono">{tier.code}</span>
                    <span>{tier.label}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {/* 2. Proactive delegation mode */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">主动委派子智能体</span>
              <span className="ks-row-desc">控制主对话是否主动拆分专家子线程，默认先询问。</span>
            </div>
            <div className="ks-segmented" role="radiogroup" aria-label="主动委派子智能体">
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

          {/* 3. Subagent model inheritance policy */}
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">子线程模型继承策略</span>
              <span className="ks-row-desc">决定委派子线程如何继承或选用引擎模型与思考强度。</span>
            </div>
            <div className="ks-select-wrap">
              <select
                className="ks-native-select"
                aria-label="子线程模型继承策略"
                value={ext.subagentModelPolicy}
                onChange={(e) => {
                  const val = e.target.value as SubagentModelPolicy;
                  updateExt({ subagentModelPolicy: val });
                  onNotify?.('已更新子线程模型策略', 'emerald');
                }}
              >
                <option value="same_as_parent">跟随主会话模型（推荐）</option>
                <option value="fast_preferred">同引擎优先轻量档位</option>
                <option value="main_agent">允许主 Agent 自主选择</option>
              </select>
              <span className="ks-native-select-chev" aria-hidden="true">
                <ChevronDown size={13} strokeWidth={1.6} />
              </span>
            </div>
          </div>
        </div>
      </section>

      {/* Bottom Disclosure: Advanced Auto Review & Verification */}
      <SettingsDisclosure
        id="ks-anchor-orchestration"
        title="高级：自动代码审查与测试验证"
        subtitle="自动委派模式下的质量闭环触发项"
        badge={
          ext.autoReviewAfterDiff || ext.autoVerifyTests ? (
            <span className="ks-count-pill ok">已启用</span>
          ) : undefined
        }
        forceOpen={forceOpenAdvanced || advancedMatch}
        highlighted={advancedMatch}
      >
        <div className="ks-card">
          <div className="ks-row">
            <div className="ks-row-copy">
              <span className="ks-row-label">改动后自动代码审查 (@reviewer)</span>
              <span className="ks-row-desc">自动委派开启时，完成非平凡改动后自动拉起审查。</span>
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
              <span className="ks-row-desc">自动委派开启时，改动后自动运行构建与单元测试。</span>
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
        </div>
      </SettingsDisclosure>
    </div>
  );
}

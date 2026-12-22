import React from 'react';
import { AtSign, Bot, Brain, Lock, Plus, Trash, X } from 'kubai-icons-react/line';
import type { GlobalAgent, MemoryScope, RepoWorkspace } from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { AgentAvatar, ENGINE_META } from './VendorLogo';

const MEM_SCOPE_LABEL: Record<MemoryScope, string> = {
  off: '关闭',
  project: '项目内',
  global: '跨项目',
};

interface AgentsViewProps {
  globalAgents: GlobalAgent[];
  repos: RepoWorkspace[];
  onOpenMobileSide?: () => void;
  onBackToChat: () => void;
  onOpenCreateAgent: () => void;
  onSetAgentMemory: (
    agent: GlobalAgent,
    patch: { memoryScope?: MemoryScope; memoryProjects?: 'all' | string[] },
  ) => Promise<void>;
  onToggleAgentMemProject: (agent: GlobalAgent, repoId: string) => Promise<void>;
  onDeleteAgent: (agent: GlobalAgent) => void;
  onSummonInChat: (handle: string) => void;
}

export function AgentsView({
  globalAgents,
  repos,
  onBackToChat,
  onOpenCreateAgent,
  onSetAgentMemory,
  onToggleAgentMemProject,
  onDeleteAgent,
  onSummonInChat,
}: AgentsViewProps) {
  return (
    <section className="main-panel" aria-label="智能体">
      <header className="panel-head">
        <div className="panel-head-left">
          <Bot size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
          <h1 className="panel-title">智能体</h1>
          <span className="tag mono">{globalAgents.length}</span>
        </div>
        <div className="panel-head-right">
          <button type="button" className="btn primary sm" onClick={onOpenCreateAgent}>
            <Plus size={14} strokeWidth={1.6} />
            <span>新建智能体</span>
          </button>
          <button
            type="button"
            className="icon-btn action-icon"
            onClick={onBackToChat}
            title="返回对话"
            aria-label="返回对话"
          >
            <X size={16} strokeWidth={1.6} />
          </button>
        </div>
      </header>

      <div className="studio-scroll">
        <div className="studio-inner">
          <div className="studio-grid">
            {globalAgents.map((ag) => {
              const engMeta = ENGINE_META[ag.engine] ?? ENGINE_META.AGY;
              const scope: MemoryScope = ag.memoryScope ?? (ag.globalMemoryEnabled ? 'global' : 'project');
              const projectsScope = ag.memoryProjects ?? 'all';

              return (
                <div className="studio-card" key={ag.id}>
                  <div className="studio-card-head">
                    <div className="studio-card-ident">
                      <AgentAvatar engine={ag.engine} size="md" />
                      <div className="studio-card-meta">
                        <div className="studio-card-title-row">
                          <span className="studio-card-title">{ag.handle}</span>
                          <span className="studio-card-sub">{ag.name}</span>
                        </div>
                        <div className="studio-card-sub">由 {engMeta.name} 驱动</div>
                      </div>
                    </div>
                  </div>

                  <div className="agent-rules">{ag.instructions}</div>

                  {ag.skills.length > 0 && (
                    <div className="agent-skill-pills">
                      {ag.skills.map((sk) => (
                        <span className="tag" key={sk}>
                          {sk}
                        </span>
                      ))}
                    </div>
                  )}

                  {/* Memory scope ladder: off / project / global (+ project chips when global) */}
                  <div className="mem-block">
                    <div className="mem-head">
                      <span
                        className="mem-label"
                        title="关闭：无长期记忆；项目内：只记住当前项目；跨项目：在选定项目间共享记忆"
                      >
                        <Brain size={14} strokeWidth={1.6} trigger="none" />
                        <span>记忆</span>
                      </span>
                      <div className="seg" role="radiogroup" aria-label={`${ag.handle} 记忆范围`}>
                        {(['off', 'project', 'global'] as const).map((v) => {
                          const active = scope === v;
                          return (
                            <button
                              key={v}
                              type="button"
                              role="radio"
                              aria-checked={active}
                              className={`seg-btn ${active ? 'on' : ''}`}
                              onClick={() => void onSetAgentMemory(ag, { memoryScope: v })}
                            >
                              {active && <SlidingIndicator layoutId={`mem-scope-${ag.id}`} />}
                              <span>{MEM_SCOPE_LABEL[v]}</span>
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    <CollapseRegion open={scope === 'global'}>
                      <div className="mem-projects">
                        <button
                          type="button"
                          className={`chip ${projectsScope === 'all' ? 'on' : ''}`}
                          onClick={() => void onSetAgentMemory(ag, { memoryProjects: 'all' })}
                        >
                          全部项目
                        </button>
                        {repos.map((r) => {
                          const on = projectsScope !== 'all' && projectsScope.includes(r.id);
                          return (
                            <button
                              key={r.id}
                              type="button"
                              className={`chip ${on ? 'on' : ''} ${r.firewall ? 'locked' : ''}`}
                              disabled={Boolean(r.firewall)}
                              title={r.firewall ? `${r.name} 已开启记忆隔离` : undefined}
                              onClick={() => void onToggleAgentMemProject(ag, r.id)}
                            >
                              {r.firewall && <Lock size={12} strokeWidth={1.6} trigger="none" />}
                              <span>{r.name}</span>
                            </button>
                          );
                        })}
                      </div>
                    </CollapseRegion>
                  </div>

                  <div className="studio-card-foot">
                    <div>
                      {globalAgents.length > 1 && (
                        <button
                          type="button"
                          className="icon-btn sm danger action-icon"
                          title={`删除 ${ag.handle}`}
                          aria-label={`删除 ${ag.handle}`}
                          onClick={() => onDeleteAgent(ag)}
                        >
                          <Trash size={14} strokeWidth={1.6} />
                        </button>
                      )}
                    </div>
                    <button type="button" className="btn secondary sm" onClick={() => onSummonInChat(ag.handle)}>
                      <AtSign size={14} strokeWidth={1.6} />
                      <span>去对话召唤</span>
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      </div>
    </section>
  );
}

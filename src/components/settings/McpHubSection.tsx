import React, { useEffect, useState } from 'react';
import {
  Check,
  ChevronRight,
  Copy,
  Plug,
  Plus,
  Radio,
  Server,
  Trash,
  Wrench,
} from 'kubai-icons-react/line';
import type { McpHubInfo } from '../../types/ipc';
import { CollapseRegion } from '../motion/CollapseRegion';
import {
  ExternalMcpImportSection,
  type ExternalMcpImportResult,
  type ExternalMcpProbeResult,
  type ManagedExternalMcpServer,
} from './ExternalMcpImportSection';
import { matchesSearchQuery, useExtSettings, type ExternalMcpServer } from './extSettings';
import { SettingsDisclosure } from './SettingsDisclosure';

export interface McpHubSectionProps {
  mcpHub: McpHubInfo;
  searchQuery?: string;
  onListMcpServers?: () => Promise<ManagedExternalMcpServer[]>;
  onImportExternalMcp?: () => Promise<ExternalMcpImportResult>;
  onProbeMcpServer?: (id: string) => Promise<ExternalMcpProbeResult>;
  onToggleMcpServer?: (id: string, enabled: boolean) => Promise<void>;
  onDeleteMcpServer?: (id: string) => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const MESH_MCP_TOOLS: ReadonlyArray<{
  name: string;
  desc: string;
  scope: string;
}> = [
  {
    name: 'keel_mesh_list_nodes',
    desc: '列出个人网格内所有在线与离线设备、连接路径（直连 / 私有中继）及 RTT 延迟',
    scope: '只读拓扑',
  },
  {
    name: 'keel_mesh_find_capability',
    desc: '按工具链（xcodebuild / docker / cargo）与磁盘预算筛选最优借算宿主机',
    scope: '能力发现',
  },
  {
    name: 'keel_mesh_exec_borrowed',
    desc: '在远端节点隔离临时工作区中执行构建或验证命令，自动启用 SSD 熔断保护',
    scope: '受控借算',
  },
  {
    name: 'keel_mesh_open_tunnel',
    desc: '建立跨 NAT 端到端加密回环端口隧道，严格限定 127.0.0.1 / ::1 绑定',
    scope: '回环隧道',
  },
  {
    name: 'keel_mesh_create_enroll_ticket',
    desc: '签发 10 分钟一次性入网票据与 Linux 一行安装入网命令，支持 Agent 通过 SSH 自动部署连接外部服务器',
    scope: 'SSH 自动入网',
  },
];

const QUICK_ADD_PRESETS: ReadonlyArray<Omit<ExternalMcpServer, 'id' | 'enabled'>> = [
  { name: 'Context7 文档检索', transport: 'stdio', commandOrUrl: 'npx', args: '-y @upstash/context7-mcp' },
  { name: 'GitHub MCP', transport: 'stdio', commandOrUrl: 'npx', args: '-y @modelcontextprotocol/server-github' },
  { name: 'Playwright 浏览器测试', transport: 'stdio', commandOrUrl: 'npx', args: '-y @playwright/mcp@latest' },
];

export function McpHubSection({
  mcpHub,
  searchQuery = '',
  onListMcpServers,
  onImportExternalMcp,
  onProbeMcpServer,
  onToggleMcpServer,
  onDeleteMcpServer,
  onNotify,
}: McpHubSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [toolsExpanded, setToolsExpanded] = useState(false);
  const [addingServer, setAddingServer] = useState(false);
  const [nameDraft, setNameDraft] = useState('');
  const [transportDraft, setTransportDraft] = useState<'stdio' | 'http'>('stdio');
  const [cmdDraft, setCmdDraft] = useState('');
  const [argsDraft, setArgsDraft] = useState('');

  const copyUrl = () => {
    if (!mcpHub.url) return;
    navigator.clipboard?.writeText(mcpHub.url).catch(() => {});
    onNotify?.('已复制 MCP Hub 地址', 'emerald');
  };

  const addServer = (server: Omit<ExternalMcpServer, 'id' | 'enabled'>) => {
    const created: ExternalMcpServer = {
      ...server,
      id: `mcp-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
      enabled: true,
    };
    updateExt((prev) => ({
      ...prev,
      externalMcpServers: [...prev.externalMcpServers, created],
    }));
    onNotify?.(`已添加 MCP 服务器「${created.name}」`, 'emerald');
  };

  const handleSubmitServer = (e: React.FormEvent) => {
    e.preventDefault();
    const name = nameDraft.trim();
    const commandOrUrl = cmdDraft.trim();
    if (!name || !commandOrUrl) return;
    addServer({
      name,
      transport: transportDraft,
      commandOrUrl,
      args: argsDraft.trim(),
    });
    setNameDraft('');
    setCmdDraft('');
    setArgsDraft('');
    setAddingServer(false);
  };

  const toggleServer = (id: string) => {
    updateExt((prev) => ({
      ...prev,
      externalMcpServers: prev.externalMcpServers.map((s) =>
        s.id === id ? { ...s, enabled: !s.enabled } : s,
      ),
    }));
  };

  const removeServer = (id: string, name: string) => {
    updateExt((prev) => ({
      ...prev,
      externalMcpServers: prev.externalMcpServers.filter((s) => s.id !== id),
    }));
    onNotify?.(`已移除 MCP 服务器「${name}」`, 'emerald');
  };

  const exposedSet = new Set(mcpHub.tools);
  const extraRuntimeTools = mcpHub.tools.filter((t) => !MESH_MCP_TOOLS.some((m) => m.name === t));
  const totalToolsCount = MESH_MCP_TOOLS.length + extraRuntimeTools.length;

  const hubMatch = matchesSearchQuery(searchQuery, 'mcp hub 协同 总线 端口 port endpoint bridge');
  const meshToolsMatch = matchesSearchQuery(
    searchQuery,
    'keel_mesh_list_nodes keel_mesh_find_capability keel_mesh_exec_borrowed keel_mesh_open_tunnel keel_mesh_create_enroll_ticket mesh 借算 隧道 ssh 安装 入网',
  );
  const externalMatch = matchesSearchQuery(searchQuery, '外部 mcp 服务器 registry stdio http context7 github playwright');

  useEffect(() => {
    if (meshToolsMatch) setToolsExpanded(true);
  }, [meshToolsMatch]);

  return (
    <div className="ks-stack">
      {/* 1. Compact Embedded Orchestrator MCP Hub + Expandable Built-in Tools */}
      <section className="ks-section">
        <div className="ks-section-head">
          <div className="ks-section-head-copy">
            <div className="ks-section-title-row">
              <h3 className="ks-section-title">内置协同总线 (MCP Hub)</h3>
              <span className={`ks-count-pill ${mcpHub.running ? 'ok' : 'warn'}`}>
                <Radio size={11} strokeWidth={1.7} trigger="none" />
                <span>{mcpHub.running ? '运行中' : '未启动'}</span>
              </span>
            </div>
            <p className="ks-section-sub">
              启动 ACP 会话时自动注入本地回环总线与共享工具，无需手动配置
            </p>
          </div>
        </div>

        <div className={`ks-card ${hubMatch || meshToolsMatch ? 'search-match' : ''}`}>
          <div className="ks-row">
            <div className="ks-engine-head-left">
              <span className="ks-engine-tile">
                <Server size={15} strokeWidth={1.6} trigger="none" />
              </span>
              <div className="ks-row-copy">
                <div className="ks-row-title-line">
                  <span className="ks-row-label">
                    {mcpHub.port > 0 ? `127.0.0.1:${mcpHub.port}` : '自动分配本地回环端口'}
                  </span>
                  <span className="ks-count-pill mono">{mcpHub.connectedSessions} 个连接</span>
                </div>
                <span className="ks-engine-cmd" title={mcpHub.url || '桌面内核启动后自动分配'}>
                  {mcpHub.url || (mcpHub.bridgeBinary ? 'HTTP + stdio bridge' : '本地 HTTP MCP')}
                </span>
              </div>
            </div>

            <div className="ks-row-control">
              {mcpHub.url && (
                <button type="button" className="btn ghost xs" onClick={copyUrl}>
                  <Copy size={12} strokeWidth={1.6} trigger="none" />
                  <span>复制端点</span>
                </button>
              )}
              <button
                type="button"
                className="btn secondary xs"
                aria-expanded={toolsExpanded}
                onClick={() => setToolsExpanded((v) => !v)}
              >
                <ChevronRight
                  size={12}
                  strokeWidth={1.8}
                  trigger="none"
                  style={{
                    transform: toolsExpanded ? 'rotate(90deg)' : 'rotate(0deg)',
                    transition: 'transform 160ms ease',
                  }}
                />
                <span>内置工具 ({totalToolsCount})</span>
              </button>
            </div>
          </div>

          <CollapseRegion open={toolsExpanded}>
            <div className="ks-tool-list" style={{ borderTop: '1px solid var(--line-soft)' }}>
              {MESH_MCP_TOOLS.map((tool) => {
                const live = exposedSet.has(tool.name);
                return (
                  <div className="ks-tool-row" key={tool.name}>
                    <div className="ks-row-copy">
                      <div className="ks-row-title-line">
                        <Wrench size={12} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                        <span className="ks-tool-name">{tool.name}</span>
                        <span className="ks-count-pill">{tool.scope}</span>
                      </div>
                      <span className="ks-tool-desc">{tool.desc}</span>
                    </div>
                    <span className={`ks-count-pill ${live || mcpHub.running ? 'ok' : ''}`}>
                      {live ? '已暴露' : mcpHub.running ? '就绪' : '待启动'}
                    </span>
                  </div>
                );
              })}

              {extraRuntimeTools.length > 0 && (
                <div className="ks-row column">
                  <span className="ks-field-label">其他运行时工具（{extraRuntimeTools.length}）</span>
                  <div className="ks-chip-list">
                    {extraRuntimeTools.map((tool) => (
                      <span className="ks-chip mono" key={tool}>
                        {tool}
                      </span>
                    ))}
                  </div>
                </div>
              )}
            </div>
          </CollapseRegion>
        </div>
      </section>

      {/* 2. External MCP One-Click Importer & Live Probe */}
      <ExternalMcpImportSection
        searchQuery={searchQuery}
        onListMcpServers={onListMcpServers}
        onImportExternalMcp={onImportExternalMcp}
        onProbeMcpServer={onProbeMcpServer}
        onToggleMcpServer={onToggleMcpServer}
        onDeleteMcpServer={onDeleteMcpServer}
        onNotify={onNotify}
      />

      {/* 3. Custom External MCP Server Registry (collapsed unless configured or searching) */}
      <SettingsDisclosure
        title="自定义外部 MCP 服务器"
        subtitle="手动添加第三方 stdio / HTTP 服务或一键加入常用预设"
        badge={
          ext.externalMcpServers.length > 0 ? (
            <span className="ks-count-pill">{ext.externalMcpServers.length} 项</span>
          ) : undefined
        }
        actions={
          <button
            type="button"
            className="btn secondary xs"
            onClick={() => setAddingServer((v) => !v)}
          >
            <Plus size={12} strokeWidth={1.6} trigger="none" />
            <span>{addingServer ? '取消' : '添加服务器'}</span>
          </button>
        }
        defaultOpen={ext.externalMcpServers.length > 0}
        forceOpen={addingServer || externalMatch}
        highlighted={externalMatch}
      >
        <div className="ks-card">
          {ext.externalMcpServers.length === 0 ? (
            <div className="ks-row column">
              <span className="ks-row-desc">
                尚未注册外部 MCP 服务器。可一键添加常用开发工具，或点击右上角配置自定义服务：
              </span>
              <div className="ks-chip-list">
                {QUICK_ADD_PRESETS.map((preset) => (
                  <button
                    key={preset.name}
                    type="button"
                    className="btn secondary xs"
                    onClick={() => addServer(preset)}
                  >
                    <Plus size={11} strokeWidth={1.7} trigger="none" />
                    <span>{preset.name}</span>
                  </button>
                ))}
              </div>
            </div>
          ) : (
            ext.externalMcpServers.map((srv) => (
              <div className="ks-row" key={srv.id}>
                <div className="ks-engine-head-left">
                  <span className="ks-engine-tile">
                    <Plug size={15} strokeWidth={1.6} trigger="none" />
                  </span>
                  <div className="ks-row-copy">
                    <div className="ks-row-title-line">
                      <span className="ks-row-label">{srv.name}</span>
                      <span className="ks-count-pill mono">{srv.transport.toUpperCase()}</span>
                    </div>
                    <span className="ks-engine-cmd">
                      {srv.commandOrUrl}
                      {srv.args ? ` ${srv.args}` : ''}
                    </span>
                  </div>
                </div>
                <div className="ks-row-control">
                  <button
                    type="button"
                    role="switch"
                    aria-checked={srv.enabled}
                    aria-label={`启用 ${srv.name}`}
                    className={`ks-switch ${srv.enabled ? 'on' : ''}`}
                    onClick={() => toggleServer(srv.id)}
                  >
                    <span className="ks-switch-thumb" />
                  </button>
                  <button
                    type="button"
                    className="icon-btn sm danger"
                    aria-label={`移除 ${srv.name}`}
                    onClick={() => removeServer(srv.id, srv.name)}
                  >
                    <Trash size={13} strokeWidth={1.6} trigger="none" />
                  </button>
                </div>
              </div>
            ))
          )}

          <CollapseRegion open={addingServer}>
            <form className="ks-row column" onSubmit={handleSubmitServer}>
              <div className="ks-field-grid-2">
                <label className="ks-field-block">
                  <span className="ks-field-label">服务器名称</span>
                  <input
                    required
                    className="ks-input"
                    value={nameDraft}
                    onChange={(e) => setNameDraft(e.target.value)}
                    placeholder="例如 Linear / Figma / Postgres"
                  />
                </label>
                <div className="ks-field-block">
                  <span className="ks-field-label">传输方式</span>
                  <div className="ks-segmented" role="radiogroup" aria-label="MCP 传输方式">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={transportDraft === 'stdio'}
                      className={`ks-seg-btn ${transportDraft === 'stdio' ? 'active' : ''}`}
                      onClick={() => setTransportDraft('stdio')}
                    >
                      stdio 命令
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={transportDraft === 'http'}
                      className={`ks-seg-btn ${transportDraft === 'http' ? 'active' : ''}`}
                      onClick={() => setTransportDraft('http')}
                    >
                      HTTP / SSE
                    </button>
                  </div>
                </div>
              </div>

              <div className="ks-field-grid-2">
                <label className="ks-field-block">
                  <span className="ks-field-label">
                    {transportDraft === 'stdio' ? '启动命令' : '服务端 URL'}
                  </span>
                  <input
                    required
                    className="ks-input mono"
                    value={cmdDraft}
                    onChange={(e) => setCmdDraft(e.target.value)}
                    placeholder={transportDraft === 'stdio' ? 'npx' : 'http://127.0.0.1:3100/mcp'}
                  />
                </label>
                {transportDraft === 'stdio' && (
                  <label className="ks-field-block">
                    <span className="ks-field-label">参数（可选）</span>
                    <input
                      className="ks-input mono"
                      value={argsDraft}
                      onChange={(e) => setArgsDraft(e.target.value)}
                      placeholder="-y @upstash/context7-mcp"
                    />
                  </label>
                )}
              </div>

              <div className="ks-engine-panel-foot">
                <span className="ks-field-help">配置立即持久化，并在下次 ACP 会话初始化时生效。</span>
                <div className="ks-engine-panel-foot-right">
                  <button
                    type="button"
                    className="btn ghost sm"
                    onClick={() => setAddingServer(false)}
                  >
                    取消
                  </button>
                  <button type="submit" className="btn primary sm">
                    <Check size={13} strokeWidth={1.7} trigger="none" />
                    <span>保存服务器</span>
                  </button>
                </div>
              </div>
            </form>
          </CollapseRegion>
        </div>
      </SettingsDisclosure>
    </div>
  );
}

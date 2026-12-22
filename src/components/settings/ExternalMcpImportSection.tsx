import React, { useCallback, useEffect, useState } from 'react';
import {
  CircleAlert,
  CircleCheck,
  Import,
  LoaderCircle,
  Plug,
  Radio,
  Trash,
} from 'kubai-icons-react/line';
import { matchesSearchQuery, useExtSettings } from './extSettings';
import '../../styles/terminal-rules-orca.css';

export interface ExternalMcpProbeResult {
  id: string;
  ok: boolean;
  tools?: string[];
  latencyMs?: number;
  error?: string | null;
  probedAt?: string;
}

export interface ManagedExternalMcpServer {
  id: string;
  name: string;
  transport: 'stdio' | 'http';
  command?: string;
  args?: string[];
  url?: string;
  enabled: boolean;
  source?: string;
  lastProbeOk?: boolean | null;
  lastProbeTools?: string[];
  lastProbeLatencyMs?: number | null;
  lastProbeError?: string | null;
  updatedAt?: string;
}

export interface ExternalMcpImportResult {
  importedCount: number;
  skippedCount?: number;
  sources?: string[];
  servers: ManagedExternalMcpServer[];
  warnings?: string[];
}

export interface ExternalMcpImportSectionProps {
  searchQuery?: string;
  onListMcpServers?: () => Promise<ManagedExternalMcpServer[]>;
  onImportExternalMcp?: () => Promise<ExternalMcpImportResult>;
  onProbeMcpServer?: (id: string) => Promise<ExternalMcpProbeResult>;
  onToggleMcpServer?: (id: string, enabled: boolean) => Promise<void>;
  onDeleteMcpServer?: (id: string) => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function ExternalMcpImportSection({
  searchQuery = '',
  onListMcpServers,
  onImportExternalMcp,
  onProbeMcpServer,
  onToggleMcpServer,
  onDeleteMcpServer,
  onNotify,
}: ExternalMcpImportSectionProps) {
  const [ext, updateExt] = useExtSettings();
  const [mcpServers, setMcpServers] = useState<ManagedExternalMcpServer[]>([]);
  const [importingMcp, setImportingMcp] = useState(false);
  const [importSummary, setImportSummary] = useState<string | null>(null);
  const [probingIds, setProbingIds] = useState<Set<string>>(() => new Set());

  useEffect(() => {
    let cancelled = false;
    if (onListMcpServers) {
      void onListMcpServers()
        .then((list) => {
          if (!cancelled && Array.isArray(list)) setMcpServers(list);
        })
        .catch(() => {});
      return () => {
        cancelled = true;
      };
    }

    const mapped: ManagedExternalMcpServer[] = ext.externalMcpServers.map((s) => ({
      id: s.id,
      name: s.name,
      transport: s.transport,
      command: s.transport === 'stdio' ? s.commandOrUrl : undefined,
      args: s.transport === 'stdio' && s.args ? s.args.split(/\s+/).filter(Boolean) : [],
      url: s.transport === 'http' ? s.commandOrUrl : undefined,
      enabled: s.enabled,
      source: '本地配置',
      lastProbeOk: null,
      lastProbeTools: [],
    }));
    setMcpServers(mapped);
    return () => {
      cancelled = true;
    };
  }, [ext.externalMcpServers, onListMcpServers]);

  const handleImportExternalMcp = useCallback(async () => {
    if (importingMcp) return;
    setImportingMcp(true);
    setImportSummary(null);
    try {
      if (onImportExternalMcp) {
        const res = await onImportExternalMcp();
        if (Array.isArray(res.servers)) {
          setMcpServers(res.servers);
        }
        const sourceLabel =
          res.sources && res.sources.length > 0
            ? res.sources.join('、')
            : '~/.gemini & ~/.claude';
        const skipText = res.skippedCount ? ` · 跳过 ${res.skippedCount} 项已存在` : '';
        const summary = `已从 ${sourceLabel} 导入 ${res.importedCount} 个外部 MCP 服务${skipText}`;
        setImportSummary(summary);
        onNotify?.(summary, res.importedCount > 0 ? 'emerald' : 'amber');
      } else {
        const notice =
          '当前为独立预览模式，连接桌面内核后将自动扫描 ~/.gemini/config/mcp_config.json 与 ~/.claude.json 导入配置';
        setImportSummary(notice);
        onNotify?.(notice, 'amber');
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`导入外部 MCP 配置失败：${msg}`, 'amber');
    } finally {
      setImportingMcp(false);
    }
  }, [importingMcp, onImportExternalMcp, onNotify]);

  const handleProbeServer = useCallback(
    async (server: ManagedExternalMcpServer) => {
      setProbingIds((prev) => new Set(prev).add(server.id));
      try {
        if (onProbeMcpServer) {
          const result = await onProbeMcpServer(server.id);
          setMcpServers((prev) =>
            prev.map((s) =>
              s.id === server.id
                ? {
                    ...s,
                    lastProbeOk: result.ok,
                    lastProbeTools: result.tools ?? [],
                    lastProbeLatencyMs: result.latencyMs ?? null,
                    lastProbeError: result.error ?? null,
                  }
                : s,
            ),
          );
          if (result.ok) {
            onNotify?.(
              `「${server.name}」探测正常（${result.tools?.length ?? 0} 个工具）`,
              'emerald',
            );
          } else {
            onNotify?.(
              `「${server.name}」探测失败：${result.error || '握手超时'}`,
              'amber',
            );
          }
        } else {
          setMcpServers((prev) =>
            prev.map((s) =>
              s.id === server.id
                ? {
                    ...s,
                    lastProbeOk: false,
                    lastProbeError: '需在 Tauri 桌面内核运行时执行真实 stdio/HTTP JSON-RPC 探测',
                  }
                : s,
            ),
          );
          onNotify?.('需在桌面内核运行时执行真实 MCP 探测', 'amber');
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        setMcpServers((prev) =>
          prev.map((s) =>
            s.id === server.id ? { ...s, lastProbeOk: false, lastProbeError: msg } : s,
          ),
        );
        onNotify?.(`探测「${server.name}」失败：${msg}`, 'amber');
      } finally {
        setProbingIds((prev) => {
          const next = new Set(prev);
          next.delete(server.id);
          return next;
        });
      }
    },
    [onNotify, onProbeMcpServer],
  );

  const handleProbeAll = useCallback(async () => {
    const enabledServers = mcpServers.filter((s) => s.enabled);
    for (const srv of enabledServers) {
      await handleProbeServer(srv);
    }
  }, [handleProbeServer, mcpServers]);

  const handleToggleMcp = useCallback(
    async (server: ManagedExternalMcpServer) => {
      const nextEnabled = !server.enabled;
      setMcpServers((prev) =>
        prev.map((s) => (s.id === server.id ? { ...s, enabled: nextEnabled } : s)),
      );
      if (onToggleMcpServer) {
        try {
          await onToggleMcpServer(server.id, nextEnabled);
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          onNotify?.(`切换 MCP 启用状态失败：${msg}`, 'amber');
          setMcpServers((prev) =>
            prev.map((s) => (s.id === server.id ? { ...s, enabled: server.enabled } : s)),
          );
        }
      } else {
        updateExt((prev) => ({
          ...prev,
          externalMcpServers: prev.externalMcpServers.map((s) =>
            s.id === server.id ? { ...s, enabled: nextEnabled } : s,
          ),
        }));
      }
    },
    [onNotify, onToggleMcpServer, updateExt],
  );

  const handleDeleteMcp = useCallback(
    async (server: ManagedExternalMcpServer) => {
      try {
        if (onDeleteMcpServer) {
          await onDeleteMcpServer(server.id);
        } else {
          updateExt((prev) => ({
            ...prev,
            externalMcpServers: prev.externalMcpServers.filter((s) => s.id !== server.id),
          }));
        }
        setMcpServers((prev) => prev.filter((s) => s.id !== server.id));
        onNotify?.(`已移除外部 MCP「${server.name}」`, 'emerald');
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`移除 MCP 服务器失败：${msg}`, 'amber');
      }
    },
    [onDeleteMcpServer, onNotify, updateExt],
  );

  const mcpImportSearchMatch = matchesSearchQuery(
    searchQuery,
    'mcp import gemini claude 外部 导入 探测 probe stdio http',
  );

  return (
    <section className="ks-section">
      <div className="ks-section-head">
        <div className="ks-section-head-copy">
          <div className="ks-section-title-row">
            <h3 className="ks-section-title">外部 MCP 配置导入与实时探测</h3>
            <span className="ks-count-pill">{mcpServers.length} 个服务</span>
          </div>
          <p className="ks-section-sub">
            直接复用本机已有 Claude Code 与 Gemini CLI 的外部 MCP 工具链，并支持实时 JSON-RPC 连通性探测
          </p>
        </div>
      </div>

      <div className={`ks-card ${mcpImportSearchMatch ? 'search-match' : ''}`}>
        <div className="prm-import-strip">
          <div className="prm-import-copy">
            <span className="prm-import-icon">
              <Import size={16} strokeWidth={1.7} trigger="none" />
            </span>
            <div className="ks-row-copy">
              <span className="ks-row-label">从已有本地 CLI 配置同步 MCP 服务器</span>
              <span className="ks-row-desc">
                安全读取 <code className="mono">~/.gemini/config/mcp_config.json</code> 与{' '}
                <code className="mono">~/.claude.json</code>，自动去重且绝不打印或泄露密钥环境变量。
              </span>
            </div>
          </div>

          <div className="prm-import-actions">
            <button
              type="button"
              className="btn primary sm"
              disabled={importingMcp}
              onClick={() => void handleImportExternalMcp()}
            >
              {importingMcp ? (
                <LoaderCircle size={13} strokeWidth={1.8} className="prm-spin" trigger="none" />
              ) : (
                <Import size={13} strokeWidth={1.7} trigger="none" />
              )}
              <span>
                {importingMcp ? '正在导入…' : '一键导入 ~/.gemini & ~/.claude MCP 配置'}
              </span>
            </button>

            {mcpServers.length > 0 && (
              <button
                type="button"
                className="btn secondary sm"
                disabled={probingIds.size > 0}
                onClick={() => void handleProbeAll()}
                title="依次向已启用的外部 MCP 服务发起 initialize + tools/list 探测"
              >
                <Radio size={12} strokeWidth={1.7} trigger="none" />
                <span>探测全部</span>
              </button>
            )}
          </div>
        </div>

        {importSummary && (
          <div className="prm-import-banner" role="status">
            <span>{importSummary}</span>
          </div>
        )}

        {mcpServers.length === 0 ? (
          <div className="prm-rule-empty">
            尚未导入外部 MCP 服务器。点击上方「一键导入 ~/.gemini &amp; ~/.claude MCP 配置」快速同步。
          </div>
        ) : (
          mcpServers.map((srv) => {
            const probing = probingIds.has(srv.id);
            const cmdDisplay =
              srv.transport === 'http'
                ? srv.url || ''
                : [srv.command || '', ...(srv.args ?? [])].filter(Boolean).join(' ');
            const toolCount = srv.lastProbeTools?.length ?? 0;

            return (
              <div className="prm-mcp-row" key={srv.id}>
                <div className="prm-mcp-ident">
                  <span className="ks-engine-tile">
                    <Plug size={15} strokeWidth={1.6} trigger="none" />
                  </span>
                  <div className="prm-mcp-copy">
                    <div className="prm-mcp-title-line">
                      <span className="prm-mcp-name">{srv.name}</span>
                      <span className="ks-count-pill mono">{srv.transport.toUpperCase()}</span>
                      {srv.source && <span className="ks-count-pill mono">{srv.source}</span>}

                      {probing ? (
                        <span className="prm-probe-badge probing">
                          <LoaderCircle
                            size={10}
                            strokeWidth={2}
                            className="prm-spin"
                            trigger="none"
                          />
                          <span>探测中…</span>
                        </span>
                      ) : srv.lastProbeOk === true ? (
                        <span className="prm-probe-badge ok">
                          <CircleCheck size={11} strokeWidth={1.9} trigger="none" />
                          <span>
                            在线 · {toolCount} 个工具
                            {srv.lastProbeLatencyMs != null ? ` · ${srv.lastProbeLatencyMs}ms` : ''}
                          </span>
                        </span>
                      ) : srv.lastProbeOk === false ? (
                        <span
                          className="prm-probe-badge fail"
                          title={srv.lastProbeError || '探测失败'}
                        >
                          <CircleAlert size={11} strokeWidth={1.9} trigger="none" />
                          <span>探测失败</span>
                        </span>
                      ) : (
                        <span className="prm-probe-badge">未探测</span>
                      )}
                    </div>

                    {cmdDisplay && (
                      <span className="prm-mcp-cmd" title={cmdDisplay}>
                        {cmdDisplay}
                      </span>
                    )}

                    {srv.lastProbeOk === false && srv.lastProbeError && (
                      <span className="prm-mcp-err">{srv.lastProbeError}</span>
                    )}

                    {srv.lastProbeOk === true && srv.lastProbeTools && srv.lastProbeTools.length > 0 && (
                      <div className="prm-mcp-tools">
                        {srv.lastProbeTools.slice(0, 5).map((tool) => (
                          <span className="prm-mcp-tool-chip" key={tool}>
                            {tool}
                          </span>
                        ))}
                        {srv.lastProbeTools.length > 5 && (
                          <span className="prm-mcp-tool-chip">
                            +{srv.lastProbeTools.length - 5}
                          </span>
                        )}
                      </div>
                    )}
                  </div>
                </div>

                <div className="prm-mcp-controls">
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={probing}
                    onClick={() => void handleProbeServer(srv)}
                    title={`实时探测 ${srv.name}`}
                  >
                    <Radio size={11} strokeWidth={1.7} trigger="none" />
                    <span>探测</span>
                  </button>

                  <button
                    type="button"
                    role="switch"
                    aria-checked={srv.enabled}
                    aria-label={`启用 ${srv.name}`}
                    className={`ks-switch ${srv.enabled ? 'on' : ''}`}
                    onClick={() => void handleToggleMcp(srv)}
                  >
                    <span className="ks-switch-thumb" />
                  </button>

                  <button
                    type="button"
                    className="icon-btn sm danger"
                    onClick={() => void handleDeleteMcp(srv)}
                    aria-label={`移除 ${srv.name}`}
                    title={`移除 ${srv.name}`}
                  >
                    <Trash size={13} strokeWidth={1.6} trigger="none" />
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>
    </section>
  );
}

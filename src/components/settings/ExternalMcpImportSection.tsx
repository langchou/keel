import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  Check,
  CircleAlert,
  CircleCheck,
  Copy,
  Import,
  LoaderCircle,
  Plug,
  Plus,
  Radio,
  Trash,
} from 'lucide-react';
import { useImeGuard } from '../../lib/ime';
import type { McpHubInfo } from '../../types/ipc';
import { CollapseRegion } from '../motion/CollapseRegion';
import { matchesSearchQuery } from './extSettings';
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

export interface UpsertExternalMcpPayload {
  name: string;
  transport: 'stdio' | 'http';
  command?: string;
  args?: string[];
  url?: string;
  enabled: boolean;
}

export interface ExternalMcpImportResult {
  importedCount: number;
  skippedCount?: number;
  sources?: string[];
  servers: ManagedExternalMcpServer[];
  warnings?: string[];
}

export interface ExternalMcpImportSectionProps {
  mcpHub?: McpHubInfo;
  searchQuery?: string;
  onListMcpServers?: () => Promise<ManagedExternalMcpServer[]>;
  onImportExternalMcp?: () => Promise<ExternalMcpImportResult>;
  onUpsertMcpServer?: (payload: UpsertExternalMcpPayload) => Promise<ManagedExternalMcpServer>;
  onProbeMcpServer?: (id: string) => Promise<ExternalMcpProbeResult>;
  onToggleMcpServer?: (id: string, enabled: boolean) => Promise<void>;
  onDeleteMcpServer?: (id: string) => Promise<void>;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

const QUICK_ADD_PRESETS: ReadonlyArray<{
  name: string;
  transport: 'stdio';
  command: string;
  args: string[];
}> = [
  {
    name: 'Context7 文档检索',
    transport: 'stdio',
    command: 'npx',
    args: ['-y', '@upstash/context7-mcp'],
  },
  {
    name: 'GitHub MCP',
    transport: 'stdio',
    command: 'npx',
    args: ['-y', '@modelcontextprotocol/server-github'],
  },
  {
    name: 'Playwright 浏览器测试',
    transport: 'stdio',
    command: 'npx',
    args: ['-y', '@playwright/mcp@latest'],
  },
];

function parseShellArgs(raw: string): string[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  const matches = trimmed.match(/(?:[^\s"']+|"[^"]*"|'[^']*')+/g) ?? [];
  return matches.map((tok) => tok.replace(/^(['"])(.*)\1$/, '$2'));
}

export function ExternalMcpImportSection({
  mcpHub,
  searchQuery = '',
  onListMcpServers,
  onImportExternalMcp,
  onUpsertMcpServer,
  onProbeMcpServer,
  onToggleMcpServer,
  onDeleteMcpServer,
  onNotify,
}: ExternalMcpImportSectionProps) {
  const [mcpServers, setMcpServers] = useState<ManagedExternalMcpServer[]>([]);
  const [importingMcp, setImportingMcp] = useState(false);
  const [importSummary, setImportSummary] = useState<string | null>(null);
  const [probingIds, setProbingIds] = useState<Set<string>>(() => new Set());
  const [togglingIds, setTogglingIds] = useState<Set<string>>(() => new Set());
  const togglingIdsRef = useRef<Set<string>>(new Set());
  const [deletingIds, setDeletingIds] = useState<Set<string>>(() => new Set());
  const deletingIdsRef = useRef<Set<string>>(new Set());

  // Collapsible manual add form (writes to authoritative SQLite external_mcp_servers table)
  const manualIme = useImeGuard();
  const savingServerRef = useRef(false);
  const [addingServer, setAddingServer] = useState(false);
  const [savingServer, setSavingServer] = useState(false);
  const [nameDraft, setNameDraft] = useState('');
  const [transportDraft, setTransportDraft] = useState<'stdio' | 'http'>('stdio');
  const [cmdDraft, setCmdDraft] = useState('');
  const [argsDraft, setArgsDraft] = useState('');

  useEffect(() => {
    let cancelled = false;
    if (!onListMcpServers) return;
    void onListMcpServers()
      .then((list) => {
        if (!cancelled && Array.isArray(list)) setMcpServers(list);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [onListMcpServers]);

  const copyHubUrl = () => {
    if (!mcpHub?.url) return;
    navigator.clipboard?.writeText(mcpHub.url).catch(() => {});
    onNotify?.('已复制 MCP Hub 端点地址', 'emerald');
  };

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
        const summary = `已从 ${sourceLabel} 导入 ${res.importedCount} 个服务${skipText}`;
        setImportSummary(summary);
        onNotify?.(summary, res.importedCount > 0 ? 'emerald' : 'amber');
      } else {
        const notice = '连接桌面内核后可扫描 ~/.gemini 与 ~/.claude 自动导入配置';
        setImportSummary(notice);
        onNotify?.(notice, 'amber');
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      onNotify?.(`导入外部 MCP 失败：${msg}`, 'amber');
    } finally {
      setImportingMcp(false);
    }
  }, [importingMcp, onImportExternalMcp, onNotify]);

  const handleUpsertServer = useCallback(
    async (payload: UpsertExternalMcpPayload): Promise<boolean> => {
      if (savingServerRef.current) return false;
      const cleanName = payload.name.trim();
      if (!cleanName) return false;
      const duplicate = mcpServers.some(
        (s) => s.name.trim().toLowerCase() === cleanName.toLowerCase(),
      );
      if (duplicate) {
        onNotify?.(`外部 MCP「${cleanName}」已存在`, 'amber');
        return false;
      }

      savingServerRef.current = true;
      setSavingServer(true);
      try {
        let created: ManagedExternalMcpServer;
        if (onUpsertMcpServer) {
          created = await onUpsertMcpServer({ ...payload, name: cleanName });
        } else {
          created = {
            id: `mcp-${Date.now().toString(36)}`,
            name: cleanName,
            transport: payload.transport,
            command: payload.command,
            args: payload.args ?? [],
            url: payload.url,
            enabled: payload.enabled,
            lastProbeOk: null,
            lastProbeTools: [],
          };
        }
        setMcpServers((prev) => {
          const exists = prev.some((s) => s.id === created.id);
          return exists ? prev.map((s) => (s.id === created.id ? created : s)) : [...prev, created];
        });
        onNotify?.(`已添加外部 MCP「${created.name}」`, 'emerald');
        return true;
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`添加外部 MCP 失败：${msg}`, 'amber');
        return false;
      } finally {
        savingServerRef.current = false;
        setSavingServer(false);
      }
    },
    [mcpServers, onNotify, onUpsertMcpServer],
  );

  const handleSubmitManualServer = async (e: React.FormEvent) => {
    e.preventDefault();
    if (manualIme.isComposingOrRecent()) return;
    const name = nameDraft.trim();
    const target = cmdDraft.trim();
    if (!name || !target) return;

    let ok = false;
    if (transportDraft === 'http') {
      let validUrl = false;
      try {
        const parsed = new URL(target);
        validUrl = (parsed.protocol === 'http:' || parsed.protocol === 'https:') && Boolean(parsed.hostname);
      } catch {
        validUrl = false;
      }
      if (!validUrl) {
        onNotify?.('请输入有效的 http:// 或 https:// MCP 端点 URL', 'amber');
        return;
      }
      ok = await handleUpsertServer({
        name,
        transport: 'http',
        url: target,
        enabled: true,
      });
    } else {
      let command = target;
      let args = parseShellArgs(argsDraft);
      if (args.length === 0 && /\s/.test(target)) {
        const parts = parseShellArgs(target);
        if (parts.length > 0) {
          command = parts[0];
          args = parts.slice(1);
        }
      }
      ok = await handleUpsertServer({
        name,
        transport: 'stdio',
        command,
        args,
        enabled: true,
      });
    }

    if (ok) {
      setNameDraft('');
      setCmdDraft('');
      setArgsDraft('');
      setAddingServer(false);
    }
  };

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
    await Promise.allSettled(enabledServers.map((srv) => handleProbeServer(srv)));
  }, [handleProbeServer, mcpServers]);

  const handleToggleMcp = useCallback(
    async (server: ManagedExternalMcpServer) => {
      if (togglingIdsRef.current.has(server.id) || deletingIdsRef.current.has(server.id)) {
        return;
      }
      togglingIdsRef.current.add(server.id);
      setTogglingIds((prev) => new Set(prev).add(server.id));

      const prevEnabled = server.enabled;
      const nextEnabled = !prevEnabled;
      setMcpServers((prev) =>
        prev.map((s) => (s.id === server.id ? { ...s, enabled: nextEnabled } : s)),
      );
      try {
        if (onToggleMcpServer) {
          await onToggleMcpServer(server.id, nextEnabled);
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`切换 MCP 状态失败：${msg}`, 'amber');
        setMcpServers((prev) =>
          prev.map((s) => (s.id === server.id ? { ...s, enabled: prevEnabled } : s)),
        );
      } finally {
        togglingIdsRef.current.delete(server.id);
        setTogglingIds((prev) => {
          const next = new Set(prev);
          next.delete(server.id);
          return next;
        });
      }
    },
    [onNotify, onToggleMcpServer],
  );

  const handleDeleteMcp = useCallback(
    async (server: ManagedExternalMcpServer) => {
      if (deletingIdsRef.current.has(server.id)) return;
      deletingIdsRef.current.add(server.id);
      setDeletingIds((prev) => new Set(prev).add(server.id));
      try {
        if (onDeleteMcpServer) {
          await onDeleteMcpServer(server.id);
        }
        setMcpServers((prev) => prev.filter((s) => s.id !== server.id));
        onNotify?.(`已移除外部 MCP「${server.name}」`, 'emerald');
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        onNotify?.(`移除 MCP 失败：${msg}`, 'amber');
      } finally {
        deletingIdsRef.current.delete(server.id);
        setDeletingIds((prev) => {
          const next = new Set(prev);
          next.delete(server.id);
          return next;
        });
      }
    },
    [onDeleteMcpServer, onNotify],
  );

  const mcpSearchMatch = matchesSearchQuery(
    searchQuery,
    'mcp hub 协同 总线 端口 port import gemini claude 外部 导入 探测 probe stdio http context7 github playwright 手动添加',
    ...mcpServers.map((s) => s.name),
  );

  const existingNamesLower = new Set(mcpServers.map((s) => s.name.trim().toLowerCase()));

  return (
    <section className="ks-section">
      <div className="ks-section-head">
        <div className="ks-section-head-copy">
          <div className="ks-section-title-row">
            <h3 className="ks-section-title">外部 MCP 服务器</h3>
            <span className="ks-count-pill">{mcpServers.length} 个服务</span>
          </div>
        </div>

        {/* Compact MCP Hub endpoint capsule */}
        {mcpHub && (
          <button
            type="button"
            className={`ks-hub-capsule ${mcpHub.running ? 'ok' : 'warn'}`}
            onClick={copyHubUrl}
            disabled={!mcpHub.url}
            title={mcpHub.url ? `点击复制内置 MCP Hub 地址：${mcpHub.url}` : '内置 MCP Hub 状态'}
          >
            <span className={`ks-nav-dot ${mcpHub.running ? 'ok' : 'warn'}`} aria-hidden="true" />
            <span className="mono">
              {mcpHub.port > 0 ? `Hub 127.0.0.1:${mcpHub.port}` : mcpHub.running ? 'Hub 运行中' : 'Hub 未启动'}
            </span>
            {mcpHub.url && <Copy size={11} strokeWidth={1.6} />}
          </button>
        )}
      </div>

      <div className={`ks-card ${mcpSearchMatch ? 'search-match' : ''}`}>
        <div className="prm-import-strip">
          <div className="prm-import-copy">
            <span className="prm-import-icon">
              <Import size={16} strokeWidth={1.7} />
            </span>
            <div className="ks-row-copy">
              <span className="ks-row-label">导入或添加外部 MCP 工具链</span>
              <span className="ks-row-desc">
                支持从 ~/.gemini 与 ~/.claude 同步，或直接添加至会话注入表。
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
                <LoaderCircle size={13} strokeWidth={1.8} className="prm-spin" />
              ) : (
                <Import size={13} strokeWidth={1.7} />
              )}
              <span>{importingMcp ? '导入中…' : '一键导入 CLI 配置'}</span>
            </button>

            <button
              type="button"
              className="btn secondary sm"
              onClick={() => setAddingServer((v) => !v)}
            >
              <Plus size={13} strokeWidth={1.7} />
              <span>{addingServer ? '取消添加' : '手动添加'}</span>
            </button>

            {mcpServers.length > 0 && (
              <button
                type="button"
                className="btn ghost sm"
                disabled={probingIds.size > 0}
                onClick={() => void handleProbeAll()}
                title="探测全部已启用的外部 MCP 服务"
              >
                <Radio size={12} strokeWidth={1.7} />
                <span>探测全部</span>
              </button>
            )}
          </div>
        </div>

        {/* Quick presets writing directly into authoritative external_mcp_servers */}
        <div className="prm-preset-strip">
          <div className="prm-preset-copy">
            <span className="ks-row-label">常用 MCP 预设</span>
            <span className="ks-row-desc">点击即写入外部 MCP 注册表并在下次会话自动注入。</span>
          </div>
          <div className="prm-preset-chips">
            {QUICK_ADD_PRESETS.map((preset) => {
              const added = existingNamesLower.has(preset.name.toLowerCase());
              return (
                <button
                  key={preset.name}
                  type="button"
                  disabled={added || savingServer}
                  className={`prm-preset-chip ${added ? 'added' : ''}`}
                  onClick={() =>
                    void handleUpsertServer({
                      name: preset.name,
                      transport: preset.transport,
                      command: preset.command,
                      args: preset.args,
                      enabled: true,
                    })
                  }
                >
                  {added ? <Check size={11} strokeWidth={2} /> : <Plus size={11} strokeWidth={1.8} />}
                  <span>{preset.name}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Collapsible manual add form */}
        <CollapseRegion open={addingServer}>
          <form className="prm-form-box" onSubmit={(e) => void handleSubmitManualServer(e)}>
            <div className="ks-field-grid-2">
              <label className="ks-field-block">
                <span className="ks-field-label">服务器名称</span>
                <input
                  required
                  className="ks-input"
                  value={nameDraft}
                  onChange={(e) => setNameDraft(e.target.value)}
                  placeholder="例如 Linear / Figma / Postgres"
                  {...manualIme.compositionProps}
                  onKeyDown={manualIme.handleImeKeyDown}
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
                  {...manualIme.compositionProps}
                  onKeyDown={manualIme.handleImeKeyDown}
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
                    {...manualIme.compositionProps}
                    onKeyDown={manualIme.handleImeKeyDown}
                  />
                </label>
              )}
            </div>

            <div className="ks-engine-panel-foot">
              <span className="ks-field-help">保存后立即写入外部 MCP 表，可直接在下方探测连通性。</span>
              <div className="ks-engine-panel-foot-right">
                <button
                  type="button"
                  className="btn ghost sm"
                  onClick={() => setAddingServer(false)}
                >
                  取消
                </button>
                <button
                  type="submit"
                  className="btn primary sm"
                  disabled={savingServer || !nameDraft.trim() || !cmdDraft.trim()}
                >
                  <Check size={13} strokeWidth={1.7} />
                  <span>{savingServer ? '保存中…' : '保存服务器'}</span>
                </button>
              </div>
            </div>
          </form>
        </CollapseRegion>

        {importSummary && (
          <div className="prm-import-banner" role="status">
            <span>{importSummary}</span>
          </div>
        )}

        {mcpServers.length === 0 ? (
          <div className="prm-rule-empty">
            尚未配置外部 MCP 服务器，可点击上方预设、手动添加或一键导入。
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
                    <Plug size={15} strokeWidth={1.6} />
                  </span>
                  <div className="prm-mcp-copy">
                    <div className="prm-mcp-title-line">
                      <span className="prm-mcp-name">{srv.name}</span>
                      <span className="ks-count-pill mono">{srv.transport.toUpperCase()}</span>

                      {probing ? (
                        <span className="prm-probe-badge probing">
                          <LoaderCircle size={10} strokeWidth={2} className="prm-spin" />
                          <span>探测中…</span>
                        </span>
                      ) : srv.lastProbeOk === true ? (
                        <span className="prm-probe-badge ok">
                          <CircleCheck size={11} strokeWidth={1.9} />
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
                          <CircleAlert size={11} strokeWidth={1.9} />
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

                    {srv.lastProbeOk === true &&
                      srv.lastProbeTools &&
                      srv.lastProbeTools.length > 0 && (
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
                    <Radio size={11} strokeWidth={1.7} />
                    <span>探测</span>
                  </button>

                  <button
                    type="button"
                    role="switch"
                    aria-checked={srv.enabled}
                    aria-label={`启用 ${srv.name}`}
                    disabled={togglingIds.has(srv.id) || deletingIds.has(srv.id)}
                    className={`ks-switch ${srv.enabled ? 'on' : ''}`}
                    onClick={() => void handleToggleMcp(srv)}
                  >
                    <span className="ks-switch-thumb" />
                  </button>

                  <button
                    type="button"
                    className="icon-btn sm danger"
                    disabled={deletingIds.has(srv.id)}
                    onClick={() => void handleDeleteMcp(srv)}
                    aria-label={`移除 ${srv.name}`}
                    title={`移除 ${srv.name}`}
                  >
                    <Trash size={13} strokeWidth={1.6} />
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

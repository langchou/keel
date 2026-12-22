import React, { useState } from 'react';
import {
  Bug,
  ChevronDown,
  ChevronUp,
  CircleAlert,
  CircleCheck,
  Copy,
  Inspect,
  LoaderCircle,
  Radio,
  Rocket,
  Terminal,
} from 'kubai-icons-react/line';
import type { AppSettings, McpHubInfo, RuntimeDiagnostics } from '../../types/ipc';
import { CollapseRegion } from '../motion/CollapseRegion';

export interface DiagnosticsSectionProps {
  settings: AppSettings;
  mcpHub: McpHubInfo;
  diagnostics: RuntimeDiagnostics | null;
  launchingSelfDebug: boolean;
  launchBanner: { text: string; tone: 'ok' | 'warn' } | null;
  devtoolsShortcut: string;
  onLaunchSelfDebug: () => Promise<void>;
  onToggleDevtools: () => Promise<void>;
  onOpenSelfModPanel?: () => void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

function formatDiagTime(iso: string): string {
  const m = /T(\d{2}:\d{2}:\d{2}(?:\.\d{1,3})?)/.exec(iso);
  if (m) return m[1];
  return iso.slice(0, 12);
}

function normalizeLogLevelClass(level: string): string {
  const lower = level.toLowerCase();
  if (lower === 'error' || lower === 'warn' || lower === 'info' || lower === 'debug' || lower === 'trace') {
    return lower;
  }
  return 'info';
}

export function DiagnosticsSection({
  settings,
  mcpHub,
  diagnostics,
  launchingSelfDebug,
  launchBanner,
  devtoolsShortcut,
  onLaunchSelfDebug,
  onToggleDevtools,
  onOpenSelfModPanel,
  onNotify,
}: DiagnosticsSectionProps) {
  const [sessionsOpen, setSessionsOpen] = useState(true);
  const [logsOpen, setLogsOpen] = useState(true);

  const activeSessionCount =
    (diagnostics?.acpSessions.length ?? 0) + (diagnostics?.ptySessions.length ?? 0);

  return (
    <div className="settings-pane-stack">
      {/* Self-Bootstrap Sandbox & Actions */}
      <div className="setting-group">
        <div className="setting-group-head">
          <div className="setting-group-title">自举调试沙箱</div>
        </div>
        <div className="studio-card diag-card">
          <div className="diag-head-row">
            <div className="diag-head-ident">
              <span className="agent-plate">
                <Bug size={15} strokeWidth={1.6} trigger="none" />
              </span>
              <div className="diag-head-copy">
                <div className="diag-head-title-line">
                  <span className="setting-row-label">Keel 自举调试沙箱</span>
                  <span className="kbd">PID {diagnostics?.pid || '—'}</span>
                </div>
                <span className="diag-head-sub">
                  自动分配 5174+ 端口、独立 ~/.keel-debug 数据目录与独立 Cargo target，避免与主实例冲突。
                </span>
              </div>
            </div>
          </div>

          <div className="diag-actions-bar">
            <button
              type="button"
              className="btn primary sm"
              disabled={launchingSelfDebug}
              onClick={() => void onLaunchSelfDebug()}
            >
              {launchingSelfDebug ? (
                <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
              ) : (
                <Rocket size={13} strokeWidth={1.6} trigger="none" />
              )}
              <span>{launchingSelfDebug ? '启动中…' : '启动隔离自举实例'}</span>
            </button>

            <button
              type="button"
              className="btn secondary sm"
              onClick={() => void onToggleDevtools()}
            >
              <Inspect size={13} strokeWidth={1.6} trigger="none" />
              <span>打开 DevTools</span>
              <kbd className="kbd">{devtoolsShortcut}</kbd>
            </button>

            {onOpenSelfModPanel && (
              <button
                type="button"
                className="btn secondary sm"
                onClick={onOpenSelfModPanel}
              >
                <Bug size={13} strokeWidth={1.6} trigger="none" />
                <span>右栏实时调试</span>
              </button>
            )}
          </div>

          {launchBanner && (
            <div className={`diag-launch-banner ${launchBanner.tone}`}>
              {launchBanner.tone === 'ok' ? (
                <CircleCheck size={14} strokeWidth={1.6} trigger="none" />
              ) : (
                <CircleAlert size={14} strokeWidth={1.6} trigger="none" />
              )}
              <span>{launchBanner.text}</span>
            </div>
          )}
        </div>
      </div>

      {/* Runtime Environment Snapshot */}
      <div className="setting-group">
        <div className="setting-group-head">
          <div className="setting-group-title">运行环境快照</div>
        </div>
        <div className="studio-card">
          <div className="diag-meta-grid">
            <div className="diag-stat">
              <span className="diag-stat-label">实例角色</span>
              <span className="diag-stat-value">
                {diagnostics?.instanceLabel ? diagnostics.instanceLabel : '主实例 (Primary)'}
              </span>
            </div>
            <div className="diag-stat">
              <span className="diag-stat-label">进程 PID</span>
              <span className="diag-stat-value">{diagnostics?.pid || 'browser-dev'}</span>
            </div>
            <div className="diag-stat">
              <span className="diag-stat-label">活跃 ACP / PTY</span>
              <span className="diag-stat-value">
                {diagnostics
                  ? `${diagnostics.acpSessions.length} ACP · ${diagnostics.ptySessions.length} PTY`
                  : '—'}
              </span>
            </div>
            <div className="diag-stat">
              <span className="diag-stat-label">MCP Hub URL</span>
              <span className="diag-stat-value" title={diagnostics?.mcpHub.url ?? mcpHub.url}>
                {diagnostics?.mcpHub.url || mcpHub.url || '—'}
              </span>
            </div>
            <div className="diag-stat">
              <span className="diag-stat-label">前端开发地址</span>
              <span className="diag-stat-value" title={diagnostics?.devUrl ?? '生产静态资源'}>
                {diagnostics?.devUrl ?? '生产静态资源'}
              </span>
            </div>
            <div className="diag-stat">
              <span className="diag-stat-label">内核日志缓冲</span>
              <span className="diag-stat-value">
                {diagnostics ? `${diagnostics.recentLogs.length} / 200 条` : '—'}
              </span>
            </div>
            <div className="diag-stat wide">
              <span className="diag-stat-label">数据目录 (KEEL_DATA_DIR)</span>
              <div className="diag-stat-value-row">
                <span
                  className="diag-stat-value"
                  title={
                    diagnostics
                      ? `${diagnostics.dataDir} (DB: ${diagnostics.dbPath})`
                      : settings.dataDir
                  }
                >
                  {diagnostics?.dataDir ?? settings.dataDir}
                </span>
                <button
                  type="button"
                  className="icon-btn sm"
                  title="复制数据目录路径"
                  aria-label="复制数据目录路径"
                  onClick={() => {
                    const p = diagnostics?.dataDir ?? settings.dataDir;
                    navigator.clipboard?.writeText(p).catch(() => {});
                    onNotify?.('已复制数据目录路径', 'emerald');
                  }}
                >
                  <Copy size={12} strokeWidth={1.6} />
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>

      {/* Sessions Table & Rust Kernel Logs */}
      <div className="setting-group">
        <div className="setting-group-head">
          <div className="setting-group-title">活跃子进程与内核日志</div>
        </div>
        <div className="studio-card diag-card">
          {/* Active ACP & PTY Sessions Table */}
          <div className="diag-collapsible">
            <button
              type="button"
              className="diag-collapsible-head"
              aria-expanded={sessionsOpen}
              onClick={() => setSessionsOpen((v) => !v)}
            >
              <span className="diag-collapsible-left">
                <Terminal size={13} strokeWidth={1.6} trigger="none" />
                <span>活跃 ACP / PTY 会话表</span>
                <span className="tag mono">{activeSessionCount}</span>
              </span>
              {sessionsOpen ? (
                <ChevronUp size={14} strokeWidth={1.6} trigger="none" />
              ) : (
                <ChevronDown size={14} strokeWidth={1.6} trigger="none" />
              )}
            </button>

            <CollapseRegion open={sessionsOpen}>
              <div className="diag-collapsible-body">
                {!diagnostics ||
                (diagnostics.acpSessions.length === 0 && diagnostics.ptySessions.length === 0) ? (
                  <div className="diag-empty">当前无活跃 ACP 或 PTY 子进程会话。</div>
                ) : (
                  <div className="diag-sessions-wrap">
                    <table className="diag-sessions-table">
                      <thead>
                        <tr>
                          <th>类型</th>
                          <th>标识</th>
                          <th>引擎 / Shell</th>
                          <th>状态</th>
                          <th>工作目录</th>
                        </tr>
                      </thead>
                      <tbody>
                        {diagnostics.acpSessions.map((s) => (
                          <tr key={`acp-${s.sessionId}`}>
                            <td>ACP</td>
                            <td title={s.sessionId}>{s.sessionId}</td>
                            <td>{s.engine}</td>
                            <td>
                              {s.status}
                              {s.pid ? ` (PID ${s.pid})` : ''}
                            </td>
                            <td title={s.cwd}>{s.cwd}</td>
                          </tr>
                        ))}
                        {diagnostics.ptySessions.map((p) => (
                          <tr key={`pty-${p.sessionKey}`}>
                            <td>PTY</td>
                            <td title={p.sessionKey}>{p.sessionKey}</td>
                            <td>{p.shell}</td>
                            <td>{p.alive ? 'alive' : 'exited'}</td>
                            <td title={p.cwd}>{p.cwd}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}
              </div>
            </CollapseRegion>
          </div>

          {/* Live Rust Kernel & Protocol Tracing Log Console */}
          <div className="diag-collapsible">
            <button
              type="button"
              className="diag-collapsible-head"
              aria-expanded={logsOpen}
              onClick={() => setLogsOpen((v) => !v)}
            >
              <span className="diag-collapsible-left">
                <Radio size={13} strokeWidth={1.6} trigger="none" />
                <span>Rust 内核与协议日志</span>
                <span className="tag mono">{diagnostics?.recentLogs.length ?? 0} 条</span>
              </span>
              {logsOpen ? (
                <ChevronUp size={14} strokeWidth={1.6} trigger="none" />
              ) : (
                <ChevronDown size={14} strokeWidth={1.6} trigger="none" />
              )}
            </button>

            <CollapseRegion open={logsOpen}>
              <div className="diag-collapsible-body">
                {!diagnostics || diagnostics.recentLogs.length === 0 ? (
                  <div className="diag-empty">暂无内核日志记录（缓冲区上限 200 条）。</div>
                ) : (
                  <div className="diag-log-console" role="log" aria-live="polite">
                    {diagnostics.recentLogs.map((entry, idx) => (
                      <div className="diag-log-line" key={`${entry.timestamp}-${idx}`}>
                        <span className="diag-log-ts">{formatDiagTime(entry.timestamp)}</span>
                        <span className={`diag-log-lvl ${normalizeLogLevelClass(entry.level)}`}>
                          {entry.level}
                        </span>
                        <span className="diag-log-target" title={entry.target}>
                          {entry.target}
                        </span>
                        <span className="diag-log-msg">{entry.message}</span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </CollapseRegion>
          </div>
        </div>
      </div>
    </div>
  );
}

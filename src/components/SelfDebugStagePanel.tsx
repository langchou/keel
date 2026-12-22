import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Bug,
  CircleAlert,
  CircleCheck,
  CircleStop,
  Eye,
  Globe,
  Inspect,
  LoaderCircle,
  Rocket,
  RotateCw,
  Send,
  ShieldCheck,
  Trash,
  Wrench,
  X,
} from 'kubai-icons-react/line';
import { clearFrontendErrors, useFrontendErrors } from '../lib/frontendErrorStore';
import { ipc, subscribeEvent } from '../lib/ipc';
import type {
  RuntimeDiagnostics,
  SelfCheckResult,
  SelfDebugInstanceInfo,
  SelfDebugLogLine,
} from '../types/ipc';
import { SlidingIndicator } from './motion/SlidingIndicator';
import '../styles/self-debug.css';

interface SelfDebugStagePanelProps {
  repoPath: string;
  onSendPrompt: (text: string) => Promise<void>;
  onNotify: (text: string, tone?: 'emerald' | 'amber') => void;
}

type LogTab = 'sandbox' | 'frontend' | 'kernel';

function shortTime(iso: string): string {
  const m = /T(\d{2}:\d{2}:\d{2})/.exec(iso);
  return m ? m[1] : iso.slice(0, 8);
}

function statusLabel(status: string): string {
  if (status === 'running') return '运行中';
  if (status === 'starting') return '启动中';
  if (status === 'failed') return '异常退出';
  return '已停止';
}

function isErrorLine(line: SelfDebugLogLine): boolean {
  if (line.stream === 'stderr') {
    if (line.line.startsWith('[keel-self-debug]')) return false;
    return /(error|failed|panic|exception|cannot find|ts\d{4}|e\d{4})/i.test(line.line);
  }
  return /(error TS\d+|error\[E\d+\]|Build failed|SyntaxError|ReferenceError|TypeError)/i.test(
    line.line,
  );
}

export function SelfDebugStagePanel({
  repoPath,
  onSendPrompt,
  onNotify,
}: SelfDebugStagePanelProps) {
  const [diag, setDiag] = useState<RuntimeDiagnostics | null>(null);
  const [instances, setInstances] = useState<SelfDebugInstanceInfo[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [sandboxLogs, setSandboxLogs] = useState<SelfDebugLogLine[]>([]);
  const [lastCheck, setLastCheck] = useState<SelfCheckResult | null>(null);

  const [logTab, setLogTab] = useState<LogTab>('sandbox');
  const [launchingMode, setLaunchingMode] = useState<'tauri-dev' | 'web-only' | null>(null);
  const [stoppingId, setStoppingId] = useState<string | null>(null);
  const [checkingScope, setCheckingScope] = useState<'frontend' | 'rust' | 'all' | null>(null);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [previewNonce, setPreviewNonce] = useState(0);
  const [sendingFix, setSendingFix] = useState(false);

  const frontendErrors = useFrontendErrors();
  const logBoxRef = useRef<HTMLDivElement>(null);

  const refreshAll = useCallback(async () => {
    try {
      const d = await ipc.getRuntimeDiagnostics();
      setDiag(d);
      const list = d.managedInstances ?? (await ipc.listSelfDebugInstances());
      setInstances(list);
      if (d.lastSelfCheck) {
        setLastCheck(d.lastSelfCheck);
      }
      setSelectedId((prev) => {
        if (prev && list.some((i) => i.id === prev)) return prev;
        return list[0]?.id ?? null;
      });
    } catch {
      // ignore transient error
    }
  }, []);

  useEffect(() => {
    void refreshAll();
  }, [refreshAll]);

  useEffect(() => {
    if (!selectedId) {
      setSandboxLogs([]);
      return;
    }
    let cancelled = false;
    void ipc
      .getSelfDebugLogs(selectedId, 200)
      .then((lines) => {
        if (!cancelled) setSandboxLogs(lines);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [selectedId]);

  // Subscribe to real-time sandbox status, piped logs, and self-check results
  useEffect(() => {
    let active = true;
    const unsubs: Array<() => void> = [];

    void subscribeEvent<SelfDebugInstanceInfo>('keel-self-debug-status', (info) => {
      if (!active) return;
      setInstances((prev) => {
        const exists = prev.some((x) => x.id === info.id);
        return exists ? prev.map((x) => (x.id === info.id ? info : x)) : [info, ...prev];
      });
      setSelectedId((prev) => prev ?? info.id);
      if (
        info.mode === 'web-only' &&
        info.status === 'running' &&
        info.devUrl &&
        !previewUrl
      ) {
        setPreviewUrl(info.devUrl);
      }
    }).then((u) => {
      if (active) unsubs.push(u);
      else u();
    });

    void subscribeEvent<SelfDebugLogLine>('keel-self-debug-log', (entry) => {
      if (!active) return;
      setSelectedId((cur) => {
        if (!cur || cur === entry.instanceId) {
          setSandboxLogs((prev) => [...prev.slice(-249), entry]);
          return cur ?? entry.instanceId;
        }
        return cur;
      });
    }).then((u) => {
      if (active) unsubs.push(u);
      else u();
    });

    void subscribeEvent<SelfCheckResult>('keel-self-check-result', (res) => {
      if (!active) return;
      setLastCheck(res);
    }).then((u) => {
      if (active) unsubs.push(u);
      else u();
    });

    return () => {
      active = false;
      unsubs.forEach((u) => u());
    };
  }, [previewUrl]);

  useEffect(() => {
    const el = logBoxRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [sandboxLogs.length, frontendErrors.length, diag?.recentLogs.length, logTab]);

  const selectedInstance = useMemo(
    () => instances.find((i) => i.id === selectedId) ?? instances[0] ?? null,
    [instances, selectedId],
  );

  const handleLaunch = async (webOnly: boolean) => {
    const mode = webOnly ? 'web-only' : 'tauri-dev';
    setLaunchingMode(mode);
    setLogTab('sandbox');
    try {
      const res = await ipc.launchSelfDebugInstance(repoPath || null, webOnly);
      if (res.instanceId) {
        setSelectedId(res.instanceId);
        setSandboxLogs([]);
      }
      onNotify(res.message, res.pid ? 'emerald' : 'amber');
      await refreshAll();
    } catch (err) {
      onNotify(`启动失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setLaunchingMode(null);
    }
  };

  const handleStop = async (id: string) => {
    setStoppingId(id);
    try {
      const stopped = await ipc.stopSelfDebugInstance(id);
      if (stopped.devUrl && previewUrl === stopped.devUrl) {
        setPreviewUrl(null);
      }
      onNotify('已停止沙箱实例', 'emerald');
      await refreshAll();
    } catch (err) {
      onNotify(`停止失败：${String(err)}`, 'amber');
    } finally {
      setStoppingId(null);
    }
  };

  const handleRunCheck = async (scope: 'frontend' | 'rust' | 'all') => {
    setCheckingScope(scope);
    try {
      const res = await ipc.runSelfCheck(repoPath || null, scope);
      setLastCheck(res);
      onNotify(
        res.ok
          ? `自检通过 (${(res.durationMs / 1000).toFixed(1)}s)`
          : '自检发现错误，可一键发给智能体修复',
        res.ok ? 'emerald' : 'amber',
      );
      await refreshAll();
    } catch (err) {
      onNotify(`自检执行失败：${String(err).replace(/^Error:\s*/, '')}`, 'amber');
    } finally {
      setCheckingScope(null);
    }
  };

  const handleSendDiagnosticToAgent = async (title: string, body: string) => {
    if (sendingFix) return;
    setSendingFix(true);
    try {
      const prompt = [
        `请帮我修复自举调试中发现的问题（${title}）：`,
        '',
        '```text',
        body.slice(-4000),
        '```',
        '',
        '请直接定位根因并修复，完成后再做最小验证。',
      ].join('\n');
      await onSendPrompt(prompt);
      onNotify('已将错误上下文发给智能体', 'emerald');
    } finally {
      setSendingFix(false);
    }
  };

  const handleSendActiveLogErrors = () => {
    if (logTab === 'frontend' && frontendErrors.length > 0) {
      const recent = frontendErrors
        .slice(-5)
        .map((e) => `[${shortTime(e.timestamp)} ${e.source}] ${e.message}\n${e.detail}`)
        .join('\n---\n');
      void handleSendDiagnosticToAgent('前端运行时异常', recent);
      return;
    }
    if (logTab === 'kernel' && diag?.recentLogs.length) {
      const warns = diag.recentLogs
        .filter((l) => l.level === 'ERROR' || l.level === 'WARN')
        .slice(-20);
      const source = warns.length ? warns : diag.recentLogs.slice(-20);
      const body = source
        .map((l) => `[${shortTime(l.timestamp)} ${l.level}] ${l.target}: ${l.message}`)
        .join('\n');
      void handleSendDiagnosticToAgent('内核运行日志', body);
      return;
    }
    const errLines = sandboxLogs.filter(isErrorLine).slice(-35);
    const chosen = errLines.length ? errLines : sandboxLogs.slice(-35);
    if (!chosen.length) {
      onNotify('当前没有可发送的日志内容', 'amber');
      return;
    }
    const body = chosen.map((l) => `[${l.stream}] ${l.line}`).join('\n');
    void handleSendDiagnosticToAgent('沙箱实时输出', body);
  };

  const runningCount = instances.filter(
    (i) => i.status === 'running' || i.status === 'starting',
  ).length;
  const kernelLogs = diag?.recentLogs ?? [];

  return (
    <div className="selfmod-stage">
      {/* 1. Header & Quick Instance Controls */}
      <div className="selfmod-head">
        <div className="selfmod-head-left">
          <Bug size={14} strokeWidth={1.6} color="var(--accent-signal)" trigger="none" />
          <span className="selfmod-title">自举调试</span>
          <span className={`tag mono ${diag?.instanceLabel ? 'warn' : 'ok'}`}>
            {diag?.instanceLabel || '主实例'}
          </span>
        </div>
        <div className="selfmod-head-actions">
          <button
            type="button"
            className="icon-btn sm"
            title="打开 DevTools"
            aria-label="打开 DevTools"
            onClick={() => void ipc.toggleDevtools().catch(() => {})}
          >
            <Inspect size={13} strokeWidth={1.6} />
          </button>
          <button
            type="button"
            className="icon-btn sm"
            title="刷新当前前端界面"
            aria-label="刷新当前前端界面"
            onClick={() => window.location.reload()}
          >
            <RotateCw size={13} strokeWidth={1.6} />
          </button>
        </div>
      </div>

      {/* 2. Launch Sandbox & Self-Check Action Bar */}
      <div className="selfmod-section">
        <div className="selfmod-action-row">
          <button
            type="button"
            className="btn primary sm"
            disabled={launchingMode !== null}
            onClick={() => void handleLaunch(false)}
          >
            {launchingMode === 'tauri-dev' ? (
              <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
            ) : (
              <Rocket size={13} strokeWidth={1.6} trigger="none" />
            )}
            <span>桌面沙箱</span>
          </button>
          <button
            type="button"
            className="btn secondary sm"
            disabled={launchingMode !== null}
            onClick={() => void handleLaunch(true)}
          >
            {launchingMode === 'web-only' ? (
              <LoaderCircle size={13} strokeWidth={1.6} className="run-icon" trigger="none" />
            ) : (
              <Globe size={13} strokeWidth={1.6} trigger="none" />
            )}
            <span>Web 实时预览</span>
          </button>

          <div className="selfmod-spacer" />

          <button
            type="button"
            className="btn ghost sm"
            disabled={checkingScope !== null}
            title="运行 TypeScript 类型检查"
            onClick={() => void handleRunCheck('frontend')}
          >
            {checkingScope === 'frontend' ? (
              <LoaderCircle size={12} strokeWidth={1.6} className="run-icon" trigger="none" />
            ) : (
              <ShieldCheck size={12} strokeWidth={1.6} trigger="none" />
            )}
            <span>TS</span>
          </button>
          <button
            type="button"
            className="btn ghost sm"
            disabled={checkingScope !== null}
            title="运行 Rust 编译检查"
            onClick={() => void handleRunCheck('rust')}
          >
            {checkingScope === 'rust' ? (
              <LoaderCircle size={12} strokeWidth={1.6} className="run-icon" trigger="none" />
            ) : (
              <Wrench size={12} strokeWidth={1.6} trigger="none" />
            )}
            <span>Rust</span>
          </button>
          <button
            type="button"
            className="btn secondary sm"
            disabled={checkingScope !== null}
            title="运行前端 + Rust 全量编译检查"
            onClick={() => void handleRunCheck('all')}
          >
            {checkingScope === 'all' ? (
              <LoaderCircle size={12} strokeWidth={1.6} className="run-icon" trigger="none" />
            ) : (
              <ShieldCheck size={12} strokeWidth={1.6} trigger="none" />
            )}
            <span>全量自检</span>
          </button>
        </div>

        {/* Last Self-Check Summary */}
        {lastCheck && (
          <div className={`selfmod-check-card ${lastCheck.ok ? 'ok' : 'fail'}`}>
            <div className="selfmod-check-head">
              <span className="selfmod-check-title">
                {lastCheck.ok ? (
                  <CircleCheck size={13} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />
                ) : (
                  <CircleAlert size={13} strokeWidth={1.6} color="var(--danger-ink)" trigger="none" />
                )}
                <span>{lastCheck.ok ? '自检通过' : '自检未通过'}</span>
                <span className="mono stage-meta">
                  {(lastCheck.durationMs / 1000).toFixed(1)}s
                </span>
              </span>
              {!lastCheck.ok && (
                <button
                  type="button"
                  className="btn primary xs"
                  disabled={sendingFix}
                  onClick={() => {
                    const failedOut = lastCheck.steps
                      .filter((s) => !s.ok)
                      .map((s) => `## ${s.name} (${s.command})\n${s.output}`)
                      .join('\n\n');
                    void handleSendDiagnosticToAgent('编译自检报错', failedOut);
                  }}
                >
                  <Send size={11} strokeWidth={1.6} trigger="none" />
                  <span>发给智能体修复</span>
                </button>
              )}
            </div>
            <div className="selfmod-check-steps">
              {lastCheck.steps.map((step) => (
                <div key={step.name} className="selfmod-check-step">
                  <div className="selfmod-check-step-row">
                    <span className={step.ok ? 'ok-ink' : 'danger-ink'}>
                      {step.ok ? '✓' : '✕'} {step.name}
                    </span>
                    <span className="mono stage-meta">
                      {(step.durationMs / 1000).toFixed(1)}s
                    </span>
                  </div>
                  {!step.ok && step.output && (
                    <pre className="selfmod-check-out mono">{step.output}</pre>
                  )}
                </div>
              ))}
            </div>
          </div>
        )}
      </div>

      {/* 3. Managed Sandbox Instances */}
      {instances.length > 0 && (
        <div className="selfmod-section">
          <div className="selfmod-subhead">
            <span>托管沙箱 ({runningCount} 运行中)</span>
          </div>
          <div className="selfmod-inst-list">
            {instances.map((inst) => {
              const active = selectedInstance?.id === inst.id;
              const alive = inst.status === 'running' || inst.status === 'starting';
              const isPreviewing = Boolean(previewUrl && inst.devUrl && previewUrl === inst.devUrl);
              return (
                <div
                  key={inst.id}
                  className={`selfmod-inst-row ${active ? 'active' : ''}`}
                  onClick={() => {
                    setSelectedId(inst.id);
                    setLogTab('sandbox');
                  }}
                >
                  <div className="selfmod-inst-info">
                    <span className="selfmod-inst-name">
                      {inst.instanceLabel || (inst.mode === 'web-only' ? 'Web 预览' : '桌面沙箱')}
                    </span>
                    <span className="mono stage-meta">
                      {inst.port ? `:${inst.port}` : `PID ${inst.pid}`}
                    </span>
                    <span
                      className={`tag ${
                        inst.status === 'running'
                          ? 'ok'
                          : inst.status === 'failed'
                          ? 'warn'
                          : ''
                      }`}
                    >
                      {statusLabel(inst.status)}
                    </span>
                  </div>

                  <div
                    className="selfmod-inst-actions"
                    onClick={(e) => e.stopPropagation()}
                  >
                    {alive && inst.devUrl && (
                      <button
                        type="button"
                        className={`btn ghost xs ${isPreviewing ? 'active' : ''}`}
                        title={isPreviewing ? '收起内嵌预览' : '在面板中内嵌实时预览'}
                        onClick={() => {
                          if (isPreviewing) {
                            setPreviewUrl(null);
                          } else {
                            setPreviewUrl(inst.devUrl);
                            setPreviewNonce((n) => n + 1);
                          }
                        }}
                      >
                        <Eye size={12} strokeWidth={1.6} trigger="none" />
                        <span>{isPreviewing ? '收起' : '预览'}</span>
                      </button>
                    )}
                    {alive && (
                      <button
                        type="button"
                        className="btn ghost xs danger"
                        disabled={stoppingId === inst.id}
                        title="停止该沙箱实例"
                        onClick={() => void handleStop(inst.id)}
                      >
                        <CircleStop size={12} strokeWidth={1.6} trigger="none" />
                        <span>停止</span>
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      )}

      {/* 4. Optional Live Embedded HMR Preview */}
      {previewUrl && (
        <div className="selfmod-preview-wrap">
          <div className="selfmod-preview-bar">
            <span className="mono stage-meta">{previewUrl}</span>
            <div className="selfmod-inst-actions">
              <button
                type="button"
                className="icon-btn sm"
                title="刷新预览"
                onClick={() => setPreviewNonce((n) => n + 1)}
              >
                <RotateCw size={12} strokeWidth={1.6} />
              </button>
              <button
                type="button"
                className="icon-btn sm"
                title="关闭内嵌预览"
                onClick={() => setPreviewUrl(null)}
              >
                <X size={12} strokeWidth={1.6} />
              </button>
            </div>
          </div>
          <iframe
            key={`${previewUrl}:${previewNonce}`}
            title="Keel 自举实时预览"
            src={previewUrl}
            className="selfmod-preview-frame"
          />
        </div>
      )}

      {/* 5. Live 3-in-1 Logs Console */}
      <div className="selfmod-logs-pane">
        <div className="selfmod-logs-bar">
          <div className="slide-track" role="tablist" aria-label="调试日志视图">
            {(
              [
                { id: 'sandbox', label: '沙箱输出', count: sandboxLogs.length },
                { id: 'frontend', label: '前端异常', count: frontendErrors.length, warn: frontendErrors.length > 0 },
                { id: 'kernel', label: '内核日志', count: kernelLogs.length },
              ] as const
            ).map((tab) => {
              const active = logTab === tab.id;
              return (
                <button
                  key={tab.id}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  className={`slide-item ${active ? 'active' : ''}`}
                  onClick={() => setLogTab(tab.id)}
                >
                  {active && <SlidingIndicator layoutId="selfmod-log-tabs" />}
                  <span>{tab.label}</span>
                  {tab.count > 0 && (
                    <span className={`tab-count ${'warn' in tab && tab.warn ? 'warn' : ''}`}>
                      {tab.count}
                    </span>
                  )}
                </button>
              );
            })}
          </div>

          <div className="selfmod-inst-actions">
            <button
              type="button"
              className="btn ghost xs"
              disabled={sendingFix}
              title="将当前报错日志直接发送给对话中的智能体修复"
              onClick={handleSendActiveLogErrors}
            >
              <Send size={11} strokeWidth={1.6} trigger="none" />
              <span>交给智能体</span>
            </button>
            <button
              type="button"
              className="icon-btn sm"
              title="清空当前日志"
              onClick={() => {
                if (logTab === 'sandbox') setSandboxLogs([]);
                else if (logTab === 'frontend') clearFrontendErrors();
                else void ipc.clearRuntimeLogs().then(() => refreshAll());
              }}
            >
              <Trash size={12} strokeWidth={1.6} />
            </button>
          </div>
        </div>

        <div className="selfmod-log-scroll mono" ref={logBoxRef}>
          {logTab === 'sandbox' &&
            (sandboxLogs.length === 0 ? (
              <div className="diag-empty">
                点击上方「桌面沙箱」或「Web 实时预览」后，编译与运行输出将实时显示在这里。
              </div>
            ) : (
              sandboxLogs.map((entry, idx) => (
                <div
                  key={`${entry.timestamp}-${idx}`}
                  className={`selfmod-log-row ${isErrorLine(entry) ? 'is-err' : ''} ${
                    entry.stream === 'system' ? 'is-sys' : ''
                  }`}
                >
                  <span className="diag-log-ts">{shortTime(entry.timestamp)}</span>
                  <span className="selfmod-log-text">{entry.line}</span>
                </div>
              ))
            ))}

          {logTab === 'frontend' &&
            (frontendErrors.length === 0 ? (
              <div className="diag-empty">当前会话无未捕获的前端运行时异常。</div>
            ) : (
              frontendErrors.map((err) => (
                <div key={err.id} className="selfmod-fe-err">
                  <div className="selfmod-fe-err-head">
                    <span className="diag-log-lvl error">{err.source.toUpperCase()}</span>
                    <span className="diag-log-ts">{shortTime(err.timestamp)}</span>
                    <span className="selfmod-log-text">{err.message}</span>
                  </div>
                  {err.detail && <pre className="selfmod-check-out mono">{err.detail}</pre>}
                </div>
              ))
            ))}

          {logTab === 'kernel' &&
            (kernelLogs.length === 0 ? (
              <div className="diag-empty">暂无内核日志，可点击右上角刷新或触发操作查看。</div>
            ) : (
              kernelLogs.map((entry, idx) => (
                <div key={`${entry.timestamp}-${idx}`} className="diag-log-line">
                  <span className="diag-log-ts">{shortTime(entry.timestamp)}</span>
                  <span className={`diag-log-lvl ${entry.level.toLowerCase()}`}>
                    {entry.level}
                  </span>
                  <span className="diag-log-target" title={entry.target}>
                    {entry.target.replace(/^keel_lib::/, '')}
                  </span>
                  <span className="diag-log-msg">{entry.message}</span>
                </div>
              ))
            ))}
        </div>
      </div>
    </div>
  );
}

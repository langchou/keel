import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeftRight,
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleStop,
  Clock,
  Copy,
  KeyRound,
  Layers,
  LoaderCircle,
  RotateCcw,
  ShieldCheck,
  Terminal,
  TriangleAlert,
  WifiOff,
  X,
} from 'kubai-icons-react/line';
import type { EngineId } from '../types/ipc';
import { CollapseRegion } from './motion/CollapseRegion';
import { AnchoredPopover } from './motion/Overlays';
import { ENGINE_META, EngineLogo } from './VendorLogo';
import '../styles/resilience-perf-orca.css';

/* ============================================================================
   Rust-Aligned DTOs (`src-tauri/src/acp/resilience.rs`, camelCase)
   ============================================================================ */

export type AcpTurnErrorKind =
  | { type: 'rate_limit'; retryAfterSec?: number | null }
  | { type: 'auth_expired'; providerHint: string }
  | { type: 'context_overflow'; approxTokens?: number | null }
  | { type: 'process_crashed'; exitCode?: number | null; stderrTail: string }
  | { type: 'idle_timeout'; idleSecs: number }
  | { type: 'network'; detail: string }
  | { type: 'cancelled' }
  | { type: 'unknown'; detail: string };

export interface AcpTurnError {
  kind: AcpTurnErrorKind;
  title: string;
  message: string;
  retryable: boolean;
  partialSaved: boolean;
  suggestedAction: string;
  rawStderrTail?: string | null;
}

export interface TurnErrorFallbackEngine {
  id: EngineId;
  name?: string;
  ready?: boolean;
  installed?: boolean;
  accountHint?: string | null;
  detail?: string | null;
}

export interface TurnErrorBannerProps {
  error: AcpTurnError;
  /** Engine that was running when the error occurred */
  engine?: EngineId | null;
  /** Candidate alternative engines shown in「换引擎续跑」dropdown */
  fallbackEngines?: readonly TurnErrorFallbackEngine[];
  /** Disables action triggers while a recovery attempt is active */
  retrying?: boolean;
  /** Initial toggle state for rate-limit auto-retry (defaults to false) */
  defaultAutoRetry?: boolean;
  className?: string;
  onRetry?: () => void | Promise<void>;
  onRelogin?: (engine?: EngineId | null) => void | Promise<void>;
  onCompactAndRetry?: () => void | Promise<void>;
  onRetryWithEngine?: (engineId: EngineId) => void | Promise<void>;
  onDismiss?: () => void;
}

/* ============================================================================
   Helpers
   ============================================================================ */

type ErrorTone = 'warn' | 'danger' | 'neutral';

function getErrorTone(kind: AcpTurnErrorKind): ErrorTone {
  switch (kind.type) {
    case 'rate_limit':
    case 'auth_expired':
    case 'context_overflow':
      return 'warn';
    case 'cancelled':
      return 'neutral';
    case 'process_crashed':
    case 'idle_timeout':
    case 'network':
    case 'unknown':
    default:
      return 'danger';
  }
}

function getDefaultTitle(kind: AcpTurnErrorKind): string {
  switch (kind.type) {
    case 'rate_limit':
      return '触发请求速率限制';
    case 'auth_expired':
      return '引擎凭据已失效或未登录';
    case 'context_overflow':
      return '上下文窗口超出上限';
    case 'process_crashed':
      return '引擎进程意外中断';
    case 'idle_timeout':
      return '引擎响应空闲超时';
    case 'network':
      return '网络连接中断';
    case 'cancelled':
      return '本轮输出已停止';
    case 'unknown':
    default:
      return '本轮执行出现异常';
  }
}

function formatApproxTokens(tokens: number): string {
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(2)}M`;
  if (tokens >= 10_000) return `${(tokens / 1_000).toFixed(1)}k`;
  return tokens.toLocaleString('en-US');
}

function ErrorGlyph({ kind }: { kind: AcpTurnErrorKind }) {
  switch (kind.type) {
    case 'rate_limit':
      return <Clock size={15} strokeWidth={1.7} trigger="none" />;
    case 'auth_expired':
      return <KeyRound size={15} strokeWidth={1.7} trigger="none" />;
    case 'context_overflow':
      return <Layers size={15} strokeWidth={1.7} trigger="none" />;
    case 'process_crashed':
      return <Terminal size={15} strokeWidth={1.7} trigger="none" />;
    case 'idle_timeout':
      return <Clock size={15} strokeWidth={1.7} trigger="none" />;
    case 'network':
      return <WifiOff size={15} strokeWidth={1.7} trigger="none" />;
    case 'cancelled':
      return <CircleStop size={15} strokeWidth={1.7} trigger="none" />;
    case 'unknown':
    default:
      return <TriangleAlert size={15} strokeWidth={1.7} trigger="none" />;
  }
}

/* ============================================================================
   TurnErrorBanner Component
   ============================================================================ */

export const TurnErrorBanner = React.memo(function TurnErrorBanner({
  error,
  engine,
  fallbackEngines = [],
  retrying = false,
  defaultAutoRetry = false,
  className,
  onRetry,
  onRelogin,
  onCompactAndRetry,
  onRetryWithEngine,
  onDismiss,
}: TurnErrorBannerProps) {
  const initialCooldown =
    error.kind.type === 'rate_limit'
      ? Math.max(0, Math.ceil(error.kind.retryAfterSec ?? 30))
      : 0;

  const [remainingSec, setRemainingSec] = useState<number>(initialCooldown);
  const [autoRetry, setAutoRetry] = useState<boolean>(defaultAutoRetry);
  const [stderrOpen, setStderrOpen] = useState<boolean>(false);
  const [copiedStderr, setCopiedStderr] = useState<boolean>(false);
  const [engineMenuOpen, setEngineMenuOpen] = useState<boolean>(false);

  const autoRetryFiredRef = useRef<boolean>(false);
  const copyTimerRef = useRef<number | null>(null);
  const menuAnchorRef = useRef<HTMLDivElement | null>(null);
  const onRetryRef = useRef(onRetry);
  onRetryRef.current = onRetry;

  // Reset countdown & UI states whenever a new error object arrives
  useEffect(() => {
    const nextSec =
      error.kind.type === 'rate_limit'
        ? Math.max(0, Math.ceil(error.kind.retryAfterSec ?? 30))
        : 0;
    setRemainingSec(nextSec);
    autoRetryFiredRef.current = false;
    setStderrOpen(false);
    setEngineMenuOpen(false);
  }, [error]);

  // Live 1-second countdown for rate_limit
  useEffect(() => {
    if (error.kind.type !== 'rate_limit' || remainingSec <= 0) {
      return undefined;
    }
    const id = window.setInterval(() => {
      setRemainingSec((prev) => (prev <= 1 ? 0 : prev - 1));
    }, 1000);
    return () => {
      window.clearInterval(id);
    };
  }, [error.kind.type, remainingSec > 0]);

  // Optional auto-retry trigger once rate-limit countdown reaches 0
  useEffect(() => {
    if (
      error.kind.type === 'rate_limit' &&
      autoRetry &&
      remainingSec === 0 &&
      !retrying &&
      !autoRetryFiredRef.current &&
      onRetryRef.current
    ) {
      autoRetryFiredRef.current = true;
      void onRetryRef.current();
    }
  }, [error.kind.type, autoRetry, remainingSec, retrying]);

  // Cleanup copy feedback timer
  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  // Outside click & Escape handling for「换引擎续跑」inline dropdown
  useEffect(() => {
    if (!engineMenuOpen) return undefined;
    const handlePointerDown = (ev: MouseEvent) => {
      if (menuAnchorRef.current && !menuAnchorRef.current.contains(ev.target as Node)) {
        setEngineMenuOpen(false);
      }
    };
    const handleKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape') {
        setEngineMenuOpen(false);
      }
    };
    window.addEventListener('mousedown', handlePointerDown, true);
    window.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.removeEventListener('mousedown', handlePointerDown, true);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [engineMenuOpen]);

  const sortedFallbackEngines = useMemo(() => {
    const candidates = fallbackEngines.filter((item) => item.id !== engine);
    return [...candidates].sort((a, b) => {
      const aReady = Boolean(a.ready);
      const bReady = Boolean(b.ready);
      if (aReady !== bReady) return aReady ? -1 : 1;
      const aInst = Boolean(a.installed);
      const bInst = Boolean(b.installed);
      if (aInst !== bInst) return aInst ? -1 : 1;
      const aName = a.name ?? ENGINE_META[a.id]?.name ?? a.id;
      const bName = b.name ?? ENGINE_META[b.id]?.name ?? b.id;
      return aName.localeCompare(bName);
    });
  }, [fallbackEngines, engine]);

  const stderrContent = useMemo(() => {
    const raw = error.rawStderrTail?.trim();
    if (raw) return raw;
    if (error.kind.type === 'process_crashed') {
      const tail = error.kind.stderrTail?.trim();
      if (tail) return tail;
    }
    return '';
  }, [error]);

  const handleCopyStderr = useCallback(() => {
    if (!stderrContent) return;
    void navigator.clipboard?.writeText(stderrContent).catch(() => {});
    setCopiedStderr(true);
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => {
      setCopiedStderr(false);
      copyTimerRef.current = null;
    }, 1800);
  }, [stderrContent]);

  const handleSelectFallbackEngine = useCallback(
    (engineId: EngineId) => {
      setEngineMenuOpen(false);
      if (retrying || !onRetryWithEngine) return;
      void onRetryWithEngine(engineId);
    },
    [retrying, onRetryWithEngine],
  );

  const tone = getErrorTone(error.kind);
  const titleText = error.title?.trim() || getDefaultTitle(error.kind);
  const engineName = engine ? (ENGINE_META[engine]?.name ?? engine) : null;
  const showSwitchEngine = Boolean(onRetryWithEngine) && sortedFallbackEngines.length > 0;
  const hasStderr = stderrContent.length > 0;

  return (
    <section
      className={['teb-card', `tone-${tone}`, className ?? ''].filter(Boolean).join(' ')}
      role="alert"
      aria-live="polite"
    >
      {/* Header Row */}
      <div className="teb-head">
        <div className="teb-head-left">
          <span className={`teb-icon tone-${tone}`} aria-hidden="true">
            <ErrorGlyph kind={error.kind} />
          </span>
          <h4 className="teb-title">{titleText}</h4>

          {engine && (
            <span className="teb-engine-pill" title={engineName ?? undefined}>
              <EngineLogo engine={engine} size={12} />
              <span>{engineName}</span>
            </span>
          )}

          {error.partialSaved && (
            <span
              className="teb-partial-pill"
              title="中断前已流式输出的内容已安全保存在对话历史中"
            >
              <ShieldCheck size={11.5} strokeWidth={1.75} trigger="none" />
              <span>已保留半截输出</span>
            </span>
          )}
        </div>

        {onDismiss && (
          <button
            type="button"
            className="teb-dismiss-btn"
            aria-label="关闭错误提示"
            title="关闭"
            onClick={onDismiss}
          >
            <X size={13} strokeWidth={1.7} trigger="none" />
          </button>
        )}
      </div>

      {/* Body & Contextual Diagnostic Hints */}
      <div className="teb-body">
        {error.message && <p className="teb-message">{error.message}</p>}

        {/* Contextual metadata strip */}
        {error.kind.type === 'rate_limit' && (
          <div className="teb-context-row">
            <span className="teb-metric-pill warn mono">
              <Clock size={11.5} strokeWidth={1.7} trigger="none" />
              <span>
                {remainingSec > 0 ? `重试倒计时 ${remainingSec}s` : '冷却已结束，可立即重试'}
              </span>
            </span>
            {error.suggestedAction && (
              <span className="teb-hint-text">{error.suggestedAction}</span>
            )}
          </div>
        )}

        {error.kind.type === 'auth_expired' && (
          <div className="teb-context-row">
            <span className="teb-metric-pill warn">
              <KeyRound size={11.5} strokeWidth={1.7} trigger="none" />
              <span>
                认证来源：{error.kind.providerHint || engineName || '当前 ACP 引擎'}
              </span>
            </span>
            {error.suggestedAction && (
              <span className="teb-hint-text">{error.suggestedAction}</span>
            )}
          </div>
        )}

        {error.kind.type === 'context_overflow' && (
          <div className="teb-context-row">
            <span className="teb-metric-pill warn mono">
              <Layers size={11.5} strokeWidth={1.7} trigger="none" />
              <span>
                {typeof error.kind.approxTokens === 'number' && error.kind.approxTokens > 0
                  ? `当前上下文约 ${formatApproxTokens(error.kind.approxTokens)} Tokens`
                  : '上下文长度已触及模型上限'}
              </span>
            </span>
            {error.suggestedAction && (
              <span className="teb-hint-text">{error.suggestedAction}</span>
            )}
          </div>
        )}

        {error.kind.type === 'process_crashed' && (
          <div className="teb-context-row">
            {typeof error.kind.exitCode === 'number' && (
              <span className="teb-metric-pill danger mono">
                退出码 {error.kind.exitCode}
              </span>
            )}
            {error.suggestedAction && (
              <span className="teb-hint-text">{error.suggestedAction}</span>
            )}
          </div>
        )}

        {error.kind.type === 'idle_timeout' && (
          <div className="teb-context-row">
            <span className="teb-metric-pill danger mono">
              空闲超时 {error.kind.idleSecs}s
            </span>
            {error.suggestedAction && (
              <span className="teb-hint-text">{error.suggestedAction}</span>
            )}
          </div>
        )}

        {(error.kind.type === 'network' || error.kind.type === 'unknown') && (
          <div className="teb-context-row">
            {error.kind.detail && error.kind.detail !== error.message && (
              <span className="teb-metric-pill neutral mono">
                <CircleAlert size={11.5} strokeWidth={1.7} trigger="none" />
                <span>{error.kind.detail}</span>
              </span>
            )}
            {error.suggestedAction && (
              <span className="teb-hint-text">{error.suggestedAction}</span>
            )}
          </div>
        )}

        {/* Collapsible stderr diagnostic drawer */}
        {hasStderr && (
          <div className="teb-stderr-wrap">
            <button
              type="button"
              className={`teb-stderr-toggle ${stderrOpen ? 'open' : ''}`}
              aria-expanded={stderrOpen}
              onClick={() => setStderrOpen((prev) => !prev)}
            >
              <ChevronRight size={12} strokeWidth={1.7} className="teb-stderr-chev" trigger="none" />
              <span>{stderrOpen ? '收起 stderr 诊断日志' : '展开 stderr 诊断日志'}</span>
            </button>
            <CollapseRegion open={stderrOpen}>
              <div className="teb-stderr-box">
                <div className="teb-stderr-bar">
                  <span className="teb-stderr-label mono">stderr</span>
                  <button
                    type="button"
                    className="teb-stderr-copy"
                    onClick={handleCopyStderr}
                    title="复制诊断日志"
                  >
                    {copiedStderr ? (
                      <>
                        <Check size={11.5} strokeWidth={1.8} trigger="none" />
                        <span>已复制</span>
                      </>
                    ) : (
                      <>
                        <Copy size={11.5} strokeWidth={1.7} trigger="none" />
                        <span>复制</span>
                      </>
                    )}
                  </button>
                </div>
                <pre className="teb-stderr-pre mono">{stderrContent}</pre>
              </div>
            </CollapseRegion>
          </div>
        )}
      </div>

      {/* Contextual Action Bar */}
      <div className="teb-actions">
        <div className="teb-actions-primary">
          {/* Rate limit primary action + auto-retry toggle */}
          {error.kind.type === 'rate_limit' && (
            <>
              {onRetry && (
                <button
                  type="button"
                  className="teb-btn primary"
                  disabled={retrying}
                  onClick={() => void onRetry()}
                >
                  {retrying ? (
                    <LoaderCircle size={13} strokeWidth={1.7} className="vsl-spin" trigger="none" />
                  ) : (
                    <RotateCcw size={13} strokeWidth={1.7} trigger="none" />
                  )}
                  <span>{retrying ? '正在重试…' : '立即重试'}</span>
                </button>
              )}
              {onRetry && (
                <label className="teb-auto-toggle">
                  <input
                    type="checkbox"
                    className="teb-auto-checkbox"
                    checked={autoRetry}
                    disabled={retrying}
                    onChange={(ev) => {
                      const next = ev.target.checked;
                      setAutoRetry(next);
                      if (!next) {
                        autoRetryFiredRef.current = false;
                      }
                    }}
                  />
                  <span className={`teb-switch-track ${autoRetry ? 'on' : ''}`} aria-hidden="true">
                    <span className="teb-switch-thumb" />
                  </span>
                  <span className="teb-auto-label">
                    {remainingSec > 0
                      ? `自动重试（${remainingSec}s）`
                      : '倒计时结束后自动重试'}
                  </span>
                </label>
              )}
            </>
          )}

          {/* Auth expired primary action */}
          {error.kind.type === 'auth_expired' && (
            <>
              {onRelogin && (
                <button
                  type="button"
                  className="teb-btn primary"
                  disabled={retrying}
                  onClick={() => void onRelogin(engine)}
                >
                  <KeyRound size={13} strokeWidth={1.7} trigger="none" />
                  <span>重新登录</span>
                </button>
              )}
              {onRetry && (
                <button
                  type="button"
                  className="teb-btn secondary"
                  disabled={retrying}
                  onClick={() => void onRetry()}
                >
                  {retrying ? (
                    <LoaderCircle size={13} strokeWidth={1.7} className="vsl-spin" trigger="none" />
                  ) : (
                    <RotateCcw size={13} strokeWidth={1.7} trigger="none" />
                  )}
                  <span>重新检测并重试</span>
                </button>
              )}
            </>
          )}

          {/* Context overflow primary action */}
          {error.kind.type === 'context_overflow' && (
            <>
              {onCompactAndRetry && (
                <button
                  type="button"
                  className="teb-btn primary"
                  disabled={retrying}
                  onClick={() => void onCompactAndRetry()}
                >
                  {retrying ? (
                    <LoaderCircle size={13} strokeWidth={1.7} className="vsl-spin" trigger="none" />
                  ) : (
                    <Layers size={13} strokeWidth={1.7} trigger="none" />
                  )}
                  <span>压缩上下文 (/compact) 并重试</span>
                </button>
              )}
              {onRetry && (
                <button
                  type="button"
                  className="teb-btn secondary"
                  disabled={retrying}
                  onClick={() => void onRetry()}
                >
                  <RotateCcw size={13} strokeWidth={1.7} trigger="none" />
                  <span>直接重试</span>
                </button>
              )}
            </>
          )}

          {/* Crash / Idle Timeout / Network / Unknown / Cancelled primary action */}
          {(error.kind.type === 'process_crashed' ||
            error.kind.type === 'idle_timeout' ||
            error.kind.type === 'network' ||
            error.kind.type === 'unknown' ||
            error.kind.type === 'cancelled') &&
            onRetry && (
              <button
                type="button"
                className="teb-btn primary"
                disabled={retrying}
                onClick={() => void onRetry()}
              >
                {retrying ? (
                  <LoaderCircle size={13} strokeWidth={1.7} className="vsl-spin" trigger="none" />
                ) : (
                  <RotateCcw size={13} strokeWidth={1.7} trigger="none" />
                )}
                <span>
                  {retrying
                    ? '正在续跑…'
                    : error.kind.type === 'cancelled'
                    ? '重新发送'
                    : '续跑重试'}
                </span>
              </button>
            )}
        </div>

        {/* Compact「换引擎续跑」inline dropdown */}
        {showSwitchEngine && (
          <div className="teb-switch-anchor" ref={menuAnchorRef}>
            <button
              type="button"
              className={`teb-btn secondary ${engineMenuOpen ? 'active' : ''}`}
              disabled={retrying}
              aria-haspopup="menu"
              aria-expanded={engineMenuOpen}
              onClick={() => setEngineMenuOpen((prev) => !prev)}
            >
              <ArrowLeftRight size={12.5} strokeWidth={1.7} trigger="none" />
              <span>换引擎续跑</span>
              <ChevronDown
                size={12}
                strokeWidth={1.7}
                className={`teb-drop-chev ${engineMenuOpen ? 'open' : ''}`}
                trigger="none"
              />
            </button>

            <AnchoredPopover
              open={engineMenuOpen}
              origin="bottom right"
              className="teb-engine-menu"
              role="menu"
              ariaLabel="选择备选引擎续跑"
              onClick={(ev) => ev.stopPropagation()}
            >
              <div className="teb-engine-menu-head">
                <span>自动承接上文摘要并切换引擎</span>
              </div>
              <div className="teb-engine-menu-list">
                {sortedFallbackEngines.map((item) => {
                  const displayName = item.name ?? ENGINE_META[item.id]?.name ?? item.id;
                  const stateLabel = item.ready
                    ? '已就绪'
                    : item.installed
                    ? '待登录'
                    : '未安装';
                  const stateClass = item.ready
                    ? 'ready'
                    : item.installed
                    ? 'pending'
                    : 'missing';

                  return (
                    <button
                      key={item.id}
                      type="button"
                      role="menuitem"
                      className="teb-engine-menu-row"
                      onClick={() => handleSelectFallbackEngine(item.id)}
                    >
                      <span className="teb-engine-menu-logo">
                        <EngineLogo engine={item.id} size={15} />
                      </span>
                      <span className="teb-engine-menu-copy">
                        <span className="teb-engine-menu-name">{displayName}</span>
                        {(item.accountHint || item.detail) && (
                          <span className="teb-engine-menu-sub">
                            {item.accountHint || item.detail}
                          </span>
                        )}
                      </span>
                      <span className={`teb-engine-state ${stateClass}`}>{stateLabel}</span>
                    </button>
                  );
                })}
              </div>
            </AnchoredPopover>
          </div>
        )}
      </div>
    </section>
  );
});

import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  CircleAlert,
  Link,
  LoaderCircle,
  RotateCw,
  Settings,
  ShieldAlert,
} from 'kubai-icons-react/line';
import {
  buildExtensionPanelSrcDoc,
  extractThemeCssVars,
  generateBridgeNonce,
  isExtensionRunnable,
  MAX_KEEPALIVE_EXTENSION_PANELS,
  needsCapabilityConsent,
  updateKeepAlivePanelLru,
  type ExtensionHostRuntime,
} from '../lib/extensionHostRuntime';
import { ipc } from '../lib/ipc';
import {
  extractExtensionIdFromStageTab,
  type StageTab,
  type ThemeId,
} from '../types/ipc';
import type { ExtensionDescriptor, PendingOriginPrompt } from '../types/extensions';
import '../styles/extensions-stage.css';

export interface ExtensionStagePanelProps {
  activeStageTab: StageTab;
  openStageTabs: StageTab[];
  extensions: ExtensionDescriptor[];
  runtime: ExtensionHostRuntime;
  theme: ThemeId;
  visible: boolean;
  onOpenSettings?: (extId: string) => void;
  onApproveOrigin?: (extId: string, pending: PendingOriginPrompt) => Promise<void> | void;
  onRequestReconsent?: (ext: ExtensionDescriptor) => void;
  onReloadExtension?: (extId: string) => Promise<unknown> | void;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

function abbreviateSourcePath(raw: string | null | undefined): string {
  if (!raw) return '';
  const parts = raw.split(/[\\/]/).filter(Boolean);
  if (parts.length <= 3) return raw;
  return `…/${parts.slice(-3).join('/')}`;
}

interface ExtensionPanelFrameProps {
  descriptor: ExtensionDescriptor;
  active: boolean;
  runtime: ExtensionHostRuntime;
  theme: ThemeId;
  revision: number;
  onOpenSettings?: (extId: string) => void;
  onApproveOrigin?: (extId: string, pending: PendingOriginPrompt) => Promise<void> | void;
  onRequestReconsent?: (ext: ExtensionDescriptor) => void;
  onReloadExtension?: (extId: string) => Promise<unknown> | void;
}

const ExtensionPanelFrame = React.memo(function ExtensionPanelFrame({
  descriptor,
  active,
  runtime,
  theme,
  revision,
  onOpenSettings,
  onApproveOrigin,
  onRequestReconsent,
  onReloadExtension,
}: ExtensionPanelFrameProps) {
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const activePanelIdRef = useRef<string | null>(null);
  const themeRef = useRef<ThemeId>(theme);
  themeRef.current = theme;
  const [srcDoc, setSrcDoc] = useState<string | null>(null);
  const [bridgeMeta, setBridgeMeta] = useState<{ panelId: string; bridgeNonce: string } | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reloading, setReloading] = useState(false);
  const [approvingOrigin, setApprovingOrigin] = useState<string | null>(null);

  const runnable = isExtensionRunnable(descriptor);
  const needsConsent = needsCapabilityConsent(descriptor);
  // Key bundle reload strictly on (id, runnable, runtime revision) so a reload event
  // refreshes the iframe exactly once AFTER the new Worker has started.
  const bundleKey = `${descriptor.id}:${runnable ? '1' : '0'}:${revision}`;

  useEffect(() => {
    let cancelled = false;
    if (!runnable) {
      if (activePanelIdRef.current) {
        runtime.unregisterPanel(activePanelIdRef.current);
        activePanelIdRef.current = null;
      }
      setSrcDoc(null);
      setBridgeMeta(null);
      setLoadError(null);
      setLoading(false);
      return;
    }

    setLoading(true);
    setLoadError(null);

    void ipc
      .extReadBundle({ extId: descriptor.id, target: 'panel' })
      .then((payload) => {
        if (cancelled) return;
        const bridgeNonce = generateBridgeNonce();
        const panelId = `panel:${descriptor.id}:${revision}:${bridgeNonce.slice(0, 8)}`;
        const doc = buildExtensionPanelSrcDoc({
          extId: descriptor.id,
          panelId,
          bridgeNonce,
          themeId: themeRef.current,
          cssVars: extractThemeCssVars(),
          htmlContent: payload.content,
        });
        setBridgeMeta({ panelId, bridgeNonce });
        setSrcDoc(doc);
      })
      .catch((err) => {
        if (cancelled) return;
        setSrcDoc(null);
        setBridgeMeta(null);
        setLoadError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
      if (activePanelIdRef.current) {
        runtime.unregisterPanel(activePanelIdRef.current);
        activePanelIdRef.current = null;
      }
    };
  }, [bundleKey, descriptor.id, revision, runnable, runtime]);

  useEffect(() => {
    const iframeWin = iframeRef.current?.contentWindow;
    if (!iframeWin || !bridgeMeta) return;
    if (activePanelIdRef.current && activePanelIdRef.current !== bridgeMeta.panelId) {
      runtime.unregisterPanel(activePanelIdRef.current);
    }
    runtime.registerPanel({
      extId: descriptor.id,
      panelId: bridgeMeta.panelId,
      iframeWindow: iframeWin,
      bridgeNonce: bridgeMeta.bridgeNonce,
    });
    activePanelIdRef.current = bridgeMeta.panelId;
  }, [bridgeMeta, descriptor.id, runtime, srcDoc]);

  const firstPendingOrigin = descriptor.pendingOrigins[0] ?? null;

  const handleReload = async () => {
    if (!onReloadExtension || reloading) return;
    setReloading(true);
    try {
      await onReloadExtension(descriptor.id);
    } finally {
      setReloading(false);
    }
  };

  const handleApprovePendingOrigin = async (pending: PendingOriginPrompt) => {
    if (!onApproveOrigin || approvingOrigin) return;
    setApprovingOrigin(pending.origin);
    try {
      await onApproveOrigin(descriptor.id, pending);
    } catch {
      // Failure toast already handled by host callback
    } finally {
      setApprovingOrigin(null);
    }
  };

  return (
    <div
      className="ext-stage-frame-slot"
      style={active ? undefined : { display: 'none' }}
      data-ext-panel-id={descriptor.id}
      aria-hidden={!active}
    >
      {descriptor.sourceKind === 'local_link' && (
        <div className="ext-stage-devbar">
          <div className="ext-stage-devbar-left">
            <span className="ext-badge tone-accent">
              <Link size={10} strokeWidth={1.7} trigger="none" />
              <span>开发链接</span>
            </span>
            {descriptor.sourcePath && (
              <span
                className="ext-stage-devbar-path mono"
                title={descriptor.sourcePath}
              >
                {abbreviateSourcePath(descriptor.sourcePath)}
              </span>
            )}
          </div>
          <div className="ext-stage-devbar-actions">
            {onReloadExtension && (
              <button
                type="button"
                className="btn secondary sm"
                disabled={reloading}
                onClick={() => void handleReload()}
                title="重新加载开发目录扩展"
              >
                <RotateCw size={12} strokeWidth={1.65} trigger="none" />
                <span>{reloading ? '重载中' : 'Reload'}</span>
              </button>
            )}
            {onOpenSettings && descriptor.manifest?.settings?.length ? (
              <button
                type="button"
                className="icon-btn sm"
                onClick={() => onOpenSettings(descriptor.id)}
                title="扩展设置"
                aria-label="扩展设置"
              >
                <Settings size={13} strokeWidth={1.6} trigger="none" />
              </button>
            ) : null}
          </div>
        </div>
      )}

      {runnable && firstPendingOrigin && (
        <div className="ext-stage-origin-bar" role="status">
          <div className="ext-stage-origin-copy">
            <ShieldAlert size={14} strokeWidth={1.7} trigger="none" />
            <span>
              扩展请求访问域名 <strong className="mono">{firstPendingOrigin.origin}</strong>（
              {firstPendingOrigin.methods.join(', ')}）
            </span>
          </div>
          <div className="ext-stage-origin-actions">
            <button
              type="button"
              className="btn primary sm"
              disabled={approvingOrigin === firstPendingOrigin.origin}
              onClick={() => void handleApprovePendingOrigin(firstPendingOrigin)}
            >
              <span>{approvingOrigin === firstPendingOrigin.origin ? '批准中…' : '批准此域名'}</span>
            </button>
            {onOpenSettings && (
              <button
                type="button"
                className="btn secondary sm"
                onClick={() => onOpenSettings(descriptor.id)}
              >
                <span>设置</span>
              </button>
            )}
          </div>
        </div>
      )}

      {descriptor.loadError ? (
        <div className="ext-stage-guard">
          <CircleAlert size={20} strokeWidth={1.6} color="var(--danger-ink)" trigger="none" />
          <h4 className="ext-stage-guard-title">扩展清单加载失败</h4>
          <p className="ext-stage-guard-desc">{descriptor.loadError}</p>
          <div className="ext-stage-guard-actions">
            {onReloadExtension && (
              <button
                type="button"
                className="btn secondary sm"
                onClick={() => void handleReload()}
              >
                <RotateCw size={13} strokeWidth={1.6} trigger="none" />
                <span>重试加载</span>
              </button>
            )}
          </div>
        </div>
      ) : needsConsent ? (
        <div className="ext-stage-guard">
          <ShieldAlert size={22} strokeWidth={1.6} color="var(--warn-ink)" trigger="none" />
          <h4 className="ext-stage-guard-title">需要确认扩展权限后方可运行</h4>
          <p className="ext-stage-guard-desc">
            {descriptor.installed
              ? '检测到该扩展声明的权限清单已发生变化，宿主已自动暂停其后台 Worker 与面板访问，待重新确认后恢复。'
              : '该外部扩展尚未完成首次权限确认，批准后将隔离运行于沙箱中。'}
          </p>
          <div className="ext-stage-guard-actions">
            {onRequestReconsent && (
              <button
                type="button"
                className="btn primary sm"
                onClick={() => onRequestReconsent(descriptor)}
              >
                <span>审查并批准权限</span>
              </button>
            )}
          </div>
        </div>
      ) : !descriptor.installed ? (
        <div className="ext-stage-guard">
          <CircleAlert size={20} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
          <h4 className="ext-stage-guard-title">扩展当前已停用</h4>
          <p className="ext-stage-guard-desc">
            可在「扩展与接入」页面重新启用「{descriptor.name}」以恢复面板与后台同步。
          </p>
        </div>
      ) : loadError ? (
        <div className="ext-stage-guard">
          <CircleAlert size={20} strokeWidth={1.6} color="var(--danger-ink)" trigger="none" />
          <h4 className="ext-stage-guard-title">无法加载沙箱面板</h4>
          <p className="ext-stage-guard-desc">{loadError}</p>
          <div className="ext-stage-guard-actions">
            {onReloadExtension && (
              <button
                type="button"
                className="btn secondary sm"
                onClick={() => void handleReload()}
              >
                <RotateCw size={13} strokeWidth={1.6} trigger="none" />
                <span>重新加载</span>
              </button>
            )}
          </div>
        </div>
      ) : loading || !srcDoc || !bridgeMeta ? (
        <div className="ext-stage-guard">
          <LoaderCircle size={18} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
          <p className="ext-stage-guard-desc">正在加载隔离扩展面板…</p>
        </div>
      ) : (
        <iframe
          key={bridgeMeta.panelId}
          ref={iframeRef}
          className="ext-stage-iframe"
          title={`${descriptor.name} 扩展面板`}
          sandbox="allow-scripts"
          referrerPolicy="no-referrer"
          srcDoc={srcDoc}
          onLoad={() => {
            const win = iframeRef.current?.contentWindow;
            if (!win || !bridgeMeta) return;
            runtime.registerPanel({
              extId: descriptor.id,
              panelId: bridgeMeta.panelId,
              iframeWindow: win,
              bridgeNonce: bridgeMeta.bridgeNonce,
            });
            activePanelIdRef.current = bridgeMeta.panelId;
            void runtime.sendPanelInit(bridgeMeta.panelId, { onlyIfNotSent: true });
          }}
        />
      )}
    </div>
  );
});

export function ExtensionStagePanel({
  activeStageTab,
  openStageTabs,
  extensions,
  runtime,
  theme,
  visible,
  onOpenSettings,
  onApproveOrigin,
  onRequestReconsent,
  onReloadExtension,
}: ExtensionStagePanelProps) {
  const activeExtId = extractExtensionIdFromStageTab(activeStageTab);

  const openExtIds = useMemo(() => {
    const ids = new Set<string>();
    for (const tab of openStageTabs) {
      const id = extractExtensionIdFromStageTab(tab);
      if (id) ids.add(id);
    }
    return ids;
  }, [openStageTabs]);

  const [keepAliveExtIds, setKeepAliveExtIds] = useState<string[]>(() =>
    updateKeepAlivePanelLru([], activeExtId, openExtIds, MAX_KEEPALIVE_EXTENSION_PANELS),
  );
  const [revisionTick, setRevisionTick] = useState(0);

  // Subscribe ONLY to panel revision changes so statusBar updates never re-render frames
  useEffect(() => {
    return runtime.subscribePanelRevisions(() => {
      setRevisionTick((n) => n + 1);
    });
  }, [runtime]);

  useEffect(() => {
    setKeepAliveExtIds((prev) => {
      const next = updateKeepAlivePanelLru(
        prev,
        activeExtId,
        openExtIds,
        MAX_KEEPALIVE_EXTENSION_PANELS,
      );
      if (next.length === prev.length && next.every((id, idx) => id === prev[idx])) {
        return prev;
      }
      return next;
    });
  }, [activeExtId, openExtIds]);

  // Keep DOM order deterministic across LRU recency updates so React never moves
  // an <iframe> node via insertBefore (which per HTML spec reloads the browsing context).
  const stableRenderExtIds = useMemo(
    () => [...keepAliveExtIds].sort(),
    [keepAliveExtIds],
  );

  const extById = useMemo(
    () => new Map(extensions.map((ext) => [ext.id, ext])),
    [extensions],
  );

  // Keep container unmounted when no extension panels are open or kept alive
  if (stableRenderExtIds.length === 0 && !activeExtId) {
    return null;
  }

  const activeDescriptor = activeExtId ? extById.get(activeExtId) ?? null : null;

  return (
    <div
      className="ext-stage-host"
      style={visible ? undefined : { display: 'none' }}
      data-revision-tick={revisionTick}
    >
      {stableRenderExtIds.map((extId) => {
        const desc = extById.get(extId);
        if (!desc) return null;
        return (
          <ExtensionPanelFrame
            key={extId}
            descriptor={desc}
            active={visible && activeExtId === extId}
            runtime={runtime}
            theme={theme}
            revision={runtime.getPanelRevision(extId)}
            onOpenSettings={onOpenSettings}
            onApproveOrigin={onApproveOrigin}
            onRequestReconsent={onRequestReconsent}
            onReloadExtension={onReloadExtension}
          />
        );
      })}
      {visible && activeExtId && !activeDescriptor && (
        <div className="ext-stage-guard">
          <CircleAlert size={20} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
          <h4 className="ext-stage-guard-title">未找到扩展 {activeExtId}</h4>
          <p className="ext-stage-guard-desc">该扩展可能已被移除或尚未扫描加载。</p>
        </div>
      )}
    </div>
  );
}

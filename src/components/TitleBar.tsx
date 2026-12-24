import React, { useEffect, useState } from 'react';
import {
  Copy,
  Download,
  LoaderCircle,
  Menu,
  Minus,
  PanelLeftClose,
  PanelLeftOpen,
  RotateCw,
  Search,
  Square,
  X,
} from 'lucide-react';
import { ipc } from '../lib/ipc';
import {
  closeWindow,
  minimizeWindow,
  startWindowResize,
  toggleMaximizeWindow,
  type ResizeDirection,
  type WindowPlatform,
} from '../lib/window';
import { DecisionCapsule, type DecisionCapsuleItem } from './motion/DecisionCapsule';
import { DaemonStatusPill } from './DaemonStatusPill';
import { TriageInboxPopover, type TriageInboxPopoverProps } from './TriageInboxPopover';
import { KeelBrandMark } from './VendorLogo';
import '../styles/self-debug.css';

export interface TitleBarProps {
  sideCollapsed: boolean;
  isDesktop: boolean;
  platform: WindowPlatform;
  isMaximized: boolean;
  isFullscreen?: boolean;
  modKey: '⌘' | 'Ctrl';
  decisionSessions: DecisionCapsuleItem[];
  activeSessionId?: string | null;
  isChatView?: boolean;
  onToggleSidebar: () => void;
  onOpenMobileSidebar?: () => void;
  onJumpDecision: (sessionId: string) => void;
  onOpenCmdPalette: () => void;
  updateAvailableVersion?: string | null;
  readyToRestartVersion?: string | null;
  installingUpdate?: boolean;
  updateProgressPercent?: number | null;
  onOpenUpdates?: () => void;
  onPromptRestartUpdate?: () => void;
  meshInitialized?: boolean;
  meshOnlineCount?: number;
  meshRemoteOnlineCount?: number;
  meshBestRttMs?: number | null;
  meshChannelSummary?: string | null;
  isMeshView?: boolean;
  onOpenMesh?: () => void;
  triageInboxProps?: Omit<TriageInboxPopoverProps, 'placement' | 'compact'> | null;
  onNotify?: (text: string, tone?: 'emerald' | 'amber') => void;
}

export function TitleBar({
  sideCollapsed,
  isDesktop,
  platform,
  isMaximized,
  modKey,
  decisionSessions,
  activeSessionId,
  isChatView = true,
  onToggleSidebar,
  onOpenMobileSidebar,
  onJumpDecision,
  onOpenCmdPalette,
  updateAvailableVersion = null,
  readyToRestartVersion = null,
  installingUpdate = false,
  updateProgressPercent = null,
  onOpenUpdates,
  onPromptRestartUpdate,
  meshInitialized = false,
  meshOnlineCount = 0,
  meshRemoteOnlineCount,
  meshBestRttMs = null,
  meshChannelSummary = null,
  isMeshView = false,
  onOpenMesh,
  triageInboxProps = null,
  onNotify,
}: TitleBarProps) {
  const sidebarShortcut = modKey === '⌘' ? '⌘B' : 'Ctrl+B';
  const searchShortcut = modKey === '⌘' ? '⌘K' : 'Ctrl+K';
  const showCustomWindowControls = isDesktop && platform === 'windows';
  const hasOnlineRemoteNode =
    meshRemoteOnlineCount != null
      ? meshRemoteOnlineCount > 0
      : meshOnlineCount > 1 || meshBestRttMs != null;
  const [instanceLabel, setInstanceLabel] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void ipc
      .getRuntimeDiagnostics()
      .then((diag) => {
        if (!cancelled) {
          setInstanceLabel(diag.instanceLabel?.trim() || null);
        }
      })
      .catch(() => {
        // ignore if runtime diagnostics unavailable
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!isDesktop) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      const isIKey = e.code === 'KeyI' || e.key.toLowerCase() === 'i';
      if (!isIKey) return;
      const isMacDevtools =
        platform === 'macos' && e.metaKey && e.altKey && !e.ctrlKey && !e.shiftKey;
      const isOtherDevtools =
        platform !== 'macos' && e.ctrlKey && e.shiftKey && !e.metaKey && !e.altKey;
      if (isMacDevtools || isOtherDevtools) {
        e.preventDefault();
        void ipc.toggleDevtools().catch(() => {});
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [isDesktop, platform]);

  const handleBarDoubleClick = (e: React.MouseEvent<HTMLElement>) => {
    const target = e.target as HTMLElement | null;
    if (
      target?.closest(
        'button, .dec-capsule-wrap, .dec-popover, .ois-inbox-root, .ois-inbox-popover, .daemon-status-pill',
      )
    )
      return;
    // In Tauri v2, elements carrying data-tauri-drag-region already invoke toggle_maximize on mousedown detail===2.
    if (isDesktop && target?.hasAttribute('data-tauri-drag-region')) return;
    void toggleMaximizeWindow();
  };

  const stopInteractiveDrag = (e: React.SyntheticEvent) => {
    e.stopPropagation();
  };

  return (
    <header
      className="titlebar"
      data-tauri-drag-region
      onDoubleClick={handleBarDoubleClick}
    >
      <div className="titlebar-left" data-tauri-drag-region>
        {onOpenMobileSidebar && (
          <button
            type="button"
            className="icon-btn action-icon titlebar-menu-btn"
            aria-label="打开菜单"
            title="打开菜单"
            onMouseDown={stopInteractiveDrag}
            onPointerDown={stopInteractiveDrag}
            onClick={onOpenMobileSidebar}
          >
            <Menu size={15} strokeWidth={1.6} />
          </button>
        )}
        <span className="brand-lockup" data-tauri-drag-region>
          <KeelBrandMark size={18} />
          <span>Keel</span>
        </span>
        {instanceLabel && (
          <span
            className="instance-pill"
            data-tauri-drag-region
            title={`隔离调试实例 · ${instanceLabel}`}
          >
            <span className="instance-pill-dot" aria-hidden="true" />
            <span>{instanceLabel}</span>
          </span>
        )}
        <button
          type="button"
          className="icon-btn action-icon titlebar-collapse-btn"
          aria-label={sideCollapsed ? '展开侧栏' : '收拢侧栏'}
          title={`${sideCollapsed ? '展开侧栏' : '收拢侧栏'} (${sidebarShortcut})`}
          onMouseDown={stopInteractiveDrag}
          onPointerDown={stopInteractiveDrag}
          onClick={onToggleSidebar}
        >
          {sideCollapsed ? (
            <PanelLeftOpen size={15} strokeWidth={1.6} />
          ) : (
            <PanelLeftClose size={15} strokeWidth={1.6} />
          )}
        </button>
      </div>

      <div className="titlebar-center" data-tauri-drag-region>
        <DecisionCapsule
          sessions={decisionSessions}
          activeSessionId={activeSessionId}
          isChatView={isChatView}
          onJump={onJumpDecision}
        />
      </div>

      <div className="titlebar-right" data-tauri-drag-region>
        <DaemonStatusPill onNotify={onNotify} />

        {(installingUpdate || readyToRestartVersion || updateAvailableVersion) &&
          (onPromptRestartUpdate || onOpenUpdates) && (
            <button
              type="button"
              className={`update-pill ${
                installingUpdate ? 'installing' : readyToRestartVersion ? 'ready' : ''
              }`}
              title={
                installingUpdate
                  ? '正在下载并校验更新，点击查看详情'
                  : readyToRestartVersion
                  ? `已下载 v${readyToRestartVersion.replace(/^v/i, '')}，点击确认并重启更新`
                  : `发现新版本 v${updateAvailableVersion?.replace(/^v/i, '') ?? ''}，点击打开在线更新`
              }
              aria-label={
                installingUpdate
                  ? '正在安装更新'
                  : readyToRestartVersion
                  ? `已下载 v${readyToRestartVersion.replace(/^v/i, '')}，重启更新`
                  : `发现新版本 v${updateAvailableVersion?.replace(/^v/i, '') ?? ''}`
              }
              onMouseDown={stopInteractiveDrag}
              onPointerDown={stopInteractiveDrag}
              onClick={() => {
                if (!installingUpdate && readyToRestartVersion && onPromptRestartUpdate) {
                  onPromptRestartUpdate();
                  return;
                }
                onOpenUpdates?.();
              }}
            >
              {installingUpdate ? (
                <>
                  <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" />
                  <span>
                    更新中
                    {updateProgressPercent != null && Number.isFinite(updateProgressPercent)
                      ? ` ${Math.round(updateProgressPercent)}%`
                      : '…'}
                  </span>
                </>
              ) : readyToRestartVersion ? (
                <>
                  <span className="update-pill-dot" aria-hidden="true" />
                  <RotateCw size={12} strokeWidth={1.7} />
                  <span>已下载 v{readyToRestartVersion.replace(/^v/i, '')} · 重启更新</span>
                </>
              ) : (
                <>
                  <span className="update-pill-dot" aria-hidden="true" />
                  <Download size={12} strokeWidth={1.7} />
                  <span>发现新版本 v{updateAvailableVersion?.replace(/^v/i, '')}</span>
                </>
              )}
            </button>
          )}

        {meshInitialized && hasOnlineRemoteNode && onOpenMesh && (
          <button
            type="button"
            className={`mesh-title-pill ${isMeshView ? 'active' : ''}`}
            title={
              [
                `Keel Connect · ${meshOnlineCount} 台设备在线`,
                meshChannelSummary || null,
                meshBestRttMs != null ? `延迟 ${meshBestRttMs}ms` : null,
              ]
                .filter(Boolean)
                .join(' · ')
            }
            aria-label={
              [
                `打开 Keel Connect（${meshOnlineCount} 台设备在线`,
                meshChannelSummary ? `，${meshChannelSummary}` : '',
                meshBestRttMs != null ? `，延迟 ${meshBestRttMs}ms` : '',
                '）',
              ].join('')
            }
            onMouseDown={stopInteractiveDrag}
            onPointerDown={stopInteractiveDrag}
            onClick={onOpenMesh}
          >
            <span
              className={`mesh-dot ${meshOnlineCount > 0 ? 'ok' : 'muted'}`}
              aria-hidden="true"
            />
            <span className="mesh-title-pill-count mono">{meshOnlineCount}</span>
            {meshBestRttMs != null && (
              <>
                <span className="mesh-title-pill-sep" aria-hidden="true">·</span>
                <span className="mesh-title-pill-rtt mono">{meshBestRttMs}ms</span>
              </>
            )}
          </button>
        )}

        {triageInboxProps && (
          <TriageInboxPopover
            {...triageInboxProps}
            placement="bottom-right"
            compact
          />
        )}

        <button
          type="button"
          className="cmd-trigger action-icon"
          aria-label="搜索与命令"
          title={`搜索与命令 (${searchShortcut})`}
          onMouseDown={stopInteractiveDrag}
          onPointerDown={stopInteractiveDrag}
          onClick={onOpenCmdPalette}
        >
          <Search size={14} strokeWidth={1.6} />
          <kbd className="kbd">{searchShortcut}</kbd>
        </button>

        {showCustomWindowControls && (
          <>
            <span className="titlebar-sep" aria-hidden="true" />
            <div className="win-controls" role="group" aria-label="窗口控制">
              <button
                type="button"
                className="win-ctl-btn"
                aria-label="最小化"
                title="最小化"
                onMouseDown={stopInteractiveDrag}
                onPointerDown={stopInteractiveDrag}
                onClick={() => void minimizeWindow()}
              >
                <Minus size={14} strokeWidth={1.6} />
              </button>
              <button
                type="button"
                className="win-ctl-btn"
                aria-label={isMaximized ? '还原窗口' : '最大化'}
                title={isMaximized ? '还原窗口' : '最大化'}
                onMouseDown={stopInteractiveDrag}
                onPointerDown={stopInteractiveDrag}
                onClick={() => void toggleMaximizeWindow()}
              >
                {isMaximized ? (
                  <Copy size={12} strokeWidth={1.6} />
                ) : (
                  <Square size={12} strokeWidth={1.6} />
                )}
              </button>
              <button
                type="button"
                className="win-ctl-btn close"
                aria-label="关闭窗口"
                title="关闭"
                onMouseDown={stopInteractiveDrag}
                onPointerDown={stopInteractiveDrag}
                onClick={() => void closeWindow()}
              >
                <X size={14} strokeWidth={1.6} />
              </button>
            </div>
          </>
        )}
      </div>
    </header>
  );
}

const RESIZE_DIRECTIONS: ReadonlyArray<{ dir: ResizeDirection; cls: string }> = [
  { dir: 'North', cls: 'win-resize-n' },
  { dir: 'South', cls: 'win-resize-s' },
  { dir: 'East', cls: 'win-resize-e' },
  { dir: 'West', cls: 'win-resize-w' },
  { dir: 'NorthEast', cls: 'win-resize-ne' },
  { dir: 'NorthWest', cls: 'win-resize-nw' },
  { dir: 'SouthEast', cls: 'win-resize-se' },
  { dir: 'SouthWest', cls: 'win-resize-sw' },
];

export interface WindowResizeHandlesProps {
  isDesktop: boolean;
  platform: WindowPlatform;
  isMaximized: boolean;
}

export function WindowResizeHandles({ isDesktop, platform, isMaximized }: WindowResizeHandlesProps) {
  // Only frameless Windows builds need custom webview resize strips; macOS and Linux use native OS borders.
  if (!isDesktop || platform !== 'windows' || isMaximized) return null;

  return (
    <>
      {RESIZE_DIRECTIONS.map(({ dir, cls }) => (
        <div
          key={dir}
          aria-hidden="true"
          className={`win-resize-handle ${cls}`}
          onPointerDown={(e) => {
            if (e.button !== 0) return;
            e.preventDefault();
            void startWindowResize(dir);
          }}
        />
      ))}
    </>
  );
}

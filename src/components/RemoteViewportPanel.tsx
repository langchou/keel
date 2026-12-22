import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Cable,
  Check,
  ChevronDown,
  ChevronUp,
  CircleStop,
  Copy,
  ExternalLink,
  Eye,
  Laptop,
  LoaderCircle,
  Maximize,
  Minimize,
  Monitor,
  MonitorPlay,
  Mouse,
  Play,
  Plus,
  Power,
  RotateCw,
  Server,
  ShieldAlert,
  ShieldLock,
  Sliders,
  Trash,
  Waypoints,
  WifiOff,
  X,
  Zap,
} from 'kubai-icons-react/line';
import { keyboardCodeToHidUsage, keyboardModifiersMask } from '../lib/hidKeyMap';
import { useImeGuard } from '../lib/ime';
import { ipc, subscribeEvent } from '../lib/ipc';
import { formatMeshNodePathTelemetry } from '../lib/meshDisplay';
import {
  KeelViewportRenderer,
  type ViewportRenderMetrics,
} from '../lib/webCodecsViewport';
import type {
  ActiveTunnelRecord,
  DesktopCursorEventPayload,
  DesktopFrameEventPayload,
  DesktopInputEventKind,
  DesktopMediaStatusSnapshot,
  MeshNodeRecord,
  SendDesktopInputRequest,
} from '../types/ipc';

interface TunnelPreset {
  remotePort: number;
  defaultLocalPort: number;
  label: string;
}

const DEFAULT_TUNNEL_PRESETS: ReadonlyArray<TunnelPreset> = [
  { remotePort: 5173, defaultLocalPort: 15173, label: 'Vite Dev Server' },
  { remotePort: 3000, defaultLocalPort: 13000, label: 'Web App Preview' },
];

export interface RemoteViewportPanelProps {
  nodes: MeshNodeRecord[];
  selectedNodeId: string | null;
  onSelectNode: (nodeId: string) => void;
  onOpenMeshView: () => void;
  onOpenExternalUrl?: (url: string) => void;
  onNotify: (text: string, tone?: 'emerald' | 'amber') => void;
  desktopStatus?: DesktopMediaStatusSnapshot | null;
  onDesktopStatusChange?: (next: DesktopMediaStatusSnapshot) => void;
}

let globalDesktopInputSeq = 0;

function nextDesktopInputSeq(): number {
  globalDesktopInputSeq = globalDesktopInputSeq >= 0x7fffffff ? 1 : globalDesktopInputSeq + 1;
  return globalDesktopInputSeq;
}

function isKillSwitchKeyEvent(e: {
  metaKey: boolean;
  ctrlKey: boolean;
  shiftKey: boolean;
  key: string;
  code: string;
}): boolean {
  return (
    (e.metaKey || e.ctrlKey) &&
    e.shiftKey &&
    (e.key === 'Escape' || e.code === 'Escape')
  );
}

function clampInt16(val: number): number {
  if (!Number.isFinite(val)) return 0;
  return Math.max(-32768, Math.min(32767, Math.round(val)));
}

function formatNodeOs(node: MeshNodeRecord): string {
  const osLower = node.os.toLowerCase();
  const osName =
    osLower === 'macos' || osLower === 'darwin'
      ? 'Mac'
      : osLower === 'windows' || osLower === 'win32'
      ? 'Win'
      : osLower === 'linux'
      ? 'Linux'
      : node.os;
  const cleanArch = (node.arch ?? '').trim();
  if (!cleanArch || cleanArch.toLowerCase() === 'unknown') {
    return osName;
  }
  return `${osName} ${cleanArch}`;
}

function formatPathBadge(node: MeshNodeRecord): {
  label: string;
  tone: 'ok' | 'accent' | 'warn' | 'muted';
  title: string;
} {
  const info = formatMeshNodePathTelemetry(node, { localLabel: '本机直连' });
  return { label: info.label, tone: info.tone, title: info.title };
}

function formatDecoderLabel(
  backend?: ViewportRenderMetrics['decoderBackend'] | null,
  fallbackCodec?: string,
): string {
  if (backend === 'webcodecs-h264') return 'WebCodecs H.264';
  if (backend === 'image-bitmap-jpeg') return 'JPEG';
  if (backend === 'telemetry-canvas') return 'Telemetry';
  if (fallbackCodec === 'h264') return 'WebCodecs H.264';
  if (fallbackCodec === 'jpeg') return 'JPEG';
  return 'Telemetry';
}

function parseRemoteTarget(raw: string): { remoteHost: string; remotePort: number } | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (/^\d{1,5}$/.test(trimmed)) {
    const port = Number.parseInt(trimmed, 10);
    return Number.isInteger(port) ? { remoteHost: '127.0.0.1', remotePort: port } : null;
  }
  const ipv6Match = /^\[([^\]]+)\]:(\d{1,5})$/.exec(trimmed);
  if (ipv6Match) {
    return {
      remoteHost: ipv6Match[1].trim(),
      remotePort: Number.parseInt(ipv6Match[2], 10),
    };
  }
  const lastColon = trimmed.lastIndexOf(':');
  if (lastColon > 0 && lastColon < trimmed.length - 1) {
    const hostPart = trimmed.slice(0, lastColon).trim();
    const portPart = trimmed.slice(lastColon + 1).trim();
    if (/^\d{1,5}$/.test(portPart)) {
      return {
        remoteHost: hostPart || '127.0.0.1',
        remotePort: Number.parseInt(portPart, 10),
      };
    }
  }
  return null;
}

function cleanIpcError(err: unknown): string {
  return String(err ?? '未知错误')
    .replace(/^Error:\s*/i, '')
    .trim();
}

function getCanvasContentRect(
  canvas: HTMLCanvasElement,
  container: HTMLElement | null,
): {
  canvasLeft: number;
  canvasTop: number;
  offsetX: number;
  offsetY: number;
  renderW: number;
  renderH: number;
} {
  const cRect = canvas.getBoundingClientRect();
  const wRect = container ? container.getBoundingClientRect() : cRect;
  const cw = cRect.width;
  const ch = cRect.height;
  const intrinsicW = canvas.width || cw || 1;
  const intrinsicH = canvas.height || ch || 1;

  let renderW = cw;
  let renderH = ch;
  let innerX = 0;
  let innerY = 0;

  if (cw > 0 && ch > 0 && intrinsicW > 0 && intrinsicH > 0) {
    const scale = Math.min(cw / intrinsicW, ch / intrinsicH);
    renderW = intrinsicW * scale;
    renderH = intrinsicH * scale;
    innerX = (cw - renderW) / 2;
    innerY = (ch - renderH) / 2;
  }

  return {
    canvasLeft: cRect.left + innerX,
    canvasTop: cRect.top + innerY,
    offsetX: cRect.left - wRect.left + innerX,
    offsetY: cRect.top - wRect.top + innerY,
    renderW,
    renderH,
  };
}

export function RemoteViewportPanel({
  nodes,
  selectedNodeId,
  onSelectNode,
  onOpenMeshView,
  onOpenExternalUrl,
  onNotify,
  desktopStatus,
  onDesktopStatusChange,
}: RemoteViewportPanelProps) {
  const tunnelIme = useImeGuard();

  // M4 Desktop Media Viewport state
  const [internalDesktopStatus, setInternalDesktopStatus] = useState<DesktopMediaStatusSnapshot | null>(null);
  const [viewportBusy, setViewportBusy] = useState<string | null>(null);
  const [viewportError, setViewportError] = useState<string | null>(null);
  const [simLossEnabled, setSimLossEnabled] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [showHudOverlay, setShowHudOverlay] = useState(false);
  const [toolsMenuOpen, setToolsMenuOpen] = useState(false);
  const [tunnelsExpanded, setTunnelsExpanded] = useState(false);
  const [hasReceivedFrame, setHasReceivedFrame] = useState(false);
  const [frameWaitTimedOut, setFrameWaitTimedOut] = useState(false);
  const [renderMetrics, setRenderMetrics] = useState<ViewportRenderMetrics | null>(null);
  const [measuredCursorHz, setMeasuredCursorHz] = useState<number>(0);
  const [isCanvasFocused, setIsCanvasFocused] = useState(false);
  const [inputSuppressedUntilMs, setInputSuppressedUntilMs] = useState(0);

  // M3 Loopback Port Tunnel state (preserved unchanged)
  const [activeTunnels, setActiveTunnels] = useState<ActiveTunnelRecord[]>([]);
  const [dismissedPresets, setDismissedPresets] = useState<number[]>([]);
  const [loadingTunnels, setLoadingTunnels] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [copiedTunnelId, setCopiedTunnelId] = useState<string | null>(null);
  const [tunnelError, setTunnelError] = useState<string | null>(null);
  const [remoteTargetDraft, setRemoteTargetDraft] = useState('');
  const [localPortDraft, setLocalPortDraft] = useState('');

  // Live canvas, renderer, cursor overlay, and IME capture refs
  const canvasWrapRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const imeInputRef = useRef<HTMLTextAreaElement | null>(null);
  const cursorElRef = useRef<HTMLDivElement | null>(null);
  const toolsMenuRef = useRef<HTMLDivElement | null>(null);
  const autoConnectGrantRef = useRef<string | null>(null);
  const waitingPeerGrantRef = useRef<string | null>(null);
  const rendererRef = useRef<KeelViewportRenderer | null>(null);
  const activeSessionIdRef = useRef<number | null>(null);
  const lastMetricsEmitMsRef = useRef<number>(0);
  const lastPointerMoveMsRef = useRef<number>(0);
  const composingRef = useRef<boolean>(false);
  const cursorTickCountRef = useRef<number>(0);
  const lastCursorNormRef = useRef<{ xNorm: number; yNorm: number; visible: boolean } | null>(null);

  const effectiveDesktopStatus =
    desktopStatus !== undefined ? desktopStatus : internalDesktopStatus;

  const applyDesktopStatus = useCallback(
    (next: DesktopMediaStatusSnapshot) => {
      setInternalDesktopStatus(next);
      onDesktopStatusChange?.(next);
    },
    [onDesktopStatusChange],
  );

  // Hydrate initial desktop status if absent, and subscribe when uncontrolled
  useEffect(() => {
    let active = true;
    if (desktopStatus == null) {
      ipc
        .meshDesktopStatus()
        .then((snap) => {
          if (active) applyDesktopStatus(snap);
        })
        .catch(() => {});
    }
    if (desktopStatus !== undefined) {
      return () => {
        active = false;
      };
    }
    let unlisten: (() => void) | null = null;
    void subscribeEvent<DesktopMediaStatusSnapshot>('mesh:desktop-status', (snap) => {
      if (active) applyDesktopStatus(snap);
    }).then((fn) => {
      if (!active) {
        fn();
      } else {
        unlisten = fn;
      }
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [desktopStatus, applyDesktopStatus]);

  const candidateNodes = useMemo(
    () =>
      nodes.filter(
        (n) => !n.isRevoked && n.role.toLowerCase() !== 'mobile',
      ),
    [nodes],
  );

  const onlineNodes = useMemo(
    () => candidateNodes.filter((n) => n.online),
    [candidateNodes],
  );

  const preferredDefault = useMemo(
    () =>
      onlineNodes.find((n) => !n.isSelf) ??
      onlineNodes[0] ??
      candidateNodes[0] ??
      null,
    [onlineNodes, candidateNodes],
  );

  const targetNode = useMemo(
    () =>
      candidateNodes.find((n) => n.nodeId === selectedNodeId) ??
      preferredDefault,
    [candidateNodes, selectedNodeId, preferredDefault],
  );

  const isSuperNode = Boolean(targetNode?.role.toLowerCase().includes('super'));
  const pathInfo = targetNode ? formatPathBadge(targetNode) : null;

  const targetGrant = useMemo(() => {
    if (!targetNode || !effectiveDesktopStatus) return null;
    return (
      effectiveDesktopStatus.activeGrants.find((g) => g.peerNodeId === targetNode.nodeId) ?? null
    );
  }, [effectiveDesktopStatus, targetNode]);

  const targetPending = useMemo(() => {
    if (!targetNode || !effectiveDesktopStatus) return null;
    return (
      effectiveDesktopStatus.pendingRequests.find((r) => r.peerNodeId === targetNode.nodeId) ?? null
    );
  }, [effectiveDesktopStatus, targetNode]);

  const activeViewport = effectiveDesktopStatus?.activeViewport ?? null;
  const isStreamingTarget = Boolean(
    activeViewport && targetNode && activeViewport.targetNodeId === targetNode.nodeId,
  );
  const activeMode: 'idle' | 'view_only' | 'control' = useMemo(() => {
    if (isStreamingTarget && activeViewport) {
      return activeViewport.mode === 'control' ? 'control' : 'view_only';
    }
    if (targetGrant) {
      return targetGrant.mode === 'control' ? 'control' : 'view_only';
    }
    return 'idle';
  }, [isStreamingTarget, activeViewport, targetGrant]);

  const isControlLive = Boolean(
    isStreamingTarget && activeViewport && activeViewport.mode === 'control',
  );
  const hasAnyActiveDesktopSession = Boolean(
    activeViewport || (effectiveDesktopStatus?.activeGrants.length ?? 0) > 0,
  );
  const isRelayDegraded = Boolean(
    isStreamingTarget && (renderMetrics?.relayDegraded ?? activeViewport?.relayDegraded),
  );

  // Sync ref for event filtering
  useEffect(() => {
    activeSessionIdRef.current = isStreamingTarget && activeViewport ? activeViewport.sessionId : null;
  }, [isStreamingTarget, activeViewport]);

  // Clear local error when switching target node
  useEffect(() => {
    setViewportError(null);
    setTunnelError(null);
    setToolsMenuOpen(false);
  }, [targetNode?.nodeId]);

  // Surface remote rejection / encoder errors emitted via desktop status
  useEffect(() => {
    if (effectiveDesktopStatus?.lastError) {
      setViewportError(effectiveDesktopStatus.lastError);
    }
  }, [effectiveDesktopStatus?.lastError]);

  // Close overflow tools popover on outside click / Escape
  useEffect(() => {
    if (!toolsMenuOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (toolsMenuRef.current && !toolsMenuRef.current.contains(e.target as Node)) {
        setToolsMenuOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setToolsMenuOpen(false);
    };
    window.addEventListener('pointerdown', onPointerDown, true);
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.removeEventListener('pointerdown', onPointerDown, true);
      window.removeEventListener('keydown', onKeyDown, true);
    };
  }, [toolsMenuOpen]);

  // Auto-start stream immediately once a remote peer approves our pending consent request
  useEffect(() => {
    if (targetPending && targetNode) {
      waitingPeerGrantRef.current = targetNode.nodeId;
    }
  }, [targetPending, targetNode]);

  useEffect(() => {
    if (!targetNode || !targetGrant || isStreamingTarget || viewportBusy) return;
    if (waitingPeerGrantRef.current !== targetNode.nodeId) return;
    if (autoConnectGrantRef.current === targetGrant.grantId) return;
    autoConnectGrantRef.current = targetGrant.grantId;
    waitingPeerGrantRef.current = null;
    setViewportBusy('view');
    setViewportError(null);
    void ipc
      .meshStartDesktopStream({
        nodeId: targetNode.nodeId,
        grantId: targetGrant.grantId,
        simulatedLossPermille: simLossEnabled ? 30 : 0,
      })
      .then(() => ipc.meshDesktopStatus())
      .then((snap) => {
        applyDesktopStatus(snap);
      })
      .catch((err) => {
        const msg = cleanIpcError(err);
        setViewportError(msg);
        onNotify(`建立远端桌面流失败：${msg}`, 'amber');
      })
      .finally(() => {
        setViewportBusy(null);
      });
  }, [targetNode, targetGrant, isStreamingTarget, viewportBusy, simLossEnabled, applyDesktopStatus, onNotify]);

  // Detect stalled remote session when signaling connected but 0 frames arrive within 5s
  useEffect(() => {
    if (!isStreamingTarget || !activeViewport) {
      setHasReceivedFrame(false);
      setFrameWaitTimedOut(false);
      return;
    }
    if (hasReceivedFrame) {
      setFrameWaitTimedOut(false);
      return;
    }
    const timer = window.setTimeout(() => {
      setFrameWaitTimedOut(true);
    }, 5000);
    return () => window.clearTimeout(timer);
  }, [isStreamingTarget, activeViewport?.sessionId, hasReceivedFrame]);

  // Helper to update GPU-composited 120Hz hardware cursor overlay without React re-renders
  const applyCursorTransform = useCallback(() => {
    const el = cursorElRef.current;
    const canvas = canvasRef.current;
    const last = lastCursorNormRef.current;
    if (!el || !canvas || !last) return;
    if (!last.visible) {
      el.style.opacity = '0';
      return;
    }
    const rect = getCanvasContentRect(canvas, canvasWrapRef.current);
    if (rect.renderW <= 0 || rect.renderH <= 0) return;
    const nx = Math.max(0, Math.min(1, last.xNorm / 65535));
    const ny = Math.max(0, Math.min(1, last.yNorm / 65535));
    const px = rect.offsetX + nx * rect.renderW;
    const py = rect.offsetY + ny * rect.renderH;
    el.style.opacity = '1';
    el.style.transform = `translate3d(${px.toFixed(1)}px, ${py.toFixed(1)}px, 0)`;
  }, []);

  // Re-align hardware cursor overlay on container resize or frame resolution changes
  useEffect(() => {
    if (!isStreamingTarget) return;
    applyCursorTransform();
    const wrap = canvasWrapRef.current;
    if (!wrap || typeof ResizeObserver === 'undefined') return;
    let rafId: number | null = null;
    const ro = new ResizeObserver(() => {
      if (rafId !== null) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        applyCursorTransform();
      });
    });
    ro.observe(wrap);
    return () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      ro.disconnect();
    };
  }, [isStreamingTarget, isFullscreen, renderMetrics?.width, renderMetrics?.height, applyCursorTransform]);

  // Initialize KeelViewportRenderer & subscribe to `mesh:desktop-frame` + `mesh:desktop-cursor`
  useEffect(() => {
    if (!isStreamingTarget || !activeViewport) {
      rendererRef.current?.dispose();
      rendererRef.current = null;
      lastCursorNormRef.current = null;
      setRenderMetrics(null);
      setMeasuredCursorHz(0);
      setIsCanvasFocused(false);
      return;
    }

    const canvas = canvasRef.current;
    if (!canvas) return;

    const renderer = new KeelViewportRenderer(canvas, {
      onPliNeeded: () => {
        void ipc.meshRequestDesktopKeyframe().catch(() => {});
      },
      onMetrics: (metrics) => {
        const now = performance.now();
        if (now - lastMetricsEmitMsRef.current >= 100) {
          lastMetricsEmitMsRef.current = now;
          setRenderMetrics(metrics);
        }
      },
    });
    rendererRef.current = renderer;

    let alive = true;
    let unlistenFrame: (() => void) | null = null;
    let unlistenCursor: (() => void) | null = null;

    void subscribeEvent<DesktopFrameEventPayload>('mesh:desktop-frame', (payload) => {
      if (!alive) return;
      if (activeSessionIdRef.current !== null && payload.sessionId !== activeSessionIdRef.current) {
        return;
      }
      setHasReceivedFrame(true);
      void renderer.renderFrame(payload);
    }).then((fn) => {
      if (!alive) {
        fn();
      } else {
        unlistenFrame = fn;
      }
    });

    void subscribeEvent<DesktopCursorEventPayload>('mesh:desktop-cursor', (payload) => {
      if (!alive) return;
      if (activeSessionIdRef.current !== null && payload.sessionId !== activeSessionIdRef.current) {
        return;
      }
      lastCursorNormRef.current = {
        xNorm: payload.xNorm,
        yNorm: payload.yNorm,
        visible: payload.visible,
      };
      cursorTickCountRef.current += 1;
      applyCursorTransform();
    }).then((fn) => {
      if (!alive) {
        fn();
      } else {
        unlistenCursor = fn;
      }
    });

    // Measure decoupled cursor Hz every 500ms without re-rendering per cursor tick
    cursorTickCountRef.current = 0;
    const hzTimer = window.setInterval(() => {
      const count = cursorTickCountRef.current;
      cursorTickCountRef.current = 0;
      if (count > 0) {
        setMeasuredCursorHz(Math.min(240, Math.round(count * 2)));
      }
    }, 500);

    return () => {
      alive = false;
      window.clearInterval(hzTimer);
      unlistenFrame?.();
      unlistenCursor?.();
      renderer.dispose();
      if (rendererRef.current === renderer) {
        rendererRef.current = null;
      }
    };
  }, [isStreamingTarget, activeViewport?.sessionId, applyCursorTransform]);

  // Send interactive remote input over `keel/rpc/1` when control is live
  const dispatchDesktopInput = useCallback(
    (
      kind: DesktopInputEventKind,
      fields?: Omit<SendDesktopInputRequest, 'grantId' | 'sessionId' | 'inputSeq' | 'kind'>,
    ) => {
      if (!activeViewport) return;
      if (kind !== 'release_all_keys' && activeViewport.mode !== 'control') return;
      const grantId = targetGrant?.grantId ?? activeViewport.grantId;
      if (!grantId) return;

      const req: SendDesktopInputRequest = {
        grantId,
        sessionId: activeViewport.sessionId,
        inputSeq: nextDesktopInputSeq(),
        kind,
        ...fields,
      };
      void ipc
        .meshSendDesktopInput(req)
        .then((res) => {
          if (res.suppressedByPhysicalInput && res.physicalSuppressRemainingMs > 0) {
            setInputSuppressedUntilMs(Date.now() + res.physicalSuppressRemainingMs);
          }
        })
        .catch(() => {});
    },
    [activeViewport, targetGrant?.grantId],
  );

  // Automatic `release_all_keys` on tab hidden (`visibilitychange`) or OS window blur
  useEffect(() => {
    if (!isControlLive) return;
    const handleVisibilityChange = () => {
      if (document.hidden) {
        dispatchDesktopInput('release_all_keys');
        setIsCanvasFocused(false);
      }
    };
    const handleWindowBlur = () => {
      dispatchDesktopInput('release_all_keys');
      setIsCanvasFocused(false);
    };
    document.addEventListener('visibilitychange', handleVisibilityChange);
    window.addEventListener('blur', handleWindowBlur);
    return () => {
      document.removeEventListener('visibilitychange', handleVisibilityChange);
      window.removeEventListener('blur', handleWindowBlur);
    };
  }, [isControlLive, dispatchDesktopInput]);

  // Clear local physical suppression indicator after deadline expires
  useEffect(() => {
    if (inputSuppressedUntilMs <= Date.now()) return;
    const remaining = Math.max(50, inputSuppressedUntilMs - Date.now());
    const timer = window.setTimeout(() => {
      setInputSuppressedUntilMs(0);
    }, remaining);
    return () => window.clearTimeout(timer);
  }, [inputSuppressedUntilMs]);

  // Exit fullscreen on plain Escape when NOT in active control mode
  useEffect(() => {
    if (!isFullscreen || isControlLive) return;
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.metaKey && !e.ctrlKey && !e.shiftKey) {
        setIsFullscreen(false);
      }
    };
    window.addEventListener('keydown', onEsc);
    return () => window.removeEventListener('keydown', onEsc);
  }, [isFullscreen, isControlLive]);

  // Non-passive wheel listener on `<canvas>` so remote scroll never scrolls the host stage
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !isControlLive) return;
    const onNativeWheel = (e: WheelEvent) => {
      e.preventDefault();
      e.stopPropagation();
      dispatchDesktopInput('wheel', {
        dx: clampInt16(e.deltaX),
        dy: clampInt16(e.deltaY),
        precisePixels: e.deltaMode === 0,
      });
    };
    canvas.addEventListener('wheel', onNativeWheel, { passive: false });
    return () => {
      canvas.removeEventListener('wheel', onNativeWheel);
    };
  }, [isControlLive, dispatchDesktopInput]);

  const computeNormalizedPointer = useCallback(
    (clientX: number, clientY: number): { xNorm: number; yNorm: number } | null => {
      const canvas = canvasRef.current;
      if (!canvas) return null;
      const rect = getCanvasContentRect(canvas, canvasWrapRef.current);
      if (rect.renderW <= 0 || rect.renderH <= 0) return null;
      const nx = (clientX - rect.canvasLeft) / rect.renderW;
      const ny = (clientY - rect.canvasTop) / rect.renderH;
      return {
        xNorm: Math.round(Math.max(0, Math.min(1, nx)) * 65535),
        yNorm: Math.round(Math.max(0, Math.min(1, ny)) * 65535),
      };
    },
    [],
  );

  const handleCanvasPointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!isControlLive) return;
    const now = performance.now();
    // Throttle pointer_move_abs to ~60Hz (16ms)
    if (now - lastPointerMoveMsRef.current < 16) return;
    lastPointerMoveMsRef.current = now;
    const norm = computeNormalizedPointer(e.clientX, e.clientY);
    if (!norm) return;
    dispatchDesktopInput('pointer_move_abs', {
      displayId: 0,
      xNorm: norm.xNorm,
      yNorm: norm.yNorm,
    });
  };

  const handleCanvasPointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!isControlLive) return;
    e.preventDefault();
    // Focus hidden IME capture textarea so CJK compositionend works natively on macOS/Windows/Linux
    if (imeInputRef.current) {
      imeInputRef.current.focus({ preventScroll: true });
    } else {
      canvasRef.current?.focus({ preventScroll: true });
    }
    setIsCanvasFocused(true);

    const norm = computeNormalizedPointer(e.clientX, e.clientY);
    if (norm) {
      lastPointerMoveMsRef.current = performance.now();
      dispatchDesktopInput('pointer_move_abs', {
        displayId: 0,
        xNorm: norm.xNorm,
        yNorm: norm.yNorm,
      });
    }
    dispatchDesktopInput('mouse_button', {
      button: Math.max(0, Math.min(255, e.button)),
      pressed: true,
    });
  };

  const handleCanvasPointerUp = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!isControlLive) return;
    e.preventDefault();
    dispatchDesktopInput('mouse_button', {
      button: Math.max(0, Math.min(255, e.button)),
      pressed: false,
    });
  };

  const handleControlKeyDown = (e: React.KeyboardEvent<HTMLElement>) => {
    if (!isControlLive) return;
    // Never swallow Cmd/Ctrl+Shift+Esc so local panic kill-switch always fires immediately
    if (isKillSwitchKeyEvent(e)) return;
    if (composingRef.current || e.nativeEvent.isComposing || e.keyCode === 229) return;

    const usbHidUsage = keyboardCodeToHidUsage(e.code);
    if (usbHidUsage === 0) return;

    e.preventDefault();
    e.stopPropagation();
    dispatchDesktopInput('key', {
      usbHidUsage,
      pressed: true,
      modifiers: keyboardModifiersMask(e),
    });
  };

  const handleControlKeyUp = (e: React.KeyboardEvent<HTMLElement>) => {
    if (!isControlLive) return;
    if (isKillSwitchKeyEvent(e)) return;
    if (composingRef.current || e.nativeEvent.isComposing || e.keyCode === 229) return;

    const usbHidUsage = keyboardCodeToHidUsage(e.code);
    if (usbHidUsage === 0) return;

    e.preventDefault();
    e.stopPropagation();
    dispatchDesktopInput('key', {
      usbHidUsage,
      pressed: false,
      modifiers: keyboardModifiersMask(e),
    });
  };

  const handleCompositionStart = () => {
    composingRef.current = true;
  };

  const handleCompositionEnd = (e: React.CompositionEvent<HTMLElement>) => {
    composingRef.current = false;
    if (!isControlLive) return;
    const text = e.data;
    if (text) {
      dispatchDesktopInput('ime_commit_text', {
        utf8Text: text,
      });
    }
    if (imeInputRef.current) {
      imeInputRef.current.value = '';
    }
  };

  const handleSurfaceBlur = (e: React.FocusEvent<HTMLElement>) => {
    const nextFocused = e.relatedTarget as Node | null;
    if (nextFocused && canvasWrapRef.current?.contains(nextFocused)) {
      return;
    }
    composingRef.current = false;
    setIsCanvasFocused(false);
    if (isControlLive) {
      dispatchDesktopInput('release_all_keys');
    }
  };

  // M4 Toolbar Actions
  const refreshDesktopStatus = useCallback(async () => {
    const snap = await ipc.meshDesktopStatus();
    applyDesktopStatus(snap);
    return snap;
  }, [applyDesktopStatus]);

  const handleStartOrRequestView = async () => {
    if (!targetNode || viewportBusy) return;
    setViewportBusy('view');
    setViewportError(null);
    try {
      if (!targetGrant) {
        const res = await ipc.meshRequestDesktopConsent({
          nodeId: targetNode.nodeId,
          requestControl: false,
        });
        await refreshDesktopStatus();
        onNotify(
          res.direction === 'outbound'
            ? `已向 ${targetNode.displayName} 发送桌面连接请求，请在对方设备上点击允许（45 秒内有效）。`
            : `已发起 ${targetNode.displayName} 桌面连接请求，请在 45 秒内完成确认。`,
          'emerald',
        );
      } else {
        const lossPermille = simLossEnabled ? 30 : 0;
        await ipc.meshStartDesktopStream({
          nodeId: targetNode.nodeId,
          grantId: targetGrant.grantId,
          simulatedLossPermille: lossPermille,
        });
        await refreshDesktopStatus();
        onNotify(
          `正在接收 ${targetNode.displayName} 实时桌面画面。`,
          'emerald',
        );
      }
    } catch (err) {
      const msg = cleanIpcError(err);
      setViewportError(msg);
      onNotify(`连接远端桌面失败：${msg}`, 'amber');
    } finally {
      setViewportBusy(null);
    }
  };

  const handleRequestControl = async () => {
    if (!targetNode || viewportBusy) return;
    setViewportBusy('control');
    setViewportError(null);
    try {
      const res = await ipc.meshRequestDesktopConsent({
        nodeId: targetNode.nodeId,
        requestControl: true,
      });
      await refreshDesktopStatus();
      onNotify(
        res.direction === 'outbound'
          ? `已向 ${targetNode.displayName} 申请键鼠控制，等待对方确认（上限 15 分钟）。`
          : `已发起键鼠控制确认请求（上限 15 分钟，支持 ⌘⇧Esc 随时断开）。`,
        'amber',
      );
    } catch (err) {
      const msg = cleanIpcError(err);
      setViewportError(msg);
      onNotify(`申请键鼠控制被拒绝：${msg}`, 'amber');
    } finally {
      setViewportBusy(null);
    }
  };

  const handleDowngradeToView = async () => {
    if (viewportBusy) return;
    setViewportBusy('downgrade');
    setViewportError(null);
    try {
      const next = await ipc.meshDowngradeDesktopConsent(
        targetGrant?.grantId ?? activeViewport?.grantId ?? null,
      );
      applyDesktopStatus(next);
      setIsCanvasFocused(false);
      onNotify('已退回仅观摩模式并释放全部按键（GuardMode 已解除）。', 'emerald');
    } catch (err) {
      const msg = cleanIpcError(err);
      setViewportError(msg);
      onNotify(`退回仅观摩失败：${msg}`, 'amber');
    } finally {
      setViewportBusy(null);
    }
  };

  const handleStopStreamOnly = async () => {
    if (viewportBusy) return;
    setViewportBusy('stop');
    setViewportError(null);
    try {
      const next = await ipc.meshStopDesktopSession();
      rendererRef.current?.reset();
      applyDesktopStatus(next);
      setIsFullscreen(false);
      onNotify('已停止远端画面流（已释放全部按键）。', 'emerald');
    } catch (err) {
      const msg = cleanIpcError(err);
      setViewportError(msg);
      onNotify(`停止视口流失败：${msg}`, 'amber');
    } finally {
      setViewportBusy(null);
    }
  };

  const handleEmergencyKill = async () => {
    if (viewportBusy) return;
    setViewportBusy('kill');
    setViewportError(null);
    const t0 = performance.now();
    try {
      const res = await ipc.meshEmergencyKillDesktop('viewport_disconnect_btn');
      const elapsed =
        typeof res.elapsedMs === 'number' && Number.isFinite(res.elapsedMs)
          ? res.elapsedMs
          : Math.max(1, Math.round(performance.now() - t0));
      rendererRef.current?.reset();
      setIsFullscreen(false);
      setIsCanvasFocused(false);
      await refreshDesktopStatus().catch(() => {});
      onNotify(
        `已立即断开（${elapsed}ms）：撤销 ${res.revokedGrants} 项授权、终止 ${res.stoppedSessions} 路媒体流并释放全部按键。`,
        'amber',
      );
    } catch (err) {
      const msg = cleanIpcError(err);
      setViewportError(msg);
      onNotify(`断开远程桌面失败：${msg}`, 'amber');
    } finally {
      setViewportBusy(null);
    }
  };

  const handleRequestKeyframe = async () => {
    if (viewportBusy || !isStreamingTarget) return;
    setViewportBusy('pli');
    try {
      const ok = await ipc.meshRequestDesktopKeyframe();
      onNotify(
        ok ? '已发送关键帧请求 (PLI / IDR)，等待新关键帧刷新画面。' : '当前无活跃视频流可请求关键帧。',
        ok ? 'emerald' : 'amber',
      );
    } catch (err) {
      onNotify(`请求关键帧失败：${cleanIpcError(err)}`, 'amber');
    } finally {
      setViewportBusy(null);
    }
  };

  const handleToggleSimLoss = async () => {
    const nextEnabled = !simLossEnabled;
    setSimLossEnabled(nextEnabled);
    if (isStreamingTarget && targetNode && !viewportBusy) {
      setViewportBusy('loss');
      setViewportError(null);
      try {
        await ipc.meshStartDesktopStream({
          nodeId: targetNode.nodeId,
          grantId: activeViewport?.grantId ?? targetGrant?.grantId ?? null,
          simulatedLossPermille: nextEnabled ? 30 : 0,
        });
        await refreshDesktopStatus();
        onNotify(
          nextEnabled
            ? '已开启 3% 模拟丢包注入，XOR-FEC 0-RTT 纠错恢复实时生效中。'
            : '已关闭 3% 模拟丢包注入，恢复正常传输链路。',
          'emerald',
        );
      } catch (err) {
        const msg = cleanIpcError(err);
        setViewportError(msg);
        onNotify(`切换丢包抗性校验失败：${msg}`, 'amber');
      } finally {
        setViewportBusy(null);
      }
    }
  };

  // M3 Tunnel handlers (preserved unchanged)
  const refreshTunnels = useCallback(async () => {
    setLoadingTunnels(true);
    try {
      const list = await ipc.meshListTunnels();
      setActiveTunnels(list.filter((t) => t.status !== 'closed'));
    } catch (err) {
      setTunnelError(cleanIpcError(err));
    } finally {
      setLoadingTunnels(false);
    }
  }, []);

  useEffect(() => {
    void refreshTunnels();
  }, [refreshTunnels]);

  const nodeActiveTunnels = useMemo(() => {
    if (!targetNode) return activeTunnels;
    return activeTunnels.filter((t) => t.nodeId === targetNode.nodeId);
  }, [activeTunnels, targetNode]);

  const standbyPresets = useMemo(() => {
    const activePorts = new Set(nodeActiveTunnels.map((t) => t.remotePort));
    const dismissedSet = new Set(dismissedPresets);
    return DEFAULT_TUNNEL_PRESETS.filter(
      (preset) => !activePorts.has(preset.remotePort) && !dismissedSet.has(preset.remotePort),
    );
  }, [nodeActiveTunnels, dismissedPresets]);

  const copyPreviewUrl = (tunnel: ActiveTunnelRecord) => {
    const url = tunnel.previewUrl || `http://127.0.0.1:${tunnel.localPort}`;
    navigator.clipboard?.writeText(url).catch(() => {});
    setCopiedTunnelId(tunnel.tunnelId);
    onNotify(`已复制本地隧道地址 ${url}`, 'emerald');
    window.setTimeout(() => {
      setCopiedTunnelId((cur) => (cur === tunnel.tunnelId ? null : cur));
    }, 1500);
  };

  const handleOpenPresetTunnel = async (preset: TunnelPreset) => {
    if (!targetNode) {
      setTunnelError('请先在顶部选择一个在线的目标网格节点。');
      return;
    }
    const key = `preset-${preset.remotePort}`;
    setBusyKey(key);
    setTunnelError(null);
    try {
      const created = await ipc.meshOpenTunnel({
        nodeId: targetNode.nodeId,
        remoteHost: '127.0.0.1',
        remotePort: preset.remotePort,
        localPort: preset.defaultLocalPort,
        label: preset.label,
      });
      await refreshTunnels();
      onNotify(
        `已开启隧道 ${created.targetHost}:${created.remotePort} → ${created.localBindAddr}`,
        'emerald',
      );
    } catch (err) {
      const msg = cleanIpcError(err);
      setTunnelError(msg);
      onNotify(`开启端口隧道被拒绝：${msg}`, 'amber');
    } finally {
      setBusyKey(null);
    }
  };

  const handleCloseTunnel = async (tunnel: ActiveTunnelRecord) => {
    setBusyKey(tunnel.tunnelId);
    setTunnelError(null);
    try {
      await ipc.meshCloseTunnel(tunnel.tunnelId);
      await refreshTunnels();
      onNotify(`已关闭 127.0.0.1:${tunnel.localPort} 隧道监听`, 'emerald');
    } catch (err) {
      const msg = cleanIpcError(err);
      setTunnelError(msg);
      onNotify(`关闭隧道失败：${msg}`, 'amber');
    } finally {
      setBusyKey(null);
    }
  };

  const handleCreateCustomTunnel = async (e: React.FormEvent) => {
    e.preventDefault();
    if (tunnelIme.isComposingOrRecent() || busyKey) return;
    if (!targetNode) {
      setTunnelError('请先在顶部选择一个在线的目标网格节点。');
      return;
    }
    const parsedTarget = parseRemoteTarget(remoteTargetDraft);
    if (!parsedTarget || parsedTarget.remotePort < 1 || parsedTarget.remotePort > 65535) {
      setTunnelError('请输入合法的远端端口（如 3000）或环回地址（如 127.0.0.1:3000 / [::1]:3000）。');
      return;
    }
    const rawLocal = localPortDraft.trim();
    let localPort: number | null = null;
    if (rawLocal) {
      const parsedLocal = Number.parseInt(rawLocal, 10);
      if (!Number.isInteger(parsedLocal) || parsedLocal < 1024 || parsedLocal > 65535) {
        setTunnelError('本地映射端口须为 1024–65535，或留空自动分配环回端口。');
        return;
      }
      localPort = parsedLocal;
    }

    setBusyKey('create');
    setTunnelError(null);
    try {
      const created = await ipc.meshOpenTunnel({
        nodeId: targetNode.nodeId,
        remoteHost: parsedTarget.remoteHost,
        remotePort: parsedTarget.remotePort,
        localPort,
        label: `Loopback :${parsedTarget.remotePort}`,
      });
      setRemoteTargetDraft('');
      setLocalPortDraft('');
      await refreshTunnels();
      onNotify(
        `隧道已就绪：${created.previewUrl || `http://127.0.0.1:${created.localPort}`}`,
        'emerald',
      );
    } catch (err) {
      const msg = cleanIpcError(err);
      setTunnelError(msg);
      onNotify(`建立端口隧道被策略拦截：${msg}`, 'amber');
    } finally {
      setBusyKey(null);
    }
  };

  const isAllowlistError = Boolean(
    tunnelError && /白名单|allowlist|allow_tunnel_ports|未在允许列表/i.test(tunnelError),
  );
  const isPolicyError = Boolean(
    viewportError && /POLICY_DISABLED|设备网格|DesktopView|DesktopControl/i.test(viewportError),
  );

  // Derived HUD metrics
  const decoderLabel = formatDecoderLabel(renderMetrics?.decoderBackend, activeViewport?.codec);
  const liveFps = Math.round(renderMetrics?.fps ?? activeViewport?.currentFps ?? activeViewport?.targetFps ?? 0);
  const liveBitrateMbps = (
    (renderMetrics?.bitrateKbps ?? activeViewport?.targetBitrateKbps ?? 0) / 1000
  ).toFixed(1);
  const liveLatencyMs = Math.round(
    renderMetrics?.glassToGlassMs ?? activeViewport?.rttMs ?? targetNode?.rttMs ?? 0,
  );
  const liveFecEnabled = Boolean(renderMetrics?.fecEnabled ?? activeViewport?.fecEnabled);
  const liveFecRecovered = Math.max(
    renderMetrics?.fecRecoveredTotal ?? 0,
    activeViewport?.fecRecoveredShards ?? 0,
  );
  const liveLossPermille = renderMetrics?.lossPermille ?? activeViewport?.lossPermille ?? 0;
  const liveCursorHz = measuredCursorHz > 0 ? measuredCursorHz : activeViewport?.cursorHz || 120;
  const isPhysicallySuppressed =
    (effectiveDesktopStatus?.physicalInputSuppressedMs ?? 0) > 0 ||
    inputSuppressedUntilMs > Date.now();

  const isWaitingRemoteConsent = Boolean(targetPending && targetPending.direction === 'outbound');

  return (
    <div className="remote-stage-wrap">
      {/* 1. Single Compact Unified Top Bar (Node Picker + Status + Primary Actions + Overflow Tools) */}
      <div className="remote-topbar">
        <div className="remote-topbar-left">
          <span className="remote-node-picker-icon" aria-hidden="true">
            {targetNode?.role.toLowerCase().includes('super') ? (
              <Server size={14} strokeWidth={1.6} trigger="none" />
            ) : targetNode?.os.toLowerCase() === 'windows' ? (
              <Monitor size={14} strokeWidth={1.6} trigger="none" />
            ) : (
              <Laptop size={14} strokeWidth={1.6} trigger="none" />
            )}
          </span>
          <select
            className="remote-node-select"
            aria-label="选择目标在线节点"
            value={targetNode?.nodeId ?? ''}
            onChange={(e) => onSelectNode(e.target.value)}
            disabled={candidateNodes.length === 0}
          >
            {candidateNodes.length === 0 ? (
              <option value="">暂无设备</option>
            ) : (
              candidateNodes.map((n) => (
                <option key={n.nodeId} value={n.nodeId}>
                  {n.displayName} · {formatNodeOs(n)}
                  {n.online ? '' : ' (离线)'}
                </option>
              ))
            )}
          </select>

          {pathInfo && (
            <span className={`mesh-rtt-pill ${pathInfo.tone} mono`} title={pathInfo.title}>
              {pathInfo.label}
            </span>
          )}

          {isStreamingTarget && (
            <span className={`remote-mode-pill ${isControlLive ? 'warn' : 'ok'}`}>
              {isControlLive ? '控制中' : '观摩中'}
            </span>
          )}
          {!isStreamingTarget && isWaitingRemoteConsent && (
            <span className="remote-mode-pill warn">等待对端确认</span>
          )}
        </div>

        <div className="remote-topbar-actions">
          {!isStreamingTarget ? (
            <button
              type="button"
              className="btn primary xs"
              disabled={
                !targetNode ||
                isSuperNode ||
                !targetNode.online ||
                Boolean(viewportBusy) ||
                isWaitingRemoteConsent
              }
              onClick={() => void handleStartOrRequestView()}
            >
              {viewportBusy === 'view' || isWaitingRemoteConsent ? (
                <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
              ) : (
                <Play size={12} strokeWidth={1.7} trigger="none" />
              )}
              <span>
                {isWaitingRemoteConsent
                  ? '等待确认…'
                  : targetGrant
                  ? '连接桌面'
                  : '连接观摩'}
              </span>
            </button>
          ) : (
            <>
              {!isSuperNode && activeMode !== 'control' && (
                <button
                  type="button"
                  className="btn secondary xs"
                  disabled={!targetNode || !targetNode.online || Boolean(viewportBusy)}
                  onClick={() => void handleRequestControl()}
                  title="向对方申请键鼠控制（上限 15 分钟）"
                >
                  {viewportBusy === 'control' ? (
                    <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
                  ) : (
                    <Mouse size={12} strokeWidth={1.6} trigger="none" />
                  )}
                  <span>控制</span>
                </button>
              )}

              {activeMode === 'control' && (
                <button
                  type="button"
                  className="btn secondary xs"
                  disabled={Boolean(viewportBusy)}
                  onClick={() => void handleDowngradeToView()}
                  title="收回键鼠控制，切回仅观摩模式"
                >
                  {viewportBusy === 'downgrade' ? (
                    <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
                  ) : (
                    <Eye size={12} strokeWidth={1.6} trigger="none" />
                  )}
                  <span>仅观摩</span>
                </button>
              )}

              <button
                type="button"
                className="btn danger-solid xs"
                disabled={Boolean(viewportBusy)}
                onClick={() => void handleEmergencyKill()}
                title="立即断开远程桌面并释放全部按键 (⌘⇧Esc)"
              >
                {viewportBusy === 'kill' ? (
                  <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
                ) : (
                  <Power size={12} strokeWidth={1.8} trigger="none" />
                )}
                <span>断开</span>
              </button>

              <button
                type="button"
                className="icon-btn xs"
                onClick={() => setIsFullscreen((prev) => !prev)}
                title={isFullscreen ? '退出全屏' : '全屏查看'}
                aria-label={isFullscreen ? '退出全屏' : '全屏查看'}
              >
                {isFullscreen ? (
                  <Minimize size={13} strokeWidth={1.7} trigger="none" />
                ) : (
                  <Maximize size={13} strokeWidth={1.7} trigger="none" />
                )}
              </button>
            </>
          )}

          {!isStreamingTarget && hasAnyActiveDesktopSession && (
            <button
              type="button"
              className="btn danger-solid xs"
              disabled={Boolean(viewportBusy)}
              onClick={() => void handleEmergencyKill()}
              title="撤销当前会话授权"
            >
              <Power size={12} strokeWidth={1.8} trigger="none" />
              <span>撤销</span>
            </button>
          )}

          {/* Secondary / Diagnostic Tools Overflow Menu */}
          <div className="remote-tools-menu-wrap" ref={toolsMenuRef}>
            <button
              type="button"
              className={`icon-btn xs${toolsMenuOpen ? ' active' : ''}`}
              aria-label="更多视口选项"
              aria-expanded={toolsMenuOpen}
              title="更多选项"
              onClick={() => setToolsMenuOpen((v) => !v)}
            >
              <Sliders size={13} strokeWidth={1.65} trigger="none" />
            </button>

            {toolsMenuOpen && (
              <div className="remote-tools-popover" role="menu">
                {isStreamingTarget && (
                  <>
                    <button
                      type="button"
                      className="remote-tools-item"
                      role="menuitem"
                      disabled={Boolean(viewportBusy)}
                      onClick={() => {
                        setToolsMenuOpen(false);
                        void handleRequestKeyframe();
                      }}
                    >
                      <RotateCw size={12} strokeWidth={1.7} trigger="none" />
                      <span>刷新关键帧 (PLI)</span>
                    </button>
                    <button
                      type="button"
                      className="remote-tools-item"
                      role="menuitem"
                      disabled={Boolean(viewportBusy)}
                      onClick={() => {
                        setToolsMenuOpen(false);
                        void handleStopStreamOnly();
                      }}
                    >
                      <CircleStop size={12} strokeWidth={1.7} trigger="none" />
                      <span>仅暂停画面（保留授权）</span>
                    </button>
                    <button
                      type="button"
                      className="remote-tools-item"
                      role="menuitemcheckbox"
                      aria-checked={showHudOverlay}
                      onClick={() => {
                        setShowHudOverlay((v) => !v);
                        setToolsMenuOpen(false);
                      }}
                    >
                      <Eye size={12} strokeWidth={1.7} trigger="none" />
                      <span>显示性能统计 (HUD)</span>
                      {showHudOverlay && <Check size={12} strokeWidth={2} className="remote-tools-check" trigger="none" />}
                    </button>
                  </>
                )}

                <button
                  type="button"
                  className="remote-tools-item"
                  role="menuitemcheckbox"
                  aria-checked={simLossEnabled}
                  disabled={Boolean(viewportBusy)}
                  onClick={() => {
                    setToolsMenuOpen(false);
                    void handleToggleSimLoss();
                  }}
                >
                  <Zap size={12} strokeWidth={1.7} trigger="none" />
                  <span>模拟 3% 丢包测试</span>
                  {simLossEnabled && <Check size={12} strokeWidth={2} className="remote-tools-check" trigger="none" />}
                </button>

                <div className="remote-tools-sep" />

                <button
                  type="button"
                  className="remote-tools-item"
                  role="menuitem"
                  onClick={() => {
                    setToolsMenuOpen(false);
                    onOpenMeshView();
                  }}
                >
                  <Waypoints size={12} strokeWidth={1.7} trigger="none" />
                  <span>设备网格与安全策略</span>
                </button>
              </div>
            )}
          </div>
        </div>
      </div>

      {/* Inline Error Bar (Only Visible When an Actual Error Occurs) */}
      {viewportError && (
        <div className="remote-inline-alert" role="alert">
          <ShieldAlert size={13} strokeWidth={1.7} className="remote-tunnel-err-icon" trigger="none" />
          <div className="remote-tunnel-err-body">
            <span>{viewportError}</span>
            {isPolicyError && (
              <button
                type="button"
                className="link-btn"
                onClick={onOpenMeshView}
              >
                打开设备网格配置策略
              </button>
            )}
          </div>
          <button
            type="button"
            className="icon-btn xs"
            aria-label="关闭提示"
            onClick={() => setViewportError(null)}
          >
            <X size={11} strokeWidth={1.7} trigger="none" />
          </button>
        </div>
      )}

      {/* 2. Hero Full-Bleed Dark Cinema Viewport Stage */}
      <div className="remote-viewport-stage">
        {isStreamingTarget && activeViewport ? (
          <div
            ref={canvasWrapRef}
            className={`remote-live-canvas-wrap${isFullscreen ? ' fullscreen' : ''}${
              isControlLive ? ' control-active' : ''
            }`}
          >
            {isRelayDegraded && (
              <div className="remote-floating-warn mono" role="status">
                <WifiOff size={12} strokeWidth={1.7} trigger="none" />
                <span>中继降级 · 2.5 Mbps / 24fps</span>
              </div>
            )}

            {isFullscreen && (
              <div className="remote-fullscreen-pill">
                <span className={`remote-mode-pill ${isControlLive ? 'warn' : 'ok'}`}>
                  {activeViewport.targetDisplayName} · {isControlLive ? '控制中' : '仅观摩'}
                </span>
                {!isSuperNode && !isControlLive && (
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={Boolean(viewportBusy)}
                    onClick={() => void handleRequestControl()}
                  >
                    <Mouse size={12} strokeWidth={1.7} trigger="none" />
                    <span>控制</span>
                  </button>
                )}
                {isControlLive && (
                  <button
                    type="button"
                    className="btn ghost xs"
                    disabled={Boolean(viewportBusy)}
                    onClick={() => void handleDowngradeToView()}
                  >
                    <Eye size={12} strokeWidth={1.7} trigger="none" />
                    <span>仅观摩</span>
                  </button>
                )}
                <button
                  type="button"
                  className="btn ghost xs"
                  disabled={Boolean(viewportBusy)}
                  onClick={() => void handleRequestKeyframe()}
                  title="刷新关键帧"
                >
                  <RotateCw size={11} strokeWidth={1.7} trigger="none" />
                </button>
                <button
                  type="button"
                  className="btn danger-solid xs"
                  disabled={Boolean(viewportBusy)}
                  onClick={() => void handleEmergencyKill()}
                >
                  <Power size={12} strokeWidth={1.8} trigger="none" />
                  <span>断开</span>
                </button>
                <button
                  type="button"
                  className="btn secondary xs"
                  onClick={() => setIsFullscreen(false)}
                >
                  <Minimize size={12} strokeWidth={1.7} trigger="none" />
                  <span>退出全屏</span>
                </button>
              </div>
            )}

            <canvas
              ref={canvasRef}
              className="remote-live-canvas"
              tabIndex={0}
              aria-label={`${activeViewport.targetDisplayName} 实时远端桌面画面`}
              onPointerMove={handleCanvasPointerMove}
              onPointerDown={handleCanvasPointerDown}
              onPointerUp={handleCanvasPointerUp}
              onContextMenu={(e) => {
                if (isControlLive) e.preventDefault();
              }}
              onKeyDown={handleControlKeyDown}
              onKeyUp={handleControlKeyUp}
              onCompositionStart={handleCompositionStart}
              onCompositionEnd={handleCompositionEnd}
              onFocus={() => {
                if (isControlLive) setIsCanvasFocused(true);
              }}
              onBlur={handleSurfaceBlur}
            />

            {/* Waiting for first real frame overlay (never fakes local telemetry screen) */}
            {!hasReceivedFrame && (
              <div className="remote-waiting-overlay" role="status">
                {frameWaitTimedOut ? (
                  <>
                    <ShieldAlert size={20} strokeWidth={1.6} color="#f59e0b" trigger="none" />
                    <div className="remote-waiting-title">
                      已连上 {activeViewport.targetDisplayName}，但尚未收到视频帧
                    </div>
                    <div className="remote-waiting-desc">
                      请确认对方设备已更新至最新版 Keel，并在「系统设置 → 隐私与安全性 → 录屏」中勾选 Keel。
                    </div>
                    <div className="remote-waiting-actions">
                      <button
                        type="button"
                        className="btn secondary xs"
                        disabled={Boolean(viewportBusy)}
                        onClick={() => void handleRequestKeyframe()}
                      >
                        <RotateCw size={12} strokeWidth={1.7} trigger="none" />
                        <span>重试拉取画面</span>
                      </button>
                      <button
                        type="button"
                        className="btn ghost xs"
                        disabled={Boolean(viewportBusy)}
                        onClick={() => void handleStopStreamOnly()}
                      >
                        <span>关闭</span>
                      </button>
                    </div>
                  </>
                ) : (
                  <>
                    <LoaderCircle size={18} strokeWidth={1.7} className="run-icon" trigger="none" />
                    <div className="remote-waiting-title">
                      正在接收 {activeViewport.targetDisplayName} 实时画面…
                    </div>
                  </>
                )}
              </div>
            )}

            {/* Hidden IME input capture textarea for native CJK compositionend forwarding */}
            {isControlLive && (
              <textarea
                ref={imeInputRef}
                aria-label="远端桌面键盘与输入法输入捕获"
                tabIndex={-1}
                autoComplete="off"
                autoCorrect="off"
                autoCapitalize="off"
                spellCheck={false}
                style={{
                  position: 'absolute',
                  left: 0,
                  bottom: 0,
                  width: 1,
                  height: 1,
                  opacity: 0,
                  padding: 0,
                  border: 0,
                  margin: 0,
                  pointerEvents: 'none',
                  resize: 'none',
                  overflow: 'hidden',
                }}
                onKeyDown={handleControlKeyDown}
                onKeyUp={handleControlKeyUp}
                onCompositionStart={handleCompositionStart}
                onCompositionEnd={handleCompositionEnd}
                onFocus={() => setIsCanvasFocused(true)}
                onBlur={handleSurfaceBlur}
              />
            )}

            {/* Separate GPU-accelerated hardware cursor overlay */}
            <div
              ref={cursorElRef}
              className="remote-hw-cursor"
              aria-hidden="true"
              style={{
                left: 0,
                top: 0,
                opacity: 0,
                transform: 'translate3d(0px, 0px, 0px)',
              }}
            >
              <svg width="16" height="16" viewBox="0 0 16 16" fill="none">
                <path
                  d="M2.2 1.6L13.4 7.6L8.3 9.0L6.3 13.8L2.2 1.6Z"
                  fill="#111318"
                  stroke="#FFFFFF"
                  strokeWidth="1.35"
                  strokeLinejoin="round"
                />
              </svg>
            </div>

            {/* Optional Translucent Corner Telemetry HUD (Hidden by Default, Toggled in Tools Menu) */}
            {(showHudOverlay || isControlLive) && (
              <div className="remote-floating-hud mono">
                {showHudOverlay && (
                  <>
                    <span>{decoderLabel}</span>
                    <span>·</span>
                    <span>{liveFps} FPS</span>
                    <span>·</span>
                    <span>{liveBitrateMbps} Mbps</span>
                    <span>·</span>
                    <span>{liveLatencyMs}ms</span>
                    {(liveFecEnabled || liveFecRecovered > 0) && (
                      <>
                        <span>·</span>
                        <span>FEC {liveFecRecovered}</span>
                      </>
                    )}
                    {liveLossPermille > 0 && (
                      <>
                        <span>·</span>
                        <span>丢包 {(liveLossPermille / 10).toFixed(1)}%</span>
                      </>
                    )}
                    <span>·</span>
                    <span>{liveCursorHz}Hz</span>
                  </>
                )}
                {isControlLive && (
                  <span className={isPhysicallySuppressed ? 'warn' : isCanvasFocused ? 'ok' : ''}>
                    {showHudOverlay ? ' · ' : ''}
                    {isPhysicallySuppressed
                      ? '对端键鼠优先中'
                      : isCanvasFocused
                      ? '键鼠已捕获 (⌘⇧Esc 断开)'
                      : '点击画面开始控制'}
                  </span>
                )}
              </div>
            )}
          </div>
        ) : (
          <div className="remote-viewport-empty-stage">
            <div className="remote-viewport-center">
              <span className="remote-viewport-icon">
                {isSuperNode ? (
                  <ShieldLock size={22} strokeWidth={1.5} color="var(--ink-secondary)" trigger="none" />
                ) : (
                  <MonitorPlay size={22} strokeWidth={1.5} color="var(--ink-secondary)" trigger="none" />
                )}
              </span>
              <div className="remote-viewport-title">
                {targetNode ? targetNode.displayName : '选择在线设备'}
              </div>
              <div className="remote-viewport-desc">
                {!targetNode
                  ? '请先在「设备网格」中配对至少一台在线设备。'
                  : isSuperNode
                  ? 'Linux SuperNode 不支持桌面画面，可使用下方端口隧道访问服务。'
                  : isWaitingRemoteConsent
                  ? `已向 ${targetNode.displayName} 发送请求，请在对方设备上确认授权（${targetPending?.remainingSecs ?? 45}s）。`
                  : targetPending
                  ? '请在确认弹窗中核验并允许此次桌面连接。'
                  : targetGrant
                  ? `已获得 ${targetNode.displayName} 授权（${targetGrant.mode === 'control' ? '键鼠控制' : '仅观摩'}），点击连接即可查看实时画面。`
                  : `点击连接以实时查看 ${targetNode.displayName} 的桌面画面，默认仅观摩。`}
              </div>
              {targetNode && !isSuperNode && targetNode.online && !isWaitingRemoteConsent && (
                <button
                  type="button"
                  className="btn primary sm"
                  disabled={Boolean(viewportBusy)}
                  onClick={() => void handleStartOrRequestView()}
                >
                  {viewportBusy === 'view' ? (
                    <LoaderCircle size={13} strokeWidth={1.7} className="run-icon" trigger="none" />
                  ) : (
                    <Play size={13} strokeWidth={1.7} trigger="none" />
                  )}
                  <span>{targetGrant ? '连接实时桌面' : '连接远端桌面'}</span>
                </button>
              )}
            </div>
          </div>
        )}
      </div>

      {/* 3. Collapsible Loopback Port Tunnel Footer Drawer (Collapsed by Default to Maximize Screen Size) */}
      <div className={`remote-tunnel-drawer${tunnelsExpanded ? ' expanded' : ''}`}>
        <div
          className="remote-tunnel-drawer-bar"
          role="button"
          tabIndex={0}
          aria-expanded={tunnelsExpanded}
          onClick={() => setTunnelsExpanded((v) => !v)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              setTunnelsExpanded((v) => !v);
            }
          }}
        >
          <div className="remote-tunnel-title">
            <Cable size={13} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
            <span>端口隧道</span>
            {nodeActiveTunnels.length > 0 && (
              <span className="remote-tunnel-count mono">{nodeActiveTunnels.length} 活跃</span>
            )}
          </div>
          <div className="remote-tunnel-head-right">
            {tunnelsExpanded && (
              <button
                type="button"
                className="icon-btn xs"
                title="刷新活动隧道列表"
                aria-label="刷新活动隧道列表"
                disabled={loadingTunnels}
                onClick={(e) => {
                  e.stopPropagation();
                  void refreshTunnels();
                }}
              >
                <RotateCw
                  size={11}
                  strokeWidth={1.6}
                  className={loadingTunnels ? 'run-icon' : ''}
                  trigger="none"
                />
              </button>
            )}
            <span className="remote-tunnel-chevron" aria-hidden="true">
              {tunnelsExpanded ? (
                <ChevronDown size={13} strokeWidth={1.7} trigger="none" />
              ) : (
                <ChevronUp size={13} strokeWidth={1.7} trigger="none" />
              )}
            </span>
          </div>
        </div>

        {tunnelsExpanded && (
          <div className="remote-tunnel-drawer-body">
            {tunnelError && (
              <div className="remote-tunnel-error" role="alert">
                <ShieldAlert size={13} strokeWidth={1.7} className="remote-tunnel-err-icon" trigger="none" />
                <div className="remote-tunnel-err-body">
                  <span>{tunnelError}</span>
                  {isAllowlistError && (
                    <button
                      type="button"
                      className="link-btn"
                      onClick={onOpenMeshView}
                    >
                      去设备网格放行端口
                    </button>
                  )}
                </div>
                <button
                  type="button"
                  className="icon-btn xs"
                  aria-label="关闭错误提示"
                  onClick={() => setTunnelError(null)}
                >
                  <X size={11} strokeWidth={1.7} trigger="none" />
                </button>
              </div>
            )}

            <div className="remote-tunnel-list">
              {nodeActiveTunnels.map((tun) => {
                const url = tun.previewUrl || `http://127.0.0.1:${tun.localPort}`;
                const isBusy = busyKey === tun.tunnelId;
                const isCopied = copiedTunnelId === tun.tunnelId;
                return (
                  <div className="remote-tunnel-row active" key={tun.tunnelId}>
                    <div className="remote-tunnel-info">
                      <div className="remote-tunnel-ports mono">
                        <span className="mesh-dot ok" aria-hidden="true" />
                        <span>
                          {tun.targetHost}:{tun.remotePort}
                        </span>
                        <span className="remote-tunnel-arrow">→</span>
                        <span>{tun.localBindAddr || `127.0.0.1:${tun.localPort}`}</span>
                      </div>
                      <div className="remote-tunnel-sub-row">
                        <span className="remote-tunnel-label">{tun.label}</span>
                        <button
                          type="button"
                          className="remote-tunnel-url-btn mono"
                          title={`点击复制 ${url}`}
                          onClick={() => copyPreviewUrl(tun)}
                        >
                          <span>{url}</span>
                          {isCopied ? (
                            <Check size={11} strokeWidth={1.8} color="var(--ok-ink)" trigger="none" />
                          ) : (
                            <Copy size={11} strokeWidth={1.6} trigger="none" />
                          )}
                        </button>
                      </div>
                    </div>

                    <div className="remote-tunnel-actions">
                      {onOpenExternalUrl && (
                        <button
                          type="button"
                          className="btn ghost xs"
                          title={`在系统浏览器打开 ${url}`}
                          onClick={() => onOpenExternalUrl(url)}
                        >
                          <ExternalLink size={12} strokeWidth={1.6} trigger="none" />
                          <span>打开</span>
                        </button>
                      )}
                      <button
                        type="button"
                        role="switch"
                        aria-checked
                        aria-label={`关闭端口 ${tun.remotePort} 隧道`}
                        disabled={isBusy}
                        className="switch on"
                        onClick={() => void handleCloseTunnel(tun)}
                      >
                        <span />
                      </button>
                      <button
                        type="button"
                        className="icon-btn xs danger"
                        title="关闭并移除隧道"
                        aria-label={`关闭端口 ${tun.remotePort} 隧道`}
                        disabled={isBusy}
                        onClick={() => void handleCloseTunnel(tun)}
                      >
                        {isBusy ? (
                          <LoaderCircle size={11} strokeWidth={1.6} className="run-icon" trigger="none" />
                        ) : (
                          <Trash size={11} strokeWidth={1.6} trigger="none" />
                        )}
                      </button>
                    </div>
                  </div>
                );
              })}

              {standbyPresets.map((preset) => {
                const key = `preset-${preset.remotePort}`;
                const isBusy = busyKey === key;
                return (
                  <div className="remote-tunnel-row" key={key}>
                    <div className="remote-tunnel-info">
                      <div className="remote-tunnel-ports mono">
                        <span className="mesh-dot muted" aria-hidden="true" />
                        <span>127.0.0.1:{preset.remotePort}</span>
                        <span className="remote-tunnel-arrow">→</span>
                        <span>127.0.0.1:{preset.defaultLocalPort}</span>
                      </div>
                      <span className="remote-tunnel-label">{preset.label} · 未开启</span>
                    </div>

                    <div className="remote-tunnel-actions">
                      <button
                        type="button"
                        role="switch"
                        aria-checked={false}
                        aria-label={`开启端口 ${preset.remotePort} 隧道`}
                        disabled={isBusy || !targetNode}
                        className="switch"
                        onClick={() => void handleOpenPresetTunnel(preset)}
                      >
                        <span />
                      </button>
                      <button
                        type="button"
                        className="icon-btn xs danger"
                        title="隐藏该预设"
                        aria-label={`移除预设端口 ${preset.remotePort}`}
                        onClick={() =>
                          setDismissedPresets((prev) =>
                            prev.includes(preset.remotePort) ? prev : [...prev, preset.remotePort],
                          )
                        }
                      >
                        <Trash size={11} strokeWidth={1.6} trigger="none" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>

            <form className="remote-tunnel-add" onSubmit={(e) => void handleCreateCustomTunnel(e)}>
              <input
                type="text"
                className="field-input mono remote-tunnel-in"
                value={remoteTargetDraft}
                {...tunnelIme.compositionProps}
                onKeyDown={tunnelIme.handleImeKeyDown}
                onChange={(e) => setRemoteTargetDraft(e.target.value.trim().slice(0, 64))}
                placeholder="远端端口或 127.0.0.1:端口"
                aria-label="远端环回端口或地址"
              />
              <input
                type="text"
                inputMode="numeric"
                className="field-input mono remote-tunnel-in remote-tunnel-in-local"
                value={localPortDraft}
                {...tunnelIme.compositionProps}
                onKeyDown={tunnelIme.handleImeKeyDown}
                onChange={(e) => setLocalPortDraft(e.target.value.replace(/\D/g, '').slice(0, 5))}
                placeholder="本地端口（留空自动）"
                aria-label="本地映射端口"
              />
              <button
                type="submit"
                className="btn secondary xs"
                disabled={!remoteTargetDraft.trim() || busyKey === 'create' || !targetNode}
              >
                {busyKey === 'create' ? (
                  <LoaderCircle size={12} strokeWidth={1.7} className="run-icon" trigger="none" />
                ) : (
                  <Plus size={12} strokeWidth={1.7} trigger="none" />
                )}
                <span>{busyKey === 'create' ? '建立中…' : '开启'}</span>
              </button>
            </form>
          </div>
        )}
      </div>
    </div>
  );
}

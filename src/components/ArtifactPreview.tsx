import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  Code,
  Copy,
  Download,
  Expand,
  ExternalLink,
  Eye,
  FileText,
  Image,
  Layers,
  LoaderCircle,
  Minimize,
  Monitor,
  MoreHorizontal,
  Palette,
  Sliders,
  Smartphone,
  X,
} from 'kubai-icons-react/line';
import {
  ARTIFACT_DESKTOP_BASE_WIDTH,
  ARTIFACT_MAX_INTRINSIC_WIDTH,
  ARTIFACT_SNAP_TO_ONE_THRESHOLD,
  type ArtifactScaleMode,
  type ArtifactViewportDevice,
  computeArtifactViewportScale,
  detectSvgIntrinsicWidth,
  injectArtifactStageBridge,
  parseArtifactStageBridgeMessage,
} from '../lib/artifactPreview';
import { isImeComposingEvent, useImeGuard } from '../lib/ime';
import type { LivingArtifact } from '../types/ipc';
import { AnchoredPopover } from './motion/Overlays';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { KeelBrandMark } from './VendorLogo';
import '../styles/artifact-preview.css';

export const ART_KIND_LABEL: Record<LivingArtifact['kind'], string> = {
  ui: '设计稿',
  image: '视觉图',
  diagram: '架构图',
  doc: '文档',
};

function extractDocSummary(art: LivingArtifact & { content?: string }): string {
  const raw = (art.content ?? art.source ?? '').trim();
  if (!raw) return art.badge;

  const lines = raw
    .split('\n')
    .map((line) =>
      line
        .trim()
        .replace(/^#+\s*/, '')
        .replace(/^[-*]\s+/, '')
        .replace(/`([^`]+)`/g, '$1')
        .replace(/\*\*([^*]+)\*\*/g, '$1'),
    )
    .filter(Boolean);

  // Avoid duplicating the card heading when the first line matches art.title
  const filtered = lines.length > 1 && lines[0] === art.title ? lines.slice(1) : lines;
  return filtered.slice(0, 3).join(' · ') || art.badge;
}

/**
 * Theme-aware miniature previews so every artifact reads as what it is across all 4 themes.
 */
export function ArtifactThumb({ art }: { art: LivingArtifact }) {
  if (art.kind === 'ui') {
    return (
      <div className="art-thumb th-dotgrid" aria-hidden="true">
        <div className="art-thumb-inner">
          <div className="th-ui-win">
            <div className="th-ui-bar">
              <Sliders size={10} strokeWidth={1.6} trigger="none" />
              <span className="th-ui-title">{art.title}</span>
            </div>
            <div className="th-ui-row hi">
              <span className="th-bar accent w18" />
              <span className="th-bar w55" />
            </div>
            <div className="th-ui-row">
              <span className="th-bar w14" />
              <span className="th-bar w45" />
            </div>
            <div className="th-ui-row">
              <span className="th-bar w14" />
              <span className="th-bar w62" />
            </div>
          </div>
        </div>
      </div>
    );
  }

  if (art.kind === 'image') {
    return (
      <div className="art-thumb th-dotgrid" aria-hidden="true">
        <div className="art-thumb-inner">
          <div className="th-img-frame">
            <svg className="th-img-grid" viewBox="0 0 88 64" fill="none">
              <line x1="0" y1="32" x2="88" y2="32" stroke="var(--line-mid)" strokeDasharray="2 2" />
              <line x1="44" y1="0" x2="44" y2="64" stroke="var(--line-mid)" strokeDasharray="2 2" />
              <circle cx="44" cy="32" r="22" stroke="var(--line-mid)" strokeDasharray="2 2" />
            </svg>
            <span className="th-img-mark">
              <KeelBrandMark size={30} />
            </span>
            <span className="th-img-badge">SVG · 2x</span>
          </div>
        </div>
      </div>
    );
  }

  if (art.kind === 'diagram') {
    return (
      <div className="art-thumb th-dotgrid" aria-hidden="true">
        <div className="art-thumb-inner">
          <svg className="th-diag-svg" width="154" height="72" viewBox="0 0 154 72" fill="none">
            <path
              d="M40 36h18M96 36h18M77 25V13h36"
              stroke="var(--accent-signal)"
              strokeOpacity="0.58"
              strokeWidth="1.4"
              strokeLinecap="round"
            />
            <rect x="4" y="25" width="36" height="22" rx="6" fill="var(--surface-panel)" stroke="var(--line-mid)" />
            <rect
              x="58"
              y="25"
              width="38"
              height="22"
              rx="6"
              fill="var(--surface-panel)"
              stroke="var(--ink-primary)"
              strokeWidth="1.3"
            />
            <rect x="114" y="25" width="36" height="22" rx="6" fill="var(--surface-panel)" stroke="var(--line-mid)" />
            <rect x="113" y="4" width="37" height="18" rx="5" fill="var(--surface-panel)" stroke="var(--line-mid)" />
            <path
              d="M12 36h20M67 36h20M122 36h20M121 13h20"
              stroke="var(--ink-muted)"
              strokeOpacity="0.55"
              strokeWidth="2.2"
              strokeLinecap="round"
            />
          </svg>
        </div>
      </div>
    );
  }

  return (
    <div className="art-thumb" aria-hidden="true">
      <div className="art-thumb-inner doc-align">
        <div className="th-doc-sheet">
          <span className="th-doc-h">{art.title}</span>
          <span className="th-doc-p">{extractDocSummary(art)}</span>
        </div>
      </div>
    </div>
  );
}

export function ArtifactCard({
  art,
  active,
  onOpen,
}: {
  art: LivingArtifact;
  active: boolean;
  onOpen: () => void;
}) {
  return (
    <button
      type="button"
      className={`artifact-card ${active ? 'active' : ''}`}
      onClick={onOpen}
      title={`在右侧打开 ${art.title}`}
    >
      <ArtifactThumb art={art} />
      <span className="artifact-card-foot">
        <span className="artifact-card-title">{art.title}</span>
        <span className="artifact-card-meta">
          {ART_KIND_LABEL[art.kind]} · {art.version}
        </span>
      </span>
    </button>
  );
}

export function DiffBar({ add, del }: { add: number; del: number }) {
  const total = Math.max(1, add + del);
  const addBlocks = Math.round((add / total) * 5);
  return (
    <span className="diffbar" aria-hidden="true">
      {Array.from({ length: 5 }).map((_, i) => (
        <span key={i} className={i < addBlocks ? 'a' : 'd'} />
      ))}
    </span>
  );
}

export interface ArtifactVirtualPlanDoc {
  targetId: string;
  title: string;
  markdown: string;
}

export interface ArtifactStageWorkbenchProps {
  threadId: string;
  stageOpen: boolean;
  stageTabActive: boolean;
  artifacts: LivingArtifact[];
  activeArtifact?: LivingArtifact;
  virtualPlanDoc: ArtifactVirtualPlanDoc | null;
  viewingPlanVirtualDoc: boolean;
  onSelectArtifact: (artifactId: string) => void;
  onSelectVirtualPlanDoc: (viewing: boolean) => void;
  artViewMode: 'preview' | 'source';
  onChangeArtViewMode: (mode: 'preview' | 'source') => void;
  mockupDevice: ArtifactViewportDevice;
  onChangeMockupDevice: (device: ArtifactViewportDevice) => void;
  activeArtifactIsSvg: boolean;
  canOpenInBrowser: boolean;
  openingInBrowser: boolean;
  onOpenInBrowser: (art: LivingArtifact) => void;
  onExportSource: (art: LivingArtifact) => void;
  onCopySource: (text: string, label: string) => void;
  previewSrcDoc: string;
  isFullscreen: boolean;
  onChangeFullscreen: (next: boolean) => void;
  annotatorNode: React.ReactNode | null;
}

const MOBILE_MOCKUP_MAX_HEIGHT_PX = 844;
const MOBILE_STAGE_PADDING_PX = 32;

function generateArtifactBridgeNonce(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    const bytes = new Uint8Array(18);
    crypto.getRandomValues(bytes);
    let out = '';
    for (let i = 0; i < bytes.length; i += 1) {
      out += bytes[i].toString(16).padStart(2, '0');
    }
    return out;
  }
  return `kb_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 12)}`;
}

function renderArtifactKindIcon(kind: LivingArtifact['kind'], size = 13): React.ReactNode {
  if (kind === 'ui') return <Palette size={size} strokeWidth={1.65} trigger="none" />;
  if (kind === 'image') return <Image size={size} strokeWidth={1.65} trigger="none" />;
  if (kind === 'doc') return <FileText size={size} strokeWidth={1.65} trigger="none" />;
  return <Layers size={size} strokeWidth={1.65} trigger="none" />;
}

function hasOpenGlobalModal(): boolean {
  if (typeof document === 'undefined') return false;
  return Boolean(document.querySelector('.modal-backdrop, [role="dialog"][aria-modal="true"]'));
}

export function ArtifactStageWorkbench({
  threadId,
  stageOpen,
  stageTabActive,
  artifacts,
  activeArtifact,
  virtualPlanDoc,
  viewingPlanVirtualDoc,
  onSelectArtifact,
  onSelectVirtualPlanDoc,
  artViewMode,
  onChangeArtViewMode,
  mockupDevice,
  onChangeMockupDevice,
  activeArtifactIsSvg,
  canOpenInBrowser,
  openingInBrowser,
  onOpenInBrowser,
  onExportSource,
  onCopySource,
  previewSrcDoc,
  isFullscreen,
  onChangeFullscreen,
  annotatorNode,
}: ArtifactStageWorkbenchProps) {
  const [scaleMode, setScaleMode] = useState<ArtifactScaleMode>('fit');
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [containerSize, setContainerSize] = useState<{ width: number; height: number }>({
    width: 0,
    height: 0,
  });
  const [probedWidthState, setProbedWidthState] = useState<{
    nonce: string;
    width: number;
  }>({
    nonce: '',
    width: ARTIFACT_DESKTOP_BASE_WIDTH,
  });
  const [imageNaturalSize, setImageNaturalSize] = useState<{
    src: string;
    width: number;
    height: number;
  } | null>(null);

  const canvasHostRef = useRef<HTMLDivElement | null>(null);
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const switcherWrapRef = useRef<HTMLDivElement | null>(null);
  const moreWrapRef = useRef<HTMLDivElement | null>(null);
  const fullscreenBtnRef = useRef<HTMLButtonElement | null>(null);

  const escapeIme = useImeGuard();

  const isViewingPlan = Boolean(virtualPlanDoc && (viewingPlanVirtualDoc || !activeArtifact));
  const currentArtifact = isViewingPlan ? undefined : activeArtifact;

  const isIframePreview = Boolean(
    currentArtifact &&
      artViewMode === 'preview' &&
      (currentArtifact.kind === 'ui' || (currentArtifact.kind !== 'doc' && activeArtifactIsSvg)),
  );
  const isHtmlIframePreview = isIframePreview && !activeArtifactIsSvg;
  const isImagePreview = Boolean(
    currentArtifact &&
      artViewMode === 'preview' &&
      currentArtifact.kind === 'image' &&
      !activeArtifactIsSvg,
  );
  const canUseMobileViewport = Boolean(
    currentArtifact && artViewMode === 'preview' && currentArtifact.kind === 'ui',
  );
  const effectiveDevice: ArtifactViewportDevice = canUseMobileViewport ? mockupDevice : 'desktop';
  const isScalablePreview = isIframePreview || isImagePreview;

  // Reset scaleMode & transient state when switching thread or artifact
  const currentArtifactId = currentArtifact?.id ?? '';
  const currentArtifactVersion = currentArtifact?.version ?? '';
  useEffect(() => {
    setScaleMode('fit');
    setSwitcherOpen(false);
    setMoreMenuOpen(false);
    setImageNaturalSize(null);
  }, [threadId, currentArtifactId, isViewingPlan]);

  // Measure canvas host via rAF-coalesced ResizeObserver with <1px jitter guard
  useLayoutEffect(() => {
    const el = canvasHostRef.current;
    if (!el) return;

    let rafId: number | null = null;
    const commitMeasure = () => {
      rafId = null;
      const node = canvasHostRef.current;
      if (!node) return;
      const nextW = node.clientWidth;
      const nextH = node.clientHeight;
      setContainerSize((prev) => {
        if (Math.abs(prev.width - nextW) < 1 && Math.abs(prev.height - nextH) < 1) {
          return prev;
        }
        return { width: nextW, height: nextH };
      });
    };

    commitMeasure();

    if (typeof ResizeObserver !== 'function') {
      return undefined;
    }

    const ro = new ResizeObserver(() => {
      if (rafId !== null) return;
      rafId = requestAnimationFrame(commitMeasure);
    });
    ro.observe(el);

    return () => {
      ro.disconnect();
      if (rafId !== null) {
        cancelAnimationFrame(rafId);
      }
    };
  }, [stageOpen, stageTabActive, isFullscreen]);

  // Generate fresh bridge nonce & inject read-only probe ONLY for in-app HTML iframe previews
  // Keyed on artifact identity + previewSrcDoc (never fullscreen/scale/device) so iframe never reloads on fullscreen toggle.
  const bridgeBundle = useMemo(() => {
    if (!previewSrcDoc) {
      return { srcDoc: '', nonce: '' };
    }
    if (!isHtmlIframePreview) {
      return { srcDoc: previewSrcDoc, nonce: '' };
    }
    const nonce = generateArtifactBridgeNonce();
    return {
      srcDoc: injectArtifactStageBridge(previewSrcDoc, nonce),
      nonce,
    };
  }, [previewSrcDoc, isHtmlIframePreview, currentArtifactId, currentArtifactVersion]);

  // Keep refs synchronized so message/keyboard listeners remain stable
  const isFullscreenRef = useRef(isFullscreen);
  isFullscreenRef.current = isFullscreen;
  const moreMenuOpenRef = useRef(moreMenuOpen);
  moreMenuOpenRef.current = moreMenuOpen;
  const switcherOpenRef = useRef(switcherOpen);
  switcherOpenRef.current = switcherOpen;
  const onChangeFullscreenRef = useRef(onChangeFullscreen);
  onChangeFullscreenRef.current = onChangeFullscreen;
  const effectiveDeviceRef = useRef(effectiveDevice);
  effectiveDeviceRef.current = effectiveDevice;

  // Listen for sandboxed iframe bridge postMessages (strict source + nonce validation)
  useEffect(() => {
    if (!isHtmlIframePreview || !bridgeBundle.nonce) return;
    const expectedNonce = bridgeBundle.nonce;

    const handleMessage = (event: MessageEvent) => {
      const iframeWindow = iframeRef.current?.contentWindow;
      if (!iframeWindow || event.source !== iframeWindow) return;

      const parsed = parseArtifactStageBridgeMessage(event.data, expectedNonce);
      if (!parsed) return;

      if (parsed.type === 'metrics') {
        if (effectiveDeviceRef.current !== 'desktop') return;
        setProbedWidthState((prev) => {
          const current =
            prev.nonce === expectedNonce ? prev.width : ARTIFACT_DESKTOP_BASE_WIDTH;
          const next = Math.min(
            ARTIFACT_MAX_INTRINSIC_WIDTH,
            Math.max(ARTIFACT_DESKTOP_BASE_WIDTH, parsed.scrollWidth),
          );
          if (next <= current + 2) return prev;
          return {
            nonce: expectedNonce,
            width: next,
          };
        });
        return;
      }

      if (parsed.type === 'escape') {
        if (hasOpenGlobalModal()) return;
        if (moreMenuOpenRef.current) {
          setMoreMenuOpen(false);
          return;
        }
        if (switcherOpenRef.current) {
          setSwitcherOpen(false);
          return;
        }
        if (isFullscreenRef.current) {
          onChangeFullscreenRef.current(false);
          requestAnimationFrame(() => {
            fullscreenBtnRef.current?.focus({ preventScroll: true });
          });
        }
      }
    };

    window.addEventListener('message', handleMessage);
    return () => {
      window.removeEventListener('message', handleMessage);
    };
  }, [isHtmlIframePreview, bridgeBundle.nonce]);

  // Track window-level CJK IME composition state while Artifact tab is active
  useEffect(() => {
    if (!stageOpen || !stageTabActive) return;

    const onCompStart = () => escapeIme.compositionProps.onCompositionStart();
    const onCompUpdate = () => escapeIme.compositionProps.onCompositionUpdate();
    const onCompEnd = () => escapeIme.compositionProps.onCompositionEnd();
    const onBeforeInput = (e: Event) => {
      const inputType = (e as InputEvent).inputType;
      if (inputType === 'insertCompositionText') {
        escapeIme.compositionProps.onCompositionStart();
      } else if (inputType === 'insertFromComposition') {
        escapeIme.compositionProps.onCompositionEnd();
      }
    };
    const onBlur = () => {
      if (escapeIme.isComposingNow()) {
        escapeIme.compositionProps.onCompositionEnd();
      }
    };

    window.addEventListener('compositionstart', onCompStart, true);
    window.addEventListener('compositionupdate', onCompUpdate, true);
    window.addEventListener('compositionend', onCompEnd, true);
    window.addEventListener('beforeinput', onBeforeInput, true);
    window.addEventListener('blur', onBlur, true);
    return () => {
      window.removeEventListener('compositionstart', onCompStart, true);
      window.removeEventListener('compositionupdate', onCompUpdate, true);
      window.removeEventListener('compositionend', onCompEnd, true);
      window.removeEventListener('beforeinput', onBeforeInput, true);
      window.removeEventListener('blur', onBlur, true);
      if (escapeIme.isComposingNow()) {
        escapeIme.compositionProps.onCompositionEnd();
      }
    };
  }, [stageOpen, stageTabActive, escapeIme]);

  // Host Escape 4-level priority: IME -> prevented/Modal -> popovers -> exit fullscreen
  useEffect(() => {
    if (!stageOpen || !stageTabActive) return;
    if (!isFullscreen && !moreMenuOpen && !switcherOpen) return;

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      // Level 1: IME composition & 280ms post-composition latch exemption
      if (escapeIme.isImeEvent(e) || isImeComposingEvent(e)) return;
      // Level 2: Inner editor already consumed Escape, or top-level modal is open
      if (e.defaultPrevented || hasOpenGlobalModal()) return;
      // Level 3: Close toolbar popovers first while staying in fullscreen
      if (moreMenuOpenRef.current) {
        e.preventDefault();
        e.stopPropagation();
        setMoreMenuOpen(false);
        return;
      }
      if (switcherOpenRef.current) {
        e.preventDefault();
        e.stopPropagation();
        setSwitcherOpen(false);
        return;
      }
      // Level 4: Exit Artifact fullscreen
      if (isFullscreenRef.current) {
        e.preventDefault();
        e.stopPropagation();
        onChangeFullscreenRef.current(false);
      }
    };

    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [stageOpen, stageTabActive, isFullscreen, moreMenuOpen, switcherOpen, escapeIme]);

  // Close open popovers on outside click or when focus transfers into iframe
  useEffect(() => {
    if (!switcherOpen && !moreMenuOpen) return;

    const onMouseDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (switcherOpen && switcherWrapRef.current && target && !switcherWrapRef.current.contains(target)) {
        setSwitcherOpen(false);
      }
      if (moreMenuOpen && moreWrapRef.current && target && !moreWrapRef.current.contains(target)) {
        setMoreMenuOpen(false);
      }
    };

    const onWindowBlur = () => {
      if (document.activeElement === iframeRef.current) {
        setSwitcherOpen(false);
        setMoreMenuOpen(false);
      }
    };

    document.addEventListener('mousedown', onMouseDown);
    window.addEventListener('blur', onWindowBlur);
    return () => {
      document.removeEventListener('mousedown', onMouseDown);
      window.removeEventListener('blur', onWindowBlur);
    };
  }, [switcherOpen, moreMenuOpen]);

  // Compute intrinsic width for HTML vs SVG
  const svgIntrinsicWidth = useMemo(() => {
    if (!isIframePreview || !activeArtifactIsSvg || !currentArtifact) return null;
    return detectSvgIntrinsicWidth(currentArtifact.source);
  }, [isIframePreview, activeArtifactIsSvg, currentArtifact]);

  const effectiveProbedHtmlWidth =
    bridgeBundle.nonce && probedWidthState.nonce === bridgeBundle.nonce
      ? probedWidthState.width
      : ARTIFACT_DESKTOP_BASE_WIDTH;

  const iframeIntrinsicWidth: number | null = !isIframePreview
    ? null
    : activeArtifactIsSvg
    ? svgIntrinsicWidth
    : effectiveProbedHtmlWidth;

  const effectiveContainerHeightForScale =
    effectiveDevice === 'mobile'
      ? Math.min(containerSize.height, MOBILE_MOCKUP_MAX_HEIGHT_PX + MOBILE_STAGE_PADDING_PX)
      : containerSize.height;

  const viewportScale = useMemo(
    () =>
      computeArtifactViewportScale({
        containerWidth: containerSize.width,
        containerHeight: effectiveContainerHeightForScale,
        scaleMode,
        device: effectiveDevice,
        intrinsicWidth: iframeIntrinsicWidth,
      }),
    [
      containerSize.width,
      effectiveContainerHeightForScale,
      scaleMode,
      effectiveDevice,
      iframeIntrinsicWidth,
    ],
  );

  // Raster image fit percentage indicator
  const imageFitMetrics = useMemo(() => {
    if (
      !isImagePreview ||
      !currentArtifact ||
      !imageNaturalSize ||
      imageNaturalSize.src !== currentArtifact.source ||
      containerSize.width <= 0 ||
      containerSize.height <= 0
    ) {
      return { isScaled: false, scalePercent: 100 };
    }
    const availW = Math.max(1, containerSize.width - MOBILE_STAGE_PADDING_PX);
    const availH = Math.max(1, containerSize.height - MOBILE_STAGE_PADDING_PX);
    const raw = Math.min(1, availW / imageNaturalSize.width, availH / imageNaturalSize.height);
    if (raw >= ARTIFACT_SNAP_TO_ONE_THRESHOLD) {
      return { isScaled: false, scalePercent: 100 };
    }
    return {
      isScaled: true,
      scalePercent: Math.max(1, Math.round(raw * 100)),
    };
  }, [isImagePreview, currentArtifact, imageNaturalSize, containerSize.width, containerSize.height]);

  const isCompactToolbar = containerSize.width > 0 && containerSize.width < 460;

  const activeScaleIsScaled = isIframePreview ? viewportScale.isScaled : imageFitMetrics.isScaled;
  const activeScalePercent = isIframePreview
    ? viewportScale.scalePercent
    : imageFitMetrics.scalePercent;

  const scalePillLabel =
    scaleMode === 'actual'
      ? '100%'
      : activeScaleIsScaled
      ? isCompactToolbar
        ? `${activeScalePercent}%`
        : `自适应 · ${activeScalePercent}%`
      : '自适应';

  // Build item metadata for left identity / switcher
  const totalItems = artifacts.length + (virtualPlanDoc ? 1 : 0);
  const hasMultipleItems = totalItems > 1;

  const currentItemIndex = useMemo(() => {
    if (isViewingPlan) return 1;
    const offset = virtualPlanDoc ? 1 : 0;
    const idx = currentArtifact ? artifacts.findIndex((a) => a.id === currentArtifact.id) : -1;
    return idx >= 0 ? offset + idx + 1 : 1;
  }, [isViewingPlan, virtualPlanDoc, currentArtifact, artifacts]);

  const currentTitle = isViewingPlan
    ? virtualPlanDoc?.title || '执行方案 (Plan)'
    : currentArtifact?.title || '';
  const currentVersion = isViewingPlan ? '' : currentArtifact?.version || '';
  const currentTooltip = isViewingPlan
    ? currentTitle
    : [currentArtifact?.title, currentArtifact?.badge, currentArtifact?.version]
        .filter(Boolean)
        .join(' · ');
  const currentIcon = isViewingPlan ? (
    <FileText size={13} strokeWidth={1.65} trigger="none" />
  ) : currentArtifact ? (
    renderArtifactKindIcon(currentArtifact.kind, 13)
  ) : null;
  const currentCopyText = isViewingPlan
    ? virtualPlanDoc?.markdown ?? ''
    : currentArtifact?.source ?? '';

  const exportExtLabel = currentArtifact
    ? currentArtifact.kind === 'doc'
      ? '.md'
      : activeArtifactIsSvg
      ? '.svg'
      : currentArtifact.kind === 'ui'
      ? '.html'
      : '.txt'
    : '';

  // Compute exact styles for mobile mockup wrapper & scaled iframe
  const mobileFrameStyle: React.CSSProperties | undefined =
    effectiveDevice === 'mobile' && viewportScale.isScaled && viewportScale.logicalWidthPx
      ? {
          width: `${Math.min(
            Math.max(1, containerSize.width - MOBILE_STAGE_PADDING_PX),
            Math.round(viewportScale.logicalWidthPx * viewportScale.scale),
          )}px`,
          height: `${Math.min(
            MOBILE_MOCKUP_MAX_HEIGHT_PX,
            Math.max(360, containerSize.height - MOBILE_STAGE_PADDING_PX),
          )}px`,
        }
      : undefined;

  const iframeScaleStyle: React.CSSProperties = viewportScale.isScaled
    ? {
        position: 'absolute',
        top: 0,
        left: 0,
        width: `${viewportScale.logicalWidthPx}px`,
        height: `${viewportScale.logicalHeightPx}px`,
        transformOrigin: '0 0',
        transform: `scale(${viewportScale.scale})`,
      }
    : viewportScale.needsHorizontalScrollFallback && viewportScale.logicalWidthPx
    ? {
        position: 'relative',
        width: `${viewportScale.logicalWidthPx}px`,
        height: '100%',
        transform: 'none',
      }
    : {
        position: 'relative',
        width: '100%',
        height: '100%',
        transform: 'none',
      };

  const showToolbarDivider =
    (canUseMobileViewport && effectiveDevice === 'mobile') ||
    (isScalablePreview && effectiveDevice === 'desktop') ||
    Boolean(!isViewingPlan && currentArtifact);

  return (
    <div className={`artifact-workbench ${isFullscreen ? 'is-fullscreen' : ''}`}>
      {/* Single-Row 38px Restraint Toolbar */}
      <div className="artifact-toolbar">
        <div className="artifact-toolbar-identity-wrap" ref={switcherWrapRef}>
          {hasMultipleItems ? (
            <>
              <button
                type="button"
                className={`artifact-switcher-btn ${switcherOpen ? 'open' : ''}`}
                title={currentTooltip}
                aria-haspopup="menu"
                aria-expanded={switcherOpen}
                aria-label={`切换产物：${currentTitle}`}
                onClick={() => {
                  setMoreMenuOpen(false);
                  setSwitcherOpen((prev) => !prev);
                }}
              >
                <span className="artifact-identity-icon" aria-hidden="true">
                  {currentIcon}
                </span>
                <span className="artifact-identity-title">{currentTitle}</span>
                {currentVersion && !isCompactToolbar && (
                  <span className="artifact-identity-version">{currentVersion}</span>
                )}
                {!isCompactToolbar && (
                  <span className="artifact-switcher-count">
                    {currentItemIndex}/{totalItems}
                  </span>
                )}
                <ChevronDown
                  size={12}
                  strokeWidth={1.7}
                  className={`artifact-switcher-chevron ${switcherOpen ? 'rotated' : ''}`}
                  trigger="none"
                />
              </button>
              <AnchoredPopover
                open={switcherOpen}
                origin="top left"
                role="menu"
                ariaLabel="产物与执行方案列表"
                className="artifact-popover artifact-switcher-popover"
                style={
                  containerSize.width > 0
                    ? { maxWidth: Math.min(360, Math.max(196, containerSize.width - 24)) }
                    : undefined
                }
              >
                {virtualPlanDoc && (
                  <button
                    type="button"
                    role="menuitemradio"
                    aria-checked={isViewingPlan}
                    className={`artifact-menu-item ${isViewingPlan ? 'active' : ''}`}
                    onClick={() => {
                      onSelectVirtualPlanDoc(true);
                      setSwitcherOpen(false);
                    }}
                  >
                    <span className="artifact-menu-item-left">
                      <FileText size={13} strokeWidth={1.65} trigger="none" />
                      <span className="artifact-menu-item-title">执行方案 (Plan)</span>
                    </span>
                    <span className="artifact-menu-item-right">
                      {isViewingPlan && <Check size={13} strokeWidth={1.8} trigger="none" />}
                    </span>
                  </button>
                )}
                {artifacts.map((art) => {
                  const isActive = !isViewingPlan && art.id === currentArtifact?.id;
                  return (
                    <button
                      key={art.id}
                      type="button"
                      role="menuitemradio"
                      aria-checked={isActive}
                      className={`artifact-menu-item ${isActive ? 'active' : ''}`}
                      title={[art.title, art.badge, art.version].filter(Boolean).join(' · ')}
                      onClick={() => {
                        onSelectVirtualPlanDoc(false);
                        onSelectArtifact(art.id);
                        setSwitcherOpen(false);
                      }}
                    >
                      <span className="artifact-menu-item-left">
                        {renderArtifactKindIcon(art.kind, 13)}
                        <span className="artifact-menu-item-title">{art.title}</span>
                      </span>
                      <span className="artifact-menu-item-right">
                        {art.version && (
                          <span className="artifact-identity-version">{art.version}</span>
                        )}
                        {isActive && <Check size={13} strokeWidth={1.8} trigger="none" />}
                      </span>
                    </button>
                  );
                })}
              </AnchoredPopover>
            </>
          ) : (
            <div className="artifact-toolbar-identity" title={currentTooltip}>
              <span className="artifact-identity-icon" aria-hidden="true">
                {currentIcon}
              </span>
              <span className="artifact-identity-title">{currentTitle}</span>
              {currentVersion && (
                <span className="artifact-identity-version">{currentVersion}</span>
              )}
            </div>
          )}
        </div>

        <div className="artifact-toolbar-controls">
          {canUseMobileViewport && effectiveDevice === 'mobile' && (
            <button
              type="button"
              className="artifact-mobile-chip"
              title="恢复桌面视口 (1280px)"
              aria-label="退出移动视口"
              onClick={() => onChangeMockupDevice('desktop')}
            >
              <Smartphone size={11.5} strokeWidth={1.65} trigger="none" />
              <span>{isCompactToolbar ? '390px' : '手机 390px'}</span>
              <X size={11} strokeWidth={1.8} trigger="none" />
            </button>
          )}

          {isScalablePreview && effectiveDevice === 'desktop' && (
            <button
              type="button"
              className={`artifact-scale-pill ${scaleMode === 'actual' ? 'is-actual' : ''}`}
              aria-pressed={scaleMode === 'actual'}
              aria-label={scaleMode === 'fit' ? '切换至 100% 原始尺寸' : '切换至自适应缩放'}
              title={scaleMode === 'fit' ? '点击切换至 100% 原始尺寸' : '点击恢复自适应缩放'}
              onClick={() => setScaleMode((prev) => (prev === 'fit' ? 'actual' : 'fit'))}
            >
              {scalePillLabel}
            </button>
          )}

          {!isViewingPlan && currentArtifact && (
            <div className="seg artifact-mode-seg" role="radiogroup" aria-label="视图模式">
              <button
                type="button"
                role="radio"
                aria-checked={artViewMode === 'preview'}
                aria-label="预览"
                title="预览"
                className={`seg-btn artifact-mode-btn ${artViewMode === 'preview' ? 'on' : ''}`}
                onClick={() => onChangeArtViewMode('preview')}
              >
                {artViewMode === 'preview' && <SlidingIndicator layoutId="art-mode" />}
                <Eye size={13.5} strokeWidth={1.65} trigger="none" />
              </button>
              <button
                type="button"
                role="radio"
                aria-checked={artViewMode === 'source'}
                aria-label="源码"
                title="源码"
                className={`seg-btn artifact-mode-btn ${artViewMode === 'source' ? 'on' : ''}`}
                onClick={() => onChangeArtViewMode('source')}
              >
                {artViewMode === 'source' && <SlidingIndicator layoutId="art-mode" />}
                <Code size={13.5} strokeWidth={1.65} trigger="none" />
              </button>
            </div>
          )}

          {showToolbarDivider && <span className="artifact-toolbar-sep" aria-hidden="true" />}

          <div className="artifact-toolbar-actions">
            {!isViewingPlan && currentArtifact && canOpenInBrowser && (
              <button
                type="button"
                className="icon-btn sm action-icon artifact-toolbar-icon-btn"
                title="在浏览器打开"
                aria-label="在浏览器打开"
                disabled={openingInBrowser}
                onClick={() => onOpenInBrowser(currentArtifact)}
              >
                {openingInBrowser ? (
                  <LoaderCircle size={14} strokeWidth={1.65} className="run-icon" trigger="none" />
                ) : (
                  <ExternalLink size={14} strokeWidth={1.65} />
                )}
              </button>
            )}

            <div className="artifact-popover-anchor" ref={moreWrapRef}>
              <button
                type="button"
                className={`icon-btn sm action-icon artifact-toolbar-icon-btn ${
                  moreMenuOpen ? 'open' : ''
                }`}
                title="更多产物操作"
                aria-label="更多产物操作"
                aria-haspopup="menu"
                aria-expanded={moreMenuOpen}
                onClick={() => {
                  setSwitcherOpen(false);
                  setMoreMenuOpen((prev) => !prev);
                }}
              >
                <MoreHorizontal size={14} strokeWidth={1.65} trigger="none" />
              </button>
              <AnchoredPopover
                open={moreMenuOpen}
                origin="top right"
                role="menu"
                ariaLabel="更多产物操作"
                className="artifact-popover artifact-more-popover"
              >
                {canUseMobileViewport && (
                  <button
                    type="button"
                    role="menuitem"
                    className="artifact-menu-item"
                    onClick={() => {
                      onChangeMockupDevice(effectiveDevice === 'mobile' ? 'desktop' : 'mobile');
                      setMoreMenuOpen(false);
                    }}
                  >
                    <span className="artifact-menu-item-left">
                      {effectiveDevice === 'mobile' ? (
                        <Monitor size={13.5} strokeWidth={1.65} trigger="none" />
                      ) : (
                        <Smartphone size={13.5} strokeWidth={1.65} trigger="none" />
                      )}
                      <span className="artifact-menu-item-title">
                        {effectiveDevice === 'mobile'
                          ? '恢复桌面视口 (1280px)'
                          : '切换至移动视口 (390px)'}
                      </span>
                    </span>
                  </button>
                )}

                {isScalablePreview && (
                  <>
                    <button
                      type="button"
                      role="menuitemradio"
                      aria-checked={scaleMode === 'fit'}
                      className={`artifact-menu-item ${scaleMode === 'fit' ? 'active' : ''}`}
                      onClick={() => {
                        setScaleMode('fit');
                        setMoreMenuOpen(false);
                      }}
                    >
                      <span className="artifact-menu-item-left">
                        <span className="artifact-menu-item-title">自适应缩放</span>
                      </span>
                      <span className="artifact-menu-item-right">
                        {scaleMode === 'fit' && <Check size={13} strokeWidth={1.8} trigger="none" />}
                      </span>
                    </button>
                    <button
                      type="button"
                      role="menuitemradio"
                      aria-checked={scaleMode === 'actual'}
                      className={`artifact-menu-item ${scaleMode === 'actual' ? 'active' : ''}`}
                      onClick={() => {
                        setScaleMode('actual');
                        setMoreMenuOpen(false);
                      }}
                    >
                      <span className="artifact-menu-item-left">
                        <span className="artifact-menu-item-title">100% 原始尺寸</span>
                      </span>
                      <span className="artifact-menu-item-right">
                        {scaleMode === 'actual' && (
                          <Check size={13} strokeWidth={1.8} trigger="none" />
                        )}
                      </span>
                    </button>
                  </>
                )}

                {(canUseMobileViewport || isScalablePreview) && (
                  <div className="artifact-menu-sep" role="separator" />
                )}

                <button
                  type="button"
                  role="menuitem"
                  className="artifact-menu-item"
                  onClick={() => {
                    onCopySource(currentCopyText, currentTitle);
                    setMoreMenuOpen(false);
                  }}
                >
                  <span className="artifact-menu-item-left">
                    <Copy size={13.5} strokeWidth={1.65} trigger="none" />
                    <span className="artifact-menu-item-title">复制源码</span>
                  </span>
                </button>

                {!isViewingPlan && currentArtifact && (
                  <button
                    type="button"
                    role="menuitem"
                    className="artifact-menu-item"
                    onClick={() => {
                      onExportSource(currentArtifact);
                      setMoreMenuOpen(false);
                    }}
                  >
                    <span className="artifact-menu-item-left">
                      <Download size={13.5} strokeWidth={1.65} trigger="none" />
                      <span className="artifact-menu-item-title">
                        导出文件 ({exportExtLabel})
                      </span>
                    </span>
                  </button>
                )}
              </AnchoredPopover>
            </div>

            <button
              ref={fullscreenBtnRef}
              type="button"
              className={`icon-btn sm action-icon artifact-toolbar-icon-btn ${
                isFullscreen ? 'active' : ''
              }`}
              title={isFullscreen ? '退出全屏 (Esc)' : '全屏预览'}
              aria-label={isFullscreen ? '退出全屏' : '全屏预览'}
              aria-pressed={isFullscreen}
              onClick={() => onChangeFullscreen(!isFullscreen)}
            >
              {isFullscreen ? (
                <Minimize size={14} strokeWidth={1.65} />
              ) : (
                <Expand size={14} strokeWidth={1.65} />
              )}
            </button>
          </div>
        </div>
      </div>

      {/* Main Canvas Host — same mount tree across fullscreen toggles (zero iframe unmount) */}
      <div className="artifact-canvas-host" ref={canvasHostRef}>
        {annotatorNode ? (
          <div className="artifact-doc-host">{annotatorNode}</div>
        ) : currentArtifact && artViewMode === 'source' ? (
          <div className="artifact-src-host">
            <pre className="artifact-src">{currentArtifact.source}</pre>
          </div>
        ) : currentArtifact && isIframePreview ? (
          <div
            className={`artifact-stage grow ${
              effectiveDevice === 'mobile' ? 'is-mobile th-dotgrid' : 'is-desktop'
            }`}
          >
            <div
              className={`ui-mockup-frame live ${
                effectiveDevice === 'mobile' ? 'mobile' : 'desktop'
              } ${viewportScale.isScaled ? 'is-scaled' : ''}`}
              style={mobileFrameStyle}
            >
              <div
                className="artifact-viewport-clip"
                style={{
                  overflowX: viewportScale.needsHorizontalScrollFallback ? 'auto' : 'hidden',
                  overflowY: 'hidden',
                }}
              >
                <iframe
                  ref={iframeRef}
                  className={`artifact-iframe full ${viewportScale.isScaled ? 'is-scaled' : ''}`}
                  style={iframeScaleStyle}
                  title={currentArtifact.title}
                  sandbox={activeArtifactIsSvg ? '' : 'allow-scripts'}
                  referrerPolicy="no-referrer"
                  srcDoc={bridgeBundle.srcDoc}
                />
              </div>
            </div>
          </div>
        ) : currentArtifact && isImagePreview ? (
          <div className={`artifact-image-stage ${scaleMode === 'actual' ? 'is-actual' : 'is-fit'}`}>
            <img
              src={currentArtifact.source}
              alt={currentArtifact.title}
              className="artifact-img-preview"
              onLoad={(e) => {
                const img = e.currentTarget;
                if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                  setImageNaturalSize({
                    src: currentArtifact.source,
                    width: img.naturalWidth,
                    height: img.naturalHeight,
                  });
                }
              }}
            />
          </div>
        ) : currentArtifact ? (
          <div className="artifact-src-host">
            <pre className="artifact-src">{currentArtifact.source}</pre>
          </div>
        ) : null}
      </div>
    </div>
  );
}

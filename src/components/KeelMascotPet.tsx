import React, { useCallback, useEffect, useRef, useState } from 'react';
import type {
  MascotApplyRequest,
  MascotDashboard,
  MascotQuickBotRequest,
  MascotSuggestion,
  PermissionMode,
} from '../types/ipc';
import type { KeelExtSettings } from './settings/extSettings';
import { MascotPopover } from './MascotPopover';
import '../styles/mascot.css';

export type MascotMood =
  | 'idle'
  | 'doze'
  | 'typing'
  | 'working'
  | 'celebrate'
  | 'alert'
  | 'tip';

export interface KeelMascotSvgProps {
  size?: number;
  mood?: MascotMood;
  blinking?: boolean;
  className?: string;
}

const DISMISSED_SUGGESTIONS_STORAGE_KEY = 'keel:mascot:dismissed-suggestions:v2';

function readPersistedIdSet(key: string): Set<string> {
  try {
    const raw = window.localStorage.getItem(key);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      return new Set(parsed.filter((v): v is string => typeof v === 'string' && v.length > 0));
    }
  } catch {
    // ignore storage access errors
  }
  return new Set();
}

function writePersistedIdSet(key: string, ids: ReadonlySet<string>): void {
  try {
    window.localStorage.setItem(key, JSON.stringify(Array.from(ids)));
  } catch {
    // ignore storage access errors
  }
}

/**
 * Canonical semantic action key so AI-generated and local-rule suggestions targeting the
 * same action/setting deduplicate cleanly and stay permanently dismissed across restarts.
 */
export function getSuggestionSemanticKey(s: MascotSuggestion): string {
  const kind = (s.actionKind || '').trim().toLowerCase();
  const payload =
    s.actionPayload && typeof s.actionPayload === 'object'
      ? (s.actionPayload as Record<string, unknown>)
      : {};
  if (kind === 'set_default_engine_effort') {
    const eng = String(payload.engine ?? '').trim().toUpperCase();
    return `sem:${kind}:${eng}`;
  }
  if (kind === 'update_permission_mode') {
    const mode = String(payload.permissionMode ?? payload.permission_mode ?? '')
      .trim()
      .toLowerCase();
    return `sem:${kind}:${mode}`;
  }
  if (kind === 'add_permission_rule') {
    const mk = String(payload.matchKind ?? payload.match_kind ?? '').trim().toLowerCase();
    const pat = String(payload.pattern ?? '').trim().toLowerCase();
    return `sem:${kind}:${mk}:${pat}`;
  }
  if (kind === 'create_bot') {
    const preset = String(payload.presetId ?? payload.preset_id ?? '').trim().toLowerCase();
    const repo = String(payload.repoName ?? payload.repo_name ?? '').trim().toLowerCase();
    return `sem:${kind}:${preset}:${repo}`;
  }
  if (kind === 'save_memory') {
    const tier = String(payload.tier ?? 'L1').trim().toUpperCase();
    const scope = String(payload.scope ?? '').trim().toLowerCase();
    return `sem:${kind}:${tier}:${scope}`;
  }
  if (kind === 'update_extended_settings') {
    const pairs = Object.keys(payload)
      .sort()
      .map((k) => `${k}=${JSON.stringify(payload[k])}`);
    return `sem:${kind}:${pairs.join(',')}`;
  }
  return `sem:${kind}:${s.id.trim().toLowerCase()}`;
}

/**
 * Filter unapplied, non-dismissed suggestions with `source === 'ai'` prioritized
 * ahead of local suggestions, deduplicating by both ID and semantic action target.
 */
export function selectPendingSuggestions(
  suggestions: ReadonlyArray<MascotSuggestion> | undefined | null,
  dismissedIds: ReadonlySet<string>,
): MascotSuggestion[] {
  if (!suggestions || suggestions.length === 0) return [];
  const ordered = [
    ...suggestions.filter((s) => s.source === 'ai'),
    ...suggestions.filter((s) => s.source !== 'ai'),
  ];
  const seenIds = new Set<string>();
  const seenSemantic = new Set<string>();
  const result: MascotSuggestion[] = [];
  for (const s of ordered) {
    if (s.appliedHistoryId) continue;
    const semKey = getSuggestionSemanticKey(s);
    if (dismissedIds.has(s.id) || dismissedIds.has(semKey)) continue;
    if (seenIds.has(s.id) || seenSemantic.has(semKey)) continue;
    seenIds.add(s.id);
    seenSemantic.add(semKey);
    result.push(s);
  }
  return result;
}

/**
 * Convert a suggestion title into a warm, concise conversational Chinese question
 * without tags or dashboard jargon.
 */
export function formatSuggestionQuestion(title: string): string {
  const clean = title.trim().replace(/[。！!？?]+$/, '');
  if (!clean) return '要不要试试这个小调整？';
  if (/^(要不要|是否|想不想|要帮你|帮你)/.test(clean)) {
    return `${clean}？`;
  }
  const natural = clean
    .replace(/^一键/, '')
    .replace(/一键(?=创建|开启|配置|搭建|切换)/g, '');
  if (/^子线程/.test(natural)) {
    return `要不要让${natural}？`;
  }
  return `要不要${natural}？`;
}

/**
 * Crisp, zero-seam SVG pointer tail anchored to the bottom-right of a speech bubble,
 * pointing directly down toward the center of KeelMascotPet.
 */
export function MascotBubbleTail() {
  return (
    <svg
      className="km-bubble-tail"
      width="18"
      height="10"
      viewBox="0 0 18 10"
      aria-hidden="true"
    >
      <path
        d="M 0 0 L 18 0 L 18 1.5 L 10.5 8.6 Q 9 9.9 7.5 8.6 L 0 1.5 Z"
        fill="var(--mascot-bubble-bg)"
      />
      <path
        d="M 0.5 1.5 L 7.5 8.4 Q 9 9.7 10.5 8.4 L 17.5 1.5"
        fill="none"
        stroke="var(--mascot-bubble-border)"
        strokeWidth="1"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

/**
 * Iconic 22x18 retro pixel-art SVG for Keel's single native mascot 「Keel (@keel)」.
 * Uses semantic theme CSS tokens (`--mascot-*`) so both Light (Geist) and Dark
 * (Linear / Vesper / Flexoki) themes maintain razor-sharp contrast.
 */
export function KeelMascotSvg({
  size = 40,
  mood = 'idle',
  blinking = false,
  className,
}: KeelMascotSvgProps) {
  const height = Math.round((size * 18) / 22);
  const waving = mood === 'tip';

  return (
    <svg
      width={size}
      height={height}
      viewBox="0 0 22 18"
      shapeRendering="crispEdges"
      className={className ? `km-pixel-svg ${className}` : 'km-pixel-svg'}
      aria-hidden="true"
    >
      {/* ── Wagging pixel tail (right side) ── */}
      <g className="km-tail">
        <rect x="18" y="10" width="2" height="2" fill="var(--mascot-body)" />
        <rect x="19" y="9" width="2" height="1" fill="var(--mascot-outline)" />
        <rect x="20" y="10" width="1" height="1" fill="var(--mascot-crest)" />
        <rect x="21" y="9" width="1" height="2" fill="var(--mascot-outline)" />
        <rect x="19" y="12" width="2" height="1" fill="var(--mascot-outline)" />
      </g>

      {/* ── Horns & Dorsal Keel Crest ── */}
      {/* Left horn */}
      <rect x="5" y="0" width="2" height="1" fill="var(--mascot-outline)" />
      <rect x="4" y="1" width="1" height="2" fill="var(--mascot-outline)" />
      <rect x="7" y="1" width="1" height="1" fill="var(--mascot-outline)" />
      <rect x="5" y="1" width="1" height="1" fill="var(--mascot-crest-hi)" />
      <rect x="6" y="1" width="1" height="1" fill="var(--mascot-crest)" />
      {/* Center crest fin */}
      <rect x="10" y="0" width="2" height="1" fill="var(--mascot-outline)" />
      <rect x="9" y="1" width="1" height="1" fill="var(--mascot-outline)" />
      <rect x="12" y="1" width="1" height="1" fill="var(--mascot-outline)" />
      <rect x="10" y="1" width="1" height="1" fill="var(--mascot-crest-hi)" />
      <rect x="11" y="1" width="1" height="1" fill="var(--mascot-crest)" />
      {/* Right horn */}
      <rect x="15" y="0" width="2" height="1" fill="var(--mascot-outline)" />
      <rect x="14" y="1" width="1" height="1" fill="var(--mascot-outline)" />
      <rect x="17" y="1" width="1" height="2" fill="var(--mascot-outline)" />
      <rect x="15" y="1" width="1" height="1" fill="var(--mascot-crest)" />
      <rect x="16" y="1" width="1" height="1" fill="var(--mascot-crest-hi)" />

      {/* ── Head & Torso Pixel Outline ── */}
      <rect x="5" y="2" width="12" height="1" fill="var(--mascot-outline)" />
      {/* Crest roots peeking into brow */}
      <rect x="6" y="2" width="1" height="1" fill="var(--mascot-crest)" />
      <rect x="10" y="2" width="2" height="1" fill="var(--mascot-crest)" />
      <rect x="15" y="2" width="1" height="1" fill="var(--mascot-crest)" />

      {/* Side ear/fin nubs */}
      <rect x="2" y="4" width="1" height="2" fill="var(--mascot-outline)" />
      <rect x="3" y="3" width="1" height="1" fill="var(--mascot-outline)" />
      <rect x="3" y="4" width="1" height="1" fill="var(--mascot-crest)" />
      <rect x="3" y="5" width="1" height="1" fill="var(--mascot-body-shade)" />
      <rect x="3" y="6" width="1" height="2" fill="var(--mascot-outline)" />

      <rect x="19" y="4" width="1" height="2" fill="var(--mascot-outline)" />
      <rect x="18" y="3" width="1" height="1" fill="var(--mascot-outline)" />
      <rect x="18" y="4" width="1" height="1" fill="var(--mascot-crest)" />
      <rect x="18" y="5" width="1" height="1" fill="var(--mascot-body-shade)" />
      <rect x="18" y="6" width="1" height="2" fill="var(--mascot-outline)" />

      {/* Torso side & bottom outlines */}
      <rect x="3" y="8" width="1" height="4" fill="var(--mascot-outline)" />
      <rect x="18" y="8" width="1" height="4" fill="var(--mascot-outline)" />
      <rect x="4" y="12" width="1" height="1" fill="var(--mascot-outline)" />
      <rect x="17" y="12" width="1" height="1" fill="var(--mascot-outline)" />
      <rect x="4" y="13" width="14" height="1" fill="var(--mascot-outline)" />

      {/* ── Main Body Fill & Retro Shading ── */}
      <rect x="4" y="3" width="14" height="10" fill="var(--mascot-body)" />
      {/* Top seafoam highlights */}
      <rect x="5" y="3" width="3" height="1" fill="var(--mascot-body-hi)" />
      <rect x="10" y="3" width="2" height="1" fill="var(--mascot-body-hi)" />
      <rect x="14" y="3" width="3" height="1" fill="var(--mascot-body-hi)" />
      {/* Lower flank shading */}
      <rect x="4" y="10" width="1" height="2" fill="var(--mascot-body-shade)" />
      <rect x="5" y="12" width="2" height="1" fill="var(--mascot-body-shade)" />
      <rect x="17" y="10" width="1" height="2" fill="var(--mascot-body-shade)" />
      <rect x="15" y="12" width="2" height="1" fill="var(--mascot-body-shade)" />

      {/* ── Warm Ivory Keel Belly ── */}
      <rect x="8" y="8" width="6" height="1" fill="var(--mascot-belly)" />
      <rect x="7" y="9" width="8" height="3" fill="var(--mascot-belly)" />
      <rect x="8" y="12" width="6" height="1" fill="var(--mascot-belly)" />
      {/* Subtle keel-rib accent pixel */}
      <rect x="9" y="10" width="4" height="1" fill="var(--mascot-crest-hi)" opacity="0.5" />

      {/* ── Rosy Pixel Cheeks ── */}
      <rect x="5" y="7" width="2" height="1" fill="var(--mascot-cheek)" opacity="0.88" />
      <rect x="15" y="7" width="2" height="1" fill="var(--mascot-cheek)" opacity="0.88" />

      {/* ── Expressive Eyes (State-Driven) ── */}
      {mood === 'doze' ? (
        <>
          <rect x="6" y="6" width="3" height="1" fill="var(--mascot-eye)" />
          <rect x="13" y="6" width="3" height="1" fill="var(--mascot-eye)" />
        </>
      ) : mood === 'celebrate' ? (
        <>
          {/* Happy ^ ^ eyes */}
          <rect x="6" y="6" width="1" height="1" fill="var(--mascot-eye)" />
          <rect x="7" y="5" width="1" height="1" fill="var(--mascot-eye)" />
          <rect x="8" y="6" width="1" height="1" fill="var(--mascot-eye)" />
          <rect x="13" y="6" width="1" height="1" fill="var(--mascot-eye)" />
          <rect x="14" y="5" width="1" height="1" fill="var(--mascot-eye)" />
          <rect x="15" y="6" width="1" height="1" fill="var(--mascot-eye)" />
          {/* Happy pixel smile */}
          <rect x="10" y="7" width="2" height="1" fill="var(--mascot-eye)" />
        </>
      ) : mood === 'alert' ? (
        <>
          {/* Wide startled eyes */}
          <rect x="6" y="5" width="3" height="2" fill="var(--mascot-eye-shine)" />
          <rect x="7" y="5" width="1" height="2" fill="var(--mascot-eye)" />
          <rect x="13" y="5" width="3" height="2" fill="var(--mascot-eye-shine)" />
          <rect x="14" y="5" width="1" height="2" fill="var(--mascot-eye)" />
          {/* Tiny 'o' mouth */}
          <rect x="10" y="7" width="2" height="1" fill="var(--mascot-eye)" />
        </>
      ) : mood === 'typing' ? (
        <>
          {/* Curious downward-peeking eyes */}
          <rect x="7" y="6" width="2" height="2" fill="var(--mascot-eye)" />
          <rect x="7" y="6" width="1" height="1" fill="var(--mascot-eye-shine)" />
          <rect x="13" y="6" width="2" height="2" fill="var(--mascot-eye)" />
          <rect x="13" y="6" width="1" height="1" fill="var(--mascot-eye-shine)" />
        </>
      ) : blinking ? (
        <>
          {/* Natural blink frame */}
          <rect x="7" y="6" width="2" height="1" fill="var(--mascot-eye)" />
          <rect x="13" y="6" width="2" height="1" fill="var(--mascot-eye)" />
        </>
      ) : (
        <>
          {/* Bright crisp eyes with catchlight */}
          <rect x="7" y="5" width="2" height="2" fill="var(--mascot-eye)" />
          <rect x="7" y="5" width="1" height="1" fill="var(--mascot-eye-shine)" />
          <rect x="13" y="5" width="2" height="2" fill="var(--mascot-eye)" />
          <rect x="13" y="5" width="1" height="1" fill="var(--mascot-eye-shine)" />
          {/* Gentle tiny pixel smile */}
          <rect x="10" y="7" width="2" height="1" fill="var(--mascot-body-shade)" />
        </>
      )}

      {/* ── Tiny Paws Gripping Composer Top Border ── */}
      {waving ? (
        /* Raised waving left paw in 'tip' mood */
        <>
          <rect x="1" y="9" width="2" height="1" fill="var(--mascot-outline)" />
          <rect x="0" y="10" width="1" height="2" fill="var(--mascot-outline)" />
          <rect x="1" y="10" width="2" height="2" fill="var(--mascot-body-hi)" />
          <rect x="1" y="12" width="2" height="1" fill="var(--mascot-outline)" />
        </>
      ) : (
        /* Left gripping paw */
        <>
          <rect x="5" y="14" width="1" height="2" fill="var(--mascot-outline)" />
          <rect x="8" y="14" width="1" height="2" fill="var(--mascot-outline)" />
          <rect x="6" y="14" width="2" height="2" fill="var(--mascot-body)" />
          <rect x="6" y="14" width="1" height="1" fill="var(--mascot-body-hi)" />
          <rect x="6" y="16" width="2" height="1" fill="var(--mascot-outline)" />
        </>
      )}

      {/* Right gripping paw */}
      <rect x="13" y="14" width="1" height="2" fill="var(--mascot-outline)" />
      <rect x="16" y="14" width="1" height="2" fill="var(--mascot-outline)" />
      <rect x="14" y="14" width="2" height="2" fill="var(--mascot-body)" />
      <rect x="14" y="14" width="1" height="1" fill="var(--mascot-body-hi)" />
      <rect x="14" y="16" width="2" height="1" fill="var(--mascot-outline)" />
    </svg>
  );
}

export interface KeelMascotPetProps {
  visible: boolean;
  isBusy?: boolean;
  hasError?: boolean;
  hasPendingAttention?: boolean;
  isTyping?: boolean;
  justFinishedTick?: number;
  suppressOverlays?: boolean;
  popoverOpen: boolean;
  onTogglePopover: () => void;
  onClosePopover: () => void;
  dashboard: MascotDashboard | null;
  loadingDashboard?: boolean;
  refreshingAi?: boolean;
  currentRepoName?: string | null;
  extSettings: KeelExtSettings;
  permissionMode: PermissionMode;
  onRefreshAi: (force?: boolean) => Promise<void>;
  onApplySuggestion: (req: MascotApplyRequest) => Promise<void>;
  onUndoAdaptation: (historyId: string) => Promise<void>;
  onQuickCreateBot: (req: MascotQuickBotRequest) => Promise<void>;
  onHidePet: () => Promise<void>;
  onOpenMascotChat: (initialMessage?: string) => void;
}

const DOZE_IDLE_MS = 45_000;
const CELEBRATE_DURATION_MS = 3_500;

export function KeelMascotPet({
  visible,
  isBusy = false,
  hasError = false,
  hasPendingAttention = false,
  isTyping = false,
  justFinishedTick = 0,
  suppressOverlays: _suppressOverlays = false,
  popoverOpen,
  onTogglePopover,
  onClosePopover,
  dashboard,
  loadingDashboard = false,
  refreshingAi = false,
  currentRepoName = null,
  extSettings,
  permissionMode,
  onRefreshAi,
  onApplySuggestion,
  onUndoAdaptation,
  onQuickCreateBot,
  onHidePet,
  onOpenMascotChat,
}: KeelMascotPetProps) {
  const anchorRef = useRef<HTMLDivElement | null>(null);
  const [blinking, setBlinking] = useState(false);
  const [isDozing, setIsDozing] = useState(false);
  const [isCelebrating, setIsCelebrating] = useState(false);
  const [dismissedIds, setDismissedIds] = useState<Set<string>>(() =>
    readPersistedIdSet(DISMISSED_SUGGESTIONS_STORAGE_KEY),
  );
  const lastFinishedTickRef = useRef<number>(justFinishedTick);
  const idleTimerRef = useRef<number | null>(null);

  const handleDismissSuggestion = useCallback(
    (suggestionId: string) => {
      const matched = dashboard?.suggestions?.find((s) => s.id === suggestionId);
      const semKey = matched ? getSuggestionSemanticKey(matched) : null;
      setDismissedIds((prev) => {
        if (prev.has(suggestionId) && (!semKey || prev.has(semKey))) return prev;
        const next = new Set(prev);
        next.add(suggestionId);
        if (semKey) next.add(semKey);
        writePersistedIdSet(DISMISSED_SUGGESTIONS_STORAGE_KEY, next);
        return next;
      });
    },
    [dashboard?.suggestions],
  );

  const handleResetDismissed = useCallback(() => {
    const empty = new Set<string>();
    setDismissedIds(empty);
    writePersistedIdSet(DISMISSED_SUGGESTIONS_STORAGE_KEY, empty);
  }, []);

  // Celebrate for ~3.5s whenever a turn finishes cleanly
  useEffect(() => {
    if (justFinishedTick <= 0 || justFinishedTick === lastFinishedTickRef.current) {
      lastFinishedTickRef.current = justFinishedTick;
      return;
    }
    lastFinishedTickRef.current = justFinishedTick;
    if (hasError) return;
    setIsCelebrating(true);
    setIsDozing(false);
    const timer = window.setTimeout(() => {
      setIsCelebrating(false);
    }, CELEBRATE_DURATION_MS);
    return () => window.clearTimeout(timer);
  }, [justFinishedTick, hasError]);

  // 45s inactivity timer -> transition to 'doze' mood
  const resetActivityTimer = useCallback(() => {
    setIsDozing(false);
    if (idleTimerRef.current !== null) {
      window.clearTimeout(idleTimerRef.current);
      idleTimerRef.current = null;
    }
    if (
      isBusy ||
      isTyping ||
      hasError ||
      hasPendingAttention ||
      popoverOpen ||
      isCelebrating
    ) {
      return;
    }
    idleTimerRef.current = window.setTimeout(() => {
      setIsDozing(true);
    }, DOZE_IDLE_MS);
  }, [
    isBusy,
    isTyping,
    hasError,
    hasPendingAttention,
    popoverOpen,
    isCelebrating,
  ]);

  useEffect(() => {
    if (!visible) return;
    resetActivityTimer();
    return () => {
      if (idleTimerRef.current !== null) {
        window.clearTimeout(idleTimerRef.current);
        idleTimerRef.current = null;
      }
    };
  }, [visible, resetActivityTimer]);

  // Natural periodic eye blink (~3.2s - 5.4s cadence)
  useEffect(() => {
    if (!visible) return;
    let blinkTimeout: number | null = null;
    let unblinkTimeout: number | null = null;
    let cancelled = false;

    const scheduleNextBlink = () => {
      const delay = 3200 + Math.floor(Math.random() * 2200);
      blinkTimeout = window.setTimeout(() => {
        if (cancelled) return;
        setBlinking(true);
        unblinkTimeout = window.setTimeout(() => {
          if (cancelled) return;
          setBlinking(false);
          scheduleNextBlink();
        }, 150);
      }, delay);
    };

    scheduleNextBlink();
    return () => {
      cancelled = true;
      if (blinkTimeout !== null) window.clearTimeout(blinkTimeout);
      if (unblinkTimeout !== null) window.clearTimeout(unblinkTimeout);
    };
  }, [visible]);

  // Outside click & Escape dismiss for MascotPopover
  useEffect(() => {
    if (!popoverOpen) return;
    const handleMouseDown = (e: MouseEvent) => {
      if (anchorRef.current && !anchorRef.current.contains(e.target as Node)) {
        onClosePopover();
      }
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        onClosePopover();
      }
    };
    window.addEventListener('mousedown', handleMouseDown, true);
    window.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.removeEventListener('mousedown', handleMouseDown, true);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [popoverOpen, onClosePopover]);

  if (!visible) return null;

  const mood: MascotMood =
    hasError || hasPendingAttention
      ? 'alert'
      : isCelebrating
      ? 'celebrate'
      : isBusy
      ? 'working'
      : isTyping
      ? 'typing'
      : isDozing
      ? 'doze'
      : 'idle';

  const moodLabelMap: Record<MascotMood, string> = {
    idle: 'Keel (@keel) · 点击聊一聊或调整配置',
    doze: 'Keel 打了个盹 · 点击唤醒',
    typing: 'Keel 正在看你输入 · 点击聊一聊',
    working: 'Keel 正陪你处理中 · 点击聊一聊',
    celebrate: '刚刚搞定了！点击与 Keel 聊一聊',
    alert: '有待处理的提醒或异常 · 点击查看',
    tip: 'Keel (@keel) · 点击聊一聊',
  };

  return (
    <div
      ref={anchorRef}
      className={`km-perch-anchor ${popoverOpen ? 'popover-open' : ''}`}
      onClick={(e) => e.stopPropagation()}
    >
      {/* Perched Pixel Mascot Button (stays quiet on its perch until clicked — zero unsolicited popups) */}
      <button
        type="button"
        className="km-pet-btn"
        aria-label={moodLabelMap[mood]}
        aria-expanded={popoverOpen}
        aria-haspopup="dialog"
        title={moodLabelMap[mood]}
        onMouseEnter={resetActivityTimer}
        onClick={() => {
          resetActivityTimer();
          onTogglePopover();
        }}
      >
        <span className={`km-pet-svg-wrap mood-${mood}`}>
          <KeelMascotSvg size={42} mood={mood} blinking={blinking} />

          {mood === 'doze' && (
            <span className="km-zzz" aria-hidden="true">
              <span>z</span>
              <span>Z</span>
              <span>z</span>
            </span>
          )}

          {mood === 'alert' && (
            <span className="km-alert-badge" aria-hidden="true">
              !
            </span>
          )}

          {(mood === 'celebrate' || mood === 'working') && (
            <span className="km-sparkles" aria-hidden="true">
              <span className="km-spark-px s1" />
              <span className="km-spark-px s2" />
              {mood === 'celebrate' && <span className="km-spark-px s3" />}
            </span>
          )}
        </span>
      </button>

      {/* Airy Conversational Speech-Bubble Dialog Anchored Above Mascot */}
      <MascotPopover
        open={popoverOpen}
        dashboard={dashboard}
        loading={loadingDashboard}
        refreshingAi={refreshingAi}
        currentRepoName={currentRepoName}
        extSettings={extSettings}
        permissionMode={permissionMode}
        onClose={onClosePopover}
        onRefreshAi={onRefreshAi}
        onApplySuggestion={onApplySuggestion}
        onUndoAdaptation={onUndoAdaptation}
        onQuickCreateBot={onQuickCreateBot}
        onHidePet={onHidePet}
        onOpenMascotChat={onOpenMascotChat}
        dismissedIds={dismissedIds}
        onDismissSuggestion={handleDismissSuggestion}
        onResetDismissed={handleResetDismissed}
      />
    </div>
  );
}

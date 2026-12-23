import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  Check,
  ChevronDown,
  ChevronRight,
  LoaderCircle,
  RotateCw,
  Search,
  Sliders,
  Terminal,
  X,
} from 'lucide-react';
import type {
  AcpConfigChoice,
  AcpConfigOption,
  AcpEngineConfigState,
  CustomAcpAgent,
  EngineId,
  EngineInfo,
  SetAcpConfigRequest,
} from '../types/ipc';
import {
  computeModelPickerPopoverLayout,
  isSameModelPickerPopoverLayout,
  type ModelPickerPopoverLayout,
  type PopoverHorizontalAlign,
} from '../lib/modelPickerPopoverLayout';
import { useImeGuard } from '../lib/ime';
import { AnchoredPopover } from './motion/Overlays';
import { ENGINE_META, ENGINE_ORDER, EngineLogo, ModelLogo } from './VendorLogo';
import '../styles/model-effort.css';

export type { AcpConfigChoice, AcpConfigOption, AcpEngineConfigState, SetAcpConfigRequest };

export interface ModelEffortPickerProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  engine: EngineId;
  engines: EngineInfo[];
  customAgents: CustomAcpAgent[];
  activeCustomAgent: CustomAcpAgent | null;
  options: AcpConfigOption[];
  effortByModel?: Record<string, AcpConfigOption | null>;
  loading?: boolean;
  busy?: boolean;
  pendingForNextTurn?: boolean;
  popoverAlign?: PopoverHorizontalAlign;
  /** Optional initial search filter pre-filled when opened via `/model <query>`. */
  initialSearchQuery?: string;
  onInitialSearchConsumed?: () => void;
  onSelectEngine: (engine: EngineId) => void;
  onSelectCustomAgent: (customAgentId: string) => void;
  onSelectConfig: (configId: string, value: string) => void;
  onRefresh?: () => void;
  onOpenSettings: (targetEngine?: EngineId) => void;
}

const SEARCH_THRESHOLD = 8;

function isModelOption(opt: AcpConfigOption): boolean {
  const cat = opt.category.toLowerCase();
  const id = opt.id.toLowerCase();
  return cat === 'model' || id === 'model' || id === '__legacy_model__';
}

function isEffortOption(opt: AcpConfigOption): boolean {
  const cat = opt.category.toLowerCase();
  const id = opt.id.toLowerCase();
  return (
    cat === 'effort' ||
    cat === 'thought_level' ||
    cat === 'reasoning_effort' ||
    id === 'thought_level' ||
    id === 'reasoning_effort' ||
    id === 'effort'
  );
}

function formatModelTriggerLabel(choice: AcpConfigChoice | undefined, fallbackValue: string): string {
  const raw = (choice?.name || fallbackValue || 'Model').trim();
  if (!raw.includes(' ') && raw.includes('/')) {
    const seg = raw.slice(raw.lastIndexOf('/') + 1).trim();
    if (seg) return seg;
  }
  return raw;
}

function formatModelSubtitle(choice: AcpConfigChoice): string | null {
  const desc = choice.description?.trim();
  if (desc) return desc;
  const val = choice.value.trim();
  const name = choice.name.trim();
  if (val && val.toLowerCase() !== name.toLowerCase() && val.includes('/')) {
    return val;
  }
  return null;
}

function formatEffortShortLabel(choice: AcpConfigChoice | undefined, fallbackValue: string): string {
  const raw = (choice?.name || fallbackValue || '').trim();
  if (!raw) return '';
  const lower = raw.toLowerCase();
  if (lower === 'xhigh' || lower === 'extra high') return 'XHigh';
  if (lower === 'medium') return 'Med';
  return raw;
}

function formatEffortSegmentLabel(choice: AcpConfigChoice): string {
  const raw = (choice.name || choice.value).trim();
  const lower = raw.toLowerCase();
  if (lower === 'extra high') return 'XHigh';
  return raw;
}

const XHIGH_EFFORT_SPEED_HINT = '深度思考 · 耗时较长';

function isXHighEffortChoice(choice: AcpConfigChoice | undefined): boolean {
  if (!choice) return false;
  const val = choice.value.trim().toLowerCase();
  const name = choice.name.trim().toLowerCase();
  return (
    val === 'xhigh' ||
    val === 'extra' ||
    val === 'extra_high' ||
    val === 'extra-high' ||
    val === 'max' ||
    name === 'xhigh' ||
    name === 'extra' ||
    name === 'extra high' ||
    name === 'max'
  );
}

function formatEffortChoiceTooltip(choice: AcpConfigChoice): string {
  const base = (choice.description || choice.name || choice.value).trim();
  if (!isXHighEffortChoice(choice)) return base;
  return base ? `${base} · ${XHIGH_EFFORT_SPEED_HINT}` : XHIGH_EFFORT_SPEED_HINT;
}

/**
 * Unified Agent + Model + Effort picker (two-column master-detail popover):
 * - Composer bar renders ONE crisp pill showing active Agent + Model (+ active model's Effort if supported).
 * - Popover left column switches ACP Agent (keeping popover open to browse its models).
 * - Popover right column picks Model (with official @lobehub/icons-static-svg logos)
 *   and renders ONLY that model's real ACP-reported Effort / Thinking Level choices inline.
 */
export function ModelEffortPicker({
  open,
  onOpenChange,
  engine,
  engines,
  customAgents,
  activeCustomAgent,
  options,
  effortByModel,
  loading = false,
  busy = false,
  pendingForNextTurn = false,
  popoverAlign = 'end',
  initialSearchQuery = '',
  onInitialSearchConsumed,
  onSelectEngine,
  onSelectCustomAgent,
  onSelectConfig,
  onRefresh,
  onOpenSettings,
}: ModelEffortPickerProps) {
  const [searchQuery, setSearchQuery] = useState('');
  const [popoverLayout, setPopoverLayout] = useState<ModelPickerPopoverLayout | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const selectedAgentRowRef = useRef<HTMLButtonElement | null>(null);
  const selectedModelItemRef = useRef<HTMLDivElement | null>(null);
  const onOpenChangeRef = useRef(onOpenChange);
  onOpenChangeRef.current = onOpenChange;
  const searchIme = useImeGuard();

  const engineById = useMemo(() => {
    const map = new Map<EngineId, EngineInfo>();
    for (const info of engines) map.set(info.id, info);
    return map;
  }, [engines]);

  const activeEngineMeta = ENGINE_META[engine] ?? ENGINE_META.AGY;
  const activeEngineInfo = engineById.get(engine);
  const activeEngineEnabled = activeEngineInfo?.enabled ?? true;
  const activeEngineReady = Boolean(activeEngineEnabled && activeEngineInfo?.supportsAcp);
  const activeEngineNeedsAdapter = Boolean(activeEngineEnabled && activeEngineInfo?.adapterRequired);
  const enabledCustomAgents = useMemo(
    () => customAgents.filter((a) => a.enabled),
    [customAgents],
  );

  const modelOption = useMemo(
    () => (activeCustomAgent ? undefined : options.find((opt) => isModelOption(opt) && opt.options.length > 0)),
    [activeCustomAgent, options],
  );
  const effortOption = useMemo(
    () => (activeCustomAgent ? undefined : options.find((opt) => isEffortOption(opt) && opt.options.length > 0)),
    [activeCustomAgent, options],
  );

  useEffect(() => {
    setSearchQuery('');
  }, [engine, activeCustomAgent?.id]);

  useLayoutEffect(() => {
    if (!open) return undefined;

    const measure = (closeWhenAnchorHidden: boolean) => {
      const triggerEl = triggerRef.current;
      if (!triggerEl) return;
      const rect = triggerEl.getBoundingClientRect();
      const next = computeModelPickerPopoverLayout({
        anchorRect: {
          left: rect.left,
          right: rect.right,
          top: rect.top,
          bottom: rect.bottom,
          width: rect.width,
          height: rect.height,
        },
        viewport: {
          width: window.innerWidth,
          height: window.innerHeight,
        },
        preferAlign: popoverAlign,
        preferPlacement: 'top',
      });
      if (closeWhenAnchorHidden && next.anchorHidden) {
        onOpenChangeRef.current(false);
        return;
      }
      setPopoverLayout((prev) => (isSameModelPickerPopoverLayout(prev, next) ? prev : next));
    };

    measure(false);

    let rafId: number | null = null;
    const scheduleMeasure = () => {
      if (rafId !== null) return;
      rafId = requestAnimationFrame(() => {
        rafId = null;
        measure(true);
      });
    };

    const handleScroll = (e: Event) => {
      const target = e.target;
      if (popoverRef.current && target instanceof Node && popoverRef.current.contains(target)) {
        return;
      }
      const triggerEl = triggerRef.current;
      if (!triggerEl) return;
      const isRelevantScroll =
        target === document ||
        target === document.documentElement ||
        target === window ||
        (target instanceof Node && target.contains(triggerEl));
      if (!isRelevantScroll) return;
      scheduleMeasure();
    };

    window.addEventListener('resize', scheduleMeasure);
    window.addEventListener('scroll', handleScroll, true);

    let resizeObserver: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      resizeObserver = new ResizeObserver(scheduleMeasure);
      const observed = new Set<Element>();
      const observeIfPresent = (el: Element | null | undefined) => {
        if (el && !observed.has(el)) {
          observed.add(el);
          resizeObserver!.observe(el);
        }
      };
      observeIfPresent(triggerRef.current);
      observeIfPresent(rootRef.current?.closest('.orca-composer-right'));
      observeIfPresent(rootRef.current?.closest('.orca-composer-card'));
      observeIfPresent(rootRef.current?.closest('.main-panel'));
    }

    return () => {
      if (rafId !== null) cancelAnimationFrame(rafId);
      window.removeEventListener('resize', scheduleMeasure);
      window.removeEventListener('scroll', handleScroll, true);
      resizeObserver?.disconnect();
    };
  }, [open, popoverAlign]);

  useEffect(() => {
    if (open) return undefined;
    setPopoverLayout((prev) => (prev === null ? prev : null));
    return undefined;
  }, [open]);

  useEffect(() => {
    if (!open) return undefined;
    const handlePointerDown = (e: Event) => {
      const target = e.target;
      if (!(target instanceof Node)) return;
      if (rootRef.current?.contains(target) || popoverRef.current?.contains(target)) {
        return;
      }
      onOpenChangeRef.current(false);
    };
    const isImeEscapeEvent = (e: KeyboardEvent): boolean => {
      const inputEl = searchInputRef.current;
      const onSearchInput = Boolean(
        inputEl && (e.target === inputEl || document.activeElement === inputEl),
      );
      return e.isComposing || e.keyCode === 229 || (onSearchInput && searchIme.isImeEvent(e));
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      if (isImeEscapeEvent(e)) return;
      e.preventDefault();
      e.stopPropagation();
      const shouldRestoreFocus = Boolean(
        popoverRef.current && popoverRef.current.contains(document.activeElement),
      );
      onOpenChangeRef.current(false);
      if (shouldRestoreFocus) {
        triggerRef.current?.focus({ preventScroll: true });
      }
    };
    const handleBubbleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && isImeEscapeEvent(e)) {
        // Stop IME-cancel Escape from bubbling to App.tsx's global window Escape listener.
        e.stopPropagation();
      }
    };
    window.addEventListener('pointerdown', handlePointerDown, true);
    window.addEventListener('keydown', handleKeyDown, true);
    document.addEventListener('keydown', handleBubbleKeyDown);
    return () => {
      window.removeEventListener('pointerdown', handlePointerDown, true);
      window.removeEventListener('keydown', handleKeyDown, true);
      document.removeEventListener('keydown', handleBubbleKeyDown);
    };
  }, [open, searchIme]);

  const showModelSearch = Boolean(
    modelOption &&
      (modelOption.options.length > SEARCH_THRESHOLD ||
        searchQuery.trim().length > 0 ||
        initialSearchQuery.trim().length > 0),
  );
  const isPopoverReady = open && popoverLayout !== null;

  useEffect(() => {
    if (!open || !showModelSearch) {
      searchIme.reset();
    }
  }, [open, showModelSearch, searchIme]);

  useEffect(() => {
    if (!open) {
      setSearchQuery('');
      return undefined;
    }
    if (initialSearchQuery.trim().length > 0) {
      setSearchQuery(initialSearchQuery.trim());
      onInitialSearchConsumed?.();
    }
    if (!isPopoverReady) return undefined;
    const raf = requestAnimationFrame(() => {
      selectedAgentRowRef.current?.scrollIntoView({ block: 'nearest' });
      selectedModelItemRef.current?.scrollIntoView({ block: 'nearest' });
      if (showModelSearch) {
        searchInputRef.current?.focus({ preventScroll: true });
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [
    open,
    isPopoverReady,
    showModelSearch,
    engine,
    activeCustomAgent?.id,
    initialSearchQuery,
    onInitialSearchConsumed,
  ]);

  const filteredModels = useMemo(() => {
    if (!modelOption) return [];
    const needle = searchQuery.trim().toLowerCase();
    if (!needle) return modelOption.options;
    return modelOption.options.filter(
      (choice) =>
        choice.name.toLowerCase().includes(needle) ||
        choice.value.toLowerCase().includes(needle) ||
        (choice.description?.toLowerCase().includes(needle) ?? false),
    );
  }, [modelOption, searchQuery]);

  const activeModelChoice = modelOption?.options.find(
    (c) => c.value === modelOption.currentValue,
  );
  const activeModelLabel = modelOption
    ? formatModelTriggerLabel(activeModelChoice, modelOption.currentValue)
    : '';

  const activeEffortChoice = effortOption?.options.find(
    (c) => c.value === effortOption.currentValue,
  );
  const activeEffortTag = effortOption
    ? formatEffortShortLabel(activeEffortChoice, effortOption.currentValue)
    : '';

  const triggerTitle = activeCustomAgent
    ? [
        `智能体：${activeCustomAgent.name} (${activeCustomAgent.command})`,
        pendingForNextTurn ? '下轮生效' : null,
      ]
        .filter(Boolean)
        .join(' · ')
    : [
        `智能体：${activeEngineMeta.name}`,
        modelOption ? `模型：${activeModelChoice?.name || modelOption.currentValue}` : null,
        effortOption
          ? `思考强度：${activeEffortChoice?.name || effortOption.currentValue}${
              isXHighEffortChoice(activeEffortChoice) ? `（${XHIGH_EFFORT_SPEED_HINT}）` : ''
            }`
          : null,
        pendingForNextTurn ? '下轮生效' : null,
      ]
        .filter(Boolean)
        .join(' · ');

  const popoverStyle = useMemo<React.CSSProperties | undefined>(() => {
    if (!popoverLayout) return undefined;
    return {
      left: popoverLayout.left,
      top: popoverLayout.top,
      width: popoverLayout.width,
      height: popoverLayout.height,
      ['--mep-agent-col-w' as string]: `${popoverLayout.agentColWidth}px`,
      ['--mep-agent-col-max-h' as string]: `${popoverLayout.agentColMaxHeight}px`,
    };
  }, [popoverLayout]);

  const popoverNode = (
    <AnchoredPopover
      open={isPopoverReady}
      origin={popoverLayout?.origin ?? 'bottom right'}
      popoverRef={popoverRef}
      className={`mep-popover unified-popover mep-popover-portal ${
        popoverLayout?.layout === 'stacked' ? 'is-stacked' : 'is-two-col'
      }`}
      style={popoverStyle}
      role="dialog"
      ariaLabel="选择执行智能体、模型与思考强度"
      onClick={(e) => e.stopPropagation()}
    >
      {isPopoverReady ? (
        <div className="mep-unified-grid">
            {/* Left Column: ACP Execution Agents */}
            <div className="mep-agent-col">
              <div className="mep-head">
                <span className="mep-head-title">
                  <span>AI 供应商</span>
                </span>
              </div>

              <div className="mep-agent-list" role="listbox" aria-label="AI 供应商">
                {ENGINE_ORDER.map((k) => {
                  const meta = ENGINE_META[k];
                  const info = engineById.get(k);
                  const enabled = info?.enabled ?? true;
                  const acpReady = Boolean(enabled && info?.supportsAcp);
                  const adapterNeeded = Boolean(enabled && info?.adapterRequired);
                  const selected = !activeCustomAgent && engine === k;
                  return (
                    <button
                      key={k}
                      ref={selected ? selectedAgentRowRef : undefined}
                      type="button"
                      role="option"
                      aria-selected={selected}
                      className={`mep-agent-row ${selected ? 'selected' : ''} ${acpReady ? '' : 'muted'}`}
                      onClick={() => onSelectEngine(k)}
                    >
                      <span className={`mep-agent-logo ${acpReady ? '' : 'dim'}`}>
                        <EngineLogo engine={k} size={15} />
                      </span>
                      <span className="mep-agent-name">{meta.name}</span>
                      {selected ? (
                        <ChevronRight size={12} strokeWidth={1.8} className="mep-agent-arrow" />
                      ) : !enabled ? (
                        <span className="mep-agent-tag">已停用</span>
                      ) : adapterNeeded ? (
                        <span className="mep-agent-tag">待配置</span>
                      ) : !acpReady ? (
                        <span className="mep-agent-tag">未安装</span>
                      ) : null}
                    </button>
                  );
                })}

                {enabledCustomAgents.length > 0 && (
                  <>
                    <div className="mep-col-sep" />
                    {enabledCustomAgents.map((ca) => {
                      const selected = activeCustomAgent?.id === ca.id;
                      return (
                        <button
                          key={ca.id}
                          ref={selected ? selectedAgentRowRef : undefined}
                          type="button"
                          role="option"
                          aria-selected={selected}
                          className={`mep-agent-row ${selected ? 'selected' : ''}`}
                          onClick={() => onSelectCustomAgent(ca.id)}
                        >
                          <span className="mep-agent-logo">
                            <Terminal size={14} strokeWidth={1.6} color="var(--ink-secondary)" />
                          </span>
                          <span className="mep-agent-name">{ca.name}</span>
                          {selected && (
                            <ChevronRight size={12} strokeWidth={1.8} className="mep-agent-arrow" />
                          )}
                        </button>
                      );
                    })}
                  </>
                )}
              </div>

              <div className="mep-agent-foot">
                <button
                  type="button"
                  className="mep-manage-btn"
                  onClick={() => {
                    onOpenChange(false);
                    onOpenSettings();
                  }}
                >
                  <Sliders size={13} strokeWidth={1.6} />
                  <span>管理 AI 供应商…</span>
                </button>
              </div>
            </div>

            {/* Right Column: Models + Inline Effort for Active Agent */}
            <div className="mep-model-col">
              <div className="mep-head">
                <span className="mep-head-title">
                  <span>{activeCustomAgent ? activeCustomAgent.name : `${activeEngineMeta.name} 模型`}</span>
                  {modelOption && modelOption.options.length > 1 && (
                    <span className="mep-count">{modelOption.options.length}</span>
                  )}
                  {pendingForNextTurn && (
                    <span className="mep-pending-badge">下轮生效</span>
                  )}
                </span>
                {!activeCustomAgent && onRefresh && activeEngineReady && (
                  <button
                    type="button"
                    className="mep-refresh-btn"
                    title="刷新模型列表"
                    aria-label="刷新模型列表"
                    disabled={loading}
                    onClick={() => onRefresh()}
                  >
                    <RotateCw
                      size={12}
                      strokeWidth={1.6}
                      className={loading ? 'mep-spin' : undefined}
                    />
                  </button>
                )}
              </div>

              {activeCustomAgent ? (
                <div className="mep-col-empty">
                  <div className="mep-col-empty-title">自定义供应商</div>
                  <div className="mep-col-empty-sub mono">{activeCustomAgent.command}</div>
                  <div className="mep-col-empty-sub">使用该命令默认的模型与参数配置。</div>
                </div>
              ) : !activeEngineReady && !modelOption ? (
                <div className="mep-col-empty">
                  <div className="mep-col-empty-title">
                    {!activeEngineEnabled
                      ? `${activeEngineMeta.name} 已停用`
                      : activeEngineNeedsAdapter
                      ? `${activeEngineMeta.name} 尚未完成连接配置`
                      : `${activeEngineMeta.name} 尚未安装`}
                  </div>
                  <div className="mep-col-empty-sub">
                    前往设置完成安装或登录后，即可自动读取可用模型。
                  </div>
                  <button
                    type="button"
                    className="btn secondary sm"
                    onClick={() => {
                      onOpenChange(false);
                      onOpenSettings(engine);
                    }}
                  >
                    前往设置
                  </button>
                </div>
              ) : loading && !modelOption ? (
                <div className="mep-col-empty">
                  <span className="mep-spin" aria-hidden="true">
                    <LoaderCircle size={15} strokeWidth={1.7} />
                  </span>
                  <div className="mep-col-empty-sub">正在获取可用模型…</div>
                </div>
              ) : !modelOption && !effortOption ? (
                <div className="mep-col-empty">
                  <div className="mep-col-empty-title">暂未获取到模型列表</div>
                  <div className="mep-col-empty-sub">
                    请确认 {activeEngineMeta.name} 已登录且网络代理畅通，然后点击重试。
                  </div>
                  {onRefresh && (
                    <button type="button" className="btn secondary sm" onClick={() => onRefresh()}>
                      重新获取
                    </button>
                  )}
                </div>
              ) : (
                <>
                  {showModelSearch && (
                    <div className="mep-search">
                      <Search size={12} strokeWidth={1.6} />
                      <input
                        ref={searchInputRef}
                        type="text"
                        className="mep-search-input"
                        value={searchQuery}
                        onChange={(e) => setSearchQuery(e.target.value)}
                        onBlur={() => searchIme.reset()}
                        {...searchIme.compositionProps}
                        placeholder={`搜索 ${modelOption!.options.length} 个模型…`}
                        aria-label="搜索模型"
                      />
                      {searchQuery && (
                        <button
                          type="button"
                          className="mep-search-clear"
                          aria-label="清空搜索"
                          onClick={() => setSearchQuery('')}
                        >
                          <X size={11} strokeWidth={1.7} />
                        </button>
                      )}
                    </div>
                  )}

                  {modelOption && (
                    <div className="mep-list" role="listbox" aria-label="可用模型">
                      {filteredModels.length === 0 ? (
                        <div className="mep-empty">未找到匹配「{searchQuery}」的模型</div>
                      ) : (
                        filteredModels.map((choice) => {
                          const selected = choice.value === modelOption.currentValue;
                          const subtitle = formatModelSubtitle(choice);
                          const rowEffort = selected
                            ? effortOption
                            : effortByModel?.[choice.value] ?? undefined;
                          const showInlineEffort = Boolean(
                            selected && rowEffort && rowEffort.options.length > 0,
                          );
                          const wrapSegments = Boolean(
                            rowEffort && rowEffort.options.length >= 5,
                          );
                          return (
                            <div
                              key={choice.value}
                              ref={selected ? selectedModelItemRef : undefined}
                              className={`mep-model-item ${selected ? 'selected' : ''} ${showInlineEffort ? 'has-effort' : ''}`}
                            >
                              <button
                                type="button"
                                role="option"
                                aria-selected={selected}
                                className={`mep-row ${selected ? 'selected' : ''}`}
                                onClick={() => {
                                  if (!selected) {
                                    onSelectConfig(modelOption.id, choice.value);
                                  }
                                }}
                              >
                                <span className="mep-row-logo">
                                  <ModelLogo
                                    modelId={choice.value}
                                    modelName={choice.name}
                                    engine={engine}
                                    size={15}
                                  />
                                </span>
                                <span className="mep-row-copy">
                                  <span className="mep-row-name">{choice.name}</span>
                                  {subtitle && <span className="mep-row-sub">{subtitle}</span>}
                                </span>
                                {selected && (
                                  <span className="mep-row-check" aria-hidden="true">
                                    <Check size={13} strokeWidth={1.8} />
                                  </span>
                                )}
                              </button>

                              {showInlineEffort && rowEffort && (
                                <div className="mep-inline-effort">
                                  <div
                                    className={`mep-effort-segments ${wrapSegments ? 'wrapped' : ''}`}
                                    role="radiogroup"
                                    aria-label={`${choice.name} ${rowEffort.name || '思考强度'}`}
                                  >
                                    {rowEffort.options.map((effChoice) => {
                                      const effSelected =
                                        effChoice.value === rowEffort.currentValue;
                                      return (
                                        <button
                                          key={effChoice.value}
                                          type="button"
                                          role="radio"
                                          aria-checked={effSelected}
                                          className={`mep-effort-seg ${effSelected ? 'selected' : ''}`}
                                          title={formatEffortChoiceTooltip(effChoice)}
                                          onClick={() => {
                                            if (!effSelected) {
                                              onSelectConfig(rowEffort.id, effChoice.value);
                                            }
                                          }}
                                        >
                                          {formatEffortSegmentLabel(effChoice)}
                                        </button>
                                      );
                                    })}
                                  </div>
                                  {isXHighEffortChoice(
                                    rowEffort.options.find(
                                      (c) => c.value === rowEffort.currentValue,
                                    ),
                                  ) && (
                                    <div className="mep-effort-hint">
                                      <span className="mep-effort-hint-dot" aria-hidden="true" />
                                      <span>{XHIGH_EFFORT_SPEED_HINT}</span>
                                    </div>
                                  )}
                                </div>
                              )}
                            </div>
                          );
                        })
                      )}
                    </div>
                  )}

                  {!modelOption && effortOption && (
                    <div className="mep-effort-section">
                      <div className="mep-effort-head">
                        <span className="mep-effort-title">{effortOption.name || '思考强度'}</span>
                        {activeEffortTag && (
                          <span className="mep-effort-current">{activeEffortTag}</span>
                        )}
                      </div>
                      <div
                        className={`mep-effort-segments ${effortOption.options.length >= 5 ? 'wrapped' : ''}`}
                        role="radiogroup"
                        aria-label={effortOption.name || '思考强度'}
                      >
                        {effortOption.options.map((choice) => {
                          const selected = choice.value === effortOption.currentValue;
                          return (
                            <button
                              key={choice.value}
                              type="button"
                              role="radio"
                              aria-checked={selected}
                              className={`mep-effort-seg ${selected ? 'selected' : ''}`}
                              title={formatEffortChoiceTooltip(choice)}
                              onClick={() => {
                                if (!selected) {
                                  onSelectConfig(effortOption.id, choice.value);
                                }
                              }}
                            >
                              {formatEffortSegmentLabel(choice)}
                            </button>
                          );
                        })}
                      </div>
                      {isXHighEffortChoice(activeEffortChoice) && (
                        <div className="mep-effort-hint">
                          <span className="mep-effort-hint-dot" aria-hidden="true" />
                          <span>{XHIGH_EFFORT_SPEED_HINT}</span>
                        </div>
                      )}
                    </div>
                  )}

                  {pendingForNextTurn ? (
                    <div className="mep-busy-note pending">
                      {busy
                        ? '已切换 · 当前回复完成后将在下一轮生效'
                        : '配置已更新 · 将在下一轮对话生效'}
                    </div>
                  ) : busy ? (
                    <div className="mep-busy-note">回复进行中 · 修改将在下一轮生效</div>
                  ) : null}
                </>
              )}
            </div>
          </div>
      ) : null}
    </AnchoredPopover>
  );

  return (
    <div className="mep-group" ref={rootRef} onClick={(e) => e.stopPropagation()}>
      <div className="mep-anchor">
        <button
          ref={triggerRef}
          type="button"
          className={`mep-pill unified ${open ? 'open' : ''}`}
          aria-haspopup="dialog"
          aria-expanded={open}
          title={triggerTitle}
          onClick={() => onOpenChange(!open)}
        >
          {activeCustomAgent ? (
            <>
              <span className="mep-pill-logo">
                <Terminal size={14} strokeWidth={1.6} color="var(--ink-primary)" />
              </span>
              <span className="mep-pill-name">{activeCustomAgent.name}</span>
            </>
          ) : (
            <>
              <span className="mep-pill-logo">
                <EngineLogo engine={engine} size={15} />
              </span>
              <span className={`mep-pill-agent-name ${modelOption ? 'has-model' : ''}`}>
                {activeEngineMeta.name}
              </span>
              {modelOption ? (
                <>
                  <span className="mep-pill-sep" aria-hidden="true">/</span>
                  <span className="mep-pill-logo">
                    <ModelLogo
                      modelId={modelOption.currentValue}
                      modelName={activeModelChoice?.name}
                      engine={engine}
                      size={13}
                    />
                  </span>
                  <span className="mep-pill-text">
                    <span className="mep-pill-name">{activeModelLabel}</span>
                    {activeEffortTag && <span className="mep-pill-effort">· {activeEffortTag}</span>}
                  </span>
                </>
              ) : loading && activeEngineReady ? (
                <span className="mep-spin mep-pill-loading-icon" aria-hidden="true">
                  <LoaderCircle size={12} strokeWidth={1.7} />
                </span>
              ) : null}
            </>
          )}
          {pendingForNextTurn && (
            <span className="mep-pill-pending" title="已修改配置，当前回复完成后将在下一轮生效">
              下轮生效
            </span>
          )}
          <span className="mep-pill-caret" aria-hidden="true">
            <ChevronDown size={12} strokeWidth={1.6} />
          </span>
        </button>
      </div>
      {typeof document !== 'undefined' ? createPortal(popoverNode, document.body) : popoverNode}
    </div>
  );
}

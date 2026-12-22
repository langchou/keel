import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Bot,
  Check,
  CircleAlert,
  Command,
  Cpu,
  Download,
  FolderOpen,
  FolderPlus,
  Forward,
  GitBranch,
  GitFork,
  Keyboard,
  MessageSquare,
  Palette,
  Plus,
  Search,
  Shield,
  X,
} from 'kubai-icons-react/line';
import { AnimatePresence, m } from 'motion/react';
import { extractBotPurpose } from '../data/botTemplates';
import { THEMES } from '../data/seed';
import { useImeGuard } from '../lib/ime';
import { isTauriRuntime } from '../lib/ipc';
import { FAST_EXIT, SPRING_POPOVER } from '../lib/motion';
import { detectModKey } from '../lib/window';
import type {
  CreateGlobalAgentRequest,
  DelegateTaskRequest,
  EngineId,
  EngineInfo,
  HandoffThreadRequest,
  KeelExtension,
  MemoryScope,
  SharedBotRecord,
  ThemeId,
} from '../types/ipc';
import { AnchoredPopover, DialogShell } from './motion/Overlays';
import { SlidingIndicator } from './motion/SlidingIndicator';
import { ENGINE_META, ENGINE_ORDER, EngineLogo } from './VendorLogo';

const MEM_SCOPE_LABEL: Record<MemoryScope, string> = {
  off: '关闭',
  project: '项目内',
  global: '跨项目',
};

/* ── Create Global Specialist Agent Modal ── */
export function CreateAgentModal({
  open,
  extensions,
  onClose,
  onCreate,
}: {
  open: boolean;
  extensions: KeelExtension[];
  onClose: () => void;
  onCreate: (req: CreateGlobalAgentRequest) => Promise<void>;
}) {
  const [handle, setHandle] = useState('');
  const [name, setName] = useState('');
  const [engine, setEngine] = useState<EngineId>('AGY');
  const [rules, setRules] = useState('');
  const [memoryScope, setMemoryScope] = useState<MemoryScope>('project');
  const [skills, setSkills] = useState<string[]>([]);
  const agentIme = useImeGuard();

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (agentIme.isComposingOrRecent()) return;
    const raw = handle.trim().replace(/^@+/, '').toLowerCase().replace(/\s+/g, '-') || 'custom-agent';
    const finalHandle = `@${raw}`;
    const finalName = name.trim() || `${raw} 专家`;
    const instructions = rules.trim() || '遵循当前项目约定与最小改动原则，输出清晰简洁的结论。';
    await onCreate({
      handle: finalHandle,
      name: finalName,
      engine,
      role: instructions.length > 36 ? `${instructions.slice(0, 36)}…` : instructions,
      instructions,
      autoTrigger: null,
      skills,
      globalMemoryEnabled: memoryScope === 'global',
      memoryScope,
      memoryProjects: 'all',
    });
    setHandle('');
    setName('');
    setEngine('AGY');
    setRules('');
    setMemoryScope('project');
    setSkills([]);
    onClose();
  };

  return (
    <DialogShell open={open} onClose={onClose} width={520} ariaLabel="新建智能体">
      <div className="modal-head">
        <span className="modal-head-title">
          <Bot size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
          <span>新建智能体</span>
        </span>
        <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>

      <form className="modal-form" onSubmit={(e) => void submit(e)}>
        <div className="modal-row-2">
          <input
            autoFocus
            required
            className="field-input mono"
            value={handle}
            {...agentIme.compositionProps}
            onKeyDown={(e) => {
              agentIme.handleImeKeyDown(e);
            }}
            onChange={(e) => setHandle(e.target.value)}
            placeholder="代号（如 @ios-debug）"
          />
          <input
            required
            className="field-input"
            value={name}
            {...agentIme.compositionProps}
            onKeyDown={(e) => {
              agentIme.handleImeKeyDown(e);
            }}
            onChange={(e) => setName(e.target.value)}
            placeholder="名称（如 iOS 性能专家）"
          />
        </div>

        <div className="modal-field">
          <span className="modal-label">驱动</span>
          <div className="engine-pick-grid">
            {ENGINE_ORDER.map((eid) => {
              const meta = ENGINE_META[eid];
              const active = engine === eid;
              return (
                <button
                  key={eid}
                  type="button"
                  className={`engine-pick-btn ${active ? 'active' : ''}`}
                  aria-pressed={active}
                  onClick={() => setEngine(eid)}
                >
                  <EngineLogo engine={eid} size={14} />
                  <span>{meta.name}</span>
                </button>
              );
            })}
          </div>
        </div>

        <textarea
          rows={3}
          className="field-textarea"
          value={rules}
          {...agentIme.compositionProps}
          onKeyDown={(e) => {
            agentIme.handleImeKeyDown(e);
          }}
          onChange={(e) => setRules(e.target.value)}
          placeholder="它该怎么做事"
        />

        <div className="modal-field">
          <span className="modal-label">能力</span>
          <div className="agent-skill-pills">
            {extensions
              .filter((p) => p.installed && p.category !== 'ADE 扩展')
              .map((p) => {
                const on = skills.includes(p.name);
                return (
                  <button
                    type="button"
                    key={p.id}
                    className={`chip ${on ? 'on' : ''}`}
                    aria-pressed={on}
                    onClick={() => setSkills((prev) => (on ? prev.filter((x) => x !== p.name) : [...prev, p.name]))}
                  >
                    {on && <Check size={12} strokeWidth={1.6} trigger="none" />}
                    <span>{p.name}</span>
                  </button>
                );
              })}
          </div>
        </div>

        <div className="modal-field-inline">
          <span
            className="modal-label"
            title="关闭：无长期记忆；项目内：只记住当前项目；跨项目：在选定项目间共享记忆"
          >
            记忆范围
          </span>
          <div className="seg" role="radiogroup" aria-label="记忆范围">
            {(['off', 'project', 'global'] as const).map((v) => {
              const active = memoryScope === v;
              return (
                <button
                  key={v}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  className={`seg-btn ${active ? 'on' : ''}`}
                  onClick={() => setMemoryScope(v)}
                >
                  {active && <SlidingIndicator layoutId="modal-create-mem-scope" />}
                  <span>{MEM_SCOPE_LABEL[v]}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div className="modal-foot">
          <button type="button" className="btn secondary" onClick={onClose}>
            取消
          </button>
          <button type="submit" className="btn primary">
            <Plus size={14} strokeWidth={1.6} />
            <span>创建</span>
          </button>
        </div>
      </form>
    </DialogShell>
  );
}

/* ── Command Palette (⌘K) — Fuzzy Scoring & Grouped Categories ── */
export type CommandCategoryId = 'commands' | 'threads' | 'bots' | 'themes' | 'engines';

export interface CommandThemeOption {
  id: ThemeId;
  name: string;
  sub?: string;
  canvasBg?: string;
  panelBg?: string;
  accentColor?: string;
  accent?: string;
}

export interface CommandItem {
  id?: string;
  label: string;
  hint: string;
  run: () => void;
  category?: CommandCategoryId;
  sublabel?: string;
  keywords?: string;
  engine?: EngineId;
  active?: boolean;
}

export interface CommandPaletteModalProps {
  open: boolean;
  query: string;
  idx: number;
  commands: CommandItem[];
  onQueryChange: (q: string) => void;
  onIdxChange: (i: number) => void;
  onClose: () => void;
  engines?: EngineInfo[];
  bots?: SharedBotRecord[];
  themes?: ReadonlyArray<CommandThemeOption>;
  activeThemeId?: ThemeId;
  activeEngineId?: EngineId;
  modKey?: '⌘' | 'Ctrl';
  onSelectTheme?: (themeId: ThemeId) => void;
  onSelectEngine?: (engineId: EngineId) => void;
  onSelectBot?: (bot: SharedBotRecord) => void;
  onOpenGlobalSearch?: () => void;
  onOpenShortcuts?: () => void;
  onExportActiveThread?: () => void;
  onOpenFiles?: () => void;
}

export interface FuzzyMatchResult {
  score: number;
  matchedIndices: number[];
}

interface PaletteEntry extends CommandItem {
  _key: string;
  _category: CommandCategoryId;
  _swatch?: string;
  _iconKind?: 'command' | 'thread' | 'bot' | 'theme' | 'engine' | 'search' | 'shortcuts' | 'export' | 'files';
  _score: number;
  _matchedIndices: number[];
}

const COMMAND_CATEGORY_ORDER: ReadonlyArray<CommandCategoryId> = [
  'commands',
  'threads',
  'bots',
  'themes',
  'engines',
];

const COMMAND_CATEGORY_LABEL: Record<CommandCategoryId, string> = {
  commands: '快捷命令',
  threads: '对话线程',
  bots: '共享 Bots',
  themes: '切换主题',
  engines: 'AI 引擎',
};

const KNOWN_COMMAND_HINTS = new Set([
  'Mesh',
  '外观',
  'ACP',
  'MCP',
  'P2P',
  '更新',
  '诊断',
  'Export',
  'Files',
]);

function inferCommandCategory(item: CommandItem): CommandCategoryId {
  if (item.category) return item.category;
  const h = item.hint.trim();
  if (!h) return 'commands';
  if (h === '自由空间') return 'threads';
  if (
    KNOWN_COMMAND_HINTS.has(h) ||
    h.startsWith('/') ||
    h.startsWith('⌘') ||
    h.startsWith('Ctrl')
  ) {
    return 'commands';
  }
  return 'threads';
}

function scoreSingleFuzzyToken(target: string, token: string): FuzzyMatchResult | null {
  const tLower = target.toLowerCase();
  const qLower = token.toLowerCase();
  if (!qLower) return { score: 0, matchedIndices: [] };
  if (qLower.length > tLower.length) return null;

  if (tLower === qLower) {
    return {
      score: 220,
      matchedIndices: Array.from({ length: qLower.length }, (_, i) => i),
    };
  }

  const subIdx = tLower.indexOf(qLower);
  if (subIdx !== -1) {
    const atStart = subIdx === 0;
    const atBoundary = atStart || /[\s\-_/.·:()[\]@+]/.test(target[subIdx - 1] ?? '');
    const base = atStart ? 175 : atBoundary ? 145 : 112;
    const posPenalty = Math.min(28, subIdx);
    return {
      score: base - posPenalty + Math.min(24, qLower.length * 3),
      matchedIndices: Array.from({ length: qLower.length }, (_, i) => subIdx + i),
    };
  }

  const matchedIndices: number[] = [];
  let qi = 0;
  let score = 0;
  let consecutive = 0;
  let prevMatch = -1;

  for (let ti = 0; ti < tLower.length && qi < qLower.length; ti += 1) {
    if (tLower[ti] === qLower[qi]) {
      matchedIndices.push(ti);
      if (prevMatch === ti - 1) {
        consecutive += 1;
        score += 18 + Math.min(12, consecutive * 3);
      } else {
        consecutive = 0;
        const gap = prevMatch === -1 ? ti : ti - prevMatch - 1;
        score -= Math.min(16, gap * 1.5);
      }

      if (ti === 0) {
        score += 24;
      } else {
        const prevChar = target[ti - 1] ?? '';
        const currChar = target[ti] ?? '';
        if (/[\s\-_/.·:()[\]@+]/.test(prevChar)) {
          score += 22;
        } else if (currChar >= 'A' && currChar <= 'Z' && prevChar >= 'a' && prevChar <= 'z') {
          score += 18;
        } else {
          score += 8;
        }
      }

      prevMatch = ti;
      qi += 1;
    }
  }

  if (qi !== qLower.length) return null;
  const compactness = Math.max(0, 14 - Math.floor((target.length - qLower.length) / 4));
  return {
    score: Math.max(1, Math.round(score + compactness)),
    matchedIndices,
  };
}

export function scoreFuzzyMatch(
  query: string,
  fields: {
    label: string;
    sublabel?: string;
    hint?: string;
    keywords?: string;
    categoryTitle?: string;
  },
): FuzzyMatchResult | null {
  const trimmed = query.trim();
  if (!trimmed) return { score: 0, matchedIndices: [] };

  const tokens = trimmed.split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return { score: 0, matchedIndices: [] };

  let totalScore = 0;
  const labelIndices = new Set<number>();

  // Whole-query bonus on primary label
  const fullLabelHit = scoreSingleFuzzyToken(fields.label, trimmed);
  if (fullLabelHit) {
    totalScore += Math.round(fullLabelHit.score * 0.45);
    for (const i of fullLabelHit.matchedIndices) labelIndices.add(i);
  }

  for (const token of tokens) {
    let bestScore = -1;
    const labelHit = scoreSingleFuzzyToken(fields.label, token);
    if (labelHit) {
      bestScore = Math.max(bestScore, labelHit.score);
      for (const i of labelHit.matchedIndices) labelIndices.add(i);
    }
    if (fields.sublabel) {
      const subHit = scoreSingleFuzzyToken(fields.sublabel, token);
      if (subHit) bestScore = Math.max(bestScore, Math.round(subHit.score * 0.72));
    }
    if (fields.hint) {
      const hintHit = scoreSingleFuzzyToken(fields.hint, token);
      if (hintHit) bestScore = Math.max(bestScore, Math.round(hintHit.score * 0.65));
    }
    if (fields.keywords) {
      const kwHit = scoreSingleFuzzyToken(fields.keywords, token);
      if (kwHit) bestScore = Math.max(bestScore, Math.round(kwHit.score * 0.58));
    }
    if (fields.categoryTitle) {
      const catHit = scoreSingleFuzzyToken(fields.categoryTitle, token);
      if (catHit) bestScore = Math.max(bestScore, Math.round(catHit.score * 0.45));
    }
    if (bestScore < 0) return null;
    totalScore += bestScore;
  }

  return {
    score: totalScore,
    matchedIndices: Array.from(labelIndices).sort((a, b) => a - b),
  };
}

function renderFuzzyLabel(label: string, matchedIndices: number[]): React.ReactNode {
  if (matchedIndices.length === 0) return label;
  const set = new Set(matchedIndices);
  const nodes: React.ReactNode[] = [];
  let buffer = '';
  let inMark = false;
  let keyIdx = 0;

  for (let i = 0; i < label.length; i += 1) {
    const marked = set.has(i);
    if (marked !== inMark) {
      if (buffer) {
        nodes.push(
          inMark ? (
            <mark key={`hl-${keyIdx++}`} className="cmd-hl">
              {buffer}
            </mark>
          ) : (
            <React.Fragment key={`tx-${keyIdx++}`}>{buffer}</React.Fragment>
          ),
        );
        buffer = '';
      }
      inMark = marked;
    }
    buffer += label[i];
  }
  if (buffer) {
    nodes.push(
      inMark ? (
        <mark key={`hl-${keyIdx++}`} className="cmd-hl">
          {buffer}
        </mark>
      ) : (
        <React.Fragment key={`tx-${keyIdx++}`}>{buffer}</React.Fragment>
      ),
    );
  }
  return nodes;
}

function CategoryBadgeIcon({ category }: { category: CommandCategoryId }) {
  switch (category) {
    case 'commands':
      return <Command size={11} strokeWidth={1.7} trigger="none" />;
    case 'threads':
      return <MessageSquare size={11} strokeWidth={1.7} trigger="none" />;
    case 'bots':
      return <Bot size={11} strokeWidth={1.7} trigger="none" />;
    case 'themes':
      return <Palette size={11} strokeWidth={1.7} trigger="none" />;
    case 'engines':
      return <Cpu size={11} strokeWidth={1.7} trigger="none" />;
  }
}

function EntryLeadingIcon({ entry }: { entry: PaletteEntry }) {
  if (entry.engine) {
    return <EngineLogo engine={entry.engine} size={14} />;
  }
  if (entry._swatch) {
    return (
      <span
        className="cmd-theme-swatch"
        style={{ background: entry._swatch }}
        aria-hidden="true"
      />
    );
  }
  switch (entry._iconKind) {
    case 'search':
      return <Search size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />;
    case 'shortcuts':
      return <Keyboard size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />;
    case 'export':
      return <Download size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />;
    case 'files':
      return <FolderOpen size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />;
    case 'thread':
      return <MessageSquare size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />;
    case 'bot':
      return <Bot size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />;
    case 'theme':
      return <Palette size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />;
    case 'engine':
      return <Cpu size={13} strokeWidth={1.65} color="var(--ink-muted)" trigger="none" />;
    default:
      return <Command size={13} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
  }
}

const CMD_PALETTE_UPGRADE_CSS = `
@layer components {
  .cmd-palette-card {
    display: flex;
    flex-direction: column;
  }

  .cmd-palette-card .cmd-list {
    max-height: min(56vh, 400px);
    padding: 6px 8px 8px;
    gap: 2px;
  }

  .cmd-group-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 7px 8px 4px;
    font-size: 11px;
    font-weight: 600;
    color: var(--ink-muted);
    letter-spacing: 0.01em;
    user-select: none;
  }

  .cmd-group-head:first-child {
    padding-top: 3px;
  }

  .cmd-group-head-left {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .cmd-group-count {
    font-family: var(--font-mono);
    font-size: 10.5px;
    font-weight: 500;
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }

  .cmd-palette-card .cmd-row {
    height: auto;
    min-height: 36px;
    padding: 6px 10px;
  }

  .cmd-row-main {
    display: flex;
    align-items: center;
    gap: 9px;
    min-width: 0;
    flex: 1;
  }

  .cmd-row-icon {
    width: 18px;
    height: 18px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .cmd-row-text {
    display: flex;
    align-items: baseline;
    gap: 8px;
    min-width: 0;
    flex: 1;
  }

  .cmd-row-label {
    font-size: var(--t-ui);
    color: inherit;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .cmd-row-sub {
    font-size: var(--t-meta);
    color: var(--ink-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex-shrink: 1;
  }

  .cmd-row-right {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .cmd-active-pill {
    height: 18px;
    padding: 0 6px;
    border-radius: var(--r-pill);
    background: var(--ok-bg);
    color: var(--ok-ink);
    font-size: 10.5px;
    font-weight: 500;
    display: inline-flex;
    align-items: center;
    gap: 3px;
  }

  .cmd-hint-cap {
    min-height: 20px;
    padding: 0 6px;
    border-radius: 5px;
    background: var(--surface-recessed);
    box-shadow: inset 0 0 0 1px var(--line-soft);
    font-family: var(--font-mono);
    font-size: 10.5px;
    color: var(--ink-muted);
    display: inline-flex;
    align-items: center;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }

  .cmd-row.selected .cmd-hint-cap {
    background: var(--surface-elevated);
    box-shadow: inset 0 0 0 1px var(--line-mid);
    color: var(--ink-secondary);
  }

  .cmd-theme-swatch {
    width: 12px;
    height: 12px;
    border-radius: var(--r-pill);
    box-shadow: inset 0 0 0 1px var(--line-mid);
    flex-shrink: 0;
  }

  .cmd-hl {
    background: var(--accent-bg);
    color: var(--accent-ink);
    font-weight: 600;
    border-radius: 2px;
    padding: 0 1px;
  }

  .cmd-empty {
    padding: 28px 16px;
    text-align: center;
    font-size: var(--t-small);
    color: var(--ink-muted);
  }

  .cmd-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 7px 12px;
    border-top: 1px solid var(--line-soft);
    background: var(--surface-panel);
    font-size: var(--t-meta);
    color: var(--ink-muted);
  }

  .cmd-foot-hints {
    display: inline-flex;
    align-items: center;
    gap: 10px;
    font-variant-numeric: tabular-nums;
  }

  .cmd-foot-links {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .cmd-foot-btn {
    height: 20px;
    padding: 0 7px;
    border-radius: 4px;
    background: var(--surface-recessed);
    box-shadow: inset 0 0 0 1px var(--line-soft);
    font-size: 10.5px;
    color: var(--ink-secondary);
    display: inline-flex;
    align-items: center;
    gap: 4px;
    transition: background var(--dur-fast) var(--ease-fast), color var(--dur-fast) var(--ease-fast);
  }

  .cmd-foot-btn:hover {
    background: var(--hover);
    color: var(--ink-primary);
  }
}
`;

export function CommandPaletteModal({
  open,
  query,
  idx,
  commands,
  onQueryChange,
  onIdxChange,
  onClose,
  engines,
  bots,
  themes,
  activeThemeId,
  activeEngineId,
  modKey,
  onSelectTheme,
  onSelectEngine,
  onSelectBot,
  onOpenGlobalSearch,
  onOpenShortcuts,
  onExportActiveThread,
  onOpenFiles,
}: CommandPaletteModalProps) {
  const resolvedModKey = modKey ?? detectModKey();
  const isMac = resolvedModKey === '⌘';
  const cmdIme = useImeGuard();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const rowRefs = useRef<Array<HTMLButtonElement | null>>([]);

  useEffect(() => {
    if (!open) return;
    const raf = requestAnimationFrame(() => {
      inputRef.current?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(raf);
  }, [open]);

  const callbacksRef = useRef({
    onClose,
    onSelectTheme,
    onSelectEngine,
    onSelectBot,
    onOpenGlobalSearch,
    onOpenShortcuts,
    onExportActiveThread,
    onOpenFiles,
  });
  callbacksRef.current = {
    onClose,
    onSelectTheme,
    onSelectEngine,
    onSelectBot,
    onOpenGlobalSearch,
    onOpenShortcuts,
    onExportActiveThread,
    onOpenFiles,
  };

  const hasSelectTheme = Boolean(onSelectTheme);
  const hasSelectEngine = Boolean(onSelectEngine);
  const hasOpenGlobalSearch = Boolean(onOpenGlobalSearch);
  const hasOpenShortcuts = Boolean(onOpenShortcuts);
  const hasExportActiveThread = Boolean(onExportActiveThread);
  const hasOpenFiles = Boolean(onOpenFiles);

  const allEntries = useMemo(() => {
    if (!open) return [];
    const rawEntries: Array<Omit<PaletteEntry, '_score' | '_matchedIndices'>> = [];
    const existingLabels = new Set<string>();

    // 1. Optional high-signal quick commands injected from props (deduplicated against commands[])
    commands.forEach((c) => {
      existingLabels.add(c.label.trim().toLowerCase());
    });

    if (hasOpenGlobalSearch && !existingLabels.has('全局消息检索')) {
      rawEntries.push({
        _key: 'builtin-global-search',
        _category: 'commands',
        _iconKind: 'search',
        label: '全局消息检索',
        sublabel: '跨线程 FTS5 全文查找',
        hint: isMac ? '⌘⇧F' : 'Ctrl+Shift+F',
        keywords: 'search find fts5 messages 全局 消息 搜索 检索',
        run: () => {
          callbacksRef.current.onClose();
          callbacksRef.current.onOpenGlobalSearch?.();
        },
      });
    }

    if (hasOpenShortcuts && !existingLabels.has('快捷键速查表')) {
      rawEntries.push({
        _key: 'builtin-shortcuts',
        _category: 'commands',
        _iconKind: 'shortcuts',
        label: '快捷键速查表',
        sublabel: '查看全部键盘快捷键',
        hint: isMac ? '⌘/' : 'Ctrl+/',
        keywords: 'shortcuts hotkeys keys help 键盘 快捷键 速查 帮助',
        run: () => {
          callbacksRef.current.onClose();
          callbacksRef.current.onOpenShortcuts?.();
        },
      });
    }

    if (hasExportActiveThread && !existingLabels.has('导出当前对话 (markdown)')) {
      rawEntries.push({
        _key: 'builtin-export-thread',
        _category: 'commands',
        _iconKind: 'export',
        label: '导出当前对话 (Markdown)',
        sublabel: '保存当前线程记录为 Markdown',
        hint: 'Export',
        keywords: 'export markdown json save 导出 对话 线程 备份',
        run: () => {
          callbacksRef.current.onClose();
          callbacksRef.current.onExportActiveThread?.();
        },
      });
    }

    if (hasOpenFiles && !existingLabels.has('打开工作区文件浏览器')) {
      rawEntries.push({
        _key: 'builtin-open-files',
        _category: 'commands',
        _iconKind: 'files',
        label: '打开工作区文件浏览器',
        sublabel: '浏览、检索与编辑项目文件',
        hint: isMac ? '⌘⇧E' : 'Ctrl+Shift+E',
        keywords: 'files explorer tree workspace 文件 浏览器 目录',
        run: () => {
          callbacksRef.current.onClose();
          callbacksRef.current.onOpenFiles?.();
        },
      });
    }

    // 2. Passed commands (backwards-compatible with App.tsx commands[] array)
    commands.forEach((c, i) => {
      const cat = inferCommandCategory(c);
      rawEntries.push({
        ...c,
        _key: c.id || `cmd-${cat}-${c.label}-${c.hint}-${i}`,
        _category: cat,
        _iconKind: cat === 'threads' ? 'thread' : 'command',
      });
    });

    // 3. Shared Bots category
    if (bots && bots.length > 0) {
      const fallbackBotsCmd = commands.find((c) => c.label.includes('共享 BOT'));
      bots.forEach((bot) => {
        const statusLabel =
          bot.status === 'running'
            ? '运行中'
            : bot.status === 'online'
              ? '在线'
              : bot.status === 'paused'
                ? '已暂停'
                : bot.handle;
        rawEntries.push({
          _key: `bot-${bot.id}`,
          _category: 'bots',
          _iconKind: 'bot',
          label: bot.name,
          sublabel: [bot.handle, bot.hostNodeName || bot.scopeSummary].filter(Boolean).join(' · '),
          hint: statusLabel,
          engine: bot.engine,
          keywords: `bot shared 共享 ${bot.handle} ${extractBotPurpose(bot.description)} ${bot.hostNodeName} ${bot.scopeSummary}`,
          run: () => {
            callbacksRef.current.onClose();
            if (callbacksRef.current.onSelectBot) {
              callbacksRef.current.onSelectBot(bot);
            } else if (fallbackBotsCmd) {
              fallbackBotsCmd.run();
            }
          },
        });
      });
    }

    // 4. Themes category
    if (hasSelectTheme) {
      const themeList: ReadonlyArray<CommandThemeOption> =
        themes && themes.length > 0 ? themes : THEMES;
      themeList.forEach((t) => {
        const isActive = activeThemeId === t.id;
        rawEntries.push({
          _key: `theme-${t.id}`,
          _category: 'themes',
          _iconKind: 'theme',
          _swatch: t.accentColor || t.accent || t.canvasBg,
          label: t.name,
          sublabel: t.sub,
          hint: t.id === 'geist' ? '浅色' : '深色',
          active: isActive,
          keywords: `theme 主题 外观 切换 ${t.id} ${t.name} ${t.sub ?? ''} ${t.id === 'geist' ? 'light 浅色' : 'dark 深色'}`,
          run: () => {
            callbacksRef.current.onClose();
            callbacksRef.current.onSelectTheme?.(t.id);
          },
        });
      });
    }

    // 5. AI Engines category
    if (engines && engines.length > 0 && hasSelectEngine) {
      const sortedEngines = [...engines].sort((a, b) => {
        const aScore = (a.id === activeEngineId ? 4 : 0) + (a.installed && a.enabled ? 2 : a.installed ? 1 : 0);
        const bScore = (b.id === activeEngineId ? 4 : 0) + (b.installed && b.enabled ? 2 : b.installed ? 1 : 0);
        return bScore - aScore;
      });
      sortedEngines.forEach((eng) => {
        const isActive = activeEngineId === eng.id;
        rawEntries.push({
          _key: `engine-${eng.id}`,
          _category: 'engines',
          _iconKind: 'engine',
          label: eng.name,
          sublabel: eng.installed
            ? [eng.binary, eng.version].filter(Boolean).join(' · ')
            : '未检测到本地 CLI',
          hint: eng.installed ? eng.protocol.toUpperCase() : '未安装',
          engine: eng.id,
          active: isActive,
          keywords: `engine ai 引擎 切换 ${eng.id} ${eng.name} ${eng.binary} ${eng.description}`,
          run: () => {
            callbacksRef.current.onClose();
            callbacksRef.current.onSelectEngine?.(eng.id);
          },
        });
      });
    }

    return rawEntries;
  }, [
    open,
    commands,
    engines,
    bots,
    themes,
    activeThemeId,
    activeEngineId,
    isMac,
    hasSelectTheme,
    hasSelectEngine,
    hasOpenGlobalSearch,
    hasOpenShortcuts,
    hasExportActiveThread,
    hasOpenFiles,
  ]);

  const { groups, flatItems } = useMemo(() => {
    if (!open) return { groups: [], flatItems: [] };
    const trimmedQuery = query.trim();
    const bucketMap = new Map<CommandCategoryId, PaletteEntry[]>();
    for (const cat of COMMAND_CATEGORY_ORDER) {
      bucketMap.set(cat, []);
    }

    for (const item of allEntries) {
      if (!trimmedQuery) {
        bucketMap.get(item._category)!.push({
          ...item,
          _score: 0,
          _matchedIndices: [],
        });
        continue;
      }
      const match = scoreFuzzyMatch(trimmedQuery, {
        label: item.label,
        sublabel: item.sublabel,
        hint: item.hint,
        keywords: item.keywords,
        categoryTitle: COMMAND_CATEGORY_LABEL[item._category],
      });
      if (!match) continue;
      bucketMap.get(item._category)!.push({
        ...item,
        _score: match.score,
        _matchedIndices: match.matchedIndices,
      });
    }

    const orderedCategories = COMMAND_CATEGORY_ORDER.filter(
      (cat) => (bucketMap.get(cat)?.length ?? 0) > 0,
    );

    if (trimmedQuery) {
      for (const cat of orderedCategories) {
        bucketMap.get(cat)!.sort((a, b) => b._score - a._score);
      }
      orderedCategories.sort((a, b) => {
        const aTop = bucketMap.get(a)?.[0]?._score ?? 0;
        const bTop = bucketMap.get(b)?.[0]?._score ?? 0;
        if (bTop !== aTop) return bTop - aTop;
        return COMMAND_CATEGORY_ORDER.indexOf(a) - COMMAND_CATEGORY_ORDER.indexOf(b);
      });
    }

    const nextGroups: Array<{
      id: CommandCategoryId;
      title: string;
      items: Array<PaletteEntry & { _flatIdx: number }>;
    }> = [];
    const nextFlat: PaletteEntry[] = [];

    for (const cat of orderedCategories) {
      const items = bucketMap.get(cat) ?? [];
      if (items.length === 0) continue;
      const indexed = items.map((entry) => {
        const _flatIdx = nextFlat.length;
        nextFlat.push(entry);
        return { ...entry, _flatIdx };
      });
      nextGroups.push({
        id: cat,
        title: COMMAND_CATEGORY_LABEL[cat],
        items: indexed,
      });
    }

    return { groups: nextGroups, flatItems: nextFlat };
  }, [open, allEntries, query]);

  const safeIdx = flatItems.length > 0 ? Math.min(Math.max(0, idx), flatItems.length - 1) : 0;

  useEffect(() => {
    rowRefs.current.length = flatItems.length;
    if (!open) return;
    const el = rowRefs.current[safeIdx];
    el?.scrollIntoView({ block: 'nearest' });
  }, [open, safeIdx, flatItems.length]);

  return (
    <DialogShell
      open={open}
      onClose={onClose}
      width={560}
      ariaLabel="搜索与命令"
      className="cmd-palette-card"
    >
      <style>{CMD_PALETTE_UPGRADE_CSS}</style>
      <div className="cmd-input-wrap">
        <Search size={16} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
        <input
          ref={inputRef}
          autoFocus
          className="cmd-input"
          value={query}
          {...cmdIme.compositionProps}
          onChange={(e) => {
            onQueryChange(e.target.value);
            onIdxChange(0);
          }}
          onKeyDown={(e) => {
            if (cmdIme.handleImeKeyDown(e)) return;
            if (e.key === 'ArrowDown') {
              e.preventDefault();
              if (flatItems.length > 0) {
                onIdxChange((safeIdx + 1) % flatItems.length);
              }
            } else if (e.key === 'ArrowUp') {
              e.preventDefault();
              if (flatItems.length > 0) {
                onIdxChange((safeIdx - 1 + flatItems.length) % flatItems.length);
              }
            } else if (e.key === 'Enter' && flatItems[safeIdx]) {
              e.preventDefault();
              flatItems[safeIdx].run();
            }
          }}
          placeholder="模糊搜索命令、对话线程、共享 Bots、主题或 AI 引擎…"
        />
        {query && (
          <button
            type="button"
            className="icon-btn action-icon"
            style={{ width: 22, height: 22 }}
            aria-label="清空搜索"
            onClick={() => {
              onQueryChange('');
              onIdxChange(0);
              inputRef.current?.focus();
            }}
          >
            <X size={13} strokeWidth={1.7} trigger="none" />
          </button>
        )}
        <span className="kbd">ESC</span>
      </div>

      <div className="cmd-list" role="listbox" aria-label="命令列表">
        {groups.length === 0 ? (
          <div className="cmd-empty">
            未找到匹配「{query.trim()}」的命令、线程或配置项
          </div>
        ) : (
          groups.map((group) => (
            <React.Fragment key={group.id}>
              <div className="cmd-group-head" role="presentation">
                <span className="cmd-group-head-left">
                  <CategoryBadgeIcon category={group.id} />
                  <span>{group.title}</span>
                </span>
                <span className="cmd-group-count">{group.items.length}</span>
              </div>
              {group.items.map((item) => {
                const selected = item._flatIdx === safeIdx;
                return (
                  <button
                    key={item._key}
                    ref={(el) => {
                      rowRefs.current[item._flatIdx] = el;
                    }}
                    type="button"
                    role="option"
                    aria-selected={selected}
                    className={`cmd-row ${selected ? 'selected' : ''}`}
                    onMouseEnter={() => {
                      if (idx !== item._flatIdx) onIdxChange(item._flatIdx);
                    }}
                    onClick={item.run}
                  >
                    {selected && <SlidingIndicator layoutId="cmd-active-row" />}
                    <span className="cmd-row-main">
                      <span className="cmd-row-icon">
                        <EntryLeadingIcon entry={item} />
                      </span>
                      <span className="cmd-row-text">
                        <span className="cmd-row-label">
                          {renderFuzzyLabel(item.label, item._matchedIndices)}
                        </span>
                        {item.sublabel && (
                          <span className="cmd-row-sub">{item.sublabel}</span>
                        )}
                      </span>
                    </span>
                    <span className="cmd-row-right">
                      {item.active && (
                        <span className="cmd-active-pill">
                          <Check size={10} strokeWidth={2} trigger="none" />
                          <span>当前</span>
                        </span>
                      )}
                      {item.hint && <span className="cmd-hint-cap">{item.hint}</span>}
                    </span>
                  </button>
                );
              })}
            </React.Fragment>
          ))
        )}
      </div>

      <div className="cmd-foot">
        <span className="cmd-foot-hints">
          <span>↑↓ 导航</span>
          <span>↵ 执行</span>
          <span>共 {flatItems.length} 项</span>
        </span>
        <span className="cmd-foot-links">
          {onOpenGlobalSearch && (
            <button
              type="button"
              className="cmd-foot-btn"
              onClick={() => {
                onClose();
                onOpenGlobalSearch();
              }}
            >
              <Search size={10} strokeWidth={1.7} trigger="none" />
              <span>全文检索 {isMac ? '⌘⇧F' : 'Ctrl+Shift+F'}</span>
            </button>
          )}
          {onOpenShortcuts && (
            <button
              type="button"
              className="cmd-foot-btn"
              onClick={() => {
                onClose();
                onOpenShortcuts();
              }}
            >
              <Keyboard size={10} strokeWidth={1.7} trigger="none" />
              <span>快捷键 {isMac ? '⌘/' : 'Ctrl+/'}</span>
            </button>
          )}
        </span>
      </div>
    </DialogShell>
  );
}

/* ── Add Local Repository Picker Modal ── */
export function AddRepoModal({
  open,
  onClose,
  onAddRepo,
  onPickDirectory,
}: {
  open: boolean;
  onClose: () => void;
  onAddRepo: (rawPath: string) => Promise<void>;
  onPickDirectory: () => Promise<string | null>;
}) {
  const [repoInput, setRepoInput] = useState('');
  const repoIme = useImeGuard();

  const submit = async (val: string) => {
    const clean = val.trim();
    if (!clean) return;
    await onAddRepo(clean);
    setRepoInput('');
  };

  return (
    <DialogShell open={open} onClose={onClose} ariaLabel="打开项目">
      <div className="modal-head">
        <span className="modal-head-title">
          <FolderPlus size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
          <span>打开项目</span>
        </span>
        <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>
      <form
        className="modal-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (repoIme.isComposingOrRecent()) return;
          void submit(repoInput);
        }}
      >
        <div className="modal-input-row">
          <input
            autoFocus
            required
            className="field-input mono"
            value={repoInput}
            {...repoIme.compositionProps}
            onKeyDown={(e) => {
              repoIme.handleImeKeyDown(e);
            }}
            onChange={(e) => setRepoInput(e.target.value)}
            placeholder="输入本地目录路径，或点击右侧浏览文件夹"
          />
          {isTauriRuntime() && (
            <button
              type="button"
              className="btn secondary"
              title="选择本地文件夹"
              onClick={async () => {
                const picked = await onPickDirectory();
                if (picked) void submit(picked);
              }}
            >
              <FolderOpen size={14} strokeWidth={1.6} />
              <span>浏览</span>
            </button>
          )}
        </div>
        <div className="modal-foot">
          <button type="button" className="btn secondary" onClick={onClose}>
            取消
          </button>
          <button type="submit" className="btn primary">
            <FolderPlus size={14} strokeWidth={1.6} />
            <span>打开</span>
          </button>
        </div>
      </form>
    </DialogShell>
  );
}

/* ── Delegate Child Task Modal (Orca Subagent Delegation) ── */
export function DelegateTaskModal({
  open,
  defaultEngine,
  hasRepo,
  initialPrompt,
  onClose,
  onDelegate,
}: {
  open: boolean;
  defaultEngine: EngineId;
  hasRepo: boolean;
  initialPrompt?: string;
  onClose: () => void;
  onDelegate: (req: Omit<DelegateTaskRequest, 'parentThreadId'>) => Promise<void>;
}) {
  const [role, setRole] = useState('并行专家');
  const [slug, setSlug] = useState('');
  const [engine, setEngine] = useState<EngineId>(defaultEngine);
  const [isolation, setIsolation] = useState<'shared' | 'worktree'>(hasRepo ? 'worktree' : 'shared');
  const [customModelOpen, setCustomModelOpen] = useState(false);
  const [modelOverride, setModelOverride] = useState('');
  const [effortOverride, setEffortOverride] = useState('');
  const [prompt, setPrompt] = useState('');
  const [busy, setBusy] = useState(false);
  const delegateIme = useImeGuard();

  useEffect(() => {
    if (!open) return;
    setEngine(defaultEngine);
    setIsolation(hasRepo ? 'worktree' : 'shared');
    setCustomModelOpen(false);
    setModelOverride('');
    setEffortOverride('');
    if (initialPrompt !== undefined) {
      setPrompt(initialPrompt);
    }
  }, [open, defaultEngine, hasRepo, initialPrompt]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (delegateIme.isComposingOrRecent()) return;
    const cleanPrompt = prompt.trim();
    if (!cleanPrompt || busy) return;
    const cleanRole = role.trim() || '并行专家';
    const rawSlug = slug
      .trim()
      .replace(/^@+/, '')
      .toLowerCase()
      .replace(/[^a-z0-9_-]+/g, '-');
    const finalSlug = rawSlug || `sub-${Date.now().toString(36).slice(-4)}`;
    const cleanModel = customModelOpen && modelOverride.trim() ? modelOverride.trim() : undefined;
    const cleanEffort = customModelOpen && effortOverride.trim() ? effortOverride.trim() : undefined;

    setBusy(true);
    try {
      await onDelegate({
        role: cleanRole,
        slug: finalSlug,
        engine,
        ...(cleanModel ? { model: cleanModel } : {}),
        ...(cleanEffort ? { effort: cleanEffort } : {}),
        isolation: hasRepo ? isolation : 'shared',
        prompt: cleanPrompt,
      });
      setSlug('');
      setPrompt('');
      setModelOverride('');
      setEffortOverride('');
      setCustomModelOpen(false);
      onClose();
    } finally {
      setBusy(false);
    }
  };

  return (
    <DialogShell open={open} onClose={onClose} width={520} ariaLabel="委派子任务">
      <div className="modal-head">
        <span className="modal-head-title">
          <GitFork size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
          <span>委派子任务</span>
        </span>
        <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>

      <form className="modal-form" onSubmit={(e) => void submit(e)}>
        <div className="modal-row-2">
          <input
            className="field-input"
            value={role}
            {...delegateIme.compositionProps}
            onKeyDown={(e) => {
              delegateIme.handleImeKeyDown(e);
            }}
            onChange={(e) => setRole(e.target.value)}
            placeholder="角色（如 代码审查、UI 实现）"
          />
          <input
            className="field-input mono"
            value={slug}
            {...delegateIme.compositionProps}
            onKeyDown={(e) => {
              delegateIme.handleImeKeyDown(e);
            }}
            onChange={(e) => setSlug(e.target.value)}
            placeholder="代号（如 reviewer，可选）"
          />
        </div>

        <div className="modal-field">
          <span className="modal-label">执行引擎</span>
          <div className="engine-pick-grid">
            {ENGINE_ORDER.map((eid) => {
              const meta = ENGINE_META[eid];
              const active = engine === eid;
              return (
                <button
                  key={eid}
                  type="button"
                  className={`engine-pick-btn ${active ? 'active' : ''}`}
                  aria-pressed={active}
                  onClick={() => setEngine(eid)}
                >
                  <EngineLogo engine={eid} size={14} />
                  <span>{meta.name}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div className="modal-field-inline">
          <span
            className="modal-label"
            title="主目录共享：直接在当前工作目录执行；独立 Worktree：自动切出独立分支与工作树，互不干扰"
          >
            隔离方式
          </span>
          <div className="seg" role="radiogroup" aria-label="隔离方式">
            {([
              { id: 'shared', label: '主目录共享' },
              { id: 'worktree', label: '独立 Worktree' },
            ] as const).map((opt) => {
              const disabled = opt.id === 'worktree' && !hasRepo;
              const active = (hasRepo ? isolation : 'shared') === opt.id;
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  disabled={disabled}
                  aria-checked={active}
                  title={disabled ? '打开本地 Git 项目后可启用独立 Worktree' : opt.label}
                  className={`seg-btn ${active ? 'on' : ''}`}
                  onClick={() => setIsolation(opt.id)}
                >
                  {active && <SlidingIndicator layoutId="modal-delegate-iso" />}
                  {opt.id === 'worktree' && <GitBranch size={12} strokeWidth={1.6} trigger="none" />}
                  <span>{opt.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div className="modal-field-inline">
          <span className="modal-label">模型与深度</span>
          <div className="modal-auto-row">
            <span className="modal-auto-value">
              {customModelOpen ? '手动覆盖（留空则自动）' : '由智能体自动选择'}
            </span>
            <button
              type="button"
              className="link-btn"
              onClick={() => setCustomModelOpen((v) => !v)}
            >
              {customModelOpen ? '恢复自动' : '可选覆盖'}
            </button>
          </div>
        </div>

        {customModelOpen && (
          <div className="modal-row-2">
            <input
              className="field-input mono"
              value={modelOverride}
              {...delegateIme.compositionProps}
              onKeyDown={(e) => {
                delegateIme.handleImeKeyDown(e);
              }}
              onChange={(e) => setModelOverride(e.target.value)}
              placeholder="模型 ID（留空由智能体自动选择）"
            />
            <input
              className="field-input mono"
              value={effortOverride}
              {...delegateIme.compositionProps}
              onKeyDown={(e) => {
                delegateIme.handleImeKeyDown(e);
              }}
              onChange={(e) => setEffortOverride(e.target.value)}
              placeholder="思考深度（如 low / medium / high，可选）"
            />
          </div>
        )}

        <textarea
          autoFocus
          required
          rows={4}
          className="field-textarea"
          value={prompt}
          {...delegateIme.compositionProps}
          onKeyDown={(e) => {
            delegateIme.handleImeKeyDown(e);
          }}
          onChange={(e) => setPrompt(e.target.value)}
          placeholder="写明子任务目标、验收范围与边界；完成后将自动唤醒主对话汇总"
        />

        <div className="modal-foot">
          <button type="button" className="btn secondary" onClick={onClose}>
            取消
          </button>
          <button type="submit" className="btn primary" disabled={busy || !prompt.trim()}>
            <GitFork size={14} strokeWidth={1.6} trigger="none" />
            <span>{busy ? '启动中…' : '委派并启动'}</span>
          </button>
        </div>
      </form>
    </DialogShell>
  );
}

/* ── Handoff Thread Modal (Orca Clean Fire-and-Forget Handoff) ── */
export function HandoffThreadModal({
  open,
  defaultEngine,
  hasRepo,
  initialGoal,
  onClose,
  onHandoff,
}: {
  open: boolean;
  defaultEngine: EngineId;
  hasRepo: boolean;
  initialGoal?: string;
  onClose: () => void;
  onHandoff: (req: Omit<HandoffThreadRequest, 'sourceThreadId'>) => Promise<void>;
}) {
  const [engine, setEngine] = useState<EngineId>(defaultEngine);
  const [isolation, setIsolation] = useState<'shared' | 'worktree'>(hasRepo ? 'worktree' : 'shared');
  const [branchName, setBranchName] = useState('');
  const [goal, setGoal] = useState('');
  const [busy, setBusy] = useState(false);
  const handoffIme = useImeGuard();

  useEffect(() => {
    if (!open) return;
    setEngine(defaultEngine);
    setIsolation(hasRepo ? 'worktree' : 'shared');
    if (initialGoal !== undefined) {
      setGoal(initialGoal);
    }
  }, [open, defaultEngine, hasRepo, initialGoal]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (handoffIme.isComposingOrRecent()) return;
    const cleanGoal = goal.trim();
    if (!cleanGoal || busy) return;
    const effectiveIso = hasRepo ? isolation : 'shared';

    setBusy(true);
    try {
      await onHandoff({
        engine,
        isolation: effectiveIso,
        branchName: effectiveIso === 'worktree' && branchName.trim() ? branchName.trim() : undefined,
        goal: cleanGoal,
      });
      setBranchName('');
      setGoal('');
      onClose();
    } finally {
      setBusy(false);
    }
  };

  return (
    <DialogShell open={open} onClose={onClose} width={520} ariaLabel="交接到新线程">
      <div className="modal-head">
        <span className="modal-head-title">
          <Forward size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
          <span>交接到新线程</span>
        </span>
        <button type="button" className="icon-btn action-icon" onClick={onClose} aria-label="关闭">
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>

      <form className="modal-form" onSubmit={(e) => void submit(e)}>
        <div className="modal-hint-line">
          打包当前对话上下文并创建独立顶级新线程继续推进；不会阻塞或回写原对话。
        </div>

        <div className="modal-field">
          <span className="modal-label">目标智能体</span>
          <div className="engine-pick-grid">
            {ENGINE_ORDER.map((eid) => {
              const meta = ENGINE_META[eid];
              const active = engine === eid;
              return (
                <button
                  key={eid}
                  type="button"
                  className={`engine-pick-btn ${active ? 'active' : ''}`}
                  aria-pressed={active}
                  onClick={() => setEngine(eid)}
                >
                  <EngineLogo engine={eid} size={14} />
                  <span>{meta.name}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div className="modal-field-inline">
          <span className="modal-label">工作区模式</span>
          <div className="seg" role="radiogroup" aria-label="工作区模式">
            {([
              { id: 'shared', label: '主目录共享' },
              { id: 'worktree', label: '独立 Worktree' },
            ] as const).map((opt) => {
              const disabled = opt.id === 'worktree' && !hasRepo;
              const active = (hasRepo ? isolation : 'shared') === opt.id;
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  disabled={disabled}
                  aria-checked={active}
                  title={disabled ? '打开本地 Git 项目后可启用独立 Worktree' : opt.label}
                  className={`seg-btn ${active ? 'on' : ''}`}
                  onClick={() => setIsolation(opt.id)}
                >
                  {active && <SlidingIndicator layoutId="modal-handoff-iso" />}
                  {opt.id === 'worktree' && <GitBranch size={12} strokeWidth={1.6} trigger="none" />}
                  <span>{opt.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        {hasRepo && isolation === 'worktree' && (
          <input
            className="field-input mono"
            value={branchName}
            {...handoffIme.compositionProps}
            onKeyDown={(e) => {
              handoffIme.handleImeKeyDown(e);
            }}
            onChange={(e) => setBranchName(e.target.value)}
            placeholder="自定义分支名（可选，如 feat/handoff-refactor）"
          />
        )}

        <textarea
          autoFocus
          required
          rows={4}
          className="field-textarea"
          value={goal}
          {...handoffIme.compositionProps}
          onKeyDown={(e) => {
            handoffIme.handleImeKeyDown(e);
          }}
          onChange={(e) => setGoal(e.target.value)}
          placeholder="说明交接目标与下一步指令…"
        />

        <div className="modal-foot">
          <button type="button" className="btn secondary" onClick={onClose}>
            取消
          </button>
          <button type="submit" className="btn primary" disabled={busy || !goal.trim()}>
            <Forward size={14} strokeWidth={1.6} trigger="none" />
            <span>{busy ? '交接中…' : '创建并切换'}</span>
          </button>
        </div>
      </form>
    </DialogShell>
  );
}

/* ── High-Risk Action 2-Step Confirmation Modal ── */
export function ConfirmActionModal({
  open,
  title,
  description,
  confirmLabel = '确认执行',
  cancelLabel = '取消',
  onClose,
  onConfirm,
}: {
  open: boolean;
  title: string;
  description: string;
  confirmLabel?: string;
  cancelLabel?: string;
  onClose: () => void;
  onConfirm: () => void | Promise<void>;
}) {
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!open) setBusy(false);
  }, [open]);

  const handleConfirm = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await onConfirm();
      onClose();
    } finally {
      setBusy(false);
    }
  };

  return (
    <DialogShell open={open} onClose={busy ? () => {} : onClose} width={410} ariaLabel={title}>
      <div className="modal-head">
        <span className="modal-head-title">
          <CircleAlert size={16} strokeWidth={1.65} color="var(--danger-ink)" trigger="none" />
          <span>{title}</span>
        </span>
        <button
          type="button"
          className="icon-btn action-icon"
          disabled={busy}
          onClick={onClose}
          aria-label="关闭"
        >
          <X size={16} strokeWidth={1.6} />
        </button>
      </div>
      <div className="confirm-modal-body">{description}</div>
      <div className="confirm-modal-foot">
        <button type="button" className="btn ghost sm" disabled={busy} onClick={onClose}>
          {cancelLabel}
        </button>
        <button
          type="button"
          className="btn danger-solid sm"
          disabled={busy}
          autoFocus
          onClick={() => void handleConfirm()}
        >
          {busy ? '处理中…' : confirmLabel}
        </button>
      </div>
    </DialogShell>
  );
}

/* ── Verification Report Popover & Toast Rack ── */
export function TestsPopover({
  open,
  testsLabel,
  testsLog,
}: {
  open: boolean;
  testsLabel: string;
  testsLog: string;
}) {
  return (
    <AnchoredPopover
      open={open}
      origin="bottom right"
      className="popover"
      role="dialog"
      ariaLabel="验证报告"
      onClick={(e) => e.stopPropagation()}
    >
      <div className="popover-head">
        <span>验证报告</span>
        <span className="tag ok mono">{testsLabel}</span>
      </div>
      <div className="popover-log">{testsLog || '暂无记录'}</div>
    </AnchoredPopover>
  );
}

export function ToastRack({
  toasts,
}: {
  toasts: Array<{ id: number; text: string; tone: 'emerald' | 'amber' | 'ok' | 'warn' }>;
}) {
  return (
    <div className="toast-rack" aria-live="polite">
      <AnimatePresence>
        {toasts.map((t) => (
          <m.div
            className="toast-pill"
            key={t.id}
            initial={{ opacity: 0, y: 8, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1, transition: SPRING_POPOVER }}
            exit={{ opacity: 0, y: 4, scale: 0.96, transition: FAST_EXIT }}
          >
            <Shield
              size={14}
              strokeWidth={1.6}
              color={t.tone === 'emerald' || t.tone === 'ok' ? 'var(--ok)' : 'var(--warn)'}
              trigger="none"
            />
            <span>{t.text}</span>
          </m.div>
        ))}
      </AnimatePresence>
    </div>
  );
}

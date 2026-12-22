import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import antigravityLogo from '@lobehub/icons-static-svg/icons/antigravity-color.svg';
import codexMonoLogo from '@lobehub/icons-static-svg/icons/codex.svg';
import claudeCodeLogo from '@lobehub/icons-static-svg/icons/claudecode-color.svg';
import figmaLogo from '@lobehub/icons-static-svg/icons/figma-color.svg';
import githubMonoLogo from '@lobehub/icons-static-svg/icons/github.svg';
import opencodeMonoLogo from '@lobehub/icons-static-svg/icons/opencode.svg';
import gooseMonoLogo from '@lobehub/icons-static-svg/icons/goose.svg';
import geminiCliLogo from '@lobehub/icons-static-svg/icons/geminicli-color.svg';
import {
  Activity,
  ArrowUpRight,
  AtSign,
  Blocks,
  BookOpen,
  Bot,
  Brain,
  Camera,
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CircleDot,
  Code,
  Copy,
  Cpu,
  Cube,
  Download,
  ExternalLink,
  Eye,
  FileDiff,
  FileText,
  Folder,
  FolderOpen,
  FolderPlus,
  GitBranch,
  GitPullRequest,
  Globe,
  Hash,
  Home,
  Image,
  Layers,
  Link,
  LoaderCircle,
  Lock,
  Maximize,
  Menu,
  MessageCircle,
  MessageCircleQuestion,
  MessageSquare,
  Minimize,
  Monitor,
  MoreHorizontal,
  Palette,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRightClose,
  PanelRightOpen,
  PenTool,
  Play,
  Plug,
  Plus,
  RotateCw,
  Search,
  Send,
  Shield,
  ShieldCheck,
  Sliders,
  Smartphone,
  Sparkles,
  SquarePen,
  Terminal,
  Users,
  X,
} from 'kubai-icons-react/line';
import {
  EngineId,
  GLOBAL_SPACE_ID,
  GlobalAgent,
  INITIAL_GLOBAL_AGENTS,
  INITIAL_PLUGINS,
  INITIAL_PROJECTS,
  KeelPlugin,
  LivingArtifact,
  MemoryScope,
  PluginCategory,
  ProjectRun,
  REPOS,
  Repo,
  StageTab,
  StreamItem,
  WorkerNode,
  WorkerStatus,
} from './data';

function renderText(text: string): React.ReactNode {
  const parts = text.split(/(`[^`]+`|@[a-z][\w-]*)/g);
  return parts.map((part, i) => {
    if (part.startsWith('`') && part.endsWith('`')) return <code key={i}>{part.slice(1, -1)}</code>;
    if (/^@[a-z][\w-]*$/.test(part)) return <span key={i} className="mention-ink">{part}</span>;
    return <React.Fragment key={i}>{part}</React.Fragment>;
  });
}

/* ACP engine registry — every agent is represented by its official brand mark (@lobehub/icons-static-svg) */
const ENGINES: Record<EngineId, { name: string; cmd: string; logo: string; mono: boolean; installed: boolean }> = {
  AGY: { name: 'Antigravity', cmd: 'agy acp', logo: antigravityLogo, mono: false, installed: true },
  CDX: { name: 'Codex', cmd: 'codex-acp', logo: codexMonoLogo, mono: true, installed: true },
  CLD: { name: 'Claude Code', cmd: 'claude-code-acp', logo: claudeCodeLogo, mono: false, installed: true },
  GEM: { name: 'Gemini CLI', cmd: 'gemini --experimental-acp', logo: geminiCliLogo, mono: false, installed: true },
  OPC: { name: 'OpenCode', cmd: 'opencode acp', logo: opencodeMonoLogo, mono: true, installed: false },
  GOS: { name: 'Goose', cmd: 'goose acp', logo: gooseMonoLogo, mono: true, installed: false },
};
const ENGINE_ORDER: EngineId[] = ['AGY', 'CDX', 'CLD', 'GEM', 'OPC', 'GOS'];

function MarkImage({ src, mono, size, color, label }: { src: string; mono: boolean; size: number; color?: string; label: string }) {
  if (!mono) {
    return <img src={src} alt={label} width={size} height={size} style={{ width: size, height: size, display: 'block', objectFit: 'contain', flexShrink: 0 }} />;
  }
  return (
    <span
      role="img"
      aria-label={label}
      style={{
        width: size,
        height: size,
        display: 'inline-block',
        flexShrink: 0,
        backgroundColor: color ?? 'currentColor',
        WebkitMaskImage: `url("${src}")`,
        maskImage: `url("${src}")`,
        WebkitMaskRepeat: 'no-repeat',
        maskRepeat: 'no-repeat',
        WebkitMaskPosition: 'center',
        maskPosition: 'center',
        WebkitMaskSize: 'contain',
        maskSize: 'contain',
      }}
    />
  );
}

function VendorLogo({ vendor, size = 16, color }: { vendor: 'antigravity' | 'codex' | 'claudecode' | 'figma' | 'github'; size?: number; color?: string }) {
  const map = {
    antigravity: { src: antigravityLogo, mono: false },
    codex: { src: codexMonoLogo, mono: true },
    claudecode: { src: claudeCodeLogo, mono: false },
    figma: { src: figmaLogo, mono: false },
    github: { src: githubMonoLogo, mono: true },
  } as const;
  const m = map[vendor];
  return <MarkImage src={m.src} mono={m.mono} size={size} color={color ?? 'var(--ink-primary)'} label={vendor} />;
}

function EngineLogo({ engine, size = 16 }: { engine: EngineId; size?: number }) {
  const e = ENGINES[engine] ?? ENGINES.AGY;
  return <MarkImage src={e.logo} mono={e.mono} size={size} color="var(--ink-primary)" label={e.name} />;
}

function AgentAvatar({ engine, size = 'md' }: { engine: EngineId | 'USER'; size?: 'xs' | 'sm' | 'md' }) {
  const iconSz = size === 'xs' ? 12 : size === 'sm' ? 14 : 16;
  if (engine === 'USER') return <span className={`avatar user ${size}`}>J</span>;
  return (
    <span className={`avatar mark ${size}`} title={ENGINES[engine]?.name}>
      <EngineLogo engine={engine} size={iconSz} />
    </span>
  );
}

/* Keel brand mark — authored glyph: a hull section over a keel line */
function KeelMark({ size = 20 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-label="Keel" role="img" style={{ display: 'block', flexShrink: 0 }}>
      <rect width="24" height="24" rx="6.5" fill="var(--ink-primary)" />
      <path d="M5.5 9.5h13l-2.6 5.2a2 2 0 0 1-1.8 1.1H9.9a2 2 0 0 1-1.8-1.1L5.5 9.5Z" fill="var(--on-ink)" />
      <path d="M12 15.8v3.2" stroke="var(--on-ink)" strokeWidth="1.8" strokeLinecap="round" />
    </svg>
  );
}

/* Session state is carried by the title itself — no traffic-light dots.
   running: a highlight sweeps through the letters left→right, continuously
   ready (just finished): one sweep pass, then the title settles; bold until opened
   decision: bold, like an unread thread */
type SessionState = ProjectRun['projectState'];
function SessionTitle({ state, unread, className = '', children }: { state: SessionState | 'idle'; unread?: boolean; className?: string; children: React.ReactNode }) {
  const fx = state === 'running' ? 'st-run' : state === 'ready' && unread ? 'st-done' : '';
  return (
    <span key={state} className={`${className} ${fx} ${unread ? 'st-unread' : ''}`.trim()} aria-label={state === 'running' ? `${String(children)}（进行中）` : undefined}>
      {children}
    </span>
  );
}

function RunningIcon({ size = 14 }: { size?: number }) {
  return (
    <span className="run-icon" title="正在执行" aria-label="正在执行" role="img">
      <LoaderCircle size={size} strokeWidth={2} color="var(--accent-ink)" trigger="none" />
    </span>
  );
}

function DecisionIcon({ size = 14 }: { size?: number }) {
  return (
    <span className="decide-icon" title="需要你决定" aria-label="需要你决定" role="img">
      <MessageCircleQuestion size={size} strokeWidth={1.8} color="var(--warn-ink)" trigger="none" />
    </span>
  );
}

const ART_KIND_LABEL: Record<LivingArtifact['kind'], string> = { ui: '设计稿', image: '视觉图', diagram: '架构图', doc: '文档' };

/* Authored miniature previews, so every artifact reads as what it is before opening */
function ArtifactThumb({ art }: { art: LivingArtifact }) {
  if (art.kind === 'ui') {
    return (
      <div className="th th-ui" aria-hidden="true">
        <div className="th-window">
          <div className="th-search"><span className="th-glyph" /><span className="th-line w60" /></div>
          <div className="th-row active"><span className="th-chip" /><span className="th-line w70" /></div>
          <div className="th-row"><span className="th-chip" /><span className="th-line w50" /></div>
          <div className="th-row"><span className="th-chip" /><span className="th-line w60" /></div>
        </div>
      </div>
    );
  }
  if (art.kind === 'image') {
    return (
      <div className="th th-image" aria-hidden="true">
        <svg width="64" height="64" viewBox="0 0 64 64">
          <defs>
            <linearGradient id={`thg-${art.id}`} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0" stopColor="#2B2B2B" />
              <stop offset="1" stopColor="#0A0A0A" />
            </linearGradient>
          </defs>
          <rect x="2" y="2" width="60" height="60" rx="15" fill={`url(#thg-${art.id})`} />
          <rect x="20" y="17" width="20" height="26" rx="4" fill="none" stroke="#FFFFFF" strokeOpacity="0.45" strokeWidth="2.4" />
          <rect x="25" y="22" width="20" height="26" rx="4" fill="#FFFFFF" />
          <path d="M30 31h10M30 36h7" stroke="#0A0A0A" strokeWidth="2.2" strokeLinecap="round" />
        </svg>
      </div>
    );
  }
  if (art.kind === 'diagram') {
    return (
      <div className="th th-diagram" aria-hidden="true">
        <svg width="190" height="84" viewBox="0 0 190 84" fill="none">
          <path d="M52 42h22M116 42h22M95 28V14h40" stroke="var(--line-mid)" strokeWidth="1.5" />
          <rect x="4" y="30" width="48" height="24" rx="6" fill="var(--bg-island)" stroke="var(--line-mid)" />
          <rect x="74" y="30" width="42" height="24" rx="6" fill="var(--bg-island)" stroke="var(--ink-primary)" strokeWidth="1.4" />
          <rect x="138" y="30" width="48" height="24" rx="6" fill="var(--bg-island)" stroke="var(--line-mid)" />
          <rect x="135" y="4" width="48" height="20" rx="6" fill="var(--bg-island)" stroke="var(--line-mid)" />
          <path d="M14 42h28M83 42h24M148 42h28M145 14h28" stroke="var(--ink-muted)" strokeOpacity="0.5" strokeWidth="2.5" strokeLinecap="round" />
        </svg>
      </div>
    );
  }
  return (
    <div className="th th-doc" aria-hidden="true">
      <div className="th-page">
        <span className="th-line w50 strong" />
        <span className="th-line w90" />
        <span className="th-line w80" />
        <span className="th-line w85" />
        <span className="th-line w60" />
      </div>
    </div>
  );
}

function ArtifactCard({ art, active, onOpen }: { art: LivingArtifact; active: boolean; onOpen: () => void }) {
  return (
    <button className={`artifact-card ${active ? 'active' : ''}`} onClick={onOpen} title={`在右侧打开 ${art.title}`}>
      <ArtifactThumb art={art} />
      <span className="artifact-card-foot">
        <span className="artifact-card-title">{art.title}</span>
        <span className="artifact-card-meta">{ART_KIND_LABEL[art.kind]} · {art.version}</span>
      </span>
    </button>
  );
}

function DiffBar({ add, del }: { add: number; del: number }) {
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

function StatusGlyph({ status, size = 14 }: { status: WorkerStatus; size?: number }) {
  if (status === 'done') return <CircleCheck size={size} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />;
  if (status === 'gate') return <CircleAlert size={size} strokeWidth={1.6} color="var(--warn-ink)" trigger="none" />;
  if (status === 'run') return <Activity size={size} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />;
  return <CircleDot size={size} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />;
}

const THEMES = [
  { id: 'geist', name: 'Geist 亮白', sub: 'Vercel · 纯白 · 中性灰阶', bg: '#FFFFFF', accent: '#171717' },
  { id: 'linear', name: 'Linear 靛蓝', sub: '冷黑曜 · 薰衣草靛', bg: '#111215', accent: '#5661C9' },
  { id: 'vesper', name: 'Vesper 暖杏', sub: '纯碳黑 · 暖杏桃', bg: '#121212', accent: '#FFC799' },
  { id: 'flexoki', name: 'Flexoki 墨青', sub: '墨纸黑 · 矿物青', bg: '#1C1B1A', accent: '#3AA99F' },
] as const;
type ThemeId = (typeof THEMES)[number]['id'];

export default function App() {
  const [theme, setTheme] = useState<ThemeId>('geist');
  const [defaultEditor, setDefaultEditor] = useState<'Zed' | 'Cursor' | 'VS Code'>('Zed');
  const [autoInternalAlign, setAutoInternalAlign] = useState(true);
  const [repos, setRepos] = useState<Repo[]>(() => [...REPOS]);
  const [projMenu, setProjMenu] = useState<{ repoId: string; x: number; y: number } | null>(null);
  const [openMemLines, setOpenMemLines] = useState<Record<string, boolean>>({});
  const [seenSessions, setSeenSessions] = useState<Record<string, boolean>>({});
  const [decisionMenuOpen, setDecisionMenuOpen] = useState(false);
  const [plugins, setPlugins] = useState<KeelPlugin[]>(() => structuredClone(INITIAL_PLUGINS));
  const [globalAgents, setGlobalAgents] = useState<GlobalAgent[]>(() => structuredClone(INITIAL_GLOBAL_AGENTS));
  const [projects, setProjects] = useState<ProjectRun[]>(() => structuredClone(INITIAL_PROJECTS));

  const [activeRepo, setActiveRepo] = useState('keel-core');
  const [activeProjId, setActiveProjId] = useState('acp-core');

  // Primary main view: coding studio | user's own Global Agents | Extensions Registry | Settings
  const [mainView, setMainView] = useState<'chat' | 'agents' | 'extensions' | 'settings'>('chat');

  // Create Global Agent modal states
  const [createAgentOpen, setCreateAgentOpen] = useState(false);
  const [newAgentHandle, setNewAgentHandle] = useState('');
  const [newAgentName, setNewAgentName] = useState('');
  const [newAgentEngine, setNewAgentEngine] = useState<EngineId>('AGY');
  const [newAgentRules, setNewAgentRules] = useState('');
  const [newAgentHook, setNewAgentHook] = useState<string>('');
  const [newAgentMemScope, setNewAgentMemScope] = useState<MemoryScope>('project');
  const [newAgentSkills, setNewAgentSkills] = useState<string[]>(['GitHub MCP']);
  const [expandedMemAgentId, setExpandedMemAgentId] = useState<string | null>('agent-reviewer');
  const [newMemDraft, setNewMemDraft] = useState('');

  // Collapsible persistent sidebar (236px <-> 52px) + dynamic pluggable right workbench tabs
  const [sideCollapsed, setSideCollapsed] = useState(false);
  const [mobileSideOpen, setMobileSideOpen] = useState(false);
  const [expandedRepos, setExpandedRepos] = useState<Record<string, boolean>>({ 'keel-core': true, 'agy-sdk': false, 'keel-docs': false });
  const [stageOpen, setStageOpen] = useState(() => (typeof window !== 'undefined' ? window.innerWidth > 1020 : true));
  const [stageFull, setStageFull] = useState(false);
  const [openStageTabs, setOpenStageTabs] = useState<StageTab[]>(['review', 'artifact', 'swarm']);
  const [stageTab, setStageTab] = useState<StageTab>('review');
  const [launcherOpen, setLauncherOpen] = useState(false);

  // Interactive plugin panel states (Browser, Side Chat, iOS Debug, 3D/Drawing Canvas)
  const [browserUrl, setBrowserUrl] = useState('http://127.0.0.1:5173/preview');
  const [sideChatInput, setSideChatInput] = useState('');
  const [sideChatMsgs, setSideChatMsgs] = useState<Array<{ id: string; me: boolean; text: string }>>([
    { id: 'sc1', me: false, text: '随手问，不影响主对话。' },
  ]);
  const [canvasWireframe, setCanvasWireframe] = useState(false);

  // Extensions Registry filter states
  const [marketScope, setMarketScope] = useState<'browse' | 'installed'>('browse');
  const [marketCat, setMarketCat] = useState<'全部' | PluginCategory>('全部');
  const [marketQuery, setMarketQuery] = useState('');
  const [activePluginId, setActivePluginId] = useState<string>('figma-connector');

  // Multi-format Artifact states
  const [selectedArtId, setSelectedArtId] = useState<string | null>(null);
  const [artViewMode, setArtViewMode] = useState<'preview' | 'source'>('preview');
  const [mockupDevice, setMockupDevice] = useState<'desktop' | 'mobile'>('desktop');
  const [clipFilter, setClipFilter] = useState('');

  // Composer & invisible-until-@ Global Specialist Agent summon
  const [expandedCapsules, setExpandedCapsules] = useState<Record<string, boolean>>({});
  const [leadEngine, setLeadEngine] = useState<EngineId>('AGY');
  const [agentMenuOpen, setAgentMenuOpen] = useState(false);
  const [activeMention, setActiveMention] = useState<string | null>(null);
  const [mentionMenuOpen, setMentionMenuOpen] = useState(false);
  const [draft, setDraft] = useState('');

  // Inline diff feedback & PTY
  const [editingLine, setEditingLine] = useState<{ fileIdx: number; line: number } | null>(null);
  const [inlineDraft, setInlineDraft] = useState('');
  const [ptyCmd, setPtyCmd] = useState('');

  // Overlays & modals
  const [popover, setPopover] = useState<'tests' | null>(null);
  const [cmdOpen, setCmdOpen] = useState(false);
  const [cmdQuery, setCmdQuery] = useState('');
  const [cmdIdx, setCmdIdx] = useState(0);
  const [repoModalOpen, setRepoModalOpen] = useState(false);
  const [newRepoPath, setNewRepoPath] = useState('');
  const [toasts, setToasts] = useState<Array<{ id: number; text: string; tone: 'emerald' | 'amber' }>>([]);
  const [edges, setEdges] = useState<Array<{ d: string; x2: number; y2: number; stroke: string; dashed: boolean }>>([]);

  const dagBoardRef = useRef<HTMLDivElement>(null);
  const feedRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<HTMLInputElement>(null);

  const swarmInstalled = useMemo(() => plugins.some((p) => p.id === 'swarm-orchestrator' && p.installed), [plugins]);
  const globalChats = useMemo(() => projects.filter((p) => p.repo === GLOBAL_SPACE_ID), [projects]);
  const repoProjects = useMemo(() => projects.filter((p) => p.repo === activeRepo), [projects, activeRepo]);
  const crossRepoDecisions = useMemo(
    () => projects.filter((p) => p.repo !== GLOBAL_SPACE_ID && p.projectState === 'decision'),
    [projects]
  );
  const proj = useMemo(
    () => repoProjects.find((p) => p.id === activeProjId) ?? projects.find((p) => p.id === activeProjId) ?? repoProjects[0] ?? projects[0],
    [repoProjects, projects, activeProjId]
  );
  const selectedWorker: WorkerNode | undefined = useMemo(
    () => proj.workers.find((w) => w.id === proj.selectedWorkerId) ?? proj.workers[0],
    [proj]
  );
  const pendingNotes = useMemo(() => proj.notes.filter((n) => !n.dispatched), [proj.notes]);
  const decisionCount = useMemo(() => projects.filter((p) => p.projectState === 'decision').length, [projects]);

  const filteredPlugins = useMemo(() => {
    const q = marketQuery.trim().toLowerCase();
    return plugins.filter((pl) => {
      if (marketScope === 'installed' && !pl.installed) return false;
      if (marketCat !== '全部' && pl.category !== marketCat) return false;
      if (q && !pl.name.toLowerCase().includes(q) && !pl.desc.toLowerCase().includes(q) && !pl.category.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [plugins, marketScope, marketCat, marketQuery]);

  const openRightTab = (tab: StageTab) => {
    setMainView('chat');
    setStageOpen(true);
    setOpenStageTabs((prev) => (prev.includes(tab) ? prev : [...prev, tab]));
    setStageTab(tab);
    setLauncherOpen(false);
  };

  const closeRightTab = (tab: StageTab) => {
    setOpenStageTabs((prev) => {
      const next = prev.filter((t) => t !== tab);
      if (next.length === 0) {
        setStageOpen(false);
        return ['review'];
      }
      if (stageTab === tab) setStageTab(next[next.length - 1]);
      return next;
    });
  };

  const notify = (text: string, tone: 'emerald' | 'amber' = 'emerald') => {
    const id = Date.now() + Math.random();
    setToasts((prev) => [...prev, { id, text, tone }]);
    setTimeout(() => setToasts((prev) => prev.filter((t) => t.id !== id)), 2500);
  };

  const updateProj = (updater: (p: ProjectRun) => ProjectRun) => {
    setProjects((prev) => prev.map((p) => (p.id === proj.id ? updater(p) : p)));
  };

  const recalcEdges = () => {
    const board = dagBoardRef.current;
    if (!board) return;
    const rect = board.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const byId = new Map(proj.workers.map((w) => [w.id, w]));
    const next: Array<{ d: string; x2: number; y2: number; stroke: string; dashed: boolean }> = [];

    proj.workers.forEach((child) => {
      const childEl = board.querySelector(`[data-dag-id="${child.id}"]`);
      if (!childEl || !child.deps.length) return;
      const cr = childEl.getBoundingClientRect();
      const x2 = cr.left - rect.left + cr.width / 2;
      const y2 = cr.top - rect.top;

      child.deps.forEach((depId) => {
        const parentEl = board.querySelector(`[data-dag-id="${depId}"]`);
        const parent = byId.get(depId);
        if (!parentEl || !parent) return;
        const pr = parentEl.getBoundingClientRect();
        const x1 = pr.left - rect.left + pr.width / 2;
        const y1 = pr.bottom - rect.top;
        const midY = (y1 + y2) / 2;

        let stroke = 'var(--line-mid)';
        let dashed = true;
        if (parent.status === 'gate' || child.status === 'gate') {
          stroke = 'var(--warn)';
          dashed = child.status === 'wait';
        } else if (parent.status === 'done' && child.status === 'done') {
          stroke = 'var(--ok)';
          dashed = false;
        } else if (parent.status === 'done' && child.status === 'run') {
          stroke = 'var(--accent-ink)';
          dashed = false;
        }

        next.push({
          d: `M ${x1.toFixed(1)} ${y1.toFixed(1)} C ${x1.toFixed(1)} ${midY.toFixed(1)}, ${x2.toFixed(1)} ${midY.toFixed(1)}, ${x2.toFixed(1)} ${(y2 - 3).toFixed(1)}`,
          x2,
          y2: y2 - 2,
          stroke,
          dashed,
        });
      });
    });
    setEdges(next);
  };

  useLayoutEffect(() => {
    if (stageTab === 'swarm' && stageOpen && mainView === 'chat') {
      const raf = requestAnimationFrame(recalcEdges);
      return () => cancelAnimationFrame(raf);
    }
  }, [stageTab, stageOpen, stageFull, sideCollapsed, mainView, proj.workers]);

  useEffect(() => {
    const onResize = () => {
      if (stageTab === 'swarm' && stageOpen) requestAnimationFrame(recalcEdges);
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, [stageTab, stageOpen, proj.workers]);

  const switchProject = (targetId: string, targetRepo?: string) => {
    const targetProj = projects.find((p) => p.id === targetId);
    setProjects((prev) =>
      prev.filter((p) => !(p.projectState === 'chat' && p.stream.length === 0 && p.id !== targetId))
    );
    setMainView('chat');
    setMobileSideOpen(false);
    setStageFull(false);
    if (targetRepo) {
      setActiveRepo(targetRepo);
      if (targetRepo !== GLOBAL_SPACE_ID) {
        setExpandedRepos((prev) => ({ ...prev, [targetRepo]: true }));
      }
    }
    setActiveProjId(targetId);
    setSelectedArtId(null);
    setEditingLine(null);
    setActiveMention(null);
    setMentionMenuOpen(false);
    if (targetProj) {
      const hasDeliverable = targetProj.files.length > 0;
      const hasArt = targetProj.artifacts.length > 0;
      if (typeof window !== 'undefined' && window.innerWidth > 1020) {
        if (hasDeliverable) {
          setStageOpen(true);
          setStageTab('review');
        } else if (hasArt) {
          setStageOpen(true);
          setStageTab('artifact');
        } else {
          setStageOpen(false);
        }
      }
    }
  };

  const startNewChat = (repoOverride?: string) => {
    const targetRepo = repoOverride ?? activeRepo;
    setMainView('chat');
    setMobileSideOpen(false);
    setStageFull(false);
    setStageOpen(false);

    const existingEmpty = projects.find(
      (p) => p.repo === targetRepo && p.projectState === 'chat' && p.stream.length === 0
    );
    if (existingEmpty) {
      setActiveRepo(targetRepo);
      setActiveProjId(existingEmpty.id);
      setTimeout(() => composerRef.current?.focus(), 40);
      return;
    }
    const id = 'chat-' + Date.now();
    const fresh: ProjectRun = {
      id,
      slug: '新对话',
      repo: targetRepo,
      projectState: 'chat',
      ambient: 'emerald',
      selectedWorkerId: '',
      activeFileIdx: 0,
      prNumber: null,
      testsLabel: '—',
      testsLog: '',
      artifacts: [],
      workers: [],
      ptyMounted: {},
      ptyLogs: {},
      files: [],
      notes: [],
      stream: [],
    };
    setProjects((prev) => [
      fresh,
      ...prev.filter((p) => !(p.projectState === 'chat' && p.stream.length === 0)),
    ]);
    setActiveRepo(targetRepo);
    if (targetRepo !== GLOBAL_SPACE_ID) {
      setExpandedRepos((prev) => ({ ...prev, [targetRepo]: true }));
    }
    setActiveProjId(id);
    setEditingLine(null);
    setActiveMention(null);
    setMentionMenuOpen(false);
    setDraft('');
    setTimeout(() => composerRef.current?.focus(), 40);
  };

  const addWorkspaceRepo = (rawPath: string) => {
    const cleaned = rawPath.trim().replace(/\/+$/, '');
    if (!cleaned) return;
    const name = cleaned.split('/').pop() || cleaned;
    const id = name.toLowerCase().replace(/[^a-z0-9-_]+/g, '-');
    const existing = repos.find((r) => r.id === id);
    if (existing) {
      setRepoModalOpen(false);
      setNewRepoPath('');
      const first = projects.find((p) => p.repo === existing.id);
      if (first) switchProject(first.id, existing.id);
      else startNewChat(existing.id);
      notify(`已切换到仓库 ${existing.name}`, 'emerald');
      return;
    }
    const palette = ['var(--accent-ink)', 'var(--warn-ink)', 'var(--ok-ink)', 'var(--danger-ink)'];
    setRepos((prev) => [...prev, { id, short: name.charAt(0).toUpperCase(), name, accent: palette[prev.length % palette.length] }]);
    setExpandedRepos((prev) => ({ ...prev, [id]: true }));
    setRepoModalOpen(false);
    setNewRepoPath('');
    startNewChat(id);
    notify(`已挂载本地仓库 ${name}`, 'emerald');
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setCmdOpen((v) => !v);
        setCmdQuery('');
        setCmdIdx(0);
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'n') {
        e.preventDefault();
        startNewChat();
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'b') {
        e.preventDefault();
        setSideCollapsed((v) => !v);
      } else if (e.key === 'Escape') {
        setPopover(null);
        setLauncherOpen(false);
        setCmdOpen(false);
        setRepoModalOpen(false);
        setCreateAgentOpen(false);
        setMobileSideOpen(false);
        setMentionMenuOpen(false);
        setEditingLine(null);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [activeRepo, projects]);

  const shipPR = () => {
    if (proj.prNumber || proj.projectState === 'chat') return;
    const prNum = 43;
    updateProj((p) => ({
      ...p,
      prNumber: prNum,
      projectState: 'shipped',
      stream: [
        ...p.stream,
        {
          id: 'ship-' + Date.now(),
          type: 'auto_summary',
          headline: `已创建 PR #${prNum}`,
          duration: '2s',
          steps: [{ id: 'sh1', actors: ['AGY'], tag: 'PR', summary: `git push & gh pr create -> #${prNum}`, time: 'now' }],
        },
      ],
    }));
    notify(`PR #${prNum} 已创建`, 'emerald');
    setTimeout(() => feedRef.current && (feedRef.current.scrollTop = feedRef.current.scrollHeight), 40);
  };

  const resolveProductDecision = (itemId: string, label: string) => {
    updateProj((p) => ({
      ...p,
      projectState: 'ready',
      ambient: 'emerald',
      testsLabel: '18/18',
      workers: p.workers.map((w) => ({ ...w, status: 'done' })),
      stream: [
        ...p.stream.map((s) => (s.id === itemId && s.type === 'product_decision' ? { ...s, resolved: label } : s)),
        {
          id: 'wres-' + Date.now(),
          type: 'auto_summary',
          headline: `已按「${label}」完成，@reviewer 复审通过`,
          duration: '46s',
          steps: [{ id: 'ws1', actors: ['AGY', 'CDX'], tag: '完成', summary: 'signer 与 retry-q 自主收尾，@reviewer 验收通过', time: 'now' }],
        },
      ],
    }));
    notify(`已按「${label}」继续`, 'emerald');
    setTimeout(() => feedRef.current && (feedRef.current.scrollTop = feedRef.current.scrollHeight), 40);
  };

  const dispatchFeedback = () => {
    if (!pendingNotes.length) return;
    const cnt = pendingNotes.length;
    updateProj((p) => ({
      ...p,
      notes: p.notes.map((n) => ({ ...n, dispatched: true })),
      stream: [
        ...p.stream,
        {
          id: 'fb-' + Date.now(),
          type: 'auto_summary',
          headline: `已按 ${cnt} 条意见修改，@reviewer 复审通过`,
          duration: '24s',
          steps: [{ id: 'fs1', actors: ['AGY', 'CDX'], tag: '闭环', summary: `修改 ${cnt} 处，复审无新问题`, time: 'now' }],
        },
      ],
    }));
    notify(`已按 ${cnt} 条意见修改`, 'emerald');
    setTimeout(() => feedRef.current && (feedRef.current.scrollTop = feedRef.current.scrollHeight), 40);
  };

  const graduateChatToTask = (
    proposalId: string | null,
    suggestedSlug: string,
    targetMode: 'current' | 'new-repo' | 'existing-repo' = 'current',
    existingRepoId?: string
  ) => {
    const slug = suggestedSlug || 'new-task';
    let finalRepo = proj.repo;

    if (targetMode === 'new-repo' || (targetMode === 'current' && proj.repo === GLOBAL_SPACE_ID)) {
      const repoId = slug.toLowerCase().replace(/[^a-z0-9-_]+/g, '-');
      finalRepo = repoId;
      if (!repos.some((r) => r.id === repoId)) {
        const palette = ['var(--accent-ink)', 'var(--warn-ink)', 'var(--ok-ink)', 'var(--danger-ink)'];
        setRepos((prev) => [
          ...prev,
          { id: repoId, short: repoId.charAt(0).toUpperCase(), name: repoId, accent: palette[prev.length % palette.length] },
        ]);
      }
      setActiveRepo(repoId);
    } else if (targetMode === 'existing-repo' && existingRepoId) {
      finalRepo = existingRepoId;
      setActiveRepo(existingRepoId);
    }

    const graduatingId = proj.id;
    setTimeout(() => {
      setProjects((prev) =>
        prev.map((p) =>
          p.id !== graduatingId || p.projectState !== 'running'
            ? p
            : { ...p, projectState: 'ready', testsLabel: '12/12', workers: p.workers.map((w) => ({ ...w, status: 'done' as const })) }
        )
      );
      setSeenSessions((prev) => ({ ...prev, [graduatingId]: false }));
    }, 9000);
    updateProj((p) => ({
      ...p,
      repo: finalRepo,
      slug,
      projectState: 'running',
      selectedWorkerId: 'T2',
      testsLabel: 'running',
      testsLog: 'Running autonomous implementation & @reviewer cross-review...',
      swarmGoal: `搭建 ${slug}`,
      swarmBoard: [
        { id: 'gb1', from: 'coordinator', engine: 'AGY', time: 'now', text: `${finalRepo} 已就绪，开始分工。` },
      ],
      swarmSnapshots: [
        { id: 'gsn1', label: '01 · 骨架初始化', time: 'now', worker: slug, caption: '开始搭建', kind: 'ui' },
      ],
      workers: [
        { id: 'T1', stage: 1, group: '编排', slug: 'plan', engine: 'AGY', branch: 'main', status: 'done', elapsed: '9s', deps: [], add: 0, del: 0 },
        { id: 'T2', stage: 2, group: '实现', slug, engine: 'AGY', branch: `wt/${slug}`, status: 'run', elapsed: '4s', deps: ['T1'], add: 28, del: 0 },
        { id: 'T3', stage: 3, group: '全局验收', slug: '@reviewer', engine: 'CDX', branch: `wt/${slug}-verify`, status: 'wait', elapsed: 'queue', deps: ['T2'], add: 0, del: 0 },
      ],
      files: [
        {
          path: `src-tauri/src/${slug.replace(/-/g, '_')}.rs`,
          short: `${slug.replace(/-/g, '_')}.rs`,
          summary: '正在实现，完成后交给 @reviewer',
          workerId: 'T2',
          add: 28,
          del: 0,
          lines: [
            { ln: 1, kind: 'add', code: `// #${slug} — autonomous execution in progress` },
            { ln: 2, kind: 'add', code: '+ pub struct CoreService { /* ... */ }' },
          ],
        },
      ],
      stream: [
        ...p.stream.map((s) => (s.id === proposalId && s.type === 'plan_proposal' ? { ...s, launched: true } : s)),
        {
          id: 'grad-' + Date.now(),
          type: 'auto_summary',
          headline:
            targetMode === 'new-repo' || p.repo === GLOBAL_SPACE_ID
              ? `${finalRepo} 已创建，开始搭建`
              : `${slug} 开工了`,
          duration: '运行中',
          steps: [
            { id: 'gs1', actors: ['AGY', 'CDX'], tag: 'Swarm', summary: `绑定仓库 ${finalRepo} 并创建隔离分支 wt/${slug}`, time: 'now' },
          ],
        },
      ],
    }));
    setStageOpen(true);
    setStageTab('swarm');
    notify(`已转入 Swarm 并行执行 #${slug}`, 'emerald');
    setTimeout(() => feedRef.current && (feedRef.current.scrollTop = feedRef.current.scrollHeight), 40);
  };

  const sendPrompt = (overrideText?: string) => {
    const clean = (overrideText ?? draft).trim();
    if (!clean) {
      composerRef.current?.focus();
      notify('先说点什么', 'amber');
      return;
    }

    // Slash command: /swarm launches Swarm plugin panel directly!
    if (clean.startsWith('/swarm')) {
      const goal = clean.replace(/^\/swarm\s*/, '').trim() || '启动多代理分工协同';
      setDraft('');
      setMentionMenuOpen(false);
      if (proj.projectState === 'chat') {
        updateProj((p) => ({
          ...p,
          stream: [...p.stream, { id: 'u-' + Date.now(), type: 'user', time: 'now', text: clean }],
        }));
        graduateChatToTask(null, 'swarm-task', proj.repo === GLOBAL_SPACE_ID ? 'new-repo' : 'current');
      } else {
        updateProj((p) => ({
          ...p,
          swarmGoal: goal,
          stream: [
            ...p.stream,
            { id: 'u-' + Date.now(), type: 'user', time: 'now', text: clean },
            {
              id: 'sw-' + Date.now(),
              type: 'auto_summary',
              headline: `已按「${goal}」重新分工`,
              duration: '运行中',
              steps: [{ id: 'sws1', actors: ['AGY', 'CDX'], tag: 'Swarm', summary: '分工已更新', time: 'now' }],
            },
          ],
        }));
        setStageOpen(true);
        setStageTab('swarm');
      }
      return;
    }

    // Check global specialist agent summon (@reviewer, @designer, @architect, @security)
    const detectedGlobal =
      globalAgents.find((a) => activeMention === a.handle || clean.includes(a.handle));

    if (detectedGlobal) {
      const isDesigner = detectedGlobal.handle === '@designer';
      const newArt: LivingArtifact | undefined = isDesigner
        ? {
            id: 'art-des-' + Date.now(),
            title: '全局设计官视觉稿',
            kind: 'ui',
            badge: '设计稿 · HTML',
            version: 'v2',
            source: `<section class="card">\n  <strong>Refined by @designer</strong>\n  <p>${clean}</p>\n</section>`,
          }
        : undefined;

      const replyText =
        detectedGlobal.handle === '@reviewer'
          ? '看完了：没有锁竞争和资源泄漏。建议给对外接口补一条超时测试，其余可以放行。'
          : detectedGlobal.handle === '@designer'
          ? '重出了一版更克制的设计稿，已在右侧打开。'
          : detectedGlobal.handle === '@security'
          ? '安全检查通过：没有发现密钥泄露或注入风险。'
          : '建议把这部分做成可选扩展，核心保持轻量。';

      updateProj((p) => ({
        ...p,
        slug: p.slug === '新对话' ? (clean.length > 14 ? clean.slice(0, 14) + '…' : clean) : p.slug,
        artifacts: newArt ? [newArt, ...p.artifacts] : p.artifacts,
        stream: [
          ...p.stream,
          { id: 'u-' + Date.now(), type: 'user', time: 'now', text: clean, mention: activeMention ?? undefined },
          {
            id: 'ga-' + Date.now(),
            type: 'assistant',
            engine: detectedGlobal.engine,
            author: detectedGlobal.handle,
            badge: detectedGlobal.name,
            time: 'now',
            text: replyText,
            artifactId: newArt?.id,
          },
        ],
      }));
      if (newArt) {
        setSelectedArtId(newArt.id);
        setStageOpen(true);
        setStageTab('artifact');
        setArtViewMode('preview');
      }
      setDraft('');
      setActiveMention(null);
      setMentionMenuOpen(false);
      setTimeout(() => feedRef.current && (feedRef.current.scrollTop = feedRef.current.scrollHeight), 40);
      return;
    }

    // Pure unattached conversation: discuss back-and-forth first, NO premature worktree!
    if (proj.projectState === 'chat') {
      const userTurns = proj.stream.filter((s) => s.type === 'user').length;
      const autoTitle = proj.slug === '新对话' ? (clean.length > 14 ? clean.slice(0, 14) + '…' : clean) : proj.slug;

      if (userTurns === 0) {
        const draftArt: LivingArtifact = {
          id: 'art-chat-' + Date.now(),
          title: '交互设计稿预览',
          kind: 'ui',
          badge: '设计稿 · Live',
          version: 'v1',
          source: `<section class="preview">\n  <strong>${autoTitle}</strong>\n  <p>Live prototype before creating any repo</p>\n</section>`,
        };
        updateProj((p) => ({
          ...p,
          slug: autoTitle,
          artifacts: [draftArt],
          stream: [
            ...p.stream,
            { id: 'u-' + Date.now(), type: 'user', time: 'now', text: clean },
            {
              id: 'a-' + Date.now(),
              type: 'assistant',
              engine: leadEngine,
              time: 'now',
              text: '先画了一版设计稿，在右侧。想先细化哪一块？',
              artifactId: draftArt.id,
            },
          ],
        }));
        setSelectedArtId(draftArt.id);
        setStageOpen(true);
        setStageTab('artifact');
        setArtViewMode('preview');
      } else {
        updateProj((p) => ({
          ...p,
          slug: autoTitle,
          stream: [
            ...p.stream,
            { id: 'u-' + Date.now(), type: 'user', time: 'now', text: clean },
            {
              id: 'a-' + Date.now(),
              type: 'assistant',
              engine: leadEngine,
              time: 'now',
              text: '方向清楚了，随时可以开工。',
            },
            {
              id: 'prop-' + Date.now(),
              type: 'plan_proposal',
              title: '开工吗？',
              summary: '分工并行实现，完成后由 @reviewer 复审。',
              suggestedSlug: 'rate-limit',
              launched: false,
            },
          ],
        }));
      }
      setDraft('');
      setMentionMenuOpen(false);
      setTimeout(() => feedRef.current && (feedRef.current.scrollTop = feedRef.current.scrollHeight), 40);
      return;
    }

    const prefix = activeMention ? `[${activeMention}] ` : '';
    updateProj((p) => ({
      ...p,
      stream: [
        ...p.stream,
        { id: 'u-' + Date.now(), type: 'user', time: 'now', text: `${prefix}${clean}` },
        {
          id: 'as-' + Date.now(),
          type: 'auto_summary',
          headline: activeMention ? `${activeMention} 正在处理` : '智能体正在处理…',
          duration: '运行中',
          steps: [{ id: 's-' + Date.now(), actors: [leadEngine, leadEngine === 'CDX' ? 'AGY' : 'CDX'], tag: '进行中', summary: '完成后通知你', time: 'now' }],
        },
      ],
    }));
    setDraft('');
    setActiveMention(null);
    setMentionMenuOpen(false);
    setTimeout(() => feedRef.current && (feedRef.current.scrollTop = feedRef.current.scrollHeight), 40);
  };

  const fanOutWorker = () => {
    if (proj.projectState === 'chat') {
      graduateChatToTask(null, 'new-task');
      return;
    }
    const num = proj.workers.length + 1;
    const id = `T${num}`;
    const eng: EngineId = num % 2 === 0 ? 'CDX' : 'AGY';
    updateProj((p) => {
      const s1 = p.workers.find((w) => w.stage === 1)?.id ?? 'T1';
      const nextW = p.workers.map((w) => (w.stage === 3 ? { ...w, deps: [...w.deps, id] } : w));
      nextW.push({
        id,
        stage: 2,
        group: '扩展任务',
        slug: `worker-${num}`,
        engine: eng,
        branch: `wt/w-${num}`,
        status: 'run',
        elapsed: '1s',
        deps: [s1],
        add: 0,
        del: 0,
      });
      return { ...p, selectedWorkerId: id, workers: nextW };
    });
    setStageOpen(true);
    setStageTab('swarm');
    notify('已加入一个智能体', 'emerald');
  };

  const runPty = (cmd: string) => {
    const clean = cmd.trim();
    if (!clean || !selectedWorker) return;
    const wid = selectedWorker.id;
    updateProj((p) => {
      const existing = p.ptyLogs[wid] ?? [`$ git status -sb`, `## ${selectedWorker.branch}`];
      if (clean === 'clear') return { ...p, ptyLogs: { ...p.ptyLogs, [wid]: [] } };
      const out =
        clean === 'git status'
          ? [`On branch ${selectedWorker.branch}`, `Changes: +${selectedWorker.add} -${selectedWorker.del}`]
          : clean.startsWith('cargo test')
          ? ['42 passed; 0 failed (1.6s)']
          : [`[${selectedWorker.branch}] exit 0`];
      return { ...p, ptyLogs: { ...p.ptyLogs, [wid]: [...existing, `$ ${clean}`, ...out] } };
    });
    setPtyCmd('');
  };

  const commands = useMemo(() => {
    const base = [
      { label: '展开 / 收拢左侧边栏', hint: '⌘B', run: () => { setCmdOpen(false); setSideCollapsed((v) => !v); } },
      { label: '新对话', hint: '⌘N', run: () => { setCmdOpen(false); startNewChat(GLOBAL_SPACE_ID); } },
      { label: '在当前空间新开对话', hint: '⌘N', run: () => { setCmdOpen(false); startNewChat(); } },
      { label: '智能体', hint: '', run: () => { setCmdOpen(false); setMainView('agents'); } },
      { label: '扩展', hint: '', run: () => { setCmdOpen(false); setMainView('extensions'); } },
      { label: '设置', hint: '', run: () => { setCmdOpen(false); setMainView('settings'); } },
      { label: '打开浏览器', hint: '', run: () => { setCmdOpen(false); openRightTab('browser'); } },
      { label: '打开边聊', hint: '', run: () => { setCmdOpen(false); openRightTab('sidechat'); } },
      { label: '打开 iOS 模拟器', hint: '', run: () => { setCmdOpen(false); openRightTab('ios'); } },
      { label: '打开画板', hint: '', run: () => { setCmdOpen(false); openRightTab('canvas'); } },
      { label: '打开 Swarm', hint: '', run: () => { setCmdOpen(false); openRightTab('swarm'); } },
      ...projects.map((p) => ({
        label: p.projectState === 'chat' ? `切换对话：${p.slug}` : `切换任务：#${p.slug}`,
        hint: p.repo === GLOBAL_SPACE_ID ? '自由空间' : p.repo,
        run: () => { setCmdOpen(false); switchProject(p.id, p.repo); },
      })),
    ];
    const q = cmdQuery.trim().toLowerCase();
    return q ? base.filter((c) => c.label.toLowerCase().includes(q) || c.hint.toLowerCase().includes(q)) : base;
  }, [cmdQuery, projects, proj]);

  const stages = useMemo(
    () => ([1, 2, 3] as const).map((s) => ({ stage: s, nodes: proj.workers.filter((w) => w.stage === s) })).filter((g) => g.nodes.length),
    [proj.workers]
  );

  const activeFile = proj.files[proj.activeFileIdx] ?? proj.files[0];
  const activeArtifact: LivingArtifact | undefined = proj.artifacts.find((a) => a.id === selectedArtId) ?? proj.artifacts[0];
  const activePlugin = useMemo(() => plugins.find((pl) => pl.id === activePluginId), [plugins, activePluginId]);

  const isNarrow = typeof window !== 'undefined' && window.innerWidth <= 1020;
  const appGridClass = [
    'app-grid',
    sideCollapsed ? 'side-collapsed' : '',
    mainView !== 'chat' ? 'market-mode' : !stageOpen ? 'stage-closed' : stageFull ? 'stage-full' : '',
  ]
    .filter(Boolean)
    .join(' ');

  const createGlobalAgent = (e: React.FormEvent) => {
    e.preventDefault();
    const raw = newAgentHandle.trim().replace(/^@+/, '').toLowerCase().replace(/\s+/g, '-') || 'custom-agent';
    const handle = `@${raw}`;
    const name = newAgentName.trim() || `${raw} 专家`;
    const instructions = newAgentRules.trim() || '遵循当前项目约定与最小改动原则，输出清晰简洁的结论。';
    const created: GlobalAgent = {
      id: 'agent-' + Date.now(),
      handle,
      name,
      engine: newAgentEngine,
      role: instructions.length > 34 ? instructions.slice(0, 34) + '…' : instructions,
      instructions,
      autoTrigger: newAgentHook || null,
      skills: newAgentSkills,
      memoryScope: newAgentMemScope,
      memoryProjects: 'all',
      memoryItems: [],
    };
    setGlobalAgents((prev) => [created, ...prev]);
    setCreateAgentOpen(false);
    setNewAgentHandle('');
    setNewAgentName('');
    setNewAgentRules('');
    setNewAgentHook('');
    notify(`已创建 ${handle}`, 'emerald');
  };

  const projectStateBadge = (() => {
    const repoName = proj.repo === GLOBAL_SPACE_ID ? '自由空间' : repos.find((r) => r.id === proj.repo)?.name ?? proj.repo;
    const st =
      proj.projectState === 'chat'
        ? { strong: false, label: repoName }
        : proj.projectState === 'decision'
        ? { strong: true, label: '等你决定' }
        : proj.projectState === 'shipped'
        ? { strong: false, label: `PR #${proj.prNumber}` }
        : proj.projectState === 'running'
        ? { strong: false, label: '进行中' }
        : { strong: false, label: '待验收' };
    if (proj.projectState === 'decision')
      return (
        <span className="decide-chip">
          <MessageCircleQuestion size={14} strokeWidth={1.8} trigger="none" />
          需要你决定
        </span>
      );
    return <span className={`head-status ${st.strong ? 'strong' : ''}`}>{st.label}</span>;
  })();

  useEffect(() => {
    setSeenSessions((prev) => (prev[proj.id] === false ? { ...prev, [proj.id]: true } : prev));
  }, [proj.id]);

  const openArtifact = (id: string) => {
    setSelectedArtId(id);
    setStageOpen(true);
    setStageTab('artifact');
  };
  const MEM_SCOPE_LABEL: Record<MemoryScope, string> = { off: '关闭', project: '项目内', global: '跨项目' };
  const setAgentMemory = (agentId: string, patch: { memoryScope?: MemoryScope; memoryProjects?: 'all' | string[] }) =>
    setGlobalAgents((prev) => prev.map((x) => (x.id === agentId ? { ...x, ...patch } : x)));
  const toggleAgentMemProject = (agentId: string, repoId: string) =>
    setGlobalAgents((prev) =>
      prev.map((x) => {
        if (x.id !== agentId) return x;
        const cur = x.memoryProjects === 'all' ? [] : x.memoryProjects;
        const next = cur.includes(repoId) ? cur.filter((r) => r !== repoId) : [...cur, repoId];
        return { ...x, memoryProjects: next.length === 0 ? 'all' : next };
      })
    );
  const toggleFirewall = (repoId: string) => {
    const r = repos.find((x) => x.id === repoId);
    setRepos((prev) => prev.map((x) => (x.id === repoId ? { ...x, firewall: !x.firewall } : x)));
    notify(r?.firewall ? `${r.name} 已解除隔离` : `${r?.name} 的内容不会再被带出`, 'emerald');
  };
  const forgetMemory = (agentId: string, memId: string) =>
    setGlobalAgents((prev) => prev.map((x) => (x.id === agentId ? { ...x, memoryItems: x.memoryItems.filter((m) => m.id !== memId) } : x)));
  const updateStreamItem = (itemId: string, patch: Record<string, unknown>) =>
    setProjects((prev) =>
      prev.map((p) => (p.id !== proj.id ? p : { ...p, stream: p.stream.map((it) => (it.id === itemId ? ({ ...it, ...patch } as StreamItem) : it)) }))
    );

  type DecisionItem = Extract<StreamItem, { type: 'product_decision' }>;
  type ProposalItem = Extract<StreamItem, { type: 'plan_proposal' }>;
  const pendingDecision = proj.stream.find((i): i is DecisionItem => i.type === 'product_decision' && !i.resolved);
  const pendingProposal = pendingDecision
    ? undefined
    : proj.stream.find((i): i is ProposalItem => i.type === 'plan_proposal' && !i.launched);

  return (
    <div
      className="keel-shell"
      data-theme={theme}
      style={{ colorScheme: theme === 'geist' ? 'light' : 'dark' }}
      onClick={() => {
        if (popover) setPopover(null);
        if (launcherOpen) setLauncherOpen(false);
        if (mentionMenuOpen) setMentionMenuOpen(false);
        if (agentMenuOpen) setAgentMenuOpen(false);
        if (projMenu) setProjMenu(null);
        if (decisionMenuOpen) setDecisionMenuOpen(false);
      }}
    >
      {(mobileSideOpen || (stageOpen && isNarrow && mainView === 'chat')) && (
        <div
          className="drawer-backdrop"
          onClick={() => {
            setMobileSideOpen(false);
            if (isNarrow) setStageOpen(false);
          }}
        />
      )}

      {(() => {
        const pending = projects.filter((p) => p.projectState === 'decision' && !(mainView === 'chat' && p.id === proj.id));
        if (pending.length === 0) return null;
        const go = (p: ProjectRun) => {
          setDecisionMenuOpen(false);
          setMainView('chat');
          setExpandedRepos((prev) => ({ ...prev, [p.repo]: true }));
          switchProject(p.id, p.repo);
        };
        return (
          <div className="decide-float" onClick={(e) => e.stopPropagation()}>
            <button
              className="decide-pill"
              aria-haspopup={pending.length > 1 ? 'menu' : undefined}
              onClick={() => (pending.length === 1 ? go(pending[0]) : setDecisionMenuOpen((v) => !v))}
            >
              <MessageCircleQuestion size={16} strokeWidth={1.8} trigger="none" />
              <span>{pending.length === 1 ? pending[0].slug : `${pending.length} 个项目`}</span>
              <span className="decide-pill-cta">需要你决定</span>
            </button>
            {decisionMenuOpen && pending.length > 1 && (
              <div className="menu decide-menu">
                {pending.map((p) => (
                  <button key={p.id} className="menu-row" onClick={() => go(p)}>
                    <MessageCircleQuestion size={16} strokeWidth={1.8} color="var(--warn-ink)" trigger="none" />
                    <span className="menu-label"><span className="menu-title">{p.slug}</span></span>
                  </button>
                ))}
              </div>
            )}
          </div>
        );
      })()}

      {projMenu && (() => {
        const r = repos.find((x) => x.id === projMenu.repoId);
        if (!r) return null;
        return (
          <div className="menu ctx-menu" style={{ left: Math.min(projMenu.x, window.innerWidth - 280), top: Math.min(projMenu.y, window.innerHeight - 180) }} onClick={(e) => e.stopPropagation()}>
            <div className="menu-head"><span>{r.name}</span></div>
            <button className="menu-row" onClick={() => { setProjMenu(null); startNewChat(r.id); }}>
              <SquarePen size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
              <span className="menu-label"><span className="menu-title">在此新开对话</span></span>
            </button>
            <div className="menu-sep" />
            <button className="menu-row" role="switch" aria-checked={Boolean(r.firewall)} onClick={() => toggleFirewall(r.id)}>
              <Lock size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
              <span className="menu-label">
                <span className="menu-title" title="开启后，智能体不会把这个项目的内容记到其他项目">记忆隔离</span>
              </span>
              <span className={`switch ${r.firewall ? 'on' : ''}`} aria-hidden="true"><span /></span>
            </button>
          </div>
        );
      })()}

      <div className={appGridClass}>
        {/* 1. Unified Persistent Collapsible Left Sidebar (236px Expanded <-> 52px Slim Rail) */}
        <aside className={`side-island ${sideCollapsed ? 'collapsed' : ''} ${!mobileSideOpen ? 'mobile-hidden' : ''}`} aria-label="空间与导航">
          {sideCollapsed ? (
            <>
              <div className="rail-stack">
                <button className="rail-btn" title="展开左侧边栏 (⌘B)" onClick={() => setSideCollapsed(false)}>
                  <PanelLeftOpen size={16} strokeWidth={1.6} />
                </button>
                <button className="rail-btn" title="新开对话 (⌘N)" onClick={() => startNewChat(GLOBAL_SPACE_ID)}>
                  <SquarePen size={16} strokeWidth={1.6} />
                </button>
                <div className="rail-divider" />
                <button
                  className={`rail-btn squircle ${mainView === 'chat' && activeRepo === GLOBAL_SPACE_ID ? 'active' : ''}`}
                  title="自由空间（无仓库归属）"
                  onClick={() => {
                    setMainView('chat');
                    const first = projects.find((p) => p.repo === GLOBAL_SPACE_ID);
                    if (first) switchProject(first.id, GLOBAL_SPACE_ID);
                    else startNewChat(GLOBAL_SPACE_ID);
                  }}
                >
                  <Home size={16} strokeWidth={1.6} color={mainView === 'chat' && activeRepo === GLOBAL_SPACE_ID ? 'var(--ink-primary)' : undefined} trigger="none" />
                </button>
                <div className="rail-repos-scroll">
                  {repos.map((r) => (
                    <button
                      key={r.id}
                      className={`rail-btn squircle ${mainView === 'chat' && activeRepo === r.id ? 'active' : ''}`}
                      title={`项目：${r.name}`}
                      onClick={() => {
                        setMainView('chat');
                        const first = projects.find((p) => p.repo === r.id);
                        if (first) switchProject(first.id, r.id);
                        else startNewChat(r.id);
                      }}
                    >
                      <span style={{ color: mainView === 'chat' && activeRepo === r.id ? r.accent : undefined }}>{r.short}</span>
                    </button>
                  ))}
                  <button className="rail-btn" title="添加本地项目" onClick={() => setRepoModalOpen(true)}>
                    <FolderPlus size={16} strokeWidth={1.6} />
                  </button>
                </div>
              </div>

              <div className="rail-stack">
                <button
                  className={`rail-btn ${mainView === 'agents' ? 'active' : ''}`}
                  title="智能体"
                  onClick={() => setMainView((v) => (v === 'agents' ? 'chat' : 'agents'))}
                >
                  <Bot size={16} strokeWidth={1.6} />
                </button>
                <button
                  className={`rail-btn ${mainView === 'extensions' ? 'active' : ''}`}
                  title="扩展"
                  onClick={() => setMainView((v) => (v === 'extensions' ? 'chat' : 'extensions'))}
                >
                  <Blocks size={16} strokeWidth={1.6} />
                </button>
                <button
                  className={`rail-btn ${mainView === 'settings' ? 'active' : ''}`}
                  title="设置"
                  onClick={() => setMainView((v) => (v === 'settings' ? 'chat' : 'settings'))}
                >
                  <Sliders size={16} strokeWidth={1.6} />
                </button>
                <button className="rail-btn" title="命令面板 (⌘K)" onClick={() => setCmdOpen(true)}>
                  <Search size={16} strokeWidth={1.6} />
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="side-head">
                <span className="brand-mark">
                  <KeelMark size={20} />
                  <span>Keel</span>
                </span>
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 2 }}>
                  <button className="icon-btn" title="搜索 (⌘K)" onClick={() => setCmdOpen(true)}>
                    <Search size={16} strokeWidth={1.6} trigger="none" />
                  </button>
                  <button className="icon-btn hide-sm" title="收拢侧栏 (⌘B)" onClick={() => setSideCollapsed(true)}>
                    <PanelLeftClose size={16} strokeWidth={1.6} trigger="none" />
                  </button>
                </span>
              </div>

              <div className="side-compose-wrap">
                <button className="nav-row" onClick={() => startNewChat(GLOBAL_SPACE_ID)}>
                  <SquarePen size={16} strokeWidth={1.6} trigger="none" />
                  <span className="nav-label">新对话</span>
                  <kbd className="kbd">⌘N</kbd>
                </button>
              </div>

              <div className="side-scroll">
                {/* Unattached / Global Scratchpad Threads */}
                {globalChats.length > 0 && (
                  <>
                    <div className="side-section-head">
                      <span>自由空间</span>
                    </div>
                    {globalChats.map((p) => {
                      const isAct = mainView === 'chat' && p.id === proj.id;
                      return (
                        <button key={p.id} className={`ch-row ${isAct ? 'active' : ''}`} onClick={() => switchProject(p.id, GLOBAL_SPACE_ID)}>
                          <span className="ch-left">
                            <span className="ch-slug">{p.slug}</span>
                          </span>
                        </button>
                      );
                    })}
                  </>
                )}

                {/* Scalable Vertical Project Tree (Supports 20+ Repositories Cleanly) */}
                <div className="side-section-head" style={{ marginTop: 4 }}>
                  <span>项目</span>
                  <button
                    className="ic-btn"
                    style={{ height: 22, minWidth: 22, padding: 0 }}
                    title="添加本地项目目录"
                    onClick={() => setRepoModalOpen(true)}
                  >
                    <FolderPlus size={14} strokeWidth={1.6} />
                  </button>
                </div>

                {repos.map((r) => {
                  const items = projects.filter((p) => p.repo === r.id);
                  const isExp = Boolean(expandedRepos[r.id]);
                  const hasDecision = items.some((p) => p.projectState === 'decision');
                  const hasRunning = items.some((p) => p.projectState === 'running');
                  const hasUnreadDone = items.some((p) => p.projectState === 'ready' && seenSessions[p.id] === false && p.id !== proj.id);
                  return (
                    <div className="proj-group" key={r.id}>
                      <div
                        className={`proj-head-row ${activeRepo === r.id ? 'active' : ''}`}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          setProjMenu({ repoId: r.id, x: e.clientX + 2, y: e.clientY + 6 });
                        }}
                      >
                        <button
                          className="proj-head-left"
                          onClick={() => setExpandedRepos((prev) => ({ ...prev, [r.id]: !prev[r.id] }))}
                        >
                          {isExp ? (
                            <FolderOpen size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                          ) : (
                            <Folder size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                          )}
                          <SessionTitle
                            className="ch-slug"
                            state={!isExp && hasRunning ? 'running' : 'idle'}
                            unread={!isExp && (hasDecision || hasUnreadDone)}
                          >
                            {r.name}
                          </SessionTitle>
                          {r.firewall && (
                            <span className="fw-mark" title="记忆已隔离">
                              <Lock size={12} strokeWidth={1.6} trigger="none" />
                            </span>
                          )}
                        </button>
                        {!isExp && (hasDecision || hasRunning) && (
                          <span className="row-status">{hasDecision ? <DecisionIcon /> : <RunningIcon />}</span>
                        )}
                        <div className="row-actions">
                          <button
                            className="proj-add-chat"
                            title="项目设置"
                            onClick={(e) => {
                              e.stopPropagation();
                              const rc = (e.currentTarget as HTMLElement).getBoundingClientRect();
                              setProjMenu({ repoId: r.id, x: rc.left, y: rc.bottom + 4 });
                            }}
                          >
                            <MoreHorizontal size={14} strokeWidth={1.6} trigger="none" />
                          </button>
                          <button
                            className="proj-add-chat"
                            title={`在 ${r.name} 新开对话`}
                            onClick={(e) => {
                              e.stopPropagation();
                              startNewChat(r.id);
                            }}
                          >
                            <SquarePen size={14} strokeWidth={1.6} trigger="none" />
                          </button>
                        </div>
                      </div>

                      {isExp && (
                        <div className="proj-children">
                          {items.length === 0 ? (
                            <button
                              className="ch-row"
                              style={{ height: 32, fontSize: 12, color: 'var(--ink-muted)' }}
                              onClick={() => startNewChat(r.id)}
                            >
                              <span className="ch-left">
                                <Plus size={14} strokeWidth={1.6} trigger="none" />
                                <span>开启首条对话</span>
                              </span>
                            </button>
                          ) : (
                            items.map((p) => {
                              const isAct = mainView === 'chat' && p.id === proj.id;
                              return (
                                <button key={p.id} className={`ch-row ${isAct ? 'active' : ''}`} onClick={() => switchProject(p.id, r.id)}>
                                  <span className="ch-left">
                                    <SessionTitle
                                      className="ch-slug"
                                      state={p.projectState}
                                      unread={p.projectState === 'decision' || (p.projectState === 'ready' && seenSessions[p.id] === false && !isAct)}
                                    >
                                      {p.slug}
                                    </SessionTitle>
                                  </span>
                                  {p.projectState === 'shipped' && <span className="row-meta">#{p.prNumber}</span>}
                                  {p.projectState === 'running' && <RunningIcon />}
                                  {p.projectState === 'decision' && <DecisionIcon />}
                                </button>
                              );
                            })
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>

              <div className="side-foot">
                <button
                  className={`nav-row ${mainView === 'agents' ? 'active' : ''}`}
                  onClick={() => { setMainView((v) => (v === 'agents' ? 'chat' : 'agents')); setMobileSideOpen(false); }}
                >
                  <Bot size={16} strokeWidth={1.6} trigger="none" />
                  <span className="nav-label">智能体</span>
                </button>
                <button
                  className={`nav-row ${mainView === 'extensions' ? 'active' : ''}`}
                  onClick={() => { setMainView((v) => (v === 'extensions' ? 'chat' : 'extensions')); setMobileSideOpen(false); }}
                >
                  <Blocks size={16} strokeWidth={1.6} trigger="none" />
                  <span className="nav-label">扩展</span>
                </button>
                <button
                  className={`nav-row ${mainView === 'settings' ? 'active' : ''}`}
                  onClick={() => { setMainView((v) => (v === 'settings' ? 'chat' : 'settings')); setMobileSideOpen(false); }}
                >
                  <Sliders size={16} strokeWidth={1.6} trigger="none" />
                  <span className="nav-label">设置</span>
                </button>
              </div>
            </>
          )}
        </aside>

        {/* 2. Main Content: Global Agents Studio | Settings | Extensions Registry | Conversation + Pluggable Stage */}
        {mainView === 'agents' ? (
          <section className="island" aria-label="全局共享智能体">
            <div className="ambient-wash emerald" aria-hidden="true" />
            <header className="island-head">
              <div className="head-left">
                <button className="ic-btn mobile-nav-btn" aria-label="打开菜单" onClick={() => setMobileSideOpen(true)}>
                  <Menu size={16} strokeWidth={1.6} />
                </button>
                <Bot size={18} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                <h1 className="head-title">全局智能体</h1>
                <span className="tag mono">{globalAgents.length}</span>
              </div>
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <button className="pill-btn emerald" style={{ height: 30 }} onClick={() => setCreateAgentOpen(true)}>
                  <Plus size={14} strokeWidth={1.6} />
                  <span>新建智能体</span>
                </button>
                <button className="ic-btn soft" onClick={() => setMainView('chat')}>
                  <X size={15} strokeWidth={1.6} />
                </button>
              </div>
            </header>

            <div className="market-scroll" key={mainView}>
              <div className="market-inner">
                <div style={{ fontSize: 12.5, color: 'var(--ink-secondary)', lineHeight: 1.55 }}>
                </div>

                <div className="market-grid">
                  {globalAgents.map((ag) => (
                    <div className="ext-card" key={ag.id}>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                        <div className="ext-head">
                          <div style={{ display: 'flex', alignItems: 'center', gap: 10, minWidth: 0, flex: 1 }}>
                            <AgentAvatar engine={ag.engine} size="md" />
                            <div style={{ minWidth: 0, flex: 1 }}>
                              <div style={{ display: 'flex', alignItems: 'baseline', flexWrap: 'wrap', columnGap: 6, rowGap: 0 }}>
                                <span style={{ fontSize: 14, fontWeight: 600, color: 'var(--ink-primary)', whiteSpace: 'nowrap' }}>{ag.handle}</span>
                                <span style={{ fontSize: 12, color: 'var(--ink-secondary)', whiteSpace: 'nowrap' }}>{ag.name}</span>
                              </div>
                              <div style={{ fontSize: 12, color: 'var(--ink-muted)', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' }}>
                                由 {ENGINES[ag.engine]?.name ?? ag.engine} 驱动
                              </div>
                            </div>
                          </div>
                        </div>

                        <div className="agent-rules-box">{ag.instructions}</div>

                        <div className="agent-skill-pills">
                          {ag.skills.map((sk) => (
                            <span className="tag" key={sk}>{sk}</span>
                          ))}
                        </div>

                        {/* Memory: scope ladder (off / project / global) + project picker + inspectable list */}
                        <div className="mem-block">
                          <div className="mem-head">
                            <span className="mem-label">
                              <Brain size={14} strokeWidth={1.6} trigger="none" />
                              记忆
                            </span>
                            <div className="seg" role="radiogroup" aria-label={`${ag.handle} 记忆范围`}>
                              {(['off', 'project', 'global'] as const).map((v) => (
                                <button
                                  key={v}
                                  role="radio"
                                  aria-checked={ag.memoryScope === v}
                                  className={`seg-btn ${ag.memoryScope === v ? 'on' : ''}`}
                                  onClick={() => setAgentMemory(ag.id, { memoryScope: v })}
                                >
                                  {MEM_SCOPE_LABEL[v]}
                                </button>
                              ))}
                            </div>
                          </div>

                          
                          {ag.memoryScope === 'global' && (
                            <div className="mem-projects">
                              <button
                                className={`chip ${ag.memoryProjects === 'all' ? 'on' : ''}`}
                                onClick={() => setAgentMemory(ag.id, { memoryProjects: 'all' })}
                              >
                                全部项目
                              </button>
                              {repos.map((r) => {
                                const on = ag.memoryProjects !== 'all' && ag.memoryProjects.includes(r.id);
                                return (
                                  <button
                                    key={r.id}
                                    className={`chip ${on ? 'on' : ''} ${r.firewall ? 'locked' : ''}`}
                                    disabled={r.firewall}
                                    title={r.firewall ? `${r.name} 已开启记忆防火墙` : undefined}
                                    onClick={() => toggleAgentMemProject(ag.id, r.id)}
                                  >
                                    {r.firewall && <Lock size={12} strokeWidth={1.6} trigger="none" />}
                                    {r.name}
                                  </button>
                                );
                              })}
                            </div>
                          )}

                        </div>
                      </div>

                      <div className="ext-foot">
                        <span />
                        <button
                          className="pill-btn ghost"
                          style={{ height: 27, padding: '0 11px' }}
                          onClick={() => {
                            setMainView('chat');
                            setActiveMention(ag.handle);
                            setTimeout(() => composerRef.current?.focus(), 40);
                          }}
                        >
                          <AtSign size={14} strokeWidth={1.6} />
                          <span>去对话召唤</span>
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          </section>
        ) : mainView === 'settings' ? (
          <section className="island" aria-label="设置">
            <div className="ambient-wash emerald" aria-hidden="true" />
            <header className="island-head">
              <div className="head-left">
                <button className="ic-btn mobile-nav-btn" aria-label="打开菜单" onClick={() => setMobileSideOpen(true)}>
                  <Menu size={16} strokeWidth={1.6} />
                </button>
                <Sliders size={16} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                <h1 className="head-title">设置</h1>
              </div>
              <button className="ic-btn soft" onClick={() => setMainView('chat')}>
                <X size={15} strokeWidth={1.6} />
                <span>返回</span>
              </button>
            </header>

            <div className="market-scroll" key={mainView}>
              <div className="market-inner" style={{ maxWidth: 740 }}>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                  <div style={{ fontSize: 13.5, fontWeight: 600, color: 'var(--ink-primary)' }}>外观与色彩系统</div>
                  <div className="market-grid" style={{ gridTemplateColumns: 'repeat(auto-fill, minmax(210px, 1fr))' }}>
                    {THEMES.map((t) => (
                      <button
                        key={t.id}
                        className="ext-card"
                        style={{
                          boxShadow: theme === t.id ? 'inset 0 0 0 1.5px var(--accent-border)' : undefined,
                          background: theme === t.id ? 'var(--bg-card-active)' : undefined,
                        }}
                        onClick={() => {
                          setTheme(t.id);
                          notify(`已切换至 ${t.name}`, 'emerald');
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', width: '100%' }}>
                          <span className="swatch-pair">
                            <span className="swatch-dot" style={{ background: t.bg, width: 16, height: 16 }} />
                            <span className="swatch-dot" style={{ background: t.accent, width: 16, height: 16 }} />
                          </span>
                          {theme === t.id && <span className="tag emerald">当前</span>}
                        </div>
                        <div style={{ marginTop: 4 }}>
                          <div style={{ fontSize: 13.5, fontWeight: 600, color: 'var(--ink-primary)' }}>{t.name}</div>
                          <div style={{ fontSize: 12, color: 'var(--ink-muted)' }}>{t.sub}</div>
                        </div>
                      </button>
                    ))}
                  </div>
                </div>

                <div style={{ display: 'flex', flexDirection: 'column', gap: 10, paddingTop: 6 }}>
                  <div style={{ fontSize: 13.5, fontWeight: 600, color: 'var(--ink-primary)' }}>偏好</div>
                  <div className="ext-card" style={{ gap: 14 }}>
                    <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                      <div>
                        <div style={{ fontSize: 13, fontWeight: 600 }}>默认外部编辑器</div>
                        
                      </div>
                      <div className="art-seg">
                        {(['Zed', 'Cursor', 'VS Code'] as const).map((ed) => (
                          <button
                            key={ed}
                            className={`art-tab-btn ${defaultEditor === ed ? 'active' : ''}`}
                            onClick={() => setDefaultEditor(ed)}
                          >
                            {ed}
                          </button>
                        ))}
                      </div>
                    </div>

                    <div style={{ height: 1, background: 'var(--line-soft)' }} />

                    <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                      <div>
                        <div style={{ fontSize: 13, fontWeight: 600 }}>内部契约与 SPEC 静默自治</div>
                        
                      </div>
                      <button
                        className={`pill-btn ${autoInternalAlign ? 'emerald' : 'ghost'}`}
                        style={{ height: 27, padding: '0 12px' }}
                        onClick={() => setAutoInternalAlign((v) => !v)}
                      >
                        {autoInternalAlign ? '已开启' : '已关闭'}
                      </button>
                    </div>

                    <div style={{ height: 1, background: 'var(--line-soft)' }} />

                    <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
                      <div>
                        <div style={{ fontSize: 13, fontWeight: 600 }}>已接入的智能体</div>
                        
                      </div>
                      <span className="logo-stack">
                        {ENGINE_ORDER.filter((k) => ENGINES[k].installed).map((k) => (
                          <span className="logo-stack-item" key={k} title={ENGINES[k].name}>
                            <EngineLogo engine={k} size={12} />
                          </span>
                        ))}
                      </span>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </section>
        ) : mainView === 'extensions' ? (
          <section className="island" aria-label="扩展与插件">
            <div className="ambient-wash emerald" aria-hidden="true" />
            <header className="island-head">
              <div className="head-left">
                <button className="ic-btn mobile-nav-btn" aria-label="打开菜单" onClick={() => setMobileSideOpen(true)}>
                  <Menu size={16} strokeWidth={1.6} />
                </button>
                <Blocks size={18} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                <h1 className="head-title">扩展</h1>
                <div className="art-seg" style={{ marginLeft: 6 }}>
                  <button className={`art-tab-btn ${marketScope === 'browse' ? 'active' : ''}`} onClick={() => setMarketScope('browse')}>
                    <span>探索</span>
                  </button>
                  <button className={`art-tab-btn ${marketScope === 'installed' ? 'active' : ''}`} onClick={() => setMarketScope('installed')}>
                    <span>已安装</span>
                    <span className="mono" style={{ color: 'var(--accent-ink)', fontSize: 11 }}>
                      {plugins.filter((p) => p.installed).length}
                    </span>
                  </button>
                </div>
              </div>
              <button className="ic-btn soft" onClick={() => setMainView('chat')}>
                <X size={15} strokeWidth={1.6} />
                <span>返回</span>
              </button>
            </header>

          <div className="market-scroll" key={mainView}>
            <div className="market-inner">
              <div className="market-toolbar">
                <div className="file-pill-row">
                  {(['全部', 'MCP', 'Skill', '连接器', 'ADE 扩展'] as const).map((cat) => (
                    <button
                      key={cat}
                      className={`file-pill ${marketCat === cat ? 'active' : ''}`}
                      style={{ fontFamily: 'var(--font-sans)' }}
                      onClick={() => setMarketCat(cat)}
                    >
                      {cat}
                    </button>
                  ))}
                </div>
                <div className="market-search">
                  <Search size={14} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                  <input
                    value={marketQuery}
                    onChange={(e) => setMarketQuery(e.target.value)}
                    placeholder="搜索"
                  />
                </div>
              </div>

              <div className="market-grid">
                {filteredPlugins.map((pl) => {
                  const isConnector = pl.category === '连接器';
                  const catIcon =
                    pl.id === 'claude-code-acp' ? (
                      <VendorLogo vendor="claudecode" size={18} />
                    ) : pl.id === 'figma-connector' ? (
                      <VendorLogo vendor="figma" size={16} />
                    ) : pl.id === 'github-mcp' ? (
                      <VendorLogo vendor="github" size={16} color="var(--ink-primary)" />
                    ) : pl.category === 'MCP' ? (
                      <Plug size={16} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />
                    ) : pl.category === 'Skill' ? (
                      <BookOpen size={16} strokeWidth={1.6} color="var(--warn-ink)" trigger="none" />
                    ) : pl.category === '连接器' ? (
                      <Link size={16} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                    ) : (
                      <Blocks size={16} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                    );

                  return (
                    <div className="ext-card" key={pl.id}>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                        <div className="ext-head">
                          <div style={{ display: 'flex', alignItems: 'center', gap: 10, minWidth: 0 }}>
                            <span className="ext-tile">{catIcon}</span>
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 13.5, fontWeight: 600, color: 'var(--ink-primary)' }}>{pl.name}</div>
                              <div className="mono" style={{ fontSize: 11, color: 'var(--ink-muted)' }}>@{pl.author}</div>
                            </div>
                          </div>
                          <span className={`tag ${pl.category === 'MCP' ? 'emerald' : pl.category === 'Skill' ? 'amber' : ''}`}>
                            {pl.category}
                          </span>
                        </div>
                        <div style={{ fontSize: 12.5, color: 'var(--ink-secondary)', lineHeight: 1.5 }}>{pl.desc}</div>
                      </div>

                      <div className="ext-foot">
                        <span className="mono" style={{ fontSize: 11, color: 'var(--ink-muted)' }}>
                          {''}
                        </span>
                        <div style={{ display: 'flex', gap: 6 }}>
                          {pl.panelEnabled && pl.installed && (!isConnector || pl.connected) && (
                            <button
                              className="ic-btn"
                              style={{ height: 27, padding: '0 8px' }}
                              onClick={() => {
                                if (pl.id === 'swarm-orchestrator') openRightTab('swarm');
                                else if (pl.id === 'browser-stage') openRightTab('browser');
                                else if (pl.id === 'ios-debug-stage') openRightTab('ios');
                                else if (pl.id === 'canvas-3d-stage') openRightTab('canvas');
                                else {
                                  setActivePluginId(pl.id);
                                  openRightTab('plugin');
                                }
                              }}
                            >
                              <span>打开</span>
                            </button>
                          )}
                          {isConnector ? (
                            <button
                              className={`pill-btn ${pl.connected ? 'ghost' : 'emerald'}`}
                              style={{ height: 27, padding: '0 11px' }}
                              onClick={() => {
                                setPlugins((prev) =>
                                  prev.map((x) => (x.id === pl.id ? { ...x, installed: true, connected: !x.connected } : x))
                                );
                                notify(pl.connected ? `已断开 ${pl.name}` : `已通过 OAuth 连接 ${pl.name}`, 'emerald');
                              }}
                            >
                              {pl.connected ? <Check size={14} strokeWidth={1.6} /> : <Link size={14} strokeWidth={1.6} />}
                              <span>{pl.connected ? '已连接' : '连接'}</span>
                            </button>
                          ) : (
                            <button
                              className={`pill-btn ${pl.installed ? 'ghost' : 'white'}`}
                              style={{ height: 27, padding: '0 11px' }}
                              onClick={() => {
                                setPlugins((prev) => prev.map((x) => (x.id === pl.id ? { ...x, installed: !x.installed } : x)));
                                notify(pl.installed ? `已停用 ${pl.name}` : `已安装 ${pl.name}`, 'emerald');
                              }}
                            >
                              {pl.installed ? <Check size={14} strokeWidth={1.6} /> : <Download size={14} strokeWidth={1.6} />}
                              <span>{pl.installed ? '已安装' : '安装'}</span>
                            </button>
                          )}
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        </section>
      ) : (
        <>
          {/* Center Conversation Island */}
          <section className="island chat-island" aria-label="对话流">
            <div className={`ambient-wash ${proj.ambient}`} aria-hidden="true" />

            <header className="island-head">
              <div className="head-left">
                <button className="ic-btn mobile-nav-btn" aria-label="打开菜单" onClick={() => setMobileSideOpen(true)}>
                  <Menu size={16} strokeWidth={1.6} />
                </button>
                <h1 className="head-title">
                  <SessionTitle state={proj.projectState}>{proj.slug}</SessionTitle>
                </h1>
                {projectStateBadge}
              </div>

              <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
                <button
                  className={`ic-btn soft ${stageOpen ? 'active' : ''}`}
                  style={{ height: 28, minWidth: 28 }}
                  title={stageOpen ? '收起右栏' : '展开右栏'}
                  onClick={() => { setStageFull(false); setStageOpen((v) => !v); }}
                >
                  {stageOpen ? <PanelRightClose size={16} strokeWidth={1.6} /> : <PanelRightOpen size={16} strokeWidth={1.6} />}
                </button>
              </div>
            </header>

            <div className="feed-scroll" ref={feedRef}>
              <div className="feed-inner">
                {proj.stream.length === 0 && (
                  <div className="chat-empty">
                    <KeelMark size={32} />
                    <h2 className="chat-empty-title">
                      {proj.repo === GLOBAL_SPACE_ID ? '想做点什么？' : `在 ${repos.find((r) => r.id === proj.repo)?.name ?? proj.repo} 里做点什么？`}
                    </h2>
                    <div className="starter-list">
                      {[
                        { h: '@designer', t: '出一版剪贴板浮窗设计稿', p: '@designer 帮我出一版极简剪贴板浮窗设计稿' },
                        { h: '@reviewer', t: '跨项目查一下锁竞争边界', p: '@reviewer 帮我跨项目查一下锁竞争边界' },
                        { h: '/swarm', t: '并行搭建骨架并自测', p: '/swarm 并行搭建本地剪贴板骨架并自测' },
                      ].map((st) => (
                        <button key={st.h} className="starter-item" onClick={() => sendPrompt(st.p)}>
                          <span className="starter-handle">{st.h}</span>
                          <span className="starter-text">{st.t}</span>
                          <ArrowUpRight size={14} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {proj.stream.map((item) => {
                  if (item.type === 'user') {
                    return (
                      <div className="msg-user" key={item.id}>
                        <div className="msg-bubble">
                          {item.mention && <span className="mention-ink">{item.mention} </span>}
                          {renderText(item.text)}
                        </div>
                      </div>
                    );
                  }

                  if (item.type === 'assistant') {
                    const ids = item.artifactIds ?? (item.artifactId ? [item.artifactId] : []);
                    const arts = ids.map((id) => proj.artifacts.find((a) => a.id === id)).filter((a): a is LivingArtifact => Boolean(a));
                    return (
                      <div className="msg-agent" key={item.id}>
                        <div className="msg-agent-head">
                          <EngineLogo engine={item.engine} size={18} />
                          <span className="msg-author">{item.author ?? ENGINES[item.engine]?.name}</span>
                          {item.badge && <span className="msg-role">{item.badge}</span>}
                          <span className="msg-time">{item.time}</span>
                        </div>
                        <div className="msg-text">{renderText(item.text)}</div>
                        {(() => {
                          const agent = globalAgents.find((g) => g.handle === item.author);
                          const repoFw = repos.find((r) => r.id === proj.repo)?.firewall;
                          if (!agent || agent.memoryScope !== 'global' || repoFw) return null;
                          const refs = (item.memoryRefs ?? [])
                            .map((id) => agent.memoryItems.find((m) => m.id === id))
                            .filter((m): m is NonNullable<typeof m> => Boolean(m));
                          const memOpen = Boolean(openMemLines[item.id]);
                          return (
                            <>
                              {refs.length > 0 && (
                                <div className="mem-line-wrap">
                                  <button className="mem-line" aria-expanded={memOpen} onClick={() => setOpenMemLines((prev) => ({ ...prev, [item.id]: !prev[item.id] }))}>
                                    <Brain size={14} strokeWidth={1.6} trigger="none" />
                                    <span>引用了 {refs.length} 条跨项目记忆</span>
                                    {memOpen ? <ChevronDown size={14} strokeWidth={1.6} trigger="none" /> : <ChevronRight size={14} strokeWidth={1.6} trigger="none" />}
                                  </button>
                                  {memOpen && (
                                    <ul className="mem-refs">
                                      {refs.map((m) => (
                                        <li key={m.id}>
                                          <span className="mem-scope">{m.scope}</span>
                                          <span className="mem-text">{m.text}</span>
                                          <button className="link-btn" onClick={() => { updateStreamItem(item.id, { memoryRefs: (item.memoryRefs ?? []).filter((x) => x !== m.id) }); notify('这次对话不再使用这条记忆', 'emerald'); }}>这次不用</button>
                                          <button className="link-btn danger" onClick={() => { forgetMemory(agent.id, m.id); notify(`${agent.handle} 已忘记这条记忆`, 'emerald'); }}>忘记</button>
                                        </li>
                                      ))}
                                    </ul>
                                  )}
                                </div>
                              )}
                              {item.memoryWrite && !item.memoryWrite.undone && (
                                <div className="mem-line static">
                                  <Brain size={14} strokeWidth={1.6} trigger="none" />
                                  <span>记住了：{item.memoryWrite.text}</span>
                                  <button
                                    className="link-btn"
                                    onClick={() => { updateStreamItem(item.id, { memoryWrite: { ...item.memoryWrite!, undone: true } }); notify('已撤销这条记忆', 'emerald'); }}
                                  >
                                    撤销
                                  </button>
                                </div>
                              )}
                            </>
                          );
                        })()}
                        {arts.length > 0 && (
                          <div className="artifact-row">
                            {arts.map((a) => (
                              <ArtifactCard
                                key={a.id}
                                art={a}
                                active={stageOpen && stageTab === 'artifact' && activeArtifact?.id === a.id}
                                onOpen={() => openArtifact(a.id)}
                              />
                            ))}
                          </div>
                        )}
                      </div>
                    );
                  }

                  if (item.type === 'plan_proposal') {
                    if (!item.launched) return null;
                    return (
                      <div className="sys-line" key={item.id}>
                        <CircleCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />
                        <span>已开工 · {item.suggestedSlug}</span>
                      </div>
                    );
                  }

                  if (item.type === 'auto_summary') {
                    const isOpen = Boolean(expandedCapsules[item.id]);
                    const actors = Array.from(new Set(item.steps.flatMap((st) => st.actors)));
                    return (
                      <div className={`activity ${isOpen ? 'open' : ''}`} key={item.id}>
                        <button
                          className="activity-head"
                          aria-expanded={isOpen}
                          onClick={() => setExpandedCapsules((prev) => ({ ...prev, [item.id]: !prev[item.id] }))}
                        >
                          <span className="logo-stack">
                            {actors.map((a) => (
                              <span className="logo-stack-item" key={a}>
                                <EngineLogo engine={a} size={14} />
                              </span>
                            ))}
                          </span>
                          <span className="activity-text">{item.headline}</span>
                          <span className="activity-meta">{item.duration}</span>
                          {isOpen ? (
                            <ChevronDown size={14} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                          ) : (
                            <ChevronRight size={14} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                          )}
                        </button>
                        {isOpen && (
                          <ol className="activity-steps">
                            {item.steps.map((st) => (
                              <li key={st.id}>
                                <span className="activity-tag">{st.tag}</span>
                                <span className="activity-step-text">{st.summary}</span>
                                <span className="activity-meta">{st.time}</span>
                              </li>
                            ))}
                            {swarmInstalled && (
                              <li className="activity-link">
                                <button className="link-btn" onClick={() => { setStageOpen(true); setStageTab('swarm'); }}>
                                  在 Swarm 面板查看全部
                                </button>
                              </li>
                            )}
                          </ol>
                        )}
                      </div>
                    );
                  }

                  if (item.type === 'deliverable') {
                    const linkedArt = item.artifactId ? proj.artifacts.find((a) => a.id === item.artifactId) : undefined;
                    return (
                      <div className="msg-agent" key={item.id}>
                        <div className="msg-agent-head">
                          <KeelMark size={18} />
                          <span className="msg-author">Keel</span>
                          <span className="msg-time">{item.time}</span>
                        </div>
                        <div className="msg-text">{renderText(item.text)}</div>

                        <div className="change-card">
                          <div className="change-head">
                            <span className="change-title">{item.filesCount} 个文件</span>
                            <span className="diffstat">
                              <span className="add">+{item.add}</span>
                              <span className="del">−{item.del}</span>
                            </span>
                            <span className="change-check">
                              <CircleCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />
                              <span>{item.testsSummary} 测试通过</span>
                            </span>
                          </div>
                          {proj.files.length > 0 && (
                            <div className="change-files">
                              {proj.files.map((f) => (
                                <button
                                  key={f.path}
                                  className="change-file"
                                  onClick={() => { setStageOpen(true); setStageTab('review'); }}
                                >
                                  <span className="change-path">
                                    <span className="dir">{f.path.slice(0, f.path.length - f.short.length)}</span>
                                    {f.short}
                                  </span>
                                  <span className="diffstat">
                                    <span className="add">+{f.add}</span>
                                    <span className="del">−{f.del}</span>
                                  </span>
                                  <DiffBar add={f.add} del={f.del} />
                                </button>
                              ))}
                            </div>
                          )}
                          <div className="change-foot">
                            <button className="btn secondary sm" onClick={() => { setStageOpen(true); setStageTab('review'); }}>
                              <FileDiff size={14} strokeWidth={1.6} trigger="none" />
                              <span>查看改动</span>
                            </button>
                            <button className="btn primary sm" data-primary-action="ship" disabled={Boolean(proj.prNumber)} onClick={shipPR}>
                              <GitPullRequest size={14} strokeWidth={1.6} trigger="none" />
                              <span>{proj.prNumber ? `PR #${proj.prNumber}` : '创建 PR'}</span>
                            </button>
                          </div>
                        </div>

                        {linkedArt && (
                          <div className="artifact-row">
                            <ArtifactCard
                              art={linkedArt}
                              active={stageOpen && stageTab === 'artifact' && activeArtifact?.id === linkedArt.id}
                              onOpen={() => openArtifact(linkedArt.id)}
                            />
                          </div>
                        )}
                      </div>
                    );
                  }

                  if (item.type === 'product_decision') {
                    if (!item.resolved) return null;
                    return (
                      <div className="sys-line" key={item.id}>
                        <CircleCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />
                        <span>你选择了「{item.resolved}」</span>
                      </div>
                    );
                  }

                  return null;
                })}
              </div>
            </div>

            {/* Composer: decisions dock into it; agent picker opens a menu */}
            <div className="composer-wrap">
              <div className="composer-anchor" onClick={(e) => e.stopPropagation()}>
                {mentionMenuOpen && (
                  <div className="menu mention-menu" role="listbox" aria-label="全局智能体">
                    <div className="menu-head">
                      <span>全局智能体</span>
                      <button className="link-btn" onClick={() => { setMentionMenuOpen(false); setMainView('agents'); }}>管理</button>
                    </div>
                    {globalAgents.map((ag) => (
                      <button
                        key={ag.id}
                        className="menu-row"
                        onClick={() => {
                          setActiveMention(ag.handle);
                          setDraft((d) => (d.endsWith('@') ? d.slice(0, -1) : d));
                          setMentionMenuOpen(false);
                          composerRef.current?.focus();
                        }}
                      >
                        <EngineLogo engine={ag.engine} size={16} />
                        <span className="menu-label">
                          <span className="menu-title">{ag.handle}</span>
                          <span className="menu-sub">{ag.name}</span>
                        </span>
                        
                      </button>
                    ))}
                    {swarmInstalled && (
                      <>
                        <div className="menu-sep" />
                        <button
                          className="menu-row"
                          onClick={() => {
                            setMentionMenuOpen(false);
                            setDraft('/swarm ');
                            composerRef.current?.focus();
                          }}
                        >
                          <Users size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                          <span className="menu-label">
                            <span className="menu-title">/swarm</span>
                            <span className="menu-sub">多智能体协同</span>
                          </span>
                        </button>
                      </>
                    )}
                  </div>
                )}

                {agentMenuOpen && (
                  <div className="menu agent-menu" role="listbox" aria-label="选择执行智能体">
                    <div className="menu-head"><span>执行智能体</span></div>
                    {ENGINE_ORDER.map((k) => {
                      const eng = ENGINES[k];
                      return (
                        <button
                          key={k}
                          role="option"
                          aria-selected={leadEngine === k}
                          className={`menu-row ${leadEngine === k ? 'selected' : ''}`}
                          disabled={!eng.installed}
                          onClick={() => {
                            setLeadEngine(k);
                            setAgentMenuOpen(false);
                            composerRef.current?.focus();
                          }}
                        >
                          <span className={eng.installed ? '' : 'dim'}><EngineLogo engine={k} size={16} /></span>
                          <span className="menu-label">
                            <span className="menu-title">{eng.name}</span>
                          </span>
                          {leadEngine === k ? (
                            <Check size={14} strokeWidth={1.6} color="var(--ink-primary)" trigger="none" />
                          ) : !eng.installed ? (
                            <span className="menu-meta">未安装</span>
                          ) : null}
                        </button>
                      );
                    })}
                    <div className="menu-sep" />
                    <button className="menu-row" onClick={() => { setAgentMenuOpen(false); setMainView('settings'); }}>
                      <Sliders size={16} strokeWidth={1.6} color="var(--ink-secondary)" trigger="none" />
                      <span className="menu-label"><span className="menu-title">管理</span></span>
                    </button>
                  </div>
                )}

                <div className={`composer ${pendingDecision || pendingProposal ? 'has-tray' : ''}`}>
                  {pendingDecision && (
                    <div className="composer-tray">
                      <div className="tray-copy">
                        <span className="tray-title">{pendingDecision.title}</span>
                      </div>
                      <div className="tray-actions">
                        {pendingDecision.options.map((opt) => (
                          <button
                            key={opt.id}
                            className={`btn sm ${opt.primary ? 'primary' : 'secondary'}`}
                            onClick={() => resolveProductDecision(pendingDecision.id, opt.label)}
                          >
                            {opt.label}
                          </button>
                        ))}
                      </div>
                    </div>
                  )}
                  {pendingProposal && (
                    <div className="composer-tray">
                      <div className="tray-copy column">
                        <span className="tray-title">{pendingProposal.title}</span>
                        <span className="tray-sub">{pendingProposal.summary}</span>
                      </div>
                      <div className="tray-actions">
                        {proj.repo === GLOBAL_SPACE_ID ? (
                          <>
                            <button
                              className="btn sm secondary"
                              onClick={() => graduateChatToTask(pendingProposal.id, pendingProposal.suggestedSlug, 'existing-repo', repos[0]?.id ?? 'keel-core')}
                            >
                              挂到 {repos[0]?.name ?? 'keel-core'}
                            </button>
                            <button className="btn sm primary" onClick={() => graduateChatToTask(pendingProposal.id, pendingProposal.suggestedSlug, 'new-repo')}>
                              <FolderPlus size={14} strokeWidth={1.6} trigger="none" />
                              新建并开工
                            </button>
                          </>
                        ) : (
                          <button className="btn sm primary" onClick={() => graduateChatToTask(pendingProposal.id, pendingProposal.suggestedSlug, 'current')}>
                            <Play size={14} strokeWidth={1.6} trigger="none" />
                            开工
                          </button>
                        )}
                      </div>
                    </div>
                  )}

                  <div className="composer-input-row">
                    {activeMention && (
                      <button className="mention-chip" title="取消召唤" onClick={() => setActiveMention(null)}>
                        {activeMention}
                        <X size={12} strokeWidth={1.6} trigger="none" />
                      </button>
                    )}
                    <input
                      ref={composerRef}
                      className="composer-in"
                      value={draft}
                      onChange={(e) => {
                        const val = e.target.value;
                        setDraft(val);
                        if (val.endsWith('@') || val === '/') setMentionMenuOpen(true);
                        else if (mentionMenuOpen && !val.includes('@') && !val.startsWith('/')) setMentionMenuOpen(false);
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && !e.shiftKey) {
                          e.preventDefault();
                          sendPrompt();
                        }
                      }}
                      placeholder={activeMention ? `交给 ${activeMention}…` : pendingDecision ? '或者说说你的想法…' : '说点什么，@ 召唤智能体'}
                    />
                  </div>
                  <div className="composer-bar">
                    <button
                      className={`agent-picker ${agentMenuOpen ? 'open' : ''}`}
                      aria-haspopup="listbox"
                      aria-expanded={agentMenuOpen}
                      onClick={() => { setAgentMenuOpen((v) => !v); setMentionMenuOpen(false); }}
                    >
                      <EngineLogo engine={leadEngine} size={16} />
                      <span>{ENGINES[leadEngine].name}</span>
                      <ChevronDown size={14} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                    </button>
                    <button
                      className={`icon-btn ${mentionMenuOpen ? 'open' : ''}`}
                      title="召唤全局智能体"
                      onClick={() => { setMentionMenuOpen((v) => !v); setAgentMenuOpen(false); }}
                    >
                      <AtSign size={16} strokeWidth={1.6} trigger="none" />
                    </button>
                    <span className="composer-context hide-sm">
                      {proj.projectState === 'chat'
                        ? proj.repo === GLOBAL_SPACE_ID
                          ? '自由空间'
                          : '仅对话'
                        : `${proj.workers.length} 个智能体`}
                    </span>
                    <button className={`send-btn ${draft.trim() ? '' : 'idle'}`} aria-label="发送" onClick={() => sendPrompt()}>
                      <Send size={16} strokeWidth={1.6} trigger="none" />
                    </button>
                  </div>
                </div>
              </div>
            </div>
          </section>

          {/* Right Pluggable Multi-Tab Workbench Stage */}
          {stageOpen && (
            <aside className="island stage-island" aria-label="可扩展多标签工作舞台">
              <header className="island-head" style={{ padding: '0 12px' }}>
                <div className="stage-tabs-row">
                  <div className="art-seg" role="tablist">
                    {openStageTabs
                      .filter((t) => t !== 'swarm' || swarmInstalled)
                      .map((tab) => {
                        const meta: Record<StageTab, { label: string; icon: React.ReactNode; count?: number; tone?: string }> = {
                          review: { label: '验收', icon: <FileDiff size={14} strokeWidth={1.6} />, count: pendingNotes.length || undefined, tone: 'var(--warn-ink)' },
                          artifact: { label: 'Artifact', icon: <Layers size={14} strokeWidth={1.6} />, count: proj.artifacts.length || undefined, tone: 'var(--accent-ink)' },
                          swarm: { label: 'Swarm', icon: <Users size={14} strokeWidth={1.6} /> },
                          browser: { label: '浏览器', icon: <Globe size={14} strokeWidth={1.6} /> },
                          sidechat: { label: '边聊', icon: <MessageSquare size={14} strokeWidth={1.6} /> },
                          ios: { label: 'iOS', icon: <Smartphone size={14} strokeWidth={1.6} /> },
                          canvas: { label: '画板 / 3D', icon: <Cube size={14} strokeWidth={1.6} /> },
                          pty: { label: '终端', icon: <Terminal size={14} strokeWidth={1.6} /> },
                          plugin: { label: activePlugin?.name.split(' ')[0] ?? '扩展', icon: <Blocks size={14} strokeWidth={1.6} /> },
                        };
                        const m = meta[tab];
                        return (
                          <button
                            key={tab}
                            className={`art-tab-btn ${stageTab === tab ? 'active' : ''}`}
                            onClick={() => setStageTab(tab)}
                          >
                            {m.icon}
                            <span>{m.label}</span>
                            {m.count && <span className="mono" style={{ color: m.tone, fontSize: 11 }}>{m.count}</span>}
                            {openStageTabs.length > 1 && (
                              <span
                                className="tab-close-x"
                                role="button"
                                aria-label={`关闭 ${m.label}`}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  closeRightTab(tab);
                                }}
                              >
                                <X size={10} strokeWidth={1.6} trigger="none" />
                              </span>
                            )}
                          </button>
                        );
                      })}
                  </div>

                  {/* + Open Any Built-in Panel or Installed Extension in Right Stage */}
                  <div className="stage-launcher-anchor" onClick={(e) => e.stopPropagation()}>
                    <button
                      className={`ic-btn ${launcherOpen ? 'active' : ''}`}
                      style={{ height: 28, minWidth: 28 }}
                      title="打开面板"
                      onClick={() => setLauncherOpen((v) => !v)}
                    >
                      <Plus size={16} strokeWidth={1.6} />
                    </button>

                    {launcherOpen && (
                      <div className="stage-launcher">
                        <div className="launcher-label">内置工作台</div>
                        <button className="launcher-item" onClick={() => openRightTab('review')}>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><FileDiff size={14} />验收 Diff</span>
                          <span className="tag">核心</span>
                        </button>
                        <button className="launcher-item" onClick={() => openRightTab('artifact')}>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><Layers size={14} />Artifact（设计稿 / 视觉图）</span>
                          <span className="tag">核心</span>
                        </button>
                        <button className="launcher-item" onClick={() => openRightTab('sidechat')}>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><MessageSquare size={14} />边聊 (Side Chat)</span>
                          <span className="tag">副聊</span>
                        </button>
                        <button className="launcher-item" onClick={() => openRightTab('pty')}>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><Terminal size={14} />终端</span>
                          
                        </button>

                        <div className="launcher-label" style={{ marginTop: 4, borderTop: '1px solid var(--line-soft)', paddingTop: 7 }}>
                          已安装的右侧扩展面板
                        </div>
                        <button className="launcher-item" onClick={() => openRightTab('browser')}>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><Globe size={14} color="var(--accent-ink)" />内置浏览器</span>
                          <span className="tag emerald">扩展</span>
                        </button>
                        <button className="launcher-item" onClick={() => openRightTab('ios')}>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><Smartphone size={14} color="var(--accent-ink)" />iOS 模拟器 &amp; 调试</span>
                          <span className="tag emerald">扩展</span>
                        </button>
                        <button className="launcher-item" onClick={() => openRightTab('canvas')}>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><Cube size={14} color="var(--accent-ink)" />画板 &amp; 3D 建模预览</span>
                          <span className="tag emerald">扩展</span>
                        </button>
                        {swarmInstalled && (
                          <button className="launcher-item" onClick={() => openRightTab('swarm')}>
                            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><Users size={14} />Swarm</span>
                            <span className="tag emerald">扩展</span>
                          </button>
                        )}
                        <button
                          className="launcher-item"
                          style={{ borderTop: '1px solid var(--line-soft)', marginTop: 4, paddingTop: 8, color: 'var(--accent-ink)' }}
                          onClick={() => { setLauncherOpen(false); setMainView('extensions'); setMarketCat('ADE 扩展'); }}
                        >
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}><Blocks size={14} />从「扩展」安装更多右侧插件...</span>
                        </button>
                      </div>
                    )}
                  </div>
                </div>

                <div style={{ display: 'flex', alignItems: 'center', gap: 3 }}>
                  <button
                    className="ic-btn hide-sm"
                    style={{ height: 28, minWidth: 28 }}
                    title={stageFull ? '恢复分屏' : '全屏放大舞台'}
                    onClick={() => setStageFull((v) => !v)}
                  >
                    {stageFull ? <Minimize size={14} strokeWidth={1.6} /> : <Maximize size={14} strokeWidth={1.6} />}
                  </button>
                  <button
                    className="ic-btn"
                    style={{ height: 28, minWidth: 28 }}
                    title="收起右栏"
                    aria-label="收起右栏"
                    onClick={() => { setStageFull(false); setStageOpen(false); }}
                  >
                    <X size={15} strokeWidth={1.6} />
                  </button>
                </div>
              </header>

              <div className="art-content">
                {/* TAB 1: DELIVERABLE DIFF REVIEW */}
                {stageTab === 'review' && (
                  activeFile ? (
                    <>
                      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                        <div className="file-pill-row">
                          {proj.files.map((f, idx) => {
                            const cnt = proj.notes.filter((n) => n.fileIdx === idx && !n.dispatched).length;
                            return (
                              <button
                                key={f.path}
                                className={`file-pill ${idx === proj.activeFileIdx ? 'active' : ''}`}
                                onClick={() => { updateProj((p) => ({ ...p, activeFileIdx: idx })); setEditingLine(null); }}
                              >
                                <span>{f.short}</span>
                                {cnt > 0 && <span style={{ color: 'var(--warn-ink)' }}>{cnt}</span>}
                              </button>
                            );
                          })}
                        </div>
                        <span className="mono" style={{ fontSize: 12, flexShrink: 0 }}>
                          <span style={{ color: 'var(--ok-ink)' }}>+{activeFile.add}</span>{' '}
                          <span style={{ color: 'var(--danger-ink)' }}>-{activeFile.del}</span>
                        </span>
                      </div>

                      <div className="diff-takeaway">{activeFile.summary}</div>

                      <div className="diff-surface">
                        {activeFile.lines.map((lineObj, i) => {
                          const lineNotes = proj.notes.filter((n) => n.fileIdx === proj.activeFileIdx && n.line === lineObj.ln);
                          const isEd = editingLine?.fileIdx === proj.activeFileIdx && editingLine?.line === lineObj.ln;
                          return (
                            <React.Fragment key={`${lineObj.ln}-${i}`}>
                              <div className={`diff-line ${lineObj.kind === 'add' ? 'add' : lineObj.kind === 'del' ? 'del' : ''}`}>
                                <span className="diff-ln">{lineObj.ln}</span>
                                <button
                                  className="diff-plus"
                                  title={`L${lineObj.ln} 留修改意见`}
                                  onClick={() => { setEditingLine({ fileIdx: proj.activeFileIdx, line: lineObj.ln }); setInlineDraft(''); }}
                                >
                                  <Plus size={11} strokeWidth={1.6} trigger="none" />
                                </button>
                                <span className="diff-code">{lineObj.code}</span>
                              </div>

                              {lineNotes.map((n) => (
                                <div className={`diff-note ${n.dispatched ? 'done' : ''}`} key={n.id}>
                                  <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', fontSize: 11.5 }}>
                                    <span className="mono" style={{ color: 'var(--warn-ink)' }}>L{n.line}</span>
                                    {n.dispatched ? (
                                      <CircleCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" trigger="none" />
                                    ) : (
                                      <button
                                        className="ic-btn"
                                        style={{ height: 22, minWidth: 22 }}
                                        onClick={() => updateProj((p) => ({ ...p, notes: p.notes.filter((x) => x.id !== n.id) }))}
                                      >
                                        <X size={12} strokeWidth={1.6} />
                                      </button>
                                    )}
                                  </div>
                                  <div style={{ fontSize: 12.5 }}>{n.text}</div>
                                </div>
                              ))}

                              {isEd && (
                                <div className="inline-box">
                                  <textarea
                                    autoFocus
                                    value={inlineDraft}
                                    onChange={(e) => setInlineDraft(e.target.value)}
                                    placeholder={`L${lineObj.ln} 怎么改？`}
                                  />
                                  <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 6 }}>
                                    <button className="pill-btn ghost" style={{ height: 26 }} onClick={() => setEditingLine(null)}>取消</button>
                                    <button
                                      className="pill-btn white"
                                      style={{ height: 26 }}
                                      onClick={() => {
                                        if (!inlineDraft.trim()) return;
                                        updateProj((p) => ({
                                          ...p,
                                          notes: [
                                            ...p.notes,
                                            { id: 'u-' + Date.now(), fileIdx: proj.activeFileIdx, line: lineObj.ln, author: 'You', text: inlineDraft.trim(), dispatched: false },
                                          ],
                                        }));
                                        setEditingLine(null);
                                      }}
                                    >
                                      <Check size={14} strokeWidth={1.6} />
                                      <span>添加</span>
                                    </button>
                                  </div>
                                </div>
                              )}
                            </React.Fragment>
                          );
                        })}
                      </div>

                      {pendingNotes.length > 0 ? (
                        <div style={{ marginTop: 'auto', display: 'flex', justifyContent: 'space-between', alignItems: 'center', paddingTop: 6 }}>
                          <span className="tag amber"><span className="num">{pendingNotes.length}</span> 条意见</span>
                          <button className="pill-btn white" onClick={dispatchFeedback}>
                            <Send size={14} strokeWidth={1.6} />
                            <span>发回代理闭环</span>
                          </button>
                        </div>
                      ) : (
                        <div className="diff-hint">
                          <Plus size={14} strokeWidth={1.6} trigger="none" />
                          <span>在代码行上留意见</span>
                        </div>
                      )}
                    </>
                  ) : (
                    <div className="pty-standby">
                      <MessageCircle size={26} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                      <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--ink-secondary)' }}>尚未产生代码改动</div>
                      <div style={{ fontSize: 12, color: 'var(--ink-muted)', maxWidth: 280 }}>
                        还没有改动
                      </div>
                    </div>
                  )
                )}

                {/* TAB 2: MULTI-FORMAT LIVING ARTIFACTS (UI MOCKUPS / IMAGES / DIAGRAMS / DOCS) */}
                {stageTab === 'artifact' && (
                  activeArtifact ? (
                    <>
                      {proj.artifacts.length > 1 && (
                        <div className="file-pill-row">
                          {proj.artifacts.map((art) => (
                            <button
                              key={art.id}
                              className={`file-pill ${art.id === activeArtifact.id ? 'active' : ''}`}
                              style={{ fontFamily: 'var(--font-sans)' }}
                              onClick={() => setSelectedArtId(art.id)}
                            >
                              {art.kind === 'ui' ? (
                                <Palette size={14} strokeWidth={1.6} trigger="none" />
                              ) : art.kind === 'image' ? (
                                <Image size={14} strokeWidth={1.6} trigger="none" />
                              ) : art.kind === 'doc' ? (
                                <FileText size={14} strokeWidth={1.6} trigger="none" />
                              ) : (
                                <Layers size={14} strokeWidth={1.6} trigger="none" />
                              )}
                              <span>{art.title}</span>
                            </button>
                          ))}
                        </div>
                      )}

                      <div className="artifact-toolbar">
                        <div style={{ display: 'flex', alignItems: 'center', gap: 7, minWidth: 0 }}>
                          <span style={{ fontSize: 13.5, fontWeight: 600, color: 'var(--ink-primary)' }}>{activeArtifact.title}</span>
                          <span className="tag emerald">{activeArtifact.badge}</span>
                          <span className="tag mono">{activeArtifact.version}</span>
                        </div>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                          {activeArtifact.kind === 'ui' && artViewMode === 'preview' && (
                            <div className="art-seg">
                              <button
                                className={`art-tab-btn ${mockupDevice === 'desktop' ? 'active' : ''}`}
                                style={{ height: 22, padding: '0 6px' }}
                                title="桌面视口"
                                onClick={() => setMockupDevice('desktop')}
                              >
                                <Monitor size={14} strokeWidth={1.6} />
                              </button>
                              <button
                                className={`art-tab-btn ${mockupDevice === 'mobile' ? 'active' : ''}`}
                                style={{ height: 22, padding: '0 6px' }}
                                title="移动视口"
                                onClick={() => setMockupDevice('mobile')}
                              >
                                <Smartphone size={14} strokeWidth={1.6} />
                              </button>
                            </div>
                          )}
                          {activeArtifact.kind !== 'image' && (
                            <div className="art-seg">
                              <button
                                className={`art-tab-btn ${artViewMode === 'preview' ? 'active' : ''}`}
                                style={{ height: 22, padding: '0 8px' }}
                                onClick={() => setArtViewMode('preview')}
                              >
                                <Eye size={14} strokeWidth={1.6} />
                                <span>预览</span>
                              </button>
                              <button
                                className={`art-tab-btn ${artViewMode === 'source' ? 'active' : ''}`}
                                style={{ height: 22, padding: '0 8px' }}
                                onClick={() => setArtViewMode('source')}
                              >
                                <Code size={14} strokeWidth={1.6} />
                                <span>源码</span>
                              </button>
                            </div>
                          )}
                          <button
                            className="ic-btn soft"
                            style={{ height: 26, minWidth: 26 }}
                            title="复制"
                            onClick={() => {
                              navigator.clipboard?.writeText(activeArtifact.source).catch(() => {});
                              notify(`已复制 ${activeArtifact.title}`, 'emerald');
                            }}
                          >
                            <Copy size={14} strokeWidth={1.6} />
                          </button>
                        </div>
                      </div>

                      {artViewMode === 'source' && activeArtifact.kind !== 'image' ? (
                        <pre className="artifact-src">{activeArtifact.source}</pre>
                      ) : activeArtifact.kind === 'ui' ? (
                        <div className="artifact-stage">
                          <div className={`ui-mockup-frame ${mockupDevice === 'mobile' ? 'mobile' : ''}`}>
                            <div className="ui-mockup-bar">
                              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 12, fontWeight: 600 }}>
                                <span>{activeArtifact.id === 'art-clip-ui' ? 'ClipVault · ⌘⇧V' : 'AcpRouter · Live Status'}</span>
                              </span>
                              <span className="tag emerald mono">{activeArtifact.id === 'art-clip-ui' ? 'SQLite FTS5' : '42/42 pass'}</span>
                            </div>
                            <div className="ui-mockup-body">
                              {activeArtifact.id === 'art-clip-ui' ? (
                                <>
                                  <input
                                    className="cmd-input"
                                    value={clipFilter}
                                    onChange={(e) => setClipFilter(e.target.value)}
                                    placeholder="实时交互试搜：输入 rust / png / acp..."
                                    style={{ width: '100%', padding: '8px 10px', borderRadius: 8, background: 'var(--bg-well)', border: '1px solid var(--line-mid)', fontSize: 12 }}
                                  />
                                  {[
                                    { tag: 'Rust', label: 'self.sessions.read().await.get(id)' },
                                    { tag: 'Image', label: 'keel-desktop.png · 1440×900 · 182KB' },
                                    { tag: 'URL', label: 'https://agentclientprotocol.com/spec' },
                                  ]
                                    .filter((x) => !clipFilter || `${x.tag} ${x.label}`.toLowerCase().includes(clipFilter.toLowerCase()))
                                    .map((row, i) => (
                                      <div className={`clip-demo-row ${i === 0 ? 'active' : ''}`} key={row.label}>
                                        <span className="mono" style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{row.label}</span>
                                        <span className="tag mono">{row.tag}</span>
                                      </div>
                                    ))}
                                </>
                              ) : (
                                <div className="mockup-stat-grid">
                                  <div className="mockup-stat">
                                    <span style={{ fontSize: 11, color: 'var(--ink-muted)' }}>Antigravity</span>
                                    <strong className="mono" style={{ fontSize: 15, color: 'var(--accent-ink)' }}>18 ms</strong>
                                  </div>
                                  <div className="mockup-stat">
                                    <span style={{ fontSize: 11, color: 'var(--ink-muted)' }}>@reviewer</span>
                                    <strong className="mono" style={{ fontSize: 15, color: 'var(--ink-primary)' }}>0 issues</strong>
                                  </div>
                                  <div className="mockup-stat">
                                    <span style={{ fontSize: 11, color: 'var(--ink-muted)' }}>Worktrees</span>
                                    <strong className="mono" style={{ fontSize: 15, color: 'var(--warn-ink)' }}>3 isolated</strong>
                                  </div>
                                </div>
                              )}
                            </div>
                          </div>
                          <div className="diff-hint">
                            <Palette size={14} strokeWidth={1.6} trigger="none" />
                            <span>可交互</span>
                          </div>
                        </div>
                      ) : activeArtifact.kind === 'image' ? (
                        <div className="visual-stage">
                          <svg viewBox="0 0 180 180" width="160" height="160" role="img" aria-label={activeArtifact.title}>
                            <defs>
                              <linearGradient id="icon-bg" x1="0%" y1="0%" x2="100%" y2="100%">
                                <stop offset="0%" stopColor="#1D2228" />
                                <stop offset="100%" stopColor="#0C0D11" />
                              </linearGradient>
                              <linearGradient id="icon-gem" x1="0%" y1="0%" x2="100%" y2="100%">
                                <stop offset="0%" stopColor="var(--accent-ink)" />
                                <stop offset="100%" stopColor="var(--accent)" />
                              </linearGradient>
                            </defs>
                            <rect x="10" y="10" width="160" height="160" rx="38" fill="url(#icon-bg)" stroke="rgba(255,255,255,0.16)" strokeWidth="2" />
                            <rect x="44" y="42" width="92" height="96" rx="18" fill="var(--accent-bg)" stroke="url(#icon-gem)" strokeWidth="3" />
                            <rect x="66" y="30" width="48" height="20" rx="10" fill="url(#icon-gem)" />
                            <line x1="62" y1="80" x2="118" y2="80" stroke="#F4F4F6" strokeWidth="6" strokeLinecap="round" />
                            <line x1="62" y1="102" x2="102" y2="102" stroke="var(--accent-ink)" strokeWidth="6" strokeLinecap="round" />
                          </svg>
                          <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                            <span className="mono" style={{ fontSize: 12, color: 'var(--ink-muted)' }}>1024×1024 · macOS Squircle</span>
                            <button className="pill-btn ghost" style={{ height: 27, padding: '0 11px' }} onClick={() => notify('已导出 PNG / SVG 资产', 'emerald')}>
                              <Download size={14} strokeWidth={1.6} />
                              <span>导出</span>
                            </button>
                          </div>
                        </div>
                      ) : activeArtifact.kind === 'doc' ? (
                        <div className="doc-stage">
                          <h3>ACP 双引擎调度层交付摘要</h3>
                          <ul>
                            <li><strong>读写锁并发安全</strong>：<code>dispatch()</code> 切换 <code>tokio::sync::RwLock</code>，消除多会话阻塞。</li>
                            <li><strong>断连自动清理</strong>：<code>SessionClosed</code> 携带 <code>worktree_id</code>，后台自动回收子进程与端口。</li>
                            <li><strong>全局 @reviewer 闭环</strong>：Codex 异构审查 0 阻塞项，42 项回归全绿。</li>
                          </ul>
                        </div>
                      ) : (
                        <div className="artifact-stage">
                          <svg viewBox="0 0 560 230" width="100%" style={{ display: 'block' }} role="img" aria-label={activeArtifact.title}>
                            <defs>
                              <marker id="arr-em" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto">
                                <path d="M 0 1 L 8 5 L 0 9 z" fill="var(--accent-ink)" />
                              </marker>
                              <marker id="arr-am" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto">
                                <path d="M 0 1 L 8 5 L 0 9 z" fill="var(--warn-ink)" />
                              </marker>
                            </defs>
                            <rect x="16" y="84" width="114" height="52" rx="10" fill="var(--bg-card)" stroke="var(--line-mid)" />
                            <text x="73" y="106" textAnchor="middle" fill="var(--ink-primary)" fontSize="12" fontWeight="600">Keel Shell</text>
                            <text x="73" y="124" textAnchor="middle" fill="var(--ink-muted)" fontSize="10.5" fontFamily="JetBrains Mono">Tauri v2</text>

                            <line x1="130" y1="110" x2="192" y2="110" stroke="var(--accent-ink)" strokeWidth="1.6" markerEnd="url(#arr-em)" />

                            <rect x="196" y="78" width="144" height="64" rx="11" fill="var(--accent-bg)" stroke="var(--accent-border)" />
                            <text x="268" y="103" textAnchor="middle" fill="var(--accent-ink)" fontSize="12.5" fontWeight="600">AcpRouter</text>
                            <text x="268" y="122" textAnchor="middle" fill="var(--ink-secondary)" fontSize="10.5" fontFamily="JetBrains Mono">RwLock · stdio</text>

                            <path d="M 340 96 C 374 96, 374 48, 408 48" fill="none" stroke="var(--accent-ink)" strokeWidth="1.6" markerEnd="url(#arr-em)" />
                            <path d="M 340 112 C 374 112, 374 114, 408 114" fill="none" stroke="var(--warn-ink)" strokeWidth="1.6" markerEnd="url(#arr-am)" />
                            <path d="M 268 142 C 268 184, 356 184, 408 184" fill="none" stroke="var(--ink-muted)" strokeWidth="1.4" strokeDasharray="4 3" markerEnd="url(#arr-em)" />

                            <rect x="412" y="24" width="132" height="48" rx="10" fill="var(--bg-card)" stroke="var(--accent-border)" />
                            <text x="478" y="45" textAnchor="middle" fill="var(--accent-ink)" fontSize="12" fontWeight="600">agy acp</text>
                            <text x="478" y="61" textAnchor="middle" fill="var(--ink-muted)" fontSize="10.5" fontFamily="JetBrains Mono">wt/acp-router</text>

                            <rect x="412" y="90" width="132" height="48" rx="10" fill="var(--bg-card)" stroke="var(--warn-border)" />
                            <text x="478" y="111" textAnchor="middle" fill="var(--warn-ink)" fontSize="12" fontWeight="600">@reviewer</text>
                            <text x="478" y="127" textAnchor="middle" fill="var(--ink-muted)" fontSize="10.5" fontFamily="JetBrains Mono">codex-acp</text>

                            <rect x="412" y="160" width="132" height="46" rx="10" fill="var(--bg-card)" stroke="var(--line-mid)" />
                            <text x="478" y="180" textAnchor="middle" fill="var(--ink-primary)" fontSize="11.5" fontWeight="600">Auto Cleanup</text>
                            <text x="478" y="196" textAnchor="middle" fill="var(--ink-muted)" fontSize="10.5" fontFamily="JetBrains Mono">managed by agent</text>
                          </svg>
                        </div>
                      )}
                    </>
                  ) : (
                    <div className="pty-standby">
                      <Layers size={26} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                      <div style={{ fontSize: 13, fontWeight: 500, color: 'var(--ink-secondary)' }}>暂无可视化 Artifact</div>
                      <div style={{ fontSize: 12, color: 'var(--ink-muted)', maxWidth: 280 }}>
                        还没有 Artifact
                      </div>
                    </div>
                  )
                )}

                {/* TAB 3: SWARM PLUGIN OVERVIEW PANEL (Goal + Task DAG + Screenshot Timeline + Shared Board) */}
                {stageTab === 'swarm' && (
                  proj.workers.length > 0 ? (
                    <>
                      <div className="swarm-banner">
                        <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                          <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
                            <Users size={16} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                            <span style={{ fontSize: 13, fontWeight: 600, color: 'var(--ink-primary)' }}>分工</span>
                            <span className="tag">{proj.workers.length} 个智能体</span>
                          </div>
                          <div style={{ fontSize: 12.5, color: 'var(--ink-secondary)' }}>
                            {proj.swarmGoal ?? `并行推进 #${proj.slug}`}
                          </div>
                        </div>
                        <button className="pill-btn ghost" style={{ height: 27, padding: '0 10px' }} onClick={fanOutWorker}>
                          <Plus size={14} strokeWidth={1.6} />
                          <span>加一个</span>
                        </button>
                      </div>

                      <div className="dag-board" ref={dagBoardRef}>
                        <svg className="dag-svg" aria-hidden="true">
                          {edges.map((e, i) => (
                            <g key={i}>
                              <path
                                d={e.d}
                                fill="none"
                                stroke={e.stroke}
                                strokeWidth={1.5}
                                strokeDasharray={e.dashed ? '4 3' : undefined}
                                opacity={0.85}
                              />
                              <circle cx={e.x2} cy={e.y2} r={2.4} fill={e.stroke} />
                            </g>
                          ))}
                        </svg>

                        {stages.map((st) => (
                          <div className={`dag-tier ${st.nodes.length === 1 ? 'single' : ''}`} key={st.stage}>
                            {st.nodes.map((node) => (
                              <button
                                key={node.id}
                                data-dag-id={node.id}
                                className={`dag-card ${node.status === 'gate' ? 'gate' : ''} ${selectedWorker && node.id === selectedWorker.id ? 'selected' : ''}`}
                                onClick={() => updateProj((p) => ({ ...p, selectedWorkerId: node.id }))}
                              >
                                <div className="dag-card-top">
                                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                                    <AgentAvatar engine={node.engine} size="xs" />
                                    <span style={{ fontSize: 11, color: 'var(--ink-muted)' }}>{node.group}</span>
                                  </span>
                                  <StatusGlyph status={node.status} size={14} />
                                </div>
                                <div className="dag-card-slug">{node.slug}</div>
                                <div className="dag-card-foot">
                                  <span>{node.add || node.del ? `+${node.add} -${node.del}` : node.elapsed}</span>
                                </div>
                              </button>
                            ))}
                          </div>
                        ))}
                      </div>

                      {selectedWorker && (
                        <div className="worker-detail">
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
                            <AgentAvatar engine={selectedWorker.engine} size="xs" />
                            <span style={{ fontSize: 13, fontWeight: 600 }}>{selectedWorker.slug}</span>
                            <span className="mono" style={{ fontSize: 11, color: 'var(--ink-muted)' }}>{selectedWorker.elapsed}</span>
                          </span>
                          <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                            <button
                              className="pill-btn white"
                              style={{ height: 26, padding: '0 10px' }}
                              onClick={() => {
                                setActiveMention(`@${selectedWorker.slug.replace(/^@/, '')}`);
                                setStageFull(false);
                                composerRef.current?.focus();
                              }}
                            >
                              <AtSign size={14} strokeWidth={1.6} />
                              <span>发消息</span>
                            </button>
                            <button className="ic-btn soft" style={{ height: 26, minWidth: 26 }} title="终端" onClick={() => setStageTab('pty')}>
                              <Terminal size={14} strokeWidth={1.6} />
                            </button>
                          </div>
                        </div>
                      )}

                      {proj.swarmSnapshots && proj.swarmSnapshots.length > 0 && (
                        <>
                          <div className="swarm-section-head">
                            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                              <Camera size={14} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                              <span>过程截图</span>
                            </span>
                            <span className="mono" style={{ fontSize: 11, color: 'var(--ink-muted)' }}>{proj.swarmSnapshots.length} 帧</span>
                          </div>
                          <div className="snapshot-grid">
                            {proj.swarmSnapshots.map((sn) => (
                              <button
                                key={sn.id}
                                className="snapshot-card"
                                onClick={() => {
                                  if (sn.kind === 'ui' && proj.artifacts.length) {
                                    setSelectedArtId(proj.artifacts[0].id);
                                    setStageTab('artifact');
                                  } else {
                                    setStageTab('review');
                                  }
                                }}
                              >
                                <div className="snapshot-thumb">
                                  {sn.kind === 'ui' ? (
                                    <Palette size={20} strokeWidth={1.6} trigger="none" />
                                  ) : sn.kind === 'test' ? (
                                    <ShieldCheck size={20} strokeWidth={1.6} trigger="none" />
                                  ) : (
                                    <FileDiff size={20} strokeWidth={1.6} trigger="none" />
                                  )}
                                </div>
                                <div style={{ fontSize: 12, fontWeight: 600, color: 'var(--ink-primary)' }}>{sn.label}</div>
                                <div style={{ fontSize: 11, color: 'var(--ink-muted)' }}>{sn.caption}</div>
                              </button>
                            ))}
                          </div>
                        </>
                      )}

                      {proj.swarmBoard && proj.swarmBoard.length > 0 && (
                        <>
                          <div className="swarm-section-head">
                            <span>共享留言板 · Shared Board</span>
                            <span className="mono" style={{ fontSize: 11, color: 'var(--ink-muted)' }}>成员自主协作</span>
                          </div>
                          <div className="board-list">
                            {proj.swarmBoard.map((post) => (
                              <div className="board-post" key={post.id}>
                                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', fontSize: 11.5 }}>
                                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                                    <AgentAvatar engine={post.engine} size="xs" />
                                    <span className="mono" style={{ fontWeight: 600, color: 'var(--ink-primary)' }}>{post.from}</span>
                                  </span>
                                  <span className="mono" style={{ fontSize: 11, color: 'var(--ink-muted)' }}>{post.time}</span>
                                </div>
                                <div style={{ fontSize: 12.5, color: 'var(--ink-secondary)' }}>{post.text}</div>
                              </div>
                            ))}
                          </div>
                        </>
                      )}
                    </>
                  ) : (
                    <div className="pty-standby">
                      <Users size={28} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                      <div style={{ fontSize: 13.5, fontWeight: 600, color: 'var(--ink-primary)' }}>尚未在此会话启动 Swarm</div>
                      <div style={{ fontSize: 12.5, color: 'var(--ink-muted)', maxWidth: 300 }}>
                        还没有分工
                      </div>
                      <button className="pill-btn emerald" onClick={() => graduateChatToTask(null, 'new-swarm', proj.repo === GLOBAL_SPACE_ID ? 'new-repo' : 'current')}>
                        <Users size={14} strokeWidth={1.6} />
                        <span>立即唤起 Swarm</span>
                      </button>
                    </div>
                  )
                )}

                {/* TAB 4A: BUILT-IN BROWSER EXTENSION */}
                {stageTab === 'browser' && (
                  <>
                    <div className="browser-bar">
                      <Globe size={14} strokeWidth={1.6} color="var(--accent-ink)" trigger="none" />
                      <input
                        className="browser-url"
                        value={browserUrl}
                        onChange={(e) => setBrowserUrl(e.target.value)}
                      />
                      <button className="ic-btn" style={{ height: 24, minWidth: 24 }} title="刷新" onClick={() => notify('已刷新内置 WebView')}>
                        <RotateCw size={14} strokeWidth={1.6} />
                      </button>
                    </div>
                    <div className="artifact-stage" style={{ flex: 1 }}>
                      <div className="ui-mockup-frame">
                        <div className="ui-mockup-bar">
                          <span className="mono" style={{ fontSize: 11.5, color: 'var(--ink-secondary)' }}>Live WebView · HMR Active</span>
                          <span className="tag ok mono">200 OK · 0 errors</span>
                        </div>
                        <div className="ui-mockup-body">
                          <div style={{ fontSize: 14, fontWeight: 600, color: 'var(--ink-primary)' }}>Keel Local App Preview</div>
                          <div style={{ fontSize: 12.5, color: 'var(--ink-secondary)' }}>
                            
                          </div>
                          <div className="mockup-stat-grid">
                            <div className="mockup-stat"><span style={{ fontSize: 11, color: 'var(--ink-muted)' }}>LCP</span><strong className="mono" style={{ color: 'var(--ok-ink)' }}>0.42 s</strong></div>
                            <div className="mockup-stat"><span style={{ fontSize: 11, color: 'var(--ink-muted)' }}>CLS</span><strong className="mono">0.00</strong></div>
                            <div className="mockup-stat"><span style={{ fontSize: 11, color: 'var(--ink-muted)' }}>Console</span><strong className="mono">0 err</strong></div>
                          </div>
                        </div>
                      </div>
                    </div>
                  </>
                )}

                {/* TAB 4B: SIDE CHAT (独立边聊，不污染主线程) */}
                {stageTab === 'sidechat' && (
                  <div className="sidechat-wrap">
                    <div style={{ padding: '9px 12px', borderBottom: '1px solid var(--line-soft)', display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 12.5, fontWeight: 600 }}>
                        <MessageSquare size={14} color="var(--accent-ink)" trigger="none" />
                        <span>边聊 · Side Chat</span>
                      </span>
                      <span className="tag">不写入主上下文</span>
                    </div>
                    <div className="sidechat-feed">
                      {sideChatMsgs.map((m) => (
                        <div key={m.id} className={`sidechat-bubble ${m.me ? 'me' : ''}`}>{m.text}</div>
                      ))}
                    </div>
                    <form
                      className="sidechat-input-row"
                      onSubmit={(e) => {
                        e.preventDefault();
                        const q = sideChatInput.trim();
                        if (!q) return;
                        setSideChatMsgs((prev) => [
                          ...prev,
                          { id: 'sm-' + Date.now(), me: true, text: q },
                          { id: 'sr-' + Date.now(), me: false, text: `关于「${q}」：已回答。` },
                        ]);
                        setSideChatInput('');
                      }}
                    >
                      <input
                        className="composer-in"
                        value={sideChatInput}
                        onChange={(e) => setSideChatInput(e.target.value)}
                        placeholder="随手问"
                      />
                      <button type="submit" className="send-circle" style={{ width: 26, height: 26 }} aria-label="发送边聊">
                        <Send size={14} strokeWidth={1.6} />
                      </button>
                    </form>
                  </div>
                )}

                {/* TAB 4C: iOS SIMULATOR & DEBUG EXTENSION */}
                {stageTab === 'ios' && (
                  <>
                    <div className="artifact-toolbar">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7, fontSize: 13, fontWeight: 600 }}>
                        <Smartphone size={16} color="var(--accent-ink)" trigger="none" />
                        <span>iPhone 16 Pro · iOS 18.4</span>
                      </span>
                      <span className="tag ok mono">Simulator Attached</span>
                    </div>
                    <div className="artifact-stage">
                      <div className="ios-device-shell">
                        <div className="ios-notch" />
                        <div className="ios-screen">
                          <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--ink-muted)' }} className="mono">
                            <span>9:41</span>
                            <span>5G · 100%</span>
                          </div>
                          <div style={{ fontSize: 15, fontWeight: 600, color: 'var(--ink-primary)' }}>Keel Companion</div>
                          <div className="clip-demo-row active">
                            <span># acp-core</span>
                            <span className="tag ok">42/42</span>
                          </div>
                          <div className="clip-demo-row">
                            <span># webhook-v2</span>
                            <span className="tag amber">待拍板</span>
                          </div>
                        </div>
                      </div>
                      <pre className="artifact-src" style={{ fontSize: 11.5 }}>
                        {`[xcodebuild] SwiftUI Preview reloaded in 310ms\n[os_log] AcpMobileBridge connected via Tailscale (12ms)`}
                      </pre>
                    </div>
                  </>
                )}

                {/* TAB 4D: 3D MODELING & WHITEBOARD DRAWING EXTENSION */}
                {stageTab === 'canvas' && (
                  <>
                    <div className="artifact-toolbar">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7, fontSize: 13, fontWeight: 600 }}>
                        <Cube size={16} color="var(--accent-ink)" trigger="none" />
                        <span>画板 &amp; 3D 建模插件舞台</span>
                      </span>
                      <div style={{ display: 'flex', gap: 6 }}>
                        <button
                          className={`pill-btn ${canvasWireframe ? 'emerald' : 'ghost'}`}
                          style={{ height: 26, padding: '0 10px' }}
                          onClick={() => setCanvasWireframe((v) => !v)}
                        >
                          <PenTool size={14} strokeWidth={1.6} />
                          <span>{canvasWireframe ? '线框模式' : '实体着色'}</span>
                        </button>
                      </div>
                    </div>
                    <div className="canvas-viewport">
                      <svg viewBox="0 0 320 220" width="100%" style={{ maxWidth: 340 }} role="img" aria-label="3D Isometric Cube Preview">
                        <polygon
                          points="160,26 254,78 160,130 66,78"
                          fill={canvasWireframe ? 'none' : 'var(--accent-bg)'}
                          stroke="var(--accent-ink)"
                          strokeWidth="1.8"
                        />
                        <polygon
                          points="66,78 160,130 160,198 66,146"
                          fill={canvasWireframe ? 'none' : 'rgb(var(--fg) / 0.04)'}
                          stroke="var(--accent-ink)"
                          strokeWidth="1.5"
                          opacity="0.85"
                        />
                        <polygon
                          points="254,78 160,130 160,198 254,146"
                          fill={canvasWireframe ? 'none' : 'rgb(var(--fg) / 0.08)'}
                          stroke="var(--accent-ink)"
                          strokeWidth="1.5"
                          opacity="0.95"
                        />
                        <line x1="160" y1="26" x2="160" y2="198" stroke="var(--accent-ink)" strokeDasharray="3 3" opacity="0.45" />
                      </svg>
                      <div className="diff-hint">
                        <Blocks size={14} trigger="none" />
                        
                      </div>
                    </div>
                  </>
                )}

                {/* TAB 4: LAZY PTY */}
                {stageTab === 'pty' && (
                  selectedWorker ? (
                    <div className="pty-surface">
                      {!proj.ptyMounted[selectedWorker.id] ? (
                        <div className="pty-standby">
                          <Terminal size={26} strokeWidth={1.6} color="var(--accent-ink)" />
                          <div style={{ fontSize: 13, fontWeight: 600 }}>{selectedWorker.slug}</div>
                          <button
                            className="pill-btn emerald"
                            onClick={() => {
                              updateProj((p) => ({ ...p, ptyMounted: { ...p.ptyMounted, [selectedWorker.id]: true } }));
                              notify('终端已打开', 'emerald');
                            }}
                          >
                            <Play size={14} strokeWidth={1.6} />
                            <span>打开终端</span>
                          </button>
                        </div>
                      ) : (
                        <>
                          <div style={{ padding: '8px 12px', borderBottom: '1px solid var(--line-soft)', display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                            <span style={{ fontSize: 12, color: 'var(--ink-secondary)' }}>{selectedWorker.slug}</span>
                            <div style={{ display: 'flex', gap: 4 }}>
                              <button className="ic-btn soft mono" style={{ height: 24, fontSize: 11 }} onClick={() => runPty('git status')}>status</button>
                              <button
                                className="ic-btn"
                                style={{ height: 24, color: 'var(--danger-ink)' }}
                                title="卸载"
                                onClick={() => updateProj((p) => ({ ...p, ptyMounted: { ...p.ptyMounted, [selectedWorker.id]: false } }))}
                              >
                                <X size={14} strokeWidth={1.6} />
                              </button>
                            </div>
                          </div>
                          <div className="pty-lines">
                            {(proj.ptyLogs[selectedWorker.id] ?? [`$ git status -sb`, `## ${selectedWorker.branch}`]).map((l, i) => (
                              <div key={i} style={{ color: l.startsWith('$ ') ? 'var(--accent-ink)' : undefined }}>{l}</div>
                            ))}
                          </div>
                          <div className="pty-input-row">
                            <span className="mono" style={{ color: 'var(--accent-ink)', fontSize: 12 }}>$</span>
                            <input
                              className="pty-input"
                              value={ptyCmd}
                              onChange={(e) => setPtyCmd(e.target.value)}
                              onKeyDown={(e) => e.key === 'Enter' && runPty(ptyCmd)}
                              placeholder="git status / cargo test / clear"
                            />
                          </div>
                        </>
                      )}
                    </div>
                  ) : (
                    <div className="pty-standby">
                      <Terminal size={26} strokeWidth={1.6} color="var(--ink-muted)" trigger="none" />
                      <div style={{ fontSize: 13, color: 'var(--ink-secondary)' }}>开工后可用</div>
                    </div>
                  )
                )}

                {/* TAB 5: INSTALLED EXTENSION PANEL */}
                {stageTab === 'plugin' && activePlugin && (
                  <div className="artifact-stage">
                    <div className="artifact-toolbar">
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7, fontWeight: 600, fontSize: 13.5 }}>
                        <Blocks size={16} strokeWidth={1.6} color="var(--accent-ink)" />
                        <span>{activePlugin.name}</span>
                      </span>
                      <span className="tag emerald">{activePlugin.category}</span>
                    </div>
                    <div style={{ fontSize: 12.5, color: 'var(--ink-secondary)' }}>{activePlugin.desc}</div>
                    <pre className="artifact-src">
                      {activePlugin.id === 'figma-connector'
                        ? `Figma OAuth Connected\nFrames synced: Spotlight-Dark, AppIcon-1024\nDesign Tokens: 18 colors, 6 radii`
                        : `Connected: postgres://localhost:5432/keel_dev (read-only)\nTables: sessions (14), worktrees (4), artifacts (9)`}
                    </pre>
                  </div>
                )}
              </div>

              <footer className="art-foot">
                <button
                  className="ic-btn"
                  title="查看自动验证报告"
                  onClick={(e) => { e.stopPropagation(); setPopover((v) => (v === 'tests' ? null : 'tests')); }}
                >
                  <ShieldCheck size={14} strokeWidth={1.6} color="var(--ok-ink)" />
                  <span className="mono" style={{ fontSize: 11.5, color: 'var(--ok-ink)' }}>{proj.testsLabel}</span>
                </button>

                <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                  <button
                    className="ic-btn soft"
                    style={{ height: 28 }}
                    disabled={!selectedWorker}
                    title={selectedWorker ? `用 ${defaultEditor} 打开` : '开工后可用'}
                    onClick={() => selectedWorker && notify(`已在 ${defaultEditor} 中打开`)}
                  >
                    <ExternalLink size={14} strokeWidth={1.6} />
                    <span className="mono" style={{ fontSize: 11.5 }}>{defaultEditor}</span>
                  </button>
                  <button
                    className="pill-btn ghost"
                    style={{ height: 28, padding: '0 12px' }}
                    disabled={proj.projectState === 'chat' || Boolean(proj.prNumber)}
                    onClick={shipPR}
                  >
                    <GitPullRequest size={14} strokeWidth={1.6} />
                    <span>{proj.prNumber ? `PR #${proj.prNumber}` : '发 PR'}</span>
                  </button>
                </div>
              </footer>
            </aside>
          )}
        </>
      )}
      </div>

      {/* Create Custom Global Specialist Agent Modal */}
      {createAgentOpen && (
        <div className="modal-backdrop" onClick={() => setCreateAgentOpen(false)}>
          <div className="modal-card" style={{ width: 500 }} onClick={(e) => e.stopPropagation()}>
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', padding: '12px 15px', borderBottom: '1px solid var(--line-soft)' }}>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7, fontWeight: 600 }}>
                <Bot size={16} strokeWidth={1.6} color="var(--accent-ink)" />
                <span>新建全局共享智能体</span>
              </span>
              <button className="ic-btn" onClick={() => setCreateAgentOpen(false)}><X size={15} /></button>
            </div>
            <form onSubmit={createGlobalAgent} style={{ padding: 15, display: 'flex', flexDirection: 'column', gap: 11 }}>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                <input
                  autoFocus
                  required
                  className="mono"
                  value={newAgentHandle}
                  onChange={(e) => setNewAgentHandle(e.target.value)}
                  placeholder="代号（如 @ios-debug）"
                  style={{ padding: '8px 10px', borderRadius: 8, border: '1px solid var(--line-mid)', background: 'var(--bg-well)' }}
                />
                <input
                  required
                  value={newAgentName}
                  onChange={(e) => setNewAgentName(e.target.value)}
                  placeholder="名称（如 iOS 性能专家）"
                  style={{ padding: '8px 10px', borderRadius: 8, border: '1px solid var(--line-mid)', background: 'var(--bg-well)' }}
                />
              </div>

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                <span style={{ fontSize: 12, color: 'var(--ink-secondary)' }}>驱动</span>
                <div className="art-seg">
                  <button type="button" className={`art-tab-btn ${newAgentEngine === 'AGY' ? 'active' : ''}`} onClick={() => setNewAgentEngine('AGY')}>
                    <VendorLogo vendor="antigravity" size={14} />
                    <span>Antigravity</span>
                  </button>
                  <button type="button" className={`art-tab-btn ${newAgentEngine === 'CDX' ? 'active' : ''}`} onClick={() => setNewAgentEngine('CDX')}>
                    <VendorLogo vendor="codex" size={14} />
                    <span>Codex</span>
                  </button>
                </div>
              </div>

              <textarea
                rows={3}
                value={newAgentRules}
                onChange={(e) => setNewAgentRules(e.target.value)}
                placeholder="它该怎么做事"
                style={{ padding: '8px 10px', borderRadius: 8, border: '1px solid var(--line-mid)', background: 'var(--bg-well)', resize: 'none' }}
              />

              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 12, color: 'var(--ink-secondary)' }}>能力</span>
                <div className="agent-skill-pills">
                  {plugins
                    .filter((p) => p.installed && p.category !== 'ADE 扩展')
                    .map((p) => {
                      const on = newAgentSkills.includes(p.name);
                      return (
                        <button
                          type="button"
                          key={p.id}
                          className={`tag ${on ? 'emerald' : ''}`}
                          onClick={() =>
                            setNewAgentSkills((prev) => (on ? prev.filter((x) => x !== p.name) : [...prev, p.name]))
                          }
                        >
                          {on && <Check size={11} strokeWidth={1.6} trigger="none" />}
                          <span>{p.name}</span>
                        </button>
                      );
                    })}
                </div>
              </div>

              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                <span style={{ fontSize: 12, color: 'var(--ink-secondary)' }}>记忆范围</span>
                <div className="seg" role="radiogroup" aria-label="记忆范围">
                  {(['off', 'project', 'global'] as const).map((v) => (
                    <button key={v} type="button" role="radio" aria-checked={newAgentMemScope === v} className={`seg-btn ${newAgentMemScope === v ? 'on' : ''}`} onClick={() => setNewAgentMemScope(v)}>
                      {MEM_SCOPE_LABEL[v]}
                    </button>
                  ))}
                </div>
              </div>

              

              <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, paddingTop: 4 }}>
                <button type="button" className="pill-btn ghost" onClick={() => setCreateAgentOpen(false)}>取消</button>
                <button type="submit" className="pill-btn emerald">
                  <Plus size={14} strokeWidth={1.6} />
                  <span>创建并全局生效</span>
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {/* Tests Log Popover */}
      {popover === 'tests' && (
        <div className="popover" onClick={(e) => e.stopPropagation()}>
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', fontWeight: 600, fontSize: 12.5 }}>
            <span>自动验证报告</span>
            <span className="tag emerald mono">{proj.testsLabel}</span>
          </div>
          <div className="mono" style={{ padding: '9px 10px', borderRadius: 8, background: 'var(--bg-well)', fontSize: 11.5, color: 'var(--ink-secondary)', whiteSpace: 'pre-wrap' }}>
            {proj.testsLog}
          </div>
        </div>
      )}

      {/* Command Palette */}
      {cmdOpen && (
        <div className="modal-backdrop" onClick={() => setCmdOpen(false)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '12px 14px', borderBottom: '1px solid var(--line-soft)' }}>
              <Search size={16} strokeWidth={1.6} color="var(--accent-ink)" />
              <input
                autoFocus
                className="cmd-input"
                style={{ flex: 1, border: 'none', outline: 'none', background: 'transparent', fontSize: 13.5 }}
                value={cmdQuery}
                onChange={(e) => { setCmdQuery(e.target.value); setCmdIdx(0); }}
                onKeyDown={(e) => {
                  if (e.key === 'ArrowDown') { e.preventDefault(); setCmdIdx((i) => (i + 1) % Math.max(1, commands.length)); }
                  if (e.key === 'ArrowUp') { e.preventDefault(); setCmdIdx((i) => (i - 1 + Math.max(1, commands.length)) % Math.max(1, commands.length)); }
                  if (e.key === 'Enter' && commands[cmdIdx]) { e.preventDefault(); commands[cmdIdx].run(); }
                }}
                placeholder="搜索或执行"
              />
              <span className="tag mono">ESC</span>
            </div>
            <div style={{ padding: 6, maxHeight: 300, overflowY: 'auto' }}>
              {commands.map((c, i) => (
                <button key={i} className={`cmd-row ${i === cmdIdx ? 'selected' : ''}`} onClick={c.run}>
                  <span>{c.label}</span>
                  <span className="tag mono">{c.hint}</span>
                </button>
              ))}
            </div>
          </div>
        </div>
      )}

      {/* Add Local Repository Picker */}
      {repoModalOpen && (
        <div className="modal-backdrop" onClick={() => setRepoModalOpen(false)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', padding: '12px 15px', borderBottom: '1px solid var(--line-soft)' }}>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7, fontWeight: 600 }}>
                <FolderPlus size={16} strokeWidth={1.6} color="var(--accent-ink)" />
                <span>打开本地仓库</span>
              </span>
              <button className="ic-btn" onClick={() => setRepoModalOpen(false)}><X size={15} /></button>
            </div>
            <form
              onSubmit={(e) => { e.preventDefault(); addWorkspaceRepo(newRepoPath); }}
              style={{ padding: 14, display: 'flex', flexDirection: 'column', gap: 11 }}
            >
              <input
                autoFocus
                required
                value={newRepoPath}
                onChange={(e) => setNewRepoPath(e.target.value)}
                placeholder="选择文件夹"
                className="mono"
                style={{ padding: '8px 10px', borderRadius: 8, border: '1px solid var(--line-mid)', background: 'var(--bg-well)' }}
              />
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                <button type="button" className="starter-chip" onClick={() => addWorkspaceRepo('~/code/keel-mobile')}>
                  keel-mobile
                </button>
                <button type="button" className="starter-chip" onClick={() => addWorkspaceRepo('~/code/mcp-gateway')}>
                  mcp-gateway
                </button>
              </div>
              <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
                <button type="button" className="pill-btn ghost" onClick={() => setRepoModalOpen(false)}>取消</button>
                <button type="submit" className="pill-btn emerald">
                  <FolderPlus size={14} strokeWidth={1.6} />
                  <span>打开仓库</span>
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      <div className="toast-rack" aria-live="polite">
        {toasts.map((t) => (
          <div className="toast-pill" key={t.id}>
            <Shield size={14} color={t.tone === 'emerald' ? 'var(--accent-ink)' : 'var(--warn-ink)'} trigger="none" />
            <span>{t.text}</span>
          </div>
        ))}
      </div>
    </div>
  );
}

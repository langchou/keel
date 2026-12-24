import type {
  AppSettings,
  BootstrapState,
  EngineInfo,
  GlobalAgent,
  KeelExtension,
  McpHubInfo,
  ProjectRun,
  RepoWorkspace,
  ThemeId,
} from '../types/ipc';

import { buildInitialEngines } from './engines';

export { ENGINE_GROUPS, ENGINE_META, ENGINE_ORDER } from './engines';
export type { EngineGroupId, EngineGroupSpec, EngineMeta } from './engines';

export const GLOBAL_SPACE_ID = 'global';

export const THEMES: ReadonlyArray<{
  id: ThemeId;
  name: string;
  sub: string;
  canvasBg: string;
  panelBg: string;
  inkColor: string;
  accentColor: string;
  bg: string;
  accent: string;
}> = [
  {
    id: 'geist',
    name: 'Geist 亮白',
    sub: '纯白 · 像素黑白',
    canvasBg: '#F7F7F8',
    panelBg: '#FFFFFF',
    inkColor: '#171717',
    accentColor: '#171717',
    bg: '#FFFFFF',
    accent: '#171717',
  },
  {
    id: 'linear',
    name: 'Linear 靛蓝',
    sub: '冷黑曜 · 薰衣草靛',
    canvasBg: '#0B0C0E',
    panelBg: '#121316',
    inkColor: '#F2F3F5',
    accentColor: '#7480F5',
    bg: '#121316',
    accent: '#7480F5',
  },
  {
    id: 'vesper',
    name: 'Vesper 暖杏',
    sub: '纯碳黑 · 暖杏桃',
    canvasBg: '#0A0A0A',
    panelBg: '#121212',
    inkColor: '#F0ECE6',
    accentColor: '#FFB87A',
    bg: '#121212',
    accent: '#FFB87A',
  },
  {
    id: 'flexoki',
    name: 'Flexoki 墨青',
    sub: '墨纸黑 · 矿物青',
    canvasBg: '#100F0F',
    panelBg: '#181716',
    inkColor: '#CECDC3',
    accentColor: '#43B8AD',
    bg: '#181716',
    accent: '#43B8AD',
  },
];

/** Fresh ADE startup carries zero pre-seeded fake repositories. */
export const INITIAL_REPOS: RepoWorkspace[] = [];

/** Fresh ADE startup carries zero pre-seeded default bots/agents. */
export const INITIAL_GLOBAL_AGENTS: GlobalAgent[] = [];

/** Only real working built-in ADE panels are pre-installed. */
export const INITIAL_EXTENSIONS: KeelExtension[] = [
  {
    id: 'swarm-orchestrator',
    name: 'Swarm 多智能体协同',
    category: 'ADE 扩展',
    author: 'keel',
    desc: '按隔离 Worktree 并行调度多个 ACP 智能体并在共享留言板协同',
    installed: true,
    panelEnabled: true,
  },
];

/** Fresh ADE startup carries zero pre-seeded fake conversations. */
export const INITIAL_PROJECTS: ProjectRun[] = [];

export const INITIAL_SETTINGS: AppSettings = {
  theme: 'geist',
  defaultEditor: 'Zed',
  autoInternalAlign: true,
  permissionMode: 'auto_edits',
  defaultEngine: 'AGY',
  acpOverrides: {},
  customAcpAgents: [],
  dataDir: '~/.keel',
  configPath: '~/.keel/config.toml',
  autoCheckUpdates: true,
  autoInstallUpdates: false,
  updateGiteaUrl: 'https://github.com',
  updateGiteaRepo: 'langchou/keel',
  updateGiteaToken: null,
  updateIncludePrerelease: false,
  pushWebhookUrl: null,
  queueFollowUpsWhileBusy: true,
  embeddedKernelFallback: false,
};

export const INITIAL_ENGINES: EngineInfo[] = buildInitialEngines();

export const INITIAL_MCP_HUB: McpHubInfo = {
  running: false,
  url: '',
  port: 0,
  bridgeBinary: null,
  tools: [],
  connectedSessions: 0,
};

export function createEmptyDraftThread(repo = GLOBAL_SPACE_ID, id = 'draft-welcome'): ProjectRun {
  return {
    id,
    slug: '新对话',
    repo,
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
}

export function createSeedBootstrapState(): BootstrapState {
  return {
    repos: structuredClone(INITIAL_REPOS),
    projects: structuredClone(INITIAL_PROJECTS),
    globalAgents: structuredClone(INITIAL_GLOBAL_AGENTS),
    extensions: structuredClone(INITIAL_EXTENSIONS),
    settings: structuredClone(INITIAL_SETTINGS),
    engines: structuredClone(INITIAL_ENGINES),
    mcpHub: structuredClone(INITIAL_MCP_HUB),
  };
}

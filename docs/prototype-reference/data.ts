export type WorkerStatus = 'done' | 'run' | 'gate' | 'wait';
export type EngineId = 'AGY' | 'CDX' | 'CLD' | 'OPC' | 'GOS' | 'GEM';
export type StageTab = 'review' | 'artifact' | 'swarm' | 'browser' | 'sidechat' | 'ios' | 'canvas' | 'pty' | 'plugin';

export interface WorkerNode {
  id: string;
  stage: 1 | 2 | 3;
  group: string;
  slug: string;
  engine: EngineId;
  branch: string;
  status: WorkerStatus;
  elapsed: string;
  deps: string[];
  add: number;
  del: number;
}

export interface SwarmBoardPost {
  id: string;
  from: string;
  engine: EngineId;
  time: string;
  text: string;
}

export interface SwarmSnapshot {
  id: string;
  label: string;
  time: string;
  worker: string;
  caption: string;
  kind: 'ui' | 'diff' | 'test';
}

export interface AutoStep {
  id: string;
  actors: EngineId[];
  tag: string;
  summary: string;
  time: string;
}

export interface DiffLine {
  ln: number;
  kind: 'ctx' | 'add' | 'del';
  code: string;
}

export interface DiffFile {
  path: string;
  short: string;
  summary: string;
  workerId: string;
  add: number;
  del: number;
  lines: DiffLine[];
}

export interface InlineNote {
  id: string;
  fileIdx: number;
  line: number;
  author: string;
  text: string;
  dispatched: boolean;
}

export interface LivingArtifact {
  id: string;
  title: string;
  kind: 'ui' | 'image' | 'diagram' | 'doc';
  badge: string;
  version: string;
  source: string;
}

export type PluginCategory = 'MCP' | 'Skill' | '连接器' | 'ADE 扩展';

export interface KeelPlugin {
  id: string;
  name: string;
  category: PluginCategory;
  author: string;
  desc: string;
  installed: boolean;
  connected?: boolean;
  panelEnabled?: boolean;
}

export interface AgentMemoryItem {
  id: string;
  scope: string;
  text: string;
}

export interface GlobalAgent {
  id: string;
  handle: string;
  name: string;
  engine: EngineId;
  role: string;
  instructions: string;
  autoTrigger: string | null;
  skills: string[];
  /** off = stateless · project = remembers inside the repo it is summoned in · global = shared across projects */
  memoryScope: MemoryScope;
  /** only used when memoryScope === 'global' */
  memoryProjects: 'all' | string[];
  memoryItems: AgentMemoryItem[];
}

export type MemoryScope = 'off' | 'project' | 'global';

export type StreamItem =
  | { id: string; type: 'user'; time: string; text: string; mention?: string }
  | { id: string; type: 'assistant'; engine: EngineId; author?: string; badge?: string; time: string; text: string; artifactId?: string; artifactIds?: string[]; memoryRefs?: string[]; memoryWrite?: { id: string; text: string; undone?: boolean } }
  | {
      id: string;
      type: 'plan_proposal';
      title: string;
      summary: string;
      suggestedSlug: string;
      launched: boolean;
    }
  | {
      id: string;
      type: 'auto_summary';
      headline: string;
      duration: string;
      steps: AutoStep[];
    }
  | {
      id: string;
      type: 'deliverable';
      time: string;
      text: string;
      filesCount: number;
      add: number;
      del: number;
      testsSummary: string;
      artifactId?: string;
    }
  | {
      id: string;
      type: 'product_decision';
      title: string;
      options: Array<{ id: string; label: string; primary?: boolean }>;
      resolved: string | null;
    };

export interface ProjectRun {
  id: string;
  slug: string;
  repo: string;
  projectState: 'chat' | 'ready' | 'decision' | 'running' | 'shipped';
  ambient: 'emerald' | 'amber';
  selectedWorkerId: string;
  activeFileIdx: number;
  prNumber: number | null;
  testsLabel: string;
  testsLog: string;
  swarmGoal?: string;
  swarmBoard?: SwarmBoardPost[];
  swarmSnapshots?: SwarmSnapshot[];
  artifacts: LivingArtifact[];
  workers: WorkerNode[];
  ptyMounted: Record<string, boolean>;
  ptyLogs: Record<string, string[]>;
  files: DiffFile[];
  notes: InlineNote[];
  stream: StreamItem[];
}

export const GLOBAL_SPACE_ID = 'global';

export interface Repo {
  id: string;
  short: string;
  name: string;
  accent: string;
  /** project memory firewall: no agent may carry this repo's content into cross-project memory */
  firewall?: boolean;
}

export const REPOS: Repo[] = [
  { id: 'keel-core', short: 'K', name: 'keel-core', accent: 'var(--accent-ink)' },
  { id: 'agy-sdk', short: 'A', name: 'agy-sdk', accent: 'var(--warn-ink)' },
  { id: 'keel-docs', short: 'D', name: 'keel-docs', accent: 'var(--ok-ink)', firewall: true },
];

export const INITIAL_GLOBAL_AGENTS: GlobalAgent[] = [
  {
    id: 'agent-reviewer',
    handle: '@reviewer',
    name: '全局代码审查官',
    engine: 'CDX',
    role: '异构交叉审查（Codex），聚焦并发锁、边界错误与回滚安全',
    instructions: '只读审查 Diff，优先抓并发锁竞争、空值/断连资源泄漏与回归缺口，忽略纯格式吹毛求疵。',
    autoTrigger: 'auto',
    skills: ['GitHub MCP', 'Chrome DevTools MCP'],
    memoryScope: 'global',
    memoryProjects: 'all',
    memoryItems: [
      { id: 'm1', scope: 'keel-core 与 agy-sdk', text: 'AcpRouter 断连事件 SessionClosed 已携带 worktree_id，SDK 端解析需保持向后兼容' },
      { id: 'm2', scope: '全局偏好', text: '所有 Rust 异步上下文禁用 std::sync::Mutex，一律使用 tokio::sync::RwLock' },
      { id: 'm3', scope: 'keel-core', text: 'codex-acp 优先探测本地二进制，严禁静默阻塞在 npx 下载' },
    ],
  },
  {
    id: 'agent-designer',
    handle: '@designer',
    name: '视觉与交互设计师',
    engine: 'AGY',
    role: '产出交互 HTML 设计稿、图标视觉图与界面 Taste 验收',
    instructions: '遵循 Geist 亮白克制美学，减少冗余文字，优先用图标和留白建立层级。',
    autoTrigger: null,
    skills: ['impeccable', 'Figma'],
    memoryScope: 'global',
    memoryProjects: ['keel-core', 'agy-sdk'],
    memoryItems: [
      { id: 'm4', scope: '全局审美', text: '拒绝刺眼荧光绿和多余装饰文字；统一用 kubai-icons-react/line 图标体系' },
      { id: 'm5', scope: 'keel-core 与 clip-vault', text: '自用桌面工具统一 Geist 亮白 + 常驻可收拢左侧栏' },
    ],
  },
  {
    id: 'agent-architect',
    handle: '@architect',
    name: '跨项目架构顾问',
    engine: 'AGY',
    role: '技术选型、轻量 Tauri/ACP 架构权衡与系统拓扑草图',
    instructions: '坚持微内核 + 插件扩展原则，拒绝无必要的重型依赖，先画结构图再谈细节。',
    autoTrigger: null,
    skills: ['tauri-v2-craft'],
    memoryScope: 'global',
    memoryProjects: 'all',
    memoryItems: [
      { id: 'm6', scope: '跨项目', text: '多仓库均共享统一 ACP JSON-RPC 2.0 帧协议与内嵌 Orchestrator MCP 总线' },
      { id: 'm7', scope: '全局偏好', text: '桌面端优先 Tauri v2 + SQLite FTS5，常驻内存严格压在 60MB 以内' },
    ],
  },
  {
    id: 'agent-security',
    handle: '@security',
    name: '安全红线审计官',
    engine: 'CDX',
    role: '只读审计权限越界、密钥泄露、命令注入与依赖风险',
    instructions: '严查鉴权绕过、命令拼接注入与路径逃逸，发现高危项直接阻断合并。',
    autoTrigger: 'auto',
    skills: ['GitHub MCP'],
    memoryScope: 'project',
    memoryProjects: 'all',
    memoryItems: [
      { id: 'm8', scope: 'keel-core 与 agy-sdk', text: 'Webhook 验签统一升级 Ed25519，禁止明文日志打印任何 Token 或凭证' },
    ],
  },
];

export const INITIAL_PLUGINS: KeelPlugin[] = [
  {
    id: 'swarm-orchestrator',
    name: 'Swarm 多代理协同',
    category: 'ADE 扩展',
    author: 'keel',
    desc: '多个智能体分工协作',
    installed: true,
    panelEnabled: true,
  },
  {
    id: 'browser-stage',
    name: '内置浏览器',
    category: 'ADE 扩展',
    author: 'keel',
    desc: '在右栏预览网页',
    installed: true,
    panelEnabled: true,
  },
  {
    id: 'ios-debug-stage',
    name: 'iOS 模拟器 & 调试',
    category: 'ADE 扩展',
    author: 'apple-dev',
    desc: '在右栏调试 iOS 应用',
    installed: true,
    panelEnabled: true,
  },
  {
    id: 'canvas-3d-stage',
    name: '画板 & 3D 建模预览',
    category: 'ADE 扩展',
    author: 'creative',
    desc: '白板与 3D 预览',
    installed: true,
    panelEnabled: true,
  },
  {
    id: 'github-mcp',
    name: 'GitHub MCP',
    category: 'MCP',
    author: 'official',
    desc: '读写 PR 与 Issue',
    installed: true,
  },
  {
    id: 'chrome-devtools-mcp',
    name: 'Chrome DevTools MCP',
    category: 'MCP',
    author: 'official',
    desc: '检查真实页面渲染',
    installed: true,
  },
  {
    id: 'postgres-mcp',
    name: 'Postgres Explorer',
    category: 'MCP',
    author: 'community',
    desc: '只读查询数据库',
    installed: false,
    panelEnabled: true,
  },
  {
    id: 'impeccable-skill',
    name: 'impeccable',
    category: 'Skill',
    author: 'design',
    desc: '界面设计规范',
    installed: true,
  },
  {
    id: 'tauri-v2-skill',
    name: 'tauri-v2-craft',
    category: 'Skill',
    author: 'rust',
    desc: 'Tauri 开发规范',
    installed: true,
  },
  {
    id: 'figma-connector',
    name: 'Figma',
    category: '连接器',
    author: 'OAuth',
    desc: '读取 Figma 设计稿',
    installed: true,
    connected: false,
    panelEnabled: true,
  },
  {
    id: 'linear-connector',
    name: 'Linear',
    category: '连接器',
    author: 'OAuth',
    desc: '同步 Issue 状态',
    installed: true,
    connected: true,
  },
  {
    id: 'slack-connector',
    name: 'Slack',
    category: '连接器',
    author: 'OAuth',
    desc: '需要你时发消息提醒',
    installed: false,
    connected: false,
  },
  {
    id: 'claude-code-acp',
    name: 'Claude Code',
    category: 'ADE 扩展',
    author: 'acp',
    desc: '接入 Claude Code',
    installed: false,
  },
];

export const INITIAL_PROJECTS: ProjectRun[] = [
  {
    id: 'acp-core',
    slug: 'acp-core',
    repo: 'keel-core',
    projectState: 'ready',
    ambient: 'emerald',
    selectedWorkerId: 'T2',
    activeFileIdx: 0,
    prNumber: null,
    testsLabel: '42/42',
    testsLog: 'clippy: 0 warnings\ncargo check: ok\ncargo test: 42 passed, 0 failed (1.8s)\n@reviewer (Codex): 0 blocking issues',
    swarmGoal: '并行交付 ACP 双引擎调度层（路由、端口回收、CoW 克隆），并完成 @reviewer 交叉审查闭环',
    swarmBoard: [
      { id: 'sb1', from: 'coordinator', engine: 'AGY', time: '23:38', text: '已拆分 2 个并行工作组（核心调度 / 底层隔离），完成后交由全局 @reviewer 验收。' },
      { id: 'sb2', from: 'acp-router', engine: 'AGY', time: '23:40', text: '@port-pool 已在 SessionClosed 透传 worktree_id，断连即可自动释放本地资源。' },
      { id: 'sb3', from: '@reviewer', engine: 'CDX', time: '23:41', text: '审出 2 处边界（锁阻塞与离线启动），acp-router 已自愈修复，42/42 测试全绿。' },
    ],
    swarmSnapshots: [
      { id: 'sn1', label: '01 · 调度拓扑对齐', time: '23:39', worker: 'acp-router', caption: '读写锁切换与异步通道结构锁定', kind: 'diff' },
      { id: 'sn2', label: '02 · 状态卡片视觉稿', time: '23:40', worker: '@designer', caption: '产出双引擎延迟监控卡片 v2', kind: 'ui' },
      { id: 'sn3', label: '03 · 42/42 回归通过', time: '23:41', worker: '@reviewer', caption: 'Codex 交叉审查清零，可发 PR', kind: 'test' },
    ],
    artifacts: [
      {
        id: 'art-acp-ui',
        title: '状态卡片设计稿',
        kind: 'ui',
        badge: '设计稿 · HTML',
        version: 'v2',
        source: `<section class="status-card">
  <header>
    <span class="dot emerald"></span>
    <strong>AcpRouter · Dual Engine</strong>
    <span class="pill">42/42 pass</span>
  </header>
  <div class="metrics">
    <div><label>Antigravity</label><b>18 ms</b></div>
    <div><label>@reviewer (Codex)</label><b>0 issues</b></div>
    <div><label>Worktrees</label><b>3 isolated</b></div>
  </div>
</section>`,
      },
      {
        id: 'art-acp-arch',
        title: 'ACP 双引擎调度架构',
        kind: 'diagram',
        badge: '架构图 · SVG',
        version: 'v2',
        source: `flowchart LR
  UI[Keel Shell] -->|JSON-RPC stdio| Router[AcpRouter · RwLock]
  Router --> AGY[agy acp · Primary]
  Router --> CDX[codex-acp · @reviewer]
  Router -. SessionClosed .-> Pool[Auto Resource Cleanup]`,
      },
      {
        id: 'art-acp-doc',
        title: '验收说明报告',
        kind: 'doc',
        badge: '文档 · MD',
        version: 'v2',
        source: `# ACP 双引擎调度层交付摘要\n\n- 读写锁并发安全：dispatch() 切换 tokio::sync::RwLock\n- 断连自动清理：SessionClosed 携带 worktree_id 自动回收资源\n- 离线兜底：优先命中本地 codex-acp 二进制`,
      },
    ],
    workers: [
      { id: 'T1', stage: 1, group: '编排', slug: 'plan', engine: 'AGY', branch: 'main', status: 'done', elapsed: '34s', deps: [], add: 0, del: 0 },
      { id: 'T2', stage: 2, group: '核心调度', slug: 'acp-router', engine: 'AGY', branch: 'wt/acp-router', status: 'done', elapsed: '2m14s', deps: ['T1'], add: 142, del: 38 },
      { id: 'T3', stage: 2, group: '底层隔离', slug: 'port-pool', engine: 'CDX', branch: 'wt/port-pool', status: 'done', elapsed: '1m26s', deps: ['T1'], add: 64, del: 11 },
      { id: 'T4', stage: 2, group: '底层隔离', slug: 'cow-clone', engine: 'AGY', branch: 'wt/cow-clone', status: 'done', elapsed: '1m52s', deps: ['T1'], add: 76, del: 9 },
      { id: 'T5', stage: 3, group: '全局验收', slug: '@reviewer', engine: 'CDX', branch: 'wt/verify', status: 'done', elapsed: '48s', deps: ['T2', 'T3', 'T4'], add: 0, del: 0 },
    ],
    ptyMounted: {},
    ptyLogs: {
      T2: ['$ git status -sb', '## wt/acp-router...main [ahead 3]', '$ cargo test -q', '42 passed; 0 failed (1.8s)'],
    },
    files: [
      {
        path: 'src-tauri/src/acp/router.rs',
        short: 'router.rs',
        summary: '切换异步读写锁防阻塞，会话断开时携带 worktree_id 自动清理后台进程与端口',
        workerId: 'T2',
        add: 88,
        del: 21,
        lines: [
          { ln: 83, kind: 'ctx', code: 'impl AcpRouter {' },
          { ln: 84, kind: 'ctx', code: '  pub async fn dispatch(&self, id: &str, req: RpcRequest) -> Result<()> {' },
          { ln: 85, kind: 'del', code: '-   let tx = self.sessions.lock().unwrap().get(id).cloned();' },
          { ln: 85, kind: 'add', code: '+   let tx = self.sessions.read().await.get(id).cloned();' },
          { ln: 86, kind: 'add', code: '+   let ch = tx.ok_or_else(|| AcpError::closed(id))?;' },
          { ln: 87, kind: 'add', code: '+   ch.send(req).await.map_err(|_| AcpError::closed(id))?;' },
          { ln: 88, kind: 'ctx', code: '    Ok(())' },
          { ln: 89, kind: 'ctx', code: '  }' },
          { ln: 90, kind: 'ctx', code: '' },
          { ln: 91, kind: 'add', code: '+   pub async fn close_session(&self, id: &str) {' },
          { ln: 92, kind: 'add', code: '+     if let Some(ch) = self.sessions.write().await.remove(id) {' },
          { ln: 93, kind: 'add', code: '+       self.ports.release(ch.worktree_id()).await;' },
          { ln: 94, kind: 'add', code: '+     }' },
          { ln: 95, kind: 'add', code: '+   }' },
          { ln: 96, kind: 'ctx', code: '}' },
        ],
      },
      {
        path: 'src-tauri/src/acp/codex_adapter.rs',
        short: 'codex_adapter.rs',
        summary: '优先使用本地 codex-acp 二进制，离线启动零等待',
        workerId: 'T2',
        add: 54,
        del: 17,
        lines: [
          { ln: 40, kind: 'ctx', code: 'pub async fn spawn_codex(worktree: &Path) -> Result<Child> {' },
          { ln: 41, kind: 'del', code: '- let child = Command::new("codex").arg("exec").spawn()?;' },
          { ln: 42, kind: 'add', code: '+ let bin = resolve_local_bin("codex-acp").unwrap_or("npx");' },
          { ln: 43, kind: 'add', code: '+ let child = Command::new(bin)' },
          { ln: 44, kind: 'add', code: '+   .current_dir(worktree)' },
          { ln: 45, kind: 'add', code: '+   .stdin(Stdio::piped())' },
          { ln: 46, kind: 'add', code: '+   .spawn()?;' },
          { ln: 47, kind: 'add', code: '+ self.bind_stdio(worktree, child).await' },
          { ln: 48, kind: 'ctx', code: '}' },
        ],
      },
      {
        path: 'src-tauri/src/ports/pool.rs',
        short: 'pool.rs',
        summary: '隔离 Worktree 动态探测并分配无冲突本地端口',
        workerId: 'T3',
        add: 64,
        del: 11,
        lines: [
          { ln: 21, kind: 'add', code: '+ pub fn allocate_free_port(start: u16, end: u16) -> Option<u16> {' },
          { ln: 22, kind: 'add', code: '+   (start..=end).find(|&p| {' },
          { ln: 23, kind: 'add', code: '+     TcpListener::bind(("127.0.0.1", p)).is_ok()' },
          { ln: 24, kind: 'add', code: '+   })' },
          { ln: 25, kind: 'add', code: '+ }' },
        ],
      },
    ],
    notes: [],
    stream: [
      { id: 'u1', type: 'user', time: '23:38', text: '并行实现 ACP 双引擎调度层（路由、端口池、CoW 克隆），交给 @reviewer 交叉审查通过后给我验收。' },
      {
        id: 'auto1',
        type: 'auto_summary',
        headline: '5 个智能体协作完成，@reviewer 复审通过',
        duration: '3m18s',
        steps: [
          { id: 'st1', actors: ['AGY'], tag: 'Swarm', summary: '拆成 3 块并行实现', time: '23:38' },
          { id: 'st2', actors: ['AGY', 'CDX'], tag: '对齐', summary: '智能体之间自行对齐了接口', time: '23:40' },
          { id: 'st3', actors: ['CDX', 'AGY'], tag: '@reviewer', summary: '发现 2 处问题，已修复，测试全部通过', time: '23:41' },
        ],
      },
      {
        id: 'del1',
        type: 'deliverable',
        time: '23:41',
        text: '`agy acp` / `codex-acp` 统一路由、断连自动回收与跨平台 CoW 克隆已完成，@reviewer 复审无阻塞项。',
        filesCount: 3,
        add: 206,
        del: 49,
        testsSummary: '42/42',
        artifactId: 'art-acp-ui',
      },
    ],
  },
  {
    id: 'webhook-v2',
    slug: 'webhook-v2',
    repo: 'keel-core',
    projectState: 'decision',
    ambient: 'amber',
    selectedWorkerId: 'W2',
    activeFileIdx: 0,
    prNumber: null,
    testsLabel: '16/16',
    testsLog: 'waiting for product compatibility choice before final build',
    swarmGoal: '升级 Webhook Ed25519 验签与指数退避重试队列',
    swarmBoard: [
      { id: 'wsb1', from: 'signer', engine: 'AGY', time: '23:21', text: 'Ed25519 新版验签完成，需人类拍板旧版 HMAC 签名头是否保留 30 天双轨兼容。' },
    ],
    artifacts: [
      {
        id: 'art-webhook-flow',
        title: 'Webhook 双轨验签流程',
        kind: 'diagram',
        badge: '架构图 · SVG',
        version: 'v1',
        source: `flowchart TD\n  Req[Incoming Webhook] --> H{x-keel-sig-v2?}\n  H -->|Yes| V2[Ed25519 Verify]\n  H -->|No| Policy{30天兼容开关}`,
      },
    ],
    workers: [
      { id: 'W1', stage: 1, group: '编排', slug: 'plan', engine: 'AGY', branch: 'main', status: 'done', elapsed: '18s', deps: [], add: 0, del: 0 },
      { id: 'W2', stage: 2, group: '核心实现', slug: 'signer', engine: 'AGY', branch: 'wt/webhook-sign', status: 'gate', elapsed: '1m08s', deps: ['W1'], add: 84, del: 12 },
      { id: 'W3', stage: 2, group: '核心实现', slug: 'retry-q', engine: 'CDX', branch: 'wt/retry-queue', status: 'run', elapsed: '52s', deps: ['W1'], add: 51, del: 6 },
      { id: 'W4', stage: 3, group: '全局验收', slug: '@reviewer', engine: 'CDX', branch: 'wt/webhook-verify', status: 'wait', elapsed: 'queue', deps: ['W2', 'W3'], add: 0, del: 0 },
    ],
    ptyMounted: {},
    ptyLogs: {},
    files: [
      {
        path: 'src/webhook/signer.ts',
        short: 'signer.ts',
        summary: 'Ed25519 新版验签入口，待你拍板旧版 HMAC 兼容策略',
        workerId: 'W2',
        add: 84,
        del: 12,
        lines: [
          { ln: 19, kind: 'add', code: '+ export function verifySignature(headers: Headers, payload: string) {' },
          { ln: 20, kind: 'add', code: '+   if (headers.get("x-keel-sig-v2")) return verifyV2(headers, payload);' },
          { ln: 21, kind: 'add', code: '+   return ALLOW_LEGACY_V1 ? verifyV1(headers, payload) : false;' },
          { ln: 22, kind: 'add', code: '+ }' },
        ],
      },
    ],
    notes: [],
    stream: [
      { id: 'wu1', type: 'user', time: '23:20', text: '把 Webhook 签名升级到 Ed25519 并加上指数退避重试。' },
      {
        id: 'wauto',
        type: 'auto_summary',
        headline: '3 个智能体进行中，有 1 件事需要你决定',
        duration: '1m08s',
        steps: [
          { id: 'wst1', actors: ['AGY', 'CDX'], tag: '并行', summary: '内部已对齐，等你决定兼容策略', time: '23:21' },
        ],
      },
      {
        id: 'wdg',
        type: 'product_decision',
        title: '旧版 HMAC 签名头是否保留 30 天双轨兼容？',
        options: [
          { id: 'compat', label: '保留 30 天兼容', primary: true },
          { id: 'cutover', label: '直接切新版' },
        ],
        resolved: null,
      },
    ],
  },
  {
    id: 'clip-idea',
    slug: '离线剪贴板构想',
    repo: 'global',
    projectState: 'chat',
    ambient: 'emerald',
    selectedWorkerId: '',
    activeFileIdx: 0,
    prNumber: null,
    testsLabel: '—',
    testsLog: '自由空间对话，尚未绑定本地仓库。',
    artifacts: [
      {
        id: 'art-clip-ui',
        title: 'ClipVault 浮窗设计稿',
        kind: 'ui',
        badge: '设计稿 · Live',
        version: 'v1',
        source: `<div class="spotlight-panel">
  <input placeholder="搜索代码片段、截图或链接... (⌘⇧V)" />
  <ul class="clip-list">
    <li class="active"><span>Rust</span> self.sessions.read().await</li>
    <li><span>Image</span> keel-desktop.png · 1440×900</li>
    <li><span>URL</span> https://agentclientprotocol.com</li>
  </ul>
</div>`,
      },
      {
        id: 'art-clip-icon',
        title: '应用图标视觉稿',
        kind: 'image',
        badge: '视觉图 · Icon',
        version: 'v1',
        source: `asset: clipvault-app-icon.svg (1024×1024 macOS squircle · obsidian glass + emerald prism)`,
      },
      {
        id: 'art-clip-arch',
        title: 'ClipVault 本地架构',
        kind: 'diagram',
        badge: '架构图 · SVG',
        version: 'v1',
        source: `flowchart LR\n  OS[macOS Pasteboard] --> Watch[Rust Watcher]\n  Watch --> DB[(SQLite FTS5)]\n  DB --> UI[Tauri Spotlight UI]`,
      },
    ],
    workers: [],
    ptyMounted: {},
    ptyLogs: {},
    files: [],
    notes: [],
    stream: [
      { id: 'cu1', type: 'user', time: '23:10', text: '想做一个极轻的本地离线剪贴板，支持代码片段和图片秒搜，先别建目录，先让 @designer 出浮窗设计稿和图标视觉看看感觉。' },
      {
        id: 'ca1',
        type: 'assistant',
        engine: 'AGY',
        author: '@designer',
        badge: '全局设计官',
        time: '23:11',
        text: '按 `Tauri v2` + `SQLite FTS5` 出了三份 Artifact：浮窗交互稿、macOS 图标和本地架构草图。点开即可在右侧体验，方向对味就直接开工。',
        artifactId: 'art-clip-ui',
        artifactIds: ['art-clip-ui', 'art-clip-icon', 'art-clip-arch'],
        memoryRefs: ['m4', 'm5'],
        memoryWrite: { id: 'mw1', text: '剪贴板类工具统一用 ⌘⇧V 唤起' },
      },
      {
        id: 'cp1',
        type: 'plan_proposal',
        title: '方向定了，开工吗？',
        summary: '新建 clip-vault 项目，交给智能体并行实现。',
        suggestedSlug: 'clip-vault',
        launched: false,
      },
    ],
  },
  {
    id: 'frame-bench',
    slug: 'frame-bench',
    repo: 'agy-sdk',
    projectState: 'running',
    ambient: 'emerald',
    selectedWorkerId: 'B2',
    activeFileIdx: 0,
    prNumber: null,
    testsLabel: 'running',
    testsLog: 'criterion: benchmarking stdio frame decode…',
    artifacts: [],
    workers: [
      { id: 'B1', stage: 1, group: '编排', slug: 'plan', engine: 'AGY', branch: 'main', status: 'done', elapsed: '12s', deps: [], add: 0, del: 0 },
      { id: 'B2', stage: 2, group: '实现', slug: 'bench-decode', engine: 'CLD', branch: 'wt/bench-decode', status: 'run', elapsed: '1m10s', deps: ['B1'], add: 46, del: 3 },
      { id: 'B3', stage: 3, group: '全局验收', slug: '@reviewer', engine: 'CDX', branch: 'wt/bench-verify', status: 'wait', elapsed: 'queue', deps: ['B2'], add: 0, del: 0 },
    ],
    ptyMounted: {},
    ptyLogs: {},
    files: [],
    notes: [],
    stream: [
      { id: 'fu1', type: 'user', time: '23:30', text: '给 stdio 帧解码补一组基准测试，对比 serde_json 和 simd-json。' },
      {
        id: 'fauto',
        type: 'auto_summary',
        headline: 'Claude Code 正在写基准，完成后交给 @reviewer',
        duration: '1m10s',
        steps: [
          { id: 'fst1', actors: ['AGY'], tag: '拆解', summary: '拆成实现与复审两步，实现交给 Claude Code', time: '23:30' },
          { id: 'fst2', actors: ['CLD'], tag: '实现', summary: '已写好 criterion 基准骨架，正在跑首轮数据', time: '23:31' },
        ],
      },
    ],
  },
  {
    id: 'acp-client',
    slug: 'acp-client',
    repo: 'agy-sdk',
    projectState: 'ready',
    ambient: 'emerald',
    selectedWorkerId: 'S2',
    activeFileIdx: 0,
    prNumber: 41,
    testsLabel: '16/16',
    testsLog: 'pytest: 16 passed (0.9s)',
    artifacts: [],
    workers: [
      { id: 'S1', stage: 1, group: '编排', slug: 'plan', engine: 'AGY', branch: 'main', status: 'done', elapsed: '20s', deps: [], add: 0, del: 0 },
      { id: 'S2', stage: 2, group: '实现', slug: 'stdio-frame', engine: 'AGY', branch: 'wt/stdio-frame', status: 'done', elapsed: '1m02s', deps: ['S1'], add: 94, del: 12 },
      { id: 'S3', stage: 3, group: '全局验收', slug: '@reviewer', engine: 'CDX', branch: 'wt/acp-tests', status: 'done', elapsed: '31s', deps: ['S2'], add: 0, del: 0 },
    ],
    ptyMounted: {},
    ptyLogs: {},
    files: [
      {
        path: 'src/agy_sdk/acp/transport.py',
        short: 'transport.py',
        summary: '异步 JSON-RPC stdio 帧读取与 UTF-8 安全解码',
        workerId: 'S2',
        add: 94,
        del: 12,
        lines: [
          { ln: 14, kind: 'add', code: '+ async def read_frame(reader: StreamReader) -> dict:' },
          { ln: 15, kind: 'add', code: '+     return json.loads((await reader.readline()).decode("utf-8"))' },
        ],
      },
    ],
    notes: [],
    stream: [
      { id: 'su1', type: 'user', time: '22:50', text: '给 agy-sdk 补齐异步 ACP stdio 帧解析并跑通回归。' },
      {
        id: 'sauto',
        type: 'auto_summary',
        headline: '已完成并提交 PR #41',
        duration: '1m53s',
        steps: [
          { id: 'sst1', actors: ['AGY', 'CDX'], tag: '完成', summary: '实现完成，@reviewer 复审通过', time: '22:52' },
        ],
      },
    ],
  },
];

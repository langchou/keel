# Keel 主管 Bot 推荐工作流与 Bot Group — 产品与系统架构方案

> **文档状态**：方案评审稿（Draft for Review）  
> **目标版本**：v0.5.x（分期交付）  
> **适用范围**：Desktop Workbench（`src/` + `src-tauri/`）、`keel-server` 与 Personal Mesh（`crates/keel-mesh`）、后续同步至 iOS Companion（`apps/ios/KeelMobile`）  
> **关联文档**：[ARCHITECTURE_AND_PRODUCT.md](./ARCHITECTURE_AND_PRODUCT.md)、[PERSONAL_MESH_ARCHITECTURE.md](./PERSONAL_MESH_ARCHITECTURE.md)、[KEEL_MESH_PROTOCOL_SPEC.md](./KEEL_MESH_PROTOCOL_SPEC.md)

---

## 1. 产品背景与核心主张

### 1.1 现状痛点
在当前多仓库、多引擎、多设备的研发日常里，用户仍被迫承担「人工调度员」角色：
1. **频繁管理底层树结构**：用户每次做事都要先在左侧栏找对应 `Project`，再决定复用还是新建 `Session`，再切引擎/模型，跨 2–3 个仓库或远端机器并行推进时心智割裂严重。
2. **内置 `Keel` 定位错位**：当前内置 `Keel (@keel)` 被放进 `Bot` 列表下（需要展开 `Bot → Keel → 主聊天` 才能发消息），且工具权限仅限 4 个配置调优工具，既占用了用户专职 Bot 的心智空间，又无法真正调度全局工作。
3. **编排底座与交互断层**：Rust 微内核已经具备异步子线程委派（`delegate_task` + 自动唤醒父线程）、Shared Bot、Personal Mesh 流式远端执行（`execute_remote_bot_acp_turn`）与底部单步问询面板（`AskQuestionsCard`），但 `delegate_task` 尚未支持**跨本地仓库指定 `repo`**、**跨专职 Bot 统一路由**与**跨 Mesh 节点按能力分发**。

### 1.2 核心产品主张：「主管 Bot 推荐工作流」
Keel 主推的工作流不是要求用户手工管理左侧的 Project 和 Session，而是**由用户自主创建一个「主管 Bot（Chief / Supervisor Bot）」作为日常单一总控入口**：
- **用户只面向一个总管入口**：用自然语言把跨项目需求、并行排查、运维巡检、跨机器构建统一交代给主管 Bot；
- **主管负责拆解、路由、盯进度与收口**：
  - 涉及具体代码库 → 自动选定目标本地 Repo 并按需创建独立 Git Worktree 派发编码子线程，完成后回收 Diff 与测试结果；
  - 涉及专长领域或常驻职责 → 路由给用户已建的专职 Bot（前端、后端、PR 审查、服务器巡检等）并行推进并汇总；
  - 涉及多角色临时对齐（如需求评审）→ 在聊天中随时拉一个 **临时 Bot Group**（例如「主管 + 需求评审员」），用户只需与评审员多轮对齐需求，主管**静默旁听、零推理消耗**，对齐完毕点名主管即可无缝承接全部上下文开始分发；
  - 涉及异构环境（如 macOS/Xcode、公网 Linux 服务器、GPU 主机）→ 通过 Personal Mesh 自动分派到匹配能力的远端节点；
  - 遇到真正需要人拍板的歧义/决策 → 通过输入框位置的**单步问询面板**逐题向用户确认，绝不污染对话流；
- **左侧 Project / Session 退居按需层**：不强迫删除或重构现有左侧栏，用户依然可以随时展开任意 Project / Session 直连实操，但在主管工作流下日常无需关心它们。

### 1.3 清晰的实体边界（消除概念混淆）

| 角色 | 归属方式 | 出现位置 | 核心职责 |
|---|---|---|---|
| **主管 Bot（Supervisor）** | **用户自建**（官方提供首选模板，任意 Bot 可设为默认主管） | 左侧栏顶部首要置顶入口（保留原侧栏结构） | 日常主工作流总控入口：跨仓库编码分发、专职 Bot 路由、跨 Mesh 设备调度、进度汇总与决策收口 |
| **专职 Bot（Specialist）** | 用户自建（按需创建，0 到 N 个） | 左侧栏 `Bot` 列表 | 领域专精与常驻自动化（如前端样式、PR 审查、日志巡检、发布管理），拥有各自独立引擎/模型、SOUL 指令与私有 `MEMORY.md` |
| **Keel（轻量独立助手）** | 系统内置，**移出 `Bot` 列表** | 独立轻入口（点击直接发消息，无「主聊天」嵌套）+ 输入框上方挂件联动 | 新手引导熟悉 Keel、使用习惯洞察、一键调优 ADE 配置、辅助用户快速创建主管/专职 Bot |
| **Project / Session** | 自动/手动管理 | 左侧栏下半区（视觉降噪，完整保留原功能） | 底层代码工作区、独立对话与主管派发任务的落地载体；支持随时下钻直连、看历史与直接编码 |

### 1.4 非目标与不可动摇红线
- **不做破坏性侧栏重构**：保留现有左侧栏三段结构，用户不建主管 Bot 也能完全按原方式使用 Project / Session。
- **不强制绑定云端账号**：本地单机与零服务器局域网 Mesh 下，主管 Bot 的跨仓库与跨专职 Bot 分发 100% 本地可用。
- **严守仓库防火墙（Repo Firewall）**：标记 `firewall = true` 的敏感仓库**严禁**被主管派发至任何远端 Bot 或远端 Mesh 节点（内核硬拒绝 `FIREWALL_BLOCKED`）。
- **严守订阅与成本可控**：未指定专职 Bot 时默认沿用主管已授权引擎与模型，并强制并发上限与最大委派深度，防止递归扇出烧穿额度。

---

## 2. 用户体验与引导设计（UX & Onboarding）

### 2.1 新手引导：用「创建主管 Bot」带用户熟悉 Keel
用户刚接触 Keel 时，不向其灌输复杂的 Project / Worktree / MCP / Mesh 术语，而是在现有 `OnboardingWizard.tsx` 基础上，将「创建主管 Bot」作为推荐上手路径：

1. **现有步骤 1–2（保留精简）**：探测就绪 AI 引擎（一键登录/检测）→ 系统权限与登记 1 个以上常用项目目录（可选跳过）。
2. **新增推荐步骤 3「建立你的研发总管（推荐工作流）」**：
   - 一句话讲清价值：「之后你不必来回切换左侧项目和会话，只要对着你的主管 Bot 说话，由它帮你把任务分发到各个仓库、专职 Bot 和设备。」
   - 预填默认模板卡片（名称默认 `总管` / handle `@chief`，支持自由改名、选头像恐龙、选默认引擎），下方列出它将打通的 3 项能力徽章：`跨仓库编码` · `调度专职 Bot` · `跨设备执行`。
   - 主按钮：**「创建主管 Bot 并开始体验」**；次按钮：**「暂不创建，先自己逛逛」**（完全尊重用户自由选择）。
3. **首屏“开箱熟悉动作”引导（Guided First-Run Starters）**：
   - 创建后自动进入主管对话，在空对话态展示 3–4 个真实可点击的熟悉动作 Starter（依托现有 `ChatStarterList`）：
     - `盘点我登记的项目现状，列出近期未提交改动或待办`（体验 `list_workspaces` 跨仓感知）
     - `帮我创建一个专职「代码审查 / 运维巡检」Bot`（体验主管建专职 Bot 闭环）
     - `在指定项目里用独立 Worktree 帮我排查一个问题`（体验跨仓分发 + 右侧 Diff 抽屉）
     - `查看我当前已连接的设备与在线能力`（体验 Mesh 节点发现）
4. **未创建时的温和入口**：若用户在首次向导中跳过，仅在 `HomeView` 与空 `Bot` 视图展示一张轻量推荐卡片（「推荐工作流：创建一个主管 Bot 打通全部项目与 Bot」），不弹窗打扰。

### 2.2 独立轻量的「Keel」入口
解决当前 `Bot → Keel → 主聊天` 嵌套冗长且语义混淆的问题：
- **从 `Bot` 列表彻底移除内置 `Keel`**：侧栏 `Bot` 分区与 `UnifiedBotsView` 主列表只展示用户创建的 Bot（`!isNativeMascotBot(bot)`）。
- **单层直达**：将 `Keel` 作为灵巧的独立入口（侧栏底部工具区与收起后窄轨提供轻图标，同时保留输入框上方小恐龙挂件），**点击直接进入 Keel 轻对话发消息**，不再有多级展开和「主聊天」子项。
- **职责聚焦**：Keel 专注「帮用户用好 Keel」——新手引导、习惯洞察、配置调优、快捷键/诊断答疑、以及用点选向导帮用户快速生成主管或专职 Bot。

### 2.3 左侧栏布局（保留原结构 + 轻量层次）
保留现有侧栏骨架，仅做两处克制增强：
1. **主管置顶为首要入口**：当存在 `isSupervisor = true` 的 Bot 时，在左侧栏顶部渲染一行干净的「主管总控」置顶卡片（头像 + 名称 + 实时运行中的分发任务角标，如 `2 运行中`），点击**直接打开主管主对话**（不展示冗余的「主聊天」子行；右上角保留 hover 新建独立主题会话 `+` 按钮）。
2. **Project / Session 视觉降噪**：保留在左侧栏下半区，功能与交互完全不变；当主管 Bot 已启用时，弱化工作区标题对比度、默认仅展开当前活跃仓库，避免视觉噪音抢夺焦点。
3. **启动默认落点**：当用户存在默认主管 Bot 时，应用启动默认打开主管主对话（可在「设置 → 通用与外观」中切回“恢复上次会话”）。

### 2.4 主管对话内的分发闭环体验
用户在主管窗口发出一句复合指令后，全程无需切去左侧树：
- **对话内紧凑分发卡片（升级 `DelegationCard`）**：每条派发出的子任务展示清晰的目标徽章组合：
  - 目标仓库徽章（如 `keel · keel/fix-sidebar`）
  - 路由对象徽章（如 `@frontend-bot` 或引擎标识）
  - 执行节点徽章（本机默认安静省略；远端节点高亮显示如 `sg-oracle` / `Mac Studio`）
  - 实时语义活动状态（复用 `streamStore` 语义短语）+ Diff `+/-` 统计 + 一键按钮：`看 Diff` / `进子线程` / `终端` / `看屏`（远端节点）。
- **无打扰人机确认**：当主管需要确认目标仓库、分支策略或拆分方案时，直接调用 `ask_user_questions`，在底部**输入框单步问询面板**（`AskQuestionsCard variant="dock"`）逐题弹出，答完即刻并行派发。
- **自动唤醒与最终收口**：所有异步子任务在后台并行跑完（或触发 `ask_parent` 阻塞）时，微内核自动唤醒主管，主管给出简洁结构化汇总与可点击的变更/验证入口。

---

## 3. 端到端系统架构

### 3.1 总体架构图

```mermaid
flowchart TD
    User["用户 (单一主入口)"] -->|"自然语言复合指令"| SupUI["主管 Bot 对话窗口 (Composer + 单步问询面板)"]
    SupUI -->|"send_acp_prompt"| Kernel["Rust 微内核 (src-tauri)"]

    subgraph KernelLayer["Keel Microkernel & MCP Hub"]
        Kernel --> SupSession["主管 ACP 会话 (Chief System Prompt)"]
        SupSession -->|"MCP tools/call"| Hub["Keel MCP Hub (tools.rs)"]
        Hub -->|"只读感知"| Discover["list_workspaces / list_bots / list_active_tasks / keel_mesh_list_nodes"]
        Hub -->|"三维分发"| Router["Unified Dispatch Router (orchestration.rs)"]
        Router -->|"安全拦截"| Guard["防火墙校验 + 递归深度限制 + 并发限流 + 模型合规"]
    end

    Guard -->|"维度 A: 跨本地仓库"| LocalWt["本地 Repo + Git Worktree 子线程"]
    Guard -->|"维度 B: 本机专职 Bot"| LocalBot["本机专职 Bot 子线程 (独立 SOUL/Engine/MEMORY.md)"]
    Guard -->|"维度 B/C: 远端 Bot / Mesh 节点"| MeshRPC["MeshRuntime (keel/rpc/1 QUIC 流式转发)"]
    MeshRPC -->|"Iroh P2P / 私有中继"| RemoteNode["远端 Mac / Linux keel-server 执行节点"]

    LocalWt -->|"完成 / ask_parent / 权限请求"| Wake["Reactive Parent Wake + Triage Inbox"]
    LocalBot -->|"完成 / ask_parent / 权限请求"| Wake
    RemoteNode -->|"流式事件 + 结果回传"| Wake
    Wake -->|"自动唤醒主管汇总"| SupSession
    LocalWt -.->|"Diff / 终端 / 预览"| Stage["RightStage 抽屉 (按需检视)"]
    RemoteNode -.->|"远端视口 / 端口隧道"| Stage
```

### 3.2 典型复合任务并行分发时序

```mermaid
sequenceDiagram
    actor U as 用户
    participant S as 主管 Bot (@chief)
    participant M as Keel MCP Hub & Router
    participant R1 as 本地 Repo A (Worktree)
    participant B1 as 专职 Bot (@reviewer)
    participant N1 as 远端 Mesh 节点 (Linux Server)

    U->>S: 修 Repo A 登录 bug，让 @reviewer 审查，并查下线上服务器内存
    S->>M: list_workspaces() / list_bots() / keel_mesh_list_nodes()
    M-->>S: 返回已登记仓库、专职 Bot 与在线节点快照
    par 异步并行分发 (mode="async")
        S->>M: delegate_task(repo="repo-a", isolation="worktree", prompt="修复登录 bug")
        M->>R1: 创建隔离分支 + Worktree 并启动子线程
        S->>M: delegate_task(target_node="sg-oracle", prompt="检查内存与服务日志")
        M->>N1: 经 keel/rpc/1 校验 allow_remote_exec 后流式派发
    end
    S-->>U: 已并行派发 2 项任务（展示 2 张实时进度卡片），等待结果自动回传
    N1-->>M: 远端执行完成，返回内存诊断摘要
    R1-->>M: Worktree 修复完成（+42 -11，单测通过）
    M->>S: Reactive Wake（注入 2 条子任务结果）
    S->>M: delegate_task(agent="@reviewer", repo="repo-a", prompt="审查刚才的分支改动")
    M->>B1: 加载 @reviewer 专属模型/指令/私有记忆执行审查
    B1-->>M: 审查通过，无阻塞问题
    M->>S: Reactive Wake（注入审查结论）
    S-->>U: 输出统一收口报告 + 一键查看 Repo A Diff 入口
```

---

## 4. 数据模型与持久化变更

### 4.1 `SharedBotRecord` 与 SQLite 迁移
为避免将主管标记藏在 `description` HTML 注释中导致 SQL 查询、Mesh 同步和工具过滤反复反序列化，采用**显式字段 + 幂等迁移**：

- **SQLite 表 `shared_bots`**（`src-tauri/src/store/mesh_store.rs`）：
  - 幂等增量列迁移：`ALTER TABLE shared_bots ADD COLUMN is_supervisor INTEGER NOT NULL DEFAULT 0;`
  - 约束规则：允许用户创建多个具有编排能力的 Bot，但**同一时刻最多只有一个「默认主管（`is_supervisor = 1`）」**；当通过 `upsert_shared_bot` 将某个 Bot 设为 `is_supervisor = true` 时，在同一事务内清除其他 Bot 的 `is_supervisor` 标记（内置 `@keel` 不可设为 `is_supervisor`）。
- **Rust / TypeScript DTO**（`src-tauri/src/types.rs`、`src/types/ipc.ts`）：
  - `SharedBotRecord` 新增 `#[serde(default)] pub is_supervisor: bool`（TS: `isSupervisor?: boolean`）。
  - `UpsertSharedBotRequest` 新增 `#[serde(default)] pub is_supervisor: Option<bool>`（TS: `isSupervisor?: boolean`）。
- **Mesh 跨端同步**：`SharedBotRecord` 已纳入个人网状同步载荷，新增字段带 `#[serde(default)]`，天然向后兼容旧版 `keel-server` 与 iOS 客户端。

### 4.2 委派请求与子线程元数据扩展
- **`DelegateTaskRequest`**（`src-tauri/src/types.rs` / `src/types/ipc.ts`）新增 3 个可选字段：
  ```rust
  /// 目标本地仓库（支持传 repo.id、repo.name 或精确登记路径）；缺省继承父会话 repo
  #[serde(default)]
  pub repo: Option<String>,
  /// 目标 Mesh 执行节点（支持 node_id、display_name/hostname 或能力标签如 "macos"/"xcode"/"linux"）
  #[serde(default)]
  pub target_node: Option<String>,
  /// 是否允许主管指定 repo 为自由空间（无仓库纯问答/运维场景）
  #[serde(default)]
  pub allow_global_space: Option<bool>,
  ```
- **`ProjectRun`（子线程记录）** 新增可选展示字段（仅用于 UI 卡片与恢复展示，可空向后兼容）：
  ```rust
  #[serde(default)]
  pub delegated_node_id: Option<String>,
  #[serde(default)]
  pub delegated_node_name: Option<String>,
  ```
  注：目标仓库直接写入子线程标准字段 `child.repo`，Git 隔离路径写入既有 `child.worktree_path` 与 `child.branch_name`，专职 Bot 写入既有 `child.delegated_agent_handle`——最大化复用现有 Diff、Terminal、Worktree 与 RightStage 基础设施，零重复状态。

### 4.3 新增官方推荐模板 `'supervisor'`（`src/data/botTemplates.ts`）
在 `BotTemplateId` 中新增 `'supervisor'` 并排在模板列表第一位（带「推荐工作流」标识）：
- 默认名称：`研发主管`（handle `@chief`，用户可任意修改）
- 默认触发方式：`manual`（以交互总控为主，用户也可按需附加每日站会/巡检定时任务）
- 默认记忆范围：`global`（跨项目沉淀用户偏好、架构约定与各项目负责人映射，严格遵守仓库防火墙读写规则）
- 内置推荐 SOUL 结构：先感知再行动、简单问题直接答不滥用委派、涉及代码修改自动选仓开 Worktree、涉及专长领域优先交专职 Bot、遇高歧义调用 `ask_user_questions` 逐题确认、汇报简明直给结论与 Diff 入口。

---

## 5. 主管 MCP 工具链与三维分发引擎

### 5.1 上下文感知工具裁剪（保护 Prompt KV Cache）
扩展 [tools.rs](../src-tauri/src/mcp_hub/tools.rs#L120) 的 `tools_list_json_for_thread`：
- **普通单线程**：维持现有精简 Schema 不变，不增加任何额外 Token 开销。
- **独立轻量 `Keel`（`is_mascot_thread`）**：维持 `keel_user_profile_snapshot`、`keel_apply_adaptation`、`keel_undo_adaptation`、`keel_create_bot_from_preset`、`ask_user_questions` 与只读 `list_workspaces`/`list_bots`（方便帮用户建主管或专职 Bot）。
- **主管 Bot 线程（`is_supervisor_thread`）**：精准挂载完整总控工具带：
  - **全局感知**：`list_workspaces`、`list_bots`、`list_active_tasks`、`agent_search`、`keel_mesh_list_nodes`、`keel_mesh_find_capability`
  - **任务分发与生命周期**：`delegate_task`、`thread_send`、`reply_child`、`cancel_task`、`thread_handoff`、`list_available_models`（按策略）
  - **Mesh 远端协同**：`keel_mesh_exec_borrowed`、`keel_mesh_open_tunnel`、`keel_mesh_create_enroll_ticket`
  - **交互与记忆**：`ask_user_questions`、`memory_query`、`memory_remember`、`artifact_publish`

### 5.2 新增 3 个低噪音只读感知工具

| 工具名 | 参数 | 返回摘要（严格控制 Token 体积） |
|---|---|---|
| `list_workspaces` | `include_git_status?: boolean`（默认 `true`，仅返回简洁脏文件计数） | 已登记仓库数组：`{ id, name, path, defaultBranch, firewall, dirtyCount, activeThreadCount }` |
| `list_bots` | `query?: string` | 所有非原生、非自身的用户专职 Bot：`{ id, handle, name, purpose, engine, modelId, hostNodeId, hostNodeName, status, boundRepos, scheduleCron }` |
| `list_active_tasks` | `limit?: number`（默认 15） | 当前正在运行或等待回复的线程/子任务：`{ threadId, parentThreadId, repo, slug, status, agentHandle, nodeName, elapsed, pendingQuestion }` |

### 5.3 `delegate_task` 三维分发路由规范（[orchestration.rs](../src-tauri/src/mcp_hub/orchestration.rs)）

当主管调用 `delegate_task` 时，微内核按以下确定性优先级解析执行目标与边界：

#### 维度 A：跨本地仓库编码分发（`repo` + `isolation`）
1. **仓库解析与白名单校验**：
   - 若传入 `req.repo`：按 `id` → `name`（不区分大小写）→ 规范化 `path` 在 `store.list_repos()` 中精确匹配；**严禁接受未登记的任意文件系统路径**（若未匹配则返回清晰错误并提示先调用 `list_workspaces` 或通过 `ask_user_questions` 请用户确认/登记目录）。
   - 若未传 `req.repo` 但指定了专职 Bot 且该 Bot 在 `boundRepos` 中仅绑定 1 个仓库：自动继承该绑定仓库。
   - 若仍无仓库且父线程处于 `global-space`：子线程落在 `global-space`（纯研究/运维/问答任务）。
2. **Worktree 自动隔离**：
   - 当目标为 Git 仓库且 `isolation == "worktree"`（主管派发代码修改任务时默认推荐 `"worktree"`）：在**目标仓库目录**（而非父线程目录）调用 `crate::workspace::git::create_worktree` 创建 `keel/<slug>-<shortid>` 隔离分支与 Worktree。
   - 子线程 `child.repo` 设为目标仓库 `repo.id`，使得右侧 `DiffReviewPanel`、`GitCommitPopover`、检查点与终端自动绑定到该目标仓库！

#### 维度 B：按专长路由给专职 Bot（`agent` / `@handle`）
1. 在 `store.list_shared_bots()` 中按 `handle` / `id` 精确匹配专职 Bot（若未命中则回退匹配 `global_agents`）。
2. 自动设置 `respect_agent_config = true`：子线程严格加载该专职 Bot 配置的 `engine`、`model_id`、`effort`、完整 SOUL 指令、绑定技能、外部 MCP 工具与私有记忆策略（`bot_private` / `project` / `global`）。
3. **本机托管 vs 远端托管分流**：
   - 若该 Bot 托管在本机（`host_node_id` 为空、`"local"` 或等于本机 `mesh_node_id`）：走本地 ACP 子线程执行，并按维度 A 解析目标仓库与 Worktree。
   - 若该 Bot 托管在远端 Mesh 节点（如公网 Linux `keel-server` 或另一台常驻电脑）：先执行**仓库防火墙硬检查**（若本次任务关联的仓库 `firewall == true`，立即拒绝并返回 `FIREWALL_BLOCKED`）；通过后经由 `MeshRuntime::execute_remote_bot_acp_turn` 通过流式 `keel/rpc/1` 派发，实时将远端 `acp:session_update` 写入本地子线程流并渲染到主管 `DelegationCard`，执行完毕自动触发 `wake_parent` 唤醒主管汇总！

#### 维度 C：跨 Mesh 设备分发（`target_node` / 能力路由）
1. **节点解析**：
   - 若 `req.target_node` 匹配某在线节点的 `node_id` / `display_name` / `hostname` → 直接选中该节点；
   - 否则按能力标签（如 `macos`、`xcode`、`ios`、`linux`、`docker`、`gpu`）调用内部能力匹配逻辑（与 `keel_mesh_find_capability` 同源）筛选在线且授权 `allow_remote_exec` 的最优节点（综合 RTT 与负载）。
2. **防火墙与边界校验**：
   - 严禁把 `firewall = true` 的本地仓库代码或上下文转发至任何远端节点；
   - 校验对端节点的 `LocalInboundPolicy.allow_remote_exec` 与有效 `Scope`（`SCOPE_EXEC` / `SCOPE_INTERACT`），未授权时返回可解释错误，主管可提示用户在目标节点开启权限或回退本机处理。
3. **执行通道**：
   - 轻量命令/环境探测类子任务：主管可直接调用已有 `keel_mesh_exec_borrowed`；
   - 完整多步 Agent 子任务：在目标远端节点通过 `keel/rpc/1` 拉起远端 ACP 子会话（复用远端已登记的对应项目绑定 `ProjectBindingRecord` 或远端自由空间），流式事件同步回本地子线程并在完成后自动唤醒主管。

---

## 6. Bot Group：临时对齐群（共享上下文 · 按需发言 · 静默旁听）

### 6.1 典型场景与核心价值
在真实研发中，很多需求并不是一句话就能交给主管直接开工的，例如：
- 你和 **主管 Bot（`@chief`）** 聊到一个新需求，但边界还模糊，需要先找 **需求评审员 Bot（`@pm-reviewer`）** 连续磨 5–8 轮 PRD、异常边界和验收标准；
- 如果另开一个与 `@pm-reviewer` 的 1 对 1 窗口，对齐完后 `@chief` 对刚才的讨论一无所知，你还得手工复制总结回主管；
- 如果把两个 Bot 一起拉进传统 Swarm，每句话两个 Bot 都会同时回复，既互相抢话打断节奏，又白白烧双倍 Token。

**Bot Group 的解法**：模拟真实团队的「临时拉群对齐」——**所有群成员共享同一份对话记录，但只有当前被点名/锁定的成员发言，主管等其余成员保持「静默旁听（0 Token）」；一旦需求定稿点名主管，主管瞬间补齐期间全部增量上下文，直接接棒拆分分发。**

### 6.2 核心交互设计

```mermaid
sequenceDiagram
    actor U as 用户
    participant P as 需求评审员 (@pm-reviewer)
    participant S as 主管 Bot (@chief · 静默旁听)
    participant G as Group 共享流与游标 (bot_group_members)

    U->>G: 在主管对话中点击「+ 拉人建群」拉入 @pm-reviewer（默认发言对象切为 @pm-reviewer）
    loop 连续 5 轮需求对齐（主管 0 Token 消耗）
        U->>G: 直接输入需求讨论（无需每轮手打 @pm-reviewer）
        G->>P: 仅唤醒当前焦点成员 @pm-reviewer，同步其增量上下文
        P-->>G: 回复追问 / 细化 PRD（@chief 静默旁听，不触发推理）
    end
    U->>G: "@chief 需求已经和评审员对齐完了，按上面定稿开始拆任务分发"
    G->>S: 读取 seq > chief.last_seen_seq 的群聊增量，打包为 <group_transcript_delta> 注入
    S->>G: 推进 chief.last_seen_seq，瞬间掌握全部对齐细节
    S-->>U: 直接发起跨仓库 / 专职 Bot 并行分发（产出卡片 + 可一键结群沉淀纪要）
```

1. **零摩擦随时拉临时群**：
   - 在任意对话（特别是主管对话）顶栏提供轻巧的 **`+ 拉人建群`** 按钮（也支持在输入框输入 `/group @pm-reviewer`，或由主管在识别到需求尚不清晰时通过底部单步问询提议「是否拉 `@pm-reviewer` 建临时对齐群？」）。
   - **拉群方式**：基于当前对话创建 `threadSource = 'bot_group'` 临时群（自动带入当前对话摘要 + 当前 Bot 与选中成员，自动将当前默认对话对象切为新拉入的专职 Bot），也可在群顶栏随时点击 `+` 继续拉入第三方 Bot（如对齐完需求再把 `@architect` 拉进来评估技术方案）。
2. **「当前对话对象」锁定 + 静默旁听可视化**：
   - 群顶栏与输入框上方显示紧凑的**群成员胶囊条**：例如 `[需求评审 · 对话中]` `[主管 · 旁听]` `[+ 拉人]`。
   - **免重复 `@`**：点击任意成员胶囊即可切换「当前默认对话对象」——切到 `@pm-reviewer` 后，接下来的每一轮普通输入都只发给 `@pm-reviewer`，其他标注「旁听」的成员完全静默、不消费 Token。
   - **显式 `@` 优先覆盖**：在群里显式输入 `@chief ...` 时，本轮立即路由给 `@chief`（并可选择是否顺手将默认对话对象切回 `@chief`）；若显式 `@` 多个成员则并行分别回复；`@all` 需显式输入，默认保守防误触。
   - **每条消息自带发言者身份**：群对话流中每条 Bot 回复均清晰显示该 Bot 的专属小恐龙头像、名称与 `@handle`（可各自使用不同 AI 引擎与模型）。
3. **结群收口与沉淀（不污染侧栏）**：
   - 临时群归在侧栏 `Bot` 区下的紧凑分组（带叠层小头像与活跃状态），群顶栏提供 **「结群沉淀」** 按钮：
     - 一键将本群最终对齐结论生成 `LivingArtifact`（PRD / 评审纪要）并写入群内相关 Bot 的合规记忆层；
     - 归档临时群（历史可随时检索回看），或带着刚沉淀的结论无缝切回主管主对话继续执行。

### 6.3 群聊后端架构与数据模型

1. **新增 SQLite 表 `bot_group_members`**（`src-tauri/src/store/mesh_store.rs`）：
   ```rust
   pub struct BotGroupMember {
       pub thread_id: String,              // 所属群聊 ProjectRun.id (thread_source = "bot_group")
       pub bot_id: String,                 // 关联 shared_bots.id
       pub handle: String,                 // 规范化 "@handle"
       pub role_in_group: String,          // "owner" | "participant" | "observer"
       pub acp_session_id: Option<String>, // 该 Bot 在本群独立的 ACP 会话 ID（支持异构引擎/模型共存）
       pub last_seen_seq: i64,             // 静默旁听增量游标：记录该成员已消费到的群消息 seq
       pub joined_at: String,
   }
   ```
   - `ProjectRun` 补充可选字段 `active_group_bot_id: Option<String>`（记录群内当前默认对话对象）与 `group_parent_thread_id: Option<String>`（记录从哪条对话拉起，方便结群回流）。
2. **增量游标上下文同步（Delta Watermark Sync）**：
   - 群聊消息按既有 `stream_items` 顺序持久化（附带 `author_bot_id` / `author_handle` 标识发言者）。
   - 当某成员 `M` 被点名或作为当前对话对象被唤醒时：
     - 微内核查询该群 `seq > M.last_seen_seq` 的所有新增消息（用户发言 + 其他成员已落盘回复），自动过滤冗长工具调用原始输出、仅保留高信号文本与 Artifact 链接；
     - 若跨轮增量过长（超过配置阈值，如 12k chars），自动压缩早期轮次为结构化要点并保留最近若干轮原文，拼装为 `<group_transcript_delta>` 注入 `M` 本轮 ACP prompt；
     - 推理完成后原子更新 `M.last_seen_seq = latest_seq`。
   - **优势**：旁听成员全程 **0 Token**；被唤醒时只补增量不重发全量历史，既保护 Prompt KV Cache，又保证主管 100% 掌握群内对齐结论；且不同 Bot 各自持有独立 `acp_session_id`、独立引擎/模型与独立私有 `MEMORY.md`，互不污染！
3. **防多 Bot 无限接龙护栏**：
   - 群内某 Bot 回复完毕后，**严禁**默认自动触发群里其他 Bot 互相对话接龙；
   - 若评审员判断需求已对齐就绪，可在回复末尾附带结构化快捷动作建议（如前端展示一键胶囊「交棒给 `@chief` 开始分发」），由用户一键点击或显式 `@chief` 触发下一棒。
4. **防火墙一致性**：
   - 若群聊绑定了标记 `firewall = true` 的本地仓库，禁止将托管在远端 Mesh 节点的 Bot 拉入该群（创建/拉人时即前置校验并给出明确提示）。

---

## 7. 安全护栏、可靠性与成本防线

| 风险点 | 防护机制 |
|---|---|
| **主管递归自调用 / 无限扇出** | ① `list_bots` 自动过滤主管自身；② `delegate_task` 拒绝目标 `handle` 等于父线程所属 Bot；③ 引入 `delegation_depth` 计数器，硬性上限 `MAX_DELEGATION_DEPTH = 2`（主管 → 执行子线程，子线程默认不挂 `delegate_task`）。 |
| **Bot Group 多 Bot 互相抢话 / 无限接龙** | ① 每轮仅唤醒显式 `@` 或当前锁定对话对象，其余成员静默旁听（0 Token）；② Bot 回复默认不级联唤醒群内其他 Bot，交棒由用户点击或显式 `@` 触发。 |
| **敏感仓库源码泄露到远端** | 所有跨节点分发（远端 Bot + `target_node`）与 Bot Group 拉入远端 Bot 统一走单一防火墙校验函数，凡关联仓库 `firewall == true` 一律硬熔断 `FIREWALL_BLOCKED`；记忆读写同步沿用 `memory_policy.rs` 隔离规则。 |
| **未授权模型/订阅消耗** | ① 派发给用户显式创建的专职 Bot 或群内唤醒某 Bot 时，使用该 Bot 经用户确认保存的引擎/模型；② 通用跨仓库子任务遵循 `ext_settings.subagent_model_policy`（默认 `same_as_parent` 继承主管当前引擎/模型，绝不偷偷切其他供应商）。 |
| **并发过载与僵尸子线程** | 统一受 `max_concurrent_subagents` 并发上限控制，超限排队；子线程复用现有 ACP 空闲看门狗与 `cancel_task` 急停机制；支持从主管卡片或子线程抽屉一键终止。 |
| **高危动作失控** | 无论本机还是远端节点，高危 Shell/破坏性操作均经过既有的沙箱风险分类器与 `acp:permission_request`，汇总至顶部 `TriageInbox` 与输入框审批托盘由用户确认。 |
| **主管上下文过长（Context Bloat）** | 主管仅接收子任务的结构化结果摘要（结论 + 改动文件数 + 阻塞问题），不把子线程的完整工具日志灌回主管上下文；Bot Group 旁听成员唤醒时按 `last_seen_seq` 仅注入增量高信号记录，超长自动摘要压缩。 |

---

## 8. 前端关键改动清单

| 模块 / 文件 | 改动说明 |
|---|---|
| [botTemplates.ts](../src/data/botTemplates.ts) | 新增 `'supervisor'` 模板并置顶标记「推荐工作流」，内置主管 SOUL、能力标签与开箱 Starter（同时可补充 `'pm-reviewer'` 需求评审员模板配合 Bot Group）。 |
| [BotCreateModal.tsx](../src/components/BotCreateModal.tsx) & [BotDetailPane.tsx](../src/components/BotDetailPane.tsx) | 创建向导首位展示「研发主管」推荐模板；详情页支持一键切换「设为默认主管 Bot」。 |
| [OnboardingWizard.tsx](../src/components/OnboardingWizard.tsx) | 增加第 3 步可选推荐引导「创建你的主管 Bot」，介绍单入口工作流并一键创建进入首屏熟悉动作。 |
| [Sidebar.tsx](../src/components/Sidebar.tsx) & [sidebar-orca.css](../src/styles/sidebar-orca.css) | ① 将内置 `@keel` 移出 `Bot` 列表，改为独立的轻量直达入口（点击即发消息，无嵌套）；② 存在主管 Bot 时置顶展示主管主入口（带活跃分发任务计数）；③ 轻量展示活跃临时 Bot Group（叠层头像 + 结群后自动归档）；④ 完整保留下方 Project/Session 树结构，仅在主管模式下做柔和视觉降噪。 |
| [UnifiedBotsView.tsx](../src/components/UnifiedBotsView.tsx) & [HomeView.tsx](../src/components/HomeView.tsx) | Bot 列表不再混入内置 `@keel`；未创建主管 Bot 时展示轻量的推荐工作流创建引导卡。 |
| `BotGroupHeaderBar`（新增轻量组件） & [Composer.tsx](../src/components/Composer.tsx) | 对话顶栏支持「+ 拉人建群」、成员胶囊条（`对话中` / `旁听` 状态切换与一键切默认发言对象）及「结群沉淀」；群内回复气泡展示发信 Bot 专属小恐龙头像与 `@handle`。 |
| [DelegationCard.tsx](../src/components/DelegationCard.tsx) & [ChildThreadStagePanel.tsx](../src/components/ChildThreadStagePanel.tsx) | 子任务卡片补充展示 `目标仓库 / 分支`、`@专职Bot`、`远端 Mesh 节点` 徽章，支持直接拉起对应仓库的 `Diff`、子线程流或远端视口。 |
| [App.tsx](../src/App.tsx) | ① 启动落点逻辑：若存在默认主管 Bot 且未指定深链，默认进入主管主对话；② `Keel` 独立入口点击直接切至 Keel 轻会话；③ 主管流内卡片跳转自动解析子线程自身 `child.repo` 打开对应仓库 Diff/终端；④ 打通 Bot Group 创建、成员增删、默认发言对象路由与结群沉淀回流。 |

---

## 9. 分期实施路线图（Phased Delivery）

### Phase 1（M1）：内核跨仓分发底座 & 主管数据模型
- **后端**：
  - `shared_bots` 迁移 `is_supervisor` 字段及单默认主管事务约束；
  - 新增 `list_workspaces`、`list_bots`、`list_active_tasks` 三个 MCP 工具；
  - 升级 `DelegateTaskRequest` 与 `orchestration.rs` 支持跨本地仓库 `repo` 解析 + 目标仓 Worktree 隔离 + 递归深度保护；
  - 在 `tools_list_json_for_thread` 为 `is_supervisor` 线程挂齐主管工具带并注入主管系统编排指令。
- **前端**：
  - 新增 `'supervisor'` 模板与「设为默认主管」开关；
  - `DelegationCard` / `RightStage` 支持按子线程自身 `child.repo` 展示目标仓库徽章与打开对应 Diff。
- **验收标准**：Rust 单元/集成测试覆盖跨仓 `delegate_task`、未登记路径拦截、递归自调用拦截；主管可在自由空间一句话向 2 个不同本地仓库并行派发 Worktree 任务并汇总 Diff。

### Phase 2（M2）：专职 Bot 路由 & 跨 Mesh 设备分发闭环
- **后端**：
  - `delegate_task` 统一打通本机与远端 `SharedBot`（远端 Bot 复用 `MeshRuntime::execute_remote_bot_acp_turn` 并支持异步流式回传 + `wake_parent`）；
  - 打通 `target_node` 显式节点与能力标签路由，接入 `repo.firewall` 与 `LocalInboundPolicy.allow_remote_exec` 硬校验。
- **前端**：
  - 子任务卡片与右侧子线程抽屉展示执行节点徽章，支持远端任务一键打开「远端视口 / 终端」。
- **验收标准**：主管可同时将代码任务派给本机 Repo Worktree、将审查任务派给专职 Bot、将运维/Xcode 任务派给在线 Mesh 节点，且 `firewall = true` 仓库在尝试远端派发时可靠返回 `FIREWALL_BLOCKED`。

### Phase 3（M3）：独立轻量 Keel 入口、侧栏主管置顶与新手引导
- **前端**：
  - 将内置 `@keel` 移出 `Bot` 列表，改为独立灵巧入口（点一下直接发消息，取消 `Bot → Keel → 主聊天` 嵌套）；
  - 侧栏保留原结构，存在主管 Bot 时置顶为首要入口并对下半区 Project/Session 视觉降噪；
  - 升级 `OnboardingWizard` 增加「创建你的主管 Bot」推荐步，并为主管空对话提供开箱熟悉动作 Starter；
  - `HomeView` 与空 `Bot` 页补充轻量推荐引导卡。
- **验收标准**：新用户首次启动 1 分钟内可完成主管 Bot 创建并跑通首次分发体验；未创建主管 Bot 的用户原有侧栏习惯零回归。

### Phase 4（M4）：临时 Bot Group（共享上下文 + 静默旁听 + 结群沉淀）
- **后端**：
  - SQLite 新增 `bot_group_members` 表与群成员多独立 `acp_session_id` 管理；
  - 实现 `last_seen_seq` 增量游标上下文打包（`<group_transcript_delta>`）与超长自动压缩；
  - 实现拉群 / 加减成员 / 切换默认发言对象 / 结群沉淀 Artifact + 归档 IPC 命令，并接入仓库防火墙校验与反接龙护栏。
- **前端**：
  - 对话顶栏「+ 拉人建群」、成员胶囊条（`对话中` / `旁听` 切换）、群聊多 Bot 头像/身份气泡与「结群沉淀」流；
  - 侧栏 `Bot` 下轻量展示活跃临时群，结群归档后自动隐藏。
- **验收标准**：用户可在主管对话中一键拉入 `@pm-reviewer` 建临时群，连续 5 轮只与 `@pm-reviewer` 对齐（`@chief` 零调用），随后一句 `@chief` 唤醒主管时主管准确复用全部需求细节并直接发起跨仓分发。

### Phase 5（M5）：跨端联动、费用归因与体验精修
- 主管 Bot、临时 Bot Group 与活跃子任务摘要同步到 iOS Companion（支持手机端接收主管汇总与一键审批）；
- `UsageAnalyticsCard` 支持按主管任务树与群成员归因汇总消耗；
- 完善端到端压测、异常恢复与文档更新（同步更新 `PRODUCT.md` 与 `ARCHITECTURE_AND_PRODUCT.md`）。

---

## 10. 评审待确认清单（Sign-off Checklist）

在进入 Phase 1 开发前，请确认以下 5 个具体边界是否符合预期（均已标注推荐默认值）：

1. **独立轻量 `Keel` 入口的摆放位置**：
   - **推荐**：侧栏底部（紧邻「扩展 / 设置」上方一行独立灵巧入口，带小恐龙头像），同时点击输入框上方小恐龙挂件也直达同一对话；侧栏 `Bot` 列表里彻底移除 `Keel`。
2. **默认主管 Bot 数量约束**：
   - **推荐**：允许用户按喜好创建多个编排类 Bot，但侧栏顶部只置顶 **1 个「当前默认主管」**（在 Bot 详情页可随时一键切换谁是默认主管）。
3. **跨本地仓库编码任务的默认隔离策略**：
   - **推荐**：主管向 Git 仓库派发代码修改类子任务时默认开启 `isolation: "worktree"`（不弄脏主工作树，方便同时跑多任务并集中看 Diff）；只读分析/排查类任务默认 `shared` 零开销。
4. **启动落点行为**：
   - **推荐**：若用户已创建默认主管 Bot，打开 Keel 默认直接进入主管主对话；若未创建，沿用现有逻辑（打开最近会话或空白自由空间）。
5. **Bot Group 的默认发言与旁听机制**：
   - **推荐**：群内始终以「**单焦点成员回复 + 其余成员静默旁听（0 Token）+ 被点名时自动补齐增量上下文**」为默认行为，严禁多 Bot 自动互相接龙；且拉群默认创建可随时「结群沉淀归档」的临时群，不污染左侧栏。

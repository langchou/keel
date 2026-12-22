# Keel Personal Mesh 多端产品与系统架构规范

> **文档状态**：权威产品与系统架构规范（Architecture v2）  
> **适用范围**：Keel 跨平台个人 ADE（Tauri v2 + Rust 微内核 + SQLite + ACP + React 19 + 原生 iPhone SwiftUI `apps/ios/KeelMobile` + 可选无头守护进程 `keel-server`）  
> **关联文档**：底层零信任 PKI、4 通道 QUIC 线协议（`ctrl`/`rpc`/`tunnel`/`media`）、NAT 穿透与隐私策略详见 [KEEL_MESH_PROTOCOL_SPEC.md](./KEEL_MESH_PROTOCOL_SPEC.md)；历史 v1 单主机共联基线见 [MULTI_DEVICE_DESIGN.md](./MULTI_DEVICE_DESIGN.md)。

---

## 1. 产品愿景、三层渐进零服务器架构与设计边界

### 1.1 从「单主机控制室」到「零服务器个人算力网格」

开发者通常同时拥有多台异构个人设备（例如主力 MacBook、Windows 台式机/GPU 主机、iPhone，以及可选的公网 Linux 服务器）。Keel v2 的核心目标是将这些设备编织为**以用户自我主权为核心的 Personal Mesh（个人网格）**：

- **零门槛起手（0 服务器可用）**：只要两台设备同时在线（哪怕各自位于不同家庭/公司 NAT 后），即可直连实现实时会话同步、远程 ACP 执行、跨 NAT 端口转发与异构算力借用。
- **关机无缝接力（0 VPS 可异步）**：主力机合盖关机后，借助已有私有 Git 远端隐藏引用或加密 S3/同步目录信箱，另一台 PC 随时无缝接手未提交代码与 Agent 上下文。
- **公网节点可选叠加（Tier 2 增强而非单点）**：接入一台公网 Linux 服务器（如 4C24G VPS）即刻解锁私有中继、24×7 事件镜像、移动盲推与公网 Ops BOT 协同调试；**即使该服务器宕机或被吊销，Tier 0 与 Tier 1 能力 100% 持续运转**。

### 1.2 三层渐进式架构拓扑（Tier 0 → Tier 1 → Tier 2）

```mermaid
flowchart TD
    subgraph Personal["NAT 后个人设备 (Tier 0 核心 · 零服务器即可全功能运行)"]
        Mac["MacBook (Admin / macOS: Xcode, Swift, Metal, Primary Repos)"]
        Win["Windows PC (Workstation: CUDA GPU, MSVC, WebCodecs)"]
        iOS["iPhone (Mobile SwiftUI: 审批门禁, 对话转向, 零代码占用)"]
    end

    subgraph T1["Tier 1: 零 VPS 异步信箱 (E2EE XChaCha20-Poly1305)"]
        GitMB["GitRefMailbox (专用私有同步仓 refs/keel/* + 原子 CAS)"]
        ObjMB["ObjectStoreMailbox / FolderMailbox (S3/R2 CAS 或 iCloud 加密目录)"]
    end

    subgraph T2["Tier 2: 可选公网 Linux Super-Node (如 SG-Oracle 4C24G)"]
        Relay["独立 iroh-relay (私有盲中继 + QAD)"]
        Hub["KeelHubMailbox + Witness (7x24 密文镜像 + 租约见证 + 盲推送)"]
        Bot["Public Ops BOT (keel-server: 管公网服务 + 协同 NAT 后 PC 联调)"]
    end

    Mac <-->|"Tier 0: LAN mDNS / UDP 打洞 / 盲中继 (keel-mesh 4 ALPN)"| Win
    Mac <-->|"Tier 0: 实时 SyncEvent / RPC / Tunnel"| iOS
    Win <-->|"Tier 0: 实时 SyncEvent / RPC / Tunnel"| iOS

    Mac -.->|"关机/回合结束异步刷盘"| T1
    Win -.->|"唤醒拉取 + 租约接管"| T1
    iOS -.->|"按需拉取会话与 Blob"| T1

    Mac -.->|"可选接入 (入站严拒 SuperNode Exec)"| T2
    Win -.->|"可选接入 (入站严拒 SuperNode Exec)"| T2
    iOS -.->|"离线接收 BlindPushNotification"| Hub
```

| 演进层级 | 所需基础设施 | 在线实时协作 | 关机离线接力 | 跨 NAT 端口与算力借用 | 隐私与单点容错 |
|---|---|---|---|---|---|
| **Tier 0（零服务器首选）** | **0 服务器**（仅 2+ 台个人设备） | 毫秒级（LAN mDNS / UDP 打洞 / 公共盲中继兜底） | 仅待双方再次同时在线补齐 | 完整支持（`keel/rpc/1` + `keel/tunnel/1`） | 端到端 TLS 1.3；局域网模式零外网包 |
| **Tier 1（零 VPS 异步接力）** | **0 VPS**（复用已有私有 Git 同步仓或 S3/R2/iCloud） | 同 Tier 0（在线仍优先 P2P） | **完整支持**（PCa 关机后 PCb 随时接手会话 + Shadow WIP） | 同 Tier 0 | 信箱载荷 100% `XChaCha20-Poly1305` + `DataEpochKey` 零知识加密 |
| **Tier 2（可选公网 Super-Node）** | 1 台公网 Linux 服务器（如 4C24G VPS） | 私有盲中继加速 + 永远在线 Rendezvous | 子秒级事件镜像 + 租约 Witness + 手机 APNs/Bark 盲推 | 公网 Ops BOT 管理线上服务并与 NAT 后 PC 联调 | 配合 `DirectOrPrivateRelayOnly` 实现 0 第三方元数据；失陷零横向渗透 |

### 1.3 关键架构权衡（ADR）与显式非目标

| 议题 | 选定决策 | 核心理由与边界 |
|---|---|---|
| **数据库同步 vs 事件日志** | **追加式签名 `SyncEvent` 日志 + 幂等 SQLite 投影** | 严禁直接同步 `keel.db` 文件（WAL 损坏、表锁冲突、跨 OS 路径污染）；事件日志天然支持离线合并、因果排序与签名审计 |
| **代码同步机制** | **Git Remote 持久真源 + 1-Thread-1-Ref Shadow WIP + 单写者租约** | 严禁 Syncthing/Dropbox 双向文件同步（必毁 `.git/index`、触发跨 OS 大小写/CRLF/构建缓存踩踏并撑爆 SSD） |
| **Session 信箱 vs 代码仓库** | **Session 专用私有同步仓**与**业务代码仓**严格分离 | 绝不把加密会话事件写入公司/团队或开源项目 Git 仓库；团队/公有代码仓的未提交 WIP 改走加密 `wip_bundle` 上传私有信箱，对团队远端零污染 |
| **无 CAS 存储的租约语义** | 诚实区分 **线性化 CAS**（Git `force-with-lease` / S3 `If-Match` / Tier 2 Witness）与 **最终冲突检测**（iCloud / 同步目录） | 不假装 iCloud 文件夹具备原子锁；一旦离线双写碰撞，确定性胜出 + 非破坏性 `diverged` Shadow WIP 分支确保 **0 行代码丢失** |
| **公网 BOT 权限边界** | `SuperNode` 默认**严禁**持有 `MeshRootKey`、`mesh_admin`、`approve`、`desktop_*` 及对个人 PC 的入站 `exec` | 公网暴露面大；BOT 协作只能走 **创建提案/线程 + 人类 `Approve` 门禁 + 显式授权隧道** |

---

## 2. 会话与代码仓库彻底解耦（Entity & Source-of-Truth Boundary）

### 2.1 三层数据域与真源分离模型

```mermaid
flowchart TD
    subgraph D1["域 1：会话与认知元信息（Local-First 全端同步 · 数 MB ~ 数十 MB）"]
        PC["project_catalog (跨平台 project_key · 防火墙策略)"]
        SE["sync_events (追加式签名因果 DAG · HLC + BLAKE3)"]
        MV["物化投影视图 (threads / memories / global_agents / thread_leases)"]
        BL["内容寻址加密 Blob (图片 / 大 Artifact / Diff 快照 · 按需拉取 + LRU 配额)"]
        SE --> MV
        SE -. "BlobRef (keel-blob://blake3/...)" .-> BL
    end

    subgraph D2["域 2：代码仓库与工作树（按需存在执行节点 · GB 级 · 绝不强推全端）"]
        GR["Git Remote (持久代码真源：分支 / Commit / PR)"]
        SW["Shadow WIP Ref (refs/keel/wip/<tid> 或 E2EE git bundle)"]
        WT["隔离 Worktree (.keel-worktrees / ephemeral-repos · 单写者租约独占)"]
        GR <--> WT
        SW <--> WT
    end

    subgraph D3["域 3：节点私有运行时状态（严格永不同步 · Node-Local）"]
        PB["project_bindings (project_key -> 本机路径 / 绑定模式 / 磁盘配额)"]
        TLS["thread_local_state (local_worktree_path / local_acp_session_id / PTY)"]
        SEC["KeyVault 密钥 / .env / 引擎私有目录 (~/.claude, ~/.codex)"]
    end

    MV -. "logical_thread_id + project_key" .-> PB
    MV -. "latest_wip_commit_oid + lease_epoch" .-> SW
    PB --> WT
    TLS --> WT
```

**为何代码仓库绝不强制同步到所有设备？**
1. **SSD 与移动端容量保护**：10 个常规项目含 `.git`/`node_modules`/`target` 极易突破 100 GB，iPhone 与 512GB MacBook 不可承受；解耦后全量会话+记忆仅 50–300 MB，iPhone 源码占用恒为 `0 B`。
2. **跨 OS 文件系统免疫**：macOS APFS 大小写不敏感、Windows NTFS 路径与 CRLF、Linux 权限位，唯有经 Git 对象层在执行节点原生检出才能零损坏。
3. **凭据与隐私围栏**：`.env`、本地密钥、未忽略数据转储永远留在执行机，不随会话同步外泄。

### 2.2 跨平台 `project_key` 规范化与纯本地 `project_bindings`

现有 `src-tauri/src/store/schema.rs` 中 `repos.id` 为本地 slug 且直接耦合本机绝对路径 `repos.path`。v2 拆分为同步表 `project_catalog` 与纯本地表 `project_bindings`：

```rust
// crates/keel-sync/src/project.rs

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectKey(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectSyncPolicy {
    E2eeMesh,       // 默认：E2EE 同步至个人网格授权设备
    FirewalledMesh, // 对应 repos.firewall == true：跨项目记忆严格隔离，默认禁止推送明文远端 WIP ref
    LocalOnly,      // 仅本机：绝不进入任何 SyncMailbox
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCatalogEntry {
    pub project_key: ProjectKey,
    pub display_name: String,
    pub short: String,
    pub accent: String,
    pub default_branch: String,
    pub canonical_remote: Option<String>, // 如 "git:git.example.com/acme/demo-app"
    #[serde(default)]
    pub aliases: std::collections::BTreeSet<String>, // local:<uuidv7> 后续绑定 remote 时平滑合并
    pub firewall: bool,
    pub sync_policy: ProjectSyncPolicy,
    /// 是否允许将未提交 Shadow WIP 推送到该代码仓库自身的私有远端 `refs/keel/wip/*`（默认仅对私有仓库开放）。
    pub allow_remote_wip_refs: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectBindingMode {
    Primary,           // 用户主力本地仓库目录（永不自动清理）
    EphemeralBorrowed, // 跨机能力借用临时工作树（受 NodeDiskBudget 严格 LRU Auto-GC）
    MetadataOnly,      // 仅浏览会话/Diff/审批（iPhone 或未克隆该仓的 PC，0 字节源码）
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProjectBinding {
    pub project_key: ProjectKey,
    pub local_repo_id: String, // 兼容既有 repos.id 外键与 FTS 记忆查询
    pub binding_mode: ProjectBindingMode,
    pub local_checkout_path: Option<String>,
    pub bare_mirror_path: Option<String>,
    pub preferred_remote: String,
    pub disk_quota_bytes: Option<u64>,
    pub estimated_disk_bytes: u64,
    pub last_accessed_at: String,
}
```

**`canonicalize_git_remote` 确定性规则**：
1. 优先取 `origin`（否则字典序首个 remote）；解析 SCP SSH（`git@host:org/repo.git`）、SSH URL、HTTPS/HTTP URL。
2. **强制剥离一切 `userinfo`/Token**（绝不让任何凭据进入 `project_key`）；主机名转小写；省略标准端口（22/80/443），保留非标端口；去除首尾 `/` 与尾随 `.git`；对大小写不敏感托管商路径转小写 → 输出 `git:<host>[:port]/<owner>/<repo>`。
3. 纯本地无 remote 项目生成 `local:<uuidv7>`；日后添加 remote 时发 `ProjectAliasBound` 事件平滑关联。自由对话空间保留为 `ProjectKey("global")`。

### 2.3 `logical_thread_id` 与节点本地态剥离

- 新会话统一采用 **UUIDv7**（`thr_<uuidv7>` / `sub_<uuidv7>` / `ho_<uuidv7>`）；既有 8-hex 旧 ID 保留兼容，跨机极小概率碰撞时按 `origin_node_id` 字典序确定性重映射。
- `ProjectRun` 中与机器强耦合的 `worktree_path`、`acp_session_id`、`acp_engine`（活跃进程态）、`pty_mounted`、`pty_logs` 剥离入纯本地表 **`thread_local_state`**；读取 `bootstrap_state` 时由 `Store` 自动左连接拼装，现有前端 React 19 与移动端 SwiftUI 契约零破坏。

---

## 3. Local-First 追加式 `SyncEvent`、幂等投影与可插拔 `SyncMailbox`

### 3.1 双轨事件边界：`SeqEventBus` vs `SyncEventLog`

- **轨道 A（既有 `src-tauri/src/remote/event_bus.rs` `SeqEventBus`）**：专职进程内与在线观察者的**高频易失流**（ACP 逐 Token 输出、工具实时进度、PTY 字节流、`mesh:link_telemetry`），内存环形缓冲（2048 条），不落盘、零写放大。
- **轨道 B（新增 `crates/keel-sync` `SyncEventLog`）**：专职跨设备 **Local-First 持久复制**，记录语义级领域提交（用户消息、Turn 终态、决策审批、行内批注、Artifact 发布、记忆变更、租约迁移、Shadow WIP 发布），通过 SQLite 事务与物化投影原子提交，通过 `VectorFrontier` 做精确差集反熵，永不因环形缓冲淘汰丢历史。

### 3.2 核心 Rust Schema（HLC、因果 DAG、BLAKE3 内容寻址与签名信封）

统一复用 `crates/keel-mesh` 的二进制强类型（`NodeId([u8; 32])`、`Blake3Hash([u8; 32])`，JSON/SQLite 中以 64 字符小写 hex 呈现）：

```rust
// crates/keel-sync/src/event.rs

use keel_mesh::identity::{Blake3Hash, MeshId, NodeId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type EventId = Blake3Hash;
pub type BlobHash = Blake3Hash;

/// 混合逻辑时钟（HLC）：保证跨设备全序 (physical_ms, logical, node_id) 与 60s 时钟漂移护栏。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HlcTimestamp {
    pub physical_ms: u64,
    pub logical: u16,
    pub node_id: NodeId,
}

impl HlcTimestamp {
    pub const MAX_CLOCK_DRIFT_MS: u64 = 60_000;
    pub fn tick_local(last: &Self, now_ms: u64, self_node: NodeId) -> Self { /* ... */ }
    pub fn merge_remote(last: &Self, remote: &Self, now_ms: u64, self_node: NodeId) -> anyhow::Result<Self> { /* 拒绝 >60s 未来漂移 */ }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorFrontier {
    pub seq_by_node: BTreeMap<NodeId, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tip_event_ids: Vec<EventId>,
}

/// 超过 64 KiB 的载荷或二进制附件自动卸载为内容寻址 Blob（URI: `keel-blob://blake3/<64hex>`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobRef {
    pub hash: BlobHash,
    pub size_bytes: u64,
    pub mime_type: String,
    pub compression: BlobCompression, // None | Deflate (pure Rust miniz_oxide)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_preview: Option<String>, // < 2 KiB 文本摘录或缩略图
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggregateKind { Project, Thread, Memory, GlobalAgent, Lease }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncEventEnvelope {
    pub schema_version: u16,                // = 1
    pub event_id: EventId,                  // BLAKE3("keel.sync.v1.event\0" || postcard(canonical_body))
    pub mesh_id: MeshId,
    pub origin_node_id: NodeId,
    pub origin_seq: u64,                    // 节点内单调递增 (1, 2, 3...)
    pub hlc: HlcTimestamp,
    pub parents: Vec<EventId>,              // 该聚合根的因果父指针 (Merkle-DAG)
    pub aggregate_kind: AggregateKind,
    pub aggregate_id: String,               // project_key / logical_thread_id / memory_id / agent_id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_epoch: Option<u64>,           // 线程写/执行事件必填，供接收端做 Fencing 校验
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blob_refs: Vec<BlobRef>,
    pub payload: SyncEventPayload,
    pub signature: [u8; 64],                // origin_node_id Ed25519 对 event_id 签名
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncEventPayload {
    // Project Catalog
    ProjectUpserted(ProjectCatalogEntry),
    ProjectAliasBound { from_key: ProjectKey, canonical_key: ProjectKey },
    ProjectArchived { project_key: ProjectKey },
    // Thread Lifecycle & Per-Field LWW Meta
    ThreadCreated { logical_thread_id: String, project_key: ProjectKey, slug: String, parent_thread_id: Option<String>, thread_source: Option<String>, delegated_role: Option<String>, delegated_engine: Option<String>, delegated_model: Option<String> },
    ThreadMetaPatched { logical_thread_id: String, slug: Option<String>, project_state: Option<String>, ambient: Option<String>, branch_name: Option<String>, pr_number: Option<Option<i64>>, pr_url: Option<Option<String>>, delegated_status: Option<Option<String>>, pending_question: Option<Option<serde_json::Value>>, tests_label: Option<String>, tests_log_inline: Option<String>, tests_log_blob: Option<BlobRef>, swarm_goal: Option<Option<String>> },
    ThreadDeleted { logical_thread_id: String },
    // Fine-Grained Thread Stream / Decision / Notes / Artifacts / Swarm / Diff
    StreamItemAppended { logical_thread_id: String, item: serde_json::Value, diverged_epoch: Option<u64> },
    StreamItemPatched { logical_thread_id: String, item_id: String, patch: serde_json::Value },
    DecisionResolved { logical_thread_id: String, decision_id: String, option_id: String, resolved_by_node: NodeId },
    InlineNoteAdded { logical_thread_id: String, note: serde_json::Value },
    InlineNotesDispatched { logical_thread_id: String, note_ids: Vec<String> },
    ArtifactPublished { logical_thread_id: String, artifact_id: String, title: String, kind: String, badge: String, version: String, source_inline: Option<String>, source_blob: Option<BlobRef> },
    SwarmBoardPosted { logical_thread_id: String, post: serde_json::Value },
    WorkerUpserted { logical_thread_id: String, worker: serde_json::Value }, // 剥离 worktree_path
    DiffSnapshotPublished { logical_thread_id: String, wip_commit_oid: Option<String>, files_count: usize, total_add: i64, total_del: i64, diff_blob: BlobRef },
    // 3-Tier Memories & Global Agents (复用既有 FTS5 触发器)
    MemoryUpserted { memory: serde_json::Value },
    MemoryToggled { memory_id: String, enabled: bool },
    MemoryDeleted { memory_id: String },
    GlobalAgentUpserted { agent: serde_json::Value },
    GlobalAgentDeleted { agent_id: String },
    // Single-Writer Execution Lease, Shadow WIP & Rehydration
    LeaseAcquired { logical_thread_id: String, holder_node_id: NodeId, lease_epoch: u64, takeover_mode: LeaseTakeoverMode, base_wip_oid: Option<String>, ttl_ms: u64 },
    LeaseRenewed { logical_thread_id: String, holder_node_id: NodeId, lease_epoch: u64, ttl_ms: u64 },
    LeaseReleased { logical_thread_id: String, holder_node_id: NodeId, lease_epoch: u64, final_wip_oid: Option<String>, final_event_id: EventId, handoff_to: Option<NodeId> },
    LeaseFenced { logical_thread_id: String, fenced_node_id: NodeId, stale_epoch: u64, observed_epoch: u64, diverged_wip_ref: Option<String> },
    ShadowWipPublished(ShadowWipMeta),
    RehydrationCheckpoint(RehydrationSummaryRecord),
}
```

### 3.3 幂等归并（CRDT / Lattice）规则与 SQLite 增量表

任意乱序、重复送达的 `SyncEventEnvelope` 先校验 `CertBundle` 未吊销与 `Ed25519 verify_strict`，再按以下确定性数学规则幂等投影（同一集合任意重放结果 100% 相同）：

| 实体 / 字段 | 冲突模型 | 确定性归并规则 |
|---|---|---|
| `sync_events` | G-Set（只增集合） | `INSERT OR IGNORE` 主键 `event_id` |
| `threads` 标量列 | Per-Field LWW-Register | 每列独立记录 `field_hlc_json[col]`，仅当 `event.hlc > field_hlc[col]` 更新（消灭整行覆写丢字段） |
| `threads.stream` | Add-Wins OR-Set + 局部 Patch | 按 `item.id` 去重，以 `(first_seen_hlc, event_id)` 确定排序；状态卡走 `StreamItemPatched` |
| `ProductDecision.resolved` | Monotonic Latch + High-HLC | `None -> Some` 首次拍板生效；离线并发双拍取高 HLC 并追加系统审计条 |
| `threads.notes` | Add-Wins OR-Set + OR-Lattice | `note.id` 并集；`dispatched` 满足 `false ⊔ true = true` 永不回退 |
| `memories` / `global_agents` | LWW-Element-Set + Tombstone | 比较 `updated_hlc` vs `deleted_hlc` 防僵尸复活；自动触发既有 `memories_fts` 触发器 |
| `thread_leases` | Monotonic Epoch Lattice | 高 `lease_epoch` 胜出；离线同 epoch 碰撞时按 `holder_node_id` 字典序确定主分支并标 `split_brain_conflict` |
| `thread_local_state` | **Node-Local Only** | 永不从远端写入 |

**SQLite 增量表清单（在 `src-tauri/src/store/schema.rs` 幂等迁移，外加对 `threads`/`memories`/`global_agents` 的 `project_key` / `field_hlc_json` / `updated_hlc` / `deleted_at_hlc` / `latest_wip_commit_oid` 增量列）**：
- `project_catalog`、`project_bindings`（本地）、`thread_local_state`（本地）、`sync_events`、`sync_peers_cursor`、`thread_leases`、`blob_store_index`、`shadow_wip_refs`（具体索引覆盖 HLC 全局序、聚合根查询、`(binding_mode, last_accessed_at)` 借用仓 LRU 与 `(pinned_reason, last_accessed_at)` Blob LRU）。

### 3.4 内容寻址加密 Blob 卸载与每节点 LRU 磁盘治理

- **自动卸载阈值**：`64 KiB`。重构 `save_pasted_image_to_dir` 与大 Artifact / Diff 快照 / 长测试日志，改为 `keel-blob://blake3/<64hex>` 引用，彻底修复粘贴图片跨机断链。
- **零知识静态加密**：离机进入 `SyncMailbox` 的每个 Blob 以当前活跃 `DataEpochKey(data_key_id)` 派生每 Blob 独立密钥 `K_blob = blake3::derive_key("keel.sync.v1.blob-aead", data_epoch_key || blob_hash)`，采用 `XChaCha20-Poly1305` + 随机 192-bit nonce（AAD 绑定 `mesh_id || data_key_id || blob_hash || size_bytes`），防止云存储提供商通过密文哈希关联相同文件。
- **每节点严格磁盘配额与 Outbox Pin 保护**：

| 节点形态 | 默认 Blob 缓存上限 | 默认借用 Worktree 上限 | 触发 GC 水位 | 驱逐目标水位 |
|---|---|---|---|---|
| **iPhone (`KeelMobile`)** | `128 MiB` | `0 B`（永不挂载代码） | `> 90%` | `70%` |
| **个人笔记本（MacBook / Win）** | `1 GiB`（可配 `256 MiB–8 GiB`） | `8 GiB`（可配 `0–64 GiB`） | `> 85%` 或宿主剩余 `< 10 GiB` | `70%` |
| **主力台式机 / Tier 2 SuperNode** | `10 GiB` | `32 GiB` | `> 85%` | `70%` |

- **Mark-and-Sweep LRU 不变量**：凡未确认落盘至至少一个健康远端 Peer 或 Mailbox 的本地 Outbox Blob（`pinned_reason = 'outbox_pending'`），以及当前活跃本地租约线程最近 20 轮引用的 Blob，**严禁驱逐**；淘汰后再次浏览时透明按 `blob_hash` 从在线 Peer（`keel/tunnel/1`）或 Mailbox 懒加载并校验 BLAKE3。

### 3.5 可插拔 `SyncMailbox` Trait 与四大实现

所有同步通道统一实现 `SyncMailbox` Trait；信箱层**永远只处理由上层加密完毕的 `EncryptedEventBatch`（头部明文仅含 `mesh_id`, `origin_node_id`, `seq_start..seq_end`, `data_key_id`）与加密 Blob**，零明文可见：

```rust
// crates/keel-sync/src/mailbox.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailboxTier { Tier0P2pLive = 0, Tier1AsyncZeroVps = 1, Tier2SuperNodeHub = 2 }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedEventBatch {
    pub mesh_id: MeshId,
    pub origin_node_id: NodeId,
    pub seq_start: u64,
    pub seq_end: u64,
    pub data_key_id: [u8; 16],          // 对应 KEEL_MESH_PROTOCOL_SPEC §2.4 的 DataEpochKey
    pub ciphertext: Vec<u8>,            // 24B nonce + XChaCha20-Poly1305(deflate(Vec<SyncEventEnvelope>)) + 16B tag
    pub batch_blake3: Blake3Hash,
}

#[async_trait::async_trait]
pub trait SyncMailbox: Send + Sync {
    fn id(&self) -> &str;
    fn tier(&self) -> MailboxTier;
    fn capabilities(&self) -> MailboxCapabilities; // push_notify, atomic_cas_lease, wip_bundles

    async fn push_events(&self, batch: EncryptedEventBatch) -> anyhow::Result<PushReceipt>;
    async fn pull_events(&self, local_frontier: &VectorFrontier, limit: usize) -> anyhow::Result<PullBatch>;
    async fn put_blob(&self, hash: &BlobHash, data_key_id: [u8; 16], ciphertext: bytes::Bytes) -> anyhow::Result<()>;
    async fn get_blob(&self, hash: &BlobHash) -> anyhow::Result<Option<([u8; 16], bytes::Bytes)>>;
    /// 原子 CAS 租约操作；无原生 CAS 的同步目录返回 Ok(None) 退化为不可变 Claim 仲裁。
    async fn cas_lease(&self, req: LeaseCasRecord) -> anyhow::Result<Option<LeaseCasOutcome>>;
    /// 同步 PKI 吊销集合与 DataEpochKey 密钥轮换包（离线追赶优先拉取）。
    async fn sync_pki_bundles(&self, known_hashes: &[Blake3Hash]) -> anyhow::Result<PkiMailboxDelta>;
    /// 存取加密 Shadow WIP 增量包（团队/公有/防火墙仓库的零污染离线传输路径）。
    async fn put_wip_bundle(&self, thread_id: &str, epoch: u64, wip_oid: &str, data_key_id: [u8; 16], ciphertext: bytes::Bytes) -> anyhow::Result<()>;
    async fn get_wip_bundle(&self, thread_id: &str, epoch: u64, wip_oid: &str) -> anyhow::Result<Option<([u8; 16], bytes::Bytes)>>;
    async fn subscribe_notifications(&self) -> anyhow::Result<Option<MailboxNotifyStream>>;
}
```

#### 四大实现详细规范

| 实现名称 | 层级 | 底层载体与布局 | 原子 CAS 租约支持 | 关键工程防护 |
|---|---|---|---|---|
| **1. `P2pLiveSync`** | Tier 0 | `crates/keel-mesh` `keel/ctrl/1`（`SyncStreamFrame` 实时反熵）+ `keel/tunnel/1`（大 Blob 与 Git Bundle 直传） | 在线直连优雅移交（`LeaseCtrlFrame::HandoffRequest`） | 在线毫秒级送达；零服务器、零带宽中转费 |
| **2. `GitRefMailbox`** | Tier 1 | **专用私有同步 Git 仓库**（与代码仓彻底分离！如 `git.example.com/user/keel-sync-private.git`）隐藏引用：<br>- `refs/keel/events/<node_hex>`（每节点独占单写者链，零 push 冲突）<br>- `refs/keel/leases/<thread_id>`（单对象 CAS 锁）<br>- `refs/keel/pki/revocations` & `refs/keel/pki/key-rotations`<br>- `refs/keel/blobs/<hh>/<hash>` 与 `refs/keel/wip-bundles/<tid>/<epoch>` | **原生线性化原子 CAS**：使用 `git push --force-with-lease=refs/keel/leases/<tid>:<old_oid>`，Git 服务端天然原子比较交换！ | **公有仓库硬护栏**：初始化时检测远端可见性并要求用户显式确认私有仓；防抖合并（常规 30–60s，Turn 结束/租约释放/OS 休眠立即冲洗），严守 Git 托管商推送频控；所有 commit 树内仅存加密密文块 |
| **3. `ObjectStoreMailbox` / `FolderMailbox`** | Tier 1 | S3/R2/MinIO 兼容对象存储，或 iCloud Drive / 加密本地同步目录：<br>- `events/<node_hex>/<seq_start>-<seq_end>.kenc`（不可变写一次文件）<br>- `blobs/<hh>/<hash>.kenc`<br>- `pki/<hash>.krev` & `.krot`<br>- `leases/<tid>.json`（S3）或 `leases/<tid>/e<E>-<node>.claim`（Folder） | **S3/R2 支持原生原子 CAS**（`If-Match` / `If-None-Match: *` 条件 PUT）；<br>**FolderMailbox 明确不支持原生 CAS**（诚实声明 `supports_atomic_cas_lease = false`，走不可变 Claim 文件 + 确定性碰撞消解） | 绝不原地覆写事件段（免疫 iCloud 冲突副本 `foo 2.kenc`）；所有写入采用临时文件原子 `rename` |
| **4. `KeelHubMailbox`** | Tier 2 | 可选公网 Linux `keel-server`（SQLite 密文镜像 + 本地加密 Blob 池 + 子秒级 Lease Witness + 复用 `remote/push.rs` 触发 APNs/Bark/Webhook 盲推） | **亚秒级强一致 CAS Witness**（校验 `CertBundle` + `expected_epoch` 原子递增） | 仅存密文与脱敏元事件（如「需要审批」），公网宿主机绝无明文对话与源码；宕机时所有 PC 自动降级回 Tier 0 + Tier 1 |

---

## 4. 影子 Git WIP、单写者执行租约与跨机上下文复活

### 4.1 1-Thread-1-Ref Shadow WIP 引擎（零污染工作区快照）

为在不污染 `git log`、不触碰用户 `HEAD`、不破坏用户真实 `.git/index` 与 `refs/stash` 的前提下跨设备接力未提交改动，每个活跃逻辑线程绑定唯一隔离 Worktree 与唯一影子快照协议：

1. **双树非污染快照算法（`ShadowWipEngine::snapshot`）**：
   - 仅使用临时索引文件 `GIT_INDEX_FILE=<git_dir>/keel-shadow-index-<tid>.tmp`（严禁写用户真实 `.git/index`）。
   - **保留 Staged vs Unstaged 边界**：
     - Parent 1 = 当前 `HEAD`（`base_commit_oid`）；
     - 若用户真实 `.git/index` 与 `HEAD` 不同，先以真实索引执行 `git write-tree` 生成 `staged_tree_oid` 并构造 Parent 2 暂存提交（不更新任何分支指针）；
     - 将临时索引初始化为 `HEAD` 树，扫描工作区并按安全守卫规则过滤后写入临时索引，执行 `git write-tree` 得到全量工作树 `wip_tree_oid`，再用 `git commit-tree` 生成独立快照提交 `wip_commit_oid`（Commit Message 带结构化 Trailer：`Keel-Thread`、`Keel-Lease-Epoch`、`Keel-Origin-Node`、`Keel-Quiescent`）。
   - 更新本地隐藏引用 `refs/keel/wip/<logical_thread_id>`（对 `git branch`、`git log`、PR 列表完全不可见）。
2. **强制 Secret & 大文件守卫（Shadow Ignore Guardlist）**：
   - 除遵守 `.gitignore` 与 `.git/info/exclude` 外，**硬编码强制拦截**以下文件永不进入 Shadow WIP：`.env`、`.env.*`、`*.pem`、`*.key`、`*.p12`、`id_rsa*`、`id_ed25519*`、`*.kdbx`、`credentials.json`、`.keel-worktrees/`。
   - 强制体积护栏：单文件未跟踪/修改上限 `5 MiB`（可配），单次增量总上限 `50 MiB`。
   - 所有被跳过文件记录在 `ShadowWipMeta.skipped_files`（仅存相对路径与原因 `secret_guard | size_limit`，绝不含内容），接管机 UI 显式横幅提示。
3. **三路自适应投递策略（零污染团队/开源代码仓）**：
   - **路径 1（Tier 0 在线首选）**：直接经 `keel/tunnel/1` 向目标机流式发送 `git bundle create - <base_oid>..wip_oid`（零外部 Git 托管商请求）。
   - **路径 2（Tier 1 私有代码仓）**：仅当 `allow_remote_wip_refs == true` 且 `firewall == false` 且确认为私有仓时，推送 `refs/keel/wip/<tid>` 到该代码仓远端（防抖 ≥ 60s，Turn 结束/Lease 释放/OS 休眠必推）。
   - **路径 3（Tier 1 团队/公有/防火墙代码仓）**：本地生成增量 `git bundle` → `XChaCha20-Poly1305` 加密 → 写入个人专用 `SyncMailbox::put_wip_bundle`，**对团队或开源 Git 远端 0 字节污染**！
4. **接收端安全水化（`ShadowWipEngine::hydrate`）**：
   - 在目标机为该线程创建独立隔离 Worktree（`git worktree add --detach <wt_dir> <base_commit_oid>`）；
   - 若存在 `staged_tree_oid`，将暂存树恢复到索引区，再将 `wip_tree_oid` 检出到工作目录，保留完整的 `git status`（staged vs unstaged 精确还原）与目标 OS 原生换行符处理。

### 4.2 单写者执行租约状态机（Single-Writer Execution Lease + Fencing）

**铁律**：任意时刻，同一 `logical_thread_id` 至多有一个节点持有活跃写执行租约（可向 Worktree 写代码、运行 ACP/Swarm、执行 Shell/PTY）；其余在线节点自动以**观察者模式**实时浏览流、发表批注、审批决策，点击「接管到本地执行（Take Over Locally）」即可触发租约流转。

```mermaid
stateDiagram-v2
    [*] --> Unclaimed
    Unclaimed --> ActiveLocal: 本机新建线程或原子抢占 (epoch=1)
    Unclaimed --> ActiveRemote: 同步到远端 LeaseAcquired

    ActiveLocal --> HandingOff: 收到对端 HandoffRequest 或本机休眠释放
    HandingOff --> ActiveRemote: 冲洗 Shadow WIP + 发布 LeaseReleased (epoch E)

    ActiveLocal --> FencedStale: 检测到远端 epoch > 本地 epoch (离线脑裂恢复)
    FencedStale --> ActiveRemote: 立即中止本地 ACP + 无损备份本地脏态至 diverged ref

    ActiveRemote --> ActiveLocal: 模式 A 在线移交 / 模式 B CAS 接管 / 模式 C Witness 抢占 (epoch=E+1)
    ActiveRemote --> SplitBrainConflict: 离线双机并发抢占同 epoch (无 CAS 目录信箱)
    ActiveLocal --> SplitBrainConflict: 离线双机并发抢占同 epoch

    SplitBrainConflict --> ActiveLocal: 确定性胜出 (高 NodeId) + 保留对方 diverged WIP 供 1-Click 审阅
    SplitBrainConflict --> ActiveRemote: 确定性让出 + 无损归档本机 diverged WIP
```

**三种零服务器友好接管模式**：
1. **模式 A — 在线优雅移交（Tier 0 P2P，Holder 在线）**：`PCb` 在 `keel/ctrl/1` 向当前 Holder `PCa` 发送 `LeaseCtrlFrame::HandoffRequest` → `PCa` 等待当前工具静默（或按用户确认取消本轮）→ 拍摄并推送最新 Shadow WIP (`final_wip_oid`) → 发出 `LeaseReleased(epoch = E)` → `PCb` 获得 `epoch = E + 1` 并直接拉取 `final_wip_oid` 开工。
2. **模式 B — 离线异步接管（Tier 1 `GitRefMailbox` / S3，Holder 已关机）**：`PCb` 先拉取最新信箱事件与 `shadow_wip_refs`；若状态为 `Released`（或心跳超时且用户点击「强制接管」），执行原子 CAS（`git push --force-with-lease` 或 S3 `If-Match`）推进至 `epoch = E + 1`；无原生 CAS 的 `FolderMailbox` 写入不可变 `.claim` 文件并提示用户当前为最终一致接管。
3. **模式 C — Tier 2 Super-Node Witness 仲裁**：若可选公网 Super-Node 在线，提供亚秒级 `WitnessCas` 加速防双写；Super-Node 离线时自动退回模式 A/B。

**Fencing 围栏与零代码丢失不变量**：
- 所有改变执行状态的 `SyncEvent`、远端 `KernelRpc` 写方法（`send_acp_prompt`/`start_swarm_run`/`pty_write`）均携带 `fencing_token = (lease_epoch, holder_node_id)`；`KernelRpc::dispatch` 前置 `LeaseGuard` 校验，拒绝一切过期 epoch 请求（`0x4B33 LeaseFenced`）。
- **绝不对未备份的用户改动执行 `git reset --hard`！** 当离线休眠后醒来的 `PCa` 发现远端已推进至 `E + 1` 进入 `FencedStale` 时，立即中止本机 ACP 进程，自动将本机 Worktree 尚未推送的脏改动无损拍摄到 **`refs/keel/wip/<tid>/diverged-e<old>-<nodeA>`**（并上传加密 `wip_bundle`），在 UI 弹出「检测到离线并发修改 — [对比差异 / 挑选合入 / 丢弃]」卡片。

### 4.3 跨节点 ACP 上下文复活协议（3-Tier Context Rehydration）

`claude-code`、`codex`、`opencode` 等引擎的原生 `acp_session_id` 与本地目录编码、本地私有文件强绑定，**严禁跨机器复用**。`PCb` 接管租约后，按三级策略复活 Agent 上下文（直接对接现有 `src-tauri/src/acp/mod.rs::start_session_internal` 与 `compose_enriched_prompt`）：

| 复活层级 | 触发条件 | 执行机制 | Token 成本 |
|---|---|---|---|
| **R1 原生恢复** | 同机 + 同引擎 + `last_rehydrated_event_id == latest_event_id` | 直接调用 ACP `session/load(local_acp_session_id)` | **0 额外 Token** |
| **R2 增量注入** | 同机 + 同引擎，但暂停期间 iPhone/他机追加了批注或审批 | `session/load` 后，通过 `compose_enriched_prompt` 在本轮前置紧凑 `<keel-sync-delta>`（仅含增量事件） | 极低（数百 Token） |
| **R3 跨机/跨引擎完整复活** | 新设备 `PCb` 接管，或切换了 ACP 引擎 | 调用 `session/new` 建立 `PCb` 本机全新 `local_acp_session_id`（仅存 `thread_local_state`），并由本地 SQLite 投影确定性拼装预算封顶（默认 **`8,000` Token / `32 KiB`**）的 **`ContextRehydrationPack`** 注入首轮提示词 | 严格封顶（≤ 8K Token） |

**`ContextRehydrationPack` 确定性六段式结构**：
1. **线程身份与目标**：`slug`、`project_key`、`branch_name`、`pr_url`、`swarm_goal`；
2. **滚动结构化检查点（`RehydrationSummaryRecord`）**：每 10 轮或租约释放时自动更新的固定模板摘要（当前目标、已拍板架构决策、关键修改文件、未完成 TODO、最近一次测试结论）；
3. **精确决策与未派发行内批注**：全部已解决 `ProductDecision` 与待处理 `InlineNote`；
4. **近期原文尾部（Verbatim Tail）**：最近 `K = 4` 轮对话正文与工具调用结论（单条原始工具输出裁剪至 `<= 1 KiB`）；
5. **精确工作区快照状态**：`base_commit_oid`、`wip_commit_oid`、`git diff --stat` 与 `skipped_files` 清单；
6. **3-Tier 记忆注入**：自动衔接现有 `src-tauri/src/acp/memory_policy.rs`（按 `project_key` 与 `firewall` 过滤 `L1/L2/L3` 记忆）。

---

## 5. 异构算力联邦、按需借用工作树磁盘治理与公网 Linux BOT 协同调试

### 5.1 异构能力声明与约束调度器

每个节点在 `keel/ctrl/1` 广播其 `CapabilityManifest`（变化时增量推送），使 Agent 与用户无需人工配置即可把任务路由到最合适的机器：

- **典型异构能力标签（`CapabilityTag`）**：
  - macOS（MacBook / Mac Studio）：`os:macos`, `arch:arm64`, `xcodebuild`, `swift`, `ios-simulator`, `metal`, `tauri-macos-bundle`, `screencapturekit`
  - Windows DevBox：`os:windows`, `arch:x86_64`, `msvc`, `cuda-gpu:<vram_gb>`, `docker-desktop`, `wsl2`, `nsis`, `webcodecs`
  - 公网 Linux Super-Node（如 SG-Oracle 4C24G）：`os:linux`, `public-ipv4`, `always-on-24x7`, `docker`, `systemd`, `keel-relay`, `ops-bot`, `webhook-ingress`
  - iPhone：`os:ios`, `mobile-companion`, `biometric-approve`, `apns-push`, `zero-code-footprint`

```rust
// crates/keel-sync/src/federation.rs

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityQuery {
    pub project_key: ProjectKey,
    pub required_tags: Vec<String>,           // 硬约束，如 ["os:macos", "xcodebuild"]
    pub preferred_tags: Vec<String>,          // 软偏好，如 ["arch:arm64"]
    pub required_scope: keel_mesh::MeshScope, // 通常为 Exec 或 RepoSync
    pub min_free_disk_mb: u64,                // 预估构建与临时工作树所需空间
    pub max_rtt_ms: Option<u32>,
    pub allow_ephemeral_borrow: bool,         // 若目标机未克隆该仓库，是否允许临时借用镜像
}
```

**调度打分优先级**：(1) 硬性满足 `required_tags`、`MeshScope` 三层鉴权、`firewall` 白名单与 `DiskBudget` 余量；(2) **数据局部性最高加权**（优先选中已持有该 `project_key` `Primary` 仓库的节点，免去镜像传输）；(3) 链路质量（`LanDirect > WanDirect > PrivateRelay > PublicRelay` + 低 RTT）；(4) 负载与剩余磁盘预算。

**MCP Hub 无缝扩展（对齐现有 `src-tauri/src/mcp_hub/tools.rs`）**：
在不破坏既有 20+ 编排工具的前提下，扩展 4 个网格感知原语：
1. `mesh_list_nodes`：查询全网在线节点、能力标签、链路类型/RTT、剩余磁盘预算及项目持有状态；
2. `mesh_exec_borrowed`：按 `CapabilityQuery` 选择异构节点，必要时水化 `EphemeralBorrowed` 工作树执行编译/测试命令，实时经 `keel/rpc/1` 流式回传日志，经 `keel/tunnel/1` 拉回构建产物；
3. `mesh_open_tunnel`：在 `keel/tunnel/1` 上开启受白名单约束的跨 NAT Loopback 端口转发（如将 Mac `127.0.0.1:5173` 映射至 Windows `127.0.0.1:15173`）；
4. 现有 `delegate_task` / `dispatch_task` 增加可选 `target_node` 与 `required_capabilities` 参数，允许主线程把整个子 Agent 委派到异构节点执行！

### 5.2 `EphemeralBorrowed` 临时借用工作树与严格磁盘预算（Mac SSD 保护）

当 Windows 借用一台**未克隆该项目**的 Mac 编译 iOS `.xcframework` / macOS `.dmg` 时，绝不允许放任 `.git`、`target/` 或 Xcode `DerivedData` 失控膨胀写满 Mac SSD：

```text
<data_dir>/ephemeral-repos/                  # 统一受 NodeDiskBudget 硬上限管控（默认 MacBook 8 GiB）
├── mirrors/<project_key_blake3_16>.git/     # 单项目共享 Bare Mirror（--filter=blob:none，多任务去重对象）
├── worktrees/<logical_thread_id>/           # 隔离 git worktree add --detach <wip_commit_oid>
├── caches/<logical_thread_id>/              # ★ 强制注入 CARGO_TARGET_DIR / DERIVED_DATA_PATH / TMPDIR
└── artifacts/<task_id>/                     # 有界输出暂存目录（拉走后按 TTL 回收）
```

**五道 SSD 保护铁律**：
1. **前置预算预留**：`keel/tunnel/1` 握手前校验 `estimated_bytes <= remaining_budget` 且宿主机真实可用磁盘 `>= host_free_floor_bytes`（默认 `10 GiB`）；不足时先同步触发 LRU GC，仍不足立即返回 `DiskBudgetExceeded (0x4B32)`。
2. **构建缓存强归口计账**：所有借用执行进程由 Keel 强制注入环境变量与构建参数（`CARGO_TARGET_DIR`、`TMPDIR`、Xcode `-derivedDataPath`、`npm_config_cache`）落入 `caches/<tid>/`，纳入实时磁盘统计，彻底堵住隐形 10 GB 构建垃圾逃逸配额的漏洞。
3. **运行时失控熔断**：后台监控任务每 `5s` 采样 `caches/<tid>` 体积；若单任务超出 `per_task_disk_cap_bytes`（或触发宿主机剩余 `< 5 GiB` 红线），立即向子进程树发送 `SIGTERM/SIGKILL` 并回报明确错误。
4. **生命周期自动清理（Auto-GC）**：任务活跃期标记 `Pinned`；结束后转入 `WarmCache`（默认构建缓存 TTL `24h`、Bare Mirror TTL `72h`，可配为 `0` 实现「用完即焚」）；每 15 分钟或低磁盘事件自动按 LRU 清理，**永不触碰 `Primary` 绑定目录**。
5. **仓库防火墙联动**：若 `project_catalog.firewall == true`，未经目标机本地会话 Consent 禁止在任何外部节点创建 `EphemeralBorrowed` 副本。

### 5.3 Tier 2 公网 Linux Super-Node（Always-On Public BOT）与跨边界协同调试

一台公网 4C24G Linux 服务器接入 Personal Mesh 后承担四个**严格解耦**的模块角色：
1. **独立 `iroh-relay` 守护进程**：提供 `TCP 443 + UDP 3478`（QAD）私有盲中继，与业务进程隔离，升级重启 `keel-server` 不中断个人 PC P2P 连接。
2. **Rendezvous 拓扑加速器**：缓存已签名 `PeerGossipRecord`，加速多 NAT 设备秒级发现。
3. **`KeelHubMailbox` + 租约 Witness + 盲推送**：24×7 托管 E2EE 事件密文与加密 Blob，提供子秒级 CAS 租约见证，并通过既有 `src-tauri/src/remote/push.rs` 向 iPhone 推送脱敏通知（仅含事件类别、项目短名与深链，**0 源码/Prompt/密钥内容**）。
4. **7×24 Public Ops BOT（`keel-server`）**：管理部署在公网 Linux 上的服务（Docker / systemd / 日志 / 线上 Webhook 告警），并与位于 NAT 后的 Mac/Windows 个人电脑协同排障。

**公网 BOT ↔ NAT 后个人 PC 零信任协同调试协议（Pull + Human Approve，严禁无授权反控）**：
- `SuperNode` 证书在协议层永久剥离 `MESH_ADMIN`、`APPROVE`、`DESKTOP_VIEW`、`DESKTOP_CONTROL`；个人 PC 默认 `LocalInboundPolicy` 拒绝来自 `SuperNode` 的入站 `Exec` 与未白名单 `Tunnel`。
- **协同排障标准闭环**：
  1. 公网 BOT 捕获线上异常（如 Staging API 500），创建线程记录诊断日志与复现建议，通过 `SyncEvent`（`Interact` Scope）同步至全网并触发手机盲推；
  2. 人类用户在 iPhone 或 Mac 审阅后点击 **Approve**（人工 `Approve` Scope）；
  3. Mac/Windows 主动发起 `keel/tunnel/1` 正向隧道连接公网 Linux 的 `127.0.0.1` 调试端口（如 Node/Rust 调试器、数据库、私有管理面，无需在公网暴露这些端口！）；若需公网回调命中本机开发服务，则由本机显式注册一次性白名单端口与限时 Consent 放行；
  4. 公网 BOT 与 NAT 后 Mac 上的本地 Agent 在同一线程的 **Swarm Board** 中并行协作（BOT 负责实时抓线上日志/流量，本地 Agent 负责改代码/跑单测/发 PR），全程共享上下文且零横向渗透风险。

---

## 6. 三大端到端场景全链路时序（End-to-End Architecture Traces）

### Trace 1：零服务器跨机异步接力（Mac 关机 → Tier 1 `SyncMailbox` + Shadow WIP → Windows 无缝续做）

```mermaid
sequenceDiagram
    autonumber
    participant Mac as MacBook (PCa 家庭 NAT 后)
    participant T1 as Tier 1 SyncMailbox (私有 Git 同步仓 / S3)
    participant Win as Windows PC (PCb 办公 NAT 后)

    Note over Mac: PCa 持有线程 T 租约 (epoch=3)，本地 ACP 修改了 4 个未提交文件
    Mac->>Mac: Turn 结束或合盖休眠：ShadowWipEngine 临时索引拍 2-Tree 快照 (拦截 .env) + 写 LeaseReleased(epoch=3)
    Mac->>T1: 推送加密 EncryptedEventBatch (XChaCha20-Poly1305) + 推送 WIP Ref 或加密 wip_bundle
    T1-->>Mac: PushReceipt OK
    Note over Mac: MacBook 彻底关机离线 (0 VPS, 0 在线对端)

    Note over Win: 数小时后，用户在 Windows 打开 Keel
    Win->>T1: pull_events(local_frontier) + sync_pki_bundles()
    T1-->>Win: 返回加密批次 + 吊销与密钥轮换状态
    Win->>Win: 验签 Ed25519 -> 解密 -> 幂等投影 SQLite -> UI 展示完整对话与 Diff 摘要

    Note over Win: 用户点击「在本地继续执行 (Take Over Locally)」
    Win->>T1: cas_lease(expected_epoch=3 -> next_epoch=4, Git force-with-lease 或 S3 If-Match)
    T1-->>Win: LeaseCasOutcome (accepted=true, epoch=4)
    Win->>T1: 拉取 refs/keel/wip/<T> 或加密 wip_bundle
    Win->>Win: 创建隔离 Worktree 水化 staged/unstaged 脏态 + 提示跳过 .env + 拼装 <=8K token ContextRehydrationPack 启动新 ACP 会话
    Win->>T1: 异步刷盘 LeaseAcquired(epoch=4) 与新回合 SyncEvent
```

### Trace 2：异构能力借用 + 跨 NAT Loopback 端口转发 + SSD Auto-GC（Windows 借用 Mac 编译与预览）

```mermaid
sequenceDiagram
    autonumber
    participant Win as Windows PC (持有 Primary 源码仓)
    participant Mesh as crates/keel-mesh (Tier 0 P2P QUIC)
    participant Mac as MacBook (未克隆该仓 · xcodebuild + Swift)

    Win->>Mesh: CapabilityQuery(required=["os:macos", "xcodebuild"], min_disk=2GiB)
    Mesh-->>Win: 命中 MacBook (LanDirect 1.4ms, 剩余预算 6.8GiB)

    Win->>Mac: [keel/rpc/1 PRI=+50] mesh_exec_borrowed(project_key, base_oid, wip_oid, cmd="xcodebuild ...")
    Mac->>Mac: 三层鉴权 (Cert ∩ LocalInboundPolicy ∩ Firewall) + 预留 NodeDiskBudget 2GiB (不足则先 LRU GC)
    Mac->>Win: [keel/tunnel/1 PRI=-20] TransferOpen(GitBundle base_oid..wip_oid)
    Win-->>Mac: 流式传输增量 Git Bundle (BLAKE3 校验 + 直连亲和)

    Mac->>Mac: 更新 bare mirror -> 检出隔离 worktrees/<T> -> 注入 DERIVED_DATA_PATH/CARGO_TARGET_DIR -> 每 5s 巡检磁盘红线
    Mac-->>Win: [keel/rpc/1 PRI=+10] StreamChunk(Stdout/Stderr, 信用量背压)
    Mac-->>Win: [keel/tunnel/1 PRI=-20] 回传构建产物 (.xcframework / 日志)

    Note over Win,Mac: Mac 启动白名单本地预览服务 127.0.0.1:5173
    Win->>Mac: [keel/tunnel/1 PRI=+20] TcpTunnelOpen(127.0.0.1:5173)
    Mac-->>Win: TcpTunnelAck(ok=true) -> 升级为 64KiB Raw Splice 零拷贝双向转发
    Note over Win: Windows 浏览器直开 http://127.0.0.1:15173 实时 HMR 调试 Mac 服务

    Note over Mac: 任务结束：解除 Pinned -> 转入 WarmCache (TTL 24h) -> 到期或低磁盘触发 Auto-GC 保护 Mac SSD
```

### Trace 3：Tier 2 公网 Linux BOT 告警 → iPhone 审批 → NAT 后 Mac 联调（含远期远程桌面演进）

```mermaid
sequenceDiagram
    autonumber
    participant Bot as SG-Oracle SuperNode (Public BOT + Relay + Hub)
    participant iOS as iPhone (KeelMobile 5G)
    participant Mac as MacBook (NAT 后 Primary 仓库)
    participant Win as Windows PC (远期 M4 可选视图)

    Note over Bot: 线上容器告警：Staging API 持续 500
    Bot->>Bot: 抓取日志与火焰图 -> 创建线程 T_ops -> 发 SyncEvent(Interact) 与审批决策提案
    Bot-->>iOS: BlindPushNotification (仅脱敏标题与深链，0 源码/日志正文)

    iOS->>Bot: [keel/ctrl/1 + keel/rpc/1] 唤醒拉取摘要 -> 人类审阅后点击 Approve
    Note over iOS,Bot: iPhone 签发 DecisionResolved (Approve Scope，审计记录 caller_node_id)

    Bot-->>Mac: [keel/ctrl/1] 实时推送线程 T_ops 与人类审批结果 (经私有 Relay 或直连)
    Note over Mac: Mac 校验审批来自已认证人类节点 (绝不接受 SuperNode 自行 Exec)
    Mac->>Bot: [keel/tunnel/1] 正向开启 Loopback 隧道访问 SG-Oracle 127.0.0.1:9229 调试端口
    par Swarm Board 协同排障
        Bot->>Mac: 持续汇报公网流量与容器指标
        Mac->>Bot: 本地 ACP Agent 定位根因、跑通单测并提交 PR
    end

    opt 远期 M4 演进：用户在 Windows 的 Keel 内实时查看/调试 Mac Xcode Simulator
        Win->>Mac: [keel/ctrl/1] CtrlConsentFrame::RequestConsent(DesktopView | DesktopControl)
        Note over Mac: 三重锁：Mac 本地确认弹窗 + 顶部横幅 + 开启 RemoteControlledGuardMode
        Mac-->>Win: [keel/media/1] Bi#0 信令 + Uni IDR + Datagram P-Frame 与 120Hz 光标 (零 HoL)
        Win-->>Mac: [keel/rpc/1 PRI=+100] InputControlEnvelope (绑定 grant_id 与 session_id)
    end
```

---

## 7. 分阶段落地路线图与可量化验收门禁（M1 → M4）

| 阶段 | 核心交付范围 | 关键代码落点 | 可自动化验证的量化验收门禁（Acceptance Gates） |
|---|---|---|---|
| **M1：`crates/keel-mesh` 底座与单端点收口** | 1. 根目录统一 Cargo Workspace，全仓锁定 `iroh 1.7` / `noq 1.7`；<br>2. 实现 `MeshRootKey` (BIP-39)、`NodeCert` (Depth ≤ 1)、`KeyVault`、CSPRNG 替换双 UUIDv4、`RevocationBundle` CRDT 与 `DataEpochKey` X25519 信封轮换；<br>3. 单一对称 `MeshNode` 替换割裂的 `KeelP2pServer` + `RemoteHostManager`；<br>4. 上线 `keel/ctrl/1` + `keel/rpc/1` + 4 级 `PrivacyMode` + `LinkTelemetrySnapshot` + `keel/sync/1` 过渡兼容；<br>5. 删除 `keel-mobile-ffi/src/protocol.rs` 重复代码，接入 iOS Keychain。 | `Cargo.toml`<br>`crates/keel-mesh/`<br>`crates/keel-mobile-ffi/`<br>`src-tauri/src/remote/`<br>`src-tauri/src/store/schema.rs` | 1. **四端编译零错误**：macOS (`aarch64-apple-darwin`)、Windows (`x86_64-pc-windows-msvc`)、Linux (`x86_64-unknown-linux-gnu`) 与 iOS (`aarch64-apple-ios` XCFramework) 全部通过 CI；<br>2. **零服务器传递信任集成测试**：3 个本地 `MeshNode`（A 签发 B 与 C，随后销毁 A）下 B 与 C 无需二次配对即可建立双向认证通信；<br>3. **吊销与级联熔断测试**：吊销设备后 `< 500ms` 踢断现存连接（`0x4B10`），级联吊销 Admin 后其签发的所有 Leaf 立即被拒；<br>4. **隐私零泄漏抓包测试**：`DirectOrPrivateRelayOnly` 模式下抓包确认向 n0 Pkarr/DNS/Public Relay 发送报文数为 **0**。 |
| **M2：Local-First 同步、Tier 1 信箱、Shadow WIP 与复活** | 1. 新建 `crates/keel-sync`；落地 `project_catalog` / `project_bindings` / `thread_local_state` / `sync_events` / `thread_leases` / `blob_store_index` 迁移；<br>2. 实现 `P2pLiveSync`、`GitRefMailbox`、`ObjectStoreMailbox`、`FolderMailbox` 与 `XChaCha20-Poly1305` 零知识加密；<br>3. 实现 2-Tree 非污染 `ShadowWipEngine`（含 Secret 守卫黑名单与三路投递）；<br>4. 实现 Single-Writer Lease + Fencing + 非破坏性 `diverged` WIP 保护；<br>5. 实现 3 级 ACP `ContextRehydrationPack` 与 Blob LRU Auto-GC。 | `crates/keel-sync/`<br>`src-tauri/src/store/`<br>`src-tauri/src/workspace/git.rs`<br>`src-tauri/src/acp/mod.rs`<br>`src-tauri/src/remote/rpc.rs` | 1. **零服务器关机接力 E2E**：节点 A 写对话+4 个未提交文件（含 1 个 `.env` 和 1 张粘贴图）→ 刷盘 `GitRefMailbox` 并停止 A → 节点 B 从冷启动拉取、CAS 夺租约、水化工作树并续聊；验证 `.env` 零泄漏、staged/unstaged 边界 100% 还原、粘贴图正常显示；<br>2. **脑裂无损模拟测试**：A/B 断网各改同一线程并同时写入同一文件，重连后确定性收敛且双方改动 0 字节丢失（自动生成 `diverged` ref）；<br>3. **Blob LRU 压测**：写入超 150% 配额 Blob，确认 `outbox_pending` 0 误删且稳态体积收敛至 `<= 75%` 配额；<br>4. **Rehydration 预算测试**：模拟 100 轮超长对话跨机接管，生成包严格 `<= 32 KiB`。 |
| **M3：`keel/tunnel/1`、异构算力联邦与 Tier 2 Super-Node** | 1. 上线 `keel/tunnel/1`（SSRF 锁死 Loopback 的 TCP Raw Splice + BLAKE3 Git/Blob 传输 + `StreamAffinity`）；<br>2. 落地 `CapabilityManifest`、`CapabilityScheduler` 与 4 个网格 MCP 工具；<br>3. 落地 `EphemeralBorrowed` Bare Mirror + 隔离 `CARGO_TARGET_DIR`/`DerivedData` 磁盘计账 + 运行时超限熔断 + Auto-GC；<br>4. 拆出无 GUI 依赖的独立 `crates/keel-server`，提供独立/嵌入式 `iroh-relay`（TCP 443 + UDP 3478 QAD）、`KeelHubMailbox`、Lease Witness 与公网 BOT 协同调试流。 | `crates/keel-mesh/src/tunnel/`<br>`crates/keel-sync/src/federation.rs`<br>`crates/keel-server/`<br>`src-tauri/src/mcp_hub/tools.rs` | 1. **跨 NAT 端口转发与 SSRF 测试**：通过 `keel/tunnel/1` 代理 Vite HMR WebSocket 延迟开销 `< 50ms`；请求 `169.254.169.254` 或未白名单端口 100% 返回 `PORT_NOT_ALLOWED`；<br>2. **Mac SSD 熔断压测**：模拟借用构建任务在 `CARGO_TARGET_DIR` 疯狂写 3 GB 超过 512 MB 任务配额，`< 10s` 内强制终止进程并清理至配额内，`Primary` 仓库完好无损；<br>3. **失陷 Super-Node 红队测试**：模拟公网 `SuperNode` 私钥被盗后尝试向个人 PC 发起 `exec`/`desktop_control`/`approve`/`mesh_admin`，全部 100% 被拒；吊销 `SuperNode` 后个人 PC 间 Tier 0/1 同步 0 中断。 |
| **M4：`keel/media/1` 应用内远程桌面即插即用** | 1. 无需改动 `keel-mesh` 传输层，接入 macOS `ScreenCaptureKit + VideoToolbox` 编码器与 Windows `WebCodecs` 解码渲染器；<br>2. 启用 120Hz 硬件光标 Datagram 轨、可选 XOR-FEC 与 GCC 风格 ABR；<br>3. 落地三重锁 `SessionConsentGrant` UI、不可隐藏视觉横幅、物理键鼠优先、`Cmd+Shift+Esc` 熔断与 `RemoteControlledGuardMode`。 | `crates/keel-mesh/src/media/`<br>macOS/Windows 采集渲染适配层<br>桌面端 Consent UI | 1. **延迟与抗丢包门禁**：LAN 玻璃到玻璃延迟 `< 30ms`、WAN P2P `< 80ms`；注入 3% 随机丢包时无 TCP 式卡死（无 HoL 阻塞），120Hz 光标持续跟手；<br>2. **安全熔断测试**：Mac 锁屏/休眠或按下 `Cmd+Shift+Esc` 后 `< 100ms` 切断视频与输入并发送 `ReleaseAllKeys`；<br>3. **防自我提权测试**：远控活跃期间合成鼠标尝试点击「导出助记词 / 吊销设备 / 修改策略」100% 被 `RemoteControlledGuardMode` 拦截。 |

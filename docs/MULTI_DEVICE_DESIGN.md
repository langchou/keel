# Keel 多端共联架构设计规范（Multi-Device Co-Connection Design）

> **优先级定位**
> - **高优先级（主线）**：多端共联——常驻主机无头运行（`keel-server`）+ 纯 Rust **`iroh`** P2P QUIC 加密互联 + 桌面端多主机控制室 + 面向原生 Swift (iOS) / Kotlin (Android) 的 Rust UniFFI 共享客户端底座。
> - **低优先级（远期预留）**：远程桌面（屏幕采集与键鼠控制）——当前仅在设备权限 Scope（`desktop:view` / `desktop:control`）与多路复用 ALPN 命名空间中预留扩展位，**阶段 1–3 不编写屏幕采集/远控业务代码**。

---

## 一、核心设计铁律

1. **单主机权威（Single-Host Authority）**：源码、Git Worktree、`.env`、本地 ACP 进程、SQLite 状态库与模型订阅凭证**永远留在执行宿主机**；绝不做跨机文件双向同步或跨机 SQLite 合并。
2. **零外部 VPN、零第三方账号**：不依赖外部 Tailscale 客户端、不抢占系统 VPN 槽位（与 Clash / 企业 VPN 100% 兼容）；节点基于本地持久化的 **Ed25519 密钥对** 自证身份，通过一次性二维码/配对票据完成双向公钥绑定。
3. **传输与协议全端纯 Rust 共享（UniFFI Ready）**：`remote/` 协议与 `iroh` 传输层**严格零 `tauri::` 依赖**，保证阶段 3 只需包一层薄 UniFFI 导出，即可供原生 Swift（iOS）与 Kotlin（Android）App 直接调用，桌面端与移动端零行为漂移。
4. **结构化增量事件流（`seq` 游标）**：全系统事件统一经带单调递增序号 `seq` 的 `EventBus` 广播与环形缓存；移动端/笔记本切回前台按 `since_seq` 秒级补拉，绝不推送原始高频 PTY 字节洪峰。
5. **只收窄、不扩权（Least Privilege & Instant Revoke）**：每台已配对设备落盘独立权限 Scope；宿主机一键吊销即刻断开现有 QUIC 连接并拒绝后续握手。

---

## 二、系统拓扑与模块分层

```mermaid
flowchart LR
  subgraph Host["常驻主力机 (Mac Mini / Linux VPS / 共享本机)"]
    Kernel["KeelKernel (Store + ACP + McpHub + Workspace)"]
    Bus["SeqEventBus (单调 seq + 环形缓冲)"]
    Rpc["KernelRpc (统一 JSON-RPC 分发)"]
    IrohS["KeelP2pServer (iroh 1.6 Endpoint · ALPN keel/sync/1)"]
    Kernel --> Bus
    Rpc --> Kernel
    IrohS <--> Rpc
    IrohS <--> Bus
  end

  subgraph Clients["多端原生客户端（共享同一套 Rust P2P 协议）"]
    Desktop["Keel Desktop (Tauri v2 · 多主机控制室)"]
    Mobile["Keel Mobile (Swift / Kotlin + Rust UniFFI)"]
  end

  Relay["盲加密 iroh Relay (UDP 不通时兜底, 永不见明文)"]

  Desktop <-->|QUIC P2P 直连 / 0-RTT| IrohS
  Mobile <-->|Wi-Fi / 5G QUIC 直连| IrohS
  Mobile <-.->|对称 NAT 兜底| Relay
  Relay <-.-> IrohS
```

### Rust 模块边界（阶段 1 落在 `src-tauri/src/remote/`，零 Tauri 依赖，阶段 3 可零改动抽出独立 `crates/keel-client-ffi`）

- `src-tauri/src/remote/protocol.rs`：纯数据结构与帧编解码（ALPN `keel/sync/1`、权限 Scope、QR 配对票据 `keel://pair?...`、RPC 请求/响应帧、事件订阅/补拉帧、`ReplayGap` 帧）。
- `src-tauri/src/remote/event_bus.rs`：`SeqEventBus`（实现 `EventSink` trait，同时转发给本地回调/Tauri 窗口与所有远端订阅者，维护原子 `seq` 与有界环形缓冲）。
- `src-tauri/src/remote/rpc.rs`：`KernelServices` + `KernelRpc::dispatch(method, params, caller_scopes)`——统一本地与远端的全部业务指令及细粒度 Scope 鉴权。
- `src-tauri/src/remote/p2p.rs`：
  - Ed25519 节点私钥持久化（`~/.keel/node.key`，0600 权限）；
  - `KeelP2pServer`：基于 `iroh::Endpoint` 监听 QUIC 连接，处理一次性配对握手、已信任设备自动鉴权、并发 RPC 双向流、事件增量订阅流、实时吊销踢出；
  - `KeelP2pClient`：基于 `iroh::Endpoint` 拨号宿主机，封装 `pair_with_ticket`、`call_rpc`、`subscribe_events(since_seq)`（原生 Swift/Kotlin UniFFI 直接复用此客户端！）。
- `src-tauri/src/bin/keel_server.rs`：独立无头常驻二进制 `keel-server`（无任何 GUI 依赖），支持 `--data-dir`、`--host-name`、`--print-pair`、`--relay-url`、`--no-relay`。

---

## 三、有线协议与帧格式（ALPN: `keel/sync/1`）

### 3.1 帧封装
在每条 QUIC 双向流（`open_bi` / `accept_bi`）上使用 **4 字节大端无符号长度前缀 + UTF-8 JSON 载荷**（单帧上限 `16 MiB`），避免粘包与行尾转义开销，同时对 Rust / Swift / Kotlin 调试友好。

### 3.2 流多路复用模型（单条 QUIC 连接）
每条客户端 ↔ 宿主机的 QUIC 连接建立后，宿主机直接从 TLS 握手层取得密码学已验证的 `peer_endpoint_id = conn.remote_id()`（绝不信任应用层自报 ID）：
- **Stream 类型 1：`Pair`**（未配对设备允许的唯一操作）
  - Client → Server：`PairRequest { token, deviceName, platform, requestedScopes }`
  - Server 校验一次性 `token`（有效期默认 10 分钟，单次消费、恒定时间比对），通过后把 `peer_endpoint_id` 写入 SQLite `paired_devices`，返回 `PairResponse { ok, hostId, hostName, grantedScopes, latestSeq }`。
- **Stream 类型 2：`Rpc`**（要求 `peer_endpoint_id` 存在于未吊销的 `paired_devices`）
  - Client → Server：`RpcRequest { id, method, params }`
  - Server 校验该方法所需 `DeviceScope` 是否属于该设备的 `granted_scopes`（不满足返回 `FORBIDDEN`），执行 `KernelRpc::dispatch`，返回 `RpcResponse { id, ok, result, error }`。
- **Stream 类型 3：`SubscribeEvents`**（长连接增量事件推送流）
  - Client → Server：`SubscribeEvents { sinceSeq }`
  - Server 检查 `SeqEventBus` 环形缓冲：
    - 若缓冲可完整覆盖 `sinceSeq + 1..=latestSeq`，先按序补发缺失的 `EventFrame { seq, timestamp, event, payload }`；
    - 若客户端离线过久超出缓冲最老序号，先发一帧 `ReplayGap { oldestAvailableSeq, latestSeq }`（通知客户端调一次 `bootstrap_state` 全量对账），随后持续推送实时 `EventFrame`。
- **预留流类型（远期，不实现）**：
  - `HttpTunnel`（阶段 2/3 用于手机/桌面免端口映射预览宿主机 `localhost` Dev Server）；
  - `DesktopMedia`（远期低优，仅受 `desktop:view` / `desktop:control` Scope 控制）。

---

## 四、配对安全模型、权限 Scope 与 SQLite 持久化

### 4.1 一次性配对票据格式
```text
keel://pair?v=1&t=<base64url(PairingTicketJson)>
```
其中 `PairingTicketJson` 包含：
- `v`: `1`
- `hostName`: 宿主机可读名（如 `Mac-Mini-Home`）
- `endpointAddr`: 宿主机 `iroh::EndpointAddr`（含 Ed25519 `EndpointId`、Relay URL 与直连地址提示）
- `token`: 256-bit 随机一次性配对口令（仅存内存，10 分钟自动过期，使用一次或手动撤销后立即失效）
- `expiresAt`: RFC3339 过期时间
- `defaultScopes`: 宿主机允许授予的最大权限集合（客户端只能请求子集，严格**只收窄、不扩权**）

### 4.2 细粒度权限 Scope
| Scope | 允许的操作 |
|---|---|
| `read` | `bootstrap_state`、读取线程/Diff/文件预览/子线程/诊断/引擎与模型列表、订阅事件流 |
| `chat` | 创建/保存线程、发送 ACP Prompt、取消会话、子线程追问、Swarm 留言与发起、线程交接 |
| `approve` | 响应 ACP 权限请求（`respond_acp_permission`）、回复 `ask_parent`、拍板 `ProductDecision` |
| `write` | 增删项目/记忆/全局智能体、修改设置、管理 Worktree、创建本地项目、行内 Diff 批注 |
| `terminal` | 本地懒挂载 PTY（`pty_spawn` / `pty_write` / `pty_resize` / `pty_kill`） |
| `admin` | 生成/撤销配对票据、查看与吊销已配对设备、修改本机共享策略 |
| `desktop:view` / `desktop:control` | *远期低优预留（远程桌面查看与键鼠操控，默认永不授予）* |

### 4.3 SQLite 新增表（自动幂等迁移）
1. `paired_devices`（**宿主机视角**：哪些设备被信任接入我）
   - `endpoint_id TEXT PRIMARY KEY`
   - `device_name TEXT NOT NULL`
   - `platform TEXT NOT NULL`（`macos` / `ios` / `android` / `linux` / `windows`）
   - `scopes_json TEXT NOT NULL`
   - `paired_at TEXT NOT NULL`
   - `last_seen_at TEXT NOT NULL`
   - `revoked_at TEXT`（非空即吊销，吊销时立刻主动 `close` 该设备的所有活跃 QUIC 连接）
2. `remote_hosts`（**客户端视角**：我已配对过哪些常驻机）
   - `endpoint_id TEXT PRIMARY KEY`
   - `host_name TEXT NOT NULL`
   - `endpoint_addr_json TEXT NOT NULL`（随连接成功自动刷新最新直连/Relay 路由）
   - `scopes_json TEXT NOT NULL`
   - `always_on INTEGER NOT NULL DEFAULT 1`
   - `last_seq INTEGER NOT NULL DEFAULT 0`
   - `paired_at TEXT NOT NULL`
   - `last_connected_at TEXT`

---

## 五、分阶段落地计划

### 阶段 1（本次立即落地与实测）
1. `SeqEventBus`（单调 `seq` + 2048 条环形缓冲 + 本地转发 + 远端订阅 + `ReplayGap` 检测）；
2. SQLite `paired_devices` 与 `remote_hosts` 表迁移及 CRUD；
3. `KernelServices` + `KernelRpc` 统一分发层（覆盖全量核心业务方法与 Scope 权限检查）；
4. 纯 Rust `iroh = "1.6"` `KeelP2pServer` + `KeelP2pClient`（Ed25519 持久化身份、一次性配对票据、并发 RPC、实时事件流补拉、吊销实时断连）；
5. 独立无头二进制 `keel-server`（`cargo run --bin keel-server -- --print-pair`）及桌面端多端共享控制命令注册；
6. 端到端 Rust 集成测试：**真实启动两个 `iroh` Endpoint 节点**，完成扫码票据配对 → 跨节点 `bootstrap_state` / `create_thread` / `read_local_file` RPC → 实时事件流推送 → 断线后 `since_seq` 增量补拉 → 吊销后连接立刻失效与二次拨号被拒。

### 阶段 2（紧接阶段 1）
- 桌面端内置 `RemoteHostManager` 与 `src/lib/ipc.ts` 传输路由（无缝切换本机与多台常驻主机）；
- 左侧栏多主机切换器 + 离线静默降级 + 设置页「多端共联」面板（一键开启共享、二维码展示、扫码/粘贴配对、设备吊销）。

### 阶段 3（原生移动 App：Swift + Kotlin + Rust UniFFI）
- 将 `remote/protocol` + `remote/p2p` 客户端导出为独立 `crates/keel-mobile-ffi`（UniFFI 绑定 Swift / Kotlin）；
- 原生 iOS (SwiftUI) / Android (Jetpack Compose) 聚焦移动端高频闭环：**多主机聚合列表 + `Needs You` 审批收口 + 实时流式对话/Steer + 文件与 Diff 预览**；
- 配套轻量脱敏推送网关（APNs / FCM / Webhook，仅推送状态与深链，不传输源码正文）。

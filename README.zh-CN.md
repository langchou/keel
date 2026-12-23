<div align="center">
  <img src="src-tauri/icons/128x128@2x.png" alt="Keel" width="84" height="84" />
  <h1>Keel</h1>
  <p><strong>本地优先的异构多引擎个人智能体开发工作台（ADE）与零特权个人设备网格</strong></p>

  <p>
    <a href="https://github.com/langchou/keel/releases">
      <img src="https://img.shields.io/github/v/release/langchou/keel?style=flat-square&amp;label=release&amp;color=18181B" alt="Latest Release" />
    </a>
    <img src="https://img.shields.io/badge/platform-macOS%20Apple%20Silicon%20%C2%B7%20Linux%20Server%20%C2%B7%20iOS%20SwiftUI-18181B?style=flat-square" alt="Platform Support" />
    <a href="./LICENSE">
      <img src="https://img.shields.io/badge/license-MIT--NC-18181B?style=flat-square" alt="MIT-NC License" />
    </a>
    <img src="https://img.shields.io/badge/architecture-Self--Host%20First-18181B?style=flat-square" alt="Self-Host First" />
  </p>

  <p>
    <a href="./README.md">English</a> &nbsp;|&nbsp; <strong>简体中文</strong>
  </p>
</div>

<p align="center">
  Keel 在单一本地优先的桌面工作台（Tauri v2、Rust、React 19、SQLite WAL/FTS5）中统一调度 18 种官方原厂编码智能体 CLI，内建并行 Git Worktree 编排、五层仓库防火墙、可选自托管无头 Linux <code>keel-server</code> 与纯 SwiftUI 原生 iOS 伴侣端。
</p>

<p align="center">
  <a href="#为何选择-keel">为何选择 Keel</a> &nbsp;&middot;&nbsp;
  <a href="#架构全景">架构全景</a> &nbsp;&middot;&nbsp;
  <a href="#核心能力">核心能力</a> &nbsp;&middot;&nbsp;
  <a href="#平台支持矩阵">平台支持</a> &nbsp;&middot;&nbsp;
  <a href="#快速开始">快速开始</a> &nbsp;&middot;&nbsp;
  <a href="#从源码构建">从源码构建</a> &nbsp;&middot;&nbsp;
  <a href="#安全与隐私保障">安全与隐私</a>
</p>

---

## 为何选择 Keel

大多数编码智能体工作台都迫使开发者做出不必要的妥协：被单一运行时锁定、把会话记录交由厂商云端托管，或在多台机器间疲于维护零散终端与第三方 VPN。Keel 围绕五条硬性架构不变量构建：

| 维度 | 传统智能体工具 | Keel |
|---|---|---|
| **数据主权** | 云端托管对话、强绑远端账号或黑盒厂商存储 | **本地优先、零中心云托管**：以本地 SQLite（`~/.keel/keel.db`）与本地 Git 仓库为真理源，离线开箱即用，绝不经由官方中心云。 |
| **引擎自由** | 单一分叉内核或脆弱的逆向订阅代理 | **18 种异构 ACP 引擎**：通过标准 ACP JSON-RPC 驱动 18 种官方 CLI（`12` 种原生 ACP + `6` 种 ACP 适配器），支持跨引擎 `ContextRehydrationPack` 接力与 `agy` 双热池。 |
| **个人设备网格** | 单机孤岛或需 root / TUN 驱动的第三方 VPN | **零特权个人设备网格**：离线 12 词 BIP-39 `MeshRootKey`、`iroh` QUIC P2P 与免 UDP `ssh -L` 回退。自托管 `keel-server` 被剥夺 `Admin` 与桌面控制权。 |
| **仓库硬隔离** | 全局记忆混流，所有目录均暴露给远端路由 | **五层仓库防火墙（`firewall: true`）**：将涉密仓与远端节点、远端 Bot、跨项目记忆及移动路径彻底隔离，并叠加扩展 `firewall_tainted` 染色隔离。 |
| **多智能体工程流** | 阻塞弹窗、子代理刷屏与臃肿 MCP 工具表 | **为真实多智能体工作流而生**：右侧栏非阻塞事项板、未读交付收件箱、Quiescence 汇聚唤醒、`.keel-worktrees/` 并行隔离与 `<7,000 B` MCP KV Cache 门禁。 |

---

## 架构全景

Keel 将**本地执行**与**可选自托管中继及移动协同**彻底解耦。单台工作站离线即可完整运行；双机默认通过 QUIC P2P 或 `ssh -L` 直连；可选自托管 Linux `keel-server` 仅用于提供 7x24 盲密文信箱同步、移动端网关与常驻共享 Bot，绝不持有管理或桌面控制权限。

```mermaid
flowchart LR
    subgraph Desktop["桌面微内核 (Tauri v2 · Rust · React 19)"]
        UI["工程工作台 UI<br/>齐平 1px 分栏 · Diff · 收件箱"]
        Core["Rust 本地微内核<br/>SQLite WAL/FTS5 · Git Worktree<br/>OS 沙箱 (Seatbelt / bwrap)"]
        MCP["内嵌 MCP Hub<br/>作用域 tools/list (低于 7 KB)<br/>delegate_task · bot_todo · 三层记忆"]
        Ext["扩展隔离宿主 (v1)<br/>禁网 Worker · 空源 iframe<br/>OS 钥匙串 · SSRF 防护代理"]
        UI <--> Core
        Core <--> MCP
        UI <--> Ext
        Ext <--> Core
    end

    subgraph Engines["18 种官方原厂 ACP 引擎 (stdio JSON-RPC)"]
        Primary["主力引擎 (6)<br/>Antigravity (双热池) · Claude Code<br/>Codex · OpenCode · Gemini CLI · Goose"]
        More["更多引擎 (12)<br/>Pi · Cursor · Copilot · Amp · Devin · Cline<br/>Kimi · Qwen · DeepSeek · Kiro · Vibe · Aider"]
    end

    subgraph Server["可选自托管 keel-server (Linux，零 GUI / 零 OpenSSL)"]
        P2P["SuperNode QUIC 网格<br/>E2EE 盲信箱 · 租约见证<br/>7x24 共享 Bot (零管理特权)"]
        Ops["回环运维与桥接 API<br/>127.0.0.1:8790 (Bearer / Mesh PKI)"]
        GW["账号 / 移动网关<br/>127.0.0.1:8791<br/>CertBundle + Ed25519-SHA256"]
        P2P --- Ops
        Ops --- GW
        P2P --- GW
    end

    subgraph Mobile["原生 iOS 伴侣端 (10 MiB 侧载门禁以内)"]
        IOS["纯 SwiftUI + CryptoKit<br/>Ed25519 · X25519 · ChaCha20-Poly1305<br/>审批拍板 · 流式追踪 · 无签名侧载"]
    end

    Core <-->|"ACP stdio + ContextRehydrationPack"| Engines
    MCP -.->|"按会话裁剪工具集"| Engines
    Core <-->|"iroh QUIC P2P (keel/ctrl,rpc,tunnel/1)"| P2P
    Core <-->|"免 UDP ssh -L 隧道"| Ops
    GW <-->|"HTTPS / WebSocket E2EE<br/>since_seq 增量回放"| IOS
```

---

## 核心能力

### 1. 多引擎统一编排与 KV Cache 纪律

Keel 直接通过标准 ACP stdio JSON-RPC 驱动官方原厂 CLI，支持按会话或按 Bot 独立配置引擎、模型与推理强度。

| 分组 | 引擎与启动方式 | 接入形态 |
|---|---|---|
| **主力引擎 (6)** | **Antigravity**（`agy acp --stdio`）、**OpenCode**（`opencode acp`）、**Gemini CLI**（`gemini --experimental-acp`）、**Goose**（`goose acp`） | 原生 ACP |
| **主力引擎 (6)** | **Claude Code**（`claude-code-acp`）、**Codex**（`codex-acp`） | ACP 适配器 |
| **更多引擎 (12)** | **Cursor CLI**（`cursor-agent acp`）、**GitHub Copilot**（`copilot --acp`）、**Devin CLI**（`devin acp`）、**Cline CLI**（`cline --acp`）、**Kimi CLI**（`kimi acp`）、**Qwen Code**（`qwen --acp`）、**DeepSeek Harness**（`dsh acp`）、**Kiro CLI**（`kiro-cli acp`） | 原生 ACP |
| **更多引擎 (12)** | **Pi**（`pi-acp`，支持 `--thinking` 映射）、**Amp**（`amp-acp`）、**Mistral Vibe**（`vibe-acp`）、**Aider**（`aider-acp`） | ACP 适配器 |

- **`agy` 双热守护进程池**：将常驻 `agy acp` 守护进程拆分为 `default` 与 `worktrees` 两个池槽（常驻上限 2 个），避免临时 Worktree 启停破坏主对话的 Prompt Cache 前缀。
- **跨引擎接力（`ContextRehydrationPack`）**：生成确定性 6 段式上下文重注包（线程身份、滚动摘要、已拍板决策与批注、近期原文回合且工具输出截断 `<=1 KiB`、Git Diff 快照与防火墙过滤后的记忆），体积严格锁定在 `<=32 KiB`（`8,000` tokens）。
- **`<7,000 B` MCP KV Cache 门禁**：内嵌 MCP Hub 按线程角色动态裁剪 `tools/list`，普通会话工具声明严格低于 `7,000` 字节，保障 Prompt Cache 命中率。

### 2. 专职 Bot、主管工作流与未读交付收件箱

- **磁盘权威身份与记忆**：Bot 人设与长期事实以纯 Markdown 存放于 `~/.keel/bots/<slug>/SOUL.md` 与 `~/.keel/bots/<slug>/MEMORY.md`（上下文读取上限 `8 KiB`），并与 SQLite 同步。
- **零 Token 预检与可靠定时调度**：定时 Bot 唤醒模型前先执行最长 60 秒、剥离敏感环境变量且受限输出的 Shell 预检（`precheck_cmd`）；返回 `[SILENT_OK]` / `NO_REPLY` 时静默收敛；支持 IANA/POSIX 时区调度、连续 3 次失败触发 `circuit_open` 熔断以及应用重启后僵尸子代理线程自愈。
- **并行 Worktree 派单与 Quiescence 静默汇聚**：`delegate_task` 在隔离 `.keel-worktrees/` 分支（`isolation: "worktree"`）或共享工作区（`isolation: "shared"`，常用于只读排查）并行派生子代理，待关联子任务全部收敛后由 Quiescence 机制合并为单次父线程唤醒。
- **非阻塞事项板、关单守卫与交付收件箱**：结构化拍板卡（`ask_user_questions`）位于右侧栏事项板而不阻塞主对话流；关单硬守卫拒绝关闭仍有活跃子任务或待拍板决策的事项；Bot 结单交付归集至**未读交付收件箱**，支持**永久置顶交付卡**并自动提取文件、Commit 与 Diff 链接。

### 3. 克制专注的工程工作台与纵深防御

- **克制工程美学**：对标 `t3code` 的齐平 `1px` 细线分栏布局，高对比度黑曜石暗色（`linear`）与中性锌白浅色（`geist`）主题，32 px 行高无树线侧边栏，静态 `lucide-react` 图标、官方 `@lobehub/icons-static-svg` 引擎标识与几何首字母徽标（`EntityMonogram`），零多余装饰动画。
- **Hunk 级 Diff 与独立 AI 自审**：支持统一/双栏 Diff（`all`、`unstaged`、`staged`、`branch`）与 Hunk 级暂存/取消暂存/丢弃（`git_stage_hunk`、`git_unstage_hunk`、`git_discard_hunk`）、行级批注派发，以及独立 AI 自审（`P0` / `P1` / `P2` 分级结果，支持跳转代码行与一键派修）。
- **操作系统沙箱与 Shell AST 风险门禁**：按仓库启停 macOS `Seatbelt` 与 Linux `bubblewrap`（`bwrap`）沙箱，拒绝访问 `~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.kube`、`~/.keel/mesh-vault` 及 macOS TCC 隐私目录（`~/Music`、`~/Pictures`、`~/Movies`、`~/Library/Calendars`、`~/Library/Reminders`、`~/Library/Application Support/AddressBook`）。四级 Shell 词法风险分类器（`ReadOnly` 至 `DestructiveOrPrivilege`）在全自动模式下仍硬拦截破坏性命令，并自动脱敏日志与输出中的密钥。
- **三层本地 FTS5 记忆**：本地 SQLite WAL + FTS5 管理 `L1` 个人偏好、`L2` 跨项目关联与 `L3` 仓库私有记忆，首轮注入锁定 `6 KiB` 预算并强制隔离 `bot_private` 私有记忆。

### 4. 个人设备网格、自托管 `keel-server` 与原生 iOS 伴侣端

- **零特权用户态个人网格（`keel-mesh`）**：以离线 12 词 BIP-39 `MeshRootKey` 为信任根，配合 `Ed25519` 设备证书、`X25519` 密钥协商与 `XChaCha20-Poly1305` E2EE。通过 `iroh` QUIC 建立四条 ALPN 信道（`keel/ctrl/1`、`keel/rpc/1`、`keel/tunnel/1`、`keel/media/1`），并在受限网络下自动回退至免 UDP `ssh -L` 隧道。
- **跨系统物理桌面实时调试（`keel/media/1`）**：基于 RFC 9221 QUIC 数据报与 IDR 关键帧实现工作台内跨机实时视口调试，强制单次会话显式授权、`1,500 ms` 物理输入优先避让以及 **50 ms 操作系统锁屏看门狗**急停开关。
- **无头 Linux `keel-server`（Tier-2 SuperNode）**：纯 Rust 守护进程，零 GUI、零 OpenSSL 依赖。严格分离仅限回环访问的运维 API（`127.0.0.1:8790`，`0600` Bearer Token）与可选账号/移动网关（`127.0.0.1:8791`）。
- **原生 SwiftUI iOS 伴侣端（`apps/ios/KeelMobile`）**：100% 原生 SwiftUI + Apple CryptoKit（`Ed25519`、`X25519`、`ChaCha20-Poly1305`），面向 iOS 17+，零内嵌 Framework/动态库、零 `.appex` 扩展、空 Entitlements（`<dict/>`），严格通过 `<10 MiB` 无签名 `.ipa` 侧载门禁（SideStore / AltStore）。支持扫码 + SAS 入网、`since_seq` 增量回放、Bot 流式对话、单手 Todo 拍板与盲推 `keel://` 深链。

### 5. 沙箱化外部扩展微内核（`keel-extension.json` v1）

- **自动发现与声明式审批**：自动扫描 `~/.keel/extensions/` 下的目录与符号链接，支持零拷贝本地开发目录热重载（`local_link`）及校验后的离线归档导入，安装前强制审批声明式权限指纹。
- **禁网 Worker + 空源 iframe**：后台代码运行于禁用网络且冻结全局/原型网络 API 的 Web Worker，界面面板隔离于 `sandbox="allow-scripts"` 空源 iframe（`default-src 'none'; connect-src 'none'`）并由会话 Nonce 鉴权。
- **钥匙串托管与防 DNS 重绑定 SSRF 代理**：密钥仅存于系统原生钥匙串，由 Rust 宿主 HTTP 代理在发包时注入；自定义建连前 DNS 解析器会在建立 TCP 连接前校验所有解析 IP，阻断私网/回环目标并封堵 DNS Rebinding TOCTOU 窗口。
- **防火墙染色继承**：外部扩展创建的事项卡片、活跃轮次及 `delegate_task` 子线程自动继承 `firewall_tainted`，阻断外部不受信任载荷写入 `L1` / `L2` 跨项目记忆。

---

## 平台支持矩阵

| 平台 / 组件 | 架构 | 分发形态 | 当前状态 | 说明 |
|---|---|---|---|---|
| **macOS 桌面端** | Apple Silicon (`arm64`) | `.dmg`、`.app.tar.gz` | 已支持 | 深层 ad-hoc 签名，首次启动需执行一次 `xattr -cr` |
| **Linux `keel-server`** | `amd64` / `arm64` | 预编译 `.tar.gz` + 一键安装脚本 | 已支持 | 纯 Rust 无头守护进程，零 GUI / 零 OpenSSL 依赖 |
| **iOS 伴侣端** | `arm64` (iOS 17+) | 无签名 `.ipa` + SideStore `source.json` | 已支持 | 纯 SwiftUI + CryptoKit，适用于 SideStore / AltStore 侧载 |
| **Windows 桌面端** | `x86_64` | NSIS `.exe` / `.msi` | 实验性 | 构建链路已就绪，常规 Release 暂未提供预编译包，可自行源码构建 |
| **macOS Intel / Linux 桌面端** | `x86_64` | 源码构建 | 社区自编译 | 未提供预编译桌面安装包，参考下方[从源码构建](#从源码构建) |

---

## 快速开始

### 1. 安装 macOS 桌面端（Apple Silicon）

从 [GitHub Releases](https://github.com/langchou/keel/releases/latest) 下载 `Keel_<version>_aarch64.dmg` 与 `SHA256SUMS.txt`，校验哈希后将 `Keel.app` 拖入 `/Applications`：

```bash
shasum -a 256 --ignore-missing -c SHA256SUMS.txt
```

公开版采用 **深层 ad-hoc 签名**（未经 Apple Developer ID 公证），首次启动前请执行一次以下命令清除隔离属性：

```bash
xattr -cr /Applications/Keel.app
open /Applications/Keel.app
```

### 2. 连接已安装的编码引擎 CLI

Keel 启动时自动探测本机 CLI（可在 **设置 -> AI 引擎** 中管理路径与默认项）。按需安装并登录常用引擎：

```bash
# Antigravity（原生 ACP：agy acp --stdio）
agy login

# Claude Code（ACP 适配器）
npm i -g @zed-industries/claude-code-acp

# Codex（ACP 适配器）
npm i -g @zed-industries/codex-acp

# OpenCode（原生 ACP：opencode acp）
brew install opencode

# Gemini CLI（原生 ACP：gemini --experimental-acp）
npm i -g @google/gemini-cli

# Goose（原生 ACP：goose acp）
brew install block-goose-cli
```

其余原生引擎（`cursor-agent`、`copilot`、`devin`、`cline`、`kimi`、`qwen`、`dsh`、`kiro-cli`）及适配器引擎（`pi-acp`、`amp-acp`、`vibe-acp`、`aider-acp`）安装于 `PATH` 或常见用户可执行目录后即可自动识别接入。

### 3. 一键部署可选自托管 Linux `keel-server`（`amd64` / `arm64`）

1. 在 Keel 桌面端 **Keel Connect** 页面生成一次性入网票据（`keel://enroll?v=2&t=...`）。
2. 在目标 Linux 服务器执行一键安装与入网命令：

```bash
curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
  | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash
```

[`scripts/install-keel-server.sh`](./scripts/install-keel-server.sh) 直接拉取静态 `latest.json` 清单（零 GitHub API 限流），下载预编译包并强制校验 `SHA256SUMS.txt`（无匹配二进制时自动回退源码编译），通过环境变量/标准输入安全传递票据，配置 `systemd`（或 `--user` 模式）并校验 `/healthz`。如需指定 GitHub 镜像前缀或自托管 Gitea 源，通过 `bash -s --` 传入安装脚本参数，例如：

```bash
curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
  | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash -s -- --github-url https://mirror.example.com
```

*（自托管 Gitea 镜像请使用 `--source gitea --gitea-url <URL>`。）*

如需为自有域名生成 Docker Compose、`systemd` 或 `iroh-relay` 部署模板：

```bash
keel-server print-deploy --format all --domain relay.example.com
```

---

## 从源码构建

### 前置依赖

- **Node.js 22+** 与 **pnpm**
- **Rust stable** 工具链（`cargo` / `rustc`）
- **Tauri v2 系统依赖**（macOS 需 Xcode Command Line Tools；Linux 桌面端需 WebKitGTK / GTK 开发包）
- **macOS + Xcode 16+ + `xcodegen`**（仅构建无签名 iOS `.ipa` 时需要）

### 桌面端开发与构建（Tauri v2 + React 19）

```bash
pnpm install
pnpm typecheck
pnpm build

# 启动本地桌面开发窗口
pnpm tauri dev

# 构建桌面端发布包
pnpm tauri build
```

### Rust 微内核、Mesh Crate 与无头 `keel-server`

```bash
# 校验与测试桌面微内核
cargo check --manifest-path src-tauri/Cargo.toml --bins --lib
cargo test --manifest-path src-tauri/Cargo.toml --lib

# 构建无头 Linux SuperNode 可执行文件
cargo build --release --manifest-path crates/keel-server/Cargo.toml --bin keel-server

# 运行 Mesh、Sync 与 Server 单元测试
cargo test --manifest-path crates/keel-mesh/Cargo.toml
cargo test --manifest-path crates/keel-sync/Cargo.toml
cargo test --manifest-path crates/keel-server/Cargo.toml
```

### 原生 iOS 伴侣端（无签名侧载 `.ipa`）

```bash
# 通过 xcodegen 生成工程、编译无签名 arm64 Release .ipa，
# 并自动执行 apps/ios/scripts/verify-sideload-compliance.sh 侧载合规门禁
./apps/ios/scripts/build-unsigned-ipa.sh
```

### 自托管官网与账号门户（可选）

```bash
pnpm --dir apps/web install
pnpm --dir apps/web build
```

---

## 仓库目录结构

```text
keel/
├── src/                      # React 19 + TypeScript 桌面前端工作台
├── src-tauri/                # Tauri v2 + Rust 本地微内核（ACP、MCP Hub、Worktree、沙箱、SQLite）
├── crates/
│   ├── keel-mesh/            # 纯 Rust 零特权个人设备网格、PKI 与 ALPN 传输层
│   ├── keel-sync/            # 本地优先事件同步、租约与 ContextRehydrationPack
│   ├── keel-server/          # 无头 Tier-2 Linux SuperNode（零 GUI、零 OpenSSL）
│   └── keel-mobile-ffi/      # 可选 UniFFI Rust 核心绑定（纯 SwiftUI 无签名侧载 iOS 端不依赖）
├── apps/
│   ├── ios/                  # 纯 SwiftUI + CryptoKit 原生 iOS 伴侣端与侧载合规脚本
│   └── web/                  # 项目落地页与自托管账号门户
├── deploy/                   # Linux SuperNode 自托管部署模板（systemd、Docker、Caddy、iroh-relay）
├── docs/                     # 架构、设备网格协议与主管工作流设计文档
└── scripts/                  # 服务端一键安装、校验与发版辅助脚本
```

---

## 安全与隐私保障

| 安全边界 | 落实机制 |
|---|---|
| **遥测与数据主权** | 零默认遥测、零官方中心云托管；本地数据仅存于 `~/.keel/`，可选外网中继完全运行在你自主掌控的 `keel-server` 上。 |
| **五层仓库防火墙** | `firewall: true` 硬拦截远端节点/远端 Bot 派发、跨项目记忆读写、跨项目上下文重注与移动端主机路径暴露；`firewall_tainted` 隔离不受信任扩展轮次与子线程。 |
| **SuperNode 权限天花板** | 协议层永久禁止 `keel-server` 持有 `MeshRootKey`、`Admin` 或桌面控制权限；运维 API 仅绑定回环（`127.0.0.1:8790`），与可选账号/移动网关（`127.0.0.1:8791`）严格分离。 |
| **凭据、命令与系统隐私** | 密钥托管于系统原生钥匙串；日志与输出自动脱敏 API Key、Token 与 PEM 头；高危 Shell 命令触发硬拦截；文件监听、检索、沙箱与分类器统一拦截 macOS TCC 隐私媒体目录。 |

---

## 开源许可

本项目采用 **[MIT Non-Commercial License (MIT-NC)](./LICENSE)** 发布：

- **非商业场景免费**：个人使用、学习研究、学术用途及其他非商业场景下的使用、复制、修改与再分发均免费（须保留原始版权与非商业限制声明）。
- **商业用途需单独授权**：任何商业用途（包括但不限于商业产品、付费服务、SaaS 托管或盈利性企业生产部署）须事先通过 [github.com/langchou/keel](https://github.com/langchou/keel) 联系 `langchou` 获取书面商业授权。

完整版本变更记录见 [`CHANGELOG.md`](./CHANGELOG.md)。

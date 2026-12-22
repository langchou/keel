# Keel

Keel 是一个 **Self-Host 优先** 的轻量级个人多智能体开发工作台（Agentic Development Environment, ADE），基于 **Tauri v2 + Rust 微内核 + ACP 协议 + React 19** 构建。

Keel 将不同厂商的编码智能体统一纳入同一本地工作台，通过主控 Bot 编排、并行 Git Worktree 隔离、非阻塞事项板与自托管个人设备网格（Keel Connect），让开发者专注于目标拆解、关键方案拍板与代码交付，而无需托管任何数据至中心云端。

- 仓库地址：`https://github.com/langchou/keel`
- 许可协议：[MIT Non-Commercial License (MIT-NC)](./LICENSE)

---

## 核心能力

- **多引擎统一接入（ACP / MCP）**：支持 Antigravity (`agy`)、Claude Code、Codex、Gemini CLI、OpenCode、Pi、Goose 等兼容 ACP 协议的编码智能体，按会话或 Bot 独立配置引擎、模型与推理深度。
- **专职 Bot 与多仓库并行 Worktree 编排**：内置研发主管与专职 Bot 模板，支持跨本地仓库自动创建隔离 `.keel-worktrees/` 分支并行开发、独立代码审查与 Diff 验收。
- **非阻塞事项板与结构化决策**：在右侧栏集中管理多轮异步子任务、验收标准（AC）与结构化问答卡片，不打断主对话流。
- **三层本地记忆与仓库防火墙隔离**：基于本地 SQLite + FTS5 管理全局偏好、跨仓关联与项目私有记忆；支持为敏感仓库开启 `firewall: true` 硬隔离，阻止源码与记忆外流至远端节点或跨项目上下文。
- **Keel Connect 自托管设备网格**：纯 Rust 实现的个人多端网络，支持 `iroh` QUIC 端到端加密直连、SSH 隧道直连（免 UDP）以及可选自部署 Linux `keel-server` 无头 SuperNode（盲密文中继、多端同步信箱与 7x24 常驻远端 Bot）。
- **原生 iOS 伴侣端**：基于纯 SwiftUI + CryptoKit（`Ed25519` / `X25519` / `ChaCha20-Poly1305`），支持扫码入网、流式会话追踪、事项拍板决策与自托管推送深链。
- **隔离外部扩展微内核（`keel-extension.json` v1）**：支持本地符号链接热重载与离线包导入，内置声明式权限指纹审批、系统钥匙串密钥托管、受控 HTTP 代理以及 Web Worker + Sandbox iframe 隔离宿主。

---

## 平台支持矩阵

| 平台 / 组件 | 架构 | 分发形态 | 当前状态 | 说明 |
|---|---|---|---|---|
| **macOS 桌面端** | Apple Silicon (`arm64` / `aarch64`) | `.dmg` 安装镜像、`.app.tar.gz` 更新包 | 已支持 | 深层 ad-hoc 签名，首次打开需按下方 Gatekeeper 指引处理 |
| **Linux `keel-server`** | `amd64` (`x86_64`) / `arm64` (`aarch64`) | 预编译 `.tar.gz` + 一键安装脚本 | 已支持 | 纯 Rust 无头守护进程，零 GUI / OpenSSL 依赖 |
| **iOS 伴侣端** | `arm64` | 无签名 `.ipa` + SideStore `source.json` | 已支持 | 适用于 SideStore / AltStore 侧载 |
| **Windows 桌面端** | `x86_64` | NSIS `.exe` / `.msi` | 实验性 | 构建脚本已就绪，暂未随常规 Release 提供预编译包，可自行源码构建 |
| **macOS Intel / Linux 桌面端** | `x86_64` | 源码构建 | 未提供预编译包 | 可参考下方源码构建指引自行编译 |

---

## 快速开始

### 1. macOS 桌面端安装与首次启动（Gatekeeper 说明）

从 [GitHub Releases](https://github.com/langchou/keel/releases) 下载对应版本的 `Keel_<version>_aarch64.dmg`（建议先核对同版本 `SHA256SUMS.txt`）：

```bash
shasum -a 256 --ignore-missing -c SHA256SUMS.txt
```

打开 `.dmg` 并将 `Keel.app` 拖入 `/Applications`。

由于当前公开版本使用 **深层 ad-hoc 签名**（未经过 Apple Developer ID 公证），macOS Gatekeeper 在首次启动时可能会提示「应用已损坏，无法打开」或「无法验证开发者」。请在终端执行以下命令清除隔离扩展属性后再打开：

```bash
xattr -cr /Applications/Keel.app
open /Applications/Keel.app
```

### 2. Linux `keel-server`（SuperNode）一键部署

`keel-server` 是可选的自托管无头节点（运行在你自己的 Linux VPS 上，支持 `amd64` / `arm64`），用于提供盲密文中继、多端同步信箱与常驻远端 Bot。

1. 在 Keel 桌面端 **Keel Connect** 页面生成一次性入网票据（`keel://enroll?v=2&t=...`）。
2. 在目标 Linux 服务器执行一键安装与入网命令：

```bash
curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
  | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash
```

脚本会自动识别 CPU 架构、从 `github.com/langchou/keel` 拉取预编译包并校验 SHA-256（若无匹配二进制则回退源码编译）、通过标准输入完成入网（避免命令行参数暴露票据），并配置 `systemd` 服务。

如需使用 Docker Compose 或自定义 `systemd` / `iroh-relay` 配置，可查看 [deploy/sg-oracle/README.md](./deploy/sg-oracle/README.md)（通用 Linux VPS 参考部署模板）或运行 `keel-server print-deploy` 生成模板。

---

## 从源码构建

### 前置环境

- **Node.js** 22+ 与 **pnpm**
- **Rust** stable 工具链（`cargo` / `rustc`）
- **Tauri v2** 系统依赖（macOS 需 Xcode Command Line Tools；Linux 桌面端需 WebKitGTK / GTK 开发包）
- 构建 iOS 无签名包需 macOS + Xcode + `xcodegen`

### 桌面端开发与构建

```bash
# 安装前端依赖
pnpm install

# 前端类型检查与生产打包
pnpm typecheck
pnpm build

# 启动本地 Tauri 开发窗口
pnpm tauri dev

# 构建桌面端发布包
pnpm tauri build
```

### Rust 微内核与子 Crate 校验

```bash
# 检查桌面微内核与可执行目标
cargo check --manifest-path src-tauri/Cargo.toml --bins --lib

# 运行核心单元测试
cargo test --manifest-path src-tauri/Cargo.toml --lib

# 构建与测试无头 SuperNode 与底层 Mesh / Sync 库
cargo test --manifest-path crates/keel-mesh/Cargo.toml
cargo test --manifest-path crates/keel-sync/Cargo.toml
cargo test --manifest-path crates/keel-server/Cargo.toml
```

### 官网与自托管账号门户（可选）

```bash
pnpm --dir apps/web install
pnpm --dir apps/web build
```

### 仓库结构概览

```text
keel/
├── src/                      # React 19 + TypeScript 桌面前端工作台
├── src-tauri/                # Tauri v2 + Rust 本地微内核（ACP、MCP Hub、Worktree、安全与存储）
├── crates/
│   ├── keel-mesh/            # L3 个人零信任 Mesh 网络与 PKI（纯 Rust）
│   ├── keel-sync/            # 本地优先会话同步、Shadow WIP、租约与状态重构
│   ├── keel-server/          # Tier-2 无头 Linux SuperNode（零 GUI / 零 OpenSSL）
│   └── keel-mobile-ffi/      # 面向移动端的 UniFFI Rust 核心绑定
├── apps/
│   ├── ios/                  # 原生 SwiftUI iOS 伴侣端与无签名侧载构建脚本
│   └── web/                  # 官网落地页与自托管账号门户前端
├── deploy/                   # Linux SuperNode（systemd / Docker / Caddy / iroh-relay）部署模板
├── docs/                     # 架构、协议与工作流设计文档
└── scripts/                  # 自动化校验、测试与发版辅助脚本
```

---

## Self-Host 安全与防火墙模型

Keel 遵循 **Self-Host 优先与本地真理** 原则：

1. **零中心云端数据托管**：Keel 官方不运营集中式云端存储或中转服务器；你的代码、会话、记忆与凭据默认仅保存在本机。外网访问、多端同步与远端 Bot 均运行在你自主掌控的 `keel-server` 实例上。
2. **端到端加密与最小权限边界**：
   - 节点认证基于本地生成的 `MeshRootKey` 与 `Ed25519` 证书链，同步信箱与移动链路载荷采用 `XChaCha20-Poly1305` 端到端加密。
   - `SuperNode` 永不持有 `MeshRootKey`、`Admin` 或桌面控制权限；工作站默认拒绝来自 `SuperNode` 的入站命令执行与非白名单端口转发。
   - `keel-server` 内部运维 HTTP API 严格绑定 `127.0.0.1:8790`（仅回环访问），禁止直接暴露至公网。
3. **仓库防火墙与染色隔离（`firewall: true`）**：
   - 对标记为防火墙隔离的本地仓库，微内核在底层硬拦截所有远端节点执行、远端 Bot 派发与跨项目记忆写入。
   - 外部扩展触发的事项与对话轮次启用卡片级与轮次级染色保护（`firewall_tainted`），且委派子线程持久继承，防止外部不受信任信息污染敏感上下文。
4. **凭据脱敏与高危拦截**：
   - 密钥托管于操作系统原生钥匙串；审计日志、错误输出与记忆过滤层内置常见 API Key、Token 与私钥头自动脱敏。
   - 即使在全自动权限模式下，高危破坏性命令仍会触发硬拦截并升级为人工审批。

---

## 开源许可（MIT-NC）

本项目采用 **MIT Non-Commercial License (MIT-NC)** 发布，完整条款见根目录 [LICENSE](./LICENSE)：

- **免费允许**：个人使用、学习研究、学术用途及其他非商业场景下的使用、复制、修改、合并与分发（须保留原始版权声明与非商业许可声明）。
- **商业用途需单独授权**：任何商业用途（包括但不限于商业产品/服务集成、SaaS 托管、付费分发或盈利性企业生产部署）均须事先获得版权方（`langchou`）的书面商业授权。

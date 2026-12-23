<div align="center">
  <img src="src-tauri/icons/128x128@2x.png" alt="Keel" width="84" height="84" />
  <h1>Keel</h1>
  <p><strong>Local-First Heterogeneous Multi-Engine Personal ADE &amp; Zero-Privilege Device Mesh</strong></p>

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
    <strong>English</strong> &nbsp;|&nbsp; <a href="./README.zh-CN.md">简体中文</a>
  </p>
</div>

<p align="center">
  Keel drives 18 official coding agent CLIs inside one local-first desktop workbench (Tauri v2, Rust, React 19, SQLite WAL/FTS5), with parallel Git worktree delegation, a five-layer repository firewall, an optional self-hosted headless Linux <code>keel-server</code>, and a pure SwiftUI iOS companion.
</p>

<p align="center">
  <a href="#why-keel">Why Keel</a> &nbsp;&middot;&nbsp;
  <a href="#architecture-overview">Architecture</a> &nbsp;&middot;&nbsp;
  <a href="#core-capabilities">Capabilities</a> &nbsp;&middot;&nbsp;
  <a href="#platform-support-matrix">Platforms</a> &nbsp;&middot;&nbsp;
  <a href="#quick-start">Quick Start</a> &nbsp;&middot;&nbsp;
  <a href="#build-from-source">Build from Source</a> &nbsp;&middot;&nbsp;
  <a href="#security-and-privacy">Security</a>
</p>

---

## Why Keel

Most agent workspaces force an unnecessary trade-off: lock into one runtime, ship transcripts to a vendor cloud, or juggle fragmented terminal sessions and third-party VPNs across machines. Keel is built around five hard architectural invariants:

| Dimension | Conventional Agent Tools | Keel |
|---|---|---|
| **Data Custody** | Cloud-hosted transcripts, remote accounts, or opaque vendor storage | **Local-First & Zero Cloud Custody**: Local SQLite (`~/.keel/keel.db`) and local Git repos are the source of truth. Works offline out of the box with zero Keel-operated cloud custody. |
| **Engine Freedom** | Single forked agent runtime or brittle reverse-engineered subscription proxies | **18 Heterogeneous ACP Engines**: Runs 18 official CLIs over ACP JSON-RPC (`12` native ACP + `6` ACP adapters), with cross-engine `ContextRehydrationPack` handoff and `agy` dual warm pools. |
| **Personal Mesh** | Single-machine silos or third-party VPNs requiring root/TUN drivers | **Zero-Privilege Personal Mesh**: Offline 12-word BIP-39 `MeshRootKey`, `iroh` QUIC P2P, and zero-UDP `ssh -L` fallback. Self-hosted `keel-server` is stripped of `Admin` and desktop-control rights. |
| **Repo Isolation** | Shared global memory and unrestricted remote routing across all folders | **Five-Layer Repository Firewall (`firewall: true`)**: Hard-isolates sensitive repos from remote nodes, remote bots, cross-project memory, and mobile paths, plus `firewall_tainted` extension isolation. |
| **Multi-Agent Flow** | Blocking modal prompts, noisy child-agent chatter, and bloated MCP schemas | **Built for Real Multi-Agent Workflows**: Non-blocking right-stage Todo board, Unread Deliverable Inbox, Quiescence convergence wakeup, `.keel-worktrees/` parallel isolation, and a `<7,000 B` MCP KV-cache gate. |

---

## Architecture Overview

Keel decouples **local execution** from **optional self-hosted relay and mobile presence**. A single workstation runs fully offline; two machines connect directly over QUIC P2P or `ssh -L`; an optional self-hosted Linux `keel-server` adds 24/7 blind mailbox sync, mobile gateway access, and always-on shared bots without ever gaining administrative or desktop-control authority.

```mermaid
flowchart LR
    subgraph Desktop["Desktop Microkernel (Tauri v2 · Rust · React 19)"]
        UI["Workbench UI<br/>Flush 1px Panes · Diff · Inbox"]
        Core["Rust Microkernel<br/>SQLite WAL/FTS5 · Git Worktree<br/>OS Sandbox (Seatbelt / bwrap)"]
        MCP["Embedded MCP Hub<br/>Scoped tools/list (under 7 KB)<br/>delegate_task · bot_todo · Memory"]
        Ext["Extension Host (v1)<br/>Network-Locked Worker · Null-Origin iframe<br/>OS Keyring · SSRF Proxy"]
        UI <--> Core
        Core <--> MCP
        UI <--> Ext
        Ext <--> Core
    end

    subgraph Engines["18 Official ACP Engines (stdio JSON-RPC)"]
        Primary["Primary (6)<br/>Antigravity (Dual Warm Pool) · Claude Code<br/>Codex · OpenCode · Gemini CLI · Goose"]
        More["Additional (12)<br/>Pi · Cursor · Copilot · Amp · Devin · Cline<br/>Kimi · Qwen · DeepSeek · Kiro · Vibe · Aider"]
    end

    subgraph Server["Optional Self-Hosted keel-server (Linux, Zero GUI / Zero OpenSSL)"]
        P2P["SuperNode QUIC Mesh<br/>E2EE Blind Mailbox · Lease Witness<br/>24/7 Shared Bots (Zero Admin)"]
        Ops["Loopback Ops & Bridge API<br/>127.0.0.1:8790 (Bearer / Mesh PKI)"]
        GW["Account / Mobile Gateway<br/>127.0.0.1:8791<br/>CertBundle + Ed25519-SHA256"]
        P2P --- Ops
        Ops --- GW
        P2P --- GW
    end

    subgraph Mobile["Native iOS Companion (under 10 MiB Sideload Gate)"]
        IOS["Pure SwiftUI + CryptoKit<br/>Ed25519 · X25519 · ChaCha20-Poly1305<br/>Approvals · Live Streams · Sideload"]
    end

    Core <-->|"ACP stdio + ContextRehydrationPack"| Engines
    MCP -.->|"Scoped Tools"| Engines
    Core <-->|"iroh QUIC P2P (keel/ctrl,rpc,tunnel/1)"| P2P
    Core <-->|"Zero-UDP ssh -L Tunnel"| Ops
    GW <-->|"HTTPS / WebSocket E2EE<br/>since_seq Replay"| IOS
```

---

## Core Capabilities

### 1. Multi-Engine Orchestration & KV Cache Discipline

Keel runs official vendor CLIs directly over ACP stdio JSON-RPC with per-thread and per-bot engine, model, and reasoning-effort controls.

| Tier | Engines | Transport |
|---|---|---|
| **Primary (6)** | **Antigravity** (`agy acp --stdio`), **OpenCode** (`opencode acp`), **Gemini CLI** (`gemini --experimental-acp`), **Goose** (`goose acp`) | Native ACP |
| **Primary (6)** | **Claude Code** (`claude-code-acp`), **Codex** (`codex-acp`) | ACP Adapter |
| **Additional (12)** | **Cursor CLI** (`cursor-agent acp`), **GitHub Copilot** (`copilot --acp`), **Devin CLI** (`devin acp`), **Cline CLI** (`cline --acp`), **Kimi CLI** (`kimi acp`), **Qwen Code** (`qwen --acp`), **DeepSeek Harness** (`dsh acp`), **Kiro CLI** (`kiro-cli acp`) | Native ACP |
| **Additional (12)** | **Pi** (`pi-acp`, `--thinking` mapping), **Amp** (`amp-acp`), **Mistral Vibe** (`vibe-acp`), **Aider** (`aider-acp`) | ACP Adapter |

- **Dual Warm Daemon Pool (`agy`)**: Splits persistent `agy acp` daemons into `default` and `worktrees` pools (capped at 2 resident daemons) so ephemeral worktree churn never invalidates the main chat's prompt-cache prefix.
- **Cross-Engine Rehydration (`ContextRehydrationPack`)**: Builds a deterministic 6-section handoff payload (thread identity, rolling summary, resolved decisions/notes, recent turns with `<=1 KiB` clamped tool outputs, Git diff snapshot, and firewall-filtered memory) strictly capped at `<=32 KiB` (`8,000` tokens).
- **`<7,000 B` MCP KV-Cache Gate**: The embedded MCP Hub dynamically scopes `tools/list` by thread role, holding standard chat sessions under `7,000` bytes to preserve prompt-cache hit rates.

### 2. Specialist Bots, Supervisor Workflows & Deliverable Inbox

- **Disk-Authoritative Identity & Memory**: Bot personas and persistent facts live as plain Markdown files at `~/.keel/bots/<slug>/SOUL.md` and `~/.keel/bots/<slug>/MEMORY.md` (`8 KiB` context read cap), synchronized with SQLite.
- **Zero-Token Pre-Check & Hardened Scheduling**: Cron bots run a 60 s bounded, env-scrubbed shell `precheck_cmd` before waking a model, suppress noise on `[SILENT_OK]` / `NO_REPLY`, evaluate IANA/POSIX timezones, trip a 3-failure `circuit_open` circuit breaker, and recover stale running sub-agent threads on restart.
- **Parallel Worktree Delegation & Quiescence Wakeup**: `delegate_task` launches parallel workers in isolated `.keel-worktrees/` branches (`isolation: "worktree"`) or shared workspaces (`isolation: "shared"`, e.g., for read-only inspection), batching settled sub-agents via Quiescence into a single parent wakeup.
- **Non-Blocking Todo Board, Close Guard & Deliverable Inbox**: Structured decision cards (`ask_user_questions`) stay in the right-stage board without blocking the main stream; a hard close guard rejects closing Todos with active subtasks or pending decisions; bot deliveries collect in an **Unread Deliverable Inbox** with permanently pinned deliverable cards and automatic file/commit/diff link extraction.

### 3. Focused Engineering Workbench & Defense-in-Depth

- **Restrained Craft**: `t3code`-calibrated flush `1px` hairline panes, high-contrast Obsidian dark (`linear`) and neutral Zinc light (`geist`) themes, a 32 px row-height treeless sidebar, static `lucide-react` icons, official `@lobehub/icons-static-svg` engine marks, and geometric `EntityMonogram` avatars with zero decorative animations.
- **Hunk Diff & Independent AI Self-Review**: Unified and split diff views (`all`, `unstaged`, `staged`, `branch`) with hunk staging/unstaging/discard (`git_stage_hunk`, `git_unstage_hunk`, `git_discard_hunk`), inline line notes, and independent AI self-review (`P0` / `P1` / `P2` findings with jump-to-line and one-click fix dispatch).
- **OS Sandbox & Shell AST Guard**: Per-repo `Seatbelt` (macOS) and `bubblewrap` / `bwrap` (Linux) sandboxes deny `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.kube`, `~/.keel/mesh-vault`, and macOS TCC privacy folders (`~/Music`, `~/Pictures`, `~/Movies`, `~/Library/Calendars`, `~/Library/Reminders`, `~/Library/Application Support/AddressBook`). A 4-tier shell tokenizer/risk classifier (`ReadOnly` to `DestructiveOrPrivilege`) hard-blocks destructive commands even in auto-approve modes and redacts secrets from logs and outputs.
- **Three-Tier Local FTS5 Memory**: Local SQLite WAL + FTS5 stores `L1` personal preferences, `L2` cross-project notes, and `L3` repo-private knowledge with a `6 KiB` first-turn injection budget and `bot_private` isolation.

### 4. Personal Mesh, Self-Hosted `keel-server` & Native iOS Companion

- **Zero-Privilege Userspace Mesh (`keel-mesh`)**: Rooted in an offline 12-word BIP-39 `MeshRootKey` with `Ed25519` device certificates, `X25519` key agreement, and `XChaCha20-Poly1305` E2EE. Connects peers over `iroh` QUIC (`keel/ctrl/1`, `keel/rpc/1`, `keel/tunnel/1`, `keel/media/1`) with automatic zero-UDP `ssh -L` fallback.
- **Cross-OS Remote Desktop Debugging (`keel/media/1`)**: Streams remote viewports via RFC 9221 QUIC datagrams and IDR keyframes for in-app cross-OS debugging, enforcing per-session consent, `1,500 ms` physical input suppression, and a **50 ms OS lock-screen watchdog** emergency stop.
- **Headless Linux `keel-server` (Tier-2 SuperNode)**: Pure Rust daemon with zero GUI and zero OpenSSL dependencies. Separates its loopback ops API (`127.0.0.1:8790`, `0600` Bearer token) from the optional Account & Mobile Gateway (`127.0.0.1:8791`).
- **Native SwiftUI iOS Companion (`apps/ios/KeelMobile`)**: 100% native SwiftUI + Apple CryptoKit (`Ed25519`, `X25519`, `ChaCha20-Poly1305`) for iOS 17+, with zero embedded frameworks/dylibs, zero `.appex` plugins, empty entitlements (`<dict/>`), and an enforced `<10 MiB` unsigned `.ipa` sideload gate (SideStore / AltStore). Supports QR + SAS pairing, `since_seq` replay, live bot streams, one-handed Todo decisions, and `keel://` deep-link blind push notifications.

### 5. Sandboxed External Extensions (`keel-extension.json` v1)

- **Discovery & Approval**: Auto-discovers directories and symlinks in `~/.keel/extensions/`, supports zero-copy local developer directory hot-reload (`local_link`) and verified offline archive imports, and gates installs on declarative capability-fingerprint approval.
- **Network-Locked Worker + Null-Origin iframe**: Runs background code in a network-locked Web Worker (frozen global and prototype network APIs) and renders panels inside a `sandbox="allow-scripts"` iframe (`default-src 'none'; connect-src 'none'`) authenticated with per-session nonces.
- **Keyring Custody & Anti-DNS-Rebinding SSRF Proxy**: Secrets stay in the OS native Keyring and are injected exclusively by the Rust host HTTP proxy. A custom pre-dial DNS resolver validates every resolved IP before opening a TCP socket, blocking private/loopback targets and closing DNS-rebinding TOCTOU windows.
- **Firewall Taint Propagation**: Extension-created Todo cards, active turns, and `delegate_task` sub-threads inherit `firewall_tainted`, blocking untrusted external payloads from writing `L1` / `L2` cross-project memory.

---

## Platform Support Matrix

| Component | Architecture | Distribution | Status | Notes |
|---|---|---|---|---|
| **macOS Desktop** | Apple Silicon (`arm64`) | `.dmg`, `.app.tar.gz` | Supported | Deep ad-hoc signed; run one-time `xattr -cr` on first launch |
| **Linux `keel-server`** | `amd64` / `arm64` | Prebuilt `.tar.gz` + installer script | Supported | Headless Rust daemon; zero GUI and zero OpenSSL dependencies |
| **iOS Companion** | `arm64` (iOS 17+) | Unsigned `.ipa` + SideStore `source.json` | Supported | Pure SwiftUI + CryptoKit; designed for SideStore / AltStore sideloading |
| **Windows Desktop** | `x86_64` | NSIS `.exe` / `.msi` | Experimental | Build pipeline ready; no regular prebuilt release yet — build from source |
| **macOS Intel / Linux Desktop** | `x86_64` | Source build | Community / DIY | No prebuilt desktop artifacts; see [Build from Source](#build-from-source) |

---

## Quick Start

### 1. Install Keel Desktop (macOS Apple Silicon)

Download `Keel_<version>_aarch64.dmg` and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/langchou/keel/releases/latest), verify the checksum, and drag `Keel.app` into `/Applications`:

```bash
shasum -a 256 --ignore-missing -c SHA256SUMS.txt
```

Public macOS releases are **deep ad-hoc signed** (not Apple Developer ID notarized). Clear the quarantine attribute once before first launch:

```bash
xattr -cr /Applications/Keel.app
open /Applications/Keel.app
```

### 2. Connect Local Coding Engine CLIs

Keel probes installed CLIs automatically on startup (configurable under **Settings -> AI Engines**). Install and authenticate whichever engines you use:

```bash
# Antigravity (Native ACP: agy acp --stdio)
agy login

# Claude Code (ACP adapter)
npm i -g @zed-industries/claude-code-acp

# Codex (ACP adapter)
npm i -g @zed-industries/codex-acp

# OpenCode (Native ACP: opencode acp)
brew install opencode

# Gemini CLI (Native ACP: gemini --experimental-acp)
npm i -g @google/gemini-cli

# Goose (Native ACP: goose acp)
brew install block-goose-cli
```

Native additional engines (`cursor-agent`, `copilot`, `devin`, `cline`, `kimi`, `qwen`, `dsh`, `kiro-cli`) and adapter-based engines (`pi-acp`, `amp-acp`, `vibe-acp`, `aider-acp`) are detected automatically when installed in `PATH` or standard user binary directories.

### 3. Deploy Optional Self-Hosted `keel-server` (Linux `amd64` / `arm64`)

1. Open **Keel Connect** in Keel Desktop and issue a one-time enrollment ticket (`keel://enroll?v=2&t=...`).
2. Run the one-line installer on your Linux host:

```bash
curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
  | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash
```

[`scripts/install-keel-server.sh`](./scripts/install-keel-server.sh) queries the static `latest.json` release manifest (zero GitHub API rate-limit usage), verifies the prebuilt archive against `SHA256SUMS.txt` (falling back to a clean source build if no binary matches), reads the ticket via environment/stdin, configures `systemd` (or `--user` daemon mode), and verifies `/healthz`. For a GitHub mirror prefix or self-hosted Gitea release source, pass installer flags via `bash -s --`, for example:

```bash
curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
  | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash -s -- --github-url https://mirror.example.com
```

*(Use `--source gitea --gitea-url <URL>` for self-hosted Gitea mirrors.)*

To render Docker Compose, `systemd`, or `iroh-relay` deployment templates for your own domain:

```bash
keel-server print-deploy --format all --domain relay.example.com
```

---

## Build from Source

### Prerequisites

- **Node.js 22+** and **pnpm**
- **Rust stable** (`cargo` / `rustc`)
- **Tauri v2 system dependencies** (Xcode Command Line Tools on macOS; WebKitGTK / GTK dev libraries on Linux)
- **macOS + Xcode 16+ + `xcodegen`** (only if building the unsigned iOS `.ipa`)

### Desktop Workbench (Tauri v2 + React 19)

```bash
pnpm install
pnpm typecheck
pnpm build

# Start local desktop development window
pnpm tauri dev

# Build release bundle
pnpm tauri build
```

### Rust Microkernel, Mesh Crates & Headless `keel-server`

```bash
# Check and test desktop microkernel
cargo check --manifest-path src-tauri/Cargo.toml --bins --lib
cargo test --manifest-path src-tauri/Cargo.toml --lib

# Build headless Linux SuperNode binary
cargo build --release --manifest-path crates/keel-server/Cargo.toml --bin keel-server

# Run Mesh, Sync, and Server crate test suites
cargo test --manifest-path crates/keel-mesh/Cargo.toml
cargo test --manifest-path crates/keel-sync/Cargo.toml
cargo test --manifest-path crates/keel-server/Cargo.toml
```

### Native iOS Companion (Unsigned Sideload `.ipa`)

```bash
# Generates KeelMobile.xcodeproj via xcodegen, compiles unsigned arm64 Release .ipa,
# and automatically enforces apps/ios/scripts/verify-sideload-compliance.sh
./apps/ios/scripts/build-unsigned-ipa.sh
```

### Self-Hosted Web Portal (Optional)

```bash
pnpm --dir apps/web install
pnpm --dir apps/web build
```

---

## Repository Layout

```text
keel/
├── src/                      # React 19 + TypeScript desktop workbench UI
├── src-tauri/                # Tauri v2 + Rust microkernel (ACP, MCP Hub, Worktree, Sandbox, SQLite)
├── crates/
│   ├── keel-mesh/            # Pure-Rust zero-privilege personal mesh, PKI & ALPN transport
│   ├── keel-sync/            # Local-first event sync, leases & ContextRehydrationPack
│   ├── keel-server/          # Headless Tier-2 Linux SuperNode (zero GUI, zero OpenSSL)
│   └── keel-mobile-ffi/      # Optional UniFFI Rust bindings (unused by the pure-SwiftUI iOS sideload app)
├── apps/
│   ├── ios/                  # Pure SwiftUI + CryptoKit iOS companion & sideload build scripts
│   └── web/                  # Project landing page & self-hosted account portal
├── deploy/                   # Linux SuperNode deployment templates (systemd, Docker, Caddy, iroh-relay)
├── docs/                     # Architecture, mesh protocol & supervisor workflow specifications
└── scripts/                  # Server installer, verification & release tooling
```

---

## Security and Privacy

| Boundary | Enforcement |
|---|---|
| **Telemetry & Custody** | Zero default telemetry and zero official cloud custody; local data stays in `~/.keel/`, optional relay runs solely on your own `keel-server`. |
| **Repository Firewall** | Five-layer `firewall: true` isolation blocks remote node/bot dispatch, cross-project memory read-write, cross-project rehydration, and mobile host-path exposure; `firewall_tainted` isolates untrusted extension turns and sub-threads. |
| **SuperNode Privilege Ceiling** | Protocol invariants bar `keel-server` from holding `MeshRootKey`, `Admin`, or desktop-control scopes; ops API binds loopback-only (`127.0.0.1:8790`), separated from the optional Account/Mobile Gateway (`127.0.0.1:8791`). |
| **Secrets, Commands & Privacy** | Credentials live in the OS native Keyring; logs and outputs redact API keys, tokens, and PEM headers; destructive shell commands are hard-blocked; macOS TCC media/privacy directories are denied across watchers, search, sandboxes, and classifiers. |

---

## License

Keel is licensed under the **[MIT Non-Commercial License (MIT-NC)](./LICENSE)**.

- **Free for Non-Commercial Use**: Personal, educational, academic research, and other non-commercial use, modification, and redistribution are free of charge, provided the original copyright and non-commercial restriction notices are retained.
- **Commercial Licensing**: Any commercial use—including commercial products, paid services, hosted SaaS platforms, or profit-driven enterprise production deployment—requires a separate prior written commercial license from `langchou` via [github.com/langchou/keel](https://github.com/langchou/keel).

See [`CHANGELOG.md`](./CHANGELOG.md) for full release history.

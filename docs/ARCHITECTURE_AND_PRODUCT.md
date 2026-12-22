# Keel — Lightweight Cross-Platform Personal ADE

## 1. Product Vision & Positioning
Keel is a lightweight, high-taste, cross-platform personal **Agentic Development Environment (ADE)** built on **Tauri v2 (Rust + React + TypeScript + Vite)**.
It unites heterogeneous coding agents — **Antigravity (`agy acp`)**, **Codex (`codex-acp`)**, **Claude Code**, and open-source ACP/MCP agents (**OpenCode**, **Goose**) — over one clean microkernel, combining:
- **Autonomous-First + Progressive Disclosure**: Agents handle internal SPEC alignment, worktree/port plumbing, and cross-review self-healing behind a single collapsed **Autonomous Work Capsule**; humans focus on goals, genuine product/external-compatibility decisions, and ready-to-review Deliverables.
- **Chat-First, Lazy Graduation**: New chats start zero-friction in `自由空间` (unattached to any repo) or inside a project without prematurely creating Git Worktrees; only after human ↔ AI convergence does a thread graduate into isolated Worktree (`.keel-worktrees/`) + multi-agent execution (or initialize a brand-new local project directory).
- **Zero IDE Bloat**: No Monaco/LSP, lazy-mounted 0MB idle PTY (`portable-pty`), heavy manual code editing hands off to external editor (`Zed` / `Cursor` / `VS Code`).

---

## 2. Finalized UI, Craft & Motion Specification
Baseline interaction decisions live in [ui-interaction-design.md](./designs/ui-interaction-design.md), and the full desktop visual craft, frameless shell, 6-layer CSS token system, `motion/react` physics, and full-stack naming specification live in [keel-desktop-craft-and-motion.md](./designs/keel-desktop-craft-and-motion.md). Self-hosted variable fonts (`Geist`, `JetBrains Mono`) ship with the frontend bundle.

### Cross-Platform 38px Frameless Desktop Shell
- **Unified Frameless Chrome (`decorations: false`, `shadow: true`, `minWidth: 960`, `minHeight: 640`)**: macOS, Windows, and Linux share a single **38px custom `TitleBar`** (`grid-template-columns: minmax(180px, 1fr) auto minmax(180px, 1fr)`), eliminating double titlebars and ensuring pixel-consistent window chrome across all three platforms:
  - **Left slot**: `KeelBrandMark` + `Keel` lockup + sidebar collapse toggle (`⌘B` / `Ctrl+B`; switches to mobile drawer button at `≤760px`).
  - **Center slot**: Dedicated `DecisionCapsule` track — structurally isolated above the workspace so pending-decision alerts never collide with right-stage tabs at narrow widths or in right-stage fullscreen.
  - **Right slot**: Command Palette trigger (`⌘K` / `Ctrl+K`) + unified line-style minimize/maximize/close buttons (auto-hidden in browser preview mode).
- **Edge Resize & Window State Hygiene**: Non-maximized desktop windows mount 8-direction invisible edge/corner resize handles (`WindowResizeHandles` via `startResizeDragging`), dim titlebar/sidebar calmly when unfocused (`data-window-focused="false"`), and sync native WebView `backgroundColor` to the active theme's `--surface-canvas` to prevent resize flash.

### 6-Layer CSS Token & Optical Surface Architecture (`src/styles/`)
All legacy stylesheet patches are replaced by a strict 6-layer cascade declared in `src/styles/index.css`:
```css
@layer tokens, themes, base, layout, components, motion;
```
(`tokens.css`, `themes.css`, `base.css`, `layout.css`, `components.css`, `motion.css`) — **zero `!important`**, **zero legacy dark-theme overrides**, and **zero scattered visual inline styles** in TSX components.
- **Concentric Radii (`R_outer = R_inner + inset`)**: `--r-panel: 12px`, `--r-surface: 12px`, `--r-ctl: 8px`, `--r-sm: 6px`, `--r-pill: 999px`.
- **4-Level Surface Ladder & Dual-Layer Optical Borders**:
  - `--surface-canvas` (window ground, 38px titlebar, flush sidebar) · `--surface-panel` (chat + right workbench sheets) · `--surface-elevated` (floating menus, modals, cards, active slider pills) · `--surface-recessed` (composer trays, Diff/PTY surfaces, segmented tracks).
  - Default theme — **`Geist 亮白` (`geist`, light default)**: `#F7F7F8` canvas, `#FFFFFF` panels, `#F2F3F5` recessed wells; ink `#171717` / `#4B4D52` / `#686B72` (≥ 4.6:1 contrast); primary buttons use ink `#171717` + `#FFFFFF` text; Geist Blue (`#0068D6`) is reserved for focus, links, selection, and running signals.
  - **Built-in Switchable Dark Themes (inside `设置`, rendered as 4 dual-layer `.theme-preview-card` previews)**:
    1. `Geist 亮白` (`geist`, **default**, light — `#F7F7F8` / `#FFFFFF` + `#0068D6`)
    2. `Linear 靛蓝` (`linear`, dark — `#0B0C0E` / `#121316` + `#7480F5`)
    3. `Vesper 暖杏` (`vesper`, dark — `#0A0A0A` / `#121212` + `#FFB87A`)
    4. `Flexoki 墨青` (`flexoki`, dark — `#100F0F` / `#181716` + `#43B8AD`)
  - Every theme uses dual-layer optical shadows (`--shadow-panel`, `--shadow-card`, `--shadow-float`, `--shadow-composer`) and satisfies ≥ 4.5:1 contrast for primary, secondary, muted, and semantic status ink.

### `motion/react` Physics & Performance Isolation Redlines
- **Runtime Assembly (`KeelMotionProvider`)**: `<MotionConfig reducedMotion="user">` + `<LazyMotion features={domMax} strict>` strictly enforcing lightweight `m.*` primitives (never full `motion.*`).
- **4 Unified Interruptible Spring Presets (`src/lib/motion.ts`)**:
  - `SPRING_SNAPPY` (`520 / 38 / 0.7`): `SlidingIndicator` shared-element pills (memory scope, extension scope/categories, settings editor/engine pickers, right-stage tabs, Diff file bar, Command Palette active row).
  - `SPRING_SMOOTH` (`380 / 34 / 0.85`): `CollapseRegion` height disclosures (project tree children, autonomous steps, memory refs, cross-project chips, engine overrides, docked composer trays).
  - `SPRING_POPOVER` (`460 / 32 / 0.75` + `FAST_EXIT` 110ms): `AnchoredPopover` menus/popovers and `DialogShell` modals (with `Esc` dismissal and focus restoration).
  - `SPRING_CAPSULE` (`420 / 30 / 0.8`): TitleBar centered `DecisionCapsule` entry and multi-project dropdown expansion.
- **Draggable Split Pane (`SplitResizer`)**: Pointer Capture + `requestAnimationFrame` writes `--stage-width` directly on `.keel-workspace` (persisted in `localStorage` under `keel.layout.stageWidth`; double-click resets to `46%`), avoiding React re-renders during drag.
- **Hard Performance Isolation Redline (MUST NOT VIOLATE)**:
  - **NEVER** attach `layout` or `layoutId` to `.feed-scroll` historical messages, live streaming chunks (`activeLiveStream`), `.diff-line`, `.pty-output`, or individual sidebar rows. Streaming deltas mutate plain text nodes directly so typing and scrolling stay locked at 60fps.
  - Under `prefers-reduced-motion: reduce` (and `prefers-contrast: more`), title sweeps, spinners, and spring displacements degrade cleanly to static high-contrast indicators without losing state legibility.

### Iconography, Typography & Copy Rules
- **Strict Iconography Split**:
  1. **General UI chrome / navigation / actions**: Strictly use **`kubai-icons-react/line`** (16px chrome / 14px inline, stroke 1.6). Static semantic icons (folders, locks, brains, status icons) keep `trigger="none"`; interactive action buttons allow subtle hover feedback. No tinted square tiles around icons.
  2. **Agent & AI Vendor Brand Icons (CRITICAL)**: MUST use each vendor's **authentic official brand logo** via **`@lobehub/icons-static-svg`** on neutral `.agent-plate` / `.avatar.mark` surfaces (`antigravity-color.svg`, `codex.svg`, `claudecode-color.svg`, `opencode.svg`, `goose.svg`, `geminicli-color.svg`, plus `figma-color.svg` / `github.svg`). Render color SVGs via `<img>` and monochrome SVGs via CSS `mask-image` + `var(--ink-primary)`. Brand mark = authored `KeelBrandMark` SVG.
- **Type ramp**: 11 meta (mono) · 12 small · 13 UI · 14 reading (chat body, line-height 1.72) · 15 title · 22 display. Mono ONLY for code, paths, diffstats, timestamps, shortcuts.
- **Conversation anatomy**: user = right-aligned grey bubble (no avatar/name); agent = logo + name header, full-width 14px body; autonomous work = one-line disclosure with stacked agent logos (no box); **artifacts = 2×2 preview cards with theme-aware miniature thumbnails**; deliverable = change card (files + diffstat bars + `查看改动` / `创建 PR`); resolved decisions = centered system line.
- **Copy rules (MUST)**:
  - Never show variable-like strings (snake_case keys such as `before_pr` / `on_auth_diff`, config keys, internal IDs) — map them to plain language.
  - Never show local file-system paths (`~/...`, `/Users/...`, `*.toml`, worktree paths) anywhere in the UI, including toasts and terminal placeholders. Projects are referred to by name only.
  - No explanatory paragraphs in UI chrome. Use icons, tooltips (`title`), or popovers instead of visible prose. Labels are 2–6 characters; empty states are one short line.
  - Avoid internal jargon in visible copy (ACP, Worktree, PTY, stdio, SPEC, 舞台, 自治, 挂载, 派发). Say 智能体, 终端, 右栏, 开工.
- **Zero dot indicators**: No traffic-light status dots, unread dots, or decorative dots anywhere.
  - **Running**: Accent rotating `LoaderCircle` pinned to the far right edge of the session row (or collapsed project row) + breathing left→right title sweep (`st-run`). Never place a spinner in the conversation header.
  - **Needs a decision**: TitleBar centered `DecisionCapsule` (`项目名 · 会话名` / `N 个项目需要你决定`) + amber `MessageCircleQuestion` at the far right edge of the session/collapsed project row + `需要你决定` chip in the chat header + docked composer tray.
  - **Project row hover stability**: Fixed-width `48px` `.row-tail` cross-fades status icon and hover actions (`⋯` + `SquarePen`) over 120ms so project names never jump in width.
  - **Focus hygiene**: Pointer clicks never leave a focus frame (`:focus:not(:focus-visible)` cleared); keyboard navigation renders a crisp 2px `:focus-visible` ring.

### 3-Region Workspace Layout
1. **Left Persistent Collapsible Sidebar (`236px` expanded ↔ `52px` slim icon rail, `⌘B`)**:
   - Starts directly with primary CTA **`新对话` (`⌘N`)** (brand, search, and collapse live in the 38px `TitleBar`; reuses untouched empty drafts).
   - **`自由空间`**: Unattached conversations (zero repo, zero Worktree).
   - **Scalable Vertical Collapsible `项目` Tree** (+ `FolderPlus` open local directory): Supports 20–50+ repos with `CollapseRegion` smooth expansion, aggregated collapsed status (`decision > running`), and `.row-tail` cross-fade actions (`⋯` + `SquarePen`).
   - Footer (strictly clean, zero hardcoded `Swarm` or `Local Ports`): **`智能体`** (`Bot`) · **`扩展`** (`Blocks`) · **`设置`** (`Sliders`).
2. **Center Calm Conversation Panel (`.main-panel`)**:
   - User goals, multi-turn brainstorming, collapsed **Autonomous Work Disclosures**, **2×2 Living Artifact Preview Grids**, **Deliverable Change Cards** (`查看改动` / `创建 PR`), quiet cross-project memory disclosures, and **Docked Composer Trays** (decisions & graduation proposals).
   - Minimal composer with engine selector (`AGY` / `CDX` / pluggable ACP engines) and **`@` Global Specialist Agent Summon Popover** (`@reviewer`, `@designer`, `@architect`, `@security`, plus `/swarm`).
3. **Right Pluggable Multi-Tab Workbench Stage (`.stage-panel`, `+` Launcher, Fullscreen `Maximize`, Collapse `X`)**:
   - Dynamic open/closeable tab bar (`SlidingIndicator`) with `+` launcher pinned outside the scrollable tab strip (`AnchoredPopover`):
     - Built-in: **`验收`** (Diff file pills with `SlidingIndicator`, 1-line summary, unified `.diff-scroll-x` horizontal scroll, inline `+` line review comments + batch dispatch), **`Artifact`** (live interactive UI mockups with Desktop/Mobile + Preview/Source toggle, visual images/icons, SVG/Mermaid diagrams, Markdown docs), **`边聊 (Side Chat)`**, **`终端 (PTY)`** (lazy-mounted 0MB idle terminal).
     - Installed Extension Panels (mounted via `+`): **`Swarm 协同总览`**, **`内置浏览器`**, **`iOS 模拟器 & 调试`**, **`画板 & 3D 建模预览`**, `Figma`, `Postgres Explorer`, etc.

### First-Class Separated Studios
- **`智能体` (User-Owned Global Specialist Agents, `~/.keel/agents/`)**:
  - User creates and customizes their own cross-project specialist roster (`@handle`, name, default ACP engine, core instructions, mounted Skills/MCP from `扩展`).
  - **Per-agent memory scope ladder** (`memoryScope`): `关闭`（stateless）/ `项目内`（**default for new agents**）/ `跨项目`（explicit opt-in; `memoryProjects` = `all` OR selected repos, with `CollapseRegion` project chips and locked firewalled repos）. **The agent card never lists memory items** — memory only surfaces in the conversation when relevant.
  - **Auto-join is always on and has no UI.** `@` works anytime; besides that, the **lead agent decides** whether a specialist should join and calls `dispatch_task(agent, brief)` on the embedded Orchestrator MCP.
  - **Token budget for routing (MUST)**:
    1. Lead agent sees a **compact roster** (`@handle — name`, ≤ ~12 tokens each) inside `dispatch_task` tool description (prompt-cache friendly; cap ~20 agents / ~300 tokens, falling back to `agent_search(query)`).
    2. A specialist's full instructions, skills, and memory load only into its own ACP session upon dispatch.
    3. Lead passes a short `brief` + relevant file refs; specialist returns a short summary + artifact/diff refs.
  - **Write policy**: Agents write memories autonomously (`记住了：… · 撤销`); replies referencing cross-project memory show expandable `引用了 N 条跨项目记忆` with `这次不用` / `忘记`.
  - **Project memory isolation** (`Repo.firewall`, `记忆隔离` in project `⋯`/context menu): Overrides every agent setting so no agent carries that repo's content into cross-project memory.
  - **3-Tier Transparent Cross-Project Global Memory** (`SQLite + FTS5`): L1 Global Personal Preferences (`*`), L2 Cross-Repo Graph Facts (`keel-core → agy-sdk`), L3 Repo-Scoped Local Memory.
- **`扩展` (Extensions Registry: `探索` / `已安装`)**:
  - Strictly 4 capability categories: **`MCP`** · **`Skill`** · **`连接器 (OAuth)`** · **`ADE 扩展`**, using neutral `.agent-plate` icon plates, unified `.tag` chips, and `SlidingIndicator` filters.
- **`设置` (Settings, `~/.keel/config.toml`)**:
  - 4 dual-layer `.theme-preview-card` theme previews (`Geist 亮白` default / `Linear` / `Vesper` / `Flexoki`), `SlidingIndicator` external editor (`Zed` / `Cursor` / `VS Code`) and default agent selectors, autonomous internal-alignment switch, `CollapseRegion` per-engine ACP command overrides, and local collaboration bus status.

---

## 3. Core Engineering Architecture (Tauri v2 + Rust Microkernel)

```text
┌───────────────────────────────────────────────────────────────────────────┐
│  React 19 + TypeScript + Vite Frontend                                    │
│  (38px Frameless TitleBar · 6-Layer CSS · motion/react · kubai-icons)     │
│  Tauri IPC (invoke + event streams + minimal window capabilities)         │
└───────────────────────────────┬───────────────────────────────────────────┘
                                ▼
┌───────────────────────────────────────────────────────────────────────────┐
│                      Keel Rust Microkernel (src-tauri)                    │
│  1. acp/        Unified ACP JSON-RPC 2.0 over stdio router                │
│                 (agy acp, codex-acp, claude-code-acp, opencode, goose)    │
│  2. mcp_hub/    Embedded Orchestrator MCP Server + keel-mcp-bridge        │
│                 Tools: dispatch_task, board_post, board_read,             │
│                 artifact_publish, request_human_decision, task_done,      │
│                 memory_query, memory_remember                             │
│  3. store/      SQLite + FTS5 persistence (~/.keel/keel.db) + atomic      │
│                 non-destructive startup migration into ~/.keel/           │
│                 (workspaces, threads, messages, artifacts, global agents, │
│                  3-tier cross-project memories, swarm runs, extensions)   │
│  4. workspace/  Git Worktree manager (.keel-worktrees/, lazy create &     │
│                 legacy worktree discovery), real git diff parser,         │
│                 gh/git PR creation, external editor launch,               │
│                 lazy portable-pty shell sessions (keel-pty-*)             │
│  5. extensions/ Manifest-driven Extension & Skill/MCP registry            │
└───────────────────────────────────────────────────────────────────────────┘
```

### Cross-Vendor Multi-Agent Interaction Protocol
Heterogeneous agents (`agy acp`, `codex-acp`, `claude-code-acp`, open-source CLIs) do not talk peer-to-peer directly:
1. **Downward control**: Keel drives every engine identically via **ACP** (`initialize`, `session/new`, `session/prompt`, `session/update`, `session/cancel`, permission callbacks).
2. **Horizontal collaboration**: Keel runs an **embedded local Orchestrator MCP Server** (`keel-orchestrator-mcp`) bridged via **`keel-mcp-bridge`** (`KEEL_MCP_URL` / `KEEL_THREAD_ID` / `X-Keel-Thread-Id`, with legacy env/header read fallback) automatically attached when spawning any ACP session, so any vendor's agent can call `dispatch_task`, `board_post`, `artifact_publish`, `request_human_decision`, and `memory_query` / `memory_remember`.
3. **Isolation**: Write workers execute in dedicated `<repo>/.keel-worktrees/` checkouts (added to `.git/info/exclude`); read-only specialists (e.g. `@reviewer`, `@security`) attach read-only to the target worktree.

---

## 4. Delivery Milestones
1. **Tauri v2 + Frontend + Rust Workspace Bootstrap**: Working `pnpm tauri dev` / `pnpm build` + `cargo check` with Tauri v2 (`dev.keel.ade`), React 19, Vite, `kubai-icons-react`, self-hosted fonts, and full typed IPC contract.
2. **Real SQLite + FTS5 Store & 3-Tier Cross-Project Global Memory**: Persistent workspaces/projects, unattached & repo-scoped threads, CRUD for custom Global Agents (`~/.keel/agents/` + `~/.keel/keel.db`), atomic startup migration, inspectable/searchable cross-project memories, and persisted Settings (`Geist` light default / `Linear` / `Vesper` / `Flexoki`).
3. **Real ACP Client Router + Embedded Orchestrator MCP Server**: Working ACP stdio driver tested against local `agy acp` (with adapter registry for `codex-acp` / generic ACP binaries + graceful fallback), plus embedded local Orchestrator MCP server (`keel-mcp-bridge`) powering cross-agent `dispatch_task`, `board_post`, `artifact_publish`, `memory_query`, and Swarm runs.
4. **Real Git Worktree, Diff Review, External Editor & Lazy PTY**: Real `git worktree add/list/remove` under `.keel-worktrees/`, real `git diff` file/hunk extraction for `验收`, real external editor open (`zed` / `code` / `cursor`), lazy `portable-pty` terminal attach/detach, and real `gh pr create` / git branch push flow.
5. **Desktop Craft, Frameless Shell & Motion Polish**: Unified 38px cross-platform frameless `TitleBar`, 6-layer CSS token system, interruptible `motion/react` micro-interactions with strict stream/diff performance isolation, and four-theme contrast & accessibility verification via `cargo test`, `pnpm typecheck`, and `pnpm build`.

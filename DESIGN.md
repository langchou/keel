# Design System — Keel Desktop Workbench

<!-- impeccable:design-schema 1 -->

## Visual Philosophy

Keel is an **Operate-mode** personal ADE (Agentic Development Environment) calibrated directly against **Orca**, **Google Antigravity**, and **T3 Code**, informed by Dribbble's cleanest minimal macOS desktop AI workspaces. Every surface, border, and control exists strictly to disappear into engineering flow:

- **Zero Neo-Pixel Remnants**: No `2px` hard boxes, no `2px 2px 0` stepped drop shadows, no `steps()` pixel-stutter switches, and no dotted tree clutter.
- **State Stated Once**: Status lives once at its natural point of truth; no 5× repeated status badges across sidebar, header, cards, composer, and drawers.
- **Pure Chat Breathing Room**: Conversation centers cleanly at `740px` (`~68–75ch`) with borderless AI prose and soft rounded user bubbles; engineering workbenches (Diff, Shell, Sub-Agents, Remote Mesh Viewports) expand strictly on demand.
- **Multi-Engine, Fixed Chat UI**: Users switch freely among AI engines (Antigravity, Claude Code, Codex, OpenCode, Pi, etc.) with official `@lobehub/icons-static-svg` marks inside one unified Chat UI (no TUI switcher).

## Surface & Color Tokens (`src/styles/themes.css`)

### Light Mode — `geist` (Default Airy Daylight)
| Token | Value | Role |
|---|---|---|
| `--surface-canvas` | `#F5F6F8` | Calm cool-neutral sidebar & window frame |
| `--surface-panel` | `#FFFFFF` | Primary crisp reading & workspace surface |
| `--surface-recessed` | `#F3F4F6` | Soft user bubbles, recessed code/tool strips, pill switches |
| `--ink-primary` | `#111318` | High-legibility primary copy & headings |
| `--ink-secondary` | `#4B5162` | Navigation labels & secondary descriptions |
| `--ink-muted` | `#767D8E` | Quiet timestamps, keyboard shortcuts, telemetry |
| `--line-soft` | `rgba(17, 24, 39, 0.07)` | Whisper-fine structural hairlines |
| `--accent-signal` | `#2563EB` | Disciplined cobalt for active focus, links, and active switches |
| `--ok` / `--warn` / `--danger` | `#16A34A` / `#D97706` / `#DC2626` | Semantic execution, approval, and fault signals only |

### Dark Mode — `linear` (Native Charcoal Dark)
| Token | Value | Role |
|---|---|---|
| `--surface-canvas` | `#0E0F12` | Deep neutral macOS sidebar ground (zero purple/neon cast) |
| `--surface-panel` | `#141519` | Primary conversation & code workbench surface |
| `--surface-elevated` | `#1C1E24` | Popovers, command palette, elevated interactive cards |
| `--surface-recessed` | `#191B20` | Soft user bubbles & single-row tool call surfaces |
| `--ink-primary` | `#F2F3F5` | Crisp high-contrast body text |
| `--ink-secondary` | `#A6ACBA` | Navigation labels & subtitles |
| `--ink-muted` | `#767C8B` | Telemetry & metadata |
| `--accent-signal` | `#5E8BFF` | Calm focus ring & active accent |

*(Companion dark themes `vesper` warm charcoal and `flexoki` editorial slate share the identical soft-elevation & borderless geometry contract.)*

## Typography & Geometry (`src/styles/tokens.css`)

- **UI Sans**: `"Geist", -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", sans-serif` (one cohesive sans family across headings, navigation, prose, and buttons).
- **Monospace**: `"JetBrains Mono", "SF Mono", "Menlo", ui-monospace, monospace` with `font-variant-numeric: tabular-nums` strictly for code, file paths, tokens, diffs, and RTT telemetry.
- **Type Scale**: `11px` meta · `12px` small · `13px` UI · `14px` reading prose (`line-height: 1.72`) · `14.5px` panel title · `22px` empty-state display.
- **Radii**: `--r-panel: 10px` · `--r-surface: 12px` · `--r-pill-card: 10px` · `--r-ctl: 8px` · `--r-sm: 6px` · `--r-pill: 999px` · user chat bubble `14px`.
- **Elevation**: Soft blurred micro-elevation (`--shadow-panel`, `--shadow-composer`, `--shadow-float`) paired with `1px` inset hairlines; never zero-blur offset shadows.

## Shell & Component Contract

- **Frameless 38px TitleBar** (`src/components/TitleBar.tsx`): Seamless `--surface-canvas` fill matching the sidebar; sculpted geometric `K` (`KeelBrandMark`), native macOS traffic lights clearance (`78px`), centered `DecisionCapsule` when blocking decisions exist, `⌘K` command trigger.
- **Orca-Style 244px Sidebar** (`src/components/Sidebar.tsx`): Elevated soft `+ 新对话 ⌘N` card at top, clean collapsible project/thread tree with soft `--selected` active fills (zero drop shadows), quiet numeric subtask counts, and a compact **1-row bottom dock** (`智能体 · 扩展 · 设置`).
- **Breathable Chat Workbench** (`src/App.tsx`): `42px` minimal header (title + subtle spinner or repo name + action icons), `740px` centered stream, borderless AI turns, single-row tool disclosures, quiet floating composer with unified multi-engine/model/effort picker and zero duplicate status text.
- **On-Demand Right Stage** (`src/components/RightStage.tsx`): Hidden by default during pure chat; opens smoothly for Diff Review, Local/Remote Shell, Artifacts, Sub-Threads, and future In-App Remote Desktop Debugging (`keel/media/1`).

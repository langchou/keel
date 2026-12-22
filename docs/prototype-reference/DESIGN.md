---
name: Keel ADE — Obsidian Floating Studio
description: Spotify- and Slack-inspired floating-island autonomous-first multi-agent desktop studio with deep obsidian gutters, specular-rimmed full-height islands, ambient header washes, collapsed autonomous work capsules, deliverable-first Artifact review, and kubai-icons-react/line iconography.
colors:
  emerald: "#1ED760"
  emerald-ink: "#72EE9E"
  emerald-bg: "rgba(30, 215, 96, 0.11)"
  emerald-border: "rgba(30, 215, 96, 0.28)"
  diff-add-bg: "rgba(30, 215, 96, 0.10)"
  diff-add-ink: "#B9F6CE"
  amber: "#F5A623"
  amber-ink: "#FBC970"
  amber-bg: "rgba(245, 166, 35, 0.11)"
  amber-border: "rgba(245, 166, 35, 0.28)"
  coral: "#F25F5C"
  coral-ink: "#FCA5A5"
  coral-bg: "rgba(242, 95, 92, 0.12)"
  coral-border: "rgba(242, 95, 92, 0.30)"
  diff-del-bg: "rgba(242, 95, 92, 0.12)"
  diff-del-ink: "#FECACA"
  bg-obsidian: "#08080A"
  bg-well: "#0D0D10"
  bg-island: "#121216"
  bg-card: "#19191F"
  bg-card-hover: "#212129"
  bg-card-active: "#262630"
  line-soft: "rgba(255, 255, 255, 0.06)"
  line-mid: "rgba(255, 255, 255, 0.11)"
  ink-primary: "#F4F4F6"
  ink-secondary: "#AEAEC0"
  ink-muted: "#9696A6"
  ink-on-emerald: "#07130B"
  ink-on-bright: "#09090B"
typography:
  headline:
    fontFamily: '"Geist", -apple-system, BlinkMacSystemFont, "PingFang SC", "Hiragino Sans GB", "Segoe UI", system-ui, sans-serif'
    fontSize: "18px"
    fontWeight: 600
    lineHeight: 1.5
    letterSpacing: "-0.025em"
  title:
    fontFamily: '"Geist", -apple-system, BlinkMacSystemFont, "PingFang SC", "Hiragino Sans GB", "Segoe UI", system-ui, sans-serif'
    fontSize: "14px"
    fontWeight: 600
    lineHeight: 1.5
    letterSpacing: "-0.015em"
  body:
    fontFamily: '"Geist", -apple-system, BlinkMacSystemFont, "PingFang SC", "Hiragino Sans GB", "Segoe UI", system-ui, sans-serif'
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.5
    letterSpacing: "0em"
  label:
    fontFamily: '"Geist", -apple-system, BlinkMacSystemFont, "PingFang SC", "Hiragino Sans GB", "Segoe UI", system-ui, sans-serif'
    fontSize: "12px"
    fontWeight: 500
    lineHeight: 1.4
    letterSpacing: "0em"
  mono:
    fontFamily: '"JetBrains Mono", "SF Mono", "Menlo", ui-monospace, monospace'
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.6
    letterSpacing: "0em"
    fontFeature: '"tnum"'
rounded:
  sm: "7px"
  md: "8px"
  card: "10px"
  island: "12px"
  composer: "14px"
  pill: "99px"
spacing:
  xs: "4px"
  gutter: "8px"
  md: "12px"
  lg: "18px"
  tier: "34px"
components:
  pill-btn-emerald:
    backgroundColor: "{colors.emerald}"
    textColor: "{colors.ink-on-emerald}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    height: "30px"
    padding: "0 12px"
  pill-btn-white:
    backgroundColor: "{colors.ink-primary}"
    textColor: "{colors.ink-on-bright}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    height: "30px"
    padding: "0 12px"
  pill-btn-ghost:
    backgroundColor: "rgba(255, 255, 255, 0.07)"
    textColor: "{colors.ink-primary}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    height: "30px"
    padding: "0 12px"
  pill-btn-danger:
    backgroundColor: "{colors.coral-bg}"
    textColor: "{colors.coral-ink}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    height: "30px"
    padding: "0 12px"
  icon-btn-soft:
    backgroundColor: "{colors.bg-card}"
    textColor: "{colors.ink-secondary}"
    typography: "{typography.label}"
    rounded: "{rounded.md}"
    height: "30px"
    padding: "0 7px"
  icon-btn-active:
    backgroundColor: "{colors.bg-card-active}"
    textColor: "{colors.ink-primary}"
  tag-emerald:
    backgroundColor: "{colors.emerald-bg}"
    textColor: "{colors.emerald-ink}"
    rounded: "{rounded.pill}"
    padding: "2px 7px"
  tag-amber:
    backgroundColor: "{colors.amber-bg}"
    textColor: "{colors.amber-ink}"
    rounded: "{rounded.pill}"
    padding: "2px 7px"
  tag-coral:
    backgroundColor: "{colors.coral-bg}"
    textColor: "{colors.coral-ink}"
    rounded: "{rounded.pill}"
    padding: "2px 7px"
  repo-squircle:
    backgroundColor: "{colors.bg-card}"
    textColor: "{colors.ink-secondary}"
    rounded: "{rounded.card}"
    size: "36px"
  repo-squircle-active:
    backgroundColor: "{colors.bg-card-active}"
    textColor: "{colors.ink-primary}"
  art-chip:
    backgroundColor: "{colors.bg-card}"
    textColor: "{colors.ink-primary}"
    rounded: "{rounded.card}"
    padding: "6px 10px 6px 7px"
  art-chip-open:
    backgroundColor: "{colors.bg-card-active}"
    textColor: "{colors.ink-primary}"
  gate-strip-card:
    backgroundColor: "{colors.coral-bg}"
    textColor: "{colors.ink-primary}"
    rounded: "{rounded.island}"
    padding: "12px 14px"
  gate-strip-card-resolved:
    backgroundColor: "{colors.emerald-bg}"
    textColor: "{colors.ink-primary}"
    rounded: "{rounded.island}"
    padding: "12px 14px"
  composer-pill:
    backgroundColor: "{colors.bg-card}"
    textColor: "{colors.ink-primary}"
    rounded: "{rounded.composer}"
    padding: "8px 10px 8px 12px"
  art-tab-active:
    backgroundColor: "{colors.bg-card-active}"
    textColor: "{colors.ink-primary}"
    typography: "{typography.label}"
    rounded: "{rounded.sm}"
    height: "26px"
    padding: "0 9px"
  dag-card:
    backgroundColor: "{colors.bg-card}"
    textColor: "{colors.ink-primary}"
    rounded: "{rounded.card}"
    padding: "10px 11px"
  transport-play:
    backgroundColor: "{colors.ink-primary}"
    textColor: "{colors.ink-on-bright}"
    rounded: "{rounded.pill}"
    size: "32px"
---

# Design System: Keel ADE — Obsidian Floating Studio

## Overview

**Creative North Star: "Obsidian Floating Studio"**

Designed for solo developers running parallel Antigravity (`agy acp`) and Codex (`codex-acp`) agents during dim indoor and late-night coding sessions, Obsidian Floating Studio translates the tactile polish of Spotify Desktop and Slack Desktop into a lightweight personal Agentic Development Environment. Rather than partitioning the viewport with flat `1px` wireframe borders and verbose multi-line dashboards, deep obsidian gutters (`#08080A`) frame sculpted `12px`-radius floating islands (`#121216`) topped by a whisper-thin `1px` specular edge highlight.

The spatial rhythm balances Claude Desktop calm with progressive disclosure: a slim leftmost `50px` workspace icon rail switches repositories and on-demand views directly from the obsidian shell, a `212px` floating Project sidebar lists only human-level task channels (zero expanded subagent trees or permanent port lists), a borderless central canvas pairs user goals with collapsed **Autonomous Work Capsules**, product-only Decision Cards, and Deliverable rows beneath an adaptive radial ambient wash, and a collapsible right Artifact island defaults to clean Deliverable Review (`验收` Diff + 1-line summary) while keeping the visual Task DAG (`并发`), lazy `PTY`, and a quiet verification/Zed/PR footer one click away.

Prose is kept intentionally minimal so the developer reads project state at a glance through crisp `kubai-icons-react/line` icons (`outline` and `line-duo`), squircle agent avatars, and three strictly assigned signal colors. Motion follows a snappy exponential ease-out curve (`cubic-bezier(0.19, 1, 0.22, 1)`): interactive buttons press with `scale(0.97)` (`100ms`), artifact and DAG cards lift `-1px` on hover (`120ms–140ms`), collapsible islands smoothly reflow over `200ms`, and the ambient header wash cross-fades over `500ms` when a product decision resolves.

**Key Characteristics:**
- Full-height floating-island desktop frame (`50px` rail + `212px` Project sidebar + fluid Canvas + `44%` collapsible Artifact) framed by `#08080A` obsidian `8px` gutters with NO bottom playback/transport bar.
- Autonomous-first progressive disclosure: internal SPEC updates, interface negotiation, and cross-review self-healing live inside a 1-line expandable Autonomous Work Capsule rather than cluttering the human stream.
- Icon-forward, low-prose workflow powered exclusively by tree-shakable `kubai-icons-react/line` (`outline` and `line-duo` variants) with hover motion on interactive triggers and `trigger="none"` on static telemetry.
- Disciplined three-signal chromatic grammar—Spotify emerald (`#1ED760`), warm amber (`#F5A623`), and coral (`#F25F5C`)—with one single unmistakable emerald primary CTA (`创建 PR`) per screen.
- Self-hosted variable `Geist` sans paired with tabular `JetBrains Mono` strictly for worker IDs, Git worktree branches, ports, diffs, PTY logs, and timestamps.

## Colors

A cool-obsidian neutral ladder anchored near OKLCH hue `285.5°` (`#08080A` through `#262630`) holds the entire workspace quiet while rationing vivid hue exclusively to three semantic families—emerald, amber, and coral—whose tinted wells and brightened inks clear WCAG AA/AAA in dim rooms. Compared against the initial surface brief, the shipped CSS deepens the outer obsidian gutter to `#08080A`, refines island and card steps to `#121216` / `#19191F` / `#212129` / `#262630`, and lifts secondary/muted inks to `#AEAEC0` / `#9696A6` so every label clears `≥5.1:1`.

### Primary
- **Spotify Emerald** (`#1ED760`): Primary commit and ship CTA fills (`批准解锁`, `回传修复`, `附着 PTY`, `派发`, `PR`), keyboard `:focus-visible` outlines (`1.5px`), text caret, completed DAG dependency paths, done progress segments, active transport equalizer bars, and active branch header icons.
- **Emerald Ink** (`#72EE9E`): High-luminance emerald foreground ink inside Antigravity (`AGY`) avatars and tags, active `@mention` chips, passing verification gate pills, live local port badges, inline code highlights, and active PTY prompt prefixes (`10.7:1` over Emerald Well on island ground).
- **Emerald Well** (`rgba(30, 215, 96, 0.11)`): Translucent surface backing emerald status tags, active `@mention` chips, open inline artifact icon tiles, and resolved Decision Gate strips.
- **Emerald Border** (`rgba(30, 215, 96, 0.28)`): Subtle inset ring framing Antigravity avatars, resolved Decision Gates, dispatched diff annotations, open artifact chips (`0.34` alpha), and focused composer shells (`0.42` alpha).
- **Diff Addition Well** (`rgba(30, 215, 96, 0.10)`) & **Diff Addition Ink** (`#B9F6CE`): Added code rows inside the recessed Diff surface (`13.7:1` contrast).

### Secondary
- **Signal Amber** (`#F5A623`): Active running DAG dependency curves, running batch progress segments, and pending diff count notification badge dots on the workspace rail.
- **Amber Ink** (`#FBC970`): High-luminance amber ink inside Codex (`CDX`) avatars and tags, `ask` huddle badges, running verification gate chips, pending Diff annotation counters, and inline diff `+` comment triggers (`10.2:1` over Amber Well on island ground).
- **Amber Well** (`rgba(245, 166, 35, 0.11)`): Translucent fill for Codex tags, `ask` huddle badges, pending review count tags, and inline diff comment trigger buttons.
- **Amber Border** (`rgba(245, 166, 35, 0.28)`): Inset ring framing Codex avatars, unresolved inline review notes, and inline comment editor boxes.

### Tertiary
- **Signal Coral** (`#F25F5C`): Strictly reserved for unresolved Decision Gates, blocked DAG dependency curves, selected gated DAG card rings, gated progress segments, and pending decision count badge dots on the workspace rail.
- **Coral Ink** (`#FCA5A5`): High-luminance coral ink for Decision Gate icons and status tags, waiting verification gate chips, danger pill labels, PTY unmount triggers, and diff deletion counters (`8.6:1` over Coral Well on island ground).
- **Coral Well** (`rgba(242, 95, 92, 0.12)`): Translucent fill for coral Decision Gate tags, danger buttons, waiting verification gate chips, and the leading stop of the unresolved Decision Gate strip gradient.
- **Coral Border** (`rgba(242, 95, 92, 0.30)`): Inset border framing unresolved Decision Gate strips (`0.28` alpha), blocked Task DAG cards, and danger buttons.
- **Diff Deletion Well** (`rgba(242, 95, 92, 0.12)`) & **Diff Deletion Ink** (`#FECACA`): Removed code rows inside the recessed Diff surface (`11.8:1` contrast).

### Neutral
- **Obsidian Outer Shell** (`#08080A`): Deepest application ground forming the `8px` outer gutters, workspace icon rail canvas, and bottom Fleet Transport Bar floor.
- **Recessed Well** (`#0D0D10`): Inset dark container backing the segmented Artifact tab track, Task DAG board, Worker Activity Queue, Diff code viewport, Spec code card, lazy PTY canvas, popover list rows, and form inputs.
- **Floating Island** (`#121216`): Canonical surface fill for the three floating workspace islands (Library, Center Multi-Agent Canvas, Right Artifact) and the verification gate cluster container.
- **Elevated Card** (`#19191F`): Primary interactive layer inside islands—active channel rows, inline Artifact chips, batch progress chips, Task DAG cards, floating composer pill, soft icon buttons, fleet pills, repo squircles, popovers, and modal dialogs.
- **Card Hover** (`#212129`): Hover fill across elevated cards, DAG nodes, Artifact chips, progress chips, repo squircles, and soft icon buttons.
- **Card Active** (`#262630`): Selected and active state fill for active Artifact tabs, active file pills, selected worker rows, active repo squircles, open Artifact chips, message hover toolbars, and toast pills.
- **Soft Seam** (`rgba(255, 255, 255, 0.06)`): Low-contrast `1px` internal dividers in island headers, Library footers, modal headers, PTY input bars, and Diff container seams.
- **Mid Hairline** (`rgba(255, 255, 255, 0.11)`): Structural divider in the workspace rail and `1px` borders on recessed inputs, textareas, and user-authored diff notes.
- **Crisp Off-White Ink** (`#F4F4F6`): Primary text, active navigation labels, white pill button fills, circular play/send trigger fills, and active workspace rail indicator bar (`17.0:1` on Floating Island).
- **Cool Zinc Ink** (`#AEAEC0`): Secondary UI copy, inactive channel and queue rows, icon buttons, Spec descriptions, and fleet count pills (`8.56:1` on Floating Island).
- **Muted Slate Ink** (`#9696A6`): Metadata ink for timestamps, placeholders, rail icons at rest, section headers, DAG footers, diff line numbers, and standby captions (`6.42:1` on Floating Island, `6.01:1` on Elevated Card, `5.14:1` on Card Active).
- **Ink on Emerald** (`#07130B`): Deep pine-black foreground strictly for labels and icons inside solid Spotify Emerald pill buttons (`9.89:1` contrast).
- **Ink on Bright** (`#09090B`): Near-black ink strictly for white pill buttons (`18.1:1`), circular play/send buttons, and coral/amber notification badge dots (`6.22:1` on coral, `9.82:1` on amber).

### Named Rules
**The Ambient-Not-Noisy Rule.** Atmospheric color is confined exclusively to the `204px` top radial wash inside the Center Canvas island (`rgba(245, 166, 35, 0.14)` with a `5%` coral tail while decisions are pending; `rgba(30, 215, 96, 0.16)` when clear) and the subtle diagonal wash on unresolved Decision Gate strips. All surrounding islands and cards remain in cool obsidian neutrals (`#08080A`–`#262630`) so semantic emerald, amber, and coral indicators scan immediately.

**The Translucent Well & Bright Ink Rule.** Semantic tags, avatars, diff lines, and alert strips pair translucent `10%–14%` hue-matched wells and `28%–30%` inset borders with brightened foreground inks (`#72EE9E`, `#FBC970`, `#FCA5A5`), clearing `≥8.6:1` contrast without introducing harsh solid neon rectangles.

## Typography

**Display / UI Font:** `Geist` (self-hosted variable WOFF2 in `assets/fonts/`, weights `100–900`, falling back to `-apple-system`, `BlinkMacSystemFont`, `PingFang SC`, `Hiragino Sans GB`, `Segoe UI`, `system-ui`, `sans-serif`)
**Body Font:** `Geist` (same self-hosted stack)
**Label / Mono Font:** `JetBrains Mono` (self-hosted variable WOFF2 in `assets/fonts/`, weights `100–800`, falling back to `SF Mono`, `Menlo`, `ui-monospace`, `monospace`) with `font-variant-numeric: tabular-nums`.

**Character:** Crisp desktop-app precision paired with high-craft iconographic brevity—tightly tracked semibold `Geist` anchors channel headers and concise bilingual exchanges while tabular `JetBrains Mono` locks every worker ID, Git branch, port number, diff line, and timestamp into steady, jitter-free columns.

### Hierarchy
- **Headline** (`600`, `18px`, `1.5` line-height, `-0.025em` tracking): Center Canvas island project header (`#acp-core`), compact enough to preserve immediate above-the-fold multi-agent flow.
- **Title** (`600`, `14px` Library title / `13.5px` Decision Gate title & repo squircle monogram, `1.5` line-height, `-0.015em` tracking): Repository island header, Decision Gate headings, and modal dialog titles.
- **Body** (`400`, `13px` base UI / `13.5px` central stream messages, `1.5`–`1.52` line-height, `680px` max container measure; tightens to `12.5px` / `1.45` at `≤760px`): Concise 1–2 line user goals, Coordinator dispatches, indented agent-to-agent huddle exchanges, and Spec summaries.
- **Label** (`500`–`600`, `12px`, `1.4` line-height): Capsule pill buttons (`600`), icon buttons, Artifact tabs, subagent tree rows, worker queue rows, and toast notifications. Compact telemetry metadata—semantic tags, `@mention` chips, timestamps, diff line numbers, fleet pills, and Library section labels—steps cleanly to `11px`–`11.5px`, while circular `14px` rail badge dots use `10px` bold mono numerals.
- **Mono** (`400`–`600`, `12px` diffs, Spec code blocks, PTY output, DAG slugs, queue filenames / `11px`–`11.5px` badges, timestamps, ports, and DAG footers, `1.6`–`1.65` line-height, `tabular-nums`): All technical identifiers (`T1..T5`, `wt/acp-router`, `agy acp`, `codex-acp`, `:5173`, `v2`, `+206 -49`).

### Named Rules
**The Icon-Before-Prose Rule.** Replace verbose labels and multi-sentence status paragraphs with `kubai-icons-react/line` icons (`12px–18px`, `1.6–2.2` stroke width, `outline` and `line-duo`), agent avatars, numeric badges, and hover tooltips; keep visible stream copy to crisp 1–2 line exchanges.

**The Tabular Telemetry Rule.** Every worker ID, Git worktree branch, port number, artifact version, diff line counter, PTY readout, and timestamp renders in `JetBrains Mono` or `tabular-nums` so live state updates never cause horizontal layout jitter.

## Layout

Keel locks to a full-bleed `100vw × 100vh` viewport (`overflow: hidden`) padded `8px` on `#08080A` with full-height floating islands (no bottom media/transport bar). Each floating island manages its own independent vertical scroll area with subtle `5px` translucent scrollbars (`rgba(255, 255, 255, 0.12)`).

- **Four-Column Full-Height Desktop Grid (`>1020px`):** `grid-template-columns: 50px 212px minmax(0, 1fr) minmax(390px, 44%)` with `8px` gutters and `200ms` exponential grid transitions. Toggling the Project sidebar (`⌘B`) collapses column 2 to `0px`; collapsing the Right Artifact island zeroes column 4 while keeping the Center Canvas fluid.
- **Quiet Artifact Delivery Footer (`48px`):** Sits at the bottom of the right Artifact island (`border-top: 1px solid var(--line-soft)`), pairing the verification check popover trigger (`42/42`) on the left with Zed handoff and a secondary ghost `发 PR` button on the right (leaving the center deliverable row's `创建 PR` pill as the sole vivid emerald primary CTA).
- **Central Stream & Artifact Rhythm:** Island headers stand at `54px` (`52px` in sidebar). The central stream and floating composer align to a `660px` centered max width (`18px 22px 14px` stream padding, `16px` gap). Inside the Artifact island (`14px` padding, `12px` stack gap), the default `验收` view shows file pills, a 1-line behavioral takeaway, and a horizontally scrollable non-wrapping diff surface; the on-demand `并发` Task DAG separates execution tiers by `34px`.
- **Artifact Overlay Breakpoint (`≤1020px`):** The Artifact island detaches into a full-height fixed right-side floating drawer (`top: 8px`, `right: 8px`, `bottom: 8px`, `width: min(460px, calc(100vw - 16px))`) lifted by `--shadow-float` over a `rgba(0, 0, 0, 0.58)` backdrop.
- **Compact Mobile Breakpoint (`≤760px`):** Outer padding tightens to `6px`, the workspace rail hides, and the Project sidebar converts to a fixed `260px` slide-in left drawer (`top: 6px`, `bottom: 6px`, `left: 6px`). Island headers compact to `46px`, and DAG grids tighten to `minmax(88px, 1fr)`.

## Elevation & Depth

Obsidian Floating Studio conveys hierarchy through **sculpted floating islands and top-edge specular lighting** rather than flat `1px` grid outlines or heavy resting drop shadows. Depth steps cleanly through six calibrated obsidian levels—`#08080A` outer gutter → `#0D0D10` recessed well → `#121216` floating island → `#19191F` interactive card → `#212129` hover → `#262630` active—with a `1px` top inset highlight catching soft overhead light across islands and elevated controls. Heavy ambient drop shadows appear strictly on detached overlay surfaces.

### Shadow Vocabulary
- **Island Specular Lift** (`box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.055), 0 1px 3px rgba(0, 0, 0, 0.45)`): Separates the three floating workspace islands from the `#08080A` outer obsidian shell.
- **Top Edge Specular Rim** (`box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.06)`): Subtle overhead catch-light applied to elevated cards, Task DAG nodes, inline Artifact chips, progress chips, active channel rows, repo squircles, soft icon buttons, fleet pills, and the transport verification gate cluster.
- **Composer Cushion** (`box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.07), 0 8px 24px rgba(0, 0, 0, 0.35)`): Floats the bottom multi-agent composer above the scrolling stream, transitioning to `inset 0 0 0 1px rgba(30, 215, 96, 0.42), 0 8px 24px rgba(0, 0, 0, 0.4)` on `:focus-within`.
- **Floating Overlay** (`box-shadow: 0 18px 44px rgba(0, 0, 0, 0.65), 0 2px 10px rgba(0, 0, 0, 0.4)`): Elevates detached popovers (`Ports`, `Verification Gates`), `⌘K` / `⌘N` modal dialogs (paired with an opaque translucent `rgba(5, 5, 7, 0.72)` backdrop without glass blur), message hover action toolbars, toast pills, and responsive drawers.

### Named Rules
**The Gutter-and-Specular Rule.** Separate primary workspace regions using `8px` obsidian gutters (`#08080A`), `12px` rounded floating island corners, and subtle `1px` top inset specular highlights instead of full-bleed `1px` wireframe pane borders or heavy resting card drop shadows.

## Shapes

Form language pairs Spotify's tactile capsule pills with Slack's friendly, precise squircles—soft enough to feel sculpted and human during long sessions, structured enough to anchor dense code and graph telemetry.

- **Corner Scale:** `7px` (`sm`) for compact nested rows, active Artifact tabs, artifact icon tiles, `24px` avatars, and inline diff textareas; `8px` (`md`) for channel rows, icon buttons, hover toolbars, command rows, worker queue rows, and modal inputs; `10px` (`card`) for `36px` workspace repo squircles, rail icon buttons, hoverable message blocks, inline Artifact chips, batch progress chips, Task DAG cards, and Diff/Spec/PTY wells (`11px` on the outer DAG board and Worker Activity Queue wells); `12px` (`island`) for the three floating workspace islands, Decision Gate strips, and anchored popovers; `14px` (`composer`) for the floating composer shell and modal dialogs.
- **Full Capsules & Circles (`99px`):** Action pill buttons (`.pill-btn`), semantic tags (`.tag`), `@mention` target chips, diff file pills, fleet count pills, verification gate capsules, segmented progress bars, toast pills, `32px` transport play button, `30px` composer send button, and `14px` rail notification badge dots.
- **Avatar Squircles:** Proportional rounded squares across three sizes—`20px` (`6px` radius), `24px` (`7px` radius), and `30px` (`9px` radius)—using tinted `14%` emerald/amber wells with `1px` `28%` inset rings for `AGY` (`Sparkles`) and `CDX` (`Cpu`), and neutral `#272730` for the user monogram (`J`).
- **Iconography Geometry:** 100% `kubai-icons-react/line` (`1.6–2.2` stroke width). Interactive navigation and action icons preserve native hover motion; static status indicators (`StatusGlyph`, avatars, header `#`, diff `+`, toast icons) explicitly set `trigger="none"`. `variant="line-duo"` accents primary rail destinations, avatars, artifact tiles, and Decision Gate shields.

## Components

Controls feel sculpted, quiet at rest, and springy under pointer contact—answering clicks with a `scale(0.97)` tactile press, hover lifts of `-1px` on clickable cards, and a consistent `1.5px solid #1ED760` focus-visible outline (`2px` offset) across every interactive element.

### Buttons
- **Shape:** Full capsule (`99px` radius) for labeled pill CTAs (`30px` height, `0 12px` padding, `12px` semibold); `8px` rounded squares (`30px × 30px`, `0 7px` padding) for icon controls; full circles for primary transport (`32px`) and composer send (`30px`).
- **Primary (`emerald`):** Spotify Emerald fill (`#1ED760`) with deep pine-black ink (`#07130B`, weight `600`). Used for decisive commits: `批准解锁`, `回传修复`, `附着 PTY`, `派发`, and `PR`.
- **Hover / Focus:** Emerald pills brighten (`filter: brightness(1.08)`); white pills (`#F4F4F6` / `#09090B`) brighten to `#FFFFFF`; ghost pills (`rgba(255, 255, 255, 0.07)`) step to `0.12` alpha; active press scales `0.97`; disabled drops to `0.45` opacity (`not-allowed`). Circular send/play triggers scale `1.04`–`1.05` on hover.
- **Secondary / Danger / Icon (`white`, `ghost`, `danger`, `ic-btn`):** White pills serve secondary focal triggers (`Steer`, `广播更新`, `添加`); ghost pills handle low-friction alternatives (`局部封装`, `Codex 评估`, `取消`); danger pills use Coral Well + Coral Ink + Coral Border; icon buttons rest transparent or on Elevated Card (`soft`) and elevate to `#262630` when active.

### Chips
- **Style:** Full capsule (`99px` radius) across semantic tags (`2px 7px`, `11px` medium), `@mention` targets (`24px` height, `0 8px`, mono `11px` on `4%` white tint), file tabs (`26px` height, `0 10px`, mono `11.5px` on Recessed Well), and fleet pills (`24px` height on Elevated Card pairing a `20px` avatar and tabular count).
- **State:** Active `@mention` chips shift into Emerald Well + Emerald Ink; active file pills shift to Card Active (`#262630`) + Crisp Off-White Ink; verification gate chips nest inside a `99px` Floating Island track (`padding: 3px`) shifting color by `pass` (emerald ink), `run` (amber ink), or `wait` (coral well + coral ink).

### Cards / Containers
- **Corner Style:** `12px` on primary floating islands and Decision Gate strips; `10px` on inline Artifact chips, batch progress chips, Task DAG cards, and code/PTY wells (`11px` on outer DAG board and Worker Activity Queue containers).
- **Background:** Floating islands sit on `#121216`; recessed workspace wells sit on `#0D0D10`; interactive cards sit on `#19191F`, stepping to `#212129` on hover and `#262630` when selected or open.
- **Shadow Strategy:** Specular top edge (`--specular-top`) at rest; zero heavy drop shadow on grounded cards; `-1px` vertical hover lift on clickable Artifact chips and Task DAG cards.
- **Border:** Borderless at rest on neutral cards (relying on luminance contrast and top specular rim), shifting to inset rings on active/semantic states (`rgba(30, 215, 96, 0.34)` open Artifact chip, `1.5px rgba(255, 255, 255, 0.28)` selected DAG node, `1px` / `1.5px` coral on gated DAG nodes).
- **Internal Padding:** `6px 10px 6px 7px` on inline Artifact chips (`30px` icon tile), `10px 11px` on DAG cards, `10px` on Worker Activity Queue wells, and `12px 14px` on Decision Gate strips.

### Inputs / Fields
- **Style:** Floating multi-agent composer pill (`14px` radius, `#19191F` fill, `8px 10px 8px 12px` padding) houses a borderless `28px` single-line text input beside the `30px` circular send button, over a utility row of `@mention` capsules and `26px` engine/fan-out/PTY icon buttons. Recessed form inputs (inline diff comment textarea and `⌘N` modal fields) use `#0D0D10` fill, `1px solid rgba(255, 255, 255, 0.11)`, and `7px–8px` corners.
- **Focus:** Emerald caret (`#1ED760`) across all inputs; `1.5px solid #1ED760` focus-visible outline on standalone inputs; the floating composer answers `:focus-within` with an emerald inset ring (`inset 0 0 0 1px rgba(30, 215, 96, 0.42)`).

### Navigation
- **Far-Left Workspace Icon Rail (`50px`):** Direct on `#08080A`, stacking `36px` repo squircles (active repo displays a `3px × 18px` left pill indicator bar), a `22px` `1px` divider, and `36px` `line-duo` view triggers (`Inbox` with amber decision badge, `Workflow` DAG, `Terminal` PTY); bottom stack pins `Ports` popover, `Search (⌘K)`, and `Settings`.
- **Floating Project Sidebar (`212px`):** `52px` repo header (`GitBranch` + mono slug + quick `+` / collapse controls) above calm `38px` `#` project channel rows (`#19191F` active) showing a single status icon (`CircleCheck` / `CircleAlert` / `Activity` / `GitPullRequest`), and a minimal `示例原型 · ACP` footer.
- **Artifact Segmented Control:** Recessed `#0D0D10` track (`9px` radius, `3px` padding) inside the `54px` right island header switching `验收` (default), `并发` (on-demand Task DAG), and `PTY` via `26px` icon-plus-label tabs (`#262630` + top specular highlight when active).

### Autonomous Work Capsule & Product Decision Card
- **Autonomous Work Capsule:** Collapsed by default as a single calm `11px`-radius card (`#19191F`) pairing overlapping `AGY`/`CDX` mini-avatars, a 1-line outcome summary (`5 个代理自主闭环 · 内部对齐接口 · 自动修复 2 处审查`), elapsed time, and a chevron. Expanding reveals internal choreography steps (`扇出` / `自对齐` / `自愈`) and a jump to the Task DAG without ever interrupting the default reading flow.
- **Product Decision Card:** Appears strictly for genuine product or external-compatibility choices (e.g. legacy webhook HMAC compatibility), rendered as a warm amber tinted `12px`-radius card with crisp binary options that resolve in place to Emerald Well + autonomous continuation.

### On-Demand Interactive Task DAG
- **Interactive Task DAG:** Inside the Right Artifact island (`并发` tab), a recessed `#0D0D10` board (`11px` radius, `18px 12px` padding) arranges stage-grouped `10px` worker cards over live cubic-bezier SVG dependency paths. Clicking any node updates the recessed worker bar directly below with branch slug, elapsed time, optional `@干预` composer targeting, and lazy `PTY` jump.

## Do's and Don'ts

### Do:
- **Do** frame primary workspace regions as `12px`-radius floating islands (`#121216`) separated by `8px` deep obsidian gutters (`#08080A`) and top-edge specular highlights (`inset 0 1px 0 rgba(255, 255, 255, 0.06)`).
- **Do** render all UI iconography with `kubai-icons-react/line` (`outline` and `line-duo` variants, `1.6–2.2` stroke width), preserving hover animation on interactive triggers and passing `trigger="none"` on static status glyphs and badges.
- **Do** enforce semantic color quarantine: Spotify emerald (`#1ED760` / `#72EE9E`) for primary commit/ship CTAs, Antigravity (`AGY`), passing gates, and live ports; amber (`#F5A623` / `#FBC970`) for running workers, Codex (`CDX`), and diff annotations; coral (`#F25F5C` / `#FCA5A5`) strictly for Decision Gates, blocked edges, and deletions.
- **Do** pair translucent semantic wells (`10%–14%` alpha) and `28%–30%` inset rings with brightened semantic inks (`#72EE9E`, `#FBC970`, `#FCA5A5`) and keep muted text at `#9696A6` or lighter so all dim-room copy clears `≥5.1:1`.
- **Do** use `JetBrains Mono` (`tabular-nums`) for every worker ID, branch path, port number, version badge, diff counter, PTY line, and timestamp so live updates never jitter layout alignment.
- **Do** keep heavy drop shadows (`--shadow-float`) reserved for detached overlays—popovers, modals, message hover toolbars, toasts, and responsive drawers—while grounding workspace islands with `--shadow-island`.

### Don't:
- **Don't** regress to full-bleed `1px` wireframe boxes, literal Spotify playback/equalizer bars, or exposing internal SPEC/subagent/port plumbing in the default view—preserve full-height floating islands and autonomous-first progressive disclosure.
- **Don't** replace `kubai-icons-react/line` with Unicode symbols, emoji, or mismatched external icon packs.
- **Don't** fill cards, thread items, or sidebar rows with multi-sentence explanatory paragraphs when an icon, avatar, numeric tag, or terse 1-line exchange communicates the state.
- **Don't** apply `backdrop-filter` glass blurs, hard offset shadows, or full-viewport saturated backgrounds—keep chromatic washes confined to the `204px` top ambient radial wash and Decision Gate strip.
- **Don't** introduce ad-hoc hardcoded intermediate grays or off-palette accents when extending views; bind new surfaces and text strictly to the documented `:root` obsidian and three-signal tokens.
- **Don't** add continuous micro-animations (such as the transport equalizer bars) without honoring `prefers-reduced-motion: reduce` in production extensions.

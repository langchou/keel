# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

## Users

Personal power developers and solo/small-team engineers who work across multiple machines (e.g., macOS laptop at location A, Windows/Linux workstation at location B, optional public Linux VPS, and iPhone on the go) using multiple Coding Agent subscriptions (Antigravity, Claude Code, Codex, OpenCode, Pi, etc.).

## Product Purpose

Keel is a **Local-First Personal Mesh ADE (Agentic Development Environment)** built with a Tauri v2 + Rust microkernel desktop client (macOS, Windows, Linux), an optional headless Linux node (`keel-server` / `keel-bot`), and a native iPhone SwiftUI companion app (`apps/ios/KeelMobile`).

It replaces fragmented single-machine agent tools by combining a calm, distraction-free, daily-driver **Chat-only** workspace (no TUI/ChatUI toggle) with a built-in zero-privilege personal mesh (`keel-mesh`) that unifies sessions, shared always-on BOTs, cross-device debugging, and in-app remote desktop debugging across heterogeneous operating systems.

Success means the user genuinely chooses Keel as their daily driver over single-machine alternatives—staying completely in flow during local solo work while effortlessly continuing the same session on another device, steering shared BOTs, or debugging a remote Mac from a Windows workstation inside Keel.

## Positioning

Unlike single-machine coding agent tools (such as Antigravity, Orca, or T3 Code) where BOTs die when a laptop closes, sessions are siloed per machine, and cross-OS debugging requires juggling separate SSH/VNC/VPN tools:

- **Engine-agnostic multi-agent core**: Users freely choose among multiple Coding Agent engines (Antigravity, Claude Code, Codex, OpenCode, Pi, etc.) with model and effort control inside a single unified Chat UI.
- **Mesh-native Shared BOTs**: BOTs and automations are first-class mesh citizens (runnable on a public Linux server or any always-on machine) shared across all user devices rather than trapped on one PC.
- **Zero-server-first Personal Mesh (`keel-mesh`)**: Pure userspace networking (no Tailscale, no root/TUN conflicts) that works out of the box for two NAT-behind local PCs and optionally upgrades when a public Linux server joins as a private relay / always-on BOT node.
- **In-App Cross-OS Remote Debug Canvas**: Chat with an Agent locally while inspecting and controlling a remote device's live viewport (e.g., debugging macOS/Xcode/iOS Simulator from Windows inside Keel) alongside cross-NAT port previews, multi-node terminals, and diff review.

## Operating Context

- **Primary daily loop (Desktop)**: Open project or unified thread → converse with chosen Agent engine → monitor crisp, high-signal tool execution → inspect changes (Diff, terminal, preview, or remote device screen) → switch seamlessly across concurrent tasks and machines.
- **Cross-location continuity**: Develop locally on PCa (e.g., Mac) → step out and approve/steer on iPhone → resume on PCb (e.g., Windows/Linux) with synchronized session history and clean Git-based code handoff, or borrow PCa's macOS environment directly from PCb.
- **Multi-server operations**: An optional public Linux BOT node manages public Linux servers and coordinates cross-NAT co-debugging across personal devices.
- **Mobile companion (iPhone)**: Async triage, approvals, live progress monitoring, and remote steering — explicitly **no mobile code Diff review**.

## Capabilities and Constraints

- **Fixed Chat UI**: Chat UI only; no TUI / ChatUI mode switcher.
- **Official Brand Logos Only**: AI engine and model provider marks must use official `@lobehub/icons-static-svg` assets; never fabricate brand icons.
- **Local-First & Zero-Server Viable**: Must run cleanly offline on a single machine and sync between two NAT-behind PCs without requiring a paid/self-hosted server; public Linux server is an optional capability multiplier.
- **Session vs. Repo Decoupling**: Lightweight session events replicate everywhere; heavy code repositories live only on execution nodes on demand (never forced onto every device, never synced via Dropbox/Syncthing).
- **Safety & Restraint**: High-risk actions (remote desktop control, destructive stops, branch resets) require explicit two-step confirmation; strict per-node disk budgets prevent build caches from exhausting laptop SSDs.
- **Eliminated Legacy Patterns**: No external editor jump buttons (e.g., "Open in VS Code"), no low-frequency PR footer buttons, no hardcoded permanent right-drawer tabs when idle, no neo-pixel hard borders or stepped pixel drop-shadows.
- **Redesign Focus**: First surface to redesign is the **Desktop workbench** (Tauri v2 WebView running on macOS/Windows/Linux); native iPhone SwiftUI companion (`apps/ios/KeelMobile`) shares the same product taxonomy and design principles.

## Brand Commitments

- **Product Name**: Keel
- **App Icon**: Custom anodized obsidian + brushed titanium sculpted `K` keel mark (`src-tauri/icons/`, `apps/ios/.../AppIcon-1024.png`).
- **UI Language**: Chinese-first (`zh-CN`) interface copy with crisp standard English technical identifiers (`Diff`, `Worktree`, `Mesh`, `RTT`, `BOT`, etc.).
- **Standing Craft & Visual Reference Bar (User-Pinned)**: Sit directly alongside **Orca** (primary UI/UX layout, chrome restraint, typography, and native-feeling desktop engineering workbench craft bar), **Google Antigravity** (smooth Chat UI & streaming clarity), and **T3 Code** (clean thread/diff focus). Execute this category standard at full native fidelity—clean borderless/hairline surfaces, generous breathing room, zero neo-pixel hard boxes or stepped shadows, zero invented decorative quirks.

## Evidence on Hand

- Existing Desktop codebase: `src/` and `src-tauri/` (incumbent UI treated as anti-reference for visual clutter and neo-pixel borders).
- Existing Native iPhone SwiftUI app: `apps/ios/KeelMobile/` and visual spec artifact `keel_iphone_visual_spec.md`.
- Custom app icon assets: `src-tauri/icons/` and `scripts/generate-keel-icons.py`.
- Official vendor SVG catalog: `@lobehub/icons-static-svg` (`src/components/VendorLogo.tsx`).
- Networking & Personal Mesh specs (in progress via parallel workflow): `docs/KEEL_MESH_PROTOCOL_SPEC.md` and `docs/PERSONAL_MESH_ARCHITECTURE.md`.

## Product Principles

1. **Disappear Into the Work**: Every pixel, border, and badge must earn its place; state any fact once, never five times; keep pure conversation centered and quiet, expanding the live debugging canvas only when needed.
2. **Engine-Agnostic, Never Lowest-Common-Denominator**: Support multiple Agent engines cleanly without exposing messy plumbing or redundant mode toggles.
3. **One Thread Across All Devices**: Organize around workstreams, shared BOTs, and a live device mesh—never trap users in siloed "switch host to switch universe" sandboxes.
4. **Native-Grade Craft & Calm Precision**: Prioritize typography, surface hierarchy, spacing rhythm, zero-jank streaming, and predictable keyboard/focus flow over decorative chrome.
5. **Local-First Truth, Opt-In Cloud Power**: Fast and private with zero servers; effortlessly supercharged when an always-on Linux BOT node joins the mesh.

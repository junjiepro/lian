# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

## Users

1. **Multi-agent software engineers**: run 4–12 parallel coding agents (Claude Code, Codex, OpenCode, Cursor, Orca worktrees) alongside local builds, Docker services, and remote/cloud sandboxes; need zero-friction keyboard navigation, 0.1s terminal focus, and instant verification of finished changes.
2. **AI-native builders and knowledge creators**: orchestrate agents across coding, research, writing, design checks, and automation; want outcome-first deliverables and one-click remixable Spaces without writing TOML or reading raw process logs.
3. **Cross-surface operators**: switch fluidly between a corner floating companion for 10-second triage, a dedicated secondary display / split-screen studio all day (daylight and dark rooms alike), single-laptop quick switches, and mobile remote review/approval away from the desk.

## Product Purpose

Lian (涟) is a local-first **Outcome-First Agentic Control Plane & Interoperable Context Hub**. It protects finite human attention by keeping healthy background work quiet and surfacing only **delivered Artifacts** (previews, screenshots, diff verdicts, reports, PRs) and **blocking Decisions** (clear question, concise evidence, 1–3 structured actions). Success means a user finishes real work, reviews outcomes in seconds, remixes reusable workflow Spaces from an open Explore catalog, and hands context cleanly across model vendors without hunting through terminal tabs.

## Positioning

- **Outcome-first, calm by default**: unlike process-heavy dashboards that stream constant PIDs and raw logs, Lian leads with finished deliverables and blocking human decisions, folding process telemetry behind one-click progressive disclosure.
- **Zero-intrusion native microkernel**: Rust daemon (`liand`, target <10 MB RSS, <0.5 ms hook latency) + Native Shell (`nsh`) across Desktop, Web, TUI, and Mobile — no Electron bloat, no forced terminal wrapper, local-first with zero required login.
- **App Store × GitHub Remix ecosystem (`Space` & `Lian Explore`)**: workflows live as git-native, capability-sandboxed micro-apps (`space.toml`) that users Remix — including via local AI Remix using their own installed agent — instead of configuring brittle plugins from scratch.
- **Vendor-neutral Interoperable Context (`LCP`)**: packages verified facts, changed files, decisions, and artifacts into a portable 2–8 KB capsule for one-click handoff across Claude Code, Codex, OpenCode, Gemini CLI, and remote sandboxes.

## Operating Context

- **Surfaces**: Desktop (Windows 10/11, Linux Wayland/X11, macOS Intel/Apple Silicon) with System Tray Popup, Always-On-Top Floating HUD, and Standalone Studio; Dual-Mode Web (zero-login Local Web + mandatory-login Cloud Web); Cell-Native TUI (`lian ui --tui`); iOS & Android Companion apps; Agent-ready CLI & MCP server (`lian mcp`).
- **Physical scenes**: daylight and dark-room desks (both Light and Dark appearances are first-class); brief 10–30 second attention bursts from a floating island; full-day ambient monitoring on a secondary display; quick mobile thumb approvals on the go.
- **Ecosystem tools**: Claude Code, Codex, Orca, OpenCode, Gemini CLI, Cursor, Aider, Git/GitHub, Docker, tmux/zellij, Ghostty/iTerm2/WezTerm/Kitty/Windows Terminal/VS Code, OpenTelemetry GenAI (OTLP), Supabase (optional cloud sync), Tailscale/SSH direct mesh.

## Capabilities and Constraints

- **Runtime stack**: Rust workspace (`lian-core`, `liand`, `lian-cli`) + Native Shell (`nsh` v0.9.x, TSX + semantic CSS tokens + `nsh/base` + `nsh/desktop` + `nsh/mobile` + `nsh/i18n` + `nsh/updater`).
- **Design system constraint**: Must follow `.claude/skills/nsh-design-guides` (semantic theme tokens only in presentation code, app-owned `app/src/ui/` wrappers over `nsh/base`, SVG icon family with zero text-glyph icons in GUI, written Motion Inventory verified in Light & Dark, strict keyboard & accessibility parity).
- **Security constraint**: Local `/v1/*` and `/v1/ws` require Bearer Token / same-origin auth (no wildcard CORS); community Spaces run under default-deny capability sandboxing (`exec = []` until explicitly approved).
- **Performance constraint**: `lian hook` < 0.5 ms, idle daemon < 10 MB RSS with 0 idle disk writes, O(1) normalized UI reactivity at 60 fps.
- **Localization**: First-class English (`en`) and Simplified Chinese (`zh-CN`) via `nsh/i18n`, with canonical English machine protocols.

## Brand Commitments

- **Name**: `Lian 涟` (bilingual mark preserved; no literal visual-world lock-in — visual identity is open to non-cliché exploration beyond generic dark-teal/glowing-AI templates).
- **Voice**: Plain, precise, factual, developer-respectful, zero hype or self-congratulatory adjectives (no "seamless", "elevate", or repeated "calm/quiet" self-praise in UI copy); controls name verb + object; errors state cause + recovery.

## Evidence on Hand

- Existing working Rust daemon, CLI, collectors (Claude Code, Codex, Orca, CLI, sysinfo), Ed25519 Mesh, optional Supabase Cloud sync, Dual-Mode Web, and NSH v0.9.0 Desktop/TUI/Mobile shell (`docs/architecture.md`, `app/DESIGN.md`).
- Audited baseline metrics from current build (`liand` 15 MB, `lian` 8.6 MB, 16,724 LOC).
- Real community telemetry, third-party testimonials, and final v2 benchmark numbers do not exist yet and must NOT be fabricated; demo cards in design work must be clearly synthetic.

## Product Principles

1. **Protect finite human attention**: surface outcomes and blocking decisions; fold routine motion and process noise away.
2. **Finish things in seconds**: every surfaced Artifact or Decision carries its evidence and its completion action inline.
3. **Remix over configure**: make sharing, auditing permissions, and adapting Spaces effortless.
4. **Stay neutral and portable**: never lock context, hooks, or workflows to a single AI vendor or cloud host.
5. **Respect the machine**: earn permanent background residence through sub-millisecond hooks, tiny memory footprint, and zero wasted wakeups.

## Accessibility & Inclusion

- Full keyboard operation on Desktop, Web, and TUI (`Tab`, `Shift+Tab`, `Mod+K`, `j/k`, `Enter`, `Escape`) with visible outward focus rings.
- High contrast in both Light and Dark themes (body ≥ 4.5:1, large text ≥ 3:1); state never communicated by color alone (paired with shape/icon/text and 16-color safe TUI attributes).
- Full `prefers-reduced-motion` support across all transitions and GPU shaders.
- Minimum 44×44pt (iOS) / 48×48dp (Android) touch targets on mobile companion surfaces.

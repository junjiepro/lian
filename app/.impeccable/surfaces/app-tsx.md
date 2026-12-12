---
version: 1
slug: "app-tsx"
primary_target: "App.tsx"
related_targets: ["src/windows/Dashboard.tsx","src/windows/FloatingHud.tsx","src/windows/TrayPopup.tsx","src/windows/MobileCompanion.tsx"]
---

# Surface Brief: Lian Multi-Surface Operate Studio (`app/App.tsx`)

- **Scope**: Desktop Studio (`Dashboard`), Dynamic Island (`FloatingHud`), Tray Popup (`TrayPopup`), Explore & AI Remix (`ExploreView`), Cell-Native TUI (`TerminalDashboard`), Mobile Companion (`MobileCompanion`).
- **Mode**: `operate` (code-led; adaptive across Desktop/Web/TUI/iOS/Android).
- **Audience & Job**: Multi-agent engineers and AI-native creators triaging delivered Artifacts, resolving blocking Decisions, remixing Spaces from Explore, and handing LCP context across agent vendors in 10–30 second bursts or full-day secondary-display use.
- **Proof & Constraints**: Local-first Rust daemon + Native Shell (`nsh/base`, `nsh/desktop`, `nsh/mobile`, `nsh/i18n`); Light & Dark first-class; zero violet, zero neon halos, zero raw hex outside `app/theme.json`; strict keyboard & accessibility parity; O(1) normalized reactive store.
- **Open Decisions**: Official brand icon SVG assets for third-party agents (Claude, Codex, Orca, GitHub, Docker) bundled locally before Phase 1 ship; real benchmark numbers populated only after Phase 0 `scripts/bench.sh` run.

## Direction contract

- **THESIS:** Replace the noisy dark-teal process monitor with a bright-and-dark Contact Lightbox where finished Artifacts and blocking Decisions hold the table, while active agents develop silently in a single bottom strip.
- **OWN-WORLD:** Committed two-pole Lightbox palette — 5000K daylight canvas (`theme.background`) anchored by a solid darkroom charcoal rail (`theme.sidebar`) in Light, and deep obsidian (`theme.background`) with crisp hairline proof frames (`theme.card`) in Dark; grease-pencil cobalt (`theme.primary` / `theme.primary`) for selection/primary commitments and safelight amber (`theme.status-waiting` / `theme.status-waiting`) exclusively for blocking decisions; platform sans UI + strict tabular monospace frame strips; sharp-clean 6px/8px geometry, zero glow halos, real full-color tool icons.
- **STORY:** Users see what finished and what needs a 3-second decision immediately, compare parallel artifacts or Explore Spaces side by side via Contact Pick & Compare, jump straight into any terminal (`Ctrl+Alt+N`), or hand context across agents without reading raw logs.
- **FIRST VIEWPORT:** Custom hidden native title bar (`38pt`) with left darkroom rail (`220px`: Attention Inbox, Spaces, Explore, Nodes/Settings), clean 3-item top bar (active Space title, `⌘K` search field, developing count), blocking Decisions pinned above a 2-column Artifact Lightbox gallery with Contact Pick & Compare actions, and a collapsed single-line Developing Strip pinned at the bottom.
- **FORM:** Contact Lightbox (grounded candidate #3), `seed:de05a466293a17e0` (degraded offline roll; confirmed via structured user choice).
- **FINISH:** "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"

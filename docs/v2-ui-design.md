# Lian (涟) v2 — "Contact Lightbox" UI/UX Design Specification

> **Author Role**: Lead / UI Designer (`claude code + gemini-4-neon-cc-format`)
> **Confirmed Visual World**: **Contact Lightbox（灯箱印样桌）** — grounded in `PRODUCT.md`, refined through `impeccable` (Operate + Adaptive iOS/Android + Craft Floor), `taste-skill` (Anti-Slop, Copy Voice, Real Icons, Persuade Showcase), and `.claude/skills/nsh-design-guides`.
> **Status**: Normative UI Contract for `[Impl]` & `[Review]`.

---

## 1. Visual World & Operate-Mode Discipline

### 1.1 The World: "Contact Lightbox" (灯箱印样桌)
Photographers, editors, and creative directors never review ten parallel outputs by tailing ten raw logs. They lay finished proofs across an illuminated **lightbox table**, mark the winners with a **grease pencil (Pick)**, cull dead branches, and leave unfinished work developing quietly in the darkroom.

In **Operate mode**, this world contributes **four things and only four**:
1. **Committed Palette**: A solid darkroom charcoal rail (`#18191B`) framing a 5000K daylight proof canvas (`#FAFAF8`) in Light mode — and deep obsidian (`#0E0F11`) framing subtly lifted proof cards (`#181A1E`) in Dark mode — paired with **Grease-Pencil Cobalt** (`#1D4ED8` / `#60A5FA`) for primary commitment/selection and **Safelight Amber** (`#D95F02` / `#F59E0B`) strictly for blocking decisions.
2. **Type & Precision**: One platform UI sans family for all labels, headings, and actions; monospace + `tabular-nums` strictly for data (frame metadata, branch names, context %, durations, costs, shortcuts) — never as a decorative "tech costume".
3. **Density Rhythm**: Generous breathing room on the Artifact Lightbox gallery so real previews (screenshots, diffs, reports, URLs) lead; crisp 28–32pt density in Decision rows, inspector metadata, and TUI tables.
4. **One Signature Move — Contact Pick & Compare Strip**: Every Artifact card (and Explore Space card) carries a crisp single-line top **Frame Bar** (real full-color source tool icon · branch/repo · elapsed · context %). Selecting 2–3 cards opens an inline **Compare & Pick bar** to compare side by side, **Pick** (accept / ship / hand off via LCP), or **Cull** (archive/prune) — while running agents stay collapsed in a single 32pt **Developing Strip** pinned at the bottom of the canvas.

> **Anti-Costume Guardrail**: Contact Lightbox is a working native software tool, never a retro film-strip prop. Zero fake sprocket holes, zero paper grain textures, zero vintage serif display headings, zero glowing neon borders. Every control is a standard, familiar `nsh/base` native control.

### 1.2 Craft Floor & Anti-Slop Bans (Zero-Tolerance Review Rules)
Any PR violating these bans fails `[Review]` automatically:
- **No eyebrow / kicker labels above headings** (delete all tiny uppercase category tags above section titles).
- **No nested cards** (never put a bordered card inside a bordered card; use a hairline divider or subtle tinted `evidence` well instead).
- **No one-sided accent bars** (never draw a colored left border strip as a selection or status marker — use full border, tint, or leading icon/badge).
- **No zero-offset colored halos / neon glows** (shadows carry real vertical offset + soft blur; `WaitingInput` uses solid Safelight Amber indicator + crisp border, never glowing rings).
- **No violet or lavender** anywhere in Lian's own tokens, gradients, or effects (third-party logos keep their authentic brand colors).
- **No decorative fake charts** (never add sparklines or progress rings just to fill card space; show real numeric telemetry or real previews).
- **No modals by default** (exhaust inline expansion, inspector panes, and sheets first; reserve `Dialog` strictly for `⌘K` Command Palette & AI Remix prompt, and `AlertDialog` for irreversible or capability-grant confirmations).
- **No Unicode glyphs as GUI icons** (`×`, `▾`, `⋯`, `✓`, `▸` are forbidden in Desktop/Web/Mobile; allowed in TUI cells only).
- **No raw hex/RGBA literals** outside `app/theme.json`.
- **No direct `nsh/base` controls** inside `app/src/windows/` or `app/src/widgets/` (compose `app/src/ui/` only).

---

## 2. Semantic Theme Tokens (`app/theme.json` v2)

All foreground/background pairs verified at `>= 4.5:1` for body/controls and `>= 3:1` for large headings and UI borders.

### 2.1 Surface & Shell Hierarchy (Committed Lightbox Palette)
| Token | Light ("5000K Lightbox + Darkroom Rail") | Dark ("Darkroom Obsidian + Proof Surface") | Role |
| :--- | :--- | :--- | :--- |
| `background` | `#FAFAF8` | `#0E0F11` | Primary illuminated canvas |
| `sidebar` | `#18191B` | `#141518` | Committed darkroom navigation rail (anchors the canvas) |
| `sidebar-foreground` | `#ECEEF1` | `#E6E8EC` | Primary text/icons on rail |
| `sidebar-muted` | `#9CA3AF` | `#8B929E` | Secondary labels/shortcuts on rail |
| `sidebar-hover` | `#24262A` | `#1E2025` | Rail item hover surface |
| `sidebar-selected` | `#2B2E34` | `#252830` | Active Space / Inbox rail pill |
| `sidebar-border` | `#27292E` | `#22242A` | Rail internal hairline |
| `card` | `#FFFFFF` | `#181A1E` | Artifact proof card & Decision surface |
| `elevated` | `#F3F3EF` | `#1F2228` | Evidence well, code diff strip, subtle hover surface |
| `popover` | `#FFFFFF` | `#1D2026` | Menus, Select, Tooltip, `⌘K` Palette, Floating HUD |
| `foreground` | `#121316` | `#F1F3F5` | Primary headings & titles |
| `foreground-secondary` | `#3F444E` | `#B4BAC4` | Artifact verdicts, decision questions |
| `muted` | `#EFEFE9` | `#1B1E24` | Segmented tracks, tag pills, developing strip |
| `muted-foreground` | `#5E6470` | `#8A919E` | Frame metadata, timestamps, hints |
| `border` | `#E3E3DC` | `#282C34` | 1px structural hairline |
| `border-strong` | `#C8C9C0` | `#3A404C` | Input borders, proof frame emphasis |

### 2.2 Brand, States & Semantic Status Tokens
| Token | Light | Dark | Role |
| :--- | :--- | :--- | :--- |
| `primary` | `#1D4ED8` | `#60A5FA` | Grease-Pencil Cobalt — primary commitment & Pick mark |
| `primary-hover` | `#1E40AF` | `#7DB8FC` | Primary button hover |
| `primary-active` | `#1E3A8A` | `#3B82F6` | Primary button press |
| `primary-foreground` | `#FFFFFF` | `#09111E` | High-contrast label on primary |
| `primary-soft` | `#EFF4FF` | `#13233D` | Selected card wash / Pick tint (~10%) |
| `accent` | `#ECECE6` | `#232730` | Ghost & secondary hover wash |
| `accent-active` | `#E1E1D9` | `#2C313C` | Ghost & secondary active wash |
| `ring` | `#1D4ED8` | `#60A5FA` | Outward `focus-visible` keyboard ring |
| `status-waiting` / `-soft` | `#C2510A` / `#FFF3EB` | `#F59E0B` / `#2E1E06` | **Safelight Amber** — blocking Decisions only |
| `status-running` / `-soft` | `#0369A1` / `#EDF7FC` | `#38BDF8` / `#0C2536` | Quiet developing indicator |
| `status-ok` / `-soft` | `#157347` / `#ECF8F1` | `#34D399` / `#0A2A1D` | Delivered / Picked / Verified |
| `status-failed` / `-soft` | `#B91C1C` / `#FEF2F2` | `#F87171` / `#341315` | Failure / Doom-loop guardrail |
| `status-idle` / `-soft` | `#5E6470` / `#EFEFE9` | `#8A919E` / `#1D2026` | Dormant / Archived |

### 2.3 Geometry, Type Scale & Spacing Rhythm
- **Radii (Strict 2-Token Scale — Sharp-Clean Developer Tool)**:
  - `--radius`: `6px` (`0.375rem`) — controls, inputs, popups, badges, proof cards.
  - `--radius-lg`: `8px` (`0.5rem`) — Floating HUD, Dialogs, Sheets, Compare bar.
  - `--radius-full`: `9999px` — status dots and count capsules only.
- **Fixed Scale (1.15–1.2 tight Operate ratio — never fluid `clamp` headings)**:
  - `11px` (`text-2xs` mono): frame bar metadata, keyboard shortcuts (`Kbd`).
  - `12px` (`text-xs`): timestamps, secondary metadata, badge labels.
  - `13px` (`text-sm`): buttons, nav items, inputs, dense rows, table cells.
  - `14px` (`text-base`): card titles, decision questions, body prose (`65–75ch` max measure for Markdown reports).
  - `18px` (`text-lg`, semibold): active Space / view title.
- **Spacing Rhythm**: Tight intra-group gaps (`4px` / `8px`), clear section separation (`20px` / `24px`), **always more space above a section heading than below it** (`mt-6 mb-2.5`).
- **Control Heights**: Desktop `xs` = `24pt`, `sm` = `28pt`, `md` = `32pt` (default); iOS touch floor `44×44pt`; Android touch floor `48×48dp` with `>= 8dp` gap.

---

## 3. Copy Voice Card (Anti-Slop Microcopy Specification)

Derived from `taste-skill/references/copy-voice.md` so Lian sounds like a precision engineering tool, never like generic AI copy:

```text
Voice:     technical-dry (exact, direct, zero hype)
Pairs:     concrete, not poetic; terse, not rude; plain in errors and confirmations
Person:    imperative verb + object on controls ("Jump to terminal", "Hand off to Codex",
           "Approve migration"); product is named "Lian", never "the platform" or "the solution"
Headings:  always contain a concrete noun ("Blocking decisions", "Delivered today", "Explore Spaces")
           — never clever two-fragment slogans ("Less noise. More signal.")
Empty:     teach the exact next step ("No artifacts yet. Run Claude Code or `lian wrap -- <cmd>`
           to capture your first deliverable.") — never "Nothing here!"
Errors:    state cause + concrete recovery ("Cannot reach liand on 127.0.0.1:47291. Run `lian daemon start`.")
Forbidden: "seamless", "elevate", "calm", "quiet", "effortless", "supercharge", "magical",
           "delightful" as self-praise in user-facing UI labels
Bilingual: en.json & zh-CN.json use natural developer terminology ("交接至 Codex", "跳至终端",
           "对比并采纳", "后台运行中"); keep tool/branch/CLI identifiers untranslated
```

---

## 4. App-Owned UI Layer (`app/src/ui/`) & Dual-Track Iconography

### 4.1 Dual-Track Iconography (`app/src/ui/Icon.tsx` & `ToolIcon.tsx`)
1. **UI Action Icons (`Icon.tsx`)**: One consistent **Lucide SVG** stroke family (`1.75px` stroke, `14pt` in `sm`, `16pt` in `md`, colored from semantic tokens). Required set: `inbox`, `layers`, `compass`, `terminal`, `check`, `x`, `chevron-right`, `chevron-down`, `search`, `command`, `bell`, `bell-off`, `refresh-cw`, `arrow-up-right`, `share-2`, `copy`, `sliders`, `server`, `cloud`, `shield`, `alert-triangle`, `more-horizontal`, `plus`, `play`, `pause`, `eye`, `columns`, `git-branch`, `git-pull-request`, `folder`.
2. **Authentic Full-Color Tool Icons (`ToolIcon.tsx`)**: Third-party agents and developer tools (`claude-code`, `codex`, `orca`, `opencode`, `gemini`, `cursor`, `github`, `docker`, `git`, `vscode`, `ghostty`, `tmux`) render their **real, authentic local SVG brand marks in full color** (`14×14pt` / `16×16pt`), never re-drawn approximations or generic monochrome robot icons.

### 4.2 Complete Component Inventory (`app/src/ui/`)
Every interactive component MUST implement all 7 states: **default, hover, focus-visible, active, disabled, loading (skeleton/inline), error**.

| File (`app/src/ui/`) | Wraps `nsh/base` | Contract Notes |
| :--- | :--- | :--- |
| `Button.tsx` | `Button`, `Link` | `Button`, `IconButton` (requires `accessibilityLabel` + `Tooltip`), `LinkButton` (external URLs only, `cursor-pointer`). Variants: `primary`, `secondary`, `outline`, `ghost`, `danger`. Press scale `0.97` (`0.95` icon). |
| `Tabs.tsx` | `Tabs`, `Tab`, `ToggleGroup` | Segmented controls and tab lists with persistent `selected` fill matching container silhouette. |
| `Select.tsx` | `Select` | Uses Lucide `chevron-down`, shared `popover` surface, matching input horizontal padding. |
| `Menu.tsx` | `Menu`, `ContextMenu`, `MenuItem`, `Submenu` | Shared `popover` surface (`bg-popover border border-border rounded-(--radius) shadow-md p-1`). Powers right-click on every Artifact/Decision card (`Jump to terminal`, `Hand off to ▸`, `Compare`, `Archive`). |
| `Tooltip.tsx` | `Tooltip` | Shows keyboard shortcuts or explains icon-only controls on desktop hover rest; never hides touch-required info. |
| `Overlay.tsx` | `Dialog`, `AlertDialog`, `Sheet`, `Popover` | `Dialog` (`⌘K` Palette, AI Remix); `AlertDialog` (Space `exec` permission grant, destructive confirmation); `Sheet` (narrow-viewport Inspector & Drawers). Esc always closes topmost layer and restores trigger focus. |
| `Toast.tsx` | `Toast` | Bottom-right (Desktop) / bottom-capsule Snackbar (Android/Mobile) with Undo support for reversible Archive/Cull actions. |
| `Field.tsx` | `Input`, `Textarea`, `Switch`, `Checkbox` | `TextField`, `SearchField` (with `⌘K` badge), `SwitchField`, `CheckboxField` (used for Contact Pick & Compare multi-select). |
| `Surface.tsx` | `View` | `ProofCard` (1px hairline border + top Frame Bar, zero nested cards), `EvidenceWell` (subtle `bg-elevated` container inside cards), `Skeleton` (loading placeholder — replaces centered spinners), `EmptyState`, `Kbd`, `Separator`. |
| `StatusBadge.tsx` | `View`, `Text` | `StatusDot` + `StatusBadge` pairing color with icon/text (never color alone). |
| `ContextMeter.tsx` | `View`, `Text` | Thin `4px` segmented bar + tabular `72%` label; neutral below 80%, Safelight Amber at ≥80%, Crimson at ≥92% with inline `"Distill capsule"` trigger. |

---

## 5. Motion Inventory (`app/src/ui/motion.ts`)

Operate-mode discipline (`operate.md` + `nsh-design-guides`): **150–240ms**, exponential ease-out (`cubic-bezier(0.22, 1, 0.36, 1)`), **zero orchestrated page-load choreography**, **zero decorative ambient loops**. Motion conveys state change only.

| State Change | Tool & Tokens | Reduced Motion Behavior |
| :--- | :--- | :--- |
| Button / IconButton hover & press | `transition-colors duration-120 ease-out`; `active:scale-[0.97]` (`0.95` icon) `duration-150` | Instant color change, `scale-100` |
| Artifact card hover | Subtle `bg-elevated` border tighten (`border-strong`) `duration-120`; preview image inside frame zooms `1.02` (`duration-200`, clipped to frame) | Instant border shift, no zoom |
| Contact Pick selection toggle | Checkbox fill + `border-primary bg-primary-soft` (`duration-150`), bottom Compare bar slides up `12pt` (`duration-200`, ease-out) | Instant appear |
| Decision resolved / Artifact archived | `LayoutAnimation` (`200ms`, ease-out) closing the gap cleanly + Toast with Undo | Instant list update |
| Rail collapse / Inspector or Sheet toggle | `LayoutAnimation` (`220ms`) on desktop; native `Sheet` rise on narrow/mobile | Instant show/hide |
| `⌘K` Command Palette / Dialog open | `scale(0.97) translateY(-6pt) opacity(0)` → rest (`160ms`, ease-out); exit `120ms` | Instant open/close |
| Floating HUD morph (Pill ↔ Decision Bar) | `LayoutAnimation` (`200ms`, high-damping, zero bounce) | Instant resize |
| Developing Strip live indicator | Single calm `6px` status dot pulsing opacity `0.45 ↔ 1.0` (`2.4s`, **only** while ≥1 agent is actively running; paused when idle) | Static solid dot |
| Numeric cells, timestamps, Context % | **No motion** (zero jitter on dense data) | Unchanged |

---

## 6. Five-Surface Blueprints & Responsive Architecture

### 6.1 Desktop / Web Studio (`app/src/windows/Dashboard.tsx`)
Hidden native title bar (`titleBar: { style: "hidden", height: 38 }`) spanning both the darkroom rail and illuminated canvas.

```text
┌───────────────────┬──────────────────────────────────────────┬────────────────┐
│ [● ● ●]  Lian 涟  │ PR Visual Review Studio   [Search  ⌘K]   │ [Compare (2)]  │  <- 38pt custom titleBar
├───────────────────┼──────────────────────────────────────────┼────────────────┤
│  Inbox        [1] │ Blocking decisions                       │ INSPECTOR /    │
│  Delivered    [4] │ ┌──────────────────────────────────────┐ │ SHEET (1 max)  │
│                   │ │ [Claude] feat/auth-v2        14s ago │ │                │
│  Spaces           │ │ Run `sqlx migrate` on local db?      │ │ • Verdict      │
│  ● PR Review      │ │  +2 tables, 0 drops · dry-run passed │ │ • LCP Capsule  │
│    Release Day    │ │ [Approve] [Jump to terminal] [Mute]  │ │   [Hand off ▾] │
│    Daily Brief    │ └──────────────────────────────────────┘ │ • Actions      │
│  + New Space      │                                          │ ▸ Process &    │
│                   │ Delivered today                          │   Telemetry    │
│  Explore          │ ┌─────────────────┐ ┌─────────────────┐  │   (folded)     │
│  Explore Spaces   │ │[□][Claude] 4m 62%│ │[☑][Codex] 2m 41%│ │                │
│                   │ │┌───────────────┐│ │┌───────────────┐│  │                │
│ ───────────────── │ ││ Screenshot    ││ ││ +142/-89 diff ││  │                │
│  Nodes · 2 online │ │└───────────────┘│ ││ 14 tests pass ││  │                │
│  Sources · Cloud  │ │HUD layout fixed │ ││Auth token fix ││  │                │
│  Settings         │ │[Open][Hand off▾]│ ││[Pick][Diff]   ││  │                │
│                   │ └─────────────────┘ └─────────────────┘  │                │
│                   ├──────────────────────────────────────────┴────────────────┤
│                   │ ● 3 developing · claude (docs) · codex (bench) · orca  ▸  │  <- 32pt Developing Strip
└───────────────────┴───────────────────────────────────────────────────────────┘
```

**Breakpoints (`minSize: 720 × 480`)**:
- `>= 1040px`: `216px` darkroom rail + fluid 2-column Artifact Lightbox grid + mutually exclusive `320px` right pane (only 1 pane open at a time via unified `activePanel` state).
- `720px – 1039px`: Rail collapses to `52px` icon strip (with tooltips); Lightbox becomes 1–2 fluid columns; Inspector / Sources / Nodes / Cloud open as a `Sheet` overlay — **zero drawer collision**.
- When 2+ Artifact cards are checked (`☑`), a crisp bottom **Contact Compare Bar** replaces the Developing Strip: `2 selected · [Compare side by side] · [Pick winner] · [Archive] · [Clear]`.

### 6.2 Explore Spaces & 10-Second AI Remix (`ExploreView.tsx`)
- Same Contact Lightbox frame grammar: category tabs (`All`, `Coding`, `Ship`, `Research`, `Ops`, `Personal`) + search field + 2-column grid of Space proof cards.
- Each card shows authentic tool icons it observes, 1-line outcome statement, real layout preview thumbnail, explicit **Capability Shield** (`Read-only` emerald vs `Requires exec approval` amber), and **`Remix`** / **`AI Remix`** actions.
- Clicking **`AI Remix`** opens a compact `Dialog` with 1 prompt input + local agent selector → live stage strip (`Stage → Edit via Claude Code → Validate schema → Hot reload`) → **Permission Diff AlertDialog** if any new capability was requested.

### 6.3 Floating HUD (`FloatingHud.tsx`) — 3-State Dynamic Lightbox Pill
`Window kind="panel" level="floating" activate={false} frame="none" backdrop="hud"`
1. **Developing Pill (`148 × 30px`, default when 0 decisions)**: `● 3 developing` (or `● Ready` when idle) — crisp darkroom pill, unobtrusive.
2. **Safelight Decision Strip (`360 × auto`, auto-expands on blocking `Decision` or new `Artifact`)**: solid Safelight Amber leading icon + 1-line question/verdict + inline **`[Primary Action]`** · **`[Jump]`** · **`[Dismiss]`** (zero focus stealing).
3. **Compact Stack (`360 × 320px`, toggled via click or `Ctrl+Alt+L`)**: top decisions + recent artifacts with inline `Jump` and `Dismiss` icon buttons on every row.

### 6.4 Native Mobile Companions (Adaptive iOS HIG & Android Material 3)
Following `impeccable/reference/ios.md` and `android.md` (never shrink the desktop UI onto a phone):
- **iOS (`platform.os === "ios"`)**: Native `TabBar` (`Delivered`, `Inbox` with badge, `Spaces`), collapsing Large Title on top screens, `44×44pt` touch targets, preserved left-edge swipe-back gesture, Dynamic Type text roles, system `Sheet` for Artifact preview & Decision approval, `Haptics.notification` on Approve/Reject.
- **Android (`platform.os === "android"`)**: Material 3 bottom Navigation Bar on phones / Navigation Rail on tablets, predictive system Back gesture respected everywhere, `48×48dp` touch targets (`>= 8dp` spacing), edge-to-edge window/IME insets, actionable Snackbar with Undo for Archive/Dismiss.

### 6.5 Cell-Native TUI (`platform.idiom === "terminal"`)
Dedicated `TerminalDashboard.tsx` engineered for character cells (`80×24` and `120×36+`):
- Top 1-line bar: `Lian 涟 │ [1] Inbox (1) [2] PR Review [3] Release │ 3 developing`
- Dual-pane above 90 cols (single-pane below): left selectable outcome/decision table (`!`/`✓`/`●` · `Title` · `Source` · `Ctx%` · `Age`), right evidence & actions preview.
- Bottom keybar: `j/k Move · Enter Open/Approve · Space Select/Compare · f Focus · h Handoff · / Filter · 1-9 Space · ? Help · q Quit`
- Strictly 16-color + bold/dim/reverse attributes; clean terminal state restoration on exit.

### 6.6 Global Keyboard Map (Desktop & Web)
| Shortcut | Scope | Action |
| :--- | :--- | :--- |
| `Ctrl+Alt+L` / `Cmd+Option+L` | OS Global | Toggle Floating HUD |
| `Ctrl+Alt+N` / `Cmd+Shift+J` | OS Global | **Deep Focus**: jump straight to longest-waiting agent terminal |
| `Mod+K` | App Global | Open Command Palette (search artifacts, spaces, actions, LCP handoff) |
| `1` – `9` | App Global | Switch Inbox / Spaces |
| `j` / `k` or `↑` / `↓` | Canvas | Navigate cards |
| `Space` | Selected | Toggle card in Contact Pick & Compare |
| `Enter` | Selected | Open Artifact / Inspector or run primary action |
| `f` / `h` / `r` | Selected / Global | Focus terminal / LCP Handoff menu / Refresh active Space |
| `Escape` | App Global | Dismiss topmost overlay (`Dialog` → `Sheet` → Compare bar → Selection) |

---

## 7. O(1) Normalized Reactive Store (`app/src/store/daemon.ts`)

1. **Normalized Entity Signals**: `taskSignals = new Map<string, Signal<TaskItem>>()` + `taskOrder = signal<string[]>([])`. Updating a single task's telemetry or summary mutates only its own signal without re-sorting or invalidating sibling cards.
2. **Precomputed Indexes**: `childrenByParent: Computed<Map<string, string[]>>` eliminates O(N²) scans; scalar `waitingCount`, `runningCount`, `artifactCount` ensure `Tray.set()` in `App.tsx` never rebuilds the OS tray unless a count or locale actually changes.
3. **Demand-Mounted Windows & Tiered Subscription**: Wrap `<FloatingHud />` and `<TrayPopup />` content in `<If when={isOpen()}>`; send `WsClientFrame::Subscribe { tier }` (`badge` when only tray/HUD open, `compact` for Lightbox gallery, `detail` only when `Process & Telemetry` is expanded).
4. **Unified Mutually Exclusive Panel State**: Single discriminated signal `activePanel` (`none | inspector | sources | nodes | cloud | settings`) guarantees zero drawer overlap at `720×480`.
5. **Single 10s Relative-Time Clock**: `nowTick = signal(Date.now())` paused when windows are hidden.

---

## 8. Bonus: 10K-Star Product Website / Showcase Spec (`taste-skill` Persuade Mode)

When building Lian's public landing page (`lian.dev` / GitHub Pages showcase in Phase 4), apply `taste-skill` 2.5.1 rules for `page-type: software`, `site-kind: software`:
- **One section per screen** (`1440×900` = 1–2 screens per section, equal left/right `.wrap` edges, zero neighbouring headings peeking in, zero captions under visuals).
- **Hero (`data-enter` once)**: Plain category + buyer headline + 1 hard verified benchmark fact (populated from `scripts/bench.sh`) + 2 actions max (`Install Lian`, `Explore Spaces`) alongside a **live interactive HTML `app-frame`** demonstrating the real **Contact Lightbox** (an incoming Decision card with its real `Approve` / `Jump to terminal` actions and 2 Artifact cards with authentic full-color Claude/Codex/GitHub icons — never a generic blurred dashboard).
- **Word budget**: 60–80 words per screen outside UI mocks; zero slop words (`copy-lint.mjs` 0 FAILs); one authentic limitation stated plainly (e.g. local daemon required for Deep Focus; cloud sync optional).
- **Visual craft**: 1 pulsing hub-and-lanes diagram showing `Claude + Codex + Orca → liand (raw UDS IPC <0.5ms) → Contact Lightbox & LCP Handoff`; real full-color tool icons; verified through `consistency.mjs`, `layout/check.mjs`, `perf.mjs`, and `gate.mjs` (`GATE: PASS` at 1440/1024/820/768/390/320).

---

## 9. Finishing & Review Gates (Mandatory for `[Review]`)

1. **Automated**: `cd app && nsh check && nsh build && nsh test` with zero warnings; zero raw color literals outside `app/theme.json`; zero direct `nsh/base` imports in `windows/` or `widgets/`.
2. **Real Rendered Inspection**: Screenshots inspected in **Light & Dark** at `1120×740` and `720×480` verifying: committed darkroom rail in Light, zero drawer overlap, zero eyebrow kickers, zero nested cards, zero one-sided borders, zero neon halos, authentic full-color tool icons, and readable `>= 4.5:1` contrast.
3. **Contact Pick & Compare + Developing Strip**: With 5 running agents and 1 waiting decision, the 5 running agents stay collapsed in the 32pt Developing Strip while the Decision and Artifact gallery own the viewport; checking 2 cards reveals the Compare bar cleanly.
4. **Motion & Reduced Motion**: Every row in Section 5 verified live; `prefers-reduced-motion` cleanly disables transitions and pulse.
5. **Keyboard & Accessibility**: Complete flow executable via `Tab`, `Mod+K`, `j/k`, `Space`, `Enter`, `Escape` with visible outward `ring`.
6. **TUI & Mobile**: `scripts/tui-smoke.py` passes in `80×24` and `120×36` PTY; Mobile checked against iOS HIG (`44pt`) and Android Material 3 (`48dp`, predictive Back).

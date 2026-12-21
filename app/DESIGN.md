---
name: Lian — Contact Lightbox
description: Outcome-first native workspace with proof frames, blocking decisions and a quiet developing strip.
colors:
  background: "{theme.  background}"
  background-dark: "{theme.  background-dark}"
  sidebar: "{theme.  sidebar}"
  sidebar-dark: "{theme.  sidebar-dark}"
  sidebar-foreground: "{theme.  sidebar-foreground}"
  sidebar-foreground-dark: "{theme.  sidebar-foreground-dark}"
  sidebar-muted: "{theme.  sidebar-muted}"
  sidebar-muted-dark: "{theme.  sidebar-muted-dark}"
  sidebar-hover: "{theme.  sidebar-hover}"
  sidebar-hover-dark: "{theme.  sidebar-hover-dark}"
  sidebar-selected: "{theme.  sidebar-selected}"
  sidebar-selected-dark: "{theme.  sidebar-selected-dark}"
  sidebar-border: "{theme.  sidebar-border}"
  sidebar-border-dark: "{theme.  sidebar-border-dark}"
  card: "{theme.  card}"
  card-dark: "{theme.  card-dark}"
  foreground: "{theme.  foreground}"
  foreground-dark: "{theme.  foreground-dark}"
  foreground-secondary: "{theme.  foreground-secondary}"
  foreground-secondary-dark: "{theme.  foreground-secondary-dark}"
  elevated: "{theme.  elevated}"
  elevated-dark: "{theme.  elevated-dark}"
  popover: "{theme.  popover}"
  popover-dark: "{theme.  popover-dark}"
  muted: "{theme.  muted}"
  muted-dark: "{theme.  muted-dark}"
  muted-foreground: "{theme.  muted-foreground}"
  muted-foreground-dark: "{theme.  muted-foreground-dark}"
  border: "{theme.  border}"
  border-dark: "{theme.  border-dark}"
  border-strong: "{theme.  border-strong}"
  border-strong-dark: "{theme.  border-strong-dark}"
  primary: "{theme.  primary}"
  primary-dark: "{theme.  primary-dark}"
  primary-hover: "{theme.  primary-hover}"
  primary-hover-dark: "{theme.  primary-hover-dark}"
  primary-active: "{theme.  primary-active}"
  primary-active-dark: "{theme.  primary-active-dark}"
  primary-foreground: "{theme.  primary-foreground}"
  primary-foreground-dark: "{theme.  primary-foreground-dark}"
  primary-soft: "{theme.  primary-soft}"
  primary-soft-dark: "{theme.  primary-soft-dark}"
  accent: "{theme.  accent}"
  accent-dark: "{theme.  accent-dark}"
  accent-active: "{theme.  accent-active}"
  accent-active-dark: "{theme.  accent-active-dark}"
  status-waiting: "{theme.  status-waiting}"
  status-waiting-dark: "{theme.  status-waiting-dark}"
  status-waiting-soft: "{theme.  status-waiting-soft}"
  status-waiting-soft-dark: "{theme.  status-waiting-soft-dark}"
  status-running: "{theme.  status-running}"
  status-running-dark: "{theme.  status-running-dark}"
  status-running-soft: "{theme.  status-running-soft}"
  status-running-soft-dark: "{theme.  status-running-soft-dark}"
  status-ok: "{theme.  status-ok}"
  status-ok-dark: "{theme.  status-ok-dark}"
  status-ok-soft: "{theme.  status-ok-soft}"
  status-ok-soft-dark: "{theme.  status-ok-soft-dark}"
  status-failed: "{theme.  status-failed}"
  status-failed-dark: "{theme.  status-failed-dark}"
  status-failed-soft: "{theme.  status-failed-soft}"
  status-failed-soft-dark: "{theme.  status-failed-soft-dark}"
  status-idle: "{theme.  status-idle}"
  status-idle-dark: "{theme.  status-idle-dark}"
  status-idle-soft: "{theme.  status-idle-soft}"
  status-idle-soft-dark: "{theme.  status-idle-soft-dark}"
typography:
  2xs: { fontSize: "0.6875rem" }
  xs: { fontSize: "0.75rem" }
  sm: { fontSize: "0.8125rem" }
  base: { fontSize: "0.875rem" }
  lg: { fontSize: "1.125rem" }
  utility-xs: { fontSize: "12px", lineHeight: 1.3333333333333333 }
  utility-sm: { fontSize: "14px", lineHeight: 1.4285714285714286 }
  utility-base: { fontSize: "16px", lineHeight: 1.5 }
  utility-lg: { fontSize: "18px", lineHeight: 1.5555555555555556 }
  utility-xl: { fontSize: "20px", lineHeight: 1.4 }
rounded:
  radius: "0.375rem"
  radius-lg: "0.5rem"
  radius-full: "9999px"
spacing:
  1: "4px"
  1.5: "6px"
  2: "8px"
  2.5: "10px"
  3: "12px"
  4: "16px"
  5: "20px"
  6: "24px"
components:
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.primary-foreground}"
    rounded: "{rounded.radius}"
    padding: "6px 12px"
  button-primary-hover: { backgroundColor: "{colors.primary-hover}" }
  button-primary-active: { backgroundColor: "{colors.primary-active}" }
  button-secondary:
    backgroundColor: "{colors.muted}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.radius}"
    padding: "6px 12px"
  proof-card:
    backgroundColor: "{colors.card}"
    rounded: "{rounded.radius}"
    padding: "12px"
  evidence-well:
    backgroundColor: "{colors.elevated}"
    rounded: "{rounded.radius}"
    padding: "8px"
  text-field:
    backgroundColor: "{colors.card}"
    textColor: "{colors.foreground}"
    rounded: "{rounded.radius}"
  developing-strip:
    backgroundColor: "{colors.muted}"
    height: "32px"
    padding: "0px 12px"
---

# Design System: Lian — Contact Lightbox

## Overview

**Creative North Star: "Contact Lightbox"**

An Operate workspace: finished artifacts and blocking decisions occupy the canvas; running work stays in a collapsed bottom strip. A darkroom navigation rail anchors both appearances. Proofs use complete hairline frames, inset evidence and explicit actions rather than decorative telemetry.

This records `theme.json`, `src/ui/`, `src/widgets/`, `App.tsx` and `src/windows/`. The earlier native Linux GTK captures at 1120×740 (light, dark, inline compare) and 720×480 (light) predate Wave 3; they verify the incumbent composition, not the new flows. The shipped rail is 216pt. Wave 3 adds Explore, AI Remix, Space navigation and LCP actions; its verification evidence is listed below.

**Key Characteristics:**
- Daylight/obsidian canvas with a charcoal navigation rail.
- One proof frame with unbordered evidence inside.
- Authentic tool marks separated from monochrome action icons.
- Inline Contact Compare and a pinned 32pt Developing Strip.
- Compact native controls, keyboard paths and demand-driven updates.

## Colors

Warm near-white and cool charcoal provide the field; cobalt commits or selects, and status hues describe work. Frontmatter uses light values with explicit `-dark` counterparts; application code selects appearance through semantic tokens, not these documentation suffixes.

### Primary

- **Commit cobalt:** `primary`, with separate hover/active endpoints, `primary-foreground` text and `primary-soft` selection wash. `ring` equals `primary` in both appearances.
- **Safelight waiting:** `status-waiting` and its soft surface for blocking requests and high context usage. It is not a general-purpose brand accent.

### Neutral

- **Canvas / proof / evidence / popup:** `background`, `card`, `elevated`, `popover`. `card-foreground` and `popover-foreground` equal `foreground`.
- **Darkroom rail:** `sidebar`, its foreground/muted text, hover/selected fills and dedicated border; it stays dark in light appearance.
- **Secondary surfaces:** `secondary` equals `muted`; `secondary-foreground` equals `foreground-secondary`. `accent`/`accent-active` are interaction washes, not cobalt; `accent-foreground` equals `foreground`.
- **Frames:** `border` is quiet; `border-strong` reinforces hover/input boundaries. `input` equals `border-strong`.

### Status

Waiting, running, succeeded, failed and idle use their matching foreground/soft pairs. `destructive` equals `status-failed`. Status badges add a shape and localized label; context warnings add an alert triangle and percentage. Brand artwork retains its upstream colors and gradients rather than inheriting status hues.

### Contrast evidence

WCAG relative-luminance ratios calculated from the shipped sRGB hex pairs; values below are rounded, not a blanket accessibility certification. Normal-size text requires 4.5:1; essential non-text boundaries require 3:1.

| Foreground / background | Light | Dark |
| --- | ---: | ---: |
| `foreground` / `background` | 17.78:1 | 17.24:1 |
| `foreground-secondary` / `card` | 9.78:1 | 8.93:1 |
| `muted-foreground` / `card` | 5.94:1 | 5.50:1 |
| `muted-foreground` / `elevated` | 5.34:1 | 5.03:1 |
| `primary-foreground` / `primary` | 6.70:1 | 7.44:1 |
| `primary` / `primary-soft` | 6.08:1 | 6.18:1 |
| `sidebar-foreground` / `sidebar` | 15.13:1 | 14.88:1 |
| `sidebar-muted` / `sidebar` | 6.93:1 | 5.83:1 |
| Waiting / waiting-soft | **4.31:1** | 7.50:1 |
| Running / running-soft | 5.46:1 | 7.35:1 |
| Succeeded / ok-soft | 5.39:1 | 8.02:1 |
| Failed / failed-soft | 5.91:1 | 6.07:1 |
| Idle / idle-soft | 5.15:1 | 5.15:1 |
| `ring` / `background` | 6.41:1 | 7.54:1 |

**Not canonized:** light waiting text fails 4.5:1 on waiting-soft; on the canvas it is 4.490:1 (still below 4.5), and on the captured decision tint `theme.observed-composite` it is 4.41:1. The tint is the observed composite of waiting-soft at 40% over the canvas, not a new token. `border-strong` against `card` is 1.67:1 in both themes: decorative hairlines are not sufficient evidence of compliant input boundaries. No palette repair is included in this documentation update.

## Typography

**UI / Data Fonts:** default native platform UI text; `font-mono` for branches, paths, evidence, elapsed time, costs, percentages and keyboard shortcuts, with `tabular-nums` on measurements. No custom font family, display face, authored line-height or tracking scale is declared in `app/`.

### Hierarchy

- **Theme scale:** `2xs` 11, `xs` 12, `sm` 13, `base` 14, `lg` 18 logical points. `src/ui/typography.ts` resolves rem strings with ×16; controls, fields, badges and overlay headings explicitly use this helper.
- **Canvas hierarchy:** Dashboard/widget titles use `text-base font-semibold` in wide mode and `text-sm font-semibold` in compact mode; summaries use `text-sm`, metadata/evidence `text-xs`. Mobile uses `text-lg` section headings; CloudAuth uses `text-xl` for its app heading.
- **Weights:** regular body; `font-medium` control labels and selected navigation; `font-semibold` questions, titles and section headings.

The theme scale and native utility classes are separate source paths: `text-xs/sm/base/lg/xl` resolve to NSH 0.9 defaults of 12/14/16/18/20pt with 16/20/24/28/28pt line boxes. Those defaults are evidenced by `nsh-core-0.9.0/src/tailwind/theme.rs`, not new app tokens. Do not map widget `text-sm` to the helper's 13pt. The build does not establish a single geometric type ratio or a fixed reading measure.

## Layout

### Desktop density

| Rule | Shipped behavior |
| --- | --- |
| Window | Default 1120×740; minimum 720×480; restored bounds |
| Command header | 38pt high; native drag region excludes controls; side padding at least 16pt and respects title-bar insets |
| Wide threshold | Measured Dashboard width ≥1040pt; fallback to main content bounds/window size |
| Navigation rail | 216pt wide above threshold; 52pt icon rail below it, with accessible names/tooltips |
| Search trigger | 240pt wide above threshold; 180pt below |
| Canvas gutters | Wide: 16pt horizontal / 24pt bottom; compact: 12pt horizontal / 12pt bottom |
| Artifact gallery | Wrapping stretched row; 48% bases with flex-grow and 12pt gaps wide; 100% bases with 8pt gaps compact |
| Workspace panel | 320pt docked right panel wide; right Sheet, 320pt capped at available width, compact |
| Pinned bottom | Developing Strip without picks; CompareBar replaces it whenever picks exist |

Wide Inbox places blocking decisions above delivered proofs and generic Board Tasks. Compact mode reduces title/evidence clamps, card padding to 10pt, decision gaps to 6pt and section separation; it does not shrink the whole UI. At 720×480 the GTK capture shows the collapsed rail, complete decision actions and one full artifact above the pinned strip; further proofs continue in the scroll area. It does not prove that all content fits without scrolling.

**The Outcome First Rule.** Keep blocking decisions and delivered proofs on the canvas; running work belongs in the collapsed strip, with telemetry available on demand.

Spacing follows the existing 4pt utility rhythm with half steps (6/10/14pt). Proof content is 12pt normally and 10pt compact; frame bars have minimum heights 28/24pt and matching 12/10pt horizontal padding. Action rows wrap instead of clipping.

### Five surfaces

- **Dashboard:** shared desktop/local Web/TUI workspace; cloud Web gates it behind restored authentication. Inspector shows verdict/actions first; process telemetry and raw output are explicitly expanded/requested.
- **Floating HUD:** nonactivating, floating, frameless, absent from taskbar. Sizes are 148×30 idle/running, 360×88 blocking decision and 360×320 expanded. Expanded feed bounds decisions/artifacts to three each.
- **Tray popup:** 360×420 frameless popover, closes on blur/Escape; four decisions and four artifacts maximum, followed by running summary and HUD/Dashboard actions.
- **Mobile companion:** safe-area-aware, Inbox/Delivered/Boards navigation; system TabBar normally, vertical app Tabs on Android width ≥768. Native controls grow to minimum 44pt (iOS) / 48dp (Android); panels use a bottom Sheet and Android Back handles panels, compare state and tabs. Mobile currently mounts CompareBar but not ContactComparePanel; desktop inline comparison is not verified parity.
- **TUI:** local Dashboard with a localized keyboard-help line, whole-cell rendering and no desktop tray/HUD or cloud sign-in gate. ASCII/short identifiers replace raster icons; terminal animation is disabled through the preference helper.

CloudAuth is the supporting cloud Web/mobile gate, not a sixth workspace: centered scrollable `max-w-md` card, 24pt padding, 20pt section gaps, native fields, segmented sign-in/create-account mode, expandable project configuration and inline error surface.

## Elevation & Depth

The canvas is structurally flat: ProofCard uses no shadow. EvidenceWell is an unbordered inset tone; separators create hierarchy without a second card frame. Waiting decisions add a complete waiting-colored border and 40% waiting-soft fill; selected proofs use a full primary border and primary-soft fill.

**Shadow Vocabulary:** `shadow-md` on native popovers, menus, tooltips and toasts; `shadow-lg` on Dialog and Sheet. These are NSH utilities, not app-authored CSS box-shadow values. No invented blur/offset values are normative here. Native HUD/popover window backdrops are separate from in-canvas proof elevation.

**The One Frame Rule.** A proof contains EvidenceWell or Separator, never another ProofCard.

## Shapes

Standard controls/proofs/evidence use `radius` (6pt); Dialog, Sheet and HUD use `radius-lg` (8pt). Count capsules/status dots and mobile toasts use full rounding. Frames/separators are one-point hairlines. Icons are 14/16pt; status dots are always 6pt, including the legacy `size` API. Context segments are straight 4pt-high bars, not progress rings.

## Components

### Controls and fields

**Buttons — compact, named commands.** Primary commits; secondary is the bordered neutral default; outline is transparent with a strong border; ghost is transparent; danger uses failed-soft fill and a 40% failed border, with 15%/25% failed hover/active washes. Desktop/TUI xs/sm/md minimum heights are 24/28/32pt with padding 2×8 / 4×10 / 6×12pt. IconButton uses 24/28/32pt squares and requires an accessible name; Tooltip is supplementary. LinkButton opens validated external HTTP(S)/mailto destinations through the system and includes arrow-up-right; sidebar presentation uses dedicated rail tones.

Hover/active states use the variant endpoints; selection uses primary-soft/primary border and primary text. Disabled controls use 45% opacity; loading disables activation and supplies busy state plus a static refresh icon. Errors expose invalid state and failed borders. Focus uses an outward 2pt ring with a 2pt background offset; fields use the same boundary through focus-within.

**Fields — native editing, explicit help.** TextField wraps a native Input in a card-colored input border with 6pt label/help gaps; helper/error descriptions are linked, errors announce politely. SearchField adds a search icon and desktop shortcut; TextareaField is multiline Input with minimum 96pt height. Select has native typeahead/dismissal/presentation, a chevron trigger, primary-soft selected items and static loading skeletons. CheckboxField uses a real 16pt native checkbox; Toggle/SwitchField uses a 44×24pt track, 18pt thumb and 20pt checked travel. Both expose linked helper/error state and enlarge touch targets.

### Navigation and overlays

**Tabs/segments — one joined choice.** Tabs uses a native moving indicator with primary-soft fill and a 25% primary border, within muted padding of 4pt. SegmentedControl uses ToggleGroup, joined outer corners and internal dividers; selected text is primary/medium. Native keyboard behavior is retained.

**Menus/tooltips — supplementary, not hidden essentials.** Menu/ContextMenu use a minimum 160pt popup, 4pt padding and 4pt offset. MenuItem has small control geometry, check indicator, optional action icon/shortcut, disabled/loading/error state. Submenus cascade on desktop and replace the menu level on mobile; they do not expand inline. Tooltip uses 8×4pt padding and optional Kbd.

**Protected focus — native ownership.** Dialog defaults to 420pt width (CommandPalette overrides to 560), 20pt padding, 16pt gaps and Escape/focus-trap/restoration from `nsh/base`. Desktop backdrop is transparent; other targets use sidebar at 40%. Sheet uses 16pt padding, 16pt gaps, native swipe/Escape/focus and a grabber. AlertDialog delegates to the native alert module. Wave 3 AI Remix uses this shared Dialog; its inner enter style is now also gated by reduced motion.

**Feedback — bounded and reversible.** ToastHost displays three toasts and retains at most five slots; defaults to 5s, 8s with action/Undo, or persistent when timeout is null. Desktop is bottom-right, 320pt wide; mobile is bottom-center with 16pt side insets and full rounding. Native stack/swipe/Escape and announcements remain in base; expanding a host pauses the shared expiry clock, which stops when empty or unmounted. UpdateBanner is a wrapping primary-soft top band for download/install-on-quit/restart, release-link, Web reload or informational notice.

### Signature components

**Dual-track iconography — action versus identity.** `Icon.tsx` bundles Lucide ISC SVG geometry on a 24pt viewBox with 1.75pt rounded strokes; actions/status receive semantic tint. `ToolIcon.tsx` bundles authentic Claude Code, Codex, Orca, OpenCode, Gemini, Cursor, GitHub, Docker, Git, VS Code, Ghostty and tmux artwork with source/license comments. Colored logos are untinted; Codex/OpenCode/Cursor/GitHub use white dark variants and Orca gets a dark backing. Unknown tools use the terminal action icon. Images have zero fade duration and no runtime logo download. Decorative marks are hidden from accessibility; names belong to the control or adjacent text. TUI fallbacks are cell-native identifiers, not the desktop icon language.

**DecisionCard — one blocking request.** Waiting frame; source/title/branch/blocking-count/elapsed metadata; question; up to five evidence lines and three explicit options; terminal/inspection actions. Compact mode clamps question to one line and evidence to two. Resolution is guarded while pending; errors become toasts. Without options it exposes terminal, mute and dismiss commands.

**ArtifactCard — evidence before explanation.** Pick checkbox/source/branch/time/context frame; real screenshot, diff, URL/PR, Markdown excerpt, metric snapshot or file evidence; title/summary; Open or Inspect, Pick, terminal and Archive. Screenshot failure has an explicit fallback; previews are contained and clipped. Archive reports partial failures and offers Undo. Legacy badge/compact/detail TaskViews retain the same source/verdict/metrics grammar and linked-session handling.

**Contact Compare — inline, not modal.** Pick two or three delivered proofs; CompareBar appears with count, compare/close, winner, archive and clear actions. ContactComparePanel replaces the canvas with equal flex columns, real ArtifactPreview evidence, metadata, optional context/cost and per-column Pick winner/Inspect. Choosing a winner archives only the other selected contenders, leaves the winner picked and closes compare after success; archive is reversible. Columns do not have a separate narrow-window stacking rule in this build.

**Developing Strip — 32pt closed height.** Muted surface, top hairline, active dot/count and up to three clipped tool/branch identifiers. Its single named control expands rows above it into a scroll area capped at 240pt, with real current tool/context and terminal/inspect actions. Zero work displays Ready and disables expansion.

**ContextMeter — exact, static usage.** Ten fractional segments, minimum 80pt track, 2pt gaps, 4pt height and tabular percentage. Values clamp to 0–100; warning starts at 80%, critical at 92%; Distill appears at ≥85% only when a callback is supplied. Its progressbar has a name, numeric value and contextual description; numbers do not tween.

### Motion and reduced motion

| Interaction | Shipped timing/geometry | Reduced-motion path |
| --- | --- | --- |
| Hover | 120ms color change; utility ease-out | `motion-reduce:transition-none` |
| Press | 150ms; 0.97 button / 0.95 icon scale | No transition; active scale 1 |
| Popup | 150ms opacity/transform; enter scale 0.97, Y −6pt | Duration 0, no hidden transform |
| Dialog content | 160ms keyframes, opacity 0→1, Y −6→0, scale 0.97→1 | Base fade becomes none; inner `createMotion` has no explicit preference guard in app code |
| Developing/Compare | 200ms layout / compare strip Y 12→0 and opacity | Layout skipped; compare immediately visible |
| Workspace/telemetry layout | 220ms NSH easeOut/opacity layout | Configuration skipped |
| Screenshot hover | 200ms scale 1→1.02 | Scale remains 1 |
| Live running dot | Opt-in 2400ms easeInOut opacity 1→0.45→1 | Solid dot; not mounted |
| Toast stack | 200ms enter, 120ms exit; peek 4pt, expanded gap 8pt, scale step 0.03 | Stack durations 0; hidden classes omitted |

Authored control/popup easing is `cubic-bezier(0.22, 1, 0.36, 1)` where supplied; utility/native ease-out/easeInOut are distinct. `instantMotion` remains the legacy 150ms ease-out export. The preference helper treats TUI as reduced motion and otherwise reads reactive NSH `reduceMotion()`.

**The Quiet Telemetry Rule.** Do not animate incoming measurements or loading placeholders; only explicitly active running dots may pulse. Static skeletons replace spinner loops. Native Sheet/tab motion stays owned by base, and its full reduced-motion behavior is not established by static GTK captures.

CommandPalette is demand-mounted: Mod+K, query filtering, arrows/Enter/Escape and nonanimated list scrolling. Dashboard binds j/k navigation, Space picking, Enter inspection, f terminal focus, r refresh and 1–9 navigation with editing guards. Global Ctrl+Alt+L toggles HUD; Ctrl+Alt+N deep-focuses waiting work, with in-app fallback if registration is denied. **Not canonized:** the Dashboard search trigger hardcodes `⌘K` even on Linux, unlike SearchField's platform key label; it is a shortcut-hint defect, not the action-icon language.

## Do's and Don'ts

### Do:
- **Do** resolve appearance through semantic tokens; keep the dark rail and authentic untinted colored tool marks.
- **Do** use one 6pt proof frame, unbordered evidence and explicit named commands.
- **Do** preserve the 1040pt density switch, 52pt compact rail and 32pt collapsed Developing Strip.
- **Do** compare two or three real proofs inline and keep Archive reversible with Undo.
- **Do** keep measurements static, expose keyboard focus and honor reduced motion in authored transitions.

### Don't:
- **Don't** nest ProofCard inside ProofCard or add decorative accent rails/shadows to proofs.
- **Don't** replace real evidence with fabricated charts, decorative meters or animated telemetry.
- **Don't** tint colored tool logos, substitute desktop glyph icons or make essential touch actions tooltip-only.
- **Don't** turn Contact Compare into a modal or claim Mobile/TUI/native-platform parity from Linux Dashboard screenshots.
- **Don't** treat light waiting-text contrast, subtle input borders or the unguarded inner Dialog animation as approved rules for new surfaces.

## Appendix — desktop lifecycle and packaging

Preserved operational notes, separated from the visual system:

- **Explicit quit/reopen:** `Application.setQuitMode("explicit")` keeps the shell alive after the last window closes. Reopen restores/focuses `main` without closing HUD. Second-instance `lian-daemon-url=` handoff reconnects to the selected daemon then opens Dashboard; endpoint scheme and reverse-proxy prefix must be retained. Closing a window is not Quit. On Windows, an external/system close request (`CloseReason::System`, such as graceful `taskkill /PID` without `/F`) is the exception: it calls `Application.quit()` so a headless explicit-quit app does not survive a graceful stop. User close button, shortcut, menu and taskbar closes still only hide the window.
- **Demand:** visible surfaces enable the shared clock and compact WS tier; visible detail views/expanded Inspector telemetry request detail; background/no visible surface uses badge. Closed HUD/tray and palette children are demand-mounted, not permanently active hidden trees.
- **Earlier packaged Linux verification:** recorded real desktop light/dark relaunch tests retained the original process and HUD, including last-window close/reopen. Packaged desktop and renamed TUI hosts connected through an explicit `/hub` prefix without `nsh` on PATH. These are preserved historical checks, not tests rerun for this document.
- **Terminal packaging:** prior NSH 0.9 packaged-host smoke ran from an unrelated working directory against an isolated ephemeral daemon; PTY checks covered Tab/arrow board switching, Enter opening Sources, Escape dismissal, Ctrl+C exit and terminal restoration. Help names Tab, Enter, Escape and Ctrl+C; narrow terminal drawers remain constrained. No desktop HUD/tray/native update prompt is added to the terminal shell.
- **Packager/platform limits:** the earlier Linux package used NSH's official prebuilt-runner fallback after app-specific release-runner build failure and was run successfully. Native Windows/macOS execution, mobile rendering, larger text, RTL and screen-reader speech are not verified by the supplied captures. The incumbent note requires Quit before changing an already-running macOS desktop endpoint; it remains an unverified platform caveat.
- **Repository entry:** `https://github.com/junjiepro/lian` remains available offline, now in the rail: labeled native LinkButton wide, named external-open icon control compact. The former header placement/hover inventory is superseded. Earlier Linux keyboard/external-browser checks are historical evidence only.

**Evidence paths:** `theme.json`; `src/ui/{Surface,Button,Field,TextField,Select,Toggle,Overlay,Toast,Icon,ToolIcon,ContextMeter,StatusBadge,Tabs,Menu,Tooltip}.tsx`, `src/ui/motion.ts`, `src/ui/typography.ts`; `src/widgets/{DecisionCard,ArtifactCard,CompareBar,DevelopingStrip,TaskViews,UpdateBanner}.tsx`; `App.tsx`; `src/windows/{Dashboard,CommandPalette,FloatingHud,TrayPopup,MobileCompanion,CloudAuthScreen}.tsx`; `nsh.json`. Native captures: `/data/tmp/lian-v2-1120-light.png`, `/data/tmp/lian-v2-1120-dark.png`, `/data/tmp/lian-v2-1120-compare.png`, `/data/tmp/lian-v2-720-light.png`. Dominant pixel colors match the shipped theme, including the 40% decision tints `theme.observed-composite` / `theme.observed-composite`.


## V2-P3.3 motion inventory (before implementation)

| State change | Native tool and tokens | Reduced motion / terminal |
| --- | --- | --- |
| TUI row/tab selection and compare count | Whole-cell selected fill, bold text and explicit cursor; no interpolation of dense cells | Immediate, same |
| TUI filter/results, detail and Help | Native Input and inline content replacement; no fractional slide or fade | Immediate, same |
| TUI Command Palette | Shared Dialog with terminal-sized content; existing preference helper disables motion | Immediate |
| Onboarding open/close | Shared Dialog enter with dialog duration/distance/scale; native focus restoration | No enter transform or fade |
| Hook checkbox and action hover/press | Shared CheckboxField / Button control tokens | Instant fill, no press scale |
| Detection/apply loading, errors, completion | Static loading state; server-confirmed status replacement, existing Toast feedback | Immediate, no simulated progress |

Terminal geometry is measured in points and converted to 8×16-point cells, matching the project's NSH 0.9 default. The collection owns scrolling; previews, filter, header and keybar remain separate bands. Smart Setup is restricted to local Desktop/Web and never auto-opens on unknown detection responses.

## Wave 3 motion inventory (before implementation)

| State change | Native tool and tokens | Reduced motion |
| --- | --- | --- |
| Explore category selection | Existing Tabs native selection, control duration | Immediate selection |
| Search/catalog loading | Static ProofCard skeleton; replace on response | Same, no ambient animation |
| Remix request | Button loading state; no invented progress | Same |
| AI Remix open/close | Existing Dialog enter, dialog duration/distance/scale | No enter transform or fade |
| Stage results | Returned stages replace pending text; no simulated completion | Immediate text |
| Permission review | Native AlertDialog with explicit command argv | Native system preference |
| Handoff target selection | Existing Menu popup control motion | No popup transform |
| Space navigation | Existing canvas swap; developing strip keeps layout motion | Immediate swap |
| Capsule created / clipboard result | Existing Toast popup motion | Immediate toast |

Wave 3 uses the same Operate / Contact Lightbox grammar and desktop/web/TUI semantics.

### Wave 3 verification

- Radius, typography, spacing and alignment: inspected in native GTK captures at 1120×740 and 720×480, both light and dark. Two-column / one-column gallery and the narrow AI Remix dialog render without overflow.
- Color: semantic-token and raw-color scans pass for authored files; authentic brand roles are centralized in `theme.json`. The incumbent contrast caveats above remain separate findings.
- States and keyboard: focused tests cover category/search/empty states, cancellation, read-only Remix, explicit exec approval, AI permission retry, native Menu/Select/Dialog actions, clipboard result, capsule metadata, palette commands, context menu and `h`.
- Motion: existing native controls own selection/popups; reduced-motion tests pass, Dialog enter styling is gated, and stage feedback uses returned results rather than timers. Static captures do not prove every hover/press or motion trajectory.
- Environment: native captures use fixture responses from the real daemon's eight-entry catalog. The sandbox lacks the desktop global-shortcut portal, and native-test daemon environment discovery did not reach the isolated endpoint; neither limitation was hidden by app code.
- Captures: `.nsh/wave3-explore-light.png`, `.nsh/wave3-explore-dark.png`, `.nsh/wave3-explore-narrow-light.png`, `.nsh/wave3-explore-narrow-dark.png`, `.nsh/wave3-ai-narrow-light.png`.

## Wave 3 Escape ownership — motion inventory (before repair)

The keyboard path dismisses the Handoff result first, preserving the Inspector and exact proof; the next Escape dismisses the Inspector. Result state remains private to HandoffMenu. No new surface, theme token, animation or SDK behavior is introduced.

| State change | Native tool and tokens | Reduced motion / terminal |
| --- | --- | --- |
| Handoff menu Escape | Existing Menu popup dismissal and trigger focus | Existing popup preference path |
| Handoff result Escape / explicit Close | Existing Dialog fade/content motion; result-scoped Escape binding exists only while mounted; the dismiss event clears the result then returns focus to the same mounted Handoff trigger via its native ref | Existing Dialog preference path, no new motion |
| Inspector Escape after result closes | Existing Sheet dismissal and focus restoration; Dashboard fallback for docked panels | Existing Sheet preference path |

Escape ownership passed on the current source-mapped Linux Desktop in Light and Dark: menu dismissal keeps one modal, result Escape changes 2→1, and the next Escape changes 1→0 while retaining the exact proof. An unfixed current-source Light build reproduced 2→0 before the repair; its failed record is preserved. The repaired bundle maps to 40 current app inputs, both native result-closed screenshots were inspected, and the single result-binding lifecycle regression passed. Evidence: `target/wave3-current-native-escape-20261216-1cea88948030/verification.json`. The trigger-ref repair then passed all seven core keyboard checks in both appearances on bundle `76a2fa02cb964df726874f9820a3e69931e7b12d47b32b7b1766801bf500a934`: native Tab/Return setup, menu/result/panel focus restoration and reopening without driver refocus. Both Handoff and Inspect focus rings were inspected in the native PNGs. Evidence: `target/wave3-current-native-focus-20261216-7f52a98546f4/verification.json`. That combined invocation still exited 1 when a background 700ms privacy-timer visible-search error was thrown after a passed synchronous final Dark `verify-scene`; its failed status is preserved, not a complete Golden pass. The 2026-12-17 read-only isolation used one startup-theme-unmodified fixture, no UI input or screenshots, and passed four timer checks plus the synchronous final check without reproducing the refusal. It does not certify Dark causality or finishing. See `docs/verification/wave3-linux-20261217/README.md`. Public AT-SPI Component focus remained unavailable (GLib code 1) and was not used for keyboard proof. Full motion/reduced-motion, complete finishing and other platforms remain unverified; historical frozen UI captures do not certify this repair.

# Lian UI design

## Desktop reopen and daemon routing

The desktop shell remains alive until an explicit Quit, even when its last window
closes. A native relaunch restores and focuses Dashboard without disturbing the
HUD. Native desktop and terminal startup use the daemon endpoint selected by the
CLI, preserving its HTTP/HTTPS scheme and path prefix. No layout, theme token,
control, sound or animation is added.

### Motion inventory

| Change | Tool and tokens | Reduced motion |
| --- | --- | --- |
| Dashboard closes while the tray remains | Existing controlled Window closes; `Application.setQuitMode("explicit")` keeps the app root alive | Unchanged |
| A native relaunch asks to reopen | `Application.on("reopen")`, existing Dashboard visibility and native `WindowRef.focus()`; platform restore/focus, no added transition | Unchanged |
| A later Windows/Linux launch selects another daemon | Validated endpoint handoff, existing incremental WebSocket/store bindings; no new polling | Unchanged |

### Verification

`nsh check`, `nsh build` and all seven headless app tests passed. A real Linux
packaged desktop was inspected in light and dark appearance with isolated live
daemon data. Ordinary window-manager close followed by CLI relaunch restored
Dashboard in the original process with the HUD still open; the dark run also
verified closing the last window and reopening it without restarting the app.
The packaged native host and renamed TUI host connected through an explicit
`/hub` reverse-proxy prefix without `nsh` on PATH; the real PTY run verified
keyboard navigation, panel dismissal, clean exit and terminal restoration.

| Finishing group | Result for desktop reopen and routing |
| --- | --- |
| Radius, surfaces and color | Passed in light and dark: existing semantic surfaces and tokens retained; no new styling |
| Typography, spacing and alignment | Passed on the reopened Dashboard: existing header and task cards preserved; no geometry change |
| Hover, pressed, focus and states | Existing HUD control activated in the real app; native relaunch restored/focused Dashboard and retained the HUD; no new control or interaction style |
| Motion and sound | Native close/reopen exercised; endpoint-prefix routing observed at the real WebSocket boundary; no transition, sound or polling added |
| UI layer and accessibility | Existing semantic controls retained; real window-manager keyboard close and TUI navigation checked; screen-reader speech not checked |
| Platforms and limitations | Linux native light/dark and packaged TUI checked; Windows/macOS native execution unavailable here; changing an already-running macOS desktop's endpoint requires Quit first |

Design review: the change restores the existing desktop lifecycle and the CLI's
selected local endpoint without adding UI surface or changing target density.
The Linux packager used NSH's official prebuilt-runner fallback after reporting
that the app-specific release runner did not build; the resulting package was
run successfully. Native Windows/macOS behavior still needs platform execution.

## Packaged terminal shell

The terminal target monitors the same local daemon and boards without desktop
windows, tray integration or a cloud sign-in gate. It keeps the existing Dashboard
and app-owned keyboard-accessible controls; a persistent, localized top help line names
Tab, Enter, Escape and Ctrl+C. Floating-HUD controls are desktop-only. The shell
adds no pointer-only action, icon, overlay, animation or sound.

### Motion inventory

| Change | Tool and tokens | Reduced motion |
| --- | --- | --- |
| Terminal shell starts or resizes | Native cell layout; help line uses whole-cell horizontal padding and no radius/shadow | Unchanged |
| Escape closes open local panels or task inspection | Component-owned `keymap.bind("escape")`; immediate cell update, native focused controls retain their Escape handling | Unchanged |
| Keyboard focus and activation | Existing `ui` controls and terminal focus/selection rendering; immediate cell feedback | Unchanged |
| Board/task updates and drawer navigation | Existing Dashboard/store bindings and controls, no new polling or transitions | Existing reduced-motion behavior |
| Exit with Ctrl+C | Terminal host restores the terminal; no exit animation | Unchanged |

### Verification

The NSH v0.9.0 packaged host was run from an unrelated working directory without
`nsh` on PATH, against an isolated daemon on an ephemeral port. The real PTY smoke
verified a unique emitted task, Tab/arrow board switching, Enter opening Sources,
Escape closing it, Ctrl+C exit and terminal-setting restoration. A real terminal
window was also inspected and driven by keyboard in dark appearance.

| Finishing group | Result for the terminal shell |
| --- | --- |
| Radius, surfaces and color | Passed in the dark terminal: token-based help text and separator, no new radius/shadow; existing Dashboard maps to cells |
| Typography, spacing and alignment | Passed: readable localized key labels, whole-cell help padding, header wraps in the inspected narrow terminal |
| Hover, pressed, focus and states | No pointer control added; visible keyboard focus, board selection and panel opening inspected; full-screen PTY verified panel dismissal |
| Motion and sound | Every inventory line exercised; cell updates/exit are immediate, existing controls retained; no sound or animation added |
| UI layer and accessibility | Existing semantic controls reused; keyboard paths verified; screen-reader speech not checked |
| Platforms and appearances | Linux real TUI checked; light appearance and native Windows/macOS terminals not visually checked; Desktop/Web/mobile headless compatibility tests passed |

Design review: the shell is local-first, keeps task/board semantics, has no desktop
tray/HUD or native update prompt, and advertises only supported terminal keys. The
existing Dashboard's dense drawers remain constrained in very narrow terminals;
this change does not redesign their geometry. Desktop/Web/mobile geometry is unchanged.

## Repository entry

The Dashboard's command header includes a quiet, labeled GitHub entry for the
project repository, `https://github.com/junjiepro/lian`. It uses the app-owned
`LinkButton` in `src/ui/Button.tsx`: the existing small ghost-button geometry
and semantic colors, with NSH's native Link behavior. It stays available when
the daemon is offline. Header actions wrap at narrow window widths.

Desktop, Web and TUI share this Dashboard entry. Native mobile companion screens
are unchanged. Tab focuses the link; Enter or Space opens it outside the app.
The visible GitHub label supplies its accessible name; keyboard focus uses `ring`.

### Motion inventory

This inventory covers the added repository entry, not unrelated Dashboard states.

| Change | Tool and tokens | Reduced motion |
| --- | --- | --- |
| Pointer enters or leaves GitHub | `transition-colors`, `instantMotion`, `ease-out`; transparent to `accent/70` | Instant color change |
| GitHub pressed or released | Same transition; deepen the wash to `accent`, without moving adjacent controls | Instant color change |
| Keyboard focus | Immediate `ring` focus indicator, no animation | Unchanged |
| Link opens | Native external navigation; no in-app success message or animation | Unchanged |
| Header wraps at a narrow width | Native layout; no resize animation | Unchanged |
| Glyph, label, selection, content, overlay, drag, loading or live changes | None added by this entry | Unchanged |

`instantMotion` is defined centrally in `src/ui/motion.ts`: 150ms, ease-out,
with transitions disabled for reduced motion in both appearances.

### Verification

`nsh check`, `nsh build` (no warnings), and all five `App.test.tsx` smoke tests
pass. The Linux app was driven with live daemon data, including a 720 × 480
window, and its screenshots were inspected in light and dark.

| Finishing group | Result for the repository entry |
| --- | --- |
| Radius | Passed: existing `radius` token, no new silhouette |
| Typography | Passed: existing `text-sm` label, no icon-only ambiguity |
| Spacing and gaps | Passed: existing small-button padding and header gap |
| Alignment | Passed: centered label; action rows wrap without clipping GitHub |
| Color and surfaces | Passed in light and dark: semantic foreground, accent and ring |
| Hover | Passed: quiet wash and native destination hint |
| Pressed | Passed: deeper wash, unchanged layout |
| UI layer and component standards | Passed: app-owned wrapper over native Link |
| Other states | Passed: visible keyboard focus ring in both appearances |
| Motion and sound | Hover/press endpoints checked in the live app; reduced-motion opening exercised headlessly; native reduced-motion timing not checked; no sound added |
| Accessibility and keyboard | Link role/name checked in the accessibility tree; Tab and Enter verified on Linux, including a real browser opening the repository; screen-reader speech not checked |
| Platforms and content constraints | Linux visually checked; Windows and Web link opening checked headlessly; native Windows, Web and TUI, larger text and RTL not checked |

Design review: this is a secondary external resource, not a primary task action;
its label, native link semantics and destination agree, and the entry remains
available without daemon connectivity. Unchanged surfaces are outside this review.

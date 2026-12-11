# Lian UI design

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

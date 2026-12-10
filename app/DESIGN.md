# Lian UI design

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

# Lian V3 Wave 3 — Local Readiness & Execution Handoff

> **Prepared**: 2026-12-15, after source commit `4ecbfae`.
> **Release target**: `v0.1.1 / build 2`; do not bump metadata between Waves.
> **Status**: preparation baseline; W3.0 contracts are now frozen in [`v3-wave3-spec.md`](v3-wave3-spec.md). Local W3.1/W3.2 implementation is in progress, not release approval. W3.3 is excluded from this execution.
> **Roles**: `[Lead]` locks contracts/design and reviews; `[Impl]` executes the scoped tasks below; `[Review]` verifies actual binaries/apps and reports limits.
> **Authorization**: local preparation only. No installation into the real user environment, remote CI, Git tag/push, signing, publishing, package-registry PR, video upload or partner outreach is authorized by this document.

## 1. Accepted local baseline and carry-forward debt

- Wave 2 implementation and the user-approved full ordinary Hook **warm median <0.7 ms** gate are committed in `4ecbfae`; the target was later relaxed to **<0.80 ms** and then **<1.00 ms** by user approval on 2026-12-22. Raw UDS IPC remains a separate **<0.5 ms** median gate. Neither metric represents cold-start or cross-platform acceptance.
- One updated 60-second Linux x86_64 benchmark passes **9/9**: full CLI **0.46 ms median / 0.55 ms p95**; raw UDS **0.043 / 0.056 ms**; daemon RSS **9,772 KiB (9.54 MiB)**; zero observed DB/WAL file-metadata changes and WS application messages. Timing variation on unchanged binaries is not an optimization claim.
- Rust all-target check passes; earlier **73 Rust / 19 app tests** are prior executions. Fresh Linux Desktop/TUI/Web and combined/headless archives, exact Rust identities, actual archive TUI at 80×24/120×36, native Receipt readback and fresh Chromium interaction passed within their recorded scopes.
- `liand` is **6,286,600 B** (only **4,856 B** below its limit); `lian` is **3,628,976 B** (**41,040 B** below its limit). Preserve zero new Cargo crates, size/RSS budgets, ordinary pre-Tokio no-wait Hooks and zero-idle-write/message gates during Wave 3.
- **Unverified (未验证), carried forward**: Windows/WSL2, GNOME/KDE Wayland and macOS native focus; native reduced-motion, automatic Menu trigger-focus restoration, real screen reader and desktop-portal shortcuts; full UI finishing/platform parity. Web reduced-motion evidence covers Menu entrance only, not native Desktop or toast behavior.

Source evidence: [benchmark journal](benchmarks.md), [compact verification records](verification/wave2-linux-20261215/README.md). Generated archives/media remain local under ignored `dist/wave2-local-20261215/`. Wave 2 remains open; preparation and independently testable local Wave 3 work may proceed without claiming full release acceptance.

## 2. Existing capability versus missing delivery

| Area | Existing | Still missing / not established |
| :--- | :--- | :--- |
| Release assets | Assembly/checksum/safe-inventory/runtime-smoke paths for the declared platform matrix; distinct combined/headless/native feeds | Fresh full release inventory is not available locally: this Wave verified Linux x86_64 only; required foreign/native/mobile artifacts and runtime acceptance remain unverified. |
| Installation | Release/source installers, complete resource copies, explicit hooks/autostart, Windows User PATH | POSIX persistent PATH, installation ownership, reversible launchers/hooks and product-level uninstall. `lian daemon uninstall` removes a service, not the product. |
| Package managers | Homebrew/Scoop/Winget/AUR templates and release-job rendering; cargo-binstall metadata; existing Nix source route | Independent offline renderer, AUR `.SRCINFO`, registry metadata/ownership and verified public channel installation. Templates are not publication evidence. |
| Agent integration | Ordinary Hooks, bounded native permissions, OpenCode ingest, stdio MCP and Receipt backend | User-facing Claude Code Inbox/OpenCode plugin packages and verified current host schemas/load/unload. `tooling/iteration/` is a separate developer plugin, not this deliverable. |
| Showcase | Actual app/archive interaction and bounded local recording evidence; READMEs now show the amended-gate measurements | A readable real Golden 20s Light/Dark demo and first-screen distribution/preview layout. |
| Partner launch | Roadmap goals | Consent/cohort/retention protocol, authorized recruitment and actual results. No participants or retention results are claimed. |

## 3. Lead contract checkpoint — W3.0

**Targets**: `docs/architecture.md` §10, `docs/v2-architecture.md` §2.4, `docs/agent-install.md`, this handoff; inspect the existing `crates/lian-cli/src/{upgrade,service}.rs` and installer contracts before changing behavior.

Before lifecycle/plugin implementation, `[Lead]` must make the following contracts explicit:

1. **Signing/documentation drift**: `docs/architecture.md:380,412` and `docs/agent-install.md:308` still describe CLI manifest signing as optional; the implemented V2 upgrader defaults to pinned Ed25519 verification. Reconcile the docs with the implementation without weakening verification. Treat native NSH `latest.json` signing as its own contract, not an automatic copy of the daemon policy.
2. **Package and update ownership**: shell installers use **combined** assets; current package-manager templates use **headless** assets; native NSH `latest.json` consumes **native-only** assets. Keep native-only feeds, separate Desktop/TUI resource trees and explicit manager ownership. Do not make a package-managed install self-delete/self-upgrade or silently acquire GUI bundles.
3. **Installation ownership receipt**: choose a bounded, versioned local record of actual installed roots/files, origin/manager, exact PATH/launcher/service changes and owned Hook argv. It is not a new daemon RPC/SQLite schema. Unknown, changed or second-installation files must not be treated as owned.
4. **Proposed CLI contract**: `lian uninstall --dry-run --json` previews with zero writes; default uninstall preserves user DB, Spaces, capsules, credentials and shared NSH configuration. Any data purge is a separate explicit choice. The command does not exist in the baseline; it must not be documented as currently available.
5. **Host plugin contract**: pin supported Claude Code/OpenCode host versions and verify their actual local/vendor schemas before authoring adapters. Define direct-setup/plugin coexistence, permission ownership and custom data-dir propagation. Do not guess APIs or allow a second native permission waiter through duplicate registration.

**Checkpoint acceptance**: document these decisions and their source of truth, list new CLI/config fields as proposed contracts, and leave the existing workspace check and security behavior unchanged. External permissions cannot be granted by a Lead/subagent recommendation.

## 4. File-level implementation handoff

Acceptance commands below are for the completed implementation tasks; proposed commands/subcommands are not available yet. Use real local archives/binaries and owned private fixtures, not broad mock suites.

### W3.1A — Reversible install, persistent PATH and safe uninstall `[Impl]`

**Targets**: `scripts/install.sh`, `scripts/install.ps1`, `crates/lian-cli/src/{main,service,upgrade}.rs`, proposed `crates/lian-cli/src/uninstall.rs`, `docs/agent-install.md`.

**Contract**:
- Implement the approved ownership receipt. Persistent PATH uses an exact owned marker/entry, is idempotent and can be reverted without overwriting unrelated shell/profile changes.
- Create a native launcher only when a complete Desktop bundle exists; pass the selected CLI/data-dir correctly. Headless must not create a dead GUI shortcut.
- Remove only verified owned files/entries and exact owned Hook command/argv. Keep other hooks, later user edits and second Lian installations. Never restore an entire old agent config over current user data.
- Inspect targets before removal; reject escaping symlinks, unexpected roots and changed/unowned contents. Do not recursively erase generic user directories.
- Stop only the verified owned local daemon/service, gracefully; do not signal a stale PID or force-kill an unrelated process. Hook setup, autostart, cloud login and data purge remain explicit choices.
- Package-managed/immutable-store installations defer removal and upgrades to their manager.

**Minimal local acceptance**:
- `cargo check --workspace --all-targets`; release CLI remains below 3.5 MiB.
- Extend existing `scripts/launch-smoke.mjs` / `scripts/installer-smoke.ps1` fixtures as appropriate: checksum-verified local archive, private HOME/bin/data/profile, repeat install, fresh-shell PATH, launcher inventory, proposed uninstall dry-run then removal.
- Verify no dry-run writes, no duplicate PATH/launcher, retained user Space/DB/unrelated config/second copy, exact Hook rollback and owned daemon shutdown. Download stubs may replace network only; runtime/file behavior uses real binaries.
- **Unverified until a matching disposable Windows environment is authorized**: registry PATH, shortcuts, Task Scheduler/service ownership and Windows executable removal. Do not test against the real user's profiles/services.

### W3.1B — Offline package rendering and package-share discovery `[Impl]`

**Targets**: `scripts/assemble-release.mjs`, `.github/workflows/{release,ci}.yml`, `packaging/homebrew/lian.rb`, `packaging/scoop/lian.json`, `packaging/winget/junjiepro.Lian.yaml`, `packaging/aur/PKGBUILD`, `crates/{lian-cli,lian-core}/Cargo.toml`, `crates/liand/src/{plugins,spaces}.rs`, `crates/lian-cli/src/service.rs`.

**Contract**:
- Extract the release-job renderer into a separately runnable offline assembly subcommand. Render versions, headless URLs/layout, checksums, three Winget manifests and AUR `.SRCINFO`; fail on missing/wrong checksums or unresolved placeholders.
- Use actual host archive/hash for host verification; foreign fixture manifests are syntax/inventory evidence only. Preserve the declared six-target combined/headless matrix and workflow-specific native/mobile mapping.
- Add required crate publication metadata, including a version for the CLI's local `lian-core` dependency, without publishing. Plan **core → CLI** publication order. `cargo-binstall` installs only `lian`, not `liand` or UI.
- Make plugin/eight-Space discovery work from arbitrary CWD for package-share layouts. Existing `LIAN_BUILTIN_PLUGINS_DIR` / `LIAN_BUILTIN_SPACES_DIR` must survive service launch as needed; current service propagation covers Spaces, not Plugins. Preserve user remixes.
- Keep Nix's existing source-build route; do not expand package scope merely to unify names.

**Minimal local acceptance**:
- Run the extracted renderer against real local headless assets/sidecars; assert versions, hashes, URLs and unpack roots, and failure on a missing checksum.
- From an unrelated private CWD, run real daemon/CLI against staged share assets and confirm plugins plus eight starter Spaces, not just `--version`. Inspect generated service config offline; actual global service installation is not a preparation check.
- Run Cargo metadata/package inventory checks offline where possible; registry resolution, crate-name availability, published binstall behavior and Winget portable asset retention remain unverified.

### W3.2A — Thin embedded Claude Code / OpenCode plugins `[Lead + Impl]`

**Proposed targets**: `tooling/lian-inbox/.claude-plugin/plugin.json`, `tooling/lian-inbox/hooks/hooks.json`, `tooling/lian-inbox/.mcp.json`, `tooling/opencode-lian/package.json`, `tooling/opencode-lian/src/index.ts`. Backend changes, only if necessary: `crates/liand/src/collectors/{opencode,passive}.rs`.

**Contract**:
- Use verified host schemas and the installed CLI/Hook/MCP/Receipt APIs. No model SDK, prompt injection, automatic daemon download, token-bearing plugin config or default cloud upload.
- Ordinary Hooks invoke the existing no-wait path directly, without a new per-Hook Node/Python startup wrapper. Native permission waits remain separate, bounded and fail-open offline; never automatically approve a permission or process stop.
- Respect custom data-dir and direct `lian setup` ownership. Deduplicate event/permission registration rather than relying on accidental collector replay behavior.

**Minimal local acceptance**:
- An offline host-event fixture reaches a real private daemon through the adapter and creates one correct session/proof/Receipt; daemon-offline callbacks exit safely; enable/disable/uninstall leaves unrelated host config intact.
- Actual supported-host loading and unloading are separate mandatory checks when the host/runtime is available. JSON/TypeScript validity and fixtures do not prove host compatibility. Host schema/version verification is still pending; do not install a guessed SDK.

### W3.2B — Native scenario screenshots in both READMEs `[Lead + Impl]`

**Targets**: `README.md`, `README.zh-CN.md`, `docs/media/wave3/`, plus concise scope updates here and in `docs/roadmap.md` / `docs/v3-wave3-spec.md`. No production demo mode or new screenshot driver is required.

**2026-12-17 user-approved amendment and clarification**: show actual project UI scenarios directly in the READMEs. The **complete interaction-chain demo is deferred to the video implementation**, not a current screenshot acceptance gate.

**Contract**:
- Use real native UI screenshots for Waiting decision, Delivered Artifact, Inspector and prepared no-launch LCP result, in Light/Dark. Clearly label synthetic task/proof inputs and real sandbox Docker/sysinfo readings.
- Reuse suitable reviewed native PNG captures; verify actual pixels/captions, legibility/privacy/appearance and source hashes, recording explicit opaque alias/path masks. Individual screenshot review does not turn a failed source run into a full Golden pass.
- Embed the images directly in both READMEs; preserve installation recommendations, benchmark evidence and unpublished-manager caveats. Keep source/mask notes compact. Do not claim a Receipt-feedback screenshot when the pixels do not show it.
- Current material acceptance needs neither a full interaction run, a new image driver, `ffmpeg`/`ffprobe`, a recorder nor 20s/60fps checks. Preserve existing experimental driver repairs without expanding or running them for this task. No tool installation, broad test scaffolding or benchmark rerun.

**Minimal local acceptance**: inspect the final screenshots; verify their bytes/SHA-256/dimensions/source pins and README image references; run `git diff --check`. Keep full finishing, motion/reduced-motion, screen reader, other platforms and full release acceptance separate. No upload/hosting/signing/publication or commit is implied.

**Later complete-demo/video extension — deferred**: implement and verify Waiting → Jump (blocker preserved) → Artifact → grounded Handoff/redacted Receipt as a complete video slice. Before separately authorized recording, address joined in-flight privacy monitoring and finite poll provenance without relaxing ownership/admission or time bounds; then inspect real Light/Dark motion/frames/redaction, approximately20s duration and encoded60fps (not UI-render performance). Existing experimental scripts/recordings do not certify this future slice.

### W3.3 — Consent-based partner protocol and launch checklist `[Lead]`

**Targets**: this handoff, `docs/roadmap.md`, existing `docs/v3-strategy.md`.

**Preparation deliverable**:
- Define a target **20-person** multi-Agent cohort, Windows/Linux-first sampling and optional SSH/macOS extensions; this is a recruitment target, not current participation.
- Define activation as a real received event plus a first proof, not install/configuration alone. Lock the Day-7 window, meaningful-use definition and denominator before recruitment. If denominator is 20, **>40% requires at least 9 retained participants**; never exclude unsuccessful users to improve the figure.
- Default to opt-in manual feedback and reviewed redacted evidence, with withdrawal instructions and no new background analytics/telemetry.
- Prepare owner/material/permission/rollback lists for HN/X/Reddit/V2EX/B站 and each distribution channel. No contacting, posting or manufactured results in this phase.

**Acceptance**: review a written protocol with no claimed participants/results, clear consent/data boundaries, metrics definitions and authorization gates. Actual recruitment, Day-7 outcomes and publicity remain unverified.

## 5. External readiness gates — not exercised locally

| Gate | Current status |
| :--- | :--- |
| Native Windows/WSL2/Wayland/macOS and full UI acceptance | **Unverified**; carry forward Wave 2 limits. Shared-core compile/inventory is not runtime evidence. |
| Full release artifact matrix | **Unverified**; current-source local archive acceptance covers Linux x86_64, not all required Rust/native/mobile targets. |
| Tap/bucket/Winget/AUR/crates.io names, ownership and channel installation | **Unverified**; checked-in templates do not prove public availability. No registry PR/upload performed. |
| Signing environment matching the pinned daemon key; native signing/notarization/store trust | **Unverified**; never paste or log signing secrets. No key generation/signing was performed. |
| Real supported Claude Code/OpenCode plugin schemas/load/unload | **Unverified**; local fixture acceptance does not substitute for host acceptance. |
| Native scenario screenshots / deferred complete demo + video / hosting | **Screenshots-only current scope since 2026-12-17**; reviewed local images go directly in both READMEs. Complete interaction/video (including 20s/60fps) is deferred, not a current screenshot gate; hosting remains separately authorized/unverified. No upload. |
| Partner cohort/retention/public launch | **Unverified**; no recruitment, outreach or results. |

Pushing a version tag or invoking publishing workflows can trigger Release and Cloud Web/Supabase deployment. A tag/manual workflow is not a harmless dry-run. These actions, registry submissions, signing, external CI and host-level installations require the user's separate authorization; another agent's recommendation is not approval.

## 6. Recommended next local task

Start with **W3.0 contract reconciliation**, then **W3.1A reversible lifecycle**, **W3.1B offline renderer/share discovery**, **W3.2A verified-host thin adapters**, and **W3.2B scenario screenshots**. Foreign-platform acceptance and user-authorized distribution precede partner/public launch. Keep every implementation slice runnable, gate the real release binaries, and avoid new broad test scaffolding or dependency growth.

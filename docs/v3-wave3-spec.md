# Lian V3 Wave 3 — Local Delivery Contract

> **W3.0 frozen**: 2026-12-15, baseline `6d7fe92`, release `0.1.1 / build 2`.
> **Scope**: implement W3.1A → W3.1B → W3.2A → W3.2B locally. **W3.3 is excluded**.
> This contract authorizes implementation and owned local acceptance, not publication, signing, remote CI, real-profile/service installation or tool installation. Availability and verification are recorded separately in the roadmap and installation guide.
> **CI follow-up — 2026-12-17:** [Workflow audit and local verification](workflow-audit-2026-12-17.md) records source pinning, artifact-only publication boundaries, producer digests, Windows receipt spelling, iOS numeric-version mapping, and explicit foreign-platform verification gaps.

## 1. Unchanged microkernel and trust gates

- No new Cargo crates; release `liand < 6,291,456 B`, `lian < 3,670,016 B`, daemon idle RSS `<10 MiB`.
- **GNU build reconciliation — 2026-12-15:** default Linux GNU release builds may losslessly pack relative ELF relocations with `DT_RELR`. All code, PIE/RELRO, signature/ownership checks and the existing release optimization profile remain intact. This explicitly raises the default GNU release loader requirement to **glibc 2.36+**; Windows/macOS and debug builds are unchanged. `LIAN_PACK_RELOCATIONS=0` permits an unpacked source build for older GNU environments, without claiming the same size acceptance. Older native runtime remains unverified/unsupported for packed binaries; no publication is authorized.
- Ordinary synchronous pre-Tokio/no-wait Hook warm median `<1.00 ms` (user-approved amendment, 2026-12-22; previously `<0.80 ms`); separately measured raw UDS median `<0.5 ms`. Do not change samples, warmup, settle or idle gates to hide regressions.
- Over the existing 60-second idle window: zero observed DB/WAL file-metadata changes and zero WS application messages. These are measured proxies, not syscall tracing or a guarantee about all system traffic.
- No new daemon RPC/SQLite schema for installation ownership; no background ownership polling or idle receipt writes.
- `lian upgrade` requires the pinned Ed25519 manifest signature by default. Preserve explicit fork key overrides and the explicit development-only `--allow-unsigned` opt-in. Initial shell installation verifies archive SHA-256 sidecars; do not describe that alone as pinned-signature authentication.
- Combined shell-install archives, headless manager archives and native-only NSH update feeds remain distinct. Native signing has its own configured trust contract and does not inherit the daemon key.

## 2. Per-installation ownership

Use a private, versioned **`lian.install/v1`** receipt beside the installed CLI, not a global singleton in shared daemon data. The installer records only files/entries it actually installed. It must not adopt every file found under an existing generic directory.

- Bounds: at most **512 KiB**, **4,096 file entries**, and **2,048 bytes per path**. Reject malformed/oversized receipts before mutation.
- Record an installation ID, canonical binary/data roots, origin, exact regular-file paths relative to declared roots, sizes and SHA-256 digests. Preserve the existing installation ID and owned changes on a repeat install.
- Record exact owned profile blocks/Windows PATH entries, launcher changes, Hook nodes/argv and optional service identity. Do not store credentials, tokens, transcripts, complete user configs or an old whole-config backup.
- **Windows receipt reconciliation — 2026-12-17:** canonical binary/data roots retain native extended-path identity. The optional `windows.path_entry` and `windows.data_written` fields record the exact safe ordinary spelling written to User PATH / `LIAN_DATA_DIR`, alongside existing `path_added` / `data_previous`. Validation binds these spellings to the same native roots; removal restores only still-matching owned values. Old receipts remain readable and remove only their recorded canonical spelling, never both aliases.
- Use owner-only file access (Unix `0600` and private parent where appropriate; a clean Windows counterpart). Write receipts only during explicit install/setup/upgrade/uninstall operations.
- Existing unowned/changed destination files require inspection before replacement as well as before removal. Keep user remixes and unrelated plugin/config files; do not recursively replace an unverified old UI tree.
- A hidden CLI registration command may centralize checked per-file copying and receipt validation/hashing for POSIX and PowerShell installers. Its input is a bounded explicit installation manifest, not an arbitrary recursive ownership claim. Final flags are documented with the implementation.
- A small private shared-data reference registry may retain assets still referenced by another validated per-bin receipt. Bound its count/bytes and update it only during explicit lifecycle operations. Stale/unknown references cause conservative retention, never additional deletion authority; do not add a global daemon singleton or polling.

Package-manager origin is refusal evidence, not deletion authority. A bounded `.lian-manager` marker beside the real CLI or under its prefix's `share/lian/`, a declared manager environment hint, and known immutable/package-store paths may identify Homebrew/Scoop/Winget/AUR/Nix ownership. Unknown markers must not enable mutation. Templates must create/propagate applicable origin evidence without changing the existing package scope.

## 3. Reversible lifecycle

### `lian uninstall --dry-run --json`

- Dispatch synchronously **before** stale-binary cleanup, Tokio/client initialization or daemon discovery that creates files. Preview performs zero writes, including no deletion of adjacent `.old` files.
- Read the current executable installation's validated receipt. Its recorded data root is authoritative; a conflicting explicit data-dir or remote endpoint must not select a different installation.
- Return a bounded structured plan distinguishing removable, retained, blocked and manager-deferred items; output paths/counts/reasons, never config or secret contents.
- Unknown/malformed ownership refuses product deletion. Default retention includes user DB/WAL, Spaces/remixes, capsules, credentials, logs and shared NSH state. **No data-purge feature is required.**
- Actual uninstall requires explicit confirmation, with **`--yes`** for intentional automation. There is no force-delete/manager-bypass mode.
- Immediately before each removal, revalidate root/ancestor containment, regular-file type and recorded size/digest. Reject symlink/reparse escapes and unsafe roots. Remove exact files, then empty owned directories, never recursively erase a generic user root.
- Keep/report changed, unowned and second-installation files. Remove only exact still-owned PATH blocks/registry entries, launchers and Hook registrations; never restore an entire historical profile/config.
- Stop only a verified owned local daemon/service gracefully. Match recorded binary/data scope, live process identity and exact service action/content; a PID-liveness check or shared service name alone is insufficient. Refuse unknown/recycled identity and never force-kill an unrelated process.
- Windows locked executable cleanup must be bounded and honest: defer/report a pending removal if immediate verified removal is unavailable. Do not pretend foreign runtime acceptance occurred.
- Package-managed/immutable installations defer product removal and mutating upgrades to their manager. Keep non-mutating update inspection available where safe.

### Installation/setup/update

- Persistent PATH uses an exact idempotent owned block/entry and survives a fresh shell. Uninstall removes only the unchanged owned addition, preserving later edits and other installations.
- Create a native launcher only for a complete Desktop bundle; use the selected CLI/data root. Headless installations must not create a broken GUI shortcut.
- Hooks, autostart, cloud login and user-data removal remain explicit choices. Service ownership must not be claimed merely because a shared unit/task already exists.
- Refresh receipts after successful changes to already-owned files. Do not adopt unknown upgrade destinations or overwrite modified user files. Preserve pinned upgrade verification and existing public response compatibility.
- **Implementation reconciliation — 2026-12-15:** `lian upgrade --reinstall` explicitly permits reapplying a verified selected release at the current version. Default same-version behavior remains a no-op; this flag does not permit downgrade or bypass signature, manager/immutable ownership, modified-file, scope or executable checks. It conflicts with `--check`, which remains inspection-only. Release stays `0.1.1 / build 2`; this is not a force-delete/manager-bypass feature.
- Keep captured prior binaries, receipt and recovery-backup state until replacement startup/version validation succeeds. If owned restart/validation fails, stop only a freshly verified new owned process when needed, restore the captured prior installation and attempt its prior running-daemon restart. Unknown/failed restoration or restart must retain recovery assets and report bounded failure, never unconditional backup cleanup or success. No generic rediscovery may authorize shutdown or overwrite.
- `lian daemon uninstall` remains service removal, not product uninstall.

## 4. Offline distribution

- Extract package rendering into `scripts/assemble-release.mjs render-packages` independently of signed release publication.
- Validate tag/repository/selection, existing digest-only sidecars and actual nonempty archive hashes **before** writing outputs. Never repair a missing/wrong input checksum during rendering.
- Render accurate headless versions/URLs/hashes/unpack roots for Homebrew, Scoop, three Winget manifests, AUR `PKGBUILD` and `.SRCINFO`. Reject unresolved placeholders and missing selected targets.
- Permit explicit manager selection for host-only acceptance. Full six-target fixture rendering establishes manifest wiring only; foreign fixtures are not real foreign release artifacts.
- Keep Nix's source-build route. Add publication metadata and the CLI's versioned path dependency without publishing or adding dependencies; order remains core → CLI. Binstall installs only `lian`.
- Preserve user/explicit-environment/executable-adjacent asset precedence; add executable-prefix `share/lian/{plugins,spaces}` before CWD fallback. Confirm all three bundled plugin files (two TOML manifests and the demo RPC helper) and eight starter Spaces from an unrelated CWD. **Baseline count clarification:** these files register two plugin IDs, `plugin.demo-rpc` and `cli.git-status`, not three; do not fabricate a third plugin to satisfy the earlier shorthand.
- Propagate both existing built-in asset directory variables through supported service launchers without dropping existing escaping/control-character checks.

## 5. Verified-host thin adapters

- Target the actually available **Claude Code 2.1.288** and **OpenCode 1.19.5** contracts, with recorded vendor/pinned-source references. Do not use unversioned OpenCode V2 `Plugin.define` documentation for the 1.19.5 host.
- Claude plugin/direct-setting Hooks are distinct registrations, even when commands match. **Native `PermissionRequest` belongs only to explicit direct setup**; the Inbox plugin must never add another native waiter.
- Add an explicit **`lian setup claude-code --plugin-hooks`** ownership handoff: remove only this installation's exact direct ordinary registrations, preserve/install its direct native permission registration, leave unrelated/second-installation Hooks intact, and record plugin mode. Default direct setup reverses this installation's mode without rewriting other owners. An identifiable foreign/ambiguous Lian native waiter must cause honest registration refusal (or an explicitly reported observation-only result), not silent creation of another native owner.
- Plugin ordinary Hooks use **`lian hook claude-code --plugin-hooks`**: an explicit plugin-only, bounded read-only ownership guard runs outside the normal Hook path and skips events unless this exact CLI/data scope completed the handoff. It always skips native `PermissionRequest`. Setup may maintain a small private versioned `lian.hook-owner/v1` marker, scoped to the canonical CLI/data roots, for unmanaged/source installations; this does not claim ownership of product files. Record/clean only this installation's unchanged marker. No idle writes, new per-Hook Node/Python wrapper or polling-based duplicate suppression. Use verified exec-form command/args when supported; if handoff cannot be verified, retain honest MCP-only behavior.
- OpenCode uses its pinned existing plugin/event/disposal API. Bound child work and queued events, clean up owned children on disposal, preserve custom data-dir, and fail open offline without automatically approving permissions or stopping processes.
- No model SDK/API invocation, prompt injection, automatic daemon/tool download, token-bearing plugin config or default cloud upload.
- Host validation/startup/load/unload checks use isolated HOME/config/PTY and no model prompt. Offline adapter fixtures must reach a real private daemon and create one correct session/proof/grounded Receipt; fixture success alone does not prove actual host compatibility.

Host references: the installed Claude Code 2.1.288 vendor bundle plus [plugin reference](https://code.claude.com/docs/en/plugins-reference), [Hooks](https://code.claude.com/docs/en/hooks), and [MCP](https://code.claude.com/docs/en/mcp.md); OpenCode's pinned [v1.19.5 Plugin/Hooks definitions](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/plugin/src/index.ts), [loader entry resolution](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/opencode/src/plugin/shared.ts), [host dispatch/disposal](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/opencode/src/plugin/index.ts), and [bridged event types](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/sdk/js/src/v2/gen/types.gen.ts). OpenCode may automatically schedule SDK installation for discovered config directories; do not silently trigger it during an install-free host check. If an actual supported install-free route is unavailable, leave native loading/disposal unverified.

## 6. Native scenario screenshots — current README material

**User-approved amendment and clarification — 2026-12-17:** provide actual UI screenshots for several project scenarios and put them directly in both READMEs. **The complete interaction-chain demo belongs to the later video implementation.** Neither a new image driver nor a full Golden run, recorder, 20-second duration or 60fps gate is required for the current screenshot task. The lifecycle, performance and trust contracts above are unchanged.

- Use the actual native app, not a composed mockup. The current local set shows **waiting decision, delivered artifact, Inspector and prepared no-launch LCP result**, each in Light/Dark; captions describe individual states, not a completed interaction demo.
- Reuse reviewed existing native PNGs where suitable. Verify actual pixels, legibility, privacy, appearance and source hashes; keep native owned-window/client/popup bounds and source capture/cleanup evidence. New captures, if needed and authorized, must preserve fresh owned identities and original-root safeguards without installing tools or changing real profiles.
- Clearly label synthetic agent-task/proof inputs. Docker/sysinfo readings, where visible, are real sandbox readings. Record opaque alias/path masks and original/output hashes; do not invent UI content or model activity. A screenshot from a failed diagnostic run may be accepted individually, but its source run remains failed.
- Embed the scenario screenshots directly in `README.md` and `README.zh-CN.md`, with a compact source/mask manifest. Do not claim visible Receipt feedback when the screenshot does not show it. Local image material is separate from full finishing, motion/reduced-motion, accessibility, other platforms and release acceptance.
- Existing `scripts/demo.mjs` / `scripts/demo-native.py` experiments and repairs are retained, **not expanded or run for this screenshot deliverable**. Their full interaction/video path is future work, not a current prerequisite. No upload, hosting, signing, publication or commit is authorized by local assets.

### Later extension — complete interaction demo and video (deferred)

Implement and verify **Waiting → Jump to terminal (blocker preserved) → Artifact → grounded Handoff/redacted Receipt** as a complete video slice, rather than making it the current screenshot gate. Before separately authorized recording, address continuous owned-region/privacy monitoring with joined in-flight checks and finite poll provenance, while preserving strict PID/ROI/admission and time bounds. Then inspect real Light/Dark frames, motion, legibility, redaction, approximately20s duration and encoded60fps (not UI-render performance). Tool availability, foreign-platform capture and external hosting/publication require separate verification/authorization. Existing experimental scripts/movies are not accepted video evidence.

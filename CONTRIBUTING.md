# Contributing to Lian

Read the [engineering handbook](CLAUDE.md), [V2 architecture](docs/v2-architecture.md), and [roadmap](docs/roadmap.md) before changing a contract. Keep changes scoped to a runnable vertical slice. Flag schema or RPC changes explicitly rather than diverging from the documented contract.

## Monorepo structure

| Path | Responsibility |
| :--- | :--- |
| `crates/lian-core/` | Shared task, artifact, decision, Space, LCP, and RPC types |
| `crates/liand/` | Daemon, SQLite, collectors, hooks, IPC/WebSocket, mesh, optional sync |
| `crates/lian-cli/` | `lian` CLI, service lifecycle, upgrade, JSON/NDJSON, stdio MCP |
| `spaces/` | Eight starter Spaces and the built-in catalog |
| `app/` | Native Shell Desktop, Web, mobile, and Cell-Native TUI |
| `packaging/` | Homebrew, Winget, Scoop, AUR, and Nix definitions |
| `tooling/` | Explicit local Claude Code/OpenCode adapters over the existing CLI, Hook and MCP contracts |
| `deploy/` | Cloud Web container and hosting configuration |

## Engineering rules

- **Runnable first:** compile and run a real end-to-end slice before adding abstractions.
- **Zero-waste daemon:** prefer hooks, filesystem events, semantic deduplication, incremental updates, and demand-driven subscriptions over repeated full scans. Do not write unchanged state or broadcast timestamp-only updates.
- **Rust owns system work:** keep storage, collectors, IPC, and process handling in Rust; keep the NSH UI thin and reactive.
- **Windows + Linux parity:** provide a Windows path for transport, process, filesystem, and lifecycle changes. Do not introduce a Unix-only core assumption without an explicit counterpart.
- **Targeted verification:** use compile checks, existing tests, and a real binary/app smoke run. Add focused parsing/protocol regressions where needed, not mock layers or repetitive test boilerplate.
- **Evidence over claims:** report measured results and failed gates. Do not weaken a benchmark to hide a failure. An explicitly user-approved contract amendment must be documented, retain the original results, and rerun the updated gate.

## Development setup

```sh
git clone https://github.com/junjiepro/lian.git
cd lian
cargo check --workspace
cargo build --release --workspace
```

Default GNU/Linux release CLI/daemon builds losslessly pack relative ELF relocations (`DT_RELR`), requiring **glibc 2.36+** and linker support for `-z pack-relative-relocs`. This explicit current-source compatibility change leaves Windows/macOS, debug builds, security checks and the release optimization profile unchanged. `LIAN_PACK_RELOCATIONS=0 cargo build --release --workspace` produces an unpacked source build for older GNU environments, without a promise of the same binary-size acceptance. Packed binaries do not support older GNU loaders; existing published assets are not certified by this checkout change.

UI development requires the project's NSH toolchain and target prerequisites; release installation does not. See the [NSH development runbook](docs/agent-install.md#nsh-v090-development) and the [official installation guide](https://nsh.dev/docs/installation.md). The current pinned build toolchain is NSH v0.9.0.

Use a separate `LIAN_DATA_DIR` for smoke runs that modify state. `lian daemon start`, `lian doctor --json`, and `lian status --json` verify daemon startup and real state. Hooks, login services, and cloud sync are opt-in; do not change a contributor's agent configuration as part of a test.

### Local delivery and plugin checks

Follow the [Wave 3 local contract](docs/v3-wave3-spec.md) and [in-progress verification record](docs/verification/wave3-linux-20261215/README.md). Source preparation is not runtime or publication acceptance. Use normal accepted release binaries, fresh outputs under ignored `dist/`, and private fixture roots; do not install SDKs/tools or touch real agent profiles/services to make a check pass.

- `scripts/package-smoke.mjs` checks synthetic six-target manifest wiring; it does not certify foreign archives or managers.
- `scripts/package-assets-smoke.py` checks an actual matching Linux headless archive and share/adjacent/env/user precedence. [Exact input and reproduction commands](docs/agent-install.md#package-managers) keep file/manifests counts distinct.
- `scripts/plugin-smoke.mjs` drives existing Hook/MCP/Receipt contracts against a real private daemon. Fixture success and actual host startup/load/unload are separate checks; see the [Claude Code](tooling/lian-inbox/README.md) and [OpenCode](tooling/opencode-lian/README.md) boundaries.
- Current README material is **actual native scenario screenshots**: [images and source/mask manifest](docs/media/wave3/README.md). Inspect the real pixels/captions, privacy, appearance, hashes and source evidence; preserve failed source-run statuses. No new screenshot driver or full interaction run is required. The **complete interaction-chain demo is deferred to the video implementation**; existing `scripts/demo.mjs` / `scripts/demo-native.py` experiments and repairs are retained, not run or expanded for this task. `--check-prerequisites` never certifies media; future video duration/fps and hosting need separate verification/authorization.

## Author a Space

Start with a package under `spaces/`, or remix an installed starter. A minimal `space.toml` uses the **`lian.space/v1`** schema:

```toml
schema = "lian.space/v1"
id = "review-desk"
name = "Review Desk"
tagline = "Review delivered agent changes"
version = "1.0.0"

[attention]
mode = "outcome_first"

[permissions]
observe = ["claude-code", "codex"]
exec = []

[[sources]]
id = "agents"
kind = "selector"
source_ids = ["claude-code", "codex"]

[layout]
preset = "artifact_gallery"
```

Add `[[extractors]]` for artifact outputs and `[[actions]]` for focus, LCP handoff, or declared commands. The authoritative fields and validation rules are in [`crates/lian-core/src/space.rs`](crates/lian-core/src/space.rs) and the [Space contract](docs/v2-architecture.md#52-spacetoml-v1-schema-crateslian-coresrcspacers).

**Execution rules:** `permissions.exec` is a list of exact argv arrays, for example `[["git", "status", "-sb"]]`. A CLI source's `command` must match a declared array. Never encode a command as a shell string or use `sh -c`, `cmd /c`, PowerShell `-Command`, pipes, or expansion to bypass approval. Declaration is not consent: remixed commands remain blocked until explicitly approved.

Validate your directory with **`lian space validate <dir>`**. From this checkout:

```sh
./target/release/lian space validate spaces/pr-review-studio --json
```

Inspect `valid`, `errors`, `warnings`, `requested_exec`, and `new_exec`. Validation is offline and does not execute commands or grant permissions. After review, an exact grant can use `lian space approve <id> --exec '["git","status","-sb"]'`. Do not automatically approve newly requested commands during AI Remix.

This gate is an **application-level argv capability allowlist, not an OS container sandbox**. Approved executables run with the user's permissions. Keep permission growth explicit in the PR; do not imply filesystem or network isolation that the implementation does not enforce.

## UI design gates

Read [the normative UI and copy contract](docs/v2-ui-design.md) and the project `nsh` / `nsh-design-guides` skills before UI work.

- Consume **semantic tokens from `app/theme.json` only**. No raw color literals or palette classes in presentation code; add missing roles centrally.
- Compose screens from **`app/src/ui/` wrappers only**. Do not import controls from `nsh/base` directly into `app/src/windows/` or `app/src/widgets/`; add shared wrapper variants first.
- Keep the Contact Lightbox outcome hierarchy: blocking decisions, delivered artifacts, collapsed running agents. Do not add decorative charts, nested cards, or fake telemetry.
- Implement keyboard access, focus, interaction states, reduced motion, and the shared motion inventory. Adapt mobile touch targets and terminal cell density rather than shrinking Desktop.
- Use concrete `technical-dry` copy, real source icons, and cause-plus-recovery errors. Keep English and Chinese labels aligned.

```sh
cd app
nsh check && nsh build && nsh test
```

For UI changes, also run the affected surface and inspect Light/Dark, narrow layouts, keyboard flows, and changed interactions. Headless tests do not establish visual correctness.

## Before opening a PR

From the repository root:

```sh
cargo check --workspace
cargo test -p lian-core -p liand
(cd app && nsh check && nsh build && nsh test)
cargo build --release --workspace
./scripts/bench.sh
```

- [ ] Run the real changed binary/app on representative local data; include the command and outcome.
- [ ] Validate changed Spaces and review the permission diff.
- [ ] Check Windows/Linux paths for system changes and the UI design gates for UI changes.
- [ ] Run `git diff --check`; do not include generated bundles, local databases, credentials, or unrelated changes.
- [ ] Describe the scoped change, verification, and known limitations in the PR. Include contract changes and benchmark regressions explicitly.

The **historical** 2026-12-15 Linux Wave 2 source baseline passed **9/9 updated gates**: `liand` 6,286,600 B, `lian` 3,628,976 B, full ordinary Hook warm median 0.46 ms (<0.7 ms), raw UDS median 0.043 ms (<0.5 ms), daemon RSS 9.54 MiB, and zero observed 60-second DB/WAL metadata changes and WS application messages. This replaces the obsolete claim that both binary-size gates currently fail; it is not a cross-platform or full UI acceptance claim. Future failures must still be reported, not suppressed. This historical run does not certify Wave 3 source changes: they need fresh accepted binary identities and all unchanged gates, as tracked in the [Wave 3 local record](docs/verification/wave3-linux-20261215/README.md). [Recorded benchmarks](docs/benchmarks.md) and [compact verification records](docs/verification/wave2-linux-20261215/README.md) preserve the measurements, historical thresholds and limits.

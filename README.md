# Lian 涟

**English** | [简体中文](README.zh-CN.md)

Local-first control plane for coding agents: review delivered artifacts and blocking decisions, remix shareable Spaces, and hand off context across Claude Code, Codex, OpenCode, and Gemini CLI.

[Screenshots](#native-ui-screenshots) · [Scenarios](#real-world-scenarios) · [Install](#install) · [Benchmarks](docs/benchmarks.md) · [Spaces](#spaces--ai-remix) · [LCP Handoff](#cross-agent-handoff-lcp) · [Agent Install Runbook](docs/agent-install.md) · [Architecture](docs/v2-architecture.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wave3/dark-artifact.png">
  <img src="docs/media/wave3/light-artifact.png" alt="Native Lian Desktop showing a delivered synthetic auth-review artifact" width="1012">
</picture>

*Real Linux Desktop, synthetic agent task/proof; Docker/sysinfo are sandbox readings. [Light/Dark image gallery, explicit masks and provenance](docs/media/wave3/README.md). Images are the current material; video is a later extension. This preview does not certify full native/platform acceptance or publication.*

## Quick Start

| Platform | Recommended combined archive |
| :--- | :--- |
| Linux / macOS | `curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh \| sh` |
| Windows PowerShell | `irm https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 \| iex` |

Local use needs no account. Review downloaded scripts before execution; [installation options and trust boundaries](docs/agent-install.md) apply. [Package managers and headless alternatives](#install) are separate routes, not additional prerequisites.

## Native UI Screenshots

The Delivered gallery is shown above. These additional real Linux Desktop views use synthetic task/proof inputs; sandbox aliases and temporary paths are explicitly masked. **The complete interaction demo is deferred to the video implementation.**

### Waiting for a decision

Read the blocker and its evidence, then navigate to the original terminal. Jump is navigation, not permission approval.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wave3/dark-waiting.png">
  <img src="docs/media/wave3/light-waiting.png" alt="Native Inbox showing a blocking decision and Jump to terminal" width="1012">
</picture>

### Inspecting a delivered task

Review the verdict, report and handoff actions in the Inspector.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wave3/dark-inspector.png">
  <img src="docs/media/wave3/light-inspector.png" alt="Native Inspector showing a succeeded task, verdict and report" width="1012">
</picture>

### Preparing an LCP handoff

The result dialog shows a prepared context packet, an empty command and **no launched process**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/wave3/dark-handoff.png">
  <img src="docs/media/wave3/light-handoff.png" alt="Native no-launch LCP handoff result dialog" width="1012">
</picture>

[All Light/Dark images and source notes](docs/media/wave3/README.md). These are individual UI states, not a full interaction-chain or cross-platform acceptance claim.

## Real-World Scenarios

### 1. Four Parallel Agents, Zero Window Hunting
You launch **Claude Code** to refactor an auth service, **Codex** on database migrations, **OpenCode** on frontend tests, and a long Rust release build — then switch to a design doc. Ten minutes later, one agent has been silently waiting on a permission prompt while two others already finished and produced diffs.

```text
┌─ Floating HUD (Ctrl+Alt+L) ──────────────────────────────────┐
│  ● 1 waiting · 2 delivered · 1 running   [Ctrl+Alt+N Focus]  │
└──────────────────────────────────────────────────────────────┘
```

- **With Lian:** The Floating HUD pill stays quiet while agents work, then surfaces blocking decisions above the **Contact Lightbox** artifact gallery. Press **Ctrl+Alt+N** (**Deep Focus**) to jump straight to the longest-waiting terminal, unblock it, then compare delivered diffs side by side and **Pick** the winning branch in the `multi-branch-compare` Space.

```sh
lian ui                                         # Desktop: tray, Contact Lightbox, Floating HUD
lian wrap -- cargo build --release --workspace  # Auto-surfaces runs >10s or any failure
```

### 2. Relay Handoff at 85% Context — Claude Plans, Codex Ships
Claude Code spends 40 minutes mapping a tricky bug across a dozen files and hits **88% context usage**. Instead of manually summarizing your findings or re-explaining constraints to a fresh session, you want Codex to pick up right where Claude left off.

- **With Lian:** The **Context Watermark** guardrail raises a distillation prompt at ≥85% usage. One command builds a deterministic `lian.lcp/v1` **Context Capsule** (goal, verified facts, decisions, changed files, open questions — zero extra model tokens) and hands it to Codex. Both agents can also read shared Space notes and claim advisory file leases via `lian mcp`.

```sh
lian context distill "$TASK_ID" --markdown
lian handoff "$TASK_ID" --to codex
lian mcp                                        # Stdio MCP Shared Brain for connected agents
```

### 3. Catch a Runaway Agent Before It Burns Your Budget
You leave an agent fixing integration tests against a misconfigured local database. It runs the exact same failing command four times in two minutes, churning through tokens while you are in a standup.

- **With Lian:** Point agent OTLP GenAI telemetry at the local daemon and set a daily USD ceiling. After **4 matching tool failures in 3 minutes**, the **Doom-Loop circuit breaker** raises a blocking decision card in your tray, TUI, and `agent-inbox-calm` Space so you can intervene right away.

```sh
lian setup otlp                                 # Print authenticated local OTLP env exports
lian guardrails config --daily-cost-limit 15    # Optional daily USD ceiling
lian guardrails status --json
```

### 4. Overnight GPU Box Over SSH — Headless Server and Keyboard-Driven TUI
You SSH into a remote Linux GPU workstation running overnight training alongside a coding agent debugging data loaders. There is no desktop environment, and you want low daemon overhead without unnecessary background disk activity.

- **With Lian:** Install the **Headless Server archive** (`liand` + `lian` + plugins + 8 starter Spaces); the [measured benchmarks](#measured-benchmarks) record exact archive bytes, daemon RSS and the bounded idle-observation window rather than promising universal zero writes. Wrap long training jobs, stream NDJSON updates into scripts, pair the host over Ed25519 Mesh (`lian node`), or use the combined release's **Cell-Native TUI** (`lian ui --tui`, `j/k/Enter/Space`) directly inside SSH.

```sh
lian daemon install
lian wrap --title "Train v3" -- python train.py --epochs 20
lian watch --ndjson                             # Scriptable live stream on headless servers
lian ui --tui                                   # Cell-Native TUI (included in combined release)
```

### 5. Adapt a Workspace for Release Day in One Sentence
It is release afternoon and you want a single calm board tracking release branches, git tags, blocking agent decisions, and delivered changelog diffs — without hand-coding a dashboard.

- **With Lian:** Fork a curated starter from **Lian Explore**, ask your local agent to customize its `space.toml` with `ai-remix`, validate it offline, review the exact argv permission diff (default-deny), approve only the commands you trust, and get a hot-reloaded workspace.

```sh
lian space explore --category ship
lian space remix release-day-desk --slug my-release-desk
lian space ai-remix my-release-desk "Highlight release tags, blocking decisions, and changelog diffs" --agent codex
lian space validate ~/.lian/spaces/my-release-desk --json
```

## Install

Use the recommended combined-archive command for your platform in [Quick Start](#quick-start). The [install runbook](docs/agent-install.md) also covers the separate Headless Server archive and source installation.

**Current-source Linux requirement:** default GNU release CLI/daemon builds require **glibc 2.36+** for lossless relative-relocation packing. Windows/macOS are unchanged. An explicit unpacked source-build option for older GNU environments and the separate UI prerequisites are documented in the [source-install runbook](docs/agent-install.md#4-install-from-a-local-source-checkout); this is not a claim about already-published assets.

Other routes are optional and require the stated local manifest/source preparation:

| Route | Command |
| :--- | :--- |
| Homebrew, prepared local tap | `brew install lian/local/lian` |
| Winget, downloaded release manifests | `winget install --manifest .\winget` |
| Scoop, downloaded release manifest | `scoop install .\lian.json` |
| cargo-binstall, from a checkout (CLI only) | `cargo binstall --manifest-path crates/lian-cli/Cargo.toml lian-cli` |
| Docker, self-hosted Cloud Web from a checkout | `docker build -f deploy/Dockerfile -t lian-cloud-web . && docker run --rm -p 127.0.0.1:8080:8080 -e LIAN_SUPABASE_URL -e LIAN_SUPABASE_ANON_KEY lian-cloud-web` |

Shell installers use the combined release: `liand`, `lian`, plugins, starter Spaces, Desktop, Local Web, and TUI. Local use needs no account. Refresh PATH after installation.

**Package-manager status:** checked-in manifests are release templates, not proof of a published tap, bucket, or registry listing. Homebrew/Winget/Scoop commands above require the [release-manifest setup](docs/agent-install.md#package-managers); cargo-binstall requires a matching headless release and installs only `lian`, not `liand`. [AUR and Nix instructions](docs/agent-install.md#package-managers) are in the same runbook.

Docker serves Cloud Web, **not the daemon or a sync backend**. Supply your Supabase URL and publishable/anon key through the environment; configure the project and sign in for cloud use. Cloud sync is optional. Review downloaded installers before executing them; flags, checksums, signing, and agent consent are covered in the [install runbook](docs/agent-install.md).

## Measured Benchmarks

**Wave 3 local working tree on `6d7fe92`, not a published release:** Linux `x86_64`, normal stripped release binaries, **2026-12-15**, version **0.1.1 / build 2**. One final quiet run after all eight native attempts stopped: 60-second idle observation, default six-second settle, Python subprocess timing, five warmups and 50 measured hook invocations per path. Full ordinary CLI warm median must be **<1.00 ms** (user-approved amendment, 2026-12-22; previously <0.80 ms); raw UDS IPC is measured separately and remains **<0.5 ms**. Gate decisions use unrounded medians; the table shows reported rounded values.

| Measurement | Recorded result | Target | Status |
| :--- | :--- | :--- | :--- |
| Uncompressed `liand` binary | **6,045,360 B** | < 6,291,456 B | PASS |
| Uncompressed `lian` binary | **3,634,888 B** | < 3,670,016 B | PASS |
| `liand` idle RSS | **9.14 MiB** (9,356 KiB) | < 10 MiB | PASS |
| Hook raw UDS IPC | **0.050 ms median / 0.087 ms p95** | median < 0.50 ms | PASS |
| Hook full CLI spawn + UDS IPC | **0.63 ms median / 0.86 ms p95** | median < 1.00 ms | PASS |
| Idle SQLite metadata changes / WebSocket application messages | **0 / 0** over 60 seconds | 0 / 0 | PASS |
| Unauthenticated `/v1/tasks` | **HTTP 401**, no wildcard CORS header | 401, restricted CORS | PASS |
| Authenticated CLI status | Exit 0, JSON task list | Exit 0 | PASS |
| Headless Server archive | **4,747,208 B** (`liand`, `lian`, plugins, 8 starter Spaces) | < 9 MiB | PASS |

```sh
cargo build --release --workspace && ./scripts/bench.sh --idle-secs 60
```

All **9/9 script gates passed in this final current-binary Linux run**, with guarded cleanup, unchanged source/binary hashes and an independent empty-fixture audit; headless size is a separate packaging measurement. The earlier independent run is retained separately, not overwritten or cherry-picked. The default GNU release requires **glibc 2.36+**. Timing differences are not claimed as an optimization. Idle writes use a DB/WAL metadata proxy; WebSocket counts exclude startup/control traffic; RSS covers only the daemon. **The original eight 2026-12-15 movie attempts failed without media and remain closed. The current README scenario screenshots were reviewed independently; the complete interaction demo and video are deferred.** Host load/unload, Windows/WSL2/Wayland/macOS focus and full UI finishing also remain unverified. See [methodology and dated results](docs/benchmarks.md), [final output and scope](docs/verification/wave3-linux-20261215/benchmark-final.json), and the [Wave 3 local record](docs/verification/wave3-linux-20261215/README.md).

## Contact Lightbox & Deep Focus

Review screenshots, diffs, reports, and URLs in the delivered-artifact gallery. Blocking decisions appear above it; running agents stay in the Developing Strip. Select artifacts to compare, Pick, or archive them.

```sh
lian daemon start
lian doctor --json
lian ui          # Desktop: tray, Contact Lightbox, Floating HUD
lian ui --web    # Local Web: browser connected to the local daemon
lian ui --tui    # Cell-Native TUI: foreground in this terminal
```

On Desktop, **Ctrl+Alt+N** runs Deep Focus to jump to the longest-waiting agent terminal; **Ctrl+Alt+L** toggles the Floating HUD. Deep Focus requires a local daemon and a supported terminal/window adapter. OS policy can reject global shortcuts; use the Command Palette or tray instead. Cloud Web and Android/iOS companions view synced state after cloud configuration and login; they cannot focus a remote machine's terminal.

## Spaces & AI Remix

A Space is a shareable `space.toml` package: sources, artifact extractors, actions, permissions, and layout. **Lian Explore** lists the catalog. [Eight built-in starters](spaces/) cover PR review, releases, research, branch comparison, agent decisions, GPU training, development ports, and multiple repositories.

```sh
lian space list
lian space explore --category coding
lian space remix pr-review-studio --slug my-pr-review
lian space ai-remix my-pr-review "Show blocking decisions and delivered diffs" --agent codex
```

AI Remix stages a copy, invokes an installed local agent, validates the edit, and hot-reloads the result. The **10-Second Local AI Remix** name describes the workflow goal, not a measured completion-time guarantee. Agent execution time, authentication, and model charges depend on your agent setup.

Validate a source package offline from a checkout:

```sh
lian space validate spaces/pr-review-studio --json
# {"valid": true, "errors": [], "warnings": [], "requested_exec": [], "new_exec": []}
```

Remixed `exec` commands are **default-deny** until approved. Review the exact argv list before granting it, for example `lian space approve multi-repo-git --exec '["git","status","-sb"]'`. This is an **application-level argv capability allowlist, not an OS container sandbox**; an approved executable runs with your user's permissions.

## Cross-Agent Handoff (LCP)

LCP stores a `lian.lcp/v1` Context Capsule with the task goal, verified facts, decisions, changed files, artifact references, open questions, and repository context. Baseline distillation does not call a model.

Use a real task ID from `lian status --json` as `TASK_ID`:

```sh
lian context distill "$TASK_ID" --markdown
lian handoff "$TASK_ID" --to codex
lian mcp
```

Handoff returns a Markdown file and target command; add `--launch` only when you want to start the agent. Direct targets are `codex`, `claude-code`, `opencode`, and `clipboard`. For Gemini CLI or another agent, pass the distilled Markdown yourself or use the clipboard projection; there is no `--to gemini` launcher.

The stdio **MCP Shared Brain** exposes the same local state:

| Tool | Operation |
| :--- | :--- |
| `lian_artifact_publish` | Publish a structured artifact to the gallery |
| `lian_context_read` | Read Space memory and Context Capsules |
| `lian_context_pin` | Pin a verified finding or decision |
| `lian_files_claim` | Claim an advisory file-edit lease; not a filesystem lock |

## Embedded Agent Plugins

The checkout includes two thin, local adapters—not published plugin packages:

| Host contract | Adapter | Ownership and scope |
| :--- | :--- | :--- |
| Claude Code **2.1.288** | [Lian Inbox](tooling/lian-inbox/README.md) | Explicit `lian setup claude-code --plugin-hooks` handoff; native permissions keep their direct owner. Without handoff, the plugin is MCP-only. |
| OpenCode **1.19.5**, V1 | [OpenCode → Lian](tooling/opencode-lian/README.md) | Bounded metadata-only session events, pending-state retention and owned CLI disposal; no automatic approval or model call. |

Use an already installed `lian` and the same selected data directory. Disabling an adapter does not authorize removing unrelated Hooks or another installation's configuration. Local daemon/adapter checks and Claude Code strict manifest validation are separate from native host load/unload: **native loading remains unverified**, and the pinned OpenCode host's SDK-installing route was not run.

## Silent Protocol Hub, `lian wrap` & Guardrails

Hooks and passive adapters collect Claude Code, Codex, Orca, OpenCode, Gemini CLI, Cursor, and Aider state. The local **OTLP GenAI** receiver accepts authenticated JSON OTLP at `/v1/otlp/traces` and `/v1/otlp/metrics`; it is not a general protobuf OTLP collector.

```sh
lian setup otlp                 # Print authenticated OTLP environment exports
lian wrap -- cargo check --workspace
lian guardrails status --json
```

Keep OTLP exports private: they contain the local daemon token. `lian wrap -- <cmd>` preserves command I/O and exit status, surfaces runs longer than 10 seconds, and records failures even for shorter runs.

The **Doom-Loop decision circuit breaker** flags four matching tool failures within three minutes. The default **Context Watermark** raises a distillation action at **≥85%** usage. Set an optional daily USD ceiling with `lian guardrails config --daily-cost-limit "$DAILY_USD_LIMIT"`. These guards raise decisions from reported telemetry; they do not guarantee process termination or enforce a provider billing limit.

## Native Service Lifecycle & Upgrades

Login autostart is opt-in. Run `install` only when you want a per-user service; it starts the daemon unless passed `--no-start`.

```sh
lian daemon install
lian daemon status --json
lian daemon restart
lian daemon logs --follow
lian upgrade --check
lian upgrade
lian doctor --json
# Stop and remove the login service, keeping local data:
lian daemon uninstall
```

For a receipt-owned source/release installation, preview removal before confirming it:

```sh
lian uninstall --json       # Read-only preview; no files or services changed
lian uninstall --yes --json # Remove only recorded, unchanged installation assets
```

User data, unrelated Hooks and other installations are retained. Modified or unowned files are not adopted or deleted; package-manager installations must be removed through their manager. `lian upgrade --reinstall` explicitly reapplies the selected current version, without bypassing signatures, ownership or native-image checks. See the [install/uninstall runbook](docs/agent-install.md) for recovery and retained-file details.

Service backends are Linux `systemd --user`, macOS LaunchAgent `bootstrap`/`bootout`, and Windows Task Scheduler. Upgrades coordinate service stop/start with managed components. Quit Desktop and TUI before replacing their bundles, then reopen them yourself. See [service operation](docs/agent-install.md#native-service-lifecycle), [updates and coexistence](docs/agent-install.md#updating-a-combined-installation), and [mobile signing](docs/agent-install.md#6-mobile-release-signing).

## Development & Documentation

Rust owns daemon, storage, collectors, IPC, and CLI; [Native Shell](https://nsh.dev) renders the thin reactive UI. Windows and Linux are primary targets; headless and combined release layouts also cover macOS. Mobile binaries are separate downloads, and availability depends on a successful published release.

- [Contributing](CONTRIBUTING.md) — build commands, Space authoring, UI gates, PR checks
- [V2 architecture](docs/v2-architecture.md) · [UI design and copy contract](docs/v2-ui-design.md)
- [Integration and deployment architecture](docs/architecture.md) · [Roadmap](docs/roadmap.md)
- [Installation runbook](docs/agent-install.md) · [GitHub Releases](https://github.com/junjiepro/lian/releases)

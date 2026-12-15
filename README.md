# Lian 涟

**English** | [简体中文](README.zh-CN.md)

Local-first control plane for coding agents: review delivered artifacts and blocking decisions, remix shareable Spaces, and hand off context across Claude Code, Codex, OpenCode, and Gemini CLI.

[Scenarios](#real-world-scenarios) · [Install](#install) · [Benchmarks](docs/benchmarks.md) · [Spaces](#spaces--ai-remix) · [LCP Handoff](#cross-agent-handoff-lcp) · [Agent Install Runbook](docs/agent-install.md) · [Architecture](docs/v2-architecture.md)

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

### 4. Overnight GPU Box Over SSH — 4.4 MB Footprint, Keyboard-Driven TUI
You SSH into a remote Linux GPU workstation running overnight training alongside a coding agent debugging data loaders. There is no desktop environment, and you want zero wasted RAM or background disk chatter on the training box.

- **With Lian:** Drop the **4.4 MB Headless Server archive** (`liand` + `lian` + plugins + 8 starter Spaces) onto the host — `liand` idles at **8.55 MB RSS** with **0 idle SQLite writes**. Wrap long training jobs, stream NDJSON updates into scripts, pair the host over Ed25519 Mesh (`lian node`), or use the combined release's **Cell-Native TUI** (`lian ui --tui`, `j/k/Enter/Space`) directly inside SSH.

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

| Route | One-line command |
| :--- | :--- |
| Linux / macOS | `curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh \| sh` |
| Windows PowerShell | `irm https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 \| iex` |
| Homebrew, prepared local tap | `brew install lian/local/lian` |
| Winget, downloaded release manifests | `winget install --manifest .\winget` |
| Scoop, downloaded release manifest | `scoop install .\lian.json` |
| cargo-binstall, from a checkout (CLI only) | `cargo binstall --manifest-path crates/lian-cli/Cargo.toml lian-cli` |
| Docker, self-hosted Cloud Web from a checkout | `docker build -f deploy/Dockerfile -t lian-cloud-web . && docker run --rm -p 127.0.0.1:8080:8080 -e LIAN_SUPABASE_URL -e LIAN_SUPABASE_ANON_KEY lian-cloud-web` |

Shell installers use the combined release: `liand`, `lian`, plugins, starter Spaces, Desktop, Local Web, and TUI. Local use needs no account. Refresh PATH after installation.

**Package-manager status:** checked-in manifests are release templates, not proof of a published tap, bucket, or registry listing. Homebrew/Winget/Scoop commands above require the [release-manifest setup](docs/agent-install.md#package-managers); cargo-binstall requires a matching headless release and installs only `lian`, not `liand`. [AUR and Nix instructions](docs/agent-install.md#package-managers) are in the same runbook.

Docker serves Cloud Web, **not the daemon or a sync backend**. Supply your Supabase URL and publishable/anon key through the environment; configure the project and sign in for cloud use. Cloud sync is optional. Review downloaded installers before executing them; flags, checksums, signing, and agent consent are covered in the [install runbook](docs/agent-install.md).

## Measured Benchmarks

Linux `x86_64`, stripped `target/release` binaries, **2026-12-15**, version **0.1.1 / build 2**. One amended-gate run: 60-second idle observation, default six-second settle, Python subprocess timing and 50 measured hook invocations per path. Full ordinary CLI warm median must be **<0.7 ms**; raw UDS IPC is measured separately and remains **<0.5 ms**.

| Measurement | Recorded result | Target | Status |
| :--- | :--- | :--- | :--- |
| Uncompressed `liand` binary | **6,286,600 B** | < 6,291,456 B | PASS |
| Uncompressed `lian` binary | **3,628,976 B** | < 3,670,016 B | PASS |
| `liand` idle RSS | **9.54 MiB** (9,772 KiB) | < 10 MiB | PASS |
| Hook raw UDS IPC | **0.043 ms median / 0.056 ms p95** | median < 0.50 ms | PASS |
| Hook full CLI spawn + UDS IPC | **0.46 ms median / 0.55 ms p95** | median < 0.70 ms | PASS |
| Idle SQLite metadata changes / WebSocket application messages | **0 / 0** over 60 seconds | 0 / 0 | PASS |
| Unauthenticated `/v1/tasks` | **HTTP 401**, no wildcard CORS header | 401, restricted CORS | PASS |
| Authenticated CLI status | Exit 0, JSON task list | Exit 0 | PASS |
| Headless Server archive | **4,717,333 B** (`liand`, `lian`, plugins, 8 starter Spaces) | < 9 MiB | PASS |

```sh
cargo build --release --workspace && ./scripts/bench.sh --idle-secs 60
```

All **9/9 script gates pass** for this local run; headless size is a separate packaging measurement. The ordinary pre-Tokio Hook implementation is unchanged, so timing differences from older runs are not claimed as an optimization. Idle writes are checked through DB/WAL file metadata; WebSocket counts exclude startup snapshots and ping/pong control traffic; RSS covers the daemon only. Native Windows/WSL2/Wayland/macOS focus and the full UI finishing checklist remain unverified. See [methodology, archive reproduction, and limitations](docs/benchmarks.md) and the [committed verification records](docs/verification/wave2-linux-20261215/README.md).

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

Service backends are Linux `systemd --user`, macOS LaunchAgent `bootstrap`/`bootout`, and Windows Task Scheduler. Upgrades coordinate service stop/start with managed components. Quit Desktop and TUI before replacing their bundles, then reopen them yourself. See [service operation](docs/agent-install.md#native-service-lifecycle), [updates and coexistence](docs/agent-install.md#updating-a-combined-installation), and [mobile signing](docs/agent-install.md#6-mobile-release-signing).

## Development & Documentation

Rust owns daemon, storage, collectors, IPC, and CLI; [Native Shell](https://nsh.dev) renders the thin reactive UI. Windows and Linux are primary targets; headless and combined release layouts also cover macOS. Mobile binaries are separate downloads, and availability depends on a successful published release.

- [Contributing](CONTRIBUTING.md) — build commands, Space authoring, UI gates, PR checks
- [V2 architecture](docs/v2-architecture.md) · [UI design and copy contract](docs/v2-ui-design.md)
- [Integration and deployment architecture](docs/architecture.md) · [Roadmap](docs/roadmap.md)
- [Installation runbook](docs/agent-install.md) · [GitHub Releases](https://github.com/junjiepro/lian/releases)

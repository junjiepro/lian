# Lian 涟

Local-first control plane for coding agents: review delivered artifacts and blocking decisions, remix shareable Spaces, and hand off context across Claude Code, Codex, OpenCode, and Gemini CLI.

[Install](#install) · [Benchmarks](docs/benchmarks.md) · [Spaces](#spaces--ai-remix) · [LCP Handoff](#cross-agent-handoff-lcp) · [Agent Install Runbook](docs/agent-install.md) · [Architecture](docs/v2-architecture.md)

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

## Measured benchmarks

Linux `x86_64`, stripped `target/release` binaries, **2026-12-12**. Idle observation: 15 seconds; hook latency: 50 measured runs per path.

| Measurement | Recorded result | Target |
| :--- | :--- | :--- |
| `liand` idle RSS | **8.85 MB** (9,060 KB) | < 10 MB |
| Hook raw UDS IPC | **0.049 ms median / 0.055 ms p95** | median < 0.50 ms |
| Hook full CLI spawn + UDS IPC | **0.63 ms median / 0.77 ms p95** | median < 5.00 ms |
| Idle SQLite writes / WebSocket frames | **0 / 0** over 15 seconds | 0 / 0 |
| Unauthenticated `/v1/tasks` | **HTTP 401**, no wildcard CORS header | 401, restricted CORS |
| Authenticated CLI status | Exit 0, JSON task list | Exit 0 |
| Headless Server archive | **4.8 MB**, including both binaries, plugins, and 8 starter Spaces | < 9 MB |
| Uncompressed `liand` binary | **6.09 MB — exceeds Phase 0 target** | < 6.00 MB |
| Uncompressed `lian` binary | **3.78 MB — exceeds Phase 0 target** | < 3.50 MB |

```sh
cargo build --release --workspace && ./scripts/bench.sh --idle-secs 15
```

The script reports **7/9 gates passing** and exits nonzero for the two binary-size misses. Phase 2–4 added Spaces, Explore, AI Remix, LCP, OTLP, Guardrails, and the service manager; the original microkernel size targets remain visible. Sizes retain the benchmark's KB/MB labels. Idle writes are checked through DB/WAL file metadata; WebSocket counts exclude startup snapshots and ping/pong control traffic. See [methodology, archive reproduction, and limitations](docs/benchmarks.md).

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

# Lian 涟

**One place to see what your coding agents, CLI tasks, and machines are doing.**

Lian is a local-first **Task & Agent Status Hub** for Claude Code, Codex, Orca, custom commands, Docker, and system health. See which task is running, finished, or waiting for input without hunting through terminal tabs. Keep a tray popup or floating HUD beside your work, open a multi-board dashboard, or query the same state through a CLI, TUI, or MCP server.

The background daemon is Rust, the UI is [Native Shell](https://nsh.dev), and local state is stored in SQLite. **Local use needs no account and no cloud deployment.** Connect computers directly over LAN/Tailscale/SSH when needed, or add optional Supabase cloud sync for Cloud Web and mobile companions.

[Install guide](docs/agent-install.md) · [Raw Markdown guide for agents](https://raw.githubusercontent.com/junjiepro/lian/main/docs/agent-install.md) · [Download releases](https://github.com/junjiepro/lian/releases) · [Architecture](docs/architecture.md)

## Install from GitHub

The official repository is **[junjiepro/lian](https://github.com/junjiepro/lian)**. You do not need to clone it, install Rust, or deploy Cloud Web to use the release installer.

The scripts install **`liand` + `lian`, built-in plugins, and the bundled Local Web UI**. Native desktop and phone applications are separate downloads from GitHub Releases.

### Linux / macOS

```sh
curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh -o lian-install.sh
# Review the downloaded script before executing it.
sh lian-install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Windows PowerShell

```powershell
Invoke-WebRequest https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 -OutFile lian-install.ps1
# Review the downloaded script before executing it.
powershell -NoProfile -ExecutionPolicy Bypass -File .\lian-install.ps1
$env:Path = "$env:LOCALAPPDATA\Lian\bin;$env:Path"
```

PowerShell 7 users can use `pwsh` instead. The execution-policy override applies only to the installer process. The Windows installer updates the user PATH for future terminals.

The guided installer can configure agent hooks and start the daemon; login autostart is opt-in. Preview first with `--dry-run --non-interactive --json` on Linux/macOS or `-DryRun -NonInteractive -Json` on Windows. To pin binaries to a release, pass its complete tag, such as `--version v0.1.0` / `-Version v0.1.0`.

**Downloads are verified against their `.sha256` sidecars. Missing or mismatched checksums abort installation.** Raw scripts follow `main`; binaries are downloaded from one resolved GitHub Release tag. A published release is required, but a Git checkout is not.

### Install through the Markdown runbook

Give your agent this prompt, or read the URL yourself:

```text
Read https://raw.githubusercontent.com/junjiepro/lian/main/docs/agent-install.md
and install Lian on this machine. Review the GitHub-hosted installer first,
use non-interactive JSON output, and verify daemon health afterward.
Do not enable hooks, login autostart, or cloud sync unless I request them.
```

The same runbook is published as [`install.md` in Releases](https://github.com/junjiepro/lian/releases/latest/download/install.md). The raw Markdown URL is the current source; a release's copy describes that release. See the [full guide](docs/agent-install.md) for source installation, flags, signing, and troubleshooting.

### Optional Cloud Web entrypoint

A deployed Lian Cloud Web site also serves `/install.sh`, `/install.ps1`, and `/install.md`. You may download from your own `LIAN_CLOUD_WEB_URL` instead of GitHub Raw. No deployment hostname is assumed, and a Cloud Web URL is **not required** for local installation.

## First Run

If the installer did not start the daemon, start it now. Then verify real state and open Local Web:

```sh
lian daemon start
lian doctor --json
lian status --json
lian ui --web
```

`liand` listens on **`127.0.0.1:47291`** by default. Local Web is a zero-login view of that daemon. `doctor` diagnoses the installation; a successful installer process or dry-run summary is not a substitute for a health check.

Useful everyday commands:

```sh
lian status
lian status --waiting
lian watch --ndjson
lian setup claude-code --dry-run
lian setup claude-code
lian setup codex
lian plugin list
lian source add --help
lian node list
lian mcp
```

Hook setup modifies agent configuration; preview it and enable it only when wanted. `lian mcp` runs a stdio MCP server for task inspection, progress updates, node listing, and permitted actions.

## What Lian Does

### Collect status without constant manual checking

- **Claude Code:** hook-driven updates plus session-file/PID fallback.
- **Codex:** notify hooks plus session-log watching.
- **Orca:** passive local state collection and parent/child deduplication for spawned Claude Code or Codex sessions.
- **Commands and machines:** custom CLI sources, Docker information, CPU/RAM/load, and top processes.

The daemon favors hooks, filesystem events, incremental updates, and idle-aware collectors over brute-force polling.

### Choose the surface that fits your work

- **Tray / popup:** glance at waiting and active tasks.
- **Floating HUD:** a lightweight view beside terminals and Orca without stealing focus.
- **Dashboard:** multiple boards, inspectors, sources, plugins, and nodes.
- **TUI / CLI / MCP:** keyboard-first use and machine-readable JSON/NDJSON.
- **Local Web:** use the installed daemon from a browser without cloud login.
- **Cloud Web / Android / iOS companion:** view synced nodes and boards after cloud configuration and login.

Boards support `hidden`, `badge`, `compact`, and `detail` display levels.

### Extend and act on tasks

- Declarative TOML plugins and crash-isolated stdio JSON-RPC plugins.
- Task actions such as focus, rerun, mute, dismiss, and plugin-defined actions.
- Waiting-input notifications with cooldown and opt-out controls.
- Agent-ready CLI and MCP tools over the same daemon state.

### Connect more than one computer

Direct mesh uses pinned Ed25519 identities, pairing codes, and `read` / `action` / `admin` permissions. Connect over LAN/Tailscale or a managed SSH tunnel without creating a cloud account. Optional Supabase sync adds a per-user control plane and realtime updates; task raw payloads are excluded from cloud sync by default.

## Platforms and Downloads

| Platform | Daemon / CLI | UI distribution |
| :--- | :--- | :--- |
| Linux x86-64 / ARM64 | GitHub installer or source build | Native desktop, TUI, Local Web |
| Windows x86-64 | PowerShell installer or source build | Native desktop, TUI, Local Web |
| macOS Intel / Apple Silicon | GitHub installer or source build | Universal native desktop, TUI, Local Web |
| Android 8+ | Desktop/server scripts do not install phone binaries | `Lian.apk` from Releases |
| iOS 15+ | Desktop/server scripts do not install phone binaries | Signed `Lian.ipa`, or explicitly unsigned development ZIP |

Choose a versioned **`Lian-...`** native app archive separately from the lowercase **`lian-...`** daemon/CLI archive. Linux native UI requires the GTK runtime specified by [NSH](https://nsh.dev/docs/installation.md). Windows ARM64 daemon archives are not currently part of the release matrix.

The Release workflow builds Android on Ubuntu with the Android SDK/JDK and builds iOS on **Intel macOS + Xcode**. Both macOS Rust targets are compiled on Intel runners; the desktop app is universal. No macOS ARM-hosted runner is required.

### Mobile signing matters

- **Android:** with no signing secrets, Release produces an installable debug-signed APK. For store distribution and stable in-place upgrades, configure a persistent keystore. Fresh CI debug keys can require uninstalling the previous build.
- **iOS:** without Apple signing material, Release produces `Lian-<tag>-ios-unsigned.zip` containing a device `.app`. **This is not directly installable on a normal iPhone/iPad.** With all signing secrets configured, it produces an IPA; installation rights depend on the provisioning profile. App Store/TestFlight upload is not performed by this workflow.

See [mobile release signing](docs/agent-install.md#6-mobile-release-signing) for the exact GitHub Secrets. Mobile companions require a configured cloud connection. Artifact availability depends on a successful Release run; the workflow definition alone does not mean every package is already published.

## Optional Cloud Sync and Hosted Web

Local daemon, desktop, TUI, CLI, direct mesh, and Local Web work without cloud login. **Deployed Cloud Web and mobile companion mode require cloud configuration and login.**

Bring your own Supabase project, apply the checked-in migrations, and supply only a publishable/anon key to frontend configuration. For Supabase CLI v3, hosted deployment must explicitly select the remote project:

```sh
supabase link --project-ref "$SUPABASE_PROJECT_REF"
supabase db push --remote --yes
```

Configure `LIAN_SUPABASE_URL` and `LIAN_SUPABASE_ANON_KEY` in the deployment environment, then connect a daemon through the Desktop Cloud drawer or the CLI. Never put a service-role key, private signing key, or user password into frontend configuration, README examples, or issue logs.

Cloud Web can be hosted on Cloudflare Pages, Vercel, or a self-hosted container. Deployment workflows are release-tag/manual triggered and skip unconfigured providers. Cloudflare needs an existing **Pages** project, not a Worker. See [deployment architecture](docs/architecture.md#112-cicd-workflows-githubworkflows).

## Build from Source

For development, use a Rust toolchain and an NSH **0.8.1** installation with the prerequisites for your target:

```sh
git clone https://github.com/junjiepro/lian.git
cd lian
cargo build --locked --workspace
```

Use the guided installer with **`--from-source` / `-FromSource`** if you want it to install your checkout's binaries. Running it without that flag now downloads from `junjiepro/lian`, even inside the checkout.

From `app/`:

```sh
nsh check
nsh build
nsh test
nsh run
nsh run --target tui
nsh run --target web
nsh package --target web
nsh package --target android
# On macOS with Xcode:
nsh package --target ios
```

Web packaging outputs `.nsh/out/Lian`. Local Web and deployed Cloud Web select different configuration modes; a browser target is not inherently cloud-only. Android/iOS development requires the SDKs described in the NSH platform guides.

## Portable Iteration Tooling

[`tooling/iteration`](tooling/iteration/README.md) provides an optional, project-independent CLI and Claude Code plugin for scoped delivery, verification evidence, and retrospective proposals. It requires Node.js 22+ and Git; it does not modify agent settings, activate rules, or schedule work.

```text
node tooling/iteration/bin/iteration.mjs --root . validate
claude --plugin-dir ./tooling/iteration
```

The plugin exposes `/iteration:deliver` and `/iteration:retro`. Lian's adapter is `.iteration/project.json`; local evidence under `.iteration/state/` is ignored. Other repositories supply their own adapter and reuse the same plugin. Check success is not task approval, and optional `lian emit` notifications never decide verification results.

## Documentation

- [Installation guide](docs/agent-install.md) — GitHub Raw, Cloud Web, source builds, verification, and mobile signing
- [Raw installation Markdown](https://raw.githubusercontent.com/junjiepro/lian/main/docs/agent-install.md) — shareable entrypoint for an AI agent
- [Architecture](docs/architecture.md) — daemon, schemas, RPC, collectors, mesh, cloud, and deployments
- [Roadmap](docs/roadmap.md) — milestones and implementation tasks
- [Engineering handbook](CLAUDE.md) — project constraints and contributor workflow

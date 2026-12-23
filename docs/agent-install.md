# Lian (涟) — Installation Guide

Lian is a local-first control plane for coding-agent artifacts, blocking decisions, and shareable Spaces. The guided release installers install **one combined package: `liand` + `lian`, built-in plugins and starter Spaces, Local Web, native desktop, and standalone TUI** from [junjiepro/lian](https://github.com/junjiepro/lian). UI bundles are copied when present; legacy archives can lack them. Normal release installation needs no Rust, NSH CLI, Git checkout, Cloud Web deployment, or account. [Headless Server archives](#headless-server-archive) omit the UI bundles.

> **For AI agents:** Read this document and the installer before execution. Use `--non-interactive --json` / `-NonInteractive -Json`, inspect the result, then verify the running daemon separately. Do not enable hooks, login autostart, or cloud sync without the user's consent. Never print, log, or commit credentials.

## 1. Install from GitHub Raw

These are the canonical GitHub-hosted entrypoints:

| Entry | URL |
| :--- | :--- |
| Linux / macOS installer | https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh |
| Windows installer | https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 |
| This Markdown runbook | https://raw.githubusercontent.com/junjiepro/lian/main/docs/agent-install.md |
| Browsable runbook | https://github.com/junjiepro/lian/blob/main/docs/agent-install.md |
| Releases and manual downloads | https://github.com/junjiepro/lian/releases |

The raw scripts come from `main`; the binaries come from a published GitHub Release. `latest` is resolved to one release tag before downloading its archive and `.sha256` sidecar. Missing or mismatched checksums stop installation. To select a release explicitly, use its complete tag, for example `--version v0.1.0` / `-Version v0.1.0`.

### Linux / macOS

Quick install:

```sh
curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh | sh
```

Open a new terminal afterward, or run `export PATH="$HOME/.local/bin:$PATH"` in the current one.

To review the script first or pass flags, use a saved file instead:

```sh
curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh -o lian-install.sh
# Review lian-install.sh before running it.
sh lian-install.sh
export PATH="$HOME/.local/bin:$PATH"
```

For a consented, non-interactive installation:

```sh
sh lian-install.sh --non-interactive --start --json
```

Add `--setup-hooks` only when the user wants Claude Code / Codex hook configuration. Preview without changing files or contacting GitHub:

```sh
sh lian-install.sh --dry-run --non-interactive --json
```

### Windows PowerShell

Quick install (Windows PowerShell 5.1 or PowerShell 7):

```powershell
irm https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 | iex
```

This executes the GitHub-hosted script immediately and updates PATH in the current session as well as for future terminals. To review the script first or pass flags, use a saved file instead:

```powershell
Invoke-WebRequest https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 -OutFile lian-install.ps1
# Review lian-install.ps1 before running it.
powershell -NoProfile -ExecutionPolicy Bypass -File .\lian-install.ps1
$env:Path = "$env:LOCALAPPDATA\Lian\bin;$env:Path"
```

`-ExecutionPolicy Bypass` applies only to this installer process; it does not change the machine's execution policy. The installer also adds its bin directory to the user PATH for future terminals.

For a consented, non-interactive installation or preview:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\lian-install.ps1 -NonInteractive -Start -Json
powershell -NoProfile -ExecutionPolicy Bypass -File .\lian-install.ps1 -DryRun -NonInteractive -Json
```

Add `-SetupHooks` only when hook configuration is wanted. PowerShell 7 users can substitute `pwsh` for `powershell`.

### Ask an AI agent to install

Give the agent this entrypoint rather than an unspecified Cloud Web hostname:

```text
Read https://raw.githubusercontent.com/junjiepro/lian/main/docs/agent-install.md
and install Lian for this machine. Review the GitHub-hosted installer first,
use non-interactive JSON output, and verify daemon health after installation.
Do not enable hooks, autostart, or cloud sync unless I request them.
```

New Releases also bundle the scripts as `install.sh` / `install.ps1` and this guide as [`install.md`](https://github.com/junjiepro/lian/releases/latest/download/install.md). That copy describes the release it was published with; the raw Markdown URL above follows `main`.

### Package managers

`packaging/` contains **release templates** for Homebrew, Winget, Scoop, and AUR, plus a source-building Nix flake. The checkout's independent offline renderer produces `lian.rb`, three `junjiepro.Lian*.yaml` files, `lian.json`, `PKGBUILD`, and `.SRCINFO` from verified headless archives. Use rendered files, not templates containing `RELEASE_SHA256_*`. These definitions do not prove that a public tap, Scoop bucket, Winget listing, AUR entry, or crates.io package has been published.

From the repository root, with matching local archives and existing digest-only `.sha256` sidecars:

```sh
# Full six-target manifest wiring; requires every selected real input archive:
node scripts/assemble-release.mjs render-packages --tag v0.1.1 --repo junjiepro/lian \
  --dir dist/archives --out dist/packages-local
# Linux x86-64-only local preparation; no foreign archive is implied:
node scripts/assemble-release.mjs render-packages --tag v0.1.1 --repo junjiepro/lian \
  --dir dist/archives --out dist/packages-linux --manager homebrew,aur \
  --target x86_64-unknown-linux-gnu
```

Inputs are validated before outputs: missing/wrong checksums stop rendering and are never repaired. Select a new output directory or an identical regular-file rerender; changed/nonregular outputs, including dangling symlinks, are refused. This command does not sign, upload or publish anything. The [Wave 3 local record](verification/wave3-linux-20261215/README.md) distinguishes synthetic wiring/static checks from current-source archive and native manager acceptance. These checkout changes are not proof that already-published release assets contain them.

After the strict normal-release gates pass, an actual Linux headless archive from the **same accepted binaries** can exercise prefix-share discovery and user/environment precedence without changing real profiles or installing a manager:

```sh
python3 scripts/package-assets-smoke.py --bin-dir target/release \
  --headless dist/archives/lian-headless-v0.1.1-x86_64-unknown-linux-gnu.tar.gz \
  --out dist/archives/assets-proof.json
```

This four-case driver checks the real sidecar/archive and binary identities, three bundled plugin files/two registered manifests, and eight starter Spaces from an unrelated CWD. Its output must be new. Preparation/static checks alone do not certify archive runtime, native manager behavior or a foreign architecture; current execution status remains in the linked record.

| Manager | Command | Prerequisite |
| :--- | :--- | :--- |
| Homebrew | `brew install lian/local/lian` | Prepared local tap with rendered `lian.rb` |
| Winget | `winget install --manifest .\winget` | All three rendered YAML files in `winget/`; local manifests enabled |
| Scoop | `scoop install .\lian.json` | Rendered release manifest in the current directory |
| cargo-binstall | `cargo binstall --manifest-path crates/lian-cli/Cargo.toml lian-cli` | Source checkout, cargo-binstall, matching published headless archive |
| AUR packaging (`lian-bin`) | `makepkg -si` | Arch Linux, rendered `PKGBUILD` in the current directory |
| Nix | `nix profile install ./packaging/nix#lian` | Source checkout with packaging files tracked by Git; flakes enabled |

For Homebrew, download the release formula and place it in a **local** tap. With the GitHub CLI installed:

```sh
gh release download --repo junjiepro/lian --pattern lian.rb
brew tap-new --no-git lian/local
cp lian.rb "$(brew --repository lian/local)/Formula/lian.rb"
brew install lian/local/lian
```

If the local tap already exists, skip `tap-new`. No remote `lian/local` repository is assumed. Homebrew installs `lian` and `liand`, plus `plugins/` and `spaces/` in its package share directory. The Wave 3 checkout adds prefix-share discovery without depending on CWD; current-source runtime verification is recorded separately. For an explicit asset selection before native service installation, export **both** `LIAN_BUILTIN_PLUGINS_DIR="$(brew --prefix lian/local/lian)/share/lian/plugins"` and `LIAN_BUILTIN_SPACES_DIR="$(brew --prefix lian/local/lian)/share/lian/spaces"`. Alternatively, `brew services start lian/local/lian` opts into Homebrew's service with its package working directory; do not run both service managers for the same data directory.

For Winget and Scoop, download the rendered release files in PowerShell:

```powershell
gh release download --repo junjiepro/lian --pattern 'junjiepro.Lian*.yaml' --dir .\winget
winget install --manifest .\winget
gh release download --repo junjiepro/lian --pattern lian.json
scoop install .\lian.json
```

If Winget rejects local manifests, enabling `LocalManifestFiles` with `winget settings --enable LocalManifestFiles` requires an administrator session and explicit consent. After a public Winget submission is confirmed, the registry form is `winget install --id junjiepro.Lian --exact`; the manifest identifier is not proof that this command resolves today.

For Arch Linux, use a separate working directory:

```sh
gh release download --repo junjiepro/lian --pattern PKGBUILD
makepkg -si
```

The package name is `lian-bin`; an AUR submission also needs the matching rendered `.SRCINFO`. Download it only when that release asset is actually available, or render it locally as above. `yay -S lian-bin` applies only after an AUR entry has actually been published. The Nix flake builds this workspace from source and includes plugins and starter Spaces; it is not a headless binary download. A source-only preview is `nix run ./packaging/nix#lian -- --help`.

The cargo-binstall **package** is `lian-cli`, but its only declared **binary** is `lian`. Even though the downloaded headless archive also contains `liand`, cargo-binstall does not install the daemon or assets. Pair it with a separate daemon installation. `cargo binstall lian-cli` without `--manifest-path` additionally requires published crates.io metadata. Package-managed files should normally be upgraded through their manager; do not let `lian upgrade` overwrite a manager-owned or immutable store installation.

Package installation does not configure agent hooks or consent to cloud sync. Follow the [verification](#3-verify-the-installation) and [service lifecycle](#native-service-lifecycle) checks afterward.

## 2. Optional Cloud Web Installation Entry

A deployed Lian Cloud Web site serves the same `/install.sh`, `/install.ps1`, and `/install.md` entrypoints. Use your actual deployment URL; Lian does not assume a public Cloud Web hostname.

Linux / macOS, with `LIAN_CLOUD_WEB_URL` already set:

```sh
curl -fsSL "$LIAN_CLOUD_WEB_URL/install.sh" -o lian-install.sh
# Review the downloaded script.
sh lian-install.sh --cloud-web-url "$LIAN_CLOUD_WEB_URL"
```

Windows, with `$env:LIAN_CLOUD_WEB_URL` already set:

```powershell
Invoke-WebRequest "$env:LIAN_CLOUD_WEB_URL/install.ps1" -OutFile lian-install.ps1
# Review the downloaded script.
powershell -NoProfile -ExecutionPolicy Bypass -File .\lian-install.ps1 -CloudWebUrl $env:LIAN_CLOUD_WEB_URL
```

The Cloud Web URL only fills in onboarding hints; installation does not sign in or enable sync. A deployed site's `/install.md` is another way to give this runbook to an agent. **GitHub Raw is sufficient when no Cloud Web site exists.**

To self-host Cloud Web, build from a checkout and supply the existing environment variables at runtime:

```sh
docker build -f deploy/Dockerfile -t lian-cloud-web .
docker run --rm -p 127.0.0.1:8080:8080 \
  -e LIAN_SUPABASE_URL -e LIAN_SUPABASE_ANON_KEY lian-cloud-web
```

This container serves the Web client and installer entrypoints on port 8080; it does not run `liand` or host Supabase. Configure your own Supabase project and sign in for synced state. Use only a publishable/anon key in frontend configuration, never a service-role/secret key. Keep the loopback binding for local evaluation; public hosting needs TLS and an explicit deployment configuration. See the [deployment architecture](architecture.md).

## 3. Verify the Installation

The default binary directories are `~/.local/bin` on Linux/macOS and `%LOCALAPPDATA%\Lian\bin` on Windows. Refresh PATH or use the `paths.lian` returned by the installer.

```sh
lian daemon start
lian doctor --json
lian status --json
lian ui
# Foreground TUI in the current terminal:
lian ui --tui
# Browser mode is explicit:
lian ui --web
```

`lian ui` defaults to native desktop. `--tui` runs the packaged TUI in the foreground with inherited stdio, not in a new terminal or via an installed NSH CLI. `lian ui --no-open` / `lian ui --tui --no-open` only print the selected executable path; `lian ui --web --no-open` prints the Local Web URL. A missing UI bundle is an actionable error, not an automatic browser fallback. `LIAN_UI_BIN` and `LIAN_TUI_BIN` select separate desktop and TUI executables respectively (`LIAN_UI_BIN` may be a macOS `.app`).

The daemon uses `http://127.0.0.1:47291`; its health endpoint is `/v1/health`. `doctor` reports diagnostics, while `status` reads real tasks. Investigate any errors rather than treating a successful process spawn as proof of health.

For JSON installations, check `ok`, `platform`, `install_source`, `paths`, and `error`. `configured.daemon_running` means the installer observed daemon health; `configured.native_desktop_bundle` and `configured.tui_bundle` mean those payloads were copied. `paths.tui` reports the TUI path, and `next_commands` includes `lian ui --tui` when it was copied. These are copy observations, not UI launch checks. Dry-run output describes a plan, sets these observations to false, and is **not** a live health check. Endpoints are populated only after health is verified.

Installers report recoverable failures with an error, a concrete solution and the consequences of that solution instead of aborting with a raw stack trace. Optional steps (agent hooks and login autostart) are marked `[FAILED]` in human output and as `failed` under `steps` in JSON (`failures` carries the error/solution/consequences detail); the remaining steps still run. A failed daemon start remains a failed installation (`ok: false`, non-zero exit) but still prints its remediation and summary. `steps` also reports `planned`, `skipped` and `ok` states.

If registration refuses an existing file with `Unowned or modified destination requires inspection`, no files were changed. This commonly happens when upgrading a pre-receipt v0.1.0 installation, whose binaries and common Web files are not owned by a current `.lian-install.json` receipt. The installer's solution is to stop any old daemon, move only the reported conflicting file(s) (for v0.1.0, commonly `bin/lian[.exe]`, `bin/liand[.exe]`, `data/web/index.html` and its `.br`/`.gz` siblings) to a backup outside the install directories, and rerun; or to choose fresh `--bin-dir`/`--data-dir` (`-BinDir`/`-DataDir`) values. Keep a backup: moving old files disables the old version until restored. Leave the rest of the data directory intact so the SQLite database, Spaces, custom plugins and credentials survive. A fresh binary directory leaves the old installation untouched but creates a second copy, so do not point two daemons at one data directory. Legacy hooks or autostart entries may still reference the old path and must be updated separately.

Startup is bounded: installers allow the launcher 20 seconds, leaving time for the CLI's own 10-second readiness budget and child cleanup; they do not wait indefinitely on inherited output pipes. The CLI reuses an existing healthy daemon, and wildcard bind addresses are converted to loopback for local probes. Windows startup preserves PowerShell's filesystem location and performs proxy-free health verification. On failure, inspect `<data_dir>/liand.log`, then retry `lian daemon start`. For a custom directory, use `lian --data-dir <directory> ...` or keep `LIAN_DATA_DIR` set for later CLI commands. Generated Claude Code and Codex hooks explicitly carry the selected directory, including when callbacks run without the installer's environment.

Useful optional commands:

```sh
lian status --waiting
lian watch --ndjson
lian setup claude-code --dry-run
lian setup claude-code
lian setup codex
lian mcp
```

`lian mcp` is a stdio MCP server for task inspection and permitted actions. Hook setup changes agent configuration; run it only when wanted. Cloud sync is separate and optional on desktop: use the Desktop Cloud drawer or `lian cloud login --help`. Do not paste passwords or privileged Supabase keys into logs or shared instructions.

### Optional Local Inbox Adapters — Wave 3 Source

The source packages target the verified contracts of **Claude Code 2.1.288** and **OpenCode 1.19.5**. They are not a published marketplace/package-channel claim and are not enabled by the shell installer. Keep the selected `LIAN_DATA_DIR` and installed CLI on `PATH` consistent across setup and the host.

For Claude Code, explicitly transfer this installation's ordinary Hooks before loading the local plugin from a checkout:

```sh
lian setup claude-code --plugin-hooks
claude --plugin-dir /absolute/path/to/lian/tooling/lian-inbox
# To return this installation to direct Hooks after disabling/exiting the plugin:
lian setup claude-code
```

Plugin and settings Hooks are separate registrations, not automatically deduplicated. The handoff removes only exact ordinary registrations owned by this installation and preserves its **direct native `PermissionRequest`** handler. The plugin never registers another native waiter. Foreign/ambiguous Lian native ownership must be refused before configuration writes; missing/invalid/other-installation plugin markers leave honest MCP-only behavior. See [Lian Inbox setup, bounds and verification scope](../tooling/lian-inbox/README.md).

OpenCode uses the pinned V1 singular `plugin` field and a local absolute package path, with optional absolute `lian_bin`/`data_dir`; see [the exact configuration](../tooling/opencode-lian/README.md). Its adapter observes bounded session/permission metadata, never approves permissions, stops arbitrary processes, imports a model SDK or uploads context. The 1.19.5 host may schedule SDK installation for config directories: native loading remains unverified unless a supported install-free route is actually exercised. Do not silently install dependencies to convert fixture success into host acceptance. Private-daemon fixture checks and actual host startup/load/unload are recorded separately.

### Native Service Lifecycle

Login autostart is opt-in. The installer's `--autostart` / `-Autostart` delegates to `lian daemon install`; use the CLI for subsequent lifecycle operations, not handwritten startup scripts.

```sh
lian daemon install             # Register the login service and start now
# Or register without starting: lian daemon install --no-start
lian daemon status --json
lian daemon restart
lian daemon logs --lines 100
lian daemon logs --follow
# Stop and remove the login service without deleting local data:
lian daemon uninstall
```

`start` and `stop` also work without installing login autostart. Keep the same `LIAN_DATA_DIR` (or `--data-dir`) across installation, service operations, and upgrades.

| OS | Native backend |
| :--- | :--- |
| Linux | `systemd --user`, per-user `liand.service` |
| macOS | LaunchAgent with `launchctl bootstrap` / `bootout`, not legacy `launchctl load -w` |
| Windows | Task Scheduler login task running the daemon without a console; no `.vbs` launcher |

The Wave 3 checkout refuses installation when a legacy `LianDaemon.vbs` Startup entry exists: an unowned file requires inspection and is **not** deleted by name. Windows native verification is still pending. Older Windows CLI binaries (including the published v0.1.1 asset) can fail to record Scheduled Task ownership with `Exception setting "Enabled"` because the exported task XML may omit the default-true `<Enabled>` element; source now normalizes the XML DOM before recording ownership. When that binary is used, the installer marks the autostart step `failed`, continues starting the daemon directly, and explains how to inspect/remove a partial `LianDaemon` task and retry after upgrading to a build containing the fix. On Linux without a user systemd bus, the CLI retains the service configuration and can fall back to direct start/stop. Inspect `installed`, `service_active`, and `health_ok` in status output; an installed unit is not proof of a running service. `logs` reads the daemon log file when present, otherwise the user journal for an installed Linux service.

The Wave 3 upgrade contract captures the selected installation and verifies its receipt, replacement bytes and service ownership before mutation. Only a verified owned running daemon/service is stopped and restarted; generic discovery cannot authorize stopping another installation. Package-managed/immutable installations defer mutating upgrades to their manager. Desktop and TUI are not reopened. Current-source lifecycle acceptance is [still in progress](verification/wave3-linux-20261215/README.md); see [combined updates](#updating-a-combined-installation) for component coordination and coexistence.

### Product Uninstall and Per-Installation Ownership

**Wave 3 source contract; local acceptance is still in progress.** Do not use an unfinished checkpoint build to remove a real installation. The [local verification record](verification/wave3-linux-20261215/README.md) distinguishes implemented source, actual private-fixture checks and unverified platforms.

The installer maintains a private `<bin_dir>/.lian-install.json` receipt for the exact files and additions owned by that installation. A repeat install preserves its identity; matching preexisting unowned files are not silently adopted. The receipt does not contain credentials, transcripts or whole user configuration backups. Persistent PATH additions are exact owned blocks/entries; complete Desktop bundles may have an owned launcher, while headless installation must not create a broken GUI shortcut.

Invoke the **installed copy you intend to remove**:

```sh
lian uninstall --dry-run --json   # Read the bounded plan; no writes or .old cleanup
# Only after inspecting the plan and deciding to remove this installation:
lian uninstall --yes
```

The plan distinguishes `removable`, `retained`, `blocked`, `manager_deferred` and `user_data_retained`, with `ok`/`dry_run` status. Missing or invalid ownership refuses product deletion; a conflicting data directory or remote endpoint cannot retarget another installation. Removal rechecks exact file type/size/hash and ancestry, preserves changed/unowned/second-installation files, and rolls back only unchanged owned PATH, launcher and Hook entries. It never restores an entire old config.

User DB/WAL, remixed Spaces, capsules, credentials and logs remain by default; there is no purge or manager-bypass option. Only a freshly verified owned local daemon/service may be stopped gracefully. Windows locked-executable removal must be deferred/reported when necessary, not claimed complete without native verification. Package-managed/immutable installations defer removal and mutating upgrades to their manager; safe `lian upgrade --check` remains inspection rather than permission to overwrite manager files.

`lian daemon uninstall` removes the login service; **it is not product uninstall** and does not remove the CLI or user data.

## 4. Install from a Local Source Checkout

The default installer now selects releases from **`junjiepro/lian`**, even when run inside a checkout. Source builds therefore require an explicit source flag and a Rust toolchain:

```sh
git clone https://github.com/junjiepro/lian.git
cd lian
sh scripts/install.sh --from-source --non-interactive --start --json
```

Windows, from the checkout:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1 -FromSource -NonInteractive -Start -Json
```

**Current-source GNU/Linux build requirement:** default release CLI/daemon builds use lossless `DT_RELR` relative-relocation packing and require **glibc 2.36+** plus a linker supporting `-z pack-relative-relocs`. This is an explicit compatibility change for this checkout, not a claim about already-published assets or UI dependencies. Windows/macOS and debug builds are unchanged. For an older GNU environment, use `LIAN_PACK_RELOCATIONS=0 sh scripts/install.sh --from-source --non-interactive --start --json` (or prefix the source `cargo build` command with that variable); an unpacked build is not promised to meet the same release-size gate. Packed binaries are not supported on older GNU loaders. The [local record](verification/wave3-linux-20261215/README.md) reports actual builds separately.

Use `--with-web` / `-WithWeb` with an installed NSH **v0.9.0** CLI to package Local Web assets from source. The source installers reject a different NSH version before building/installing binaries when Web packaging is selected. Use the [official NSH installer](https://nsh.dev/docs/installation.md) with `NSH_VERSION=v0.9.0` to upgrade, and `nsh component add tui web` to install matching target runtimes. It is not necessary for a release archive that already contains the bundle. Source installation builds only the Rust binaries and optional Web assets; it does **not** install NSH or a Rust toolchain, or automatically build/install native desktop or TUI. From `app/`, manually use `nsh package --target windows|linux|macos` for your desktop target. From the checkout root, use `nsh package app --target tui --out app/.nsh/out/tui` for TUI. Point `LIAN_UI_BIN` / `LIAN_TUI_BIN` to the corresponding executable (or desktop `.app`), retaining the entire package alongside it.

| POSIX flag | PowerShell flag | Purpose |
| :--- | :--- | :--- |
| `--from-release` | `-FromRelease` | Download a release; this is the normal default |
| `--from-source` | `-FromSource` | Build from the local checkout |
| `--repo junjiepro/lian` | `-Repo junjiepro/lian` | Select the release repository explicitly |
| `--version v0.1.1` | `-Version v0.1.1` | Select a complete release tag |
| `--bin-dir` | `-BinDir` | Change the binary destination |
| `--data-dir` | `-DataDir` | Change the installed plugin/Web/desktop/TUI data directory |
| `--dry-run` | `-DryRun` | Preview without modifying the system |
| `--setup-hooks` / `--no-setup-hooks` | `-SetupHooks` / `-NoSetupHooks` | Control agent hook setup |
| `--start` / `--no-start` | `-Start` / `-NoStart` | Control daemon startup |
| `--autostart` | `-Autostart` | Opt into login startup |
| `--cloud-web-url` | `-CloudWebUrl` | Set an optional Cloud Web onboarding URL |

`--repo` / `-Repo` overrides `LIAN_RELEASE_REPO`, which overrides the built-in `junjiepro/lian` default. A fork must publish the same `lian-<tag>-<target>` archive and `.sha256` naming contract.

## 5. Desktop, TUI, Android, and iOS

### Headless Server archive

**`lian-headless-<tag>-<target>`** contains only `lian[.exe]`, `liand[.exe]`, `plugins/`, and eight starter `spaces/` plus their catalog. Windows targets use `.zip`; Linux/macOS use `.tar.gz`, each with a `.sha256` sidecar. Targets cover Linux x86-64/ARM64, Windows x86-64/ARM64, and macOS Intel/ARM64. The recorded Linux x86-64 archive is **4.8 MB**; see [benchmarks](benchmarks.md) for the build and measurement method.

Use it for a server or CLI/daemon-only installation. Verify the sidecar, extract it, and preserve the adjacent `plugins/` and `spaces/` directories so the daemon can discover them. If moving starter Spaces elsewhere, set `LIAN_BUILTIN_SPACES_DIR` before starting/installing the service. User remixes remain in `<data_dir>/spaces`; do not replace that directory with bundled starters.

Headless archives do **not** contain Desktop, TUI, or Web assets. `lian ui` needs a separately installed UI bundle. The shell installers still select the combined archive; package manifests use headless assets. The default `lian upgrade` feed still points to combined archives, but the Wave 3 contract limits mutation to the selected receipt-owned scope: it does not authorize adoption of missing/unowned GUI trees. For a package-managed deployment, use its manager; keep headless and combined installation choices explicit.

### Combined bundle and launch modes

The recommended desktop download is **`lian-<tag>-<target>`**, covering Linux x86-64/ARM64, Windows x86-64/ARM64, and macOS Intel/ARM64. Windows combined archives are `.zip`; Linux/macOS targets use `.tar.gz`. Each contains `lian[.exe]`, `liand[.exe]`, `plugins/`, `spaces/`, `web/`, `desktop/`, and `tui/`.

The release installers copy the complete desktop and TUI payloads into `<data_dir>/desktop` and `<data_dir>/tui`, separately from the CLI binaries. Keep all adjacent `nsh/`, metadata, bytecode, and resources; copying just an executable is insufficient. An older archive missing `desktop/` or `tui/` cannot add that component; absent legacy TUI does **not** delete an existing `<data_dir>/tui`.

- **Desktop:** `lian ui` launches `<data_dir>/desktop/Lian/Lian.exe` on Windows, `.../Lian/Lian` on Linux, or `.../Lian.app` on macOS. A directly unpacked combined archive also works via its executable-adjacent `desktop/`. macOS desktop is universal Intel + Apple Silicon; Linux x86-64/ARM64 needs the GTK runtime described in the [NSH installation guide](https://nsh.dev/docs/installation.md).
- **TUI:** `lian ui --tui` launches `<data_dir>/tui/Lian/lian-tui.exe` on Windows or `.../Lian/lian-tui` elsewhere, in the current terminal with inherited stdio. A directly unpacked combined archive uses its adjacent `tui/`. Combined assembly renames only the host, retaining its complete resources, so older recursive upgraders cannot mistake it for the CLI. Official NSH intermediate packages still use `Lian/lian[.exe]`; the CLI also discovers that legacy layout. The TUI bundle matches the target architecture and runs without an installed NSH CLI.
- **Keep bundles separate:** do not flatten native `Lian.exe` beside CLI `lian.exe` on Windows, or TUI `lian[.exe]` beside the CLI on any platform. Preserve the full `desktop/` and `tui/` directory trees.
- **Local Web:** `lian ui --web` opens the bundled, zero-login local UI. Deployed Cloud Web is a different mode and requires cloud login.

Desktop and TUI startup receive the CLI's actual `--url` or `daemon.json` endpoint, preserving HTTP/HTTPS and any path prefix. Desktop close keeps the tray application alive; `lian ui` restores and focuses Dashboard. Windows/Linux second-instance forwarding also applies a newly selected endpoint. On macOS, quit an already-running desktop before changing its endpoint: Launch Services' environment handoff applies at launch, not to an existing process.

TUI's intermediate `.tar.gz` packages (including Windows) are Actions artifacts used to assemble the six combined releases, **not extra standalone TUI release attachments**. Versioned `Lian-...` native-only desktop archives remain in [GitHub Releases](https://github.com/junjiepro/lian/releases) for manual installation and the current native updater. The desktop/server installers do not install phone applications.

### Updating a combined installation

Two independent update paths exist; they do not synchronize all installed copies:

| Update path | Manifest | What it updates |
| :--- | :--- | :--- |
| `lian upgrade` | Canonical `daemon-manifest.json`, default repository `junjiepro/lian`; `daemon-latest.json` is an alias for older clients | Updates the selected receipt's already-owned CLI/daemon, shipped bundle files, plugins and built-in Spaces; unowned/modified destinations refuse mutation. Restarts only its previously verified running daemon/service, not the GUI. Package-managed/immutable installs defer mutation to their manager |
| Desktop **Check for Updates…** / NSH updater | Native-only `latest.json` | Only the running desktop copy, even when that copy was installed from a combined archive; not CLI, daemon, Web, or TUI |

For a coordinated combined update, the safest procedure is:

1. Exit the TUI, then choose **Quit** in the desktop tray menu. Closing the dashboard only hides it to the tray.
2. Run `lian upgrade --check` to inspect availability, then `lian upgrade` (or select a release with `--version <tag>`). Keep the same `LIAN_DATA_DIR` if you use a custom installation.
3. Check the result and `lian doctor --json`. Upgrade JSON reports `desktop_updated` and `tui_updated` for bundle updates, not running UI state. Archive SHA-256 hashes are always checked. Release manifests are signed when `LIAN_RELEASE_SIGNING_KEY` is configured and published unsigned otherwise. The CLI requires the pinned Ed25519 manifest signature by default; explicit fork keys are supported, and `--allow-unsigned` is a development-only opt-in. This is distinct from initial shell-install checksum verification and native NSH signing.
4. Reopen with `lian ui` or `lian ui --tui`. The CLI does **not** restart the desktop GUI for you.

**Current Wave 3 source scope:** upgrade updates only exact already-owned shipped files within the selected receipt's binary/data roots; it does not recursively merge a generic tree or adopt missing/unowned Desktop/TUI/Web/plugin/Space destinations. User `<data_dir>/spaces` remixes and unrelated files remain separate. `LIAN_UI_BIN` / `LIAN_TUI_BIN` selections are not silently redirected: an independent unowned/changed copy requires its own native channel or explicit installation, even when its path lies below a generic UI directory. Keep the selected data root consistent and inspect reported paths/results. Prior binary/receipt/recovery state is retained through new-daemon startup/version validation; a failed verified restart attempts exact prior-state restoration, while unknown exit or recovery failure retains assets and reports failure. This is not an atomic all-components transaction. Avoid native and CLI updates concurrently; [current-source runtime acceptance](verification/wave3-linux-20261215/README.md) is still in progress.

**Same-version reapplication / missing components:** default `lian upgrade` remains a same-version no-op. The Wave 3 source adds explicit `lian upgrade --reinstall` to reapply the verified selected release to its already-owned scope; it conflicts with `--check`, never permits downgrade and bypasses no signature, manager, modified-file, ownership or executable check. It cannot adopt missing/unowned GUI bundles. Adding those components requires an explicit current combined installer with validated per-file registration, not a force-upgrade. Older clients without this flag also need the explicit installer route. Quit the desktop and TUI before either operation; do not use an unfinished checkpoint to repair a real installation.

### Duplicate installations and a combined-only release

Unpacking a combined archive and a native-only archive into different directories leaves **two GUI copies on disk**, not one automatically deduplicated installation. Under the same user and default configuration, they normally connect to the same daemon and share NSH storage keyed by app ID **`dev.lian.app`**; different paths do not imply isolated settings or task data.

On Windows/Linux, single-instance forwarding can send a launch to the already-running older copy, so launching the new path may not switch versions. Do not assume macOS guarantees a single instance across different paths. Pick one desktop copy, quit the old tray process, and inspect `lian ui --no-open` / `LIAN_UI_BIN` before reopening; remove an unwanted package only after confirming which copy you use. Each native updater updates its running copy, not every copy on disk.

**One recommended combined installer does not mean combined-only release assets.** Native-only archives and `latest.json` remain required by the NSH updater's package format and restart flow. Deleting those archives or pointing the native updater only at combined archives breaks that update path. Phase 4 CLI service/component coordination does not migrate the NSH native updater to a combined-archive format; that format migration is not implemented.

### Mobile downloads

- **Android:** download `Lian.apk` and allow installation from the chosen download source. It targets Android 8 / API 26 and newer. Without release signing secrets, the APK is debug-signed and suitable for trying the app, not store publication. Different CI debug keys can prevent in-place upgrades; use a persistent signing key for ongoing distribution.
- **iOS:** a signed `Lian.ipa` is produced only with matching Apple signing material. Whether it can be installed depends on its provisioning profile. Without signing secrets, Release provides `Lian-<tag>-ios-unsigned.zip`, containing an unsigned device `.app` for development; **it is not directly installable on a normal iPhone/iPad**. iOS requires iOS 15 or newer.
- **Mobile companion:** configure the cloud connection in the app. Installing the daemon is not the same as enabling optional cloud sync.

### NSH v0.9.0 development

From `app/`, with the project's pinned NSH **v0.9.0** and target prerequisites installed:

```sh
nsh check
nsh build
nsh test
nsh run
nsh run --target tui
# Standalone TUI bundle; preserve its adjacent runtime files:
nsh package --target tui --out .nsh/out/tui
nsh run --target web
nsh package --target android
# On macOS with Xcode:
nsh package --target ios
```

For a manually packaged TUI, set `LIAN_TUI_BIN` to the resulting `Lian/lian[.exe]` to use it through `lian ui --tui`; source installation does not automatically install it. See [Android prerequisites](https://nsh.dev/docs/android.md) and [iOS prerequisites](https://nsh.dev/docs/ios.md). Release uses Ubuntu + JDK/Android SDK for Android, and Intel macOS + Xcode for iOS; it does not require an ARM-hosted runner.

The iOS Release job supplies a checksum-verified same-version ARM64 device runtime through `NSH_RUNTIME` on its Intel host and verifies the device runner's architecture before packaging it without execution. Revalidate runtime assumptions when changing NSH versions or adding Rust extensions; do not substitute a simulator app for the device app.

## 6. Mobile Release Signing

Set these in **junjiepro/lian → Settings → Secrets and variables → Actions**. Never commit keystores, private keys, passwords, or provisioning material into the repository.

### Android

| Secret | Content |
| :--- | :--- |
| `LIAN_ANDROID_KEYSTORE_BASE64` | Base64-encoded persistent signing keystore |
| `LIAN_ANDROID_KEYSTORE_PASSWORD` | Keystore password |
| `LIAN_ANDROID_KEY_ALIAS` | Signing key alias |

All three must be configured together. Without them, the build produces a debug-signed APK. Partial configuration fails rather than silently switching signing identity. Store submission and Play upload are separate from this APK release workflow.

### iOS

| Secret | Content |
| :--- | :--- |
| `LIAN_IOS_CERTIFICATE_BASE64` | Base64-encoded password-protected Apple `.p12`, including its private key |
| `LIAN_IOS_CERTIFICATE_PASSWORD` | `.p12` password |
| `LIAN_IOS_PROVISIONING_PROFILE_BASE64` | Base64-encoded matching `.mobileprovision` |
| `LIAN_IOS_SIGNING_IDENTITY` | Signing identity available in the certificate |

All four must be configured together. The profile must cover bundle ID **`dev.lian.app`** and the application's entitlements. Development/Ad Hoc profiles require the appropriate device coverage; App Store profiles are for TestFlight/App Store processing, not general side-loading. Confirm the intended distribution scope before publishing signed IPAs.

The workflow uses a temporary unlocked keychain, removes signing files afterward, and uploads only packaged app artifacts. No Apple ID login or App Store Connect upload is performed. With no signing secrets it publishes the explicitly labeled unsigned development ZIP; partial signing configuration fails clearly.

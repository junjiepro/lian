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

`packaging/` contains **release templates** for Homebrew, Winget, Scoop, and AUR, plus a source-building Nix flake. A successful Phase 4 Release renders the version and headless-archive checksums into `lian.rb`, the three `junjiepro.Lian*.yaml` files, `lian.json`, and `PKGBUILD`. Use those rendered release files, not templates containing `RELEASE_SHA256_*`. These definitions do not prove that a public tap, Scoop bucket, Winget listing, AUR entry, or crates.io package has been published.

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

If the local tap already exists, skip `tap-new`. No remote `lian/local` repository is assumed. Homebrew installs `lian` and `liand`, plus `plugins/` and `spaces/` in its package share directory. For Native Service Manager use, export `LIAN_BUILTIN_SPACES_DIR="$(brew --prefix lian/local/lian)/share/lian/spaces"` before `lian daemon install`. Alternatively, `brew services start lian/local/lian` opts into Homebrew's service with its package working directory; do not run both service managers for the same data directory.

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

The package name is `lian-bin`. `yay -S lian-bin` applies only after an AUR entry has actually been published. The Nix flake builds this workspace from source and includes plugins and starter Spaces; it is not a headless binary download. A source-only preview is `nix run ./packaging/nix#lian -- --help`.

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

Windows service installation removes the legacy `LianDaemon.vbs` startup file if present. On Linux without a user systemd bus, the CLI retains the service configuration and can fall back to direct start/stop. Inspect `installed`, `service_active`, and `health_ok` in status output; an installed unit is not proof of a running service. `logs` reads the daemon log file when present, otherwise the user journal for an installed Linux service.

`lian upgrade` stops the service manager before replacing daemon binaries, preventing automatic respawn during the swap, then restarts a previously running daemon. It does not reopen Desktop or TUI. See [combined updates](#updating-a-combined-installation) for component coordination and coexistence.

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

Use `--with-web` / `-WithWeb` with an installed NSH **v0.9.0** CLI to package Local Web assets from source. The source installers reject a different NSH version before building/installing binaries when Web packaging is selected. Use the [official NSH installer](https://nsh.dev/docs/installation.md) with `NSH_VERSION=v0.9.0` to upgrade, and `nsh component add tui web` to install matching target runtimes. It is not necessary for a release archive that already contains the bundle. Source installation builds only the Rust binaries and optional Web assets; it does **not** install NSH or a Rust toolchain, or automatically build/install native desktop or TUI. From `app/`, manually use `nsh package --target windows|linux|macos` for your desktop target. From the checkout root, use `nsh package app --target tui --out app/.nsh/out/tui` for TUI. Point `LIAN_UI_BIN` / `LIAN_TUI_BIN` to the corresponding executable (or desktop `.app`), retaining the entire package alongside it.

| POSIX flag | PowerShell flag | Purpose |
| :--- | :--- | :--- |
| `--from-release` | `-FromRelease` | Download a release; this is the normal default |
| `--from-source` | `-FromSource` | Build from the local checkout |
| `--repo junjiepro/lian` | `-Repo junjiepro/lian` | Select the release repository explicitly |
| `--version v0.1.0` | `-Version v0.1.0` | Select a complete release tag |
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

Headless archives do **not** contain Desktop, TUI, or Web assets. `lian ui` needs a separately installed UI bundle. The shell installers still select the combined archive; package manifests use headless assets. The default `lian upgrade` feed still points to combined archives and can add UI bundles; for a headless-only or package-managed deployment, use the package manager or replace the checksum-verified headless package with the daemon stopped.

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
| `lian upgrade` | Canonical `daemon-manifest.json`, default repository `junjiepro/lian`; `daemon-latest.json` is an alias for older clients | CLI + daemon, managed Desktop/TUI/Web bundles, plugins, and built-in Spaces; coordinates separate selected UI copies when compatible bundles are shipped; restarts a previously running `liand` through its service manager, not the GUI |
| Desktop **Check for Updates…** / NSH updater | Native-only `latest.json` | Only the running desktop copy, even when that copy was installed from a combined archive; not CLI, daemon, Web, or TUI |

For a coordinated combined update, the safest procedure is:

1. Exit the TUI, then choose **Quit** in the desktop tray menu. Closing the dashboard only hides it to the tray.
2. Run `lian upgrade --check` to inspect availability, then `lian upgrade` (or select a release with `--version <tag>`). Keep the same `LIAN_DATA_DIR` if you use a custom installation.
3. Check the result and `lian doctor --json`. Upgrade JSON reports `desktop_updated` and `tui_updated` for bundle updates, not running UI state. Archive SHA-256 hashes are always checked; manifest signatures are optional, with verification when configured.
4. Reopen with `lian ui` or `lian ui --tui`. The CLI does **not** restart the desktop GUI for you.

`lian upgrade` merges bundled plugins into `<data_dir>/plugins` and starter Spaces beside the daemon (or into the configured `LIAN_BUILTIN_SPACES_DIR`), keeping user `<data_dir>/spaces` remixes separate. It preserves `LIAN_UI_BIN` / `LIAN_TUI_BIN` selections and updates compatible separate copies when their bundles are shipped; it does not silently redirect you to a different copy. Quit those copies first and inspect the reported paths/results. It does not provide an atomic all-components transaction. Avoid native and CLI updates concurrently.

**Repair / older clients:** a same-version `lian upgrade` does not repair missing desktop/TUI/Web components. Re-run the installer with a current combined package containing them, even if the CLI already reports that version. This also covers an earlier upgrade by a CLI that ignored UI bundles. Quit the desktop and TUI before reinstalling.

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

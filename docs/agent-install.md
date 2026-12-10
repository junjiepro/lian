# Lian (涟) — Installation Guide

Lian is a local-first status hub for coding agents, CLI tasks, and machine health. The guided installers install **`liand` + `lian`, built-in plugins, and the bundled Local Web UI** from [junjiepro/lian](https://github.com/junjiepro/lian). They do not require Rust, a Git checkout, a Cloud Web deployment, or an account for a normal release installation.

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

## 3. Verify the Installation

The default binary directories are `~/.local/bin` on Linux/macOS and `%LOCALAPPDATA%\Lian\bin` on Windows. Refresh PATH or use the `paths.lian` returned by the installer.

```sh
lian daemon start
lian doctor --json
lian status --json
lian ui --web
```

The daemon uses `http://127.0.0.1:47291`; its health endpoint is `/v1/health`. `doctor` reports diagnostics, while `status` reads real tasks. Investigate any errors rather than treating a successful process spawn as proof of health.

For JSON installations, check `ok`, `platform`, `install_source`, and `paths`. `configured.daemon_running` records the installer's start attempt; dry-run output describes planned actions and is **not** a live health check.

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

Use `--with-web` / `-WithWeb` with an installed NSH CLI to package Local Web assets from source. It is not necessary for a release archive that already contains the bundle. The installer does not install NSH or a Rust toolchain for you.

| POSIX flag | PowerShell flag | Purpose |
| :--- | :--- | :--- |
| `--from-release` | `-FromRelease` | Download a release; this is the normal default |
| `--from-source` | `-FromSource` | Build from the local checkout |
| `--repo junjiepro/lian` | `-Repo junjiepro/lian` | Select the release repository explicitly |
| `--version v0.1.0` | `-Version v0.1.0` | Select a complete release tag |
| `--bin-dir` | `-BinDir` | Change the binary destination |
| `--data-dir` | `-DataDir` | Change the installed plugin/Web asset directory |
| `--dry-run` | `-DryRun` | Preview without modifying the system |
| `--setup-hooks` / `--no-setup-hooks` | `-SetupHooks` / `-NoSetupHooks` | Control agent hook setup |
| `--start` / `--no-start` | `-Start` / `-NoStart` | Control daemon startup |
| `--autostart` | `-Autostart` | Opt into login startup |
| `--cloud-web-url` | `-CloudWebUrl` | Set an optional Cloud Web onboarding URL |

`--repo` / `-Repo` overrides `LIAN_RELEASE_REPO`, which overrides the built-in `junjiepro/lian` default. A fork must publish the same `lian-<tag>-<target>` archive and `.sha256` naming contract.

## 5. Desktop, TUI, Android, and iOS

The shell/PowerShell installers install the **desktop/server daemon and CLI**, not phone applications or the native desktop app. Download native app packages separately from [GitHub Releases](https://github.com/junjiepro/lian/releases).

- **Desktop:** choose the NSH archive matching Windows, Linux, or macOS. macOS is a universal Intel + Apple Silicon application. Linux native UI needs the GTK runtime described in the [NSH installation guide](https://nsh.dev/docs/installation.md).
- **Local Web:** `lian ui --web` opens the bundled, zero-login local UI. Deployed Cloud Web is a different mode and requires cloud login.
- **Android:** download `Lian.apk` and allow installation from the chosen download source. It targets Android 8 / API 26 and newer. Without release signing secrets, the APK is debug-signed and suitable for trying the app, not store publication. Different CI debug keys can prevent in-place upgrades; use a persistent signing key for ongoing distribution.
- **iOS:** a signed `Lian.ipa` is produced only with matching Apple signing material. Whether it can be installed depends on its provisioning profile. Without signing secrets, Release provides `Lian-<tag>-ios-unsigned.zip`, containing an unsigned device `.app` for development; **it is not directly installable on a normal iPhone/iPad**. iOS requires iOS 15 or newer.
- **Mobile companion:** configure the cloud connection in the app. Installing the daemon is not the same as enabling optional cloud sync.

For development with NSH **0.8.1**, from `app/`:

```sh
nsh run
nsh run --target tui
nsh run --target web
nsh package --target android
# On macOS with Xcode:
nsh package --target ios
```

See [Android prerequisites](https://nsh.dev/docs/android.md) and [iOS prerequisites](https://nsh.dev/docs/ios.md). Release uses Ubuntu + JDK/Android SDK for Android, and Intel macOS + Xcode for iOS; it does not require an ARM-hosted runner.

NSH 0.8.1's Intel iOS component contains simulator/Catalyst runtimes but omits the device runner `ios/iphoneos/nsh-ios-app`. The iOS Release job downloads the same-version ARM64 component, verifies its SHA-256 checksum and device-runner architecture, and passes its runtime directory through `NSH_RUNTIME`. The Intel host packages this prebuilt device binary without executing it; it does not substitute a simulator app. This is a compatibility workaround for the current TSX app and should be revisited when updating NSH or adding Rust extensions.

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

<#
.SYNOPSIS
  Lian (涟) Guided Installer for Windows (Human Interactive + AI Agent Non-Interactive JSON)

.EXAMPLE
  # Download from GitHub, review the script, then run it:
  Invoke-WebRequest https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 -OutFile lian-install.ps1
  pwsh -ExecutionPolicy Bypass -File .\lian-install.ps1

.EXAMPLE
  # AI Agent deterministic, zero-prompt, JSON output after reviewing the script:
  pwsh -ExecutionPolicy Bypass -File .\lian-install.ps1 -NonInteractive -SetupHooks -Start -Json

.EXAMPLE
  # Preview a local source installation:
  pwsh -ExecutionPolicy Bypass -File scripts\install.ps1 -FromSource -DryRun -NonInteractive -Json

.NOTES
  Repository: https://github.com/junjiepro/lian
  Guide: https://raw.githubusercontent.com/junjiepro/lian/main/docs/agent-install.md
  Cloud Web deployments also serve /install.ps1 and /install.md.
#>

[CmdletBinding()]
param(
  [switch]$FromSource,
  [switch]$FromRelease,
  [string]$Repo = "",
  [string]$Version = $(if ($env:LIAN_VERSION) { $env:LIAN_VERSION } else { "latest" }),
  [string]$BinDir = $(if ($env:LIAN_BIN_DIR) { $env:LIAN_BIN_DIR } else { Join-Path $env:LOCALAPPDATA "Lian\bin" }),
  [string]$DataDir = $(if ($env:LIAN_DATA_DIR) { $env:LIAN_DATA_DIR } else { Join-Path $HOME ".lian" }),
  [switch]$SetupHooks,
  [switch]$NoSetupHooks,
  [switch]$Start,
  [switch]$NoStart,
  [switch]$Autostart,
  [switch]$WithWeb,
  [string]$CloudWebUrl = "",
  [switch]$NonInteractive,
  [switch]$Json,
  [switch]$DryRun
)

$ErrorActionPreference = "Stop"
# Canonical release repository; -Repo / LIAN_RELEASE_REPO can override it.
$DefaultReleaseRepo = "junjiepro/lian"
$DefaultCloudWebUrl = ""
if (-not $Repo) { $Repo = if ($env:LIAN_RELEASE_REPO) { $env:LIAN_RELEASE_REPO } else { $DefaultReleaseRepo } }
if (-not $CloudWebUrl) { $CloudWebUrl = if ($env:LIAN_CLOUD_WEB_URL) { $env:LIAN_CLOUD_WEB_URL } else { $DefaultCloudWebUrl } }
if ($Json) { $NonInteractive = $true }

function Write-Step([string]$Msg) {
  if (-not $Json) { Write-Host "`n==> $Msg" -ForegroundColor Cyan }
}
function Write-Ok([string]$Msg) {
  if (-not $Json) { Write-Host "  [OK] $Msg" -ForegroundColor Green }
}
function Write-Note([string]$Msg) {
  if (-not $Json) { Write-Host "  $Msg" }
}
function Ask-YesNo([string]$Prompt, [bool]$DefaultYes = $true) {
  if ($NonInteractive) { return $DefaultYes }
  $suffix = if ($DefaultYes) { "[Y/n]" } else { "[y/N]" }
  $ans = Read-Host "$Prompt $suffix"
  if ([string]::IsNullOrWhiteSpace($ans)) { return $DefaultYes }
  return $ans.Trim().ToLowerInvariant().StartsWith("y")
}

# Detect architecture & local git checkout
$archRaw = $env:PROCESSOR_ARCHITECTURE
$arch = switch -Regex ($archRaw) {
  "ARM64" { "aarch64" }
  default { "x86_64" }
}
$target = "$arch-pc-windows-msvc"

$repoRoot = $null
if ($PSScriptRoot) {
  $candidate = Split-Path -Parent $PSScriptRoot
  if ((Test-Path (Join-Path $candidate "Cargo.toml")) -and (Test-Path (Join-Path $candidate "crates\liand"))) {
    $repoRoot = $candidate
  }
}
if (-not $repoRoot -and (Test-Path ".\Cargo.toml") -and (Test-Path ".\crates\liand")) {
  $repoRoot = (Get-Location).Path
}

$installSource = "auto"
if ($FromSource) { $installSource = "source" }
elseif ($FromRelease) { $installSource = "release" }
elseif ($repoRoot -and -not $Repo) { $installSource = "source" }
elseif ($Repo) { $installSource = "release" }
elseif ($repoRoot) { $installSource = "source" }
else {
  $err = "Specify -Repo <owner/repo> for release download, or run inside a Lian git checkout (-FromSource)."
  if ($Json) { @{ ok = $false; error = $err } | ConvertTo-Json -Compress; exit 1 }
  throw $err
}

# Detect local developer & AI tools
$hasClaude = [bool]((Get-Command claude -ErrorAction SilentlyContinue) -or (Test-Path (Join-Path $HOME ".claude")))
$codexHome = if ($env:CODEX_HOME) { $env:CODEX_HOME } else { Join-Path $HOME ".codex" }
$hasCodex  = [bool]((Get-Command codex -ErrorAction SilentlyContinue) -or (Test-Path $codexHome))
$hasOrca   = [bool]((Get-Command orca -ErrorAction SilentlyContinue) -or (Test-Path (Join-Path $HOME ".orca")))
$hasDocker = [bool](Get-Command docker -ErrorAction SilentlyContinue)
$hasNsh    = [bool](Get-Command nsh -ErrorAction SilentlyContinue)
$hasCargo  = [bool](Get-Command cargo -ErrorAction SilentlyContinue)

Write-Step "Lian (涟) Windows Installer"
Write-Note "Platform : windows/$arch ($target)"
Write-Note "Mode     : $installSource$(if ($DryRun) { ' [dry-run]' })"
Write-Note "Binaries : $BinDir"
Write-Note "Data dir : $DataDir"
Write-Note "Detected : claude=$hasClaude codex=$hasCodex orca=$hasOrca docker=$hasDocker nsh=$hasNsh"

$liandExe = Join-Path $BinDir "liand.exe"
$lianExe  = Join-Path $BinDir "lian.exe"
$webInstalled = $false
$hooksClaude = $false
$hooksCodex = $false
$autostartInstalled = $false
$daemonRunning = $false

# Install binaries
if ($installSource -eq "source") {
  if (-not $hasCargo) { throw "Rust toolchain (cargo) not found. Install via https://rustup.rs first." }
  Write-Step "Building liand.exe & lian.exe from source ($repoRoot)"
  if ($DryRun) {
    Write-Ok "[dry-run] cargo build --release --workspace"
    Write-Ok "[dry-run] copy target\release\{liand,lian}.exe -> $BinDir"
  } else {
    New-Item -ItemType Directory -Force -Path $BinDir, (Join-Path $DataDir "plugins") | Out-Null
    & cargo build --release --workspace --manifest-path (Join-Path $repoRoot "Cargo.toml")
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    Copy-Item -Force (Join-Path $repoRoot "target\release\liand.exe") $liandExe
    Copy-Item -Force (Join-Path $repoRoot "target\release\lian.exe") $lianExe
    $pluginsSrc = Join-Path $repoRoot "plugins"
    if (Test-Path $pluginsSrc) {
      Copy-Item -Recurse -Force (Join-Path $pluginsSrc "*") (Join-Path $DataDir "plugins")
    }
    Write-Ok "Installed $liandExe and $lianExe"
  }

  if (($WithWeb -or (-not $NonInteractive -and $hasNsh)) -and $hasNsh -and (Test-Path (Join-Path $repoRoot "app"))) {
    Write-Step "Packaging Local Web bundle (nsh package --target web)"
    $webDest = Join-Path $DataDir "web"
    if ($DryRun) {
      Write-Ok "[dry-run] nsh package --target web -o $webDest"
      $webInstalled = $true
    } else {
      Push-Location (Join-Path $repoRoot "app")
      try {
        & nsh package --target web -o $webDest
        if ($LASTEXITCODE -eq 0) { $webInstalled = $true; Write-Ok "Installed Local Web bundle to $webDest" }
      } finally { Pop-Location }
    }
  }
} else {
  $releaseTag = $Version
  if ($Version -eq "latest") {
    if ($DryRun) {
      $releaseTag = "<latest-tag>"
      Write-Ok "[dry-run] resolve latest tag from https://api.github.com/repos/$Repo/releases/latest"
    } else {
      $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ Accept = "application/vnd.github+json" }
      $releaseTag = $release.tag_name
    }
  }
  if (-not $releaseTag -or $releaseTag.Contains("/")) { throw "GitHub did not return a supported release tag for $Repo." }
  $baseUrl = "https://github.com/$Repo/releases/download/$releaseTag"
  $archive = "lian-$releaseTag-$target.zip"
  $url = "$baseUrl/$archive"
  $checksumUrl = "$url.sha256"

  Write-Step "Downloading $archive from $Repo ($Version)"
  if ($DryRun) {
    Write-Ok "[dry-run] Invoke-WebRequest $url"
    Write-Ok "[dry-run] verify SHA-256 against $checksumUrl"
    Write-Ok "[dry-run] extract liand.exe & lian.exe -> $BinDir"
  } else {
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("lian-install-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    try {
      $zipPath = Join-Path $tmp $archive
      Invoke-WebRequest -Uri $url -OutFile $zipPath -UseBasicParsing
      $chkPath = Join-Path $tmp "archive.sha256"
      Invoke-WebRequest -Uri $checksumUrl -OutFile $chkPath -UseBasicParsing
      $expected = ((Get-Content -Raw $chkPath).Trim() -split '\s+')[0].ToLowerInvariant()
      if ($expected -notmatch '^[0-9a-f]{64}$') { throw "Invalid SHA-256 file for $archive." }
      $actual = (Get-FileHash -Algorithm SHA256 -Path $zipPath).Hash.ToLowerInvariant()
      if ($actual -ne $expected) { throw "SHA-256 mismatch: expected $expected, got $actual" }
      Write-Ok "Verified SHA-256 checksum"

      $extractDir = Join-Path $tmp "extract"
      Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force
      New-Item -ItemType Directory -Force -Path $BinDir, (Join-Path $DataDir "plugins") | Out-Null

      $foundLiand = Get-ChildItem -Path $extractDir -Recurse -Filter "liand.exe" | Select-Object -First 1
      $foundLian  = Get-ChildItem -Path $extractDir -Recurse -Filter "lian.exe"  | Select-Object -First 1
      if (-not $foundLiand -or -not $foundLian) { throw "Archive missing liand.exe or lian.exe" }

      Copy-Item -Force $foundLiand.FullName $liandExe
      Copy-Item -Force $foundLian.FullName $lianExe
      Write-Ok "Installed $liandExe and $lianExe"

      $foundPlugins = Get-ChildItem -Path $extractDir -Recurse -Directory -Filter "plugins" | Select-Object -First 1
      if ($foundPlugins) {
        Copy-Item -Recurse -Force (Join-Path $foundPlugins.FullName "*") (Join-Path $DataDir "plugins")
      }
      $foundWeb = Get-ChildItem -Path $extractDir -Recurse -Directory -Filter "web" | Select-Object -First 1
      if ($foundWeb) {
        $webDest = Join-Path $DataDir "web"
        if (Test-Path $webDest) { Remove-Item -Recurse -Force $webDest }
        Copy-Item -Recurse -Force $foundWeb.FullName $webDest
        $webInstalled = $true
        Write-Ok "Installed Local Web bundle to $webDest"
      }
    } finally {
      Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }
  }
}

# Add BinDir to User PATH if missing
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not $userPath) { $userPath = "" }
$pathEntries = $userPath -split ';' | Where-Object { $_ -ne "" }
if ($pathEntries -notcontains $BinDir) {
  if ($DryRun) {
    Write-Ok "[dry-run] Add $BinDir to User PATH"
  } else {
    $newPath = ($pathEntries + $BinDir) -join ';'
    [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
    $env:Path = "$BinDir;$env:Path"
    Write-Ok "Added $BinDir to User PATH"
  }
}

# Configure hooks
$wantHooks = $false
if ($SetupHooks) { $wantHooks = $true }
elseif ($NoSetupHooks) { $wantHooks = $false }
elseif (($hasClaude -or $hasCodex) -and -not $NonInteractive) {
  $wantHooks = Ask-YesNo "Configure real-time hooks for detected AI agents (Claude Code / Codex)?" $true
}

if ($wantHooks) {
  Write-Step "Configuring Agent Hooks"
  if ($hasClaude) {
    if ($DryRun) { Write-Ok "[dry-run] $lianExe setup claude-code"; $hooksClaude = $true }
    else {
      & $lianExe setup claude-code | Out-Null
      if ($LASTEXITCODE -eq 0) { $hooksClaude = $true; Write-Ok "Configured Claude Code hooks" }
    }
  }
  if ($hasCodex) {
    if ($DryRun) { Write-Ok "[dry-run] $lianExe setup codex"; $hooksCodex = $true }
    else {
      & $lianExe setup codex | Out-Null
      if ($LASTEXITCODE -eq 0) { $hooksCodex = $true; Write-Ok "Configured Codex notify hook" }
    }
  }
}

# Optional login autostart (Startup folder shortcut)
if (-not $Autostart -and -not $NonInteractive) {
  $Autostart = Ask-YesNo "Register liand to start automatically on Windows login?" $false
}
if ($Autostart) {
  Write-Step "Registering Windows Login Autostart"
  $startupDir = [Environment]::GetFolderPath("Startup")
  $vbsPath = Join-Path $startupDir "LianDaemon.vbs"
  if ($DryRun) {
    Write-Ok "[dry-run] write hidden launcher $vbsPath"
    $autostartInstalled = $true
  } else {
    $vbs = "CreateObject(`"WScript.Shell`").Run `"`"$liandExe`"`", 0, False"
    Set-Content -Path $vbsPath -Value $vbs -Encoding ASCII
    $autostartInstalled = $true
    Write-Ok "Installed login autostart launcher: $vbsPath"
  }
}

# Start daemon
$wantStart = $false
if ($Start) { $wantStart = $true }
elseif ($NoStart) { $wantStart = $false }
elseif ($NonInteractive) { $wantStart = $true }
else { $wantStart = Ask-YesNo "Start liand background daemon now?" $true }

if ($wantStart) {
  Write-Step "Starting liand daemon"
  if ($DryRun) {
    Write-Ok "[dry-run] $lianExe daemon start"
    $daemonRunning = $true
  } else {
    & $lianExe daemon start | Out-Null
    if ($LASTEXITCODE -eq 0) {
      $daemonRunning = $true
      Write-Ok "liand is running on http://127.0.0.1:47291"
    }
  }
}

# Output summary
$cloudHint = if ($CloudWebUrl) {
  "$lianExe cloud login --web-url $CloudWebUrl --email <email>"
} else {
  "$lianExe cloud login --web-url <CLOUD_WEB_URL> --email <email>"
}

if ($Json) {
  $result = [ordered]@{
    ok             = $true
    dry_run        = [bool]$DryRun
    platform       = [ordered]@{ os = "windows"; arch = $arch; target = $target }
    install_source = $installSource
    paths          = [ordered]@{ bin_dir = $BinDir; liand = $liandExe; lian = $lianExe; data_dir = $DataDir }
    detected       = [ordered]@{ claude_code = $hasClaude; codex = $hasCodex; orca = $hasOrca; docker = $hasDocker; nsh = $hasNsh }
    configured     = [ordered]@{ claude_code_hooks = $hooksClaude; codex_hooks = $hooksCodex; autostart = $autostartInstalled; local_web_bundle = $webInstalled; daemon_running = $daemonRunning }
    endpoints      = [ordered]@{ daemon_http = "http://127.0.0.1:47291"; health = "http://127.0.0.1:47291/v1/health"; mcp_command = "$lianExe mcp" }
    cloud_web_url  = $(if ($CloudWebUrl) { $CloudWebUrl } else { "" })
    next_commands  = @(
      "$lianExe status --json",
      "$lianExe daemon status",
      $cloudHint
    )
  }
  $result | ConvertTo-Json -Depth 5 -Compress
} else {
  Write-Step "Installation complete!"
  Write-Note ""
  Write-Note "Verify status:"
  Write-Note "  lian status"
  Write-Note "  lian status --json"
  Write-Note ""
  Write-Note "Connect to Lian Cloud (optional):"
  Write-Note "  $cloudHint"
  Write-Note ""
  Write-Note "MCP Server command (for Claude Code / Codex / Orca):"
  Write-Note "  $lianExe mcp"
}

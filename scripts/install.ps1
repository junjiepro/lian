<#
.SYNOPSIS
  Lian (涟) Guided Installer for Windows (Human Interactive + AI Agent Non-Interactive JSON)

.EXAMPLE
  # Quick install (executes the GitHub-hosted script immediately):
  irm https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1 | iex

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
  [string]$BinDir = $(if ($env:LIAN_BIN_DIR) { $env:LIAN_BIN_DIR } else { Join-Path $(if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { $HOME }) "Lian\bin" }),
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

# Keep installer variables, functions and preferences out of the caller's iex scope.
& {
$ErrorActionPreference = "Stop"
# Avoid calling `exit` when the script is piped into an interactive session.
$RunFromFile = $false
$cmdLineArgs = [Environment]::GetCommandLineArgs()
for ($i = 0; $i -lt $cmdLineArgs.Length - 1; $i++) {
  if ($cmdLineArgs[$i] -match '^-(?i:file|f)$') { $RunFromFile = $true; break }
}
# Canonical release repository; -Repo / LIAN_RELEASE_REPO can override it.
$DefaultReleaseRepo = "junjiepro/lian"
$DefaultCloudWebUrl = ""
$RequiredNshVersion = "0.9.0"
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

function Fail-Install {
  param([string]$Message, [string]$Solution = '', [string]$Consequence = '')
  $ex = [System.Exception]::new($Message)
  $ex.Data['LianSolution'] = $Solution
  $ex.Data['LianConsequence'] = $Consequence
  throw $ex
}

function Write-StepFailed {
  param([string]$Step, [string]$Detail, [string]$Solution, [string]$Consequence)
  if (-not $Json) {
    Write-Host "  [FAILED] $Step" -ForegroundColor Red
    if ($Detail) { Write-Host "    Error: $Detail" -ForegroundColor Red }
    if ($Solution) { Write-Host "    Solution: $Solution" }
    if ($Consequence) { Write-Host "    Consequences: $Consequence" }
  }
  $StepFailures.Add([ordered]@{
    step = $Step; error = $Detail; solution = $Solution; consequences = $Consequence
  })
}

function Quote-ProcessArg([string]$Value) {
  if ($Value -notmatch '[\s"]') { return $Value }
  $escaped = $Value -replace '(\\*)"', '$1$1\"'
  $escaped = $escaped -replace '(\\+)$', '$1$1'
  return '"' + $escaped + '"'
}

function Format-CapturedDetail([object]$Result) {
  $parts = @()
  if ($Result.Error) { $parts += [string]$Result.Error }
  if ($Result.Output) { $parts += [string]$Result.Output }
  $text = ($parts -join "`n").Trim()
  if ($text.Length -gt 4000) { $text = $text.Substring($text.Length - 4000) }
  return $text
}

function Invoke-LianCapturedCommand {
  param(
    [string]$Executable,
    [string]$Arguments,
    [string]$WorkingDirectory,
    [string]$CommandDataDir,
    [int]$TimeoutMs = 30000
  )
  if (-not ("LianInstallerCommandV1" -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading.Tasks;
public static class LianInstallerCommandV1 {
    public sealed class Result {
        public bool TimedOut;
        public int ExitCode;
        public string Output;
        public string Error;
    }
    private sealed class Capture {
        private readonly StringBuilder text = new StringBuilder();
        public async Task Drain(StreamReader reader) {
            var buffer = new char[1024];
            try {
                int count;
                while ((count = await reader.ReadAsync(buffer, 0, buffer.Length).ConfigureAwait(false)) > 0) {
                    lock (text) {
                        int keep = Math.Min(count, 8192 - text.Length);
                        if (keep > 0) text.Append(buffer, 0, keep);
                    }
                }
            } catch (IOException) { } catch (ObjectDisposedException) { }
        }
        public string Snapshot() { lock (text) { return text.ToString().Trim(); } }
    }
    public static Result Run(string executable, string arguments, string workingDirectory, string dataDir, int timeoutMs) {
        var info = new ProcessStartInfo(executable, arguments);
        info.WorkingDirectory = workingDirectory;
        info.UseShellExecute = false;
        info.CreateNoWindow = true;
        info.RedirectStandardInput = true;
        info.RedirectStandardOutput = true;
        info.RedirectStandardError = true;
        if (!String.IsNullOrEmpty(dataDir)) info.EnvironmentVariables["LIAN_DATA_DIR"] = dataDir;
        var process = new Process();
        try {
            process.StartInfo = info;
            process.Start();
            process.StandardInput.Close();
            var output = new Capture();
            var error = new Capture();
            var stdout = process.StandardOutput;
            var stderr = process.StandardError;
            var drains = new[] { Task.Run(() => output.Drain(stdout)), Task.Run(() => error.Drain(stderr)) };
            bool exited = process.WaitForExit(timeoutMs);
            try { Task.WaitAll(drains, 250); } catch (AggregateException) { }
            return new Result {
                TimedOut = !exited, ExitCode = exited ? process.ExitCode : -1,
                Output = output.Snapshot(), Error = error.Snapshot()
            };
        } finally {
            Task.Run(() => process.Dispose());
        }
    }
}
'@
  }
  $r = [LianInstallerCommandV1]::Run($Executable, $Arguments, $WorkingDirectory, $CommandDataDir, $TimeoutMs)
  [pscustomobject]@{ TimedOut = $r.TimedOut; ExitCode = $r.ExitCode; Output = $r.Output; Error = $r.Error }
}

function Assert-BuiltinSpacesDestination {
  $destination = [IO.Path]::GetFullPath((Join-Path $BinDir 'spaces')).TrimEnd([char[]]'\/')
  $userSpaces = [IO.Path]::GetFullPath((Join-Path $DataDir 'spaces')).TrimEnd([char[]]'\/')
  if ($destination.Equals($userSpaces, [StringComparison]::OrdinalIgnoreCase) -or
      $destination.StartsWith($userSpaces + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Built-in Spaces destination overlaps user Spaces; choose a separate BinDir.'
  }
  # PowerShell 5.1 has no ResolveLinkTarget API. Reject reparse-point ancestors
  # rather than trusting a lexical path that aliases the mutable Spaces tree.
  foreach ($root in @($destination, $userSpaces)) {
    $path = $root
    while ($path) {
      if (Test-Path -LiteralPath $path) {
        $item = Get-Item -LiteralPath $path -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
          throw "Refusing a reparse-point ancestor for built-in Spaces: $path"
        }
      }
      $parent = [IO.Path]::GetDirectoryName($path)
      if ($parent -eq $path) { break }
      $path = $parent
    }
  }
  if (Test-Path -LiteralPath $destination -PathType Container) {
    $links = Get-ChildItem -LiteralPath $destination -Recurse -Force | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint }
    if ($links) { throw 'Refusing to merge built-in Spaces through existing reparse points.' }
  }
}

function Register-LianInstallation([string]$CliSource, [string]$DaemonSource, [string]$PluginsSource, [string]$SpacesSource, [string]$WebSource, [string]$DesktopSource, [string]$TuiSource) {
  $inventory = [Collections.Generic.List[object]]::new()
  $inventory.Add(@{ root = 'bin'; path = 'lian.exe'; source = $CliSource })
  $inventory.Add(@{ root = 'bin'; path = 'liand.exe'; source = $DaemonSource })
  foreach ($component in @(
    @{ root = 'data'; path = 'plugins'; source = $PluginsSource },
    @{ root = 'bin'; path = 'spaces'; source = $SpacesSource },
    @{ root = 'data'; path = 'web'; source = $WebSource },
    @{ root = 'data'; path = 'desktop'; source = $DesktopSource },
    @{ root = 'data'; path = 'tui'; source = $TuiSource }
  )) {
    if (-not $component.source -or -not (Test-Path -LiteralPath $component.source -PathType Container)) { continue }
    $source = (Get-Item -LiteralPath $component.source -Force).FullName.TrimEnd([char[]]'\/')
    if ((Get-Item -LiteralPath $source -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Refusing a linked installation source.' }
    foreach ($file in Get-ChildItem -LiteralPath $source -File -Recurse -Force) {
      $relative = $file.FullName.Substring($source.Length).TrimStart([char[]]'\/').Replace('\', '/')
      $inventory.Add(@{ root = $component.root; path = "$($component.path)/$relative"; source = $file.FullName })
    }
  }
  if ($inventory.Count -gt 4096) { throw 'Installation inventory is too large.' }
  $stage = Join-Path ([IO.Path]::GetTempPath()) ('lian-record-' + [Guid]::NewGuid().ToString('N'))
  [IO.Directory]::CreateDirectory($stage) | Out-Null
  try {
    $manifest = Join-Path $stage 'install-input.json'
    $record = @{ schema = 'lian.install-input/v1'; origin = $installSource; bin_dir = $BinDir; data_dir = $DataDir; files = @($inventory.ToArray()) }
    [IO.File]::WriteAllText($manifest, ($record | ConvertTo-Json -Depth 6 -Compress), [Text.UTF8Encoding]::new($false))
    # The source CLI validates every existing destination before any per-file copy.
    $registration = Invoke-LianCapturedCommand $CliSource ("install-record --manifest " + (Quote-ProcessArg $manifest)) (Get-Location).Path $DataDir 120000
    if ($registration.TimedOut) {
      Fail-Install "Installation registration timed out after 120 seconds." "Inspect '$BinDir' and '$DataDir' for locks or slow/removable storage, then rerun." "Registration did not finish; existing user data is retained. Inspect '$BinDir\.lian-install.json' before retrying."
    }
    if ($registration.ExitCode -ne 0) {
      $detail = Format-CapturedDetail $registration
      if (-not $detail) { $detail = "exit code $($registration.ExitCode)" }
      $destinationMatch = [regex]::Match($detail, 'Unowned or modified destination requires inspection:\s*([^\r\n]+)')
      if ($destinationMatch.Success) {
        $reported = $destinationMatch.Groups[1].Value.Trim()
        $safeBin = $BinDir.Replace("'", "''")
        $solution = "No files were changed. Stop any old Lian daemon, then move the reported file (and any other conflicts reported on retry) to a backup outside '$BinDir' and '$DataDir', or install into fresh directories (for example -BinDir `"$HOME\Lian\bin-new`" -DataDir `"$HOME\.lian-new`"). Example: & '$safeBin\lian.exe' daemon stop; New-Item -ItemType Directory -Force `"$HOME\Lian-old-backup`"; Move-Item -LiteralPath '$reported' -Destination `"$HOME\Lian-old-backup`". Old pre-receipt v0.1.0 installs commonly conflict on bin\lian.exe, bin\liand.exe, data\web\index.html, index.html.br and index.html.gz; move only those conflicting files, keep a backup, and leave the rest of '$DataDir' intact. The \\?\ path prefix in CLI output is the normal canonical Windows path. Do not delete your data directory."
        $consequence = "Moving or removing old files disables the old version until you restore the backup. User data (SQLite DB, spaces, custom plugins, credentials) is preserved if you leave the rest of '$DataDir' intact. Legacy hooks or autostart (for example LianDaemon.vbs) may still point to the old path and must be updated. A fresh -BinDir preserves the old installation but runs a second copy; avoid two daemons sharing one data directory."
        Fail-Install "Verified installation registration failed: unowned or modified destination requires inspection: $reported" $solution $consequence
      }
      Fail-Install "Verified installation registration failed: $detail" "Inspect the reported destination, its permissions and any existing installation receipt, then rerun. If an old or unowned installation is present, stop its daemon and move conflicting files to a backup or choose fresh -BinDir/-DataDir values." "Installation did not complete as requested; existing user data is retained, but inspect '$BinDir\.lian-install.json' and the reported path before retrying."
    }
  } finally { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
}

function Start-LianDaemon {
  # Drain a bounded diagnostic buffer without waiting for inherited pipe handles
  # to close. WaitForExit(int) waits for the launcher, not its descendant tree.
  if (-not ("LianInstallerProcessV2" -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Text;
using System.Threading.Tasks;
public static class LianInstallerProcessV2 {
    public sealed class Result {
        public bool TimedOut;
        public int ExitCode;
        public string Output;
        public string Error;
    }
    private sealed class Capture {
        private readonly StringBuilder text = new StringBuilder();
        public async Task Drain(StreamReader reader) {
            var buffer = new char[1024];
            try {
                int count;
                while ((count = await reader.ReadAsync(buffer, 0, buffer.Length).ConfigureAwait(false)) > 0) {
                    lock (text) {
                        int keep = Math.Min(count, 8192 - text.Length);
                        if (keep > 0) text.Append(buffer, 0, keep);
                    }
                }
            } catch (IOException) { } catch (ObjectDisposedException) { }
        }
        public string Snapshot() { lock (text) { return text.ToString().Trim(); } }
    }
    public static Result Run(string executable, string dataDir, string workingDirectory) {
        var info = new ProcessStartInfo(executable, "daemon start");
        info.WorkingDirectory = workingDirectory;
        info.UseShellExecute = false;
        info.CreateNoWindow = true;
        info.RedirectStandardInput = true;
        info.RedirectStandardOutput = true;
        info.RedirectStandardError = true;
        info.EnvironmentVariables["LIAN_DATA_DIR"] = dataDir;
        var process = new Process();
        try {
            process.StartInfo = info;
            process.Start();
            process.StandardInput.Close();
            var output = new Capture();
            var error = new Capture();
            var stdout = process.StandardOutput;
            var stderr = process.StandardError;
            var drains = new[] { Task.Run(() => output.Drain(stdout)), Task.Run(() => error.Drain(stderr)) };
            // Leave the CLI time to finish its own 10-second child cleanup.
            bool exited = process.WaitForExit(20000);
            // A timeout is unknown, not permission to kill the launcher or erase recovery data.
            try { Task.WaitAll(drains, 250); } catch (AggregateException) { }
            return new Result {
                TimedOut = !exited, ExitCode = exited ? process.ExitCode : -1,
                Output = output.Snapshot(), Error = error.Snapshot()
            };
        } finally {
            // Do not let cleanup of inherited output handles hold up the installer.
            Task.Run(() => process.Dispose());
        }
    }
    public static string HealthJson(string uri, string token, int timeoutMs) {
        // This transport is available in PowerShell 5.1's .NET Framework too.
#pragma warning disable
        var request = (HttpWebRequest)WebRequest.Create(uri);
#pragma warning restore
        request.Proxy = null;
        request.AllowAutoRedirect = false;
        request.KeepAlive = false;
        request.Timeout = timeoutMs;
        request.ReadWriteTimeout = timeoutMs;
        if (!String.IsNullOrEmpty(token)) request.Headers[HttpRequestHeader.Authorization] = "Bearer " + token;
        var reading = Task.Run(() => {
            using (var response = request.GetResponse())
            using (var reader = new StreamReader(response.GetResponseStream())) {
                var text = new StringBuilder();
                var buffer = new char[1024];
                int count;
                while ((count = reader.Read(buffer, 0, buffer.Length)) > 0) {
                    if (text.Length + count > 65536) throw new IOException("Daemon health response exceeds 65536 characters.");
                    text.Append(buffer, 0, count);
                }
                return text.ToString();
            }
        });
        try {
            if (!reading.Wait(timeoutMs)) throw new TimeoutException("Daemon health request timed out.");
            return reading.GetAwaiter().GetResult();
        } finally {
            request.Abort();
            // Observe a late request failure without waiting for it in PowerShell.
            reading.ContinueWith(task => GC.KeepAlive(task.Exception), TaskContinuationOptions.OnlyOnFaulted);
        }
    }
}
'@
  }
  $workingDirectory = $ExecutionContext.SessionState.Path.CurrentFileSystemLocation.ProviderPath
  $result = [LianInstallerProcessV2]::Run($lianExe, $DataDir, $workingDirectory)
  $diagnostic = (@($result.Error, $result.Output) | Where-Object { $_ }) -join "`n"
  if ($result.TimedOut) { throw "Daemon launcher exit is unverified after 20 seconds; retain its data and recovery assets. $diagnostic" }
  if ($result.ExitCode -ne 0) { throw "Daemon startup failed (exit $($result.ExitCode)). $diagnostic" }
}

function Wait-LianHealth {
  $deadline = [Diagnostics.Stopwatch]::StartNew()
  $lastError = "Waiting for $daemonInfoPath"
  while ($deadline.ElapsedMilliseconds -lt 10000) {
    try {
      $info = Get-Content -LiteralPath $daemonInfoPath -Raw | ConvertFrom-Json
      if (-not $info.node_id -or -not $info.host -or [int]$info.port -lt 1 -or [int]$info.port -gt 65535) {
        throw "Invalid daemon metadata in $daemonInfoPath"
      }
      $metadataHost = ([string]$info.host).Trim([char[]]'[]')
      [Net.IPAddress]$address = $null
      if (-not [Net.IPAddress]::TryParse($metadataHost, [ref]$address)) {
        throw "Invalid daemon bind address in $daemonInfoPath"
      }
      $bindHost = switch ($metadataHost) {
        "0.0.0.0" { "127.0.0.1" }
        "::" { "::1" }
        default { $metadataHost }
      }
      $baseUrl = ([UriBuilder]::new("http", $bindHost, [int]$info.port)).Uri.AbsoluteUri.TrimEnd('/')
      $remainingMs = [int](10000 - $deadline.ElapsedMilliseconds)
      if ($remainingMs -lt 1) { break }
      $healthJson = [LianInstallerProcessV2]::HealthJson("$baseUrl/v1/health", [string]$info.token, [Math]::Min(2000, $remainingMs))
      $health = $healthJson | ConvertFrom-Json
      if ($health.ok -eq $true -and $health.node.node_id -eq $info.node_id) { return $baseUrl }
      $lastError = "Health response did not match the daemon recorded in $daemonInfoPath"
    } catch { $lastError = $_.Exception.Message }
    Start-Sleep -Milliseconds 200
  }
  throw "Daemon health check timed out for data directory '$DataDir': $lastError"
}

$StepFailures = [Collections.Generic.List[object]]::new()
$steps = [ordered]@{
  install_files = "pending"
  claude_code_hooks = "skipped"
  codex_hooks = "skipped"
  autostart = "skipped"
  daemon_start = "skipped"
}
try {
if ([string]::IsNullOrWhiteSpace($BinDir) -or [string]::IsNullOrWhiteSpace($DataDir)) {
  Fail-Install "BinDir and DataDir must be nonempty paths." "Pass nonempty -BinDir and -DataDir values (or unset invalid LIAN_BIN_DIR / LIAN_DATA_DIR)." "No files were changed; installation did not start."
}
$BinDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BinDir)
$DataDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($DataDir)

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
  Fail-Install "Specify -Repo <owner/repo> for release download, or run inside a Lian git checkout (-FromSource)." "Pass -Repo <owner/repo> (or set LIAN_RELEASE_REPO) for a release install, or run -FromSource from a Lian checkout." "No files were changed; installation did not start."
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
$desktopInstalled = $false
$desktopDest = Join-Path $DataDir "desktop"
$tuiInstalled = $false
$tuiDest = Join-Path $DataDir "tui"
$hooksClaude = $false
$hooksCodex = $false
$autostartInstalled = $false
$daemonRunning = $false
$daemonError = $null
$daemonSolution = $null
$daemonConsequence = $null
$daemonHttp = $null
$daemonInfoPath = Join-Path $DataDir "daemon.json"

# Install binaries
if ($installSource -eq "source") {
  if (-not $repoRoot) {
    Fail-Install "-FromSource requires a local Lian checkout (Cargo.toml and crates/liand); a downloaded or piped script alone is not source." "Clone the Lian repository and run scripts\install.ps1 -FromSource from that checkout, or omit -FromSource to install a release." "No files were changed; installation did not start."
  }
  if (-not $hasCargo -and -not $DryRun) {
    Fail-Install "Rust toolchain (cargo) not found." "Install Rust from https://rustup.rs, open a new shell so cargo is on PATH, then rerun." "No files were changed; installation did not start."
  }
  $wantWeb = ($WithWeb -or (-not $NonInteractive -and $hasNsh)) -and $hasNsh -and (Test-Path (Join-Path $repoRoot "app"))
  if ($wantWeb -and -not $DryRun) {
    $nshVersion = ((& nsh --version) -join " ").Trim()
    if ($LASTEXITCODE -ne 0 -or $nshVersion -notmatch "^nsh $([regex]::Escape($RequiredNshVersion))(\s|$)") {
      Fail-Install "Source Web packaging requires NSH v$RequiredNshVersion; found $nshVersion." "Install NSH v$RequiredNshVersion or newer matching version, reopen the shell, and rerun; or omit -WithWeb to install only the CLI/daemon." "No files were changed; installation did not start."
    }
  }
  Write-Step "Building liand.exe & lian.exe from source ($repoRoot)"
  if ($DryRun) {
    Write-Ok "[dry-run] cargo build --release --workspace"
    Write-Ok "[dry-run] copy target\release\{liand,lian}.exe -> $BinDir"
    Write-Ok "[dry-run] sync built-in Spaces -> $(Join-Path $BinDir 'spaces')"
  } else {
    & cargo build --release --workspace --manifest-path (Join-Path $repoRoot "Cargo.toml")
    if ($LASTEXITCODE -ne 0) {
      Fail-Install "cargo build failed with exit code $LASTEXITCODE." "Inspect the cargo output above, fix the toolchain or build error, and rerun." "No files were installed or replaced; existing user data is retained."
    }
  }

  $sourceStage = $null
  $sourceWeb = ''
  if (-not $DryRun) {
    $sourceStage = Join-Path ([IO.Path]::GetTempPath()) ('lian-source-' + [Guid]::NewGuid().ToString('N'))
    [IO.Directory]::CreateDirectory($sourceStage) | Out-Null
  }
  try {
    if ($wantWeb) {
      Write-Step "Packaging Local Web bundle (NSH v$RequiredNshVersion)"
      if ($DryRun) { Write-Ok '[dry-run] nsh package --target web -o <private-stage>/web' }
      else {
        $sourceWeb = Join-Path $sourceStage 'web'
        Push-Location (Join-Path $repoRoot 'app')
        try {
          & nsh package --target web -o $sourceWeb
          if ($LASTEXITCODE -ne 0) {
            Fail-Install "NSH Web packaging failed." "Inspect the NSH output above, run 'cd app; nsh package --target web -o <dir>' manually to diagnose, or omit -WithWeb to install the CLI/daemon only." "No files were installed or replaced; the Web bundle was not packaged."
          }
        } finally { Pop-Location }
      }
    }
    if (-not $DryRun) {
      Register-LianInstallation (Join-Path $repoRoot 'target\release\lian.exe') (Join-Path $repoRoot 'target\release\liand.exe') (Join-Path $repoRoot 'plugins') (Join-Path $repoRoot 'spaces') $sourceWeb '' ''
      $webInstalled = [bool]$sourceWeb
      Write-Ok 'Installed verified files, persistent PATH and installation receipt'
    }
  } finally { if ($sourceStage) { Remove-Item -LiteralPath $sourceStage -Recurse -Force } }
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
    Write-Ok "[dry-run] copy optional desktop/ (including nested Lian/) -> $desktopDest"
    Write-Ok "[dry-run] copy optional tui/ (including nested Lian/lian-tui.exe and resources) -> $tuiDest"
    Write-Ok "[dry-run] merge optional spaces/ -> $(Join-Path $BinDir 'spaces') (user Spaces preserved)"
  } else {
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("lian-install-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    try {
      $zipPath = Join-Path $tmp $archive
      Invoke-WebRequest -Uri $url -OutFile $zipPath -UseBasicParsing
      $chkPath = Join-Path $tmp "archive.sha256"
      Invoke-WebRequest -Uri $checksumUrl -OutFile $chkPath -UseBasicParsing
      $expected = ((Get-Content -LiteralPath $chkPath -Raw).Trim() -split '\s+')[0].ToLowerInvariant()
      if ($expected -notmatch '^[0-9a-f]{64}$') { throw "Invalid SHA-256 file for $archive." }
      $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $zipPath).Hash.ToLowerInvariant()
      if ($actual -ne $expected) { throw "SHA-256 mismatch: expected $expected, got $actual" }
      Write-Ok "Verified SHA-256 checksum"

      Add-Type -AssemblyName System.IO.Compression.FileSystem
      $zip = [IO.Compression.ZipFile]::OpenRead($zipPath)
      try {
        if ($zip.Entries.Count -gt 4096) { throw 'Release archive inventory is too large.' }
        foreach ($entry in $zip.Entries) {
          $name = $entry.FullName.Replace('\', '/')
          $type = ($entry.ExternalAttributes -shr 16) -band 0xF000
          if ([IO.Path]::IsPathRooted($name) -or $name.Contains(':') -or ($name -split '/') -contains '..' -or
              ($type -ne 0 -and $type -ne 0x8000 -and $type -ne 0x4000)) { throw 'Unsafe release archive entry.' }
        }
      } finally { $zip.Dispose() }
      $extractDir = Join-Path $tmp 'extract'
      Expand-Archive -LiteralPath $zipPath -DestinationPath $extractDir -Force
      $foundLiand = Get-ChildItem -LiteralPath $extractDir -Recurse -Filter 'liand.exe' | Select-Object -First 1
      $foundLian = if ($foundLiand) { Get-Item -LiteralPath (Join-Path $foundLiand.DirectoryName 'lian.exe') -ErrorAction SilentlyContinue }
      if (-not $foundLiand -or -not $foundLian) { throw 'Archive missing the CLI/daemon pair.' }
      $bundle = $foundLiand.DirectoryName
      Register-LianInstallation $foundLian.FullName $foundLiand.FullName (Join-Path $bundle 'plugins') (Join-Path $bundle 'spaces') (Join-Path $bundle 'web') (Join-Path $bundle 'desktop') (Join-Path $bundle 'tui')
      $desktopInstalled = Test-Path -LiteralPath (Join-Path $bundle 'desktop') -PathType Container
      $tuiInstalled = Test-Path -LiteralPath (Join-Path $bundle 'tui') -PathType Container
      $webInstalled = Test-Path -LiteralPath (Join-Path $bundle 'web') -PathType Container
      Write-Ok 'Installed verified files, persistent PATH and complete-bundle launcher'
    } finally {
      Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
  }
}

if ($DryRun) { $steps.install_files = "planned" } else { $steps.install_files = "ok" }

# Rust registration owns persistent User entries; refresh only this process here.
if ($DryRun) { Write-Ok "[dry-run] Register owned persistent PATH/data entries and a complete-bundle-only shortcut" }
else {
  $env:LIAN_DATA_DIR = $DataDir
  if (($env:Path -split ';') -notcontains $BinDir) { $env:Path = "$BinDir;$env:Path" }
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
    if ($DryRun) {
      Write-Ok "[dry-run] $lianExe setup claude-code"
      $hooksClaude = $true
      $steps.claude_code_hooks = "planned"
    } else {
      $hookResult = Invoke-LianCapturedCommand $lianExe "setup claude-code" (Get-Location).Path $DataDir 30000
      $hookDetail = Format-CapturedDetail $hookResult
      if (-not $hookResult.TimedOut -and $hookResult.ExitCode -eq 0) {
        $hooksClaude = $true
        $steps.claude_code_hooks = "ok"
        Write-Ok "Configured Claude Code hooks"
      } else {
        if ($hookResult.TimedOut) { $hookDetail = "Timed out after 30 seconds. $hookDetail" }
        $steps.claude_code_hooks = "failed"
        Write-StepFailed "Claude Code hooks" $hookDetail "Run & '$lianExe' --data-dir '$DataDir' setup claude-code manually after fixing the error above; inspect $HOME\.claude\settings.json permissions and syntax. Lian preserves unrelated hooks." "Claude Code real-time hooks are not installed; existing settings are unchanged and the rest of the installation continues."
      }
    }
  }
  if ($hasCodex) {
    if ($DryRun) {
      Write-Ok "[dry-run] $lianExe setup codex"
      $hooksCodex = $true
      $steps.codex_hooks = "planned"
    } else {
      $hookResult = Invoke-LianCapturedCommand $lianExe "setup codex" (Get-Location).Path $DataDir 30000
      $hookDetail = Format-CapturedDetail $hookResult
      if (-not $hookResult.TimedOut -and $hookResult.ExitCode -eq 0) {
        $hooksCodex = $true
        $steps.codex_hooks = "ok"
        Write-Ok "Configured Codex notify hook"
      } else {
        if ($hookResult.TimedOut) { $hookDetail = "Timed out after 30 seconds. $hookDetail" }
        $steps.codex_hooks = "failed"
        Write-StepFailed "Codex notify hook" $hookDetail "Run & '$lianExe' --data-dir '$DataDir' setup codex manually after resolving the message above. If $HOME\.codex\config.toml already has a legacy or different notify entry, update or remove it first; Lian refuses to overwrite an existing notify hook." "The Codex notify hook remains unchanged; existing config is preserved and the rest of the installation continues."
      }
    }
  }
}

# Optional per-user Scheduled Task (limited privileges, hidden execution).
if (-not $Autostart -and -not $NonInteractive) {
  $Autostart = Ask-YesNo "Register liand to start automatically on Windows login?" $false
}
if ($Autostart) {
  Write-Step "Registering Windows Scheduled Task LianDaemon"
  if ($DryRun) {
    Write-Ok "[dry-run] & '$lianExe' --data-dir '$DataDir' daemon install --no-start (Scheduled Task LianDaemon, scoped to this user's SID)"
    $autostartInstalled = $true
    $steps.autostart = "planned"
  } else {
    # The subsequent Start/NoStart decision owns this session's startup.
    $serviceArgs = "--data-dir " + (Quote-ProcessArg $DataDir) + " daemon install --no-start"
    $serviceResult = Invoke-LianCapturedCommand $lianExe $serviceArgs (Get-Location).Path $DataDir 30000
    if (-not $serviceResult.TimedOut -and $serviceResult.ExitCode -eq 0) {
      $autostartInstalled = $true
      $steps.autostart = "ok"
      Write-Ok "Installed Scheduled Task LianDaemon via lian daemon install"
    } else {
      $serviceDetail = Format-CapturedDetail $serviceResult
      if ($serviceResult.TimedOut) { $serviceDetail = "Timed out after 30 seconds. $serviceDetail" }
      $steps.autostart = "failed"
      if ($serviceDetail -match "property 'Enabled' cannot be found|Task\.Settings\.Enabled|ExceptionWhenSetting") {
        $serviceSolution = "The installed CLI (for example v0.1.1) has a known Windows Scheduled Task XML bug. This installer will continue without login autostart. To enable autostart: upgrade to a build containing the fix (run from a checkout with -FromSource or install a newer release) and rerun, or run & '$lianExe' --data-dir '$DataDir' daemon install after upgrading. If a partial LianDaemon task exists, inspect it with Get-ScheduledTask -TaskPath ('\Lian-' + [Security.Principal.WindowsIdentity]::GetCurrent().User.Value + '\') -TaskName LianDaemon and remove it with Unregister-ScheduledTask -Confirm:`$false before retrying."
        $serviceConsequence = "liand will not start automatically at Windows login; this installer can still start it for this session and lian daemon start works manually. A partial task may remain until inspected/removed; binaries and user data are unaffected."
      } else {
        $serviceSolution = "Run & '$lianExe' --data-dir '$DataDir' daemon install --no-start manually after resolving the message above. If a task is partially registered, inspect and remove it before retrying; if a legacy LianDaemon.vbs Startup entry exists, inspect and remove it too (Lian does not delete unowned startup entries). You can still start the daemon for this session."
        $serviceConsequence = "liand will not start automatically at login; installation continues and direct lian daemon start still works. Existing data and unrelated files are unchanged."
      }
      Write-StepFailed "Registering Windows Scheduled Task LianDaemon" $serviceDetail $serviceSolution $serviceConsequence
    }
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
    Write-Ok "[dry-run] $lianExe daemon start (20s launcher watchdog); verify health from $daemonInfoPath (10s budget)"
    $steps.daemon_start = "planned"
  } else {
    try {
      Start-LianDaemon
      $daemonHttp = Wait-LianHealth
      $daemonRunning = $true
      $steps.daemon_start = "ok"
      Write-Ok "liand is healthy at $daemonHttp (data: $DataDir)"
    } catch {
      $daemonError = $_.Exception.Message
      $daemonSolution = "Run & '$lianExe' --data-dir '$DataDir' daemon start manually to retry; inspect '$daemonInfoPath' and '$DataDir\liand.log', and check for port conflicts (try LIAN_PORT=0). If an old daemon is still running, stop it with its own CLI."
      $daemonConsequence = "Binaries are installed, but no healthy daemon is running; status/UI/hooks will not receive live updates until you start it. No user data was deleted."
      $steps.daemon_start = "failed"
      Write-StepFailed "Start liand daemon" $daemonError $daemonSolution $daemonConsequence
    }
  }
}

# Output summary. Suggest bundled UI only when copied by this run.
$runtimeCommand = "`$env:LIAN_DATA_DIR = '$($DataDir.Replace("'", "''"))'; & '$($lianExe.Replace("'", "''"))'"
$cloudHint = if ($CloudWebUrl) {
  "$runtimeCommand cloud login --web-url $CloudWebUrl --email <email>"
} else {
  "$runtimeCommand cloud login --web-url <CLOUD_WEB_URL> --email <email>"
}
$nextCommands = @("$runtimeCommand status --json", "$runtimeCommand daemon status", $cloudHint)
if ($desktopInstalled) { $nextCommands += "$runtimeCommand ui" }
elseif ($webInstalled) { $nextCommands += "$runtimeCommand ui --web" }
if ($tuiInstalled) { $nextCommands += "$runtimeCommand ui --tui" }
$desktopNote = "Native desktop bundle not installed by this run (older releases may not contain desktop/); CLI remains available."
$tuiNote = "TUI bundle not installed by this run (older releases may not contain tui/); any existing TUI bundle is left unchanged."
if ($DryRun) {
  $tuiNote = "TUI bundle not copied by this dry-run; any existing TUI bundle is left unchanged."
} elseif ($installSource -eq "source") {
  $tuiNote = "Source installation builds Rust CLI/daemon and optional Web only; package TUI separately with NSH. Any existing TUI bundle is left unchanged."
}

if ($Json) {
  $result = [ordered]@{
    ok             = -not [bool]$daemonError
    dry_run        = [bool]$DryRun
    platform       = [ordered]@{ os = "windows"; arch = $arch; target = $target }
    install_source = $installSource
    paths          = [ordered]@{ bin_dir = $BinDir; liand = $liandExe; lian = $lianExe; data_dir = $DataDir; receipt = (Join-Path $BinDir '.lian-install.json'); desktop = $(if ($desktopInstalled) { $desktopDest } else { $null }); tui = $(if ($tuiInstalled) { $tuiDest } else { $null }); daemon_info = $daemonInfoPath }
    detected       = [ordered]@{ claude_code = $hasClaude; codex = $hasCodex; orca = $hasOrca; docker = $hasDocker; nsh = $hasNsh }
    configured     = [ordered]@{ claude_code_hooks = $hooksClaude; codex_hooks = $hooksCodex; autostart = $autostartInstalled; local_web_bundle = $webInstalled; native_desktop_bundle = $desktopInstalled; tui_bundle = $tuiInstalled; daemon_running = $daemonRunning }
    endpoints      = [ordered]@{ daemon_http = $daemonHttp; health = $(if ($daemonHttp) { "$daemonHttp/v1/health" } else { $null }); mcp_command = "$runtimeCommand mcp" }
    cloud_web_url  = $(if ($CloudWebUrl) { $CloudWebUrl } else { "" })
    next_commands  = $nextCommands
    notes          = @(
      if (-not $desktopInstalled) { $desktopNote }
      if (-not $tuiInstalled) { $tuiNote }
    )
    steps          = $steps
    failures       = @($StepFailures.ToArray())
    error          = $daemonError
    solution       = $(if ($daemonError) { $daemonSolution } else { $null })
    consequences   = $(if ($daemonError) { $daemonConsequence } else { $null })
  }
  $result | ConvertTo-Json -Depth 6 -Compress
} else {
  Write-Step $(if ($daemonError) { "Binaries installed; daemon startup failed." } elseif ($StepFailures.Count -gt 0) { "Installation complete with optional step failures; see [FAILED] items above." } elseif ($DryRun) { "Installation preview complete." } else { "Installation complete!" })
  if (-not $desktopInstalled) { Write-Note $desktopNote }
  elseif ($desktopInstalled) { Write-Note "Native desktop: $runtimeCommand ui" }
  if ($tuiInstalled) { Write-Note "TUI: $runtimeCommand ui --tui" }
  else { Write-Note $tuiNote }
  Write-Note ""
  Write-Note "Verify status:"
  Write-Note "  $runtimeCommand status"
  Write-Note "  $runtimeCommand status --json"
  Write-Note ""
  Write-Note "Connect to Lian Cloud (optional):"
  Write-Note "  $cloudHint"
  Write-Note ""
  Write-Note "MCP Server command (for Claude Code / Codex / Orca):"
  Write-Note "  $runtimeCommand mcp"
}
if ($daemonError) {
  if ($RunFromFile) { exit 1 } else { return }
}
} catch {
  $caught = $_
  $message = if ($caught.Exception -and $caught.Exception.Message) { $caught.Exception.Message } else { "$caught" }
  $solution = if ($caught.Exception) { [string]$caught.Exception.Data['LianSolution'] } else { "" }
  $consequence = if ($caught.Exception) { [string]$caught.Exception.Data['LianConsequence'] } else { "" }
  if (-not $solution) { $solution = "Check the error above, network/proxy access, release tag/repository and destination permissions, then retry. Use -DryRun to preview without changes. If an old or unowned installation exists, stop its daemon and move conflicting files to a backup or choose fresh -BinDir/-DataDir values." }
  if (-not $consequence) { $consequence = "Installation did not complete. Existing user data is retained; inspect the reported path and '$BinDir\.lian-install.json' before retrying. Do not delete your data directory." }
  if ($Json) {
    [ordered]@{ ok = $false; error = $message; solution = $solution; consequences = $consequence } | ConvertTo-Json -Depth 4 -Compress
  } else {
    Write-Host ""
    Write-Host "ERROR: $message" -ForegroundColor Red
    Write-Host "  Solution: $solution"
    Write-Host "  Consequences: $consequence"
  }
  if ($RunFromFile) { exit 1 } else { return }
}
}

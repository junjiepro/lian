# Offline, end-to-end installer smoke for disposable Windows CI runners.
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$Archive)
$ErrorActionPreference = 'Stop'
$Archive = [IO.Path]::GetFullPath($Archive)
if (-not (Test-Path -LiteralPath "$Archive.sha256")) { throw 'Archive checksum sidecar required.' }
$installer = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'install.ps1'))
$root = Join-Path ([IO.Path]::GetTempPath()) ('lian-installer-smoke-' + [Guid]::NewGuid().ToString('N'))
$bin = Join-Path $root 'bin'
$data = Join-Path $root '[ab]'
$neighbor = Join-Path $root 'a\desktop\keep.txt'
$oldDesktop = Join-Path $data 'desktop\old.txt'
$processPath = $env:Path
$processData = $env:LIAN_DATA_DIR
$processPort = $env:LIAN_PORT
$processHost = $env:LIAN_HOST
$processVersion = $env:LIAN_VERSION
$processRepo = $env:LIAN_RELEASE_REPO
$processBin = $env:LIAN_BIN_DIR
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$userData = [Environment]::GetEnvironmentVariable('LIAN_DATA_DIR', 'User')
$tag = ([IO.Path]::GetFileName($Archive) -replace '^lian-(v.+)-x86_64-pc-windows-msvc\.zip$', '$1')
$fixtureArchive = $Archive
$fixtureTag = $tag

# Only downloads are redirected to the locally assembled, checksummed archive.
# Health requests still use the real daemon, never a download/health stub.
function Invoke-WebRequest {
  param([string]$Uri, [string]$OutFile, [switch]$UseBasicParsing)
  if ($Uri -eq "https://github.com/fixture/lian/releases/download/$fixtureTag/$([IO.Path]::GetFileName($fixtureArchive))") {
    Copy-Item -LiteralPath $fixtureArchive -Destination $OutFile
  } elseif ($Uri -eq "https://github.com/fixture/lian/releases/download/$fixtureTag/$([IO.Path]::GetFileName($fixtureArchive)).sha256") {
    Copy-Item -LiteralPath "$fixtureArchive.sha256" -Destination $OutFile
  } else { throw "Unexpected download in offline smoke: $Uri" }
}

try {
  $env:LIAN_PORT = '0'
  $env:LIAN_HOST = '127.0.0.1'
  $env:LIAN_VERSION = $tag
  $env:LIAN_RELEASE_REPO = 'fixture/lian'
  $env:LIAN_BIN_DIR = $bin
  $env:LIAN_DATA_DIR = $data
  [IO.Directory]::CreateDirectory((Split-Path -Parent $neighbor)) | Out-Null
  [IO.Directory]::CreateDirectory((Split-Path -Parent $oldDesktop)) | Out-Null
  [IO.File]::WriteAllText($neighbor, 'unrelated desktop must survive')
  [IO.File]::WriteAllText($oldDesktop, 'old selected desktop must be replaced')
  # iex cannot accept installer flags; change only their defaults, not the body.
  $forIex = $installer.Replace('[switch]$NonInteractive,', '[switch]$NonInteractive = $true,')
  $forIex = $forIex.Replace('[switch]$NoSetupHooks,', '[switch]$NoSetupHooks = $true,')
  $forIex = $forIex.Replace('[switch]$Start,', '[switch]$Start = $true,')
  $forIex = $forIex.Replace('[switch]$Json,', '[switch]$Json = $true,')
  $ErrorActionPreference = 'Continue'
  $result = Invoke-Expression $forIex | ConvertFrom-Json
  if (-not $result.ok -or -not $result.configured.daemon_running -or -not $result.configured.native_desktop_bundle -or -not $result.configured.tui_bundle) {
    throw "Installer did not verify daemon, native and TUI payloads: $($result.error)"
  }
  if (-not (Test-Path -LiteralPath (Join-Path $data 'desktop\Lian\Lian.exe'))) { throw 'Native bundle layout lost.' }
  $tuiRunner = Join-Path $data 'tui\Lian\lian-tui.exe'
  $legacyTuiRunner = Join-Path $data 'tui\Lian\lian.exe'
  if ($result.paths.tui -ne (Join-Path $data 'tui') -or -not ((Test-Path -LiteralPath $tuiRunner -PathType Leaf) -or (Test-Path -LiteralPath $legacyTuiRunner -PathType Leaf))) {
    throw 'TUI bundle layout lost.'
  }
  if (-not (Test-Path -LiteralPath $neighbor) -or (Test-Path -LiteralPath $oldDesktop)) {
    throw 'Desktop replacement interpreted the selected path as a wildcard.'
  }
  if ($ErrorActionPreference -ne 'Continue') { throw 'Installer changed the caller preference.' }
  $ErrorActionPreference = 'Stop'
  foreach ($resource in @('desktop\Lian\nsh\app.json', 'desktop\Lian\nsh\bundle.nshc', 'tui\Lian\nsh\app.json', 'tui\Lian\nsh\bundle.nshc')) {
    if (-not (Test-Path -LiteralPath (Join-Path $data $resource) -PathType Leaf)) { throw "Installed NSH resource missing: $resource" }
  }
  $expected = Join-Path $root 'expected'
  Expand-Archive -LiteralPath $Archive -DestinationPath $expected -Force
  $expectedDaemon = Get-ChildItem -LiteralPath $expected -Recurse -File -Filter 'liand.exe' | Select-Object -First 1
  if (-not $expectedDaemon) { throw 'Fixture archive is missing liand.exe.' }
  foreach ($component in @('desktop', 'tui')) {
    $expectedRoot = Join-Path $expectedDaemon.DirectoryName $component
    foreach ($file in Get-ChildItem -LiteralPath $expectedRoot -Recurse -File) {
      $relative = $file.FullName.Substring($expectedRoot.Length).TrimStart([char[]]'\/')
      $installed = Join-Path (Join-Path $data $component) $relative
      if (-not (Test-Path -LiteralPath $installed -PathType Leaf) -or
          (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash) {
        throw "Installed $component file differs from the archive: $relative"
      }
    }
  }
  $cli = Join-Path $bin 'lian.exe'
  & $cli ui --no-open
  if ($LASTEXITCODE -ne 0) { throw 'Installed CLI did not discover the native app.' }
  & $cli ui --tui --no-open
  if ($LASTEXITCODE -ne 0) { throw 'Installed CLI did not discover the TUI app.' }
  $health = Invoke-RestMethod -Uri $result.endpoints.health -TimeoutSec 2
  if (-not $health.ok) { throw 'Installed daemon is not healthy.' }
  Write-Host 'Offline installer smoke passed: actual iex scope, literal paths, bounded startup, real health, complete native and TUI payloads.'
} finally {
  try {
    if (Test-Path -LiteralPath (Join-Path $data 'daemon.json')) {
      & (Join-Path $bin 'lian.exe') daemon stop
      Start-Sleep -Milliseconds 500
    }
  } finally {
    # Restore process and User environments even if daemon cleanup fails.
    $env:Path = $processPath
    $env:LIAN_DATA_DIR = $processData
    $env:LIAN_PORT = $processPort
    $env:LIAN_HOST = $processHost
    $env:LIAN_VERSION = $processVersion
    $env:LIAN_RELEASE_REPO = $processRepo
    $env:LIAN_BIN_DIR = $processBin
    [Environment]::SetEnvironmentVariable('Path', $userPath, 'User')
    [Environment]::SetEnvironmentVariable('LIAN_DATA_DIR', $userData, 'User')
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
  }
}

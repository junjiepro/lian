# Offline, end-to-end installer smoke for disposable Windows CI runners.
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$Archive)
$ErrorActionPreference = 'Stop'
$Archive = [IO.Path]::GetFullPath($Archive)
if (-not (Test-Path -LiteralPath "$Archive.sha256")) { throw 'Archive checksum sidecar required.' }
$installer = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'install.ps1'))
$root = Join-Path ([IO.Path]::GetTempPath()) ('lian-installer-smoke-' + [Guid]::NewGuid().ToString('N'))
$bin = Join-Path $root 'bin'
$data = Join-Path $root 'data'
$processPath = $env:Path
$processData = $env:LIAN_DATA_DIR
$processPort = $env:LIAN_PORT
$processHost = $env:LIAN_HOST
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$userData = [Environment]::GetEnvironmentVariable('LIAN_DATA_DIR', 'User')
$tag = ([IO.Path]::GetFileName($Archive) -replace '^lian-(v.+)-x86_64-pc-windows-msvc\.zip$', '$1')

# Only downloads are redirected to the locally assembled, checksummed archive.
# Health requests still use the real daemon through Invoke-RestMethod.
function Invoke-WebRequest {
  param([string]$Uri, [string]$OutFile, [switch]$UseBasicParsing)
  if ($Uri -eq "https://github.com/fixture/lian/releases/download/$tag/$([IO.Path]::GetFileName($Archive))") {
    Copy-Item -LiteralPath $Archive -Destination $OutFile
  } elseif ($Uri -eq "https://github.com/fixture/lian/releases/download/$tag/$([IO.Path]::GetFileName($Archive)).sha256") {
    Copy-Item -LiteralPath "$Archive.sha256" -Destination $OutFile
  } else { throw "Unexpected download in offline smoke: $Uri" }
}

try {
  $env:LIAN_PORT = '0'
  $env:LIAN_HOST = '127.0.0.1'
  # In-memory evaluation has no installer script path, just like irm | iex.
  $ErrorActionPreference = 'Continue'
  $result = & ([scriptblock]::Create($installer)) -Version $tag -Repo fixture/lian `
    -BinDir $bin -DataDir $data -NonInteractive -NoSetupHooks -Start -Json | ConvertFrom-Json
  if (-not $result.ok -or -not $result.configured.daemon_running -or -not $result.configured.native_desktop_bundle -or -not $result.configured.tui_bundle) {
    throw "Installer did not verify daemon, native and TUI payloads: $($result.error)"
  }
  if (-not (Test-Path -LiteralPath (Join-Path $data 'desktop\Lian\Lian.exe'))) { throw 'Native bundle layout lost.' }
  if ($result.paths.tui -ne (Join-Path $data 'tui') -or -not (Test-Path -LiteralPath (Join-Path $data 'tui\Lian\lian.exe') -PathType Leaf)) {
    throw 'TUI bundle layout lost.'
  }
  if ($ErrorActionPreference -ne 'Continue') { throw 'Installer changed the caller preference.' }
  $ErrorActionPreference = 'Stop'
  $cli = Join-Path $bin 'lian.exe'
  & $cli ui --no-open
  if ($LASTEXITCODE -ne 0) { throw 'Installed CLI did not discover the native app.' }
  & $cli ui --tui --no-open
  if ($LASTEXITCODE -ne 0) { throw 'Installed CLI did not discover the TUI app.' }
  $health = Invoke-RestMethod -Uri $result.endpoints.health -TimeoutSec 2
  if (-not $health.ok) { throw 'Installed daemon is not healthy.' }
  Write-Host 'Offline installer smoke passed: piped-script scope, bounded startup, real health, native and TUI payloads.'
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
    [Environment]::SetEnvironmentVariable('Path', $userPath, 'User')
    [Environment]::SetEnvironmentVariable('LIAN_DATA_DIR', $userData, 'User')
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
  }
}

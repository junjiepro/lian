import fs from 'node:fs';
import path from 'node:path';
import { redact } from './ci-utils.mjs';

// Keep OS/host bootstrap variables, never signing/cloud/CI credentials or profiles.
export function launchEnvironment(root, source = process.env, platform = process.platform) {
  const windows = platform === 'win32';
  const paths = windows ? path.win32 : path.posix;
  const inherited = new Set(['PATH', 'PATHEXT', 'SYSTEMROOT', 'SYSTEMDRIVE', 'WINDIR', 'COMSPEC',
    'PROGRAMFILES', 'PROGRAMFILES(X86)', 'PROGRAMW6432', 'COMMONPROGRAMFILES',
    'COMMONPROGRAMFILES(X86)', 'COMMONPROGRAMW6432', 'TEMP', 'TMP', 'USER', 'USERNAME', 'LOGNAME',
    'LANG', 'LC_ALL', 'TERM', 'COLORTERM', 'DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY',
    'DBUS_SESSION_BUS_ADDRESS', 'LD_LIBRARY_PATH', 'DYLD_LIBRARY_PATH', 'DYLD_FRAMEWORK_PATH']);
  const env = {};
  for (const name of Object.keys(source).sort()) {
    if (!inherited.has(name.toUpperCase())) continue;
    const key = windows ? name.toUpperCase() : name;
    if (!Object.hasOwn(env, key)) env[key] = source[name];
  }
  Object.assign(env, {
    HOME: root, USERPROFILE: root,
    XDG_DATA_HOME: paths.join(root, 'share'), XDG_CONFIG_HOME: paths.join(root, 'config'),
    APPDATA: paths.join(root, 'appdata'), LOCALAPPDATA: paths.join(root, 'localappdata'),
    LIAN_DATA_DIR: paths.join(root, 'data'), LIAN_PORT: '0', LIAN_HOST: '127.0.0.1', LIAN_NO_KEYCHAIN: '1',
    LIAN_SMOKE_PROCESS_PROOF: '1',
  });
  const pathKeys = Object.keys(env).filter((key) => windows ? key.toUpperCase() === 'PATH' : key === 'PATH');
  const original = pathKeys.map((key) => env[key]).find((value) => value) ?? '';
  for (const key of pathKeys) delete env[key];
  env.PATH = original.split(paths.delimiter).filter((dir) =>
    !fs.existsSync(paths.join(dir, windows ? 'nsh.exe' : 'nsh'))).join(paths.delimiter);
  return env;
}

const quote = (value) => `'${String(value).replaceAll("'", "''")}'`;

// Preserve the native pipeline under test, but never translate an unset native status to exit 0.
export function powershellCommand(executable, argv, proof = false) {
  return `$ErrorActionPreference = 'Stop'; $global:LASTEXITCODE = $null; ` +
    `& ${[executable, ...argv].map(quote).join(' ')} | Tee-Object -Variable lianOutput | Out-Null; ` +
    `$nativeExit = $LASTEXITCODE; $text = $lianOutput -join [Environment]::NewLine; ` +
    `if ($text.Length -gt 8192) { $text = $text.Substring($text.Length - 8192) }; ` +
    `$bytes = [Text.Encoding]::UTF8.GetBytes($text + [Environment]::NewLine); ` +
    `[Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length); ` +
    `if ($null -eq $nativeExit) { throw 'Native command supplied no exit code' }; ` +
    `if ($nativeExit -ne 0) { exit ([int]$nativeExit) }; ` +
    (proof ? `$proof = @($lianOutput | Where-Object { $_ -is [string] -and $_.StartsWith('LIAN_PROCESS_PROOF ') }); ` +
      `if ($proof.Count -ne 1) { throw 'Native daemon startup supplied no unique identity proof' }; ` : '') +
    'exit 0';
}

// Read only the fixture's creation-time log descriptor, never reopen a path after failure.
export function daemonLogDiagnostics(fd, offset = 0) {
  if (fd === undefined) return 'daemon_log=unavailable';
  try {
    const stat = fs.fstatSync(fd);
    if (!stat.isFile() || !Number.isSafeInteger(offset) || offset < 0
        || !Number.isSafeInteger(stat.size) || stat.size < offset || stat.size - offset > 65536) {
      return 'daemon_log=omitted (invalid, truncated or oversized snapshot)';
    }
    const bytes = Buffer.alloc(stat.size - offset);
    const count = fs.readSync(fd, bytes, 0, bytes.length, offset);
    const text = bytes.subarray(0, count).toString('utf8');
    const complete = text.slice(0, text.lastIndexOf('\n') + 1);
    return `daemon_log=${redact(complete).slice(-4096) || '<empty or incomplete>'}`;
  } catch (error) { return `daemon_log=unavailable (code=${error.code ?? 'unknown'})`; }
}

export function shellDiagnostics(result) {
  return `PowerShell host exit=${result.code}; stderr=${redact(result.stderr).slice(-4096)}; stdout=${redact(result.stdout).slice(-4096)}`;
}

export function requireShellResult(result, expected = 0) {
  if (result.code !== expected) {
    throw new Error(`Expected native exit=${expected}; ${shellDiagnostics(result)}`);
  }
  if (expected === 0 && (result.stdout.match(/^LIAN_PROCESS_PROOF .+$/gm) ?? []).length !== 1) {
    throw new Error(`PowerShell returned 0 without a unique native startup proof; ${shellDiagnostics(result)}`);
  }
  return result;
}

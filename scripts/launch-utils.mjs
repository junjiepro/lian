import { spawn } from 'node:child_process';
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

// All callers supply no input: provide an owned pipe and explicit EOF, not Windows NUL.
export function runLaunchCommand(executable, argv, { cwd, env, children, stage, timeout = 15000, windowsHide = false }) {
  return new Promise((resolve, reject) => {
    // With three created pipes, Windows libuv applies CREATE_NO_WINDOW when windowsHide is true.
    const child = spawn(executable, argv, { cwd, env, windowsHide, stdio: ['pipe', 'pipe', 'pipe'] });
    children.add(child);
    let stdout = '', stderr = '', inputError = '', outputError = '';
    let inputFinished = false, exited = false, stdoutEnded = false, stderrEnded = false;
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (chunk) => { stdout = (stdout + chunk).slice(-262144); });
    child.stderr.on('data', (chunk) => { stderr = (stderr + chunk).slice(-65536); });
    child.stdout.on('end', () => { stdoutEnded = true; });
    child.stderr.on('end', () => { stderrEnded = true; });
    child.stdout.on('error', (error) => { outputError = error.code ?? 'stdout-error'; });
    child.stderr.on('error', (error) => { outputError = error.code ?? 'stderr-error'; });
    child.on('exit', () => { exited = true; });
    child.stdin.on('finish', () => { inputFinished = true; });
    // No payload was sent; an early reader close still needs real exit/output verification.
    child.stdin.on('error', (error) => { inputError = error.code ?? 'stdin-error'; });
    child.stdin.end();
    const flat = (text) => redact(text).replace(/[\r\n]+/g, ' | ').slice(-4096);
    const phase = () => [stderr, stdout].map((text) =>
      [...text.matchAll(/^LIAN_PS_STAGE (native\.(?:begin|complete))\r?$/gm)].at(-1)?.[1]).find(Boolean) ?? 'not-seen';
    const diagnostic = () => `stage=${stage} command=${path.basename(executable)} pid=${child.pid ?? 'none'} windows_hide=${windowsHide} ` +
      `exit=${child.exitCode} signal=${child.signalCode ?? 'none'} exit_event=${exited} ` +
      `stdin_eof=${inputFinished} stdin_error=${inputError || 'none'} stdout_end=${stdoutEnded} stderr_end=${stderrEnded} ps_phase=${phase()} ` +
      `stderr=${flat(stderr)} stdout=${flat(stdout)}`;
    const timer = setTimeout(() => {
      // Keep all handles and descendants; unref is not a shutdown or cleanup proof.
      child.unref();
      for (const stream of [child.stdin, child.stdout, child.stderr]) stream.unref?.();
      reject(new Error(`Command output close is unverified after ${timeout / 1000}s; ${diagnostic()}; retain ${cwd}`));
    }, timeout);
    child.on('error', (error) => {
      clearTimeout(timer);
      reject(new Error(`Command spawn failed (${error.code ?? 'unknown'}); ${diagnostic()}; retain ${cwd}`));
    });
    child.on('close', (code) => {
      children.delete(child);
      clearTimeout(timer);
      if (outputError) reject(new Error(`Command output failed (${outputError}); ${diagnostic()}; retain ${cwd}`));
      else resolve({ code, stdout, stderr });
    });
  });
}

// Keep the exact same console-free host invocation in the early and archived Windows checks.
export function runPowerShellCommand(host, command, options) {
  return runLaunchCommand(host, ['-NoProfile', '-NonInteractive', '-Command', command], { ...options, windowsHide: true });
}

const quote = (value) => `'${String(value).replaceAll("'", "''")}'`;
// Pipeline output is not an immediate entry marker; write and flush the owned stderr stream directly.
const powershellStage = (name) => `$stageBytes = [Text.Encoding]::UTF8.GetBytes('LIAN_PS_STAGE ${name}' + [Environment]::NewLine); ` +
  `$stageError.Write($stageBytes, 0, $stageBytes.Length); $stageError.Flush(); `;

// Capture native stdout by assignment instead of Tee-Object: Windows PowerShell 5.1
// can stall on a multi-stage pipeline after a console-free native command.
export function powershellCommand(executable, argv, proof = false) {
  return `$ErrorActionPreference = 'Stop'; $global:LASTEXITCODE = $null; $stageError = [Console]::OpenStandardError(); ` +
    powershellStage('native.begin') +
    `$lianOutput = @(& ${[executable, ...argv].map(quote).join(' ')}); ` +
    `$nativeExit = $LASTEXITCODE; ` + powershellStage('native.complete') +
    `$text = $lianOutput -join [Environment]::NewLine; ` +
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

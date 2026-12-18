#!/usr/bin/env node
// Bounded helper checks; actual PowerShell/native lifetime checks stay in launch-smoke.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { createSmokeRoot } from './smoke-root.mjs';
import { daemonLogDiagnostics, launchEnvironment, powershellCommand, requireShellResult, runLaunchCommand, runPowerShellCommand, shellDiagnostics } from './launch-utils.mjs';

const root = "C:\\isolated's home";
const source = {
  PATH: 'C:\\lian-helper-uppercase', Path: 'C:\\lian-helper-mixedcase',
  PathExt: '.COM;.EXE;.BAT;.CMD', SystemRoot: 'C:\\Windows', SystemDrive: 'C:',
  ComSpec: 'C:\\Windows\\System32\\cmd.exe', ProgramFiles: 'C:\\Program Files',
  'ProgramFiles(x86)': 'C:\\Program Files (x86)', ProgramW6432: 'C:\\Program Files',
  HOME: 'actor-home', USERPROFILE: 'actor-profile', APPDATA: 'actor-appdata',
  LOCALAPPDATA: 'actor-localappdata', PSModulePath: 'actor-modules',
  NODE_OPTIONS: '--require actor-module', BASH_ENV: 'actor-shell',
  GITHUB_TOKEN: root, SIGNING_KEY_B64: root,
  LIAN_TOKEN: root, LIAN_UI_BIN: 'actor-ui',
};
const windows = launchEnvironment(root, source, 'win32');
assert.equal(windows.PATH, source.PATH, 'Windows environment keys must deduplicate deterministically');
assert.equal(windows.PATHEXT, source.PathExt);
for (const name of ['SystemRoot', 'SystemDrive', 'ComSpec', 'ProgramFiles', 'ProgramFiles(x86)', 'ProgramW6432']) {
  assert.equal(windows[name.toUpperCase()], source[name]);
}
assert.equal(windows.HOME, root);
assert.equal(windows.USERPROFILE, root);
assert.equal(windows.LIAN_DATA_DIR, `${root}\\data`);
assert.equal(windows.APPDATA, `${root}\\appdata`);
assert.equal(windows.LOCALAPPDATA, `${root}\\localappdata`);
assert.equal(windows.XDG_CONFIG_HOME, `${root}\\config`);
assert.equal(windows.LIAN_SMOKE_PROCESS_PROOF, '1');
for (const name of ['Path', 'PSMODULEPATH', 'NODE_OPTIONS', 'BASH_ENV', 'GITHUB_TOKEN',
  'SIGNING_KEY_B64', 'LIAN_TOKEN', 'LIAN_UI_BIN']) assert.equal(Object.hasOwn(windows, name), false);
for (const platform of ['linux', 'darwin']) {
  const env = launchEnvironment('/isolated', { PATH: '', HOME: 'actor-home', LIAN_TOKEN: 'offline-credential' }, platform);
  assert.equal(env.HOME, '/isolated');
  assert.equal(env.LIAN_DATA_DIR, '/isolated/data');
  assert.equal(env.APPDATA, '/isolated/appdata');
  assert.equal(Object.hasOwn(env, 'LIAN_TOKEN'), false);
}

const command = powershellCommand(`${root}\\lian.exe`, ['--data-dir', root, 'daemon', 'start'], true);
assert.ok(command.includes("& 'C:\\isolated''s home\\lian.exe' '--data-dir' 'C:\\isolated''s home' 'daemon' 'start' | Tee-Object -Variable lianOutput | Out-Null;"));
for (const guard of ["$ErrorActionPreference = 'Stop'", '$global:LASTEXITCODE = $null',
  '$nativeExit = $LASTEXITCODE', '$null -eq $nativeExit', 'exit ([int]$nativeExit)',
  '$proof.Count -ne 1', '[Text.Encoding]::UTF8.GetBytes', '[Console]::OpenStandardOutput().Write',
  '[Console]::OpenStandardError()', '$stageError.Write', '$stageError.Flush()',
  'LIAN_PS_STAGE native.begin', 'LIAN_PS_STAGE native.complete']) {
  assert.ok(command.includes(guard), `Missing PowerShell boundary: ${guard}`);
}
assert.ok(command.indexOf('$nativeExit = $LASTEXITCODE') < command.indexOf('LIAN_PS_STAGE native.complete'));
assert.ok(command.indexOf('$nativeExit = $LASTEXITCODE') < command.indexOf('$bytes ='));
assert.ok(!powershellCommand('C:\\node.exe', ['-e', 'process.exit(37)']).includes('$proof.Count'));

const proof = `LIAN_PROCESS_PROOF ${JSON.stringify({ pid: 42, start: '18446744073709551615', image: `${root}\\liand.exe` })}\r\n`;
const started = { code: 0, stdout: proof, stderr: '' };
assert.equal(requireShellResult(started), started);
assert.equal(requireShellResult({ code: 37, stdout: '', stderr: '' }, 37).code, 37);
for (const result of [{ code: null, stdout: proof, stderr: '' }, { code: 1, stdout: proof, stderr: '' },
  { code: 0, stdout: '', stderr: 'native invocation failed' }, { code: 0, stdout: proof + proof, stderr: '' }]) {
  assert.throws(() => requireShellResult(result));
}
const failed = { code: 7, stdout: 'stdout-tail',
  stderr: 'x'.repeat(16000) + ' token=offline-launch-credential; native-stage' };
const diagnostic = shellDiagnostics(failed);
assert.ok(diagnostic.includes('stdout-tail') && diagnostic.includes('native-stage'));
assert.ok(!diagnostic.includes('offline-launch-credential'));
assert.ok(diagnostic.length < 8300, 'Host diagnostics must bound both streams');
assert.throws(() => requireShellResult(failed), (error) =>
  error.message.includes('stdout-tail') && error.message.includes('native-stage')
  && !error.message.includes('offline-launch-credential') && error.message.length < 8400);

const fixture = createSmokeRoot('lian-launch-helpers-');
const children = new Set();
let fd, accepted = false;
try {
  const options = { cwd: fixture.path, env: launchEnvironment(fixture.path), children };
  if (process.platform === 'win32') {
    for (const name of ['LIAN_DATA_DIR', 'APPDATA', 'LOCALAPPDATA', 'XDG_DATA_HOME', 'XDG_CONFIG_HOME']) {
      fs.mkdirSync(options.env[name], { recursive: true, mode: 0o700 });
    }
    for (const host of ['powershell.exe', 'pwsh.exe']) {
      const result = requireShellResult(await runPowerShellCommand(host, powershellCommand(process.execPath, ['-e', 'process.exit(37)']),
        { ...options, stage: `helper.windows-ps-native-exit:${host}` }), 37);
      assert.match(result.stderr, /^LIAN_PS_STAGE native.begin\r?$/m);
      assert.match(result.stderr, /^LIAN_PS_STAGE native.complete\r?$/m);
      assert.equal(children.size, 0);
      console.log(`PASS: windowless ${host} native exit 37 with flushed stderr phases.`);
    }
  } else {
    console.log('SKIP: real PowerShell host controls require Windows; platform-neutral helper checks follow.');
  }
  const eof = await runLaunchCommand(process.execPath, ['-e',
    "process.stdin.on('end', () => { process.stdout.write('stdin-eof-observed\\n'); process.exitCode = 37; }); process.stdin.resume();"],
    { ...options, stage: 'helper.stdin-eof', timeout: 3000, windowsHide: true });
  assert.equal(eof.code, 37);
  assert.ok(eof.stdout.includes('stdin-eof-observed'));
  assert.equal(children.size, 0);
  const timed = runLaunchCommand(process.execPath, ['-e',
    "process.stdout.write('native-ready\\n'); process.stderr.write('token=' + process.pid + '\\n'); setTimeout(() => {}, 1000);"],
    { ...options, stage: 'helper.timeout', timeout: 300 });
  const child = [...children][0];
  const naturalClose = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('Synthetic child close remains unverified')), 5000);
    child.once('close', () => { clearTimeout(timer); resolve(); });
  });
  naturalClose.catch(() => {});
  await assert.rejects(timed, (error) => error.message.includes('stage=helper.timeout')
    && error.message.includes(`command=${path.basename(process.execPath)}`)
    && error.message.includes('exit_event=') && error.message.includes('stdout_end=')
    && error.message.includes('stderr_end=') && error.message.includes('stdin_eof=') && error.message.includes('ps_phase=')
    && !/token=\d/.test(error.message) && !error.message.includes('\n'));
  assert.ok(children.has(child), 'Timeout must retain the owned live child instead of killing or disposing it');
  await naturalClose;
  assert.equal(children.size, 0);
  const file = path.join(fixture.path, 'liand.log');
  fd = fs.openSync(file, 'wx+', 0o600);
  fs.writeSync(fd, 'token=offline-log-credential; original-owner-log\nWindows 日志\n');
  const checkpoint = fs.fstatSync(fd).size;
  fs.writeSync(fd, 'fresh-start-log\nincomplete-record');
  fs.renameSync(file, path.join(fixture.path, 'original.log'));
  fs.writeFileSync(file, 'replacement-path-log\n', { flag: 'wx', mode: 0o600 });
  const log = daemonLogDiagnostics(fd);
  assert.ok(log.includes('original-owner-log') && log.includes('Windows 日志'));
  assert.ok(!log.includes('offline-log-credential') && !log.includes('replacement-path-log'));
  const fresh = daemonLogDiagnostics(fd, checkpoint);
  assert.ok(fresh.includes('fresh-start-log') && !fresh.includes('original-owner-log') && !fresh.includes('incomplete-record'));
  assert.ok(daemonLogDiagnostics(fd, -1).includes('omitted'));
  assert.ok(daemonLogDiagnostics(fd, fs.fstatSync(fd).size + 1).includes('omitted'));
  fs.ftruncateSync(fd, 0);
  fs.writeSync(fd, 'x'.repeat(65537), 0, 'utf8');
  assert.ok(daemonLogDiagnostics(fd).includes('omitted'));
  assert.ok(daemonLogDiagnostics(undefined).includes('unavailable'));
  accepted = true;
} finally {
  if (fd !== undefined) fs.closeSync(fd);
  try {
    if (accepted) fixture.dispose(process.platform === 'win32' ? 'python' : 'python3');
    else console.error(`Retained failed launch-helper root: ${fixture.path}`);
  } finally { fixture.close(); }
}
console.log('PASS: explicit stdin EOF/exit37, timeout state and natural-child retention, isolated environment, PowerShell quoting/status/proof guards, duplicate-proof rejection, bounded redacted diagnostics and creation-FD-only startup logs.');
console.log('Scope: Windows also runs real windowless PowerShell 5.1/7 exit-37 controls; daemon/Desktop native startup and exit remain archived launch-smoke checks on matching hosts.');

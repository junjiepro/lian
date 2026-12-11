#!/usr/bin/env node
// Real-process smoke: isolated state, no hooks, cloud login, or installation.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const args = process.argv.slice(2);
const option = (name) => {
  const index = args.indexOf(name);
  return index < 0 ? undefined : args[index + 1];
};
const binDir = path.resolve(option('--bin-dir') ?? 'target/debug');
const desktopDir = option('--desktop-dir');
const tuiDir = option('--tui-dir');
const launchDesktop = args.includes('--launch-desktop');
const launchTui = args.includes('--launch-tui');
const windows = process.platform === 'win32';
const cli = path.join(binDir, windows ? 'lian.exe' : 'lian');
assert.ok(fs.existsSync(cli), `Build the CLI first: ${cli}`);
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'lian-launch-'));
const data = path.join(root, 'data');
const env = { ...process.env, HOME: root, USERPROFILE: root, LIAN_DATA_DIR: data, LIAN_PORT: '0', LIAN_HOST: '127.0.0.1' };
delete env.LIAN_UI_BIN;
delete env.LIAN_TUI_BIN;
// Packaged launch must not depend on a developer's nsh installation or checkout.
env.PATH = (env.PATH ?? '').split(path.delimiter).filter((dir) =>
  !fs.existsSync(path.join(dir, windows ? 'nsh.exe' : 'nsh'))).join(path.delimiter);
let daemonPid;
let desktopPid;
let occupied;

function run(executable, argv, overrides = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(executable, argv, { cwd: root, env: { ...env, ...overrides }, stdio: ['ignore', 'pipe', 'pipe'] });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (chunk) => { stdout += chunk; });
    child.stderr.on('data', (chunk) => { stderr += chunk; });
    const timer = setTimeout(() => {
      child.kill();
      child.stdout.destroy();
      child.stderr.destroy();
      reject(new Error(`Command did not close its output pipes within 15s: ${argv.join(' ')}`));
    }, 15000);
    child.on('error', (error) => { clearTimeout(timer); reject(error); });
    child.on('close', (code) => { clearTimeout(timer); resolve({ code, stdout, stderr }); });
  });
}
const lian = (argv, overrides) => run(cli, argv, overrides);
const passed = (result) => { assert.equal(result.code, 0, result.stderr || result.stdout); return result; };
const info = () => JSON.parse(fs.readFileSync(path.join(data, 'daemon.json'), 'utf8'));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

try {
  passed(await lian(['daemon', 'start']));
  daemonPid = info().pid;
  process.kill(daemonPid, 0);
  passed(await lian(['daemon', 'start']));
  assert.equal(info().pid, daemonPid, 'Second start must reuse the healthy daemon');
  const doctor = JSON.parse(passed(await lian(['doctor', '--json'])).stdout);
  assert.equal(doctor.ok, true, 'Doctor must observe real daemon health');
  if (windows) {
    const escaped = cli.replaceAll("'", "''");
    const command = `& '${escaped}' daemon start | Out-Null; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`;
    // Each PowerShell host must spawn a NEW daemon through the troublesome pipeline.
    for (const host of ['powershell.exe', 'pwsh.exe']) {
      passed(await lian(['daemon', 'stop']));
      for (let i = 0; fs.existsSync(path.join(data, 'daemon.json')) && i < 50; i += 1) await sleep(100);
      assert.ok(!fs.existsSync(path.join(data, 'daemon.json')), 'Previous daemon did not stop');
      const previousPid = daemonPid;
      passed(await run(host, ['-NoProfile', '-NonInteractive', '-Command', command]));
      daemonPid = info().pid;
      assert.notEqual(daemonPid, previousPid);
      process.kill(daemonPid, 0); // The PowerShell launcher has exited; daemon survives.
      passed(await lian(['daemon', 'start']));
      assert.equal(info().pid, daemonPid);
    }
  }
  passed(await lian(['status', '--json']));
  const web = passed(await lian(['ui', '--web', '--no-open']));
  assert.ok(web.stdout.includes(`http://127.0.0.1:${info().port}/`));
  const missing = await lian(['ui', '--no-open']);
  assert.notEqual(missing.code, 0, 'Missing desktop must not silently fall back to a browser');
  assert.match(missing.stderr, /native|desktop/i);

  if (desktopDir) {
    const packageName = process.platform === 'darwin' ? 'Lian.app' : 'Lian';
    const source = path.join(path.resolve(desktopDir), packageName);
    assert.ok(fs.existsSync(source), `Missing native package: ${source}`);
    fs.cpSync(source, path.join(data, 'desktop', packageName), { recursive: true, dereference: false, verbatimSymlinks: true });
    const native = passed(await lian(['ui', '--no-open']));
    assert.match(native.stdout, /native desktop/);
    assert.ok(native.stdout.includes(path.join(data, 'desktop', packageName)));
    assert.ok(!native.stdout.includes('http://'), 'Default UI is native, not Web');
    if (launchDesktop) {
      const launched = passed(await lian(['ui']));
      const match = launched.stdout.match(/pid=(\d+)/);
      assert.ok(match, 'Native launcher must report the spawned process');
      desktopPid = Number(match[1]);
      await sleep(2000);
      process.kill(desktopPid, 0);
      console.log('Native desktop stayed alive without nsh or a source checkout');
    }
  }

  const missingTui = await lian(['ui', '--tui', '--no-open']);
  assert.notEqual(missingTui.code, 0, 'Missing TUI must not fall back to desktop or Web');
  assert.match(missingTui.stderr, /TUI/);
  assert.notEqual((await lian(['ui', '--web', '--tui'])).code, 0, 'UI modes are mutually exclusive');
  if (tuiDir) {
    const source = path.join(path.resolve(tuiDir), 'Lian');
    assert.ok(fs.existsSync(source), `Missing TUI package: ${source}`);
    fs.cpSync(source, path.join(data, 'tui', 'Lian'), { recursive: true, dereference: false, verbatimSymlinks: true });
    const terminal = passed(await lian(['ui', '--tui', '--no-open']));
    assert.ok(terminal.stdout.includes(path.join(data, 'tui', 'Lian', windows ? 'lian.exe' : 'lian')));
    if (launchTui) {
      assert.equal(process.platform, 'linux', 'Real PTY smoke currently runs on Linux');
      passed(await lian(['emit', '--id', 'tui-smoke', '--source', 'claude-code', '--title', 'Isolated TUI smoke', '--ttl-ms', '30000']));
      const smoke = path.join(path.dirname(fileURLToPath(import.meta.url)), 'tui-smoke.py');
      const launched = passed(await run('python3', [smoke, cli]));
      console.log(launched.stdout.trim());
    }
  } else {
    assert.ok(!launchTui, '--launch-tui requires --tui-dir');
  }

  occupied = net.createServer();
  await new Promise((resolve) => occupied.listen(0, '127.0.0.1', resolve));
  const failed = await lian(['daemon', 'start'], {
    LIAN_DATA_DIR: path.join(root, 'conflict'), LIAN_PORT: String(occupied.address().port),
  });
  assert.notEqual(failed.code, 0, 'Port collision must fail rather than claim startup success');
  assert.match(failed.stderr, /startup|ready|liand exited/);
  console.log('Launcher smoke passed: health, idempotency, bounded failure, native/TUI/Web separation');
} finally {
  if (occupied) await new Promise((resolve) => occupied.close(resolve));
  if (desktopPid) { try { process.kill(desktopPid, 'SIGKILL'); } catch { /* Already exited. */ } }
  // The launcher can fail after spawning, before its PID is assigned above.
  try { daemonPid = info().pid; } catch { /* No live metadata in this isolated directory. */ }
  // Only this isolated daemon is stopped; never touch a user's existing instance.
  if (daemonPid) {
    try { await lian(['daemon', 'stop']); } catch { /* Fall back below. */ }
    await sleep(300);
    try { process.kill(daemonPid, 'SIGKILL'); } catch { /* Graceful shutdown completed. */ }
  }
  fs.rmSync(root, { recursive: true, force: true });
}

#!/usr/bin/env node
// Real-process smoke: isolated state, no hooks, cloud login, or installation.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';
import http from 'node:http';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const args = process.argv.slice(2);
const option = (name) => {
  const index = args.indexOf(name);
  return index < 0 ? undefined : args[index + 1];
};
const binDir = path.resolve(option('--bin-dir') ?? 'target/debug');
const desktopDir = option('--desktop-dir');
const tuiDir = option('--tui-dir');
const webDir = option('--web-dir');
const expectedVersion = option('--version');
const launchDesktop = args.includes('--launch-desktop');
const launchTui = args.includes('--launch-tui');
const windows = process.platform === 'win32';
const cli = path.join(binDir, windows ? 'lian.exe' : 'lian');
assert.ok(fs.existsSync(cli), `Build the CLI first: ${cli}`);
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'lian-launch-'));
const data = path.join(root, 'data');
const env = {
  ...process.env, HOME: root, USERPROFILE: root,
  XDG_DATA_HOME: path.join(root, 'share'), XDG_CONFIG_HOME: path.join(root, 'config'),
  APPDATA: path.join(root, 'appdata'), LOCALAPPDATA: path.join(root, 'localappdata'),
  LIAN_DATA_DIR: data, LIAN_PORT: '0', LIAN_HOST: '127.0.0.1',
};
delete env.LIAN_UI_BIN;
delete env.LIAN_TUI_BIN;
delete env.LIAN_TOKEN;
delete env.LIAN_DAEMON_URL;
if (webDir) env.LIAN_WEB_DIR = path.resolve(webDir);
// Packaged launch must not depend on a developer's nsh installation or checkout.
const pathKeys = Object.keys(env).filter((key) => windows ? key.toUpperCase() === 'PATH' : key === 'PATH');
const inheritedPath = pathKeys.map((key) => env[key]).find((value) => value) ?? '';
for (const key of pathKeys) delete env[key];
env.PATH = inheritedPath.split(path.delimiter).filter((dir) =>
  !fs.existsSync(path.join(dir, windows ? 'nsh.exe' : 'nsh'))).join(path.delimiter);
let daemonPid;
let desktopPid;
let stubUiPid;
let occupied;
let proxy;
const proxySockets = new Set();
const proxyUpgrades = [];
const proxyHttpPaths = [];
let stage = 'init';

function run(executable, argv, overrides = {}, timeout = 15000) {
  return new Promise((resolve, reject) => {
    const child = spawn(executable, argv, { cwd: root, env: { ...env, ...overrides }, stdio: ['ignore', 'pipe', 'pipe'] });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (chunk) => { stdout += chunk; });
    child.stderr.on('data', (chunk) => { stderr += chunk; });
    const timer = setTimeout(() => {
      const exited = child.exitCode !== null;
      const code = child.exitCode;
      child.kill();
      child.stdout.destroy();
      child.stderr.destroy();
      reject(new Error(`Command did not close its output pipes within ${timeout / 1000}s (exited=${exited}, code=${code}): ${argv.join(' ')}`));
    }, timeout);
    child.on('error', (error) => { clearTimeout(timer); reject(error); });
    child.on('close', (code) => { clearTimeout(timer); resolve({ code, stdout, stderr }); });
  });
}
const lian = (argv, overrides) => run(cli, argv, overrides);
const passed = (result) => { assert.equal(result.code, 0, result.stderr || result.stdout); return result; };
const info = () => JSON.parse(fs.readFileSync(path.join(data, 'daemon.json'), 'utf8'));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function startProxy() {
  // Exercise the complete selected base URL, including a reverse-proxy prefix.
  const prefix = '/hub';
  proxy = http.createServer((request, response) => {
    if (!request.url.startsWith(`${prefix}/`)) { response.writeHead(404).end(); return; }
    proxyHttpPaths.push(request.url.split('?')[0]);
    const upstream = http.request({
      host: '127.0.0.1', port: info().port, method: request.method,
      path: request.url.slice(prefix.length), headers: request.headers,
    }, (result) => {
      response.writeHead(result.statusCode, result.headers);
      result.pipe(response);
    });
    upstream.on('error', () => response.destroy());
    request.pipe(upstream);
  });
  const track = (socket) => {
    proxySockets.add(socket);
    socket.on('close', () => proxySockets.delete(socket));
  };
  proxy.on('connection', track);
  proxy.on('upgrade', (request, socket, head) => {
    if (!request.url.startsWith(`${prefix}/`)) { socket.destroy(); return; }
    proxyUpgrades.push(request.url.split('?')[0]);
    const upstream = net.connect(info().port, '127.0.0.1', () => {
      const headers = [];
      for (let i = 0; i < request.rawHeaders.length; i += 2) {
        headers.push(`${request.rawHeaders[i]}: ${request.rawHeaders[i + 1]}`);
      }
      upstream.write(`${request.method} ${request.url.slice(prefix.length)} HTTP/1.1\r\n${headers.join('\r\n')}\r\n\r\n`);
      if (head.length) upstream.write(head);
      socket.pipe(upstream);
      upstream.pipe(socket);
    });
    track(upstream);
    upstream.on('error', () => socket.destroy());
    socket.on('error', () => upstream.destroy());
    socket.on('close', () => upstream.destroy());
  });
  await new Promise((resolve) => proxy.listen(0, '127.0.0.1', resolve));
  return `http://127.0.0.1:${proxy.address().port}${prefix}`;
}

try {
  stage = 'daemon-start';
  passed(await lian(['daemon', 'start']));
  daemonPid = info().pid;
  process.kill(daemonPid, 0);
  stage = 'daemon-idempotency';
  passed(await lian(['daemon', 'start']));
  assert.equal(info().pid, daemonPid, 'Second start must reuse the healthy daemon');
  stage = 'doctor';
  const doctor = JSON.parse(passed(await lian(['doctor', '--json'])).stdout);
  assert.equal(doctor.ok, true, 'Doctor must observe real daemon health');
  if (windows) {
    const escaped = cli.replaceAll("'", "''");
    const command = `& '${escaped}' daemon start | Out-Null; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`;
    // Each PowerShell host must spawn a NEW daemon through the troublesome pipeline.
    for (const host of ['powershell.exe', 'pwsh.exe']) {
      stage = `windows-stop:${host}`;
      passed(await lian(['daemon', 'stop']));
      for (let i = 0; fs.existsSync(path.join(data, 'daemon.json')) && i < 50; i += 1) await sleep(100);
      assert.ok(!fs.existsSync(path.join(data, 'daemon.json')), 'Previous daemon did not stop');
      const previousPid = daemonPid;
      stage = `windows-ps-start:${host}`;
      passed(await run(host, ['-NoProfile', '-NonInteractive', '-Command', command]));
      daemonPid = info().pid;
      assert.notEqual(daemonPid, previousPid);
      process.kill(daemonPid, 0); // The PowerShell launcher has exited; daemon survives.
      stage = `windows-ps-idempotency:${host}`;
      passed(await lian(['daemon', 'start']));
      assert.equal(info().pid, daemonPid);
    }
  }
  stage = 'status';
  passed(await lian(['status', '--json']));
  const selectedUrl = launchDesktop || launchTui ? await startProxy() : undefined;
  stage = 'web-ui';
  const web = passed(await lian(['ui', '--web', '--no-open']));
  const base = `http://127.0.0.1:${info().port}`;
  assert.ok(web.stdout.includes(`${base}/`));
  stage = 'web-security';
  const request = (url, options = {}) => fetch(url, { ...options, redirect: 'manual', signal: AbortSignal.timeout(5000) });
  const unauthorized = await request(`${base}/v1/tasks`, { headers: { Origin: 'https://evil.invalid' } });
  assert.equal(unauthorized.status, 401, 'Unauthenticated archive API must reject access.');
  assert.ok(!['*', 'https://evil.invalid'].includes(unauthorized.headers.get('access-control-allow-origin')), 'Archive API must not allow attacker CORS.');
  const landing = await request(`${base}/`);
  assert.ok(landing.headers.get('set-cookie') === null, 'Bare GET / must not mint an authenticated cookie.');
  if (webDir) {
    assert.equal(landing.status, 200);
    assert.equal(await landing.text(), fs.readFileSync(path.join(path.resolve(webDir), 'index.html'), 'utf8'), 'Daemon must serve the archived Web bundle.');
  }
  const bootstrap = web.stdout.match(/http:\/\/127\.0\.0\.1:\d+\/\?bootstrap=[a-f0-9]{64}/)?.[0];
  assert.ok(bootstrap, 'Archive CLI must obtain a one-time Local Web bootstrap URL.');
  const exchanged = await request(bootstrap);
  assert.equal(exchanged.status, 302, 'One-time bootstrap must redirect to the clean landing page.');
  const cookie = exchanged.headers.get('set-cookie');
  assert.ok(cookie && /HttpOnly/i.test(cookie), 'Bootstrap must issue an HttpOnly cookie.');
  assert.equal((await request(bootstrap)).status, 401, 'Bootstrap replay must be rejected.');
  const headers = { Cookie: cookie.split(';')[0], Origin: base };
  assert.equal((await request(`${base}/v1/tasks`, { headers })).status, 200, 'Same-origin cookie auth must reach the archive API.');
  if (expectedVersion) {
    const version = await request(`${base}/v1/system/version`, { headers });
    assert.equal(version.status, 200);
    assert.equal((await version.json()).version, expectedVersion, 'Daemon binary version must match the archive.');
  }
  console.log('Archived Web and security smoke passed: auth, CORS, one-time bootstrap, cookie and daemon version');
  stage = 'missing-desktop';
  const missing = await lian(['ui', '--no-open']);
  assert.notEqual(missing.code, 0, 'Missing desktop must not silently fall back to a browser');
  assert.match(missing.stderr, /native|desktop/i);

  stage = 'detached-ui-stdio';
  {
    const stubDir = path.join(root, 'stub-ui');
    fs.mkdirSync(stubDir, { recursive: true });
    const longStub = path.join(stubDir, windows ? 'long-ui.cmd' : 'long-ui.sh');
    const failStub = path.join(stubDir, windows ? 'fail-ui.cmd' : 'fail-ui.sh');
    if (windows) {
      fs.writeFileSync(longStub, `@"${process.execPath}" -e "process.stderr.write('x'.repeat(70000)); setTimeout(() => {}, 5000)"\r\n`);
      fs.writeFileSync(failStub, '@echo fatal-native-diag 1>&2\r\n@exit /b 42\r\n');
    } else {
      fs.writeFileSync(longStub, `#!/bin/sh\nexec "${process.execPath}" -e "process.stderr.write('x'.repeat(70000)); setTimeout(() => {}, 5000)"\n`, { mode: 0o755 });
      fs.writeFileSync(failStub, '#!/bin/sh\nprintf "fatal-native-diag\\n" >&2\nexit 42\n', { mode: 0o755 });
    }
    const displayEnv = process.platform === 'linux' ? { DISPLAY: ':1' } : {};
    const startedAt = Date.now();
    const detached = passed(await run(cli, ['ui'], { ...displayEnv, LIAN_UI_BIN: longStub }, 3000));
    const elapsed = Date.now() - startedAt;
    assert.ok(elapsed < 2500, `Detached UI launcher must close caller stdio pipes promptly (elapsed=${elapsed}ms)`);
    const pidMatch = detached.stdout.match(/pid=(\d+)/);
    assert.ok(pidMatch, `Detached UI launcher must report spawned pid: ${detached.stdout}`);
    stubUiPid = Number(pidMatch[1]);
    process.kill(stubUiPid, 0);
    if (windows) {
      spawnSync('taskkill', ['/F', '/T', '/PID', String(stubUiPid)], { stdio: 'ignore' });
    } else {
      try { process.kill(stubUiPid, 'SIGKILL'); } catch { /* Already exited. */ }
    }
    stubUiPid = undefined;

    const crashed = await run(cli, ['ui'], { ...displayEnv, LIAN_UI_BIN: failStub }, 3000);
    assert.notEqual(crashed.code, 0, 'Immediately crashing native UI must fail the launcher');
    assert.match(crashed.stderr, /fatal-native-diag/, 'Early native crash diagnostics must surface from desktop.log');
    assert.match(crashed.stderr, /desktop\.log/, 'Early native crash error must point to desktop.log');
  }

  if (desktopDir) {
    stage = 'desktop-copy';
    const packageName = process.platform === 'darwin' ? 'Lian.app' : 'Lian';
    const source = path.join(path.resolve(desktopDir), packageName);
    assert.ok(fs.existsSync(source), `Missing native package: ${source}`);
    fs.cpSync(source, path.join(data, 'desktop', packageName), { recursive: true, dereference: false, verbatimSymlinks: true });
    const native = passed(await lian(['ui', '--no-open']));
    assert.match(native.stdout, /native desktop/);
    assert.ok(native.stdout.includes(path.join(data, 'desktop', packageName)));
    assert.ok(!native.stdout.includes('http://'), 'Default UI is native, not Web');
    if (launchDesktop) {
      stage = 'desktop-launch';
      // This copied app must never forward a test launch to another running Lian.
      const resources = process.platform === 'darwin' ? 'Contents/Resources/nsh' : 'nsh';
      const metadataPath = path.join(data, 'desktop', packageName, resources, 'app.json');
      const metadata = JSON.parse(fs.readFileSync(metadataPath, 'utf8'));
      metadata.id = `dev.lian.smoke${process.pid}.${path.basename(root).replaceAll('-', '')}`;
      fs.writeFileSync(metadataPath, JSON.stringify(metadata));
      const before = proxyUpgrades.length;
      const beforeHttp = proxyHttpPaths.length;
      const launched = passed(await lian(['--url', selectedUrl, 'ui'], { LIAN_TOKEN: info().token }));
      const match = launched.stdout.match(/pid=(\d+)/);
      assert.ok(match, 'Native launcher must report the spawned process');
      desktopPid = Number(match[1]);
      stage = 'desktop-connect';
      let desktopAlive = true;
      for (let i = 0; proxyUpgrades.length === before && i < 100; i += 1) {
        try { process.kill(desktopPid, 0); } catch { desktopAlive = false; break; }
        await sleep(100);
      }
      assert.ok(
        desktopAlive,
        `Native desktop exited before connecting (pid=${desktopPid}, upgrades=${JSON.stringify(proxyUpgrades.slice(before))}, http=${JSON.stringify(proxyHttpPaths.slice(beforeHttp))})`
      );
      process.kill(desktopPid, 0);
      assert.ok(
        proxyUpgrades.slice(before).includes('/hub/v1/ws'),
        `Native desktop must connect to the selected isolated daemon (upgrades=${JSON.stringify(proxyUpgrades.slice(before))}, http=${JSON.stringify(proxyHttpPaths.slice(beforeHttp))})`
      );
      console.log('Native desktop connected to the isolated prefixed endpoint without nsh');
    }
  }

  stage = 'missing-tui';
  const missingTui = await lian(['ui', '--tui', '--no-open']);
  assert.notEqual(missingTui.code, 0, 'Missing TUI must not fall back to desktop or Web');
  assert.match(missingTui.stderr, /TUI/);
  assert.notEqual((await lian(['ui', '--web', '--tui'])).code, 0, 'UI modes are mutually exclusive');
  if (tuiDir) {
    stage = 'tui-copy';
    const source = path.join(path.resolve(tuiDir), 'Lian');
    assert.ok(fs.existsSync(source), `Missing TUI package: ${source}`);
    fs.cpSync(source, path.join(data, 'tui', 'Lian'), { recursive: true, dereference: false, verbatimSymlinks: true });
    const terminal = passed(await lian(['ui', '--tui', '--no-open']));
    const tuiNames = windows ? ['lian-tui.exe', 'lian.exe'] : ['lian-tui', 'lian'];
    assert.ok(tuiNames.some((name) => terminal.stdout.includes(path.join(data, 'tui', 'Lian', name))));
    if (launchTui) {
      stage = 'tui-launch';
      assert.equal(process.platform, 'linux', 'Real PTY smoke currently runs on Linux');
      passed(await lian(['emit', '--id', 'tui-smoke', '--source', 'claude-code', '--title', 'Isolated TUI smoke', '--ttl-ms', '30000']));
      const smoke = path.join(path.dirname(fileURLToPath(import.meta.url)), 'tui-smoke.py');
      const before = proxyUpgrades.length;
      const launched = passed(await run('python3', [smoke, cli, selectedUrl], { LIAN_TOKEN: info().token }, 25000));
      assert.ok(proxyUpgrades.slice(before).includes('/hub/v1/ws'), 'TUI must retain the selected endpoint path prefix');
      console.log(launched.stdout.trim());
    }
  } else {
    assert.ok(!launchTui, '--launch-tui requires --tui-dir');
  }

  stage = 'port-conflict';
  occupied = net.createServer();
  await new Promise((resolve) => occupied.listen(0, '127.0.0.1', resolve));
  const failed = await lian(['daemon', 'start'], {
    LIAN_DATA_DIR: path.join(root, 'conflict'), LIAN_PORT: String(occupied.address().port),
  });
  assert.notEqual(failed.code, 0, 'Port collision must fail rather than claim startup success');
  assert.match(failed.stderr, /startup|ready|liand exited/);
  console.log('Launcher smoke passed: health, idempotency, bounded failure, native/TUI/Web separation');
} catch (error) {
  if (process.env.GITHUB_ACTIONS === 'true') {
    const summary = String(error?.message ?? error)
      .replace(/(?:bootstrap|token)=[^&\s]+/gi, 'token=[REDACTED]')
      .replace(/Bearer\s+\S+/gi, 'Bearer [REDACTED]')
      .replace(/\r?\n/g, ' | ')
      .slice(0, 600);
    console.error(`::error::launch-smoke failed at [${stage}]: ${summary}`);
  }
  throw error;
} finally {
  if (occupied) await new Promise((resolve) => occupied.close(resolve));
  if (stubUiPid) {
    if (windows) spawnSync('taskkill', ['/F', '/T', '/PID', String(stubUiPid)], { stdio: 'ignore' });
    else { try { process.kill(stubUiPid, 'SIGKILL'); } catch { /* Already exited. */ } }
  }
  if (desktopPid) { try { process.kill(desktopPid, 'SIGKILL'); } catch { /* Already exited. */ } }
  for (const socket of proxySockets) socket.destroy();
  if (proxy) await new Promise((resolve) => proxy.close(resolve));
  // The launcher can fail after spawning, before its PID is assigned above.
  try { daemonPid = info().pid; } catch { /* No live metadata in this isolated directory. */ }
  // Only this isolated daemon is stopped; never touch a user's existing instance.
  if (daemonPid) {
    try { await lian(['daemon', 'stop']); } catch { /* Fall back below. */ }
    await sleep(300);
    try { process.kill(daemonPid, 'SIGKILL'); } catch { /* Graceful shutdown completed. */ }
  }
  fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}

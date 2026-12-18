#!/usr/bin/env node
// Real-process smoke: isolated state, no hooks, cloud login, or installation.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createSmokeRoot } from './smoke-root.mjs';
import { annotation, redact, summary } from './ci-utils.mjs';
import { daemonLogDiagnostics, launchEnvironment, powershellCommand, requireShellResult, shellDiagnostics } from './launch-utils.mjs';
import path from 'node:path';
import net from 'node:net';
import http from 'node:http';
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
const webDir = option('--web-dir');
const expectedVersion = option('--version');
const launchDesktop = args.includes('--launch-desktop');
const launchTui = args.includes('--launch-tui');
const windows = process.platform === 'win32';
const cli = path.join(binDir, windows ? 'lian.exe' : 'lian');
assert.ok(fs.existsSync(cli), `Build the CLI first: ${cli}`);
const fixture = createSmokeRoot('lian-launch-');
const root = fixture.path;
const data = path.join(root, 'data');
const env = launchEnvironment(root);
if (webDir) env.LIAN_WEB_DIR = path.resolve(webDir);
let daemonPid;
let desktopPid;
let daemonWatch;
let daemonLog;
let daemonLogOffset = 0;
let unverifiedSpawn = false;
let accepted = false;
let failure;
let occupied;
let proxy;
const children = new Set();
const watches = new Set();
const proxySockets = new Set();
const proxyUpgrades = [];
const proxyHttpPaths = [];
let stage = 'init';
const unref = (child) => {
  child.unref();
  for (const stream of [child.stdin, child.stdout, child.stderr]) stream?.unref?.();
};

function run(executable, argv, overrides = {}, timeout = 15000) {
  return new Promise((resolve, reject) => {
    const child = spawn(executable, argv, { cwd: root, env: { ...env, ...overrides }, stdio: ['ignore', 'pipe', 'pipe'] });
    children.add(child);
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (chunk) => { stdout = (stdout + chunk).slice(-262144); });
    child.stderr.on('data', (chunk) => { stderr = (stderr + chunk).slice(-65536); });
    const timer = setTimeout(() => {
      // Unknown descendants keep both fixture and archive roots. No signal or pipe destruction.
      unref(child);
      reject(new Error(`Command output close is unverified after ${timeout / 1000}s (exit=${child.exitCode}); retain ${root}`));
    }, timeout);
    child.on('error', (error) => { clearTimeout(timer); reject(error); });
    child.on('close', (code) => { children.delete(child); clearTimeout(timer); resolve({ code, stdout, stderr }); });
  });
}
const lian = (argv, overrides) => run(cli, argv, overrides);
const passed = (result) => { assert.equal(result.code, 0, result.stderr || result.stdout); return result; };
const info = () => JSON.parse(fs.readFileSync(path.join(data, 'daemon.json'), 'utf8'));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function bindProcess(result, action = 'wait') {
  const line = result.stdout.match(/^LIAN_PROCESS_PROOF (.+)$/m)?.[1];
  assert.ok(line, 'Launcher must provide native process identity, not just a numeric PID.');
  const proof = JSON.parse(line);
  assert.ok(Number.isInteger(proof.pid) && proof.pid > 1 && proof.pid !== process.pid && proof.pid <= 2147483647);
  assert.ok(typeof proof.start === 'string' && /^[1-9]\d{0,19}$/.test(proof.start)
    && BigInt(proof.start) <= 18446744073709551615n, 'Native birth must preserve exact u64 precision.');
  assert.ok(typeof proof.image === 'string' && path.isAbsolute(proof.image));
  const child = spawn(cli, ['process-watch', '--pid', String(proof.pid), '--start', proof.start,
    '--image', proof.image, '--timeout-secs', '10'], { cwd: root, env, stdio: ['pipe', 'pipe', 'pipe'] });
  children.add(child);
  let resolveReady, rejectReady;
  const ready = new Promise((resolve, reject) => { resolveReady = resolve; rejectReady = reject; });
  let pending = '', stderr = '', bound = false, exited = false, sent = false, protocolError;
  child.stdout.setEncoding('utf8');
  child.stderr.setEncoding('utf8');
  const invalid = (error) => { protocolError ??= error; rejectReady(error); };
  child.stdin.on('error', () => invalid(new Error('Native observer input is unverified')));
  child.stderr.on('data', (chunk) => { stderr = (stderr + chunk).slice(-8192); });
  child.stdout.on('data', (chunk) => {
    pending += chunk;
    let end;
    while ((end = pending.indexOf('\n')) >= 0) {
      const line = pending.slice(0, end); pending = pending.slice(end + 1);
      try {
        const message = JSON.parse(line);
        if (message.pid !== proof.pid || Object.keys(message).length !== 2) throw new Error();
        if (message.ready === true && !bound && !exited) { bound = true; resolveReady(); }
        else if (message.exited === true && bound && sent && !exited) exited = true;
        else throw new Error();
      } catch { invalid(new Error('Invalid native observer protocol')); }
    }
    if (pending.length > 65536) { pending = ''; invalid(new Error('Native observer output exceeded limit')); }
  });
  child.stdout.on('end', () => { if (pending.trim()) invalid(new Error('Incomplete native observer protocol')); });
  const complete = new Promise((resolve, reject) => {
    child.on('error', (error) => { rejectReady(error); reject(error); });
    child.on('close', (code) => {
      children.delete(child);
      const error = new Error(`Native exit observer failed (exit=${code}); ${redact(stderr)}`);
      if (!bound) rejectReady(error);
      if (code === 0 && bound && exited && !protocolError) resolve(); else reject(protocolError ?? error);
    });
  });
  complete.catch(() => {}); // Its eventual result is consumed by finish, including in finally.
  let finish;
  const watch = {
    pid: proof.pid, action, proven: false,
    finish() {
      finish ??= (async () => {
        if (!sent) { sent = true; child.stdin.end(`${action}\n`); }
        let timer;
        try {
          await Promise.race([complete, new Promise((_, reject) => {
            timer = setTimeout(() => { unref(child); reject(new Error('Native process exit is unverified; retain fixture assets')); }, 12000);
          })]);
          watch.proven = true;
        } finally { clearTimeout(timer); }
      })();
      return finish; // A failed cleanup is not retried with a fresh deadline or signal.
    },
  };
  watches.add(watch);
  let timer;
  try {
    await Promise.race([ready, new Promise((_, reject) => {
      timer = setTimeout(() => { unref(child); reject(new Error('Native observer binding is unverified')); }, 3000);
    })]);
  } finally { clearTimeout(timer); }
  return watch;
}

async function stopDaemon() {
  passed(await lian(['daemon', 'stop']));
  if (daemonWatch) { await daemonWatch.finish(); daemonWatch = undefined; }
}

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
  stage = 'private-directories';
  for (const name of ['LIAN_DATA_DIR', 'APPDATA', 'LOCALAPPDATA', 'XDG_DATA_HOME', 'XDG_CONFIG_HOME']) {
    fs.mkdirSync(env[name], { recursive: true, mode: 0o700 });
  }
  daemonLog = fs.openSync(path.join(data, 'liand.log'), 'wx+', 0o600);
  stage = 'daemon-start';
  unverifiedSpawn = true;
  const started = passed(await lian(['daemon', 'start']));
  daemonPid = info().pid;
  daemonWatch = await bindProcess(started);
  assert.equal(daemonWatch.pid, daemonPid);
  unverifiedSpawn = false;
  process.kill(daemonPid, 0); // Liveness assertion only; exit proof always uses the retained native observer.
  stage = 'daemon-idempotency';
  passed(await lian(['daemon', 'start']));
  assert.equal(info().pid, daemonPid, 'Second start must reuse the healthy daemon');
  stage = 'doctor';
  const doctor = JSON.parse(passed(await lian(['doctor', '--json'])).stdout);
  assert.equal(doctor.ok, true, 'Doctor must observe real daemon health');
  if (windows) {
    const command = powershellCommand(cli, ['--data-dir', data, 'daemon', 'start'], true);
    // Each PowerShell host must propagate native failure and spawn a NEW daemon through the pipeline.
    for (const host of ['powershell.exe', 'pwsh.exe']) {
      stage = `windows-ps-native-exit:${host}`;
      requireShellResult(await run(host, ['-NoProfile', '-NonInteractive', '-Command',
        powershellCommand(process.execPath, ['-e', 'process.exit(37)'])]), 37);
      stage = `windows-ps-missing-executable:${host}`;
      const missing = await run(host, ['-NoProfile', '-NonInteractive', '-Command',
        powershellCommand(path.join(root, 'missing-launcher.exe'), [])]);
      assert.ok(Number.isInteger(missing.code) && missing.code !== 0,
        `PowerShell must reject a missing executable with a real nonzero exit; ${shellDiagnostics(missing)}`);
      assert.ok((missing.stderr + missing.stdout).trim(), 'Missing native executable must retain host diagnostics');
      stage = `windows-stop:${host}`;
      await stopDaemon();
      for (let i = 0; fs.existsSync(path.join(data, 'daemon.json')) && i < 50; i += 1) await sleep(100);
      assert.ok(!fs.existsSync(path.join(data, 'daemon.json')), 'Previous daemon did not stop');
      const previousPid = daemonPid;
      stage = `windows-ps-start:${host}`;
      daemonLogOffset = fs.fstatSync(daemonLog).size;
      unverifiedSpawn = true;
      const started = requireShellResult(await run(host, ['-NoProfile', '-NonInteractive', '-Command', command]));
      try {
        daemonWatch = await bindProcess(started);
        daemonPid = info().pid;
        assert.equal(daemonWatch.pid, daemonPid, 'PowerShell startup proof must match surviving daemon metadata');
        assert.notEqual(daemonPid, previousPid);
        const doctor = JSON.parse(passed(await lian(['doctor', '--json'])).stdout);
        assert.equal(doctor.ok, true, 'Daemon health must survive the PowerShell host exit');
        process.kill(daemonPid, 0); // Liveness only; the original startup proof owns the exit observer.
      } catch (error) {
        throw new Error(`PowerShell startup identity/metadata/health is unverified: ${redact(error?.message ?? error)}; ${shellDiagnostics(started)}`);
      }
      unverifiedSpawn = false;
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
    unverifiedSpawn = true;
    const detached = passed(await run(cli, ['ui'], { ...displayEnv, LIAN_UI_BIN: longStub }, 3000));
    const elapsed = Date.now() - startedAt;
    assert.ok(elapsed < 2500, `Detached UI launcher must close caller stdio pipes promptly (elapsed=${elapsed}ms)`);
    const stub = await bindProcess(detached);
    unverifiedSpawn = false;
    await stub.finish(); // The five-second fixture exits naturally on all three platforms.

    unverifiedSpawn = true;
    const crashed = await run(cli, ['ui'], { ...displayEnv, LIAN_UI_BIN: failStub }, 3000);
    assert.match(crashed.stderr, /reaped=true/, 'Early native failure must prove the directly owned child was reaped.');
    unverifiedSpawn = false;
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
      unverifiedSpawn = true;
      const launched = passed(await lian(['--url', selectedUrl, 'ui'], { LIAN_TOKEN: info().token }));
      const desktop = await bindProcess(launched, 'interrupt');
      desktopPid = desktop.pid;
      unverifiedSpawn = false;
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
      unverifiedSpawn = true;
      const launched = passed(await run('python3', [smoke, cli, selectedUrl], { LIAN_TOKEN: info().token }, 25000));
      unverifiedSpawn = false; // Exit 0 includes both PTY children being waited/reaped.
      assert.ok(proxyUpgrades.slice(before).includes('/hub/v1/ws'), 'TUI must retain the selected endpoint path prefix');
      console.log(launched.stdout.trim());
    }
  } else {
    assert.ok(!launchTui, '--launch-tui requires --tui-dir');
  }

  stage = 'port-conflict';
  occupied = net.createServer();
  await new Promise((resolve) => occupied.listen(0, '127.0.0.1', resolve));
  unverifiedSpawn = true;
  const failed = await lian(['daemon', 'start'], {
    LIAN_DATA_DIR: path.join(root, 'conflict'), LIAN_PORT: String(occupied.address().port),
  });
  assert.notEqual(failed.code, 0, 'Port collision must fail rather than claim startup success');
  assert.match(failed.stderr, /startup|ready|liand exited/);
  assert.match(failed.stderr, /reaped=true/, 'Expected startup rejection must still prove native child cleanup.');
  unverifiedSpawn = false;
  accepted = true;
  console.log('Launcher smoke passed: health, idempotency, bounded failure, native/TUI/Web separation');
} catch (error) {
  const log = windows && stage.startsWith('windows-ps-start:') ? `; ${daemonLogDiagnostics(daemonLog, daemonLogOffset)}` : '';
  failure = new Error(redact(error?.message ?? error) + log);
  annotation(`launch.${stage}`, failure.message);
  summary(`launch.${stage}`, 'failed', failure.message);
} finally {
  if (occupied) await new Promise((resolve) => occupied.close(resolve));
  for (const socket of proxySockets) socket.destroy();
  if (proxy) await new Promise((resolve) => proxy.close(resolve));
  try {
    if (daemonWatch || fs.existsSync(path.join(data, 'daemon.json'))) await stopDaemon();
  } catch (error) {
    annotation('launch.daemon-cleanup', error?.message ?? error);
    failure ??= new Error('Daemon shutdown is unverified; retain fixture assets.');
  }
  for (const watch of watches) {
    if (watch.proven) continue;
    try { await watch.finish(); }
    catch (error) {
      annotation('launch.native-cleanup', error?.message ?? error);
      failure ??= new Error('Native process exit is unverified; retain fixture assets.');
    }
  }
  const proven = !unverifiedSpawn && children.size === 0 && [...watches].every((watch) => watch.proven);
  let disposed = false;
  try {
    if (daemonLog !== undefined) { fs.closeSync(daemonLog); daemonLog = undefined; }
    if (accepted && !failure && proven) disposed = fixture.dispose(windows ? 'python' : 'python3');
    else {
      console.error(`Retained launch fixture (process_cleanup_proven=${proven}): ${root}`);
      failure ??= new Error('Launch cleanup is unverified; fixture assets retained.');
    }
  } catch (error) {
    annotation('launch.root-cleanup', error?.message ?? error);
    failure ??= new Error('Fixture disposal is unverified; outer root retained.');
  } finally { fixture.close(); }
  const resultFile = option('--result-file');
  if (resultFile) fs.writeFileSync(path.resolve(resultFile), JSON.stringify({
    accepted: accepted && !failure, process_cleanup_proven: proven, fixture_disposed: disposed,
    retained_root: root,
  }), { flag: 'wx', mode: 0o600 });
  summary('launch.cleanup', failure ? 'failed' : 'passed', `process_cleanup_proven=${proven} fixture_disposed=${disposed}`);
  for (const child of children) unref(child);
}
if (failure) throw failure;

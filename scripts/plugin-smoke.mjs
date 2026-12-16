#!/usr/bin/env node
// Real supplied binaries, private state, no model/SDK/host installation.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash } from 'node:crypto';
import childProcess, { spawn, spawnSync } from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

const argv = process.argv.slice(2);
const option = (name) => { const i = argv.indexOf(name); return i < 0 ? undefined : argv[i + 1]; };
const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const supplied = path.resolve(option('--bin-dir') ?? 'target/release');
const windows = process.platform === 'win32';
const filename = (name) => name + (windows ? '.exe' : '');
class SmokeError extends Error {}
const check = (condition, label) => { if (!condition) throw new SmokeError(label); };
for (const name of ['lian', 'liand']) check(fs.statSync(path.join(supplied, filename(name))).isFile(), 'Supply real CLI/daemon binaries.');
check(process.platform === 'linux', 'This private fixture requires Linux FD-relative cleanup; other hosts remain unverified.');
const python = fs.realpathSync('/usr/bin/python3');
const pythonStat = fs.statSync(python);
check(pythonStat.isFile() && pythonStat.uid === 0 && !(pythonStat.mode & 0o022), 'Use a trusted absolute system Python for isolated helpers.');
const budgets = { lian: 3670016, liand: 6291456 };
const binaries = Object.fromEntries(Object.entries(budgets).map(([name, limit]) => {
  const bytes = fs.readFileSync(path.join(supplied, filename(name)));
  return [name, { bytes: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex'), limit, footprint_passed: bytes.length < limit }];
}));
const directoryFlags = fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW;
const parentPath = fs.realpathSync(os.tmpdir());
const parentFd = fs.openSync(parentPath, directoryFlags);
const parentAnchor = `/proc/${process.pid}/fd/${parentFd}`;
const createdRoot = fs.mkdtempSync(path.join(parentAnchor, 'w3-plugin-run-'));
const rootName = path.basename(createdRoot);
const root = path.join(parentPath, rootName);
const rootFd = fs.openSync(createdRoot, directoryFlags);
fs.fchmodSync(rootFd, 0o700);
const rootAnchor = `/proc/${process.pid}/fd/${rootFd}`;
const fixtureFds = new Set([parentFd, rootFd]);
const ownedDirectories = [];
const identity = (fd) => { const st = fs.fstatSync(fd, { bigint: true }); return { dev: String(st.dev), ino: String(st.ino) }; };
const rootIdentity = identity(rootFd);
const parentIdentity = identity(parentFd);
function closeFixtureFds() {
  for (const fd of fixtureFds) { try { fs.closeSync(fd); } catch {} }
  fixtureFds.clear();
}
process.once('exit', closeFixtureFds);
for (const name of ['bin', 'data', 'work', 'providers', 'share', 'config', 'state', 'cache', 'appdata', 'localappdata', '.claude', '.local', 'offline', 'cc-socks', `claude-${process.getuid()}`]) {
  fs.mkdirSync(path.join(rootAnchor, name), { mode: 0o700 });
  const fd = fs.openSync(path.join(rootAnchor, name), directoryFlags);
  fixtureFds.add(fd);
  ownedDirectories.push({ name, fd, ...identity(fd) });
}
const bin = path.join(root, 'bin');
const data = path.join(root, 'data');
const work = path.join(root, 'work');
for (const name of ['lian', 'liand']) {
  const destination = path.join(bin, filename(name));
  fs.copyFileSync(path.join(supplied, filename(name)), destination, fs.constants.COPYFILE_EXCL);
  fs.chmodSync(destination, 0o755);
  check(createHash('sha256').update(fs.readFileSync(destination)).digest('hex') === binaries[name].sha256, 'Copied fixture binary identity changed.');
}
const cli = path.join(bin, filename('lian'));
const originalSpawn = childProcess.spawn;
const ownedChildren = new Set();
childProcess.spawn = function(executable, ...args) {
  const child = originalSpawn(executable, ...args);
  const entry = { child, owned: executable === cli || executable === path.join(bin, filename('liand')) };
  ownedChildren.add(entry);
  child.once('close', () => ownedChildren.delete(entry));
  child.once('error', () => { if (!child.pid) ownedChildren.delete(entry); });
  return child;
};
syncBuiltinESMExports();
const interruptedChildren = new WeakSet();
function interruptOwnedChild(child) {
  const entry = [...ownedChildren].find((entry) => entry.child === child);
  if (!entry?.owned || !child.pid || child.exitCode !== null || child.signalCode !== null || interruptedChildren.has(child)) return false;
  interruptedChildren.add(child);
  return child.kill('SIGINT');
}
const env = {};
for (const key of ['PATH', 'Path', 'PATHEXT', 'SYSTEMROOT', 'SystemRoot', 'WINDIR', 'windir', 'LANG', 'LC_ALL']) {
  if (process.env[key] !== undefined) env[key] = process.env[key];
}
env.PATH = bin + path.delimiter + (env.PATH ?? env.Path ?? '');
delete env.Path;
Object.assign(env, {
  HOME: root, USERPROFILE: root, LIAN_DATA_DIR: data, LIAN_PORT: '0', LIAN_HOST: '127.0.0.1',
  XDG_DATA_HOME: path.join(root, 'share'), XDG_CONFIG_HOME: path.join(root, 'config'),
  XDG_STATE_HOME: path.join(root, 'state'), XDG_CACHE_HOME: path.join(root, 'cache'), APPDATA: path.join(root, 'appdata'),
  LOCALAPPDATA: path.join(root, 'localappdata'), TEMP: root, TMP: root, TMPDIR: root,
  CLAUDE_CONFIG_DIR: path.join(root, '.claude'), CODEX_HOME: path.join(root, 'providers', 'codex'),
  OPENCODE_DATA_DIR: path.join(root, 'providers', 'opencode'), ORCA_DATA_DIR: path.join(root, 'providers', 'orca'),
  CURSOR_DATA_DIR: path.join(root, 'providers', 'cursor'), GEMINI_DATA_DIR: path.join(root, 'providers', 'gemini'),
  AIDER_DATA_DIR: path.join(root, 'providers', 'aider'),
  CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1', DISABLE_AUTOUPDATER: '1', DISABLE_TELEMETRY: '1', DISABLE_ERROR_REPORTING: '1',
});
// This Node process is the owned host fixture; adapter children inherit only these private roots.
for (const key of ['HOME', 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA', 'XDG_DATA_HOME', 'XDG_CONFIG_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME', 'LIAN_DATA_DIR', 'TEMP', 'TMP', 'TMPDIR']) {
  process.env[key] = env[key];
}
let stage = 'start';
let daemon;
let adapter;
let burstAdapter;
let measurement;
let info;
let markerObservation;
let expectedSkipCaller;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
function run(executable, args, input, overrides = {}, execution = {}) {
  const result = spawnSync(executable, args, {
    cwd: work, env: { ...env, ...overrides }, input, encoding: 'utf8',
    timeout: 8000, killSignal: 'SIGINT', maxBuffer: 1024 * 1024, windowsHide: true, ...execution,
  });
  const pluginCommand = executable === cli && args[0] === 'hook'
    && args[1] === 'claude-code' && args[2] === '--plugin-hooks';
  const pluginInvocation = pluginCommand && args.length === 3;
  const waitInvocation = pluginCommand && args.length === 4 && args[3] === '--wait';
  const markerInvocation = markerObservation?.phase === 'hook-start' && pluginInvocation;
  const callerInvocation = (pluginInvocation && (
    (expectedSkipCaller === 'initial-direct' && stage === 'claude-direct-mode')
    || (expectedSkipCaller === 'return-direct' && stage === 'direct-mode-return')
  )) || (waitInvocation && (
    (expectedSkipCaller === 'native-wait' && stage === 'claude-plugin-mode')
    || (expectedSkipCaller === 'offline-wait' && stage === 'offline')
  ));
  if (callerInvocation) expectedSkipCaller = undefined;
  const expectedSkip = callerInvocation || (markerInvocation && stage === 'claude-marker-guard'
    && ['invalid-schema', 'other-cli', 'oversized'].includes(markerObservation.variant));
  const acceptedStdinClose = expectedSkip && result.error?.code === 'EPIPE' && result.status === 0
    && result.signal === null && proof.expected_skip_stdin_closes.count < 7;
  if (acceptedStdinClose) {
    proof.expected_skip_stdin_closes.count += 1;
    proof.expected_skip_stdin_closes.accepted = true;
  }
  const commandSucceeded = (!result.error && result.status === 0) || acceptedStdinClose;
  const firstFailure = executable === cli && !proof.first_failing_lian_call && !commandSucceeded;
  if (markerInvocation || firstFailure) {
    const signals = ['SIGHUP', 'SIGINT', 'SIGQUIT', 'SIGILL', 'SIGABRT', 'SIGFPE', 'SIGKILL', 'SIGSEGV', 'SIGPIPE', 'SIGTERM', 'SIGBUS', 'SIGTRAP', 'SIGSYS', 'SIGXCPU', 'SIGXFSZ'];
    const errors = ['EPIPE', 'ETIMEDOUT', 'ENOENT', 'EACCES', 'EPERM', 'ENOBUFS', 'ECONNRESET', 'EIO', 'ENOMEM', 'EINVAL'];
    const scalars = {
      status: result.status === null ? null : Number.isInteger(result.status) && result.status >= 0 && result.status <= 255 ? result.status : 'OTHER',
      signal: result.signal === null ? null : signals.includes(result.signal) ? result.signal : 'OTHER',
      error_code: !result.error ? null : errors.includes(result.error.code) ? result.error.code : 'OTHER',
      has_error: Boolean(result.error),
      expected_skip_stdin_close_accepted: acceptedStdinClose,
    };
    if (markerInvocation) {
      markerObservation.phase = 'hook-result';
      markerObservation.result = scalars;
    }
    if (firstFailure) {
      const operation = args[0] === 'setup' && args[1] === 'claude-code' ? 'setup-claude'
        : args[0] === 'hook' && args[1] === 'claude-code' && args.includes('--plugin-hooks') ? 'hook-claude-plugin' : 'other-cli';
      proof.first_failing_lian_call = { operation, ...scalars };
    }
  }
  check(commandSucceeded, `Real ${path.basename(executable)} command failed at ${stage}.`);
  return result.stdout;
}
const lian = (args, input, overrides) => run(cli, args, input, overrides);
const runPython = (code, args = [], execution = {}) => run(python, ['-I', '-c', code, ...args], undefined, {}, { cwd: '/', ...execution });
async function api(route, body) {
  const result = await fetch(`http://127.0.0.1:${info.port}${route}`, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { Authorization: `Bearer ${info.token}`, 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(5000),
  });
  check(result.ok, 'Owned daemon API returned an error.');
  return result.json();
}
const tasks = () => api('/v1/tasks');
async function task(id, status, summary) {
  for (let i = 0; i < 60; i += 1) {
    const found = (await tasks()).find((entry) => entry.id === id);
    if (found && (status === undefined || found.status === status)
      && (summary === undefined || found.summary === summary)) return found;
    await sleep(50);
  }
  throw new SmokeError('Expected adapter task/status did not arrive.');
}
const pluginHook = (session, event, extra = []) => lian(['hook', 'claude-code', '--plugin-hooks', ...extra],
  JSON.stringify({ session_id: session, hook_event_name: event, cwd: work }));
const processResources = () => process.getActiveResourcesInfo().filter((name) => /process/i.test(name)).length;
async function rawPluginHook(args, input) {
  const child = spawn(cli, args, { cwd: work, env, stdio: ['pipe', 'pipe', 'ignore'], windowsHide: true });
  let output = '';
  let overflow = false;
  child.stdout.on('data', (chunk) => {
    if (output.length + chunk.length > 4096) { overflow = true; interruptOwnedChild(child); }
    else output += chunk;
  });
  child.stdin.on('error', () => {}); // Early fail-open may close stdin before the fixture writer finishes.
  child.stdin.end(input);
  return new Promise((resolve, reject) => {
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      interruptOwnedChild(child);
      reject(new SmokeError('Owned plugin Hook exceeded its graceful deadline.'));
    }, 2000);
    const clear = () => clearTimeout(timer);
    child.once('error', () => { clear(); reject(new SmokeError('Owned plugin Hook failed to spawn.')); });
    child.once('close', (code) => {
      clear();
      if (code !== 0 || overflow || timedOut) reject(new SmokeError('Owned plugin Hook must exit0 promptly with bounded output.'));
      else resolve(output);
    });
  });
}
function measureRealCliChildren() {
  const realSpawn = childProcess.spawn;
  const metrics = { active: 0, peak: 0, started: 0, closed: 0, pause_sent: false, paused: undefined };
  let pause = false;
  childProcess.spawn = function(executable, args, options) {
    const child = realSpawn(executable, args, options);
    if (executable !== cli || args?.[0] !== 'hook' || args?.[1] !== 'opencode') return child;
    metrics.started += 1;
    metrics.active += 1;
    metrics.peak = Math.max(metrics.peak, metrics.active);
    const started = Date.now();
    const paused = pause;
    pause = false;
    let finished = false;
    const finish = (signal) => {
      if (finished) return;
      finished = true;
      metrics.active -= 1;
      metrics.closed += 1;
      if (paused) metrics.paused = { elapsed_ms: Date.now() - started, signal };
    };
    child.once('close', (_code, signal) => finish(signal));
    child.once('error', () => finish('spawn-error'));
    if (paused) metrics.pause_sent = child.kill('SIGSTOP');
    return child;
  };
  syncBuiltinESMExports();
  return {
    metrics, pauseNext: () => { pause = true; },
    restore: () => { childProcess.spawn = realSpawn; syncBuiltinESMExports(); },
  };
}
async function drainChildren() {
  for (let i = 0; i < 200; i += 1) {
    if (measurement.metrics.started > 0 && measurement.metrics.active === 0) {
      const completed = measurement.metrics.started;
      await sleep(100);
      if (measurement.metrics.active === 0 && measurement.metrics.started === completed) return;
    }
    await sleep(50);
  }
  throw new SmokeError('Real CLI child burst did not drain before disposal.');
}
async function stopDaemon() {
  if (!daemon || !daemon.pid || daemon.exitCode !== null || daemon.signalCode !== null) return;
  const closed = new Promise((resolve) => daemon.once('close', resolve));
  interruptOwnedChild(daemon);
  await Promise.race([closed, sleep(2000)]);
  check(daemon.exitCode !== null || daemon.signalCode !== null, 'Owned fixture daemon did not exit gracefully; retain state.');
}
function claudePtyStartup(executable, plugin) {
  return JSON.parse(runPython(String.raw`
import errno, json, os, pty, re, select, signal, subprocess, sys, time
exe, plugin, work, cli = sys.argv[1:]
master, slave = pty.openpty()
child = subprocess.Popen([exe, '--setting-sources', 'user', '--plugin-dir', plugin], cwd=work,
 stdin=slave, stdout=slave, stderr=slave, env=os.environ.copy(), start_new_session=True)
os.close(slave)
handles = {child.pid: os.pidfd_open(child.pid)}
process_dirs = {}
identities = {}
uncertain = set()
output = bytearray()
mcp = False
def alive(fd): return not select.select([fd], [], [], 0)[0]
def birth(directory):
 with os.fdopen(os.open('stat', os.O_RDONLY | os.O_NOFOLLOW, dir_fd=directory)) as file:
  fields = file.read(4096).rsplit(')', 1)[1].split()
 return (int(fields[19]), int(fields[2]), int(fields[3]))
def identity(directory):
 before = birth(directory)
 image = os.stat('exe', dir_fd=directory)
 executable = os.readlink('exe', dir_fd=directory)
 if birth(directory) != before: raise ValueError('Process birth changed')
 return before + (image.st_dev, image.st_ino, executable)
def private(value): return value[1] == child.pid and value[2] == child.pid
def members():
 result = set()
 for name in os.listdir('/proc'):
  if not name.isdecimal(): continue
  try:
   with open('/proc/' + name + '/stat') as file: fields = file.read(4096).rsplit(')', 1)[1].split()
   if int(fields[3]) == child.pid: result.add(int(name))
  except (OSError, ValueError, IndexError): pass
 return result
def validated(pid):
 fd = handles[pid]
 if not alive(fd): return False
 try:
  current = identity(process_dirs[pid])
  if pid in uncertain or current != identities[pid] or not private(current): raise ValueError('Process identity changed')
  return alive(fd)
 except (OSError, ValueError, IndexError, KeyError):
  uncertain.add(pid); return False
def capture():
 global mcp
 for pid in members():
  if pid not in identities:
   directory = None
   fd = handles.get(pid)
   try:
    directory = os.open('/proc/' + str(pid), os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    before = identity(directory)
    if not private(before): raise ValueError('Not the private process group')
    if fd is None: fd = os.pidfd_open(pid)
    after = identity(directory)
    if before != after or not private(after) or not alive(fd): raise ValueError('Process changed during pidfd capture')
    identities[pid] = before
    process_dirs[pid] = directory
    handles[pid] = fd
    directory = None
   except (OSError, ValueError, IndexError):
    if pid != child.pid or alive(handles[child.pid]): uncertain.add(pid)
    if fd is not None and pid not in handles: os.close(fd)
   finally:
    if directory is not None: os.close(directory)
  elif not alive(handles[pid]):
   try:
    if birth(process_dirs[pid]) != identities[pid][:3]: uncertain.add(pid)
   except (OSError, ValueError, IndexError): uncertain.add(pid)
  if pid in identities and validated(pid) and identities[pid][5] == cli:
   try:
    with os.fdopen(os.open('cmdline', os.O_RDONLY | os.O_NOFOLLOW, dir_fd=process_dirs[pid]), 'rb') as file:
     args = file.read(4096).split(b'\0')
    if validated(pid) and len(args) > 1 and args[1] == b'mcp': mcp = True
   except OSError: uncertain.add(pid)
 defused = len(handles) <= 256
 return defused
def interrupted(*_): raise InterruptedError()
signal.signal(signal.SIGINT, interrupted)
try:
 end = time.monotonic() + 5
 while time.monotonic() < end and child.poll() is None:
  if not capture(): break
  if select.select([master], [], [], 0.05)[0]:
   try:
    data = os.read(master, 16384)
    if not data: break
    output.extend(data)
    if len(output) > 131072: del output[:-131072]
   except OSError as error:
    if error.errno == errno.EIO: break
    raise
except (InterruptedError, KeyboardInterrupt): pass
finally:
 if child.poll() is None: capture()
 for pid, fd in handles.items():
  if validated(pid):
   try: signal.pidfd_send_signal(fd, signal.SIGINT)
   except OSError:
    if alive(fd): uncertain.add(pid)
 end = time.monotonic() + 2
 while time.monotonic() < end:
  child.poll()
  if all(select.select([fd], [], [], 0)[0] for fd in handles.values()): break
  time.sleep(0.05)
 try: child.wait(timeout=1)
 except subprocess.TimeoutExpired: pass
 end = time.monotonic() + 1
 while members() and time.monotonic() < end: time.sleep(0.05)
 remaining = members()
 known = set()
 for pid in remaining & handles.keys():
  try:
   if birth(process_dirs[pid]) == identities[pid][:3] and private(identities[pid]): known.add(pid)
   else: uncertain.add(pid)
  except (OSError, ValueError, IndexError, KeyError): uncertain.add(pid)
 unknown = len(uncertain | (remaining - known))
 unreaped = len(known | {pid for pid, fd in handles.items() if alive(fd)})
 clean = child.returncode is not None and not remaining and not unknown and not unreaped
 for fd in handles.values(): os.close(fd)
 for directory in process_dirs.values(): os.close(directory)
 os.close(master)
text = re.sub(r'\x1b\[[0-?]*[ -/]*[@-~]', '', output.decode('utf8', 'replace')).lower()
blocked = any(word in text for word in ('log in', 'login', 'sign in', 'welcome to claude', 'text style', 'get started'))
print(json.dumps({'status':'passed' if mcp and clean else 'unverified', 'pty_started':True, 'terminal_frame_observed':bool(output),
 'plugin_mcp_child_observed':mcp, 'no_prompt_or_input_sent':True, 'owned_cleanup':clean, 'unknown_children':unknown,
 'unreaped_children':unreaped, 'reason':None if mcp and clean else ('fresh-home authentication/onboarding blocks load proof' if blocked else 'no-prompt startup did not establish plugin load/unload')}))
`, [executable, plugin, work, cli], { timeout: 20000, maxBuffer: 65536 }));
}
async function cleanupFixture() {
  const failures = [];
  if (proof.claude_runtime?.owned_cleanup === false) failures.push('native-host-cleanup-unverified');
  for (const candidate of [burstAdapter, adapter]) {
    if (!candidate) continue;
    try {
      const disposed = await Promise.race([candidate.dispose().then(() => true), sleep(2000).then(() => false)]);
      if (!disposed) failures.push('adapter-disposal-timeout');
    } catch { failures.push('adapter-disposal-failed'); }
  }
  if (measurement) measurement.restore();
  try { await stopDaemon(); } catch { failures.push('daemon-not-reaped'); }
  for (const { child } of ownedChildren) interruptOwnedChild(child);
  for (let i = 0; i < 40 && ownedChildren.size; i += 1) await sleep(50);
  const direct = fs.readFileSync(`/proc/${process.pid}/task/${process.pid}/children`, 'utf8').trim().split(/\s+/).filter(Boolean).map(Number);
  const captured = new Set([...ownedChildren].map(({ child }) => child.pid));
  const unknown = direct.filter((pid) => !captured.has(pid)).length + [...ownedChildren].filter(({ owned }) => !owned).length;
  const summary = { root, root_identity: rootIdentity, parent_identity: parentIdentity, retained_empty_outer_root: false,
    unreaped_children: ownedChildren.size, unknown_children: unknown };
  if (failures.length || ownedChildren.size || unknown) {
    for (const { child } of ownedChildren) {
      child.unref();
      for (const stream of child.stdio ?? []) stream?.unref?.();
    }
    return { ...summary, status: 'retained', reasons: [...failures, ...(ownedChildren.size ? ['unreaped-child'] : []), ...(unknown ? ['unknown-child'] : [])] };
  }
  const configuration = { root: rootIdentity, parent: parentIdentity, name: rootName,
    directories: ownedDirectories.map(({ name, dev, ino }, index) => ({ name, dev, ino, fd: index + 5 })) };
  const result = spawnSync(python, ['-I', '-c', String.raw`
import json, os, stat, sys
cfg = json.loads(sys.argv[1])
problems = []
removed = 0
visited = 0
def same(st, expected):
 return str(st.st_dev) == expected['dev'] and str(st.st_ino) == expected['ino']
def entry(fd, name):
 return os.stat(name, dir_fd=fd, follow_symlinks=False)
def clean(fd, role, depth=0):
 global removed, visited
 if depth > 32:
  problems.append('directory-depth'); return
 for name in os.listdir(fd):
  visited += 1
  if visited > 8192:
   problems.append('entry-cap'); return
  try:
   st = entry(fd, name)
   if stat.S_ISDIR(st.st_mode):
    child = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
    try:
     if not same(os.fstat(child), {'dev':str(st.st_dev), 'ino':str(st.st_ino)}):
      problems.append('changed-directory'); continue
     clean(child, role, depth + 1)
    finally: os.close(child)
    if same(entry(fd, name), {'dev':str(st.st_dev), 'ino':str(st.st_ino)}):
     os.rmdir(name, dir_fd=fd); removed += 1
    else: problems.append('changed-directory')
   elif stat.S_ISREG(st.st_mode) or (role == 'data' and depth == 0 and stat.S_ISSOCK(st.st_mode) and name in ('liand.sock', 'ipc.sock')):
    os.unlink(name, dir_fd=fd); removed += 1
   else: problems.append('unknown-entry-type')
  except OSError: problems.append('retained-entry')
try:
 if not same(os.fstat(3), cfg['root']) or not same(os.fstat(4), cfg['parent']) or not same(entry(4, cfg['name']), cfg['root']):
  problems.append('changed-root-or-parent')
 allowed = {d['name'] for d in cfg['directories']} | {'.claude.json'}
 if set(os.listdir(3)) - allowed: problems.append('unknown-root-entry')
 for d in cfg['directories']:
  if not same(os.fstat(d['fd']), d) or not same(entry(3, d['name']), d): problems.append('reserved-dir-replaced')
 if not problems:
  for d in cfg['directories']:
   clean(d['fd'], d['name'])
   if same(entry(3, d['name']), d):
    try: os.rmdir(d['name'], dir_fd=3); removed += 1
    except OSError: problems.append('retained-directory')
   else: problems.append('reserved-dir-replaced')
  if '.claude.json' in os.listdir(3):
   if stat.S_ISREG(entry(3, '.claude.json').st_mode): os.unlink('.claude.json', dir_fd=3); removed += 1
   else: problems.append('unknown-root-entry-type')
 empty = not os.listdir(3)
 if not same(entry(4, cfg['name']), cfg['root']): problems.append('changed-outer-entry')
except OSError:
 problems.append('cleanup-io-error'); empty = False
print(json.dumps({'status':'passed' if empty and not problems else 'retained', 'retained_empty_outer_root':empty,
 'fd_relative_children':True, 'removed_entries':removed, 'reasons':sorted(set(problems))}))
`, JSON.stringify(configuration)], {
    cwd: '/', env, encoding: 'utf8', timeout: 8000, killSignal: 'SIGINT', maxBuffer: 65536,
    stdio: ['ignore', 'pipe', 'pipe', rootFd, parentFd, ...ownedDirectories.map(({ fd }) => fd)],
  });
  if (result.error || result.status !== 0) return { ...summary, status: 'retained', reasons: ['isolated-cleanup-helper-failed'] };
  try { return { ...summary, ...JSON.parse(result.stdout) }; }
  catch { return { ...summary, status: 'retained', reasons: ['invalid-cleanup-summary'] }; }
}
const proof = {
  schema: 'lian.plugin-smoke/v1', status: 'pending', accepted: false,
  first_failing_lian_call: null,
  expected_skip_stdin_closes: { count: 0, accepted: false },
  scope: argv.includes('--intermediate') ? 'intermediate frozen checkpoint; not latest-source or final-release coverage' : 'supplied-binary component fixture; not full-release acceptance',
  footprint_failed: Object.values(binaries).some(({ footprint_passed }) => !footprint_passed), binaries,
  performance: 'unverified: this fixture does not establish RSS, Hook timing or idle gates',
  claude_host: argv.includes('--claude-host') ? 'unverified: requested but not reached' : 'unverified: not requested',
  claude_runtime: 'unverified: manifest validation is not startup/load/unload',
  opencode_host: 'unverified: 1.19.5 config schedules SDK installation; host not launched',
};
try {
  daemon = spawn(path.join(bin, filename('liand')), [], { cwd: work, env, stdio: 'ignore', windowsHide: true });
  let spawnError = false;
  daemon.once('error', () => { spawnError = true; });
  for (let i = 0; i < 100; i += 1) {
    const file = path.join(data, 'daemon.json');
    if (fs.existsSync(file)) { info = JSON.parse(fs.readFileSync(file, 'utf8')); break; }
    check(!spawnError && daemon.exitCode === null, 'Owned fixture daemon failed to start.');
    await sleep(50);
  }
  check(info && info.pid === daemon.pid && info.host === '127.0.0.1', 'Daemon discovery must identify the captured owned child.');
  const baselineResources = processResources();
  stage = 'claude-direct-mode';
  const settings = path.join(root, '.claude', 'settings.json');
  fs.mkdirSync(path.dirname(settings), { recursive: true });
  fs.writeFileSync(settings, JSON.stringify({ hooks: { Stop: [{ hooks: [{ type: 'command', command: 'printf unrelated' }] }] } }), { mode: 0o600 });
  lian(['setup', 'claude-code']);
  expectedSkipCaller = 'initial-direct';
  try { pluginHook('w3-cc-direct-skipped', 'SessionStart'); }
  finally { expectedSkipCaller = undefined; }
  await sleep(100);
  check(!(await tasks()).some((entry) => entry.id === 'claude-code:w3-cc-direct-skipped'), 'Direct mode must skip plugin delivery.');
  stage = 'claude-plugin-mode';
  lian(['setup', 'claude-code', '--plugin-hooks']);
  const config = JSON.parse(fs.readFileSync(settings, 'utf8'));
  const handlers = (event) => (config.hooks[event] ?? []).flatMap((entry) => entry.hooks ?? []);
  check(handlers('Stop').some((hook) => hook.command === 'printf unrelated'), 'Handoff must retain unrelated Hooks.');
  check(!handlers('Stop').some((hook) => hook.command?.includes('hook claude-code')), 'Handoff must remove exact own ordinary direct Hooks.');
  check(handlers('PermissionRequest').filter((hook) => hook.command?.includes('hook claude-code') && hook.command.includes('--wait')).length === 1,
    'Native permission must retain one direct owner.');
  pluginHook('w3-cc', 'SessionStart');
  await task('claude-code:w3-cc', 'idle');
  pluginHook('w3-cc', 'UserPromptSubmit');
  await task('claude-code:w3-cc', 'running');
  pluginHook('w3-cc', 'PermissionRequest');
  expectedSkipCaller = 'native-wait';
  try { check(pluginHook('w3-cc', 'PermissionRequest', ['--wait']).trim() === '{}', 'Plugin wait must return native fallback.'); }
  finally { expectedSkipCaller = undefined; }
  await sleep(100);
  check((await task('claude-code:w3-cc')).status === 'running', 'Plugin must never enqueue native PermissionRequest.');
  stage = 'claude-overflow';
  for (const [suffix, global, wait] of [['fast', false, false], ['global', true, false], ['global-wait', true, true]]) {
    const session = `w3-cc-overflow-${suffix}`;
    const json = Buffer.from(JSON.stringify({ session_id: session, hook_event_name: 'SessionStart', cwd: work }));
    const malformed = Buffer.concat([json, Buffer.alloc(256 * 1024 - json.length, 32), Buffer.from('X')]);
    const args = [...(global ? ['--url', `http://127.0.0.1:${info.port}`] : []), 'hook', 'claude-code', '--plugin-hooks', ...(wait ? ['--wait'] : [])];
    const output = await rawPluginHook(args, malformed);
    if (wait) check(output.trim() === '{}', 'Global plugin wait must fall back before runtime or stdin parsing.');
  }
  await sleep(100);
  check(!(await tasks()).some((entry) => entry.id.startsWith('claude-code:w3-cc-overflow-')), 'Plugin overflow/complex global fallback must never enqueue a valid truncated prefix.');
  proof.claude_overflow = 'passed: real max+1 stdin and fail-open global-url/native-wait fallback';
  stage = 'claude-marker-guard';
  const identity = createHash('sha256').update(fs.realpathSync(cli)).digest('hex').slice(0, 16);
  const marker = path.join(data, `.lian-hook-owner-${identity}.json`);
  const original = fs.readFileSync(marker);
  check(original.length <= 8192, 'Hook ownership marker must be bounded.');
  const ownership = JSON.parse(original);
  proof.claude_marker_original = { bytes: original.length, sha256: createHash('sha256').update(original).digest('hex') };
  proof.claude_marker_cases = [];
  proof.claude_marker_restore = { phase: 'not-reached', equals_original_buffer: null };
  const variants = ['invalid-schema', 'other-cli', 'oversized'];
  for (const [index, changed] of [
    Buffer.from('{"schema":"invalid"}'),
    Buffer.from(JSON.stringify({ ...ownership, cli: path.join(root, 'other', filename('lian')) })),
    Buffer.alloc(8193, 32),
  ].entries()) {
    const observation = { variant: variants[index], phase: 'write-start', marker_bytes: changed.length,
      marker_sha256: createHash('sha256').update(changed).digest('hex'), result: null };
    proof.claude_marker_cases.push(observation);
    fs.writeFileSync(marker, changed);
    observation.phase = 'hook-start';
    markerObservation = observation;
    try { pluginHook(`w3-cc-invalid-${index}`, 'SessionStart'); }
    finally { markerObservation = undefined; }
  }
  proof.claude_marker_restore.phase = 'restore-start';
  fs.writeFileSync(marker, original);
  proof.claude_marker_restore.equals_original_buffer = fs.readFileSync(marker).equals(original);
  proof.claude_marker_restore.phase = 'restored';
  await sleep(100);
  check(!(await tasks()).some((entry) => entry.id.startsWith('claude-code:w3-cc-invalid-')), 'Invalid/other-CLI/oversized markers must skip delivery.');
  proof.claude_ownership = 'passed: direct/plugin transfer, native fallback and rejected marker scopes';
  if (argv.includes('--claude-host')) {
    stage = 'claude-host-validation';
    const claude = fs.realpathSync('/usr/local/bin/claude');
    const hostStat = fs.statSync(claude);
    check(hostStat.isFile() && (hostStat.uid === 0 || hostStat.uid === process.getuid()) && !(hostStat.mode & 0o022), 'Use the trusted installed native Claude executable, not a per-Hook wrapper.');
    const version = run(claude, ['--version']);
    check(version.startsWith('2.1.288 '), 'This fixture targets the installed Claude Code 2.1.288 contract.');
    const plugin = path.join(repository, 'tooling', 'lian-inbox');
    run(claude, ['plugin', 'validate', '--strict', '--json', plugin]);
    proof.claude_host = 'passed: actual 2.1.288 strict manifest/Hook/MCP validation in private HOME';
    const help = run(claude, ['--help']);
    if (['--plugin-dir', '--setting-sources'].every((flag) => help.includes(flag))) {
      stage = 'claude-private-pty';
      proof.claude_runtime = { status: 'pending', owned_cleanup: false };
      proof.claude_runtime = claudePtyStartup(claude, plugin);
      check(proof.claude_runtime.owned_cleanup, 'Private native host cleanup must establish no unknown/unreaped child.');
    } else proof.claude_runtime = 'unverified: installed host lacks the required install-free private-startup flags';
  }
  stage = 'opencode-adapter';
  const module = await import(pathToFileURL(path.join(repository, 'tooling', 'opencode-lian', 'src', 'index.ts')).href);
  adapter = await module.default.server({ directory: work }, { lian_bin: cli, data_dir: data });
  let source = 0;
  const event = (type, properties) => adapter.event({ event: { id: `owned-event-${++source}`, type, properties } });
  await event('session.created', { sessionID: 'w3-opencode', info: { id: 'w3-opencode', directory: work, title: 'Owned OpenCode plugin smoke' } });
  await task('opencode:w3-opencode', 'idle');
  await event('session.status', { sessionID: 'w3-opencode', status: { type: 'busy' } });
  await task('opencode:w3-opencode', 'running');
  const synthetic = 'owned-fixture-credential-never-share';
  await event('permission.asked', { sessionID: 'w3-opencode', id: 'owned-permission', permission: 'edit', metadata: { api_key: synthetic } });
  await task('opencode:w3-opencode', 'waiting_input');
  await event('session.status', { sessionID: 'w3-opencode', status: { type: 'busy' } });
  await sleep(100);
  check((await task('opencode:w3-opencode')).status === 'waiting_input', 'Busy updates must preserve a pending permission.');
  await event('permission.replied', { sessionID: 'w3-opencode', requestID: 'owned-permission', reply: 'once' });
  const observed = await task('opencode:w3-opencode', 'running');
  check(!JSON.stringify(observed).includes(synthetic), 'Permission metadata must not be forwarded.');
  await event('message.part.updated', { part: { sessionID: 'w3-opencode', text: synthetic } });
  stage = 'grounded-receipt';
  const transcript = path.join(root, '.local', 'share', 'opencode', 'opencode.db');
  fs.mkdirSync(path.dirname(transcript), { recursive: true });
  runPython(`
import json, sqlite3, sys
with sqlite3.connect(sys.argv[1]) as conn:
 conn.executescript('CREATE TABLE message(id TEXT, session_id TEXT, time_created INTEGER, data TEXT); CREATE TABLE part(id TEXT, message_id TEXT, data TEXT);')
 conn.execute('INSERT INTO message VALUES(?,?,?,?)', ('m1','w3-opencode',1,json.dumps({'role':'user'})))
 conn.execute('INSERT INTO part VALUES(?,?,?)', ('p1','m1',json.dumps({'type':'text','text':'Deliver the owned plugin receipt.\\nMust keep all work local.'})))
`, [transcript]);
  const report = path.join(work, 'owned-proof.md');
  fs.writeFileSync(report, 'Owned synthetic proof: the real local plugin adapter delivered its event.\n');
  await api('/v1/artifacts', {
    id: 'owned-plugin-proof', task_id: 'opencode:w3-opencode', kind: 'report_md', title: 'Owned plugin proof',
    summary: `Real local adapter checked; api_key=${synthetic}`, uri: pathToFileURL(report).href,
  });
  const receipt = JSON.parse(lian(['receipt', 'opencode:w3-opencode', '--format', 'pr', '--json']));
  check(receipt.content.includes('Deliver the owned plugin receipt.'), 'Receipt must use the owned transcript goal.');
  check(receipt.content.includes('owned-plugin-proof') && receipt.redactions_applied >= 1 && !receipt.content.includes(synthetic),
    'Receipt must link the owned proof and redact its credential-shaped summary.');
  const capsule = await api(`/v1/context/capsules/${receipt.capsule_id}`);
  check(capsule.origin_task_id === 'opencode:w3-opencode' && capsule.goal.startsWith('Deliver the owned plugin receipt.'), 'Capsule must retain the real owned task/transcript origin.');
  proof.receipt = { status: 'passed', redactions: receipt.redactions_applied, bytes: Buffer.byteLength(receipt.content), grounded: true };
  stage = 'mcp';
  const requests = [
    { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2024-11-05', capabilities: {}, clientInfo: { name: 'owned-smoke', version: '1' } } },
    { jsonrpc: '2.0', id: 2, method: 'tools/list' },
    { jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'lian_list_tasks', arguments: {} } },
  ];
  const replies = lian(['mcp'], requests.map((item) => JSON.stringify(item)).join('\n') + '\n').trim().split('\n').map((line) => JSON.parse(line));
  check(replies[0]?.result?.serverInfo?.name === 'lian-mcp' && replies[1]?.result?.tools?.some((tool) => tool.name === 'lian_artifact_publish'), 'Real plugin MCP must initialize and expose its existing tools.');
  check(replies[2]?.result?.content?.some((item) => item.text?.includes('opencode:w3-opencode')), 'MCP must see the owned live adapter task.');
  proof.mcp = 'passed: real initialization, tool inventory and owned task query';
  stage = 'pending-eviction';
  await event('permission.asked', { sessionID: 'w3-pending-retained', id: 'retained-permission', permission: 'edit' });
  await task('opencode:w3-pending-retained', 'waiting_input');
  for (let i = 0; i < 64; i += 1) await event('session.created', { sessionID: `w3-capacity-${i}`, info: { id: `w3-capacity-${i}`, directory: work } });
  const retainedSummary = 'Owned blocker retained after capacity pressure';
  await event('session.updated', { sessionID: 'w3-pending-retained', info: { id: 'w3-pending-retained', directory: work, title: retainedSummary } });
  await event('session.status', { sessionID: 'w3-pending-retained', status: { type: 'busy' } });
  check((await task('opencode:w3-pending-retained', undefined, retainedSummary)).status === 'waiting_input', 'Capacity eviction must not forget a known pending permission.');
  await adapter.dispose();
  proof.opencode_pending_retention = 'passed: real pending S0 survives64 new sessions and busy update without reply';
  stage = 'bounded-burst';
  measurement = measureRealCliChildren();
  burstAdapter = await module.default.server({ directory: work }, { lian_bin: cli, data_dir: data });
  const burstEvent = (type, properties) => burstAdapter.event({ event: { id: `owned-burst-${++source}`, type, properties } });
  for (let i = 0; i < 64; i += 1) await burstEvent('session.created', { sessionID: `w3-burst-${i}`, info: { id: `w3-burst-${i}`, directory: work } });
  await drainChildren();
  const peak = measurement.metrics.peak;
  const launched = measurement.metrics.started;
  let burstObserved = 0;
  for (let i = 0; i < 60; i += 1) {
    burstObserved = (await tasks()).filter((entry) => entry.id.startsWith('opencode:w3-burst-')).length;
    if (burstObserved === launched) break;
    await sleep(50);
  }
  check(peak === 2 && launched >= 2 && launched <= 34 && burstObserved === launched,
    'Fresh64-event burst must drain before disposal with peak2 real CLI handles and at most32 queued launches.');
  proof.opencode_burst = { offered: 64, launched, observed_tasks: burstObserved, peak_owned_cli_handles: peak, drained_before_dispose: true };
  stage = 'owned-child-deadline';
  if (process.platform === 'linux') {
    measurement.pauseNext();
    await burstEvent('session.created', { sessionID: 'w3-deadline', info: { id: 'w3-deadline', directory: work } });
    await drainChildren();
    const deadline = measurement.metrics.paused;
    check(measurement.metrics.pause_sent && deadline?.signal === 'SIGKILL' && deadline.elapsed_ms >= 900 && deadline.elapsed_ms < 2500,
      'Real owned CLI pause must hit its bounded timeout/escalation, without touching the daemon.');
    proof.opencode_deadline = { status: 'passed', elapsed_ms: deadline.elapsed_ms, signal: deadline.signal, scope: 'one captured Linux CLI child' };
  } else proof.opencode_deadline = 'unverified: Linux owned-child SIGSTOP fixture not applicable';
  stage = 'bounded-disposal';
  await burstEvent('session.created', { sessionID: 'w3-disposal', info: { id: 'w3-disposal', directory: work } });
  const beforeDispose = Date.now();
  await burstAdapter.dispose();
  check(Date.now() - beforeDispose < 2000, 'Owned adapter disposal must be bounded.');
  await burstEvent('session.created', { sessionID: 'w3-after-dispose', info: { id: 'w3-after-dispose', directory: work } });
  await sleep(100);
  check(measurement.metrics.active === 0 && processResources() <= baselineResources, 'Adapter must reap its measured owned CLI children.');
  check(!(await tasks()).some((entry) => entry.id === 'opencode:w3-after-dispose'), 'Disposed adapter must not deliver new events.');
  measurement.restore();
  measurement = undefined;
  proof.opencode_adapter = 'passed: metadata/status, ignored message content, pre-disposal bounds and separate owned-child disposal';
  stage = 'direct-mode-return';
  lian(['setup', 'claude-code']);
  expectedSkipCaller = 'return-direct';
  try { pluginHook('w3-cc-return-skipped', 'SessionStart'); }
  finally { expectedSkipCaller = undefined; }
  await sleep(100);
  check(!(await tasks()).some((entry) => entry.id === 'claude-code:w3-cc-return-skipped'), 'Direct setup must reverse plugin ownership.');
  stage = 'offline';
  await stopDaemon();
  const offline = path.join(root, 'offline');
  const fallback = await module.default.server({ directory: work }, { lian_bin: cli, data_dir: offline });
  await fallback.event({ event: { id: 'offline', type: 'session.created', properties: { sessionID: 'w3-offline', info: { id: 'w3-offline', directory: work } } } });
  await sleep(100);
  await fallback.dispose();
  expectedSkipCaller = 'offline-wait';
  try { check(pluginHook('w3-offline', 'PermissionRequest', ['--wait']).trim() === '{}', 'Offline plugin wait must still return native fallback.'); }
  finally { expectedSkipCaller = undefined; }
  proof.offline = 'passed: no daemon/native waiter/model dependency';
  proof.status = 'passed';
} catch (error) {
  proof.status = 'failed';
  proof.failure = { stage, label: error instanceof SmokeError ? error.message : error.name };
  process.stderr.write(`Plugin smoke failed at ${stage}: ${proof.failure.label}. Private command/config/receipt output was not logged.\n`);
  process.exitCode = 1;
} finally {
  try { proof.cleanup = await cleanupFixture(); }
  catch { proof.cleanup = { status: 'retained', root, retained_empty_outer_root: false, reasons: ['cleanup-guard-failed'] }; }
  finally {
    childProcess.spawn = originalSpawn;
    syncBuiltinESMExports();
    closeFixtureFds();
  }
  if (proof.cleanup.status !== 'passed') {
    proof.status = 'failed';
    process.exitCode = 1;
    process.stderr.write('Private cleanup retained state; no unknown child was signalled and no outer-root pathname was deleted.\n');
  }
}
const output = JSON.stringify(proof, null, 2) + '\n';
if (option('--out')) fs.writeFileSync(path.resolve(option('--out')), output, { flag: 'wx', mode: 0o600 });
process.stdout.write(output);

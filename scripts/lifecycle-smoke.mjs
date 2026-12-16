#!/usr/bin/env node
// One real private Linux lifecycle smoke; an unaccepted checkpoint never passes.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const argv = process.argv.slice(2);
const option = (name) => {
  const index = argv.indexOf(name);
  return index < 0 ? undefined : argv[index + 1];
};
assert.equal(process.platform, 'linux', 'This driver verifies Linux only');
const checkpointPath = option('--checkpoint');
assert.ok(checkpointPath, 'Pass an explicitly frozen --checkpoint JSON file');
const checkpoint = JSON.parse(fs.readFileSync(checkpointPath, 'utf8'));
assert.equal(checkpoint.schema, 'lian.unaccepted-checkpoint/v1');
assert.equal(checkpoint.accepted, false);
assert.equal(checkpoint.normal_release, true);
const limits = { lian: 3670016, liand: 6291456 };
function sha(file) {
  const hash = crypto.createHash('sha256');
  const fd = fs.openSync(file, 'r');
  const buffer = Buffer.alloc(65536);
  try {
    for (;;) {
      const size = fs.readSync(fd, buffer, 0, buffer.length, null);
      if (!size) break;
      hash.update(buffer.subarray(0, size));
    }
  } finally { fs.closeSync(fd); }
  return hash.digest('hex');
}
for (const [name, limit] of Object.entries(limits)) {
  const entry = checkpoint.binaries[name];
  const metadata = fs.lstatSync(entry.path);
  assert.ok(metadata.isFile() && !metadata.isSymbolicLink());
  assert.equal(entry.limit_exclusive, limit);
  assert.equal(metadata.size, entry.bytes);
  assert.equal(sha(entry.path), entry.sha256);
  assert.equal(entry.footprint_ok, entry.bytes < limit);
}
const sourceArchive = path.resolve(option('--archive') ?? path.join(repo,
  'dist/wave2-local-20261215/lian-v0.1.1-x86_64-unknown-linux-gnu.tar.gz'));
const sourceSha = option('--sha256') ?? (path.basename(sourceArchive) === 'lian-v0.1.1-x86_64-unknown-linux-gnu.tar.gz'
  ? 'bba0b47dff28c4edbddb2e6ed48d1bcc4af1b33b89b54067fd69d05c8db9d0af'
  : undefined);
assert.match(sourceSha ?? '', /^[0-9a-f]{64}$/, 'Other archives require their actual --sha256');
const archiveMetadata = fs.lstatSync(sourceArchive);
assert.ok(archiveMetadata.isFile() && !archiveMetadata.isSymbolicLink() && archiveMetadata.size > 0);
assert.ok(archiveMetadata.size <= 256 * 1024 * 1024);
const prerequisite = spawnSync('python3', ['-I', '-c', 'import os,signal,sys;assert hasattr(os,"pidfd_open") and hasattr(signal,"pidfd_send_signal");print(os.path.realpath(sys.executable))'],
  { cwd: '/', encoding: 'utf8', timeout: 5000, killSignal: 'SIGINT' });
assert.equal(prerequisite.status, 0, 'Python with Linux pidfd support is required; nothing is installed');
const python = fs.realpathSync(prerequisite.stdout.trim());
assert.ok(path.isAbsolute(python) && fs.statSync(python).isFile());
const guardEnv = { PATH: '/usr/bin:/bin', LANG: 'C.UTF-8' };

const rootParent = fs.realpathSync(os.tmpdir());
const directoryFlags = fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW;
const parentFd = fs.openSync(rootParent, directoryFlags);
const rootName = path.basename(fs.mkdtempSync(`/proc/self/fd/${parentFd}/lian-lifecycle-`));
const root = path.join(rootParent, rootName);
const rootFd = fs.openSync(`/proc/self/fd/${parentFd}/${rootName}`, directoryFlags);
const parentIdentity = fs.fstatSync(parentFd, { bigint: true });
const identity = fs.fstatSync(rootFd, { bigint: true });
assert.ok(identity.isDirectory());
assert.equal(identity.uid, BigInt(process.getuid()));
assert.equal(Number(identity.mode & 0o777n), 0o700);
const home = path.join(root, 'home');
const data = path.join(root, 'data');
const bin = path.join(root, 'bin');
const shim = path.join(root, 'shim');
for (const directory of [home, shim, path.join(root, 'tmp'), path.join(root, 'runtime')]) {
  fs.mkdirSync(directory, { mode: 0o700 });
}
const env = {
  PATH: `${shim}${path.delimiter}${process.env.PATH ?? '/usr/bin:/bin'}`,
  HOME: home, USERPROFILE: home, SHELL: '/bin/sh', LANG: 'C.UTF-8', TERM: 'dumb', NO_COLOR: '1',
  XDG_CONFIG_HOME: path.join(root, 'config'), XDG_DATA_HOME: path.join(root, 'share'),
  XDG_RUNTIME_DIR: path.join(root, 'runtime'), TMPDIR: path.join(root, 'tmp'),
  DBUS_SESSION_BUS_ADDRESS: `unix:path=${path.join(root, 'runtime', 'nonexistent-bus')}`,
  CLAUDE_CONFIG_DIR: path.join(root, 'config', 'claude'), CODEX_HOME: path.join(root, 'config', 'codex'),
  APPDATA: path.join(root, 'appdata'), LOCALAPPDATA: path.join(root, 'localappdata'),
  LIAN_DATA_DIR: data, LIAN_HOST: '127.0.0.1', LIAN_PORT: '0',
};
const report = {
  ok: false, accepted: false, checkpoint: path.resolve(checkpointPath),
  footprint_ok: Object.values(checkpoint.binaries).every((entry) => entry.footprint_ok),
  footprint: checkpoint.binaries, functional_ok: false, checks: {},
  source_archive_sha256: sourceSha, performance_verified: false, foreign_platform_verified: false,
  shell_scope: 'fresh isolated Bash with explicit private --rcfile and --noprofile; automatic DEFAULT login startup not verified',
};
console.error(`UNACCEPTED checkpoint: lian ${checkpoint.binaries.lian.bytes} B; strict <${limits.lian} B gate ${checkpoint.binaries.lian.footprint_ok ? 'PASS' : 'FAIL'}`);
let stage = 'archive';
const processes = [];
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
function run(executable, args, overrides = {}, input, options = {}) {
  const result = spawnSync(executable, args, { cwd: options.cwd ?? root, env: options.env ?? { ...env, ...overrides },
    input, stdio: options.stdio, encoding: 'utf8', timeout: 45000, maxBuffer: 2 * 1024 * 1024, killSignal: 'SIGINT' });
  assert.ok(!result.error, `${stage}: command failed or exceeded its bound`);
  return result;
}
function good(result) {
  assert.equal(result.status, 0, `${stage}: command returned nonzero (output is not dumped)`);
  return result;
}
const cli = () => path.join(bin, 'lian');
const lian = (args, overrides, input) => run(cli(), args, overrides, input);
const receipt = (directory = bin) => JSON.parse(fs.readFileSync(path.join(directory, '.lian-install.json'), 'utf8'));
function tree(directory) {
  const items = [];
  function visit(current) {
    for (const entry of fs.readdirSync(current, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const file = path.join(current, entry.name);
      const meta = fs.lstatSync(file, { bigint: true });
      items.push([path.relative(directory, file), String(meta.mode), String(meta.size), String(meta.mtimeNs),
        entry.isFile() ? sha(file) : entry.isSymbolicLink() ? fs.readlinkSync(file) : 'directory']);
      if (entry.isDirectory()) visit(file);
    }
  }
  visit(directory);
  return JSON.stringify(items);
}
function birth(record, pid, executable) {
  record.pid = pid;
  assert.ok(Number.isInteger(pid) && pid > 1 && pid !== process.pid);
  const raw = fs.readFileSync(`/proc/${pid}/stat`, 'utf8');
  const fields = raw.slice(raw.lastIndexOf(')') + 2).split(/\s+/);
  assert.ok(fields.length >= 20 && !['Z', 'X'].includes(fields[0]));
  const image = fs.readlinkSync(`/proc/${pid}/exe`);
  const expected = record.launchImage ?? { path: fs.realpathSync(executable), metadata: fs.statSync(executable, { bigint: true }) };
  if (!record.launchImage) assert.equal(image, expected.path);
  assert.ok(path.isAbsolute(expected.path) && (!record.child || record.child.pid === pid));
  const native = fs.statSync(`/proc/${pid}/exe`, { bigint: true });
  assert.ok(native.isFile() && expected.metadata.isFile());
  assert.equal(native.dev, expected.metadata.dev); assert.equal(native.ino, expected.metadata.ino);
  const again = fs.readFileSync(`/proc/${pid}/stat`, 'utf8');
  const current = again.slice(again.lastIndexOf(')') + 2).split(/\s+/);
  assert.equal(current[19], fields[19]); assert.ok(!['Z', 'X'].includes(current[0]));
  if (record.expected_start !== undefined) assert.equal(fields[19], record.expected_start);
  Object.assign(record, { image: expected.path, start: fields[19], dev: String(native.dev), ino: String(native.ino), verified: true });
  return record;
}
async function waitInfo(directory, expectedPid) {
  for (let attempt = 0; attempt < 100; attempt++) {
    try {
      const info = JSON.parse(fs.readFileSync(path.join(directory, 'daemon.json'), 'utf8'));
      if (!expectedPid || info.pid === expectedPid) return info;
    } catch {}
    await sleep(100);
  }
  throw new Error(`${stage}: private daemon did not publish metadata`);
}
// The original inode remains identity across executable rename/unlink.
// Gone requires an absent PID or ready pidfd; inspection errors stay unknown.
const processGuard = String.raw`import os,select,signal,stat,sys
operation,pid_text,image,start,dev,ino=sys.argv[1:]
fd=poll=None
try:
 pid=int(pid_text)
 if pid<=1 or pid==os.getpid() or not os.path.isabs(image) or not start: raise RuntimeError()
 try: fd=os.pidfd_open(pid)
 except ProcessLookupError: print('gone'); sys.exit(0)
 poll=select.poll();poll.register(fd,select.POLLIN)
 if poll.poll(0): print('gone'); sys.exit(0)
 raw=open('/proc/%d/stat'%pid).read();fields=raw[raw.rfind(')')+2:].split()
 if len(fields)<20 or fields[19]!=start: raise RuntimeError()
 if fields[0] in ('Z','X'):
  if poll.poll(100): print('gone'); sys.exit(0)
  raise RuntimeError()
 native=os.stat('/proc/%d/exe'%pid)
 if not stat.S_ISREG(native.st_mode) or (native.st_dev,native.st_ino)!=(int(dev),int(ino)): raise RuntimeError()
 raw=open('/proc/%d/stat'%pid).read();fields=raw[raw.rfind(')')+2:].split()
 if len(fields)<20 or fields[19]!=start or fields[0] in ('Z','X'): raise RuntimeError()
 if poll.poll(0): print('gone'); sys.exit(0)
 if operation=='inspect': print('live')
 elif operation=='stop':
  signal.pidfd_send_signal(fd,signal.SIGINT)
  if not poll.poll(10000): raise RuntimeError()
  print('gone')
 else: raise RuntimeError()
except Exception:
 if fd is not None and poll is not None and poll.poll(0): print('gone')
 else: print('unknown'); sys.exit(2)
finally:
 if fd is not None: os.close(fd)
`;
function processState(record, operation = 'inspect') {
  if (record.child && record.reaped) return 'gone'; // The real handle's close event proves this child exited.
  if (!record.verified) return 'unknown';
  try {
    const result = run(python, ['-I', '-c', processGuard, operation, String(record.pid), record.image,
      record.start, record.dev, record.ino], {}, undefined, { cwd: '/', env: guardEnv });
    const state = result.stdout.trim();
    if (result.status === 0 && ['gone', 'live'].includes(state)) return state;
  } catch {}
  return 'unknown';
}
async function health(info) {
  assert.equal(info.host, '127.0.0.1');
  const result = await fetch(`http://${info.host}:${info.port}/health`, { signal: AbortSignal.timeout(3000) });
  assert.equal(result.status, 200);
}
function install(destination = bin, dataDirectory = data) {
  return JSON.parse(good(run('sh', [path.join(repo, 'scripts/install.sh'), '--from-release', '--version', 'v0.1.1',
    '--bin-dir', destination, '--data-dir', dataDirectory, '--no-setup-hooks', '--no-start', '--non-interactive', '--json'])).stdout);
}
async function checkOwnedUpgrade(bin, data, bundle) {
  stage = 'owned-upgrade-exclusive-install';
  assert.equal(install(bin, data).ok, true);
  const scopeEnv = { ...env, LIAN_DATA_DIR: data };
  const cli = () => path.join(bin, 'lian');
  const lian = (args) => run(cli(), args, { LIAN_DATA_DIR: data });
  const receipt = () => JSON.parse(fs.readFileSync(path.join(bin, '.lian-install.json'), 'utf8'));
  const scope = receipt();
  assert.equal(scope.bin_dir, fs.realpathSync(bin)); assert.equal(scope.data_dir, fs.realpathSync(data));
  const references = fs.readdirSync(path.join(data, '.lian-installations')).filter((name) => name.endsWith('.json'));
  assert.equal(references.length, 1, 'Upgrade uses a genuinely exclusive installation data root');
  const reference = JSON.parse(fs.readFileSync(path.join(data, '.lian-installations', references[0]), 'utf8'));
  assert.equal(reference.id, scope.id); assert.equal(reference.bin_dir, scope.bin_dir);
  const original = { kind: 'upgrade-initial-daemon', verified: false };
  processes.push(original);
  good(lian(['daemon', 'start', '--json']));
  const originalInfo = await waitInfo(data); original.expected_start = String(receipt().daemon.start);
  birth(original, originalInfo.pid, path.join(bin, 'liand')); await health(originalInfo);
  stage = 'owned-upgrade-synthetic-payloads';
  const payloads = {};
  for (const label of ['good', 'bad-image', 'bad-restart']) {
    const lianFile = path.join(bundle, 'lian'); const daemonFile = path.join(bundle, 'liand');
    fs.copyFileSync(checkpoint.binaries.lian.path, lianFile);
    fs.appendFileSync(lianFile, `\nLIAN SYNTHETIC UPGRADE FIXTURE ${label} CLI; NOT A RELEASE\n`);
    if (label === 'bad-image') fs.writeFileSync(daemonFile, Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
    else {
      fs.copyFileSync(checkpoint.binaries[label === 'bad-restart' ? 'lian' : 'liand'].path, daemonFile);
      fs.appendFileSync(daemonFile, `\nLIAN SYNTHETIC UPGRADE FIXTURE ${label} DAEMON; NOT A RELEASE\n`);
    }
    fs.chmodSync(lianFile, 0o755); fs.chmodSync(daemonFile, 0o755);
    const file = `upgrade-${label}.tar.gz`;
    good(run('tar', ['-czf', path.join(root, file), '-C', bundle, '.']));
    payloads[label] = { file, sha256: sha(path.join(root, file)),
      lian: { sha256: sha(lianFile), bytes: fs.statSync(lianFile).size },
      liand: { sha256: sha(daemonFile), bytes: fs.statSync(daemonFile).size } };
  }
  for (const entry of Object.values(checkpoint.binaries)) assert.equal(sha(entry.path), entry.sha256);
  const serverSource = String.raw`import http.server,json,os,shutil,stat,sys
payloads=json.loads(sys.argv[1]);target=sys.argv[2];root_fd=3
class Handler(http.server.BaseHTTPRequestHandler):
 def log_message(self,*args): pass
 def do_GET(self):
  if self.path.startswith('/manifest-') and self.path.endswith('.json'):
   label=self.path[len('/manifest-'):-len('.json')]
   if label not in payloads: self.send_error(404); return
   entry=payloads[label]
   body=json.dumps({'version':'0.1.1','notes':'SYNTHETIC DEVELOPMENT FIXTURE; NOT A RELEASE OR VERSION BUMP',
    'targets':{target:{'url':'http://127.0.0.1:%d/artifact-%s.tar.gz'%(self.server.server_port,label),'sha256':entry['sha256']}}}).encode()
   self.send_response(200);self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
  elif self.path.startswith('/artifact-') and self.path.endswith('.tar.gz'):
   label=self.path[len('/artifact-'):-len('.tar.gz')]
   if label not in payloads: self.send_error(404); return
   fd=os.open(payloads[label]['file'],os.O_RDONLY|os.O_NOFOLLOW,dir_fd=root_fd)
   with os.fdopen(fd,'rb') as source:
    metadata=os.fstat(source.fileno())
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_size>256*1024*1024: raise RuntimeError()
    self.send_response(200);self.send_header('Content-Length',str(metadata.st_size));self.end_headers();shutil.copyfileobj(source,self.wfile,65536)
  else:
   self.send_response(404);self.send_header('Content-Length','0');self.end_headers()
server=http.server.HTTPServer(('127.0.0.1',0),Handler)
fd=os.open('upgrade-http.json',os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600,dir_fd=root_fd)
os.write(fd,json.dumps({'pid':os.getpid(),'port':server.server_port}).encode());os.close(fd)
try: server.serve_forever(poll_interval=0.1)
except KeyboardInterrupt: pass
finally: server.server_close()
`;
  const target = { x64: 'x86_64-unknown-linux-gnu', arm64: 'aarch64-unknown-linux-gnu' }[process.arch];
  assert.ok(target, 'This fixture supports the existing native Linux release targets only');
  const server = { kind: 'upgrade-http', verified: false, reaped: false };
  processes.push(server);
  const serverChild = spawn(python, ['-I', '-c', serverSource, JSON.stringify(payloads), target],
    { cwd: '/', env: guardEnv, stdio: ['ignore', 'ignore', 'ignore', rootFd] });
  server.child = serverChild; server.pid = serverChild.pid;
  serverChild.once('close', () => { server.reaped = true; });
  await new Promise((resolve, reject) => { serverChild.once('spawn', resolve); serverChild.once('error', reject); });
  birth(server, serverChild.pid, python);
  let endpoint;
  for (let attempt = 0; !endpoint && attempt < 40; attempt++) {
    try {
      const info = JSON.parse(fs.readFileSync(`/proc/self/fd/${rootFd}/upgrade-http.json`, 'utf8'));
      if (info.pid === serverChild.pid && Number.isInteger(info.port) && info.port > 0 && info.port <= 65535) endpoint = `http://127.0.0.1:${info.port}`;
    } catch {}
    if (!endpoint) await sleep(50);
  }
  assert.ok(endpoint, 'The captured loopback fixture must publish its own port');
  const args = (label, unsigned = true) => ['upgrade', '--reinstall', '--manifest-url', `${endpoint}/manifest-${label}.json`,
    ...(unsigned ? ['--allow-unsigned'] : []), '--json'];
  const hashes = () => ({ lian: sha(cli()), liand: sha(path.join(bin, 'liand')), receipt: sha(path.join(bin, '.lian-install.json')) });
  const resolveRestart = (record, prior, expectedSha) => {
    try {
      const current = receipt(); const file = path.join(data, 'daemon.json');
      const metadata = fs.lstatSync(file); if (!metadata.isFile() || metadata.size > 16384) return;
      const info = JSON.parse(fs.readFileSync(file, 'utf8'));
      if (current.schema !== scope.schema || current.id !== scope.id || current.bin_dir !== scope.bin_dir || current.data_dir !== scope.data_dir
        || current.origin !== scope.origin || fs.realpathSync(bin) !== scope.bin_dir || fs.realpathSync(data) !== scope.data_dir
        || current.daemon?.pid !== info.pid || current.daemon?.node_id !== info.node_id
        || !Number.isInteger(info.pid) || info.pid <= 1 || info.pid === process.pid
        || !Number.isSafeInteger(current.daemon.start) || current.daemon.start <= 0
        || typeof info.node_id !== 'string' || !info.node_id || info.node_id.length > 128
        || info.host !== '127.0.0.1' || !Number.isInteger(info.port) || info.port <= 0 || info.port > 65535
        || (info.pid === prior.pid && String(current.daemon.start) === prior.start)
        || !current.files.some((entry) => entry.root === 'bin' && entry.path === 'liand' && entry.sha256 === expectedSha)
        || fs.realpathSync(path.join(bin, 'liand')) !== path.join(scope.bin_dir, 'liand')
        || sha(path.join(bin, 'liand')) !== expectedSha) return;
      record.expected_start = String(current.daemon.start);
      birth(record, info.pid, path.join(bin, 'liand'));
      // The trusted guard pins the PID before checking this birth/image; no HTTP shutdown.
      if (processState(record) !== 'live') { record.verified = false; return; }
      return info;
    } catch { record.verified = false; }
  };
  const observations = () => ({ substep: 'pending', spawned: false, birth_verified: false, reaped: false, overflow: false,
    exit_code: null, signal: null, json_parseable: false, response_ok: false, response_failed: false,
    response_daemon_restarted: false, response_signature_verified: false, response_versions_match: false,
    response_verified_version_match: false, response_error_present: false, backup_observed: false,
    fresh_actor_resolved: false, fresh_actor_healthy: false });
  async function observeUpgrade(label, actor, priorActor, expectedSha, backupHashes, observed) {
    const prefix = label === 'good' ? 'upgrade-changed-owned-swap' : 'upgrade-failed-restart-rollback';
    observed.substep = 'spawn'; stage = `${prefix}-spawn`;
    const command = { kind: label === 'good' ? 'upgrade-cli' : 'upgrade-rollback-cli', verified: false, reaped: false,
      launchImage: { path: fs.realpathSync(cli()), metadata: fs.statSync(cli(), { bigint: true }) } };
    processes.push(command);
    const child = spawn(cli(), args(label), { cwd: root, env: scopeEnv, stdio: ['ignore', 'pipe', 'pipe'] });
    command.child = child; command.pid = child.pid;
    let stdout = ''; let outputBytes = 0; let overflow = false; let actorInfo; let response;
    child.stdout.on('data', (chunk) => { outputBytes += chunk.length; if (outputBytes <= 2 * 1024 * 1024) stdout += chunk; else overflow = true; });
    child.stderr.on('data', (chunk) => { outputBytes += chunk.length; if (outputBytes > 2 * 1024 * 1024) overflow = true; });
    child.once('close', () => { command.reaped = true; });
    const deadline = Date.now() + 45000;
    try {
      await new Promise((resolve, reject) => { child.once('spawn', resolve); child.once('error', reject); });
      observed.spawned = true; observed.substep = 'birth'; stage = `${prefix}-birth`;
      birth(command, child.pid, cli()); observed.birth_verified = true;
      observed.substep = 'observe'; stage = `${prefix}-observe`;
      while (Date.now() < deadline && (!command.reaped || !actorInfo)) {
        if (backupHashes && !observed.backup_observed) {
          try {
            const ledger = receipt().backups ?? [];
            observed.backup_observed = ['lian', 'liand'].every((name) => ledger.some((entry) => entry.path === `${name}.bak`
              && entry.sha256 === backupHashes[name] && sha(path.join(bin, `${name}.bak`)) === backupHashes[name]));
          } catch {}
        }
        if (!actorInfo) actorInfo = resolveRestart(actor, priorActor, expectedSha);
        observed.fresh_actor_resolved = Boolean(actorInfo);
        if (command.reaped && actorInfo) break;
        await sleep(2);
      }
      observed.substep = 'parse-response'; stage = `${prefix}-parse-response`;
      if (!overflow) {
        try { response = JSON.parse(stdout); observed.json_parseable = true; } catch {}
      }
      observed.response_ok = response?.ok === true; observed.response_failed = response?.ok === false;
      observed.response_daemon_restarted = response?.daemon_restarted === true;
      observed.response_signature_verified = response?.signature_verified === true;
      observed.response_versions_match = response?.upgraded_from === '0.1.1' && response?.upgraded_to === '0.1.1';
      observed.response_verified_version_match = response?.verified_version === '0.1.1';
      observed.response_error_present = typeof response?.error === 'string' && response.error.length > 0;
      return { child, command, actorInfo, response };
    } finally {
      observed.reaped = command.reaped; observed.overflow = overflow;
      observed.exit_code = Number.isInteger(child.exitCode) && child.exitCode >= 0 && child.exitCode <= 255 ? child.exitCode : null;
      observed.signal = child.signalCode === null ? null
        : ['SIGINT', 'SIGTERM', 'SIGHUP', 'SIGQUIT', 'SIGABRT', 'SIGSEGV', 'SIGPIPE', 'SIGKILL'].includes(child.signalCode) ? child.signalCode : 'other';
    }
  }
  report.upgrade = { synthetic: true, version: '0.1.1', release_identity: false, exclusive_scope: true,
    bin_root: bin, data_root: data, endpoint, payloads };

  stage = 'upgrade-default-unsigned-refusal';
  const beforeRefusal = hashes();
  assert.notEqual(lian(args('good', false)).status, 0);
  assert.deepEqual(hashes(), beforeRefusal); assert.equal(processState(original), 'live'); await health(originalInfo);
  report.upgrade.default_unsigned_refused_before_stop = true;
  stage = 'upgrade-bad-native-before-stop';
  assert.notEqual(lian(args('bad-image')).status, 0);
  assert.deepEqual(hashes(), beforeRefusal); assert.equal(processState(original), 'live'); await health(originalInfo);
  report.upgrade.bad_native_refused_before_stop = true;

  stage = 'upgrade-changed-owned-swap';
  const restarted = { kind: 'upgrade-restarted-daemon', verified: false };
  processes.push(restarted); // An unresolved expected actor retains the root, even without a PID.
  const swap = report.upgrade.swap = observations();
  const changed = await observeUpgrade('good', restarted, original, payloads.good.liand.sha256, beforeRefusal, swap);
  swap.substep = 'fresh-actor'; stage = 'upgrade-changed-owned-swap-fresh-actor';
  assert.ok(changed.actorInfo && restarted.verified, 'A fresh scoped restart actor must be captured before protocol assertions');
  await health(changed.actorInfo); swap.fresh_actor_healthy = true;
  swap.substep = 'protocol'; stage = 'upgrade-changed-owned-swap-protocol';
  assert.ok(swap.reaped && !swap.overflow, 'The captured upgrade command must finish within its bound');
  assert.equal(changed.child.exitCode, 0); assert.equal(swap.json_parseable, true);
  const installed = changed.response;
  assert.equal(installed.ok, true); assert.equal(installed.signature_verified, false);
  assert.equal(installed.upgraded_from, '0.1.1'); assert.equal(installed.upgraded_to, '0.1.1');
  assert.equal(installed.daemon_restarted, true); assert.equal(installed.verified_version, '0.1.1');
  swap.substep = 'backup'; stage = 'upgrade-changed-owned-swap-backup';
  assert.ok(swap.backup_observed, 'The receipt-owned prior pair must be observed before checked cleanup');
  assert.equal(processState(original), 'gone');
  swap.substep = 'ownership'; stage = 'upgrade-changed-owned-swap-ownership';
  for (const name of ['lian', 'liand']) {
    assert.equal(sha(path.join(bin, name)), payloads.good[name].sha256);
    assert.ok(receipt().files.some((entry) => entry.root === 'bin' && entry.path === name && entry.sha256 === payloads.good[name].sha256));
    assert.ok(!fs.existsSync(path.join(bin, `${name}.bak`)));
  }
  assert.deepEqual(installed.retained_backups, []); assert.deepEqual(receipt().backups ?? [], []);
  swap.substep = 'complete'; report.upgrade.changed_pair_receipt_backup_and_restart = true;

  stage = 'upgrade-failed-restart-rollback';
  const prior = receipt(); const priorHashes = hashes();
  const recovered = { kind: 'upgrade-recovery-daemon', verified: false };
  processes.push(recovered);
  const rollback = report.upgrade.rollback = observations();
  const failed = await observeUpgrade('bad-restart', recovered, restarted, priorHashes.liand, null, rollback);
  rollback.substep = 'fresh-actor'; stage = 'upgrade-failed-restart-rollback-fresh-actor';
  assert.ok(failed.actorInfo && recovered.verified, 'A fresh scoped recovery actor must be captured before failure-result assertions');
  await health(failed.actorInfo); rollback.fresh_actor_healthy = true;
  rollback.substep = 'protocol'; stage = 'upgrade-failed-restart-rollback-protocol';
  assert.ok(rollback.reaped && !rollback.overflow, 'The captured rollback command must finish within its bound');
  assert.ok(failed.child.exitCode !== null && failed.child.exitCode !== 0); assert.equal(rollback.json_parseable, true);
  assert.equal(failed.response.ok, false); assert.equal(failed.response.daemon_restarted, true);
  assert.equal(failed.response.verified_version, '0.1.1'); assert.equal(rollback.response_error_present, true);
  rollback.substep = 'ownership'; stage = 'upgrade-failed-restart-rollback-ownership';
  assert.equal(sha(cli()), priorHashes.lian); assert.equal(sha(path.join(bin, 'liand')), priorHashes.liand);
  const restored = receipt(); const priorScope = structuredClone(prior); const restoredScope = structuredClone(restored);
  delete priorScope.daemon; delete restoredScope.daemon; assert.deepEqual(restoredScope, priorScope);
  assert.equal(processState(restarted), 'gone');
  assert.equal(restored.daemon.pid, failed.actorInfo.pid); assert.equal(String(restored.daemon.start), recovered.start);
  for (const name of ['lian', 'liand']) assert.ok(!fs.existsSync(path.join(bin, `${name}.bak`)));
  for (const entry of Object.values(checkpoint.binaries)) assert.equal(sha(entry.path), entry.sha256);
  rollback.substep = 'complete'; report.upgrade.failed_restart_restored_prior_pair_and_ownership = true;
  stage = 'upgrade-exclusive-owned-cleanup';
  assert.equal(JSON.parse(good(lian(['uninstall', '--yes', '--json'])).stdout).ok, true);
  assert.equal(processState(recovered), 'gone');
  report.upgrade.exclusive_owned_cleanup = true;
  report.checks.owned_upgrade_refusal_swap_backup_and_rollback = true;
}
try {
  // Verified old archive is only a source fixture. Its old CLI/daemon are replaced
  // by this exact current normal checkpoint before the real installer runs.
  const snapshot = path.join(root, 'source.tar.gz');
  fs.copyFileSync(sourceArchive, snapshot, fs.constants.COPYFILE_EXCL);
  assert.equal(sha(snapshot), sourceSha);
  const names = good(run('tar', ['-tzf', snapshot])).stdout.trim().split('\n');
  assert.ok(names.length <= 4096);
  assert.ok(names.every((name) => !name.startsWith('/') && !name.includes('\\')
    && !name.split('/').includes('..') && !/[\x00-\x1f\x7f]/.test(name)));
  const types = good(run('tar', ['-tvzf', snapshot])).stdout.trim().split('\n');
  assert.ok(types.every((line) => /^[-d]/.test(line)), 'Fixture links/special files are refused');
  const unpacked = path.join(root, 'unpacked'); fs.mkdirSync(unpacked, { mode: 0o700 });
  good(run('tar', ['-xzf', snapshot, '-C', unpacked]));
  const daemons = [];
  function find(directory) {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const file = path.join(directory, entry.name);
      assert.ok(!entry.isSymbolicLink());
      if (entry.isDirectory()) find(file);
      else if (entry.name === 'liand') daemons.push(file);
    }
  }
  find(unpacked); assert.equal(daemons.length, 1);
  const bundle = path.dirname(daemons[0]);
  for (const name of ['lian', 'liand']) {
    assert.ok(fs.lstatSync(path.join(bundle, name)).isFile());
    fs.copyFileSync(checkpoint.binaries[name].path, path.join(bundle, name));
    fs.chmodSync(path.join(bundle, name), 0o755);
    assert.equal(sha(path.join(bundle, name)), checkpoint.binaries[name].sha256);
  }
  const archiveName = 'lian-v0.1.1-x86_64-unknown-linux-gnu.tar.gz';
  const archive = path.join(root, archiveName);
  good(run('tar', ['-czf', archive, '-C', bundle, '.']));
  const digest = sha(archive); report.fixture_archive_sha256 = digest;
  const checksum = path.join(root, 'archive.sha256'); fs.writeFileSync(checksum, `${digest}\n`, { mode: 0o600 });
  const baseUrl = `https://github.com/junjiepro/lian/releases/download/v0.1.1/${archiveName}`;
  fs.writeFileSync(path.join(shim, 'curl'), `#!${process.execPath}\nconst fs=require('node:fs');const a=process.argv.slice(2);const u=a.find(v=>v.startsWith('https://'));const i=a.indexOf('-o');const source=u===${JSON.stringify(baseUrl)}?${JSON.stringify(archive)}:u===${JSON.stringify(`${baseUrl}.sha256`)}?${JSON.stringify(checksum)}:undefined;if(!source||i<0)process.exit(23);fs.copyFileSync(source,a[i+1]);\n`, { mode: 0o700 });

  stage = 'install-repeat-preview';
  const first = install(); assert.equal(first.ok, true);
  const owned = receipt(); const id = owned.id;
  assert.equal(sha(cli()), checkpoint.binaries.lian.sha256);
  assert.equal(sha(path.join(bin, 'liand')), checkpoint.binaries.liand.sha256);
  assert.equal(fs.statSync(path.join(bin, '.lian-install.json')).mode & 0o777, 0o600);
  const repeat = install(); assert.equal(repeat.ok, true); assert.equal(receipt().id, id);
  const freshShell = good(run('bash', ['--noprofile', '--rcfile', path.join(home, '.profile'), '-i', '-c', 'command -v lian'])).stdout.trim();
  assert.equal(freshShell, cli());
  const desktop = owned.files.some((entry) => entry.root === 'data' && entry.path.startsWith('desktop/'));
  if (desktop) {
    assert.ok(owned.launcher); assert.ok(fs.existsSync(owned.launcher.path));
    assert.ok(fs.readFileSync(owned.launcher.path, 'utf8').includes(cli()));
  } else { assert.equal(owned.launcher, undefined); }
  const unknown = path.join(bin, 'lian.old'); fs.writeFileSync(unknown, 'private unowned fixture');
  const before = tree(root);
  const preview = JSON.parse(good(lian(['uninstall', '--dry-run', '--json'])).stdout);
  assert.equal(preview.ok, true); assert.equal(tree(root), before);
  const originalReceipt = fs.readFileSync(path.join(bin, '.lian-install.json'));
  const invalid = receipt(); invalid.dirs.push({ root: 'unknown', path: 'plugins/not-owned' });
  fs.writeFileSync(path.join(bin, '.lian-install.json'), JSON.stringify(invalid));
  const invalidBefore = tree(root);
  assert.notEqual(lian(['uninstall', '--yes', '--json']).status, 0);
  assert.equal(tree(root), invalidBefore);
  fs.writeFileSync(path.join(bin, '.lian-install.json'), originalReceipt);
  const secondBin = path.join(root, 'second-bin'); assert.equal(install(secondBin).ok, true);
  const firstCliSha = sha(cli()); const firstReceiptSha = sha(path.join(bin, '.lian-install.json'));
  good(run(path.join(secondBin, 'lian'), ['uninstall', '--yes', '--json']));
  assert.equal(sha(cli()), firstCliSha); assert.equal(sha(path.join(bin, '.lian-install.json')), firstReceiptSha);
  assert.ok(fs.existsSync(unknown));
  report.checks.install_repeat_shared_data_and_zero_write_preview = true;

  stage = 'full-prospective-receipt';
  const paddedBin = path.join(root, 'padded-bin'); const paddedData = path.join(root, 'padded-data');
  fs.mkdirSync(paddedBin); fs.mkdirSync(paddedData);
  const emptySha = crypto.createHash('sha256').update('').digest('hex');
  const padded = { schema: 'lian.install/v1', id: crypto.createHash('sha256').update(paddedBin).digest('hex').slice(0, 16),
    origin: 'manual', bin_dir: paddedBin, data_dir: paddedData, files: [], dirs: [] };
  const desired = 512 * 1024 - 256;
  for (let index = 0; ; index++) {
    const entry = { root: 'data', path: `plugins/fill-${index}-${'a'.repeat(120)}`, size: 0, sha256: emptySha };
    padded.files.push(entry);
    if (Buffer.byteLength(JSON.stringify(padded)) > desired) { padded.files.pop(); break; }
  }
  const padding = desired - Buffer.byteLength(JSON.stringify(padded));
  padded.files.at(-1).path += 'a'.repeat(padding);
  assert.equal(Buffer.byteLength(JSON.stringify(padded)), desired);
  fs.writeFileSync(path.join(paddedBin, '.lian-install.json'), JSON.stringify(padded), { mode: 0o600 });
  const source = path.join(root, 'one-file'); fs.writeFileSync(source, 'private prospective fixture');
  const input = path.join(root, 'input.json');
  fs.writeFileSync(input, JSON.stringify({ schema: 'lian.install-input/v1', origin: 'manual', bin_dir: paddedBin,
    data_dir: paddedData, files: [{ root: 'data', path: 'plugins/must-not-copy', source }] }), { mode: 0o600 });
  const paddedBefore = tree(root);
  const oversized = run(checkpoint.binaries.lian.path, ['install-record', '--manifest', input]);
  assert.notEqual(oversized.status, 0);
  assert.ok(oversized.stderr.includes('Full prospective installation receipt is too large'),
    'The full metadata cap, not an unrelated validation, must reject this fixture');
  assert.equal(tree(root), paddedBefore);
  report.checks.full_prospective_metadata_refuses_before_mutation = true;

  stage = 'hooks-and-sanitized-config';
  const settings = path.join(env.CLAUDE_CONFIG_DIR, 'settings.json'); fs.mkdirSync(path.dirname(settings), { recursive: true, mode: 0o700 });
  const unrelated = { type: 'command', command: 'printf private-unrelated-fixture', timeout: 3, async: true };
  fs.writeFileSync(settings, JSON.stringify({ fixture: true, hooks: { Stop: [{ hooks: [unrelated] }] } }), { mode: 0o600 });
  good(lian(['setup', 'claude-code']));
  good(lian(['setup', 'claude-code', '--plugin-hooks']));
  let config = JSON.parse(fs.readFileSync(settings, 'utf8'));
  assert.equal(config.hooks.PermissionRequest.flatMap((group) => group.hooks).length, 1);
  assert.ok(config.hooks.Stop.flatMap((group) => group.hooks).some((hook) => hook.command === unrelated.command));
  assert.ok(!config.hooks.Stop.flatMap((group) => group.hooks).some((hook) => hook.command.includes(cli())));
  good(lian(['uninstall', '--dry-run', '--json'])); // Setup's shell-bearing receipt must be readable.
  const cleanSettings = fs.readFileSync(settings);
  config.hooks.PermissionRequest.push({ hooks: [{ type: 'command',
    command: `'${path.join(root, 'foreign-bin', 'lian')}' --data-dir '${path.join(root, 'foreign-data')}' hook claude-code --wait --timeout-secs 115`,
    timeout: 120, async: false }] });
  fs.writeFileSync(settings, JSON.stringify(config));
  const foreignBefore = tree(root);
  assert.notEqual(lian(['setup', 'claude-code', '--plugin-hooks']).status, 0);
  assert.equal(tree(root), foreignBefore); fs.writeFileSync(settings, cleanSettings);
  good(lian(['setup', 'claude-code']));
  const codex = path.join(env.CODEX_HOME, 'config.toml'); fs.mkdirSync(path.dirname(codex), { recursive: true, mode: 0o700 });
  fs.writeFileSync(codex, 'private_marker = "DO_NOT_DUMP_PRIVATE_FIXTURE"\nnotify = [\n', { mode: 0o600 });
  const bad = lian(['setup', 'codex']); assert.notEqual(bad.status, 0);
  assert.ok(!`${bad.stdout}${bad.stderr}`.includes('DO_NOT_DUMP_PRIVATE_FIXTURE'));
  fs.writeFileSync(codex, 'private_marker = "owned synthetic fixture"\n'); good(lian(['setup', 'codex']));
  const marker = receipt().hook_marker.path;
  fs.writeFileSync(marker, '{"changed":"owned synthetic marker edit"}');
  const modifiedPreview = JSON.parse(good(lian(['uninstall', '--dry-run', '--json'])).stdout);
  assert.ok(modifiedPreview.retained.some((entry) => entry.kind === 'hook_marker' && entry.path === marker));
  report.checks.direct_plugin_handoff_foreign_owner_and_redacted_errors = true;

  stage = 'owned-daemon-uninstall';
  const userSpace = path.join(data, 'spaces', 'private-remix', '.user-data'); fs.mkdirSync(path.dirname(userSpace), { recursive: true });
  fs.writeFileSync(userSpace, 'owned synthetic user remix'); const userSha = sha(userSpace);
  const ownedProcess = { kind: 'owned-daemon', verified: false };
  processes.push(ownedProcess); // Startup stays unknown until native birth is captured.
  good(lian(['daemon', 'start', '--json']));
  const info = await waitInfo(data); birth(ownedProcess, info.pid, path.join(bin, 'liand')); await health(info);
  assert.equal(receipt().daemon.pid, info.pid); assert.equal(String(receipt().daemon.start), ownedProcess.start);
  const db = fs.readdirSync(data).find((name) => /\.(db|sqlite|sqlite3)$/.test(name)); assert.ok(db);
  const removed = JSON.parse(good(lian(['uninstall', '--yes', '--json'])).stdout); assert.equal(removed.ok, true);
  assert.equal(processState(ownedProcess), 'gone'); assert.ok(fs.existsSync(path.join(data, db)));
  assert.equal(sha(userSpace), userSha); assert.ok(fs.existsSync(marker)); assert.ok(fs.existsSync(unknown));
  config = JSON.parse(fs.readFileSync(settings, 'utf8')); assert.equal(config.fixture, true);
  assert.ok(config.hooks.Stop.flatMap((group) => group.hooks).some((hook) => hook.command === unrelated.command));
  assert.ok(!fs.existsSync(path.join(bin, '.lian-install.json')));
  report.checks.verified_owned_shutdown_and_user_data_retention = true;

  await checkOwnedUpgrade(path.join(root, 'upgrade-bin'), path.join(root, 'upgrade-data'), bundle);

  stage = 'inactive-private-service-foreign-daemon';
  const serviceBin = path.join(root, 'service-bin'); assert.equal(install(serviceBin).ok, true);
  const foreignBinary = path.join(root, 'foreign-liand'); fs.copyFileSync(checkpoint.binaries.liand.path, foreignBinary); fs.chmodSync(foreignBinary, 0o755);
  const foreignProcess = { kind: 'foreign-daemon', verified: false, reaped: false };
  processes.push(foreignProcess);
  const child = spawn(foreignBinary, [], { cwd: root, env, stdio: 'ignore' });
  foreignProcess.child = child; foreignProcess.pid = child.pid;
  child.once('close', () => { foreignProcess.reaped = true; });
  await new Promise((resolve, reject) => { child.once('spawn', resolve); child.once('error', reject); });
  birth(foreignProcess, child.pid, foreignBinary);
  const foreignInfo = await waitInfo(data, child.pid); await health(foreignInfo);
  good(run(path.join(serviceBin, 'lian'), ['daemon', 'install', '--no-start', '--json']));
  const unit = receipt(serviceBin).service.path; assert.ok(unit.startsWith(env.XDG_CONFIG_HOME));
  const serviceRemoval = JSON.parse(good(run(path.join(serviceBin, 'lian'), ['uninstall', '--yes', '--json'])).stdout);
  assert.equal(serviceRemoval.ok, true); assert.ok(!fs.existsSync(unit));
  assert.equal(processState(foreignProcess), 'live'); await health(foreignInfo);
  report.checks.inactive_owned_unit_never_http_stops_foreign_fixture = true;
  report.functional_ok = true;
} catch {
  report.failed_stage = stage;
  report.reason = 'private-lifecycle-check-failed';
} finally {
  // Unknown startup/reaping retains every file; never escalate to force kill.
  let safe = true;
  for (const record of processes) {
    if (processState(record, 'stop') !== 'gone') safe = false;
    if (record.child) {
      for (let attempt = 0; !record.reaped && attempt < 100; attempt++) await sleep(10);
      if (!record.reaped) { safe = false; record.child.unref(); }
    }
  }
  // Reuse the FD-relative child cleanup pattern; never rmdir the outer root.
  const rootCleanup = String.raw`import os,shutil,stat,sys
name,root_dev,root_ino,parent_dev,parent_ino=sys.argv[1:]
parent_fd=3;root_fd=4
def owned_root():
 s=os.fstat(root_fd);p=os.fstat(parent_fd)
 named=os.stat(name,dir_fd=parent_fd,follow_symlinks=False)
 return (stat.S_ISDIR(s.st_mode) and stat.S_ISDIR(p.st_mode) and stat.S_ISDIR(named.st_mode)
         and s.st_uid==os.geteuid() and stat.S_IMODE(s.st_mode)==0o700
         and (s.st_dev,s.st_ino)==(int(root_dev),int(root_ino))
         and (p.st_dev,p.st_ino)==(int(parent_dev),int(parent_ino))
         and (named.st_dev,named.st_ino)==(s.st_dev,s.st_ino)
         and named.st_uid==s.st_uid and stat.S_IMODE(named.st_mode)==0o700)
try:
 if not name or os.path.basename(name)!=name or name in ('.','..'): raise RuntimeError()
 if not owned_root() or not shutil.rmtree.avoids_symlink_attacks: raise RuntimeError()
 entries=os.listdir(root_fd)
 if len(entries)>128: raise RuntimeError()
 for entry in entries:
  if not owned_root(): raise RuntimeError()
  item=os.stat(entry,dir_fd=root_fd,follow_symlinks=False)
  if stat.S_ISDIR(item.st_mode): shutil.rmtree(entry,dir_fd=root_fd)
  else: os.unlink(entry,dir_fd=root_fd)
 if not owned_root() or os.listdir(root_fd): raise RuntimeError()
except Exception: sys.exit(2)
`;
  if (safe) {
    try {
      const result = run(python, ['-I', '-c', rootCleanup, rootName, String(identity.dev), String(identity.ino),
        String(parentIdentity.dev), String(parentIdentity.ino)], {}, undefined,
        { cwd: '/', env: guardEnv, stdio: ['ignore', 'pipe', 'pipe', parentFd, rootFd] });
      safe = result.status === 0;
    } catch { safe = false; }
  }
  for (const fd of [rootFd, parentFd]) {
    try { fs.closeSync(fd); } catch { safe = false; }
  }
  report.cleanup_outer_root_retained = root;
  report.cleanup_outer_root_empty = safe;
  if (!safe) {
    report.functional_ok = false; report.cleanup_retained = root;
    report.cleanup_reason = 'unverified-process-or-directory';
  }
  report.cleanup_ok = safe;
  console.log(JSON.stringify(report));
  process.exitCode = 1; // accepted:false, and footprint/performance gates are not bypassed.
}

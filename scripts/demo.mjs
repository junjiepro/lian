#!/usr/bin/env node
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { spawn } from 'node:child_process';

const repository = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const nativeHelper = path.join(repository, 'scripts', 'demo-native.py');
const duration = 20;
const fps = 60;
const outputLimit = 128 * 1024;
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const fail = message => { throw new Error(message); };
const check = (condition, message) => { if (!condition) fail(message); };
const closed = child => child.exitCode !== null || child.signalCode !== null;
const runningCommands = new Map();
const unverifiedCommands = new Set();
const digest = file => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');

function argumentsFor(argv) {
  const values = { binDir: path.join(repository, 'target', 'release'),
    desktop: path.join(repository, 'dist', 'wave2-local-20261215', 'desktop', 'Lian', 'Lian'),
    appearance: 'both', display: process.env.DISPLAY || ':1' };
  for (let i = 0; i < argv.length; i++) {
    const option = argv[i];
    if (option === '--help' || option === '-h') { values.help = true; continue; }
    if (option === '--check-prerequisites') { values.prerequisites = true; continue; }
    const key = { '--bin-dir': 'binDir', '--desktop': 'desktop', '--out': 'out',
      '--appearance': 'appearance', '--display': 'display' }[option];
    check(key && argv[i + 1] && !argv[i + 1].startsWith('--'), 'Unknown or incomplete demo option');
    values[key] = argv[++i];
  }
  check(['light', 'dark', 'both'].includes(values.appearance), 'Appearance must be light, dark, or both');
  check(/^:\d+(?:\.\d+)?$/.test(values.display), 'The demo requires a local X11 display');
  values.binDir = path.resolve(values.binDir);
  values.desktop = path.resolve(values.desktop);
  values.out = values.out ? path.resolve(values.out) : path.join(repository, 'dist',
    'wave3-demo-' + new Date().toISOString().replace(/[-:]/g, '').replace(/\.\d+Z$/, 'Z'));
  return values;
}

const help = `Lian Golden demo — real owned Linux native app, no model calls or upload.

Usage: node scripts/demo.mjs [--bin-dir DIR] [--desktop FILE] [--out NEW_DIR]
                            [--appearance light|dark|both] [--display :1]
       node scripts/demo.mjs --check-prerequisites

Creates approximately 20-second, 60fps Light/Dark local movies and screenshots.
Inputs are explicitly synthetic. Output must be new; no existing movie is replaced.
Requires existing Node, Python GI/AT-SPI, ffmpeg/ffprobe, xdotool, xprop, git and
xfce4-terminal. It does not install tools, sign/publish anything, change global
desktop preferences, invoke a model, or certify full native/platform UI acceptance.
Capture/encoding fps is not an assertion about UI rendering performance.
`;

function fixtureEnvironment(root, display) {
  const home = path.join(root, 'home');
  const env = { PATH: '/usr/local/bin:/usr/bin:/bin', LANG: 'en_US.UTF-8', LC_ALL: 'C.UTF-8',
    HOME: home, USERPROFILE: home, USER: 'lian-demo', HOSTNAME: 'lian-demo', DISPLAY: display,
    XDG_DATA_HOME: path.join(home, 'share'), XDG_CONFIG_HOME: path.join(home, 'config'),
    XDG_CACHE_HOME: path.join(home, 'cache'), XDG_STATE_HOME: path.join(home, 'state'),
    APPDATA: path.join(home, 'appdata'), LOCALAPPDATA: path.join(home, 'localappdata'),
    LIAN_DATA_DIR: path.join(root, 'data'), LIAN_HOST: '127.0.0.1', LIAN_PORT: '0',
    LIAN_NO_DISCOVERY: '1', LIAN_LANG: 'en', RUST_LOG: 'error',
    GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
  if (process.env.DBUS_SESSION_BUS_ADDRESS) env.DBUS_SESSION_BUS_ADDRESS = process.env.DBUS_SESSION_BUS_ADDRESS;
  if (process.env.XAUTHORITY) env.XAUTHORITY = process.env.XAUTHORITY;
  if (process.env.XDG_RUNTIME_DIR) env.XDG_RUNTIME_DIR = process.env.XDG_RUNTIME_DIR;
  for (const key of ['CLAUDE_CONFIG_DIR', 'CODEX_HOME', 'ORCA_HOME', 'OPENCODE_DATA_DIR',
    'GEMINI_HOME', 'CURSOR_DATA_DIR', 'AIDER_HOME']) env[key] = path.join(home, key.toLowerCase());
  for (const directory of [home, env.LIAN_DATA_DIR, ...Object.values(env).filter(value => value.startsWith(home))]) {
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  }
  return env;
}

function commandScope(binary, args) {
  const tool = path.basename(binary);
  if (tool === 'python3' && args.includes(nativeHelper)) {
    const operation = args[args.indexOf(nativeHelper) + 1];
    const operations = new Set(['scan', 'target-ready', 'press', 'windows', 'verify-scene', 'receipt', 'cleanup', 'reap-terminal']);
    const targets = new Map([
      ['Skip for now', 'press-skip-setup'], ['Settings', 'press-settings'], ['Appearance', 'press-appearance'],
      ['Light', 'press-light'], ['Dark', 'press-dark'], ['Close panel', 'press-close-panel'], ['Inbox', 'press-inbox'],
      ['Jump to terminal', 'press-jump-terminal'], ['Delivered', 'press-delivered'], ['Inspect', 'press-inspect'],
      ['Hand off', 'press-handoff'], ['Copy LCP capsule', 'press-copy-capsule'], ['Close', 'press-close-dialog'],
      ['Copy redacted receipt', 'press-copy-receipt'],
    ]);
    return { category: 'native-helper', operation: operation === 'press'
      ? targets.get(args[args.indexOf('--name') + 1]) || 'press'
      : operations.has(operation) ? operation : 'unknown' };
  }
  switch (tool) {
    case 'git': return { category: 'git', operation: args.includes('--version') ? 'version'
      : args.includes('init') ? 'initialize' : args.includes('add') ? 'stage' : 'unknown' };
    case 'xdotool': return { category: 'xdotool', operation: new Map([
      ['version', 'version'], ['getwindowpid', 'window-pid'], ['windowactivate', 'activate-owned-window'],
      ['getactivewindow', 'active-window'], ['getdisplaygeometry', 'display-geometry'],
      ['getwindowgeometry', 'window-geometry'], ['windowsize', 'fit-owned-window'], ['key', 'terminal-acknowledgement'],
    ]).get(args[0]) || 'unknown' };
    case 'xprop': return { category: 'xprop', operation: args.includes('-version') ? 'version'
      : args.includes('_NET_WORKAREA') ? 'workarea' : 'unknown' };
    case 'ffmpeg': return { category: 'ffmpeg', operation: args.includes('-version') ? 'version'
      : args.includes('-frames:v') ? 'capture-still' : 'unknown' };
    case 'ffprobe': return { category: 'ffprobe', operation: args.includes('-version') ? 'version'
      : args.includes('-show_entries') ? 'inspect-movie' : 'unknown' };
    case 'xfce4-terminal': return { category: 'prerequisite', operation: 'terminal-version' };
    case 'python3': return { category: 'prerequisite', operation: 'python-gi' };
    default: return { category: 'other', operation: 'unknown' };
  }
}

function nativeFailure(raw) {
  if (Buffer.byteLength(raw) > 256) return null;
  try {
    const value = JSON.parse(raw);
    const kinds = ['pending-registry', 'probe', 'timeout', 'interrupt', 'os', 'json', 'key', 'type', 'value', 'exit', 'other'];
    if (!value || Array.isArray(value) || typeof value !== 'object'
      || !Object.hasOwn(value, 'kind') || !Object.hasOwn(value, 'source_origin') || !kinds.includes(value.kind)
      || !Number.isInteger(value.source_origin) || value.source_origin < 0 || value.source_origin > 1024) return null;
    const hasTool = Object.hasOwn(value, 'desktop_tool');
    const hasAction = Object.hasOwn(value, 'semantic_action');
    if ((hasTool && hasAction) || Object.keys(value).length !== (hasTool || hasAction ? 3 : 2)) return null;
    let desktopTool; let semanticAction;
    if (hasTool) {
      const tool = value.desktop_tool;
      const operations = { xdotool: ['getwindowpid', 'getwindowgeometry', 'search', 'getactivewindow', 'mousemove', 'getmouselocation', 'click', 'unknown'],
        xprop: ['gtk-frame-extents', 'client-list-stacking', 'unknown'] };
      const failureKinds = ['status-or-bound', 'timeout', 'interruption', 'communication'];
      if (value.kind !== 'probe' || !tool || Array.isArray(tool) || typeof tool !== 'object' || Object.keys(tool).length !== 5
        || !Object.hasOwn(tool, 'tool') || !Object.hasOwn(tool, 'operation') || !Object.hasOwn(tool, 'failure_kind')
        || !Object.hasOwn(tool, 'return_code') || !Object.hasOwn(tool, 'output_bound')
        || !Object.hasOwn(operations, tool.tool) || !operations[tool.tool].includes(tool.operation) || !failureKinds.includes(tool.failure_kind)
        || !(tool.return_code === null || (Number.isInteger(tool.return_code) && tool.return_code >= -4095 && tool.return_code <= 255))
        || (tool.failure_kind === 'status-or-bound' ? typeof tool.output_bound !== 'boolean' : tool.output_bound !== null)) return null;
      desktopTool = { tool: tool.tool, operation: tool.operation, failure_kind: tool.failure_kind,
        return_code: tool.return_code, output_bound: tool.output_bound };
    }
    if (hasAction) {
      const action = value.semantic_action;
      const reasons = ['target-unavailable', 'ambiguous-target', 'target-changed', 'incomplete-scope',
        'ambiguous-modal-scope', 'outside-modal-scope', 'owned-app-not-active', 'action-refused'];
      if (value.kind !== 'probe' || !action || Array.isArray(action) || typeof action !== 'object') return null;
      const hasInventory = Object.hasOwn(action, 'inventory_query') || Object.hasOwn(action, 'inventory_cause');
      if (Object.keys(action).length !== (hasInventory ? 4 : 2) || !Object.hasOwn(action, 'reason') || !Object.hasOwn(action, 'matches')
        || !reasons.includes(action.reason) || !Number.isInteger(action.matches) || action.matches < 0 || action.matches > 600) return null;
      if (hasInventory && (action.reason !== 'incomplete-scope' || !Object.hasOwn(action, 'inventory_query')
        || !Object.hasOwn(action, 'inventory_cause') || !['pid', 'state', 'name', 'role', 'modal', 'children', 'child', 'tree'].includes(action.inventory_query)
        || !['missing-node', 'missing-state', 'atspi-query-error', 'query-error', 'pid-mismatch', 'child-bound', 'depth-bound', 'node-bound'].includes(action.inventory_cause))) return null;
      semanticAction = { reason: action.reason, matches: action.matches,
        ...(hasInventory ? { inventory_query: action.inventory_query, inventory_cause: action.inventory_cause } : {}) };
    }
    return { kind: value.kind, source_origin: value.source_origin, ...(hasTool ? { desktop_tool: desktopTool } : {}),
      ...(hasAction ? { semantic_action: semanticAction } : {}) };
  } catch { return null; }
}

async function command(binary, args, env, cwd, { timeout = 8000, input, extraFds = [], ownerRoot } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, args, { env, cwd, stdio: ['pipe', 'pipe', 'ignore', ...extraFds] });
    const owner = ownerRoot || cwd;
    const record = { child, start: null, image: null };
    runningCommands.set(child, owner);
    child.once('spawn', () => {
      try { record.start = processStart(child.pid); record.image = fs.realpathSync('/proc/' + child.pid + '/exe'); } catch {}
    });
    child.once('close', () => runningCommands.delete(child));
    const chunks = []; let size = 0; let settled = false;
    const failure = (message, kind, status = child.exitCode, signal = child.signalCode, errorCode = null) => {
      const scope = commandScope(binary, args);
      const metadata = { ...scope, kind,
        status: Number.isInteger(status) && status >= -4095 && status <= 255 ? status : null,
        signal: typeof signal === 'string' && /^SIG[A-Z0-9]{1,16}$/.test(signal) ? signal : null,
        error_code: typeof errorCode === 'string' && /^E[A-Z0-9_]{1,31}$/.test(errorCode) ? errorCode : null };
      if (scope.category === 'native-helper') metadata.native_exception = nativeFailure(Buffer.concat(chunks).toString('utf8'));
      return Object.assign(new Error(message), { commandFailure: metadata });
    };
    const finish = (error, value) => { if (settled) return; settled = true; clearTimeout(timer); error ? reject(error) : resolve(value); };
    const abort = (message, kind) => {
      unverifiedCommands.add(owner);
      try { interrupt(record); } catch {}
      finish(failure(message, kind));
    };
    const timer = setTimeout(() => abort('Owned command exceeded its deadline; child exit is unverified', 'deadline'), timeout);
    child.stdout.on('data', bytes => {
      size += bytes.length;
      if (size > outputLimit) abort('Owned command exceeded its output bound; child exit is unverified', 'output-bound');
      else chunks.push(bytes);
    });
    child.on('error', error => finish(failure('Required owned command is unavailable', 'spawn-error', child.exitCode, child.signalCode, error.code)));
    child.on('close', (code, signal) => {
      if (code === 73) unverifiedCommands.add(owner);
      finish(code === 0 ? null : failure('Owned command failed; command output suppressed', 'exit', code, signal), Buffer.concat(chunks).toString('utf8'));
    });
    child.stdin.on('error', () => {});
    child.stdin.end(input);
  });
}

async function until(callback, timeout, message) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    const value = await callback();
    if (value) return value;
    await sleep(100);
  }
  fail(message);
}

function processStart(pid) {
  const stat = fs.readFileSync('/proc/' + pid + '/stat', 'utf8');
  const fields = stat.slice(stat.lastIndexOf(')') + 1).trim().split(/\s+/);
  check(fields.length >= 20 && !['Z', 'X'].includes(fields[0]), 'Captured fixture process is not live');
  return fields[19];
}

async function prerequisites(options) {
  check(process.platform === 'linux', 'This driver verifies Linux X11 only; foreign platforms are unverified');
  const env = { PATH: '/usr/local/bin:/usr/bin:/bin', DISPLAY: options.display, LANG: 'C.UTF-8' };
  for (const [binary, args] of [['ffmpeg', ['-version']], ['ffprobe', ['-version']],
    ['xdotool', ['version']], ['xprop', ['-version']], ['git', ['--version']], ['xfce4-terminal', ['--version']]]) {
    try { await command(binary, args, env, repository); }
    catch { fail('Missing or incompatible existing prerequisite: ' + binary); }
  }
  try { await command('/usr/bin/python3', ['-I', '-c', 'import gi; gi.require_version("Atspi", "2.0"); from gi.repository import Atspi; print("available")'], env, '/'); }
  catch { fail('Missing existing prerequisite: Python GI / AT-SPI 2.0'); }
  check(fs.statSync(nativeHelper).isFile(), 'Owned native accessibility helper is missing');
  return { platform: 'Linux X11', existing_tools_only: true, tool_installation: false };
}

function launch(binary, args, env, root, children) {
  const child = spawn(binary, args, { cwd: root, env, detached: true, stdio: 'ignore' });
  const record = { child, start: null, image: null, binary };
  children.push(record);
  child.on('error', () => {});
  return record;
}

async function identity(record) {
  await until(async () => {
    if (closed(record.child)) fail('Owned fixture process exited before readiness');
    try { record.start = processStart(record.child.pid); record.image = fs.realpathSync('/proc/' + record.child.pid + '/exe'); return true; } catch { return false; }
  }, 5000, 'Owned fixture process identity unavailable');
}

function interrupt(record) {
  if (!record || closed(record.child)) return;
  check(record.start && processStart(record.child.pid) === record.start && fs.realpathSync('/proc/' + record.child.pid + '/exe') === record.image,
    'Refusing interruption after captured process identity changed');
  if (record.interruptSent) return;
  record.interruptSent = true;
  check(record.child.kill('SIGINT'), 'Captured child interruption could not be verified');
}

async function reap(record) {
  if (!record || closed(record.child)) return;
  interrupt(record);
  await until(async () => closed(record.child), 3000, 'Captured child is still live; private state retained');
}

function descendantOf(pid, ancestor) {
  const seen = new Set();
  for (let depth = 0; depth < 12 && pid > 1 && !seen.has(pid); depth++) {
    if (pid === ancestor) return true;
    seen.add(pid);
    const raw = fs.readFileSync('/proc/' + pid + '/stat', 'utf8');
    pid = Number(raw.slice(raw.lastIndexOf(')') + 1).trim().split(/\s+/)[1]);
  }
  return false;
}

function descendantLive(record) {
  let start;
  try { start = processStart(record.pid); }
  catch (error) {
    if (error.code === 'ENOENT' || error.message === 'Captured fixture process is not live') return false;
    throw error;
  }
  check(start === record.start && fs.realpathSync('/proc/' + record.pid + '/exe') === record.image,
    'Refusing cleanup after owned terminal child identity changed');
  return true;
}

async function reapDescendant(record, native) {
  const proof = await native('reap-terminal');
  check(proof.status === 'passed' && proof.pid === record.pid && proof.known_exit === true && proof.pidfd_first === true,
    'Terminal descendant exit could not be verified; private state retained');
}

async function terminalFixture(marker) {
  const root = path.resolve(process.env.LIAN_DEMO_ROOT || '');
  const rootFd = fs.openSync(process.env.LIAN_DEMO_ROOT_ANCHOR || '', fs.constants.O_RDONLY | fs.constants.O_DIRECTORY);
  const attributes = fs.fstatSync(rootFd, { bigint: true });
  check(attributes.isDirectory() && String(attributes.dev) === process.env.LIAN_DEMO_ROOT_DEV
    && String(attributes.ino) === process.env.LIAN_DEMO_ROOT_INO && marker === path.join(root, 'reviewed'), 'Invalid original terminal fixture');
  const anchor = '/proc/self/fd/' + rootFd;
  const markerFd = fs.openSync(path.join(anchor, '.lian-demo-owned'), fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
  try {
    const markerAttributes = fs.fstatSync(markerFd);
    check(markerAttributes.isFile() && markerAttributes.size <= 128 && fs.readFileSync(markerFd, 'utf8') === process.env.LIAN_DEMO_RUN_ID, 'Owned terminal marker mismatch');
  } finally { fs.closeSync(markerFd); }
  fs.writeFileSync(path.join(anchor, 'terminal-process.json'), JSON.stringify({ pid: process.pid,
    start: processStart(process.pid), image: fs.realpathSync('/proc/' + process.pid + '/exe') }), { flag: 'wx', mode: 0o600 });
  console.log('LIAN GOLDEN DEMO — SYNTHETIC LOCAL REVIEW\n');
  console.log('No model or external Agent is running.');
  console.log('Jump to terminal is navigation, not permission approval.\n');
  console.log('Press Enter to acknowledge this synthetic review fixture.');
  process.stdin.resume();
  process.stdin.on('end', () => process.exit(0));
  let complete = false;
  process.stdin.on('data', () => {
    if (complete) return;
    complete = true;
    fs.writeFileSync(path.join(anchor, 'reviewed'), 'synthetic review acknowledged\n', { flag: 'wx', mode: 0o600 });
    console.log('\nSynthetic review acknowledged; the report is ready.');
  });
  setTimeout(() => process.exit(0), 120000);
}

function captureRuntimeRoot() {
  const parentRoot = fs.realpathSync(os.tmpdir());
  const flags = fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW;
  const parentFd = fs.openSync(parentRoot, flags);
  let rootFd;
  try {
    const rootName = path.basename(fs.mkdtempSync('/proc/self/fd/' + parentFd + '/lian-golden-'));
    rootFd = fs.openSync('/proc/self/fd/' + parentFd + '/' + rootName, flags);
    fs.fchmodSync(rootFd, 0o700);
    const parent = fs.fstatSync(parentFd, { bigint: true });
    const original = fs.fstatSync(rootFd, { bigint: true });
    check(parent.isDirectory() && original.isDirectory(), 'Original runtime directory FDs are unavailable');
    const root = path.join(parentRoot, rootName);
    return { root, rootFd, parentFd, anchor: '/proc/self/fd/' + rootFd,
      identity: { root, root_name: rootName, parent_root: parentRoot,
        root_dev: String(original.dev), root_ino: String(original.ino),
        parent_dev: String(parent.dev), parent_ino: String(parent.ino) } };
  } catch (error) {
    if (rootFd !== undefined) fs.closeSync(rootFd);
    fs.closeSync(parentFd);
    throw error;
  }
}

async function runAppearance(appearance, options, out, binaries) {
  const runtime = captureRuntimeRoot();
  const root = runtime.root;
  const runId = crypto.randomBytes(8).toString('hex');
  fs.writeFileSync(path.join(runtime.anchor, '.lian-demo-owned'), runId, { flag: 'wx', mode: 0o600 });
  const env = fixtureEnvironment(root, options.display);
  const children = [];
  const descendants = [];
  const controlPath = path.join(runtime.anchor, 'control.json');
  const repo = path.join(root, 'synthetic-auth-review');
  const reviewMarker = path.join(root, 'reviewed');
  const taskId = 'claude-code:golden-' + appearance + '-' + runId;
  const goal = 'Review the auth patch and preserve the ordinary Hook path.';
  const secret = 'Synthetic' + 'Golden' + 'Credential' + String(12345);
  const result = { appearance, synthetic_inputs: true, model_invocations: 0, checks: {}, screenshots: [],
    unverified: ['native reduced-motion', 'automatic trigger-focus restoration', 'screen reader',
      'full UI finishing checklist', 'Windows/Wayland/macOS runtime', 'external hosting'],
    stage: 'runtime-ready-pending', elapsed_seconds: null, press_pending_search_observations: 0, last_press: null };
  let info; let base; let capture; let privacyTimer; let privacyFailure; let movieIdentity;
  let control = { ...runtime.identity, run_id: runId };
  let privacyBusy = false; let allowTerminal = false; let captureStarted; let runError;
  const movie = path.join(out, appearance + '.mp4');
  const saveControl = () => {
    const fd = fs.openSync(controlPath, fs.constants.O_CREAT | fs.constants.O_WRONLY | fs.constants.O_TRUNC | fs.constants.O_NOFOLLOW, 0o600);
    try { fs.writeFileSync(fd, JSON.stringify(control)); } finally { fs.closeSync(fd); }
  };
  const native = async (operation, extra = []) => {
    const input = JSON.stringify(control);
    check(Buffer.byteLength(input) <= 8192, 'Owned control exceeded its bound');
    const raw = await command('/usr/bin/python3', ['-I', nativeHelper, operation, '--control', '-',
      '--root-fd', '3', '--parent-fd', '4', ...extra], env, '/',
    { input, extraFds: [runtime.rootFd, runtime.parentFd], ownerRoot: root });
    try { return JSON.parse(raw); } catch { fail('Owned native result was not bounded JSON'); }
  };
  const api = async (route, body, method = body === undefined ? 'GET' : 'POST') => {
    check(info && !closed(children[0].child) && processStart(children[0].child.pid) === children[0].start
      && fs.realpathSync('/proc/' + children[0].child.pid + '/exe') === children[0].image, 'Owned daemon is no longer live with its captured identity');
    const response = await fetch(base + route, { method, headers: { Authorization: 'Bearer ' + info.token,
      ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }), signal: AbortSignal.timeout(5000) });
    check(response.ok, 'Owned synthetic API request failed; response suppressed');
    const raw = await response.text();
    check(Buffer.byteLength(raw) <= outputLimit, 'Owned synthetic API response exceeded its bound');
    try { return JSON.parse(raw); } catch { fail('Owned synthetic API response was not JSON'); }
  };
  const scan = async () => (await native('scan')).nodes;
  const visible = async (name, role) => (await scan()).some(node => node.visible && node.name === name && (!role || node.role.replace('push button', 'button').replace('menu item', 'menuitem').replace('combo box', 'combobox') === role));
  const press = async (name, role) => {
    const observation = result.last_press = { target: name, role: role || null, phase: 'readiness',
      pending_reason: null, pending_search_observations: 0, inventory_pending_observations: 0 };
    await until(async () => {
      try {
        if (!(await visible(name, role))) {
          observation.pending_reason = 'label-not-visible';
          return false;
        }
        const proof = await native('target-ready', ['--name', name, ...(role ? ['--role', role] : [])]);
        if (proof.status === 'passed' && proof.ready === true && proof.app_pid === control.app_pid) {
          observation.pending_reason = null;
          return true;
        }
        const inventoryPending = proof.reason === 'incomplete-scope'
          && ['pid', 'state', 'name', 'role', 'modal', 'children', 'child'].includes(proof.inventory_query)
          && ['missing-node', 'missing-state', 'atspi-query-error'].includes(proof.inventory_cause);
        check(proof.status === 'pending' && proof.ready === false
          && (['target-unavailable', 'outside-modal-scope', 'owned-app-not-active', 'target-changed'].includes(proof.reason) || inventoryPending),
        'Owned target readiness result is unavailable');
        observation.pending_reason = proof.reason;
        if (inventoryPending) {
          observation.inventory_pending_observations = Math.min(255, observation.inventory_pending_observations + 1);
          observation.last_inventory_pending = { inventory_query: proof.inventory_query, inventory_cause: proof.inventory_cause };
        }
        return false;
      } catch (error) {
        const failure = error instanceof Error ? error.commandFailure : null;
        const tool = failure?.native_exception?.desktop_tool;
        if (failure?.category === 'native-helper' && ['verify-scene', 'target-ready'].includes(failure.operation) && failure.kind === 'exit'
          && failure.status === 1 && failure.signal === null && failure.error_code === null
          && failure.native_exception?.kind === 'probe' && tool?.tool === 'xdotool' && tool.operation === 'search'
          && tool.failure_kind === 'status-or-bound' && tool.return_code === 1 && tool.output_bound === false) {
          result.press_pending_search_observations = Math.min(255, result.press_pending_search_observations + 1);
          observation.pending_search_observations = Math.min(255, observation.pending_search_observations + 1);
          observation.pending_reason = 'visible-window-search-pending';
          return false;
        }
        throw error;
      }
    }, 5000, 'Expected owned native label is unavailable');
    observation.phase = 'action';
    const proof = await native('press', ['--name', name, ...(role ? ['--role', role] : [])]);
    if (Object.hasOwn(proof, 'inventory_refresh_pending_observations')) {
      check(Number.isInteger(proof.inventory_refresh_pending_observations)
        && proof.inventory_refresh_pending_observations >= 0 && proof.inventory_refresh_pending_observations <= 255,
      'Owned pre-dispatch inventory observation is unavailable');
      observation.inventory_refresh_pending_observations = proof.inventory_refresh_pending_observations;
      if (proof.inventory_refresh_pending_observations) {
        const diagnostic = nativeFailure(JSON.stringify({ kind: 'probe', source_origin: 0,
          semantic_action: proof.last_inventory_refresh_pending }));
        check(diagnostic?.semantic_action?.reason === 'incomplete-scope', 'Owned inventory diagnostic is unavailable');
        observation.last_inventory_refresh_pending = diagnostic.semantic_action;
      }
    }
    observation.phase = 'complete';
    return proof;
  };
  const activate = async kind => {
    const id = control[kind + '_window'];
    check(Number(await command('xdotool', ['getwindowpid', String(id)], env, root)) === control[kind + '_pid'], 'Owned window identity changed');
    await command('xdotool', ['windowactivate', '--sync', String(id)], env, root);
    await native('verify-scene');
  };
  const verifyPrivacy = async () => {
    const proof = await native('verify-scene');
    if (!allowTerminal) check(proof.active_owned_pid === control.app_pid, 'Unexpected owned terminal focus during app capture');
    return proof;
  };
  const shot = async label => {
    await verifyPrivacy();
    const file = path.join(out, appearance + '-' + label + '.png');
    check(!fs.existsSync(file), 'Screenshot output already exists');
    const [x, y, width, height] = control.capture_rect;
    await command('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-n', '-f', 'x11grab', '-framerate', '1',
      '-video_size', width + 'x' + height, '-i', options.display + '+' + x + ',' + y,
      '-frames:v', '1', file], env, root);
    result.screenshots.push(path.basename(file));
  };
  const at = async milliseconds => {
    if (privacyFailure) throw privacyFailure;
    const remaining = captureStarted + milliseconds - Date.now();
    if (remaining > 0) await sleep(remaining);
    check(Date.now() - captureStarted < duration * 1000, 'Golden scene exceeded the recording window');
    if (privacyFailure) throw privacyFailure;
  };
  const ensureNoSecretOnScreen = async () => {
    check(!(await scan()).some(node => node.visible && node.name.includes(secret)), 'Synthetic credential is visible in a shareable scene');
  };

  try {
    fs.mkdirSync(repo, { mode: 0o700 });
    await command('git', ['-c', 'init.defaultBranch=demo', 'init', '--quiet', repo], env, root);
    fs.writeFileSync(path.join(repo, 'config.env'), 'API_KEY=' + secret + '\n', { flag: 'wx', mode: 0o600 });
    await command('git', ['-C', repo, 'add', '--', 'config.env'], env, root);
    fs.writeFileSync(path.join(repo, 'config.env'), 'API_KEY=[REDACTED]\nAUTH_REQUIRED=true\n', { mode: 0o600 });
    const transcript = path.join(root, 'owned-transcript.jsonl');
    fs.writeFileSync(transcript, [
      { type: 'user', message: { content: [{ type: 'text', text: goal + '\nSynthetic local input: API_KEY=' + secret }] } },
      { type: 'assistant', message: { content: [{ type: 'text', text: 'Owned synthetic review only. Check the local endpoint, then publish the owned report.' }] } },
    ].map(row => JSON.stringify(row)).join('\n') + '\n', { flag: 'wx', mode: 0o600 });
    const report = path.join(repo, 'review.md');
    fs.writeFileSync(report, '# Synthetic auth review\n\n- Auth is explicit.\n- Hook path remains unchanged.\n- Receipt must redact owned synthetic credentials.\n', { flag: 'wx', mode: 0o600 });

    const daemon = launch(binaries.liand, [], env, root, children);
    await identity(daemon);
    info = await until(async () => {
      check(!closed(daemon.child), 'Owned daemon exited during readiness');
      try {
        const file = path.join(env.LIAN_DATA_DIR, 'daemon.json');
        if (fs.statSync(file).size > 8192) fail('Owned daemon metadata exceeded its bound');
        return JSON.parse(fs.readFileSync(file, 'utf8'));
      } catch { return null; }
    }, 10000, 'Owned daemon metadata did not become ready');
    check(info.pid === daemon.child.pid && info.host === '127.0.0.1' && Number.isInteger(info.port) && info.port > 0 && info.version === '0.1.1', 'Owned daemon metadata identity mismatch');
    base = 'http://127.0.0.1:' + info.port;
    result.checks.real_private_daemon = true;

    const terminal = launch('xfce4-terminal', ['--disable-server', '--hide-menubar', '--hide-toolbar', '--hide-borders',
      '--hide-scrollbar', '--font=Monospace 14', '--title=Lian synthetic review', '--dynamic-title-mode=none',
      '--working-directory=' + repo, '--execute', process.execPath, fileURLToPath(import.meta.url), '--terminal-fixture', reviewMarker],
    { ...env, LIAN_DEMO_ROOT: root, LIAN_DEMO_ROOT_ANCHOR: '/proc/' + process.pid + '/fd/' + runtime.rootFd,
      LIAN_DEMO_ROOT_DEV: runtime.identity.root_dev, LIAN_DEMO_ROOT_INO: runtime.identity.root_ino,
      LIAN_DEMO_RUN_ID: runId }, root, children);
    await identity(terminal);
    control = { ...control, terminal_pid: terminal.child.pid, terminal_start: terminal.start, terminal_executable: terminal.image };
    const terminalChild = await until(async () => {
      try {
        const file = path.join(runtime.anchor, 'terminal-process.json');
        if (fs.statSync(file).size > 2048) return null;
        return JSON.parse(fs.readFileSync(file, 'utf8'));
      } catch { return null; }
    }, 8000, 'Owned terminal child did not report readiness');
    check(Number.isInteger(terminalChild.pid) && terminalChild.pid > 1 && descendantOf(terminalChild.pid, terminal.child.pid)
      && processStart(terminalChild.pid) === terminalChild.start
      && fs.realpathSync('/proc/' + terminalChild.pid + '/exe') === terminalChild.image, 'Owned terminal child identity mismatch');
    descendants.push(terminalChild);
    control.terminal_descendant = terminalChild;
    const app = launch(options.desktop, [], { ...env, LIAN_DAEMON_URL: base, LIAN_DAEMON_TOKEN: info.token }, root, children);
    await identity(app);
    control = { ...control, data_dir: env.LIAN_DATA_DIR, app_pid: app.child.pid, app_start: app.start, app_executable: app.image,
      terminal_pid: terminal.child.pid, terminal_start: terminal.start, terminal_executable: terminal.image,
      daemon_pid: daemon.child.pid, daemon_start: daemon.start, daemon_executable: daemon.image,
      task_id: taskId, goal, receipt_copy_selected: false };
    saveControl();
    const windows = await until(async () => {
      try { return await native('windows'); } catch { return false; }
    }, 12000, 'Owned native windows did not become available');
    control.app_window = windows.app[0][0];
    control.terminal_window = windows.terminal[0][0];
    const screen = (await command('xdotool', ['getdisplaygeometry'], env, root)).trim().split(/\s+/).map(Number);
    const workareaText = await command('xprop', ['-root', '_NET_WORKAREA'], env, root);
    const workareaMatch = workareaText.match(/=\s*(\d+),\s*(\d+),\s*(\d+),\s*(\d+)/);
    const workarea = workareaMatch ? workareaMatch.slice(1).map(Number) : [0, 0, ...screen];
    check(workarea[2] >= 720 && workarea[3] >= 480, 'This display cannot fit the app minimum size without global changes');
    const fits = box => box[0] >= workarea[0] && box[1] >= workarea[1] && box[2] >= 720 && box[3] >= 480
      && box[0] + box[2] <= workarea[0] + workarea[2] && box[1] + box[3] <= workarea[1] + workarea[3];
    let rect = windows.app[0][1];
    if (!fits(rect)) {
      const raw = await command('xdotool', ['getwindowgeometry', '--shell', String(control.app_window)], env, root);
      const geometry = Object.fromEntries(raw.split('\n').map(line => line.split('=')));
      const left = rect[0] - Number(geometry.X), top = rect[1] - Number(geometry.Y);
      const widthExtra = Number(geometry.WIDTH) - rect[2], heightExtra = Number(geometry.HEIGHT) - rect[3];
      check([left, top, widthExtra, heightExtra].every(Number.isFinite), 'Owned native decoration geometry is unavailable');
      check(Number(await command('xdotool', ['getwindowpid', String(control.app_window)], env, root)) === control.app_pid,
        'Owned native window identity changed before fitting');
      await command('xdotool', ['windowsize', String(control.app_window), String(Math.min(workarea[2], 1120) + widthExtra),
        String(Math.min(workarea[3], 740) + heightExtra), 'windowmove', String(control.app_window),
        String(workarea[0] - left), String(workarea[1] - top)], env, root);
      rect = await until(async () => {
        const next = (await native('windows')).app.find(item => item[0] === control.app_window)?.[1];
        return next && fits(next) ? next : null;
      }, 4000, 'Owned native client could not fit this display without global changes');
    }
    check(rect[0] >= 0 && rect[1] >= 0 && rect[0] + rect[2] <= screen[0] && rect[1] + rect[3] <= screen[1],
      'Owned native capture escapes this display');
    control.capture_rect = rect;
    saveControl();
    await command('xdotool', ['windowsize', String(control.terminal_window), String(rect[2]), String(rect[3]),
      'windowmove', String(control.terminal_window), String(rect[0]), String(rect[1])], env, root);
    await activate('app');
    result.startup_pending_registry_observations = 0;
    await until(async () => {
      try { return (await visible('Inbox', 'button')) || (await visible('Skip for now', 'button')); }
      catch (error) {
        const failure = error instanceof Error ? error.commandFailure : null;
        if (failure?.category === 'native-helper' && failure.operation === 'scan' && failure.kind === 'exit'
          && failure.status === 1 && failure.signal === null && failure.error_code === null
          && failure.native_exception?.kind === 'pending-registry') {
          result.startup_pending_registry_observations = Math.min(255, result.startup_pending_registry_observations + 1);
          return false;
        }
        throw error;
      }
    }, 15000, 'Owned native runtime shell did not become ready');
    if (await visible('Skip for now', 'button')) await press('Skip for now', 'button');
    await press('Settings', 'button');
    await press('Appearance', 'combobox');
    await press(appearance === 'light' ? 'Light' : 'Dark');
    await press('Close panel', 'button');
    await press('Inbox', 'button');
    result.checks.appearance_selected_through_real_ui = true;

    const emitted = { id: taskId, source_id: 'claude-code', kind: 'agent.session', title: 'Synthetic auth review',
      status: 'waiting_input', summary: 'Owned local fixture. No model or external Agent is running.', tags: ['synthetic-demo'],
      payload: { transcript_path: transcript, cwd: repo },
      telemetry: { cwd: repo, git_branch: 'demo/auth-review', terminal_hint: { pid: terminal.child.pid, app: 'xfce4-terminal',
        window_id: String(control.terminal_window), cwd: repo } },
      decision: { id: 'golden-decision-' + runId, question: 'Review the auth patch?',
        evidence: 'HTTP authorization needs a human check.\nSynthetic local example; no real credential.',
        options: [], blocking_count: 1, created_at: Date.now() } };
    await api('/v1/tasks/emit', emitted);
    await until(async () => visible('Jump to terminal', 'button'), 8000, 'Owned waiting decision did not appear live');
    await ensureNoSecretOnScreen();
    await verifyPrivacy();
    result.checks.waiting_live = true;
    result.capture = { source: 'owned Linux X11 client/root region, native popups included', rect, duration_seconds: duration,
      encoded_fps: fps, ui_render_fps_claimed: false, global_desktop_preferences_changed: false };
    result.stage = 'recording-waiting';
    check(!fs.existsSync(movie), 'Movie output already exists');
    const [x, y, width, height] = rect;
    capture = launch('ffmpeg', ['-hide_banner', '-loglevel', 'error', '-n', '-f', 'x11grab', '-framerate', String(fps),
      '-video_size', width + 'x' + height, '-i', options.display + '+' + x + ',' + y, '-t', String(duration),
      '-vf', 'scale=iw*2:ih*2:flags=lanczos,pad=ceil(iw/2)*2:ceil(ih/2)*2', '-c:v', 'libx264', '-preset', 'veryfast',
      '-crf', '20', '-pix_fmt', 'yuv420p', '-movflags', '+faststart', movie], env, root, children);
    await identity(capture);
    captureStarted = Date.now();
    privacyTimer = setInterval(async () => {
      if (privacyBusy || privacyFailure) return;
      privacyBusy = true;
      try { await verifyPrivacy(); } catch (error) {
        privacyFailure = error;
        try { interrupt(capture); } catch {}
      } finally { privacyBusy = false; }
    }, 700);
    await at(1000);
    movieIdentity = await until(async () => {
      if (closed(capture.child)) fail('Owned recorder exited before opening its movie');
      try {
        const stat = fs.lstatSync(movie);
        if (!stat.isFile() || stat.isSymbolicLink()) return null;
        const descriptors = fs.readdirSync('/proc/' + capture.child.pid + '/fd');
        for (const descriptor of descriptors) {
          try {
            const held = fs.statSync('/proc/' + capture.child.pid + '/fd/' + descriptor);
            if (held.dev === stat.dev && held.ino === stat.ino) return { dev: stat.dev, ino: stat.ino };
          } catch {}
        }
      } catch {}
      return null;
    }, 3000, 'Owned recorder movie identity could not be verified');
    await shot('waiting');
    await at(2800);
    result.stage = 'jump-to-owned-terminal';
    allowTerminal = true;
    await press('Jump to terminal', 'button');
    result.focus_metadata_pending = 0;
    await until(async () => {
      if (Number(await command('xdotool', ['getactivewindow'], env, root)) !== control.terminal_window) return false;
      result.checks.jump_raised_owned_terminal = true;
      const focused = (await api('/v1/tasks')).find(task => task.id === taskId);
      result.focus_observation = {
        status_preserved: focused?.status === 'waiting_input',
        decision_id_preserved: focused?.decision?.id === emitted.decision.id,
        metadata_present: Boolean(focused?.payload?._meta?.decision_focused_at)
      };
      check(result.focus_observation.status_preserved && result.focus_observation.decision_id_preserved,
        'Jump changed or cleared the blocker');
      if (!result.focus_observation.metadata_present) {
        result.focus_metadata_pending = Math.min(255, result.focus_metadata_pending + 1);
        return false;
      }
      return true;
    }, 3000, 'Jump did not raise the owned terminal and expose focus metadata');
    result.checks.jump_preserved_blocker = true;
    await shot('terminal');
    await at(6100);
    check(!closed(terminal.child) && processStart(control.terminal_pid) === control.terminal_start
      && fs.realpathSync('/proc/' + control.terminal_pid + '/exe') === control.terminal_executable
      && descendants.length === 1 && descendantLive(descendants[0]) && descendantOf(descendants[0].pid, control.terminal_pid),
      'Owned terminal input lifetime was not verified');
    const terminalBefore = await native('verify-scene');
    check(terminalBefore.active_owned_pid === control.terminal_pid && terminalBefore.active_owned_window === control.terminal_window
      && Number(await command('xdotool', ['getwindowpid', String(control.terminal_window)], env, root)) === control.terminal_pid
      && Number(await command('xdotool', ['getactivewindow'], env, root)) === control.terminal_window,
      'Owned terminal is not the current exact input window; Enter refused');
    // A targeted --window key uses XSendEvent; the verified foreground uses XTEST.
    await command('xdotool', ['key', 'Return'], env, root);
    const terminalAfter = await native('verify-scene');
    check(terminalAfter.active_owned_pid === control.terminal_pid && terminalAfter.active_owned_window === control.terminal_window,
      'Owned terminal foreground changed during Enter; input result refused');
    result.terminal_input = { method: 'foreground XTEST', key: 'Return', exact_foreground_before_after: true };
    await until(async () => fs.existsSync(path.join(runtime.anchor, 'reviewed')), 1800, 'Owned terminal did not acknowledge synthetic review');
    const artifact = { id: 'golden-proof-' + runId, task_id: taskId, kind: 'report_md', title: 'Synthetic auth review proof',
      summary: 'Owned review acknowledged. Hook path unchanged; share only the redacted Receipt.', uri: report,
      preview: { markdown: '# Synthetic auth review\n\n- Explicit auth check\n- Ordinary Hook path unchanged\n- Grounded redacted Receipt' }, created_at: Date.now() };
    await api('/v1/tasks/emit', { ...emitted, status: 'succeeded', decision: null, summary: 'Synthetic review acknowledged; local proof ready.', artifacts: [artifact] });
    await activate('app'); allowTerminal = false;
    await press('Delivered', 'button');
    await until(async () => visible(artifact.title), 4000, 'Owned proof did not appear live');
    await ensureNoSecretOnScreen();
    result.checks.real_terminal_acknowledgement = true;
    result.checks.artifact_live = true;
    result.stage = 'delivered-proof';
    await shot('artifact');
    await at(10100);
    await press('Inspect', 'button');
    await press('Hand off', 'button');
    await press('Copy LCP capsule', 'menuitem');
    await until(async () => visible('Packet prepared · process not launched'), 3500, 'Clipboard handoff did not expose its no-launch result');
    await ensureNoSecretOnScreen();
    result.checks.grounded_handoff_no_model_launch = true;
    result.stage = 'grounded-handoff';
    await shot('handoff');
    await at(14100);
    await press('Close', 'button');
    await press('Hand off', 'button');
    await press('Copy redacted receipt', 'menuitem');
    control.receipt_copy_selected = true; saveControl();
    await until(async () => (await scan()).some(node => node.visible && /^(Redacted receipt copy requested|Copied redacted receipt) \(\d+ redactions\)$/.test(node.name)),
      3500, 'Owned Receipt copy feedback did not appear');
    await ensureNoSecretOnScreen();
    result.stage = 'redacted-receipt';
    await shot('receipt');
    result.receipt = await native('receipt');
    result.checks.native_receipt_readback = true;
    result.checks.shareable_synthetic_credential_absent = true;
    await until(async () => closed(capture.child), 8000, 'Owned recorder did not finish');
    clearInterval(privacyTimer); privacyTimer = undefined;
    if (privacyFailure) throw privacyFailure;
    check(capture.child.exitCode === 0 && fs.statSync(movie).size > 0, 'Owned recorder did not produce a complete movie');
    const probe = JSON.parse(await command('ffprobe', ['-v', 'error', '-select_streams', 'v:0', '-show_entries',
      'stream=codec_name,width,height,r_frame_rate,avg_frame_rate,nb_frames:format=duration', '-of', 'json', movie], env, root));
    const stream = probe.streams?.[0];
    const seconds = Number(probe.format?.duration);
    check(stream && stream.r_frame_rate === '60/1' && stream.avg_frame_rate === '60/1' && seconds >= 19.9 && seconds <= 20.2,
      'Movie does not match the approximately 20-second/60fps contract');
    result.movie = { file: path.basename(movie), bytes: fs.statSync(movie).size, sha256: digest(movie),
      duration_seconds: seconds, width: stream.width, height: stream.height, encoded_fps: fps, frames: Number(stream.nb_frames) };
    result.checks.movie_duration_and_encoded_fps = true;
    result.checks.owned_region_stacking_checks = true;
    result.stage = 'completed';
    result.elapsed_seconds = (Date.now() - captureStarted) / 1000;
    return result;
  } catch (error) {
    runError = error instanceof Error ? error : new Error('Owned demo failed');
    result.stage = 'failed-' + result.stage;
    result.error = runError.message;
    if (runError.commandFailure) result.command_failure = runError.commandFailure;
    try {
      if (movieIdentity && fs.existsSync(movie)) {
        const stat = fs.lstatSync(movie);
        if (stat.isFile() && !stat.isSymbolicLink() && stat.dev === movieIdentity.dev && stat.ino === movieIdentity.ino) fs.unlinkSync(movie);
      }
    } catch { result.checks.failed_movie_cleanup = false; }
    throw Object.assign(runError, { demoResult: result });
  } finally {
    try {
      if (privacyTimer) clearInterval(privacyTimer);
      const cleanupErrors = [];
      const pendingCommands = () => [...runningCommands].filter(([, owner]) => owner === root);
      try {
        await until(async () => !privacyBusy && pendingCommands().length === 0, 3000,
          'Owned native helper work is still live or unverified');
      } catch (error) { cleanupErrors.push(error); }
      let terminalExitVerified = descendants.length === 1;
      for (const record of descendants.slice().reverse()) {
        try { await reapDescendant(record, native); }
        catch (error) { terminalExitVerified = false; cleanupErrors.push(error); }
      }
      for (const record of children.slice().reverse()) {
        if (record.binary === 'xfce4-terminal' && !terminalExitVerified) {
          cleanupErrors.push(new Error('Refusing terminal parent interruption while its descendant is unknown; state retained'));
          continue;
        }
        try { await reap(record); } catch (error) { cleanupErrors.push(error); }
      }
      try {
        check(children.every(record => closed(record.child)) && descendants.every(record => !descendantLive(record))
          && pendingCommands().length === 0 && !privacyBusy && !unverifiedCommands.has(root),
          'Owned fixture children or helper exit proofs are still live or unverified');
        check(!children.some(record => record.binary === 'xfce4-terminal') || descendants.length === 1,
          'Owned terminal descendant was not identified; state retained');
      } catch (error) { cleanupErrors.push(error); }
      if (cleanupErrors.length === 0) {
        try {
          result.cleanup = await native('cleanup');
          check(result.cleanup.status === 'passed' && result.cleanup.directory_contents_removed === true
            && result.cleanup.outer_root_removed === false, 'FD-relative runtime cleanup was not verified');
        } catch (error) { cleanupErrors.push(error); }
      }
      if (cleanupErrors.length) {
        let retained = root;
        try { retained = fs.readlinkSync(runtime.anchor); } catch {}
        result.checks.owned_cleanup = false;
        result.cleanup = { status: 'incomplete', retained_private_state: retained, expected_original_root: root,
          root_dev: runtime.identity.root_dev, root_ino: runtime.identity.root_ino, failures: cleanupErrors.length };
        if (!runError) result.stage = 'failed-owned-cleanup';
        result.error = (runError ? runError.message + '; ' : '') + 'Owned cleanup could not finish safely; original private runtime retained at ' + retained;
        for (const record of children) if (!closed(record.child)) record.child.unref();
        for (const [child] of pendingCommands()) {
          child.unref(); child.stdin?.unref?.(); child.stdout?.unref?.();
        }
        throw Object.assign(new Error(result.error, { cause: runError || cleanupErrors[0] }), { demoResult: result });
      }
      result.checks.owned_cleanup = true;
      process.stdout.write('Empty private runtime retained at ' + result.cleanup.retained_empty_root + '\n');
    } finally {
      for (const fd of [runtime.rootFd, runtime.parentFd]) {
        try { fs.closeSync(fd); } catch {}
      }
    }
  }
}

async function main() {
  if (process.argv[2] === '--terminal-fixture') { await terminalFixture(process.argv[3]); return; }
  const options = argumentsFor(process.argv.slice(2));
  if (options.help) { process.stdout.write(help); return; }
  const ready = await prerequisites(options);
  if (options.prerequisites) { process.stdout.write(JSON.stringify(ready) + '\n'); return; }
  const binaries = { liand: fs.realpathSync(path.join(options.binDir, 'liand')), lian: fs.realpathSync(path.join(options.binDir, 'lian')) };
  options.desktop = fs.realpathSync(options.desktop);
  for (const file of [...Object.values(binaries), options.desktop]) check(fs.statSync(file).isFile(), 'Demo executable is not a regular file');
  check(!fs.existsSync(options.out), 'Demo output directory must be new; existing evidence is never overwritten');
  fs.mkdirSync(options.out, { recursive: true, mode: 0o700 });
  const out = fs.realpathSync(options.out);
  const proof = { scope: 'actual Linux native Golden demonstration; local synthetic inputs only',
    release: '0.1.1 / build 2', prerequisites: ready, binaries: Object.fromEntries(Object.entries(binaries).map(([name, file]) =>
      [name, { bytes: fs.statSync(file).size, sha256: digest(file) }])),
    desktop: { bytes: fs.statSync(options.desktop).size, sha256: digest(options.desktop) },
    model_invocations: 0, tool_installation: false, upload: false, appearances: [],
    limits: 'Encoded 60fps is not UI render performance. Images/movies require visual inspection; native reduced-motion, accessibility and foreign platforms are not accepted by this driver.' };
  try {
    for (const appearance of options.appearance === 'both' ? ['light', 'dark'] : [options.appearance]) {
      proof.appearances.push(await runAppearance(appearance, options, out, binaries));
    }
    check(proof.appearances.every(result => result.checks.owned_cleanup === true), 'Owned fixture cleanup was not verified');
    proof.status = 'passed-automated-checks';
  } catch (error) {
    if (error.demoResult) proof.appearances.push(error.demoResult);
    proof.status = 'failed';
    throw error;
  } finally {
    fs.writeFileSync(path.join(out, 'verification.json'), JSON.stringify(proof, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
    process.stdout.write('Golden demo ' + proof.status + '; evidence=' + out + '\n');
  }
}

main().catch(error => { process.stderr.write((error instanceof Error ? error.message : 'Owned Golden demo failed') + '\n'); process.exitCode = 1; });

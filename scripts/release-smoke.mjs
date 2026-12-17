#!/usr/bin/env node
// Verify an actual combined archive in private temporary state; never install or publish.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createSmokeRoot } from './smoke-root.mjs';
import { parseTag } from './release-version.mjs';
import { annotation, redact, summary } from './ci-utils.mjs';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const args = process.argv.slice(2);
const option = (name) => {
  const index = args.indexOf(name);
  return index < 0 ? undefined : args[index + 1];
};
const tag = option('--tag') ?? process.env.RELEASE_TAG;
const target = option('--target');
const archiveArg = option('--archive');
const { version } = parseTag(tag);
assert.ok([
  'x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu',
  'x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc',
  'x86_64-apple-darwin', 'aarch64-apple-darwin',
].includes(target), 'Pass a supported Rust --target.');
assert.ok(archiveArg, 'Pass --archive pointing to the assembled combined archive.');
const archive = path.resolve(archiveArg);
const windows = target.includes('-windows-');
const headless = args.includes('--headless');
const basename = `${headless ? 'lian-headless' : 'lian'}-${tag}-${target}`;
assert.equal(path.basename(archive), `${basename}.${windows ? 'zip' : 'tar.gz'}`, 'Archive filename must match tag and target.');
const expectedHash = fs.readFileSync(`${archive}.sha256`, 'utf8').trim();
assert.match(expectedHash, /^[a-f0-9]{64}$/, 'Archive sidecar must contain one SHA-256 digest.');
assert.equal(createHash('sha256').update(fs.readFileSync(archive)).digest('hex'), expectedHash, 'Combined archive checksum mismatch.');

const children = new Set();
function run(executable, argv, timeout = 180000) {
  return new Promise((resolve, reject) => {
    const child = spawn(executable, argv, { stdio: ['ignore', 'pipe', 'pipe'] });
    children.add(child);
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    let stdout = '', stderr = '';
    child.stdout.on('data', (chunk) => { stdout = (stdout + chunk).slice(-1048576); });
    child.stderr.on('data', (chunk) => { stderr = (stderr + chunk).slice(-65536); });
    const timer = setTimeout(() => {
      child.unref(); child.stdout.unref(); child.stderr.unref();
      reject(new Error(`${path.basename(executable)} exit is unverified after ${timeout}ms; retain archive and runtime assets.`));
    }, timeout);
    child.on('error', (error) => { clearTimeout(timer); reject(error); });
    child.on('close', (code) => {
      children.delete(child); clearTimeout(timer);
      if (code !== 0) reject(new Error(`${path.basename(executable)} failed (exit=${code}): ${redact(stderr || stdout)}`));
      else { if (stdout) process.stdout.write(redact(stdout)); resolve(stdout); }
    });
  });
}
// Match setup-python's native command spelling, without a force-killing version probe.
const python = process.platform === 'win32' ? 'python' : 'python3';
await run(python, ['-c', 'import sys, tarfile; sys.exit(0 if sys.version_info >= (3, 12) and hasattr(tarfile, "data_filter") else 1)'], 10000);
const fixture = createSmokeRoot('lian-archive-smoke-');
const directory = fixture.path;
const scripts = path.dirname(fileURLToPath(import.meta.url));
let accepted = false;
let runtimeAttempted = false;
let runtimeProven = false;
let stage = 'extract';
let failure;
try {
  await run(python, [path.join(scripts, 'extract-archive.py'), archive, directory, basename]);
  const payload = path.join(directory, basename);
  stage = 'inventory';
  await run(process.execPath, [path.join(scripts, 'assemble-release.mjs'), headless ? 'validate-headless' : 'validate-combined', '--tag', tag, '--target', target, '--dir', payload]);
  const targetOs = windows ? 'win32' : target.includes('-apple-') ? 'darwin' : 'linux';
  const targetArch = target.startsWith('aarch64-') ? 'arm64' : 'x64';
  const hostMatches = process.platform === targetOs && process.arch === targetArch;
  const launchDesktop = args.includes('--launch-desktop');
  const launchTui = args.includes('--launch-tui');
  if (args.includes('--inventory-only') || !hostMatches) {
    assert.ok(!launchDesktop && !launchTui, 'Native launch flags require a matching runtime host.');
    console.log(`SKIP runtime smoke: ${args.includes('--inventory-only') ? 'explicit inventory-only' : `host ${process.platform}/${process.arch} does not match ${target}`}.`);
  } else {
    stage = 'runtime';
    assert.ok(!headless || (!launchDesktop && !launchTui), 'Headless archives omit native UI bundles.');
    const cli = path.join(payload, windows ? 'lian.exe' : 'lian');
    const cliVersion = (await run(cli, ['--version'], 10000)).trim().split(/\s+/);
    assert.equal(cliVersion[0], 'lian', 'Unexpected CLI identity.');
    assert.equal(cliVersion[1], version, 'CLI binary version must match archive metadata.');
    // Use the archive's exact binaries while retaining the launch smoke's missing-app checks.
    // It installs the complete archived desktop/TUI resources into its own isolated data dir.
    const bin = path.join(directory, 'bin');
    fs.mkdirSync(bin);
    for (const name of ['lian', 'liand']) {
      const filename = name + (windows ? '.exe' : '');
      const source = path.join(payload, filename);
      const destination = path.join(bin, filename);
      fs.copyFileSync(source, destination);
      if (!windows) fs.chmodSync(destination, fs.statSync(source).mode & 0o777);
    }
    const resultFile = path.join(directory, 'launch-result.json');
    const launcherArgs = [path.join(scripts, 'launch-smoke.mjs'), '--bin-dir', bin,
      '--version', version, '--result-file', resultFile];
    if (!headless) launcherArgs.push('--desktop-dir', path.join(payload, 'desktop'),
      '--tui-dir', path.join(payload, 'tui'), '--web-dir', path.join(payload, 'web'));
    if (launchDesktop) launcherArgs.push('--launch-desktop');
    if (launchTui) launcherArgs.push('--launch-tui');
    runtimeAttempted = true;
    await run(process.execPath, launcherArgs);
    const result = JSON.parse(fs.readFileSync(resultFile, 'utf8'));
    assert.ok(result.accepted === true && result.process_cleanup_proven === true,
      'Archive disposal requires explicit native runtime cleanup proof.');
    runtimeProven = true;
    console.log(`Runtime smoke passed for the actual ${tag} ${headless ? 'headless' : 'combined'} archive (${target}).`);
  }
  accepted = true;
} catch (error) {
  failure = new Error(redact(error?.message ?? error));
  annotation(`archive.${stage}`, failure.message);
  summary(`archive.${stage}`, 'failed', failure.message);
} finally {
  const proven = children.size === 0 && (!runtimeAttempted || runtimeProven);
  try {
    if (accepted && proven) fixture.dispose(python);
    else console.error(`Retained archive fixture (process_cleanup_proven=${proven}): ${directory}`);
  } catch (error) {
    annotation('archive.root-cleanup', error?.message ?? error);
    failure ??= new Error('Archive fixture disposal is unverified; original outer root retained.');
  } finally { fixture.close(); }
  summary('archive.cleanup', failure ? 'failed' : 'passed', `process_cleanup_proven=${proven}`);
  for (const child of children) { child.unref(); child.stdout.unref(); child.stderr.unref(); }
}
if (failure) throw failure;

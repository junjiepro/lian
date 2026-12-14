#!/usr/bin/env node
// Verify an actual combined archive in private temporary state; never install or publish.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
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
assert.ok(tag && /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/.test(tag), 'Pass a semantic --tag.');
assert.ok([
  'x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu',
  'x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc',
  'x86_64-apple-darwin', 'aarch64-apple-darwin',
].includes(target), 'Pass a supported Rust --target.');
assert.ok(archiveArg, 'Pass --archive pointing to the assembled combined archive.');
const archive = path.resolve(archiveArg);
const windows = target.includes('-windows-');
const basename = `lian-${tag}-${target}`;
assert.equal(path.basename(archive), `${basename}.${windows ? 'zip' : 'tar.gz'}`, 'Archive filename must match tag and target.');
const expectedHash = fs.readFileSync(`${archive}.sha256`, 'utf8').trim();
assert.match(expectedHash, /^[a-f0-9]{64}$/, 'Archive sidecar must contain one SHA-256 digest.');
assert.equal(createHash('sha256').update(fs.readFileSync(archive)).digest('hex'), expectedHash, 'Combined archive checksum mismatch.');

function run(executable, argv, timeout = 180000) {
  const result = spawnSync(executable, argv, { encoding: 'utf8', timeout, maxBuffer: 16 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const diagnostic = (result.stderr || result.stdout)
      .replace(/(?:bootstrap|token)=[^&\s]+/gi, 'token=[REDACTED]')
      .replace(/Bearer\s+\S+/gi, 'Bearer [REDACTED]');
    throw new Error(`${path.basename(executable)} failed: ${diagnostic}`);
  }
  if (result.stdout) process.stdout.write(result.stdout);
  return result.stdout;
}
const python = ['python3', 'python'].find((command) => {
  const result = spawnSync(command, ['-c', 'import sys, tarfile; sys.exit(0 if sys.version_info >= (3, 12) and hasattr(tarfile, "data_filter") else 1)'], { timeout: 10000, stdio: 'ignore' });
  return !result.error && result.status === 0;
});
assert.ok(python, 'Archive smoke needs Python >=3.12 with tarfile.data_filter.');
const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'lian-archive-smoke-'));
const scripts = path.dirname(fileURLToPath(import.meta.url));
try {
  // Validate all names before extraction; tar's data filter also rejects escaping links/special files.
  run(python, ['-c', `
import pathlib, stat, sys, tarfile, zipfile
archive, destination, root = sys.argv[1:]
def check_name(name):
    name = name.replace('\\\\', '/')
    parts = name.split('/')
    if name.startswith('/') or '..' in parts or any(':' in part for part in parts):
        raise ValueError('Unsafe archive member path')
    if name != root and not name.startswith(root + '/'):
        raise ValueError('Archive member is outside the expected root')
if archive.endswith('.zip'):
    with zipfile.ZipFile(archive) as bundle:
        for member in bundle.infolist():
            check_name(member.filename)
            kind = stat.S_IFMT(member.external_attr >> 16)
            if kind not in (0, stat.S_IFREG, stat.S_IFDIR):
                raise ValueError('ZIP contains a link or special file')
        bundle.extractall(destination)
else:
    with tarfile.open(archive, 'r:gz') as bundle:
        for member in bundle.getmembers():
            check_name(member.name)
        bundle.extractall(destination, filter='data')
print('Combined archive checksum and safe extraction passed.')
`, archive, directory, basename]);
  const stage = path.join(directory, basename);
  run(process.execPath, [path.join(scripts, 'assemble-release.mjs'), 'validate-combined', '--tag', tag, '--target', target, '--dir', stage]);
  const targetOs = windows ? 'win32' : target.includes('-apple-') ? 'darwin' : 'linux';
  const targetArch = target.startsWith('aarch64-') ? 'arm64' : 'x64';
  const hostMatches = process.platform === targetOs && process.arch === targetArch;
  const launchDesktop = args.includes('--launch-desktop');
  const launchTui = args.includes('--launch-tui');
  if (args.includes('--inventory-only') || !hostMatches) {
    assert.ok(!launchDesktop && !launchTui, 'Native launch flags require a matching runtime host.');
    console.log(`SKIP runtime smoke: ${args.includes('--inventory-only') ? 'explicit inventory-only' : `host ${process.platform}/${process.arch} does not match ${target}`}.`);
  } else {
    const cli = path.join(stage, windows ? 'lian.exe' : 'lian');
    const version = run(cli, ['--version'], 10000).trim().split(/\s+/);
    assert.equal(version[0], 'lian', 'Unexpected CLI identity.');
    assert.equal(version[1], tag.slice(1), 'CLI binary version must match archive metadata.');
    // Use the archive's exact binaries while retaining the launch smoke's missing-app checks.
    // It installs the complete archived desktop/TUI resources into its own isolated data dir.
    const bin = path.join(directory, 'bin');
    fs.mkdirSync(bin);
    for (const name of ['lian', 'liand']) {
      const filename = name + (windows ? '.exe' : '');
      const source = path.join(stage, filename);
      const destination = path.join(bin, filename);
      fs.copyFileSync(source, destination);
      if (!windows) fs.chmodSync(destination, fs.statSync(source).mode & 0o777);
    }
    const launcherArgs = [path.join(scripts, 'launch-smoke.mjs'), '--bin-dir', bin,
      '--desktop-dir', path.join(stage, 'desktop'), '--tui-dir', path.join(stage, 'tui'),
      '--web-dir', path.join(stage, 'web'), '--version', tag.slice(1)];
    if (launchDesktop) launcherArgs.push('--launch-desktop');
    if (launchTui) launcherArgs.push('--launch-tui');
    run(process.execPath, launcherArgs);
    console.log(`Runtime smoke passed for the actual ${tag} combined archive (${target}).`);
  }
} finally {
  fs.rmSync(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}

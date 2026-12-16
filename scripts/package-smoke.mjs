#!/usr/bin/env node
// Synthetic archive bytes exercise manifest wiring only, never foreign/runtime acceptance.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const root = path.resolve(process.argv[2] || '.');
const script = path.join(root, 'scripts/assemble-release.mjs');
const version = `${JSON.parse(fs.readFileSync(path.join(root, 'packaging/scoop/lian.json'), 'utf8')).version}-rc.1`;
const tag = `v${version}`;
const repo = 'fixture-owner/lian';
const targets = [
  'x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu',
  'x86_64-apple-darwin', 'aarch64-apple-darwin',
  'x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc',
];
const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'lian-package-smoke-'));
const archives = path.join(temporary, 'archives');
fs.mkdirSync(archives);
const filename = target => `lian-headless-${tag}-${target}.${target.includes('windows') ? 'zip' : 'tar.gz'}`;
const hash = text => createHash('sha256').update(text).digest('hex');
const digests = new Map();
let calls = 0;
function invoke(extra = [], expected = true, output = path.join(temporary, `out-${calls++}`), overrides = {}) {
  const args = ['render-packages', '--root', root, '--tag', overrides.tag || tag, '--dir', archives,
    '--repo', overrides.repo || repo, '--out', output, ...extra];
  const result = spawnSync(process.execPath, [script, ...args], { encoding: 'utf8', timeout: 30_000, maxBuffer: 256 * 1024 });
  if (result.error) throw result.error;
  if (expected) assert.equal(result.status, 0, result.stderr || result.stdout);
  else {
    assert.notEqual(result.status, 0, 'Invalid fixture unexpectedly rendered');
    if (overrides.existingFiles) assert.deepEqual(fs.readdirSync(output).sort(), overrides.existingFiles, 'Failed preflight wrote sibling package outputs');
    else assert.equal(fs.existsSync(output), false, 'Failed validation wrote package output');
  }
  return output;
}
try {
  for (const target of targets) {
    const bytes = `Synthetic manifest-wiring fixture, NOT an archive or foreign binary: ${target}\n`;
    const archive = path.join(archives, filename(target));
    digests.set(target, hash(bytes));
    fs.writeFileSync(archive, bytes, { flag: 'wx' });
    fs.writeFileSync(`${archive}.sha256`, `${hash(bytes)}\n`, { flag: 'wx' });
  }
  const output = invoke();
  assert.deepEqual(fs.readdirSync(output).sort(), [
    '.SRCINFO', 'PKGBUILD', 'junjiepro.Lian.installer.yaml', 'junjiepro.Lian.locale.en-US.yaml',
    'junjiepro.Lian.version.yaml', 'lian.json', 'lian.rb',
  ]);
  const read = name => fs.readFileSync(path.join(output, name), 'utf8');
  for (const name of fs.readdirSync(output)) assert.equal(read(name).includes('RELEASE_SHA256_'), false);
  const scoop = JSON.parse(read('lian.json'));
  assert.equal(scoop.version, version);
  assert.equal(scoop.notes, undefined);
  assert.match(scoop.post_install, /\.lian-manager.*scoop/);
  for (const [arch, target] of [['64bit', targets[4]], ['arm64', targets[5]]]) {
    assert.equal(scoop.architecture[arch].hash, digests.get(target));
    assert.equal(scoop.architecture[arch].url, `https://github.com/${repo}/releases/download/${tag}/${filename(target)}`);
    assert.equal(scoop.architecture[arch].extract_dir, filename(target).slice(0, -4));
  }
  for (const target of targets.slice(0, 4)) assert.ok(read('lian.rb').includes(digests.get(target)));
  assert.match(read('lian.rb'), /\.lian-manager.*homebrew/);
  const installer = read('junjiepro.Lian.installer.yaml');
  assert.equal((installer.match(/^  - Architecture:/gm) || []).length, 2);
  for (const target of targets.slice(4)) {
    assert.ok(installer.includes(digests.get(target)));
    assert.ok(installer.includes(`lian-headless-${tag}-${target}\\lian.exe`));
    assert.ok(installer.includes(`lian-headless-${tag}-${target}\\liand.exe`));
  }
  assert.ok(read('junjiepro.Lian.version.yaml').includes(`PackageVersion: "${version}"`));
  assert.ok(read('junjiepro.Lian.locale.en-US.yaml').includes(`/blob/${tag}/LICENSE`));
  assert.ok(read('PKGBUILD').includes(`pkgver=${version.replaceAll('-', '_')}`));
  assert.match(read('PKGBUILD'), /printf 'aur\\n'.*\.lian-manager/);
  for (const target of targets.slice(0, 2)) {
    assert.ok(read('.SRCINFO').includes(digests.get(target)));
    assert.ok(read('.SRCINFO').includes(`https://github.com/${repo}/releases/download/${tag}/${filename(target)}`));
  }
  assert.ok(read('.SRCINFO').includes(`\tpkgver = ${version.replaceAll('-', '_')}`));
  invoke([], true, output); // Exact rerender is idempotent; prior files are not overwritten.
  const dangling = path.join(temporary, 'dangling-output');
  fs.mkdirSync(dangling);
  const link = path.join(dangling, 'lian.json');
  const missing = path.join(dangling, 'missing.json');
  fs.symlinkSync(missing, link, 'file');
  const inode = fs.lstatSync(link).ino;
  invoke(['--manager', 'homebrew,scoop'], false, dangling, { existingFiles: ['lian.json'] });
  assert.equal(fs.lstatSync(link).isSymbolicLink(), true);
  assert.equal(fs.lstatSync(link).ino, inode);
  assert.equal(fs.readlinkSync(link), missing);
  assert.equal(fs.existsSync(missing), false);
  assert.equal(fs.existsSync(path.join(dangling, 'lian.rb')), false);
  const single = invoke(['--manager', 'aur,homebrew', '--target', targets[0]]);
  assert.deepEqual(fs.readdirSync(single).sort(), ['.SRCINFO', 'PKGBUILD', 'lian.rb']);
  for (const name of fs.readdirSync(single)) {
    const body = fs.readFileSync(path.join(single, name), 'utf8');
    assert.equal(body.includes('aarch64'), false);
    assert.equal(body.includes('on_macos'), false);
  }
  invoke(['--manager', 'unknown'], false);
  invoke(['--manager', 'aur,aur'], false);
  invoke(['--manager', 'scoop', '--target', targets[0]], false);
  invoke(['--manager', 'aur', '--target', `${targets[0]},${targets[0]}`], false);
  invoke(['--manager', 'aur', '--manager', 'scoop'], false);
  invoke(['--unexpected', 'true'], false);
  invoke([], false, undefined, { repo: '../escape' });
  invoke([], false, undefined, { tag: 'v01.1.0' });
  const archive = path.join(archives, filename(targets[0]));
  const sidecar = `${archive}.sha256`;
  const original = fs.readFileSync(sidecar, 'utf8');
  fs.unlinkSync(sidecar);
  invoke(['--manager', 'aur', '--target', targets[0]], false);
  assert.equal(fs.existsSync(sidecar), false, 'Renderer repaired a missing checksum');
  fs.writeFileSync(sidecar, `${'0'.repeat(64)}\n`, { flag: 'wx' });
  invoke(['--manager', 'aur', '--target', targets[0]], false);
  assert.equal(fs.readFileSync(sidecar, 'utf8'), `${'0'.repeat(64)}\n`, 'Renderer repaired a wrong checksum');
  fs.writeFileSync(sidecar, `${original.trim()}  ${path.basename(archive)}\n`);
  invoke(['--manager', 'aur', '--target', targets[0]], false);
  fs.writeFileSync(sidecar, original);
  fs.writeFileSync(archive, '');
  invoke(['--manager', 'aur', '--target', targets[0]], false);

  const metadata = path.join(temporary, 'metadata');
  fs.mkdirSync(path.join(metadata, 'app'), { recursive: true });
  fs.mkdirSync(path.join(metadata, 'crates/lian-cli'), { recursive: true });
  fs.writeFileSync(path.join(metadata, 'app/nsh.json'), '{"version":"0.1.1","build":2}\n');
  fs.writeFileSync(path.join(metadata, 'Cargo.toml'), '[workspace.package]\nversion = "0.1.1"\n');
  fs.writeFileSync(path.join(metadata, 'crates/lian-cli/Cargo.toml'), '[dependencies]\nlian-core = { path = "../lian-core", version = "0.1.1" }\n');
  const prepare = spawnSync(process.execPath, [script, 'prepare', '--root', metadata, '--tag', 'v0.1.2'],
    { encoding: 'utf8', timeout: 30_000, maxBuffer: 256 * 1024 });
  assert.equal(prepare.status, 0, prepare.stderr);
  assert.equal(JSON.parse(fs.readFileSync(path.join(metadata, 'app/nsh.json'), 'utf8')).version, '0.1.2');
  assert.match(fs.readFileSync(path.join(metadata, 'Cargo.toml'), 'utf8'), /version = "0\.1\.2"/);
  assert.match(fs.readFileSync(path.join(metadata, 'crates/lian-cli/Cargo.toml'), 'utf8'), /lian-core = .*version = "0\.1\.2"/);
  console.log('PASS: synthetic six-target manifest wiring, three Winget files, AUR .SRCINFO, host-only selection, strict failures/no checksum repair, dangling-symlink preflight without sibling writes, idempotent output and future-tag dependency metadata.');
  console.log('Scope: fixture hashes/manifest syntax only; no real archive/runtime/native/registry acceptance or publication.');
} finally {
  if (fs.realpathSync(temporary) === temporary && path.basename(temporary).startsWith('lian-package-smoke-')) {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
}

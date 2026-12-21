#!/usr/bin/env node
// Synthetic archive bytes exercise manifest wiring only, never foreign/runtime acceptance.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { createSmokeRoot } from './smoke-root.mjs';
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
const fixture = createSmokeRoot('lian-package-smoke-');
const temporary = fixture.path;
let accepted = false;
const archives = path.join(temporary, 'archives');
fs.mkdirSync(archives);
const filename = target => `lian-headless-${tag}-${target}.${target.includes('windows') ? 'zip' : 'tar.gz'}`;
const hash = text => createHash('sha256').update(text).digest('hex');
const digests = new Map();
let calls = 0;
function invoke(extra = [], expected = true, output = path.join(temporary, `out-${calls++}`), overrides = {}) {
  const args = ['render-packages', '--root', root, '--tag', overrides.tag || tag, '--dir', archives,
    '--repo', overrides.repo || repo, '--out', output, ...extra];
  const result = spawnSync(process.execPath, [script, ...args], { encoding: 'utf8', maxBuffer: 256 * 1024 });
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
  fs.writeFileSync(path.join(metadata, 'Cargo.lock'), 'version = 4\n' +
    ['lian-core', 'liand', 'lian-cli', 'unrelated-dependency'].map(name => `\n[[package]]\nname = "${name}"\nversion = "0.1.1"\n`).join(''));
  const prepare = spawnSync(process.execPath, [script, 'prepare', '--root', metadata, '--tag', 'v0.1.2'],
    { encoding: 'utf8', maxBuffer: 256 * 1024 });
  assert.equal(prepare.status, 0, prepare.stderr);
  assert.equal(JSON.parse(fs.readFileSync(path.join(metadata, 'app/nsh.json'), 'utf8')).version, '0.1.2');
  const lock = fs.readFileSync(path.join(metadata, 'Cargo.lock'), 'utf8');
  for (const name of ['lian-core', 'liand', 'lian-cli']) assert.ok(lock.includes(`name = "${name}"\nversion = "0.1.2"`));
  assert.ok(lock.includes('name = "unrelated-dependency"\nversion = "0.1.1"'), 'Preparation changed an unrelated locked dependency');
  assert.equal(JSON.parse(fs.readFileSync(path.join(metadata, 'app/nsh.json'), 'utf8')).build, 2, 'Preparation must retain the source-controlled app build number');
  assert.match(fs.readFileSync(path.join(metadata, 'Cargo.toml'), 'utf8'), /version = "0\.1\.2"/);
  assert.match(fs.readFileSync(path.join(metadata, 'crates/lian-cli/Cargo.toml'), 'utf8'), /lian-core = .*version = "0\.1\.2"/);
  // Producer/publisher integrity only: these bytes intentionally are not real archives.
  const incoming = path.join(temporary, 'incoming');
  fs.mkdirSync(incoming);
  const names = targets.flatMap((target) => {
    const extension = target.includes('windows') ? 'zip' : 'tar.gz';
    const platform = target.replace('-unknown-linux-gnu', '').replace('-apple-darwin', '').replace('-pc-windows-msvc', '');
    const native = `${target.includes('windows') ? 'windows' : target.includes('apple') ? 'macos' : 'linux'}-${platform}`;
    return [`lian-${tag}-${target}.${extension}`, `lian-headless-${tag}-${target}.${extension}`, `Lian-${version}-${native}.${extension}`];
  });
  names.push('Lian.apk', `Lian-${tag}-ios-unsigned.zip`);
  for (const name of names) {
    const bytes = `Synthetic producer bytes, NOT runtime acceptance: ${name}\n`;
    fs.writeFileSync(path.join(incoming, name), bytes, { flag: 'wx' });
    fs.writeFileSync(path.join(incoming, `${name}.sha256`), `${hash(bytes)}\n`, { flag: 'wx' });
  }
  const publisherEnv = { ...process.env, SIGNING_KEY_B64: '', EXPECTED_SIGNING_PUBKEY: '' };
  delete publisherEnv.REQUIRE_SIGNING;
  const unsignedCheck = spawnSync(process.execPath, [script, 'validate-signing', '--root', root, '--tag', tag],
    { env: publisherEnv, encoding: 'utf8', maxBuffer: 256 * 1024 });
  assert.equal(unsignedCheck.status, 0, unsignedCheck.stderr || 'Unsigned release assembly was rejected by default');
  const strictCheck = spawnSync(process.execPath, [script, 'validate-signing', '--root', root, '--tag', tag],
    { env: { ...publisherEnv, REQUIRE_SIGNING: 'true' }, encoding: 'utf8', maxBuffer: 256 * 1024 });
  assert.notEqual(strictCheck.status, 0, 'REQUIRE_SIGNING=true accepted a missing signing key');
  let publications = 0;
  function publish(expected = true, out = path.join(temporary, `publish-${publications++}`)) {
    const result = spawnSync(process.execPath, [script, 'publish-files', '--root', root, '--tag', tag,
      '--repo', repo, '--artifacts', incoming, '--out', out], { env: publisherEnv, encoding: 'utf8', maxBuffer: 256 * 1024 });
    if (result.error) throw result.error;
    assert.equal(result.status === 0, expected, result.stderr || 'Publisher result mismatch');
    if (!expected && !fs.existsSync(out)) return out;
    return out;
  }
  const producerSidecar = path.join(incoming, `${names[0]}.sha256`);
  const producerDigest = fs.readFileSync(producerSidecar, 'utf8');
  fs.unlinkSync(producerSidecar);
  const missingOut = publish(false);
  assert.equal(fs.existsSync(missingOut), false, 'Missing checksum wrote publication output');
  assert.equal(fs.existsSync(producerSidecar), false, 'Publisher repaired a missing producer sidecar');
  fs.writeFileSync(producerSidecar, `${'0'.repeat(64)}\n`, { flag: 'wx' });
  const corruptOut = publish(false);
  assert.equal(fs.existsSync(corruptOut), false, 'Corrupt checksum wrote publication output');
  assert.equal(fs.readFileSync(producerSidecar, 'utf8'), `${'0'.repeat(64)}\n`);
  fs.writeFileSync(producerSidecar, producerDigest);
  const duplicate = path.join(incoming, 'duplicate');
  fs.mkdirSync(duplicate);
  for (const suffix of ['', '.sha256']) fs.copyFileSync(path.join(incoming, `${names[0]}${suffix}`), path.join(duplicate, `${names[0]}${suffix}`), fs.constants.COPYFILE_EXCL);
  const duplicateOut = publish(false);
  assert.equal(fs.existsSync(duplicateOut), false, 'Duplicate producer asset wrote publication output');
  fs.renameSync(duplicate, path.join(temporary, 'duplicate-evidence'));
  const requiredArchive = path.join(incoming, names[2]);
  fs.renameSync(requiredArchive, `${requiredArchive}.retained`);
  const incompleteOut = publish(false);
  assert.equal(fs.existsSync(incompleteOut), false, 'Incomplete producer inventory wrote publication output');
  fs.renameSync(`${requiredArchive}.retained`, requiredArchive);
  const published = publish();
  for (const name of names) assert.equal(fs.readFileSync(path.join(published, `${name}.sha256`), 'utf8'), fs.readFileSync(path.join(incoming, `${name}.sha256`), 'utf8'));
  const feed = JSON.parse(fs.readFileSync(path.join(published, 'daemon-manifest.json'), 'utf8'));
  assert.equal(Object.keys(feed.targets).length, 6);
  assert.equal(fs.readFileSync(path.join(published, 'daemon-latest.json'), 'utf8'), fs.readFileSync(path.join(published, 'daemon-manifest.json'), 'utf8'));
  assert.equal(fs.existsSync(path.join(published, 'daemon-manifest.json.sig')), false, 'Unsigned publication wrote a signature');
  assert.equal(fs.existsSync(path.join(published, 'daemon-latest.json.sig')), false, 'Unsigned publication wrote a legacy signature');
  for (const target of targets) assert.ok(feed.targets[target].url.includes(`/lian-${tag}-${target}.`), 'Legacy feed changed to a headless URL');
  const occupied = path.join(temporary, 'occupied-publication');
  fs.mkdirSync(occupied);
  fs.writeFileSync(path.join(occupied, 'keep.txt'), 'Unowned output fixture\n', { flag: 'wx' });
  publish(false, occupied);
  assert.deepEqual(fs.readdirSync(occupied), ['keep.txt']);
  assert.equal(fs.readFileSync(path.join(occupied, 'keep.txt'), 'utf8'), 'Unowned output fixture\n');
  console.log('PASS: synthetic six-target manifests, future-tag lock metadata, strict producer/publisher sidecars, unchanged legacy feed URLs and output preflight without repair/overwrite.');
  console.log('Scope: fixture hashes/manifest syntax only; no real archive/runtime/native/registry acceptance or publication.');
  accepted = true;
} finally {
  try {
    if (accepted) fixture.dispose(process.platform === 'win32' ? 'python' : 'python3');
    else console.error(`Retained failed package-wiring fixture: ${temporary}`);
  } finally { fixture.close(); }
}

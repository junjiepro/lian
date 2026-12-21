#!/usr/bin/env node
// Release-only metadata edits and archive assembly. No downloads or publishing.
import { spawnSync } from 'node:child_process';
import { createHash, createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { parseTag } from './release-version.mjs';
import { createSmokeRoot } from './smoke-root.mjs';
import { fileURLToPath } from 'node:url';

const targets = {
  'x86_64-unknown-linux-gnu': 'linux-x86_64',
  'aarch64-unknown-linux-gnu': 'linux-aarch64',
  'x86_64-pc-windows-msvc': 'windows-x86_64',
  'aarch64-pc-windows-msvc': 'windows-aarch64',
  'x86_64-apple-darwin': 'macos-x86_64',
  'aarch64-apple-darwin': 'macos-aarch64',
};
const [command, ...args] = process.argv.slice(2);
const options = {};
for (let i = 0; i < args.length; i += 2) {
  if (!args[i].startsWith('--') || !args[i + 1] || args[i + 1].startsWith('--')) {
    throw new Error('Expected --option value pairs.');
  }
  const name = args[i].slice(2);
  if (Object.hasOwn(options, name)) throw new Error(`Duplicate ${command} option: --${name}.`);
  options[name] = args[i + 1];
}
const commandOptions = {
  prepare: [], checksum: ['file'], 'validate-signing': [],
  'render-packages': ['dir', 'out', 'repo', 'manager', 'target'],
  'validate-native': ['dir', 'platform'], 'validate-tui': ['dir', 'platform'],
  'validate-combined': ['dir', 'target'], 'validate-headless': ['dir', 'target'],
  assemble: ['target', 'native-archive', 'tui-archive', 'bin-dir', 'web-dir', 'out'],
  'assemble-headless': ['target', 'bin-dir', 'out'],
  'publish-files': ['artifacts', 'out', 'repo'], 'validate-update': ['dir', 'repo'],
};
if (!Object.hasOwn(commandOptions, command)) throw new Error('Unknown release assembly command.');
const allowedOptions = new Set(['root', 'tag', ...commandOptions[command]]);
for (const name of Object.keys(options)) if (!allowedOptions.has(name)) throw new Error(`Unexpected ${command} option: --${name}.`);
const root = path.resolve(options.root || '.');
const tag = options.tag || process.env.RELEASE_TAG;
const { version } = parseTag(tag);
const resolve = value => path.resolve(root, value);
const required = name => {
  if (!options[name]) throw new Error(`Missing --${name}.`);
  return options[name];
};
function signingConfiguration() {
  // Read the key actually compiled into the upgrader, not a second drifting pin.
  const source = fs.readFileSync(resolve('crates/lian-cli/src/upgrade.rs'), 'utf8');
  const pinned = source.match(/pub const OFFICIAL_RELEASE_PUBKEY:\s*&str\s*=\s*"([^"]+)"/);
  if (!pinned) throw new Error('Missing pinned OFFICIAL_RELEASE_PUBKEY in the upgrader.');
  function decodeKey(value, label) {
    const text = value.trim();
    const bytes = Buffer.from(text, 'base64');
    if (bytes.length !== 32 || bytes.toString('base64') !== text) {
      throw new Error(`${label} must be canonical Base64 encoding exactly 32 bytes.`);
    }
    return bytes;
  }
  const pinnedBytes = decodeKey(pinned[1], 'OFFICIAL_RELEASE_PUBKEY');
  const expected = process.env.EXPECTED_SIGNING_PUBKEY?.trim();
  if (expected && !decodeKey(expected, 'EXPECTED_SIGNING_PUBKEY').equals(pinnedBytes)) {
    throw new Error('Expected release signing public key does not match the key pinned in the upgrader.');
  }
  const requirement = (process.env.REQUIRE_SIGNING?.trim() || 'false').toLowerCase();
  if (!['true', '1', 'false', '0'].includes(requirement)) throw new Error('REQUIRE_SIGNING must be true or false.');
  const requiredSigning = ['true', '1'].includes(requirement);
  const seedText = process.env.SIGNING_KEY_B64?.trim();
  if (!seedText) {
    if (requiredSigning || expected || process.env.SIGNING_KEY_B64) {
      throw new Error('Release signing is required or partially configured: set LIAN_RELEASE_SIGNING_KEY to the seed matching the pinned public key.');
    }
    console.warn('WARNING: Release signing key is not configured; generating unsigned manifests without .sig files. Configure LIAN_RELEASE_SIGNING_KEY to sign release manifests; the pinned-key upgrader rejects unsigned manifests by default.');
    return null;
  }
  const seed = decodeKey(seedText, 'LIAN_RELEASE_SIGNING_KEY');
  const der = Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]);
  let key;
  try {
    key = createPrivateKey({ key: der, format: 'der', type: 'pkcs8' });
  } finally {
    seed.fill(0);
    der.fill(0);
  }
  const publicBytes = createPublicKey(key).export({ format: 'der', type: 'spki' }).subarray(-32);
  if (!publicBytes.equals(pinnedBytes)) throw new Error('Release signing key does not match OFFICIAL_RELEASE_PUBKEY; refusing to publish an unverifiable manifest.');
  return key;
}

function run(executable, argv, env) {
  const result = spawnSync(executable, argv, {
    encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, ...(env ? { env } : {}),
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${executable} failed: ${result.stderr || result.stdout}`);
  return result.stdout;
}
// Windows PowerShell 5.1 cannot load PowerShell 7 modules; drop an inherited
// PSModulePath so it constructs its default module path at startup.
function windowsPowerShellEnv() {
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (key.toUpperCase() === 'PSMODULEPATH') delete env[key];
  }
  return env;
}
function file(filename, executable = false) {
  const stat = fs.statSync(filename);
  if (!stat.isFile() || stat.size === 0) throw new Error(`Missing or empty file: ${filename}`);
  if (executable && process.platform !== 'win32' && !(stat.mode & 0o111)) {
    throw new Error(`Not executable (extract the archive, not loose artifacts): ${filename}`);
  }
}
function digest(filename) {
  const hash = createHash('sha256');
  const descriptor = fs.openSync(filename, 'r');
  const buffer = Buffer.allocUnsafe(64 * 1024);
  try {
    let size;
    while ((size = fs.readSync(descriptor, buffer, 0, buffer.length, null))) hash.update(buffer.subarray(0, size));
  } finally {
    fs.closeSync(descriptor);
  }
  return hash.digest('hex');
}
function verifiedArchive(filename) {
  const archive = fs.lstatSync(filename);
  const sidecar = `${filename}.sha256`;
  const stat = fs.lstatSync(sidecar);
  if (!archive.isFile() || !archive.size || !stat.isFile() || stat.size < 64 || stat.size > 66) {
    throw new Error('Expected a nonempty regular archive and digest-only producer sidecar.');
  }
  const text = fs.readFileSync(sidecar, 'utf8');
  if (!/^[a-f0-9]{64}(?:\r?\n)?$/.test(text) || digest(filename) !== text.slice(0, 64)) {
    throw new Error('Producer archive checksum mismatch; refusing to repair the sidecar.');
  }
  return text.slice(0, 64);
}
function checksum(filename) {
  const stat = fs.lstatSync(filename);
  if (!stat.isFile() || !stat.size) throw new Error('Checksum producer requires a nonempty ordinary file.');
  if (fs.existsSync(`${filename}.sha256`)) return verifiedArchive(filename);
  const hash = digest(filename);
  fs.writeFileSync(`${filename}.sha256`, `${hash}\n`, { flag: 'wx' });
  return hash;
}
const packageTargets = {
  homebrew: ['x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu', 'x86_64-apple-darwin', 'aarch64-apple-darwin'],
  scoop: ['x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc'],
  winget: ['x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc'],
  aur: ['x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu'],
};
function packageSelection() {
  for (const name of Object.keys(options)) {
    if (!['root', 'tag', 'dir', 'out', 'repo', 'manager', 'target'].includes(name)) throw new Error(`Unknown render-packages option: --${name}.`);
  }
  const managers = !options.manager || options.manager === 'all' ? Object.keys(packageTargets) : options.manager.split(',');
  if (new Set(managers).size !== managers.length || managers.some(name => !Object.hasOwn(packageTargets, name))) {
    throw new Error('Expected unique manager names: homebrew,scoop,winget,aur (or all).');
  }
  const supported = new Set(managers.flatMap(name => packageTargets[name]));
  const selected = options.target ? options.target.split(',') : [...supported];
  if (new Set(selected).size !== selected.length || selected.some(target => !supported.has(target))) {
    throw new Error('Expected unique supported targets for the selected managers.');
  }
  const scope = new Map(managers.map(name => [name, packageTargets[name].filter(target => selected.includes(target))]));
  if ([...scope.values()].some(list => !list.length)) throw new Error('Every selected manager must have at least one selected target.');
  return { scope, selected };
}
function verifiedHeadless(directory, target) {
  const filename = path.join(directory, `lian-headless-${tag}-${target}.${target.includes('windows') ? 'zip' : 'tar.gz'}`);
  const archive = fs.lstatSync(filename);
  if (!archive.isFile() || !archive.size) throw new Error(`Missing or empty regular headless archive: ${filename}`);
  const sidecar = `${filename}.sha256`;
  const stat = fs.lstatSync(sidecar);
  if (!stat.isFile() || stat.size < 64 || stat.size > 66) throw new Error(`Expected a digest-only sidecar: ${sidecar}`);
  const text = fs.readFileSync(sidecar, 'utf8');
  if (!/^[a-f0-9]{64}(?:\r?\n)?$/.test(text)) throw new Error(`Invalid digest-only release checksum: ${sidecar}`);
  const expected = text.slice(0, 64);
  if (digest(filename) !== expected) throw new Error(`Headless archive checksum mismatch: ${target}`);
  return expected;
}
function aurSrcInfo(body, selected) {
  const scalar = name => {
    const value = body.match(new RegExp(`^${name}=(.*)$`, 'm'))?.[1];
    if (value === undefined) throw new Error(`Missing AUR metadata: ${name}`);
    return value.replace(/^(['"])(.*)\1$/, '$2');
  };
  const array = name => {
    const value = body.match(new RegExp(`^${name}=\\((.*)\\)$`, 'm'))?.[1];
    if (value === undefined) throw new Error(`Missing AUR metadata: ${name}`);
    return [...value.matchAll(/'([^']*)'|"([^"]*)"|([^\s'"]+)/g)].map(match => match[1] ?? match[2] ?? match[3]);
  };
  const expand = value => {
    const expanded = value.replace(/\$\{(pkgname|_tag|url)\}/g, (_, name) => scalar(name));
    if (/[$`\r\n]/.test(expanded)) throw new Error('Unresolved AUR source metadata.');
    return expanded;
  };
  const lines = [`pkgbase = ${scalar('pkgname')}`];
  for (const name of ['pkgdesc', 'pkgver', 'pkgrel', 'url']) lines.push(`\t${name} = ${scalar(name)}`);
  for (const name of ['arch', 'license', 'depends', 'provides', 'conflicts']) {
    for (const value of array(name)) lines.push(`\t${name} = ${value}`);
  }
  for (const target of selected) {
    const arch = target.startsWith('x86_64') ? 'x86_64' : 'aarch64';
    for (const name of [`source_${arch}`, `sha256sums_${arch}`]) {
      for (const value of array(name)) lines.push(`\t${name} = ${expand(value)}`);
    }
  }
  return `${lines.join('\n')}\n\npkgname = ${scalar('pkgname')}\n`;
}
function renderPackages() {
  const { scope, selected } = packageSelection();
  const repo = required('repo');
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repo) || repo.split('/').some(part => part.length > 100 || part === '.' || part === '..')) {
    throw new Error('Invalid GitHub repository.');
  }
  const directory = resolve(required('dir'));
  const hashes = new Map(selected.map(target => [target.toUpperCase().replaceAll('-', '_'), verifiedHeadless(directory, target)]));
  const templateVersion = JSON.parse(fs.readFileSync(resolve('packaging/scoop/lian.json'), 'utf8')).version;
  const template = filename => fs.readFileSync(resolve(`packaging/${filename}`), 'utf8')
    .replaceAll(templateVersion, version)
    .replaceAll('https://github.com/junjiepro/lian', `https://github.com/${repo}`)
    .replace(/^# Release template:.*\n/gm, '');
  const files = new Map();
  const add = (filename, body) => {
    body = body.replace(/RELEASE_SHA256_([A-Z0-9_]+)/g, (_, target) => {
        if (!hashes.has(target)) throw new Error(`Missing selected checksum target: ${target}`);
        return hashes.get(target);
      });
    if (body.includes('RELEASE_SHA256_')) throw new Error(`Unresolved release placeholder: ${filename}`);
    files.set(filename, body.endsWith('\n') ? body : `${body}\n`);
    return body;
  };
  for (const [manager, active] of scope) {
    if (manager === 'homebrew') {
      const platforms = { macos: { intel: 'x86_64-apple-darwin', arm: 'aarch64-apple-darwin' }, linux: { intel: 'x86_64-unknown-linux-gnu', arm: 'aarch64-unknown-linux-gnu' } };
      let body = template('homebrew/lian.rb');
      body = body.replace(/^  on_(macos|linux) do\n([\s\S]*?)^  end\n/gm, (_, platform, contents) => {
        const retained = contents.replace(/^    on_(intel|arm) do\n[\s\S]*?^    end\n/gm, (block, arch) => active.includes(platforms[platform][arch]) ? block : '');
        return retained.trim() ? `  on_${platform} do\n${retained}  end\n` : '';
      });
      add('lian.rb', body);
    } else if (manager === 'scoop') {
      const manifest = JSON.parse(template('scoop/lian.json'));
      delete manifest.notes;
      for (const [arch, target] of [['64bit', 'x86_64-pc-windows-msvc'], ['arm64', 'aarch64-pc-windows-msvc']]) {
        if (!active.includes(target)) {
          delete manifest.architecture[arch];
          delete manifest.autoupdate.architecture[arch];
        }
      }
      add('lian.json', JSON.stringify(manifest, null, 4));
    } else if (manager === 'winget') {
      let body = template('winget/junjiepro.Lian.yaml');
      body = body.replace(/^  - Architecture: (x64|arm64)\n[\s\S]*?(?=^  - Architecture:|^ManifestType:)/gm, (block, arch) => {
        const target = arch === 'x64' ? 'x86_64-pc-windows-msvc' : 'aarch64-pc-windows-msvc';
        return active.includes(target) ? block : '';
      });
      add('junjiepro.Lian.installer.yaml', body);
      const identity = { PackageIdentifier: 'junjiepro.Lian', PackageVersion: version };
      const yaml = fields => Object.entries(fields).map(([key, value]) => `${key}: ${JSON.stringify(value)}`).join('\n');
      add('junjiepro.Lian.version.yaml', yaml({ ...identity, DefaultLocale: 'en-US', ManifestType: 'version', ManifestVersion: '1.6.0' }));
      add('junjiepro.Lian.locale.en-US.yaml', yaml({
        ...identity, PackageLocale: 'en-US', Publisher: 'Junjie', PublisherUrl: `https://github.com/${repo.split('/')[0]}`,
        PackageName: 'Lian', PackageUrl: `https://github.com/${repo}`, License: 'Apache-2.0',
        LicenseUrl: `https://github.com/${repo}/blob/${tag}/LICENSE`, ShortDescription: 'Local-first task and agent status hub',
        ManifestType: 'defaultLocale', ManifestVersion: '1.6.0',
      }));
    } else {
      const arches = active.map(target => target.startsWith('x86_64') ? 'x86_64' : 'aarch64');
      let body = template('aur/PKGBUILD')
        .replace(/^pkgver=.*$/m, `pkgver=${version.replaceAll('-', '_')}`)
        .replace(/^arch=.*$/m, `arch=(${arches.map(arch => `'${arch}'`).join(' ')})`);
      for (const arch of ['x86_64', 'aarch64']) {
        if (!arches.includes(arch)) body = body.replace(new RegExp(`^(source|sha256sums)_${arch}=.*\\n`, 'gm'), '');
      }
      body = add('PKGBUILD', body);
      add('.SRCINFO', aurSrcInfo(body, active));
    }
  }
  const output = resolve(options.out || 'release-upload');
  const outputStat = fs.lstatSync(output, { throwIfNoEntry: false });
  if (outputStat && !outputStat.isDirectory()) throw new Error('Package output must be a real directory.');
  if (scope.has('winget') && fs.lstatSync(path.join(output, 'junjiepro.Lian.yaml'), { throwIfNoEntry: false })) {
    throw new Error('Legacy Winget singleton exists; select a fresh output directory.');
  }
  const present = new Set();
  for (const [filename, body] of files) {
    const destination = path.join(output, filename);
    const stat = fs.lstatSync(destination, { throwIfNoEntry: false });
    if (stat) {
      if (!stat.isFile() || fs.readFileSync(destination, 'utf8') !== body) {
        throw new Error(`Refusing to overwrite existing package output: ${destination}`);
      }
      present.add(filename);
    }
  }
  fs.mkdirSync(output, { recursive: true });
  for (const [filename, body] of files) {
    if (!present.has(filename)) fs.writeFileSync(path.join(output, filename), body, { flag: 'wx' });
  }
  console.log(`Rendered ${files.size} package files for ${[...scope.keys()].join(',')} using ${selected.length} verified headless archives. Local manifest evidence only; no publishing or foreign runtime acceptance.`);
}
function nativeArchive(platform) {
  if (!Object.values(targets).includes(platform)) throw new Error(`Unsupported desktop platform: ${platform}`);
  return `Lian-${version}-${platform}.${platform.startsWith('windows-') ? 'zip' : 'tar.gz'}`;
}
function tuiArchive(platform) {
  nativeArchive(platform);
  // NSH emits Lian.tar.gz even on Windows; rename only the intermediate archive.
  return `Lian-${version}-tui-${platform}.tar.gz`;
}
function validateExecutable(executable, platform) {
  const windows = platform.startsWith('windows-');
  file(executable, !windows);
  if (platform.startsWith('macos-')) {
    const description = run('file', ['-b', executable]);
    const architecture = platform.endsWith('aarch64') ? /arm64|aarch64/ : /x86_64/;
    if (!description.includes('Mach-O') || !architecture.test(description)) {
      throw new Error(`Runner must be macOS ${platform}: ${description}`);
    }
    if (process.platform === 'darwin') {
      run('lipo', [executable, '-verify_arch', platform.endsWith('aarch64') ? 'arm64' : 'x86_64']);
    }
  } else if (windows) {
    const bytes = fs.readFileSync(executable);
    const offset = bytes.length >= 64 ? bytes.readUInt32LE(0x3c) : bytes.length;
    const architecture = platform.endsWith('aarch64') ? 'ARM64' : 'x86_64';
    const machine = platform.endsWith('aarch64') ? 0xaa64 : 0x8664;
    if (bytes.toString('ascii', 0, 2) !== 'MZ' || offset + 6 > bytes.length ||
        bytes.toString('ascii', offset, offset + 4) !== 'PE\0\0' || bytes.readUInt16LE(offset + 4) !== machine) {
      throw new Error(`Windows runner must be ${architecture} PE: ${executable}`);
    }
  } else {
    const description = run('file', ['-b', executable]);
    const architecture = platform.endsWith('aarch64') ? /ARM aarch64|aarch64/ : /x86-64/;
    if (!description.includes('ELF 64-bit') || !architecture.test(description)) {
      throw new Error(`Runner architecture mismatch (${platform}): ${description}`);
    }
    run('readelf', ['-h', executable]);
  }
}

function validateNative(directory, platform) {
  nativeArchive(platform);
  const mac = platform.startsWith('macos-');
  const windows = platform.startsWith('windows-');
  const app = path.join(directory, mac ? 'Lian.app' : 'Lian');
  const executable = path.join(app, mac ? 'Contents/MacOS/Lian' : windows ? 'Lian.exe' : 'Lian');
  const resources = path.join(app, mac ? 'Contents/Resources/nsh' : 'nsh');
  validateExecutable(executable, platform);
  file(path.join(resources, 'bundle.nshc'));
  file(path.join(resources, 'assets/nsh-updater.json'));
  const metadata = JSON.parse(fs.readFileSync(path.join(resources, 'app.json'), 'utf8'));
  const assetMetadata = JSON.parse(fs.readFileSync(path.join(resources, 'assets/nsh-updater.json'), 'utf8'));
  if (metadata.id !== 'dev.lian.app' || metadata.version !== version || assetMetadata.version !== version) {
    throw new Error(`Native app metadata must match ${tag}: ${resources}`);
  }
  if (mac) file(path.join(app, 'Contents/Info.plist'));
  console.log(`Validated ${platform}: executable, resources and ${version} metadata.`);
  return app;
}
function validateTui(directory, platform, hostName = 'lian') {
  tuiArchive(platform);
  const app = path.join(directory, 'Lian');
  const resources = path.join(app, 'nsh');
  validateExecutable(path.join(app, hostName + (platform.startsWith('windows-') ? '.exe' : '')), platform);
  file(path.join(resources, 'app.json'));
  file(path.join(resources, 'bundle.nshc'));
  const metadata = JSON.parse(fs.readFileSync(path.join(resources, 'app.json'), 'utf8'));
  if (metadata.name !== 'Lian' || metadata.id !== 'dev.lian.app' || metadata.version !== version) {
    throw new Error(`TUI app metadata must match Lian, dev.lian.app and ${tag}: ${resources}`);
  }
  if (metadata.updater || fs.existsSync(path.join(resources, 'assets/nsh-updater.json'))) {
    throw new Error('TUI must not contain the native NSH updater configuration.');
  }
  // Keep and validate the complete asset tree, not just the runner and bytecode.
  function validateAssets(directory) {
    let count = 0;
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const filename = path.join(directory, entry.name);
      if (entry.isDirectory()) count += validateAssets(filename);
      else if (entry.isFile()) {
        file(filename);
        count += 1;
      } else throw new Error(`Unexpected TUI asset type: ${filename}`);
    }
    return count;
  }
  // NSH omits assets/ entirely when the bundle has no external assets.
  const assets = path.join(resources, 'assets');
  if (fs.existsSync(assets) && !validateAssets(assets)) throw new Error('TUI assets directory is empty.');
  const capabilities = path.join(resources, 'capabilities.json');
  if (fs.existsSync(capabilities)) {
    file(capabilities);
    JSON.parse(fs.readFileSync(capabilities, 'utf8'));
  }
  console.log(`Validated TUI ${platform}: executable, complete resources and ${version} metadata.`);
  return app;
}
function validateLegacyCli(directory, platform) {
  const cliName = platform.startsWith('windows-') ? 'lian.exe' : 'lian';
  const matches = [];
  function visit(directory, ancestors = new Set()) {
    const real = fs.realpathSync(directory);
    if (ancestors.has(real)) throw new Error(`Directory cycle in combined archive: ${directory}`);
    const parents = new Set(ancestors).add(real);
    for (const name of fs.readdirSync(directory)) {
      const filename = path.join(directory, name);
      const stat = fs.statSync(filename, { throwIfNoEntry: false });
      // The legacy Rust finder compares entry names exactly, even on Windows:
      // the native Lian.exe is not the CLI lian.exe. Follow links as it does.
      if (stat?.isFile() && name === cliName) matches.push(filename);
      if (stat?.isDirectory()) visit(filename, parents);
    }
  }
  visit(directory);
  if (matches.length !== 1 || matches[0] !== path.join(directory, cliName)) {
    throw new Error(`Combined archive must contain only the root ${cliName} for legacy upgrades; found: ${matches.map(filename => path.relative(directory, filename)).join(', ') || 'none'}`);
  }
}
const powershellQuote = value => `'${value.replaceAll("'", "''")}'`;
function runTar(argv) {
  if (process.platform === 'win32') {
    // Git Bash puts MSYS2 GNU tar ahead of System32; GNU tar treats D:\... as HOST:PATH.
    const systemTar = path.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'tar.exe');
    if (fs.existsSync(systemTar)) return run(systemTar, argv);
    return run('tar', ['--force-local', ...argv]);
  }
  return run('tar', argv);
}
function unpack(archive, directory, expectedRoot) {
  fs.mkdirSync(directory, { recursive: true });
  const python = process.platform === 'win32' ? 'python' : 'python3';
  const helper = new URL('./extract-archive.py', import.meta.url);
  run(python, [fileURLToPath(helper), archive, directory, expectedRoot]);
}
function pack(directory, basename, archive) {
  if (archive.endsWith('.zip')) {
    if (process.platform === 'win32') {
      run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
        `$ErrorActionPreference = 'Stop'; Compress-Archive -LiteralPath ${powershellQuote(path.join(directory, basename))} -DestinationPath ${powershellQuote(archive)} -Force`],
        windowsPowerShellEnv());
    } else {
      const result = spawnSync('zip', ['-qr', archive, basename], { cwd: directory, encoding: 'utf8' });
      if (result.error) throw result.error;
      if (result.status !== 0) throw new Error(result.stderr || 'zip failed');
    }
  } else {
    runTar(['-czf', archive, '-C', directory, basename]);
  }
}

function copyBinaries(stage, target, platform) {
  const binaryDirectory = resolve(options['bin-dir'] || `target/${target}/release`);
  for (const binary of ['lian', 'liand']) {
    const filename = binary + (platform.startsWith('windows-') ? '.exe' : '');
    file(path.join(binaryDirectory, filename), !platform.startsWith('windows-'));
    fs.copyFileSync(path.join(binaryDirectory, filename), path.join(stage, filename));
  }
}
function countFiles(directory) {
  let count = 0;
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const filename = path.join(directory, entry.name);
    if (entry.isDirectory()) count += countFiles(filename);
    else if (entry.isFile()) { file(filename); count += 1; }
    else throw new Error(`Unexpected asset type: ${filename}`);
  }
  return count;
}
function validateStarterAssets(directory) {
  if (!countFiles(path.join(directory, 'plugins'))) throw new Error('No built-in plugins.');
  const spaces = path.join(directory, 'spaces');
  file(path.join(spaces, 'index.json'));
  const catalog = JSON.parse(fs.readFileSync(path.join(spaces, 'index.json'), 'utf8'));
  if (!Array.isArray(catalog) || !catalog.length) throw new Error('Starter Space catalog must be a nonempty list.');
  const seen = new Set();
  for (const entry of catalog) {
    if (typeof entry.id !== 'string' || !/^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/.test(entry.id) || seen.has(entry.id)) {
      throw new Error('Starter Space catalog contains an invalid or duplicate slug.');
    }
    seen.add(entry.id);
    file(path.join(spaces, entry.id, 'space.toml'));
  }
  console.log(`Validated built-in plugins and ${seen.size} starter Spaces.`);
}
function copyStarterAssets(stage) {
  validateStarterAssets(root);
  for (const directory of ['plugins', 'spaces']) {
    fs.cpSync(resolve(directory), path.join(stage, directory), { recursive: true });
  }
}
function validateHeadless(directory, target) {
  const platform = targets[target];
  if (!platform) throw new Error('Unsupported headless target.');
  const suffix = platform.startsWith('windows-') ? '.exe' : '';
  const expected = ['lian' + suffix, 'liand' + suffix, 'plugins', 'spaces'].sort();
  if (JSON.stringify(fs.readdirSync(directory).sort()) !== JSON.stringify(expected)) {
    throw new Error('Headless archive must contain exactly CLI, daemon, plugins and starter Spaces.');
  }
  for (const binary of ['lian', 'liand']) validateExecutable(path.join(directory, binary + suffix), platform);
  validateStarterAssets(directory);
  console.log(`Validated complete headless inventory for ${tag} (${target}).`);
}
function validateCombined(directory, target) {
  const platform = targets[target];
  if (!platform) throw new Error(`Unsupported Rust target: ${target}`);
  const suffix = platform.startsWith('windows-') ? '.exe' : '';
  const expected = ['lian' + suffix, 'liand' + suffix, 'desktop', 'tui', 'web', 'plugins', 'spaces'].sort();
  if (JSON.stringify(fs.readdirSync(directory).sort()) !== JSON.stringify(expected)) {
    throw new Error('Combined archive must contain exactly daemon, CLI, desktop/, tui/, web/, plugins/ and spaces/.');
  }
  for (const binary of ['lian', 'liand']) validateExecutable(path.join(directory, binary + suffix), platform);
  validateNative(path.join(directory, 'desktop'), platform);
  validateTui(path.join(directory, 'tui'), platform, 'lian-tui');
  validateLegacyCli(directory, platform);
  file(path.join(directory, 'web/index.html'));
  if (countFiles(path.join(directory, 'web')) < 2) throw new Error('Web bundle has no runtime assets.');
  validateStarterAssets(directory);
  console.log(`Validated complete combined archive inventory for ${tag} (${target}).`);
}

if (command === 'validate-signing') {
  const key = signingConfiguration();
  console.log(key ? 'Validated Ed25519 release signing key against the pinned upgrader key.' : 'Release signing key not configured; unsigned release manifests will be generated.');
} else if (command === 'render-packages') {
  renderPackages();
} else if (command === 'checksum') {
  checksum(resolve(required('file')));
  console.log('Producer archive digest recorded and verified.');
} else if (command === 'prepare') {
  if (process.env.RELEASE_SOURCE_SHA) {
    const expected = process.env.RELEASE_SOURCE_SHA;
    const current = spawnSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' });
    if (!/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(expected) || current.status !== 0 || current.stdout.trim() !== expected) {
      throw new Error('Release metadata must be prepared from the resolved immutable source commit.');
    }
  }
  const appFile = resolve('app/nsh.json');
  const app = JSON.parse(fs.readFileSync(appFile, 'utf8'));
  const cargoFile = resolve('Cargo.toml');
  const cargo = fs.readFileSync(cargoFile, 'utf8');
  const cliFile = resolve('crates/lian-cli/Cargo.toml');
  const cli = fs.readFileSync(cliFile, 'utf8');
  const workspaceVersion = /(\[workspace\.package\][\s\S]*?^version\s*=\s*)"[^"]+"/m;
  const coreDependency = /^lian-core\s*=\s*\{[^\n]*\bversion\s*=\s*"[^"]+"[^\n]*\}/m;
  if (!workspaceVersion.test(cargo)) throw new Error('Missing workspace package version.');
  if (!coreDependency.test(cli)) throw new Error('Missing versioned local lian-core dependency.');
  const lockFile = resolve('Cargo.lock');
  let preparedLock;
  if (fs.existsSync(lockFile)) {
    let count = 0;
    preparedLock = fs.readFileSync(lockFile, 'utf8').replace(
      /(\[\[package\]\]\r?\nname = "(?:lian-core|lian-cli|liand)"\r?\nversion = ")[^"]+"/g,
      (_, prefix) => { count += 1; return `${prefix}${version}"`; });
    if (count !== 3) throw new Error('Missing workspace package versions in Cargo.lock.');
  }
  app.version = version;
  fs.writeFileSync(appFile, `${JSON.stringify(app, null, 2)}\n`);
  fs.writeFileSync(cargoFile, cargo.replace(workspaceVersion, (_, prefix) => `${prefix}"${version}"`));
  fs.writeFileSync(cliFile, cli.replace(coreDependency, dependency => dependency.replace(/\bversion\s*=\s*"[^"]+"/, `version = "${version}"`)));
  if (preparedLock !== undefined) fs.writeFileSync(lockFile, preparedLock);
  console.log(`Prepared source-bound app, Cargo workspace, lockfile and local core dependency metadata: ${version}`);
} else if (command === 'validate-native') {
  validateNative(resolve(required('dir')), required('platform'));
} else if (command === 'validate-tui') {
  validateTui(resolve(required('dir')), required('platform'));
} else if (command === 'validate-combined') {
  validateCombined(resolve(required('dir')), required('target'));
} else if (command === 'validate-headless') {
  validateHeadless(resolve(required('dir')), required('target'));
} else if (command === 'assemble') {
  const target = required('target');
  const platform = targets[target];
  if (!platform) throw new Error(`Unsupported Rust target: ${target}`);
  const archive = resolve(required('native-archive'));
  const tui = resolve(required('tui-archive'));
  if (path.basename(archive) !== nativeArchive(platform)) throw new Error(`Expected ${nativeArchive(platform)}.`);
  if (path.basename(tui) !== tuiArchive(platform)) throw new Error(`Expected ${tuiArchive(platform)}.`);
  verifiedArchive(archive);
  verifiedArchive(tui);
  const output = resolve(options.out || 'dist');
  fs.mkdirSync(output, { recursive: true });
  const fixture = createSmokeRoot('lian-release-');
  const temporary = fixture.path;
  let complete = false;
  try {
    unpack(archive, path.join(temporary, 'native'), platform.startsWith('macos-') ? 'Lian.app' : 'Lian');
    const app = validateNative(path.join(temporary, 'native'), platform);
    unpack(tui, path.join(temporary, 'tui'), 'Lian');
    const tuiApp = validateTui(path.join(temporary, 'tui'), platform);
    const basename = `lian-${tag}-${target}`;
    const stage = path.join(temporary, basename);
    fs.mkdirSync(path.join(stage, 'desktop'), { recursive: true });
    fs.cpSync(app, path.join(stage, 'desktop', path.basename(app)), { recursive: true, verbatimSymlinks: true });
    const stagedTui = path.join(stage, 'tui/Lian');
    fs.cpSync(tuiApp, stagedTui, { recursive: true, verbatimSymlinks: true });
    // NSH finds nsh/ beside the executable, independently of its basename.
    // Keep lian unique for older CLI upgraders' recursive filename lookup.
    const hostExtension = platform.startsWith('windows-') ? '.exe' : '';
    fs.renameSync(path.join(stagedTui, `lian${hostExtension}`), path.join(stagedTui, `lian-tui${hostExtension}`));
    validateTui(path.join(stage, 'tui'), platform, 'lian-tui');
    copyBinaries(stage, target, platform);
    const web = resolve(options['web-dir'] || 'dist/web');
    file(path.join(web, 'index.html'));
    fs.cpSync(web, path.join(stage, 'web'), { recursive: true });
    copyStarterAssets(stage);
    validateLegacyCli(stage, platform);
    const filename = path.join(output, `${basename}.${platform.startsWith('windows-') ? 'zip' : 'tar.gz'}`);
    pack(temporary, basename, filename);
    checksum(filename);
    unpack(filename, path.join(temporary, 'roundtrip'), basename);
    validateCombined(path.join(temporary, 'roundtrip', basename), target);
    complete = true;
    console.log(`Assembled ${filename} with desktop/${path.basename(app)} and tui/Lian/lian-tui${hostExtension} (never flattened).`);
  } finally {
    try {
      if (complete) fixture.dispose(process.platform === 'win32' ? 'python' : 'python3');
      else console.error(`Retained failed assembly fixture: ${temporary}`);
    } finally { fixture.close(); }
  }
} else if (command === 'assemble-headless') {
  const target = required('target');
  const platform = targets[target];
  if (!platform) throw new Error(`Unsupported Rust target: ${target}`);
  const output = resolve(options.out || 'dist');
  fs.mkdirSync(output, { recursive: true });
  const fixture = createSmokeRoot('lian-headless-');
  const temporary = fixture.path;
  let complete = false;
  try {
    const basename = `lian-headless-${tag}-${target}`;
    const stage = path.join(temporary, basename);
    fs.mkdirSync(stage);
    copyBinaries(stage, target, platform);
    copyStarterAssets(stage);
    const filename = path.join(output, `${basename}.${platform.startsWith('windows-') ? 'zip' : 'tar.gz'}`);
    pack(temporary, basename, filename);
    checksum(filename);
    unpack(filename, path.join(temporary, 'roundtrip'), basename);
    validateHeadless(path.join(temporary, 'roundtrip', basename), target);
    complete = true;
    console.log(`Assembled ${filename} with lian, liand, plugins and required starter spaces.`);
  } finally {
    try {
      if (complete) fixture.dispose(process.platform === 'win32' ? 'python' : 'python3');
      else console.error(`Retained failed headless assembly fixture: ${temporary}`);
    } finally { fixture.close(); }
  }
} else if (command === 'validate-update') {
  const directory = resolve(required('dir'));
  const repo = required('repo');
  const manifest = JSON.parse(fs.readFileSync(path.join(directory, 'latest.json'), 'utf8'));
  if (manifest.id !== 'dev.lian.app' || manifest.version !== version) throw new Error('NSH manifest metadata does not match the tag.');
  for (const platform of Object.values(targets)) {
    const filename = nativeArchive(platform);
    const archive = path.join(directory, filename);
    file(archive);
    const entry = manifest.platforms?.[platform];
    if (entry?.url !== `https://github.com/${repo}/releases/download/${tag}/${filename}` ||
        entry.sha256 !== verifiedArchive(archive) || entry.size !== fs.statSync(archive).size) {
      throw new Error(`NSH updater must reference the selected ${platform} archive with its checksum and size.`);
    }
  }
  console.log(`Validated latest.json for all ${Object.keys(targets).length} native desktop targets (${version}).`);
} else if (command === 'publish-files') {
  // Fail before touching release output if secrets or the public-key pin disagree.
  const signingKey = signingConfiguration();
  const artifacts = resolve(options.artifacts || 'release-artifacts');
  const output = resolve(options.out || 'release-upload');
  const repo = required('repo');
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repo)) throw new Error('Invalid GitHub repository.');
  const expected = new Map();
  for (const [target, platform] of Object.entries(targets)) {
    const extension = platform.startsWith('windows-') ? 'zip' : 'tar.gz';
    expected.set(`lian-${tag}-${target}.${extension}`, target);
    // Headless assets are downloadable, but legacy daemon feeds keep combined URLs.
    expected.set(`lian-headless-${tag}-${target}.${extension}`, null);
    expected.set(nativeArchive(platform), null);
  }
  const found = new Map();
  let entries = 0;
  function collect(directory, depth = 0) {
    if (depth > 16) throw new Error('Release artifact tree exceeded the depth limit.');
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      if (++entries > 8192) throw new Error('Release artifact tree exceeded the entry limit.');
      const filename = path.join(directory, entry.name);
      if (entry.isDirectory()) collect(filename, depth + 1);
      else if (entry.isFile() && (expected.has(entry.name) || /\.(apk|ipa)$/.test(entry.name) ||
               entry.name === `Lian-${tag}-ios-unsigned.zip`)) {
        if (!/^[A-Za-z0-9][A-Za-z0-9_.+-]{0,254}$/.test(entry.name)) throw new Error('Invalid release asset name.');
        if (found.has(entry.name)) throw new Error(`Duplicate release asset: ${entry.name}`);
        found.set(entry.name, { source: filename, sha256: verifiedArchive(filename) });
      }
    }
  }
  collect(artifacts);
  for (const filename of expected.keys()) {
    if (!found.has(filename)) throw new Error(`Missing required release archive: ${filename}`);
  }
  if (![...found.keys()].some(name => name.endsWith('.apk'))) throw new Error('Missing Android APK.');
  if (![...found.keys()].some(name => name.endsWith('.ipa') || name.endsWith('-ios-unsigned.zip'))) {
    throw new Error('Missing signed or unsigned iOS package.');
  }
  // Complete incoming checksum/duplicate preflight before writing any publication files.
  if (fs.existsSync(output)) {
    if (!fs.lstatSync(output).isDirectory() || fs.readdirSync(output).length) {
      throw new Error('Publication output must be an empty ordinary directory.');
    }
  } else fs.mkdirSync(output, { recursive: true });
  const releaseTargets = {};
  for (const [filename, { source, sha256 }] of [...found].sort(([a], [b]) => a.localeCompare(b))) {
    const destination = path.join(output, filename);
    fs.copyFileSync(source, destination, fs.constants.COPYFILE_EXCL);
    fs.copyFileSync(`${source}.sha256`, `${destination}.sha256`, fs.constants.COPYFILE_EXCL);
    if (verifiedArchive(destination) !== sha256) throw new Error('Release asset changed while being copied.');
    const target = expected.get(filename);
    if (target) releaseTargets[target] = { url: `https://github.com/${repo}/releases/download/${tag}/${filename}`, sha256 };
  }
  for (const [source, destination] of [
    ['scripts/install.sh', 'install.sh'], ['scripts/install.ps1', 'install.ps1'], ['docs/agent-install.md', 'install.md'],
  ]) fs.copyFileSync(resolve(source), path.join(output, destination), fs.constants.COPYFILE_EXCL);
  const body = `${JSON.stringify({ version, pub_date: new Date().toISOString(), notes: `Lian ${tag} release`, targets: releaseTargets }, null, 2)}\n`;
  fs.writeFileSync(path.join(output, 'daemon-manifest.json'), body);
  // Preserve the feed used by earlier CLI versions, byte-for-byte (including signatures).
  fs.copyFileSync(path.join(output, 'daemon-manifest.json'), path.join(output, 'daemon-latest.json'));
  if (signingKey) {
    const signature = sign(null, Buffer.from(body), signingKey);
    if (!verify(null, Buffer.from(body), createPublicKey(signingKey), signature)) {
      throw new Error('Generated manifest signature failed verification; refusing publication.');
    }
    fs.writeFileSync(path.join(output, 'daemon-manifest.json.sig'), `${signature.toString('base64')}\n`);
    fs.copyFileSync(path.join(output, 'daemon-manifest.json.sig'), path.join(output, 'daemon-latest.json.sig'));
  }
  console.log(`Verified and collected ${found.size} producer-checksummed assets; wrote daemon manifests without repairing input sidecars.`);
} else {
  throw new Error('Expected prepare, checksum, render-packages, validate-signing, validate-native, validate-tui, validate-combined, validate-headless, assemble, assemble-headless, publish-files or validate-update.');
}

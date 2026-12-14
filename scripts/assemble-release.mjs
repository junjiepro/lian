#!/usr/bin/env node
// Release-only metadata edits and archive assembly. No downloads or publishing.
import { spawnSync } from 'node:child_process';
import { createHash, createPrivateKey, createPublicKey, sign, verify } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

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
  options[args[i].slice(2)] = args[i + 1];
}
const root = path.resolve(options.root || '.');
const tag = options.tag || process.env.RELEASE_TAG;
const match = tag?.match(/^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/);
if (!match || match[4]?.split('.').some(part => /^\d+$/.test(part) && /^0\d/.test(part))) {
  throw new Error('RELEASE_TAG must be a v-prefixed semantic version.');
}
const version = tag.slice(1);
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
  const requirement = (process.env.REQUIRE_SIGNING ?? 'true').trim().toLowerCase();
  if (!['true', '1', 'false', '0'].includes(requirement)) throw new Error('REQUIRE_SIGNING must be true or false.');
  const requiredSigning = ['true', '1'].includes(requirement);
  const seedText = process.env.SIGNING_KEY_B64?.trim();
  if (!seedText) {
    if (requiredSigning || expected || process.env.SIGNING_KEY_B64) {
      throw new Error('Release signing is required or partially configured: set LIAN_RELEASE_SIGNING_KEY to the seed matching the pinned public key.');
    }
    console.warn('WARNING: Explicit unsigned development assembly (REQUIRE_SIGNING=false). The pinned-key upgrader rejects this manifest by default; never publish it as an official release.');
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

function run(executable, argv) {
  const result = spawnSync(executable, argv, { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${executable} failed: ${result.stderr || result.stdout}`);
  return result.stdout;
}
function file(filename, executable = false) {
  const stat = fs.statSync(filename);
  if (!stat.isFile() || stat.size === 0) throw new Error(`Missing or empty file: ${filename}`);
  if (executable && process.platform !== 'win32' && !(stat.mode & 0o111)) {
    throw new Error(`Not executable (extract the archive, not loose artifacts): ${filename}`);
  }
}
function checksum(filename) {
  const hash = createHash('sha256').update(fs.readFileSync(filename)).digest('hex');
  fs.writeFileSync(`${filename}.sha256`, `${hash}\n`);
  return hash;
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
function unpack(archive, directory) {
  fs.mkdirSync(directory, { recursive: true });
  if (archive.endsWith('.zip')) {
    if (process.platform === 'win32') {
      run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
        `$ErrorActionPreference = 'Stop'; Expand-Archive -LiteralPath ${powershellQuote(archive)} -DestinationPath ${powershellQuote(directory)} -Force`]);
    } else {
      run('unzip', ['-q', archive, '-d', directory]);
    }
  } else {
    runTar(['-xf', archive, '-C', directory]);
  }
}
function pack(directory, basename, archive) {
  if (archive.endsWith('.zip')) {
    if (process.platform === 'win32') {
      run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
        `$ErrorActionPreference = 'Stop'; Compress-Archive -LiteralPath ${powershellQuote(path.join(directory, basename))} -DestinationPath ${powershellQuote(archive)} -Force`]);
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
  console.log(key ? 'Validated Ed25519 release signing key against the pinned upgrader key.' : 'Explicit unsigned development assembly only.');
} else if (command === 'prepare') {
  const appFile = resolve('app/nsh.json');
  const app = JSON.parse(fs.readFileSync(appFile, 'utf8'));
  app.version = version;
  fs.writeFileSync(appFile, `${JSON.stringify(app, null, 2)}\n`);
  const cargoFile = resolve('Cargo.toml');
  const cargo = fs.readFileSync(cargoFile, 'utf8');
  const workspaceVersion = /(\[workspace\.package\][\s\S]*?^version\s*=\s*)"[^"]+"/m;
  if (!workspaceVersion.test(cargo)) throw new Error('Missing workspace package version.');
  fs.writeFileSync(cargoFile, cargo.replace(workspaceVersion, (_, prefix) => `${prefix}"${version}"`));
  console.log(`Prepared app and Cargo workspace release metadata: ${version}`);
} else if (command === 'validate-native') {
  validateNative(resolve(required('dir')), required('platform'));
} else if (command === 'validate-tui') {
  validateTui(resolve(required('dir')), required('platform'));
} else if (command === 'validate-combined') {
  validateCombined(resolve(required('dir')), required('target'));
} else if (command === 'assemble') {
  const target = required('target');
  const platform = targets[target];
  if (!platform) throw new Error(`Unsupported Rust target: ${target}`);
  const archive = resolve(required('native-archive'));
  const tui = resolve(required('tui-archive'));
  if (path.basename(archive) !== nativeArchive(platform)) throw new Error(`Expected ${nativeArchive(platform)}.`);
  if (path.basename(tui) !== tuiArchive(platform)) throw new Error(`Expected ${tuiArchive(platform)}.`);
  file(archive);
  file(tui);
  const output = resolve(options.out || 'dist');
  fs.mkdirSync(output, { recursive: true });
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'lian-release-'));
  try {
    unpack(archive, path.join(temporary, 'native'));
    const app = validateNative(path.join(temporary, 'native'), platform);
    unpack(tui, path.join(temporary, 'tui'));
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
    console.log(`Assembled ${filename} with desktop/${path.basename(app)} and tui/Lian/lian-tui${hostExtension} (never flattened).`);
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
} else if (command === 'assemble-headless') {
  const target = required('target');
  const platform = targets[target];
  if (!platform) throw new Error(`Unsupported Rust target: ${target}`);
  const output = resolve(options.out || 'dist');
  fs.mkdirSync(output, { recursive: true });
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'lian-headless-'));
  try {
    const basename = `lian-headless-${tag}-${target}`;
    const stage = path.join(temporary, basename);
    fs.mkdirSync(stage);
    copyBinaries(stage, target, platform);
    copyStarterAssets(stage);
    const filename = path.join(output, `${basename}.${platform.startsWith('windows-') ? 'zip' : 'tar.gz'}`);
    pack(temporary, basename, filename);
    checksum(filename);
    console.log(`Assembled ${filename} with lian, liand, plugins and required starter spaces.`);
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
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
        entry.sha256 !== checksum(archive) || entry.size !== fs.statSync(archive).size) {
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
  fs.mkdirSync(output, { recursive: true });
  const expected = new Map();
  for (const [target, platform] of Object.entries(targets)) {
    const extension = platform.startsWith('windows-') ? 'zip' : 'tar.gz';
    expected.set(`lian-${tag}-${target}.${extension}`, target);
    // Headless assets are downloadable, but legacy daemon feeds keep combined URLs.
    expected.set(`lian-headless-${tag}-${target}.${extension}`, null);
    expected.set(nativeArchive(platform), null);
  }
  const found = new Set();
  function collect(directory) {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const filename = path.join(directory, entry.name);
      if (entry.isDirectory()) collect(filename);
      else if (entry.isFile() && (expected.has(entry.name) || /\.(apk|ipa)$/.test(entry.name) ||
               entry.name === `Lian-${tag}-ios-unsigned.zip`)) {
        if (found.has(entry.name)) throw new Error(`Duplicate release asset: ${entry.name}`);
        file(filename);
        fs.copyFileSync(filename, path.join(output, entry.name));
        found.add(entry.name);
      }
    }
  }
  collect(artifacts);
  for (const filename of expected.keys()) {
    if (!found.has(filename)) throw new Error(`Missing required release archive: ${filename}`);
  }
  if (![...found].some(name => name.endsWith('.apk'))) throw new Error('Missing Android APK.');
  if (![...found].some(name => name.endsWith('.ipa') || name.endsWith('-ios-unsigned.zip'))) {
    throw new Error('Missing signed or unsigned iOS package.');
  }
  const releaseTargets = {};
  for (const filename of [...found].sort()) {
    const sha256 = checksum(path.join(output, filename));
    const target = expected.get(filename);
    if (target) releaseTargets[target] = { url: `https://github.com/${repo}/releases/download/${tag}/${filename}`, sha256 };
  }
  for (const [source, destination] of [
    ['scripts/install.sh', 'install.sh'], ['scripts/install.ps1', 'install.ps1'], ['docs/agent-install.md', 'install.md'],
  ]) fs.copyFileSync(resolve(source), path.join(output, destination));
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
  } else {
    // Do not leave a stale signature from an earlier signed development run.
    for (const name of ['daemon-manifest.json.sig', 'daemon-latest.json.sig']) {
      fs.rmSync(path.join(output, name), { force: true });
    }
  }
  console.log(`Collected ${found.size} release archives/packages and wrote daemon-manifest.json plus daemon-latest.json alias.`);
} else {
  throw new Error('Expected prepare, validate-signing, validate-native, validate-tui, validate-combined, assemble, assemble-headless, publish-files or validate-update.');
}

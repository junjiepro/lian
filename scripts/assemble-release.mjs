#!/usr/bin/env node
// Release-only metadata edits and archive assembly. No downloads or publishing.
import { spawnSync } from 'node:child_process';
import { createHash, createPrivateKey, sign } from 'node:crypto';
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
function copyStarterAssets(stage) {
  fs.cpSync(resolve('plugins'), path.join(stage, 'plugins'), { recursive: true });
  if (fs.readdirSync(path.join(stage, 'plugins')).length === 0) throw new Error('No built-in plugins.');
  const spaces = resolve('spaces');
  if (fs.existsSync(spaces)) {
    file(path.join(spaces, 'index.json'));
    fs.cpSync(spaces, path.join(stage, 'spaces'), { recursive: true });
  }
}

if (command === 'prepare') {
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
    console.log(`Assembled ${filename} with only lian, liand, plugins and optional starter spaces.`);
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
  if (process.env.SIGNING_KEY_B64) {
    const seed = Buffer.from(process.env.SIGNING_KEY_B64.trim(), 'base64');
    if (seed.length !== 32) throw new Error('LIAN_RELEASE_SIGNING_KEY must encode a 32-byte Ed25519 seed.');
    const key = createPrivateKey({
      key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8',
    });
    fs.writeFileSync(path.join(output, 'daemon-manifest.json.sig'), `${sign(null, Buffer.from(body), key).toString('base64')}\n`);
    fs.copyFileSync(path.join(output, 'daemon-manifest.json.sig'), path.join(output, 'daemon-latest.json.sig'));
  }
  console.log(`Collected ${found.size} release archives/packages and wrote daemon-manifest.json plus daemon-latest.json alias.`);
} else {
  throw new Error('Expected prepare, validate-native, validate-tui, assemble, assemble-headless, publish-files or validate-update.');
}

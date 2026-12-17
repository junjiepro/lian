#!/usr/bin/env node
// Offline parsing/encoding checks only: all keys are synthetic, never authentication tests.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { validatePublishableKey, validateSupabaseUrl } from './public-config.mjs';
import { parseTag } from './release-version.mjs';
import { createSmokeRoot } from './smoke-root.mjs';

const scripts = path.dirname(fileURLToPath(import.meta.url));
const fixture = createSmokeRoot('lian-public-config-');
const python = process.platform === 'win32' ? 'python' : 'python3';
const encode = (text) => Buffer.from(text).toString('base64url');
const jwt = (payload, header = '{"alg":"HS256","typ":"JWT"}', signature = Buffer.alloc(32).toString('base64url')) =>
  `${encode(header)}.${encode(payload)}.${signature}`;
const modern = 'sb_publishable_offline_fixture';
const keyCases = [
  ['modern', modern, true],
  ['legacy anon', jwt('{"role":"anon","iss":"supabase","exp":2000000000}'), true],
  ['legacy no typ', jwt('{"role":"anon"}', '{"alg":"HS256"}'), true],
  ['opaque', 'opaque-offline-fixture', false],
  ['privileged modern', ['sb', 'secret', 'offline_fixture'].join('_'), false],
  ['privileged legacy', jwt('{"role":"service_role"}'), false],
  ['nested role', jwt('{"claims":{"role":"anon"}}'), false],
  ['nested payload', jwt('{"role":"anon","claims":{"role":"service_role"}}'), false],
  ['duplicate header', jwt('{"role":"anon"}', '{"alg":"none","alg":"HS256"}'), false],
  ['duplicate role', jwt('{"role":"service_role","role":"anon"}'), false],
  ['escaped duplicate role', jwt('{"role":"service_role","r\\u006fle":"anon"}'), false],
  ['short signature', jwt('{"role":"anon"}', undefined, Buffer.alloc(31).toString('base64url')), false],
  ['wrong algorithm', jwt('{"role":"anon"}', '{"alg":"none"}'), false],
  ['nested header', jwt('{"role":"anon"}', '{"alg":"HS256","claims":{}}'), false],
  ['nonfinite number', jwt('{"role":"anon","exp":1e999}'), false],
  ['invalid JSON', jwt('{"role":"anon",}'), false],
  ['padded base64url', `${jwt('{"role":"anon"}')}=`, false],
];
const urlCases = [
  ['https', 'https://example.supabase.co', true],
  ['local IPv4', 'http://127.0.0.1:54321', true],
  ['local IPv6', 'http://[::1]:54321', true],
  ['localhost', 'http://localhost:54321', true],
  ['prefix spoof', 'http://localhost.evil.invalid', false],
  ['userinfo spoof', 'http://127.0.0.1@evil.invalid', false],
  ['credentials', 'https://user:fixture@evil.invalid', false],
  ['backslash', 'http://localhost\\@evil.invalid', false],
  ['numeric alias', 'http://2130706433', false],
  ['remote HTTP', 'http://example.invalid', false],
  ['query', 'https://example.invalid/?', false],
  ['fragment', 'https://example.invalid/#', false],
  ['port zero', 'https://example.invalid:0', false],
  ['control', 'https://example.invalid/\u0001', false],
  ['invalid host', 'https://.example.invalid', false],
];
const baseEnv = Object.fromEntries(Object.entries(process.env).filter(([name]) =>
  ['PATH', 'SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP', 'LANG'].includes(name.toUpperCase())));
let count = 0;
let accepted = false;
function generate(kind, key, url, expected, label, extra = {}) {
  const out = path.join(fixture.path, `${kind}-${count++}`);
  const env = { ...baseEnv, LIAN_SUPABASE_ANON_KEY: key, LIAN_SUPABASE_URL: url,
    LIAN_APP_VERSION: '0.1.1', LIAN_WEB_MODE: 'cloud', LIAN_WEB_ROOT: out, ...extra };
  const command = kind === 'node' ? process.execPath : python;
  const argv = kind === 'node' ? [path.join(scripts, 'generate-web-config.mjs'), '--out', out, '--mode', extra.LIAN_WEB_MODE ?? 'cloud']
    : [path.join(scripts, '../deploy/render-config.py')];
  const result = spawnSync(command, argv, { encoding: 'utf8', env, maxBuffer: 256 * 1024 });
  if (result.error) throw result.error;
  assert.equal(result.status === 0, expected, `${kind}: ${label} (exit=${result.status})`);
  if (!expected) assert.equal(fs.existsSync(out), false, `${kind}: rejected input wrote configuration`);
  else {
    const api = fs.readFileSync(path.join(out, 'api/lian-config.json'), 'utf8');
    assert.equal(api, fs.readFileSync(path.join(out, '.well-known/lian-cloud.json'), 'utf8'));
    const config = JSON.parse(api);
    assert.equal(config.supabase_anon_key, kind === 'node' && extra.LIAN_WEB_MODE === 'local' ? undefined : key);
    if (extra.LIAN_DEFAULT_LOCALE) assert.equal(config.default_locale, extra.LIAN_DEFAULT_LOCALE);
    if (extra.LIAN_UPDATE_MANIFEST_URL) assert.equal(config.update_manifest_url, extra.LIAN_UPDATE_MANIFEST_URL);
    if (kind === 'node') for (const name of ['_headers', 'install.sh', 'install.ps1', 'install.md']) assert.ok(fs.statSync(path.join(out, name)).isFile());
  }
}
try {
  for (const [label, key, expected] of keyCases) {
    assert.equal((() => { try { validatePublishableKey(key); return true; } catch { return false; } })(), expected, label);
    for (const kind of ['node', 'python']) generate(kind, key, 'https://example.supabase.co', expected, label);
  }
  for (const [label, url, expected] of urlCases) {
    assert.equal((() => { try { validateSupabaseUrl(url); return true; } catch { return false; } })(), expected, label);
    for (const kind of ['node', 'python']) generate(kind, modern, url, expected, label);
  }
  for (const kind of ['node', 'python']) {
    generate(kind, modern, 'https://example.supabase.co', true, 'JSON encoding', {
      LIAN_DEFAULT_LOCALE: 'en"\\\t\u0001', LIAN_UPDATE_MANIFEST_URL: 'https://example.invalid/a"\\b\t\u0001',
    });
    generate(kind, '', '', true, 'manual local configuration', { LIAN_WEB_MODE: 'local' });
  }
  assert.equal(parseTag('v0.1.1+build-with-hyphen').prerelease, false);
  assert.equal(parseTag('v0.1.1-rc.1+build').prerelease, true);
  for (const tag of ['v01.1.1', 'v0.1.1-01', 'v0.1.1-rc.01', 'v0.1.1;echo', '0.1.1']) assert.throws(() => parseTag(tag));
  accepted = true;
  console.log(`PASS: ${keyCases.length} synthetic key cases, ${urlCases.length} URL cases, Node/container parity, JSON encoding, manual local config and strict tag parsing.`);
  console.log('Scope: offline format/claims only; no cryptographic JWT verification, project access, signing or deployment.');
} finally {
  try {
    if (accepted) fixture.dispose(python);
    else console.error(`Retained failed public-config fixture: ${fixture.path}`);
  } finally { fixture.close(); }
}

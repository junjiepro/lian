#!/usr/bin/env node
// Bounded diagnostics and exact exit codes, using only naturally exiting synthetic children.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { redact } from './ci-utils.mjs';
import { createSmokeRoot } from './smoke-root.mjs';

const fixture = createSmokeRoot('lian-ci-diagnostics-');
const python = process.platform === 'win32' ? 'python' : 'python3';
const secret = 'offline-diagnostic-credential';
const shortSecret = 'zqx';
const jwt = [Buffer.from('{"alg":"HS256"}').toString('base64url'),
  Buffer.from('{"role":"anon"}').toString('base64url'), Buffer.alloc(32).toString('base64url')].join('.');
const old = process.env.CI_SMOKE_TOKEN;
const oldShort = process.env.CI_SMOKE_SECRET;
process.env.CI_SMOKE_TOKEN = secret;
process.env.CI_SMOKE_SECRET = shortSecret;
let accepted = false;
try {
  const unsafe = `\x1b[31m${secret}\x1b[0m ${shortSecret} Bearer fixture-bearer ${jwt}\n` +
    `Cookie: session=fixture-cookie\nhttps://private-fixture.pages.dev/path?token=fixture-token\n` +
    `private-fixture.vercel.app private-fixture.supabase.co {"api_key":"fixture-key"}`;
  const safe = redact(unsafe);
  for (const value of [secret, shortSecret, jwt, 'fixture-bearer', 'fixture-cookie', 'fixture-token', 'fixture-key', 'private-fixture', '\x1b']) {
    assert.equal(safe.includes(value), false, 'Public diagnostic leaked a synthetic protected value');
  }
  const multiline = 'offline-line-one\noffline-line-two';
  const beforeMultiline = process.env.CI_SMOKE_SIGNING_KEY;
  try {
    process.env.CI_SMOKE_SIGNING_KEY = multiline;
    for (const value of ['offline-line-one', 'offline-line-two', multiline.replace(/\s+/g, '')]) {
      assert.equal(redact(value).includes(value), false, 'Multiline credential fragment leaked');
    }
  } finally {
    if (beforeMultiline === undefined) delete process.env.CI_SMOKE_SIGNING_KEY;
    else process.env.CI_SMOKE_SIGNING_KEY = beforeMultiline;
  }
  assert.ok(redact('stage=acl.apply pid=42 reaped=true hresult=80070005').includes('hresult=80070005'));
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) =>
    ['PATH', 'SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP', 'LANG'].includes(name.toUpperCase())));
  Object.assign(env, { GITHUB_ACTIONS: 'true', CI_SMOKE_TOKEN: secret, CI_SMOKE_SECRET: shortSecret,
    GITHUB_STEP_SUMMARY: path.join(fixture.path, 'summary.md') });
  const step = fileURLToPath(new URL('./ci-step.mjs', import.meta.url));
  const code = `process.stdout.write(${JSON.stringify(unsafe + '\n::error::synthetic-child-command\nWindows 生命周期\n')}); process.stdout.write('x'.repeat(200000) + String.fromCharCode(10)); process.stderr.write(${JSON.stringify('native stage=acl.apply hresult=80070005\n')}); process.exitCode=7;`;
  const failed = spawnSync(process.execPath, [step, '--stage', 'smoke.failure', '--', process.execPath, '-e', code],
    { encoding: 'utf8', env, maxBuffer: 256 * 1024 });
  assert.equal(failed.status, 7, 'Wrapper changed the child exit code');
  const output = failed.stdout + failed.stderr + fs.readFileSync(env.GITHUB_STEP_SUMMARY, 'utf8');
  for (const value of [secret, shortSecret, jwt, 'fixture-bearer', 'fixture-cookie', 'private-fixture']) assert.equal(output.includes(value), false);
  assert.ok(failed.stdout.includes('Windows 生命周期'), 'UTF-8 diagnostics were corrupted');
  assert.ok(failed.stdout.startsWith('::stop-commands::'));
  const nonce = failed.stdout.split('\n')[0].split('::stop-commands::')[1];
  assert.ok(failed.stdout.indexOf(`::${nonce}::`) > failed.stdout.indexOf('synthetic-child-command'));
  assert.ok(failed.stderr.includes('title=smoke.failure'));
  assert.ok(failed.stderr.length < 1600, 'Public annotation exceeded the bound');
  const passed = spawnSync(process.execPath, [step, '--stage', 'smoke.success', '--', process.execPath, '-e', 'process.stdout.write("done\\n")'],
    { encoding: 'utf8', env, maxBuffer: 65536 });
  assert.equal(passed.status, 0);
  assert.ok(fs.readFileSync(env.GITHUB_STEP_SUMMARY, 'utf8').includes('**smoke.success**: passed'));
  accepted = true;
  console.log('PASS: credential/URL/header redaction, short-value redaction, UTF-8, bounded annotation, stop-commands ordering and exact exit 7/0.');
} finally {
  if (old === undefined) delete process.env.CI_SMOKE_TOKEN; else process.env.CI_SMOKE_TOKEN = old;
  if (oldShort === undefined) delete process.env.CI_SMOKE_SECRET; else process.env.CI_SMOKE_SECRET = oldShort;
  try {
    if (accepted) fixture.dispose(python);
    else console.error(`Retained failed diagnostic fixture: ${fixture.path}`);
  } finally { fixture.close(); }
}

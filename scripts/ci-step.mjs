#!/usr/bin/env node
// Preserve command failure and bounded public diagnostics; never force-kill on timeout.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { annotation, redact, summary } from './ci-utils.mjs';

const args = process.argv.slice(2);
const divider = args.indexOf('--');
assert.ok(divider === 2 && args[0] === '--stage', 'Usage: ci-step.mjs --stage <id> -- <command> [args]');
const stage = args[1];
assert.match(stage, /^[a-z0-9][a-z0-9._-]{0,79}$/);
const [executable, ...argv] = args.slice(divider + 1);
assert.ok(executable, 'A command is required.');
const began = Date.now();
const nonce = randomUUID();
if (process.env.GITHUB_ACTIONS === 'true') console.log(`::stop-commands::${nonce}`);
let tail = '';
const capture = (stream, destination) => {
  stream.setEncoding('utf8');
  let pending = '';
  const write = (line) => {
    const safe = redact(line).slice(0, 8192);
    tail = (tail + safe + '\n').slice(-32768);
    destination.write(safe + '\n');
  };
  stream.on('data', (chunk) => {
    pending += chunk;
    let end;
    while ((end = pending.indexOf('\n')) >= 0) {
      write(pending.slice(0, end)); pending = pending.slice(end + 1);
    }
    if (pending.length > 65536) { write(pending); pending = ''; }
  });
  stream.on('end', () => { if (pending) write(pending); });
};
const child = spawn(executable, argv, { stdio: ['ignore', 'pipe', 'pipe'] });
capture(child.stdout, process.stdout);
// One ordered stream keeps stop-commands active until every child line is written.
capture(child.stderr, process.stdout);
let spawnError;
child.on('error', (error) => { spawnError = error.code ?? 'spawn-failed'; });
child.on('close', (code, signal) => {
  if (process.env.GITHUB_ACTIONS === 'true') console.log(`::${nonce}::`);
  const state = `command=${path.basename(executable)} exit=${code} signal=${signal ?? 'none'} elapsed_ms=${Date.now() - began}`;
  if (spawnError || code !== 0) {
    const detail = tail.split('\n').filter((line) => line.trim()).slice(-10).join(' | ');
    const failure = `${state}${spawnError ? ` spawn=${spawnError}` : ''}${detail ? ` | ${detail}` : ''}`;
    annotation(stage, failure);
    summary(stage, 'failed', failure);
    process.exitCode = Number.isInteger(code) && code > 0 && code <= 255 ? code : 1;
  } else {
    console.log(`[${stage}] passed (${state})`);
    summary(stage, 'passed', state);
  }
});

#!/usr/bin/env node
// Resolve source once. Never create tags, sign, publish, or deploy here.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { parseTag } from './release-version.mjs';

const [mode] = process.argv.slice(2);
const git = (...args) => {
  const result = spawnSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  assert.equal(result.status, 0, 'Unable to verify workflow source.');
  return result.stdout.trim();
};
const output = (values) => {
  for (const [name, value] of Object.entries(values)) {
    assert.match(String(value), /^[A-Za-z0-9.+_-]+$/);
    if (process.env.GITHUB_OUTPUT) fs.appendFileSync(process.env.GITHUB_OUTPUT, `${name}=${value}\n`);
  }
  console.log(`Source verified: commit=${values.commit} publish=${values.publish ?? false} allowed=${values.allowed ?? true}`);
};
const head = git('rev-parse', 'HEAD');
assert.match(head, /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/);
if (mode === 'release') {
  const version = parseTag(process.env.RELEASE_TAG);
  const requested = process.env.PUBLISH_RELEASE ?? 'false';
  assert.ok(['true', 'false'].includes(requested), 'Publication selection must be an explicit boolean.');
  const publish = requested === 'true';
  const ref = `refs/tags/${version.tag}`;
  const lookup = spawnSync('git', ['show-ref', '--verify', '--quiet', ref]);
  assert.ok([0, 1].includes(lookup.status), 'Unable to verify release tag existence.');
  const exists = lookup.status === 0;
  assert.ok(!publish || exists, 'Official publication requires an existing exact release tag.');
  const commit = exists ? git('rev-parse', `${ref}^{commit}`) : head;
  if (process.env.GITHUB_EVENT_NAME === 'push') {
    assert.equal(process.env.GITHUB_REF, ref, 'Tag event/source mismatch.');
    assert.equal(commit, head, 'Tag changed since this push event; refusing a different source.');
  }
  output({ commit, version: version.version, prerelease: version.prerelease, publish });
} else if (mode === 'verify-publication') {
  parseTag(process.env.RELEASE_TAG);
  assert.equal(process.env.PUBLISH_RELEASE, 'true', 'Final tag verification is only for explicit publication.');
  assert.equal(process.env.RELEASE_SOURCE_SHA, head, 'Publication checkout differs from the resolved source.');
  const ref = `refs/tags/${process.env.RELEASE_TAG}`;
  const lines = git('ls-remote', '--tags', 'origin', ref, `${ref}^{}`).split('\n').filter(Boolean);
  const refs = new Map(lines.map((line) => line.split(/\s+/)));
  const remote = [...refs].find(([, name]) => name === `${ref}^{}`)?.[0]
    ?? [...refs].find(([, name]) => name === ref)?.[0];
  assert.equal(remote, head, 'Remote release tag changed; refusing to publish assets for a different source.');
  console.log('Final remote tag still matches the immutable publication source.');
} else if (mode === 'cloud') {
  const branch = process.env.PRODUCTION_BRANCH || 'main';
  let version;
  if (process.env.GITHUB_REF_TYPE === 'tag') {
    version = parseTag(process.env.GITHUB_REF_NAME);
    if (version.prerelease) {
      output({ commit: head, allowed: false, version: version.version });
      console.log('Prerelease tags do not deploy production Cloud Web or migrations.');
      process.exit(0);
    }
    assert.equal(git('rev-parse', `refs/tags/${version.tag}^{commit}`), head, 'Tag checkout/source mismatch.');
    const ancestry = spawnSync('git', ['merge-base', '--is-ancestor', head, `refs/remotes/origin/${branch}`]);
    assert.equal(ancestry.status, 0, 'Production tag source must belong to the default branch.');
  } else {
    assert.equal(process.env.GITHUB_REF, `refs/heads/${branch}`, 'Manual production deployment requires the default branch.');
    version = parseTag(`v${JSON.parse(fs.readFileSync('app/nsh.json', 'utf8')).version}`);
    assert.ok(!version.prerelease, 'Manual production deployment requires a stable app version.');
  }
  output({ commit: head, allowed: true, version: version.version });
} else {
  throw new Error('Expected release or cloud source policy.');
}

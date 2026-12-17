import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

// Hold creation-time directory identities. Never reconstruct cleanup authority later.
export function createSmokeRoot(prefix) {
  const parent = fs.realpathSync(os.tmpdir());
  const unix = process.platform !== 'win32';
  const flags = fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW;
  let parentFd, rootFd, root, parentStat, rootStat;
  const marker = randomUUID();
  try {
    if (unix) { parentFd = fs.openSync(parent, flags); parentStat = fs.fstatSync(parentFd, { bigint: true }); }
    root = fs.mkdtempSync(path.join(parent, prefix));
    if (unix) {
      rootFd = fs.openSync(root, flags);
      rootStat = fs.fstatSync(rootFd, { bigint: true });
      if (rootStat.uid !== BigInt(process.geteuid()) || (rootStat.mode & 0o777n) !== 0o700n) throw new Error('Unsafe smoke root ownership or mode.');
    }
    fs.writeFileSync(path.join(root, '.lian-smoke-root'), marker, { flag: 'wx', mode: 0o600 });
    if (unix) {
      const named = fs.lstatSync(root, { bigint: true });
      if (!named.isDirectory() || named.dev !== rootStat.dev || named.ino !== rootStat.ino) throw new Error('Smoke root name changed during creation.');
    }
  } catch (error) {
    if (rootFd !== undefined) fs.closeSync(rootFd);
    if (parentFd !== undefined) fs.closeSync(parentFd);
    throw error; // Partial/unknown roots are retained, never recursively removed by path.
  }
  let closed = false;
  return {
    path: root,
    dispose(python) {
      if (closed) throw new Error('Smoke root authority is already closed.');
      if (!unix) {
        console.log(`Retained Windows smoke fixture after verified process exit: ${root}`);
        return false; // No path-only recursive deletion on a platform without dir_fd.
      }
      const helper = fileURLToPath(new URL('./clean-smoke-root.py', import.meta.url));
      const result = spawnSync(python, [helper, path.basename(root), marker,
        String(parentStat.dev), String(parentStat.ino), String(rootStat.dev), String(rootStat.ino)], {
        stdio: ['ignore', 'pipe', 'pipe', parentFd, rootFd], encoding: 'utf8', maxBuffer: 4096,
      });
      if (result.error || result.status !== 0) throw new Error('Smoke root disposal is unverified; retain its original directory.');
      console.log(`Disposed verified fixture contents; retained empty outer root: ${root}`);
      return true;
    },
    close() {
      if (!closed && unix) { fs.closeSync(rootFd); fs.closeSync(parentFd); }
      closed = true;
    },
  };
}

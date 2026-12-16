#!/usr/bin/env python3
"""Real Linux archive/assets fixture; run only with coordinator-accepted Rust binaries."""
import argparse
import fcntl
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import selectors
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import time

TARGET = 'x86_64-unknown-linux-gnu'
TAG = 'v0.1.1'
BASENAME = f'lian-headless-{TAG}-{TARGET}'
MAX_ARCHIVE = 32 * 1024 * 1024
MAX_UNPACKED = 128 * 1024 * 1024
MAX_BINARY = 16 * 1024 * 1024


def require_single_threaded():
    if sys.platform != 'linux' or threading.get_native_id() != os.getpid():
        raise RuntimeError('Fixture child preexec setup requires the single-threaded Linux main thread.')
    with os.scandir('/proc/self/task') as tasks:
        if next(tasks, None) is None or next(tasks, None) is not None:
            raise RuntimeError('Fixture child preexec setup refuses additional native/Python threads.')


def read_fd(fd, path, limit):
    before = os.fstat(fd)
    if not stat.S_ISREG(before.st_mode) or before.st_size > limit:
        raise ValueError('Expected a bounded regular input file.')
    chunks, count = [], 0
    while True:
        chunk = os.read(fd, min(64 * 1024, limit + 1 - count))
        if not chunk:
            break
        count += len(chunk)
        if count > limit:
            raise ValueError('Input grew beyond its snapshot bound.')
        chunks.append(chunk)
    after = os.fstat(fd)
    if (before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (after.st_size, after.st_mtime_ns, after.st_ctime_ns) or count != before.st_size:
        raise ValueError('Input changed during its bounded snapshot.')
    data = b''.join(chunks)
    identity = {'path': os.path.abspath(path), 'bytes': count, 'sha256': hashlib.sha256(data).hexdigest(),
                'device': before.st_dev, 'inode': before.st_ino}
    return data, identity


def snapshot(path, limit):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        return read_fd(fd, path, limit)
    finally:
        os.close(fd)


def process_start(pid):
    with open(f'/proc/{pid}/stat', 'rb') as stream:
        text = stream.read(4097)
    if len(text) > 4096:
        raise RuntimeError('Unexpected process identity size.')
    fields = text.rsplit(b')', 1)[1].split()
    return fields[19].decode('ascii'), fields[0]


class OwnedChild:
    def __init__(self, process, executable):
        self.process, self.executable = process, executable
        self.pidfd, self.start = None, None
        self.known, self.reaped = False, False

    def pin(self):
        self.pidfd = os.pidfd_open(self.process.pid)
        self.start, _ = process_start(self.process.pid)
        self.known = True

    def poll(self):
        result = self.process.poll()
        if result is not None:
            self.reaped = True
        return result

    def wait(self, timeout):
        result = self.process.wait(timeout=timeout)
        self.reaped = True
        return result

    def stop(self, require_zero=False):
        if self.poll() is None:
            if not self.known or self.pidfd is None:
                raise RuntimeError('Child identity is unknown; preserve fixture state.')
            try:
                start, state = process_start(self.process.pid)
                if start != self.start:
                    raise RuntimeError('Captured process start changed.')
                if state != b'Z':
                    executable = os.stat(f'/proc/{self.process.pid}/exe')
                    if (executable.st_dev, executable.st_ino) != self.executable:
                        raise RuntimeError('Captured executable identity changed.')
                    signal.pidfd_send_signal(self.pidfd, signal.SIGINT)
            except ProcessLookupError:
                pass  # The pinned process exited, not a replacement PID.
            except Exception:
                self.known = False
                raise
            self.wait(8)  # No terminate/kill fallback; preserve state on incomplete cleanup.
        if require_zero and self.process.returncode != 0:
            raise RuntimeError('Owned daemon did not shut down gracefully with exit 0.')

    def collect(self):
        buffers = {'stdout': bytearray(), 'stderr': bytearray()}
        limits = {'stdout': 512 * 1024, 'stderr': 64 * 1024}
        deadline = time.monotonic() + 10
        with selectors.DefaultSelector() as selector:
            for name in buffers:
                selector.register(getattr(self.process, name), selectors.EVENT_READ, name)
            while selector.get_map():
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise RuntimeError('Archived CLI exceeded its bounded query deadline.')
                for key, _ in selector.select(min(remaining, 0.1)):
                    chunk = os.read(key.fd, 4096)
                    if not chunk:
                        selector.unregister(key.fileobj)
                        continue
                    name = key.data
                    if len(buffers[name]) + len(chunk) > limits[name]:
                        raise RuntimeError('Archived CLI exceeded its output bound.')
                    buffers[name].extend(chunk)
        self.wait(max(0.01, deadline - time.monotonic()))
        return bytes(buffers['stdout'])


class OwnedRoot:
    def __init__(self):
        parent = Path(tempfile.gettempdir()).resolve()
        self.path = Path(tempfile.mkdtemp(prefix='lian-w3b-assets-', dir=parent))
        created = os.stat(self.path, follow_symlinks=False)
        self.identity = (created.st_dev, created.st_ino)
        self.parent_fd = os.open(parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        self.fd = os.open(self.path.name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=self.parent_fd)
        self.children = []
        if not self.owned() or os.listdir(self.fd):
            raise RuntimeError('New fixture root identity is unverified; preserve it.')

    def owned(self):
        captured = os.fstat(self.fd)
        try:
            named = os.stat(self.path.name, dir_fd=self.parent_fd, follow_symlinks=False)
        except FileNotFoundError:
            return False
        return (stat.S_ISDIR(captured.st_mode) and stat.S_ISDIR(named.st_mode)
                and captured.st_uid == os.geteuid() and stat.S_IMODE(captured.st_mode) == 0o700
                and (captured.st_dev, captured.st_ino) == self.identity == (named.st_dev, named.st_ino))

    def spawn(self, program, arguments, cwd, env, expected_hash, capture=False):
        require_single_threaded()
        if not self.owned():
            raise RuntimeError('Fixture root changed; preserve state without launching more children.')
        fd = os.open(program, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        leased, broken, child = False, False, None
        previous_mask, previous_handler = None, None

        def lease_break(_signal, _frame):
            nonlocal broken
            broken = True  # Never throw between a successful exec and child registration.

        def child_cloexec():
            # Keep the real ELF FD for path resolution, then close only the child's copy on exec.
            flags = fcntl.fcntl(fd, fcntl.F_GETFD)
            fcntl.fcntl(fd, fcntl.F_SETFD, flags | fcntl.FD_CLOEXEC)

        def require_lease():
            try:
                if (broken or signal.SIGIO in signal.sigpending()
                        or fcntl.fcntl(fd, fcntl.F_GETLEASE) != fcntl.F_RDLCK
                        or time.monotonic() > deadline):
                    raise RuntimeError('Executable read lease broke or exceeded its five-second window; refuse execution evidence.')
            except Exception:
                if child is not None:
                    child.known = False
                raise

        try:
            # Block/drain SIGIO, not its default termination; the child still executes this real inode.
            previous_mask = signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGIO})
            previous_handler = signal.getsignal(signal.SIGIO)
            signal.signal(signal.SIGIO, lease_break)
            fcntl.fcntl(fd, fcntl.F_SETOWN, os.getpid())
            deadline = time.monotonic() + 5
            fcntl.fcntl(fd, fcntl.F_SETLEASE, fcntl.F_RDLCK)  # Unsupported or already-writable files fail closed.
            leased = True
            require_lease()
            executable_bytes, executable = read_fd(fd, program, MAX_BINARY)
            if executable['sha256'] != expected_hash:
                raise RuntimeError('Private executable does not match the verified archive.')
            if not executable_bytes.startswith(b'\x7fELF'):
                raise RuntimeError('Fixture exec requires a real ELF binary, not a script or executable wrapper.')
            require_single_threaded()
            require_lease()
            os.lseek(fd, 0, os.SEEK_SET)
            pipe = subprocess.PIPE if capture else subprocess.DEVNULL
            process = subprocess.Popen([str(program), *arguments], executable=f'/proc/self/fd/{fd}',
                                       pass_fds=(fd,), preexec_fn=child_cloexec, cwd=cwd, env=env,
                                       stdin=subprocess.DEVNULL, stdout=pipe, stderr=pipe)
            child = OwnedChild(process, (executable['device'], executable['inode']))
            self.children.append(child)  # Register before any pinning or post-exec lease check can throw.
            child.pin()
            require_lease()  # Popen has acknowledged exec; never accept an auto-broken lease.
            return child
        finally:
            try:
                if leased:
                    try:
                        fcntl.fcntl(fd, fcntl.F_SETLEASE, fcntl.F_UNLCK)
                    except Exception:
                        if child is not None:
                            child.known = False
                        raise
            finally:
                try:
                    # Exec already closed the child's duplicate; close drops the lease even if F_UNLCK failed.
                    os.close(fd)
                finally:
                    if previous_mask is not None:
                        try:
                            # After unlock/close, this FD cannot produce more notifications; SIGIO coalesces.
                            for _ in range(8):
                                if signal.sigtimedwait({signal.SIGIO}, 0) is None:
                                    break
                        finally:
                            try:
                                if previous_handler is not None:
                                    signal.signal(signal.SIGIO, previous_handler)
                            finally:
                                signal.pthread_sigmask(signal.SIG_SETMASK, previous_mask)

    def close(self):
        cleaned = False
        try:
            if any(not child.known or not child.reaped for child in self.children):
                raise RuntimeError('A child is unreaped or identity-unknown.')
            if not self.owned() or not shutil.rmtree.avoids_symlink_attacks:
                raise RuntimeError('Fixture root identity or FD-safe cleanup is unavailable.')
            entries = os.listdir(self.fd)
            if len(entries) > 128:
                raise RuntimeError('Unexpected fixture root inventory.')
            for entry in entries:
                if not self.owned():
                    raise RuntimeError('Fixture root changed during cleanup.')
                mode = os.stat(entry, dir_fd=self.fd, follow_symlinks=False).st_mode
                if stat.S_ISDIR(mode):
                    shutil.rmtree(entry, dir_fd=self.fd)
                else:
                    os.unlink(entry, dir_fd=self.fd)
            if not self.owned() or os.listdir(self.fd):
                raise RuntimeError('Fixture root is not verified empty.')
            cleaned = True
            print(f'Empty outer fixture directory retained (FD-bound cleanup): {self.path}')
        except Exception:
            print(f'Fixture state retained or relocated; no unsafe cleanup: {self.path}', file=sys.stderr)
        finally:
            for child in self.children:
                if child.pidfd is not None:
                    os.close(child.pidfd)
            os.close(self.fd)
            os.close(self.parent_fd)
        return cleaned


def extract(archive, destination, bins, owner):
    if archive.name != BASENAME + '.tar.gz':
        raise ValueError('Pass the matching actual Linux headless archive.')
    sidecar_bytes, sidecar_identity = snapshot(archive.with_name(archive.name + '.sha256'), 66)
    if not re.fullmatch(rb'[a-f0-9]{64}(?:\r?\n)?', sidecar_bytes):
        raise ValueError('Expected one validated digest-only sidecar.')
    archive_bytes, archive_identity = snapshot(archive, MAX_ARCHIVE)
    if archive_identity['sha256'] != sidecar_bytes[:64].decode('ascii'):
        raise ValueError('Actual headless archive snapshot checksum failed.')
    # Decompress the hashed snapshot in bounded chunks to an anonymous file, never reopen the path.
    with tempfile.TemporaryFile() as unpacked, gzip.GzipFile(fileobj=io.BytesIO(archive_bytes), mode='rb') as compressed:
        total = 0
        while True:
            chunk = compressed.read(min(64 * 1024, MAX_UNPACKED + 1 - total))
            if not chunk:
                break
            total += len(chunk)
            if total > MAX_UNPACKED:
                raise ValueError('Archive decompression exceeds 128 MiB.')
            unpacked.write(chunk)
        unpacked.seek(0)
        with tarfile.open(fileobj=unpacked, mode='r:') as bundle:
            members, inventory_bytes = [], 0
            while True:
                member = bundle.next()
                if member is None:
                    break
                if len(members) >= 4096:
                    raise ValueError('Archive exceeds 4096 inventory entries.')
                inventory_bytes += member.size
                if member.size < 0 or inventory_bytes > MAX_UNPACKED:
                    raise ValueError('Archive inventory exceeds 128 MiB.')
                name = member.name.replace('\\', '/')
                path = PurePosixPath(name)
                if len(name.encode('utf8')) > 2048 or path.is_absolute() or '..' in path.parts or any(':' in part for part in path.parts):
                    raise ValueError('Unsafe or oversized archive name.')
                if not path.parts or path.parts[0] != BASENAME or not (member.isfile() or member.isdir()):
                    raise ValueError('Unexpected archive root, link or special file.')
                members.append(member)
            if not owner.owned() or os.path.lexists(destination):
                raise RuntimeError('Extraction destination is not a fresh verified fixture path.')
            bundle.extractall(destination, members=members, filter='data')
    stage = destination / BASENAME
    if sorted(path.name for path in stage.iterdir()) != ['lian', 'liand', 'plugins', 'spaces']:
        raise ValueError('Headless archive does not have the exact four-component root.')
    identities = {}
    for name in ('lian', 'liand'):
        _, archived = snapshot(stage / name, MAX_BINARY)
        _, accepted = snapshot(bins / name, MAX_BINARY)
        if (archived['sha256'], archived['bytes']) != (accepted['sha256'], accepted['bytes']):
            raise ValueError('Archived binary does not match the coordinator accepted snapshot.')
        archived['relative_path'] = f'{BASENAME}/{name}'
        identities[name] = {'archived': archived, 'accepted': accepted}
    sidecar_identity['digest_only_text'] = sidecar_bytes.decode('ascii')
    return stage, identities, archive_identity, sidecar_identity


def copy_assets(stage, destination, name=None):
    destination.mkdir(parents=True, exist_ok=True)
    for item in ('plugins', 'spaces'):
        shutil.copytree(stage / item, destination / item)
    if name:
        for path in (destination / 'plugins/demo-rpc.toml', destination / 'spaces/pr-review-studio/space.toml'):
            data, _ = snapshot(path, 64 * 1024)
            text, count = re.subn(r'^name = .*$', f'name = "{name}"', data.decode(), count=1, flags=re.M)
            if count != 1:
                raise ValueError('Fixture manifest does not match the accepted package.')
            path.write_text(text)


def scenario(owner, stage, kind, space_ids, identities):
    if not owner.owned():
        raise RuntimeError('Fixture root changed before case setup.')
    root = owner.path / kind
    home, data, cwd = root / 'home', root / 'data', root / 'unrelated-cwd'
    prefix, binary = root / 'prefix', root / 'prefix/bin'
    for directory in (home, data, cwd, binary):
        directory.mkdir(parents=True)
    for name in ('lian', 'liand'):
        shutil.copy2(stage / name, binary / name)
    share = prefix / 'share/lian'
    copy_assets(stage, share)
    env = {'PATH': '/usr/bin:/bin', 'LANG': 'C.UTF-8', 'HOME': str(home), 'USERPROFILE': str(home),
           'XDG_DATA_HOME': str(home / 'share'), 'XDG_CONFIG_HOME': str(home / 'config'), 'XDG_STATE_HOME': str(home / 'state'),
           'APPDATA': str(home / 'appdata'), 'LOCALAPPDATA': str(home / 'localappdata'),
           'LIAN_DATA_DIR': str(data), 'LIAN_HOST': '127.0.0.1', 'LIAN_PORT': '0', 'LIAN_NO_DISCOVERY': '1',
           'CLAUDE_CONFIG_DIR': str(home / 'claude'), 'CODEX_HOME': str(home / 'codex'),
           'ORCA_HOME': str(home / 'orca'), 'OPENCODE_DATA_DIR': str(home / 'opencode')}
    expected, expected_name, expected_space = share, 'Demo L2 RPC Plugin', 'PR Review Studio'
    if kind != 'share':
        copy_assets(stage, cwd, 'CWD lower priority')
        adjacent = root / 'adjacent-assets'
        copy_assets(stage, adjacent, 'Executable priority')
        for item in ('plugins', 'spaces'):
            shutil.copytree(adjacent / item, binary / item)
        expected, expected_name, expected_space = binary, 'Executable priority', 'Executable priority'
    if kind in ('env', 'user'):
        external = root / 'explicit-assets'
        copy_assets(stage, external, 'Environment priority')
        env['LIAN_BUILTIN_PLUGINS_DIR'], env['LIAN_BUILTIN_SPACES_DIR'] = str(external / 'plugins'), str(external / 'spaces')
        expected, expected_name, expected_space = external, 'Environment priority', 'Environment priority'
    retained = {}
    if kind == 'user':
        user = root / 'user-assets'
        copy_assets(stage, user, 'Owned user remix')
        (data / 'plugins').mkdir()
        (data / 'spaces/pr-review-studio').mkdir(parents=True)
        for source, target in ((user / 'plugins/demo-rpc.toml', data / 'plugins/demo-rpc.toml'),
                               (user / 'spaces/pr-review-studio/space.toml', data / 'spaces/pr-review-studio/space.toml')):
            shutil.copy2(source, target)
            retained[target] = snapshot(target, 64 * 1024)[1]['sha256']
        expected_name, expected_space = 'Owned user remix', 'Owned user remix'
    child = owner.spawn(binary / 'liand', [], cwd, env, identities['liand']['archived']['sha256'])
    try:
        deadline, info = time.monotonic() + 12, None
        while time.monotonic() < deadline:
            if child.poll() is not None:
                raise RuntimeError('Owned daemon exited during fixture startup.')
            try:
                metadata, _ = snapshot(data / 'daemon.json', 16 * 1024)
                candidate = json.loads(metadata)
                if candidate['pid'] != child.process.pid or candidate['host'] != '127.0.0.1' or candidate['version'] != '0.1.1':
                    raise RuntimeError('Private metadata does not match the pinned child.')
                with socket.create_connection(('127.0.0.1', candidate['port']), timeout=0.5):
                    pass
                info = candidate
                break
            except (FileNotFoundError, json.JSONDecodeError, ConnectionError, TimeoutError):
                time.sleep(0.03)
        if info is None:
            raise RuntimeError('Owned daemon exceeded its startup deadline.')
        url, queries = f"http://127.0.0.1:{info['port']}", []

        def cli(arguments):
            argv = ['--data-dir', str(data), '--url', url, *arguments]
            query = owner.spawn(binary / 'lian', argv, cwd, env, identities['lian']['archived']['sha256'], capture=True)
            try:
                stdout = query.collect()
                if query.process.returncode != 0:
                    raise RuntimeError('Archived CLI fixture query failed.')
                value = json.loads(stdout)
                queries.append({'argv': [str(binary / 'lian'), *argv], 'cwd': str(cwd), 'exit_code': query.process.returncode,
                                'pidfd_pinned': True, 'captured_start_ticks': query.start})
                return value
            finally:
                query.stop()
                for stream in (query.process.stdout, query.process.stderr):
                    stream.close()

        plugins = {item['id']: item for item in cli(['plugin', 'list', '--json'])}
        spaces = {item['manifest']['id']: item for item in cli(['space', 'list', '--json'])}
        if set(plugins) != {'plugin.demo-rpc', 'cli.git-status'} or set(spaces) != set(space_ids):
            raise RuntimeError('Registered plugins or eight starter Space IDs do not match the package.')
        expected_plugin = data / 'plugins/demo-rpc.toml' if kind == 'user' else expected / 'plugins/demo-rpc.toml'
        expected_dir = data / 'spaces/pr-review-studio' if kind == 'user' else expected / 'spaces/pr-review-studio'
        demo, review = plugins['plugin.demo-rpc'], spaces['pr-review-studio']
        if demo['name'] != expected_name or Path(demo['path']).resolve() != expected_plugin.resolve():
            raise RuntimeError('User/env/executable/share plugin precedence failed.')
        if review['manifest']['name'] != expected_space or Path(review['path']).resolve() != expected_dir.resolve():
            raise RuntimeError('User/env/executable/share Space precedence failed.')
        if review['builtin'] != (kind != 'user') or any(item.get('last_error') for item in spaces.values()):
            raise RuntimeError('User-remix/builtin classification or Space validation failed.')
        result = {'scenario': kind, 'owned_synthetic_inputs': True,
                  'daemon_command': {'argv': [str(binary / 'liand')], 'cwd': str(cwd), 'environment': env}, 'case_commands': queries,
                  'asset_layout': {'binary_dir': str(binary), 'prefix_share': str(share),
                                   'executable_adjacent': str(binary) if kind != 'share' else None,
                                   'explicit_environment': str(root / 'explicit-assets') if kind in ('env', 'user') else None,
                                   'user_data': str(data) if kind == 'user' else None},
                  'expected_layer': kind, 'registered_plugin_ids': sorted(plugins), 'starter_spaces': len(spaces),
                  'plugin_precedence': 'passed', 'space_precedence': 'passed'}
    finally:
        child.stop(require_zero=True)
    if any(snapshot(path, 64 * 1024)[1]['sha256'] != digest for path, digest in retained.items()):
        raise RuntimeError('Owned user plugin/Space files changed during discovery.')
    result.update(graceful_owned_shutdown=True, pidfd_pinned=True, captured_start_ticks=child.start,
                  user_files_retained=True if retained else None)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True, help='Coordinator-accepted lian/liand directory')
    parser.add_argument('--headless', type=Path, required=True, help='Fresh actual Linux headless archive')
    parser.add_argument('--out', type=Path, required=True, help='Fresh local evidence JSON file')
    args = parser.parse_args()
    if (sys.platform != 'linux' or not hasattr(os, 'pidfd_open') or not hasattr(signal, 'pidfd_send_signal')
            or not all(hasattr(fcntl, name) for name in ('F_SETLEASE', 'F_GETLEASE', 'F_SETOWN', 'F_RDLCK', 'F_UNLCK', 'F_GETFD', 'F_SETFD', 'FD_CLOEXEC'))
            or not all(hasattr(signal, name) for name in ('SIGIO', 'SIG_BLOCK', 'SIG_SETMASK', 'pthread_sigmask', 'sigpending', 'sigtimedwait'))):
        raise RuntimeError('Fixture requires Linux pidfd/read-lease/signal support; no tools will be installed.')
    if os.path.lexists(args.out):
        raise RuntimeError('Evidence target exists; inspect it and choose a fresh path.')
    os.umask(0o077)
    owner = OwnedRoot()
    try:
        archive, bins = Path(os.path.abspath(args.headless)), Path(os.path.abspath(args.bin_dir))
        stage, identities, archive_identity, sidecar_identity = extract(archive, owner.path / 'extracted', bins, owner)
        bundled_files = sorted(path.relative_to(stage / 'plugins').as_posix() for path in (stage / 'plugins').rglob('*') if path.is_file())
        if bundled_files != ['demo-rpc.mjs', 'demo-rpc.toml', 'git-status.toml']:
            raise RuntimeError('Bundled three plugin files do not match the accepted package.')
        catalog_bytes, _ = snapshot(stage / 'spaces/index.json', 64 * 1024)
        space_ids = [item['id'] for item in json.loads(catalog_bytes)]
        if len(space_ids) != 8 or len(set(space_ids)) != 8:
            raise RuntimeError('Starter catalog does not have eight unique Spaces.')
        source = Path(os.path.abspath(__file__))
        _, source_identity = snapshot(source, 64 * 1024)
        source_identity['public_recipe'] = 'scripts/package-assets-smoke.py'
        inputs = {'fixture_source': source_identity, 'invocation': [sys.executable, str(source), *sys.argv[1:]],
                  'python_version': sys.version.split()[0], 'headless_archive': archive_identity, 'sidecar': sidecar_identity}
        scenarios = [scenario(owner, stage, kind, space_ids, identities) for kind in ('share', 'adjacent', 'env', 'user')]
        proof = {'scope': 'Actual Linux headless archive and archived binaries; private prefixes/CWD/HOME only',
                 'tag': TAG, 'target': TARGET, 'binary_identities': identities, 'public_inputs': inputs,
                 'bundled_plugin_files': bundled_files, 'registered_plugin_manifest_count': 2,
                 'starter_space_ids': sorted(space_ids), 'scenarios': scenarios,
                 'limits': ['No foreign runtime, registry/channel, native UI, signing, publishing or performance acceptance.']}
    finally:
        cleaned = owner.close()
    if not cleaned:
        raise RuntimeError('Fixture cleanup incomplete; retained state must not be deleted.')
    proof['retained_empty_outer_directory'] = str(owner.path)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open('x') as stream:
        json.dump(proof, stream, indent=2)
        stream.write('\n')
    print('PASS: actual binary snapshots, three plugin files/two manifests, eight Spaces, four precedence cases and pinned graceful cleanup.')


if __name__ == '__main__':
    main()

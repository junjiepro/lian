#!/usr/bin/env python3
"""Capture/dispose only signing fixture files through a creation-time inherited directory FD."""
import json
import os
from pathlib import Path
import stat
import sys

ALLOWED = {'lian-android.keystore', 'lian-ios.p12', 'lian-ios.mobileprovision', 'search-list.txt', 'lian-ios.keychain-db'}


def identity(info):
    return [info.st_dev, info.st_ino, info.st_uid, info.st_mode]


def main():
    action, *args = sys.argv[1:]
    root = os.fstat(9)
    if not stat.S_ISDIR(root.st_mode) or root.st_uid != os.geteuid() or stat.S_IMODE(root.st_mode) != 0o700:
        raise ValueError('Unsafe signing fixture')
    if action == 'capture':
        names = args
        if not names or len(set(names)) != len(names) or not set(names) <= ALLOWED:
            raise ValueError('Invalid signing fixture files')
        files = {}
        for name in names:
            info = os.stat(name, dir_fd=9, follow_symlinks=False)
            if not stat.S_ISREG(info.st_mode) or info.st_uid != root.st_uid:
                raise ValueError('Unknown signing file')
            files[name] = identity(info)
        print(json.dumps({'root': identity(root), 'files': files}))  # Identities only, never file contents.
        return
    record = json.loads(args[0])
    files = record['files']
    if record['root'] != identity(root) or not files or not set(files) <= ALLOWED:
        raise ValueError('Signing fixture identity changed')
    for name, expected in files.items():
        if identity(os.stat(name, dir_fd=9, follow_symlinks=False)) != expected:
            raise ValueError('Signing file identity changed')
    if action == 'matches':
        named = Path(args[1]).lstat()
        if identity(named) != identity(root):
            raise ValueError('Signing fixture name changed')
    elif action == 'cleanup':
        for name, expected in files.items():
            if identity(os.stat(name, dir_fd=9, follow_symlinks=False)) != expected:
                raise ValueError('Signing file identity changed')
            os.unlink(name, dir_fd=9)
    else:
        raise ValueError('Invalid signing fixture action')


try:
    main()
except Exception:
    print('Signing fixture operation unverified; retain its private directory', file=sys.stderr)
    sys.exit(1)

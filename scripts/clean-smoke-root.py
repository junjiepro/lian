#!/usr/bin/env python3
"""Dispose only a creation-time inherited private directory, after native process exit."""
import os
import stat
import sys


def dispose():
    leaf, marker, parent_dev, parent_ino, root_dev, root_ino = sys.argv[1:]
    parent, root = 3, 4
    uid = os.geteuid()
    p = os.fstat(parent)
    r = os.fstat(root)
    if (p.st_dev, p.st_ino) != (int(parent_dev), int(parent_ino)):
        raise ValueError("Parent identity changed")
    if not stat.S_ISDIR(p.st_mode) or not (p.st_uid in (0, uid) and (p.st_mode & 0o022 == 0 or p.st_mode & stat.S_ISVTX)):
        raise ValueError("Unsafe parent")
    if (r.st_dev, r.st_ino) != (int(root_dev), int(root_ino)) or not stat.S_ISDIR(r.st_mode) or r.st_uid != uid or stat.S_IMODE(r.st_mode) != 0o700:
        raise ValueError("Root identity changed")
    named = os.stat(leaf, dir_fd=parent, follow_symlinks=False)
    if (named.st_dev, named.st_ino) != (r.st_dev, r.st_ino):
        raise ValueError("Root name changed")
    marker_info = os.stat('.lian-smoke-root', dir_fd=root, follow_symlinks=False)
    if not stat.S_ISREG(marker_info.st_mode) or marker_info.st_uid != uid or marker_info.st_size != len(marker) or stat.S_IMODE(marker_info.st_mode) != 0o600:
        raise ValueError("Unsafe root marker")
    marker_fd = os.open('.lian-smoke-root', os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=root)
    with os.fdopen(marker_fd, 'rb') as handle:
        actual = os.fstat(handle.fileno())
        if (actual.st_dev, actual.st_ino, actual.st_mode, actual.st_uid, actual.st_size) != (marker_info.st_dev, marker_info.st_ino, marker_info.st_mode, marker_info.st_uid, marker_info.st_size) or handle.read(65) != marker.encode('ascii'):
            raise ValueError("Root marker changed")
    entries = []
    directories = []
    handles = []

    def inspect(fd, depth):
        if depth > 32:
            raise ValueError("Fixture too deep")
        for name in os.listdir(fd):
            info = os.stat(name, dir_fd=fd, follow_symlinks=False)
            if info.st_uid != uid or len(entries) + len(directories) >= 8192:
                raise ValueError("Unknown fixture entry")
            if stat.S_ISDIR(info.st_mode):
                child = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
                handles.append(child)
                actual = os.fstat(child)
                if (actual.st_dev, actual.st_ino) != (info.st_dev, info.st_ino) or len(handles) > 256:
                    raise ValueError("Directory identity changed")
                inspect(child, depth + 1)
                directories.append((fd, name, info))
            elif stat.S_ISREG(info.st_mode) or stat.S_ISLNK(info.st_mode) or stat.S_ISSOCK(info.st_mode) or stat.S_ISFIFO(info.st_mode):
                entries.append((fd, name, info))
            else:
                raise ValueError("Unknown fixture file type")

    def unchanged(fd, name, expected):
        current = os.stat(name, dir_fd=fd, follow_symlinks=False)
        if (current.st_dev, current.st_ino, current.st_uid, current.st_mode) != (expected.st_dev, expected.st_ino, expected.st_uid, expected.st_mode):
            raise ValueError("Fixture entry changed")

    try:
        inspect(root, 0)  # Complete ownership/type preflight before any deletion.
        for fd, name, info in entries:
            unchanged(fd, name, info)
            os.unlink(name, dir_fd=fd)
        for fd, name, info in directories:
            unchanged(fd, name, info)
            os.rmdir(name, dir_fd=fd)
        if os.listdir(root):
            raise ValueError("New fixture entries appeared")
    finally:
        for handle in handles:
            os.close(handle)


try:
    dispose()
    print('Fixture disposal proved; outer root retained')
except Exception as error:
    print('Fixture disposal unverified: ' + type(error).__name__, file=sys.stderr)
    sys.exit(1)

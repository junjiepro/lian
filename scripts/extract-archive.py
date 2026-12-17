#!/usr/bin/env python3
"""Validate every member before extraction into an owned fixture directory."""
import posixpath
import stat
import sys
import tarfile
import zipfile

archive, destination, root = sys.argv[1:]
if sys.version_info < (3, 12) or not hasattr(tarfile, 'data_filter'):
    raise RuntimeError('Safe extraction requires Python >=3.12')


def check_name(name):
    parts = name.rstrip('/').split('/')
    devices = {'CON', 'PRN', 'AUX', 'NUL', 'CONIN$', 'CONOUT$', 'CLOCK$'}
    devices.update(prefix + digit for prefix in ('COM', 'LPT') for digit in '123456789¹²³')
    if name.startswith('/') or '\\' in name or any(not part or part in ('.', '..') or ':' in part
            or part.endswith((' ', '.')) or any(ord(char) < 32 or ord(char) == 127 for char in part)
            or part.split('.')[0].upper() in devices for part in parts):
        raise ValueError('Unsafe archive member path')
    if name.rstrip('/') != root and not name.startswith(root + '/'):
        raise ValueError('Archive member is outside the expected root')
    return name.rstrip('/')


seen = {}


def unique(name, directory):
    canonical = check_name(name)
    key = canonical.casefold()
    if key in seen and (seen[key] != (canonical, True) or not directory):
        raise ValueError('Duplicate or case-aliased archive member')
    seen[key] = (canonical, directory)


def check_tree():
    directories = {}
    for canonical, directory in seen.values():
        parts = canonical.split('/')
        for end in range(1, len(parts) + (1 if directory else 0)):
            parent = '/'.join(parts[:end])
            key = parent.casefold()
            if directories.setdefault(key, parent) != parent or (key in seen and seen[key] != (parent, True)):
                raise ValueError('Archive contains a file/link ancestor or case-aliased directory')


if archive.endswith('.zip'):
    with zipfile.ZipFile(archive) as bundle:
        for member in bundle.infolist():
            unique(member.filename, member.is_dir())
            kind = stat.S_IFMT(member.external_attr >> 16)
            if kind not in (0, stat.S_IFREG, stat.S_IFDIR):
                raise ValueError('ZIP contains a link or special file')
        check_tree()
        bundle.extractall(destination)
else:
    with tarfile.open(archive, 'r:gz') as bundle:
        for member in bundle.getmembers():
            unique(member.name, member.isdir())
            tarfile.data_filter(member, destination)  # Preflight special files/links before any writes.
            if member.issym() or member.islnk():
                if member.linkname.startswith('/') or '\\' in member.linkname or ':' in member.linkname:
                    raise ValueError('Unsafe archive link target')
                target = posixpath.normpath(posixpath.join(posixpath.dirname(member.name), member.linkname)) if member.issym() else posixpath.normpath(member.linkname)
                if target != root and not target.startswith(root + '/'):
                    raise ValueError('Archive link escapes the expected payload root')
        check_tree()
        bundle.extractall(destination, filter='data')
print('Archive member validation and safe extraction passed.')

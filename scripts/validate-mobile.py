#!/usr/bin/env python3
"""Validate real NSH mobile inventory/version fields; signing is verified separately on its native host."""
import argparse
import json
from pathlib import Path
import plistlib
import re
import stat
import struct
import subprocess
import sys
import zipfile


class ValidationError(Exception):
    pass


def ensure(value, message):
    if not value:
        raise ValidationError(message)


def parse_json(data, message):
    try:
        return json.loads(data)
    except (json.JSONDecodeError, UnicodeDecodeError, TypeError):
        raise ValidationError(message)


def parse_plist(data):
    try:
        return plistlib.loads(data)
    except Exception:
        raise ValidationError('iOS Info.plist is invalid')


def members(bundle):
    found = {}
    for item in bundle.infolist():
        name = item.filename
        parts = name.rstrip('/').split('/')
        ensure(not name.startswith('/') and '\\' not in name and all(part not in ('', '.', '..') and ':' not in part for part in parts), 'Unsafe mobile archive member')
        ensure(name not in found and stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG, stat.S_IFDIR), 'Duplicate/link/special mobile archive member')
        found[name] = item
    return found


def metadata(value, expected, version, platform):
    # NSH 0.9.0 mobile packages embed only identity (and optional runtime settings) in app.json.
    # Version/build are authoritative in the native manifest (aapt badging / iOS Info.plist);
    # validate them here too if a future NSH release starts embedding them.
    ensure(isinstance(value, dict) and value.get('id') == expected['id'],
           f'{platform} embedded metadata id does not match the prepared source')
    if 'version' in value:
        ensure(value.get('version') in (version, expected['version']),
               f'{platform} embedded metadata version does not match the prepared source')
    if 'build' in value:
        ensure(str(value.get('build')) == str(expected['build']),
               f'{platform} embedded metadata build does not match the prepared source')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--platform', required=True, choices=['android', 'ios'])
    parser.add_argument('--metadata', required=True)
    parser.add_argument('--archive', required=True)
    parser.add_argument('--app')
    parser.add_argument('--aapt')
    args = parser.parse_args()
    expected = json.loads(Path(args.metadata).read_text())
    archive = Path(args.archive)
    ensure(archive.is_file() and not archive.is_symlink() and archive.stat().st_size > 0, 'Missing ordinary mobile package')
    with zipfile.ZipFile(archive) as bundle:
        inventory = members(bundle)
        if args.platform == 'android':
            ensure(args.aapt and 'AndroidManifest.xml' in inventory and 'classes.dex' in inventory
                   and 'assets/nsh/app.json' in inventory and inventory['classes.dex'].file_size > 0, 'Missing Android manifest/classes/NSH metadata')
            ensure(inventory['assets/nsh/app.json'].file_size < 1_048_576, 'Oversized Android metadata')
            metadata(parse_json(bundle.read('assets/nsh/app.json'), 'Android NSH metadata is not valid JSON'), expected, expected['version'], 'Android')
            libraries = [name for name, item in inventory.items() if re.fullmatch(r'lib/[^/]+/[^/]+\.so', name) and item.file_size > 4]
            ensure(libraries, 'Missing Android native runtime')
            for name in libraries:
                with bundle.open(name) as binary:
                    ensure(binary.read(4) == b'\x7fELF', 'Invalid Android native library header')
            result = subprocess.run([args.aapt, 'dump', 'badging', str(archive)], capture_output=True, check=False)
            ensure(result.returncode == 0 and len(result.stdout) <= 1_048_576, 'Android manifest inspection failed')
            package = re.search(r"^package: name='([^']+)' versionCode='([^']+)' versionName='([^']+)'", result.stdout.decode('utf-8', errors='strict'), re.M)
            ensure(package and package[1] == expected['id'] and package[2] == str(expected['build']) and package[3] == expected['version'], 'Android package/versionCode/versionName mismatch')
        else:
            ensure(args.app, 'iOS validation requires the actual loose app produced by NSH')
            app = Path(args.app)
            ensure(app.is_dir() and not app.is_symlink(), 'Missing ordinary iOS app')
            info_bytes = (app / 'Info.plist').read_bytes()
            info = parse_plist(info_bytes)
            # Apple version fields cannot contain SemVer prerelease/build suffixes.
            version = re.split(r'[-+]', expected['version'], maxsplit=1)[0]
            ensure(info.get('CFBundleIdentifier') == expected['id'] and info.get('CFBundlePackageType') == 'APPL'
                   and info.get('CFBundleShortVersionString') == version and str(info.get('CFBundleVersion')) == str(expected['build'])
                   and info.get('CFBundleSupportedPlatforms') == ['iPhoneOS'], 'iOS Info.plist identity/version/build mismatch')
            name = info.get('CFBundleExecutable')
            ensure(isinstance(name, str) and name and '/' not in name and '\\' not in name, 'Invalid iOS executable name')
            binary = app / name
            ensure(binary.is_file() and binary.stat().st_mode & 0o111, 'Missing executable iOS runtime')
            with binary.open('rb') as handle:
                header = handle.read(32)
            ensure(len(header) == 32 and header[:4] == b'\xcf\xfa\xed\xfe'
                   and struct.unpack_from('<I', header, 4)[0] == 0x0100000C, 'iOS runtime must be arm64 Mach-O, not an Intel simulator')
            metadata(parse_json((app / 'nsh/app.json').read_text(), 'iOS NSH metadata is not valid JSON'), expected, version, 'iOS')
            prefix = f'Payload/{app.name}' if archive.suffix == '.ipa' else app.name
            ensure(f'{prefix}/Info.plist' in inventory and f'{prefix}/{name}' in inventory and f'{prefix}/nsh/app.json' in inventory, 'iOS archive omitted app/resources')
            ensure(bundle.read(f'{prefix}/Info.plist') == info_bytes and inventory[f'{prefix}/{name}'].file_size == binary.stat().st_size, 'iOS archive differs from the validated app')
            metadata(parse_json(bundle.read(f'{prefix}/nsh/app.json'), 'iOS archive NSH metadata is not valid JSON'), expected, version, 'iOS')
    print(f'Validated {args.platform} real package inventory, native headers and prepared metadata; device/store acceptance is not asserted.')


try:
    main()
except ValidationError as error:
    print(f'Mobile package validation failed: {error}. No signing identity, credential or package payload is logged.', file=sys.stderr)
    sys.exit(1)
except zipfile.BadZipFile:
    print('Mobile package validation failed: mobile archive is not a readable ZIP package. No signing identity, credential or package payload is logged.', file=sys.stderr)
    sys.exit(1)
except OSError:
    print('Mobile package validation failed: mobile package or validation tool could not be read. No signing identity, credential or package payload is logged.', file=sys.stderr)
    sys.exit(1)
except Exception:
    print('Mobile package validation failed: unexpected mobile package structure. No signing identity, credential or package payload is logged.', file=sys.stderr)
    sys.exit(1)

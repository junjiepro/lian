#!/usr/bin/env python3
"""Validate and encode public container configuration once, before nginx starts."""
import base64
import json
import math
import os
from pathlib import Path
import re
import sys
from urllib.parse import urlsplit


def reject():
    raise ValueError('Use a public publishable key or a well-formed legacy anon JWT and a credential-free HTTPS/loopback URL')


def unique_object(pairs):
    value = {}
    for key, item in pairs:
        if key in value:
            reject()
        value[key] = item
    return value


def validate_key(key):
    if len(key) > 8192:
        reject()
    if re.fullmatch(r'sb_publishable_[A-Za-z0-9_-]+', key):
        return
    parts = key.split('.')
    if len(parts) != 3 or any(not re.fullmatch(r'[A-Za-z0-9_-]+', part) for part in parts):
        reject()
    decoded = [base64.urlsafe_b64decode(part + '=' * (-len(part) % 4)) for part in parts]
    if any(base64.urlsafe_b64encode(value).decode().rstrip('=') != part for value, part in zip(decoded, parts)):
        reject()
    header, payload = [json.loads(value.decode('utf-8'), object_pairs_hook=unique_object, parse_constant=lambda _: reject()) for value in decoded[:2]]
    if (not isinstance(header, dict) or header.get('alg') != 'HS256' or header.get('typ', 'JWT') != 'JWT'
            or not isinstance(payload, dict) or payload.get('role') != 'anon' or len(decoded[2]) != 32):
        reject()
    if any(isinstance(value, (list, dict)) or (isinstance(value, float) and not math.isfinite(value))
           for record in (header, payload) for value in record.values()):
        reject()


def main():
    mode = os.environ.get('LIAN_WEB_MODE', 'cloud')
    if mode not in ('cloud', 'local'):
        reject()
    key = os.environ.get('LIAN_SUPABASE_ANON_KEY', '').strip()
    url = os.environ.get('LIAN_SUPABASE_URL', '').strip().rstrip('/')
    if key:
        validate_key(key)
    if url:
        parsed = urlsplit(url)
        if (re.search(r'[\x00-\x20\x7f\\?#]', url) or not parsed.hostname or '@' in parsed.netloc or '%' in parsed.netloc
                or parsed.port == 0
                or not (parsed.scheme == 'https' or (parsed.scheme == 'http' and parsed.hostname in ('localhost', '127.0.0.1', '::1')))):
            reject()
        hostname = parsed.hostname.rstrip('.').encode('idna').decode('ascii')
        if ':' not in hostname and any(not re.fullmatch(r'[a-z0-9](?:[a-z0-9-]*[a-z0-9])?', label, re.I) for label in hostname.split('.')):
            reject()
    if mode == 'cloud' and (not key or not url):
        print('[lian-web] Public project configuration is incomplete; manual configuration is required.', file=sys.stderr)
    config = dict(version='1', mode=mode, app_version=os.environ.get('LIAN_APP_VERSION', '0.1.2'),
                  default_locale=os.environ.get('LIAN_DEFAULT_LOCALE', 'en'), supabase_url=url, supabase_anon_key=key,
                  update_manifest_url=os.environ.get('LIAN_UPDATE_MANIFEST_URL', ''))
    body = json.dumps(config, ensure_ascii=True, indent=2) + '\n'
    root = Path(os.environ.get('LIAN_WEB_ROOT', '/usr/share/nginx/html'))
    for directory, filename in (('api', 'lian-config.json'), ('.well-known', 'lian-cloud.json')):
        (root / directory).mkdir(parents=True, exist_ok=True)
        (root / directory / filename).write_text(body, encoding='utf-8')
    print('[lian-web] Generated validated public runtime configuration.')


try:
    main()
except Exception:
    print('[lian-web] Invalid public configuration; no credential or payload values are logged.', file=sys.stderr)
    sys.exit(1)

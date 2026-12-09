#!/bin/sh
# Runtime entrypoint script for Lian Cloud Platform Web container (nginx:alpine).
# Generates /api/lian-config.json and /.well-known/lian-cloud.json from container
# environment variables so no Supabase URLs or keys are baked into the image.
set -eu

WEB_ROOT="${LIAN_WEB_ROOT:-/usr/share/nginx/html}"
MODE="${LIAN_WEB_MODE:-cloud}"
APP_VERSION="${LIAN_APP_VERSION:-0.1.0}"
DEFAULT_LOCALE="${LIAN_DEFAULT_LOCALE:-en}"
SUPABASE_URL="${LIAN_SUPABASE_URL:-}"
SUPABASE_ANON_KEY="${LIAN_SUPABASE_ANON_KEY:-}"
UPDATE_MANIFEST_URL="${LIAN_UPDATE_MANIFEST_URL:-}"

# Guard against accidentally exposing a secret/service_role key
case "$SUPABASE_ANON_KEY" in
  sb_secret_*|*service_role*)
    echo "[lian-web] ERROR: Refusing to start with a secret or service_role key in LIAN_SUPABASE_ANON_KEY." >&2
    exit 1
    ;;
esac

if [ "$MODE" = "cloud" ]; then
  if [ -z "$SUPABASE_URL" ] || [ -z "$SUPABASE_ANON_KEY" ]; then
    echo "[lian-web] WARNING: LIAN_SUPABASE_URL or LIAN_SUPABASE_ANON_KEY is empty; Cloud Web will require manual project configuration." >&2
  fi
fi

# Minimal JSON string escaping
json_escape() {
  printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}

ESC_MODE="$(json_escape "$MODE")"
ESC_VER="$(json_escape "$APP_VERSION")"
ESC_LOCALE="$(json_escape "$DEFAULT_LOCALE")"
ESC_SB_URL="$(json_escape "${SUPABASE_URL%/}")"
ESC_SB_KEY="$(json_escape "$SUPABASE_ANON_KEY")"
ESC_UPD_URL="$(json_escape "$UPDATE_MANIFEST_URL")"

mkdir -p "$WEB_ROOT/api" "$WEB_ROOT/.well-known"

CONFIG_JSON="$(cat <<EOF
{
  "version": "1",
  "mode": "${ESC_MODE}",
  "app_version": "${ESC_VER}",
  "default_locale": "${ESC_LOCALE}",
  "supabase_url": "${ESC_SB_URL}",
  "supabase_anon_key": "${ESC_SB_KEY}",
  "update_manifest_url": "${ESC_UPD_URL}"
}
EOF
)"

printf '%s\n' "$CONFIG_JSON" > "$WEB_ROOT/api/lian-config.json"
printf '%s\n' "$CONFIG_JSON" > "$WEB_ROOT/.well-known/lian-cloud.json"

echo "[lian-web] Generated /api/lian-config.json (mode=${MODE}, app_version=${APP_VERSION})"

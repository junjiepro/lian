#!/bin/sh
# Runtime entrypoint script for Lian Cloud Platform Web container (nginx:alpine).
# Generates /api/lian-config.json and /.well-known/lian-cloud.json from container
# environment variables so no Supabase URLs or keys are baked into the image.
set -eu

WEB_ROOT="${LIAN_WEB_ROOT:-/usr/share/nginx/html}"
MODE="${LIAN_WEB_MODE:-cloud}"
APP_VERSION="${LIAN_APP_VERSION:-0.1.1}"
DEFAULT_LOCALE="${LIAN_DEFAULT_LOCALE:-en}"
SUPABASE_URL="${LIAN_SUPABASE_URL:-}"
SUPABASE_ANON_KEY="${LIAN_SUPABASE_ANON_KEY:-}"
UPDATE_MANIFEST_URL="${LIAN_UPDATE_MANIFEST_URL:-}"

# Guard against exposing a privileged key. Never include key/payload values in logs.
reject_key() {
  echo "[lian-web] ERROR: LIAN_SUPABASE_ANON_KEY must be a publishable key or a legacy JWT with role anon; refusing a secret, privileged, or malformed key." >&2
  exit 1
}
case "$SUPABASE_ANON_KEY" in
  sb_secret_*|*service_role*) reject_key ;;
esac
case "$SUPABASE_ANON_KEY" in
  *.*.*)
    JWT_REST="${SUPABASE_ANON_KEY#*.}"
    JWT_PAYLOAD="${JWT_REST%%.*}"
    JWT_SIGNATURE="${JWT_REST#*.}"
    # Exactly three nonempty segments; reject undecodable/non-anon JWTs.
    case "$JWT_SIGNATURE" in ''|*.*) reject_key ;; esac
    [ -n "${SUPABASE_ANON_KEY%%.*}" ] && [ -n "$JWT_PAYLOAD" ] || reject_key
    case $((${#JWT_PAYLOAD} % 4)) in
      0) ;;
      2) JWT_PAYLOAD="${JWT_PAYLOAD}==" ;;
      3) JWT_PAYLOAD="${JWT_PAYLOAD}=" ;;
      *) reject_key ;;
    esac
    JWT_PAYLOAD="$(printf '%s' "$JWT_PAYLOAD" | tr '_-' '/+' | base64 -d 2>/dev/null)" || reject_key
    JWT_PAYLOAD="$(printf '%s' "$JWT_PAYLOAD" | tr '\r\n' '  ')"
    printf '%s' "$JWT_PAYLOAD" | grep -q '"role"[[:space:]]*:[[:space:]]*"anon"' || reject_key
    # Reject additional non-anon role fields too, rather than accepting a nested
    # or duplicate anon field that masks a privileged role elsewhere.
    if printf '%s' "$JWT_PAYLOAD" | sed 's/"role"[[:space:]]*:[[:space:]]*"anon"//g' | grep -q '"role"[[:space:]]*:'; then
      reject_key
    fi
    unset JWT_REST JWT_PAYLOAD JWT_SIGNATURE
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

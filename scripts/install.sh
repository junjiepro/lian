#!/bin/sh
# Lian (涟) Guided Installer — POSIX sh (Linux & macOS)
# Download, review, then execute; a Cloud Web deployment also serves /install.sh.
#
# GitHub raw installer:
#   curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh -o lian-install.sh
#   sh lian-install.sh
#
# AI Agent (zero-prompt, deterministic JSON), after reviewing the downloaded script:
#   sh lian-install.sh --non-interactive --setup-hooks --start --json
#
# Local source dry-run:
#   sh scripts/install.sh --from-source --dry-run --non-interactive --json

set -eu

# Canonical release repository; --repo / LIAN_RELEASE_REPO can override it.
DEFAULT_RELEASE_REPO="junjiepro/lian"
DEFAULT_CLOUD_WEB_URL=""

# ----------------------------- Defaults -----------------------------
REPO="${LIAN_RELEASE_REPO:-$DEFAULT_RELEASE_REPO}"
VERSION="${LIAN_VERSION:-latest}"
BIN_DIR="${LIAN_BIN_DIR:-$HOME/.local/bin}"
DATA_DIR="${LIAN_DATA_DIR:-$HOME/.lian}"
INSTALL_SOURCE="auto"     # auto | release | source
NON_INTERACTIVE=0
JSON_OUTPUT=0
DRY_RUN=0
SETUP_HOOKS="auto"        # auto | yes | no
START_DAEMON="auto"       # auto | yes | no
AUTOSTART="no"            # yes | no
WITH_WEB="auto"           # auto | yes | no
CLOUD_WEB_URL="${LIAN_CLOUD_WEB_URL:-$DEFAULT_CLOUD_WEB_URL}"

# ----------------------------- Helpers ------------------------------
log() {
  if [ "$JSON_OUTPUT" -eq 0 ]; then
    printf '%s\n' "$*"
  fi
}

step() {
  if [ "$JSON_OUTPUT" -eq 0 ]; then
    printf '\n==> %s\n' "$*"
  fi
}

ok() {
  if [ "$JSON_OUTPUT" -eq 0 ]; then
    printf '  [OK] %s\n' "$*"
  fi
}

warn() {
  if [ "$JSON_OUTPUT" -eq 0 ]; then
    printf '  [WARN] %s\n' "$*" >&2
  fi
}

json_escape() {
  printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' | awk 'BEGIN{ORS=""} {if(NR>1) printf "\\n"; printf "%s", $0}'
}

json_str() {
  printf '"%s"' "$(json_escape "$1")"
}

json_bool() {
  if [ "$1" -eq 1 ]; then
    printf 'true'
  else
    printf 'false'
  fi
}

die() {
  if [ "$JSON_OUTPUT" -eq 1 ]; then
    printf '{"ok":false,"error":%s}\n' "$(json_str "$*")"
  else
    printf 'ERROR: %s\n' "$*" >&2
  fi
  exit 1
}

# Read from /dev/tty when piped through `curl ... | sh` in an interactive terminal
ask_yn() {
  _prompt="$1"
  _default="${2:-y}"
  if [ "$NON_INTERACTIVE" -eq 1 ]; then
    [ "$_default" = "y" ] && return 0 || return 1
  fi
  if [ ! -t 0 ] && [ ! -r /dev/tty ]; then
    [ "$_default" = "y" ] && return 0 || return 1
  fi
  _suffix="[Y/n]"
  [ "$_default" = "n" ] && _suffix="[y/N]"
  _ans=""
  printf '%s %s ' "$_prompt" "$_suffix" >&2
  if [ -t 0 ]; then
    read -r _ans || true
  else
    read -r _ans < /dev/tty || true
  fi
  [ -z "$_ans" ] && _ans="$_default"
  case "$_ans" in
    y|Y|yes|YES) return 0 ;;
    *) return 1 ;;
  esac
}

usage() {
  cat <<'EOF'
Lian (涟) Guided Installer (POSIX sh — Linux & macOS)

USAGE:
  curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh -o lian-install.sh
  # Review lian-install.sh before running it.
  sh lian-install.sh [OPTIONS]
  sh scripts/install.sh --from-source [OPTIONS]

OPTIONS:
  --from-source              Build liand & lian from local git checkout
  --from-release             Download prebuilt archive from GitHub Releases
  --repo <owner/repo>        GitHub repository for release downloads (or env LIAN_RELEASE_REPO)
  --version <tag|latest>     Release tag to install (default: latest)
  --bin-dir <path>           Destination for binaries (default: ~/.local/bin)
  --data-dir <path>          Lian data directory for plugins & web bundle (default: ~/.lian)
  --setup-hooks              Install Claude Code / Codex hooks automatically if detected
  --no-setup-hooks           Skip hook installation
  --start                    Start liand daemon after install
  --no-start                 Do not start liand daemon
  --autostart                Install user background service (systemd --user / LaunchAgent)
  --with-web                 Package/install static Web bundle into <data-dir>/web
  --cloud-web-url <url>      Optional Lian Cloud Web URL
  --non-interactive          Never prompt (for CI and AI Agents)
  --json                     Emit a single JSON summary to stdout (implies --non-interactive)
  --dry-run                  Show planned actions without modifying the system
  -h, --help                 Show this help message

AGENT INSTALL (AFTER DOWNLOADING AND REVIEWING THE SCRIPT):
  sh lian-install.sh --non-interactive --setup-hooks --start --json

REPOSITORY / GUIDE:
  https://github.com/junjiepro/lian
  https://raw.githubusercontent.com/junjiepro/lian/main/docs/agent-install.md
  Cloud Web deployments also serve /install.sh and /install.md.
EOF
}

# ----------------------------- Parse Args ---------------------------
while [ "$#" -gt 0 ]; do
  case "$1" in
    --from-source)      INSTALL_SOURCE="source"; shift ;;
    --from-release)     INSTALL_SOURCE="release"; shift ;;
    --repo)             [ "$#" -ge 2 ] || die "--repo requires a value"; REPO="$2"; shift 2 ;;
    --version)          [ "$#" -ge 2 ] || die "--version requires a value"; VERSION="$2"; shift 2 ;;
    --bin-dir)          [ "$#" -ge 2 ] || die "--bin-dir requires a value"; BIN_DIR="$2"; shift 2 ;;
    --data-dir)         [ "$#" -ge 2 ] || die "--data-dir requires a value"; DATA_DIR="$2"; shift 2 ;;
    --setup-hooks)      SETUP_HOOKS="yes"; shift ;;
    --no-setup-hooks)   SETUP_HOOKS="no"; shift ;;
    --start)            START_DAEMON="yes"; shift ;;
    --no-start)         START_DAEMON="no"; shift ;;
    --autostart)        AUTOSTART="yes"; shift ;;
    --with-web)         WITH_WEB="yes"; shift ;;
    --cloud-web-url)    [ "$#" -ge 2 ] || die "--cloud-web-url requires a value"; CLOUD_WEB_URL="$2"; shift 2 ;;
    --non-interactive)  NON_INTERACTIVE=1; shift ;;
    --json)             JSON_OUTPUT=1; NON_INTERACTIVE=1; shift ;;
    --dry-run)          DRY_RUN=1; shift ;;
    -h|--help)          usage; exit 0 ;;
    *)                  die "Unknown option: $1 (use --help)" ;;
  esac
done

# ----------------------------- Platform Detection -------------------
OS_RAW="$(uname -s)"
ARCH_RAW="$(uname -m)"

case "$OS_RAW" in
  Linux)  OS="linux" ;;
  Darwin) OS="macos" ;;
  *)      die "Unsupported OS '$OS_RAW'. On Windows, download and review https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1, then run it with PowerShell." ;;
esac

case "$ARCH_RAW" in
  x86_64|amd64)  ARCH="x86_64" ;;
  aarch64|arm64) ARCH="aarch64" ;;
  *)             die "Unsupported architecture '$ARCH_RAW'." ;;
esac

case "${OS}-${ARCH}" in
  linux-x86_64)   TARGET="x86_64-unknown-linux-gnu" ;;
  linux-aarch64)  TARGET="aarch64-unknown-linux-gnu" ;;
  macos-x86_64)   TARGET="x86_64-apple-darwin" ;;
  macos-aarch64)  TARGET="aarch64-apple-darwin" ;;
esac

# Detect local repo checkout (handles both `sh scripts/install.sh` and piped `curl | sh`)
REPO_ROOT=""
if [ -f "./Cargo.toml" ] && [ -d "./crates/liand" ]; then
  REPO_ROOT="$(pwd)"
elif [ -f "$0" ]; then
  _script_dir="$(cd "$(dirname "$0")" 2>/dev/null && pwd || true)"
  if [ -n "$_script_dir" ] && [ -f "$_script_dir/../Cargo.toml" ] && [ -d "$_script_dir/../crates/liand" ]; then
    REPO_ROOT="$(cd "$_script_dir/.." && pwd)"
  fi
fi

if [ "$INSTALL_SOURCE" = "auto" ]; then
  if [ -n "$REPO" ]; then
    INSTALL_SOURCE="release"
  elif [ -n "$REPO_ROOT" ]; then
    INSTALL_SOURCE="source"
  else
    die "No release repository configured. Pass --repo <owner/repo> (or set LIAN_RELEASE_REPO), or run inside a Lian git checkout."
  fi
fi

# ----------------------------- Tool Detection -----------------------
HAS_CLAUDE=0
HAS_CODEX=0
HAS_ORCA=0
HAS_DOCKER=0
HAS_NSH=0
HAS_CARGO=0

if command -v claude >/dev/null 2>&1 || [ -d "$HOME/.claude" ]; then HAS_CLAUDE=1; fi
if command -v codex >/dev/null 2>&1 || [ -d "${CODEX_HOME:-$HOME/.codex}" ]; then HAS_CODEX=1; fi
if command -v orca >/dev/null 2>&1 || [ -d "$HOME/.orca" ]; then HAS_ORCA=1; fi
if command -v docker >/dev/null 2>&1; then HAS_DOCKER=1; fi
if command -v nsh >/dev/null 2>&1; then HAS_NSH=1; fi
if command -v cargo >/dev/null 2>&1; then HAS_CARGO=1; fi

_dry_suffix=""
[ "$DRY_RUN" -eq 1 ] && _dry_suffix=" [dry-run]"

step "Lian (涟) Installer"
log "  Platform : ${OS}/${ARCH} (${TARGET})"
log "  Mode     : ${INSTALL_SOURCE}${_dry_suffix}"
log "  Binaries : ${BIN_DIR}"
log "  Data dir : ${DATA_DIR}"
log "  Detected : claude=${HAS_CLAUDE} codex=${HAS_CODEX} orca=${HAS_ORCA} docker=${HAS_DOCKER} nsh=${HAS_NSH}"

# ----------------------------- Install Binaries ---------------------
WEB_BUNDLE_INSTALLED=0
HOOKS_CLAUDE=0
HOOKS_CODEX=0
DAEMON_RUNNING=0
AUTOSTART_INSTALLED=0
TMP_DIR=""

cleanup() {
  if [ -n "$TMP_DIR" ] && [ -d "$TMP_DIR" ]; then
    rm -rf "$TMP_DIR"
  fi
}
trap cleanup EXIT INT TERM

install_from_source() {
  [ -n "$REPO_ROOT" ] || die "--from-source requires running inside a Lian checkout."
  [ "$HAS_CARGO" -eq 1 ] || die "Rust toolchain (cargo) not found. Install via https://rustup.rs first."

  step "Building liand & lian from source (${REPO_ROOT})"
  if [ "$DRY_RUN" -eq 1 ]; then
    ok "[dry-run] cargo build --release --workspace --manifest-path ${REPO_ROOT}/Cargo.toml"
    ok "[dry-run] install liand, lian -> ${BIN_DIR}"
    ok "[dry-run] sync built-in plugins -> ${DATA_DIR}/plugins"
  else
    mkdir -p "$BIN_DIR" "$DATA_DIR/plugins"
    cargo build --release --workspace --manifest-path "${REPO_ROOT}/Cargo.toml" >&2
    install -m 0755 "${REPO_ROOT}/target/release/liand" "${BIN_DIR}/liand"
    install -m 0755 "${REPO_ROOT}/target/release/lian" "${BIN_DIR}/lian"
    if [ -d "${REPO_ROOT}/plugins" ]; then
      cp -R "${REPO_ROOT}/plugins/." "${DATA_DIR}/plugins/"
    fi
    ok "Installed ${BIN_DIR}/liand and ${BIN_DIR}/lian"
  fi

  _want_web=0
  if [ "$WITH_WEB" = "yes" ]; then
    _want_web=1
  elif [ "$WITH_WEB" = "auto" ] && [ "$HAS_NSH" -eq 1 ] && [ -d "${REPO_ROOT}/app" ]; then
    _want_web=1
  fi

  if [ "$_want_web" -eq 1 ] && [ "$HAS_NSH" -eq 1 ] && [ -d "${REPO_ROOT}/app" ]; then
    step "Packaging Local Web bundle (nsh package --target web)"
    if [ "$DRY_RUN" -eq 1 ]; then
      ok "[dry-run] (cd ${REPO_ROOT}/app && nsh package --target web -o ${DATA_DIR}/web)"
      WEB_BUNDLE_INSTALLED=1
    else
      mkdir -p "${DATA_DIR}/web"
      (cd "${REPO_ROOT}/app" && nsh package --target web -o "${DATA_DIR}/web") >&2
      WEB_BUNDLE_INSTALLED=1
      ok "Installed Local Web bundle to ${DATA_DIR}/web"
    fi
  fi
}

install_from_release() {
  [ -n "$REPO" ] || die "--from-release requires --repo <owner/repo> or LIAN_RELEASE_REPO."
  command -v curl >/dev/null 2>&1 || die "'curl' is required for release downloads."
  command -v tar >/dev/null 2>&1 || die "'tar' is required to extract release archives."

  _tag="$VERSION"
  if [ "$VERSION" = "latest" ]; then
    if [ "$DRY_RUN" -eq 1 ]; then
      _tag="<latest-tag>"
      ok "[dry-run] resolve latest tag from https://github.com/${REPO}/releases/latest"
    else
      _release_url="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest")" \
        || die "Could not resolve the latest GitHub Release for ${REPO}."
      case "$_release_url" in
        */releases/tag/*) _tag="${_release_url##*/releases/tag/}" ;;
        *) die "GitHub did not return a release tag for ${REPO}." ;;
      esac
    fi
  fi
  case "$_tag" in
    ""|*/*) die "Unsupported release tag '${_tag}'." ;;
  esac

  _base_url="https://github.com/${REPO}/releases/download/${_tag}"
  _archive="lian-${_tag}-${TARGET}.tar.gz"
  _url="${_base_url}/${_archive}"
  _checksum_url="${_url}.sha256"

  step "Downloading ${_archive} from ${REPO} (${VERSION})"
  if [ "$DRY_RUN" -eq 1 ]; then
    ok "[dry-run] curl -fsSL ${_url}"
    ok "[dry-run] verify SHA-256 against ${_checksum_url}"
    ok "[dry-run] extract liand, lian -> ${BIN_DIR} and plugins/web -> ${DATA_DIR}"
    return
  fi

  TMP_DIR="$(mktemp -d)"
  curl -fsSL "$_url" -o "${TMP_DIR}/${_archive}" || die "Could not download ${_archive}."
  curl -fsSL "$_checksum_url" -o "${TMP_DIR}/archive.sha256" || die "Missing SHA-256 file for ${_archive}."
  _expected="$(awk 'NR == 1 { print $1; exit }' "${TMP_DIR}/archive.sha256" | tr '[:upper:]' '[:lower:]')"
  [ "${#_expected}" -eq 64 ] || die "Invalid SHA-256 file for ${_archive}."
  case "$_expected" in
    *[!0-9a-f]*) die "Invalid SHA-256 file for ${_archive}." ;;
  esac
  if command -v sha256sum >/dev/null 2>&1; then
    _actual="$(sha256sum "${TMP_DIR}/${_archive}" | awk '{print $1}')"
  elif command -v shasum >/dev/null 2>&1; then
    _actual="$(shasum -a 256 "${TMP_DIR}/${_archive}" | awk '{print $1}')"
  else
    die "'sha256sum' or 'shasum' is required to verify release downloads."
  fi
  [ "$_actual" = "$_expected" ] || die "SHA-256 mismatch for ${_archive}: expected ${_expected}, got ${_actual}"
  ok "Verified SHA-256 checksum"

  tar -xzf "${TMP_DIR}/${_archive}" -C "$TMP_DIR"
  mkdir -p "$BIN_DIR" "$DATA_DIR/plugins"

  _liand_bin="$(find "$TMP_DIR" -type f -name 'liand' | head -n 1 || true)"
  _lian_bin="$(find "$TMP_DIR" -type f -name 'lian' | head -n 1 || true)"
  [ -n "$_liand_bin" ] && [ -n "$_lian_bin" ] || die "Archive did not contain liand and lian binaries."

  install -m 0755 "$_liand_bin" "${BIN_DIR}/liand"
  install -m 0755 "$_lian_bin" "${BIN_DIR}/lian"
  ok "Installed ${BIN_DIR}/liand and ${BIN_DIR}/lian"

  _plugins_src="$(find "$TMP_DIR" -type d -name 'plugins' | head -n 1 || true)"
  _web_src="$(find "$TMP_DIR" -type d -name 'web' | head -n 1 || true)"
  if [ -n "$_plugins_src" ]; then
    cp -R "${_plugins_src}/." "${DATA_DIR}/plugins/"
  fi
  if [ -n "$_web_src" ]; then
    rm -rf "${DATA_DIR}/web"
    cp -R "$_web_src" "${DATA_DIR}/web"
    WEB_BUNDLE_INSTALLED=1
    ok "Installed Local Web bundle to ${DATA_DIR}/web"
  fi
}

if [ "$INSTALL_SOURCE" = "source" ]; then
  install_from_source
else
  install_from_release
fi

ORIG_PATH="${PATH:-}"
export PATH="${BIN_DIR}:${ORIG_PATH}"

# ----------------------------- Hook Onboarding ----------------------
_want_hooks=0
if [ "$SETUP_HOOKS" = "yes" ]; then
  _want_hooks=1
elif [ "$SETUP_HOOKS" = "auto" ] && { [ "$HAS_CLAUDE" -eq 1 ] || [ "$HAS_CODEX" -eq 1 ]; }; then
  if [ "$NON_INTERACTIVE" -eq 0 ] && ask_yn "Configure real-time hooks for detected AI agents (Claude Code / Codex)?" "y"; then
    _want_hooks=1
  fi
fi

if [ "$_want_hooks" -eq 1 ]; then
  step "Configuring Agent Hooks"
  if [ "$HAS_CLAUDE" -eq 1 ]; then
    if [ "$DRY_RUN" -eq 1 ]; then
      ok "[dry-run] ${BIN_DIR}/lian setup claude-code"
      HOOKS_CLAUDE=1
    else
      if "${BIN_DIR}/lian" setup claude-code >/dev/null 2>&1; then
        HOOKS_CLAUDE=1
        ok "Configured Claude Code hooks (~/.claude/settings.json)"
      else
        warn "Failed to configure Claude Code hooks automatically"
      fi
    fi
  fi
  if [ "$HAS_CODEX" -eq 1 ]; then
    if [ "$DRY_RUN" -eq 1 ]; then
      ok "[dry-run] ${BIN_DIR}/lian setup codex"
      HOOKS_CODEX=1
    else
      if "${BIN_DIR}/lian" setup codex >/dev/null 2>&1; then
        HOOKS_CODEX=1
        ok "Configured Codex notify hook (~/.codex/config.toml)"
      else
        warn "Failed to configure Codex hook automatically"
      fi
    fi
  fi
fi

# ----------------------------- Autostart Service --------------------
if [ "$AUTOSTART" = "no" ] && [ "$NON_INTERACTIVE" -eq 0 ]; then
  if ask_yn "Register liand to start automatically on login?" "n"; then
    AUTOSTART="yes"
  fi
fi

if [ "$AUTOSTART" = "yes" ]; then
  step "Installing User Background Service"
  if [ "$OS" = "linux" ]; then
    _unit_dir="${HOME}/.config/systemd/user"
    _unit="${_unit_dir}/liand.service"
    if [ "$DRY_RUN" -eq 1 ]; then
      ok "[dry-run] write ${_unit} && systemctl --user enable --now liand"
      AUTOSTART_INSTALLED=1
    else
      mkdir -p "$_unit_dir"
      cat > "$_unit" <<EOF
[Unit]
Description=Lian (涟) Task & Agent Status Daemon
After=network.target

[Service]
Type=simple
ExecStart=${BIN_DIR}/liand
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
EOF
      if command -v systemctl >/dev/null 2>&1; then
        systemctl --user daemon-reload >/dev/null 2>&1 || true
        systemctl --user enable --now liand >/dev/null 2>&1 || warn "systemd --user not active in this shell; unit written to ${_unit}"
      fi
      AUTOSTART_INSTALLED=1
      ok "Installed systemd user unit: ${_unit}"
    fi
  elif [ "$OS" = "macos" ]; then
    _plist_dir="${HOME}/Library/LaunchAgents"
    _plist="${_plist_dir}/dev.lian.liand.plist"
    if [ "$DRY_RUN" -eq 1 ]; then
      ok "[dry-run] write ${_plist} && launchctl load -w ${_plist}"
      AUTOSTART_INSTALLED=1
    else
      mkdir -p "$_plist_dir"
      cat > "$_plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.lian.liand</string>
  <key>ProgramArguments</key><array><string>${BIN_DIR}/liand</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
</dict>
</plist>
EOF
      launchctl load -w "$_plist" >/dev/null 2>&1 || true
      AUTOSTART_INSTALLED=1
      ok "Installed macOS LaunchAgent: ${_plist}"
    fi
  fi
fi

# ----------------------------- Start Daemon -------------------------
_want_start=0
if [ "$START_DAEMON" = "yes" ]; then
  _want_start=1
elif [ "$START_DAEMON" = "auto" ]; then
  if [ "$NON_INTERACTIVE" -eq 1 ]; then
    _want_start=1
  elif ask_yn "Start liand background daemon now?" "y"; then
    _want_start=1
  fi
fi

if [ "$_want_start" -eq 1 ]; then
  step "Starting liand daemon"
  if [ "$DRY_RUN" -eq 1 ]; then
    ok "[dry-run] ${BIN_DIR}/lian daemon start && ${BIN_DIR}/lian daemon status"
    DAEMON_RUNNING=1
  else
    if "${BIN_DIR}/lian" daemon start >/dev/null 2>&1; then
      DAEMON_RUNNING=1
      ok "liand is running on http://127.0.0.1:47291"
    else
      warn "Could not start liand automatically; run '${BIN_DIR}/lian daemon start' to inspect."
    fi
  fi
fi

# ----------------------------- Output Summary -----------------------
if [ -n "$CLOUD_WEB_URL" ]; then
  _cloud_cmd="${BIN_DIR}/lian cloud login --web-url ${CLOUD_WEB_URL} --email <email>"
else
  _cloud_cmd="${BIN_DIR}/lian cloud login --web-url <CLOUD_WEB_URL> --email <email>"
fi

if [ "$JSON_OUTPUT" -eq 1 ]; then
  printf '{'
  printf '"ok":true,'
  printf '"dry_run":%s,' "$(json_bool "$DRY_RUN")"
  printf '"platform":{"os":%s,"arch":%s,"target":%s},' "$(json_str "$OS")" "$(json_str "$ARCH")" "$(json_str "$TARGET")"
  printf '"install_source":%s,' "$(json_str "$INSTALL_SOURCE")"
  printf '"paths":{"bin_dir":%s,"liand":%s,"lian":%s,"data_dir":%s},' \
    "$(json_str "$BIN_DIR")" "$(json_str "${BIN_DIR}/liand")" "$(json_str "${BIN_DIR}/lian")" "$(json_str "$DATA_DIR")"
  printf '"detected":{"claude_code":%s,"codex":%s,"orca":%s,"docker":%s,"nsh":%s},' \
    "$(json_bool "$HAS_CLAUDE")" "$(json_bool "$HAS_CODEX")" "$(json_bool "$HAS_ORCA")" "$(json_bool "$HAS_DOCKER")" "$(json_bool "$HAS_NSH")"
  printf '"configured":{"claude_code_hooks":%s,"codex_hooks":%s,"autostart":%s,"local_web_bundle":%s,"daemon_running":%s},' \
    "$(json_bool "$HOOKS_CLAUDE")" "$(json_bool "$HOOKS_CODEX")" "$(json_bool "$AUTOSTART_INSTALLED")" "$(json_bool "$WEB_BUNDLE_INSTALLED")" "$(json_bool "$DAEMON_RUNNING")"
  printf '"endpoints":{"daemon_http":"http://127.0.0.1:47291","health":"http://127.0.0.1:47291/v1/health","mcp_command":%s},' \
    "$(json_str "${BIN_DIR}/lian mcp")"
  printf '"cloud_web_url":%s,' "$(json_str "$CLOUD_WEB_URL")"
  printf '"next_commands":[%s,%s,%s]' \
    "$(json_str "${BIN_DIR}/lian status --json")" \
    "$(json_str "${BIN_DIR}/lian daemon status")" \
    "$(json_str "$_cloud_cmd")"
  printf '}\n'
else
  step "Installation complete!"
  log ""
  log "  Verify status (Human / Agent):"
  log "    ${BIN_DIR}/lian status"
  log "    ${BIN_DIR}/lian status --json"
  log ""
  if [ "$HAS_CLAUDE" -eq 1 ] && [ "$HOOKS_CLAUDE" -eq 0 ]; then
    log "  Enable Claude Code real-time hooks:"
    log "    ${BIN_DIR}/lian setup claude-code"
  fi
  if [ "$HAS_CODEX" -eq 1 ] && [ "$HOOKS_CODEX" -eq 0 ]; then
    log "  Enable Codex notify hook:"
    log "    ${BIN_DIR}/lian setup codex"
  fi
  log "  Connect to Lian Cloud (optional):"
  log "    ${_cloud_cmd}"
  log ""
  log "  MCP Server command (for Claude Code / Codex / Orca):"
  log "    ${BIN_DIR}/lian mcp"
  log ""
  case ":${ORIG_PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *) warn "Add '${BIN_DIR}' to your shell PATH (e.g. export PATH=\"${BIN_DIR}:\$PATH\")." ;;
  esac
fi

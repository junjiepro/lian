#!/bin/sh
# Lian (涟) Guided Installer — POSIX sh (Linux & macOS)
# Download, review, then execute; a Cloud Web deployment also serves /install.sh.
#
# Quick install (executes the GitHub-hosted script immediately):
#   curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh | sh
# Reviewed-download alternative:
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
REQUIRED_NSH_VERSION="0.9.0"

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

shell_quote() {
  printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

systemd_escape() {
  printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/%/%%/g'
}

xml_escape() {
  printf '%s' "$1" | sed -e 's/\&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'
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

# Probe an actual controlling terminal: /dev/tty can exist but fail to open.
# Never consume script stdin in `curl ... | sh`.
HAS_TTY=0
if (exec 3<>/dev/tty) 2>/dev/null; then HAS_TTY=1; fi

ask_yn() {
  _prompt="$1"
  _default="${2:-y}"
  if [ "$NON_INTERACTIVE" -eq 1 ] || [ "$HAS_TTY" -eq 0 ]; then
    [ "$_default" = "y" ] && return 0 || return 1
  fi
  _suffix="[Y/n]"
  [ "$_default" = "n" ] && _suffix="[y/N]"
  _ans=""
  printf '%s %s ' "$_prompt" "$_suffix" > /dev/tty
  read -r _ans < /dev/tty || true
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
  curl -fsSL https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh | sh
  # Or download and review before executing:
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

# Absolute paths remain valid in build subprocesses and login services.
[ -n "$BIN_DIR" ] && [ -n "$DATA_DIR" ] || die "--bin-dir and --data-dir must be nonempty paths."
case "$BIN_DIR" in /*) ;; *) BIN_DIR="$(pwd)/$BIN_DIR" ;; esac
case "$DATA_DIR" in /*) ;; *) DATA_DIR="$(pwd)/$DATA_DIR" ;; esac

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
DESKTOP_INSTALLED=0
TUI_BUNDLE_INSTALLED=0
HOOKS_CLAUDE=0
HOOKS_CODEX=0
DAEMON_RUNNING=0
DAEMON_ERROR=""
DAEMON_HTTP=""
DAEMON_INFO="${DATA_DIR}/daemon.json"
AUTOSTART_INSTALLED=0
TMP_DIR=""

cleanup() {
  if [ -n "$TMP_DIR" ] && [ -d "$TMP_DIR" ]; then
    rm -rf "$TMP_DIR"
  fi
}
trap cleanup EXIT INT TERM

install_from_source() {
  [ -n "$REPO_ROOT" ] || die "--from-source requires a local Lian checkout (Cargo.toml and crates/liand); a downloaded or piped script alone is not source."
  [ "$HAS_CARGO" -eq 1 ] || [ "$DRY_RUN" -eq 1 ] || die "Rust toolchain (cargo) not found. Install via https://rustup.rs first."

  _want_web=0
  if [ "$WITH_WEB" = "yes" ]; then
    _want_web=1
  elif [ "$WITH_WEB" = "auto" ] && [ "$HAS_NSH" -eq 1 ] && [ -d "${REPO_ROOT}/app" ]; then
    _want_web=1
  fi
  if [ "$_want_web" -eq 1 ] && [ "$HAS_NSH" -eq 1 ] && [ -d "${REPO_ROOT}/app" ] && [ "$DRY_RUN" -eq 0 ]; then
    _nsh_version="$(nsh --version 2>/dev/null)" || die "Could not read the NSH version. Source Web packaging requires NSH v${REQUIRED_NSH_VERSION}."
    case "$_nsh_version" in
      "nsh ${REQUIRED_NSH_VERSION}"|"nsh ${REQUIRED_NSH_VERSION} "*) ;;
      *) die "Source Web packaging requires NSH v${REQUIRED_NSH_VERSION}; found ${_nsh_version}. Upgrade NSH first." ;;
    esac
  fi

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

  if [ "$_want_web" -eq 1 ] && [ "$HAS_NSH" -eq 1 ] && [ -d "${REPO_ROOT}/app" ]; then
    step "Packaging Local Web bundle (NSH v${REQUIRED_NSH_VERSION})"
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
    ok "[dry-run] copy optional desktop/ (including nested Lian/ or Lian.app/) -> ${DATA_DIR}/desktop"
    ok "[dry-run] copy optional tui/ (including nested Lian/lian-tui and resources) -> ${DATA_DIR}/tui"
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
  # Native packages may contain another Lian executable; use the CLI sibling.
  [ -n "$_liand_bin" ] || die "Archive did not contain the liand binary."
  _lian_bin="$(dirname "$_liand_bin")/lian"
  [ -f "$_lian_bin" ] || die "Archive did not contain the lian CLI next to liand."

  install -m 0755 "$_liand_bin" "${BIN_DIR}/liand"
  install -m 0755 "$_lian_bin" "${BIN_DIR}/lian"
  ok "Installed ${BIN_DIR}/liand and ${BIN_DIR}/lian"

  _desktop_src="$(find "$TMP_DIR" -type d -name 'desktop' | head -n 1 || true)"
  if [ -n "$_desktop_src" ]; then
    rm -rf "${DATA_DIR}/desktop"
    cp -R "$_desktop_src" "${DATA_DIR}/desktop"
    DESKTOP_INSTALLED=1
    ok "Installed native desktop bundle to ${DATA_DIR}/desktop"
  fi
  _tui_src="$(find "$TMP_DIR" -type d -name 'tui' | head -n 1 || true)"
  if [ -n "$_tui_src" ]; then
    [ -f "${_tui_src}/Lian/lian-tui" ] || [ -f "${_tui_src}/Lian/lian" ] || die "TUI bundle did not contain tui/Lian/lian-tui (or legacy lian)."
    # Keep the runner and its resources nested; never replace the CLI with it.
    rm -rf "${DATA_DIR}/tui"
    cp -R "$_tui_src" "${DATA_DIR}/tui"
    TUI_BUNDLE_INSTALLED=1
    ok "Installed TUI bundle to ${DATA_DIR}/tui"
  fi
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
export LIAN_DATA_DIR="$DATA_DIR"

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
ExecStart="$(systemd_escape "${BIN_DIR}/liand")"
Environment="LIAN_DATA_DIR=$(systemd_escape "$DATA_DIR")"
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
  <key>ProgramArguments</key><array><string>$(xml_escape "${BIN_DIR}/liand")</string></array>
  <key>EnvironmentVariables</key><dict><key>LIAN_DATA_DIR</key><string>$(xml_escape "$DATA_DIR")</string></dict>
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

# Wait only for the CLI launcher; inherited output goes to a file, not a pipe.
start_daemon() {
  [ -n "$TMP_DIR" ] || TMP_DIR="$(mktemp -d)"
  "${BIN_DIR}/lian" daemon start < /dev/null >"${TMP_DIR}/daemon-start.log" 2>&1 &
  _launcher_pid=$!
  (
    trap 'kill "${_sleep_pid:-}" 2>/dev/null || true; exit 0' TERM
    # Leave the CLI time to finish its own 10-second child cleanup.
    sleep 20 &
    _sleep_pid=$!
    wait "$_sleep_pid"
    if kill -0 "$_launcher_pid" 2>/dev/null; then
      : > "${TMP_DIR}/daemon-start.timeout"
      kill -KILL "$_launcher_pid" 2>/dev/null || true
    fi
  ) &
  _timer_pid=$!
  _launcher_exit=0
  wait "$_launcher_pid" || _launcher_exit=$?
  kill "$_timer_pid" 2>/dev/null || true
  wait "$_timer_pid" 2>/dev/null || true
  if [ -f "${TMP_DIR}/daemon-start.timeout" ]; then
    DAEMON_ERROR="Daemon startup timed out after 20 seconds."
  elif [ "$_launcher_exit" -ne 0 ]; then
    DAEMON_ERROR="Daemon startup failed (exit ${_launcher_exit})."
  else
    return 0
  fi
  _diagnostic="$(dd if="${TMP_DIR}/daemon-start.log" bs=1024 count=4 2>/dev/null)"
  DAEMON_ERROR="${DAEMON_ERROR} ${_diagnostic}"
  return 1
}

# daemon.json has a flat schema; inspect only host, numeric port and node ID.
# Health must match that node, not an unrelated server on the default port.
wait_daemon_health() {
  command -v curl >/dev/null 2>&1 || { DAEMON_ERROR="curl is required to verify daemon health."; return 1; }
  _deadline=$(( $(date +%s) + 10 ))
  while [ "$(date +%s)" -lt "$_deadline" ]; do
    if [ -f "$DAEMON_INFO" ]; then
      _host="$(sed -n 's/.*"host"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$DAEMON_INFO")"
      _port="$(sed -n 's/.*"port"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$DAEMON_INFO")"
      _node="$(sed -n 's/.*"node_id"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$DAEMON_INFO")"
      case "$_host" in \[*\]) _host="${_host#\[}"; _host="${_host%\]}" ;; esac
      case "$_host" in ""|*[!a-zA-Z0-9.:_-]*) sleep 1; continue ;; esac
      case "$_port" in ""|*[!0-9]*) sleep 1; continue ;; esac
      case "$_node" in ""|*[!a-zA-Z0-9_-]*) sleep 1; continue ;; esac
      if [ "$_port" -gt 0 ] && [ "$_port" -le 65535 ]; then
        case "$_host" in 0.0.0.0) _host="127.0.0.1" ;; ::) _host="::1" ;; esac
        case "$_host" in *:*) _host="[$_host]" ;; esac
        _base_url="http://${_host}:${_port}"
        _remaining=$(( _deadline - $(date +%s) ))
        [ "$_remaining" -gt 0 ] || break
        [ "$_remaining" -le 2 ] || _remaining=2
        if curl -fsS --noproxy '*' --connect-timeout 1 --max-time "$_remaining" \
          "${_base_url}/v1/health" -o "${TMP_DIR}/health.json" 2>/dev/null &&
          grep -Eq '"ok"[[:space:]]*:[[:space:]]*true' "${TMP_DIR}/health.json" &&
          grep -Eq "\"node_id\"[[:space:]]*:[[:space:]]*\"${_node}\"" "${TMP_DIR}/health.json"; then
          DAEMON_HTTP="$_base_url"
          return 0
        fi
      fi
    fi
    sleep 1
  done
  DAEMON_ERROR="Daemon health check timed out for data directory '${DATA_DIR}' (metadata: ${DAEMON_INFO})."
  return 1
}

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
    ok "[dry-run] LIAN_DATA_DIR=${DATA_DIR} ${BIN_DIR}/lian daemon start (20s watchdog); verify health from ${DAEMON_INFO}"
  else
    if start_daemon && wait_daemon_health; then
      DAEMON_RUNNING=1
      ok "liand is healthy at ${DAEMON_HTTP} (data: ${DATA_DIR})"
    else
      warn "$DAEMON_ERROR"
    fi
  fi
fi

# ----------------------------- Output Summary -----------------------
_runtime_cmd="LIAN_DATA_DIR=$(shell_quote "$DATA_DIR") $(shell_quote "${BIN_DIR}/lian")"
if [ -n "$CLOUD_WEB_URL" ]; then
  _cloud_cmd="${_runtime_cmd} cloud login --web-url ${CLOUD_WEB_URL} --email <email>"
else
  _cloud_cmd="${_runtime_cmd} cloud login --web-url <CLOUD_WEB_URL> --email <email>"
fi
_desktop_note="Native desktop bundle not installed by this run (older releases may not contain desktop/); CLI remains available."
_tui_note="TUI bundle not installed by this run (older releases may not contain tui/); any existing TUI bundle is left unchanged."
if [ "$DRY_RUN" -eq 1 ]; then
  _tui_note="TUI bundle not copied by this dry-run; any existing TUI bundle is left unchanged."
elif [ "$INSTALL_SOURCE" = "source" ]; then
  _tui_note="Source installation builds Rust CLI/daemon and optional Web only; package TUI separately with NSH. Any existing TUI bundle is left unchanged."
fi
_install_ok=1
[ -z "$DAEMON_ERROR" ] || _install_ok=0

if [ "$JSON_OUTPUT" -eq 1 ]; then
  printf '{'
  printf '"ok":%s,' "$(json_bool "$_install_ok")"
  printf '"dry_run":%s,' "$(json_bool "$DRY_RUN")"
  printf '"platform":{"os":%s,"arch":%s,"target":%s},' "$(json_str "$OS")" "$(json_str "$ARCH")" "$(json_str "$TARGET")"
  printf '"install_source":%s,' "$(json_str "$INSTALL_SOURCE")"
  printf '"paths":{"bin_dir":%s,"liand":%s,"lian":%s,"data_dir":%s,"daemon_info":%s,"desktop":' \
    "$(json_str "$BIN_DIR")" "$(json_str "${BIN_DIR}/liand")" "$(json_str "${BIN_DIR}/lian")" "$(json_str "$DATA_DIR")" "$(json_str "$DAEMON_INFO")"
  if [ "$DESKTOP_INSTALLED" -eq 1 ]; then json_str "${DATA_DIR}/desktop"; else printf 'null'; fi
  printf ',"tui":'
  if [ "$TUI_BUNDLE_INSTALLED" -eq 1 ]; then json_str "${DATA_DIR}/tui"; else printf 'null'; fi
  printf '},'
  printf '"detected":{"claude_code":%s,"codex":%s,"orca":%s,"docker":%s,"nsh":%s},' \
    "$(json_bool "$HAS_CLAUDE")" "$(json_bool "$HAS_CODEX")" "$(json_bool "$HAS_ORCA")" "$(json_bool "$HAS_DOCKER")" "$(json_bool "$HAS_NSH")"
  printf '"configured":{"claude_code_hooks":%s,"codex_hooks":%s,"autostart":%s,"local_web_bundle":%s,"native_desktop_bundle":%s,"tui_bundle":%s,"daemon_running":%s},' \
    "$(json_bool "$HOOKS_CLAUDE")" "$(json_bool "$HOOKS_CODEX")" "$(json_bool "$AUTOSTART_INSTALLED")" "$(json_bool "$WEB_BUNDLE_INSTALLED")" "$(json_bool "$DESKTOP_INSTALLED")" "$(json_bool "$TUI_BUNDLE_INSTALLED")" "$(json_bool "$DAEMON_RUNNING")"
  printf '"endpoints":{"daemon_http":'
  if [ -n "$DAEMON_HTTP" ]; then json_str "$DAEMON_HTTP"; else printf 'null'; fi
  printf ',"health":'
  if [ -n "$DAEMON_HTTP" ]; then json_str "${DAEMON_HTTP}/v1/health"; else printf 'null'; fi
  printf ',"mcp_command":%s},' "$(json_str "${_runtime_cmd} mcp")"
  printf '"cloud_web_url":%s,' "$(json_str "$CLOUD_WEB_URL")"
  printf '"next_commands":[%s,%s,%s' \
    "$(json_str "${_runtime_cmd} status --json")" \
    "$(json_str "${_runtime_cmd} daemon status")" \
    "$(json_str "$_cloud_cmd")"
  if [ "$DESKTOP_INSTALLED" -eq 1 ]; then
    printf ',%s' "$(json_str "${_runtime_cmd} ui")"
  elif [ "$WEB_BUNDLE_INSTALLED" -eq 1 ]; then
    printf ',%s' "$(json_str "${_runtime_cmd} ui --web")"
  fi
  if [ "$TUI_BUNDLE_INSTALLED" -eq 1 ]; then
    printf ',%s' "$(json_str "${_runtime_cmd} ui --tui")"
  fi
  printf '],"notes":['
  if [ "$DESKTOP_INSTALLED" -eq 0 ]; then json_str "$_desktop_note"; fi
  if [ "$TUI_BUNDLE_INSTALLED" -eq 0 ]; then
    [ "$DESKTOP_INSTALLED" -eq 1 ] || printf ','
    json_str "$_tui_note"
  fi
  printf '],"error":'
  if [ -n "$DAEMON_ERROR" ]; then json_str "$DAEMON_ERROR"; else printf 'null'; fi
  printf '}\n'
else
  if [ "$_install_ok" -eq 0 ]; then step "Binaries installed; daemon startup failed."
  elif [ "$DRY_RUN" -eq 1 ]; then step "Installation preview complete."
  else step "Installation complete!"; fi
  if [ "$DESKTOP_INSTALLED" -eq 1 ]; then log "  Native desktop: ${_runtime_cmd} ui"
  else log "  $_desktop_note"; fi
  if [ "$TUI_BUNDLE_INSTALLED" -eq 1 ]; then log "  TUI: ${_runtime_cmd} ui --tui"
  else log "  $_tui_note"; fi
  log ""
  log "  Verify status (Human / Agent):"
  log "    ${_runtime_cmd} status"
  log "    ${_runtime_cmd} status --json"
  log ""
  if [ "$HAS_CLAUDE" -eq 1 ] && [ "$HOOKS_CLAUDE" -eq 0 ]; then
    log "  Enable Claude Code real-time hooks:"
    log "    ${_runtime_cmd} setup claude-code"
  fi
  if [ "$HAS_CODEX" -eq 1 ] && [ "$HOOKS_CODEX" -eq 0 ]; then
    log "  Enable Codex notify hook:"
    log "    ${_runtime_cmd} setup codex"
  fi
  log "  Connect to Lian Cloud (optional):"
  log "    ${_cloud_cmd}"
  log ""
  log "  MCP Server command (for Claude Code / Codex / Orca):"
  log "    ${_runtime_cmd} mcp"
  log ""
  case ":${ORIG_PATH}:" in
    *":${BIN_DIR}:"*) ;;
    *) warn "Add '${BIN_DIR}' to your shell PATH (e.g. export PATH=\"${BIN_DIR}:\$PATH\")." ;;
  esac
  log "  Keep this data directory in future shells: export LIAN_DATA_DIR=$(shell_quote "$DATA_DIR")"
fi
[ "$_install_ok" -eq 1 ] || exit 1

#!/usr/bin/env bash
set -euo pipefail

# Lian v2 Performance & Security Benchmark Gate
# Validates release binaries against an isolated temporary LIAN_DATA_DIR on an ephemeral port.

IDLE_SECS=60
SETTLE_SECS=6
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LIAND_BIN="${LIAND_BIN:-$ROOT_DIR/target/release/liand}"
LIAN_BIN="${LIAN_BIN:-$ROOT_DIR/target/release/lian}"

usage() {
  cat <<'EOF'
Usage: scripts/bench.sh [OPTIONS]

Options:
  --idle-secs <N>     Idle observation window in seconds (default: 60)
  --settle-secs <N>   Post-warmup settle window before idle measurement (default: 6)
  -h, --help          Show this help text

Environment overrides:
  LIAND_BIN           Path to release liand binary (default: target/release/liand)
  LIAN_BIN            Path to release lian binary  (default: target/release/lian)
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --idle-secs)
      IDLE_SECS="${2:?--idle-secs requires an integer argument}"
      shift 2
      ;;
    --idle-secs=*)
      IDLE_SECS="${1#*=}"
      shift
      ;;
    --settle-secs)
      SETTLE_SECS="${2:?--settle-secs requires an integer argument}"
      shift 2
      ;;
    --settle-secs=*)
      SETTLE_SECS="${1#*=}"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if ! [[ "$IDLE_SECS" =~ ^[0-9]+$ ]] || ! [[ "$SETTLE_SECS" =~ ^[0-9]+$ ]]; then
  echo "Error: --idle-secs and --settle-secs must be non-negative integers." >&2
  exit 2
fi

for cmd in python3 curl; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "Error: required tool '$cmd' not found in PATH." >&2
    exit 1
  fi
done

if [[ ! -x "$LIAND_BIN" ]] || [[ ! -x "$LIAN_BIN" ]]; then
  echo "Error: release binaries not found:" >&2
  echo "  liand: $LIAND_BIN" >&2
  echo "  lian:  $LIAN_BIN" >&2
  echo "Build them first with: cargo build --release" >&2
  exit 1
fi

TMP_DATA_DIR="$(mktemp -d "${TMPDIR:-/tmp}/lian-bench.XXXXXX")"
TMP_DATA_ID="$(python3 - "$TMP_DATA_DIR" <<'PY'
import os, sys
s = os.lstat(sys.argv[1])
print(f"{s.st_dev}:{s.st_ino}")
PY
)"
DAEMON_PID=""
DAEMON_START=""

cleanup() {
  local status="$1"
  trap - EXIT INT TERM
  # Keep the private fixture if ownership or graceful cleanup cannot be verified.
  if ! python3 - "$TMP_DATA_DIR" "$TMP_DATA_ID" "$DAEMON_PID" "$DAEMON_START" "$LIAND_BIN" <<'PY'
import os, select, shutil, signal, stat, sys
from pathlib import Path

data, root_id, pid_text, start, binary = sys.argv[1:]
parent_fd = root_fd = None
name = os.path.basename(data)

def owned_root():
    s = os.fstat(root_fd)
    named = os.stat(name, dir_fd=parent_fd, follow_symlinks=False)
    return (stat.S_ISDIR(s.st_mode) and stat.S_ISDIR(named.st_mode)
            and s.st_uid == os.geteuid() and f"{s.st_dev}:{s.st_ino}" == root_id
            and (named.st_dev, named.st_ino) == (s.st_dev, s.st_ino)
            and stat.S_IMODE(s.st_mode) == 0o700)

try:
    parent_fd = os.open(os.path.dirname(data), os.O_RDONLY | os.O_DIRECTORY)
    root_fd = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent_fd)
    if not owned_root():
        raise RuntimeError()
    if pid_text:
        pid = int(pid_text)
        if pid <= 1 or pid == os.getpid():
            raise RuntimeError()
        try:
            fd = os.pidfd_open(pid)
        except ProcessLookupError:
            fd = None
        if fd is not None:
            try:
                try:
                    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
                except FileNotFoundError:
                    fields = None
                if fields is not None:
                    if not start or fields[19] != start:
                        raise RuntimeError()
                    if fields[0] != "Z":
                        if Path(f"/proc/{pid}/exe").resolve(strict=True) != Path(binary).resolve(strict=True):
                            raise RuntimeError()
                        signal.pidfd_send_signal(fd, signal.SIGINT)
                if not select.select([fd], [], [], 2.0)[0]:
                    raise RuntimeError()
            finally:
                os.close(fd)
    if not owned_root() or not shutil.rmtree.avoids_symlink_attacks:
        raise RuntimeError()
    entries = os.listdir(root_fd)
    if len(entries) > 128:
        raise RuntimeError()
    for entry in entries:
        if not owned_root():
            raise RuntimeError()
        s = os.stat(entry, dir_fd=root_fd, follow_symlinks=False)
        if stat.S_ISDIR(s.st_mode):
            shutil.rmtree(entry, dir_fd=root_fd)
        else:
            os.unlink(entry, dir_fd=root_fd)
    if not owned_root() or os.listdir(root_fd):
        raise RuntimeError()
    print(f"Empty outer benchmark directory retained (safe namespace cleanup): {data} [{root_id}]")
except Exception:
    print("Safe benchmark cleanup refused; private fixture retained or relocated.", file=sys.stderr)
    sys.exit(1)
finally:
    for fd in (root_fd, parent_fd):
        if fd is not None:
            os.close(fd)
PY
  then
    printf 'Retained benchmark fixture: %s\n' "$TMP_DATA_DIR" >&2
    exit 1
  fi
  if [[ -n "$DAEMON_PID" ]]; then
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  exit "$status"
}
trap 'cleanup "$?"' EXIT
trap 'cleanup 130' INT
trap 'cleanup 143' TERM

FAILURES=0
TOTAL_GATES=0
SUMMARY_ROWS=()

record_gate() {
  local name="$1"
  local measured="$2"
  local target="$3"
  local status="$4"
  TOTAL_GATES=$((TOTAL_GATES + 1))
  if [[ "$status" != "PASS" ]]; then
    FAILURES=$((FAILURES + 1))
  fi
  SUMMARY_ROWS+=("$(printf "%-30s %-24s %-15s %s" "$name" "$measured" "$target" "$status")")
}

echo "==> Starting Lian v2 benchmark gate (idle=${IDLE_SECS}s, settle=${SETTLE_SECS}s)"
echo "    data_dir: $TMP_DATA_DIR"

# ---------------------------------------------------------------------------
# Gate 1: Binary Sizes
# ---------------------------------------------------------------------------
read -r LIAND_BYTES LIAND_MB LIAND_OK LIAN_BYTES LIAN_MB LIAN_OK < <(
  python3 - "$LIAND_BIN" "$LIAN_BIN" <<'PY'
import os, sys
liand_sz = os.path.getsize(sys.argv[1])
lian_sz = os.path.getsize(sys.argv[2])
liand_limit = 6 * 1024 * 1024
lian_limit = int(3.5 * 1024 * 1024)
print(
    liand_sz,
    f"{liand_sz / (1024 * 1024):.2f}",
    "PASS" if liand_sz < liand_limit else "FAIL",
    lian_sz,
    f"{lian_sz / (1024 * 1024):.2f}",
    "PASS" if lian_sz < lian_limit else "FAIL",
)
PY
)
record_gate "liand binary size" "${LIAND_MB} MB" "< 6.00 MB" "$LIAND_OK"
record_gate "lian binary size" "${LIAN_MB} MB" "< 3.50 MB" "$LIAN_OK"

# ---------------------------------------------------------------------------
# Start isolated liand on ephemeral port (LIAN_PORT=0)
# ---------------------------------------------------------------------------
HOME="$TMP_DATA_DIR" \
LIAN_DATA_DIR="$TMP_DATA_DIR" \
LIAN_HOST="127.0.0.1" \
LIAN_PORT="0" \
  "$LIAND_BIN" >"$TMP_DATA_DIR/liand.log" 2>&1 &
DAEMON_PID=$!
DAEMON_START="$(python3 - "$DAEMON_PID" <<'PY'
from pathlib import Path
import sys
try:
    print(Path(f"/proc/{int(sys.argv[1])}/stat").read_text().rsplit(")", 1)[1].split()[19])
except FileNotFoundError:
    print("")
PY
)"

DAEMON_JSON="$TMP_DATA_DIR/daemon.json"
READY=0
for _ in $(seq 1 100); do
  if ! kill -0 "$DAEMON_PID" 2>/dev/null; then
    echo "Error: liand exited prematurely during startup:" >&2
    cat "$TMP_DATA_DIR/liand.log" >&2 || true
    exit 1
  fi
  if [[ -f "$DAEMON_JSON" ]]; then
    if parsed="$(python3 - "$DAEMON_JSON" <<'PY' 2>/dev/null
import json, sys
with open(sys.argv[1], "r", encoding="utf-8") as f:
    d = json.load(f)
port = int(d.get("port", 0))
token = d.get("token", "")
ipc_path = d.get("ipc_path") or ""
if port > 0 and token:
    print(f"{port}\t{token}\t{ipc_path}")
else:
    sys.exit(1)
PY
)"; then
      IFS=$'\t' read -r PORT TOKEN IPC_PATH <<< "$parsed"
      if curl --noproxy '*' -sf "http://127.0.0.1:${PORT}/v1/health" >/dev/null 2>&1; then
        READY=1
        break
      fi
    fi
  fi
  sleep 0.1
done

if [[ "$READY" -ne 1 ]]; then
  echo "Error: liand failed to become healthy within 10s:" >&2
  cat "$TMP_DATA_DIR/liand.log" >&2 || true
  exit 1
fi
echo "    liand pid=${DAEMON_PID} port=${PORT} ipc=${IPC_PATH:-none}"

# ---------------------------------------------------------------------------
# Gate 2: P0 Security Check (Mandatory Auth + Strict CORS + Authenticated CLI)
# ---------------------------------------------------------------------------
SEC_HEADERS="$TMP_DATA_DIR/sec_headers.txt"
UNAUTH_CODE="$(curl --noproxy '*' -sS -D "$SEC_HEADERS" -o /dev/null -w "%{http_code}" \
  -H "Origin: https://evil.example" \
  "http://127.0.0.1:${PORT}/v1/tasks")"

CORS_BAD=0
if grep -iE '^access-control-allow-origin:[[:space:]]*(\*|.*evil\.example)' "$SEC_HEADERS" >/dev/null 2>&1; then
  CORS_BAD=1
fi

if [[ "$UNAUTH_CODE" == "401" && "$CORS_BAD" -eq 0 ]]; then
  record_gate "P0 auth + strict CORS" "HTTP ${UNAUTH_CODE}, no bad CORS" "401, no */evil" "PASS"
else
  record_gate "P0 auth + strict CORS" "HTTP ${UNAUTH_CODE}, bad_cors=${CORS_BAD}" "401, no */evil" "FAIL"
fi

if CLI_STATUS_OUT="$("$LIAN_BIN" --data-dir "$TMP_DATA_DIR" status --json 2>"$TMP_DATA_DIR/cli_status.err")"; then
  if python3 -c 'import json, sys; data = json.loads(sys.argv[1]); assert isinstance(data, list)' "$CLI_STATUS_OUT" 2>/dev/null; then
    record_gate "CLI authenticated status" "exit 0 (JSON list)" "exit 0" "PASS"
  else
    record_gate "CLI authenticated status" "exit 0 (invalid JSON)" "exit 0" "FAIL"
  fi
else
  record_gate "CLI authenticated status" "non-zero exit" "exit 0" "FAIL"
fi

# ---------------------------------------------------------------------------
# Gate 3: `lian hook` Latency (50 warm runs: Raw UDS IPC + CLI spawn+IPC)
# ---------------------------------------------------------------------------
HOOK_PAYLOAD='{"session_id":"bench-1","hook_event_name":"PreToolUse","tool_name":"Bash"}'

if [[ -n "$IPC_PATH" && -S "$IPC_PATH" ]]; then
  read -r UDS_MED UDS_P95 UDS_OK < <(
    python3 - "$IPC_PATH" "$TOKEN" "$HOOK_PAYLOAD" <<'PY'
import socket, statistics, struct, sys, time

sock_path, token, payload = sys.argv[1], sys.argv[2].encode(), sys.argv[3].encode()
prov = b"claude-code"
body_len = 1 + len(prov) + 1 + len(token) + len(payload)
frame = struct.pack("<I", body_len) + bytes([len(prov)]) + prov + bytes([len(token)]) + token + payload

def send_once():
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(0.2)
        s.connect(sock_path)
        s.sendall(frame)
        ack = s.recv(1)
        if ack != b"1":
            raise RuntimeError(f"Unexpected UDS ack: {ack!r}")

for _ in range(5):
    send_once()

samples_ms = []
for _ in range(50):
    t0 = time.perf_counter_ns()
    send_once()
    t1 = time.perf_counter_ns()
    samples_ms.append((t1 - t0) / 1_000_000.0)

samples_ms.sort()
med = statistics.median(samples_ms)
p95 = samples_ms[int(len(samples_ms) * 0.95) - 1]
status = "PASS" if med < 0.5 else "FAIL"
print(f"{med:.3f}", f"{p95:.3f}", status)
PY
  )
  record_gate "Hook raw UDS IPC (50x)" "${UDS_MED}ms med / ${UDS_P95}p95" "< 0.50 ms" "$UDS_OK"
else
  record_gate "Hook raw UDS IPC (50x)" "no UDS socket" "< 0.50 ms" "FAIL"
fi

if command -v hyperfine >/dev/null 2>&1; then
  HF_JSON="$TMP_DATA_DIR/hyperfine.json"
  hyperfine --warmup 5 --runs 50 --export-json "$HF_JSON" \
    "printf '%s' '$HOOK_PAYLOAD' | '$LIAN_BIN' --data-dir '$TMP_DATA_DIR' hook claude-code" >/dev/null
  read -r CLI_MED CLI_P95 CLI_OK < <(
    python3 - "$HF_JSON" <<'PY'
import json, statistics, sys
with open(sys.argv[1], "r", encoding="utf-8") as f:
    times_ms = sorted(t * 1000.0 for t in json.load(f)["results"][0]["times"])
med = statistics.median(times_ms)
p95 = times_ms[int(len(times_ms) * 0.95) - 1]
print(f"{med:.2f}", f"{p95:.2f}", "PASS" if med < 0.7 else "FAIL")
PY
  )
else
  read -r CLI_MED CLI_P95 CLI_OK < <(
    python3 - "$LIAN_BIN" "$TMP_DATA_DIR" "$HOOK_PAYLOAD" <<'PY'
import statistics, subprocess, sys, time

lian_bin, data_dir, payload = sys.argv[1], sys.argv[2], sys.argv[3].encode()
cmd = [lian_bin, "--data-dir", data_dir, "hook", "claude-code"]

for _ in range(5):
    subprocess.run(cmd, input=payload, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)

samples_ms = []
for _ in range(50):
    t0 = time.perf_counter_ns()
    subprocess.run(cmd, input=payload, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    t1 = time.perf_counter_ns()
    samples_ms.append((t1 - t0) / 1_000_000.0)

samples_ms.sort()
med = statistics.median(samples_ms)
p95 = samples_ms[int(len(samples_ms) * 0.95) - 1]
print(f"{med:.2f}", f"{p95:.2f}", "PASS" if med < 0.7 else "FAIL")
PY
  )
fi
record_gate "Hook CLI spawn+IPC (50x)" "${CLI_MED}ms med / ${CLI_P95}p95" "< 0.70 ms" "$CLI_OK"

# Clean up synthetic benchmark task so its TTL does not expire during the idle window
curl --noproxy '*' -sf -X DELETE \
  -H "Authorization: Bearer ${TOKEN}" \
  "http://127.0.0.1:${PORT}/v1/tasks/claude-code:bench-1" >/dev/null 2>&1 || true

# ---------------------------------------------------------------------------
# Settle before Idle RSS, SQLite Writes, and Idle WS Frames checks
# ---------------------------------------------------------------------------
echo "==> Waiting ${SETTLE_SECS}s for startup & 5s SQLite flusher to settle..."
sleep "$SETTLE_SECS"

# ---------------------------------------------------------------------------
# Gate 4: Idle RSS (< 10,240 KB = 10 MB)
# ---------------------------------------------------------------------------
RSS_KB="$(awk '/^VmRSS:/ { print $2 }' "/proc/${DAEMON_PID}/status" 2>/dev/null || echo 0)"
RSS_MB="$(python3 -c "print(f'{int(${RSS_KB:-0}) / 1024.0:.2f}')")"
if [[ "$RSS_KB" -gt 0 && "$RSS_KB" -lt 10240 ]]; then
  RSS_OK="PASS"
else
  RSS_OK="FAIL"
fi
record_gate "liand idle RSS" "${RSS_KB} KB (${RSS_MB} MB)" "< 10240 KB" "$RSS_OK"

# ---------------------------------------------------------------------------
# Gate 5: Idle SQLite Writes & Idle WS Frames over IDLE_SECS
# ---------------------------------------------------------------------------
echo "==> Observing idle SQLite writes & WebSocket frames (tier=compact) for ${IDLE_SECS}s..."

read -r SQLITE_CHANGES WS_FRAMES WS_ERR < <(
  python3 - "$TMP_DATA_DIR" "$PORT" "$TOKEN" "$IDLE_SECS" <<'PY'
import base64, json, os, socket, struct, sys, time

data_dir, port, token, idle_secs = sys.argv[1], int(sys.argv[2]), sys.argv[3], int(sys.argv[4])

def stat_db():
    out = {}
    for name in ("lian.db", "lian.db-wal"):
        p = os.path.join(data_dir, name)
        if os.path.exists(p):
            st = os.stat(p)
            out[name] = (st.st_mtime_ns, st.st_size)
        else:
            out[name] = None
    return out

class BufferedSocket:
    def __init__(self, sock, initial=b""):
        self.sock = sock
        self.buf = bytearray(initial)

    def read_exact(self, n, deadline):
        while len(self.buf) < n:
            rem = deadline - time.monotonic()
            if rem <= 0:
                raise TimeoutError()
            self.sock.settimeout(rem)
            chunk = self.sock.recv(max(4096, n - len(self.buf)))
            if not chunk:
                raise EOFError("WebSocket closed by server")
            self.buf.extend(chunk)
        out = bytes(self.buf[:n])
        del self.buf[:n]
        return out

def send_ws_frame(sock, opcode, payload: bytes):
    mask = os.urandom(4)
    b0 = 0x80 | (opcode & 0x0F)
    n = len(payload)
    if n < 126:
        hdr = bytes([b0, 0x80 | n])
    elif n < 65536:
        hdr = bytes([b0, 0x80 | 126]) + struct.pack("!H", n)
    else:
        hdr = bytes([b0, 0x80 | 127]) + struct.pack("!Q", n)
    masked = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))
    sock.sendall(hdr + mask + masked)

def read_ws_message(bsock, sock, deadline):
    msg_opcode = None
    chunks = []
    while True:
        h = bsock.read_exact(2, deadline)
        fin = (h[0] & 0x80) != 0
        opcode = h[0] & 0x0F
        masked = (h[1] & 0x80) != 0
        length = h[1] & 0x7F
        if length == 126:
            length = struct.unpack("!H", bsock.read_exact(2, deadline))[0]
        elif length == 127:
            length = struct.unpack("!Q", bsock.read_exact(8, deadline))[0]
        mask_key = bsock.read_exact(4, deadline) if masked else None
        payload = bsock.read_exact(length, deadline) if length > 0 else b""
        if mask_key is not None:
            payload = bytes(b ^ mask_key[i & 3] for i, b in enumerate(payload))

        if opcode == 0x9:  # Ping -> Pong
            send_ws_frame(sock, 0xA, payload)
            continue
        if opcode == 0xA:  # Pong -> ignore
            continue
        if opcode == 0x8:  # Close
            raise EOFError("Server sent Close frame")

        if opcode != 0x0:
            msg_opcode = opcode
        chunks.append(payload)
        if fin:
            return msg_opcode, b"".join(chunks)

ws_err = "none"
ws_frames = 0
sock = socket.create_connection(("127.0.0.1", port), timeout=5.0)
try:
    ws_key = base64.b64encode(os.urandom(16)).decode("ascii")
    req = (
        f"GET /v1/ws?tier=compact HTTP/1.1\r\n"
        f"Host: 127.0.0.1:{port}\r\n"
        f"Authorization: Bearer {token}\r\n"
        f"Upgrade: websocket\r\n"
        f"Connection: Upgrade\r\n"
        f"Sec-WebSocket-Key: {ws_key}\r\n"
        f"Sec-WebSocket-Version: 13\r\n\r\n"
    ).encode("ascii")
    sock.sendall(req)

    raw_hdr = bytearray()
    hdr_deadline = time.monotonic() + 5.0
    while b"\r\n\r\n" not in raw_hdr:
        rem = hdr_deadline - time.monotonic()
        if rem <= 0:
            raise TimeoutError("WS handshake timeout")
        sock.settimeout(rem)
        chunk = sock.recv(4096)
        if not chunk:
            raise EOFError("WS handshake closed")
        raw_hdr.extend(chunk)

    sep = raw_hdr.index(b"\r\n\r\n")
    status_line = raw_hdr[:sep].split(b"\r\n", 1)[0].decode("latin1")
    if "101" not in status_line:
        raise RuntimeError(f"WS upgrade rejected: {status_line}")

    bsock = BufferedSocket(sock, bytes(raw_hdr[sep + 4:]))

    # Subscribe at compact tier
    send_ws_frame(sock, 0x1, json.dumps({"type": "subscribe", "tier": "compact"}).encode("utf-8"))

    # Read initial Snapshot (and drain any immediate subscribe-resync Snapshot within 1s)
    saw_snapshot = False
    snap_deadline = time.monotonic() + 3.0
    while not saw_snapshot:
        _, payload = read_ws_message(bsock, sock, snap_deadline)
        frame = json.loads(payload.decode("utf-8"))
        if frame.get("type") == "snapshot":
            saw_snapshot = True

    drain_deadline = time.monotonic() + 0.5
    while True:
        try:
            _, payload = read_ws_message(bsock, sock, drain_deadline)
            frame = json.loads(payload.decode("utf-8"))
            if frame.get("type") != "snapshot":
                ws_frames += 1
        except TimeoutError:
            break

    # Snapshot SQLite state right as the idle window begins
    before_db = stat_db()

    idle_deadline = time.monotonic() + idle_secs
    unexpected_types = []
    while time.monotonic() < idle_deadline:
        try:
            _, payload = read_ws_message(bsock, sock, idle_deadline)
            ws_frames += 1
            try:
                ftype = json.loads(payload.decode("utf-8")).get("type", "unknown")
            except Exception:
                ftype = "raw"
            if len(unexpected_types) < 5:
                unexpected_types.append(ftype)
        except TimeoutError:
            break

    after_db = stat_db()
    sqlite_changes = sum(1 for k in ("lian.db", "lian.db-wal") if before_db[k] != after_db[k])
    if unexpected_types:
        ws_err = ",".join(unexpected_types)
    try:
        send_ws_frame(sock, 0x8, b"")
    except Exception:
        pass
    print(sqlite_changes, ws_frames, ws_err)
except Exception as exc:
    print(99, 99, str(exc).replace(" ", "_"))
finally:
    sock.close()
PY
)

if [[ "$SQLITE_CHANGES" == "0" ]]; then
  SQLITE_OK="PASS"
else
  SQLITE_OK="FAIL"
fi
record_gate "Idle SQLite writes (${IDLE_SECS}s)" "${SQLITE_CHANGES} file changes" "0 changes" "$SQLITE_OK"

if [[ "$WS_FRAMES" == "0" && "$WS_ERR" == "none" ]]; then
  WS_OK="PASS"
  WS_MEASURED="0 frames"
else
  WS_OK="FAIL"
  WS_MEASURED="${WS_FRAMES} frames (${WS_ERR})"
fi
record_gate "Idle WS frames (${IDLE_SECS}s)" "$WS_MEASURED" "0 frames" "$WS_OK"

# ---------------------------------------------------------------------------
# Summary Table
# ---------------------------------------------------------------------------
echo ""
echo "=============================================================================="
echo "Lian v2 Performance & Security Gate Summary"
echo "=============================================================================="
printf "%-30s %-24s %-15s %s\n" "Gate" "Measured" "Target" "Status"
echo "------------------------------------------------------------------------------"
for row in "${SUMMARY_ROWS[@]}"; do
  echo "$row"
done
echo "=============================================================================="
PASSED=$((TOTAL_GATES - FAILURES))
if [[ "$FAILURES" -eq 0 ]]; then
  echo "RESULT: PASS (${PASSED}/${TOTAL_GATES} gates passed)"
  exit 0
else
  echo "RESULT: FAIL (${PASSED}/${TOTAL_GATES} gates passed, ${FAILURES} failed)"
  exit 1
fi

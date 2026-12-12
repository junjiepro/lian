#!/usr/bin/env python3
"""Linux-only real packaged TUI smoke; the caller supplies an isolated daemon."""
import errno
import fcntl
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import termios
import time

COLUMNS = int(os.environ.get("LIAN_TUI_SMOKE_COLUMNS", "140"))
ROWS = int(os.environ.get("LIAN_TUI_SMOKE_ROWS", "48"))
assert COLUMNS >= 80 and ROWS >= 24, "TUI smoke requires at least 80×24 cells"
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLUMNS, 0, 0))
original = termios.tcgetattr(slave)
env = {**os.environ, "TERM": "xterm-256color", "LANG": "en_US.UTF-8"}
# Terminal input backends may open /dev/tty, not just inherited stdin.
command = [sys.argv[1]]
if len(sys.argv) > 2:
    command.extend(["--url", sys.argv[2]])
command.extend(["ui", "--tui"])
child = subprocess.Popen(command, stdin=slave, stdout=slave,
                         stderr=slave, env=env, start_new_session=True,
                         preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
output = bytearray()
ansi = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")


def text():
    return ansi.sub("", output.decode("utf-8", errors="replace"))


def screen_text():
    # NSH pushes changed cells: removing ANSI alone cannot reconstruct new labels.
    source = output.decode("utf-8", errors="replace")
    source = re.sub(r"\x1b[\]_][^\x07\x1b]*(?:\x07|\x1b\\)", "", source)
    rows = [[" "] * COLUMNS for _ in range(ROWS)]
    row = column = 0
    for item in re.finditer(r"\x1b\[([0-?]*)([ -/]*)([@-~])|([^\x1b]+)", source):
        if item[4] is not None:
            for character in item[4]:
                if character == "\r": column = 0
                elif character == "\n": row += 1
                elif character.isprintable():
                    if 0 <= row < ROWS and 0 <= column < COLUMNS:
                        rows[row][column] = character
                    column += 2 if ord(character) >= 0x2E80 else 1
        else:
            values = [int(n) if n else 1 for n in item[1].split(";") if not n.startswith("?")]
            value = values[0] if values else 1
            code = item[3]
            if code in ("H", "f"):
                row, column = value - 1, (values[1] if len(values) > 1 else 1) - 1
            elif code == "G": column = value - 1
            elif code == "d": row = value - 1
            elif code == "A": row -= value
            elif code == "B": row += value
            elif code == "C": column += value
            elif code == "D": column -= value
            elif code == "J" and value == 2: rows = [[" "] * COLUMNS for _ in range(ROWS)]
            elif code == "K" and 0 <= row < ROWS:
                start, end = (0, column + 1) if value == 1 else (0, COLUMNS) if value == 2 else (column, COLUMNS)
                rows[row][max(0, start):min(COLUMNS, end)] = [" "] * max(0, min(COLUMNS, end) - max(0, start))
    return "\n".join("".join(line) for line in rows)


def read_until(predicate, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return True
        if select.select([master], [], [], 0.05)[0]:
            try:
                chunk = os.read(master, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                break
            if not chunk:
                break
            output.extend(chunk)
        if child.poll() is not None:
            break
    return predicate()


def cancel(signum, _frame):
    raise SystemExit(128 + signum)


signal.signal(signal.SIGTERM, cancel)
signal.signal(signal.SIGHUP, cancel)

try:
    assert read_until(lambda: "Ctrl+C" in text() and "Isolated TUI smoke" in screen_text(), 6), \
        "Packaged TUI did not render the selected isolated daemon's task"
    # V2 uses the navigation rail, not the old Board tab strip. Exercise the
    # shared command palette through real terminal input at either cell size.
    os.write(master, b"\x0b")  # Ctrl+K
    assert read_until(lambda: "Command Palette" in screen_text(), 2), "Ctrl+K did not open the palette"
    os.write(master, b"Dev Overview")
    read_until(lambda: False, 0.2)
    os.write(master, b"\r")
    assert read_until(lambda: "Coding Agents" in screen_text(), 3), \
        "Keyboard navigation did not switch to the Dev Overview board"
    os.write(master, b"\x0b")
    assert read_until(lambda: "Command Palette" in screen_text(), 2), "Ctrl+K did not reopen the palette"
    os.write(master, b"Open Sources")
    read_until(lambda: False, 0.2)
    os.write(master, b"\r")
    assert read_until(lambda: "Sources & Plugins" in screen_text(), 2), \
        "Enter did not open the Sources panel"
    os.write(master, b"\x1b")
    assert read_until(lambda: "Sources & Plugins" not in screen_text(), 2), \
        "Escape did not close the Sources panel"
    os.write(master, b"\x03")
    assert read_until(lambda: child.poll() is not None, 3), "Ctrl+C did not exit the TUI"
    assert child.wait(timeout=1) == 0, "TUI/CLI exited unsuccessfully"
    assert termios.tcgetattr(slave) == original, "TUI did not restore terminal settings"
    print(f"TUI PTY smoke passed ({COLUMNS}×{ROWS}): local board, keyboard switch, clean exit, terminal restored")
except Exception:
    # Report state markers, never local task/session contents or a full transcript.
    print({"bytes": len(output), "exit": child.poll(), "keys": "Ctrl+C" in text(),
           "agents": "Orca Sessions" in text(), "overview": "Coding Agents" in screen_text(),
           "sources": "Sources & Plugins" in screen_text()},
          file=sys.stderr)
    raise
finally:
    if child.poll() is None:
        os.killpg(child.pid, signal.SIGKILL)
        child.wait(timeout=2)
    os.close(master)
    os.close(slave)

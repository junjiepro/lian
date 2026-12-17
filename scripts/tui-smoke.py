#!/usr/bin/env python3
"""Linux real packaged TUI smoke at 80×24 and 120×36; caller supplies an isolated daemon."""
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
import unicodedata


def cli_command(*args):
    command = [sys.argv[1]]
    if len(sys.argv) > 2:
        command.extend(["--url", sys.argv[2]])
    return command + list(args)


def cancel(signum, _frame):
    raise SystemExit(128 + signum)


signal.signal(signal.SIGTERM, cancel)
signal.signal(signal.SIGHUP, cancel)


def smoke(columns, rows, quit_key):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
    original = termios.tcgetattr(slave)
    env = {**os.environ, "TERM": "xterm", "LANG": "en_US.UTF-8", "NSH_TUI_COLORS": "16"}
    child = subprocess.Popen(cli_command("ui", "--tui"), stdin=slave, stdout=slave, stderr=slave,
                             env=env, start_new_session=True,
                             preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
    output = bytearray()

    def screen_lines():
        # NSH sends changed cells, so stripping escapes cannot reconstruct a screen.
        source = output.decode("utf-8", errors="replace")
        source = re.sub(r"\x1b[\]_]([^\x07\x1b]*)(?:\x07|\x1b\\)", "", source)
        cells = [[" "] * columns for _ in range(rows)]
        row = column = 0
        for item in re.finditer(r"\x1b\[([0-?]*)([ -/]*)([@-~])|([^\x1b]+)", source):
            if item[4] is not None:
                for character in item[4]:
                    if character == "\r":
                        column = 0
                    elif character == "\n":
                        row += 1
                    elif character.isprintable() and not unicodedata.combining(character):
                        width = 2 if unicodedata.east_asian_width(character) in ("W", "F") else 1
                        if 0 <= row < rows and 0 <= column < columns:
                            cells[row][column] = character
                            if width == 2 and column + 1 < columns:
                                cells[row][column + 1] = ""
                        column += width
                continue
            if item[1].startswith("?"):
                if item[1] == "?1049" and item[3] == "h":
                    cells = [[" "] * columns for _ in range(rows)]
                    row = column = 0
                continue
            values = [int(n) if n else 0 for n in item[1].split(";")]
            value = values[0] or 1
            code = item[3]
            if code in ("H", "f"):
                row, column = value - 1, ((values[1] or 1) if len(values) > 1 else 1) - 1
            elif code == "G": column = value - 1
            elif code == "d": row = value - 1
            elif code == "A": row -= value
            elif code == "B": row += value
            elif code == "C": column += value
            elif code == "D": column -= value
            elif code == "J" and values[0] in (2, 3):
                cells = [[" "] * columns for _ in range(rows)]
            elif code == "K" and 0 <= row < rows:
                start, end = (0, column + 1) if values[0] == 1 else (0, columns) if values[0] == 2 else (column, columns)
                for index in range(max(0, start), min(columns, end)):
                    cells[row][index] = " "
        return ["".join(line) for line in cells]

    def screen():
        return "\n".join(screen_lines())

    def read_until(predicate, seconds=2):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if predicate(): return True
            if select.select([master], [], [], 0.03)[0]:
                try:
                    chunk = os.read(master, 65536)
                except OSError as error:
                    if error.errno != errno.EIO: raise
                    break
                if not chunk: break
                output.extend(chunk)
            if child.poll() is not None: break
        return predicate()

    def send(keys):
        os.write(master, keys)

    def selected_line():
        return next((line for line in screen_lines() if re.search(r"▸\s+[●!✓]", line)), "")

    try:
        assert read_until(lambda: "Isolated TUI smoke" in screen() and "Ctrl+C" in screen(), 6), "Packaged TUI did not render the isolated task and keybar"
        lines = screen_lines()
        assert "Lian 涟" in lines[0] and "[1] Inbox" in lines[0] and "[2] Delivered" in lines[0] and "developing" in lines[0], "Top navigation is not one complete cell row"
        assert all(key in lines[-1] for key in ("j/k", "Enter", "Space", "f", "h", "/", "1–9", "?", "Ctrl+K", "r", "Esc", "q", "Ctrl+C")), "Bottom keybar is clipped"
        assert "Ctx%" in screen() and "Source" in screen(), "Task table columns missing"
        send(b"/")
        assert read_until(lambda: "Filter title" in screen()), "Slash did not focus the filter"
        send(b"Isolated TUI")
        assert read_until(lambda: "/ Isolated TUI" in screen() and "Isolated TUI second" in screen()), "Live filter did not retain both isolated rows"
        send(b"\r")
        read_until(lambda: False, 0.1)
        before = selected_line()
        send(b"j")
        assert read_until(lambda: selected_line() != before), "j did not move selection after submitting the filter"
        send(b"k")
        assert read_until(lambda: selected_line() == before), "k did not restore selection"
        send(b"\x1b")  # Clear filter before opening detail (Escape priority).
        read_until(lambda: False, 0.1)
        send(b" ")
        assert read_until(lambda: "Compare 1/3" in screen()), "Space did not select a Contact Compare item"
        send(b"\r")
        assert read_until(lambda: "Telemetry" in screen()), "Enter did not open evidence/actions detail"
        send(b"\x1b")
        read_until(lambda: False, 0.1)
        send(b"\x1b")
        assert read_until(lambda: "Compare 1/3" not in screen()), "Escape did not clear compare selection"
        send(b"2")
        assert read_until(lambda: "Isolated TUI delivery" in screen()), "2 did not switch to Delivered"
        send(b"1")
        assert read_until(lambda: "Isolated TUI second" in screen()), "1 did not switch to Inbox"
        send(b"?")
        assert read_until(lambda: "Terminal keys" in screen()), "? did not open help"
        send(b"\x1b")
        assert read_until(lambda: "Terminal keys" not in screen()), "Escape did not dismiss help"
        send(b"\x0b")  # Ctrl+K, not a synthetic Mod key.
        assert read_until(lambda: "Command Palette" in screen()), "Ctrl+K did not open the shared palette"
        send(b"Dev Overview")
        read_until(lambda: False, 0.1)
        send(b"\r")
        expected_board = "Dev Overview" if columns >= 100 else "Dev Over"
        assert read_until(lambda: "Command Palette" not in screen() and expected_board in screen_lines()[0]), "Enter did not switch the board through the palette"
        send(b"\x0b")
        assert read_until(lambda: "Command Palette" in screen()), "Ctrl+K did not reopen the palette"
        send(b"\x1b")
        assert read_until(lambda: "Command Palette" not in screen()), "Escape did not close the palette"
        send(quit_key)
        assert read_until(lambda: child.poll() is not None, 3), "Quit key did not exit the TUI"
        assert child.wait(timeout=1) == 0, "TUI/CLI exited unsuccessfully"
        assert termios.tcgetattr(slave) == original, "TUI did not restore terminal settings"
        assert b"\x1b[?1049l" in output and b"\x1b[?25h" in output, "TUI did not restore the normal screen and cursor"
        assert not re.search(rb"\x1b\[[0-9;]*(?:38|48);2;", output), "16-color TUI emitted RGB colors"
        # NSH encodes its 16-color palette as ANSI indices 0–15.
        for sgr in re.findall(rb"\x1b\[([0-9;]*)m", output):
            assert all(int(index) < 16 for index in re.findall(rb"(?:38|48);5;(\d+)", sgr)), "TUI used colors outside the 16-color palette"
        print(f"TUI PTY smoke passed ({columns}×{rows}, 16 colors): table, filter, selection, detail, tabs, help, Ctrl+K, clean exit, terminal restored")
    except Exception:
        # State markers only: never dump local task/session contents or credentials.
        print({"size": f"{columns}×{rows}", "bytes": len(output), "exit": child.poll(),
               "keybar": "Ctrl+C" in screen(), "table": "Ctx%" in screen(),
               "help": "Terminal keys" in screen(), "palette": "Command Palette" in screen()}, file=sys.stderr)
        raise
    finally:
        if child.poll() is None:
            # Use the owned terminal's Ctrl+C path, never signal an unverified PID/group.
            send(b"\x03")
            read_until(lambda: child.poll() is not None, 3)
        if child.poll() is None:
            print("TUI child exit is unverified; retain its data and archive resources", file=sys.stderr)
        else:
            child.wait()
            os.close(master)
            os.close(slave)


# Test data remains in the caller's isolated daemon and expires without cleanup polling.
for task_id, title, status in (("tui-smoke", "Isolated TUI smoke", "running"),
                               ("tui-second", "Isolated TUI second", "waiting_input"),
                               ("tui-delivery", "Isolated TUI delivery", "succeeded")):
    # Seed via isolated daemon metadata, not the optional reverse-proxy URL; its
    # token is scoped to the daemon origin, while ui explicitly forwards it.
    emitter = subprocess.Popen([sys.argv[1], "emit", "--id", task_id, "--source", "claude-code", "--title", title,
                                "--status", status, "--ttl-ms", "30000"], stdout=subprocess.DEVNULL)
    # communicate(timeout) does not kill the child; the caller retains failed fixtures.
    emitter.communicate(timeout=3)
    if emitter.returncode:
        raise RuntimeError("Isolated TUI seed command failed")

smoke(80, 24, b"q")
smoke(120, 36, b"\x03")

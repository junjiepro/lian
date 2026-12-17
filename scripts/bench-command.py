#!/usr/bin/env python3
"""Bound benchmark commands without killing an unknown child or changing sample counts."""
from pathlib import Path
import os
import signal
import subprocess
import sys
import time


def alarm(_signum, _frame):
    raise TimeoutError('Benchmark command exit is unverified')


signal.signal(signal.SIGALRM, alarm)


def run(command, root, payload=None, seconds=5, quiet=False):
    env = {name: value for name, value in os.environ.items() if name.upper() in
           {'PATH', 'SYSTEMROOT', 'WINDIR', 'TEMP', 'TMP', 'LANG', 'LC_ALL', 'USER', 'USERNAME'}}
    env.update(HOME=str(root), XDG_DATA_HOME=str(Path(root) / 'share'), XDG_CONFIG_HOME=str(Path(root) / 'config'),
               LIAN_DATA_DIR=str(root), LIAN_NO_KEYCHAIN='1')
    signal.setitimer(signal.ITIMER_REAL, seconds)
    began = time.perf_counter_ns()
    try:
        child = subprocess.Popen(command, env=env, stdin=subprocess.PIPE if payload is not None else subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL if quiet else None,
                                 stderr=subprocess.DEVNULL if quiet else None)
        child.communicate(payload)
        elapsed = (time.perf_counter_ns() - began) / 1_000_000
        if child.returncode:
            raise subprocess.CalledProcessError(child.returncode, command)
        return elapsed
    except TimeoutError:
        # The exact child has not been reaped; retain the whole private namespace.
        with (Path(root) / '.unverified-child').open('x') as marker:
            marker.write('Command exit is unverified; do not dispose this fixture\n')
        raise
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)


if __name__ == '__main__':
    root, seconds, *command = sys.argv[1:]
    run(command, root, seconds=float(seconds))

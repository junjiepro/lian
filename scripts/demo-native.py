#!/usr/bin/env python3
"""Bounded native automation for an owned Lian Golden-demo fixture only."""

import argparse
import ctypes as C
from ctypes import util
import http.client
import json
import os
from pathlib import Path
import re
import select
import signal
import stat
import subprocess
import sys
import time

LIMIT = 64 * 1024
owned_children = set()


class ProbeError(Exception):
    pass


class _PendingRegistryError(ProbeError):
    pass


class _SemanticActionError(ProbeError):
    def __init__(self, reason, matches, inventory_query=None, inventory_cause=None):
        super().__init__('Owned native semantic action refused: ' + reason)
        self.semantic_action = {'reason': reason, 'matches': min(600, matches)}
        if inventory_query is not None and inventory_cause is not None:
            self.semantic_action.update(inventory_query=inventory_query, inventory_cause=inventory_cause)


class _DesktopToolError(ProbeError):
    def __init__(self, tool, operation, failure_kind, return_code, output_bound):
        super().__init__('Native desktop helper status or output bound failed; output suppressed'
                         if failure_kind == 'status-or-bound'
                         else 'Native desktop helper deadline or interruption failed; output suppressed')
        self.desktop_tool = {'tool': tool, 'operation': operation, 'failure_kind': failure_kind,
                             'return_code': return_code if type(return_code) is int and -4095 <= return_code <= 255 else None,
                             'output_bound': output_bound}


def _desktop_operation(argv):
    if argv[0] == 'xdotool' and len(argv) > 1 and argv[1] in ('getwindowpid', 'getwindowgeometry', 'search', 'getactivewindow', 'mousemove', 'getmouselocation', 'click'):
        return argv[1]
    if argv[0] == 'xprop':
        return {'_GTK_FRAME_EXTENTS': 'gtk-frame-extents',
                '_NET_CLIENT_LIST_STACKING': 'client-list-stacking'}.get(argv[-1], 'unknown')
    return 'unknown'


def run(argv):
    binary = {'xdotool': '/usr/bin/xdotool', 'xprop': '/usr/bin/xprop'}.get(argv[0])
    if not binary:
        raise ProbeError('Native desktop helper executable is not pinned')
    child = subprocess.Popen([binary, *argv[1:]], stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd='/')
    owned_children.add(child)
    start = image = None
    try:
        try:
            start, image = process_start(child.pid), str(Path(f'/proc/{child.pid}/exe').resolve(strict=True))
        except (OSError, ProbeError):
            pass
        try:
            stdout, _ = child.communicate(timeout=3)
        except BaseException as error:
            failure_kind = ('timeout' if isinstance(error, subprocess.TimeoutExpired)
                            else 'interruption' if isinstance(error, KeyboardInterrupt) else 'communication')
            failure = _DesktopToolError(argv[0], _desktop_operation(argv), failure_kind, child.returncode, None)
            if child.poll() is None:
                try:
                    if not start or process_start(child.pid) != start or str(Path(f'/proc/{child.pid}/exe').resolve(strict=True)) != image:
                        raise ProbeError('Native child identity changed; state retained')
                    child.send_signal(signal.SIGINT)
                    child.communicate(timeout=3)
                except BaseException:
                    pass
            raise failure from None
        if child.returncode != 0 or len(stdout) > LIMIT:
            raise _DesktopToolError(argv[0], _desktop_operation(argv), 'status-or-bound', child.returncode, len(stdout) > LIMIT)
        return stdout.decode('utf-8', errors='replace')
    finally:
        if child.poll() is not None:
            owned_children.discard(child)


def process_fields(pid):
    raw = Path(f'/proc/{pid}/stat').read_text()
    fields = raw[raw.rfind(')') + 1:].split()
    if len(fields) < 20:
        raise ProbeError('Captured process identity is unavailable')
    return fields


def process_start(pid):
    fields = process_fields(pid)
    if fields[0] in ('Z', 'X'):
        raise ProbeError('Captured fixture process is no longer live')
    return fields[19]


def read_relative(directory, name, limit):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
    with os.fdopen(fd, 'rb') as stream:
        attributes = os.fstat(stream.fileno())
        if not stat.S_ISREG(attributes.st_mode) or attributes.st_size > limit:
            raise ProbeError('Owned relative file type or bound failed')
        raw = stream.read(limit + 1)
        if len(raw) > limit:
            raise ProbeError('Owned relative file exceeded its bound')
        return raw


def guard_root(control, marker=True):
    root = Path(control['root'])
    name = control['root_name']
    if not root.is_absolute() or root.name != name or not name.startswith('lian-golden-') or str(root.parent) != control['parent_root']:
        raise ProbeError('Invalid original fixture root')
    parent = os.fstat(control['_parent_fd'])
    named_parent = os.stat(control['parent_root'], follow_symlinks=False)
    original = os.fstat(control['_root_fd'])
    named = os.stat(name, dir_fd=control['_parent_fd'], follow_symlinks=False)
    if not all(stat.S_ISDIR(item.st_mode) for item in (parent, named_parent, original, named)):
        raise ProbeError('Original fixture directory type changed')
    if original.st_uid != os.geteuid() or stat.S_IMODE(original.st_mode) != 0o700:
        raise ProbeError('Original fixture root is not private to the effective user; state retained')
    if (named_parent.st_dev, named_parent.st_ino) != (parent.st_dev, parent.st_ino):
        raise ProbeError('Original fixture parent pathname was replaced; state retained')
    if str(parent.st_dev) != control['parent_dev'] or str(parent.st_ino) != control['parent_ino'] or str(original.st_dev) != control['root_dev'] or str(original.st_ino) != control['root_ino']:
        raise ProbeError('Original fixture directory FD identity changed')
    if (named.st_dev, named.st_ino) != (original.st_dev, original.st_ino):
        raise ProbeError('Original fixture root pathname was replaced; state retained')
    if marker and read_relative(control['_root_fd'], '.lian-demo-owned', 128).decode() != control['run_id']:
        raise ProbeError('Original fixture marker mismatch')
    return root


def reap_terminal(control):
    record = control.get('terminal_descendant')
    if not isinstance(record, dict) or not isinstance(record.get('pid'), int) or record['pid'] <= 1:
        raise ProbeError('Captured terminal descendant is unknown; state retained')
    if not hasattr(os, 'pidfd_open') or not hasattr(signal, 'pidfd_send_signal'):
        raise ProbeError('Verified pidfd interruption is unavailable; state retained')
    pid, parent_pid = record['pid'], control['terminal_pid']
    if not isinstance(parent_pid, int) or parent_pid <= 1 or parent_pid == pid:
        raise ProbeError('Captured terminal parent is unknown; state retained')
    result = {'status': 'passed', 'pid': pid, 'known_exit': True, 'pidfd_first': True, 'interrupt_sent': False}
    try:
        pidfd = os.pidfd_open(pid, 0)
    except ProcessLookupError:
        try:
            process_fields(pid)
        except FileNotFoundError:
            guard_root(control)
            return {**result, 'exit_proof': 'pidfd ESRCH and fresh process absence'}
        raise ProbeError('Terminal descendant identity is unknown; state retained') from None
    parent_fd = None
    try:
        poller = select.poll()
        poller.register(pidfd, select.POLLIN)
        fields = process_fields(pid)
        if fields[19] != str(record['start']):
            raise ProbeError('Terminal descendant birth changed; state retained')
        if any(events & select.POLLIN for _, events in poller.poll(0)):
            guard_root(control)
            return {**result, 'exit_proof': 'matching birth and pinned pidfd exit'}
        if fields[0] in ('Z', 'X') or str(Path(f'/proc/{pid}/exe').resolve(strict=True)) != record['image']:
            raise ProbeError('Terminal descendant image is unknown; state retained')
        parent_fd = os.pidfd_open(parent_pid, 0)
        if process_start(parent_pid) != str(control['terminal_start']) or str(Path(f'/proc/{parent_pid}/exe').resolve(strict=True)) != control['terminal_executable']:
            raise ProbeError('Captured terminal parent identity changed; state retained')
        current, seen = pid, set()
        for _ in range(12):
            if current == parent_pid:
                break
            if current <= 1 or current in seen:
                raise ProbeError('Terminal descendant ancestry is unknown; state retained')
            seen.add(current)
            current = int(process_fields(current)[1])
        if current != parent_pid:
            raise ProbeError('Terminal descendant ancestry exceeds its bound; state retained')
        parent_poller = select.poll()
        parent_poller.register(parent_fd, select.POLLIN)
        if parent_poller.poll(0):
            raise ProbeError('Captured terminal parent exited before interruption; state retained')
        guard_root(control)
        if process_start(pid) != str(record['start']) or str(Path(f'/proc/{pid}/exe').resolve(strict=True)) != record['image']:
            raise ProbeError('Terminal descendant identity changed before interruption; state retained')
        signal.pidfd_send_signal(pidfd, signal.SIGINT, None, 0)
        if not any(events & select.POLLIN for _, events in poller.poll(3000)):
            raise ProbeError('Terminal descendant is still live after SIGINT; state retained')
        guard_root(control)
        return {**result, 'interrupt_sent': True, 'exit_proof': 'pinned pidfd readiness after SIGINT'}
    finally:
        if parent_fd is not None:
            os.close(parent_fd)
        os.close(pidfd)


def cleanup(control):
    guard_root(control)
    root_fd = control['_root_fd']
    device = os.fstat(root_fd).st_dev
    remaining = 8192
    deadline = time.monotonic() + 6

    def clear(directory, depth):
        nonlocal remaining
        guard_root(control)
        if depth > 32:
            raise ProbeError('Owned cleanup depth exceeded; state retained')
        with os.scandir(directory) as entries:
            for entry in entries:
                name = entry.name
                if directory == root_fd and name == '.lian-demo-owned':
                    continue
                remaining -= 1
                if remaining < 0 or time.monotonic() > deadline:
                    raise ProbeError('Owned cleanup bound exceeded; state retained')
                attributes = os.stat(name, dir_fd=directory, follow_symlinks=False)
                if stat.S_ISDIR(attributes.st_mode):
                    child = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=directory)
                    try:
                        held = os.fstat(child)
                        if (held.st_dev, held.st_ino) != (attributes.st_dev, attributes.st_ino) or held.st_dev != device:
                            raise ProbeError('Owned cleanup child directory identity changed; state retained')
                        clear(child, depth + 1)
                        current = os.stat(name, dir_fd=directory, follow_symlinks=False)
                        if (current.st_dev, current.st_ino) != (held.st_dev, held.st_ino):
                            raise ProbeError('Owned cleanup child pathname changed; state retained')
                        os.rmdir(name, dir_fd=directory)
                    finally:
                        os.close(child)
                elif stat.S_ISREG(attributes.st_mode) or stat.S_ISLNK(attributes.st_mode):
                    os.unlink(name, dir_fd=directory)
                else:
                    raise ProbeError('Owned cleanup encountered an unknown file type; state retained')

    clear(root_fd, 0)
    guard_root(control)
    os.unlink('.lian-demo-owned', dir_fd=root_fd)
    guard_root(control, marker=False)
    if os.listdir(root_fd):
        raise ProbeError('Original fixture root is not empty; state retained')
    return {'status': 'passed', 'directory_contents_removed': True, 'outer_root_removed': False,
            'retained_empty_root': control['root'], 'root_dev': control['root_dev'],
            'root_ino': control['root_ino'], 'entries_removed': 8192 - remaining}


def owned(control, pid, start):
    root = guard_root(control)
    if str(pid) != str(control['app_pid']) and str(pid) != str(control['terminal_pid']):
        raise ProbeError('PID is outside the captured fixture')
    if process_start(pid) != str(start):
        raise ProbeError('Captured process identity changed')
    kind = 'app' if pid == control['app_pid'] else 'terminal'
    if str(Path(f'/proc/{pid}/exe').resolve(strict=True)) != control[f'{kind}_executable']:
        raise ProbeError('Captured executable identity changed')
    return root


def window_pid(window):
    raw = run(['xdotool', 'getwindowpid', str(window)]).strip()
    if not raw.isdecimal():
        raise ProbeError('Window process identity is unavailable')
    return int(raw)


def window_geometry(window, owned_client=True):
    raw = run(['xdotool', 'getwindowgeometry', '--shell', str(window)])
    values = {}
    for line in raw.splitlines():
        key, _, value = line.partition('=')
        if key in ('X', 'Y', 'WIDTH', 'HEIGHT') and re.fullmatch(r'-?\d+', value):
            values[key] = int(value)
    if len(values) != 4:
        raise ProbeError('Native window geometry is unavailable')
    rect = [values['X'], values['Y'], values['WIDTH'], values['HEIGHT']]
    prop = run(['xprop', '-id', str(window), '_GTK_FRAME_EXTENTS'])
    found = re.search(r'=\s*(\d+),\s*(\d+),\s*(\d+),\s*(\d+)', prop)
    if owned_client and found:
        left, right, top, bottom = map(int, found.groups())
        rect = [rect[0] + left, rect[1] + top,
                rect[2] - left - right, rect[3] - top - bottom]
    minimum = 64 if owned_client else 1
    if rect[2] < minimum or rect[3] < minimum:
        raise ProbeError('Native client geometry is too small')
    return rect


def windows_for(pid):
    raw = run(['xdotool', 'search', '--onlyvisible', '--pid', str(pid)])
    windows = []
    for value in raw.splitlines()[:32]:
        if value.isdecimal() and window_pid(value) == pid:
            try:
                windows.append((int(value), window_geometry(value)))
            except ProbeError:
                continue
    if not windows:
        raise ProbeError('No visible window belongs to the captured process')
    return sorted(windows, key=lambda item: item[1][2] * item[1][3], reverse=True)


def intersects(a, b):
    return a[0] < b[0] + b[2] and b[0] < a[0] + a[2] and a[1] < b[1] + b[3] and b[1] < a[1] + a[3]


def contained(rect, outer):
    return rect[0] >= outer[0] and rect[1] >= outer[1] and rect[0] + rect[2] <= outer[0] + outer[2] and rect[1] + rect[3] <= outer[1] + outer[3]


def verify_scene(control, rect):
    for kind in ('app', 'terminal'):
        owned(control, control[f'{kind}_pid'], control[f'{kind}_start'])
    app_window = control['app_window']
    if window_pid(app_window) != control['app_pid']:
        raise ProbeError('Owned Lian window identity changed; capture refused')
    visible = run(['xdotool', 'search', '--onlyvisible', '--pid', str(control['app_pid'])]).splitlines()[:32]
    if str(app_window) not in visible:
        raise ProbeError('Owned Lian client is no longer visible; capture refused')
    app_geometry = window_geometry(app_window)
    if not contained(rect, app_geometry):
        raise ProbeError('Owned Lian client no longer covers the fixed capture region')
    active = int(run(['xdotool', 'getactivewindow']).strip())
    allowed = {control['app_pid'], control['terminal_pid']}
    active_pid = window_pid(active)
    if active_pid not in allowed:
        raise ProbeError('An unrelated window is active; capture refused')
    if active != app_window and not contained(window_geometry(active), rect):
        raise ProbeError('Owned active popup or terminal escapes the capture region')
    stacking = re.findall(r'0x[0-9a-fA-F]+', run(['xprop', '-root', '_NET_CLIENT_LIST_STACKING']))
    active_index = next((i for i, value in enumerate(stacking) if int(value, 16) == active), None)
    if active_index is None:
        anchor = app_window if active_pid == control['app_pid'] else control['terminal_window']
        active_index = next((i for i, value in enumerate(stacking) if int(value, 16) == anchor), None)
    if active_index is None:
        raise ProbeError('Owned active frame is absent from the stacking inventory')
    for window in stacking[active_index + 1:]:
        try:
            geometry = window_geometry(window, owned_client=False)
        except ProbeError:
            raise ProbeError('Upper window geometry cannot be verified; capture refused') from None
        try:
            pid = window_pid(window)
        except ProbeError:
            raise ProbeError('Upper window PID cannot be verified; capture refused') from None
        if pid not in allowed and intersects(geometry, rect):
            raise ProbeError('An unrelated upper window intersects the capture; capture refused')
    if window_pid(app_window) != control['app_pid'] or not contained(rect, window_geometry(app_window)):
        raise ProbeError('Owned Lian client changed during the privacy check; capture refused')
    return {'status': 'passed', 'active_owned_window': active, 'active_owned_pid': active_pid,
            'geometry': rect, 'owned_app_client': app_geometry}


def _inventory_query_error(error):
    from gi.repository import GLib
    # Recognize only the installed AT-SPI remote-query error, not Python exceptions.
    if isinstance(error, GLib.Error) and error.domain == 'atspi_error' and type(error.code) is int and error.code == 1:
        return 'atspi-query-error'
    return 'query-error'


def application_nodes(pid, strict=False):
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
    desktop = Atspi.get_desktop(0)
    app = None
    for i in range(min(desktop.get_child_count(), 64)):
        candidate = desktop.get_child_at_index(i)
        try:
            if candidate.get_process_id() == pid:
                app = candidate
                break
        except Exception:
            continue
    if app is None:
        raise _PendingRegistryError('Captured app is not in the native accessibility registry')
    nodes = []
    stack = [(app, ())]
    while stack and len(nodes) < 600:
        node, ancestry = stack.pop()
        query = 'pid'
        try:
            if node is None and strict:
                raise _SemanticActionError('incomplete-scope', len(nodes), query, 'missing-node')
            if node.get_process_id() != pid:
                if strict:
                    raise _SemanticActionError('incomplete-scope', len(nodes), query, 'pid-mismatch')
                continue
            query = 'state'
            states = node.get_state_set()
            if states is None and strict:
                raise _SemanticActionError('incomplete-scope', len(nodes), query, 'missing-state')
            visible = states.contains(Atspi.StateType.SHOWING) and states.contains(Atspi.StateType.VISIBLE)
            query = 'name'
            name = (node.get_name() or '')[:512]
            query = 'role'
            role = (node.get_role_name() or '').lower()
            geometry = None
            try:
                component = node.get_component_iface()
                box = component.get_extents(Atspi.CoordType.SCREEN) if component else None
                geometry = [box.x, box.y, box.width, box.height] if box else None
            except Exception:
                pass
            item = {'name': name, 'role': role, 'visible': bool(visible), 'geometry': geometry}
            if strict:
                query = 'modal'
                item['_ancestry'] = ancestry
                item['_modal'] = role in ('dialog', 'alert dialog') or states.contains(Atspi.StateType.MODAL)
            nodes.append((node, item))
            query = 'children'
            count = node.get_child_count()
            if strict and (count < 0 or count > 100):
                raise _SemanticActionError('incomplete-scope', len(nodes), query, 'child-bound')
            if strict and len(ancestry) >= 24 and count:
                raise _SemanticActionError('incomplete-scope', len(nodes), query, 'depth-bound')
            if len(ancestry) < 24:
                query = 'child'
                for i in reversed(range(min(count, 100))):
                    child = node.get_child_at_index(i)
                    if child is None and strict:
                        raise _SemanticActionError('incomplete-scope', len(nodes), query, 'missing-node')
                    stack.append((child, ancestry + (i,)))
        except Exception as error:
            if strict:
                if isinstance(error, _SemanticActionError):
                    raise
                raise _SemanticActionError('incomplete-scope', len(nodes), query, _inventory_query_error(error)) from None
    if strict and stack:
        raise _SemanticActionError('incomplete-scope', len(nodes), 'tree', 'node-bound')
    return nodes


def _pending_inventory(error):
    # Missing proxies and recognized native reads can settle; unknown errors cannot.
    action = error.semantic_action
    return (action['reason'] == 'incomplete-scope'
            and action.get('inventory_query') in ('pid', 'state', 'name', 'role', 'modal', 'children', 'child')
            and action.get('inventory_cause') in ('missing-node', 'missing-state', 'atspi-query-error'))


def _semantic_target(control, name, role, rect):
    proof = verify_scene(control, rect)
    pid = control['app_pid']
    if proof['active_owned_pid'] != pid:
        raise _SemanticActionError('owned-app-not-active', 0)
    if window_pid(int(run(['xdotool', 'getactivewindow']).strip())) != pid:
        raise ProbeError('Owned Lian app is not active for this semantic action')
    nodes = application_nodes(pid, strict=True)
    dialogs = [item['_ancestry'] for _, item in nodes if item['visible'] and item['_modal']]
    innermost = [scope for scope in dialogs if not any(other != scope and other[:len(scope)] == scope for other in dialogs)]
    scope = innermost[0] if innermost else None
    choices = []
    for node, item in nodes:
        normal_role = item['role'].replace('push button', 'button').replace('menu item', 'menuitem').replace('combo box', 'combobox')
        if not item['visible'] or item['name'] != name or (role and normal_role != role):
            continue
        action = node.get_action_iface()
        if action:
            for i in range(min(action.get_n_actions(), 8)):
                action_name = action.get_action_name(i).lower()
                if action_name in ('click', 'press', 'activate', 'nsh.activate'):
                    choices.append((node, item, i, action_name))
                    break
    if len(innermost) > 1:
        scoped = [choice for choice in choices if any(choice[1]['_ancestry'][:len(dialog)] == dialog for dialog in innermost)]
        frames = [item['_ancestry'] for _, item in nodes if item['visible'] and item['role'] in ('frame', 'window')]
        if not choices:
            raise _SemanticActionError('target-unavailable', 0)
        # GTK admits nsh.activate through NSH's current native modal guard.
        # Never guess sibling order or use legacy actions to resolve this stack.
        if len(scoped) != 1 or scoped[0][3] != 'nsh.activate' or len(frames) != 1:
            raise _SemanticActionError('ambiguous-modal-scope', len(innermost))
        frame = frames[0]
        if not all(dialog[:len(frame)] == frame for dialog in innermost):
            raise _SemanticActionError('ambiguous-modal-scope', len(innermost))
        scope = next(dialog for dialog in innermost if scoped[0][1]['_ancestry'][:len(dialog)] == dialog)
    if scope is not None:
        scoped = [choice for choice in choices if choice[1]['_ancestry'][:len(scope)] == scope]
        if choices and not scoped:
            raise _SemanticActionError('outside-modal-scope', len(choices))
        choices = scoped
    if len(choices) != 1:
        raise _SemanticActionError('ambiguous-target' if choices else 'target-unavailable', len(choices))
    return choices[0]


def target_ready(control, name, role, rect):
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
    try:
        node, _, _, _ = _semantic_target(control, name, role, rect)
        try:
            states = node.get_state_set()
            if states is None:
                raise _SemanticActionError('incomplete-scope', 1, 'state', 'missing-state')
            if not states.contains(Atspi.StateType.SHOWING) or not states.contains(Atspi.StateType.VISIBLE):
                raise _SemanticActionError('target-changed', 1)
            focused = bool(states.contains(Atspi.StateType.FOCUSED))
            focusable = bool(states.contains(Atspi.StateType.FOCUSABLE))
        except _SemanticActionError:
            raise
        except Exception as error:
            raise _SemanticActionError('incomplete-scope', 1, 'state', _inventory_query_error(error)) from None
    except _SemanticActionError as error:
        if _pending_inventory(error):
            action = error.semantic_action
            return {'status': 'pending', 'ready': False, 'reason': action['reason'],
                    'inventory_query': action['inventory_query'], 'inventory_cause': action['inventory_cause']}
        if error.semantic_action['reason'] not in ('target-unavailable', 'outside-modal-scope', 'owned-app-not-active', 'target-changed'):
            raise
        return {'status': 'pending', 'ready': False, 'reason': error.semantic_action['reason']}
    return {'status': 'passed', 'ready': True, 'app_pid': control['app_pid'],
            'focused': focused, 'focusable': focusable}


def press(control, name, role, rect):
    deadline = time.monotonic() + 5
    inventory_pending, last_inventory, last_error = 0, None, None
    def check_deadline():
        if time.monotonic() >= deadline:
            raise last_error or _SemanticActionError('target-changed', 1)
    while True:
        check_deadline()
        try:
            _semantic_target(control, name, role, rect)
            # Refresh modal ancestry and target; only complete inventories admit a dispatch.
            node, item, index, action_name = _semantic_target(control, name, role, rect)
            check_deadline()
            break
        except _SemanticActionError as error:
            if not _pending_inventory(error) or time.monotonic() >= deadline:
                raise
            inventory_pending = min(255, inventory_pending + 1)
            last_inventory, last_error = error.semantic_action, error
            time.sleep(min(0.1, max(0, deadline - time.monotonic())))
    pid = control['app_pid']
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
    states = node.get_state_set()
    if (node.get_process_id() != pid or (node.get_name() or '')[:512] != name
            or (node.get_role_name() or '').lower() != item['role']
            or not states.contains(Atspi.StateType.SHOWING) or not states.contains(Atspi.StateType.VISIBLE)):
        raise _SemanticActionError('target-changed', 1)
    action = node.get_action_iface()
    if not action or index >= min(action.get_n_actions(), 8) or action.get_action_name(index).lower() != action_name:
        raise _SemanticActionError('target-changed', 1)
    # SCREEN extents are diagnostic only; NSH can expose zero-origin geometry.
    check_deadline()
    if not action.do_action(index):
        raise _SemanticActionError('action-refused', 1)
    return {'status': 'passed', 'action': 'native semantic', 'action_name': action_name,
            'geometry': item['geometry'], 'geometry_used_for_action': False,
            'inventory_refresh_pending_observations': inventory_pending,
            'last_inventory_refresh_pending': last_inventory}


class SelectionEvent(C.Structure):
    _fields_ = [('type', C.c_int), ('serial', C.c_ulong), ('send_event', C.c_int),
                ('display', C.c_void_p), ('requestor', C.c_ulong), ('selection', C.c_ulong),
                ('target', C.c_ulong), ('property', C.c_ulong), ('time', C.c_ulong)]


class XEvent(C.Union):
    _fields_ = [('type', C.c_int), ('selection', SelectionEvent), ('pad', C.c_long * 24)]


def read_clipboard():
    library = util.find_library('X11')
    if not library:
        raise ProbeError('Native clipboard readback is unverified: libX11 missing')
    x = C.CDLL(library)
    signatures = {
        'XOpenDisplay': ([C.c_char_p], C.c_void_p),
        'XDefaultRootWindow': ([C.c_void_p], C.c_ulong),
        'XCreateSimpleWindow': ([C.c_void_p, C.c_ulong, C.c_int, C.c_int, C.c_uint, C.c_uint, C.c_uint, C.c_ulong, C.c_ulong], C.c_ulong),
        'XInternAtom': ([C.c_void_p, C.c_char_p, C.c_int], C.c_ulong),
        'XGetSelectionOwner': ([C.c_void_p, C.c_ulong], C.c_ulong),
        'XConvertSelection': ([C.c_void_p, C.c_ulong, C.c_ulong, C.c_ulong, C.c_ulong, C.c_ulong], C.c_int),
        'XFlush': ([C.c_void_p], C.c_int), 'XConnectionNumber': ([C.c_void_p], C.c_int),
        'XPending': ([C.c_void_p], C.c_int), 'XNextEvent': ([C.c_void_p, C.POINTER(XEvent)], C.c_int),
        'XGetWindowProperty': ([C.c_void_p, C.c_ulong, C.c_ulong, C.c_long, C.c_long, C.c_int, C.c_ulong, C.POINTER(C.c_ulong), C.POINTER(C.c_int), C.POINTER(C.c_ulong), C.POINTER(C.c_ulong), C.POINTER(C.POINTER(C.c_ubyte))], C.c_int),
        'XDestroyWindow': ([C.c_void_p, C.c_ulong], C.c_int), 'XCloseDisplay': ([C.c_void_p], C.c_int),
        'XFree': ([C.c_void_p], C.c_int),
    }
    for name, (arguments, result) in signatures.items():
        getattr(x, name).argtypes, getattr(x, name).restype = arguments, result
    display = x.XOpenDisplay(os.environ.get('DISPLAY', ':1').encode())
    if not display:
        raise ProbeError('Native clipboard readback is unverified: display missing')
    window = 0
    try:
        window = x.XCreateSimpleWindow(display, x.XDefaultRootWindow(display), 0, 0, 1, 1, 0, 0, 0)
        clipboard = x.XInternAtom(display, b'CLIPBOARD', 0)
        utf8 = x.XInternAtom(display, b'UTF8_STRING', 0)
        property_atom = x.XInternAtom(display, b'LIAN_GOLDEN_OWNED_RECEIPT', 0)
        if not x.XGetSelectionOwner(display, clipboard):
            raise ProbeError('Fresh owned Receipt has no clipboard selection owner')
        x.XConvertSelection(display, clipboard, utf8, property_atom, window, 0)
        x.XFlush(display)
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            if not x.XPending(display):
                select.select([x.XConnectionNumber(display)], [], [], max(0, deadline - time.monotonic()))
                continue
            event = XEvent()
            x.XNextEvent(display, C.byref(event))
            if event.type != 31 or event.selection.requestor != window:
                continue
            if event.selection.selection != clipboard or event.selection.target != utf8 or event.selection.property != property_atom:
                raise ProbeError('Native direct UTF8 clipboard transfer is unavailable')
            actual, format_bits, count, remaining = C.c_ulong(), C.c_int(), C.c_ulong(), C.c_ulong()
            data = C.POINTER(C.c_ubyte)()
            try:
                status = x.XGetWindowProperty(display, window, property_atom, 0, LIMIT // 4, 1, 0,
                    C.byref(actual), C.byref(format_bits), C.byref(count), C.byref(remaining), C.byref(data))
                if status or actual.value != utf8 or format_bits.value != 8 or remaining.value or count.value > LIMIT or not data:
                    raise ProbeError('Native clipboard transfer exceeded its bound or format')
                return C.string_at(data, count.value)
            finally:
                if data:
                    x.XFree(data)
        raise ProbeError('Fresh owned Receipt clipboard transfer timed out')
    finally:
        if window:
            x.XDestroyWindow(display, window)
        x.XCloseDisplay(display)


def api(info, method, route, body=None):
    connection = http.client.HTTPConnection('127.0.0.1', int(info['port']), timeout=3)
    headers = {'Authorization': 'Bearer ' + info['token']}
    if body is not None:
        headers['Content-Type'] = 'application/json'
    try:
        connection.request(method, route, None if body is None else json.dumps(body), headers)
        response = connection.getresponse()
        raw = response.read(LIMIT + 1)
        if response.status != 200 or len(raw) > LIMIT:
            raise ProbeError('Owned receipt API status or bound failed')
        return json.loads(raw)
    finally:
        connection.close()


def verify_receipt(control):
    root = owned(control, control['app_pid'], control['app_start'])
    if Path(control['data_dir']) != root / 'data' or not control.get('receipt_copy_selected'):
        raise ProbeError('Clipboard probe requires a fresh owned Receipt selection')
    data_fd = os.open('data', os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=control['_root_fd'])
    try:
        info = json.loads(read_relative(data_fd, 'daemon.json', 8192))
    finally:
        os.close(data_fd)
    if info.get('pid') != control['daemon_pid'] or process_start(control['daemon_pid']) != control['daemon_start'] or info.get('host') != '127.0.0.1' or str(Path(f"/proc/{control['daemon_pid']}/exe").resolve(strict=True)) != control['daemon_executable']:
        raise ProbeError('Owned receipt daemon identity mismatch')
    raw = read_clipboard()
    footer = re.compile(rb'^Receipt: (cap_[0-9a-f]{32}) \xc2\xb7 Created \(Unix ms\): ([0-9]+)$', re.M)
    found = list(footer.finditer(raw))
    if len(found) != 1:
        raise ProbeError('Clipboard is not the fresh owned Receipt; contents suppressed')
    capsule_id = found[0].group(1).decode('ascii')
    capsule = api(info, 'GET', '/v1/context/capsules/' + capsule_id)
    if capsule.get('origin_task_id') != control['task_id']:
        raise ProbeError('Clipboard capsule has another origin; contents suppressed')
    receipt = api(info, 'POST', '/v1/receipts', {'capsule_id': capsule_id, 'format': 'pr', 'include_diff': True, 'anonymize_paths': True})
    expected = receipt.get('content', '').encode()
    normalize = lambda value: footer.sub(lambda match: match.group(0)[:-len(match.group(2))] + b'<export-time>', value)
    if not expected or receipt.get('capsule_id') != capsule_id or normalize(raw) != normalize(expected):
        raise ProbeError('Same-capsule Receipt differs beyond its export timestamp; contents suppressed')
    synthetic = ('Synthetic' + 'Golden' + 'Credential' + str(12345)).encode()
    if synthetic in raw or receipt.get('redactions_applied', 0) < 1 or b'[REDACTED' not in raw:
        raise ProbeError('Synthetic credential redaction proof failed; contents suppressed')
    if control['goal'].encode() not in raw:
        raise ProbeError('Receipt omitted the owned transcript goal; contents suppressed')
    return {'status': 'passed', 'clipboard_bytes': len(raw), 'same_capsule_origin_verified': True,
            'grounded_goal_present': True, 'synthetic_credential_absent': True,
            'redactions_applied': receipt['redactions_applied'], 'clipboard_contents_printed_or_saved': False,
            'comparison': 'same capsule; only footer export timestamp normalized'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('scan', 'target-ready', 'press', 'windows', 'verify-scene', 'receipt', 'cleanup', 'reap-terminal'))
    parser.add_argument('--control', required=True)
    parser.add_argument('--root-fd', required=True, type=int)
    parser.add_argument('--parent-fd', required=True, type=int)
    parser.add_argument('--name')
    parser.add_argument('--role')
    parser.add_argument('--rect')
    args = parser.parse_args()
    if args.control != '-' or args.root_fd < 3 or args.parent_fd < 3 or args.root_fd == args.parent_fd:
        raise ProbeError('Owned control requires stdin and original directory FDs')
    raw = sys.stdin.buffer.read(8193)
    if len(raw) > 8192:
        raise ProbeError('Owned control exceeded its bound')
    control = json.loads(raw)
    control['_root_fd'], control['_parent_fd'] = args.root_fd, args.parent_fd
    guard_root(control)
    if args.operation not in ('cleanup', 'reap-terminal'):
        owned(control, control['app_pid'], control['app_start'])
    rect = json.loads(args.rect) if args.rect else control.get('capture_rect')
    if args.operation == 'cleanup':
        result = cleanup(control)
    elif args.operation == 'reap-terminal':
        result = reap_terminal(control)
    elif args.operation == 'scan':
        result = {'nodes': [item for _, item in application_nodes(control['app_pid'])]}
    elif args.operation in ('press', 'target-ready'):
        if not args.name or not rect:
            raise ProbeError('Semantic action requires a target and capture geometry')
        result = (press if args.operation == 'press' else target_ready)(control, args.name, args.role, rect)
    elif args.operation == 'windows':
        result = {'app': windows_for(control['app_pid']), 'terminal': windows_for(control['terminal_pid'])}
    elif args.operation == 'verify-scene':
        if not rect:
            raise ProbeError('Capture verification requires geometry')
        result = verify_scene(control, rect)
    else:
        result = verify_receipt(control)
    output = json.dumps(result, separators=(',', ':'))
    if len(output.encode()) > LIMIT:
        raise ProbeError('Owned native probe result exceeded its bound')
    print(output)


def failure_diagnostic(error):
    kinds = ((_PendingRegistryError, 'pending-registry'), (ProbeError, 'probe'),
             (subprocess.TimeoutExpired, 'timeout'), (KeyboardInterrupt, 'interrupt'),
             (OSError, 'os'), (json.JSONDecodeError, 'json'), (KeyError, 'key'),
             (TypeError, 'type'), (ValueError, 'value'), (SystemExit, 'exit'))
    kind = next((name for exception, name in kinds if isinstance(error, exception)), 'other')
    origin, frame = 0, error.__traceback__
    for _ in range(32):
        if frame is None:
            break
        if frame.tb_frame.f_code.co_filename == __file__:
            origin = frame.tb_lineno if 1 <= frame.tb_lineno <= 1024 else 0
        frame = frame.tb_next
    result = {'kind': kind, 'source_origin': origin}
    if isinstance(error, _DesktopToolError):
        result['desktop_tool'] = error.desktop_tool
    if isinstance(error, _SemanticActionError):
        result['semantic_action'] = error.semantic_action
    return result


if __name__ == '__main__':
    try:
        main()
    except BaseException as error:
        try:
            print(json.dumps(failure_diagnostic(error), separators=(',', ':')))
        except BaseException:
            pass
        if isinstance(error, ProbeError):
            print(str(error), file=sys.stderr)
        else:
            print('Owned native probe aborted (' + type(error).__name__ + '); contents suppressed', file=sys.stderr)
        sys.exit(73 if any(child.poll() is None for child in owned_children) else 1)

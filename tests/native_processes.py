import ctypes
import os
import re
import select
import signal
import struct
import subprocess
import sys
import time
from collections.abc import Iterator
from contextlib import ExitStack, closing
from pathlib import Path

import pytest

if sys.platform == "darwin":
    _libc = ctypes.CDLL(None, use_errno=True)
    _libproc = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)


def process_arguments(pid: int) -> tuple[list[bytes], list[bytes]]:
    """Return argv and environment with their original NUL-delimited boundaries."""
    if sys.platform == "darwin":
        mib = (ctypes.c_int * 3)(1, 49, pid)  # CTL_KERN, KERN_PROCARGS2
        data = ctypes.create_string_buffer(os.sysconf("SC_ARG_MAX"))
        length = ctypes.c_size_t(len(data))
        if _libc.sysctl(mib, 3, data, ctypes.byref(length), None, 0) != 0:
            raise OSError(ctypes.get_errno(), f"cannot read argv for pid {pid}")
        raw = data.raw[:length.value]
        argc = struct.unpack_from("i", raw)[0]
        # Skip the executable path and alignment padding before argv[0].
        entries = raw[raw.index(b"\0", struct.calcsize("i")) + 1:].lstrip(b"\0").split(b"\0")
        return entries[:argc], entries[argc:]
    process = Path(f"/proc/{pid}")
    command = (process / "cmdline").read_bytes().removesuffix(b"\0").split(b"\0")
    return command, (process / "environ").read_bytes().split(b"\0")


def executable_path(pid: int) -> str | None:
    try:
        if sys.platform == "darwin":
            path = ctypes.create_string_buffer(4096)  # PROC_PIDPATHINFO_MAXSIZE
            if _libproc.proc_pidpath(pid, path, len(path)) > 0:
                return os.fsdecode(path.value)
            return None
        return os.readlink(f"/proc/{pid}/exe")
    except OSError:
        return None


def wait_for_input_poll(pid: int) -> None:
    # The rendered frame alone does not establish that the input read has begun.
    deadline = time.monotonic() + 2
    if sys.platform == "darwin":
        # ps does not expose the kernel wait channel, even per thread.
        # A zero-duration sample takes one stack snapshot without waiting a second.
        while time.monotonic() < deadline:
            sample = subprocess.run(
                ["/usr/bin/sample", str(pid), "0", "-file", "/dev/stdout"],
                capture_output=True, text=True, check=True, timeout=2,
            )
            if re.search(r"\bkevent(?:64)?\s+\(in libsystem_kernel\.dylib\)", sample.stdout):
                return
        pytest.fail("event reader never entered kevent")
    while time.monotonic() < deadline:
        for path in Path(f"/proc/{pid}/task").glob("*/wchan"):
            try:
                if "ep_poll" in path.read_text():
                    return
            except FileNotFoundError:
                continue  # A directory listing or preview worker just finished.
    pytest.fail("event reader never entered epoll")


def _pids() -> Iterator[int]:
    if sys.platform == "darwin":
        count = _libproc.proc_listallpids(None, 0)
        entries = (ctypes.c_int * (count + 64))()
        yield from entries[:_libproc.proc_listallpids(entries, ctypes.sizeof(entries))]
    else:
        yield from (int(path.name) for path in Path("/proc").iterdir() if path.name.isdecimal())


def tagged_processes(tag: str) -> Iterator[tuple[int, list[bytes], list[bytes]]]:
    marker = f"TDNEXT_TEST_SESSION={tag}".encode()
    for pid in _pids():
        try:
            command, environ = process_arguments(pid)
            if marker in environ:
                yield pid, environ, command
        except OSError:
            continue


def attached_session(tag: str, expected_panes: int) -> str | None:
    sessions: dict[str, set[bytes]] = {}
    for _pid, environ, _command in tagged_processes(tag):
        pane = next((entry.removeprefix(b"ZELLIJ_PANE_ID=") for entry in environ
                     if entry.startswith(b"ZELLIJ_PANE_ID=")), b"")
        name = next((entry.removeprefix(b"ZELLIJ_SESSION_NAME=") for entry in environ
                     if entry.startswith(b"ZELLIJ_SESSION_NAME=")), b"")
        if name and pane:
            session = os.fsdecode(name)
            sessions.setdefault(session, set()).add(pane)
            if len(sessions[session]) >= expected_panes:
                return session
    return None


def terminate_tagged(tag: str) -> None:
    if sys.platform == "darwin":
        _terminate_tagged_darwin(tag)
        return
    with ExitStack() as stack:
        handles: list[int] = []
        for pid, _environ, _command in tagged_processes(tag):
            try:
                handle = os.pidfd_open(pid)
                stack.callback(os.close, handle)
                signal.pidfd_send_signal(handle, signal.SIGTERM)
                handles.append(handle)
            except ProcessLookupError:
                continue
        for handle in handles:
            exited = select.poll()
            exited.register(handle, select.POLLIN)
            if not exited.poll(1000):
                try:
                    signal.pidfd_send_signal(handle, signal.SIGKILL)
                except ProcessLookupError:
                    continue
                if not exited.poll(1000):
                    raise AssertionError(f"Tagged process did not exit after SIGKILL: pidfd={handle}")


def _terminate_tagged_darwin(tag: str) -> None:
    marker = f"TDNEXT_TEST_SESSION={tag}".encode()
    for pid, _environ, _command in tagged_processes(tag):
        # PROC_PIDUNIQIDENTIFIERINFO exposes the PID incarnation used by
        # proc_signal_with_audittoken. The kernel rejects a recycled PID.
        identifier = ctypes.create_string_buffer(56)
        if _libproc.proc_pidinfo(pid, 17, ctypes.c_uint64(0), identifier, len(identifier)) != len(identifier):
            continue
        version = struct.unpack_from("I", identifier, 32)[0]
        token = (ctypes.c_uint * 8)(0, 0, 0, 0, 0, pid, 0, version)
        with closing(select.kqueue()) as queue:
            watch = select.kevent(
                pid, filter=select.KQ_FILTER_PROC, flags=select.KQ_EV_ADD | select.KQ_EV_ONESHOT,
                fflags=select.KQ_NOTE_EXIT,
            )
            try:
                queue.control([watch], 0)
            except ProcessLookupError:
                continue
            for sig in (signal.SIGTERM, signal.SIGKILL):
                try:
                    # Only residual processes carrying this exact private test tag.
                    if marker not in process_arguments(pid)[1] or queue.control(None, 1, 0):
                        break
                    error = _libproc.proc_signal_with_audittoken(token, sig)
                    if error:
                        raise OSError(error, os.strerror(error))
                except ProcessLookupError:
                    break
                except OSError:
                    # KERN_PROCARGS2 can stop reporting a process as it exits.
                    if queue.control(None, 1, 0.1):
                        break
                    raise
                if queue.control(None, 1, 1):
                    break
            else:
                raise AssertionError(f"Tagged process did not exit after SIGKILL: pid={pid}")


def pane_id_of(environ: list[bytes]) -> str:
    raw = next(
        (entry.removeprefix(b"ZELLIJ_PANE_ID=") for entry in environ if entry.startswith(b"ZELLIJ_PANE_ID=")),
        b"",
    )
    try:
        return os.fsdecode(raw)
    except (ValueError, OSError):
        return ""


def exe_matches_expected(pid: int, expected_binary: str | Path) -> bool:
    try:
        # Keep Linux's live inode reference even if the executable was renamed or unlinked.
        actual = executable_path(pid) if sys.platform == "darwin" else f"/proc/{pid}/exe"
        return actual is not None and os.path.samefile(actual, expected_binary)
    except OSError:
        return False


def monitor_pid(name: str, tag: str) -> int | None:
    marker = f"ZELLIJ_SESSION_NAME={name}".encode()
    for pid, environ, command in tagged_processes(tag):
        if marker in environ and len(command) == 1 and Path(os.fsdecode(command[0])).name == "btop":
            try:
                if sys.platform == "darwin":
                    actual = Path(executable_path(pid) or "").name
                else:
                    actual = Path(f"/proc/{pid}/comm").read_text().strip()
            except OSError:
                continue
            if actual == "btop":
                return pid
    return None

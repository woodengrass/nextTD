import os
import pty
import socket
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from native_environment import native_env as native_env
from native_session import NativeSession, wait_for


def run_with_terminal(args: list[str], env: dict[str, str]) -> subprocess.CompletedProcess[bytes]:
    master, slave = pty.openpty()
    try:
        return subprocess.run(args, env=env, stdin=slave, capture_output=True, timeout=5)
    finally:
        os.close(slave)
        os.close(master)


def test_list_sessions_leaves_stale_socket_for_the_binder(native_env: tuple[dict[str, str], str]) -> None:
    env, core = native_env
    path = Path(env["ZELLIJ_SOCKET_DIR"]) / "contract_version_1" / "tdnext"
    path.parent.mkdir(mode=0o700)
    with socket.socket(socket.AF_UNIX) as stale:
        stale.bind(str(path))
    result = subprocess.run([core, "list-sessions", "--short"], env=env, capture_output=True, text=True, timeout=5)
    assert result.stdout == ""
    assert path.is_socket(), "list-sessions must not unlink an endpoint that a concurrent start can replace"


def test_desktop_launch_does_not_wait_for_an_unresponsive_session(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, core = native_env
    path = Path(env["ZELLIJ_SOCKET_DIR"]) / "contract_version_1" / "tdnext"
    path.parent.mkdir(mode=0o700)
    with socket.socket(socket.AF_UNIX) as stalled:
        stalled.bind(str(path))
        stalled.listen()
        started = time.monotonic()
        session = NativeSession(tmp_path, env, core)
        try:
            assert session.name == "tdnext-2"
            assert time.monotonic() - started < 5, "desktop waited on a stalled server"
        finally:
            session.close()


def test_desktop_reports_long_session_socket_path_before_switching_terminal_screen(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, core = native_env
    with TemporaryDirectory(prefix="tdn-", dir="/tmp") as short:
        limit = 104 if sys.platform == "darwin" else 108
        suffix_bytes = len(os.fsencode(f"{short}//contract_version_1/tdnext-2"))
        isolated = {**env, "ZELLIJ_SOCKET_DIR": str(Path(short) / ("x" * (limit - suffix_bytes)))}
        session = NativeSession(tmp_path, isolated, core)
        try:
            assert session.name == "tdnext"
            result = run_with_terminal(
                [isolated["TDNEXT_DESKTOP_BINARY"], "--core", core, str(tmp_path)], isolated
            )
            assert result.returncode == 1
            assert b"IPC socket path is too long" in result.stderr
            assert b"\x1b[?1049h" not in result.stdout
        finally:
            session.close()


def test_existing_stock_session_survives_new_core_session(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    """Two independent sessions on one socket keep separate return tabs.

    Both sessions run the supported Rust desktop and patched core; the old
    stock-vs-core flag distinction is gone. What survives is isolation:
    each session navigates Settings open/back independently and the first
    session's btop survives.
    """
    env, core = native_env
    original = NativeSession(tmp_path, env, core)
    try:
        monitor = wait_for(original.btop_pid)
        newer = NativeSession(tmp_path, env, core)
        try:
            assert (original.name, newer.name) == ("tdnext", "tdnext-2")
            newer.open_settings()
            newer.back_to("Files")
            original.open_settings()
            original.back_to("Files")
            assert original.btop_pid() == monitor
        except BaseException:
            newer.close()
            raise
    finally:
        original.close()
    try:
        wait_for(lambda: newer.sessions() == {"tdnext-2"})
        result = run_with_terminal([core, "attach", "tdnext"], env)
        assert result.returncode == 1
        assert b"No session with the name 'tdnext' found!" in result.stderr
    finally:
        newer.close()

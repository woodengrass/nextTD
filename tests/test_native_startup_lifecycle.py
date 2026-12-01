import os
import select
import signal
import socket
import subprocess
import sys
import uuid
from pathlib import Path

import pytest
from native_environment import native_env_without_btop as native_env_without_btop
from native_session import NativeSession


class StopBeforeLaunch(Exception):
    pass


def test_native_startup_does_not_unlink_an_in_progress_peer_socket(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str], monkeypatch: pytest.MonkeyPatch
) -> None:
    env, binary = native_env_without_btop
    socket_dir = Path(env["ZELLIJ_SOCKET_DIR"]) / "contract_version_1"
    socket_dir.mkdir()
    peer_path = socket_dir / "peer-starting"
    original_run = subprocess.run

    def run(command: list[str], **kwargs):
        if command[0] == "tmux" and "new-session" in command:
            assert peer_path.exists(), "starting a session removed another server's bound socket"
            raise StopBeforeLaunch
        return original_run(command, **kwargs)

    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
        peer.bind(str(peer_path))
        monkeypatch.setattr(subprocess, "run", run)
        with pytest.raises(StopBeforeLaunch):
            NativeSession(tmp_path, env, binary)


def test_monitor_pid_does_not_confuse_a_probe_for_monitor(tmp_path: Path) -> None:
    session = NativeSession.__new__(NativeSession)
    session.name = f"pid-probe-{uuid.uuid4().hex}"
    session.tmux_name = f"tmux-{session.name}"
    # A real executable named btop, with a flag distinguishing the probe.
    stub = tmp_path / "btop"
    # Compile a native stub so the test can run independently of the system cat's signature.
    subprocess.run(
        ["cc", "-x", "c", "-o", stub, "-"],
        input=(
            "#include <stdio.h>\n"
            "int main(void) {\n"
            '    puts("ready");\n'
            "    fflush(stdout);\n"
            "    getchar();\n"
            "    return 0;\n"
            "}\n"
        ),
        text=True, check=True,
    )
    env = {**os.environ, "ZELLIJ_SESSION_NAME": session.name, "TDNEXT_TEST_SESSION": session.tmux_name}
    with subprocess.Popen(
        [stub, "--version"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env,
    ) as probe, subprocess.Popen(
        [stub], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env,
    ) as monitor:
        try:
            for process in (probe, monitor):
                assert process.stdout is not None
                assert select.select([process.stdout], [], [], 5)[0]
                assert process.stdout.readline().strip() == "ready"
            assert session.btop_pid() == monitor.pid
            monitor.terminate()
            monitor.wait(timeout=5)
            assert session.btop_pid() is None
        finally:
            probe.terminate()
            monitor.terminate()


def test_cleanup_terminates_only_the_exact_tagged_session(monkeypatch: pytest.MonkeyPatch) -> None:
    tag = f"cleanup-{uuid.uuid4().hex}"
    code = "import os; print('ready', flush=True); os.read(0, 1)"

    def start(session_tag: str) -> subprocess.Popen[str]:
        return subprocess.Popen(
            [sys.executable, "-c", code], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, env={**os.environ, "TDNEXT_TEST_SESSION": session_tag}, text=True,
        )

    with start(tag) as owned, start(f"{tag}-other") as other:
        try:
            for process in (owned, other):
                assert process.stdout is not None
                assert select.select([process.stdout], [], [], 5)[0]
                assert process.stdout.readline().strip() == "ready"
            def report_success(command: list[str], **_kwargs) -> subprocess.CompletedProcess[str]:
                return subprocess.CompletedProcess(command, 0, "", "")

            monkeypatch.setattr(subprocess, "run", report_success)
            session = NativeSession.__new__(NativeSession)
            session.binary = "zellij"
            session.name = "session"
            session.env = {}
            session.tmux_socket = "isolated-socket"
            session.tmux_name = tag
            session.close()
            assert owned.wait(timeout=5) == -signal.SIGTERM
            assert other.poll() is None
        finally:
            owned.terminate()
            other.terminate()


def test_cleanup_escalates_when_tagged_process_ignores_termination(monkeypatch: pytest.MonkeyPatch) -> None:
    tag = f"stubborn-{uuid.uuid4().hex}"
    code = "import os,signal; signal.signal(signal.SIGTERM, signal.SIG_IGN); print('ready', flush=True); os.read(0,1)"
    with subprocess.Popen(
        [sys.executable, "-c", code], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        env={**os.environ, "TDNEXT_TEST_SESSION": tag}, text=True,
    ) as process:
        try:
            assert process.stdout is not None
            assert select.select([process.stdout], [], [], 5)[0]
            assert process.stdout.readline().strip() == "ready"

            def report_success(command: list[str], **_kwargs) -> subprocess.CompletedProcess[str]:
                return subprocess.CompletedProcess(command, 0, "", "")

            monkeypatch.setattr(subprocess, "run", report_success)
            session = NativeSession.__new__(NativeSession)
            session.binary = "zellij"
            session.name = "session"
            session.env = {}
            session.tmux_socket = "isolated-socket"
            session.tmux_name = tag
            session.close()
            assert process.wait(timeout=3) == -signal.SIGKILL
        finally:
            process.kill()

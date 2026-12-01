import errno
import fcntl
import os
import signal
from pathlib import Path

import anyio
import pytest

from tdnext.core.errors import PluginError
from tdnext.plugins.shell.transport import _TIOCSIG, PtySession


@pytest.mark.anyio
@pytest.mark.parametrize("ioctl_available", [True, False], ids=["escalate-on-pty", "fail-closed"])
async def test_stubborn_foreground_shell_cleanup_uses_its_pty(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, ioctl_available: bool
) -> None:
    shell = tmp_path / "stubborn-shell"
    shell.write_text("#!/bin/sh\ntrap '' HUP\nprintf 'SHELL_READY\\n'\nexec /bin/sleep 60\n", encoding="utf-8")
    shell.chmod(0o755)
    monkeypatch.setenv("SHELL", str(shell))
    monkeypatch.setenv("HOME", str(tmp_path))
    session = PtySession(tmp_path)
    master = session.master
    assert master is not None
    sent: list[int] = []
    ioctl = fcntl.ioctl

    def trace_signal(fd: int, request: int, signum: int = 0) -> int:
        assert fd == master and request == _TIOCSIG
        sent.append(signum)
        if not ioctl_available:
            raise OSError(errno.ENOTTY, "PTY is unavailable")
        return ioctl(fd, request, signum)

    try:
        output = bytearray()
        with anyio.fail_after(8):
            while b"SHELL_READY" not in output:
                await anyio.wait_readable(master)
                output.extend(os.read(master, 4096))
        assert os.tcgetpgrp(master) == session.process.pid
        with monkeypatch.context() as trace:
            trace.setattr(fcntl, "ioctl", trace_signal)
            if ioctl_available:
                await session.aclose()
                assert sent == [signal.SIGHUP, signal.SIGKILL]
                assert session.process.returncode == -signal.SIGKILL
            else:
                with pytest.raises(PluginError, match="Cannot safely force-terminate"):
                    await session.aclose()
                assert sent == [signal.SIGHUP]
                assert session.process.poll() is None
    finally:
        # This is our direct child, with no competing waiter.
        session.process.kill()
        with anyio.CancelScope(shield=True):
            try:
                await session.aclose()
            finally:
                await anyio.to_thread.run_sync(session.process.wait)

"""The empty workspace is informational and does not echo terminal input."""

import os
import pty
import select
import subprocess

from native_environment import resolve_desktop


def test_empty_workspace_does_not_echo_unavailable_shortcuts() -> None:
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(
            [resolve_desktop(), "--internal-empty-pane"], stdin=slave, stdout=subprocess.PIPE,
        ) as pane:
            try:
                assert pane.stdout is not None
                assert select.select([pane.stdout], [], [], 5)[0], "empty workspace did not start"
                assert pane.stdout.readline() == b"No views enabled. Enable a view and restart the desktop.\n"
                # Finish the input with canonical EOF so the pane has drained it before we check for echo.
                os.write(master, b"\x1bo\x1b1\x1b2\x1b3\n\x04")
                assert pane.wait(timeout=5) == 0
                if select.select([master], [], [], 0)[0]:
                    assert os.read(master, 1024) == b"", "empty workspace echoed input"
            finally:
                pane.kill()
                pane.wait()
    finally:
        os.close(master)
        os.close(slave)

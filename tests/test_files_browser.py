"""Launch the configured editor from Rust Files and inspect its arguments and environment."""

from __future__ import annotations

import os
import select
import signal
import subprocess
import sys
import time
from pathlib import Path

import pytest
from files_pty import FilesPty, require_files_binary
from native_processes import wait_for_input_poll


def test_editor_runs_configured_command_with_selected_real_file_and_restored_env(tmp_path: Path) -> None:
    """B1: pressing ``e`` runs ``$EDITOR`` (with flags) on the selected file.

    B2: the editor child sees the restored ``PATH`` and none of the
    ``TDNEXT_*`` bootstrap markers.
    """
    binary = require_files_binary()
    work = tmp_path / "work"
    work.mkdir()
    source = work / "notes.txt"
    source.write_text("existing content", encoding="utf-8")
    state_dir = tmp_path / "state"
    state_dir.mkdir()
    log_args = tmp_path / "argv.log"
    log_env = tmp_path / "env.log"
    log_done = tmp_path / "editor.done"
    fake_editor = tmp_path / "fake-editor"
    fake_editor.write_text(
        "#!/bin/sh\nset -e\n"
        'printf "%s\\n" "$@" >> "$LOG_ARGS"\n'
        'printf "PATH=%s\\n" "${PATH-<unset>}" >> "$LOG_ENV"\n'
        'for marker in TDNEXT_PATH_BOOTSTRAPPED TDNEXT_ORIGINAL_PATH TDNEXT_ORIGINAL_PATH_PRESENT; do\n'
        '  eval "value=\\${$marker-<unset>}"\n'
        '  printf "%s=%s\\n" "$marker" "$value" >> "$LOG_ENV"\n'
        "done\n"
        ': > "$LOG_DONE"\n',
        encoding="utf-8",
    )
    fake_editor.chmod(0o755)
    restored_path = "restored-sentinel-path"
    pty = FilesPty(
        binary,
        work,
        state_dir,
        extra_env={
            "EDITOR": f"{fake_editor} --flag",
            "LOG_ARGS": str(log_args),
            "LOG_ENV": str(log_env),
            "LOG_DONE": str(log_done),
            "PATH": "sentinel-should-be-replaced",
            "TDNEXT_PATH_BOOTSTRAPPED": "1",
            "TDNEXT_ORIGINAL_PATH_PRESENT": "1",
            "TDNEXT_ORIGINAL_PATH": restored_path,
        },
    )
    try:
        pty.wait_for("notes.txt")
        pty.send("e")

        deadline = time.monotonic() + 20.0
        # The argv log is created before the editor writes the environment.
        while not log_done.is_file():
            if time.monotonic() > deadline:
                raise AssertionError(f"fake editor did not finish recording; screen:\n{pty.screen()}")
            time.sleep(0.05)
        assert log_args.read_text(encoding="utf-8").splitlines() == ["--flag", str(source)]
        assert dict(
            line.split("=", 1) for line in log_env.read_text(encoding="utf-8").splitlines()
        ) == {
            "PATH": restored_path,
            "TDNEXT_PATH_BOOTSTRAPPED": "<unset>",
            "TDNEXT_ORIGINAL_PATH": "<unset>",
            "TDNEXT_ORIGINAL_PATH_PRESENT": "<unset>",
        }
        assert source.read_text(encoding="utf-8") == "existing content"
        pty.wait_for("notes.txt")
    finally:
        pty.close()


def test_actions_and_symlink_preview_visibly_distinguish_raw_names(tmp_path: Path) -> None:
    root = tmp_path / "files"
    root.mkdir()
    # APFS requires UTF-8 filenames but still allows arbitrary bytes in a symlink target.
    raw_byte = b"" if sys.platform == "darwin" else b"\xff"
    name = os.fsdecode(b"odd?\\" + raw_byte + b"\x1b\x7f\xc2\x85")
    (root / name).symlink_to(os.fsdecode(b"target\xfe"))
    visible = r"odd?\\" + (r"\xff" if raw_byte else "") + r"\u{1b}\u{7f}\u{85}"
    pane = FilesPty(require_files_binary(), root, tmp_path)
    try:
        pane.wait_for(r"Link to target\xfe", timeout=3)
        pane.send("y")
        pane.wait_for("Copied: " + visible, timeout=3)
        pane.send("d")
        frame = pane.wait_for("Directories and their contents will be removed.")
        detail = frame.split("Delete permanently?", 1)[1].splitlines()[1]
        assert visible in detail
        pane.send("Enter", "r")
        frame = pane.wait_for("Continue")
        assert visible in frame.split("Rename to", 1)[1].splitlines()[3]
        pane.send("End", "Z", "Enter")
        # The input already shows the new name before Enter submits the rename.
        pane.wait_for(visible + "Z", without="Continue")
        assert (root / (name + "Z")).is_symlink()
    finally:
        pane.close()


def see(master: int, marker: bytes) -> bytes:
    output = b""
    deadline = time.monotonic() + 5
    while marker not in output:
        assert select.select([master], [], [], max(0, deadline - time.monotonic()))[0], output[-500:]
        chunk = os.read(master, 65536)
        assert chunk, output[-500:]
        output += chunk
    return output


@pytest.mark.parametrize("signum", [signal.SIGTERM, signal.SIGHUP], ids=["SIGTERM", "SIGHUP"])
def test_signal_with_live_pty_restores_terminal(tmp_path: Path, signum: signal.Signals) -> None:
    import fcntl
    import termios

    (tmp_path / "signal-ready").touch()
    master, slave = os.openpty()
    termios.tcsetwinsize(slave, (24, 100))

    def control_terminal() -> None:
        os.setsid()
        # Darwin revokes the controlling tty when its session leader exits.
        # Keep it attached but outside the session so we can inspect its mode.
        if sys.platform != "darwin":
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

    proc = None
    try:
        proc = subprocess.Popen(
            [require_files_binary(), str(tmp_path)], stdin=slave, stdout=slave, stderr=slave,
            preexec_fn=control_terminal,
        )
        output = see(master, b"signal-ready")
        assert b"\x1b[?1049h" in output
        # A rendered directory is not evidence that keyboard input is live.
        os.write(master, b"?")
        see(master, b"Arrows/j/k:")
        proc.send_signal(signum)
        see(master, b"\x1b[?1049l")
        assert proc.wait(timeout=2) == 0
        flags = termios.tcgetattr(slave)[3]
        assert flags & termios.ECHO and flags & termios.ICANON
    finally:
        # On Darwin the child can block in ttyclose while output is pending.
        # Close both ends before waiting for a failed probe's child to exit.
        os.close(slave)
        os.close(master)
        if proc is not None:
            proc.kill()
            proc.wait(timeout=2)


@pytest.mark.parametrize("operation", ["idle", "copying", "no-controlling-tty"])
def test_master_hangup_exits_during_event_read(tmp_path: Path, operation: str) -> None:
    import fcntl
    import termios

    source = tmp_path / "source"
    source.mkdir()
    (source / "ready-file").touch()
    if operation == "copying":
        for i in range(2048):
            (source / f"child-{i}").touch()
    dest = tmp_path / "z-destination"
    dest.mkdir()
    directory = tmp_path if operation == "copying" else source
    master, slave = os.openpty()
    termios.tcsetwinsize(slave, (24, 100))

    def control_terminal() -> None:
        os.setsid()
        if operation != "no-controlling-tty":
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

    proc = None
    try:
        proc = subprocess.Popen(
            [require_files_binary(), str(directory)],
            stdin=slave, stdout=slave, stderr=subprocess.PIPE, preexec_fn=control_terminal,
        )
        copying = operation == "copying"
        see(master, b"z-destination" if copying else b"ready-file")
        if copying:
            os.write(master, b"yj\r")
            see(master, b"Empty folder")
            os.write(master, b"p")
            deadline = time.monotonic() + 3
            while not any(dest.iterdir()):
                assert time.monotonic() < deadline, "copy never started"
        wait_for_input_poll(proc.pid)
        if copying:
            assert not (dest / "source/ready-file").exists(), "transfer already finished"
        os.close(master)
        master = -1
        _, errors = proc.communicate(timeout=2)
        assert proc.returncode == 0, errors.decode(errors="replace")
    finally:
        os.close(slave)
        if master >= 0:
            os.close(master)
        if proc is not None:
            proc.kill()
            proc.wait(timeout=2)

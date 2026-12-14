import errno
import json
import os
import re
import shlex
import subprocess
import sys
import time
from collections.abc import Iterator
from contextlib import ExitStack
from pathlib import Path

import pytest
from native_environment import native_env as native_env
from native_session import NativeSession, wait_for

PANE = """\
import os
import sys
import tty

tty.setraw(0)
os.write(1, (sys.argv[2] + "_READY").encode())
with open(sys.argv[1], "rb") as commands:
    for line in commands:
        os.write(1, bytes.fromhex(line.decode()))
"""


class DesktopOutput:
    def __init__(self, session: NativeSession, wire: Path, cleanup: ExitStack):
        self.session = session
        self.wire = wire
        self.cleanup = cleanup

    def tmux(self, *args: str) -> str:
        return subprocess.check_output(
            ["tmux", "-S", self.session.tmux_socket, *args, "-t", self.session.tmux_name],
            env=self.session.env, text=True, timeout=5,
        )

    def see(self, text: str) -> None:
        wait_for(lambda: text in self.tmux("capture-pane", "-p"))

    def spawn(self, name: str, *placement: str) -> tuple[str, Path]:
        fifo = self.wire.parent / name
        os.mkfifo(fifo)
        pane_id = self.session.action("new-pane", *placement, "--", sys.executable, "-c", PANE, str(fifo), name).strip()
        self.see(f"{name}_READY")
        # A disappearing last writer would exit the pane and trigger its own repaint.
        keep_open = wait_for(lambda: self.open_writer(fifo))
        self.cleanup.callback(os.close, keep_open)
        return pane_id, fifo

    @staticmethod
    def open_writer(fifo: Path) -> int | None:
        try:
            return os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
        except OSError as exc:
            if exc.errno != errno.ENXIO:
                raise
            return None

    def quiet_wire_offset(self) -> int:
        size = self.wire.stat().st_size
        last_change = time.monotonic()

        def quiet_offset() -> tuple[int] | None:
            nonlocal size, last_change
            current_size = self.wire.stat().st_size
            if current_size != size:
                size, last_change = current_size, time.monotonic()
            return (size,) if time.monotonic() - last_change >= 0.15 else None

        offset, = wait_for(quiet_offset)
        return offset

    def write_hidden(self, pane_id: str, fifo: Path, text: str) -> None:
        initial = f"{fifo.name}_READY".encode()
        with self.session.subscribe_to_pane(pane_id, fifo.with_suffix(".output"), initial) as output:
            offset = self.quiet_wire_offset()
            self.write(fifo, b"\x1b[2J\x1b[1;1H" + text.encode())
            wait_for(lambda: text.encode() in output.read_bytes())
            # Include deferred renders as well as bytes since the write.
            deadline = time.monotonic() + 0.2
            while time.monotonic() < deadline:
                rendered = self.wire.read_bytes()[offset:]
                assert not rendered, f"Hidden output from {pane_id} wrote {len(rendered)} host bytes: {rendered[:80]!r}"
                time.sleep(0.01)

    @staticmethod
    def write(fifo: Path, data: bytes) -> None:
        with os.fdopen(os.open(fifo, os.O_WRONLY | os.O_NONBLOCK), "w") as commands:
            commands.write(data.hex() + "\n")


@pytest.fixture
def desktop_output(tmp_path: Path, native_env: tuple[dict[str, str], str]) -> Iterator[DesktopOutput]:
    env, binary = native_env
    home = tmp_path / "home"
    home.mkdir()
    env["HOME"] = str(home)
    work = tmp_path / "work"
    work.mkdir()
    (work / "sample.txt").write_text("FILES_READY\n")
    session = NativeSession(work, env, binary)
    with ExitStack() as cleanup:
        desktop = DesktopOutput(session, tmp_path / "wire", cleanup)
        try:
            desktop.see("FILES_READY")
            subprocess.run(
                ["tmux", "-S", session.tmux_socket, "pipe-pane", "-O", "-t", session.tmux_name,
                 f"cat > {shlex.quote(str(desktop.wire))}"],
                env=env, check=True, timeout=5,
            )
            wait_for(desktop.wire.exists)
            yield desktop
        finally:
            session.close()


@pytest.mark.parametrize("placement", ["--floating", "--direction=right"])
def test_pane_behind_fullscreen_float_stays_quiet(desktop_output: DesktopOutput, placement: str) -> None:
    desktop = desktop_output
    hidden_id, hidden = desktop.spawn("COVERED", placement)
    foreground_id, foreground = desktop.spawn("FULLSCREEN", "--floating")
    desktop.write(foreground, b"\x1b[2J\x1b[1;1HFULLSCREEN_ARMED\x1b[6;8H\x1b[?25l")
    desktop.see("FULLSCREEN_ARMED")
    desktop.session.action("toggle-fullscreen", "--pane-id", foreground_id)
    wait_for(lambda: "COVERED_READY" not in desktop.tmux("capture-pane", "-p"))

    desktop.write_hidden(hidden_id, hidden, "COVERED_LATEST")

    desktop.session.action("toggle-fullscreen", "--pane-id", foreground_id)
    if placement != "--floating":
        desktop.session.action("hide-floating-panes", "--tab-id", str(desktop.session.tab_id("Files")))
    desktop.session.action("focus-pane-id", hidden_id)
    desktop.see("COVERED_LATEST")


def test_collapsed_stack_only_repaints_when_its_title_changes(desktop_output: DesktopOutput) -> None:
    desktop = desktop_output
    panes = json.loads(desktop.session.action("list-panes", "--json"))
    files_id = next(f"terminal_{pane['id']}" for pane in panes if pane["is_focused"])
    stacked_id, stacked = desktop.spawn("STACKED", "--direction=right")
    desktop.session.action("stack-panes", "--", files_id, stacked_id)
    desktop.session.action("focus-pane-id", files_id)
    desktop.see("FILES_READY")
    assert "STACKED_READY" not in desktop.tmux("capture-pane", "-p")

    desktop.write_hidden(stacked_id, stacked, "STACKED_LATEST")
    desktop.write(stacked, b"\x1b]2;UPDATED_STACK_TITLE\x1b\\")
    desktop.see("UPDATED_STACK_TITLE")
    desktop.session.action("focus-pane-id", stacked_id)
    desktop.see("STACKED_LATEST")


def test_collapsed_stack_shows_scrollback_before_foreground_output(desktop_output: DesktopOutput) -> None:
    desktop = desktop_output
    visible_id, visible = desktop.spawn("VISIBLE", "--direction=down")
    collapsed_id, collapsed = desktop.spawn("COLLAPSED", "--direction=down")
    # Use short titles so the scrollback indicator has room in the header.
    desktop.write(visible, b"\x1b]2;Visible\x1b\\")
    desktop.write(collapsed, b"\x1b]2;Collapsed\x1b\\")
    desktop.session.action("stack-panes", "--", visible_id, collapsed_id)
    desktop.session.action("focus-pane-id", visible_id)
    desktop.see("VISIBLE_READY")
    desktop.see("Collapsed")
    assert "COLLAPSED_READY" not in desktop.tmux("capture-pane", "-p")

    desktop.quiet_wire_offset()
    scrollback = re.compile(r"Collapsed[^\n]*\[ SCROLL: 0/[1-9]\d{2} \]")
    assert not scrollback.search(desktop.tmux("capture-pane", "-p"))
    desktop.write(collapsed, b"short line\r\n" * 200)
    try:
        wait_for(
            lambda: scrollback.search(desktop.tmux("capture-pane", "-p")),
            timeout=2,
        )
    except AssertionError as exc:
        raise AssertionError("Collapsed header did not show the new scrollback count") from exc

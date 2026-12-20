import json
import os
import re
import shlex
import subprocess
import time
from pathlib import Path

from native_environment import native_env as native_env
from native_session import NativeSession, wait_for

from tdnext.core.models import PluginState
from tdnext.core.state import StateStore


def test_native_shell_interaction_and_settings_preserve_the_process(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, binary = native_env
    home = tmp_path / "home"
    home.mkdir()
    env.update({"HOME": str(home), "SHELL": "/bin/bash", "HISTFILE": str(home / "history"), "INPUTRC": "/dev/null"})
    env.pop("BASH_ENV", None)
    ids = frozenset({"desktop", "files", "shell", "settings"})
    StateStore(tmp_path / "state" / "plugins.json").write(PluginState(installed=ids, enabled=ids))
    session = NativeSession(tmp_path, env, binary, expected_tabs=3)
    try:
        session.send_key("M-2")
        wait_for(lambda: session.active_tab() == session.tab_id("Shell"))
        def shell_pane():
            panes = json.loads(session.action("list-panes", "--all", "--json"))
            return next(
                (item for item in panes if "tdnext.pane view shell" in (item.get("terminal_command") or "")), None
            )

        pane = wait_for(shell_pane)
        pane_id = f"terminal_{pane['id']}"
        session.send_key(
            "printf '\\033]0;shell-icon-and-window\\007\\033]1;shell-icon\\007"
            "\\033]2;shell-window\\033\\\\'; printf 'TITLE_%s\\n' SENT"
        )
        session.send_key("Enter")
        wait_for(lambda: "TITLE_SENT" in session.action("dump-screen", "--pane-id", pane_id))
        session.send_key("printf 'NATIVE_%s\\n' WAIT; read -r answer; printf 'NATIVE_RESULT:%s\\n' \"$answer\"")
        session.send_key("Enter")
        wait_for(lambda: "NATIVE_WAIT" in session.action("dump-screen", "--pane-id", pane_id))
        session.open_settings()
        session.back_to("Shell")
        title = subprocess.run(
            ["tmux", "-S", session.tmux_socket, "display-message", "-p", "-t", session.tmux_name, "#{pane_title}"],
            env=env, capture_output=True, text=True, check=True, timeout=5,
        )
        assert title.stdout.strip() == "tdnext"
        session.send_key("hello")
        session.send_key("Enter")
        wait_for(lambda: "NATIVE_RESULT:hello" in session.action("dump-screen", "--pane-id", pane_id))
        subprocess.run(
            ["tmux", "-S", session.tmux_socket, "resize-window", "-t", session.tmux_name, "-x", "140", "-y", "40"],
            env=env, capture_output=True, check=True, timeout=5,
        )
        session.send_key("printf 'NATIVE_SIZE:'; stty size")
        session.send_key("Enter")
        wait_for(lambda: re.search(r"NATIVE_SIZE:\d+ \d+", session.action("dump-screen", "--pane-id", pane_id)))
        panes = json.loads(session.action("list-panes", "--all", "--json"))
        resized = next(item for item in panes if item["id"] == pane["id"])
        screen = session.action("dump-screen", "--pane-id", pane_id)
        assert f"NATIVE_SIZE:{resized['pane_content_rows']} {resized['pane_content_columns']}" in screen
        session.send_key("exit")
        session.send_key("Enter")
        def shell_has_exited() -> bool:
            current = json.loads(session.action("list-panes", "--all", "--json"))
            item = next((candidate for candidate in current if candidate["id"] == pane["id"]), None)
            return item is None or item["exited"]

        wait_for(shell_has_exited)
        assert session.active_tab() == session.tab_id("Shell")
    finally:
        session.close()


def test_hidden_shell_output_only_reaches_the_client_when_shown(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, binary = native_env
    home = tmp_path / "home"
    home.mkdir()
    env.update({"HOME": str(home), "SHELL": "/bin/sh", "PS1": "TDNEXT_SHELL_READY> "})
    env.pop("ENV", None)
    ids = frozenset({"desktop", "files", "shell", "settings"})
    StateStore(tmp_path / "state" / "plugins.json").write(PluginState(installed=ids, enabled=ids))
    gate = tmp_path / "release-output"
    os.mkfifo(gate)
    wire = tmp_path / "host-output"
    work = tmp_path / "work"
    work.mkdir()
    (work / "sample.txt").write_text("FILES_STABLE\n")
    session = NativeSession(work, env, binary)
    tmux = ["tmux", "-S", session.tmux_socket]

    def capture_host() -> str:
        return subprocess.check_output(
            [*tmux, "capture-pane", "-p", "-t", session.tmux_name],
            env=env, text=True, timeout=5,
        )

    try:
        shell_tab = session.tab_id("Shell")
        session.send_key("M-2")
        wait_for(lambda: session.active_tab() == shell_tab)
        wait_for(lambda: "TDNEXT_SHELL_READY>" in capture_host())
        # The running command can change from the launcher to the shell after exec.
        panes = json.loads(session.action("list-panes", "--all", "--json"))
        shell_panes = [pane for pane in panes if pane["tab_id"] == shell_tab and not pane["is_plugin"]]
        assert len(shell_panes) == 1, panes
        pane_id = f"terminal_{shell_panes[0]['id']}"
        session.send_key(
            f"printf 'PANE_%s\\n' READY; read -r value < {shlex.quote(str(gate))}; "
            "printf 'HIDDEN_%s\\n' \"$value\""
        )
        session.send_key("Enter")
        wait_for(lambda: "PANE_READY" in session.action("dump-screen", "--pane-id", pane_id))
        session.switch("Files")
        wait_for(lambda: "FILES_STABLE" in capture_host())
        subprocess.run(
            [*tmux, "pipe-pane", "-O", "-t", session.tmux_name, f"cat > {shlex.quote(str(wire))}"],
            env=env, check=True, timeout=5,
        )
        wait_for(wire.exists)
        # The Files focus repaint can arrive after the preview is already on screen.
        # Start measuring only once the terminal pipe has gone quiet.
        last_change = time.monotonic()
        size = wire.stat().st_size

        def quiet_offset() -> tuple[int] | None:
            nonlocal last_change, size
            current_size = wire.stat().st_size
            if current_size != size:
                last_change = time.monotonic()
                size = current_size
            return (size,) if time.monotonic() - last_change >= 0.15 else None

        with session.subscribe_to_pane(pane_id, tmp_path / "shell-output", b"PANE_READY") as output:
            offset, = wait_for(quiet_offset)
            fd = os.open(gate, os.O_WRONLY | os.O_NONBLOCK)
            with os.fdopen(fd, "w") as writer:
                writer.write("LATEST\n")

            wait_for(lambda: b"HIDDEN_LATEST" in output.read_bytes())
            # Include deferred renders and cursor-only frames.
            deadline = time.monotonic() + 0.25
            while time.monotonic() < deadline:
                rendered = wire.read_bytes()[offset:]
                assert not rendered, f"Hidden pane output reached the host: {rendered[:80]!r}"
                time.sleep(0.01)

        session.send_key("M-2")
        wait_for(lambda: b"HIDDEN_LATEST" in wire.read_bytes())
    finally:
        session.close()

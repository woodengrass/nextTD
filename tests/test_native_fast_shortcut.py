import os
import re
import subprocess
import sys
from pathlib import Path

import pytest
from native_environment import native_env as native_env
from native_processes import tagged_processes, terminate_tagged
from native_session import NativeSession, wait_for

from tdnext.core.models import PluginState
from tdnext.core.session import SESSION_ENV
from tdnext.core.state import StateStore


@pytest.fixture
def isolated_native(tmp_path: Path, native_env: tuple[dict[str, str], str]) -> tuple[dict[str, str], str]:
    base, binary = native_env
    excluded = {
        "BASH_ENV", "ENV", "TMUX", "TMUX_PANE", "TDNEXT_SESSION_SNAPSHOT", "TDNEXT_PATH_BOOTSTRAPPED",
        "TDNEXT_ORIGINAL_PATH", "TDNEXT_ORIGINAL_PATH_PRESENT",
    }
    env = {key: value for key, value in base.items() if key not in excluded}
    home = tmp_path / "home"
    home.mkdir()
    env.update({
        "HOME": str(home),
        "HISTFILE": str(home / "history"),
        "INPUTRC": "/dev/null",
        "SHELL": "/bin/bash",
        "TDNEXT_TEST_EXPECTED_PATH": env["PATH"],
        "PYTHONDONTWRITEBYTECODE": "1",
    })
    return env, binary


def capture(session: NativeSession) -> str:
    return subprocess.run(
        ["tmux", "-S", session.tmux_socket, "capture-pane", "-p", "-t", session.tmux_name],
        env=session.env, capture_output=True, text=True, check=True, timeout=5,
    ).stdout


def visible(session: NativeSession, *expected: str) -> str:
    def screen() -> str | None:
        text = capture(session)
        return text if all(part in text for part in expected) else None

    try:
        return wait_for(screen, timeout=20)
    except AssertionError as exc:
        raise AssertionError(f"Expected {expected!r} on the terminal; screen:\n{capture(session)}") from exc


def actions_finished(session: NativeSession) -> bool:
    for _pid, _environ, command in tagged_processes(session.tmux_name):
        if b"open-header" in command or b"tdnext.plugins.desktop.shortcut" in command:
            return False
        if len(command) > 1 and Path(os.fsdecode(command[0])).name == "zellij" and command[1] == b"action":
            return False
    return True


def close_session(session: NativeSession) -> None:
    try:
        session.stop_tmux()
    finally:
        terminate_tagged(session.tmux_name)


def open_shortcut(session: NativeSession) -> None:
    session.send_key("M-o")
    visible(session, "Settings", "Back", "> General", "Provider:", "Style:")
    wait_for(lambda: actions_finished(session))


def test_shortcut_returns_to_shell_process_and_uses_original_session_snapshot(
    tmp_path: Path, isolated_native: tuple[dict[str, str], str]
) -> None:
    env, binary = isolated_native
    ids = frozenset({"desktop", "files", "monitor", "settings", "shell"})
    store = StateStore(tmp_path / "state" / "plugins.json")
    store.write(PluginState(installed=ids, enabled=ids))
    session = NativeSession(tmp_path, env, binary, expected_tabs=4)
    try:
        visible(session, "Tool (Files)")
        btop_pid = wait_for(session.btop_pid)
        session.send_key("M-3")
        visible(session, "Tool (Shell)")
        session.send_key("printf 'BEFORE_PID_%s\\n' \"$$\"")
        session.send_key("Enter")
        pid_before = wait_for(lambda: re.search(r"BEFORE_PID_(\d+)", capture(session))).group(1)

        store.write(PluginState(installed=ids, enabled=ids - {"settings"}))
        open_shortcut(session)
        session.send_key("Escape")
        visible(session, "Tool (Shell)")
        wait_for(lambda: actions_finished(session))
        session.send_key(
            "printf 'AFTER_PID_%s\\nSNAP_%s\\nBOOT_%s\\nPATH_%s\\n' \"$$\" "
            "\"${TDNEXT_SESSION_SNAPSHOT-absent}\" \"${TDNEXT_PATH_BOOTSTRAPPED-absent}\" "
            '"$([ "$PATH" = "$TDNEXT_TEST_EXPECTED_PATH" ] && printf same || printf changed)"'
        )
        session.send_key("Enter")
        after = visible(session, "SNAP_absent", "BOOT_absent", "PATH_same")
        pid_after = re.search(r"AFTER_PID_(\d+)", after)
        assert pid_after is not None
        assert pid_after.group(1) == pid_before
        assert session.btop_pid() == btop_pid
    finally:
        close_session(session)


def test_disabled_header_shortcut_does_not_open_a_phantom_action(
    tmp_path: Path, isolated_native: tuple[dict[str, str], str]
) -> None:
    env, binary = isolated_native
    ids = frozenset({"desktop", "files", "monitor"})
    StateStore(tmp_path / "state" / "plugins.json").write(PluginState(installed=ids, enabled=ids))
    session = NativeSession(tmp_path, env, binary, expected_tabs=2)
    try:
        visible(session, "Tool (Files)")
        btop_pid = wait_for(session.btop_pid)

        session.send_key("M-o")
        session.send_key("f")

        visible(session, "New file name")
        assert session.btop_pid() == btop_pid
    finally:
        close_session(session)


def test_arbitrary_native_pane_keeps_user_path_and_receives_no_snapshot(
    tmp_path: Path, isolated_native: tuple[dict[str, str], str]
) -> None:
    env, binary = isolated_native
    session = NativeSession(tmp_path, env, binary)
    try:
        visible(session, "Tool (Files)")
        code = (
            f"import os; print('PANE_SNAPSHOT_'+('present' if {SESSION_ENV!r} in os.environ else 'absent')); "
            "print('PANE_PATH_'+('same' if os.environ.get('PATH')==os.environ['TDNEXT_TEST_EXPECTED_PATH'] "
            "else 'changed'), flush=True); input()"
        )

        pane_id = session.action("new-pane", "--floating", "--", sys.executable, "-u", "-c", code).strip()
        screen = wait_for(lambda: text if "PANE_PATH_" in (
            text := session.action("dump-screen", "--pane-id", pane_id)
        ) else None)
        assert "PANE_SNAPSHOT_absent" in screen and "PANE_PATH_same" in screen, screen
        visible(session, "PANE_SNAPSHOT_absent", "PANE_PATH_same")
    finally:
        close_session(session)

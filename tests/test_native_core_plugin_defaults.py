"""The shipped core starts with terminal-only defaults and rejects removed plugins."""

import json
import subprocess
from pathlib import Path

import pytest
from native_environment import native_env_without_btop as native_env_without_btop
from native_session import NativeSession, wait_for


@pytest.fixture
def desktop(native_env_without_btop: tuple[dict[str, str], str], tmp_path: Path):
    env, core = native_env_without_btop
    home = tmp_path / "home"
    home.mkdir()
    private_env = {
        **env,
        "HOME": str(home),
        "XDG_RUNTIME_DIR": env["ZELLIJ_SOCKET_DIR"],
        "SHELL": "/bin/sh",
    }
    session = NativeSession(tmp_path, private_env, core)
    try:
        yield session
    finally:
        session.close()


def test_core_layouts_only_open_terminal_panes(desktop: NativeSession) -> None:
    for layout in ("default", "compact", "classic", "disable-status-bar", "strider", "welcome"):
        desktop.action("new-tab", "--layout", layout, "--name", layout)
        panes = json.loads(desktop.action("list-panes", "--all", "--json"))
        tab_panes = [pane for pane in panes if pane["tab_name"] == layout]
        assert tab_panes, layout
        assert not [pane["title"] for pane in tab_panes if pane["is_plugin"]], layout


def test_core_first_session_only_opens_terminal_panes(desktop: NativeSession) -> None:
    def child(*args: str, check: bool = True):
        return subprocess.run(
            ["tmux", "-S", desktop.tmux_socket, *args],
            env=desktop.env, capture_output=True, text=True, check=check, timeout=5,
        )

    child("new-window", "-d", "-n", "stock", desktop.binary, "--session", "StockChild")
    try:
        def child_panes():
            result = subprocess.run(
                [desktop.binary, "--session", "StockChild", "action", "list-panes", "--all", "--json"],
                env=desktop.env, capture_output=True, text=True, check=False, timeout=5,
            )
            if result.returncode == 0 and result.stdout:
                panes = json.loads(result.stdout)
                if any(not pane["is_plugin"] for pane in panes):
                    return panes
            return None

        panes = wait_for(child_panes)
        assert not [pane["title"] for pane in panes if pane["is_plugin"]]
    finally:
        subprocess.run(
            [desktop.binary, "kill-session", "StockChild"],
            env=desktop.env, capture_output=True, check=False, timeout=5,
        )


@pytest.mark.parametrize(("arguments", "name"), [
    (("launch-plugin", "zellij:about"), "zellij:about"),
    (("launch-or-focus-plugin", "tab-bar"), "tab-bar"),
    (("start-or-reload-plugin", "zellij:%6cink"), "zellij:%6cink"),
    (("new-pane", "--plugin", "filepicker"), "filepicker"),
    (("new-tab", "--initial-plugin", "welcome-screen"), "welcome-screen"),
    (("pipe", "--plugin", "zellij:link", "--name", "review", "payload"), "zellij:link"),
])
def test_removed_core_plugin_request_fails_without_creating_a_pane(
    desktop: NativeSession, arguments: tuple[str, ...], name: str,
) -> None:
    def panes():
        return json.loads(desktop.action("list-panes", "--json"))

    before = panes()
    result = subprocess.run(
        [desktop.binary, "action", *arguments], env=desktop.target_env,
        capture_output=True, text=True, check=False, timeout=3,
    )
    assert result.returncode != 0, result
    assert name in result.stderr and "not available in tdnext" in result.stderr, result
    assert not result.stdout, result
    assert panes() == before

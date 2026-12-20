"""The shipped core starts with terminal-only defaults and rejects removed plugins."""

import json
import subprocess
from pathlib import Path

import pytest
from native_environment import native_env_without_btop as native_env_without_btop
from native_session import NativeSession, attached_session, wait_for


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


def _pane_ids(raw: str) -> set[tuple[int, bool, int]]:
    panes = json.loads(raw)
    # Terminal and plugin panes have separate ID namespaces.
    return {(pane["tab_id"], pane["is_plugin"], pane["id"]) for pane in panes}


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

    tag = f"{desktop.tmux_name}-stock"
    child("new-window", "-d", "-n", "stock", "-e", f"TDNEXT_TEST_SESSION={tag}",
          desktop.binary, "--session", "StockChild")
    try:
        # Before attachment, a missing target can return a session list with exit code 0.
        assert wait_for(lambda: attached_session(tag, 1)) == "StockChild"
        result = subprocess.run(
            [desktop.binary, "--session", "StockChild", "action", "list-panes", "--all", "--json"],
            env=desktop.env, capture_output=True, text=True, check=True, timeout=5,
        )
        panes = json.loads(result.stdout)
        assert any(not pane["is_plugin"] for pane in panes)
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
    before = _pane_ids(desktop.action("list-panes", "--all", "--json"))
    result = subprocess.run(
        [desktop.binary, "action", *arguments], env=desktop.target_env,
        capture_output=True, text=True, check=False, timeout=3,
    )
    assert result.returncode != 0, result
    assert name in result.stderr and "not available in tdnext" in result.stderr, result
    assert not result.stdout, result
    assert _pane_ids(desktop.action("list-panes", "--all", "--json")) == before


def test_session_alias_can_use_a_removed_builtin_name(desktop: NativeSession, tmp_path: Path) -> None:
    # A WASM plugin with no-op _start, load, render, and update exports.
    plugin = tmp_path / "local.wasm"
    plugin.write_bytes(bytes.fromhex(
        "0061736d01000000"
        "010d0360000060027f7f006000017f"
        "03050400000102"
        "072304065f73746172740000046c6f616400010672656e6465720002067570646174650003"
        "0a0f0402000b02000b02000b040041000b"
    ))
    config = tmp_path / "aliases.kdl"
    config.write_text(f'plugins {{\n about location="file:{plugin}"\n retired location="zellij:about"\n}}\n')
    env = {**desktop.env, "TMPDIR": desktop.env["ZELLIJ_SOCKET_DIR"]}
    subprocess.run(
        ["tmux", "-S", desktop.tmux_socket, "new-window", "-d", "-e", f"TMPDIR={env['TMPDIR']}", desktop.binary,
         "--config", str(config), "--session", "AliasReview"],
        env=env, capture_output=True, check=True, timeout=5,
    )

    def command(*args: str):
        return subprocess.run(
            [desktop.binary, "--session", "AliasReview", "action", *args],
            env=env, capture_output=True, text=True, check=False, timeout=3,
        )

    try:
        wait_for(lambda: command("list-panes", "--all", "--json").stdout.strip().startswith("["))
        # Alias resolution belongs to the target session even when the CLI has no --config.
        result = command("new-pane", "--plugin", "about")
        assert result.returncode == 0 and result.stdout.strip().startswith("plugin_"), result
        log = wait_for(lambda: next(Path(env["TMPDIR"]).glob("zellij-*/zellij-log/zellij.log"), None))
        wait_for(lambda: f"Loaded plugin '{plugin}'" in log.read_text())

        before = _pane_ids(command("list-panes", "--all", "--json").stdout)
        for alias in ("retired", "zellij:about"):
            result = command("new-pane", "--plugin", alias)
            assert result.returncode == 2 and "not available in tdnext" in result.stderr, result
            assert not result.stdout, result
        assert _pane_ids(command("list-panes", "--all", "--json").stdout) == before
    finally:
        subprocess.run(
            [desktop.binary, "kill-session", "AliasReview"], env=env, capture_output=True, check=False, timeout=5,
        )

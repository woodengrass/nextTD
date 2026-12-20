import json
from pathlib import Path

from native_environment import native_env as native_env
from native_session import NativeSession, wait_for


def open_general(session: NativeSession) -> str:
    session.send_key("M-o")
    target = session.tab_id("tdnext-header:settings")
    wait_for(lambda: session.active_tab() == target)
    panes = json.loads(session.action("list-panes", "--all", "--json"))
    tool = next(pane for pane in panes if "panes tool settings" in (pane.get("pane_command") or ""))
    pane_id = f"terminal_{tool['id']}"
    wait_for(lambda: pane_id in session.action("list-clients"))
    wait_for(lambda: "Icon appearance" in session.action("dump-screen", "--pane-id", pane_id))
    return pane_id


def test_native_sections_return_to_files_without_restarting_btop(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, binary = native_env
    session = NativeSession(tmp_path, env, binary)
    try:
        monitor = wait_for(session.btop_pid)
        pane = open_general(session)
        session.send_key("BTab")
        session.send_key("Enter")
        wait_for(lambda: "Manage trusted local plugins" in session.action("dump-screen", "--pane-id", pane))
        session.send_key("BTab")
        session.send_key("BTab")
        session.send_key("Enter")
        wait_for(lambda: "Icon appearance" in session.action("dump-screen", "--pane-id", pane))
        session.back_to("Files")
        assert session.btop_pid() == monitor
    finally:
        session.close()


def test_native_settings_readiness_accepts_plugins_on_reentry(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, binary = native_env
    session = NativeSession(tmp_path, env, binary)
    try:
        monitor = wait_for(session.btop_pid)
        session.open_settings()
        panes = json.loads(session.action("list-panes", "--all", "--json"))
        tool = next(pane for pane in panes if "panes tool settings" in (pane.get("pane_command") or ""))
        pane_id = f"terminal_{tool['id']}"
        assert "> General" in session.action("dump-screen", "--pane-id", pane_id)
        session.send_key("BTab")
        session.send_key("Enter")
        wait_for(lambda: "> Plugins" in session.action("dump-screen", "--pane-id", pane_id))
        session.back_to("Files")
        session.open_settings()
        assert "> Plugins" in session.action("dump-screen", "--pane-id", pane_id)
        session.back_to("Files")
        assert session.btop_pid() == monitor
    finally:
        session.close()

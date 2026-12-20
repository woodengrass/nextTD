"""Native sidebar toggling and user split stability on the Rust desktop."""

import json
import os
import subprocess
import sys
from pathlib import Path
from typing import TypedDict

from native_environment import native_env as native_env  # noqa: F401  (fixture re-export)
from native_processes import exe_matches_expected, executable_path, process_arguments, tagged_processes
from native_session import NativeSession, wait_for
from test_native_core_navigation import capture


class Tile(TypedDict):
    tab: int
    x: int
    y: int
    cols: int
    rows: int
    cmd: str | None


def tiles(session: NativeSession) -> dict[int, Tile]:
    panes = json.loads(session.action("list-panes", "--all", "--json"))
    return {
        int(pane["id"]): {
            "tab": int(pane.get("tab_id") or 0),
            "x": int(pane.get("pane_x") or 0),
            "y": int(pane.get("pane_y") or 0),
            "cols": int(pane.get("pane_columns") or 0),
            "rows": int(pane.get("pane_rows") or 0),
            "cmd": pane.get("pane_command"),
        }
        for pane in panes
        if not pane.get("is_plugin") and not pane.get("is_floating")
    }


# Darwin hides the environment of the system /bin/sleep from process inspection.
SPLIT_COMMAND = (sys.executable, "-c", "import time; time.sleep(1000)")


def split_pids(session: NativeSession) -> list[int]:
    interpreter = executable_path(os.getpid())
    assert interpreter is not None, "cannot resolve the running Python executable"
    expected_args = list(map(os.fsencode, SPLIT_COMMAND[1:]))
    return sorted(
        pid for pid, _, command in tagged_processes(session.tmux_name)
        if command[1:] == expected_args and exe_matches_expected(pid, interpreter)
    )


def wait_for_monitor_tile(session: NativeSession) -> None:
    pid = wait_for(session.btop_pid)
    command, _ = process_arguments(pid)
    btop = os.fsdecode(command[0])
    wait_for(lambda: any(tile["cmd"] == btop for tile in tiles(session).values()))


def files_tiles(session: NativeSession) -> dict[int, Tile]:
    panes = json.loads(session.action("list-panes", "--all", "--json"))
    return {
        int(pane["id"]): {
            "tab": int(pane.get("tab_id") or 0),
            "x": int(pane.get("pane_x") or 0),
            "y": int(pane.get("pane_y") or 0),
            "cols": int(pane.get("pane_columns") or 0),
            "rows": int(pane.get("pane_rows") or 0),
            "cmd": pane.get("pane_command"),
        }
        for pane in panes
        if not pane.get("is_plugin") and not pane.get("is_floating") and pane.get("tab_name") == "Files"
    }


def content_pane(session: NativeSession, tab: str) -> str:
    panes = json.loads(session.action("list-panes", "--all", "--json"))
    pane = next(
        item for item in panes
        if not item.get("is_plugin") and not item.get("is_floating") and item.get("tab_name") == tab
        and "tdnext-files" in (item.get("pane_command") or "")
    )
    return f"terminal_{pane['id']}"


def test_user_splits_survive_settings_navigation(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, core = native_env
    session = NativeSession(tmp_path, env, core)
    try:
        assert session.sessions() == {session.name}
        session.switch("Files")
        session.action("new-pane", "--direction", "right", "--", *SPLIT_COMMAND)
        wait_for(lambda: len(files_tiles(session)) == 2 or None)
        wait_for_monitor_tile(session)
        before = tiles(session)
        pids_before = wait_for(lambda: split_pids(session) or None)
        assert len(pids_before) == 1
        session.open_settings()
        session.back_to("Files")
        after = tiles(session)
        assert set(after) == set(before)
        for pane_id, geom in after.items():
            assert geom["cmd"] == before[pane_id]["cmd"], f"pane terminal_{pane_id} changed command"
            assert geom["tab"] == before[pane_id]["tab"], f"pane terminal_{pane_id} changed tab"
        assert split_pids(session) == pids_before
    finally:
        session.close()


def test_clicking_second_sidebar_button_row_toggles_collapse(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, core = native_env
    session = NativeSession(tmp_path, env, core)
    try:
        # Mouse reporting uses one-based terminal coordinates. The button
        # label is on row 4, so row 5 exercises its unlabelled second row.
        for before, after in ((" F7: Collapse", " Expand"), (" Expand", " F7: Collapse")):
            wait_for(lambda label=before: capture(session).splitlines()[3].startswith(label))
            session.mouse(4, 5, release=False)
            session.mouse(4, 5, release=True)
            try:
                wait_for(lambda label=after: capture(session).splitlines()[3].startswith(label))
            except AssertionError as exc:
                raise AssertionError(f"clicking the second sidebar button row did not show {after.strip()!r}") from exc
    finally:
        session.close()


def test_overflowing_sidebar_follows_selection_and_reaches_every_view(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, core = native_env
    views: list[dict[str, object]] = [
        {
            "id": f"view-{number:02}",
            "name": f"View {number:02}",
            "icon": "V",
            "placement": "sidebar",
            "command": SPLIT_COMMAND[0],
            "args": list(SPLIT_COMMAND[1:]),
            "shortcuts": "",
        }
        for number in range(1, 11)
    ]
    session = NativeSession(tmp_path, env, core, expected_tabs=len(views), views=views)

    def resize(height: int) -> None:
        subprocess.run(
            ["tmux", "-S", session.tmux_socket, "resize-window", "-t", session.tmux_name,
             "-x", "80", "-y", str(height)],
            env=env, capture_output=True, check=True, timeout=5,
        )

    def sidebar() -> list[str]:
        return [line.partition("│")[0].strip() for line in capture(session).splitlines()]

    def wheel(button: int, row: int) -> None:
        session.send_raw_input(f"\x1b[<{button};5;{row}M".encode())

    def selected(number: int) -> None:
        name = f"View {number:02}"
        wait_for(lambda: session.active_tab() == session.tab_id(name))
        try:
            wait_for(lambda: f"> V    {name}" in sidebar(), timeout=3)
        except AssertionError as exc:
            raise AssertionError(f"{name} is active but not selected in the sidebar: {sidebar()}") from exc

    try:
        resize(24)
        wait_for(lambda: len(sidebar()) == 24)
        selected(1)
        session.send_key("M-9")
        selected(9)
        wheel(65, 12)
        selected(10)

        row = sidebar().index("V    View 07") + 1
        session.mouse(5, row, release=False)
        session.mouse(5, row, release=True)
        selected(7)

        resize(6)
        wait_for(lambda: len(sidebar()) == 6 and "> V    View 07" in sidebar())
        row = sidebar().index("> V    View 07") + 1
        for number in range(6, 0, -1):
            wheel(64, row)
            selected(number)
        for number in range(2, 11):
            wheel(65, row)
            selected(number)
    finally:
        session.close()


def test_sidebar_key_round_trip_restores_split_layout(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, core = native_env
    session = NativeSession(tmp_path, env, core)
    try:
        session.switch("Files")
        content = content_pane(session, "Files")
        wait_for(lambda: content in session.action("list-clients"))
        session.action("new-pane", "--direction", "right", "--", *SPLIT_COMMAND)
        wait_for(lambda: len(files_tiles(session)) == 2 or None)
        wait_for_monitor_tile(session)
        before = tiles(session)
        pids_before = wait_for(lambda: split_pids(session) or None)
        session.send_key("F7")
        wait_for(lambda: capture(session).splitlines()[3].startswith(" Expand"))
        toggled = tiles(session)
        assert set(toggled) == set(before)
        assert session.active_tab() == session.tab_id("Files")
        assert split_pids(session) == pids_before
        session.send_key("F7")
        wait_for(lambda: capture(session).splitlines()[3].startswith(" F7: Collapse"))
        assert session.active_tab() == session.tab_id("Files")
        assert tiles(session) == before
        assert split_pids(session) == pids_before
        session.open_settings()
        session.back_to("Files")
    finally:
        session.close()

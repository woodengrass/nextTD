"""Native end-to-end regression for core navigation on the supported desktop.

Scope: real single-client settings open/back through the supported Rust
desktop (``native-desktop/target/release/tdnext-desktop``) and the patched
core from ``TDNEXT_CORE_BINARY``. Navigation is the core's
``open-tab-with-return`` / ``return-to-origin`` CLI plus the direct
``OpenTabWithReturn`` KDL binding, with the original Python Files/Settings
panes as content programs.

Harness: stock ``native_env`` fixture for the isolated tmp state, tmux
socket, and tagged sessions, plus ``NativeSession`` for the single-client
drive. The core candidate comes from the ``TDNEXT_CORE_BINARY`` executable
path set by ``native_env``; when it does not expose the core CLI, every
test fails with an explicit reason.

Core-route proof (no mocks): the header tab keeps its bare
``tdnext-header:settings`` name (the core switches by stable id and never
renames) and no ``tdnext.plugins.desktop.shortcut`` fallback process is
sampled while the settings window is open.
Isolation proof: single-session tests assert the isolated socket shows
exactly this session; the two-session test asserts exactly both sessions.
"""

import json
import os
import pty
import select
import subprocess
import sys
import termios
import time
import uuid
from pathlib import Path

import pytest
from native_environment import native_env as native_env  # noqa: F401  (fixture re-export)
from native_processes import tagged_processes, terminate_tagged
from native_session import NativeSession, views_for_state, wait_for
from test_native_fast_shortcut import actions_finished

CANDIDATE_ENV = "TDNEXT_CORE_BINARY"
CORE_FLAG = "TDNEXT_CORE_NAVIGATION"
LINK_NAME = "zellij-core-navigation-v3"
BARE_HEADER = "tdnext-header:settings"
SETTINGS_PARTS = ("Settings", "Back", "> General", "Provider:", "Style:")
ZHUYIN_CTRL_Q = b"\x1b[12550::113;5u"  # Ghostty's Ctrl+ㄆ with base-layout Ctrl+q.


@pytest.fixture
def core_native(
    native_env: tuple[dict[str, str], str],
) -> tuple[dict[str, str], str]:
    """Isolated session env launching on the supported patched core."""
    env, stock = native_env
    candidate = env.get(CANDIDATE_ENV, "").strip() or os.environ.get(CANDIDATE_ENV, "").strip()
    if not candidate:
        pytest.skip(f"{CANDIDATE_ENV} is not set: native_env must provide the patched core")
    source = Path(candidate)
    if not source.is_file() or not os.access(source, os.X_OK):
        pytest.fail(f"{CANDIDATE_ENV}={candidate!r} is not an executable file")
    for cli in (
        "open-tab-with-return", "open-tab-with-return-from-header", "restore-focus-from-header", "return-to-origin"
    ):
        probe = subprocess.run(
            [str(source), "action", cli, "--help"],
            capture_output=True, text=True, check=False, timeout=5,
        )
        if probe.returncode != 0:
            pytest.fail(f"core candidate {source} does not expose '{cli}' (exit={probe.returncode})")
    return dict(env), stock


def capture(session: NativeSession) -> str:
    return subprocess.run(
        ["tmux", "-S", session.tmux_socket, "capture-pane", "-p", "-t", session.tmux_name],
        env=session.env, capture_output=True, text=True, check=True, timeout=5,
    ).stdout


def header_tab_name(session: NativeSession) -> str:
    return next(str(tab["name"]) for tab in session.tabs() if str(tab["name"]).startswith(BARE_HEADER))


def core_flag_active(session: NativeSession) -> bool:
    """The session's own tagged processes run on the supported patched core."""
    marker = f"TDNEXT_TEST_SESSION={session.tmux_name}".encode()
    core = session.binary.encode()
    for _pid, environ, command in tagged_processes(session.tmux_name):
        if marker not in environ:
            continue
        if any(core in part for part in command):
            return True
    return False


def settings_open(session: NativeSession, dest: int, sightings: list[str]) -> bool:
    """Settings visible on the header tab; sample the fallback process each poll."""
    for _pid, _environ, command in tagged_processes(session.tmux_name):
        if b"tdnext.plugins.desktop.shortcut" in command:
            sightings.append(b" ".join(command).decode("utf-8", "replace"))
            break
    if session.active_tab() != dest:
        return False
    return all(part in capture(session) for part in SETTINGS_PARTS)


def test_core_quits_with_ctrl_q_from_a_non_latin_keyboard(
    tmp_path: Path, core_native: tuple[dict[str, str], str],
) -> None:
    env, core = core_native
    session = NativeSession(tmp_path, env, core)
    try:
        session.send_raw_input(ZHUYIN_CTRL_Q)
        wait_for(lambda: session.name not in session.sessions(), timeout=3)
    finally:
        if session.name in session.sessions():
            session.close()
        else:
            session.stop_tmux()


def test_core_quits_with_ctrl_q_as_soon_as_kitty_mode_is_enabled(
    tmp_path: Path, core_native: tuple[dict[str, str], str],
) -> None:
    env, core = core_native
    state_dir = Path(env["TDNEXT_STATE_DIR"])
    config = state_dir / "desktop.json"
    config.write_text(json.dumps({
        "views": views_for_state(state_dir, env["TDNEXT_PYTHON"], env["TDNEXT_FILES_BINARY"]),
    }), encoding="utf-8")
    tag = f"startup-quit-{uuid.uuid4().hex}"
    master, slave = pty.openpty()

    def expect_output(expected: bytes) -> None:
        deadline = time.monotonic() + 5
        output = bytearray()
        while (remaining := deadline - time.monotonic()) > 0 and select.select([master], [], [], remaining)[0]:
            output.extend(os.read(master, 65536))
            if expected in output:
                return
        pytest.fail(f"Desktop did not output {expected!r}: {bytes(output[-1024:])!r}")

    try:
        termios.tcsetwinsize(slave, (36, 120))
        with subprocess.Popen(
            [env["TDNEXT_DESKTOP_BINARY"], "--core", core, "--config", str(config), str(tmp_path)],
            stdin=slave, stdout=slave, stderr=slave, env={**env, "TDNEXT_TEST_SESSION": tag},
        ) as desktop:
            try:
                # Respond directly to the terminal mode request, before waiting for a rendered frame.
                expect_output(b"\x1b[>5u")
                os.write(master, ZHUYIN_CTRL_Q)
                expect_output(b"Bye from tdnext!")
                assert desktop.wait(timeout=5) == 0
            finally:
                if desktop.poll() is None:
                    desktop.kill()
    finally:
        os.close(master)
        os.close(slave)
        terminate_tagged(tag)


def test_core_forwards_zhuyin_control_chords_to_terminal_panes(
    tmp_path: Path, core_native: tuple[dict[str, str], str],
) -> None:
    env, core = core_native
    session = NativeSession(tmp_path, env, core)
    ready = tmp_path / "reader-ready"
    received = tmp_path / "reader-input"
    reader = """
import os
import sys
import tty
from pathlib import Path

tty.setraw(0)
mode, ready, received = sys.argv[1:]
if mode != "0":
    os.write(1, f"\\x1b[>{mode}u\\x1b[?u".encode())
    reply = b""
    while not reply.endswith(b"u"):
        reply += os.read(0, 1)
Path(ready).touch()
with open(received, "wb", buffering=0) as capture:
    while chunk := os.read(0, 1024):
        capture.write(chunk)
"""
    # Real Ghostty input: Ctrl+C, Ctrl+D, Alt+C, and Ctrl+Alt+C with Zhuyin active.
    # A PTY read can contain more than one input event, including plain UTF-8 text.
    text = "測試end".encode()
    keys = b"\x1b[12559::99;5u\x1b[12558::100;5u\x1b[12559::99;3u\x1b[12559::99;7u"
    try:
        for mode, expected in (
            ("0", b"\x03\x04\x1b\xe3\x84\x8f\x1b\x03"),
            ("1", b"\x1b[12559;5u\x1b[12558;5u\x1b[12559;3u\x1b[12559;7u"),
            ("5", b"\x1b[12559::99;5u\x1b[12558::100;5u\x1b[12559::99;3u\x1b[12559::99;7u"),
        ):
            ready.unlink(missing_ok=True)
            received.unlink(missing_ok=True)
            session.action("new-pane", "--", sys.executable, "-c", reader, mode, str(ready), str(received))
            wait_for(ready.exists)
            session.send_raw_input(keys + text)
            actual = wait_for(
                lambda: (data := received.read_bytes() if received.exists() else b"").endswith(b"end") and data
            )
            assert actual == expected + text, f"pane Kitty flags {mode}"
            session.action("close-pane")
    finally:
        session.close()


def test_core_keyboard_open_return_reopen_with_modal_escape_precedence(
    tmp_path: Path, core_native: tuple[dict[str, str], str]
) -> None:
    env, core = core_native
    session = NativeSession(tmp_path, env, core)
    try:
        assert session.sessions() == {session.name}
        wait_for(lambda: core_flag_active(session))
        session.switch("Files")
        origin_clients = session.action("list-clients")
        session.send_key("M-o")
        dest = session.tab_id(BARE_HEADER)
        sightings: list[str] = []
        wait_for(lambda: settings_open(session, dest, sightings))
        assert header_tab_name(session) == BARE_HEADER
        assert not sightings
        session.send_key("Enter")
        wait_for(lambda: capture(session).count("None (text)") >= 2)
        session.send_key("Escape")
        wait_for(lambda: capture(session).count("None (text)") == 1 and session.active_tab() == dest)
        assert header_tab_name(session) == BARE_HEADER
        session.send_key("Escape")
        wait_for(lambda: session.active_tab() == session.tab_id("Files"))
        assert header_tab_name(session) == BARE_HEADER
        assert session.action("list-clients") == origin_clients
        session.send_key("M-o")
        wait_for(lambda: settings_open(session, dest, sightings))
        assert header_tab_name(session) == BARE_HEADER
        assert not sightings
        session.back_to("Files")
        assert session.active_tab() == session.tab_id("Files")
        assert session.action("list-clients") == origin_clients
    finally:
        session.close()


@pytest.mark.parametrize("first_input", ["M-o", "header-click"])
def test_core_cold_settings_opens_without_consent_and_returns_to_files(
    tmp_path: Path, core_native: tuple[dict[str, str], str], first_input: str,
) -> None:
    env, core = core_native
    session = NativeSession(tmp_path, env, core)
    try:
        assert session.sessions() == {session.name}
        wait_for(lambda: core_flag_active(session))
        wait_for(lambda: "Tool (Files)" in capture(session))
        assert session.active_tab() == session.tab_id("Files")
        assert header_tab_name(session) == BARE_HEADER
        dest = session.tab_id(BARE_HEADER)
        sightings: list[str] = []
        if first_input == "header-click":
            session.click_header()
        else:
            session.send_key(first_input)
        wait_for(lambda: settings_open(session, dest, sightings))
        wait_for(lambda: actions_finished(session))
        screen = capture(session)
        assert not any(prompt in screen for prompt in ("asks permission to:", "Allow?", "(y/n)")), screen
        assert header_tab_name(session) == BARE_HEADER
        assert not sightings
        assert core_flag_active(session)
        session.back_to("Files")
        wait_for(lambda: actions_finished(session))
        wait_for(lambda: "Tool (Files)" in capture(session))
        assert header_tab_name(session) == BARE_HEADER
        session.send_key("f")
        wait_for(lambda: "New file name" in capture(session))
        session.send_key("Escape")
        wait_for(lambda: "New file name" not in capture(session))

        if first_input == "header-click":
            # A mouse round trip must not consume the later keyboard shortcut.
            session.send_key("M-o")
            wait_for(lambda: settings_open(session, dest, sightings))
            wait_for(lambda: actions_finished(session))
            assert header_tab_name(session) == BARE_HEADER
            assert not sightings
            session.back_to("Files")
            wait_for(lambda: "Tool (Files)" in capture(session))
            assert header_tab_name(session) == BARE_HEADER
    finally:
        session.close()


def test_core_header_without_action_preserves_origin_for_next_click(
    tmp_path: Path, core_native: tuple[dict[str, str], str]
) -> None:
    env, core = core_native
    session = NativeSession(tmp_path, env, core)
    try:
        wait_for(lambda: core_flag_active(session))
        session.switch("Files")
        origin = session.action("list-clients")
        session.click_header(x=10)
        wait_for(lambda: session.active_tab() == session.tab_id("Files"))
        assert session.action("list-clients") == origin
        session.click_header()
        session.wait_for_settings()
        session.back_to("Files")
        wait_for(lambda: session.action("list-clients") == origin)
    finally:
        session.close()


def test_core_independent_sessions_keep_their_own_return_tabs(
    tmp_path: Path, core_native: tuple[dict[str, str], str]
) -> None:
    env, core = core_native
    first = NativeSession(tmp_path, env, core)
    try:
        second = NativeSession(tmp_path, env, core)
        try:
            assert first.name != second.name
            assert second.sessions() == {first.name, second.name}
            monitor = wait_for(first.btop_pid)
            other_monitor = wait_for(second.btop_pid)
            first.switch("Monitor")
            second.switch("Files")
            first.send_key("M-o")
            dest = first.tab_id(BARE_HEADER)
            sightings: list[str] = []
            wait_for(lambda: settings_open(first, dest, sightings))
            wait_for(lambda: actions_finished(first))
            assert header_tab_name(first) == BARE_HEADER
            assert not sightings
            assert second.active_tab() == second.tab_id("Files")
            assert header_tab_name(second) == BARE_HEADER
            first.back_to("Monitor")
            assert second.active_tab() == second.tab_id("Files")
            assert header_tab_name(second) == BARE_HEADER

            first.open_settings()
            second.open_settings()
            wait_for(lambda: actions_finished(second))
            first.back_to("Monitor")
            wait_for(lambda: actions_finished(first))
            assert first.active_tab() == first.tab_id("Monitor")
            assert header_tab_name(first) == BARE_HEADER
            assert first.btop_pid() == monitor
            assert second.active_tab() == second.tab_id(BARE_HEADER)
            second.back_to("Files")
            wait_for(lambda: actions_finished(second))
            assert header_tab_name(second) == BARE_HEADER
            wait_for(lambda: "Tool (Files)" in capture(second))
            second.send_key("f")
            wait_for(lambda: "New file name" in capture(second))
            assert second.btop_pid() == other_monitor
        finally:
            second.close()
    finally:
        first.close()


@pytest.mark.parametrize("via_mouse", [False, True], ids=["keyboard", "header-click"])
def test_core_floating_origin_returns_to_floating_pane(
    tmp_path: Path, core_native: tuple[dict[str, str], str], via_mouse: bool
) -> None:
    env, core = core_native
    session = NativeSession(tmp_path, env, core)
    try:
        assert session.sessions() == {session.name}
        wait_for(lambda: core_flag_active(session))
        session.switch("Files")
        command = (
            "print('ORIGIN_READY', flush=True); answer=input(); "
            "print('ORIGIN_REPLY:'+answer, flush=True); input()"
        )
        origin = session.action("new-pane", "--floating", "--", sys.executable, "-u", "-c", command).strip()
        wait_for(lambda: "ORIGIN_READY" in capture(session))
        panes = json.loads(session.action("list-panes", "--all", "--json"))
        floating = next(item for item in panes if f"terminal_{item['id']}" == origin and not item["is_plugin"])
        session.mouse(floating["pane_x"] + 2, floating["pane_y"] + 2, release=False)
        session.mouse(floating["pane_x"] + 2, floating["pane_y"] + 2, release=True)
        wait_for(lambda: origin in session.action("list-clients"))
        if via_mouse:
            session.click_header()
        else:
            session.send_key("M-o")
        dest = session.tab_id(BARE_HEADER)
        sightings: list[str] = []
        wait_for(lambda: settings_open(session, dest, sightings))
        wait_for(lambda: actions_finished(session))
        assert header_tab_name(session) == BARE_HEADER
        assert not sightings
        session.back_to("Files")
        wait_for(lambda: origin in session.action("list-clients"))
        wait_for(lambda: actions_finished(session))
        session.send_key("proof")
        session.send_key("Enter")
        wait_for(lambda: "ORIGIN_REPLY:proof" in capture(session))
    finally:
        session.close()

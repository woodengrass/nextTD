"""Exercise the service registry through an isolated native desktop."""

import json
import os
import select
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import time
from contextlib import ExitStack, contextmanager
from pathlib import Path
from typing import BinaryIO

import pytest
from native_environment import native_env_without_btop as native_env_without_btop
from native_processes import tagged_processes, terminate_tagged
from native_session import wait_for

OPEN_WITH = "tdnext.open-with.v1"
EXPLAIN_FILE = "tdnext.explain-file.v1"
EDIT_FILE = "tdnext.edit-file.v1"
TOPIC = "test.service-event"
CHANGED = "tdnext.services.changed"
MAX_FRAME = 1024 * 1024
SHELL_PROMPT = "tdnext-test$"


def encode(frame: object) -> bytes:
    body = json.dumps(frame, separators=(",", ":")).encode()
    return struct.pack(">I", len(body)) + body


def receive(input: BinaryIO):
    prefix = input.read(4)
    assert len(prefix) == 4, "unexpected EOF on service socket"
    size, = struct.unpack(">I", prefix)
    return json.loads(input.read(size))


def handshake(client: socket.socket, input: BinaryIO, token: str) -> None:
    client.sendall(encode({"type": "hello", "token": token, "major": 1, "min_minor": 0, "max_minor": 0}))
    assert receive(input) == {"type": "welcome", "major": 1, "minor": 0}


def request(client: socket.socket, input: BinaryIO, op: str, **fields: object) -> None:
    client.sendall(encode({"type": "request", "id": 1, "op": op, **fields}))
    assert receive(input) == {"type": "reply", "id": 1, "result": {"Ok": None}}


def option_rows(screen: str) -> list[str]:
    rows = []
    for line in screen.splitlines():
        row = line.partition("│")[2].strip()
        number, _, action = row.removeprefix("> ").partition(" ")
        if number.isdecimal() and action.startswith(("Open ", "Explain ", "Edit ")):
            rows.append(row)
    return rows


def publish_probe_record(path: Path, data: bytes) -> None:
    # Readers use the destination's appearance as their completion signal.
    pending = path.with_suffix(".pending")
    pending.write_bytes(data)
    pending.replace(path)


def run_companion(mode: str, marker: Path) -> None:
    if mode == "descendant":
        descriptors = []
        for fd in range(3, 256):
            try:
                os.fstat(fd)
            except OSError:
                continue
            descriptors.append(fd)
        helper = subprocess.Popen([sys.executable, "-c", "import signal; signal.pause()", "descendant-helper"])
        publish_probe_record(marker, json.dumps([helper.pid, descriptors]).encode())
        helper.wait()
        return
    if mode in {"publisher", "broken"}:
        print("companion stdout", flush=True)
        print("companion error message", file=sys.stderr, flush=True)
    if mode == "noisy":
        print("companion stdout", flush=True)
        print("companion error message", file=sys.stderr, flush=True)
        chunk = b"x" * (64 * 1024)
        for stream in (sys.stdout.buffer, sys.stderr.buffer):
            for _ in range(256):
                stream.write(chunk)
            stream.flush()
        return
    if mode in {"publisher", "subscriber"}:
        # The test drives exactly the connections authorized for these companions.
        publish_probe_record(marker, json.dumps([
            os.environ["TDNEXT_PLUGIN_SOCKET"], os.environ["TDNEXT_PLUGIN_TOKEN"],
        ]).encode())
        signal.pause()
        return
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client, client.makefile("rb") as reader:
        client.connect(os.environ["TDNEXT_PLUGIN_SOCKET"])
        if mode == "broken":
            client.sendall(encode({
                "type": "hello", "token": "bogus-test-token", "major": 1, "min_minor": 0, "max_minor": 0,
            }))
            assert receive(reader)["type"] == "reject"
            sys.exit(1)
        handshake(client, reader, os.environ["TDNEXT_PLUGIN_TOKEN"])
        keys = (EXPLAIN_FILE, EDIT_FILE) if mode == "File Probe" else (OPEN_WITH,)
        for key in keys:
            request(client, reader, "provide", key=key, label=mode)
        request(client, reader, "ready")
        if mode == "Debug Probe":
            client.sendall(encode({"type": "revoke", "key": OPEN_WITH, "subscription": False}))
            return
        marker.with_suffix(".ready").touch()
        invocation = receive(reader)
        if mode == "File Probe":
            marker.write_text(json.dumps(invocation))
            client.sendall(encode({"type": "reply", "id": invocation["id"], "result": {"Ok": None}}))
            signal.pause()
        assert invocation["type"] == "invoke" and invocation["key"] == OPEN_WITH, invocation
        publish_probe_record(marker, bytes(invocation["value"]["path"]))
        if mode == "Hold Probe":
            signal.pause()


def desktop_bundle(tmp_path: Path, setup: tuple[dict[str, str], str]) -> Path:
    base, core = setup
    bundle = tmp_path / "bin"
    bundle.mkdir()
    manager = Path(__file__).parents[1] / "native-manager/target/release/tdnext"
    shutil.copy2(manager, bundle / "tdnext")
    (bundle / "tdnext-core").symlink_to(core)
    plugins = bundle / "plugins"
    shutil.copytree(Path(__file__).parents[1] / "plugins", plugins)
    shutil.copy2(base["TDNEXT_DESKTOP_BINARY"], plugins / "desktop/tdnext-desktop")
    shutil.copy2(base["TDNEXT_FILES_BINARY"], plugins / "files/tdnext-files")
    settings = Path(__file__).parents[1] / "native-panes/settings/target/release/tdnext-settings"
    shutil.copy2(settings, plugins / "settings/tdnext-settings")
    for plugin in ("shell", "opencode"):
        shutil.copy2(manager.with_name(f"{plugin}-provider"), plugins / plugin)
    return bundle


@contextmanager
def desktop(
    tmp_path: Path, setup: tuple[dict[str, str], str], companions: dict[str, tuple[str, str]],
    *, enable_shell: bool = False, enable_agent: bool = False, debug: bool = False, include_file: bool = False,
):
    base, _ = setup
    bundle = desktop_bundle(tmp_path, setup)
    home = tmp_path / "home"
    home.mkdir()
    # Interactive Bash can replace an inherited PS1 before sourcing ENV.
    startup = home / "shrc"
    startup.write_text(f"PS1={shlex.quote(SHELL_PROMPT)}\n")
    env = {**base, "HOME": str(home), "SHELL": "/bin/sh", "ENV": str(startup)}
    state = Path(env["TDNEXT_STATE_DIR"])
    ids = ["desktop", "files"]
    if enable_agent:
        ids.append("opencode")
    if enable_shell:
        ids.append("shell")
    for plugin_id, (label, permission) in companions.items():
        folder = state / "plugins" / plugin_id
        folder.mkdir(parents=True)
        command = [sys.executable, str(Path(__file__).resolve()), label, str(tmp_path / plugin_id)]
        (folder / "plugin.toml").write_text(
            f'id = "{plugin_id}"\nmanifest_version = 2\napi_version = 1\nname = "{label}"\n'
            'version = "0.1.0"\ndescription = "Test service"\ncapabilities = ["desktop.service"]\n'
            f"[ipc]\n{permission}\ncompanion = {json.dumps(command)}\n"
        )
        ids.append(plugin_id)
    (state / "plugins.json").write_text(json.dumps({"installed": ids, "enabled": ids}))
    work = tmp_path / "work"
    work.mkdir()
    chosen = work / "chosen directory"
    chosen.mkdir()
    if include_file:
        (work / "file.txt").touch()
    if enable_agent:
        (chosen / "two words.txt").write_text("Hello\n")
    tag = f"services-{Path(env['ZELLIJ_SOCKET_DIR']).name}"

    def tmux(*args: str, check: bool = True):
        return subprocess.run(
            ["tmux", "-S", env["TDNEXT_TEST_TMUX_SOCKET"], "-f", "/dev/null", *args],
            env=env, capture_output=True, text=True, check=check, timeout=5,
        )

    tmux(
        "new-session", "-d", "-s", tag, "-x", "140", "-y", "38",
        "-e", f"TDNEXT_TEST_SESSION={tag}", str(bundle / "tdnext"), "desktop",
        *(["--debug"] if debug else []), str(work),
    )
    try:
        yield tmux, tag, chosen
    finally:
        tmux("kill-session", "-t", tag, check=False)
        terminate_tagged(tag)


def wait_for_shutdown(setup: tuple[dict[str, str], str], tag: str, *companions: bytes) -> None:
    env, core = setup
    def sessions():
        return subprocess.run(
            [core, "list-sessions", "--no-formatting"], env=env, capture_output=True, text=True, timeout=5,
        )

    try:
        wait_for(lambda: sessions().returncode != 0, timeout=4)
    except AssertionError as exc:
        raise AssertionError(f"Ctrl+Q left sessions running: {sessions().stdout.strip()}") from exc

    def survivors() -> list[int]:
        return [pid for pid, _, command in tagged_processes(tag) if any(name in command for name in companions)]

    try:
        wait_for(lambda: not survivors(), timeout=3)
    except AssertionError as exc:
        raise AssertionError(f"Ctrl+Q left companion processes alive: {survivors()}") from exc


def read_probe_record(marker: Path) -> bytes:
    wait_for(marker.is_file)
    return marker.read_bytes()


def companion_endpoint(marker: Path) -> tuple[str, str]:
    return tuple(json.loads(read_probe_record(marker)))


@contextmanager
def participant(marker: Path):
    address, token = companion_endpoint(marker)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client, client.makefile("rb") as incoming:
        client.settimeout(5)
        client.connect(address)
        handshake(client, incoming, token)
        yield client, incoming


def test_quit_ends_the_desktop_with_a_blocking_cli_action(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    env, core = native_env_without_btop
    companions = {"idle-probe": ("publisher", "")}
    with desktop(tmp_path, native_env_without_btop, companions) as (tmux, tag, _):
        wait_for((tmp_path / "idle-probe").exists)
        wait_for(lambda: "Tool (Files)" in tmux("capture-pane", "-p", "-t", tag).stdout)
        transcript = tmp_path / "quit.pty"
        tmux("pipe-pane", "-t", tag, f"cat > {shlex.quote(str(transcript))}")
        action_ready = tmp_path / "action-ready"
        with subprocess.Popen(
            [core, "--session", "tdnext", "action", "new-pane", "--blocking", "--",
             "/bin/sh", "-c", 'touch "$1"; exec sleep 60', "action", str(action_ready)],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        ) as action:
            try:
                wait_for(action_ready.exists, timeout=5)
                assert action.poll() is None, "CLI action did not stay connected"
                tmux("send-keys", "-t", tag, "C-q")
                wait_for(lambda: transcript.exists() and b"Bye from tdnext!" in transcript.read_bytes(), timeout=5)
                wait_for_shutdown(native_env_without_btop, tag, b"idle-probe")
            finally:
                if action.poll() is None:
                    action.terminate()
                action.communicate(timeout=5)


def test_companion_does_not_inherit_descriptors_and_quit_stops_its_helper(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    companions = {
        "gate": ("publisher", 'provides = ["test.gate"]'),
        "parent": ("descendant", 'requires = ["test.gate"]'),
    }
    with desktop(tmp_path, native_env_without_btop, companions) as (tmux, tag, _):
        wait_for(lambda: "Tool (Files)" in tmux("capture-pane", "-p", "-t", tag).stdout)
        with participant(tmp_path / "gate") as (client, incoming):
            request(client, incoming, "provide", key="test.gate", label="Gate")
            request(client, incoming, "ready")
            record = tmp_path / "parent"
            pid, descriptors = json.loads(read_probe_record(record))
            wait_for(lambda: any(p == pid for p, _, _ in tagged_processes(tag)))
            tmux("send-keys", "-t", tag, "C-q")
            try:
                wait_for_shutdown(native_env_without_btop, tag, b"descendant-helper", b"descendant")
            except AssertionError as exc:
                raise AssertionError(f"{exc}; companion inherited descriptors {descriptors}") from exc
            assert descriptors == [], f"companion inherited descriptors {descriptors}"


def test_provider_disconnect_delivers_pending_reply_and_keeps_subscriber_connected(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    keys = [f"test.service-{index}" for index in range(42)]
    companions = {
        "provider": ("publisher", f"provides = {json.dumps(keys)}"),
        "caller": ("subscriber", f'optional = ["{keys[0]}"]\nsubscribes = ["{CHANGED}"]'),
    }
    with desktop(tmp_path, native_env_without_btop, companions):
        with participant(tmp_path / "caller") as (caller, incoming):
            with participant(tmp_path / "provider") as (provider, invocations):
                # Make registrations before subscribing, so this checks the
                # disconnect burst independently of startup notifications.
                for key in keys:
                    request(provider, invocations, "provide", key=key, label="Provider")
                request(provider, invocations, "ready")
                request(caller, incoming, "subscribe", key=CHANGED)
                request(caller, incoming, "ready")
                caller.sendall(encode({"type": "request", "id": 2, "op": "list", "key": keys[0]}))
                handler, = receive(incoming)["result"]["Ok"]
                pending = range(3, 23)
                for call_id in pending:
                    caller.sendall(encode({
                        "type": "request", "id": call_id, "op": "call",
                        "key": keys[0], "instance": handler["instance"], "value": None,
                    }))
                    assert receive(invocations)["type"] == "invoke"
            frames = []
            try:
                for _ in range(len(pending) + 1):
                    frames.append(receive(incoming))
            except (AssertionError, OSError, json.JSONDecodeError) as exc:
                raise AssertionError(f"caller disconnected during provider removal; received {frames!r}") from exc
            replies = [frame for frame in frames if frame["type"] == "reply"]
            assert replies == [
                {"type": "reply", "id": call_id, "result": {"Err": "provider_gone"}} for call_id in pending
            ], replies
            assert any(frame.get("key") == CHANGED for frame in frames), frames
            caller.sendall(encode({"type": "request", "id": 23, "op": "list", "key": keys[0]}))
            assert receive(incoming) == {"type": "reply", "id": 23, "result": {"Ok": []}}


def test_synchronous_self_call_is_rejected_without_an_invocation(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    companions = {"provider": ("publisher", f'provides = ["{OPEN_WITH}"]\noptional = ["{OPEN_WITH}"]')}
    with desktop(tmp_path, native_env_without_btop, companions), participant(tmp_path / "provider") as (client, reader):
        request(client, reader, "provide", key=OPEN_WITH, label="Provider")
        request(client, reader, "ready")
        client.sendall(encode({"type": "request", "id": 2, "op": "list", "key": OPEN_WITH}))
        handler, = receive(reader)["result"]["Ok"]
        client.sendall(encode({
            "type": "request", "id": 3, "op": "call", "key": OPEN_WITH, "instance": handler["instance"], "value": None,
        }))
        assert receive(reader) == {"type": "reply", "id": 3, "result": {"Err": "self_call"}}
        request(client, reader, "ready")


def test_pending_handshakes_have_bounded_capacity(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    with desktop(tmp_path, native_env_without_btop, {"provider": ("publisher", "")}), ExitStack() as stack:
        address, _ = companion_endpoint(tmp_path / "provider")
        incomplete = []
        for _ in range(32):
            client = stack.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
            client.connect(address)
            incomplete.append(client)
        readable, _, _ = select.select(incomplete, [], [], 1)
        assert readable, "all 32 incomplete connections consumed handshake slots"
        assert readable[0].recv(1) == b"", "over-capacity connections should close immediately"
        # The rest expire and release their slots for a legitimate participant.
        for client in incomplete:
            client.settimeout(3)
            assert client.recv(1) == b""
        with participant(tmp_path / "provider") as (client, reader):
            request(client, reader, "ready")


def test_incomplete_handshake_expires_even_when_bytes_keep_arriving(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    with (
        desktop(tmp_path, native_env_without_btop, {"provider": ("publisher", "")}),
        socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client,
    ):
        address, _ = companion_endpoint(tmp_path / "provider")
        client.connect(address)
        client.sendall(b"\x00")
        time.sleep(1.2)  # Deliberately split the frame across two reads.
        client.sendall(b"\x00")
        readable, _, _ = select.select([client], [], [], 1.3)
        assert readable, "second byte extended the 2-second handshake deadline"
        assert client.recv(1) == b""


def test_quit_reaps_a_companion_that_never_connects(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    companions = {"idle-probe": ("publisher", f'publishes = ["{TOPIC}"]')}
    env, _ = native_env_without_btop
    logs = Path(env["TDNEXT_STATE_DIR"]) / "logs"
    env["TDNEXT_SERVICE_LOG_DIR"] = str(logs)
    with desktop(tmp_path, native_env_without_btop, companions) as (tmux, tag, _):
        wait_for((tmp_path / "idle-probe").exists)
        assert any(b"publisher" in command for _, _, command in tagged_processes(tag))
        wait_for(lambda: "Tool (Files)" in tmux("capture-pane", "-p", "-t", tag).stdout)
        tmux("send-keys", "-t", tag, "C-q")
        wait_for_shutdown(native_env_without_btop, tag, b"publisher")
    assert not logs.exists()


def test_debug_desktop_replaces_logs_and_records_companion_and_registry_activity(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    companions = {
        "broken": ("broken", f'provides = ["{OPEN_WITH}"]'),
        "working": ("Debug Probe", f'provides = ["{OPEN_WITH}"]'),
        "waiting": ("publisher", 'requires = ["test.missing-service"]'),
    }
    logs = Path(native_env_without_btop[0]["TDNEXT_STATE_DIR"]) / "logs"
    logs.mkdir(mode=0o700)
    (logs / "plugin-broken.log").write_text("old companion output\n")
    (logs / "plugin-disabled.log").write_text("old disabled plugin output\n")
    (logs / "services.log").write_text("old service registration\n")
    with desktop(tmp_path, native_env_without_btop, companions, debug=True) as (tmux, tag, _):
        def log_with(name: str, *parts: str) -> str:
            path = logs / name

            def complete() -> str | None:
                text = path.read_text() if path.exists() else ""
                return text if all(part in text for part in parts) else None

            try:
                return wait_for(complete)
            except AssertionError as exc:
                text = path.read_text() if path.exists() else "(missing)"
                raise AssertionError(f"{path} never showed {parts}: {text}") from exc

        wait_for(lambda: "Tool (Files)" in tmux("capture-pane", "-p", "-t", tag, check=False).stdout)
        output = log_with("plugin-broken.log", "companion stdout", "companion error message", "exit status: 1")
        assert "old companion output" not in output
        registry = log_with(
            "services.log",
            f'registered plugin "working" service "{OPEN_WITH}" label "Debug Probe"',
            f'revoked plugin "working" service "{OPEN_WITH}" label "Debug Probe"',
            "rejected handshake: invalid or expired credential",

        )
        assert 'plugin "waiting"' not in registry
        assert "bogus-test-token" not in registry
        assert "old service registration" not in registry
        assert not (logs / "plugin-disabled.log").exists()
        assert not (logs / "plugin-waiting.log").exists()
        tmux("send-keys", "-t", tag, "C-q")
        wait_for_shutdown(native_env_without_btop, tag, b"Debug Probe", b"broken")


def test_unwritable_debug_logs_leave_service_handlers_available(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    logs = Path(native_env_without_btop[0]["TDNEXT_STATE_DIR"]) / "logs"
    logs.mkdir(mode=0o500)
    if os.access(logs, os.W_OK):
        # Even a privileged runner cannot remove a directory with remove_file.
        (logs / "services.log").mkdir()
    companions = {"working": ("Hold Probe", f'provides = ["{OPEN_WITH}"]')}
    with desktop(tmp_path, native_env_without_btop, companions, debug=True) as (tmux, tag, _):
        def screen() -> str:
            return tmux("capture-pane", "-p", "-t", tag, check=False).stdout

        wait_for(lambda: "chosen directory/" in screen())
        wait_for((tmp_path / "working.ready").exists, timeout=5)
        tmux("send-keys", "-t", tag, "o")
        menu = wait_for(lambda: text if "Open directory with" in (text := screen())
                        and "Looking for handlers" not in text else None)
        assert "Hold Probe" in menu, menu
        tmux("send-keys", "-t", tag, "C-q")
        wait_for_shutdown(native_env_without_btop, tag, b"Hold Probe")


def test_debug_companion_log_caps_output_and_records_exit(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    logs = Path(native_env_without_btop[0]["TDNEXT_STATE_DIR"]) / "logs"
    path = logs / "plugin-noisy.log"
    with desktop(tmp_path, native_env_without_btop, {"noisy": ("noisy", "")}, debug=True) as (tmux, tag, _):
        def exited() -> bool:
            if not path.exists() or path.stat().st_size < 256:
                return False
            with path.open("rb") as output:
                output.seek(-256, os.SEEK_END)
                return b"Companion exited: exit status: 0" in output.read()

        wait_for(exited)
        assert path.stat().st_size <= 4 * 1024 * 1024, f"log grew to {path.stat().st_size} bytes"
        with path.open("rb") as output:
            start = output.read(256)
        assert b"companion stdout" in start
        assert b"companion error message" in start
        tmux("send-keys", "-t", tag, "C-q")
        wait_for_shutdown(native_env_without_btop, tag, b"noisy")


def test_nested_debug_launch_preserves_previous_logs(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    bundle = desktop_bundle(tmp_path, native_env_without_btop)
    env, _ = native_env_without_btop
    logs = Path(env["TDNEXT_STATE_DIR"]) / "logs"
    logs.mkdir(mode=0o700)
    previous = logs / "services.log"
    previous.write_text("previous session\n")
    result = subprocess.run(
        [bundle / "tdnext", "desktop", "--debug", tmp_path], env={**env, "ZELLIJ": "1"},
        capture_output=True, text=True, timeout=5,
    )
    assert result.returncode != 0
    assert "cannot start a desktop inside an existing Zellij session" in result.stderr
    assert previous.exists() and previous.read_text() == "previous session\n", "previous debug log was cleared"


def test_standalone_files_explains_that_open_with_needs_a_desktop(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    base, _ = native_env_without_btop
    bundle = desktop_bundle(tmp_path, native_env_without_btop)
    work = tmp_path / "work"
    work.mkdir()
    (work / "selected.txt").touch()
    ids = ["desktop", "files", "shell", "opencode"]
    (Path(base["TDNEXT_STATE_DIR"]) / "plugins.json").write_text(json.dumps({"installed": ids, "enabled": ids}))
    env = {key: value for key, value in base.items() if key not in {"TDNEXT_PLUGIN_SOCKET", "TDNEXT_PLUGIN_TOKEN"}}

    def tmux(*args: str) -> str:
        return subprocess.run(
            ["tmux", "-S", env["TDNEXT_TEST_TMUX_SOCKET"], "-f", os.devnull, *args],
            env=env, capture_output=True, text=True, check=True, timeout=5,
        ).stdout

    tmux("new-session", "-d", "-c", str(work), "-x", "120", "-y", "38", str(bundle / "tdnext"), "run", "files")
    try:
        wait_for(lambda: "selected.txt" in tmux("capture-pane", "-p"))
        tmux("send-keys", "o")
        notice = wait_for(lambda: text if "Open with" in (text := tmux("capture-pane", "-p"))
                          or "No file actions" in text else None)
        assert "Open with needs a running desktop." in notice, notice
    finally:
        tmux("kill-server")


def test_files_help_scrolls_in_a_small_desktop(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    with desktop(tmp_path, native_env_without_btop, {}) as (tmux, tag, _):
        def screen() -> str:
            return tmux("capture-pane", "-p", "-t", tag).stdout

        wait_for(lambda: "chosen directory/" in screen())
        tmux("resize-window", "-t", tag, "-x", "44", "-y", "22")
        tmux("send-keys", "-t", tag, "?")
        start = wait_for(lambda: text if "File shortcuts" in (text := screen()) else None)
        assert "Escape: close" not in start, start
        tmux("send-keys", "-t", tag, *(["Down"] * 30))
        try:
            end = wait_for(lambda: text if "Escape: close" in (text := screen()) else None)
        except AssertionError as exc:
            raise AssertionError(f"Down did not reach the end of Files Help:\n{screen()}") from exc
        assert "Ctrl+r:" in end, end
        tmux("send-keys", "-t", tag, *(["Up"] * 30))
        wait_for(lambda: "File shortcuts" in screen())


@pytest.mark.parametrize("input_method", ["number", "click"])
def test_files_opens_the_chosen_handler_without_moving_the_selection(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str], input_method: str,
) -> None:
    companions = {
        "first": ("Hold Probe", f'provides = ["{OPEN_WITH}"]'),
        "second": ("Hold Probe", f'provides = ["{OPEN_WITH}"]'),
    }
    with desktop(tmp_path, native_env_without_btop, companions) as (tmux, tag, chosen):
        def screen() -> str:
            return tmux("capture-pane", "-p", "-t", tag).stdout

        wait_for(lambda: "chosen directory/" in screen())
        for plugin in companions:
            wait_for((tmp_path / plugin).with_suffix(".ready").exists)
        tmux("send-keys", "-t", tag, "o")
        menu = wait_for(lambda: text if len(option_rows(text := screen())) == 2 else None)
        first, second = option_rows(menu)
        assert first.startswith("> 1 ") and second.startswith("2 "), menu
        provider = second.split()[2]
        if input_method == "number":
            tmux("send-keys", "-t", tag, "2")
        else:
            y, line = next((y, line) for y, line in enumerate(menu.splitlines(), 1) if second in line)
            x = line.index(second) + 1
            tmux("send-keys", "-t", tag, "-l", f"\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m")
        marker = tmp_path / provider
        try:
            path = read_probe_record(marker)
        except AssertionError as exc:
            raise AssertionError(f"{input_method} did not invoke {second!r}:\n{screen()}") from exc
        assert path == os.fsencode(chosen.resolve())
        assert not any((tmp_path / other).exists() for other in companions if other != provider)


def test_files_opens_registered_handlers_and_quit_stops_a_running_companion(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    companions = {
        "crash-probe": ("Exit Probe", f'provides = ["{OPEN_WITH}"]'),
        "hold-probe": ("Hold Probe", f'provides = ["{OPEN_WITH}"]'),
    }
    with desktop(tmp_path, native_env_without_btop, companions, enable_shell=True) as (tmux, tag, chosen):
        last_screen = ""

        def key(value: str) -> None:
            tmux("send-keys", "-t", tag, value)

        def screen() -> str:
            nonlocal last_screen
            last_screen = tmux("capture-pane", "-p", "-t", tag, check=False).stdout
            return last_screen

        def visible(*parts: str) -> str:
            def match() -> str | None:
                text = screen()
                return text if all(part in text for part in parts) else None

            try:
                return wait_for(match)
            except AssertionError as exc:
                raise AssertionError(f"Expected {parts!r} on screen:\n{screen()}") from exc

        def choose(label: str, menu: str) -> None:
            rows = option_rows(menu)
            index = next(index for index, row in enumerate(rows) if label in row)
            for _ in range(index):
                key("Down")
            visible(f"> {rows[index].removeprefix('> ')}")
            key("Enter")

        def call_path(name: str) -> bytes:
            return read_probe_record(tmp_path / name)

        visible("Tool (Files)", "chosen directory/")
        for plugin in companions:
            wait_for((tmp_path / plugin).with_suffix(".ready").exists)

        def menu_with(*labels: str) -> str:
            before = last_screen
            last_menu = None

            def open_menu() -> str | None:
                nonlocal last_menu
                key("o")
                last_menu = wait_for(
                    lambda: text if "Open directory with" in (text := screen()) and "Looking for handlers" not in text
                    else None,
                )
                if all(label in last_menu for label in labels):
                    return last_menu
                key("Escape")
                wait_for(lambda: "Open directory with" not in screen())
                return None

            try:
                return wait_for(open_menu)
            except AssertionError as exc:
                processes = [(pid, command) for pid, _, command in tagged_processes(tag)]
                probes = []
                for plugin in companions:
                    marker = tmp_path / plugin
                    stderr = marker.with_suffix(".stderr")
                    probes.append(
                        f"{plugin}: ready={marker.with_suffix('.ready').exists()}, "
                        f"invoked={marker.exists()}, stderr={stderr.read_text() if stderr.exists() else '(no log)'}"
                    )
                raise AssertionError(
                    f"Timed out opening a menu with {labels!r}.\n"
                    f"Screen before 'o':\n{before}\n"
                    f"Screen at timeout:\n{last_screen}\n"
                    f"Last completed menu:\n{last_menu or '(none)'}\n"
                    f"Tagged processes: {processes!r}\n" + "\n".join(probes)
                ) from exc

        env, _ = native_env_without_btop
        manager = tmp_path / "bin/tdnext"
        subprocess.run([manager, "disable", "shell"], env=env, check=True, capture_output=True, timeout=5)
        choose("Shell", menu_with("Shell", "Exit Probe", "Hold Probe"))
        visible("shell-here", f"│{SHELL_PROMPT}")
        pwd = tmp_path / "shell-cwd"
        key(f'record={shlex.quote(str(pwd))}; pwd > "$record.tmp" && mv "$record.tmp" "$record"')
        key("Enter")
        assert os.fsdecode(read_probe_record(pwd).rstrip(b"\n")) == str(chosen.resolve())
        key("exit")
        key("Enter")
        wait_for(lambda: "shell-here" not in screen())

        choose("Exit Probe", menu_with("Exit Probe", "Hold Probe"))
        assert call_path("crash-probe") == os.fsencode(chosen.resolve())
        visible("Open with: provider_gone")

        menu = menu_with("Hold Probe")
        assert "Exit Probe" not in menu
        choose("Hold Probe", menu)
        assert call_path("hold-probe") == os.fsencode(chosen.resolve())
        assert any(b"Hold Probe" in command for _, _, command in tagged_processes(tag))

        # This provider never replies. One keypress must be enough to reopen
        # the menu even if Files is still waiting for the previous invocation.
        tmux("resize-window", "-t", tag, "-x", "56", "-y", "12")
        key("o")
        visible("Open directory with", "Looking for handlers")
        visible("Open directory with", "hold-probe", "Shell", "Open with: timeout")

        key("C-q")
        wait_for_shutdown(native_env_without_btop, tag, b"Hold Probe", b"Exit Probe", b"shell-provider")


def test_files_launches_opencode_in_selection_with_prompt_or_reports_missing(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    env, _ = native_env_without_btop
    programs = tmp_path / "programs"
    programs.mkdir()
    fake = programs / "opencode"
    record = tmp_path / "invocation.json"
    fake.write_text(
        f"#!{sys.executable}\nimport json, os, sys\n"
        f"with open({str(record)!r}, 'w') as file: json.dump([os.getcwd(), sys.argv[1:]], file)\n"
        "input('OpenCode test pane: ')\n"
    )
    fake.chmod(0o755)
    env["PATH"] = os.pathsep.join([str(programs), *(
        part for part in env["PATH"].split(os.pathsep) if not (Path(part) / "opencode").exists()
    )])
    companions = {"file-probe": ("File Probe", f'provides = ["{EXPLAIN_FILE}", "{EDIT_FILE}"]')}
    with desktop(tmp_path, native_env_without_btop, companions, enable_agent=True) as (tmux, tag, directory):
        def key(value: str) -> None:
            tmux("send-keys", "-t", tag, value)

        def screen() -> str:
            return tmux("capture-pane", "-p", "-t", tag).stdout

        def visible(*parts: str) -> str:
            def match() -> str | None:
                text = screen()
                return text if all(part in text for part in parts) else None

            try:
                return wait_for(match)
            except AssertionError as exc:
                raise AssertionError(f"Expected {parts!r}:\n{screen()}") from exc

        def choose(action: str) -> None:
            key("o")
            menu = visible(action)
            rows = option_rows(menu)
            index = next(index for index, row in enumerate(rows) if action in row)
            for _ in range(index):
                key("Down")
            visible(f"> {rows[index].removeprefix('> ')}")
            key("Enter")

        def launched(prompt: str | None) -> None:
            visible("OpenCode test pane:")
            assert json.loads(record.read_text()) == [str(directory), [] if prompt is None else ["--prompt", prompt]]
            key("Enter")
            wait_for(lambda: "OpenCode test pane:" not in screen())

        visible("chosen directory/")
        wait_for((tmp_path / "file-probe").with_suffix(".ready").exists)
        choose(action="Open opencode")
        launched(None)
        key("Enter")
        visible("two words.txt")
        key("o")
        visible("Explain file-probe · File Probe", "Edit file-probe · File Probe")
        tmux("resize-window", "-t", tag, "-x", "44", "-y", "9")
        visible("File actions", "> 1 Explain", "Global: Ctrl+q quit")
        key("Down")
        visible("> 2 Explain")
        key("Escape")
        wait_for(lambda: "File actions" not in screen())
        tmux("resize-window", "-t", tag, "-x", "140", "-y", "38")
        visible("two words.txt")
        choose(action="Explain opencode")
        launched('Explain the file "two words.txt".')
        choose(action="Edit opencode")
        visible("Edit instruction")
        key("Enter")
        visible("Enter an edit instruction.")
        wait_for(lambda: "Enter an edit instruction." not in screen())
        choose(action="Edit opencode")
        visible("Edit instruction")
        tmux("send-keys", "-t", tag, "-l", "　")
        key("Enter")
        visible("Enter an edit instruction.")
        assert json.loads(record.read_text())[1] == ["--prompt", 'Explain the file "two words.txt".']
        choose(action="Edit opencode")
        visible("Edit instruction")
        tmux("resize-window", "-t", tag, "-x", "58", "-y", "13")
        tmux("send-keys", "-t", tag, "-l", "before resize")
        visible("Continue", "Cancel", "before resize")
        tmux("resize-window", "-t", tag, "-x", "44", "-y", "9")
        visible("Resize to edit")
        key("Enter")
        visible("Resize to edit")
        tmux("resize-window", "-t", tag, "-x", "140", "-y", "38")
        visible("Edit instruction", "before resize")
        key("C-u")
        instruction = "change 👩‍💻 to a\u00a0b　c"
        tmux("send-keys", "-t", tag, "-l", instruction)
        key("Enter")
        launched(f'Edit the file "two words.txt": {instruction}')
        fake.unlink()
        choose(action="Explain opencode")
        visible("opencode not found on PATH")


def test_files_reports_no_actions_and_keeps_a_reopened_call_failure_visible(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    companions = {"hold-probe": ("Hold Probe", f'provides = ["{OPEN_WITH}"]')}
    with desktop(tmp_path, native_env_without_btop, companions, include_file=True) as (tmux, tag, _):
        def key(value: str) -> None:
            tmux("send-keys", "-t", tag, value)

        def visible(text: str) -> None:
            def screen() -> str:
                return tmux("capture-pane", "-p", "-t", tag).stdout

            try:
                wait_for(lambda: text in screen())
            except AssertionError as exc:
                raise AssertionError(f"Expected {text!r}:\n{screen()}") from exc

        visible("chosen directory/")
        wait_for((tmp_path / "hold-probe").with_suffix(".ready").exists)
        key("o")
        visible("Hold Probe")
        key("Enter")
        wait_for((tmp_path / "hold-probe").exists)
        key("o")
        visible("Looking for handlers")
        provider = next(pid for pid, _, command in tagged_processes(tag) if b"Hold Probe" in command)
        os.kill(provider, signal.SIGTERM)
        visible("Open with: provider_gone")
        wait_for(lambda: "Looking for handlers" not in tmux("capture-pane", "-p", "-t", tag).stdout)
        visible("Open with: provider_gone")
        key("Enter")
        visible("This folder is empty.")
        key("o")
        visible("Nothing selected.")
        key("h")
        visible("chosen directory/")
        key("Down")
        visible("file.txt")
        key("o")
        visible("No file actions available. Enable an agent plugin.")


def test_full_size_emit_reaches_the_subscriber_and_oversize_preserves_it(
    tmp_path: Path, native_env_without_btop: tuple[dict[str, str], str],
) -> None:
    companions = {
        "publisher": ("publisher", f'publishes = ["{TOPIC}"]'),
        "subscriber": ("subscriber", f'subscribes = ["{TOPIC}"]'),
        "next-publisher": ("publisher", f'publishes = ["{TOPIC}"]'),
    }

    def connect(client: socket.socket, reader: BinaryIO, companion: str) -> None:
        address, token = companion_endpoint(tmp_path / companion)
        client.settimeout(5)
        client.connect(address)
        handshake(client, reader, token)

    with (
        desktop(tmp_path, native_env_without_btop, companions),
        socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as subscriber,
        subscriber.makefile("rb") as incoming,
        socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as publisher,
        publisher.makefile("rb") as replies,
    ):
        connect(subscriber, incoming, "subscriber")
        request(subscriber, incoming, "subscribe", key=TOPIC)
        request(subscriber, incoming, "ready")
        connect(publisher, replies, "publisher")

        event = {"type": "emit", "key": TOPIC, "value": ""}
        value = "x" * (MAX_FRAME + 4 - len(encode(event)))
        frame = encode({**event, "value": value})
        assert len(frame) - 4 == MAX_FRAME
        publisher.sendall(frame)
        assert receive(incoming)["value"] == value

        publisher.sendall(struct.pack(">I", MAX_FRAME + 1))
        assert replies.read(1) == b"", "the server accepted an oversized input frame"
        with (
            socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as next_publisher,
            next_publisher.makefile("rb") as reader,
        ):
            connect(next_publisher, reader, "next-publisher")
            next_publisher.sendall(encode({**event, "value": "still subscribed"}))
        assert receive(incoming)["value"] == "still subscribed"


if __name__ == "__main__":
    marker = Path(sys.argv[2])
    if sys.argv[1] not in {"broken", "noisy", "publisher"}:
        with marker.with_suffix(".stderr").open("w") as stderr:
            os.dup2(stderr.fileno(), sys.stderr.fileno())
    print(f"pid={os.getpid()}, socket={os.environ.get('TDNEXT_PLUGIN_SOCKET')!r}", file=sys.stderr, flush=True)
    run_companion(sys.argv[1], marker)

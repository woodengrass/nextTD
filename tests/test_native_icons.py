import json
import subprocess
from pathlib import Path

from native_environment import native_env as native_env
from native_session import NativeSession, wait_for
from test_native_core_navigation import capture
from test_native_service_channel import desktop_bundle

from tdnext.core.appearance import Appearance, AppearanceStore
from tdnext.core.models import PluginState
from tdnext.core.state import StateStore


def test_installed_provider_supplies_sidebar_and_files_icons(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, binary = native_env
    launcher = desktop_bundle(tmp_path, native_env) / "tdnext"
    provider = tmp_path / "acorn"
    provider.mkdir()
    (provider / "plugin.toml").write_text("""\
id = "acorn"
name = "Acorn"
description = "Custom icons"
version = "1.0.0"
manifest_version = 1
api_version = 1
capabilities = ["icons.provider"]
[icons]
files = ["[C]", "C!"]
folder = ["[D]", "D!"]
file = ["[T]", "T!"]
""")
    subprocess.run([launcher, "add", provider], env=env, check=True)
    AppearanceStore(Path(env["TDNEXT_STATE_DIR"]) / "appearance.json").write(
        Appearance(provider_id="acorn", icon_mode="codicons")
    )
    work = tmp_path / "work"
    (work / "docs").mkdir(parents=True)
    (work / "note.txt").touch()
    session = NativeSession(work, env, binary, launcher=launcher)
    try:
        screen = wait_for(lambda: output if "note.txt" in (output := capture(session)) else "")
        assert any(line.partition("│")[0].split()[-2:] == ["C!", "Files"] for line in screen.splitlines())
        assert "D! docs/" in screen
        assert "T! note.txt" in screen
    finally:
        session.close()


def test_native_settings_keyboard_selects_provider_and_style(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, binary = native_env
    state = Path(env["TDNEXT_STATE_DIR"])
    store = StateStore(state / "plugins.json")
    initial = store.read()
    store.write(PluginState(installed=initial.installed | {"icons"}, enabled=initial.enabled | {"icons"}))
    session = NativeSession(tmp_path, env, binary)
    try:
        session.open_settings()
        panes = json.loads(session.action("list-panes", "--all", "--json"))
        tool = next(p for p in panes if "panes tool settings" in (p.get("pane_command") or ""))
        pane_id = f"terminal_{tool['id']}"
        session.send_key("Enter")
        appearance = AppearanceStore(state / "appearance.json")
        wait_for(lambda: (screen := session.action("dump-screen", "--pane-id", pane_id)).count("None (text)") >= 2
                 and "Codicons" in screen)
        session.send_key("Down")
        session.send_key("Enter")
        wait_for(lambda: appearance.read().provider_id == "icons")
        session.send_key("Tab")
        session.send_key("Enter")
        wait_for(lambda: "▲" in next(
            line for line in session.action("dump-screen", "--pane-id", pane_id).splitlines() if "Style:" in line
        ).split("Style:", 1)[1])
        session.send_key("Down")
        session.send_key("Enter")
        wait_for(lambda: appearance.read() == Appearance(provider_id="icons", icon_mode="codicons"))
        session.back_to("Files")
    finally:
        session.close()


def test_native_panes_keep_their_own_icon_snapshot_after_settings_change(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, binary = native_env
    state = Path(env["TDNEXT_STATE_DIR"])
    store = StateStore(state / "plugins.json")
    initial = store.read()
    store.write(PluginState(installed=initial.installed | {"icons"}, enabled=initial.enabled | {"icons"}))
    appearance = AppearanceStore(state / "appearance.json")
    appearance.write(Appearance(provider_id="icons", icon_mode="codicons"))
    bundle = desktop_bundle(tmp_path, native_env)
    settings = Path(__file__).parents[1] / "native-panes/settings/target/release/tdnext-settings"
    (bundle / "tdnext-settings").symlink_to(settings)
    launcher = bundle / "tdnext"
    work = tmp_path / "work"
    work.mkdir()
    (work / "note.txt").write_text("ICON_READY\n")

    def sidebar_icons(session: NativeSession) -> dict[str, str]:
        def visible_icons() -> dict[str, str] | None:
            icons: dict[str, str] = {}
            for line in capture(session).splitlines():
                labels = line.partition("│")[0].split()
                if len(labels) >= 2 and labels[-1] in {"Files", "Monitor"}:
                    icons[labels[-1]] = labels[-2]
            return icons if icons.keys() == {"Files", "Monitor"} else None

        return wait_for(visible_icons)

    first = NativeSession(work, env, binary, launcher=launcher)
    try:
        wait_for(lambda: "ICON_READY" in capture(first))
        before = sidebar_icons(first)
        assert before == {"Files": "\uea83", "Monitor": "\ueb31"}
        monitor = wait_for(first.btop_pid)
        appearance.write(Appearance(provider_id="icons", icon_mode="compatibility"))
        store.write(initial)
        first.open_settings()
        first.back_to("Files")
        assert sidebar_icons(first) == before
        assert first.btop_pid() == monitor
        second = NativeSession(work, env, binary, launcher=launcher)
        try:
            assert sidebar_icons(second) == {"Files": "▤", "Monitor": "▥"}
            second.open_settings()
            pane_id = second.settings_pane()
            assert pane_id is not None
            screen = wait_for(lambda: (output if "Provider:" in (output := second.action(
                "dump-screen", "--pane-id", pane_id
            )) else ""))
            assert "unavailable" in screen
            second.back_to("Files")
            assert sidebar_icons(first) == before
        finally:
            second.close()
    finally:
        first.close()

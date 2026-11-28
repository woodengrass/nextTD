import os
import shutil
import subprocess
import sys
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

import pytest

from tdnext.core.models import PluginState
from tdnext.core.state import StateStore

ROOT = Path(__file__).parents[1]


def executable(name: str) -> str | None:
    local = ROOT / "state" / "bin" / name
    if local.is_file() and os.access(local, os.X_OK):
        return str(local)
    return shutil.which(name)


def resolve_core() -> str:
    candidate = os.environ.get("TDNEXT_CORE_BINARY") or str(ROOT / "native-desktop/target/release/tdnext-core")
    source = Path(candidate)
    if source.is_file() and os.access(source, os.X_OK):
        return str(source)
    raise pytest.skip.Exception(f"native test requires a patched core binary at {candidate}")


def resolve_desktop() -> str:
    desktop = Path(os.environ.get("TDNEXT_DESKTOP_BINARY") or ROOT / "native-desktop/target/release/tdnext-desktop")
    if desktop.is_file() and os.access(desktop, os.X_OK):
        return str(desktop)
    raise pytest.skip.Exception(f"native test requires the built desktop at {desktop}")


def resolve_files() -> str:
    candidate = os.environ.get("TDNEXT_FILES_BINARY") or str(
        ROOT / "native-panes" / "files" / "target" / "release" / "tdnext-files"
    )
    source = Path(candidate)
    if source.is_file() and os.access(source, os.X_OK):
        return str(source)
    raise pytest.fail.Exception(
        f"native test requires the built Files binary at {candidate}: "
        "build with cargo build --locked --release --manifest-path native-panes/files/Cargo.toml"
    )


@contextmanager
def _native_env(tmp_path: Path, *, require_btop: bool) -> Iterator[tuple[dict[str, str], str]]:
    core = resolve_core()
    desktop = resolve_desktop()
    files = resolve_files()
    python = sys.executable
    if not shutil.which("tmux"):
        pytest.skip("native test requires tmux")
    if require_btop and shutil.which("btop") is None:
        pytest.skip("native test requires btop")
    version = subprocess.run([core, "--tdnext-chrome-version"], capture_output=True, text=True, check=True, timeout=5)
    assert version.stdout.strip() == "1", f"incompatible native chrome: {core}"
    state = tmp_path / "state"
    ids = frozenset({"desktop", "files", "monitor", "settings"})
    StateStore(state / "plugins.json").write(PluginState(installed=ids, enabled=ids))
    excluded = {"ZELLIJ", "ZELLIJ_SESSION_NAME", "ZELLIJ_PANE_ID"}
    env = {key: value for key, value in os.environ.items() if key not in excluded}
    with TemporaryDirectory(prefix="tdn-", dir="/tmp" if sys.platform == "darwin" else None) as socket:
        env.update({
            "TERM": "xterm-256-color", "TDNEXT_STATE_DIR": str(state), "ZELLIJ_SOCKET_DIR": socket,
            "TDNEXT_TEST_TMUX_SOCKET": str(Path(socket) / "tmux.sock"),
            "TDNEXT_CORE_BINARY": core, "TDNEXT_DESKTOP_BINARY": desktop, "TDNEXT_PYTHON": python,
            "TDNEXT_FILES_BINARY": files,
            "PYTHONPATH": str(ROOT / "src"),
            "XDG_CONFIG_HOME": str(tmp_path / "config"), "XDG_CACHE_HOME": str(tmp_path / "cache"),
            "XDG_DATA_HOME": str(tmp_path / "data"),
            "PATH": f"{Path(core).parent}:{Path(python).parent}:{Path(desktop).parent}:{env['PATH']}",
        })
        yield env, core


@pytest.fixture
def native_env(tmp_path: Path) -> Iterator[tuple[dict[str, str], str]]:
    with _native_env(tmp_path, require_btop=True) as env:
        yield env


@pytest.fixture
def native_env_without_btop(tmp_path: Path) -> Iterator[tuple[dict[str, str], str]]:
    with _native_env(tmp_path, require_btop=False) as env:
        yield env

from pathlib import Path

from native_environment import native_env as native_env
from native_session import NativeSession, wait_for


def test_native_settings_returns_to_exact_tab_without_restarting_btop(
    tmp_path: Path, native_env: tuple[dict[str, str], str]
) -> None:
    env, binary = native_env
    session = NativeSession(tmp_path, env, binary)
    try:
        pid = wait_for(session.btop_pid)
        session.switch("Files")
        session.open_settings()
        session.back_to("Files")
        session.switch("Monitor")
        session.open_settings()
        session.back_to("Monitor")
        assert session.btop_pid() == pid
    finally:
        session.close()

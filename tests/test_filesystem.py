"""Check listing order, hidden files, and create/rename dialogs in the real Rust Files pane."""

from __future__ import annotations

from pathlib import Path

from files_pty import FilesPty, require_files_binary


def row_of(frame: str, name: str) -> int:
    for index, line in enumerate(frame.splitlines()):
        if name in line:
            return index
    raise AssertionError(f"{name!r} not visible in Files screen:\n{frame}")


def test_real_listing_sorts_folders_first_and_hides_dotfiles_until_toggled(tmp_path: Path) -> None:
    """B1: folders list before files and dotfiles stay hidden by default.

    B2: pressing ``.`` reveals dotfiles alongside the existing entries.
    """
    binary = require_files_binary()
    work = tmp_path / "work"
    work.mkdir()
    (work / "z-folder").mkdir()
    (work / "a-file").touch()
    (work / ".hidden").touch()
    state_dir = tmp_path / "state"
    state_dir.mkdir()
    pty = FilesPty(binary, work, state_dir)
    try:
        frame = pty.wait_for("a-file")
        assert ".hidden" not in frame
        assert row_of(frame, "z-folder") < row_of(frame, "a-file")
        frame = pty.wait_for("a-file")
        pty.send(".")
        frame = pty.wait_for(".hidden")
        assert row_of(frame, "z-folder") < row_of(frame, ".hidden") < row_of(frame, "a-file")
    finally:
        pty.close()


def test_real_create_and_rename_dialogs_change_real_files(tmp_path: Path) -> None:
    """B1: the ``f`` dialog creates a real file.

    B2: the ``r`` dialog renames the selected real file without touching its
    contents.
    """
    binary = require_files_binary()
    work = tmp_path / "work"
    work.mkdir()
    (work / "seed.txt").touch()
    state_dir = tmp_path / "state"
    state_dir.mkdir()
    pty = FilesPty(binary, work, state_dir)
    try:
        pty.wait_for("seed.txt")
        pty.send("f")
        assert "New file name" in pty.wait_for("Continue")
        pty.type_text("before.txt")
        pty.send("Enter")
        pty.wait_for("before.txt", without="Continue")
        created = work / "before.txt"
        assert created.is_file()
        created.write_text("unchanged content", encoding="utf-8")
        pty.send("Home")
        pty.send("r")
        assert "Rename to" in pty.wait_for("Continue")
        pty.type_text("after.txt")
        pty.send("Enter")
        pty.wait_for("after.txt", without="Continue")
        assert (work / "after.txt").read_text(encoding="utf-8") == "unchanged content"
        assert not (work / "before.txt").exists()
    finally:
        pty.close()

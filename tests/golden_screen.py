"""Shared terminal-cell golden capture/comparison helper for tests.

One place for lossless golden-screen capture and comparison, shared by the
golden recorder and tests.

Contract
--------
* Capture runs ``tmux capture-pane -p -e -N``: tmux already owns the cell
  grid, so there is no VT emulation here and no extra dependency. ``-e``
  keeps every foreground/background attribute as SGR escapes, ``-N`` keeps
  trailing spaces (including styled trailing blanks); cells that were never
  written have no style, so the helper pads them with default-style spaces.
* The serialized frame is stable plain text: one line per grid row, each raw
  ESC byte rendered as the visible four characters ``\\x1b`` (a literal
  backslash in the grid is doubled first, so escaping is reversible), rows
  joined by ``\\n`` with a trailing newline, plus a ``# golden-screen v1``
  header carrying the geometry. Every row's plain display width is exactly
  ``cols`` after padding, so geometry survives even for blank rows.
* Size is strict: the pane size is queried first and must equal
  ``cols``/``rows``; the captured row count and every row width are checked
  too. Wide (double-cell) characters count two columns via
  ``unicodedata.east_asian_width``; combining marks count zero.
* Golden files live in ``tests/golden/<name>.screen`` and are owned by the
  golden recorder. This helper never writes or updates them; a missing or
  mismatching file is an ``AssertionError`` with the first differing row
  and cell spelled out.

Assumptions: tmux >= 3 (``-e -N`` flags), pane output decodes as UTF-8,
and ``target`` addresses exactly the pane to capture.
"""

from __future__ import annotations

import re
import subprocess
import time
import unicodedata
from dataclasses import dataclass
from pathlib import Path

__all__ = ["ANSI16_DIR", "GOLDEN_DIR", "CellRect", "assert_frame", "assert_frame_in", "capture_frame", "wait_for_frame"]

#: Directory owning every ``<name>.screen`` fixture. The golden recorder
#: generates files here; this helper only reads them.
GOLDEN_DIR = Path(__file__).resolve().parent / "golden"

#: Shared ANSI-look oracle. The 256-color fixtures supply the button style
#: for xterm-256color. This helper only reads both sets.
ANSI16_DIR = GOLDEN_DIR / "ansi16"

_ESC = "\x1b"
_SGR_RE = re.compile(r"\x1b\[([0-9;:]*)m")
_SGR_PARAMETER_RE = re.compile(r"[345]8;(?:2;\d+;\d+;\d+|5;\d+)|[0-9:]+")
_SGR_DEFAULT_COLORS = {39: "foreground", 49: "background", 59: "underline"}
_HEADER_RE = re.compile(r"# golden-screen v1 cols=(\d+) rows=(\d+)")
_TIMEOUT = 10.0
_DIFF_CONTEXT = 300


@dataclass(frozen=True)
class CellRect:
    """Zero-based content bounds in terminal display cells."""

    x: int
    y: int
    cols: int
    rows: int

    def contains(self, row: int, column: int) -> bool:
        return self.y <= row < self.y + self.rows and self.x <= column < self.x + self.cols


def _plain_width(text: str) -> int:
    """Display-cell width of SGR-free text (wide chars cost two)."""
    width = 0
    for char in text:
        if unicodedata.combining(char):
            continue
        width += 2 if unicodedata.east_asian_width(char) in ("W", "F") else 1
    return width


def _escape(raw: str) -> str:
    """Render one captured row as visible plain text (reversible)."""
    return raw.replace("\\", "\\\\").replace(_ESC, "\\x1b")


def _unescape(visible: str) -> str:
    """Inverse of :func:`_escape`."""
    out: list[str] = []
    i = 0
    while i < len(visible):
        if visible.startswith("\\\\", i):
            out.append("\\")
            i += 2
        elif visible.startswith("\\x1b", i):
            out.append(_ESC)
            i += 4
        else:
            out.append(visible[i])
            i += 1
    return "".join(out)


def _columns(plain: str) -> list[tuple[int, str]]:
    """Map display columns to their glyph (combining marks stay attached)."""
    columns: list[tuple[int, str]] = []
    column = 0
    for char in plain:
        if unicodedata.combining(char):
            if columns:
                start, glyph = columns[-1]
                columns[-1] = (start, glyph + char)
            continue
        columns.append((column, char))
        column += 2 if unicodedata.east_asian_width(char) in ("W", "F") else 1
    return columns


def capture_frame(socket: Path, target: str, cols: int, rows: int) -> str:
    """Capture one deterministic lossless frame of a tmux pane grid.

    Args:
        socket: Path to the private tmux server socket.
        target: Tmux target of the pane to capture (session or pane id).
        cols: Expected pane width in display cells; must match exactly.
        rows: Expected pane height in rows; must match exactly.

    Returns:
        The serialized frame, ready to compare or store verbatim.

    Raises:
        ValueError: ``cols``/``rows`` are not positive.
        AssertionError: Pane size, captured row count, or a row width does
            not match ``cols``/``rows``.
    """
    if cols <= 0 or rows <= 0:
        raise ValueError(f"golden capture needs positive geometry, got cols={cols} rows={rows}")
    size = subprocess.run(
        ["tmux", "-S", str(socket), "display-message", "-p", "-t", target, "#{pane_width} #{pane_height}"],
        check=True, capture_output=True, text=True, encoding="utf-8", timeout=_TIMEOUT,
    ).stdout.strip()
    actual_cols, _, actual_rows = size.partition(" ")
    if (actual_cols, actual_rows) != (str(cols), str(rows)):
        raise AssertionError(
            f"golden size mismatch for {target!r}: pane is {actual_cols}x{actual_rows}, "
            f"expected {cols}x{rows}; resize the pane instead of recording a new size"
        )
    captured = subprocess.run(
        ["tmux", "-S", str(socket), "capture-pane", "-p", "-e", "-N", "-t", target],
        check=True, capture_output=True, text=True, encoding="utf-8", timeout=_TIMEOUT,
    ).stdout
    if not captured.endswith("\n"):
        raise AssertionError(f"golden capture for {target!r} is not newline terminated: {captured!r}")
    raw_lines = captured.split("\n")[:-1]
    if len(raw_lines) != rows:
        raise AssertionError(
            f"golden capture for {target!r} returned {len(raw_lines)} rows, expected {rows}"
        )
    serialised: list[str] = []
    for index, raw in enumerate(raw_lines):
        width = _plain_width(_SGR_RE.sub("", raw))
        if width > cols:
            raise AssertionError(
                f"golden capture for {target!r} row {index} is {width} cells wide, "
                f"expected {cols}: {raw!r}"
            )
        if width < cols:
            if _ESC in raw and not raw.endswith(f"{_ESC}[0m") and not raw.endswith(f"{_ESC}[m"):
                raw += f"{_ESC}[0m"
            raw += " " * (cols - width)
        serialised.append(_escape(raw))
    return f"# golden-screen v1 cols={cols} rows={rows}\n" + "\n".join(serialised) + "\n"


def _first_cell_diff(expected_plain: str, actual_plain: str) -> str:
    expected_columns = _columns(expected_plain)
    actual_columns = _columns(actual_plain)
    for (column, want), (_, got) in zip(expected_columns, actual_columns, strict=False):
        if want != got:
            return f"first differing cell: column {column}: expected {want!r}, actual {got!r}"
    if len(expected_columns) != len(actual_columns):
        return (
            "same glyph prefix, different row width: "
            f"expected {len(expected_columns)} cells, actual {len(actual_columns)} cells"
        )
    return "same glyphs, styles (SGR escapes) differ"


def _apply_sgr(style: dict[str, str], parameters: str) -> None:
    # tmux capture emits a full reset when removing attributes, then adds
    # attributes and updates color channels. RGB/indexed colors are single
    # parameters here, so a zero-valued component cannot reset the style.
    for parameter in _SGR_PARAMETER_RE.findall(parameters or "0"):
        code = int(parameter.partition(";")[0].partition(":")[0])
        if code == 0:
            style.clear()
        elif code in _SGR_DEFAULT_COLORS:
            style.pop(_SGR_DEFAULT_COLORS[code], None)
        elif 30 <= code <= 38 or 90 <= code <= 97:
            style["foreground"] = parameter
        elif 40 <= code <= 48 or 100 <= code <= 107:
            style["background"] = parameter
        elif code == 58:
            style["underline"] = parameter
        else:
            style[f"attr:{code}"] = parameter


def _cell_styles(raw: str, style: dict[str, str]) -> list[tuple[str, ...]]:
    spans = iter(_SGR_RE.split(raw))
    cells = [tuple(sorted(style.values()))] * _plain_width(next(spans))
    for parameters, text in zip(spans, spans, strict=True):
        _apply_sgr(style, parameters)
        cells.extend([tuple(sorted(style.values()))] * _plain_width(text))
    return cells


def _first_unmasked_difference(
    expected_rows: list[str], actual_rows: list[str], ignore_styles_in: CellRect | None,
    style_reference: tuple[list[str], CellRect] | None,
) -> tuple[int, str] | None:
    # tmux emits transitions from the previous cell and carries that state
    # across rows. Replay both streams so changes in btop's last cell can't
    # hide a style change on the first chrome cell that follows it.
    expected_style: dict[str, str] = {}
    actual_style: dict[str, str] = {}
    reference_style: dict[str, str] = {}
    for row, (expected, actual) in enumerate(zip(expected_rows, actual_rows, strict=True)):
        want, got = _unescape(expected), _unescape(actual)
        expected_glyphs, actual_glyphs = _SGR_RE.sub("", want), _SGR_RE.sub("", got)
        if expected_glyphs != actual_glyphs:
            return row, _first_cell_diff(expected_glyphs, actual_glyphs)
        expected_cells = _cell_styles(want, expected_style)
        actual_cells = _cell_styles(got, actual_style)
        if style_reference is not None:
            reference_rows, rect = style_reference
            reference_cells = _cell_styles(_unescape(reference_rows[row]), reference_style)
            if rect.y <= row < rect.y + rect.rows:
                button = slice(rect.x, rect.x + rect.cols)
                expected_cells[button] = reference_cells[button]
        for column, (expected_cell, actual_cell) in enumerate(zip(expected_cells, actual_cells, strict=True)):
            if expected_cell != actual_cell and not (ignore_styles_in and ignore_styles_in.contains(row, column)):
                return row, f"column {column}: style differs: expected SGR {expected_cell}, actual SGR {actual_cell}"
    return None


def _describe_mismatch(
    name: str, path: Path, expected: str, actual: str, ignore_styles_in: CellRect | None,
    style_reference: tuple[list[str], CellRect] | None = None,
) -> str | None:
    if expected == actual and style_reference is None:
        return None
    expected_lines = expected.split("\n")
    actual_lines = actual.split("\n")
    if (
        (ignore_styles_in is not None or style_reference is not None)
        and expected_lines[0] == actual_lines[0]
        and len(expected_lines) == len(actual_lines)
    ):
        difference = _first_unmasked_difference(expected_lines[1:], actual_lines[1:], ignore_styles_in, style_reference)
        if difference is None:
            return None
        row, detail = difference
        return _describe_row(name, path, "", row, expected_lines[row + 1], actual_lines[row + 1], detail)

    header = ""
    expected_geometry = _HEADER_RE.fullmatch(expected_lines[0]) if expected_lines else None
    actual_geometry = _HEADER_RE.fullmatch(actual_lines[0]) if actual_lines else None
    if expected_geometry and actual_geometry:
        if expected_geometry.groups() != actual_geometry.groups():
            header = (
                f"geometry differs: expected cols={expected_geometry.group(1)} "
                f"rows={expected_geometry.group(2)}, actual cols={actual_geometry.group(1)} "
                f"rows={actual_geometry.group(2)}\n"
            )
    elif expected_lines and actual_lines and expected_lines[0] != actual_lines[0]:
        header = f"header differs:\n  expected {expected_lines[0]!r}\n  actual   {actual_lines[0]!r}\n"
    first = next(
        (i for i, (want, got) in enumerate(zip(expected_lines, actual_lines, strict=False)) if want != got),
        min(len(expected_lines), len(actual_lines)),
    )
    if first >= len(expected_lines) or first >= len(actual_lines):
        longer = expected_lines if len(expected_lines) > len(actual_lines) else actual_lines
        return (
            f"golden mismatch: {name!r} ({path}):\n{header}"
            f"row count differs: expected {len(expected_lines)} lines, actual {len(actual_lines)} lines; "
            "first extra line: "
            f"{longer[first]!r} "
            "(golden files are never auto-updated; the recorder owns regeneration)"
        )
    row = first - 1  # line 0 is the header, grid rows are 0-based below it
    want, got = expected_lines[first], actual_lines[first]
    detail = _first_cell_diff(_SGR_RE.sub("", _unescape(want)), _SGR_RE.sub("", _unescape(got)))
    return _describe_row(name, path, header, row, want, got, detail)


def _describe_row(name: str, path: Path, header: str, row: int, want: str, got: str, detail: str) -> str:
    return (
        f"golden mismatch: {name!r} ({path}):\n{header}"
        f"first differing screen row: {row}\n"
        f"  expected {_truncate(want)}\n"
        f"  actual   {_truncate(got)}\n"
        f"  {detail} "
        "(golden files are never auto-updated; the recorder owns regeneration)"
    )


def _truncate(line: str, limit: int = _DIFF_CONTEXT) -> str:
    text = repr(line)
    return text if len(text) <= limit else text[:limit] + "...'"


def _read_expected(path: Path) -> str:
    if not path.is_file():
        raise AssertionError(
            f"golden file missing: {path}; the golden recorder owns fixture generation, "
            "this helper never creates or updates golden files"
        )
    return path.read_text(encoding="utf-8")


def wait_for_frame(
    name: str, socket: Path, target: str, cols: int, rows: int, *,
    golden_dir: Path, ignore_styles_in: CellRect | None = None,
    style_reference: tuple[Path, CellRect] | None = None,
) -> str:
    """Require three consecutive matches; a stable intermediate layout is not ready."""
    path = golden_dir / f"{name}.screen"
    expected = _read_expected(path)
    reference = None
    if style_reference is not None:
        reference_dir, rect = style_reference
        reference_lines = _read_expected(reference_dir / path.name).split("\n")
        reference = (reference_lines[1:], rect)
    deadline = time.monotonic() + 10
    matches = 0
    while True:
        actual = capture_frame(socket, target, cols, rows)
        mismatch = _describe_mismatch(name, path, expected, actual, ignore_styles_in, reference)
        matches = matches + 1 if mismatch is None else 0
        if matches == 3:
            return actual
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            if mismatch is not None:
                raise AssertionError(mismatch)
            raise AssertionError(f"golden frame {name!r} did not remain stable for three consecutive captures")
        time.sleep(min(0.1, remaining))


def assert_frame(
    name: str, actual: str, *, golden_dir: Path | None = None, ignore_styles_in: CellRect | None = None,
) -> None:
    """Compare a captured frame against its golden fixture.

    Args:
        name: Fixture stem; reads ``<golden_dir>/<name>.screen``.
        actual: Frame previously returned by :func:`capture_frame`.
        golden_dir: Reference directory; defaults to ``GOLDEN_DIR``.
            Pass ``ANSI16_DIR`` for the unified ANSI oracle.
        ignore_styles_in: Only compare glyphs within these content bounds.

    Raises:
        AssertionError: The fixture is missing or differs, spelling out the
            first differing row/cell. Never writes the fixture.
    """
    directory = GOLDEN_DIR if golden_dir is None else golden_dir
    path = directory / f"{name}.screen"
    expected = _read_expected(path)
    mismatch = _describe_mismatch(name, path, expected, actual, ignore_styles_in)
    if mismatch is not None:
        raise AssertionError(mismatch)


def assert_frame_in(directory: Path, name: str, actual: str) -> None:
    assert_frame(name, actual, golden_dir=directory)

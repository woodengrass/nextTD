"""Catch Linux-only path assumptions in Python tests."""

import ast
import sys
from pathlib import Path

PROCESS_HELPER = Path("tests/native_processes.py")
PROC_MESSAGE = "Use tests/native_processes.py helpers: process inspection differs on Linux and macOS."
BTOP_MESSAGE = "Use session.btop_pid() and process_arguments(): the running btop can come from any install path."


class LinuxPaths(ast.NodeVisitor):
    def __init__(self, path: Path) -> None:
        self.path = path
        self.failed = False

    def visit_Expr(self, node: ast.Expr) -> None:
        if not isinstance(node.value, ast.Constant):  # Ignore docstrings and other standalone text.
            self.generic_visit(node)

    def visit_JoinedStr(self, node: ast.JoinedStr) -> None:
        # Only the leading literal can make the resulting path absolute.
        if node.values and isinstance(node.values[0], ast.Constant):
            self.visit(node.values[0])
        for value in node.values:
            if isinstance(value, ast.FormattedValue):
                self.visit(value)

    def visit_Constant(self, node: ast.Constant) -> None:
        value = node.value
        if isinstance(value, bytes):
            value = value.decode("ascii", errors="replace")
        if not isinstance(value, str):
            return
        if (value == "/proc" or value.startswith("/proc/")) and self.path != PROCESS_HELPER:
            self.report(node, PROC_MESSAGE)
        elif value == "/usr/bin/btop":
            self.report(node, BTOP_MESSAGE)

    def report(self, node: ast.Constant, message: str) -> None:
        print(f"{self.path}:{node.lineno}: {message}", file=sys.stderr)
        self.failed = True


def main() -> int:
    failed = False
    for path in sorted(Path("tests").rglob("*.py")):
        visitor = LinuxPaths(path)
        visitor.visit(ast.parse(path.read_bytes(), filename=str(path)))
        failed |= visitor.failed
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())

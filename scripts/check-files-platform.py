"""Keep target OS selection out of the Files pane's portable modules."""

import re
import sys
from collections.abc import Iterator
from pathlib import Path

SOURCE = Path("native-panes/files/src")
PLATFORM = SOURCE / "actions/platform"
# These modules are only compiled for tests (see src/main.rs).
TEST_MODULES = {SOURCE / "actions_tests.rs", SOURCE / "test_dirs.rs"}
NON_CODE = re.compile(
    r'''//[^\n]*|/\*.*?\*/|r(?P<hashes>\#*)".*?"(?P=hashes)|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\n])' ''',
    re.DOTALL | re.VERBOSE,
)
CFG = re.compile(r"#!?\[\s*cfg(?:_attr)?\s*\(|\bcfg\s*!\s*[(\[{]")
CFG_TOKEN = re.compile(r"[][(){}]|\btarget_os\s*=")
MESSAGE = (
    "Use an operation from actions::platform: it keeps OS-specific filesystem behavior out of portable Files code."
)


def selectors(source: str) -> Iterator[re.Match[str]]:
    # Preserve offsets so diagnostics point at the original source.
    code = NON_CODE.sub(lambda match: re.sub(r"[^\n]", " ", match[0]), source)
    for cfg in CFG.finditer(code):
        depth = 1
        for token in CFG_TOKEN.finditer(code, cfg.end()):
            if token[0] in "([{":
                depth += 1
            elif token[0] in ")]}":
                depth -= 1
                if depth == 0:
                    break
            else:
                yield token


def main() -> int:
    failed = False
    for path in sorted(SOURCE.rglob("*.rs")):
        if path == PLATFORM.with_suffix(".rs") or path.is_relative_to(PLATFORM) or path in TEST_MODULES:
            continue
        source = path.read_text(encoding="utf-8")
        for match in selectors(source):
            line = source.count("\n", 0, match.end()) + 1
            # This inline test needs a fallback fixture when APFS rejects a non-UTF-8 name.
            if path == SOURCE / "controller.rs" and source[match.end():].startswith(
                ' "macos")]\n            Err(e) if matches!(e.raw_os_error(), Some(libc::EILSEQ | libc::EINVAL))'
            ):
                continue
            print(f"{path}:{line}: {MESSAGE}", file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())

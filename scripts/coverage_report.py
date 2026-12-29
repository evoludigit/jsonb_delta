#!/usr/bin/env python3
"""Report line coverage of the shipped code from an lcov file.

The library is built with its tests, so the raw figures include test code, which
is always covered. Items compiled only for tests are left out here.
"""

import argparse
import re
import sys
from pathlib import Path

TEST_ONLY = re.compile(
    r'#\[cfg\((test|any\(test, feature = "pg_test"\)|feature = "pg_test")\)\]$'
)


def declared_test_modules(source: str) -> set[str]:
    """Names of the file modules that `source` declares only for tests."""
    lines = source.splitlines()
    names = set()
    for number, line in enumerate(lines[:-1]):
        if TEST_ONLY.match(line) and (
            found := re.match(r"(?:pub )?mod (\w+);$", lines[number + 1])
        ):
            names.add(found[1])
    return names


def test_only_lines(source: str) -> set[int]:
    """Line numbers of the items in `source` that are compiled only for tests.

    Relies on rustfmt's layout: a top-level item ends at the first line that is
    just a closing brace, or that ends with a semicolon before any brace opens.
    """
    excluded = set()
    inside = opened = False
    for number, line in enumerate(source.splitlines(), start=1):
        if not inside and TEST_ONLY.match(line):
            inside, opened = True, False
        if not inside:
            continue
        excluded.add(number)
        if line.startswith("#[") or not line or line[0].isspace():
            continue
        opened = opened or line.endswith("{")
        if line == "}" or (not opened and line.endswith(";")):
            inside = False
    return excluded


def read_lcov(text: str) -> dict[Path, dict[int, int]]:
    """Execution counts by file and line."""
    files: dict[Path, dict[int, int]] = {}
    current: dict[int, int] = {}
    for record in text.splitlines():
        kind, _, value = record.partition(":")
        if kind == "SF":
            current = files.setdefault(Path(value), {})
        elif kind == "DA":
            line, count = value.split(",")[:2]
            current[int(line)] = current.get(int(line), 0) + int(count)
    return files


def shipped_coverage(
    files: dict[Path, dict[int, int]], src: Path
) -> dict[str, tuple[int, int]]:
    """Covered and total lines of shipped code, by file name under `src`."""
    test_modules = declared_test_modules((src / "lib.rs").read_text())
    result = {}
    for path, counts in files.items():
        if not path.is_relative_to(src) or path.stem in test_modules:
            continue
        excluded = test_only_lines(path.read_text())
        shipped = [count for line, count in counts.items() if line not in excluded]
        if shipped:
            covered = sum(count > 0 for count in shipped)
            result[str(path.relative_to(src))] = (covered, len(shipped))
    return result


def main() -> int:
    """Print a Markdown table; fail below the floor."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lcov", type=Path)
    parser.add_argument("--src", type=Path, default=Path("src"))
    parser.add_argument("--fail-under", type=float, required=True)
    args = parser.parse_args()

    result = shipped_coverage(read_lcov(args.lcov.read_text()), args.src.resolve())
    if not result:
        print("ERROR: the report covers no shipped code", file=sys.stderr)
        return 1

    print("| File | Lines | Covered |\n|---|---:|---:|")
    for name, (covered, total) in sorted(result.items()):
        print(f"| {name} | {total} | {100 * covered / total:.1f}% |")
    covered, total = (sum(column) for column in zip(*result.values(), strict=True))
    percent = 100 * covered / total
    print(f"| **Total** | {total} | **{percent:.1f}%** |")
    if percent < args.fail_under:
        print(
            f"ERROR: coverage {percent:.1f}% is below {args.fail_under}%",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

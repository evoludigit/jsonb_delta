#!/usr/bin/env python3
"""Tests scripts/coverage_report.py."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).parents[2] / "scripts" / "coverage_report.py"

LIB = """\
mod shipped;
#[cfg(test)]
mod helpers;
fn shipped() {
    work();
}
#[cfg(any(test, feature = "pg_test"))]
#[pg_extern]
fn reference(
    a: i32,
) -> i32 {
    a
}
#[cfg(test)]
use something;
fn also_shipped() {
    work();
}
"""


class CoverageReport(unittest.TestCase):
    """Runs the script on a small tree."""

    def report(self, counts: dict[int, int], floor: int) -> tuple[int, str]:
        """Exit status and output for the given execution counts of lib.rs."""
        with tempfile.TemporaryDirectory() as directory:
            src = Path(directory).resolve() / "src"
            src.mkdir()
            (src / "lib.rs").write_text(LIB)
            (src / "helpers.rs").write_text("fn helper() {}\n")
            lines = "".join(f"DA:{line},{n}\n" for line, n in counts.items())
            lcov = src.parent / "lcov.info"
            lcov.write_text(
                f"SF:{src}/lib.rs\n{lines}end_of_record\n"
                f"SF:{src}/helpers.rs\nDA:1,1\nend_of_record\n"
            )
            command = [sys.executable, SCRIPT, lcov, "--src", src]
            run = subprocess.run(
                [*command, "--fail-under", str(floor)],
                capture_output=True,
                text=True,
                check=False,
            )
            return run.returncode, run.stdout + run.stderr

    def test_leaves_out_test_only_code(self) -> None:
        """Covered test code must not hide uncovered shipped code."""
        status, output = self.report({5: 1, 12: 1, 13: 1, 17: 0}, 50)
        self.assertEqual(status, 0, output)
        self.assertIn("| **Total** | 2 | **50.0%** |", output)
        self.assertNotIn("helpers.rs", output)

    def test_fails_below_the_floor(self) -> None:
        """The floor is what makes this a check."""
        status, output = self.report({5: 1, 17: 0}, 51)
        self.assertEqual(status, 1, output)

    def test_fails_on_an_empty_report(self) -> None:
        """A report about nothing is a broken report."""
        status, output = self.report({}, 0)
        self.assertEqual(status, 1, output)


if __name__ == "__main__":
    unittest.main()

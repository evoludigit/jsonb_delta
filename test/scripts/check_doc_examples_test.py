#!/usr/bin/env python3
"""Tests scripts/check_doc_examples.py, without a server."""

import contextlib
import io
import sys
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).parents[2] / "scripts"))
from check_doc_examples import check, examples


def wrong(sql: str, *outputs: str) -> int:
    """How many statements of a block are wrong if they give these outputs."""
    with contextlib.redirect_stdout(io.StringIO()):
        return check("page.md", f"```sql\n{sql}\n```", lambda _: list(outputs))


class Finding(unittest.TestCase):
    def statements(self, markdown: str) -> list[tuple[int, str]]:
        return [(e.line, e.statement) for e in examples(markdown)]

    def test_lines_and_blocks(self):
        page = "text\n```sql\n-- why\nSELECT 1;\n\nSELECT\n2;\n```\n```bash\nls;\n```\n"
        self.assertEqual(self.statements(page), [(4, "SELECT 1"), (6, "SELECT\n2")])

    def test_semicolons_that_end_nothing(self):
        for text in (
            "SELECT ';'",
            "DO $$ a; b; $$",
            "SELECT 1 -- a; b\n+ 1",
            'SELECT ";"',
        ):
            with self.subTest(text):
                self.assertEqual(self.statements(f"```sql\n{text};\n```"), [(2, text)])

    def test_the_last_semicolon_is_optional(self):
        self.assertEqual(self.statements("```sql\nSELECT 1\n```"), [(2, "SELECT 1")])

    def test_a_block_marked_as_not_run(self):
        page = "<!-- not run: why -->\n```sql\nSELECT 1;\n```\n```sql\nSELECT 2;\n```\n"
        self.assertEqual(self.statements(page), [(6, "SELECT 2")])

    def test_a_block_that_does_not_end(self):
        with self.assertRaises(ValueError):
            self.statements("```sql\nSELECT 1;\n")

    def test_a_result_without_a_statement(self):
        with self.assertRaises(ValueError):
            self.statements("```sql\n-- Result: 1\nSELECT 1;\n```")


class Checking(unittest.TestCase):
    def test_a_result(self):
        sql = 'SELECT 1;\n-- Result: {"a": 1, "b": 2}'
        self.assertEqual(wrong(sql, '{"b": 2, "a": 1}'), 0)
        self.assertEqual(wrong(sql, '{"b": 2, "a": 2}'), 1)
        self.assertEqual(wrong(sql, "ERROR:  no"), 1)

    def test_numbers_are_exact(self):
        sql = "SELECT 1;\n-- Result: 12345678901234567890.1"
        self.assertEqual(wrong(sql, "12345678901234567890.1"), 0)
        self.assertEqual(wrong(sql, "12345678901234567890.2"), 1)

    def test_booleans_and_null(self):
        self.assertEqual(wrong("SELECT 1;\n-- Result: true", "t"), 0)
        self.assertEqual(wrong("SELECT 1;\n-- Result: true", "f"), 1)
        self.assertEqual(wrong("SELECT 1;\n-- Result: NULL", "NULL"), 0)
        self.assertEqual(wrong("SELECT 1;\n-- Result: NULL", ""), 1)

    def test_rows(self):
        sql = "SELECT 1;\n-- Result: 1\n-- 2\n\n-- Then:\nSELECT 3;"
        self.assertEqual(wrong(sql, "1\n2", "3"), 0)
        self.assertEqual(wrong(sql, "1", "3"), 1)
        self.assertEqual(wrong(sql, "1\n2\n3", "3"), 1)

    def test_an_error(self):
        sql = "SELECT 1;\n-- ERROR: too deep"
        self.assertEqual(wrong(sql, "ERROR:  nesting too deep (max 1000)"), 0)
        self.assertEqual(wrong(sql, "ERROR:  other"), 1)
        self.assertEqual(wrong(sql, "1"), 1)

    def test_a_statement_that_fails(self):
        self.assertEqual(wrong("UPDATE t SET a = 1;", "ERROR:  no such table"), 1)
        self.assertEqual(wrong("UPDATE t SET a = 1;", ""), 0)

    def test_a_result_must_be_stated(self):
        self.assertEqual(wrong("SELECT jsonb_merge_shallow('{}', '{}');", "{}"), 1)
        self.assertEqual(wrong("SELECT jsonb_merge_shallow(a, b) FROM t;", "{}"), 0)


if __name__ == "__main__":
    unittest.main()

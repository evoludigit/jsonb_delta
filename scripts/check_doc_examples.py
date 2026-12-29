#!/usr/bin/env python3
"""Run the SQL examples in Markdown files and check the results they state.

Usage: scripts/check_doc_examples.py FILE...

Connects wherever `psql` does; jsonb_delta must be installed in that server. Each
file gets a database of its own, with the extension unless the file creates it, in
which its ```sql blocks run in order. A statement that fails does not stop the rest.

After a statement in a block:
  -- Result: X       it returns X: one value, compared as JSON if it is JSON.
                     More rows follow, each on a `--` line of its own.
  -- ERROR: text     it fails with a message that contains the text
Any other statement must succeed. A SELECT that calls a jsonb_delta function and
has no FROM must state its result.

A block after this line, which readers do not see, is not run:
  <!-- not run: why -->
"""

import json
import re
import subprocess
import sys
from collections.abc import Callable, Iterator
from decimal import Decimal
from pathlib import Path
from typing import NamedTuple

DATABASE = "jsonb_delta_doc_examples"
END = "~~~end of statement~~~"

# Comments, strings and dollar-quoted bodies hide semicolons.
TOKEN = re.compile(
    r"--[^\n]*|/\*.*?\*/|'(?:[^']|'')*'|\"[^\"]*\"|(\$\w*\$).*?\1|;|\s+|.", re.DOTALL
)
CLAIM = re.compile(r"-- (Result|ERROR): (.*)")
NEEDS_CLAIM = re.compile(
    r"SELECT\s+jsonb_\w+\((?!.*\bFROM\b)", re.DOTALL | re.IGNORECASE
)


class Example(NamedTuple):
    line: int
    statement: str
    result: list[str] | None = None
    error: str | None = None


def statements(sql: str, line: int) -> Iterator[Example]:
    """Split a block that starts at a line of its file."""
    example = None
    text = ""
    start = line
    for match in TOKEN.finditer(sql):
        token = match[0]
        if text or not (token.isspace() or token.startswith("--")):
            if token == ";":
                if example:
                    yield example
                example, text = Example(start, text.strip()), ""
            else:
                start = start if text else line
                text += token
        elif claim := CLAIM.fullmatch(token):
            if not example:
                message = f"line {line}: a result without a statement"
                raise ValueError(message)
            if claim[1] == "ERROR":
                example = example._replace(error=claim[2])
            else:
                example = example._replace(result=[claim[2]])
        elif token.startswith("--") and example and example.result:
            example.result.append(token[2:].strip())
        elif token.count("\n") > 1 and example:
            # An empty line ends the rows of a result.
            yield example
            example = None
        line += token.count("\n")
    if example:
        yield example
    if text.strip():
        yield Example(start, text.strip())


def examples(markdown: str) -> Iterator[Example]:
    """Find the statements in the SQL blocks of a file."""
    lines = markdown.split("\n")
    previous = ""
    block = None
    for number, line in enumerate(lines, 1):
        if block is None and line.strip() == "```sql":
            block = number + 1
            skipped = previous.startswith("<!-- not run: ")
        elif block and line.strip() == "```":
            if not skipped:
                yield from statements("\n".join(lines[block - 1 : number - 1]), block)
            block = None
        previous = line.strip()
    if block:
        message = f"line {block - 1}: the block does not end"
        raise ValueError(message)


def value(text: str) -> object:
    """Read what psql prints, so that key order and spaces do not matter."""
    if text in ("t", "f"):
        return text == "t"
    try:
        return json.loads(text, parse_float=Decimal, parse_int=Decimal)
    except ValueError:
        return text


def problem(example: Example, output: str) -> str | None:
    """Compare the output of a statement with what the page says."""
    failed = re.search(r"^(?:psql:.*?)?(?:ERROR|FATAL): +(.*)", output, re.MULTILINE)
    if example.error is not None:
        if failed and example.error in failed[1]:
            return None
        return f"should fail with: {example.error}\n    gives: {output}"
    if failed:
        return output
    if example.result is not None:
        if [value(row) for row in example.result] == [
            value(row) for row in output.split("\n")
        ]:
            return None
        return "\n    ".join(["should give:", *example.result, "gives:", output])
    if NEEDS_CLAIM.match(example.statement):
        return f"does not state its result: {output}"
    return None


def psql(database: str, sql: str) -> str:
    options = ["-XqAt", "-v", "VERBOSITY=terse", "-P", "null=NULL", "-d", database]
    done = subprocess.run(
        ["psql", *options],
        input=sql,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        check=False,
    )
    return done.stdout


def run(found: list[Example]) -> list[str]:
    """Run statements in a new database, and return the output of each."""
    sql = "SET client_min_messages = warning;\n"
    if not any(e.statement.startswith("CREATE EXTENSION") for e in found):
        sql += "CREATE EXTENSION jsonb_delta;\n"
    sql += "".join(f"{e.statement}\n;\n\\echo '{END}'\n" for e in found)
    psql("postgres", f"DROP DATABASE IF EXISTS {DATABASE};")
    created = psql("postgres", f"CREATE DATABASE {DATABASE} TEMPLATE template0;")
    if created:
        sys.exit(created)
    outputs = psql(DATABASE, sql).split(END + "\n")
    psql("postgres", f"DROP DATABASE {DATABASE};")
    if len(outputs) != len(found) + 1:
        sys.exit(f"psql stopped early: {outputs[-1]}")
    return [output.rstrip("\n") for output in outputs[:-1]]


def check(
    name: str, markdown: str, runner: Callable[[list[Example]], list[str]] = run
) -> int:
    """Report the wrong examples of a file, and return how many there are."""
    found = list(examples(markdown))
    if not found:
        return 0
    wrong = 0
    for example, output in zip(found, runner(found), strict=True):
        if message := problem(example, output):
            wrong += 1
            print(f"{name}:{example.line}: {example.statement}\n    {message}")
    print(
        f"{'FAILED' if wrong else 'OK'}: {name}: {len(found) - wrong} of {len(found)}"
    )
    return wrong


def main() -> int:
    if len(sys.argv) == 1:
        sys.exit(__doc__)
    wrong = sum(check(name, Path(name).read_text()) for name in sys.argv[1:])
    return int(wrong > 0)


if __name__ == "__main__":
    sys.exit(main())

# Development

## Set up

You need:

- Rust, from [rustup](https://rustup.rs). `rust-toolchain.toml` selects the version. The extension builds with
  Rust 1.99.1+.
- `clang`, `llvm` and `libclang` of the same major version, from which pgrx generates bindings to PostgreSQL's C headers.
  On Debian and Ubuntu: `apt install build-essential clang llvm libclang-dev`
- What PostgreSQL needs to be compiled. On Debian and Ubuntu:
  `apt install bison flex libreadline-dev zlib1g-dev libssl-dev libicu-dev pkg-config`

```bash
cargo install --locked just cargo-deny
just init    # installs cargo-pgrx 0.20.1, then compiles every supported PostgreSQL: this takes a while
```

## Work

The SQL tests and benchmarks need a running server:

```bash
cargo pgrx start pg19
export PGHOST=localhost PGPORT=28819    # 288 and the major version
```

```bash
just check                # formatting, Clippy, dependencies, API documentation
just test                 # Rust tests, SQL tests, upgrade
cargo pgrx run pg19       # psql, in a database with the extension
just --list               # everything else
```

[TESTING.md](../TESTING.md) describes the tests, and [architecture.md](architecture.md) the code.

## Add a function

1. Write it in `src/binary/`, and a simple second implementation of it in `src/reference.rs`.
2. Add it to the comparison with random documents in `src/sql_properties.rs`, to the rules in `src/argument_rules.rs`, and
   to the list in `src/contract.rs`.
3. Give it a section in the [API reference](api-reference.md), and an entry in the [changelog](../CHANGELOG.md).

Changing the SQL that is installed also needs a new version of the extension, with an upgrade script: see
[Cutting a release](../CONTRIBUTING.md#cutting-a-release).

## Write documentation

CI runs every `sql` block in the documentation and compares results with the page. After a statement, `-- Result:` gives
what it returns, and `-- ERROR:` a part of the message it fails with. The blocks of a page run in order, in one database.
[`scripts/check_doc_examples.py`](../scripts/check_doc_examples.py) describes this in full. To run it, with the extension
installed in the server that `psql` connects to:

```bash
scripts/check_doc_examples.py README.md docs/*.md
```

CI also checks the Markdown style, links between files, versions, and that every function has a section. A performance
figure must name the file in `benchmarks/` that it comes from.

# Testing

```bash
cargo install just
just init        # once: cargo-pgrx and the supported PostgreSQL versions
just test        # Rust tests, SQL tests with the examples of the documentation, upgrade
just check       # formatting, Clippy, dependencies, API documentation
```

`just test-rust`, `just test-sql` and `just test-upgrade` run one part. `test-sql` and `test-upgrade` use the server that
`psql` connects to; it must be the one that `cargo pgrx init` made for the version named at the top of the `justfile`.

## Rust tests

```bash
cargo pgrx test pg19                                      # all, on PostgreSQL 19
cargo pgrx test pg19 test_basic_merge                     # those with this in their name
cargo pgrx test pg15 --no-default-features                # on another version
```

`cargo pgrx test` starts a server built with assertions, installs the extension and runs each `#[pg_test]` in a
transaction. Plain `cargo test` fails with `undefined symbol: PG_exception_stack`, because the extension needs the
symbols of the server.

| File | Content |
|---|---|
| `src/argument_rules.rs`, `.txt` | What every function does with NULL, JSON of the wrong type and deep nesting |
| `src/contract.rs` | The SQL signature of every function |
| `src/sql_properties.rs` | Every function against `src/reference.rs` and native SQL, on random documents |
| `src/resource_limits.rs` | Limits, and cancelling a statement |
| `src/binary/tests.rs` | Merges against the native `||` |
| `src/lib.rs` and others | Examples and edge cases, next to the code |
| `tests/version_coherence.rs` | Versions agree in all files that name one |

A test that expects an error uses `#[pg_test(error = "the exact message")]`.

## SQL tests

`test/sql/*.sql` run with `ON_ERROR_STOP`, so a test must raise an exception to fail. A `SELECT` that returns `false` does
not fail:

```sql
DO $$
BEGIN
    ASSERT jsonb_merge_shallow('{"a": 1}', '{"b": 2}') = '{"a": 1, "b": 2}';
END $$;
```

`test/encoding_required.sql` runs in databases that do not use UTF-8, and `test/upgrade_path_test.sql` upgrades from
version to version. The examples in the documentation run too: see
[Write documentation](docs/development.md#write-documentation).

## Benchmarks

```bash
just bench          # medians against native SQL
just bench-suite    # every test/benchmark_*.sql
just bench-smoke    # every script runs clean, twice (what CI checks)
```

[docs/PERFORMANCE.md](docs/PERFORMANCE.md#benchmark-reproduction) explains the setup, which numbers may be published, and
the daily runs.

The tooling that runs and tracks benchmarks has its own tests, all run by the
benchmark CI job:

```bash
just bench-test     # no database: shellcheck, machine profile, Hetzner profile, notifier
just bench-db-test  # PostgreSQL with jsonb_delta: reference comparison, runner, daily driver
```

`test/bench/reference_test.sql` checks the comparison with the reference build on
samples with known answers (a consistent slowdown is flagged, noise is not). `test/bench/daily_test.sh` runs the daily driver end to
end against a fake `/proc` and `/sys`, with stand-in scenarios; it needs
`BENCH_PG_CONFIG` (default: `pg_config` on `PATH`) to name the server it
installed into.

## Fuzzing

**Location**: `fuzz/`

**Purpose**: Find crashes and wrong results on input nobody thought of. The targets compile the shipped
files that do not need PostgreSQL:

| Target | Covers |
|---|---|
| `path` | `src/path.rs`: parsing a path, setting a value at it |
| `changeset` | `src/changeset.rs` and what it uses: every operation, on generated documents |
| `number` | `src/number.rs`: comparing and adding decimals |

**Run**:

```bash
cargo install --locked cargo-fuzz --version 0.13.2
rustup toolchain install nightly-2026-12-01 --profile minimal
scripts/fuzz.sh              # every target, 60 seconds each
scripts/fuzz.sh 600 path     # one target, 10 minutes
```

The code in `src/binary/` runs only inside a server, so a test compares it with the reference
implementations on random documents instead. A failure names the case; more cases, or other ones:

```bash
JSONB_DELTA_CASES=5000 JSONB_DELTA_SEED=1000000 cargo pgrx test pg19 property_functions_match
```

CI runs both briefly, and `.github/workflows/nightly.yml` runs both for longer. The nightly log is public, so
it does not show what failed, only the command that does. GitHub disables that workflow after 60 days without
activity in the repository; `gh workflow enable nightly.yml` enables it again.

## Memory checks

The nightly workflow also runs the SQL tests in a server under [Valgrind](https://valgrind.org), which reports
reads of memory that is freed, not initialised or outside an allocation. A test passes despite such an error, so look
at the logs. PostgreSQL must be built for this, which `cargo pgrx init` does in a directory of its own:

```bash
export PGRX_HOME=~/.pgrx-valgrind && mkdir -p "$PGRX_HOME" target/valgrind
cargo pgrx init --pg19 download --valgrind
export CARGO_PROFILE_DEV_STRIP=debuginfo CARGO_PROFILE_TEST_STRIP=debuginfo
USE_VALGRIND=1 VALGRIND_OPTS="--log-file=$PWD/target/valgrind/%p" cargo pgrx test pg19
grep -r -A15 VALGRINDERROR-BEGIN target/valgrind
```

## In CI

[`ci.yml`](.github/workflows/ci.yml) runs on every pull request and every push to `main`:

| Workflow | Checks |
|---|---|
| `test.yml` | Rust and SQL tests on PostgreSQL 15–19, property and load tests, coverage of at least 92% |
| `lint.yml` | Formatting, Clippy, the oldest supported Rust, dependencies, documentation, scripts and workflows |
| `benchmark.yml` | The benchmarks run |
| `fuzz.yml` | A minute of fuzzing for each target |

`nightly.yml` and `weekly.yml` run what takes too long, or depends on something outside the repository.

If CI reports that the generated schema does not match, a function's SQL has changed. If that is intended, it needs a new
version: see [Cutting a release](CONTRIBUTING.md#cutting-a-release).

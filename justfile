# justfile - Task runner for jsonb_delta
# Install just: cargo install just
# Usage: just test, just check, just install

# Default PostgreSQL version for local testing
PG_VERSION := "19"

# Crate version — the single source of truth for the extension version
VERSION := `grep -m1 '^version' Cargo.toml | cut -d'"' -f2`

# Default: show available commands
default:
    @just --list

# Run all tests (Rust + SQL)
test: test-rust test-sql test-upgrade

# Run Rust unit tests via pgrx
test-rust:
    @echo "→ Running Rust unit tests..."
    cargo pgrx test pg{{PG_VERSION}}

# Run SQL integration tests
test-sql:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "→ Installing extension..."
    cargo pgrx install --release --pg-config "${PGRX_HOME:-$HOME/.pgrx}"/{{PG_VERSION}}.*/pgrx-install/bin/pg_config
    echo "→ Setting up test database..."
    dropdb test_jsonb_delta 2>/dev/null || true
    createdb test_jsonb_delta
    psql -d test_jsonb_delta -c "CREATE EXTENSION jsonb_delta;" >/dev/null
    echo "→ Running SQL tests..."
    for file in test/sql/*.sql; do
        echo "  → $(basename $file)..."
        psql -d test_jsonb_delta -v ON_ERROR_STOP=1 -f "$file" >/dev/null || exit 1
    done
    echo "→ Running smoke test..."
    psql -d test_jsonb_delta -v ON_ERROR_STOP=1 -f test/smoke_test_v0.1.0.sql >/dev/null || exit 1
    echo "→ Running the encoding test..."
    cp sql/jsonb_delta--*.sql "$("${PGRX_HOME:-$HOME/.pgrx}"/{{PG_VERSION}}.*/pgrx-install/bin/pg_config --sharedir)/extension/"
    dropdb test_jsonb_delta_latin1 2>/dev/null || true
    createdb --encoding=LATIN1 --locale=C --template=template0 test_jsonb_delta_latin1
    psql -d test_jsonb_delta_latin1 -v ON_ERROR_STOP=1 -f test/encoding_required.sql >/dev/null || exit 1
    echo "→ Running the examples in the documentation..."
    ./scripts/check_doc_examples.py README.md SECURITY.md TESTING.md docs/*.md docs/security/*.md
    echo "✅ All SQL tests passed"

# Test the packaged upgrade path (0.1.0 -> current)
test-upgrade:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "→ Installing extension..."
    cargo pgrx install --release --pg-config "${PGRX_HOME:-$HOME/.pgrx}"/{{PG_VERSION}}.*/pgrx-install/bin/pg_config
    SHAREDIR=$("${PGRX_HOME:-$HOME/.pgrx}"/{{PG_VERSION}}.*/pgrx-install/bin/pg_config --sharedir)
    echo "→ Copying versioned scripts to $SHAREDIR/extension..."
    cp sql/jsonb_delta--*.sql "$SHAREDIR/extension/"
    dropdb test_jsonb_delta_upgrade 2>/dev/null || true
    createdb test_jsonb_delta_upgrade
    psql -d test_jsonb_delta_upgrade -v ON_ERROR_STOP=1 -f test/upgrade_path_test.sql
    echo "✅ Upgrade path test passed"

# Quick development checks (no tests)
check:
    @echo "→ Checking formatting..."
    @cargo fmt --check
    @cargo fmt --check --manifest-path fuzz/Cargo.toml
    @echo "→ Running clippy..."
    @cargo clippy --all-targets -- -D warnings
    @echo "→ Checking dependencies and API documentation..."
    @cargo deny check
    @./scripts/check_api_docs.sh
    @echo "✅ All checks passed"

# Auto-fix formatting and clippy issues
fix:
    @echo "→ Fixing formatting..."
    @cargo fmt
    @cargo fmt --manifest-path fuzz/Cargo.toml
    @echo "→ Fixing clippy warnings..."
    @cargo clippy --fix --allow-dirty --allow-staged
    @echo "✅ Fixes applied"

# Build extension (debug mode)
build:
    @echo "→ Building extension (debug)..."
    @cargo build

# Build and install extension (release mode); pass a pg_config path to target a specific PostgreSQL
install pg_config="":
    #!/usr/bin/env bash
    set -euo pipefail
    echo "→ Installing extension (release)..."
    if [ -n "{{pg_config}}" ]; then
        cargo pgrx install --release --pg-config "{{pg_config}}"
    else
        cargo pgrx install --release
    fi

# Database the benchmark recipes use. They connect wherever psql does (PGHOST,
# PGPORT, ...), so `just install` must target that server's pg_config.
BENCH_DB := "jsonb_delta_bench"

# Create BENCH_DB if needed and (re)load the benchmark fixtures; safe to re-run
bench-setup:
    #!/usr/bin/env bash
    set -euo pipefail
    createdb {{BENCH_DB}} 2>/dev/null || true
    psql -v ON_ERROR_STOP=1 -q -d {{BENCH_DB}} -c 'CREATE EXTENSION IF NOT EXISTS jsonb_delta;'
    psql -v ON_ERROR_STOP=1 -q -d {{BENCH_DB}} -f test/fixtures/setup_benchmark_env.sql

# Harness A/B scenarios: self-test, then median/p95 per scenario with verified outputs
bench:
    #!/usr/bin/env bash
    set -euo pipefail
    createdb {{BENCH_DB}} 2>/dev/null || true
    ./scripts/bench_run.sh --db {{BENCH_DB}}

# Run every test/benchmark_*.sql script against the fixtures
bench-suite: bench-setup
    #!/usr/bin/env bash
    set -euo pipefail
    for file in test/benchmark_*.sql; do
        echo "→ $(basename "$file")"
        psql -v ON_ERROR_STOP=1 -d {{BENCH_DB}} -f "$file"
    done
    echo "✅ Benchmark suite complete"

# Lint and test the benchmark tooling that needs no database
bench-test:
    shellcheck scripts/bench_*.sh scripts/provision_bench_vps.sh scripts/systemd/*.sh test/bench/*.sh
    ./test/bench/profile_test.sh
    ./test/bench/provision_profile_test.sh
    ./test/bench/notify_test.sh

# Test the benchmark tooling against PostgreSQL (needs jsonb_delta installed)
bench-db-test:
    psql -X -v ON_ERROR_STOP=1 -q -d postgres -f test/bench/reference_test.sql
    ./test/bench/run_test.sh
    BENCH_PG_CONFIG="${BENCH_PG_CONFIG:-$(command -v pg_config)}" ./test/bench/daily_test.sh

# Check every benchmark script runs clean, twice (exit status only, no timing)
bench-smoke:
    @./test/benchmark_smoke.sh

# Clean build artifacts
clean:
    @echo "→ Cleaning build artifacts..."
    @cargo clean
    @echo "✅ Clean complete"

# Generate SQL schema
schema:
    @echo "→ Generating SQL schema for v{{VERSION}}..."
    @cargo pgrx schema > sql/jsonb_delta--{{VERSION}}.sql
    @echo "✅ Schema generated"

# Full CI-like check (what GitHub Actions runs)
ci: check build test
    @echo "✅ All CI checks passed"

# Development loop (fast feedback)
dev: fix build
    @echo "✅ Development loop complete"

# Initialize pgrx for first-time setup
init:
    @echo "→ Initializing pgrx..."
    @cargo install cargo-pgrx --locked --version "$(scripts/pgrx_version.sh)"
    @cargo pgrx init
    @echo "✅ pgrx initialized"

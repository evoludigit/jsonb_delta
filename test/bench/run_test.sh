#!/usr/bin/env bash
# Tests for scripts/bench_run.sh, the one way every benchmark run (just bench, the
# Hetzner host, the daily in-house box) executes the harness scenarios.
#
# The scenarios here are tiny stand-ins with known outcomes (arms that agree, arms
# that disagree), so each run takes a second and the expected result is exact.
# Needs a PostgreSQL with jsonb_delta installed, reached the way psql is (PGHOST,
# PGPORT, ...); creates and drops its own database.
#
# Usage: test/bench/run_test.sh    (exit status is the result)

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
RUN="$REPO_ROOT/scripts/bench_run.sh"
DB="jsonb_delta_bench_run_test"
WORK="$(mktemp -d)"
cleanup() { dropdb --if-exists "$DB" >/dev/null 2>&1; rm -rf "$WORK"; }
trap cleanup EXIT

failures=0
ok()   { printf '  ok    %s\n' "$1"; }
fail() { failures=$((failures + 1)); printf '  FAIL  %s\n' "$1"; [[ -n "${2:-}" ]] && printf '%s\n' "$2" | sed 's/^/        /'; }
check() {
    local name="$1"; shift
    if "$@"; then ok "$name"; else fail "$name"; fi
}

expected_header="scenario,description,n_trials,native_median_ms,native_p95_ms,delta_median_ms,delta_p95_ms,speedup,outputs_match,native_trials_ms,delta_trials_ms"

mkdir -p "$WORK/agree" "$WORK/disagree" "$WORK/empty"
cat > "$WORK/agree/scenarios_stub.sql" <<'EOF'
SELECT bench.define(name => 'stub_agree', native_sql => $$SELECT '{"a":1}'::jsonb$$,
                    delta_sql => $$SELECT jsonb_merge_shallow('{}'::jsonb, '{"a":1}'::jsonb)$$,
                    verify_sql => '');
SELECT bench.define(name => 'stub_agree_too', native_sql => 'SELECT 1', delta_sql => 'SELECT 1',
                    verify_sql => '');
EOF
cat > "$WORK/disagree/scenarios_stub.sql" <<'EOF'
SELECT bench.define(name => 'stub_agree', native_sql => 'SELECT 1', delta_sql => 'SELECT 1',
                    verify_sql => '');
SELECT bench.define(name => 'stub_disagree', native_sql => 'SELECT 1', delta_sql => 'SELECT 2',
                    verify_sql => '');
EOF
printf 'SELECT 1/0;\n' > "$WORK/failing_harness_test.sql"

# run_bench OUT_PREFIX ARGS...: run bench_run.sh, keep stdout+stderr and the status.
run_bench() {
    local out="$1"; shift
    "$RUN" --db "$DB" --csv "$out.csv" --report "$out.txt" "$@" >"$out.log" 2>&1
    echo $? > "$out.status"
}
status_of() { cat "$1.status"; }

echo "bench_run.sh"
dropdb --if-exists "$DB" >/dev/null 2>&1
createdb "$DB" || { echo "cannot create database $DB" >&2; exit 1; }

# --- a clean run --------------------------------------------------------------
run_bench "$WORK/ok" --scenarios "$WORK/agree/scenarios_*.sql"
check "a run whose arms agree exits 0" test "$(status_of "$WORK/ok")" = 0
[[ "$(status_of "$WORK/ok")" == 0 ]] || sed 's/^/        /' "$WORK/ok.log"
check "the CSV has the published column list" \
    test "$(head -n1 "$WORK/ok.csv" 2>/dev/null)" = "$expected_header"
check "the CSV has one row per scenario" \
    test "$(tail -n +2 "$WORK/ok.csv" 2>/dev/null | wc -l)" = 2
check "the calibration controls are not in the CSV" \
    bash -c "! grep -q '^control_' '$WORK/ok.csv'"
check "the CSV keeps the raw trials" \
    bash -c "grep -q '^stub_agree,.*,\"{[0-9.e,-]*}\",\"{[0-9.e,-]*}\"$' '$WORK/ok.csv'"
check "the report lists each scenario with a verdict" \
    bash -c "grep -q 'stub_agree ' '$WORK/ok.txt' && grep -q 'stub_agree_too' '$WORK/ok.txt'"

# --- re-runnable on the same database -----------------------------------------
run_bench "$WORK/again" --scenarios "$WORK/agree/scenarios_*.sql"
check "a second run on the same database exits 0" test "$(status_of "$WORK/again")" = 0
check "a second run reports only its own results" \
    test "$(tail -n +2 "$WORK/again.csv" 2>/dev/null | wc -l)" = 2

# --- arms that disagree -------------------------------------------------------
run_bench "$WORK/bad" --scenarios "$WORK/disagree/scenarios_*.sql"
check "a run with disagreeing arms exits 3" test "$(status_of "$WORK/bad")" = 3
check "it still writes the CSV, mismatch included" \
    bash -c "grep -q '^stub_disagree,.*,f,' '$WORK/bad.csv'"
check "it names the unverified scenario" grep -q 'stub_disagree' "$WORK/bad.log"

# --- the instrument fails its calibration ---------------------------------------
BENCH_HARNESS_TEST="$WORK/failing_harness_test.sql" \
    run_bench "$WORK/uncal" --scenarios "$WORK/agree/scenarios_*.sql"
check "a failing harness self-test exits 3" test "$(status_of "$WORK/uncal")" = 3
check "a failing harness self-test writes no CSV" test ! -e "$WORK/uncal.csv"
check "it says the self-test failed" grep -qi 'self-test' "$WORK/uncal.log"

# --- setup errors -------------------------------------------------------------
run_bench "$WORK/none" --scenarios "$WORK/empty/scenarios_*.sql"
check "no scenario file at all exits 4" test "$(status_of "$WORK/none")" = 4

"$RUN" --db "${DB}_does_not_exist" --csv "$WORK/nodb.csv" >"$WORK/nodb.log" 2>&1
check "an unreachable database exits 4" test "$?" = 4

"$RUN" --db "$DB" --csv "$WORK/it's.csv" >/dev/null 2>&1
check "a CSV path with a quote exits 4" test "$?" = 4

"$RUN" --bogus >/dev/null 2>&1
check "an unknown argument exits 4" test "$?" = 4

# --- the default scenario set is the repository's -----------------------------
check "by default it loads every test/bench/scenarios_*.sql" \
    bash -c "'$RUN' --list-scenarios | diff -q - <(cd '$REPO_ROOT' && ls test/bench/scenarios_*.sql)"

echo
if [[ $failures -eq 0 ]]; then echo "bench_run.sh: all checks passed"
else echo "bench_run.sh: $failures check(s) FAILED"; exit 1; fi

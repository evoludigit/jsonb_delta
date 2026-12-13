#!/usr/bin/env bash
#
# bench_run.sh — run the benchmark harness scenarios once and export the results.
#
# The single definition of a benchmark run, shared by `just bench`, the Hetzner
# host (provision_bench_vps.sh) and the daily in-house box (bench_daily.sh), so
# they cannot drift apart:
#
#   1. create the extension and load the fixtures
#   2. run the harness self-test (no number counts if the instrument fails it)
#   3. load the harness and every scenario file, run them all
#   4. print bench.report, and optionally write it and the CSV to files
#
# It connects wherever psql does (PGHOST, PGPORT, PGUSER, ...), to --db.
#
#   scripts/bench_run.sh --db jsonb_delta_bench [--csv FILE] [--report FILE]
#   scripts/bench_run.sh --list-scenarios
#
# Exit status:
#   0  every scenario ran and its arms agreed
#   3  the harness self-test failed (no CSV is written), or some scenario's arms
#      disagreed (the CSV is written, and the scenarios are named)
#   4  setup error: bad argument, no database, extension or fixtures failed,
#      no scenario file

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# The columns of a published or recorded run, in order. bench_drift.history and
# the CSV files in benchmarks/ use the same list.
CSV_COLUMNS="scenario, description, n_trials, native_median_ms, native_p95_ms, \
delta_median_ms, delta_p95_ms, speedup, outputs_match, native_trials_ms, delta_trials_ms"

HARNESS_TEST="${BENCH_HARNESS_TEST:-test/bench/harness_test.sql}"

log()  { printf '→ %s\n' "$*" >&2; }
fail() { local code="$1"; shift; printf 'bench_run: %s\n' "$*" >&2; exit "$code"; }

usage="usage: $0 --db DB [--csv FILE] [--report FILE] [--scenarios GLOB] | --list-scenarios"

db=""
csv=""
report=""
scenario_glob="test/bench/scenarios_*.sql"
list_only=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --db|--csv|--report|--scenarios)
            [[ $# -ge 2 ]] || fail 4 "$1 needs a value"
            case "$1" in
                --db)        db="$2" ;;
                --csv)       csv="$(realpath -m -- "$2")" ;;
                --report)    report="$(realpath -m -- "$2")" ;;
                --scenarios) scenario_glob="$2" ;;
            esac
            shift 2 ;;
        --list-scenarios) list_only=1; shift ;;
        *) fail 4 "unknown argument: $1"$'\n'"$usage" ;;
    esac
done

# Fixtures and the harness self-test include files by repository-relative path.
cd "$REPO_ROOT"

mapfile -t scenario_files < <(compgen -G "$scenario_glob" | sort)
[[ ${#scenario_files[@]} -gt 0 ]] || fail 4 "no scenario file matches '$scenario_glob'"

if [[ $list_only -eq 1 ]]; then
    printf '%s\n' "${scenario_files[@]}"
    exit 0
fi

[[ -n "$db" ]] || fail 4 "--db is required"$'\n'"$usage"
# The CSV path is spliced into a \copy command: refuse what would break out of it.
[[ "$csv" != *"'"* ]] || fail 4 "--csv path must not contain a single quote: $csv"

# Warnings and errors only: the harness's NOTICEs (schema drops, per-scenario
# progress) would bury the report.
psql_db() {
    PGOPTIONS="${PGOPTIONS:-} -c client_min_messages=warning" \
        psql -X -q -v ON_ERROR_STOP=1 -d "$db" "$@"
}

psql_db -c 'SELECT 1' >/dev/null || fail 4 "cannot connect to database '$db'"

log "Loading the extension and fixtures into '$db'"
psql_db -c 'CREATE EXTENSION IF NOT EXISTS jsonb_delta;' \
    || fail 4 "CREATE EXTENSION jsonb_delta failed (is it installed for this server?)"
psql_db -f test/fixtures/setup_benchmark_env.sql >/dev/null 2>&1 \
    || fail 4 "loading test/fixtures/setup_benchmark_env.sql failed"

log "Calibrating the harness"
if ! self_test_log="$(psql_db -f "$HARNESS_TEST" 2>&1)"; then
    printf '%s\n' "$self_test_log" | grep -E '^(psql:|ERROR)' | tail -5 >&2 || true
    fail 3 "harness self-test failed: the instrument is not trustworthy, so nothing was measured"
fi

# harness.sql recreates the bench schema, so the calibration controls and any
# earlier results are gone and the run reports only its own scenarios.
log "Running ${#scenario_files[@]} scenario file(s)"
load_args=(-f test/bench/harness.sql)
for f in "${scenario_files[@]}"; do load_args+=(-f "$f"); done
psql_db "${load_args[@]}" >/dev/null || fail 4 "loading the harness or a scenario file failed"
psql_db -c 'SELECT count(*) FROM bench.run_all();' >/dev/null 2>&1 \
    || fail 4 "bench.run_all() failed"

if [[ -n "$report" ]]; then
    psql_db -c 'SELECT * FROM bench.report;' | tee "$report"
else
    psql_db -c 'SELECT * FROM bench.report;'
fi

if [[ -n "$csv" ]]; then
    psql_db -c "\\copy (SELECT $CSV_COLUMNS FROM bench.result ORDER BY scenario) TO '$csv' WITH (FORMAT csv, HEADER)" \
        || fail 4 "writing $csv failed"
    log "Results written to $csv"
fi

unverified="$(psql_db -At -c "SELECT string_agg(scenario, ', ' ORDER BY scenario) FROM bench.result WHERE NOT outputs_match;")"
if [[ -n "$unverified" ]]; then
    fail 3 "UNVERIFIED: the arms disagree in: $unverified"
fi

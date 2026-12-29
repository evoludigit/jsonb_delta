#!/usr/bin/env bash
#
# bench_daily.sh — the daily in-house benchmark run.
#
# Measures one commit on this machine, compares it with a reference build of the
# commit named in test/bench/reference_commit, and appends the results to a
# history. The numbers are internal: never compared with the published figures
# (see docs/PERFORMANCE.md).
#
#   scripts/bench_daily.sh --history DIR --pg-config PATH [--commit REV]
#                          [--push] [--notify CMD]
#
# One run:
#   1. take a lock, resolve --commit (default origin/main, after a fetch)
#   2. capture the machine profile; stop if today's run of this commit on this
#      profile is already recorded (so the timer can fire several times a night)
#   3. refuse unless the box is quiet: load, CPU governor, busy CI
#   4. build the reference (once per machine profile and compiler) and the commit
#      in release mode, then wait for the load of the builds to settle
#   5. start a throwaway cluster on a private socket with nothing preloaded
#      (pg_tviews' utility hook would distort the timings) and check that, and
#      that the server was built without assertions (cargo pgrx init builds its
#      PostgreSQLs with --enable-cassert, which distorts them just as much)
#   6. run the commit's scripts/bench_run.sh, then compare the two builds with
#      test/bench/reference.sql over several server starts, while watching the
#      box: if it gets busy at any point, the results are discarded
#   7. append the results to DIR/history.csv and DIR/reference.csv, keyed by date,
#      commit and profile id; write DIR/runs/<date>-<commit>-<profile>.txt;
#      commit DIR if it is a git checkout
#   8. with --push, push DIR's branch to its origin (a push left behind by a
#      failure is retried by the next invocation)
#
# With --notify CMD, every run that measured something (or failed trying) ends
# with `CMD <exit status> <one-line summary>`. Refusals (exit 2) and runs already
# recorded notify nobody: paired with a heartbeat monitor, a night on which the
# box never got quiet shows up as a missing heartbeat, not as eight alerts.
#
# Exit status:
#   0  recorded, no regression, or already recorded today
#   1  recorded, and some scenario is slower than with the reference build
#   2  refused: the box was not quiet (or got busy during the run), or another
#      run holds the lock; nothing recorded
#   3  the harness self-test failed (nothing recorded), or some scenario's arms
#      disagreed (recorded)
#   4  setup error: arguments, commit, build, cluster; or recorded, but the
#      push failed
#
# Settings (environment):
#   BENCH_MAX_LOAD        highest 1-minute load average to start at (0.5)
#   BENCH_SETTLE_SECONDS  how long to wait after the build for the load to drop (900)
#   BENCH_BUSY_PROM       node-exporter textfile with per-runner busy gauges
#   BENCH_BUSY_METRIC     the gauge's name in that file (ci_runner_busy)
#   BENCH_BUSY_PATTERN    process pattern that means a CI job is running
#                         (Runner.Worker; empty to disable)
#   BENCH_SAMPLE_SECONDS  how often the box is checked during the run (5)
#   BENCH_STARTS          server starts to compare the builds over (7, at least 3)
#   PGRX_HOME             where cargo-pgrx keeps its state, for the build
# For tests:
#   BENCH_SKIP_BUILD=1    measure the extension already installed, from this checkout,
#                         against BENCH_REFERENCE_SQL
#   BENCH_REFERENCE_SQL   script that creates the reference build's functions
#   BENCH_SCENARIOS       scenario glob passed to bench_run.sh
#   BENCH_SYSROOT         prefix for /proc and /sys reads
#   BENCH_POSTGRESQL_CONF_EXTRA  appended to the cluster's postgresql.conf
#   BENCH_ALLOW_ASSERTS=1 measure even on a server built with assertions

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SYSROOT="${BENCH_SYSROOT:-}"
MAX_LOAD="${BENCH_MAX_LOAD:-0.5}"
SETTLE_SECONDS="${BENCH_SETTLE_SECONDS:-900}"
BUSY_PROM="${BENCH_BUSY_PROM:-}"
BUSY_METRIC="${BENCH_BUSY_METRIC:-ci_runner_busy}"
BUSY_PATTERN="${BENCH_BUSY_PATTERN-Runner.Worker}"
SAMPLE_SECONDS="${BENCH_SAMPLE_SECONDS:-5}"
STARTS="${BENCH_STARTS:-7}"

EXIT_REGRESSION=1
EXIT_REFUSED=2
EXIT_UNVERIFIED=3
EXIT_SETUP=4

log()  { printf '%s → %s\n' "$(date -u +%H:%M:%S)" "$*" >&2; }
# outcome is the one-line summary handed to the notifier.
outcome=""
quit() {
    local code="$1"; shift
    outcome="$(head -n1 <<<"$*")"
    printf 'bench_daily: %s\n' "$*" >&2
    exit "$code"
}
bullets() { sed 's/^/  - /'; }

usage="usage: $0 --history DIR --pg-config PATH [--commit REV] [--work DIR] [--no-fetch] [--push] [--notify CMD]"

history=""
pg_config="${BENCH_PG_CONFIG:-}"
commit="origin/main"
work="${XDG_CACHE_HOME:-$HOME/.cache}/jsonb_delta-bench"
fetch=1
push=0
notify_cmd=""
while [[ $# -gt 0 ]]; do
    case "$1" in
        --history|--pg-config|--commit|--work|--notify)
            [[ $# -ge 2 ]] || quit $EXIT_SETUP "$1 needs a value"
            case "$1" in
                --history)   history="$(realpath -m -- "$2")" ;;
                --pg-config) pg_config="$2" ;;
                --commit)    commit="$2" ;;
                --work)      work="$(realpath -m -- "$2")" ;;
                --notify)    notify_cmd="$2" ;;
            esac
            shift 2 ;;
        --no-fetch) fetch=0; shift ;;
        --push)     push=1; shift ;;
        *) quit $EXIT_SETUP "unknown argument: $1"$'\n'"$usage" ;;
    esac
done
[[ "$STARTS" =~ ^[0-9]+$ && "$STARTS" -ge 3 ]] || quit $EXIT_SETUP "BENCH_STARTS must be a number, at least 3"
[[ -n "$history" ]] || quit $EXIT_SETUP "--history is required"$'\n'"$usage"
[[ -n "$pg_config" && -x "$pg_config" ]] || quit $EXIT_SETUP "--pg-config must name an executable pg_config"
# Both paths end up inside single-quoted strings (postgresql.conf, \copy).
for path in "$history" "$work"; do
    [[ "$path" != *"'"* ]] || quit $EXIT_SETUP "paths must not contain a single quote: $path"
done

src="$work/src"
pgdata="$work/pgdata"
sampler=""
sha=""
notify=1

cleanup() {
    if [[ -n "$sampler" ]]; then kill "$sampler" 2>/dev/null || true; fi
    if [[ -f "$pgdata/postmaster.pid" ]]; then
        "$("$pg_config" --bindir)/pg_ctl" -D "$pgdata" -m fast -w stop >/dev/null 2>&1 || true
    fi
    rm -rf "$pgdata"
    if [[ -z "${BENCH_SKIP_BUILD:-}" && -d "$src" ]]; then
        git -C "$REPO_ROOT" worktree remove --force "$src" >/dev/null 2>&1 || true
    fi
}

on_exit() {
    local status=$?
    cleanup
    if [[ -n "$notify_cmd" && $notify -eq 1 && $status -ne $EXIT_REFUSED ]]; then
        "$notify_cmd" "$status" "${sha:+${sha:0:12}: }${outcome:-exit $status}" \
            || printf 'bench_daily: the notifier %s failed\n' "$notify_cmd" >&2
    fi
}

mkdir -p "$work" "$history"
# Whatever can outlive this run (the server, the watcher's last sleep, a compiler
# daemon) must not inherit the lock: those commands get 9>&-.
exec 9>"$work/lock"
flock -n 9 || quit $EXIT_REFUSED "another run holds $work/lock"
trap on_exit EXIT

is_git_checkout() { git -C "$history" rev-parse --is-inside-work-tree >/dev/null 2>&1; }

# Push the history branch; prints nothing and succeeds when there is nothing to do.
push_history() {
    [[ $push -eq 1 ]] || return 0
    is_git_checkout || { log "--push: $history is not a git checkout"; return 1; }
    git -C "$history" push -q origin HEAD
}

# ---------------------------------------------------------------------------
# Is the box quiet? Prints the reasons it is not, nothing if it is.
# During the run the load check is skipped: the run itself keeps a core busy.
# ---------------------------------------------------------------------------
quiet_reasons() {
    local mode="$1" f

    if [[ "$mode" == before ]]; then
        local load
        load="$(cut -d' ' -f1 "$SYSROOT/proc/loadavg")"
        if awk -v l="$load" -v m="$MAX_LOAD" 'BEGIN { exit !(l > m) }'; then
            echo "1-minute load average $load is above $MAX_LOAD"
        fi
    fi

    for f in "$SYSROOT"/sys/devices/system/cpu/cpu[0-9]*/cpufreq/scaling_governor; do
        [[ -r "$f" ]] || continue
        local gov
        gov="$(<"$f")"
        if [[ "$gov" != performance ]]; then
            echo "CPU governor is '$gov' on $(basename "$(dirname "$(dirname "$f")")"), not 'performance'"
            break
        fi
    done

    if [[ -n "$BUSY_PROM" ]]; then
        if [[ ! -r "$BUSY_PROM" ]]; then
            echo "cannot read $BUSY_PROM to tell whether CI is busy"
        else
            local busy
            busy="$(awk -v m="$BUSY_METRIC" '
                index($0, m "{") == 1 && $NF + 0 != 0 {
                    label = $0; sub(/^[^{]*\{/, "", label); sub(/\}.*/, "", label); print label
                }' "$BUSY_PROM" | paste -sd' ' -)"
            [[ -z "$busy" ]] || echo "CI is busy: $busy"
        fi
    fi

    if [[ -n "$BUSY_PATTERN" ]] && pgrep -f -- "$BUSY_PATTERN" >/dev/null; then
        echo "a CI job is running (a process matches '$BUSY_PATTERN')"
    fi
}

# wait_until_quiet SECONDS: return once the box is quiet, or refuse after SECONDS.
wait_until_quiet() {
    local deadline=$((SECONDS + $1)) reasons
    while :; do
        reasons="$(quiet_reasons before)"
        [[ -n "$reasons" ]] || return 0
        if (( SECONDS >= deadline )); then
            quit $EXIT_REFUSED "the box is not quiet, not measuring:"$'\n'"$(bullets <<<"$reasons")"
        fi
        sleep 10
    done
}

# ---------------------------------------------------------------------------
# Commit and machine profile
# ---------------------------------------------------------------------------
if [[ $fetch -eq 1 ]]; then
    git -C "$REPO_ROOT" fetch -q origin || quit $EXIT_SETUP "git fetch failed"
fi
sha="$(git -C "$REPO_ROOT" rev-parse -q --verify "$commit^{commit}")" \
    || quit $EXIT_SETUP "'$commit' does not name a commit"
reference_sha="$(git -C "$REPO_ROOT" rev-parse -q --verify "$(<"$REPO_ROOT/test/bench/reference_commit")^{commit}")" \
    || quit $EXIT_SETUP "test/bench/reference_commit does not name a commit"

profile="$(BENCH_SYSROOT="$SYSROOT" "$REPO_ROOT/scripts/bench_profile.sh" --pg-config "$pg_config")" \
    || quit $EXIT_SETUP "could not capture the machine profile"
profile_id="$(sed -n 's/^profile_id: //p' <<<"$profile")"
pg_version="$(sed -n 's/^pg_version: //p' <<<"$profile")"
pg_major="$(sed -n 's/^PostgreSQL \([0-9]*\).*/\1/p' <<<"$pg_version")"
[[ -n "$profile_id" && -n "$pg_major" ]] || quit $EXIT_SETUP "unexpected machine profile:"$'\n'"$profile"

today="$(date -u +%F)"
history_csv="$history/history.csv"
if [[ -f "$history_csv" ]] && awk -F, -v d="$today" -v c="$sha" -v p="$profile_id" \
        '$1 == d && $3 == c && $4 == p { found = 1 } END { exit !found }' "$history_csv"; then
    log "today's run of ${sha:0:12} on profile $profile_id is already recorded"
    notify=0
    push_history || quit $EXIT_SETUP "pushing $history failed"
    exit 0
fi

log "measuring ${sha:0:12} on profile $profile_id ($pg_version)"
wait_until_quiet 0

# ---------------------------------------------------------------------------
# Build
# ---------------------------------------------------------------------------
# build_and_install SHA: both builds go through here, in the same directories, so
# that they differ only by their source. A target directory outside the checkout
# survives from night to night, so only what changed is rebuilt.
build_and_install() {
    git -C "$REPO_ROOT" worktree remove --force "$src" >/dev/null 2>&1 || true
    git -C "$REPO_ROOT" worktree prune
    git -C "$REPO_ROOT" worktree add -q --detach "$src" "$1" \
        || quit $EXIT_SETUP "could not check out ${1:0:12}"
    log "building ${1:0:12} in release mode (pg$pg_major)"
    (cd "$src" && CARGO_TARGET_DIR="$work/target" cargo pgrx install --release \
        --pg-config "$pg_config" --no-default-features --features "pg$pg_major") \
        > "$work/build.log" 2>&1 9>&- \
        || quit $EXIT_SETUP "building ${1:0:12} failed; see $work/build.log"
}

# Keep a copy of the installed build in directory $1, with a script that creates
# its functions from that copy.
keep_reference() {
    local extension version
    extension="$("$pg_config" --sharedir)/extension"
    version="$(sed -n "s/^default_version *= *'\(.*\)'.*/\1/p" "$extension/jsonb_delta.control")"
    rm -rf "$1.new"
    mkdir -p "$1.new"
    cp "$("$pg_config" --pkglibdir)/jsonb_delta.so" "$1.new/jsonb_delta.so"
    sed "s#'MODULE_PATHNAME'#'$1/jsonb_delta.so'#" "$extension/jsonb_delta--$version.sql" > "$1.new/reference.sql"
    rm -rf "$1"
    mv "$1.new" "$1"
}

if [[ -n "${BENCH_SKIP_BUILD:-}" ]]; then
    src="$REPO_ROOT"
    reference_sql="${BENCH_REFERENCE_SQL:?BENCH_SKIP_BUILD needs BENCH_REFERENCE_SQL}"
    log "BENCH_SKIP_BUILD: measuring the installed extension with this checkout's scripts"
else
    # A build is only comparable with one from the same compiler and server.
    rustc_id="$(cd "$REPO_ROOT" && rustc -vV | sha256sum | cut -c1-12)"
    reference="$work/reference/${reference_sha:0:12}-$profile_id-$rustc_id"
    if [[ ! -s "$reference/reference.sql" ]]; then
        build_and_install "$reference_sha"
        keep_reference "$reference" || quit $EXIT_SETUP "could not keep the reference build"
    fi
    reference_sql="$reference/reference.sql"

    build_and_install "$sha"
    [[ -x "$src/scripts/bench_run.sh" ]] \
        || quit $EXIT_SETUP "${sha:0:12} predates scripts/bench_run.sh: nothing to run"

    log "waiting for the builds' load to settle"
    wait_until_quiet "$SETTLE_SECONDS"
fi

# ---------------------------------------------------------------------------
# A throwaway cluster: private socket, no TCP, nothing preloaded
# ---------------------------------------------------------------------------
pgbin="$("$pg_config" --bindir)"
sock="$work/sock"
rm -rf "$pgdata"
mkdir -p "$sock"
"$pgbin/initdb" -D "$pgdata" -U bench -A trust -E UTF8 --locale=C --no-instructions \
    > "$work/initdb.log" 2>&1 || quit $EXIT_SETUP "initdb failed; see $work/initdb.log"
cat >> "$pgdata/postgresql.conf" <<EOF

# bench_daily.sh
listen_addresses = ''
unix_socket_directories = '$sock'
port = 5432
shared_preload_libraries = ''
${BENCH_POSTGRESQL_CONF_EXTRA:-}
EOF
"$pgbin/pg_ctl" -D "$pgdata" -l "$work/postgres.log" -w start >/dev/null 9>&- \
    || quit $EXIT_SETUP "the cluster did not start; see $work/postgres.log"

export PGHOST="$sock" PGPORT=5432 PGUSER=bench PGDATABASE=bench
export PGOPTIONS="-c client_min_messages=warning"
"$pgbin/createdb" bench || quit $EXIT_SETUP "createdb failed"
psql_bench() { psql -X -q -v ON_ERROR_STOP=1 "$@"; }

preloaded="$(psql_bench -At -c 'SHOW shared_preload_libraries')"
[[ -z "$preloaded" ]] || quit $EXIT_SETUP \
    "refusing to measure: shared_preload_libraries is '$preloaded' (a preloaded hook, pg_tviews above all, distorts the timings)"

if [[ "$(psql_bench -At -c 'SHOW debug_assertions')" == on ]]; then
    [[ "${BENCH_ALLOW_ASSERTS:-0}" == 1 ]] || quit $EXIT_SETUP \
        "refusing to measure: this PostgreSQL was built with assertions (debug_assertions = on, as cargo pgrx init builds them), which distorts the timings; point --pg-config at a release build"
    log "measuring on a server built with assertions (BENCH_ALLOW_ASSERTS=1)"
fi

# ---------------------------------------------------------------------------
# Run, watched
# ---------------------------------------------------------------------------
busy_flag="$work/busy"
rm -f "$busy_flag" "$work/run.csv" "$work/run.txt" "$work/compare.log"
(
    while :; do
        reasons="$(quiet_reasons during)"
        if [[ -n "$reasons" ]]; then printf '%s\n' "$reasons" > "$busy_flag"; exit 0; fi
        sleep "$SAMPLE_SECONDS"
    done
) 9>&- &
sampler=$!

run_at="$(date -u +%FT%TZ)"
log "running the benchmark scenarios"
run_status=0
run_args=(--db bench --csv "$work/run.csv" --report "$work/run.txt")
[[ -n "${BENCH_SCENARIOS:-}" ]] && run_args+=(--scenarios "$BENCH_SCENARIOS")
"$src/scripts/bench_run.sh" "${run_args[@]}" > "$work/run.log" 2>&1 || run_status=$?

# The memory layout of a server is drawn when it starts and shared by all of its
# sessions, so one start is one sample.
compare_builds() {
    local start
    { echo "CREATE SCHEMA bench_reference; SET search_path = bench_reference;"
      cat "$reference_sql"; } | psql_bench || return 1
    psql_bench -f "$REPO_ROOT/test/bench/reference.sql" || return 1
    for ((start = 1; start <= STARTS; start++)); do
        "$pgbin/pg_ctl" -D "$pgdata" -l "$work/postgres.log" -m fast -w restart 9>&- || return 1
        psql_bench -c "SELECT bench.sample_reference($start)" || return 1
    done
}
compare_status=0
if [[ -s "$work/run.csv" ]]; then
    log "comparing with ${reference_sha:0:12} over $STARTS server starts"
    compare_builds > "$work/compare.log" 2>&1 || compare_status=$?
fi

kill "$sampler" 2>/dev/null || true
wait "$sampler" 2>/dev/null || true
sampler=""

if [[ -s "$busy_flag" ]]; then
    quit $EXIT_REFUSED "the box got busy during the run, results discarded:"$'\n'"$(bullets <"$busy_flag")"
fi
if [[ ! -s "$work/run.csv" ]]; then
    tail -5 "$work/run.log" >&2
    if [[ $run_status -eq $EXIT_UNVERIFIED ]]; then
        quit $EXIT_UNVERIFIED "the harness self-test failed: nothing was measured"
    fi
    quit $EXIT_SETUP "the benchmark run failed (exit $run_status); see $work/run.log"
fi

[[ $compare_status -eq 0 ]] \
    || quit $EXIT_SETUP "the comparison with ${reference_sha:0:12} failed; see $work/compare.log"

# ---------------------------------------------------------------------------
# Record
# ---------------------------------------------------------------------------
columns="$(head -n1 "$work/run.csv")"
# The header comes from the commit under test and is spliced into SQL below.
[[ "$columns" =~ ^[a-z0-9_]+(,[a-z0-9_]+)*$ ]] || quit $EXIT_SETUP "unexpected CSV header from bench_run.sh: $columns"
keys="run_date,run_at,commit,profile_id,pg_version"
mkdir -p "$history/profiles" "$history/runs"
[[ -f "$history_csv" ]] || printf '%s,%s\n' "$keys" "$columns" > "$history_csv"
[[ -f "$history/README.md" ]] || cat > "$history/README.md" <<'EOF'
# jsonb_delta daily benchmark history

Written by `scripts/bench_daily.sh` on the in-house benchmark box, one run per
night. These numbers are **internal**: they exist to catch regressions by
comparing a run with earlier runs on the same machine profile. They are never
compared with, or published alongside, the figures in `benchmarks/` on `main`,
which come from a machine anyone can rent (see `docs/PERFORMANCE.md`).

- `history.csv`: one row per scenario per run, keyed by run date, run time,
  commit, machine profile id and PostgreSQL version, with the harness's
  medians, p95s and raw per-trial timings.
- `reference.csv`: one row per scenario per run, comparing the commit with a
  reference build: the change in percent (positive is slower), its median over
  the server starts and its value at each of them.
- `profiles/<id>.txt`: the machine each profile id stands for.
- `runs/<date>-<commit>-<profile>.txt`: each run's verdicts and report.
EOF
[[ "$(head -n1 "$history_csv")" == "$keys,$columns" ]] \
    || quit $EXIT_SETUP "$history_csv has different columns from this run; not appending"

# The keys are joined in SQL rather than pasted onto CSV lines, so a quoted
# field cannot be split.
psql_bench -v today="$today" -v run_at="$run_at" -v sha="$sha" -v pid="$profile_id" \
    -v pgv="$pg_version" -v cols="$columns" > "$work/keyed.csv" <<'EOF'
\set q 'COPY (SELECT ' :'today' '::date, ' :'run_at' '::timestamptz, ' :'sha' ', ' :'pid' ', ' :'pgv' ', ' :cols ' FROM bench.result ORDER BY scenario) TO STDOUT WITH (FORMAT csv)'
:q
EOF
cat "$work/keyed.csv" >> "$history_csv"
[[ -f "$history/profiles/$profile_id.txt" ]] || printf '%s\n' "$profile" > "$history/profiles/$profile_id.txt"

reference_csv="$history/reference.csv"
[[ -f "$reference_csv" ]] \
    || echo "run_date,run_at,commit,profile_id,reference_commit,scenario,verdict,change_pct,changes_pct" > "$reference_csv"
psql_bench -v today="$today" -v run_at="$run_at" -v sha="$sha" -v pid="$profile_id" \
    -v ref="$reference_sha" >> "$reference_csv" <<'EOF'
\set q 'COPY (SELECT ' :'today' '::date, ' :'run_at' '::timestamptz, ' :'sha' ', ' :'pid' ', ' :'ref' ', scenario, verdict, round(change_pct::numeric, 2), (SELECT array_agg(round(c::numeric, 2)) FROM unnest(changes_pct) c) FROM bench.compare_reference()) TO STDOUT WITH (FORMAT csv)'
:q
EOF

# ---------------------------------------------------------------------------
# Compare
# ---------------------------------------------------------------------------
psql_bench <<'EOF'
CREATE VIEW bench.verdict AS
SELECT r.scenario,
       CASE WHEN NOT r.outputs_match THEN 'unverified' ELSE coalesce(c.verdict, 'new') END AS verdict,
       round(c.change_pct::numeric, 1) AS change_pct,
       (SELECT string_agg(round(x::numeric, 1)::text, ' ' ORDER BY i)
          FROM unnest(c.changes_pct) WITH ORDINALITY AS t(x, i)) AS at_each_start
  FROM bench.result r
  LEFT JOIN bench.compare_reference() c USING (scenario);
EOF
comparison="$(psql_bench -c "SELECT * FROM bench.verdict
    ORDER BY verdict <> 'regression', verdict <> 'unverified', verdict <> 'improvement', scenario")"
verdict_list() {
    psql_bench -At -v v="$1" <<'EOF'
SELECT string_agg(scenario, ', ' ORDER BY scenario) FROM bench.verdict WHERE verdict = :'v';
EOF
}
regressed="$(verdict_list regression)"
unverified="$(verdict_list unverified)"
improved="$(verdict_list improvement)"
counts="$(psql_bench -At <<'EOF'
SELECT string_agg(n || ' ' || verdict, ', ' ORDER BY verdict)
  FROM (SELECT verdict, count(*) AS n FROM bench.verdict GROUP BY verdict) v;
EOF
)"

report="$history/runs/$today-${sha:0:12}-$profile_id.txt"
{
    echo "# jsonb_delta daily benchmark (internal: compare only with this profile's history)"
    echo "run_at:     $run_at"
    echo "commit:     $sha"
    echo "profile_id: $profile_id"
    echo "pg_version: $pg_version"
    echo
    echo "## Change against the reference build ${reference_sha:0:12} (percent, positive is slower)"
    echo "$comparison"
    echo
    echo "## bench.report"
    cat "$work/run.txt"
} > "$report"

# Counts for everything, names for what needs a look.
summary="$counts"
[[ -z "$improved" ]]   || summary+="; improvement: $improved"
[[ -z "$regressed" ]]  || summary+="; REGRESSION: $regressed"
[[ -z "$unverified" ]] || summary+="; UNVERIFIED: $unverified"

if is_git_checkout; then
    git -C "$history" add README.md history.csv reference.csv profiles runs
    git -C "$history" commit -q -m "bench: $today ${sha:0:12} on $profile_id: $summary" \
        || quit $EXIT_SETUP "could not commit to $history"
fi

log "recorded in $report"
echo "$comparison"

push_note=""
push_history || push_note=" (and pushing $history failed)"

if [[ -n "$unverified" ]]; then
    quit $EXIT_UNVERIFIED "UNVERIFIED: the arms disagree in: $unverified$push_note"
fi
if [[ -n "$regressed" ]]; then
    quit $EXIT_REGRESSION "slower than ${reference_sha:0:12} in: $regressed$push_note"
fi
if [[ -n "$push_note" ]]; then
    quit $EXIT_SETUP "recorded locally, but pushing $history failed; the next run retries"
fi
outcome="$summary"
log "$summary"

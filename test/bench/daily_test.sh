#!/usr/bin/env bash
# Tests for scripts/bench_daily.sh, the daily in-house benchmark run.
#
# Each case runs the real driver end to end (fresh cluster, harness self-test,
# scenarios, history, comparison) with three things swapped for test doubles:
#
#   * BENCH_SKIP_BUILD=1   the extension already installed for BENCH_PG_CONFIG is
#                          measured instead of a fresh release build of --commit
#   * BENCH_SYSROOT        a fake /proc and /sys, so load, governor and the
#                          machine profile are whatever the case needs
#   * BENCH_SCENARIOS      tiny stand-in scenarios with known outcomes
#
# BENCH_BUSY_PATTERN is empty unless a case sets busy_pattern: under CI the test
# itself runs inside the very Runner.Worker process the real gate looks for.
# BENCH_ALLOW_ASSERTS=1 unless a case sets allow_asserts: a developer's pgrx-built
# PostgreSQL has assertions on.
#
# Needs BENCH_PG_CONFIG: the pg_config of a PostgreSQL with jsonb_delta installed
# (its initdb and pg_ctl are used for the throwaway clusters).
#
# Usage: BENCH_PG_CONFIG=/path/to/pg_config test/bench/daily_test.sh

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DAILY="$REPO_ROOT/scripts/bench_daily.sh"
: "${BENCH_PG_CONFIG:?set BENCH_PG_CONFIG to the pg_config of a PostgreSQL with jsonb_delta installed}"

# Short base path: the cluster's unix socket lives under it (107-byte limit).
WORK="$(mktemp -d /tmp/jdd.XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

failures=0
ok()   { printf '  ok    %s\n' "$1"; }
fail() { failures=$((failures + 1)); printf '  FAIL  %s\n' "$1"; [[ -n "${2:-}" ]] && printf '%s\n' "$2" | sed 's/^/        /'; }
check() {
    local name="$1"; shift
    if "$@"; then ok "$name"; else fail "$name"; fi
}

# --- a quiet fake machine ------------------------------------------------------
SYSROOT="$WORK/sys"
mkdir -p "$SYSROOT/proc/sys/kernel" "$SYSROOT/etc" "$SYSROOT/sys/devices/system/cpu/smt" \
         "$SYSROOT/sys/devices/system/cpu/intel_pstate" "$SYSROOT/sys/class/dmi/id"
for p in 0 1; do
    printf 'processor\t: %s\nmodel name\t: Quiet CPU\nphysical id\t: 0\ncore id\t\t: %s\nflags\t\t: fpu\n\n' \
        "$p" "$p" >> "$SYSROOT/proc/cpuinfo"
    mkdir -p "$SYSROOT/sys/devices/system/cpu/cpu$p/cpufreq"
    echo performance > "$SYSROOT/sys/devices/system/cpu/cpu$p/cpufreq/scaling_governor"
done
echo 'MemTotal: 8000000 kB' > "$SYSROOT/proc/meminfo"
echo '6.1.0-test' > "$SYSROOT/proc/sys/kernel/osrelease"
echo 'PRETTY_NAME="Test OS"' > "$SYSROOT/etc/os-release"
echo off > "$SYSROOT/sys/devices/system/cpu/smt/control"
echo 1 > "$SYSROOT/sys/devices/system/cpu/intel_pstate/no_turbo"
quiet_load() { echo '0.05 0.05 0.05 1/100 4242' > "$SYSROOT/proc/loadavg"; }
quiet_load

# A node-exporter textfile like the one the CI box writes.
PROM="$WORK/ci_load.prom"
runners_idle() { printf 'ci_runner_busy{runner="r1"} 0\nci_runner_busy{runner="r2"} 0\n' > "$PROM"; }
runners_busy() { printf 'ci_runner_busy{runner="r1"} 0\nci_runner_busy{runner="r2"} 1\n' > "$PROM"; }
runners_idle

# --- stand-in scenarios --------------------------------------------------------
mkdir -p "$WORK/fast" "$WORK/slow" "$WORK/disagree" "$WORK/long"
# stub_arm() stands for a function of the extension. The reference build's takes
# 2 ms; the installed one takes what the case needs.
scenario() {  # scenario DIR DELTA_SLEEP_SECONDS [DELTA_RESULT] [N_TRIALS]
    cat > "$1/scenarios_stub.sql" <<EOF
CREATE FUNCTION stub_arm() RETURNS void LANGUAGE sql AS 'SELECT pg_sleep($2)';
ALTER EXTENSION jsonb_delta ADD FUNCTION stub_arm();
SELECT bench.define(name => 'stub_sleep', native_sql => 'SELECT 1, pg_sleep(0.002)',
                    delta_sql => 'SELECT ${3:-1}, stub_arm()', verify_sql => '',
                    n_trials => ${4:-10}, n_warmup => 1);
EOF
}
cat > "$WORK/reference.sql" <<'EOF'
CREATE FUNCTION stub_arm() RETURNS void LANGUAGE sql AS 'SELECT pg_sleep(0.002)';
EOF
scenario "$WORK/fast" 0.002
scenario "$WORK/slow" 0.008
scenario "$WORK/disagree" 0.002 2
scenario "$WORK/long" 0.010 1 200   # about 2.5 s of trials

# The history is a checkout of an orphan branch, pushed to a bare "origin".
ORIGIN="$WORK/origin.git"
HISTORY="$WORK/history"
git init -q --bare "$ORIGIN"
git init -q "$HISTORY"
git -C "$HISTORY" checkout -q --orphan bench-history
git -C "$HISTORY" config user.email bench@example.invalid
git -C "$HISTORY" config user.name bench
git -C "$HISTORY" remote add origin "$ORIGIN"
pushed() { git -C "$ORIGIN" rev-list --count bench-history 2>/dev/null || echo 0; }

# The notifier records its arguments: exit status, then a one-line summary.
NOTIFIED="$WORK/notified"
printf '#!/bin/sh\necho "$@" >> "%s"\n' "$NOTIFIED" > "$WORK/notify"
chmod +x "$WORK/notify"
: > "$NOTIFIED"
notifications() { wc -l < "$NOTIFIED"; }
last_notification() { tail -n1 "$NOTIFIED"; }

# daily OUT [SCENARIO_DIR] [ARGS...]: run the driver with the test doubles.
daily() {
    local out="$1" scenarios="$2"; shift 2
    BENCH_SKIP_BUILD=1 BENCH_REFERENCE_SQL="${reference_sql:-$WORK/reference.sql}" BENCH_STARTS=3 BENCH_SYSROOT="$SYSROOT" BENCH_BUSY_PROM="$PROM" BENCH_BUSY_PATTERN="${busy_pattern:-}" \
    BENCH_ALLOW_ASSERTS="${allow_asserts:-1}" BENCH_SCENARIOS="$scenarios/scenarios_*.sql" BENCH_SAMPLE_SECONDS="${sample_seconds:-0.2}" \
        "$DAILY" --history "$HISTORY" --work "$WORK/w" --pg-config "$BENCH_PG_CONFIG" \
                 --no-fetch --push --notify "$WORK/notify" "$@" >"$out.log" 2>&1
    echo $? > "$out.status"
}
status_of() { cat "$1.status"; }
show_log_on_fail() { [[ "$(status_of "$1")" == "$2" ]] || sed 's/^/        | /' "$1.log" | tail -15; }
rows() { [[ -f "$HISTORY/history.csv" ]] && tail -n +2 "$HISTORY/history.csv" | wc -l || echo 0; }

C1="$(git -C "$REPO_ROOT" rev-parse HEAD)"
C2="$(git -C "$REPO_ROOT" rev-parse HEAD~1)"
C3="$(git -C "$REPO_ROOT" rev-parse HEAD~2)"

echo "bench_daily.sh"

# --- first run: recorded, no slower than the reference -------------------------
daily "$WORK/first" "$WORK/fast" --commit "$C1"
check "a first run on a quiet box exits 0" test "$(status_of "$WORK/first")" = 0
show_log_on_fail "$WORK/first" 0
check "it appends one row per scenario to history.csv" test "$(rows)" = 1
check "history.csv starts with the keyed column list" test \
    "$(head -n1 "$HISTORY/history.csv" 2>/dev/null)" = \
    "run_date,run_at,commit,profile_id,pg_version,scenario,description,n_trials,native_median_ms,native_p95_ms,delta_median_ms,delta_p95_ms,speedup,outputs_match,native_trials_ms,delta_trials_ms"
check "the row is keyed by the commit" grep -q ",$C1," "$HISTORY/history.csv"
profile_id="$(BENCH_SYSROOT="$SYSROOT" "$REPO_ROOT/scripts/bench_profile.sh" --pg-config "$BENCH_PG_CONFIG" | sed -n 's/^profile_id: //p')"
check "the row is keyed by the machine profile" grep -q ",$profile_id," "$HISTORY/history.csv"
check "the machine profile is stored once" test -s "$HISTORY/profiles/$profile_id.txt"
check "a run report is written" bash -c "ls '$HISTORY'/runs/*-${C1:0:12}-*.txt >/dev/null 2>&1"
check "the report compares it with the reference build" \
    bash -c "grep -q 'stub_sleep *| ok ' '$HISTORY'/runs/*-${C1:0:12}-*.txt"
check "reference.csv records the comparison" test "$(grep -c ',stub_sleep,ok,' "$HISTORY/reference.csv")" = 1
check "the run is committed to the history repository" \
    test "$(git -C "$HISTORY" rev-list --count HEAD 2>/dev/null)" = 1
check "the history explains that its numbers are internal" \
    grep -qi 'internal' "$HISTORY/README.md"
check "the run is pushed to the history branch" test "$(pushed)" = 1
check "the notifier hears exit 0" bash -c "[[ '$(last_notification)' == 0\ * ]]"
# [p] keeps pgrep from matching its own command line.
no_cluster() { ! pgrep -f -- "-D $WORK/w/[p]gdata" >/dev/null; }
check "the throwaway cluster is gone" no_cluster

# --- the timer fires again the same night --------------------------------------
daily "$WORK/again" "$WORK/fast" --commit "$C1"
check "a second run for the same day, commit and profile exits 0" test "$(status_of "$WORK/again")" = 0
check "it records nothing new" test "$(rows)" = 1
check "it says the run is already recorded" grep -qi 'already recorded' "$WORK/again.log"
check "an already-recorded run notifies nobody" test "$(notifications)" = 1

# --- a regression -----------------------------------------------------------------
daily "$WORK/slow" "$WORK/slow" --commit "$C2"
check "a run whose jsonb_delta arm slowed down exits 1" test "$(status_of "$WORK/slow")" = 1
show_log_on_fail "$WORK/slow" 1
check "it names the regressed scenario" grep -q 'regression.*stub_sleep\|stub_sleep.*regression' "$WORK/slow.log"
check "the regression is still recorded" test "$(rows)" = 2
check "the notifier hears exit 1 and the scenario" \
    bash -c "[[ '$(last_notification)' == 1\ *stub_sleep* ]]"

# --- arms that disagree -----------------------------------------------------------
daily "$WORK/bad" "$WORK/disagree" --commit "$C3"
check "a run with disagreeing arms exits 3" test "$(status_of "$WORK/bad")" = 3
show_log_on_fail "$WORK/bad" 3
check "it says UNVERIFIED" grep -q 'UNVERIFIED' "$WORK/bad.log"
check "the unverified run is recorded" test "$(rows)" = 3
check "the notifier hears exit 3" bash -c "[[ '$(last_notification)' == 3\ * ]]"

# --- a scenario the reference build cannot run --------------------------------------
echo 'SELECT 1;' > "$WORK/empty.sql"
reference_sql="$WORK/empty.sql" daily "$WORK/new" "$WORK/fast" --commit HEAD~6
check "a scenario for a function the reference lacks is no failure" test "$(status_of "$WORK/new")" = 0
show_log_on_fail "$WORK/new" 0
check "it is reported as new" grep -q '1 new' "$WORK/new.log"

# --- the comparison itself fails ------------------------------------------------------
rows_before="$(rows)"
echo 'SELECT no_such_function();' > "$WORK/broken.sql"
reference_sql="$WORK/broken.sql" daily "$WORK/broken" "$WORK/fast" --commit HEAD~7
check "a reference build that cannot be loaded exits 4" test "$(status_of "$WORK/broken")" = 4
check "and records nothing" test "$(rows)" = "$rows_before"
notified_before_refusals="$(notifications)"

# --- the box is not quiet: refuse, record nothing --------------------------------
rows_before="$(rows)"
echo '3.50 1.00 0.50 1/100 4242' > "$SYSROOT/proc/loadavg"
daily "$WORK/load" "$WORK/fast" --commit HEAD~3
check "a loaded box is refused with exit 2" test "$(status_of "$WORK/load")" = 2
check "the refusal names the load" grep -qi 'load' "$WORK/load.log"
quiet_load

echo powersave > "$SYSROOT/sys/devices/system/cpu/cpu1/cpufreq/scaling_governor"
daily "$WORK/gov" "$WORK/fast" --commit HEAD~3
check "a CPU off the performance governor is refused with exit 2" test "$(status_of "$WORK/gov")" = 2
check "the refusal names the governor" grep -qi 'governor' "$WORK/gov.log"
echo performance > "$SYSROOT/sys/devices/system/cpu/cpu1/cpufreq/scaling_governor"

runners_busy
daily "$WORK/busy" "$WORK/fast" --commit HEAD~3
check "a busy CI runner is refused with exit 2" test "$(status_of "$WORK/busy")" = 2
check "the refusal names the runner" grep -q 'r2' "$WORK/busy.log"
runners_idle

# A process that looks like a CI job (here, a sleep with a distinctive argument).
sleep 31.4159 &
job=$!
busy_pattern='sleep 31[.]4159' daily "$WORK/proc" "$WORK/fast" --commit HEAD~3
kill "$job"; wait "$job" 2>/dev/null
check "a running CI job process is refused with exit 2" test "$(status_of "$WORK/proc")" = 2
check "the refusal names the process pattern" grep -q 'sleep 31' "$WORK/proc.log"

# The runner picks up a job half-way through: the run is discarded.
( sleep 1.5; runners_busy ) &
daily "$WORK/midrun" "$WORK/long" --commit HEAD~3
wait
check "a box that got busy during the run exits 2" test "$(status_of "$WORK/midrun")" = 2
show_log_on_fail "$WORK/midrun" 2
check "it says the results were discarded" grep -qi 'discard' "$WORK/midrun.log"
runners_idle

check "no refused or discarded run was recorded" test "$(rows)" = "$rows_before"
check "refusals notify nobody (a night with no run shows as a missing heartbeat)" \
    test "$(notifications)" = "$notified_before_refusals"

# --- the push fails: recorded locally, exit 4, retried next time ------------------
git -C "$HISTORY" remote set-url origin "$WORK/no-such-origin.git"
daily "$WORK/nopush" "$WORK/fast" --commit HEAD~3
check "a run whose push fails exits 4" test "$(status_of "$WORK/nopush")" = 4
show_log_on_fail "$WORK/nopush" 4
check "it says the push failed" grep -qi 'push' "$WORK/nopush.log"
check "the run is still recorded locally" test "$(rows)" = "$((rows_before + 1))"
check "the notifier hears exit 4" bash -c "[[ '$(last_notification)' == 4\ * ]]"
git -C "$HISTORY" remote set-url origin "$ORIGIN"
pushed_before="$(pushed)"
daily "$WORK/retry" "$WORK/fast" --commit HEAD~3
check "the next invocation pushes what was left behind" \
    test "$(pushed)" = "$((pushed_before + 1))"

# --- another run holds the lock ---------------------------------------------------
mkdir -p "$WORK/w"
(flock 9; sleep 3) 9>"$WORK/w/lock" &
sleep 0.3
daily "$WORK/locked" "$WORK/fast" --commit HEAD~3
wait
check "a run while another holds the lock exits 2" test "$(status_of "$WORK/locked")" = 2
check "the refusal names the lock" grep -q "holds .*lock" "$WORK/locked.log"

# --- the cluster must be pg_tviews-free: nothing preloaded at all -----------------
BENCH_POSTGRESQL_CONF_EXTRA="shared_preload_libraries = 'plpgsql'" \
    daily "$WORK/preload" "$WORK/fast" --commit HEAD~4
check "a cluster with a preloaded library is refused with exit 4" test "$(status_of "$WORK/preload")" = 4
check "the refusal names shared_preload_libraries" grep -q 'shared_preload_libraries' "$WORK/preload.log"

# --- a server built with assertions is refused --------------------------------------
# Only the branch this server can show is exercised: a pgrx-built PostgreSQL has
# assertions (refused), a packaged one does not (measured).
rows_before="$(rows)"
allow_asserts=0 daily "$WORK/asserts" "$WORK/fast" --commit HEAD~5
if "$BENCH_PG_CONFIG" --configure --cppflags | grep -qE 'enable-cassert|USE_ASSERT_CHECKING'; then
    check "a server built with assertions is refused with exit 4" test "$(status_of "$WORK/asserts")" = 4
    check "the refusal names debug_assertions" grep -q 'debug_assertions' "$WORK/asserts.log"
    check "and records nothing" test "$(rows)" = "$rows_before"
else
    check "a release-built server is measured without BENCH_ALLOW_ASSERTS" test "$(status_of "$WORK/asserts")" = 0
    show_log_on_fail "$WORK/asserts" 0
fi

# --- the lock ends with the run ------------------------------------------------------
# A server that kept the lock open would make the next run believe that another
# one is in progress.
: > "$WORK/lock_seen"
cat > "$WORK/fast/scenarios_lock.sql" <<EOF
\\! readlink /proc/\$(head -n1 "$WORK/w/pgdata/postmaster.pid")/fd/9 >> "$WORK/lock_seen"
EOF
sample_seconds=30 daily "$WORK/lockfd" "$WORK/fast" --commit HEAD~8
check "the lock is free as soon as the run ends" flock -n "$WORK/w/lock" true
check "the server does not hold the run's lock" bash -c "! grep -q 'w/lock' '$WORK/lock_seen'"
rm "$WORK/fast/scenarios_lock.sql"

# --- argument errors ----------------------------------------------------------------
"$DAILY" --bogus >/dev/null 2>&1
check "an unknown argument exits 4" test "$?" = 4
"$DAILY" --history "$WORK/it's" --work "$WORK/w" --pg-config "$BENCH_PG_CONFIG" --no-fetch >/dev/null 2>&1
check "a history path with a quote exits 4" test "$?" = 4
check "and creates nothing" test ! -e "$WORK/it's"
daily "$WORK/badrev" "$WORK/fast" --commit no-such-revision-anywhere
check "a commit that does not resolve exits 4" test "$(status_of "$WORK/badrev")" = 4

check "nothing was left running" no_cluster

echo
if [[ $failures -eq 0 ]]; then echo "bench_daily.sh: all checks passed"
else echo "bench_daily.sh: $failures check(s) FAILED"; exit 1; fi

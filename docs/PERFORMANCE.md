# Performance

The figures on this page are medians from one published run,
[`benchmarks/2026-07-21-issue15-ccx13.md`](../benchmarks/2026-07-21-issue15-ccx13.md): a rented Hetzner CCX13 (2
dedicated vCPUs), PostgreSQL 17.10, the code of 0.3.0. The raw timings are in
[`results-2026-07-21-ccx13.csv`](../benchmarks/results-2026-07-21-ccx13.csv). Expect other absolute times on other
machines. A speedup above 1× means that `jsonb_delta` is faster.

## When to use what

| To | Use | Speedup |
|---|---|---|
| Change or delete one array element, found by key | `jsonb_array_update_where`, `jsonb_array_delete_where` | 1.6× to 3.9× over aggregating the array again |
| Make many changes to one document | `jsonb_apply_changeset` | Up to 21× over one call for each change |
| Make one or two changes to one document | One call for each change | A changeset is 2 to 3 times *slower* here |
| Merge top-level keys | Native `\|\|` | None: `jsonb_merge_shallow` is as fast |
| Set a value at a path you know | Native `jsonb_set` | Not measured |

`jsonb_array_update_multi_row`, `jsonb_array_insert_where`, `jsonb_deep_merge` and the functions that take a nested path
have not been compared with native SQL.

## One array element

Native SQL takes the array apart with `jsonb_array_elements` and aggregates it again with `jsonb_agg`. These figures are
for integer keys; text keys give similar ones.

| Array | Update, native | Update, `jsonb_delta` | Speedup | Delete, native | Delete, `jsonb_delta` | Speedup |
|---|---|---|---|---|---|---|
| 10 elements | 0.09 ms | 0.04 ms | 2.1× | 0.08 ms | 0.04 ms | 2.0× |
| 50 | 0.14 ms | 0.06 ms | 2.4× | 0.12 ms | 0.05 ms | 2.3× |
| 100 | 0.18 ms | 0.07 ms | 2.5× | 0.18 ms | 0.07 ms | 2.5× |
| 1,000 | 2.42 ms | 1.03 ms | 2.4× | 2.23 ms | 0.58 ms | 3.8× |

This is the time to compute the new document. In an `UPDATE` of a table, which also writes it, the speedup is 1.6× to
2.7×.

## Changesets

Compared with one `jsonb_smart_patch_array` call for each change:

| Document | Changes | Speedup |
|---|---|---|
| Array of 200 elements | 1 | 0.32× |
| | 2 | 0.47× |
| | 4 | 1.4× |
| | 8 | 3.0× |
| Array of 500 elements | 5 | 0.98× |
| | 20 | 8.1× |
| | 50 | 21× |
| Array of 5,000 elements | 50 | 18× |

A changeset converts the whole document once, whatever the number of changes, while each call copies it. Where the two
meet depends on the document: measure with your own if you usually have three to ten changes.

For changes to elements of one array, `jsonb_array_update_where_batch` is another choice. With 5 changes in an array of
500 elements it was 1.7 times faster than a changeset; with 50 changes the changeset was 3 times faster. Later versions
look up batch updates by key instead of scanning them for each element, which this run does not show.

## Beyond the function

- Every `UPDATE` writes the whole document again, even one that changes nothing. Select only the rows that need the
  change: see [Finding the rows to change](integration-guide.md#finding-the-rows-to-change).
- Changing a document several times in one transaction stores it several times. Collect the changes and make them in one
  `UPDATE`.

---

## Benchmark Reproduction

Every benchmark recipe connects wherever `psql` does (`PGHOST`, `PGPORT`, …) and
uses the `jsonb_delta_bench` database, so first install the extension into that
server:

```bash
just install /path/to/that/server/bin/pg_config   # or plain `just install`
```

| Command | What it does |
|---------|--------------|
| `just bench-setup` | Create `jsonb_delta_bench` and (re)load the fixtures from `test/fixtures/setup_benchmark_env.sql`. Safe to re-run. |
| `just bench` | [`scripts/bench_run.sh`](../scripts/bench_run.sh): fixtures, harness self-test (`test/bench/harness_test.sql`), then every `test/bench/scenarios_*.sql`: median and p95 per arm, a verdict, and no ratio when the arms' outputs differ. The Hetzner host and the daily box run the same script; `--csv FILE` also writes the raw per-trial timings. |
| `just bench-suite` | Fixtures, then every `test/benchmark_*.sql` script. |
| `just bench-smoke` | `test/benchmark_smoke.sh`: a fresh database, fixtures, harness self-test, then each script twice. Checks exit status only, never timing. |

Run the scripts from the repository root: they `\i` the shared
`test/fixtures/preamble.sql`, and psql resolves `\i` from the working directory.
To run one script by hand:

```bash
psql -d jsonb_delta_bench -f test/fixtures/setup_benchmark_env.sql
psql -d jsonb_delta_bench -f test/benchmark_array_update_where.sql
```

Only `just bench` (the harness) produces numbers worth comparing. The other
scripts mix harness-driven cases with single-shot `\timing` output and are
indicative only. Either way, a figure is publishable only when it is measured
on a recorded machine profile, as in the dated artifact above, never on a laptop
or a shared CI runner.

## Continuous Benchmarking

Benchmarks run at three levels. Only the last one publishes numbers.

| | CI smoke | Daily, in-house | Occasional, Hetzner |
|---|---|---|---|
| Purpose | The suite still runs | Catch regressions | Published figures |
| Where | GitHub-hosted runners | One dedicated box of ours | A rented CCX13 |
| When | Every pull request and push to `main` | Every night | Before a release, or when the daily trend moves |
| Reads timings | No | Yes, against a reference build | Yes |
| Output | Pass or fail | The `bench-history` branch | Dated artifacts in `benchmarks/` |

### CI smoke

The [benchmark workflow](../.github/workflows/benchmark.yml) runs
`test/benchmark_smoke.sh` on every pull request and every push to `main`. A
script that errors, fails to re-run, or whose harness arms disagree fails the
build. Timings are not checked: shared runners are too noisy for that. The same
job tests the benchmark tooling itself (`just bench-test`, `just bench-db-test`).

### Daily in-house tracking

[`scripts/bench_daily.sh`](../scripts/bench_daily.sh) measures `origin/main`
every night on the same machine and compares it with a reference build of the
commit named in [`test/bench/reference_commit`](../test/bench/reference_commit).
Its numbers are internal: they are never compared with, or published next
to, the Hetzner figures.

One run:

1. Captures the machine profile with
   [`scripts/bench_profile.sh`](../scripts/bench_profile.sh): CPU, cores, SMT,
   RAM, kernel, OS, governor, turbo, PostgreSQL version and build, hashed into
   a `profile_id`. The Hetzner script records its host with the same script.
2. Refuses to start (exit 2) unless the box is quiet: a low 1-minute load
   average, every CPU on the `performance` governor, and no CI job running
   (a node-exporter gauge per runner, and a process pattern).
3. Builds the commit in release mode, and the reference too unless this machine
   profile and compiler already have it, then waits for the load to settle.
4. Starts a throwaway cluster on a private socket with nothing preloaded, and
   checks that it is so: a preloaded hook such as pg_tviews' distorts timings.
   It also refuses a server built with assertions (`debug_assertions = on`),
   which is how `cargo pgrx init` builds its PostgreSQLs: the box needs a
   release build, such as a distribution package or a plain `./configure`.
5. Runs `scripts/bench_run.sh`, then compares the two builds over seven server
   starts, while re-checking the box every few seconds. If CI wakes up during
   the run, the results are discarded.
6. Appends the timings to `history.csv` and the comparison to `reference.csv`.

The comparison ([`test/bench/reference.sql`](../test/bench/reference.sql)) loads
both builds into the same server process and alternates their calls in random
order. Whatever changes from night to night then affects both. Timings stored on
earlier nights do not have that property: on unchanged code they moved by 3 to
6%, many scenarios at once, and 4 of 10 nights raised a false alarm. The ratio to
native SQL does not have it either, and in the `batch_*` scenarios the "native"
arm is another jsonb_delta function.

A scenario is a regression when all seven starts but one show it more than 4%
slower than the reference. The rule was chosen by resampling measurements of a
build against its own copy: no false alarm in 1,500 simulated nights, and 98% of
10% slowdowns caught on the first night. A scenario whose functions the reference
lacks is `new`; one whose arms disagree is `unverified` and fails the run.

The alarm repeats every night until the code is faster again or the slowdown is
accepted, by naming a newer commit in `test/bench/reference_commit`. Do the same
after a speedup, so that losing it raises an alarm.

| Exit | Meaning |
|------|---------|
| 0 | Recorded: no regression |
| 1 | Recorded: a scenario is slower than with the reference build |
| 2 | Refused: the box was not quiet; nothing recorded |
| 3 | The harness self-test failed, or a scenario's arms disagreed |
| 4 | Setup error (build, cluster, a preloaded library or an assertion build, arguments), or recorded but not pushed |

Results go to the `bench-history` branch: `history.csv`, `reference.csv`,
`profiles/<id>.txt` and one report per run in `runs/`. On the box, a systemd user timer
([`scripts/systemd/`](../scripts/systemd/)) tries three slots a night; the
first that finds the box quiet records the run. Each run that measured
something calls a notifier with its exit status; the example one pushes to an
Uptime Kuma monitor, where a missing heartbeat means no slot found the box
quiet. Installation steps are at the top of
`scripts/systemd/jsonb-delta-bench.service`.

### Published figures

[`scripts/provision_bench_vps.sh`](../scripts/provision_bench_vps.sh) rents a
Hetzner CCX13, runs `scripts/bench_run.sh` on it, records the machine profile
and writes `benchmarks/results-<date>-<type>.{txt,csv}`. Creating the server
bills, so `up` refuses to run without `BENCH_CONFIRM_SPEND=yes`, and `down`
deletes everything it created. Run it before a release, or when the daily trend
moves and the change needs a number anyone can reproduce.

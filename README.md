# jsonb_delta daily benchmark history

Written by `scripts/bench_daily.sh` on the in-house benchmark box, one run per
night. These numbers are **internal**: they exist to catch regressions by
comparing a run with earlier runs on the same machine profile. They are never
compared with, or published alongside, the figures in `benchmarks/` on `main`,
which come from a machine anyone can rent (see `docs/PERFORMANCE.md`).

- `history.csv`: one row per scenario per run, keyed by run date, run time,
  commit, machine profile id and PostgreSQL version, with the harness's
  medians, p95s and raw per-trial timings.
- `profiles/<id>.txt`: the machine each profile id stands for.
- `runs/<date>-<commit>-<profile>.txt`: each run's verdicts and report.

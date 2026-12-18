-- Drift comparison: is today's run of a scenario slower than its own recent past?
--
-- The daily in-house benchmark appends every run to a history (one row per
-- scenario per run). This compares one run with that history and gives each
-- scenario a verdict:
--
--   ok           within the noise of its baseline
--   regression   jsonb_delta's arm lost ground against native SQL beyond the noise
--   improvement  it gained beyond the noise (reported, never a failure)
--   baseline     fewer than min_runs comparable runs yet: no verdict
--   unverified   the arms disagreed (or produced no timing): always a failure
--
-- The metric is r = ln(native_median / delta_median). The harness interleaves the
-- two arms trial by trial, so whatever slows the whole host (thermals, turbo, a
-- neighbour) slows both and cancels in r; a slower jsonb_delta does not.
--
-- The baseline is the last window_runs verified runs of the same scenario on the
-- same machine profile, so a new kernel, CPU setting or PostgreSQL build starts a
-- new baseline instead of raising an alarm. Its centre is the median of r.
--
-- The threshold is k standard deviations of noise measured from the data, never a
-- fixed percentage. Noise is the larger of
--
--   between runs  1.4826 * MAD of r over the baseline (a robust sigma), and
--   within run    the robust standard error of today's two arm medians, from the
--                 raw per-trial timings: 1.4826 * MAD(ln trials) * 1.2533 / sqrt(n)
--                 per arm, combined in quadrature,
--
-- so a scenario that is noisy from night to night is judged by its own spread,
-- and a history that happens to be perfectly flat still has a finite threshold.
-- Each arm's standard error is also floored at one clock step relative to its
-- median: arms of a few dozen microseconds round every trial to the same value.
--
-- A few nights can agree by chance far more closely than nights usually do, and
-- then a sub-percent change clears k sigmas. So a verdict also needs the ratio
-- to have moved by more than min_effect (in log units: 0.03 is about 3%), a
-- change smaller than any the box can be trusted to resolve from night to night.
--
-- Load the history with \copy (columns in table order, CSV with header), then:
--   SELECT * FROM bench_drift.compare('<run_at of the run under test>');
--
-- Tests: test/bench/drift_test.sql.

\set ON_ERROR_STOP on

DROP SCHEMA IF EXISTS bench_drift CASCADE;
CREATE SCHEMA bench_drift;

COMMENT ON SCHEMA bench_drift IS
    'Daily benchmark drift comparison. Transient: the history is reloaded from CSV for every run.';

-- One row per scenario per run: the keys of the run, then the columns the
-- harness exports (see bench.result), in the order of the CSV files.
CREATE TABLE bench_drift.history (
    run_date         date NOT NULL,
    run_at           timestamptz NOT NULL,
    commit           text NOT NULL,
    profile_id       text NOT NULL,
    pg_version       text NOT NULL,

    scenario         text NOT NULL,
    description      text NOT NULL DEFAULT '',
    n_trials         int NOT NULL,
    native_median_ms double precision,
    native_p95_ms    double precision,
    delta_median_ms  double precision,
    delta_p95_ms     double precision,
    speedup          numeric,
    outputs_match    boolean NOT NULL,
    native_trials_ms double precision[],
    delta_trials_ms  double precision[],

    PRIMARY KEY (run_at, profile_id, scenario)
);

CREATE TYPE bench_drift.comparison AS (
    scenario         text,
    verdict          text,
    baseline_runs    int,
    -- exp of the baseline median of r, and today's native/delta ratio
    baseline_speedup double precision,
    speedup          double precision,
    -- noise in r (log units) and today's distance from the baseline in sigmas
    sigma            double precision,
    z                double precision,
    -- today's jsonb_delta median against the baseline's, in percent
    delta_change_pct double precision
);

-- Median absolute deviation from the median.
CREATE FUNCTION bench_drift.mad(vals double precision[]) RETURNS double precision
LANGUAGE sql IMMUTABLE
AS $$
    WITH m AS (SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY v) AS med FROM unnest(vals) v)
    SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY abs(v - m.med))
      FROM unnest(vals) v, m;
$$;

-- The step of the clock behind every trial: bench.trial times with
-- clock_timestamp(), whose resolution is one microsecond.
CREATE FUNCTION bench_drift.clock_resolution_ms() RETURNS double precision
LANGUAGE sql IMMUTABLE
AS $$ SELECT 0.001::double precision $$;

-- Robust standard error of ln(median) for one arm's raw trials, never below
-- one clock step relative to the median: trials that all round to the same
-- value have no spread to measure, but their median is still only known to
-- within a step.
CREATE FUNCTION bench_drift.median_log_se(trials double precision[]) RETURNS double precision
LANGUAGE sql IMMUTABLE
AS $$
    SELECT greatest(1.4826 * bench_drift.mad(array_agg(ln(t))) * 1.2533 / sqrt(count(*)),
                    bench_drift.clock_resolution_ms()
                        / percentile_cont(0.5) WITHIN GROUP (ORDER BY t))
      FROM unnest(trials) t
     WHERE t > 0;
$$;

-- ln(native / delta), or NULL when either median is missing or not positive.
CREATE FUNCTION bench_drift.log_ratio(native_ms double precision, delta_ms double precision)
RETURNS double precision
LANGUAGE sql IMMUTABLE
AS $$
    SELECT CASE WHEN native_ms > 0 AND delta_ms > 0 THEN ln(native_ms / delta_ms) END;
$$;

CREATE FUNCTION bench_drift.compare(
    run_at      timestamptz,
    window_runs int              DEFAULT 10,
    min_runs    int              DEFAULT 5,
    k           double precision DEFAULT 4.0,
    min_effect  double precision DEFAULT 0.03
) RETURNS SETOF bench_drift.comparison
LANGUAGE sql STABLE
AS $$
    WITH today AS (
        SELECT h.*,
               bench_drift.log_ratio(h.native_median_ms, h.delta_median_ms) AS r,
               sqrt(  coalesce(bench_drift.median_log_se(h.native_trials_ms), 0) ^ 2
                    + coalesce(bench_drift.median_log_se(h.delta_trials_ms),  0) ^ 2) AS within_sigma
          FROM bench_drift.history h
         WHERE h.run_at = compare.run_at
    ),
    baseline AS (
        SELECT t.scenario,
               count(*)                                                    AS runs,
               percentile_cont(0.5) WITHIN GROUP (ORDER BY b.r)            AS centre,
               1.4826 * bench_drift.mad(array_agg(b.r))                    AS between_sigma,
               percentile_cont(0.5) WITHIN GROUP (ORDER BY b.delta_median_ms) AS delta_ms
          FROM today t
          CROSS JOIN LATERAL (
              SELECT bench_drift.log_ratio(x.native_median_ms, x.delta_median_ms) AS r,
                     x.delta_median_ms
                FROM bench_drift.history x
               WHERE x.profile_id = t.profile_id
                 AND x.scenario = t.scenario
                 AND x.run_at < t.run_at
                 AND x.outputs_match
                 AND bench_drift.log_ratio(x.native_median_ms, x.delta_median_ms) IS NOT NULL
               ORDER BY x.run_at DESC
               LIMIT compare.window_runs
          ) b
         GROUP BY t.scenario
    ),
    scored AS (
        SELECT t.scenario, t.outputs_match, t.r, t.delta_median_ms,
               coalesce(b.runs, 0)::int AS runs, b.centre, b.delta_ms AS baseline_delta_ms,
               greatest(b.between_sigma, t.within_sigma) AS sigma
          FROM today t
          LEFT JOIN baseline b USING (scenario)
    ),
    judged AS (
        SELECT s.*,
               CASE
                   WHEN s.r IS NULL OR s.centre IS NULL THEN NULL
                   WHEN s.sigma > 0                   THEN (s.r - s.centre) / s.sigma
                   WHEN s.r = s.centre                THEN 0
                   ELSE sign(s.r - s.centre) * 'Infinity'::double precision
               END AS z
          FROM scored s
    )
    SELECT j.scenario,
           CASE
               WHEN NOT j.outputs_match OR j.r IS NULL THEN 'unverified'
               WHEN j.runs < compare.min_runs          THEN 'baseline'
               WHEN j.z < -compare.k AND j.r - j.centre < -compare.min_effect
                                                       THEN 'regression'
               WHEN j.z >  compare.k AND j.r - j.centre >  compare.min_effect
                                                       THEN 'improvement'
               ELSE                                         'ok'
           END,
           j.runs,
           exp(j.centre),
           exp(j.r),
           j.sigma,
           j.z,
           100.0 * (j.delta_median_ms / nullif(j.baseline_delta_ms, 0) - 1)
      FROM judged j
     ORDER BY j.scenario;
$$;

COMMENT ON FUNCTION bench_drift.compare IS
    'Verdict per scenario for the run at run_at, against the last window_runs verified runs on the same profile.';

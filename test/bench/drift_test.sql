-- Tests for the drift comparison in test/bench/drift.sql.
--
-- Every case is a synthetic history with a known answer: a regression that must
-- be flagged, noise of the same size that must not be, a host-wide slowdown that
-- the ratio must cancel, a new machine profile that must start a new baseline.
-- The jitter is deterministic (sines, not random()), so a failure is
-- reproducible on any PostgreSQL version.
--
-- Needs no extension. Run from the repository root:
--   psql -v ON_ERROR_STOP=1 -f test/bench/drift_test.sql
--
-- Exit status is the result.

\set ON_ERROR_STOP on
\set QUIET on

\i test/bench/drift.sql

DROP SCHEMA IF EXISTS drift_test CASCADE;
CREATE SCHEMA drift_test;

-- ---------------------------------------------------------------------------
-- Synthetic runs
--
-- add_run records one scenario of one run. Each arm gets n trials around its
-- median, spread by trial_noise; the arms use different shifts, so their noise
-- does not cancel in the ratio. A quantum above zero rounds every trial to a
-- multiple of it, as a clock with that resolution would.
-- ---------------------------------------------------------------------------
CREATE FUNCTION drift_test.trials(median float8, noise float8, shift float8, n int,
                                  quantum float8 DEFAULT 0)
RETURNS float8[]
LANGUAGE sql IMMUTABLE
AS $$
    SELECT array_agg(CASE WHEN quantum > 0 THEN round(v / quantum) * quantum ELSE v END
                     ORDER BY j)
      FROM (SELECT j, median * (1 + noise * sin(shift + j * 2.39996)) AS v
              FROM generate_series(1, n) AS j) t;
$$;

CREATE FUNCTION drift_test.add_run(
    day          int,
    profile      text,
    scenario     text,
    native_ms    float8,
    delta_ms     float8,
    trial_noise  float8  DEFAULT 0.02,
    matched      boolean DEFAULT true,
    n            int     DEFAULT 10,
    quantum      float8  DEFAULT 0
) RETURNS void
LANGUAGE plpgsql
AS $$
DECLARE
    nt float8[] := drift_test.trials(native_ms, trial_noise, day * 1.3, n, quantum);
    dt float8[] := drift_test.trials(delta_ms,  trial_noise, day * 2.9 + 1, n, quantum);
    nm float8 := (SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY v) FROM unnest(nt) v);
    dm float8 := (SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY v) FROM unnest(dt) v);
BEGIN
    INSERT INTO bench_drift.history (
        run_date, run_at, commit, profile_id, pg_version,
        scenario, description, n_trials,
        native_median_ms, native_p95_ms, delta_median_ms, delta_p95_ms,
        speedup, outputs_match, native_trials_ms, delta_trials_ms
    ) VALUES (
        DATE '2026-11-30' + day, TIMESTAMPTZ '2026-11-30 03:40Z' + make_interval(days => day),
        'c' || day, profile, 'PostgreSQL 17.12',
        scenario, '', n,
        nm, (SELECT max(v) FROM unnest(nt) v), dm, (SELECT max(v) FROM unnest(dt) v),
        CASE WHEN matched THEN round((nm / dm)::numeric, 4) END, matched, nt, dt
    );
END;
$$;

-- A run-to-run wobble of +-amp around 1, different for every day.
CREATE FUNCTION drift_test.wobble(day int, amp float8, shift float8 DEFAULT 0)
RETURNS float8
LANGUAGE sql IMMUTABLE
AS $$ SELECT 1 + amp * sin(day * 1.7 + shift) $$;

-- The run under test is day 21 on profile P1 unless a case says otherwise.
CREATE FUNCTION drift_test.today() RETURNS timestamptz
LANGUAGE sql IMMUTABLE AS $$ SELECT TIMESTAMPTZ '2026-11-30 03:40Z' + interval '21 days' $$;

CREATE FUNCTION drift_test.verdict_of(run_at timestamptz, scenario_name text)
RETURNS bench_drift.comparison
LANGUAGE plpgsql
AS $$
DECLARE
    c bench_drift.comparison;
BEGIN
    SELECT * INTO c FROM bench_drift.compare(run_at) r WHERE r.scenario = scenario_name;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'drift test: no comparison row for %', scenario_name;
    END IF;
    RETURN c;
END;
$$;

CREATE FUNCTION drift_test.expect(label text, scenario_name text, want text,
                                  run_at timestamptz DEFAULT drift_test.today())
RETURNS void
LANGUAGE plpgsql
AS $$
DECLARE
    c bench_drift.comparison := drift_test.verdict_of(run_at, scenario_name);
BEGIN
    IF c.verdict IS DISTINCT FROM want THEN
        RAISE EXCEPTION 'FAIL %: % is %, expected % (z=%, sigma=%, baseline runs=%)',
            label, scenario_name, c.verdict, want, c.z, c.sigma, c.baseline_runs;
    END IF;
    RAISE NOTICE 'ok    %', label;
END;
$$;

-- ---------------------------------------------------------------------------
-- History: 20 nightly runs on P1, then today (day 21)
-- ---------------------------------------------------------------------------
DO $$
DECLARE
    d int;
BEGIN
    FOR d IN 1 .. 20 LOOP
        -- Quiet scenarios: 1% run-to-run wobble on each arm, 2% trial noise.
        PERFORM drift_test.add_run(d, 'P1', s,
                    2.0 * drift_test.wobble(d, 0.01),
                    1.0 * drift_test.wobble(d, 0.01, 2.0))
           FROM unnest(ARRAY['stable', 'regressed', 'improved', 'hostwide',
                             'mismatch', 'small_change']) AS s;

        -- 'polluted' ran clean until day 14; see below for the nights after.
        IF d <= 14 THEN
            PERFORM drift_test.add_run(d, 'P1', 'polluted',
                        2.0 * drift_test.wobble(d, 0.01),
                        1.0 * drift_test.wobble(d, 0.01, 2.0));
        END IF;

        -- A noisy scenario: 20% wobble on the jsonb_delta arm, 25% trial noise.
        PERFORM drift_test.add_run(d, 'P1', 'noisy',
                    2.0 * drift_test.wobble(d, 0.02),
                    1.0 * drift_test.wobble(d, 0.20, 2.0), trial_noise => 0.25);

        -- Tight trials, but 15% swings from night to night: only the
        -- between-run spread can tell that +20% is ordinary for it.
        PERFORM drift_test.add_run(d, 'P1', 'jumpy',
                    2.0, 1.0 * drift_test.wobble(d, 0.15, 2.0), trial_noise => 0.01);

        -- A scenario that got faster on day 15 and stayed there. Over all 20
        -- runs the old speed is the majority; within the last 10 the new one is.
        PERFORM drift_test.add_run(d, 'P1', 'shifted',
                    2.0 * drift_test.wobble(d, 0.01),
                    CASE WHEN d <= 14 THEN 2.0 ELSE 1.0 END * drift_test.wobble(d, 0.01, 2.0));

        -- Another machine, same scenario names, wildly different ratios.
        PERFORM drift_test.add_run(d, 'P2', s, 2.0, 3.0)
           FROM unnest(ARRAY['stable', 'regressed']) AS s;
    END LOOP;

    -- 'flat': twenty byte-identical runs (same trial pattern every day).
    FOR d IN 1 .. 20 LOOP
        INSERT INTO bench_drift.history
        SELECT h.run_date + (d - 1), h.run_at + make_interval(days => d - 1),
               h.commit, h.profile_id, h.pg_version, 'flat', h.description, h.n_trials,
               h.native_median_ms, h.native_p95_ms, h.delta_median_ms, h.delta_p95_ms,
               h.speedup, h.outputs_match, h.native_trials_ms, h.delta_trials_ms
          FROM bench_drift.history h
         WHERE h.scenario = 'stable' AND h.profile_id = 'P1' AND h.run_date = DATE '2026-12-01';
    END LOOP;

    -- 'polluted': its last six nights had arms that disagreed, with absurd
    -- timings. Were they counted, they would be the baseline's majority.
    FOR d IN 15 .. 20 LOOP
        PERFORM drift_test.add_run(d, 'P1', 'polluted', 2.0, 9.0, matched => false);
    END LOOP;

    -- 'tiny': arms of about 70 us, timed by a 1 us clock. Every trial rounds
    -- to the same value, so neither the history nor today's trials have any
    -- spread of their own.
    FOR d IN 1 .. 20 LOOP
        PERFORM drift_test.add_run(d, 'P1', 'tiny', 0.069, 0.071,
                    trial_noise => 0.005, quantum => 0.001);
    END LOOP;

    -- 'tight' and 'tight_regressed': five quiet nights, three of them nearly
    -- identical, so the between-run spread is a fraction of a percent.
    FOR d IN 16 .. 20 LOOP
        PERFORM drift_test.add_run(d, 'P1', s,
                    2.0 * drift_test.wobble(d, 0.001),
                    0.6 * drift_test.wobble(d, 0.001, 2.0), trial_noise => 0.002)
           FROM unnest(ARRAY['tight', 'tight_regressed']) AS s;
    END LOOP;

    -- 'young': a scenario added four days ago, one run short of a baseline.
    -- (Counting today's own run in its baseline would make it five.)
    FOR d IN 17 .. 20 LOOP
        PERFORM drift_test.add_run(d, 'P1', 'young', 2.0, 1.0);
    END LOOP;
END;
$$;

-- Today, day 21, profile P1.
SELECT drift_test.add_run(21, 'P1', 'stable',       2.0,  1.0);
SELECT drift_test.add_run(21, 'P1', 'regressed',    2.0,  1.25);
SELECT drift_test.add_run(21, 'P1', 'improved',     2.0,  0.7);
SELECT drift_test.add_run(21, 'P1', 'hostwide',     2.6,  1.3);
SELECT drift_test.add_run(21, 'P1', 'mismatch',     2.0,  1.0, matched => false);
SELECT drift_test.add_run(21, 'P1', 'polluted',     2.0,  1.0);
SELECT drift_test.add_run(21, 'P1', 'small_change', 2.0,  1.01);
SELECT drift_test.add_run(21, 'P1', 'noisy',        2.0,  1.25, trial_noise => 0.25);
SELECT drift_test.add_run(21, 'P1', 'jumpy',        2.0,  1.2, trial_noise => 0.01);
SELECT drift_test.add_run(21, 'P1', 'flat',         2.0,  1.01);
SELECT drift_test.add_run(21, 'P1', 'shifted',      2.0,  1.0);
SELECT drift_test.add_run(21, 'P1', 'young',        2.0,  1.0);
SELECT drift_test.add_run(21, 'P1', 'tiny',         0.070, 0.072,
                          trial_noise => 0.005, quantum => 0.001);
SELECT drift_test.add_run(21, 'P1', 'tight',        1.98, 0.6, trial_noise => 0.002);
SELECT drift_test.add_run(21, 'P1', 'tight_regressed', 2.0, 0.64, trial_noise => 0.002);

-- Day 22: the same box after a kernel upgrade (profile P3), timings unchanged.
SELECT drift_test.add_run(22, 'P3', s, 2.0, 1.25)
  FROM unnest(ARRAY['stable', 'regressed']) AS s;

\echo ''
\echo '=== Drift comparison self-test ==='
\echo ''

SELECT drift_test.expect('a run inside the noise is ok',                    'stable',       'ok');
SELECT drift_test.expect('a 25% slowdown on a quiet scenario is flagged',   'regressed',    'regression');
SELECT drift_test.expect('a 30% speedup is reported as an improvement',     'improved',     'improvement');
SELECT drift_test.expect('a host-wide slowdown of both arms is ok',         'hostwide',     'ok');
SELECT drift_test.expect('arms that disagree are unverified',               'mismatch',     'unverified');
SELECT drift_test.expect('unverified history never enters a baseline',      'polluted',     'ok');
SELECT drift_test.expect('a 1% change on a quiet scenario is ok',           'small_change', 'ok');
SELECT drift_test.expect('a 25% slowdown inside a noisy spread is ok',      'noisy',        'ok');
SELECT drift_test.expect('+20% inside a wide night-to-night spread is ok','jumpy',        'ok');
SELECT drift_test.expect('identical history still gives a finite threshold','flat',         'ok');
SELECT drift_test.expect('only the recent window forms the baseline',       'shifted',      'ok');
SELECT drift_test.expect('too few runs means the baseline is building',     'young',        'baseline');
SELECT drift_test.expect('one clock step on a sub-0.1 ms scenario is ok',  'tiny',         'ok');
SELECT drift_test.expect('a 1% change on a tight 5-run baseline is ok',    'tight',        'ok');
SELECT drift_test.expect('a 6% slowdown on a tight baseline is flagged',   'tight_regressed', 'regression');
SELECT drift_test.expect('a new profile starts a new baseline, no alarm',   'regressed',    'baseline',
                         drift_test.today() + interval '1 day');

-- Numeric properties the verdicts rest on.
DO $$
DECLARE
    c bench_drift.comparison;
BEGIN
    c := drift_test.verdict_of(drift_test.today(), 'polluted');
    IF c.baseline_runs <> 10 THEN
        RAISE EXCEPTION 'FAIL baseline window: polluted used % runs, expected 10', c.baseline_runs;
    END IF;
    RAISE NOTICE 'ok    the baseline is the last 10 verified runs';

    c := drift_test.verdict_of(drift_test.today(), 'stable');
    IF c.baseline_runs <> 10 THEN
        RAISE EXCEPTION 'FAIL profile isolation: stable used % runs, expected 10 (P2 leaked?)',
            c.baseline_runs;
    END IF;
    RAISE NOTICE 'ok    other profiles never leak into a baseline';

    c := drift_test.verdict_of(drift_test.today(), 'flat');
    IF NOT (c.sigma > 0 AND c.sigma < 'Infinity'::float8) THEN
        RAISE EXCEPTION 'FAIL within-run floor: flat sigma is %', c.sigma;
    END IF;
    RAISE NOTICE 'ok    the within-run noise floors sigma when history has no spread';

    c := drift_test.verdict_of(drift_test.today(), 'regressed');
    IF NOT (c.delta_change_pct BETWEEN 20 AND 30) THEN
        RAISE EXCEPTION 'FAIL delta change: regressed reports %%%', c.delta_change_pct;
    END IF;
    RAISE NOTICE 'ok    the jsonb_delta arm''s change is reported in percent';

    c := drift_test.verdict_of(drift_test.today(), 'tiny');
    IF NOT (c.sigma > 0 AND abs(c.z) < 'Infinity'::float8) THEN
        RAISE EXCEPTION 'FAIL clock floor: tiny has sigma % and z %', c.sigma, c.z;
    END IF;
    RAISE NOTICE 'ok    the clock''s resolution floors sigma when trials have no spread';

    IF (SELECT count(*) FROM bench_drift.compare(drift_test.today())) <> 15 THEN
        RAISE EXCEPTION 'FAIL coverage: expected one row per scenario of the run';
    END IF;
    RAISE NOTICE 'ok    one row per scenario of the run under test';

    IF EXISTS (SELECT 1 FROM bench_drift.compare(drift_test.today() + interval '1 hour')) THEN
        RAISE EXCEPTION 'FAIL empty: a run_at with no rows must compare to nothing';
    END IF;
    RAISE NOTICE 'ok    a run with no rows compares to nothing';
END;
$$;

\echo ''
\echo 'Drift comparison self-test passed.'

DROP SCHEMA drift_test CASCADE;
DROP SCHEMA bench_drift CASCADE;

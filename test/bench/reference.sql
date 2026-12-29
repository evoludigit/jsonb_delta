-- Is the build under test slower than a pinned reference build?
--
-- Both builds are loaded into the same server process, the reference one in the
-- schema bench_reference, and their calls alternate. Whatever changes from night
-- to night (clock speed, caches, memory layout, the state of the host) then
-- affects both, and only a difference between the builds is left. Comparing with
-- timings stored on earlier nights cannot do that: on unchanged code they moved
-- by 3 to 6%, many scenarios at once.
--
-- Load after test/bench/harness.sql and the scenario files, with the extension
-- installed and bench_reference holding the reference build's functions. The
-- SQL of the jsonb_delta arm is reused with its calls redirected, so a scenario
-- needs no change to be compared.
--
-- Tests: test/bench/reference_test.sql.

\set ON_ERROR_STOP on

-- One row per scenario per server start.
CREATE TABLE bench.reference_sample (
    start_no       int NOT NULL,
    scenario       text NOT NULL,
    reference_ms   double precision NOT NULL CHECK (reference_ms > 0),
    current_ms     double precision NOT NULL CHECK (current_ms > 0),
    PRIMARY KEY (start_no, scenario)
);

-- The mean of the middle half. The clock ticks in microseconds and some
-- scenarios take a few dozen: a median would be rounded to a whole tick.
CREATE FUNCTION bench.interquartile_mean(vals double precision[]) RETURNS double precision
LANGUAGE sql IMMUTABLE
AS $$
    SELECT avg(v)
      FROM (SELECT v, row_number() OVER (ORDER BY v) AS i, count(*) OVER () AS n
              FROM unnest(vals) v) t
     WHERE i > n / 4 AND i <= n - n / 4;
$$;

-- arm_sql with every jsonb_delta call redirected to the reference build, or NULL
-- if the arm uses a function that the reference build does not have.
CREATE FUNCTION bench.reference_sql(arm_sql text) RETURNS text
LANGUAGE plpgsql STABLE
AS $$
DECLARE
    f text;
BEGIN
    FOR f IN
        SELECT DISTINCT p.proname
          FROM pg_depend d
          JOIN pg_extension e ON e.oid = d.refobjid AND e.extname = 'jsonb_delta'
          JOIN pg_proc p ON p.oid = d.objid
         WHERE d.classid = 'pg_proc'::regclass
           AND d.refclassid = 'pg_extension'::regclass
           AND arm_sql ~ ('\m' || p.proname || '\s*\(')
    LOOP
        IF NOT EXISTS (SELECT 1 FROM pg_proc
                        WHERE pronamespace = 'bench_reference'::regnamespace AND proname = f) THEN
            RETURN NULL;
        END IF;
        arm_sql := regexp_replace(arm_sql, '\m' || f || '\s*\(', 'bench_reference.' || f || '(', 'g');
    END LOOP;
    RETURN arm_sql;
END;
$$;

-- Measure every scenario that both builds can run. Which build goes first is
-- random, differently for every server start, but balanced over every two pairs. A fixed alternation falls into step
-- with the server's own cycles: pruning the rows that rolled-back updates leave
-- behind always hit the same build, and made it look 13% slower than itself.
CREATE FUNCTION bench.sample_reference(start_no int, n_pairs int DEFAULT 24) RETURNS void
LANGUAGE plpgsql
AS $$
DECLARE
    s             bench.scenario;
    reference_arm text;
    reference_ms  double precision[];
    current_ms    double precision[];
    n_warmup      CONSTANT int := 4;
    reference_first boolean;
    i             int;
    r             double precision;
    c             double precision;
BEGIN
    PERFORM setseed(1.0 / (start_no + 1));
    FOR s IN SELECT * FROM bench.scenario ORDER BY sort_key, name LOOP
        reference_arm := bench.reference_sql(s.delta_sql);
        CONTINUE WHEN reference_arm IS NULL;
        EXECUTE s.setup_sql;
        reference_ms := '{}';
        current_ms := '{}';
        FOR i IN 1 .. n_warmup + n_pairs LOOP
            reference_first := CASE WHEN i % 2 = 1 THEN random() < 0.5 ELSE NOT reference_first END;
            IF reference_first THEN
                r := bench.trial(reference_arm);
                c := bench.trial(s.delta_sql);
            ELSE
                c := bench.trial(s.delta_sql);
                r := bench.trial(reference_arm);
            END IF;
            IF i > n_warmup THEN
                reference_ms := reference_ms || r;
                current_ms := current_ms || c;
            END IF;
        END LOOP;
        INSERT INTO bench.reference_sample
        VALUES (start_no, s.name, bench.interquartile_mean(reference_ms),
                bench.interquartile_mean(current_ms));
    END LOOP;
END;
$$;

-- Verdict per scenario: a regression when all server starts but one were slower
-- than the reference by more than threshold_pct, an improvement when all but one
-- were faster by as much. A real change shows at every start; one start in
-- seven may be disturbed without hiding it or causing an alarm.
CREATE FUNCTION bench.compare_reference(threshold_pct double precision DEFAULT 4.0)
RETURNS TABLE (
    scenario    text,
    verdict     text,
    change_pct  double precision,  -- median over the starts; positive is slower
    changes_pct double precision[] -- one per start
)
LANGUAGE sql STABLE
AS $$
    WITH change AS (
        SELECT s.scenario, s.start_no, 100 * (s.current_ms / s.reference_ms - 1) AS pct
          FROM bench.reference_sample s
    ),
    summary AS (
        SELECT c.scenario,
               percentile_cont(0.5) WITHIN GROUP (ORDER BY c.pct) AS median,
               array_agg(c.pct ORDER BY c.pct)                    AS ascending,
               array_agg(c.pct ORDER BY c.start_no)               AS by_start
          FROM change c
         GROUP BY c.scenario
    )
    SELECT s.scenario,
           CASE
               WHEN s.ascending[2] > threshold_pct                             THEN 'regression'
               WHEN s.ascending[cardinality(s.ascending) - 1] < -threshold_pct THEN 'improvement'
               ELSE 'ok'
           END,
           s.median,
           s.by_start
      FROM summary s
     ORDER BY s.scenario;
$$;

-- Tests for the comparison with a reference build in test/bench/reference.sql.
--
-- Needs jsonb_delta installed. Run from the repository root:
--   psql -v ON_ERROR_STOP=1 -f test/bench/reference_test.sql
--
-- Exit status is the result. Everything is rolled back.

\set ON_ERROR_STOP on
\set QUIET on

BEGIN;
SET LOCAL client_min_messages = warning;
CREATE EXTENSION IF NOT EXISTS jsonb_delta;
\i test/bench/harness.sql
\i test/bench/reference.sql
SET LOCAL client_min_messages = notice;

CREATE FUNCTION pg_temp.expect(label text, got text, want text) RETURNS void
LANGUAGE plpgsql
AS $$
BEGIN
    IF got IS DISTINCT FROM want THEN
        RAISE EXCEPTION 'FAIL %: got %, expected %', label, got, want;
    END IF;
    RAISE NOTICE 'ok    %', label;
END;
$$;

-- Seven server starts of one scenario, given the change in percent at each.
CREATE FUNCTION pg_temp.verdict(changes double precision[]) RETURNS text
LANGUAGE plpgsql
AS $$
DECLARE
    v text;
BEGIN
    INSERT INTO bench.reference_sample
    SELECT i, 'case', 2.0, 2.0 * (1 + c / 100) FROM unnest(changes) WITH ORDINALITY AS t(c, i);
    SELECT verdict INTO STRICT v FROM bench.compare_reference();
    DELETE FROM bench.reference_sample;
    RETURN v;
END;
$$;

\echo '=== Reference comparison self-test ==='

SELECT pg_temp.expect('identical builds are ok',
    pg_temp.verdict('{0.3,-0.8,1.1,0,-0.2,0.6,-1.4}'), 'ok');
SELECT pg_temp.expect('a 10% slowdown is a regression',
    pg_temp.verdict('{9.1,10.4,11,10,8.7,10.2,9.8}'), 'regression');
SELECT pg_temp.expect('it stays one when a single start missed it',
    pg_temp.verdict('{9.1,10.4,11,-3,8.7,10.2,9.8}'), 'regression');
SELECT pg_temp.expect('a slowdown in only some starts is ok',
    pg_temp.verdict('{12,15,0.5,11,0.1,13,14}'), 'ok');
SELECT pg_temp.expect('a consistent change below the threshold is ok',
    pg_temp.verdict('{3,3.1,2.9,3,3.2,3,3}'), 'ok');
SELECT pg_temp.expect('a 10% gain is an improvement',
    pg_temp.verdict('{-9.1,-10.4,-11,1,-8.7,-10.2,-9.8}'), 'improvement');

SELECT pg_temp.expect('the interquartile mean ignores outliers and resolves less than a tick',
    round(bench.interquartile_mean('{0.017,0.018,0.018,0.019,0.018,0.019,0.001,9}')::numeric, 5)::text, '0.01825');

CREATE SCHEMA bench_reference;
CREATE FUNCTION bench_reference.jsonb_merge_shallow(jsonb, jsonb) RETURNS jsonb
    LANGUAGE sql AS 'SELECT $1 || $2';

SELECT pg_temp.expect('every call goes to the reference build',
    bench.reference_sql('SELECT jsonb_merge_shallow(jsonb_merge_shallow (a, b), jsonb_build_object())'),
    'SELECT bench_reference.jsonb_merge_shallow(bench_reference.jsonb_merge_shallow(a, b), jsonb_build_object())');
SELECT pg_temp.expect('a function the reference build lacks cannot be compared',
    bench.reference_sql('SELECT jsonb_deep_merge(a, b)'), NULL);

SELECT bench.define(name => 'both', native_sql => 'SELECT 1', verify_sql => '',
                    delta_sql => $$SELECT jsonb_merge_shallow('{}', '{}')$$);
SELECT bench.define(name => 'new', native_sql => 'SELECT 1', verify_sql => '',
                    delta_sql => $$SELECT jsonb_deep_merge('{}', '{}')$$);
SELECT bench.sample_reference(1);
SELECT bench.sample_reference(2);
SELECT pg_temp.expect('scenarios both builds can run are sampled at every start',
    (SELECT string_agg(scenario || start_no, ',' ORDER BY scenario, start_no) FROM bench.reference_sample),
    'both1,both2');

\echo 'Reference comparison self-test passed.'
ROLLBACK;

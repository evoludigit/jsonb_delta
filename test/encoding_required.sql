-- In a database that is not UTF-8, the extension must refuse to be created or
-- updated, and every function of a version created earlier must refuse to work.
-- Run in such a database: see "Test databases that are not UTF-8" in
-- .github/workflows/test.yml.

\set ON_ERROR_STOP on

CREATE FUNCTION pg_temp.expect_refused(command text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    EXECUTE command;
    RAISE EXCEPTION 'did not refuse: %', command;
EXCEPTION WHEN feature_not_supported THEN
    IF SQLERRM <> 'jsonb_delta requires a database whose encoding is UTF8' THEN
        RAISE;
    END IF;
END $$;

SELECT pg_temp.expect_refused('CREATE EXTENSION jsonb_delta');
CREATE EXTENSION jsonb_delta VERSION '0.4.1';
SELECT pg_temp.expect_refused('ALTER EXTENSION jsonb_delta UPDATE');

DO $$
DECLARE
    calls constant text[] := ARRAY[
        $q$jsonb_apply_changeset('{"a":1}', '[]')$q$,
        $q$jsonb_array_contains_id('{"a":[]}', 'a', 'id', '1')$q$,
        $q$jsonb_array_delete_where('{"a":[]}', 'a', 'id', '1')$q$,
        $q$jsonb_array_insert_where('{"a":[]}', 'a', '{}', NULL, NULL)$q$,
        $q$jsonb_array_update_multi_row(ARRAY['{"a":[]}'::jsonb], 'a', 'id', '1', '{}')$q$,
        $q$jsonb_array_update_where('{"a":[]}', 'a', 'id', '1', '{}')$q$,
        $q$jsonb_array_update_where_batch('{"a":[]}', 'a', 'id', '[]')$q$,
        $q$jsonb_deep_merge('{}', '{}')$q$,
        $q$jsonb_delta_array_update_where_path('{"a":[]}', 'a', 'id', '1', 'b', '1')$q$,
        $q$jsonb_delta_set_path('{}', 'a', '1')$q$,
        $q$jsonb_extract_id('{"id":"1"}')$q$,
        $q$jsonb_merge_at_path('{}', '{}', '{a}')$q$,
        $q$jsonb_merge_shallow('{}', '{}')$q$,
        $q$jsonb_smart_patch_array('{"a":[]}', '{}', 'a', 'id', '1')$q$,
        $q$jsonb_smart_patch_nested('{}', '{}', '{a}')$q$,
        $q$jsonb_smart_patch_scalar('{}', '{}')$q$
    ];
    call    text;
    missing text;
BEGIN
    IF getdatabaseencoding() = 'UTF8' THEN
        RAISE EXCEPTION 'expected a database that is not UTF-8';
    END IF;

    SELECT string_agg(p.proname, ', ') INTO missing
    FROM pg_depend d
    JOIN pg_extension e ON e.oid = d.refobjid AND e.extname = 'jsonb_delta'
    JOIN pg_proc p ON p.oid = d.objid
    WHERE d.classid = 'pg_proc'::regclass
      AND NOT EXISTS (SELECT FROM unnest(calls) c WHERE starts_with(c, p.proname || '('));
    IF missing IS NOT NULL THEN
        RAISE EXCEPTION 'not tested: %', missing;
    END IF;

    FOREACH call IN ARRAY calls LOOP
        PERFORM pg_temp.expect_refused(
            'SELECT count(*) FROM (SELECT ' || call || ' AS r OFFSET 0) s WHERE r IS NOT NULL');
    END LOOP;
END $$;

\echo 'Encoding: every function refused'

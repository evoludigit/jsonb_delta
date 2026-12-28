-- Text must survive every function in a database that is not UTF-8.
-- Run in a LATIN1 database: see the "Test a LATIN1 database" step in
-- .github/workflows/test.yml. This file is pure ASCII: \u00e9 and chr(233) are "é".

\set ON_ERROR_STOP on

DO $$
DECLARE
    e    constant text  := chr(233);
    doc  constant jsonb := jsonb_build_object(
        e, e,
        'id', e,
        'o', jsonb_build_object(e, e),
        'p', jsonb_build_array(jsonb_build_object('id', e, 'v', e)));
    r    record;
    msg  text;
BEGIN
    IF getdatabaseencoding() <> 'LATIN1' THEN
        RAISE EXCEPTION 'expected a LATIN1 database, got %', getdatabaseencoding();
    END IF;

    FOR r IN
        SELECT * FROM (VALUES
            ('merge_shallow', jsonb_merge_shallow(doc, '{"x":1}'), doc || '{"x":1}'),
            ('smart_patch_scalar', jsonb_smart_patch_scalar(doc, '{"x":1}'), doc || '{"x":1}'),
            ('deep_merge', jsonb_deep_merge(doc, '{"o":{"x":"\u00e9"}}'),
                jsonb_set(doc, '{o,x}', '"\u00e9"')),
            ('merge_at_path', jsonb_merge_at_path(doc, '{"x":"\u00e9"}', '{o}'),
                jsonb_set(doc, '{o,x}', '"\u00e9"')),
            ('smart_patch_nested', jsonb_smart_patch_nested(doc, '{"x":"\u00e9"}', '{o}'),
                jsonb_set(doc, '{o,x}', '"\u00e9"')),
            ('set_path', jsonb_delta_set_path(doc, 'o.x', '"\u00e9"'),
                jsonb_set(doc, '{o,x}', '"\u00e9"')),
            ('array_update_where',
                jsonb_array_update_where(doc, 'p', 'id', '"\u00e9"', '{"x":"\u00e9"}'),
                jsonb_set(doc, '{p,0,x}', '"\u00e9"')),
            ('smart_patch_array',
                jsonb_smart_patch_array(doc, '{"x":"\u00e9"}', 'p', 'id', '"\u00e9"'),
                jsonb_set(doc, '{p,0,x}', '"\u00e9"')),
            ('array_update_where_batch',
                jsonb_array_update_where_batch(doc, 'p', 'id',
                    '[{"match_value":"\u00e9","updates":{"x":"\u00e9"}}]'),
                jsonb_set(doc, '{p,0,x}', '"\u00e9"')),
            ('array_update_where_path',
                jsonb_delta_array_update_where_path(doc, 'p', 'id', '"\u00e9"', 'x', '"\u00e9"'),
                jsonb_set(doc, '{p,0,x}', '"\u00e9"')),
            ('array_update_multi_row',
                (SELECT result FROM jsonb_array_update_multi_row(
                    ARRAY[doc], 'p', 'id', '"\u00e9"', '{"x":"\u00e9"}')),
                jsonb_set(doc, '{p,0,x}', '"\u00e9"')),
            ('array_delete_where', jsonb_array_delete_where(doc, 'p', 'id', '"\u00e9"'),
                jsonb_set(doc, '{p}', '[]')),
            ('array_insert_where', jsonb_array_insert_where(doc, 'p', '"\u00e9"', NULL, NULL),
                jsonb_set(doc, '{p,1}', '"\u00e9"')),
            ('changeset: no operations', jsonb_apply_changeset(doc, '[]'), doc),
            ('changeset: key and value',
                jsonb_apply_changeset(doc,
                    '[{"op":"set","path":["o","\u00e9\u00e9"],"value":{"\u00e9":"\u00e9"}}]'),
                jsonb_set(doc, ARRAY['o', e || e], '{"\u00e9":"\u00e9"}')),
            ('changeset: match value',
                jsonb_apply_changeset(doc,
                    '[{"op":"array_delete","path":"p","match_key":"id","match_value":"\u00e9"}]'),
                jsonb_set(doc, '{p}', '[]'))
        ) t(name, got, want)
    LOOP
        IF r.got::text IS DISTINCT FROM r.want::text THEN
            RAISE EXCEPTION '%: got %, want %', r.name, r.got, r.want;
        END IF;
    END LOOP;

    IF jsonb_extract_id(doc) IS DISTINCT FROM e THEN
        RAISE EXCEPTION 'extract_id: got %, want %', jsonb_extract_id(doc), e;
    END IF;
    IF NOT jsonb_array_contains_id(doc, 'p', 'id', '"\u00e9"') THEN
        RAISE EXCEPTION 'array_contains_id: no match on a non-ASCII value';
    END IF;

    -- A key passed as a text argument is refused rather than misread.
    BEGIN
        PERFORM jsonb_extract_id(doc, e);
        RAISE EXCEPTION 'non-ASCII text argument was accepted' USING ERRCODE = 'assert_failure';
    EXCEPTION
        WHEN assert_failure THEN RAISE;
        WHEN OTHERS THEN
            GET STACKED DIAGNOSTICS msg = MESSAGE_TEXT;
            IF msg NOT LIKE '%UTF-8%' THEN
                RAISE EXCEPTION 'unexpected error for a non-ASCII argument: %', msg;
            END IF;
    END;
END;
$$;

\echo 'LATIN1 encoding: all checks passed'

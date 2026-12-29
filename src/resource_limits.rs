//! Every call can be cancelled, and none uses memory out of proportion to its input.

#[pgrx::pg_schema]
mod tests {
    use pgrx::prelude::*;

    /// Make a query cancel pending, as `statement_timeout` does, and pass `doc` on.
    #[allow(unsafe_code, reason = "a cancel has no safe interface")]
    #[pg_extern]
    fn with_pending_cancel(doc: pgrx::JsonB) -> pgrx::JsonB {
        // SAFETY: PostgreSQL's own signal handler sets these flags at any time.
        unsafe {
            pg_sys::QueryCancelPending = 1;
            pg_sys::InterruptPending = 1;
        }
        doc
    }

    /// Reached only if the function under test returned without noticing.
    #[allow(unsafe_code, reason = "a cancel has no safe interface")]
    #[pg_extern]
    fn clear_pending_cancel(result: &str) -> bool {
        // SAFETY: as above.
        unsafe {
            pg_sys::QueryCancelPending = 0;
            pg_sys::InterruptPending = 0;
        }
        result.is_empty()
    }

    /// Whether `call` stops at a cancel that arrives just before it starts.
    /// `C` in `call` marks the document whose evaluation makes the cancel pending.
    fn is_cancelled(call: &str) -> bool {
        Spi::run(
            "CREATE OR REPLACE FUNCTION pg_temp.is_cancelled(q text) RETURNS boolean
             LANGUAGE plpgsql AS $fn$
             BEGIN
                 EXECUTE q;
                 RETURN false;
             EXCEPTION WHEN query_canceled THEN RETURN true;
             END $fn$",
        )
        .expect("helper created");
        let doc = r#"tests.with_pending_cancel('{"p":[{"id":1},{"id":2}],"o":{"a":1}}')"#;
        let query = format!(
            "SELECT tests.clear_pending_cancel(({})::text)",
            call.replace('C', doc)
        );
        Spi::get_one_with_args::<bool>("SELECT pg_temp.is_cancelled($1)", &[query.into()])
            .expect("SPI ok")
            .expect("not null")
    }

    #[pg_test]
    fn every_function_that_walks_a_document_can_be_cancelled() {
        let ignoring: Vec<_> = [
            "jsonb_merge_shallow(C, '{}')",
            "jsonb_smart_patch_scalar(C, '{}')",
            "jsonb_deep_merge(C, '{}')",
            "jsonb_merge_at_path(C, '{}', '{o}')",
            "jsonb_smart_patch_nested(C, '{}', '{o}')",
            "jsonb_delta_set_path(C, 'o.a', '1')",
            "jsonb_array_update_where(C, 'p', 'id', '1', '{}')",
            "jsonb_smart_patch_array(C, '{}', 'p', 'id', '1')",
            "jsonb_array_update_where_batch(C, 'p', 'id', '[]')",
            "jsonb_delta_array_update_where_path(C, 'p', 'id', '1', 'a', '1')",
            "jsonb_array_delete_where(C, 'p', 'id', '1')",
            "jsonb_array_insert_where(C, 'p', '1', NULL, NULL)",
            "jsonb_array_contains_id(C, 'p', 'id', '2')",
            "jsonb_apply_changeset(C, '[]')",
        ]
        .into_iter()
        .filter(|call| !is_cancelled(call))
        .collect();
        assert!(
            ignoring.is_empty(),
            "ignore a pending cancel: {ignoring:#?}"
        );
    }

    /// The first spec that matches an element wins, comparing as `jsonb` does.
    #[pg_test]
    fn batch_applies_the_first_matching_spec() {
        let result = Spi::get_one::<String>(
            r#"SELECT jsonb_array_update_where_batch(
                '{"p":[{"id":2},{"id":"2"},{"id":1.0},{"id":null},{"id":true},{"id":[1]},{"x":1},7]}',
                'p', 'id',
                '[{"match_value":2.0,"updates":{"v":"first"}},
                  {"match_value":2,"updates":{"v":"second"}},
                  {"match_value":"2","updates":{"v":"text"}},
                  {"match_value":true,"updates":{"v":"bool"}},
                  {"match_value":null,"updates":{"v":"null"}},
                  {"match_value":[1],"updates":{"v":"array"}},
                  {"match_value":1,"updates":{"v":"one"}}]')::text"#,
        )
        .expect("SPI ok")
        .expect("not null");
        assert_eq!(
            result,
            r#"{"p": [{"v": "first", "id": 2}, {"v": "text", "id": "2"}, {"v": "one", "id": 1.0}, {"v": "null", "id": null}, {"v": "bool", "id": true}, {"id": [1]}, {"x": 1}, 7]}"#
        );
    }

    /// The largest index allowed still works on its own.
    #[pg_test]
    fn one_array_can_be_padded_to_the_maximum_index() {
        for call in [
            "jsonb_delta_set_path('{}', 'a[99999]', '1')",
            r#"jsonb_apply_changeset('{}', '[{"op":"set","path":"a[99999]","value":1}]')"#,
            r#"jsonb_apply_changeset('{}', '[{"op":"increment","path":"a[99999]","by":1}]')"#,
        ] {
            let len = Spi::get_one::<i32>(&format!("SELECT jsonb_array_length({call} -> 'a')"))
                .expect("SPI ok");
            assert_eq!(len, Some(100_000), "{call}");
        }
    }

    #[pg_test(
        error = "changeset op #1: arrays would be padded with more than 100000 nulls in one call"
    )]
    fn changeset_padding_is_limited_per_call() {
        Spi::run(
            r#"SELECT jsonb_apply_changeset('{}',
                '[{"op":"set","path":"a[60000]","value":1},{"op":"set","path":"b[60000]","value":1}]')"#,
        )
        .expect("SPI ok");
    }

    #[pg_test(
        error = "changeset op #1: arrays would be padded with more than 100000 nulls in one call"
    )]
    fn changeset_increment_padding_counts_too() {
        Spi::run(
            r#"SELECT jsonb_apply_changeset('{}',
                '[{"op":"set","path":"a[60000]","value":1},{"op":"increment","path":"b[60000]","by":1}]')"#,
        )
        .expect("SPI ok");
    }

    #[pg_test(
        error = "Failed to set path 'a[60000][60000]': arrays would be padded with more than 100000 nulls in one call"
    )]
    fn set_path_padding_is_limited_per_call() {
        Spi::run("SELECT jsonb_delta_set_path('{}', 'a[60000][60000]', '1')").expect("SPI ok");
    }

    #[pg_test(error = "arrays would be padded with more than 100000 nulls in one call")]
    fn array_update_where_path_padding_is_limited_per_call() {
        Spi::run(
            r#"SELECT jsonb_delta_array_update_where_path(
                '{"p":[{"id":1}]}', 'p', 'id', '1', 'a[60000][60000].b', '1')"#,
        )
        .expect("SPI ok");
    }

    /// One large value copied into many elements: 1 MB into 1000 of them.
    #[pg_test(
        error = "changeset op #0 (array_update_all): copies of \"value\" exceed the maximum jsonb size"
    )]
    fn changeset_copies_are_limited_per_call() {
        Spi::run(
            "SELECT jsonb_apply_changeset(
                jsonb_build_object('p', (SELECT jsonb_agg('{\"id\":1}'::jsonb)
                                           FROM generate_series(1, 1000))),
                jsonb_build_array(jsonb_build_object(
                    'op', 'array_update_all', 'path', 'p', 'match_key', 'id', 'match_value', 1,
                    'value', jsonb_build_object('v', repeat('x', 1000000)))))",
        )
        .expect("SPI ok");
    }
}

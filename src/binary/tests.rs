//! Differential tests against the native `||` operator.
//!
//! Every case asserts equality with `||` rather than against a hand-written
//! expected document. That is deliberate: `||` is `PostgreSQL`'s own
//! implementation of this exact operation, so it is a stronger oracle than any
//! literal a test author would write, and it keeps the tests honest about the
//! duplicate-key and key-ordering rules this code relies on rather than
//! restating this author's belief about them.

#[pgrx::pg_schema]
mod tests {
    use pgrx::prelude::*;

    /// Assert `jsonb_merge_shallow(a, b)` matches `a || b`.
    fn assert_matches_concat(a: &str, b: &str) {
        let same = Spi::get_one::<bool>(&format!(
            "SELECT jsonb_merge_shallow('{a}'::jsonb, '{b}'::jsonb) = '{a}'::jsonb || '{b}'::jsonb"
        ))
        .expect("SPI ok")
        .expect("not null");
        assert!(same, "binary merge disagreed with `||` for {a} || {b}");
    }

    #[pg_test]
    fn matches_concat_for_disjoint_keys() {
        assert_matches_concat(r#"{"a":1}"#, r#"{"b":2}"#);
    }

    #[pg_test]
    fn source_key_wins_on_collision() {
        assert_matches_concat(r#"{"a":1,"b":2}"#, r#"{"b":9,"c":3}"#);
    }

    #[pg_test]
    fn nested_values_are_replaced_not_merged() {
        assert_matches_concat(r#"{"a":{"x":1},"b":2}"#, r#"{"a":{"y":2}}"#);
    }

    #[pg_test]
    fn arrays_pass_through_untouched() {
        assert_matches_concat(r#"{"a":[1,2,3],"b":{"c":[4]}}"#, r#"{"d":[5]}"#);
    }

    #[pg_test]
    fn empty_operands() {
        assert_matches_concat(r#"{"a":1}"#, "{}");
        assert_matches_concat("{}", r#"{"a":1}"#);
        assert_matches_concat("{}", "{}");
    }

    #[pg_test]
    fn json_null_is_a_value_not_a_deletion() {
        assert_matches_concat(r#"{"a":1}"#, r#"{"a":null}"#);
    }

    #[pg_test]
    fn non_ascii_keys_and_values() {
        assert_matches_concat(r#"{"café":1,"日本":2}"#, r#"{"café":"newé"}"#);
    }

    /// Keys are stored in a length-then-bytes order internally, so a merge that
    /// introduces keys of varying length exercises the re-sort on close.
    #[pg_test]
    fn many_keys_of_differing_length() {
        let a: String = (0..64)
            .map(|i| format!(r#""k{}":{i}"#, "x".repeat(i % 17)))
            .collect::<Vec<_>>()
            .join(",");
        let b: String = (0..64)
            .map(|i| format!(r#""k{}":{}"#, "x".repeat(i % 13), i + 1000))
            .collect::<Vec<_>>()
            .join(",");
        assert_matches_concat(&format!("{{{a}}}"), &format!("{{{b}}}"));
    }

    /// Assert a `_fast` call matches the serde function it replaces.
    fn assert_matches_serde(fast: &str, serde: &str) {
        let same = Spi::get_one::<bool>(&format!("SELECT {fast} = {serde}"))
            .expect("SPI ok")
            .expect("not null");
        assert!(
            same,
            "binary and serde implementations disagreed:\n  {fast}\n  {serde}"
        );
    }

    const DOC: &str = r#"{"posts":[{"id":1,"t":"a"},{"id":2,"t":"b"},{"id":3,"t":"c"},{"id":2,"t":"dup"}],"n":9}"#;

    #[pg_test]
    fn array_update_matches_serde() {
        for (key, upd) in [
            ("2", r#"{"t":"Z"}"#),
            ("1", r#"{"t":"Z"}"#),
            ("99", r#"{"t":"Z"}"#),
            ("2", r#"{"x":true}"#),
        ] {
            assert_matches_serde(
                &format!("jsonb_array_update_where('{DOC}','posts','id','{key}','{upd}')"),
                &format!(
                    "jsonb_array_update_where_reference('{DOC}','posts','id','{key}','{upd}')"
                ),
            );
        }
    }

    /// Only the first match is updated, even though the fixture has two id=2.
    #[pg_test]
    fn array_update_touches_only_the_first_match() {
        assert_matches_serde(
            &format!("jsonb_array_update_where('{DOC}','posts','id','2','{{\"t\":\"Z\"}}')"),
            &format!(
                "jsonb_array_update_where_reference('{DOC}','posts','id','2','{{\"t\":\"Z\"}}')"
            ),
        );
    }

    #[pg_test]
    fn array_delete_matches_serde() {
        for key in ["2", "1", "99"] {
            assert_matches_serde(
                &format!("jsonb_array_delete_where('{DOC}','posts','id','{key}')"),
                &format!("jsonb_array_delete_where_reference('{DOC}','posts','id','{key}')"),
            );
        }
    }

    /// `delete` is a no-op on a missing path, where `update` errors. The two
    /// serde functions genuinely differ here and both contracts are preserved.
    #[pg_test]
    fn delete_on_missing_path_is_a_no_op() {
        assert_matches_serde(
            &format!("jsonb_array_delete_where('{DOC}','nope','id','2')"),
            &format!("jsonb_array_delete_where_reference('{DOC}','nope','id','2')"),
        );
    }

    #[pg_test(error = "Path 'nope' does not exist in document")]
    fn update_on_missing_path_errors() {
        Spi::run("SELECT jsonb_array_update_where('{\"a\":1}','nope','id','1','{}')")
            .expect("SPI ok");
    }

    #[pg_test(error = "match_key must not be empty")]
    fn empty_match_key_is_rejected() {
        Spi::run("SELECT jsonb_array_update_where('{\"p\":[]}','p','','1','{}')").expect("SPI ok");
    }

    /// A non-object `updates` raises exactly as in serde, whether or not an
    /// element matches. The check runs after the path checks, so a missing or
    /// non-array path still reports first.
    #[pg_test]
    fn array_update_updates_errors_match_serde() {
        for (ak, mv, up) in [
            ("posts", "2", "[1,2,3]"),
            ("posts", "2", "5"),
            ("posts", "2", r#""s""#),
            ("posts", "2", "null"),
            ("posts", "2", "true"),
            ("posts", "99", "[1]"),
            ("nope", "2", "[1]"),
            ("n", "2", "[1]"),
        ] {
            assert_same_outcome(
                &format!("jsonb_array_update_where('{DOC}','{ak}','id','{mv}','{up}')"),
                &format!("jsonb_array_update_where_reference('{DOC}','{ak}','id','{mv}','{up}')"),
            );
        }
    }

    #[pg_test]
    fn text_and_uuid_match_keys() {
        let doc = r#"{"posts":[{"id":"a-1","t":"x"},{"id":"3f2a-uuid","t":"y"}]}"#;
        assert_matches_serde(
            &format!(
                r#"jsonb_array_update_where('{doc}','posts','id','"3f2a-uuid"','{{"t":"Z"}}')"#
            ),
            &format!(
                r#"jsonb_array_update_where_reference('{doc}','posts','id','"3f2a-uuid"','{{"t":"Z"}}')"#
            ),
        );
    }

    /// Numbers match by value, as `PostgreSQL` does: `'2'::jsonb = '2.0'::jsonb`
    /// is true, and containment agrees. A caller may pass `to_jsonb(2.0)` or a
    /// numeric column.
    #[pg_test]
    fn numbers_match_by_value_not_by_scale() {
        let matched = Spi::get_one::<bool>(
            r#"SELECT jsonb_array_update_where('{"p":[{"id":2,"t":"a"}]}','p','id','2.0','{"t":"Z"}')
                    = '{"p":[{"id":2,"t":"Z"}]}'::jsonb"#,
        )
        .expect("SPI ok")
        .expect("not null");
        assert!(matched, "2.0 should match an id of 2, as it does in SQL");
    }

    #[pg_test]
    fn smart_patch_scalar_matches_serde() {
        assert_matches_serde(
            r#"jsonb_smart_patch_scalar('{"a":1,"b":{"n":1}}','{"b":2,"c":3}')"#,
            r#"jsonb_smart_patch_scalar_reference('{"a":1,"b":{"n":1}}','{"b":2,"c":3}')"#,
        );
    }

    #[pg_test]
    fn smart_patch_array_matches_serde() {
        for key in ["2", "1", "99"] {
            assert_matches_serde(
                &format!(
                    "jsonb_smart_patch_array('{DOC}','{{\"t\":\"Z\"}}','posts','id','{key}')"
                ),
                &format!("jsonb_smart_patch_array_reference('{DOC}','{{\"t\":\"Z\"}}','posts','id','{key}')"),
            );
        }
    }

    #[pg_test(error = "Path 'nope' does not exist in document")]
    fn smart_patch_array_errors_on_missing_path() {
        Spi::run("SELECT jsonb_smart_patch_array('{\"a\":1}','{}','nope','id','1')")
            .expect("SPI ok");
    }

    /// A non-object `source` and a non-array path raise exactly as in serde,
    /// whether or not an element matches.
    #[pg_test]
    fn smart_patch_array_errors_match_serde() {
        for (src, ak, mv) in [
            ("[1,2,3]", "posts", "2"),
            ("5", "posts", "2"),
            ("null", "posts", "99"),
            (r#"{"t":"Z"}"#, "n", "2"),
            ("[1]", "nope", "2"),
        ] {
            assert_same_outcome(
                &format!("jsonb_smart_patch_array('{DOC}','{src}','{ak}','id','{mv}')"),
                &format!("jsonb_smart_patch_array_reference('{DOC}','{src}','{ak}','id','{mv}')"),
            );
        }
    }

    #[pg_test]
    fn contains_id_matches_serde() {
        for (path, key, val) in [
            ("posts", "id", "2"),
            ("posts", "id", "99"),
            ("nope", "id", "2"),
        ] {
            let same = Spi::get_one::<bool>(&format!(
                "SELECT jsonb_array_contains_id('{DOC}','{path}','{key}','{val}')
                      = jsonb_array_contains_id_reference('{DOC}','{path}','{key}','{val}')"
            ))
            .expect("SPI ok")
            .expect("not null");
            assert!(same, "contains_id disagreed for {path}/{key}/{val}");
        }
    }

    #[pg_test]
    fn extract_id_matches_serde() {
        for doc in [
            r#"{"id":"abc","x":1}"#,
            r#"{"id":123}"#,
            r#"{"id":true}"#,
            r#"{"id":{"n":1}}"#,
            r#"{"id":[1]}"#,
            r#"{"id":null}"#,
            r#"{"other":1}"#,
        ] {
            let same = Spi::get_one::<bool>(&format!(
                "SELECT jsonb_extract_id('{doc}','id') IS NOT DISTINCT FROM
                        jsonb_extract_id_reference('{doc}','id')"
            ))
            .expect("SPI ok")
            .expect("not null");
            assert!(same, "extract_id disagreed for {doc}");
        }
    }

    #[pg_test]
    fn batch_update_matches_serde() {
        let specs =
            r#"[{"match_value":1,"updates":{"t":"X"}},{"match_value":3,"updates":{"t":"Y"}}]"#;
        assert_matches_serde(
            &format!("jsonb_array_update_where_batch('{DOC}','posts','id','{specs}')"),
            &format!("jsonb_array_update_where_batch_reference('{DOC}','posts','id','{specs}')"),
        );
    }

    /// Every element matching a spec is updated, including duplicates -- the
    /// fixture carries two id=2 and both must change.
    #[pg_test]
    fn batch_update_hits_every_match() {
        let specs = r#"[{"match_value":2,"updates":{"t":"X"}}]"#;
        assert_matches_serde(
            &format!("jsonb_array_update_where_batch('{DOC}','posts','id','{specs}')"),
            &format!("jsonb_array_update_where_batch_reference('{DOC}','posts','id','{specs}')"),
        );
    }

    #[pg_test]
    fn batch_update_skips_malformed_specs() {
        let specs = r#"[{"match_value":1},{"nope":true},7,{"match_value":3,"updates":{"t":"Y"}}]"#;
        assert_matches_serde(
            &format!("jsonb_array_update_where_batch('{DOC}','posts','id','{specs}')"),
            &format!("jsonb_array_update_where_batch_reference('{DOC}','posts','id','{specs}')"),
        );
    }

    #[pg_test(error = "Path 'nope' does not exist in document")]
    fn batch_update_errors_on_missing_path() {
        Spi::run("SELECT jsonb_array_update_where_batch('{\"p\":[]}','nope','id','[]')")
            .expect("SPI ok");
    }

    #[pg_test(error = "updates_array must be a JSONB array")]
    fn batch_update_errors_on_non_array_specs() {
        Spi::run("SELECT jsonb_array_update_where_batch('{\"p\":[]}','p','id','{}')")
            .expect("SPI ok");
    }

    /// The scale is preserved, as `->>` does: `'{"id":1.50}'::jsonb ->> 'id'` is
    /// `1.50`.
    #[pg_test]
    fn extract_id_preserves_numeric_scale() {
        let got = Spi::get_one::<String>(r#"SELECT jsonb_extract_id('{"id":1.50}','id')"#)
            .expect("SPI ok")
            .expect("not null");
        assert_eq!(got, "1.50");
        let pg = Spi::get_one::<String>(r#"SELECT '{"id":1.50}'::jsonb ->> 'id'"#)
            .expect("SPI ok")
            .expect("not null");
        assert_eq!(got, pg, "should agree with the ->> operator");
    }

    /// The serde version reads `match_value` with `as_i64`, so text keys silently
    /// matched nothing. This is the one case where the binary version is
    /// deliberately more capable, so it is asserted directly rather than
    /// differentially.
    #[pg_test]
    fn batch_update_now_supports_text_keys() {
        let doc = r#"{"p":[{"id":"a","t":"x"},{"id":"b","t":"y"}]}"#;
        let specs = r#"[{"match_value":"b","updates":{"t":"Z"}}]"#;
        let got = Spi::get_one::<bool>(&format!(
            r#"SELECT jsonb_array_update_where_batch('{doc}','p','id','{specs}')
                    = '{{"p":[{{"id":"a","t":"x"}},{{"id":"b","t":"Z"}}]}}'::jsonb"#
        ))
        .expect("SPI ok")
        .expect("not null");
        assert!(got, "text match_value should now batch-update");
    }

    /// Run a fragment and return either its value as text or its error message.
    ///
    /// The catch happens in `plpgsql` rather than in Rust because a `PostgreSQL`
    /// error caught without a surrounding subtransaction leaves the transaction
    /// aborted, so the second case in a loop would fail for the wrong reason. A
    /// plpgsql `EXCEPTION` block opens a subtransaction, making this repeatable.
    fn outcome(sql: &str) -> String {
        Spi::run(
            "CREATE OR REPLACE FUNCTION pg_temp.outcome(q text) RETURNS text
             LANGUAGE plpgsql AS $fn$
             DECLARE r text;
             BEGIN
                 EXECUTE 'SELECT (' || q || ')::text' INTO r;
                 RETURN coalesce(r, 'NULL');
             EXCEPTION WHEN OTHERS THEN RETURN 'ERROR: ' || SQLERRM;
             END $fn$;",
        )
        .expect("helper created");
        Spi::get_one_with_args::<String>("SELECT pg_temp.outcome($1)", &[sql.into()])
            .expect("SPI ok")
            .expect("not null")
    }

    /// Compare a `_fast` call with its serde original on *both* the value and the
    /// error paths. `jsonb_merge_at_path` has three distinct failure messages that
    /// quote different slices of the path, so parity is established by running
    /// both rather than by reading the source.
    fn assert_same_outcome(fast: &str, serde: &str) {
        let (a, b) = (outcome(fast), outcome(serde));
        assert_eq!(a, b, "diverged:\n  fast:  {fast}\n  serde: {serde}");
    }

    #[pg_test]
    fn merge_at_path_matches_serde() {
        let cases = [
            (
                r#"'{"a":{"b":{"x":1}}}'"#,
                r#"'{"y":2}'"#,
                r"ARRAY['a','b']",
            ),
            (
                r#"'{"a":{"b":{"x":1}}}'"#,
                r#"'{"x":9}'"#,
                r"ARRAY['a','b']",
            ),
            (r#"'{"a":1,"u":{"n":1}}'"#, r#"'{"m":2}'"#, r"ARRAY['u']"),
            // path absent end to end: intermediates must be created
            (r"'{}'", r#"'{"x":1}'"#, r"ARRAY['a','b','c']"),
            (r#"'{"a":{}}'"#, r#"'{"x":1}'"#, r"ARRAY['a','b']"),
            // empty path merges at the root
            (r#"'{"a":1}'"#, r#"'{"b":2}'"#, r"ARRAY[]::text[]"),
            // wide objects: every off-path key must survive untouched
            (
                r#"'{"k1":1,"k2":[1,2],"a":{"z":0},"k3":{"n":1}}'"#,
                r#"'{"w":1}'"#,
                r"ARRAY['a']",
            ),
        ];
        for (t, src, path) in cases {
            assert_same_outcome(
                &format!("jsonb_merge_at_path({t},{src},{path})"),
                &format!("jsonb_merge_at_path_reference({t},{src},{path})"),
            );
        }
    }

    /// The three failure modes, compared as data. Each quotes a different slice
    /// of the path, which is exactly the kind of detail a reimplementation gets
    /// subtly wrong.
    #[pg_test]
    fn merge_at_path_error_text_matches_serde() {
        let cases = [
            // target is not an object, empty path
            (r"'[1,2]'", r#"'{"x":1}'"#, r"ARRAY[]::text[]"),
            // source is not an object
            (r#"'{"a":{}}'"#, r"'[1]'", r"ARRAY['a']"),
            // scalar blocking the last segment
            (r#"'{"a":5}'"#, r#"'{"x":1}'"#, r"ARRAY['a']"),
            // scalar blocking an intermediate segment
            (r#"'{"a":5}'"#, r#"'{"x":1}'"#, r"ARRAY['a','b']"),
            // array blocking the last segment
            (r#"'{"a":[1]}'"#, r#"'{"x":1}'"#, r"ARRAY['a']"),
            // root is a scalar with a non-empty path
            (r#"'"s"'"#, r#"'{"x":1}'"#, r"ARRAY['a']"),
            (r#"'"s"'"#, r#"'{"x":1}'"#, r"ARRAY['a','b']"),
            // deeper: scalar two levels down
            (r#"'{"a":{"b":7}}'"#, r#"'{"x":1}'"#, r"ARRAY['a','b','c']"),
        ];
        for (t, src, path) in cases {
            assert_same_outcome(
                &format!("jsonb_merge_at_path({t},{src},{path})"),
                &format!("jsonb_merge_at_path_reference({t},{src},{path})"),
            );
        }
    }

    #[pg_test]
    fn smart_patch_nested_matches_serde() {
        assert_same_outcome(
            r#"jsonb_smart_patch_nested('{"u":{"c":{"n":"A","city":"NY"}}}','{"n":"B"}',ARRAY['u','c'])"#,
            r#"jsonb_smart_patch_nested_reference('{"u":{"c":{"n":"A","city":"NY"}}}','{"n":"B"}',ARRAY['u','c'])"#,
        );
    }

    /// Deep merge across the cases that distinguish it from a shallow merge:
    /// shared object keys recurse, everything else is copied or replaced, and a
    /// non-object operand makes `source` win outright.
    #[pg_test]
    fn deep_merge_matches_serde() {
        let cases = [
            // disjoint keys
            (r#"{"a":1}"#, r#"{"b":2}"#),
            // overlapping scalar: source replaces
            (r#"{"a":1,"b":2}"#, r#"{"b":9}"#),
            // the recursion that shallow merge cannot do: "likes" must survive
            (
                r#"{"author":{"name":"A","stats":{"posts":10,"likes":5}}}"#,
                r#"{"author":{"stats":{"posts":11}}}"#,
            ),
            // object replaced by scalar, and the reverse
            (r#"{"a":{"x":1}}"#, r#"{"a":5}"#),
            (r#"{"a":5}"#, r#"{"a":{"x":1}}"#),
            // object vs array, and arrays are replaced not merged
            (r#"{"a":{"x":1}}"#, r#"{"a":[1,2]}"#),
            (r#"{"a":[1,2]}"#, r#"{"a":[3]}"#),
            // source-only key carrying a nested object through untouched
            (r#"{"a":1}"#, r#"{"b":{"c":2}}"#),
            // three levels of shared-object recursion
            (
                r#"{"a":{"b":{"c":1,"d":2}}}"#,
                r#"{"a":{"b":{"c":9,"e":3}}}"#,
            ),
            // empty operands
            (r"{}", r#"{"a":1}"#),
            (r#"{"a":1}"#, r"{}"),
            (r"{}", r"{}"),
            // non-ascii keys, with a recursion on one of them
            (
                r#"{"café":1,"日本":{"x":1}}"#,
                r#"{"café":2,"日本":{"y":2}}"#,
            ),
            // neither, or one, operand is an object: source wins wholesale
            (r"5", r#"{"a":1}"#),
            (r"[1,2]", r#"{"a":1}"#),
            (r#"{"a":1}"#, r"5"),
            (r#"{"a":1}"#, r"[1,2]"),
            (r"5", r"7"),
        ];
        for (t, s) in cases {
            assert_matches_serde(
                &format!("jsonb_deep_merge('{t}','{s}')"),
                &format!("jsonb_deep_merge_reference('{t}','{s}')"),
            );
        }
    }

    /// The binary version is the first to actually enforce the documented
    /// 1000-level depth cap. The serde original cannot reach its own guard: the
    /// argument is parsed through pgrx's `JsonB`, whose `serde_json` parse trips
    /// its ~128-level recursion limit ("recursion limit exceeded") long before
    /// `validate_depth` runs. Walking the binary form has no such parse limit,
    /// so the cap here is both the documented contract and the bound that keeps
    /// `push_deep_merged`'s recursion off the backend stack. A deliberate,
    /// pinned divergence, in the spirit of the numeric-scale ones above.
    #[pg_test]
    fn deep_merge_enforces_documented_depth_limit() {
        let out = outcome(
            r#"jsonb_deep_merge('{}',(repeat('{"a":',1001)||'1'||repeat('}',1001))::jsonb)"#,
        );
        assert_eq!(
            out,
            "ERROR: JSONB nesting too deep (max 1000, found depth 1001)"
        );
    }

    /// The flip side of the divergence: a 300-level document is past serde's
    /// parse limit but within the 1000-level cap, so the serde original errors
    /// where the binary version merges. `deep_merge(a, a) == a` for any all-object
    /// document, which is what the recursion must produce.
    #[pg_test]
    fn deep_merge_handles_depth_serde_cannot_parse() {
        let ok = Spi::get_one::<bool>(
            r#"WITH a(v) AS (SELECT (repeat('{"a":',300)||'1'||repeat('}',300))::jsonb)
               SELECT jsonb_deep_merge(v, v) = v FROM a"#,
        )
        .expect("SPI ok")
        .expect("not null");
        assert!(
            ok,
            "binary deep merge should handle depth serde cannot parse"
        );
    }

    /// Array insert across appends, array creation, and ordered insertion by
    /// integer / string / decimal keys -- including the placements that expose
    /// an off-by-one (front, back, between, equal, keyless).
    #[pg_test]
    fn array_insert_matches_serde() {
        // (target, array_path, element, sort_key_sql, sort_order_sql)
        let cases = [
            // append (no sort key)
            (
                r#"{"p":[{"id":1},{"id":2}]}"#,
                "p",
                r#"{"id":3}"#,
                "NULL",
                "NULL",
            ),
            (r#"{"p":[]}"#, "p", r#"{"id":1}"#, "NULL", "NULL"),
            // create the array when the key is absent
            (r"{}", "p", r#"{"id":1}"#, "NULL", "NULL"),
            (r#"{"a":1,"b":[9]}"#, "p", r#"{"id":1}"#, "NULL", "NULL"),
            // append a scalar element
            (r#"{"p":[1,2]}"#, "p", r"3", "NULL", "NULL"),
            // ordered insert by integer id: between, front, back, equal
            (
                r#"{"p":[{"id":1},{"id":3},{"id":5}]}"#,
                "p",
                r#"{"id":4}"#,
                "'id'",
                "'ASC'",
            ),
            (
                r#"{"p":[{"id":2},{"id":4}]}"#,
                "p",
                r#"{"id":1}"#,
                "'id'",
                "'ASC'",
            ),
            (
                r#"{"p":[{"id":2},{"id":4}]}"#,
                "p",
                r#"{"id":9}"#,
                "'id'",
                "'ASC'",
            ),
            (
                r#"{"p":[{"id":2},{"id":4}]}"#,
                "p",
                r#"{"id":4}"#,
                "'id'",
                "'ASC'",
            ),
            // descending
            (
                r#"{"p":[{"id":5},{"id":3},{"id":1}]}"#,
                "p",
                r#"{"id":4}"#,
                "'id'",
                "'DESC'",
            ),
            // string sort key (timestamps), and the NULL sort_order default (ASC)
            (
                r#"{"p":[{"c":"2025-01-01"},{"c":"2025-01-03"}]}"#,
                "p",
                r#"{"c":"2025-01-02"}"#,
                "'c'",
                "'ASC'",
            ),
            (
                r#"{"p":[{"id":1},{"id":3}]}"#,
                "p",
                r#"{"id":2}"#,
                "'id'",
                "NULL",
            ),
            // decimal sort key
            (
                r#"{"p":[{"id":1.5},{"id":3.5}]}"#,
                "p",
                r#"{"id":2.5}"#,
                "'id'",
                "'ASC'",
            ),
            // new element lacks the sort key -> append
            (
                r#"{"p":[{"id":1},{"id":3}]}"#,
                "p",
                r#"{"x":9}"#,
                "'id'",
                "'ASC'",
            ),
            // an existing element lacks the sort key -> it sorts before keyed ones
            (
                r#"{"p":[{"x":0},{"id":3}]}"#,
                "p",
                r#"{"id":2}"#,
                "'id'",
                "'ASC'",
            ),
        ];
        for (t, path, e, sk, so) in cases {
            assert_matches_serde(
                &format!("jsonb_array_insert_where('{t}','{path}','{e}',{sk},{so})"),
                &format!("jsonb_array_insert_where_reference('{t}','{path}','{e}',{sk},{so})"),
            );
        }
    }

    /// The two failure modes (non-object target, non-array value at the key)
    /// raise identical text to the serde original, across value types.
    #[pg_test]
    fn array_insert_errors_match_serde() {
        let cases = [
            (r"[1,2]", "p", r#"{"id":1}"#),
            (r"5", "p", r#"{"id":1}"#),
            (r#""s""#, "p", r#"{"id":1}"#),
            (r#"{"p":5}"#, "p", r#"{"id":1}"#),
            (r#"{"p":{"x":1}}"#, "p", r#"{"id":1}"#),
            (r#"{"p":"str"}"#, "p", r#"{"id":1}"#),
        ];
        for (t, path, e) in cases {
            assert_same_outcome(
                &format!("jsonb_array_insert_where('{t}','{path}','{e}',NULL,NULL)"),
                &format!("jsonb_array_insert_where_reference('{t}','{path}','{e}',NULL,NULL)"),
            );
        }
    }

    /// The general nested setter, compared as data across creation, padding,
    /// destructive type replacement, sibling/trailing preservation, root
    /// replacement, container values, and every parse/index error. Run through
    /// `assert_same_outcome` so a value result and an error message are both
    /// covered by one comparison.
    #[pg_test]
    fn set_path_matches_serde() {
        // (target, path, value)
        let cases = [
            // create / nested create
            (r#"{"user":{}}"#, "user.name", r#""Alice""#),
            (r"{}", "user.profile.settings.theme", r#""dark""#),
            (r#"{"a":1}"#, "b", r"2"),
            // overwrite an existing value wholesale
            (r#"{"a":{"b":1}}"#, "a", r"9"),
            (r#"{"a":{"b":1}}"#, "a.b", r"99"),
            // sibling preservation
            (r#"{"a":1,"b":{"x":1,"y":2}}"#, "b.x", r"99"),
            // destructive type replacement along the path
            (r#"{"a":5}"#, "a.b", r"9"),
            (r#"{"a":[1,2]}"#, "a.b", r"9"),
            (r#"{"a":{"x":1}}"#, "a[0]", r"9"),
            // array index: create, pad with nulls, preserve trailing
            (r#"{"items":[]}"#, "items[0]", r#""first""#),
            (r#"{"items":[]}"#, "items[3]", r"9"),
            (r#"{"a":[10,20,30]}"#, "a[1]", r"99"),
            (r#"{"a":[1,2,3,4,5]}"#, "a[2]", r"99"),
            // mixed key/index, with creation of the whole chain
            (r#"{"orders":[{}]}"#, "orders[0].id", r"5"),
            (r"{}", "a[0].b[1].c", r"7"),
            // container-typed values
            (r"{}", "a", r#"{"x":1}"#),
            (r"{}", "a", r"[1,2,3]"),
            // root itself is not the container the first segment needs
            (r"5", "a", r"9"),
            (r"[1,2]", "a", r"9"),
            (r"5", "[0]", r"9"),
            (r#"{"a":1}"#, "[0]", r"9"),
            // non-ascii key
            (r#"{"café":{}}"#, "café.日本", r"1"),
            // parse errors
            (r"{}", "a..b", r"1"),
            (r"{}", "a[]", r"1"),
            (r"{}", "a]", r"1"),
            (r"{}", "", r"1"),
            // index over the size limit
            (r"{}", "arr[200000]", r"1"),
        ];
        for (t, path, v) in cases {
            assert_same_outcome(
                &format!("jsonb_delta_set_path('{t}','{path}','{v}')"),
                &format!("jsonb_delta_set_path_reference('{t}','{path}','{v}')"),
            );
        }
    }

    /// Nested field update inside the first matched array element: the common
    /// key-terminated paths, paths that end in an index, first-match,
    /// intermediate creation, destructive type replacement, and no-match.
    #[allow(clippy::too_many_lines, reason = "the length is that of the table")]
    #[pg_test]
    fn array_update_where_path_matches_serde() {
        // (target, array_key, match_key, match_value, update_path, update_value)
        let cases = [
            (
                r#"{"users":[{"id":1,"profile":{"name":"Alice","city":"NY"}}]}"#,
                "users",
                "id",
                "1",
                "profile.name",
                r#""Bob""#,
            ),
            (
                r#"{"users":[{"id":1}]}"#,
                "users",
                "id",
                "1",
                "profile.name",
                r#""X""#,
            ),
            (r#"{"users":[{"id":1}]}"#, "users", "id", "1", "a.b.c", r"9"),
            // destructive type replacement along the path
            (
                r#"{"users":[{"id":1,"profile":5}]}"#,
                "users",
                "id",
                "1",
                "profile.name",
                r#""X""#,
            ),
            // mixed key/index path ending in a key
            (
                r#"{"users":[{"id":1,"orders":[{"id":9,"s":"new"}]}]}"#,
                "users",
                "id",
                "1",
                "orders[0].s",
                r#""shipped""#,
            ),
            // no match -> document unchanged
            (
                r#"{"users":[{"id":1}]}"#,
                "users",
                "id",
                "99",
                "profile.name",
                r#""X""#,
            ),
            // only the first of two matches is updated
            (
                r#"{"users":[{"id":1,"n":"a"},{"id":1,"n":"b"}]}"#,
                "users",
                "id",
                "1",
                "n",
                r#""Z""#,
            ),
            // container-typed update values
            (
                r#"{"users":[{"id":1}]}"#,
                "users",
                "id",
                "1",
                "meta",
                r#"{"x":1}"#,
            ),
            (
                r#"{"users":[{"id":1}]}"#,
                "users",
                "id",
                "1",
                "meta",
                r"[1,2,3]",
            ),
            // text match key
            (
                r#"{"users":[{"id":"a","x":1},{"id":"b","x":2}]}"#,
                "users",
                "id",
                r#""b""#,
                "x",
                r"9",
            ),
            // an index at the end, over absent / existing-object / existing-array
            // leaves
            (
                r#"{"users":[{"id":1}]}"#,
                "users",
                "id",
                "1",
                "a[0]",
                r#""X""#,
            ),
            (
                r#"{"users":[{"id":1,"a":{"z":1}}]}"#,
                "users",
                "id",
                "1",
                "a[0]",
                r#""X""#,
            ),
            (
                r#"{"users":[{"id":1,"a":[10,20]}]}"#,
                "users",
                "id",
                "1",
                "a[3]",
                r#""X""#,
            ),
            // non-ascii, and preservation of sibling document keys
            (
                r#"{"u":[{"id":1,"café":{}}]}"#,
                "u",
                "id",
                "1",
                "café.日本",
                r"1",
            ),
            (
                r#"{"n":9,"users":[{"id":1}],"m":[1,2]}"#,
                "users",
                "id",
                "1",
                "x",
                r"7",
            ),
        ];
        for (t, ak, mk, mv, up, uv) in cases {
            assert_same_outcome(
                &format!(
                    "jsonb_delta_array_update_where_path('{t}','{ak}','{mk}','{mv}','{up}','{uv}')"
                ),
                &format!(
                    "jsonb_delta_array_update_where_path_reference('{t}','{ak}','{mk}','{mv}','{up}','{uv}')"
                ),
            );
        }
    }

    #[pg_test]
    fn array_update_where_path_sets_an_array_element() {
        for (element, path, updated) in [
            (r#"{"id":1,"a":[1,2]}"#, "a[0]", r#"{"id":1,"a":[9,2]}"#),
            (r#"{"id":1}"#, "a[1]", r#"{"id":1,"a":[null,9]}"#),
            (r#"{"id":1,"a":[[1]]}"#, "a[0][0]", r#"{"id":1,"a":[[9]]}"#),
            (r#"{"id":1,"a":"x"}"#, "a[0]", r#"{"id":1,"a":[9]}"#),
        ] {
            let same = Spi::get_one::<bool>(&format!(
                r#"SELECT jsonb_delta_array_update_where_path(
                    '{{"u":[{element}]}}', 'u', 'id', '1', '{path}', '9') = '{{"u":[{updated}]}}'"#
            ));
            assert_eq!(same, Ok(Some(true)), "{path} in {element}");
        }
    }

    /// It would replace the element that matched by an array.
    #[pg_test(error = "Invalid update path '[0].a': it must start with a key")]
    fn array_update_where_path_must_start_with_a_key() {
        Spi::run(
            r#"SELECT jsonb_delta_array_update_where_path(
                '{"u":[{"id":1}]}', 'u', 'id', '1', '[0].a', '9')"#,
        )
        .expect("SPI ok");
    }

    #[pg_test(error = "sort_order must be 'ASC' or 'DESC', got: 'down'")]
    fn array_insert_refuses_an_unknown_sort_order() {
        Spi::run(r#"SELECT jsonb_array_insert_where('{"a":[]}', 'a', '{"n":1}', 'n', 'down')"#)
            .expect("SPI ok");
    }

    /// Every failure mode: empty match key, bad update path, missing / non-array
    /// target key, non-object target, and an over-limit parent index (validated
    /// only on a match, exactly as serde does).
    #[pg_test]
    fn array_update_where_path_errors_match_serde() {
        let cases = [
            (r#"{"users":[{"id":1}]}"#, "users", "", "1", "x", r"1"),
            (r#"{"users":[{"id":1}]}"#, "users", "id", "1", "a..b", r"1"),
            (r#"{"users":[{"id":1}]}"#, "users", "id", "1", "", r"1"),
            (r#"{"x":1}"#, "users", "id", "1", "a", r"1"),
            (r#"{"users":5}"#, "users", "id", "1", "a", r"1"),
            (r#"{"users":{"x":1}}"#, "users", "id", "1", "a", r"1"),
            (r"[1,2]", "users", "id", "1", "a", r"1"),
            (r"5", "users", "id", "1", "a", r"1"),
            (
                r#"{"users":[{"id":1}]}"#,
                "users",
                "id",
                "1",
                "a[200000].x",
                r"1",
            ),
            (
                r#"{"users":[{"id":1}]}"#,
                "users",
                "id",
                "1",
                "a[100000]",
                r"1",
            ),
            (r#"{"users":[{"id":1}]}"#, "users", "id", "1", "[0]", r"1"),
        ];
        for (t, ak, mk, mv, up, uv) in cases {
            assert_same_outcome(
                &format!(
                    "jsonb_delta_array_update_where_path('{t}','{ak}','{mk}','{mv}','{up}','{uv}')"
                ),
                &format!(
                    "jsonb_delta_array_update_where_path_reference('{t}','{ak}','{mk}','{mv}','{up}','{uv}')"
                ),
            );
        }
    }

    #[pg_test]
    fn agrees_with_the_serde_implementation_it_replaces() {
        let same = Spi::get_one::<bool>(
            r#"SELECT jsonb_merge_shallow('{"a":1,"b":{"n":1}}'::jsonb, '{"b":2,"c":3}'::jsonb)
                    = jsonb_merge_shallow_reference('{"a":1,"b":{"n":1}}'::jsonb, '{"b":2,"c":3}'::jsonb)"#,
        )
        .expect("SPI ok")
        .expect("not null");
        assert!(same, "binary merge disagreed with the serde implementation");
    }

    /// The jsonb construction shapes that PostgreSQL 19's `pushJsonbValue` rewrite
    /// touched, pinned to literal results rather than to the serde oracles: a
    /// duplicate key resolved last-wins, nested containers spliced as a VALUE or
    /// an ELEM, raw scalars pushed as a VALUE and as an ELEM, empty containers,
    /// and containers built from serde values.
    #[pg_test]
    fn builder_shapes_produce_expected_documents() {
        let cases = [
            (
                r#"jsonb_merge_shallow('{"a":1,"b":2}','{"b":{"x":[1,{}]},"c":[]}')"#,
                r#"{"a":1,"b":{"x":[1,{}]},"c":[]}"#,
            ),
            (
                r#"jsonb_smart_patch_scalar('{"a":1,"n":{"k":true}}','{"a":"x"}')"#,
                r#"{"a":"x","n":{"k":true}}"#,
            ),
            (
                r#"jsonb_delta_set_path('{"a":[1]}','a[3]','"s"')"#,
                r#"{"a":[1,null,null,"s"]}"#,
            ),
            (r"jsonb_delta_set_path('{}','a.b','1')", r#"{"a":{"b":1}}"#),
            (
                r#"jsonb_array_delete_where('{"a":[{"id":1}]}','a','id','1')"#,
                r#"{"a":[]}"#,
            ),
            (
                r#"jsonb_deep_merge('{"a":{"x":1,"y":2}}','{"a":{"y":3}}')"#,
                r#"{"a":{"x":1,"y":3}}"#,
            ),
            (
                r#"jsonb_apply_changeset('{}','[{"op":"set","path":"e","value":{"o":{},"l":[]}}]')"#,
                r#"{"e":{"o":{},"l":[]}}"#,
            ),
        ];
        for (call, expected) in cases {
            let got = Spi::get_one::<String>(&format!("SELECT {call}::text"))
                .expect("SPI ok")
                .expect("not null");
            let want = Spi::get_one::<String>(&format!("SELECT '{expected}'::jsonb::text"))
                .expect("SPI ok")
                .expect("not null");
            assert_eq!(got, want, "{call}");
        }
    }

    /// Elements unboxed from a `jsonb[]` must stay readable after the array and
    /// the SPI call that produced it are gone. pgrx's `UnboxDatum` contract
    /// requires it, because `Vec<T>` keeps elements past the array's lifetime.
    #[pg_test]
    fn unboxed_array_elements_outlive_their_array() {
        let docs = [
            r#"{"a":1}"#,
            r#"{"b":[1,2,3],"c":{"d":"x"}}"#,
            "[]",
            r#""s""#,
        ];
        let literal = docs
            .iter()
            .map(|d| format!("'{d}'::jsonb"))
            .collect::<Vec<_>>()
            .join(",");
        let elements = Spi::get_one::<Vec<crate::binary::datum::RawJsonb>>(&format!(
            "SELECT ARRAY[{literal}]"
        ))
        .expect("SPI ok")
        .expect("not null");
        assert_eq!(elements.len(), docs.len());
        for (element, expected) in elements.into_iter().zip(docs) {
            let datum = element.into_datum().expect("jsonb is never null here");
            // SAFETY: `datum` is the `jsonb` that `RawJsonb` just produced.
            #[allow(unsafe_code, reason = "from_datum is the only way to read it")]
            let read = unsafe { pgrx::JsonB::from_datum(datum, false) }.expect("not null");
            let want: serde_json::Value = serde_json::from_str(expected).expect("valid json");
            assert_eq!(read.0, want);
        }
    }

    /// Multi-row update: the whole result set must agree with the serde original,
    /// row order included, across duplicates, no-match rows, skipped NULL
    /// elements, an empty input, and a text match key.
    #[pg_test]
    fn multi_row_matches_serde() {
        // (targets_sql, array_key, match_key, match_value, updates)
        let cases = [
            (
                r#"ARRAY['{"p":[{"id":1,"n":"a"}]}','{"p":[{"id":1,"n":"b"},{"id":2}]}']::jsonb[]"#,
                "p",
                "id",
                "1",
                r#"{"x":9}"#,
            ),
            // duplicate matches in one document: only the first changes
            (
                r#"ARRAY['{"p":[{"id":1},{"id":1}]}']::jsonb[]"#,
                "p",
                "id",
                "1",
                r#"{"x":9}"#,
            ),
            // a no-match document is returned unchanged
            (
                r#"ARRAY['{"p":[{"id":5}]}','{"p":[{"id":1}]}']::jsonb[]"#,
                "p",
                "id",
                "1",
                r#"{"x":9}"#,
            ),
            // NULL elements are skipped
            (
                r#"ARRAY['{"p":[{"id":1}]}',NULL,'{"p":[{"id":1}]}']::jsonb[]"#,
                "p",
                "id",
                "1",
                r#"{"x":9}"#,
            ),
            // empty input
            (r"ARRAY[]::jsonb[]", "p", "id", "1", r#"{"x":9}"#),
            // text match key
            (
                r#"ARRAY['{"p":[{"id":"a"},{"id":"b"}]}']::jsonb[]"#,
                "p",
                "id",
                r#""b""#,
                r#"{"x":9}"#,
            ),
        ];
        for (tg, ak, mk, mv, up) in cases {
            assert_same_outcome(
                &format!("(SELECT array_agg(result) FROM jsonb_array_update_multi_row({tg},'{ak}','{mk}','{mv}','{up}'))"),
                &format!("(SELECT array_agg(result) FROM jsonb_array_update_multi_row_reference({tg},'{ak}','{mk}','{mv}','{up}'))"),
            );
        }
    }

    /// The upfront errors (bad match key, non-object updates) and the per-row
    /// errors (a document missing the array, or holding a non-array there) all
    /// raise identically.
    #[pg_test]
    fn multi_row_errors_match_serde() {
        let cases = [
            (
                r#"ARRAY['{"p":[{"id":1}]}']::jsonb[]"#,
                "p",
                "id",
                "1",
                r"5",
            ),
            (
                r#"ARRAY['{"p":[{"id":1}]}']::jsonb[]"#,
                "p",
                "",
                "1",
                r#"{"x":9}"#,
            ),
            (
                r#"ARRAY['{"p":[{"id":1}]}','{"q":1}']::jsonb[]"#,
                "p",
                "id",
                "1",
                r#"{"x":9}"#,
            ),
            (r#"ARRAY['{"p":5}']::jsonb[]"#, "p", "id", "1", r#"{"x":9}"#),
        ];
        for (tg, ak, mk, mv, up) in cases {
            assert_same_outcome(
                &format!("(SELECT array_agg(result) FROM jsonb_array_update_multi_row({tg},'{ak}','{mk}','{mv}','{up}'))"),
                &format!("(SELECT array_agg(result) FROM jsonb_array_update_multi_row_reference({tg},'{ak}','{mk}','{mv}','{up}'))"),
            );
        }
    }

    /// The coalesced changeset, every op type against the serde original: set /
    /// remove / merge / `deep_merge` / increment / array_{`update,update_all,replace`,
    /// upsert,delete,insert}, both path forms, multi-op sequences, text keys, and
    /// number scale. The two share the op logic, so exactness itself is checked
    /// against native SQL in `sql_properties`.
    #[pg_test]
    fn apply_changeset_matches_serde() {
        // (doc, ops)
        let cases = [
            // set: dot path, array-of-segments path, and an array index
            (r#"{"a":1}"#, r#"[{"op":"set","path":"b.c","value":9}]"#),
            (r#"{"a":1}"#, r#"[{"op":"set","path":["b","c"],"value":9}]"#),
            (
                r#"{"a":1}"#,
                r#"[{"op":"set","path":"items[0]","value":"x"}]"#,
            ),
            // remove: key, index, and an absent no-op
            (r#"{"a":1,"b":2}"#, r#"[{"op":"remove","path":"a"}]"#),
            (r#"{"a":[1,2,3]}"#, r#"[{"op":"remove","path":"a[1]"}]"#),
            (r#"{"a":1}"#, r#"[{"op":"remove","path":"nope"}]"#),
            // merge (shallow), deep_merge, and empty-path merge at root
            (
                r#"{"a":{"x":1,"y":2}}"#,
                r#"[{"op":"merge","path":"a","value":{"x":9}}]"#,
            ),
            (
                r#"{"a":{"x":1,"n":{"p":1,"q":2}}}"#,
                r#"[{"op":"deep_merge","path":"a","value":{"n":{"p":9}}}]"#,
            ),
            (r#"{"x":1}"#, r#"[{"op":"merge","value":{"y":2}}]"#),
            // increment: integer, float, and an absent counter (starts at 0)
            (r#"{"n":5}"#, r#"[{"op":"increment","path":"n","by":3}]"#),
            (r#"{"n":5}"#, r#"[{"op":"increment","path":"n","by":2.5}]"#),
            (r"{}", r#"[{"op":"increment","path":"c","by":1}]"#),
            // array ops
            (
                r#"{"p":[{"id":1,"n":"a"},{"id":2,"n":"b"},{"id":1,"n":"c"}]}"#,
                r#"[{"op":"array_update","path":"p","match_key":"id","match_value":1,"value":{"n":"Z"}}]"#,
            ),
            (
                r#"{"p":[{"id":1},{"id":1}]}"#,
                r#"[{"op":"array_update_all","path":"p","match_key":"id","match_value":1,"value":{"n":"Z"}}]"#,
            ),
            (
                r#"{"p":[{"id":1,"n":"a"}]}"#,
                r#"[{"op":"array_replace","path":"p","match_key":"id","match_value":1,"value":{"id":1,"x":9}}]"#,
            ),
            (
                r#"{"p":[{"id":1}]}"#,
                r#"[{"op":"array_upsert","path":"p","match_key":"id","match_value":2,"value":{"id":2,"new":true}}]"#,
            ),
            (
                r#"{"p":[{"id":1}]}"#,
                r#"[{"op":"array_upsert","path":"p","match_key":"id","match_value":1,"value":{"z":9}}]"#,
            ),
            (
                r#"{"p":[{"id":1},{"id":2}]}"#,
                r#"[{"op":"array_delete","path":"p","match_key":"id","match_value":1}]"#,
            ),
            (
                r#"{"p":[{"id":1}]}"#,
                r#"[{"op":"array_insert","path":"p","value":{"id":2}}]"#,
            ),
            (
                r#"{"p":[{"c":1},{"c":3}]}"#,
                r#"[{"op":"array_insert","path":"p","value":{"c":2},"sort_key":"c","sort_order":"ASC"}]"#,
            ),
            // multi-op coalescing in a single call
            (
                r#"{"stats":{"count":10},"posts":[{"id":1}]}"#,
                r#"[{"op":"increment","path":"stats.count","by":1},{"op":"array_insert","path":"posts","value":{"id":2}},{"op":"set","path":"updated","value":true}]"#,
            ),
            // number scale
            (r#"{"price":1.50,"qty":2}"#, r"[]"),
            (
                r#"{"price":1.50}"#,
                r#"[{"op":"set","path":"x","value":1}]"#,
            ),
            (
                r#"{"a":-5,"b":0,"big":9007199254740993}"#,
                r#"[{"op":"set","path":"c","value":1}]"#,
            ),
            // text match key
            (
                r#"{"p":[{"id":"a"},{"id":"b"}]}"#,
                r#"[{"op":"array_update","path":"p","match_key":"id","match_value":"b","value":{"x":9}}]"#,
            ),
            // a non-object document, replaced wholesale by a root set
            (r"5", r#"[{"op":"set","path":"","value":{"a":1}}]"#),
        ];
        for (doc, ops) in cases {
            assert_same_outcome(
                &format!("jsonb_apply_changeset('{doc}','{ops}')"),
                &format!("jsonb_apply_changeset_reference('{doc}','{ops}')"),
            );
        }
    }

    /// Every malformed changeset raises identically: unknown op, missing op /
    /// value fields, a non-object op, a non-array ops argument, a wrong-typed
    /// increment, a non-object merge value, and an integer overflow.
    #[pg_test]
    fn apply_changeset_errors_match_serde() {
        let cases = [
            (r#"{"a":1}"#, r#"[{"op":"nonsense","path":"a"}]"#),
            (r#"{"a":1}"#, r#"[{"path":"a"}]"#),
            (r#"{"a":1}"#, r#"[{"op":"set","path":"a"}]"#),
            (r#"{"a":1}"#, r"[5]"),
            (r#"{"a":1}"#, r"{}"),
            (r#"{"a":1}"#, r#"[{"op":"increment","path":"a","by":"x"}]"#),
            (
                r#"{"a":{"x":1}}"#,
                r#"[{"op":"merge","path":"a","value":5}]"#,
            ),
            (
                r#"{"a":9223372036854775807}"#,
                r#"[{"op":"increment","path":"a","by":1}]"#,
            ),
        ];
        for (doc, ops) in cases {
            assert_same_outcome(
                &format!("jsonb_apply_changeset('{doc}','{ops}')"),
                &format!("jsonb_apply_changeset_reference('{doc}','{ops}')"),
            );
        }
    }

    #[pg_test]
    fn apply_changeset_mixed() {
        let result = Spi::get_one::<pgrx::JsonB>(
            r#"SELECT jsonb_apply_changeset(
                 '{"posts":[{"id":"a","t":"x"},{"id":2,"t":"y"}],"stats":{"n":1}}'::jsonb,
                 '[{"op":"array_update","path":"posts","match_key":"id","match_value":"a","value":{"t":"X"}},
                   {"op":"array_delete","path":"posts","match_key":"id","match_value":2},
                   {"op":"increment","path":"stats.n","by":41}]'::jsonb)"#,
        )
        .expect("SPI ok")
        .expect("non-null");
        assert_eq!(
            result.0,
            serde_json::json!({"posts":[{"id":"a","t":"X"}],"stats":{"n":42}})
        );
    }

    #[pg_test]
    fn apply_changeset_upsert_insert_creates_array() {
        let result = Spi::get_one::<pgrx::JsonB>(
            r#"SELECT jsonb_apply_changeset(
                 '{}'::jsonb,
                 '[{"op":"array_upsert","path":"posts","match_key":"id","match_value":"u2",
                    "value":{"id":"u2","t":"fresh"}}]'::jsonb)"#,
        )
        .expect("SPI ok")
        .expect("non-null");
        assert_eq!(
            result.0,
            serde_json::json!({"posts":[{"id":"u2","t":"fresh"}]})
        );
    }

    #[pg_test(error = "changeset op #0 has unknown op type: nope")]
    fn apply_changeset_unknown_op_errors() {
        Spi::run(r#"SELECT jsonb_apply_changeset('{}'::jsonb, '[{"op":"nope"}]'::jsonb)"#).unwrap();
    }

    /// A document read from a table may be compressed, stored out of line, or have a
    /// short header that leaves it unaligned. All of them must read as the original.
    #[pg_test]
    fn every_form_of_storage_gives_the_same_result() {
        Spi::run(
            "CREATE TEMP TABLE stored (form text, misalign bool, doc jsonb);
             ALTER TABLE stored ALTER doc SET STORAGE EXTERNAL;
             INSERT INTO stored SELECT 'out of line', true, large FROM (
                 SELECT jsonb_build_object('items', jsonb_agg(
                     jsonb_build_object('id', i, 'v', repeat('x', 50)))) AS large
                 FROM generate_series(1, 200) i) d;
             ALTER TABLE stored ALTER doc SET STORAGE EXTENDED;
             INSERT INTO stored SELECT 'compressed', true, (doc::text)::jsonb FROM stored;
             INSERT INTO stored VALUES
                 ('short header', true, '{\"items\": [{\"id\": 1}, {\"id\": 2.50}]}');",
        )
        .expect("SPI ok");
        let forms = Spi::get_one::<String>(
            "SELECT string_agg(form, ', ' ORDER BY form) FROM stored WHERE CASE form
                 WHEN 'out of line' THEN pg_column_compression(doc) IS NULL
                                     AND pg_column_size(doc) > 8192
                 WHEN 'compressed' THEN pg_column_compression(doc) IS NOT NULL
                 ELSE pg_column_size(doc) < 127 END",
        )
        .expect("SPI ok");
        assert_eq!(
            forms.as_deref(),
            Some("compressed, out of line, short header"),
            "the table does not hold the forms this test is about"
        );

        for call in [
            "jsonb_apply_changeset(D, '[{\"op\":\"set\",\"path\":\"a\",\"value\":1}]')",
            "jsonb_array_contains_id(D, 'items', 'id', '2')",
            "jsonb_array_delete_where(D, 'items', 'id', '2')",
            "jsonb_array_insert_where(D, 'items', D, 'id', 'ASC')",
            "jsonb_array_update_multi_row(ARRAY[D, D], 'items', 'id', '2', D)",
            "jsonb_array_update_where(D, 'items', 'id', '2', D)",
            "jsonb_array_update_where_batch(D, 'items', 'id',
                 jsonb_build_array(jsonb_build_object('match_value', 2, 'updates', D)))",
            "jsonb_deep_merge(D, D)",
            "jsonb_delta_array_update_where_path(D, 'items', 'id', '2', 'a.b', D)",
            "jsonb_delta_set_path(D, 'items[1].id', D)",
            "jsonb_extract_id(D, 'items')",
            "jsonb_merge_at_path(D, D, '{a,b}')",
            "jsonb_merge_shallow(D, D)",
            "jsonb_smart_patch_array(D, D, 'items', 'id', '2')",
            "jsonb_smart_patch_nested(D, D, '{a}')",
            "jsonb_smart_patch_scalar(D, D)",
        ] {
            // Text and back makes a plain copy in memory.
            let same = Spi::get_one::<bool>(&format!(
                "SELECT bool_and((SELECT array_agg(r::text) FROM {} r)
                     IS NOT DISTINCT FROM (SELECT array_agg(r::text) FROM {} r))
                 FROM stored",
                call.replace('D', "stored.doc"),
                call.replace('D', "(stored.doc::text::jsonb)"),
            ))
            .expect("SPI ok");
            assert_eq!(same, Some(true), "{call}");
        }
    }
}

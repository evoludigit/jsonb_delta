//! What every exported function does with NULL, with JSON of the wrong type and
//! with deeply nested documents, for each of its arguments.
//!
//! The table is the contract. A changed line is a behaviour change: it needs a
//! CHANGELOG entry, and `docs/api-reference.md` must keep saying the same.

#[cfg(any(test, feature = "pg_test"))]
#[pgrx::pg_schema]
mod tests {
    use pgrx::prelude::*;

    const DOC: &str = r#"'{"items":[{"id":1}],"o":{}}'::jsonb"#;
    const OBJECT: &str = r#"'{"x":2}'::jsonb"#;
    const ONE: &str = "'1'::jsonb";

    /// Every exported function, with a valid call: argument names and SQL.
    const CALLS: [(&str, &[(&str, &str)]); 16] = [
        (
            "jsonb_apply_changeset",
            &[
                ("doc", DOC),
                ("ops", r#"'[{"op":"set","path":"o","value":1}]'::jsonb"#),
            ],
        ),
        (
            "jsonb_array_contains_id",
            &[
                ("data", DOC),
                ("array_path", "'items'"),
                ("id_key", "'id'"),
                ("id_value", ONE),
            ],
        ),
        (
            "jsonb_array_delete_where",
            &[
                ("target", DOC),
                ("array_path", "'items'"),
                ("match_key", "'id'"),
                ("match_value", ONE),
            ],
        ),
        (
            "jsonb_array_insert_where",
            &[
                ("target", DOC),
                ("array_path", "'items'"),
                ("new_element", r#"'{"id":0}'::jsonb"#),
                ("sort_key", "'id'"),
                ("sort_order", "'ASC'"),
            ],
        ),
        (
            "jsonb_array_update_multi_row",
            &[
                ("targets", r#"ARRAY['{"items":[{"id":1}]}'::jsonb]"#),
                ("array_path", "'items'"),
                ("match_key", "'id'"),
                ("match_value", ONE),
                ("updates", OBJECT),
            ],
        ),
        (
            "jsonb_array_update_where",
            &[
                ("target", DOC),
                ("array_path", "'items'"),
                ("match_key", "'id'"),
                ("match_value", ONE),
                ("updates", OBJECT),
            ],
        ),
        (
            "jsonb_array_update_where_batch",
            &[
                ("target", DOC),
                ("array_path", "'items'"),
                ("match_key", "'id'"),
                (
                    "updates_array",
                    r#"'[{"match_value":1,"updates":{"x":2}}]'::jsonb"#,
                ),
            ],
        ),
        ("jsonb_deep_merge", &[("target", DOC), ("source", OBJECT)]),
        (
            "jsonb_delta_array_update_where_path",
            &[
                ("target", DOC),
                ("array_key", "'items'"),
                ("match_key", "'id'"),
                ("match_value", ONE),
                ("update_path", "'a.b'"),
                ("update_value", OBJECT),
            ],
        ),
        (
            "jsonb_delta_set_path",
            &[("target", DOC), ("path", "'o.x'"), ("value", OBJECT)],
        ),
        ("jsonb_extract_id", &[("data", DOC), ("key", "'id'")]),
        (
            "jsonb_merge_at_path",
            &[("target", DOC), ("source", OBJECT), ("path", "ARRAY['o']")],
        ),
        (
            "jsonb_merge_shallow",
            &[("target", DOC), ("source", OBJECT)],
        ),
        (
            "jsonb_smart_patch_array",
            &[
                ("target", DOC),
                ("source", OBJECT),
                ("array_path", "'items'"),
                ("match_key", "'id'"),
                ("match_value", ONE),
            ],
        ),
        (
            "jsonb_smart_patch_nested",
            &[("target", DOC), ("source", OBJECT), ("path", "ARRAY['o']")],
        ),
        (
            "jsonb_smart_patch_scalar",
            &[("target", DOC), ("source", OBJECT)],
        ),
    ];

    /// `value` nested `levels` deep in the way that keeps the argument valid.
    fn deepened(argument: &str, value: &str, levels: usize) -> String {
        // Levels that the wrapping below adds.
        let nested = |around: usize| {
            let n = levels - around;
            format!(r#"(repeat('{{"a":',{n})||'1'||repeat('}}',{n}))::jsonb"#)
        };
        match argument {
            "ops" => format!(
                r"jsonb_build_array(jsonb_build_object('op','set','path','o','value',{}))",
                nested(2)
            ),
            "updates_array" => format!(
                r"jsonb_build_array(jsonb_build_object('match_value',1,'updates',{}))",
                nested(2)
            ),
            "targets" => format!(
                r#"ARRAY['{{"items":[{{"id":1}}]}}'::jsonb || jsonb_build_object('deep',{})]"#,
                nested(1)
            ),
            "match_value" | "id_value" => nested(0),
            _ => format!("({value} || jsonb_build_object('deep',{}))", nested(1)),
        }
    }

    /// Call `function` with argument number `replaced` set to `sql`. Returns the
    /// result, or the error message.
    fn outcome(function: &str, args: &[(&str, &str)], replaced: usize, sql: &str) -> String {
        let args: Vec<_> = args
            .iter()
            .enumerate()
            .map(|(i, (_, valid))| if i == replaced { sql } else { valid })
            .collect();
        Spi::get_one_with_args::<String>(
            "SELECT pg_temp.outcome($1)",
            &[format!("SELECT r::text FROM {function}({}) r", args.join(",")).into()],
        )
        .expect("SPI ok")
        .expect("not null")
    }

    fn table() -> String {
        Spi::run(
            "CREATE FUNCTION pg_temp.outcome(q text) RETURNS text LANGUAGE plpgsql AS $fn$
             DECLARE r text;
             BEGIN
                 EXECUTE q INTO r;
                 RETURN coalesce(r, 'NULL');
             EXCEPTION WHEN OTHERS THEN RETURN 'ERROR: ' || SQLERRM;
             END $fn$;",
        )
        .expect("helper created");

        let mut lines = Vec::new();
        for (function, args) in CALLS {
            lines.push(function.to_string());
            for (i, (name, valid)) in args.iter().enumerate() {
                let is_json = valid.contains("jsonb");
                let cast = match *name {
                    "targets" => "jsonb[]",
                    "path" if valid.starts_with("ARRAY") => "text[]",
                    _ if is_json => "jsonb",
                    _ => "text",
                };
                let call = |sql: &str| outcome(function, args, i, sql);
                lines.push(format!("  {name}"));
                lines.push(format!("    NULL: {}", call(&format!("NULL::{cast}"))));
                if !is_json {
                    continue;
                }
                if *name != "targets" {
                    for wrong in ["5", "[1]"] {
                        lines.push(format!(
                            "    {wrong}: {}",
                            call(&format!("'{wrong}'::jsonb"))
                        ));
                    }
                }
                for levels in [1000, 1001, 5000] {
                    let result = call(&deepened(name, valid, levels));
                    let result = if result.starts_with("ERROR") {
                        &result
                    } else {
                        "ok"
                    };
                    lines.push(format!("    {levels} levels: {result}"));
                }
            }
        }
        lines.join("\n")
    }

    /// The error that `sql` raises, or an empty string.
    fn error_of(sql: &str) -> String {
        Spi::run(
            "CREATE OR REPLACE FUNCTION pg_temp.error_of(q text) RETURNS text
             LANGUAGE plpgsql AS $fn$
             BEGIN EXECUTE q; RETURN '';
             EXCEPTION WHEN OTHERS THEN RETURN SQLERRM; END $fn$;",
        )
        .expect("helper created");
        Spi::get_one_with_args::<String>("SELECT pg_temp.error_of($1)", &[sql.into()])
            .expect("SPI ok")
            .expect("not null")
    }

    /// Without a limit, a few thousand segments overflow the stack, which
    /// terminates every session of the server.
    #[pg_test]
    fn long_path_arrays_are_refused() {
        for function in ["jsonb_merge_at_path", "jsonb_smart_patch_nested"] {
            let call = |n: usize| {
                error_of(&format!(
                    r#"SELECT {function}('{{}}', '{{"x":1}}', array_fill('a'::text, ARRAY[{n}]))"#
                ))
            };
            assert_eq!(call(1000), "");
            for n in [1001, 100_000] {
                assert_eq!(call(n), "Invalid path: path has more than 1000 segments");
            }
        }
    }

    #[pg_test]
    fn null_path_elements_are_refused() {
        for function in ["jsonb_merge_at_path", "jsonb_smart_patch_nested"] {
            assert_eq!(
                error_of(&format!(
                    r#"SELECT {function}('{{}}', '{{"x":1}}', ARRAY['a', NULL, 'b'])"#
                )),
                "path element at position 2 is null"
            );
        }
    }

    /// The deepest document a changeset can build: the longest path, ending in
    /// the deepest value.
    #[pg_test]
    fn the_deepest_changeset_result_can_be_built() {
        let depth = Spi::get_one::<i64>(
            r#"SELECT count(*) FROM regexp_matches(
                 jsonb_apply_changeset('{}', jsonb_build_array(jsonb_build_object(
                     'op', 'deep_merge',
                     'path', to_jsonb(array_fill('a'::text, ARRAY[1000])),
                     'value', (repeat('{"a":', 998) || '1' || repeat('}', 998))::jsonb
                 )))::text, '\{', 'g')"#,
        )
        .expect("SPI ok");
        assert_eq!(depth, Some(1998));
    }

    #[pg_test]
    fn errors_do_not_echo_long_arguments() {
        let long = "repeat('k', 10000)";
        for call in [
            format!("jsonb_array_update_where('{{}}', {long}, 'id', '1', '{{}}')"),
            format!("jsonb_array_update_where_batch('{{}}', {long}, 'id', '[]')"),
            format!("jsonb_array_update_multi_row(ARRAY['{{}}'::jsonb], {long}, 'id', '1', '{{}}')"),
            format!("jsonb_smart_patch_array('{{}}', '{{}}', {long}, 'id', '1')"),
            format!("jsonb_array_insert_where(jsonb_build_object({long}, 1), {long}, '1', NULL, NULL)"),
            format!("jsonb_delta_array_update_where_path('{{}}', {long}, 'id', '1', 'a', '1')"),
            format!("jsonb_delta_array_update_where_path('{{}}', 'a', 'id', '1', {long}, '1')"),
            format!("jsonb_delta_set_path('{{}}', {long}, '1')"),
            format!("jsonb_merge_at_path(jsonb_build_object({long}, 1), '{{}}', ARRAY[{long}])"),
            format!("jsonb_merge_at_path('5', '{{}}', ARRAY[{long}, 'a'])"),
            format!("jsonb_apply_changeset('{{}}', jsonb_build_array(jsonb_build_object('op', {long})))"),
        ] {
            let error = error_of(&format!("SELECT {call}"));
            assert!((1..=300).contains(&error.len()), "{call}: {} bytes", error.len());
        }
    }

    #[pg_test]
    fn every_argument_follows_the_documented_rules() {
        assert_eq!(table(), include_str!("argument_rules.txt").trim_end());
    }
}

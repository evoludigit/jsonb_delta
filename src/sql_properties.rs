//! Properties of the exported SQL functions over generated documents.
//!
//! These run inside `PostgreSQL`, against the functions that ship, and use
//! native SQL as the oracle wherever it can express the same operation. The
//! generator is seeded, so a failure names the case and is reproducible.
//!
//! `QuickCheck` is a dev-dependency and is not available to the extension library
//! that `cargo pgrx test` loads into the server, hence the small generator here.

#[pgrx::pg_schema]
mod tests {
    use pgrx::prelude::*;

    /// The cases to check per property: 300, or as many as `JSONB_DELTA_CASES`
    /// says, numbered from `JSONB_DELTA_SEED`. Long runs set both.
    fn cases() -> std::ops::Range<u64> {
        let setting = |name, default| {
            std::env::var(name).map_or(default, |text| {
                text.parse()
                    .unwrap_or_else(|_| panic!("{name} must be a whole number, not {text}"))
            })
        };
        let first: u64 = setting("JSONB_DELTA_SEED", 0);
        first..first + setting("JSONB_DELTA_CASES", 300)
    }

    /// `SplitMix64`: tiny, seedable, and good enough to pick test data.
    struct Rng(u64);

    impl Rng {
        const fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        const fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }

        fn pick(&mut self, options: &[&'static str]) -> &'static str {
            let n = u64::try_from(options.len()).expect("small slice");
            options[usize::try_from(self.below(n)).expect("small index")]
        }
    }

    /// Few distinct keys, so that generated documents collide often.
    const KEYS: [&str; 6] = [
        r#""a""#,
        r#""b""#,
        r#""id""#,
        r#""""#,
        r#""clé""#,
        r#""日本""#,
    ];

    const SCALARS: [&str; 14] = [
        "null",
        "true",
        "false",
        "0",
        "1",
        "1.0",
        "-1.50",
        "99999999999999999999",
        "0.1234567890123456789",
        "1e400",
        r#""""#,
        r#""x""#,
        r#""é \" \\ \n""#,
        r#""日本""#,
    ];

    /// Values for the match key: equal numbers at different scales, repeated often.
    const IDS: [&str; 6] = ["1", "1.0", "2", "3", r#""1""#, "null"];

    fn value(rng: &mut Rng, depth: u32) -> String {
        match rng.below(if depth == 0 { 4 } else { 8 }) {
            0..=3 => rng.pick(&SCALARS).to_owned(),
            4 | 5 => {
                let items: Vec<_> = (0..rng.below(4)).map(|_| value(rng, depth - 1)).collect();
                format!("[{}]", items.join(","))
            }
            _ => object(rng, depth - 1),
        }
    }

    fn object(rng: &mut Rng, depth: u32) -> String {
        let pairs: Vec<_> = (0..rng.below(5))
            .map(|_| format!("{}:{}", rng.pick(&KEYS), value(rng, depth)))
            .collect();
        format!("{{{}}}", pairs.join(","))
    }

    /// `{"items": [...]}` whose elements mostly carry an `id`, with duplicates.
    fn document_with_items(rng: &mut Rng) -> String {
        let items: Vec<_> = (0..rng.below(8))
            .map(|_| match rng.below(5) {
                0 => value(rng, 1),
                _ => format!(r#"{{"id":{},"v":{}}}"#, rng.pick(&IDS), value(rng, 1)),
            })
            .collect();
        format!(
            r#"{{"items":[{}],"other":{}}}"#,
            items.join(","),
            value(rng, 2)
        )
    }

    /// Run `sql`, a boolean over text arguments, for every generated case.
    fn holds(name: &str, sql: &str, mut generate: impl FnMut(&mut Rng) -> Vec<String>) {
        for seed in cases() {
            let args = generate(&mut Rng(seed));
            let datums: Vec<_> = args.iter().map(|a| a.as_str().into()).collect();
            let result = Spi::get_one_with_args::<bool>(sql, &datums).expect("SPI ok");
            assert_eq!(
                result,
                Some(true),
                "{name} does not hold for case {seed}: {args:?}"
            );
        }
    }

    #[pg_test]
    fn property_shallow_merge_is_native_concatenation() {
        holds(
            "merge_shallow(a, b) = a || b",
            "SELECT jsonb_merge_shallow($1::jsonb, $2::jsonb)::text
                  = ($1::jsonb || $2::jsonb)::text",
            |rng| vec![object(rng, 3), object(rng, 3)],
        );
    }

    #[pg_test]
    fn property_shallow_merge_is_associative() {
        holds(
            "merge(merge(a, b), c) = merge(a, merge(b, c))",
            "SELECT jsonb_merge_shallow(jsonb_merge_shallow($1::jsonb, $2::jsonb), $3::jsonb)::text
                  = jsonb_merge_shallow($1::jsonb, jsonb_merge_shallow($2::jsonb, $3::jsonb))::text",
            |rng| vec![object(rng, 2), object(rng, 2), object(rng, 2)],
        );
    }

    #[pg_test]
    fn property_deep_merge_with_itself_or_nothing_is_identity() {
        holds(
            "deep_merge(a, a) = deep_merge(a, {}) = deep_merge({}, a) = a",
            "SELECT jsonb_deep_merge($1::jsonb, $1::jsonb)::text = $1::jsonb::text
                AND jsonb_deep_merge($1::jsonb, '{}')::text = $1::jsonb::text
                AND jsonb_deep_merge('{}', $1::jsonb)::text = $1::jsonb::text",
            |rng| vec![object(rng, 3)],
        );
    }

    /// Exactly the first matching element goes; everything else is untouched.
    #[pg_test]
    fn property_delete_removes_only_the_first_match() {
        holds(
            "array_delete_where removes only the first match",
            "WITH e AS (
                 SELECT v, n FROM jsonb_array_elements($1::jsonb -> 'items') WITH ORDINALITY t(v, n)
             ), hit AS (
                 SELECT min(n) AS n FROM e WHERE jsonb_typeof(v) = 'object' AND v -> 'id' = $2::jsonb
             )
             SELECT jsonb_array_delete_where($1::jsonb, 'items', 'id', $2::jsonb)::text
                  = jsonb_set($1::jsonb, '{items}', coalesce(
                        (SELECT jsonb_agg(v ORDER BY e.n) FROM e, hit
                          WHERE e.n IS DISTINCT FROM hit.n), '[]'))::text",
            |rng| vec![document_with_items(rng), rng.pick(&IDS).to_owned()],
        );
    }

    /// Exactly the first matching element is merged; everything else is untouched.
    #[pg_test]
    fn property_update_changes_only_the_first_match() {
        holds(
            "array_update_where changes only the first match",
            "WITH e AS (
                 SELECT v, n FROM jsonb_array_elements($1::jsonb -> 'items') WITH ORDINALITY t(v, n)
             ), hit AS (
                 SELECT min(n) AS n FROM e WHERE jsonb_typeof(v) = 'object' AND v -> 'id' = $2::jsonb
             )
             SELECT jsonb_array_update_where($1::jsonb, 'items', 'id', $2::jsonb, $3::jsonb)::text
                  = jsonb_set($1::jsonb, '{items}', coalesce(
                        (SELECT jsonb_agg(CASE WHEN e.n = hit.n THEN v || $3::jsonb ELSE v END
                                          ORDER BY e.n) FROM e, hit), '[]'))::text",
            |rng| {
                vec![
                    document_with_items(rng),
                    rng.pick(&IDS).to_owned(),
                    object(rng, 2),
                ]
            },
        );
    }

    #[pg_test]
    fn property_ordered_insert_keeps_the_array_sorted() {
        holds(
            "array_insert_where keeps the array sorted",
            "WITH doc AS (
                 SELECT jsonb_build_object('items', coalesce(
                     jsonb_agg(jsonb_build_object('v', n) ORDER BY n), '[]')) AS d
                   FROM unnest($1::int[]) n
             )
             SELECT jsonb_array_insert_where(d, 'items', jsonb_build_object('v', $2::int), 'v', 'ASC')
                  = jsonb_build_object('items',
                        (SELECT jsonb_agg(jsonb_build_object('v', n) ORDER BY n)
                           FROM unnest($1::int[] || $2::int) n))
               FROM doc",
            |rng| {
                let numbers: Vec<_> = (0..rng.below(12))
                    .map(|_| (i64::try_from(rng.below(41)).expect("small") - 20).to_string())
                    .collect();
                let new = i64::try_from(rng.below(41)).expect("small") - 20;
                vec![format!("{{{}}}", numbers.join(",")), new.to_string()]
            },
        );
    }

    /// Numbers that `f64` rounds, overflows or reformats.
    const NUMBERS: [&str; 16] = [
        "0",
        "-0",
        "1",
        "1.0",
        "1.50",
        "-1.5",
        "0.1",
        "0.2",
        "9007199254740993",
        "9223372036854775807",
        "-9223372036854775808",
        "99999999999999999999",
        "12345678901234567890.123",
        "-0.00000000000000000000000001",
        "1e400",
        "1e-400",
    ];

    #[pg_test]
    fn property_empty_changeset_is_identity() {
        holds(
            "apply_changeset(doc, []) = doc",
            "SELECT jsonb_apply_changeset($1::jsonb, '[]')::text = $1::jsonb::text",
            |rng| vec![value(rng, 4)],
        );
    }

    /// The document and the new value are both stored exactly.
    #[pg_test]
    fn property_changeset_set_is_native_jsonb_set() {
        holds(
            "changeset set = jsonb_set",
            "SELECT jsonb_apply_changeset($1::jsonb, jsonb_build_array(jsonb_build_object(
                        'op', 'set', 'path', jsonb_build_array('b'), 'value', $2::jsonb)))::text
                  = jsonb_set($1::jsonb, '{b}', $2::jsonb)::text",
            |rng| vec![object(rng, 3), value(rng, 2)],
        );
    }

    #[pg_test]
    fn property_changeset_increment_is_native_addition() {
        holds(
            "changeset increment = numeric addition",
            "SELECT jsonb_apply_changeset(jsonb_build_object('n', $1::jsonb),
                        jsonb_build_array(jsonb_build_object(
                            'op', 'increment', 'path', 'n', 'by', $2::jsonb)))::text
                  = jsonb_build_object('n', $1::numeric + $2::numeric)::text",
            |rng| vec![rng.pick(&NUMBERS).to_owned(), rng.pick(&NUMBERS).to_owned()],
        );
    }

    /// Numbers match by value, as in `jsonb_array_delete_where`.
    #[pg_test]
    fn property_changeset_matches_numbers_by_value() {
        holds(
            "changeset array_delete = array_delete_where",
            "WITH doc AS (
                 SELECT jsonb_build_object('items', jsonb_agg(jsonb_build_object('id', n::jsonb))) AS d
                   FROM unnest(ARRAY[$1, $2, $3]) n
             )
             SELECT jsonb_apply_changeset(d, jsonb_build_array(jsonb_build_object(
                        'op', 'array_delete', 'path', 'items',
                        'match_key', 'id', 'match_value', $4::jsonb)))::text
                  = jsonb_array_delete_where(d, 'items', 'id', $4::jsonb)::text
               FROM doc",
            |rng| (0..4).map(|_| rng.pick(&NUMBERS).to_owned()).collect(),
        );
    }

    /// Sort keys that are equal as `f64` still sort by their exact value.
    #[pg_test]
    fn property_changeset_sorts_numbers_exactly() {
        holds(
            "changeset array_insert = array_insert_where",
            "WITH doc AS (
                 SELECT jsonb_build_object('items',
                            jsonb_agg(jsonb_build_object('v', n) ORDER BY n)) AS d
                   FROM unnest(ARRAY[$1, $2, $3]::numeric[]) n
             )
             SELECT jsonb_apply_changeset(d, jsonb_build_array(jsonb_build_object(
                        'op', 'array_insert', 'path', 'items', 'sort_key', 'v',
                        'value', jsonb_build_object('v', $4::jsonb))))::text
                  = jsonb_array_insert_where(
                        d, 'items', jsonb_build_object('v', $4::jsonb), 'v', 'ASC')::text
               FROM doc",
            |rng| (0..4).map(|_| rng.pick(&NUMBERS).to_owned()).collect(),
        );
    }

    /// A sum `numeric` cannot hold raises instead of being stored as something else.
    #[pg_test(error = "changeset op #0 (increment): result is out of range for numeric")]
    fn changeset_increment_out_of_range_raises() {
        Spi::run(
            "SELECT jsonb_apply_changeset(jsonb_build_object('n', n), jsonb_build_array(
                        jsonb_build_object('op', 'increment', 'path', 'n', 'by', n)))
               FROM (SELECT repeat('9', 131072)::numeric AS n) t",
        )
        .expect("SPI ok");
    }

    /// A top-level scalar is stored as a flagged one-element array, so every
    /// argument that must be an object or an array has to refuse it explicitly.
    #[pg_test]
    fn scalars_are_refused_where_a_container_is_required() {
        let calls = [
            "jsonb_merge_shallow(S, '{}')",
            "jsonb_merge_shallow('{}', S)",
            "jsonb_smart_patch_scalar(S, '{}')",
            "jsonb_smart_patch_scalar('{}', S)",
            "jsonb_merge_at_path(S, '{}', '{}')",
            "jsonb_merge_at_path(S, '{}', '{a}')",
            "jsonb_merge_at_path('{}', S, '{a}')",
            "jsonb_smart_patch_nested(S, '{}', '{a}')",
            "jsonb_smart_patch_nested('{}', S, '{a}')",
            "jsonb_array_update_where(S, 'p', 'id', '1', '{}')",
            "jsonb_array_update_where('{\"p\":[]}', 'p', 'id', '1', S)",
            "jsonb_smart_patch_array(S, '{}', 'p', 'id', '1')",
            "jsonb_smart_patch_array('{\"p\":[]}', S, 'p', 'id', '1')",
            "jsonb_array_update_where_batch(S, 'p', 'id', '[]')",
            "jsonb_array_update_where_batch('{\"p\":[]}', 'p', 'id', S)",
            "jsonb_array_delete_where(S, 'p', 'id', '1')",
            "jsonb_array_insert_where(S, 'p', '1', NULL, NULL)",
            "jsonb_delta_array_update_where_path(S, 'p', 'id', '1', 'a', '1')",
            "jsonb_array_update_multi_row(ARRAY[S], 'p', 'id', '1', '{}')",
            "jsonb_array_update_multi_row('{}', 'p', 'id', '1', S)",
            "jsonb_apply_changeset('{}', S)",
        ];
        Spi::run(
            "CREATE FUNCTION pg_temp.raises(q text) RETURNS boolean LANGUAGE plpgsql AS $fn$
             BEGIN
                 EXECUTE 'SELECT ' || q;
                 RETURN false;
             EXCEPTION WHEN raise_exception OR internal_error THEN RETURN true;
             END $fn$",
        )
        .expect("helper created");
        let accepted: Vec<_> = calls
            .iter()
            .flat_map(|call| {
                ["5", "null", r#""x""#].map(|s| call.replace('S', &format!("'{s}'::jsonb")))
            })
            .filter(|call| {
                Spi::get_one_with_args::<bool>("SELECT pg_temp.raises($1)", &[call.as_str().into()])
                    .expect("SPI ok")
                    == Some(false)
            })
            .collect();
        assert!(accepted.is_empty(), "scalars accepted by: {accepted:#?}");
    }

    /// SQL for a path array, at times with a NULL element.
    fn path_array(rng: &mut Rng) -> String {
        let segments: Vec<_> = (0..rng.below(4))
            .map(|_| rng.pick(&["a", "b", "id", "items", "\"\"", "0", "NULL"]))
            .collect();
        format!("{{{}}}", segments.join(","))
    }

    fn text_path(rng: &mut Rng) -> String {
        const PATHS: [&str; 14] = [
            "a",
            "b",
            "id",
            "a.b",
            "a.b.id",
            "items",
            "items[0]",
            "items[1].v",
            "items[3].id.a",
            "a[2]",
            "[1]",
            "a..b",
            "a[",
            "",
        ];
        rng.pick(&PATHS).to_owned()
    }

    /// Any document, more often one with an array of elements to match.
    fn any_document(rng: &mut Rng) -> String {
        match rng.below(8) {
            0 => value(rng, 3),
            1 | 2 => object(rng, 3),
            _ => document_with_items(rng),
        }
    }

    fn any_updates(rng: &mut Rng) -> String {
        match rng.below(8) {
            0 => value(rng, 2),
            _ => object(rng, 2),
        }
    }

    /// Mostly the name of the array in the generated documents.
    fn array_key(rng: &mut Rng) -> String {
        rng.pick(&["items", "items", "items", "items", "other", "a", ""])
            .to_owned()
    }

    fn match_key(rng: &mut Rng) -> String {
        rng.pick(&["id", "id", "id", "id", "v", "a", ""]).to_owned()
    }

    fn match_value(rng: &mut Rng) -> String {
        match rng.below(4) {
            0 => value(rng, 1),
            _ => rng.pick(&IDS).to_owned(),
        }
    }

    fn batch(rng: &mut Rng) -> String {
        let specs: Vec<_> = (0..rng.below(5))
            .map(|_| {
                format!(
                    r#"{{"match_value":{},"updates":{}}}"#,
                    rng.pick(&IDS),
                    any_updates(rng)
                )
            })
            .collect();
        format!("[{}]", specs.join(","))
    }

    fn changeset(rng: &mut Rng) -> String {
        const OPS: [&str; 11] = [
            "set",
            "remove",
            "merge",
            "deep_merge",
            "increment",
            "array_update",
            "array_update_all",
            "array_replace",
            "array_upsert",
            "array_delete",
            "array_insert",
        ];
        let ops: Vec<_> = (0..rng.below(4))
            .map(|_| {
                let op = rng.pick(&OPS);
                let path = if op.starts_with("array") {
                    "items".to_owned()
                } else {
                    text_path(rng)
                };
                format!(
                    r#"{{"op":"{op}","path":"{path}","value":{},"by":{},"match_key":"id","match_value":{}}}"#,
                    any_updates(rng),
                    rng.pick(&SCALARS[3..10]),
                    rng.pick(&IDS),
                )
            })
            .collect();
        format!("[{}]", ops.join(","))
    }

    /// Makes one argument of a call.
    type Argument = fn(&mut Rng) -> String;

    /// A function that has a reference, how to call it, and its arguments.
    type Call = (&'static str, &'static str, &'static [Argument]);

    const CALLS: [Call; 16] = [
        (
            "jsonb_extract_id",
            "$1::jsonb, $2",
            &[any_document, match_key],
        ),
        (
            "jsonb_array_contains_id",
            "$1::jsonb, $2, $3, $4::jsonb",
            &[any_document, array_key, match_key, match_value],
        ),
        (
            "jsonb_array_update_where",
            "$1::jsonb, $2, $3, $4::jsonb, $5::jsonb",
            &[any_document, array_key, match_key, match_value, any_updates],
        ),
        (
            "jsonb_array_update_where_batch",
            "$1::jsonb, $2, $3, $4::jsonb",
            &[any_document, array_key, match_key, batch],
        ),
        (
            "jsonb_array_update_multi_row",
            "ARRAY[$1::jsonb, $2::jsonb], $3, $4, $5::jsonb, $6::jsonb",
            &[
                any_document,
                any_document,
                array_key,
                match_key,
                match_value,
                any_updates,
            ],
        ),
        (
            "jsonb_array_delete_where",
            "$1::jsonb, $2, $3, $4::jsonb",
            &[any_document, array_key, match_key, match_value],
        ),
        (
            "jsonb_array_insert_where",
            "$1::jsonb, $2, $3::jsonb, nullif($4, ''), nullif($5, '')",
            &[any_document, array_key, any_updates, match_key, |rng| {
                rng.pick(&["ASC", "DESC", "desc", "", "x"]).to_owned()
            }],
        ),
        (
            "jsonb_delta_array_update_where_path",
            "$1::jsonb, $2, $3, $4::jsonb, $5, $6::jsonb",
            &[
                any_document,
                array_key,
                match_key,
                match_value,
                text_path,
                any_updates,
            ],
        ),
        (
            "jsonb_delta_set_path",
            "$1::jsonb, $2, $3::jsonb",
            &[any_document, text_path, any_updates],
        ),
        (
            "jsonb_merge_shallow",
            "$1::jsonb, $2::jsonb",
            &[any_document, any_updates],
        ),
        (
            "jsonb_merge_at_path",
            "$1::jsonb, $2::jsonb, $3::text[]",
            &[any_document, any_updates, path_array],
        ),
        (
            "jsonb_smart_patch_scalar",
            "$1::jsonb, $2::jsonb",
            &[any_document, any_updates],
        ),
        (
            "jsonb_smart_patch_nested",
            "$1::jsonb, $2::jsonb, $3::text[]",
            &[any_document, any_updates, path_array],
        ),
        (
            "jsonb_smart_patch_array",
            "$1::jsonb, $2::jsonb, $3, $4, $5::jsonb",
            &[any_document, any_updates, array_key, match_key, match_value],
        ),
        (
            "jsonb_deep_merge",
            "$1::jsonb, $2::jsonb",
            &[any_document, any_updates],
        ),
        (
            "jsonb_apply_changeset",
            "$1::jsonb, $2::jsonb",
            &[any_document, changeset],
        ),
    ];

    /// The result of a call as text, or that it raises an error. The wording may
    /// differ: a function and its reference check their arguments in another order.
    const OUTCOME: &str = "
        CREATE FUNCTION pg_temp.outcome(call text, args text[]) RETURNS text
        LANGUAGE plpgsql AS $$
        DECLARE outcome text;
        BEGIN
            FOR i IN 1..cardinality(args) LOOP
                call := replace(call, '$' || i, quote_nullable(args[i]));
            END LOOP;
            EXECUTE 'SELECT string_agg(r::text, chr(10)) FROM ' || call || ' r' INTO outcome;
            RETURN coalesce(outcome, 'NULL');
        EXCEPTION WHEN OTHERS THEN
            RETURN 'ERROR';
        END $$";

    /// The first case, if any, where a function and its reference differ.
    fn first_difference((name, parameters, arguments): &Call) -> Option<String> {
        cases().find_map(|seed| {
            let mut rng = Rng(seed);
            let args: Vec<_> = arguments.iter().map(|make| make(&mut rng)).collect();
            let outcome = |function: &str| {
                Spi::get_one_with_args::<String>(
                    "SELECT pg_temp.outcome($1, $2)",
                    &[
                        format!("{function}({parameters})").into(),
                        args.clone().into(),
                    ],
                )
                .expect("SPI ok")
                .expect("not NULL")
            };
            let (shipped, reference) = (outcome(name), outcome(&format!("{name}_reference")));
            (shipped != reference).then(|| {
                format!("{name}, case {seed}: {args:?}\n  gives {shipped}\n  not   {reference}")
            })
        })
    }

    /// The functions work on the binary format; their references, on parsed JSON.
    #[pg_test]
    fn property_functions_match_their_references() {
        Spi::run(OUTCOME).expect("SPI ok");
        let differences: Vec<_> = CALLS.iter().filter_map(first_difference).collect();
        assert!(differences.is_empty(), "\n{}", differences.join("\n"));
    }
}

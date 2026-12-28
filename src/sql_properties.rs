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

    /// Documents checked per property.
    const CASES: u64 = 300;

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
        for seed in 0..CASES {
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
}

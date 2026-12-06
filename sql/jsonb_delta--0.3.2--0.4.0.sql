/* jsonb_delta 0.3.2 -> 0.4.0 upgrade script.

   0.4.0 rebuilds the extension on pgrx 0.20 to add PostgreSQL 19 (issue #38)
   and drops PostgreSQL 14, which pgrx 0.20 no longer supports. There is NO
   behavior change: every function signature, volatility, strictness and
   parallel-safety are those of 0.3.2. sql/jsonb_delta--0.4.0.sql defines the
   same 16 functions as sql/jsonb_delta--0.3.2.sql; pgrx 0.20 only emits them
   in a different order.

   The catalog therefore needs no alteration, so this upgrade is intentionally a
   no-op beyond advancing pg_extension.extversion to 0.4.0. */

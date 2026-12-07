/* jsonb_delta 0.4.0 -> 0.4.1 upgrade script.

   0.4.1 is a bug-fix release (issue #40): jsonb_array_update_where and
   jsonb_smart_patch_array again reject a non-object updates / source argument,
   as they did before 0.3.0. The fix is entirely in the shared library; every
   function signature, volatility, strictness and parallel-safety is that of
   0.4.0, and sql/jsonb_delta--0.4.1.sql defines the same 16 functions as
   sql/jsonb_delta--0.4.0.sql.

   The catalog therefore needs no alteration, so this upgrade is intentionally a
   no-op beyond advancing pg_extension.extversion to 0.4.1. */

/* jsonb_delta 0.4.1 -> 0.5.0 upgrade script.

   All changes are in the shared library: the 16 functions keep their signatures,
   volatility, strictness and parallel safety.

   This call raises an error unless the database uses UTF-8, which 0.5.0 requires. */
SELECT jsonb_merge_shallow('{}', '{}');

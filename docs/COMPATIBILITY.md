# PostgreSQL Version Compatibility

## Supported Versions

| PostgreSQL | jsonb_delta | Status | Notes |
|------------|-----------|--------|-------|
| 13.x       | 0.1.0 – 0.2.x | ⛔ Dropped in 0.3.0 | EOL (Nov 2025); 0.3.x requires PG 14+ |
| 14.x       | 0.1.0 – 0.3.2 | ⛔ Dropped in 0.4.0 | EOL (Nov 2026); pgrx 0.20 no longer supports it |
| 15.x       | 0.1.0+    | ✅ Tested | The oldest supported version |
| 16.x       | 0.1.0+    | ✅ Tested | Full support |
| 17.x       | 0.1.0+    | ✅ Tested | Full support |
| 18.x       | 0.2.0+    | ✅ Tested | Full support; prebuilt release tarballs from 0.3.2 |
| 19.x       | 0.4.0+    | ✅ Tested | Full support (default build target); prebuilt release tarballs from 0.4.0 |

The current version supports **PostgreSQL 15–19**. CI tests each of them, and each has a prebuilt release tarball. A
new major version is added once pgrx supports it, and one that has reached its end of life is dropped when pgrx drops
it. Patch releases do not drop any.

## Database Encoding

The database must use UTF-8: in any other, every function raises an error. `SHOW server_encoding;`
tells which encoding a database uses. It is chosen when the database is created, and is `SQL_ASCII`
in some clusters created with the `C` locale. To change it, dump the database and restore it into one
created with `ENCODING 'UTF8'`.

## Consumer Compatibility

### pg_tviews

[pg_tviews](https://github.com/fraiseql/pg_tviews) uses jsonb_delta to accelerate
incremental view maintenance. The compatibility contract is deliberately small:

- **One runtime symbol.** pg_tviews depends on exactly one function at runtime,
  `jsonb_smart_patch_scalar(jsonb, jsonb) -> jsonb`. Its full signature — arguments,
  result, and `IMMUTABLE STRICT PARALLEL SAFE` — is frozen against `pg_proc` by the
  contract test in `src/contract.rs`, so it cannot drift under a consumer (this is the
  guard for jsonb_delta [#12](https://github.com/evoludigit/jsonb_delta/issues/12) /
  `fraiseql/pg_tviews#50`).
- **Optional at runtime.** pg_tviews degrades gracefully to full-row recomputation when
  jsonb_delta is absent, so a missing extension is never a hard failure.
- **Any 0.3.x or 0.4.x works.** The SQL contract is unchanged across
  `0.2.0 → 0.3.0 → 0.3.1 → 0.3.2 → 0.4.0 → 0.4.1`: the 0.3.x line is a binary-representation
  rewrite plus packaging releases, 0.4.0 is a rebuild on pgrx 0.20 for PostgreSQL 19, and
  0.4.1 is a bug-fix release.
  None of them changes the API, so pg_tviews needs no code change to move between them.
  The two extensions need not use the same pgrx version; each is a separate shared library.

pg_tviews does **not** call `jsonb_smart_patch_array` in any signature; array- and
nested-object tviews use full-row recomputation.

## Platforms

CI tests Linux on x86-64, and the release tarballs are built for it. From 0.5.0 on they need glibc
2.35 or later, as in Debian 12 and Ubuntu 22.04; those of 0.4.1 need 2.39.

Linux on ARM64 is not tested; build from source there. macOS and Windows are not supported.

## Upgrading

Install the files of the new version as in the [quick start](quick-start.md#install), then run in each database:

```sql
ALTER EXTENSION jsonb_delta UPDATE;
```

There are upgrade scripts from every version since 0.1.0. The [changelog](../CHANGELOG.md) says what changes.

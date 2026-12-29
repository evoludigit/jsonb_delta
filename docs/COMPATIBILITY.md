# Compatibility

## PostgreSQL versions

`jsonb_delta` supports **PostgreSQL 15–19**. CI tests each of them, and each release has a tarball for each.

## Database Encoding

The database must use UTF-8: in any other, `CREATE EXTENSION` and every function raise an error. `SHOW server_encoding;`
tells which encoding a database uses. It is chosen when the database is created, and is `SQL_ASCII`
in some clusters created with the `C` locale. To change it, dump the database and restore it into one
created with `ENCODING 'UTF8'`.

## pg_tviews

[pg_tviews](https://github.com/fraiseql/pg_tviews) calls `jsonb_smart_patch_scalar(jsonb, jsonb)` and
`jsonb_smart_patch_nested(jsonb, jsonb, text[])`. Without `jsonb_delta` it recomputes whole rows instead, so the extension is optional. The two can be built with different versions
of pgrx.

A test fixes the signatures of all functions (`src/contract.rs`), so that other extensions can depend on them.

## Platforms

CI tests Linux on x86-64, and the release tarballs are built for it. They need glibc 2.35 or later, as in Debian 12 and
Ubuntu 22.04.

Linux on ARM64 is not tested; build from source there. macOS and Windows are not supported.

## Upgrading

Install the files of the new version as in the [quick start](quick-start.md#install), then run in each database:

```sql
ALTER EXTENSION jsonb_delta UPDATE;
```

This works from any version. The [changelog](../CHANGELOG.md) says what changes.

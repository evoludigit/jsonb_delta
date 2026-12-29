# Troubleshooting

## Installing

### `could not open extension control file`

PostgreSQL does not find the extension in its own directories. The files were installed for another PostgreSQL version,
or for another installation on the same machine. Compare the directory in the message with the one of the `pg_config` you
installed with:

```bash
/usr/lib/postgresql/18/bin/pg_config --sharedir
```

Then install again with that version's tarball, or with `--pg-config` as shown in the
[quick start](quick-start.md#from-source).

### `permission denied for language c`

`CREATE EXTENSION` was run by a user who is not a superuser. PostgreSQL only lets superusers create functions written in
a compiled language.

### `$PGRX_HOME does not exist`, or `cargo-pgrx` and `pgrx` versions that differ

Building needs `cargo pgrx init` once, and the exact version of `cargo-pgrx` that `Cargo.toml` names for `pgrx`:

```bash
cargo install --locked --force cargo-pgrx --version 0.20.1
cargo pgrx init --pg18 /usr/lib/postgresql/18/bin/pg_config
```

### `version 'GLIBC_...' not found`

The system is older than the tarballs support: see [Platforms](COMPATIBILITY.md#platforms). Build from source instead.

### After an upgrade

Installing new files does not change databases that use the extension. In each of them:

```sql
ALTER EXTENSION jsonb_delta UPDATE;
```

Sessions that were open before keep using the old library until they reconnect. This shows the version a database uses:

<!-- not run: the result changes with each release -->
```sql
SELECT extversion FROM pg_extension WHERE extname = 'jsonb_delta';
```

If `ALTER EXTENSION` says that there is no update path, or that the version is already installed, the files of the new
version are not in this PostgreSQL installation. See `could not open extension control file` above.

## Using

### `jsonb_delta requires a database whose encoding is UTF8`

See [Database encoding](COMPATIBILITY.md#database-encoding).

### Nothing changes

If no element matches, the document is returned as it is. The usual cause is the type of `match_value`: a number does not
match a string.

```sql
SELECT jsonb_array_contains_id('{"posts": [{"id": "7"}]}', 'posts', 'id', '7');
-- Result: false

SELECT jsonb_array_contains_id('{"posts": [{"id": "7"}]}', 'posts', 'id', '"7"');
-- Result: true
```

For a column or variable use `to_jsonb(value)`, which gives the JSON type that belongs to its SQL type. A UUID becomes a
string, for example.

`jsonb_array_delete_where` also returns the document as it is if the array does not exist.

### The result is NULL

One of the arguments is NULL. That is dangerous in an `UPDATE`, because it erases the document:

```sql
SELECT jsonb_merge_shallow('{"a": 1}', NULL);
-- Result: NULL
```

Declare the column `NOT NULL`, so that such an `UPDATE` fails, and use `COALESCE` for an argument that can be NULL.

### `Path 'a.b' does not exist in document`

`array_path` is the name of a top-level key, not a path:

```sql
SELECT jsonb_array_update_where('{"blog": {"posts": [{"id": 1}]}}', 'blog.posts', 'id', '1', '{"title": "New"}');
-- ERROR: Path 'blog.posts' does not exist in document
```

For an array deeper in the document, use `jsonb_apply_changeset`:

```sql
SELECT jsonb_apply_changeset(
    '{"blog": {"posts": [{"id": 1}]}}',
    '[{"op": "array_update", "path": "blog.posts", "match_key": "id", "match_value": 1, "value": {"title": "New"}}]'
);
-- Result: {"blog": {"posts": [{"id": 1, "title": "New"}]}}
```

It leaves the document as it is if there is no such array. If the array may not exist yet, `array_upsert` and `array_insert` create it.

### An element is inserted at the wrong place

`jsonb_array_insert_where` expects an array that is already sorted by `sort_key`, in the same direction. It also compares
JSON values: strings are compared as text, so `"10"` comes before `"9"`, and dates sort correctly only if they are all
written like `2026-01-31`.

### `function jsonb_... does not exist`

The extension is not in this database, or its schema is not in the `search_path`. This shows where it is:

```sql
SELECT nspname FROM pg_extension JOIN pg_namespace n ON n.oid = extnamespace WHERE extname = 'jsonb_delta';
-- Result: public
```

If it is there, check the types of the arguments: `match_value` and `updates` must be `jsonb`, not `text` or `integer`.

### It is not faster

[PERFORMANCE.md](PERFORMANCE.md#when-to-use-what) says where native SQL is as fast or faster. Otherwise, look at
`EXPLAIN (ANALYZE, BUFFERS)`: most of the time of an `UPDATE` is often spent on finding the rows, or on writing large
documents. [Finding the rows to change](integration-guide.md#finding-the-rows-to-change) helps with the first. A smaller
document, for example one for each page of a list, helps with the second.

### Memory

A function needs memory for the document and its result, and `jsonb_apply_changeset` also for the document as a tree,
which is several times larger. `work_mem` does not limit this. PostgreSQL cannot store a `jsonb` value of more than
256 MB.

## Reporting a problem

[Open an issue](https://github.com/evoludigit/jsonb_delta/issues) with the statement, what you expected, what you got,
`SELECT version()` and the version of the extension. For a vulnerability, see [SECURITY.md](../SECURITY.md).

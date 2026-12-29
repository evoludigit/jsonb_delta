# Quick Start

## Install

You need PostgreSQL 15–19 and a database that [uses UTF-8](COMPATIBILITY.md#database-encoding).

### From a release

[Releases](https://github.com/evoludigit/jsonb_delta/releases) have a tarball for each PostgreSQL version, built
for Linux on x86-64 and tested on Debian 12 and 13. It holds the paths of the PostgreSQL packages for Debian and
Ubuntu, starting at the root directory:

```bash
sudo tar --no-same-owner -xzf jsonb_delta-vX.Y.Z-pg18.tar.gz -C /
```

#### Verifying a release

This checks with the [GitHub CLI](https://cli.github.com) that a tarball was built by this repository's own workflow and
has not been changed since:

```bash
gh attestation verify jsonb_delta-vX.Y.Z-pg18.tar.gz --repo evoludigit/jsonb_delta
```

`SHA256SUMS` detects a damaged download, with `sha256sum --check --ignore-missing SHA256SUMS`.

### From source

This needs Rust 1.99.1+ (from [rustup](https://rustup.rs)), a C compiler, `clang`, `libclang`, and the development files
of your PostgreSQL. On Debian and Ubuntu: `apt install build-essential clang libclang-dev postgresql-server-dev-18`.

```bash
cargo install --locked cargo-pgrx --version 0.20.1
cargo pgrx init --pg18 /usr/lib/postgresql/18/bin/pg_config

git clone https://github.com/evoludigit/jsonb_delta.git
cd jsonb_delta
cargo pgrx install --release --sudo --pg-config /usr/lib/postgresql/18/bin/pg_config
```

### In the database

As a superuser, in each database that uses it:

```sql
CREATE EXTENSION jsonb_delta;
```

## Use

A project is stored with its owner and tasks in one document:

```sql
CREATE TABLE project_view (id integer PRIMARY KEY, data jsonb NOT NULL);

INSERT INTO project_view VALUES (1, '{
    "name": "Alpha",
    "owner": {"id": 42, "name": "Alice"},
    "tasks": [{"id": 5, "status": "open"}, {"id": 6, "status": "open"}]
}');
```

Change one task, found by its id:

```sql
UPDATE project_view
SET data = jsonb_array_update_where(data, 'tasks', 'id', '5', '{"status": "done"}')
WHERE id = 1;

SELECT data->'tasks' FROM project_view;
-- Result: [{"id": 5, "status": "done"}, {"id": 6, "status": "open"}]
```

Add a task, and delete another:

```sql
UPDATE project_view
SET data = jsonb_array_insert_where(data, 'tasks', '{"id": 7, "status": "open"}', 'id', 'ASC')
WHERE id = 1;

UPDATE project_view
SET data = jsonb_array_delete_where(data, 'tasks', 'id', '6')
WHERE id = 1;

SELECT data->'tasks' FROM project_view;
-- Result: [{"id": 5, "status": "done"}, {"id": 7, "status": "open"}]
```

Rename the owner, keeping their other fields:

```sql
UPDATE project_view
SET data = jsonb_merge_at_path(data, '{"name": "Alice Smith"}', ARRAY['owner'])
WHERE data->'owner'->'id' = '42';

SELECT data->'owner' FROM project_view;
-- Result: {"id": 42, "name": "Alice Smith"}
```

`match_value` is `jsonb`: write `'5'` for the number 5, `'"5"'` for the string, and `to_jsonb(id)` for a column or
variable.

## Next

- [API reference](api-reference.md): every function
- [Integration guide](integration-guide.md): keeping documents up to date with triggers
- [Performance](PERFORMANCE.md): when native SQL is the better choice
- [Troubleshooting](troubleshooting.md)

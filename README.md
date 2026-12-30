# jsonb_delta

<!-- CI/CD Status Badges -->
[![CI](https://github.com/evoludigit/jsonb_delta/actions/workflows/ci.yml/badge.svg)](https://github.com/evoludigit/jsonb_delta/actions/workflows/ci.yml)

<!-- Project Info Badges -->
[![PostgreSQL](https://img.shields.io/badge/PostgreSQL-15--19-blue.svg)](docs/COMPATIBILITY.md)
[![Rust](https://img.shields.io/badge/Rust-1.99.1+-orange.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-PostgreSQL-blue.svg)](LICENSE)
[![Release](https://img.shields.io/github/v/release/evoludigit/jsonb_delta)](https://github.com/evoludigit/jsonb_delta/releases)

A PostgreSQL extension that changes parts of `jsonb` documents: an array element found by its key, a nested field, or
many places at once.

It is made for denormalized documents that have to follow the tables they come from, as in CQRS projections and
materialized views. Changing or deleting one array element is 1.6 to 3.9 times faster than in native SQL, and collecting
many changes in one call up to 21 times faster than making them one by one
([measurements](benchmarks/2026-07-21-issue15-ccx13.md)).

## Example

A customer's orders are stored in one document:

```sql
CREATE EXTENSION jsonb_delta;

CREATE TABLE customer_view (id integer PRIMARY KEY, data jsonb NOT NULL);
INSERT INTO customer_view VALUES
    (1, '{"name": "Alice", "orders": [{"id": 7, "status": "paid"}, {"id": 8, "status": "new"}]}');
```

Order 7 has been shipped. Native SQL has to take the array apart and aggregate it again:

```sql
UPDATE customer_view
SET data = jsonb_set(data, '{orders}', (
    SELECT jsonb_agg(CASE WHEN o->'id' = '7' THEN o || '{"status": "shipped"}' ELSE o END)
    FROM jsonb_array_elements(data->'orders') AS o
))
WHERE id = 1;
```

With `jsonb_delta`:

```sql
UPDATE customer_view
SET data = jsonb_array_update_where(data, 'orders', 'id', '7', '{"status": "shipped"}')
WHERE id = 1;

SELECT data FROM customer_view;
-- Result: {"name": "Alice", "orders": [{"id": 7, "status": "shipped"}, {"id": 8, "status": "new"}]}
```

Several changes to one document fit in one call:

```sql
UPDATE customer_view
SET data = jsonb_apply_changeset(data, '[
    {"op": "array_delete", "path": "orders", "match_key": "id", "match_value": 7},
    {"op": "array_insert", "path": "orders", "value": {"id": 9, "status": "new"}},
    {"op": "set", "path": "contact.email", "value": "alice@example.com"}
]')
WHERE id = 1;

SELECT data FROM customer_view;
-- Result: {"name": "Alice", "orders": [{"id": 8, "status": "new"}, {"id": 9, "status": "new"}], "contact": {"email": "alice@example.com"}}
```

## When to use it

| To | Use |
| --- | --- |
| Change or delete an array element, found by its key | `jsonb_delta` |
| Make many changes to one document | `jsonb_delta`: `jsonb_apply_changeset` |
| Merge objects at every level | `jsonb_delta`: `jsonb_deep_merge` |
| Merge top-level keys | The native `\|\|`, which is as fast |
| Set a value at a path you know | The native `jsonb_set` |

For one or two changes to a document, a changeset is slower than one call for each.
[PERFORMANCE.md](docs/PERFORMANCE.md) has the figures.

## Install

You need PostgreSQL 15–19 and a UTF-8 database. [Releases](https://github.com/evoludigit/jsonb_delta/releases) have
tarballs for Debian and Ubuntu on x86-64. The [quick start](docs/quick-start.md) explains how to install and verify
them, and how to build from source.

## Documentation

- [Quick start](docs/quick-start.md)
- [API reference](docs/api-reference.md): every function, and the limits
- [Integration guide](docs/integration-guide.md): keeping documents up to date with triggers
- [Performance](docs/PERFORMANCE.md): figures, and how they are measured
- [Compatibility](docs/COMPATIBILITY.md): PostgreSQL versions, platforms and encoding
- [Troubleshooting](docs/troubleshooting.md)
- [Security](SECURITY.md): reporting a vulnerability, and what is checked
- [Architecture](docs/architecture.md)
- [Changelog](CHANGELOG.md)

## Part of the FraiseQL ecosystem

- [pg_tviews](https://github.com/fraiseql/pg_tviews): incremental materialized views. It uses `jsonb_delta` if it is
  installed.
- [pgGit](https://github.com/evoludigit/pgGit): a database per branch or agent, with attributed DDL history
- [confiture](https://github.com/fraiseql/confiture): PostgreSQL migrations
- [fraiseql](https://fraiseql.dev): a GraphQL framework
- [fraiseql-data](https://github.com/fraiseql/fraiseql-seed): seed data
- [graphql-cascade](https://github.com/graphql-cascade/graphql-cascade): cache invalidation in GraphQL clients

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md), [the development guide](docs/development.md) and [TESTING.md](TESTING.md).

## License

[PostgreSQL License](LICENSE).

## Author

**Lionel Hamayon** - [evoludigit](https://github.com/evoludigit)

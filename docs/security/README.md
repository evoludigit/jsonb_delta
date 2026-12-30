# Security

To report a vulnerability, see [SECURITY.md](../../SECURITY.md). The [threat model](threat-model.md) says what could go
wrong and what prevents it.

## What is checked

| What | How | When |
| --- | --- | --- |
| Results are right | On random documents, every function is compared with a second implementation without `unsafe` (for `jsonb_apply_changeset`, only its conversions are implemented twice), and many also with native SQL | Every pull request ([test.yml](../../.github/workflows/test.yml)), and more documents every night ([nightly.yml](../../.github/workflows/nightly.yml)) |
| Memory is used correctly | The tests run on PostgreSQL 15–19 servers built with assertions | Every pull request ([test.yml](../../.github/workflows/test.yml)) |
| | They also run in a server under Valgrind | Every night ([nightly.yml](../../.github/workflows/nightly.yml)) |
| `unsafe` code stays where it is | In code that ships, the compiler refuses it outside three files in `src/binary/` | Every build |
| Hostile input does no harm | The path parser, changesets and decimal arithmetic are fuzzed | Every pull request, briefly ([fuzz.yml](../../.github/workflows/fuzz.yml)), and every night |
| Dependencies are sound | `cargo deny` checks advisories, licenses and sources | Every pull request ([lint.yml](../../.github/workflows/lint.yml)); advisories also weekly ([weekly.yml](../../.github/workflows/weekly.yml)) |
| Workflows are safe | `zizmor` checks them, and that third-party actions are pinned to a commit | Every pull request ([lint.yml](../../.github/workflows/lint.yml)) |
| Releases are ours | Tarballs carry a signed statement of origin: see [Verifying a release](../quick-start.md#verifying-a-release) | Every release ([release.yml](../../.github/workflows/release.yml)) |
| What a release contains | It has a signed [software bill of materials](sbom.md) | Every release ([sbom-generation.yml](../../.github/workflows/sbom-generation.yml)) |

There has been no external security audit. MIRI is not used: it cannot run the C code of PostgreSQL.

## Using it safely

**Set a time limit for statements that come from outside.** All functions that walk a document obey it:

<!-- not run: roles belong to the whole server -->
```sql
ALTER ROLE app_user SET statement_timeout = '5s';
```

**Permissions are those of the tables.** The functions run with the rights of the caller and see only their arguments.
As with any function in PostgreSQL, everyone may call them. To restrict that:

<!-- not run: roles belong to the whole server -->
```sql
REVOKE EXECUTE ON FUNCTION jsonb_apply_changeset(jsonb, jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION jsonb_apply_changeset(jsonb, jsonb) TO app_user;
```

**Do not let users choose paths or operations.** Values can come from anywhere, but someone who controls a path or a
changeset can change any part of the document:

```sql
PREPARE rename(integer, jsonb, text) AS
    SELECT jsonb_array_update_where($2, 'items', 'id', to_jsonb($1), jsonb_build_object('name', $3));

EXECUTE rename(1, '{"items": [{"id": 1, "name": "Old"}]}', 'New", "admin": "true');
-- Result: {"items": [{"id": 1, "name": "New\", \"admin\": \"true"}]}
```

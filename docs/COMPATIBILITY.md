# PostgreSQL Version Compatibility

## Supported Versions

| PostgreSQL | jsonb_delta | Status | Notes |
|------------|-----------|--------|-------|
| 13.x       | 0.1.0 – 0.2.x | ⛔ Dropped in 0.3.0 | EOL (Nov 2025); 0.3.x requires PG 14+ |
| 14.x       | 0.1.0 – 0.3.2 | ⛔ Dropped in 0.4.0 | EOL (Nov 2026); pgrx 0.20 no longer supports it |
| 15.x       | 0.1.0+    | ✅ Tested | Minimum for 0.4.x |
| 16.x       | 0.1.0+    | ✅ Tested | Full support |
| 17.x       | 0.1.0+    | ✅ Tested | Full support |
| 18.x       | 0.2.0+    | ✅ Tested | Full support; prebuilt release tarballs from 0.3.2 |
| 19.x       | 0.4.0+    | ✅ Tested | Full support (default build target); prebuilt release tarballs from 0.4.0 |

This table is the authoritative statement of the supported range: **jsonb_delta
0.4.x supports PostgreSQL 15–19**, each tested in CI and shipped as a prebuilt
release tarball. Other documents link here and don't restate it.

> **jsonb_delta 0.4.x requires PostgreSQL 15 or newer.** It is built on pgrx
> 0.20, which dropped PostgreSQL 13 and 14. PostgreSQL 14 (end-of-life since
> November 2026) is supported through jsonb_delta 0.3.2, and PostgreSQL 13
> (end-of-life since November 2025) through 0.2.x.

## Feature Availability

| Feature | PG 15-18 | PG 19 | Notes |
|---------|----------|-------|-------|
| Basic merge | ✅ | ✅ | All versions |
| Deep merge | ✅ | ✅ | All versions |
| Array operations | ✅ | ✅ | All versions |
| Nested paths | ✅ (v0.2.0+) | ✅ | Requires jsonb_delta 0.2.0+ |
| Depth limits | ✅ (v0.2.0+) | ✅ | Security hardening |

## Database Encoding

UTF-8 is recommended. In databases with another encoding, document keys and values may contain
any character of that encoding, but `text` arguments (paths, match keys, sort keys) must be ASCII;
other characters raise an error. In `jsonb_apply_changeset` these are part of the `jsonb`
changeset, so they have no such limit.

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

## Testing Matrix

All versions tested with:
- ✅ Unit tests (pgrx test framework)
- ✅ SQL integration tests
- ✅ Performance benchmarks
- ✅ Load testing (100 concurrent clients)

## Platform Support

| OS | Architecture | Status |
|----|--------------|--------|
| Linux | x86_64 | ✅ Primary |
| Linux | ARM64 | ✅ Tested (CI) |
| macOS | x86_64 | ❌ Not supported |
| macOS | ARM64 (M1/M2) | ❌ Not supported |
| Windows | x86_64 | ⚠️ Untested |

**Note**: macOS excluded per project requirements. Windows untested but may work.

## Installation by PostgreSQL Version

### PostgreSQL 15-19

```bash
# Pre-built: download jsonb_delta-<tag>-pg<major>.tar.gz from GitHub Releases
# and extract it at / (it contains usr/lib/postgresql/<major>/... and
# usr/share/postgresql/<major>/...).

# From source (replace 19 with your major version)
git clone https://github.com/evoludigit/jsonb_delta.git
cd jsonb_delta
cargo pgrx install --pg-config=/usr/lib/postgresql/19/bin/pg_config --release
```

## Known Limitations

### PostgreSQL 15

- No JIT compilation support (available in PG 16+)
- Slightly slower performance on complex queries

## Migration Guide

### Upgrading from v0.1.0 to v0.2.0

```sql
-- Drop old extension
DROP EXTENSION jsonb_delta;

-- Install new version
-- (follow installation steps above)

-- Recreate extension
CREATE EXTENSION jsonb_delta;

-- Recreate dependent views/materialized views
-- (your application-specific migration scripts)
```

**Breaking Changes in v0.2.0**:
- New nested path functions require explicit opt-in
- Depth validation enabled by default (configurable limit: 1000 levels)

## Compatibility Testing

To verify compatibility with your PostgreSQL version:

```bash
# Run full test suite
cargo pgrx test pg19   # or pg15 … pg18

# Run smoke tests
psql -d test_db -f test/smoke_test_v0.1.0.sql

# Run performance benchmarks
psql -d test_db -f test/benchmark_comparison.sql
```

## Support

- **Documentation**: [docs/README.md](../docs/README.md)
- **API Reference**: [docs/API.md](../docs/API.md)
- **Issues**: [GitHub Issues](https://github.com/evoludigit/jsonb_delta/issues)
- **Discussions**: [GitHub Discussions](https://github.com/evoludigit/jsonb_delta/discussions)

## Version Policy

- **Current**: PostgreSQL 15-19 (stable)
- **Future**: PostgreSQL 20+ (when released)

We support the current maintained PostgreSQL major versions (15-19) to ensure
broad adoption while keeping maintenance overhead manageable. PostgreSQL 14
reached end-of-life in November 2026 and is supported only through jsonb_delta
0.3.2; PostgreSQL 13 (end-of-life November 2025) only through 0.2.x.

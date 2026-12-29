# Architecture & Design Decisions

## Overview

`jsonb_delta` is a PostgreSQL extension written in Rust using the [pgrx](https://github.com/pgcentralfoundation/pgrx) framework.
It provides high-performance incremental update operations for JSONB documents, optimized for CQRS (Command Query Responsibility Segregation) architectures.

## Modules

The exported functions are in `src/binary/` and work on documents in the form in which PostgreSQL stores them:

| File | Content |
|---|---|
| `array.rs` | Updating, deleting and inserting elements of a top-level array |
| `merge.rs` | Shallow, nested and deep merges |
| `path.rs` | Setting a value at a nested path |
| `changeset.rs` | `jsonb_apply_changeset`: conversion to `serde_json::Value` and back |
| `lookup.rs` | `jsonb_array_contains_id` and `jsonb_extract_id` |
| `value.rs` | Reading a stored document |
| `builder.rs` | Building one |
| `datum.rs` | SQL arguments and results |
| `encoding.rs` | Text in databases that do not use UTF-8 |

Only the last four contain `unsafe` code; the compiler forbids it in the others.

The rest of `src/` is plain Rust without PostgreSQL, which is what the fuzz targets compile:

| File | Content |
|---|---|
| `changeset.rs` | The operations of a changeset |
| `path.rs` | Parsing paths, and setting a value at one |
| `number.rs` | Exact comparison and addition of decimals |
| `value.rs` | Finding, ordering and merging values |
| `depth.rs` | Limits on nesting, path length, array indexes and memory |

`src/reference.rs` implements every exported function a second time, without `unsafe`. It exists only in test
builds, which compare the two on random documents.

## Design Principles

### 1. Decode only what changes

Converting a document to a tree and back costs far more than the change itself. The functions walk the stored
form instead: a key or element that does not change is copied without being decoded. The exception is
`jsonb_apply_changeset`, whose operations can touch any place in any order.

### 2. One pass

Native SQL has to take an array apart and aggregate it again:

```sql
SELECT jsonb_agg(
    CASE WHEN elem->>'id' = '123' THEN elem || '{"n": 1}' ELSE elem END
) FROM jsonb_array_elements(data->'items') elem;
```

These functions read the document once and build the result as they go.

### 3. Unsafe code behind safe interfaces

PostgreSQL's C functions trust their callers. `value.rs` and `builder.rs` wrap them so that safe code cannot
misuse them: values borrow the document they point into, and the builder checks that the pieces it is given
make a document.

## Key Components

### Core Merge Logic (`jsonb_merge_shallow`, `jsonb_deep_merge`)

**Decision**: Implement both shallow and deep merge variants.

**Rationale**:
- Shallow merge: 90% of CQRS use cases (top-level field updates)
- Deep merge: Complex nested documents (rare but essential)

**Trade-off**: Code duplication vs. runtime branching
- ✅ Chose: Separate functions (better performance)
- ❌ Avoided: Single function with `deep: bool` flag (extra branch per call)

### Batch Operations

**Design**: Separate batch functions vs. array parameters

**Decision**: Both strategies provided
- `jsonb_array_update_where_batch`: Single document, multiple updates
- `jsonb_array_update_multi_row`: Multiple documents, single update pattern

**Rationale**: Different SQL patterns have different optimal strategies

```sql
-- Pattern 1: Update many items in one document
UPDATE orders SET data = jsonb_array_update_where_batch(...);

-- Pattern 2: Update one item across many documents
UPDATE orders SET data = result
FROM jsonb_array_update_multi_row(...);
```

## Parallel Safety

All functions are marked `PARALLEL SAFE`:

```rust
#[pg_extern(immutable, strict, parallel_safe)]
fn jsonb_array_update_where(...) -> JsonB {
    // No global state, no locks
}
```

This allows PostgreSQL to use parallel query plans for large updates.

## Error Handling Philosophy

**Principle**: Fail fast with clear error messages

```rust
if !target.is_object() {
    error!("target argument must be a JSONB object, got: {}", jsonb_type_name(target));
}
```

**Rationale**:
- View maintenance code should be deterministic
- Silent failures lead to data corruption
- PostgreSQL transactions handle rollback

**Trade-off**:
- ❌ More defensive: Return NULL on invalid input
- ✅ Fail fast: ERROR immediately (current approach)

## Testing Strategy

### 1. Unit Tests (Rust)

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn test_merge_shallow() {
        let target = json!({"a": 1});
        let source = json!({"b": 2});
        assert_eq!(merge_shallow(target, source), json!({"a": 1, "b": 2}));
    }
}
```

### 2. Integration Tests (SQL)

```sql
-- test/sql/test_array_update.sql
BEGIN;
SELECT jsonb_array_update_where(...) AS result \gset
SELECT :result = expected_value AS test_passed;
ROLLBACK;
```

### 3. Property-Based Tests (Planned)

Use QuickCheck to verify invariants:

```rust
#[quickcheck]
fn merge_is_associative(a: JsonB, b: JsonB, c: JsonB) -> bool {
    merge(merge(a, b), c) == merge(a, merge(b, c))
}
```

## Security Considerations

### 1. No SQL Injection

All functions use pgrx's type-safe API:

```rust
#[pg_extern]
fn jsonb_array_update_where(
    target: JsonB,  // Type-checked by PostgreSQL
    array_path: &str,  // Cannot contain SQL
    ...
) -> JsonB
```

### 2. Memory Safety

Rust's ownership system prevents:
- Buffer overflows
- Use-after-free
- Data races

### 3. DoS Protection

**Concern**: Malicious inputs with deeply nested structures

**Mitigation**: PostgreSQL's `max_stack_depth` prevents stack overflow

**Future**: Add explicit nesting depth limits

## Extension Metadata

### Version Management

We follow semantic versioning:

```toml
# Cargo.toml
version = "0.1.0"
```

### Upgrade Path

```sql
-- Future: Support for extension updates
ALTER EXTENSION jsonb_delta UPDATE TO '0.2.0';
```

Currently, upgrades require:
1. DROP EXTENSION
2. Re-create extension
3. Recreate dependent views

**Future**: Migration scripts in `sql/jsonb_delta--0.1.0--0.2.0.sql`

## Build System

### pgrx Integration

```toml
[dependencies]
pgrx = "=0.20.1"
serde_json = "1.0"
```

### Feature Flags

```toml
[features]
pg15 = ["pgrx/pg15"]
...
pg19 = ["pgrx/pg19"]
```

**Build command**:

```bash
cargo pgrx install --pg-config=/usr/bin/pg_config --features pg19
```

## Future Architecture Improvements

### 1. Custom Memory Allocator

**Proposal**: Use `jemalloc` for better fragmentation characteristics

**Expected benefit**: 10-15% memory reduction for large documents

### 2. JIT Compilation

**Proposal**: Leverage PostgreSQL 17's JIT for hot functions

**Expected benefit**: 20-30% speedup for large batch operations

### 3. Async I/O Support

**Proposal**: Async functions for remote JSONB fetching

**Use case**: Federated view maintenance across databases

## Design Alternatives Considered

### Alternative 1: Pure PL/pgSQL Implementation

**Rejected because**:
- 10-50× slower than Rust/C
- No SIMD optimization possible
- Harder to maintain complex logic

### Alternative 2: Foreign Data Wrapper (FDW)

**Rejected because**:
- Overkill for in-database operations
- FDW overhead for local data
- Better suited for external data sources

### Alternative 3: Stored Procedures with JSON Libraries

**Rejected because**:
- Python/V8: Large runtime overhead
- Limited PostgreSQL integration
- Security concerns (sandbox escapes)

## References

- [pgrx Documentation](https://github.com/pgcentralfoundation/pgrx)
- [PostgreSQL JSONB Internals](https://www.postgresql.org/docs/current/datatype-json.html)
- [Rust Performance Book](https://nnethercote.github.io/perf-book/)
- [CQRS Pattern](https://martinfowler.com/bliki/CQRS.html)

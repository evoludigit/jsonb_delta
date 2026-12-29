# jsonb_delta API Reference

> **Incremental JSONB View Maintenance for CQRS Architectures**

This document provides comprehensive documentation for all functions in the `jsonb_delta` PostgreSQL extension.

## Table of Contents

- [Core Functions](#core-functions)
  - [jsonb_merge_shallow](#jsonb_merge_shallow)
  - [jsonb_merge_at_path](#jsonb_merge_at_path)
  - [jsonb_deep_merge](#jsonb_deep_merge)
- [Array Update Operations](#array-update-operations)
  - [jsonb_array_update_where](#jsonb_array_update_where)
  - [jsonb_array_update_where_batch](#jsonb_array_update_where_batch)
  - [jsonb_array_update_multi_row](#jsonb_array_update_multi_row)
  - [jsonb_delta_array_update_where_path](#jsonb_delta_array_update_where_path)
- [Array CRUD Operations](#array-crud-operations)
  - [jsonb_array_insert_where](#jsonb_array_insert_where)
  - [jsonb_array_delete_where](#jsonb_array_delete_where)
- [Smart Patch Functions](#smart-patch-functions)
  - [jsonb_smart_patch_scalar](#jsonb_smart_patch_scalar)
  - [jsonb_smart_patch_nested](#jsonb_smart_patch_nested)
  - [jsonb_smart_patch_array](#jsonb_smart_patch_array)
- [Helper Functions](#helper-functions)
  - [jsonb_extract_id](#jsonb_extract_id)
  - [jsonb_array_contains_id](#jsonb_array_contains_id)
  - [jsonb_delta_set_path](#jsonb_delta_set_path)
- [Changesets](#changesets)
  - [jsonb_apply_changeset](#jsonb_apply_changeset)

---

## Core Functions

### jsonb_merge_shallow

**Signature**: `jsonb_merge_shallow(target jsonb, source jsonb) → jsonb`

**Description**: Shallow merge of two JSONB objects. Source keys overwrite target keys on conflict.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: Fast top-level updates for materialized views when only specific fields change.

**Example**:

```sql
SELECT jsonb_merge_shallow(
    '{"name": "Alice", "age": 30, "city": "NYC"}'::jsonb,
    '{"age": 31, "country": "USA"}'::jsonb
);
-- Result: {"name": "Alice", "age": 31, "city": "NYC", "country": "USA"}
```

**See also**: [Performance benchmarks](./PERFORMANCE.md#jsonb_merge_shallow)

---

### jsonb_merge_at_path

**Signature**: `jsonb_merge_at_path(target jsonb, source jsonb, path text[]) → jsonb`

**Description**: Merge a JSONB object at a specific nested path within the target document.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: Update nested objects without reconstructing the entire document tree.

**Example**:

```sql
SELECT jsonb_merge_at_path(
    '{"user": {"profile": {"name": "Alice", "age": 30}}}'::jsonb,
    '{"age": 31, "city": "NYC"}'::jsonb,
    ARRAY['user', 'profile']
);
-- Result: {"user": {"profile": {"name": "Alice", "age": 31, "city": "NYC"}}}
```

---

### jsonb_deep_merge

**Signature**: `jsonb_deep_merge(target jsonb, source jsonb) → jsonb`

**Description**: Recursive deep merge for complex nested updates. Preserves existing structure while updating changed fields.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: Merge complex nested structures while preserving unmodified branches.

**Example**:

```sql
SELECT jsonb_deep_merge(
    '{"a": {"b": 1, "c": 2}, "d": 3}'::jsonb,
    '{"a": {"c": 99}, "e": 4}'::jsonb
);
-- Result: {"a": {"b": 1, "c": 99}, "d": 3, "e": 4}
```

**Note**: Arrays are replaced entirely, not merged element-by-element.

---

## Array Update Operations

### jsonb_array_update_where

**Signature**:

```sql
jsonb_array_update_where(target jsonb, array_path text, match_key text, match_value jsonb, updates jsonb) → jsonb
```

**Description**: Update a single element in a JSONB array by matching a key-value predicate.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Performance**: measured **1.7–2.5×** faster than native SQL re-aggregation for integer keys (up to ~3.9× for text keys), rising with array size. See [../benchmarks/2026-07-21-issue15-ccx13.md](../benchmarks/2026-07-21-issue15-ccx13.md).

**Use Case**: Incrementally update a single item in an array (e.g., update one order in a customer's order list).

**Example**:

```sql
SELECT jsonb_array_update_where(
    '{"orders": [{"id": 1, "status": "pending"}, {"id": 2, "status": "shipped"}]}'::jsonb,
    'orders',           -- array path
    'id',               -- match key
    '1'::jsonb,         -- match value
    '{"status": "completed", "updated_at": "2025-01-15"}'::jsonb  -- updates
);
-- Result: {"orders": [{"id": 1, "status": "completed", "updated_at": "2025-01-15"}, {"id": 2, "status": "shipped"}]}
```

**See also**: [Performance benchmarks](./PERFORMANCE.md#jsonb_array_update_where)

---

### jsonb_array_update_where_batch

**Signature**: `jsonb_array_update_where_batch(target jsonb, array_path text, match_key text, updates_array jsonb) → jsonb`

**Description**: Batch update multiple elements in a JSONB array.

`updates_array` holds objects with a `match_value` and an `updates` object. Every element with a matching key
is updated, not only the first. If two entries have the same `match_value`, the first one applies. An entry
without both fields is ignored.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Performance**: single-pass over the array instead of one pass per update.
Measured at parity (~1.07×) with native re-aggregation for 10 updates in a
100-element array, before specs were looked up by key instead of scanned for
each element. See
[../benchmarks/2026-07-21-issue15-ccx13.md](../benchmarks/2026-07-21-issue15-ccx13.md).

**Use Case**: Update multiple items in an array in a single operation.

**Example**:

```sql
SELECT jsonb_array_update_where_batch(
    '{"items": [{"id": 1, "qty": 5}, {"id": 2, "qty": 10}, {"id": 3, "qty": 3}]}'::jsonb,
    'items',
    'id',
    '[
        {"match_value": 1, "updates": {"qty": 7}},
        {"match_value": 3, "updates": {"qty": 8}}
    ]'::jsonb
);
-- Result: {"items": [{"id": 1, "qty": 7}, {"id": 2, "qty": 10}, {"id": 3, "qty": 8}]}
```

**See also**: [Performance benchmarks](./PERFORMANCE.md#jsonb_array_update_where_batch)

---

### jsonb_array_update_multi_row

**Signature**:

```sql
jsonb_array_update_multi_row(targets jsonb[], array_path text, match_key text, match_value jsonb, updates jsonb) → TABLE (result jsonb)
```

**Description**: Update arrays across multiple JSONB documents in one call.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Performance**: amortizes per-call FFI overhead across the batch. **Not
substantiated against native SQL** — this function is not in the CCX13 matrix
(it needs an array-of-documents fixture); dev-host measurements showed only ~2×
binary-vs-serde, not a ratio against a native baseline. The earlier "~4×" figure
predates measurement.

**Use Case**: Bulk update operations across multiple rows (e.g., mark all pending orders as shipped).

**Example**:

```sql
SELECT * FROM jsonb_array_update_multi_row(
    ARRAY[
        '{"orders": [{"id": 1, "status": "pending"}]}'::jsonb,
        '{"orders": [{"id": 1, "status": "pending"}, {"id": 2, "status": "shipped"}]}'::jsonb
    ],
    'orders',
    'id',
    '1'::jsonb,
    '{"status": "completed"}'::jsonb
);
-- Returns two rows with updated JSONB documents
```

**See also**: [Performance benchmarks](./PERFORMANCE.md#jsonb_array_update_multi_row)

---

### jsonb_delta_array_update_where_path

**Signature**:

```sql
jsonb_delta_array_update_where_path(target jsonb, array_key text, match_key text, match_value jsonb, update_path text, update_value jsonb) → jsonb
```

**Description**: Update a nested field in a JSONB array element using dot notation and array indexing paths.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Performance**: Same as `jsonb_array_update_where` with path navigation overhead.

**Use Case**: Update deeply nested fields in array elements (e.g., update a user's profile settings in a user array).

**Syntax**:

- Dot notation: `field.subfield` → navigate object properties
- Array indexing: `field[0]` → access array elements
- Combined: `orders[0].items[1].price` → complex nested navigation

A malformed path raises an error: an unclosed bracket (`a[1`), a leading,
trailing or double dot, a dot before a bracket (`a.[0]`), or a key right after an
index (`a[0]b`).

**Example**:

```sql
-- Update nested field in array element
SELECT jsonb_delta_array_update_where_path(
    '{"users": [{"id": 1, "profile": {"name": "Alice", "settings": {"theme": "light"}}}, {"id": 2, "profile": {"name": "Bob"}}]}'::jsonb,
    'users',                    -- array location
    'id', '1'::jsonb,          -- match condition
    'profile.settings.theme',  -- NESTED PATH to update
    '"dark"'::jsonb            -- new value
);
-- Result: {"users": [{"id": 1, "profile": {"name": "Alice", "settings": {"theme": "dark"}}}, {"id": 2, "profile": {"name": "Bob"}}]}

-- Update array element within array element
SELECT jsonb_delta_array_update_where_path(
    '{"companies": [{"id": 1, "departments": [{"name": "engineering", "employees": [{"name": "Alice", "salary": 50000}]}]}]}'::jsonb,
    'companies',
    'id', '1'::jsonb,
    'departments[0].employees[0].salary',  -- Complex nested path
    '60000'::jsonb
);
-- Result: {"companies": [{"id": 1, "departments": [{"name": "engineering", "employees": [{"name": "Alice", "salary": 60000}]}]}]}
```

**Limitations**:

- Max path depth: 100 segments
- No negative indices (use PostgreSQL's `jsonb_array_length`)
- No wildcards (use PostgreSQL's `jsonb_path_query`)

**See also**: [jsonb_delta_set_path](#jsonb_delta_set_path) for general path operations

---

## Array CRUD Operations

### jsonb_array_insert_where

**Signature**:

```sql
jsonb_array_insert_where(target jsonb, array_path text, new_element jsonb, sort_key text, sort_order text) → jsonb
```

**Description**: Insert element into JSONB array with optional sorting. Maintains order during incremental updates.

**Properties**: `IMMUTABLE PARALLEL SAFE`

**Parameters**:

- `sort_key`: Optional field to sort by (pass `NULL` to append)
- `sort_order`: `'ASC'` or `'DESC'` (pass `NULL` for no sorting)

**Use Case**: Add new items to arrays while maintaining sort order.

**Example**:

```sql
-- Insert with automatic sorting
SELECT jsonb_array_insert_where(
    '{"items": [{"id": 1, "price": 10}, {"id": 3, "price": 30}]}'::jsonb,
    'items',
    '{"id": 2, "price": 20}'::jsonb,
    'price',  -- sort by price
    'ASC'     -- ascending order
);
-- Result: {"items": [{"id": 1, "price": 10}, {"id": 2, "price": 20}, {"id": 3, "price": 30}]}

-- Insert without sorting (append)
SELECT jsonb_array_insert_where(
    '{"items": [{"id": 1}, {"id": 2}]}'::jsonb,
    'items',
    '{"id": 3}'::jsonb,
    NULL,
    NULL
);
-- Result: {"items": [{"id": 1}, {"id": 2}, {"id": 3}]}
```

---

### jsonb_array_delete_where

**Signature**: `jsonb_array_delete_where(target jsonb, array_path text, match_key text, match_value jsonb) → jsonb`

**Description**: Surgical array element deletion.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Performance**: 1.6–3.8× faster than native re-aggregation for a single-element delete, rising with array size (measured; see [../benchmarks/2026-07-21-issue15-ccx13.md](../benchmarks/2026-07-21-issue15-ccx13.md)).

**Use Case**: Remove specific items from arrays without rebuilding.

**Example**:

```sql
SELECT jsonb_array_delete_where(
    '{"items": [{"id": 1, "name": "A"}, {"id": 2, "name": "B"}, {"id": 3, "name": "C"}]}'::jsonb,
    'items',
    'id',
    '2'::jsonb
);
-- Result: {"items": [{"id": 1, "name": "A"}, {"id": 3, "name": "C"}]}
```

**See also**: [Performance benchmarks](./PERFORMANCE.md#jsonb_array_delete_where)

---

## Smart Patch Functions

The "smart patch" functions provide intelligent merge behavior suitable for incremental view maintenance.

### jsonb_smart_patch_scalar

**Signature**: `jsonb_smart_patch_scalar(target jsonb, source jsonb) → jsonb`

**Description**: Intelligent shallow merge for top-level object updates. Simplifies incremental view maintenance logic.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: Apply partial updates to materialized view rows.

**Example**:

```sql
SELECT jsonb_smart_patch_scalar(
    '{"name": "Alice", "age": 30, "status": "active"}'::jsonb,
    '{"age": 31}'::jsonb
);
-- Result: {"name": "Alice", "age": 31, "status": "active"}
```

---

### jsonb_smart_patch_nested

**Signature**: `jsonb_smart_patch_nested(target jsonb, source jsonb, path text[]) → jsonb`

**Description**: Merge JSONB at nested path within document. Array-based path specification for flexible updates.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: Update nested structures in materialized views.

**Example**:

```sql
SELECT jsonb_smart_patch_nested(
    '{"user": {"profile": {"name": "Alice", "verified": false}}}'::jsonb,
    '{"verified": true}'::jsonb,
    ARRAY['user', 'profile']
);
-- Result: {"user": {"profile": {"name": "Alice", "verified": true}}}
```

---

### jsonb_smart_patch_array

**Signature**: `jsonb_smart_patch_array(target jsonb, source jsonb, array_path text, match_key text, match_value jsonb) → jsonb`

**Description**: Update specific element within JSONB array. Combines search and update in single operation.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: Targeted updates to array elements based on predicates.

**Example**:

```sql
SELECT jsonb_smart_patch_array(
    '{"items": [{"id": 1, "qty": 5}, {"id": 2, "qty": 10}]}'::jsonb,
    '{"qty": 15, "updated": true}'::jsonb,
    'items',
    'id',
    '2'::jsonb
);
-- Result: {"items": [{"id": 1, "qty": 5}, {"id": 2, "qty": 15, "updated": true}]}
```

---

## Helper Functions

### jsonb_extract_id

**Signature**: `jsonb_extract_id(data jsonb, key text DEFAULT 'id') → text`

**Description**: Extract ID values from JSONB objects. Defaults to "id" key for convenience.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: Extract identifiers for joins or lookups.

**Example**:

```sql
SELECT jsonb_extract_id('{"id": "user_123", "name": "Alice"}'::jsonb);
-- Result: "user_123"

SELECT jsonb_extract_id('{"uuid": "abc-def-ghi", "name": "Bob"}'::jsonb, 'uuid');
-- Result: "abc-def-ghi"
```

---

### jsonb_array_contains_id

**Signature**: `jsonb_array_contains_id(data jsonb, array_path text, id_key text, id_value jsonb) → bool`

**Description**: Fast existence checking for array elements. Optimized for view maintenance workflows.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: Check if an array contains an element with a specific ID before inserting.

**Example**:

```sql
SELECT jsonb_array_contains_id(
    '{"items": [{"id": 1, "name": "A"}, {"id": 2, "name": "B"}]}'::jsonb,
    'items',
    'id',
    '2'::jsonb
);
-- Result: true

SELECT jsonb_array_contains_id(
    '{"items": [{"id": 1, "name": "A"}, {"id": 2, "name": "B"}]}'::jsonb,
    'items',
    'id',
    '99'::jsonb
);
-- Result: false
```

---

### jsonb_delta_set_path

**Signature**: `jsonb_delta_set_path(target jsonb, path text, value jsonb) → jsonb`

**Description**: Set a value at any nested path in a JSONB document using dot notation and array indexing.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Use Case**: General-purpose path-based updates for complex JSONB structures.

**Syntax**: Same as `jsonb_delta_array_update_where_path` - supports dot notation and array indexing.

**Example**:

```sql
-- Set nested object field
SELECT jsonb_delta_set_path(
    '{"user": {"profile": {"settings": {}}}}'::jsonb,
    'user.profile.settings.theme',
    '"dark"'::jsonb
);
-- Result: {"user": {"profile": {"settings": {"theme": "dark"}}}}

-- Set array element
SELECT jsonb_delta_set_path(
    '{"items": []}'::jsonb,
    'items[0]',
    '{"name": "first item", "qty": 1}'::jsonb
);
-- Result: {"items": [{"name": "first item", "qty": 1}]}

-- Complex nested path
SELECT jsonb_delta_set_path(
    '{"orders": [{"items": [{}]}]}'::jsonb,
    'orders[0].items[0].price',
    '29.99'::jsonb
);
-- Result: {"orders": [{"items": [{"price": 29.99}]}]}
```

**Note**: Creates intermediate objects/arrays as needed. Use with caution as it may create deeply nested structures.

**See also**: [jsonb_delta_array_update_where_path](#jsonb_delta_array_update_where_path) for array-specific updates

---

## Changesets

### jsonb_apply_changeset

**Signature**: `jsonb_apply_changeset(doc jsonb, ops jsonb) → jsonb`

**Description**: Apply an ordered array of operations to a document in one pass. Each operation sees the effect of the previous ones. Everything the operations do not touch is preserved exactly.

**Properties**: `IMMUTABLE STRICT PARALLEL SAFE`

**Operations**: each is an object with an `op` field.

| `op` | Fields | Effect |
|------|--------|--------|
| `set` | `path`, `value` | Set the value at `path`, creating what is missing |
| `remove` | `path` | Remove the key or index; nothing happens if it is absent |
| `merge` | `value` (object), `path` optional | Shallow-merge into the object at `path` |
| `deep_merge` | `value` (object), `path` optional | Merge recursively into the object at `path` |
| `increment` | `path`, `by` (number) | Add `by` exactly; an absent or null target counts as 0 |
| `array_update` | `path`, `match_key`, `match_value`, `value` (object) | Shallow-merge into the first matching element |
| `array_update_all` | same | Shallow-merge into every matching element |
| `array_replace` | `path`, `match_key`, `match_value`, `value` | Replace the first matching element |
| `array_upsert` | `path`, `match_key`, `match_value`, `value` (object), `sort_key` and `sort_order` optional | Update the first match, or insert `value` |
| `array_delete` | `path`, `match_key`, `match_value` | Remove the first matching element |
| `array_insert` | `path`, `value`, `sort_key` and `sort_order` optional | Insert, in order if `sort_key` is given, else at the end |

`path` is a string (`"author.stats"`, `"items[0].id"`) or an array of segments (`["items", 0, "id"]`).
Without a path, `merge` and `deep_merge` apply to the whole document. Numbers match by value: `1` matches `1.0`.

**Errors**: a malformed operation raises an error naming its position, counted from 0. A changeset may hold 10,000 operations; see also [Memory per Call](#memory-per-call).

**Example**:

```sql
SELECT jsonb_apply_changeset(
    '{"posts": [{"id": 1, "title": "Old"}, {"id": 2}], "stats": {"posts": 2}}'::jsonb,
    '[
        {"op": "array_update", "path": "posts", "match_key": "id", "match_value": 1, "value": {"title": "New"}},
        {"op": "array_delete", "path": "posts", "match_key": "id", "match_value": 2},
        {"op": "increment", "path": "stats.posts", "by": -1}
    ]'::jsonb
);
-- Result: {"posts": [{"id": 1, "title": "New"}], "stats": {"posts": 1}}
```

---

## Performance Considerations

All functions in this extension are marked as:
- **IMMUTABLE**: Same inputs always produce same outputs (enables caching and query optimization)
- **STRICT**: Returns NULL if any input is NULL, see [NULL Arguments](#null-arguments) (PostgreSQL can short-circuit evaluation)
- **PARALLEL SAFE**: Can be safely executed in parallel query plans

For detailed performance benchmarks and comparisons with native PostgreSQL operations, see [PERFORMANCE.md](./PERFORMANCE.md).

## Error Handling

All functions validate their inputs and will raise PostgreSQL errors for:
- Invalid JSONB structure (when expecting objects but receiving arrays/scalars)
- Invalid path specifications
- Type mismatches

Example error:

```sql
SELECT jsonb_merge_shallow('"not an object"'::jsonb, '{}'::jsonb);
-- ERROR: target argument must be a JSONB object, got: string
```

## Security & Limits

### Array Size Cap

Array indices used in path operations (`jsonb_delta_set_path`, `jsonb_delta_array_update_where_path`) are capped at **100,000**.
Requests for larger indices return an error: `Array index N exceeds maximum allowed size 100000`.

### Memory per Call

- One call, including a whole `jsonb_apply_changeset`, may add at most **100,000** nulls to reach indices beyond the end of arrays.
- In one `jsonb_apply_changeset`, the copies `array_update_all` makes of its `value` may total at most **256 MB**, the largest document PostgreSQL can store.

### Cancellation

Functions that walk a document check for interrupts, so `statement_timeout` and `pg_cancel_backend` stop them.

### Path Key Length

Individual key segments in dot-notation paths are capped at **256 bytes**. Longer segments return an error: `Invalid path: key segment exceeds maximum allowed length 256`.

### Nesting Depth

A limit of **1,000 levels** applies where a function has to descend into a document level by level:

- `jsonb_apply_changeset`: the document and the operations
- `jsonb_deep_merge`: `source`

Deeper documents return an error: `JSONB nesting too deep (max 1000, found depth 1001)`.
The other functions copy what they do not change without descending into it, and accept any document PostgreSQL can store.

### Path Length

A path may have at most **1,000 segments**, whether given as text or as an array. Longer ones return an error: `Invalid path: path has more than 1000 segments`.

### Matching Elements

`match_value` is compared with the element's `match_key` as `jsonb` equality does: `1` matches `1.0`, but not
`"1"`. It should be a string, number, boolean or `null`. An array or object matches nothing, except in
`jsonb_apply_changeset`, which compares it by value.

### NULL Arguments

Every function returns NULL if an argument is NULL, except for the optional `sort_key` and `sort_order` of `jsonb_array_insert_where`.
A NULL *element* in the `path` array of `jsonb_merge_at_path` or `jsonb_smart_patch_nested` raises an error.

### Non-empty `match_key`

All array-matching functions (`jsonb_array_update_where`, `jsonb_array_delete_where`, etc.) require a non-empty `match_key`. Passing an empty string returns an error: `match_key must not be empty`.

## See Also

- [PERFORMANCE.md](./PERFORMANCE.md) - Detailed performance benchmarks
- [ARCHITECTURE.md](./ARCHITECTURE.md) - Design decisions and implementation details
- [README.md](../README.md) - Quick start guide and overview

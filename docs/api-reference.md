# API Reference

Every function takes a document, returns a changed copy, and leaves the rest of the document as it was. To store the
result, use it in an `UPDATE`.

| To | Use |
| --- | --- |
| Change one element of an array | [jsonb_array_update_where](#jsonb_array_update_where) |
| Change a field deep inside one element | [jsonb_delta_array_update_where_path](#jsonb_delta_array_update_where_path) |
| Change many elements of one array | [jsonb_array_update_where_batch](#jsonb_array_update_where_batch) |
| Change the same element in many documents | [jsonb_array_update_multi_row](#jsonb_array_update_multi_row) |
| Insert an element, in order or at the end | [jsonb_array_insert_where](#jsonb_array_insert_where) |
| Delete one element | [jsonb_array_delete_where](#jsonb_array_delete_where) |
| Find out whether an array has an element | [jsonb_array_contains_id](#jsonb_array_contains_id) |
| Merge top-level keys | [jsonb_merge_shallow](#jsonb_merge_shallow) |
| Merge into a nested object | [jsonb_merge_at_path](#jsonb_merge_at_path) |
| Merge at every level | [jsonb_deep_merge](#jsonb_deep_merge) |
| Set the value at a path | [jsonb_delta_set_path](#jsonb_delta_set_path) |
| Make several changes of any kind | [jsonb_apply_changeset](#jsonb_apply_changeset) |
| Read the id of a document | [jsonb_extract_id](#jsonb_extract_id) |

[jsonb_smart_patch_scalar](#jsonb_smart_patch_scalar), [jsonb_smart_patch_nested](#jsonb_smart_patch_nested) and
[jsonb_smart_patch_array](#jsonb_smart_patch_array) are other names for three of these.

## Common rules

These hold for every function unless its section says otherwise.

- **Volatility**: all functions are `IMMUTABLE` and `PARALLEL SAFE`.
- **NULL**: the result is NULL (no rows, for `jsonb_array_update_multi_row`) if an argument is NULL. The exceptions are `sort_key` and `sort_order` of
  `jsonb_array_insert_where`. A NULL *element* in a `path` array raises an error.
- **Arrays**: `array_path` is the name of a top-level key, not a path. For an array deeper in the document, use
  [jsonb_apply_changeset](#jsonb_apply_changeset).
- **Matching**: an element matches if its `match_key` equals `match_value`, compared as `jsonb` compares: `1` matches
  `1.0`, but not `"1"`. `match_value` should be a string, number, boolean or `null`. An array or object matches
  nothing, except in `jsonb_apply_changeset`. `match_key` must not be empty.
- **No match**: if no element matches, the document is returned as it is.
- **Invalid arguments** raise an error, for example a target that is not an object:

```sql
SELECT jsonb_merge_shallow('"not an object"'::jsonb, '{}'::jsonb);
-- ERROR: target argument must be a JSONB object, got: string
```

What happens if the array or path is not there ([jsonb_apply_changeset](#jsonb_apply_changeset) has its own rules):

| Function | Missing | Another type is there |
| --- | --- | --- |
| `jsonb_array_update_where`, `_batch`, `_multi_row`, `_path`, `jsonb_smart_patch_array` | Error | Error |
| `jsonb_array_delete_where` | Unchanged | Unchanged |
| `jsonb_array_contains_id` | `false` | `false` |
| `jsonb_array_insert_where` | Array is created | Error |
| `jsonb_merge_at_path`, `jsonb_smart_patch_nested` | Objects are created | Error |
| `jsonb_delta_set_path` | Objects and arrays are created | It is replaced |

## Arrays

### jsonb_array_update_where

```text
jsonb_array_update_where(target jsonb, array_path text, match_key text, match_value jsonb, updates jsonb) → jsonb
```

Merges the object `updates` into the first matching element, as `||` does.

```sql
SELECT jsonb_array_update_where(
    '{"orders": [{"id": 1, "status": "pending"}, {"id": 2, "status": "shipped"}]}',
    'orders',
    'id', '1',
    '{"status": "completed"}'
);
-- Result: {"orders": [{"id": 1, "status": "completed"}, {"id": 2, "status": "shipped"}]}

SELECT jsonb_array_update_where('{"orders": []}', 'items', 'id', '1', '{"status": "completed"}');
-- ERROR: Path 'items' does not exist in document
```

---

### jsonb_array_update_where_batch

```text
jsonb_array_update_where_batch(target jsonb, array_path text, match_key text, updates_array jsonb) → jsonb
```

Changes many elements in one pass. `updates_array` holds objects with a `match_value` and an `updates` object. *Every*
element with a matching key is updated, not only the first. If two entries have the same `match_value`, the first one
applies. An entry without both fields is ignored.

```sql
SELECT jsonb_array_update_where_batch(
    '{"items": [{"id": 1, "qty": 5}, {"id": 2, "qty": 10}, {"id": 3, "qty": 3}]}',
    'items',
    'id',
    '[
        {"match_value": 1, "updates": {"qty": 7}},
        {"match_value": 3, "updates": {"qty": 8}}
    ]'
);
-- Result: {"items": [{"id": 1, "qty": 7}, {"id": 2, "qty": 10}, {"id": 3, "qty": 8}]}
```

---

### jsonb_array_update_multi_row

```text
jsonb_array_update_multi_row(targets jsonb[], array_path text, match_key text, match_value jsonb, updates jsonb)
    → TABLE (result jsonb)
```

Makes the change of `jsonb_array_update_where` in each document, and returns one row for each, in the same order. A document
that is NULL gets no row.

```sql
SELECT result FROM jsonb_array_update_multi_row(
    ARRAY[
        '{"orders": [{"id": 1, "status": "pending"}]}',
        '{"orders": [{"id": 1, "status": "pending"}, {"id": 2, "status": "shipped"}]}'
    ]::jsonb[],
    'orders',
    'id', '1',
    '{"status": "completed"}'
);
-- Result: {"orders": [{"id": 1, "status": "completed"}]}
-- {"orders": [{"id": 1, "status": "completed"}, {"id": 2, "status": "shipped"}]}
```

To change rows of a table, call `jsonb_array_update_where` in an `UPDATE`: it needs no matching of results to rows.

---

### jsonb_delta_array_update_where_path

```text
jsonb_delta_array_update_where_path(
    target jsonb, array_key text, match_key text, match_value jsonb, update_path text, update_value jsonb
) → jsonb
```

Sets the value at `update_path` inside the first matching element. The path is written as described in
[Paths](#paths), and what is missing along it is created. It must start with a key.

```sql
SELECT jsonb_delta_array_update_where_path(
    '{"users": [{"id": 1, "profile": {"name": "Alice", "settings": {"theme": "light"}}}, {"id": 2}]}',
    'users',
    'id', '1',
    'profile.settings.theme',
    '"dark"'
);
-- Result: {"users": [{"id": 1, "profile": {"name": "Alice", "settings": {"theme": "dark"}}}, {"id": 2}]}

SELECT jsonb_delta_array_update_where_path('{"users": [{"id": 1, "tags": ["a", "b"]}]}', 'users', 'id', '1', 'tags[0]', '"c"');
-- Result: {"users": [{"id": 1, "tags": ["c", "b"]}]}
```

---

### jsonb_array_insert_where

```text
jsonb_array_insert_where(target jsonb, array_path text, new_element jsonb, sort_key text, sort_order text) → jsonb
```

Inserts `new_element` where it belongs in an array that is already sorted by `sort_key`, or at the end if `sort_key`
is NULL or `new_element` does not have it. `sort_order` is `'ASC'`, the default if it is NULL, or `'DESC'`.

```sql
SELECT jsonb_array_insert_where(
    '{"items": [{"id": 1, "price": 10}, {"id": 3, "price": 30}]}',
    'items',
    '{"id": 2, "price": 20}',
    'price', 'ASC'
);
-- Result: {"items": [{"id": 1, "price": 10}, {"id": 2, "price": 20}, {"id": 3, "price": 30}]}

SELECT jsonb_array_insert_where('{"items": [{"id": 1}]}', 'items', '{"id": 2}', NULL, NULL);
-- Result: {"items": [{"id": 1}, {"id": 2}]}
```

It does not sort the array: in one that is not sorted, the position is unspecified. The order is: elements without
the key, `null`, `false`, `true`, numbers by value, then strings by their UTF-8 bytes, as `ORDER BY ... COLLATE "C"`
sorts them. `'DESC'` reverses it, except that elements without the key stay first. A new element without the key goes at
the end.

It does not look for an element with the same id; see `array_upsert` in [jsonb_apply_changeset](#jsonb_apply_changeset).

---

### jsonb_array_delete_where

```text
jsonb_array_delete_where(target jsonb, array_path text, match_key text, match_value jsonb) → jsonb
```

Deletes the first matching element.

```sql
SELECT jsonb_array_delete_where(
    '{"items": [{"id": 1, "name": "A"}, {"id": 2, "name": "B"}, {"id": 3, "name": "C"}]}',
    'items',
    'id', '2'
);
-- Result: {"items": [{"id": 1, "name": "A"}, {"id": 3, "name": "C"}]}
```

---

### jsonb_array_contains_id

```text
jsonb_array_contains_id(data jsonb, array_path text, id_key text, id_value jsonb) → boolean
```

Whether an element matches.

```sql
SELECT jsonb_array_contains_id('{"items": [{"id": 1}, {"id": 2}]}', 'items', 'id', '2');
-- Result: true

SELECT jsonb_array_contains_id('{"items": [{"id": 1}, {"id": 2}]}', 'items', 'id', '99');
-- Result: false
```

An index cannot answer this function. To find rows in a large table, use the `@>` operator, which a GIN index
supports: see [Finding the rows to change](integration-guide.md#finding-the-rows-to-change).

## Objects

### jsonb_merge_shallow

```text
jsonb_merge_shallow(target jsonb, source jsonb) → jsonb
```

Adds the keys of `source` to `target`, replacing those that exist. This is what `||` does with two objects; unlike
`||`, it raises an error for anything else.

```sql
SELECT jsonb_merge_shallow(
    '{"name": "Alice", "age": 30, "city": "NYC"}',
    '{"age": 31, "country": "USA"}'
);
-- Result: {"name": "Alice", "age": 31, "city": "NYC", "country": "USA"}
```

---

### jsonb_merge_at_path

```text
jsonb_merge_at_path(target jsonb, source jsonb, path text[]) → jsonb
```

Does the same with the object at `path`, given as an array of keys. An empty array means the document itself.

```sql
SELECT jsonb_merge_at_path(
    '{"user": {"profile": {"name": "Alice", "age": 30}}}',
    '{"age": 31, "city": "NYC"}',
    ARRAY['user', 'profile']
);
-- Result: {"user": {"profile": {"name": "Alice", "age": 31, "city": "NYC"}}}
```

---

### jsonb_deep_merge

```text
jsonb_deep_merge(target jsonb, source jsonb) → jsonb
```

Merges objects at every level. Anything else in `source`, arrays included, replaces what `target` has.

```sql
SELECT jsonb_deep_merge(
    '{"a": {"b": 1, "c": 2}, "tags": ["old", "older"]}',
    '{"a": {"c": 99}, "tags": ["new"]}'
);
-- Result: {"a": {"b": 1, "c": 99}, "tags": ["new"]}

-- A shallow merge loses "b":
SELECT jsonb_merge_shallow('{"a": {"b": 1, "c": 2}}', '{"a": {"c": 99}}');
-- Result: {"a": {"c": 99}}
```

---

### jsonb_delta_set_path

```text
jsonb_delta_set_path(target jsonb, path text, value jsonb) → jsonb
```

Sets the value at a path, written as described in [Paths](#paths).

```sql
SELECT jsonb_delta_set_path(
    '{"orders": [{"items": [{"price": 10}]}]}',
    'orders[0].items[0].price',
    '29.99'
);
-- Result: {"orders": [{"items": [{"price": 29.99}]}]}
```

What is missing is created, and an index beyond the end of an array fills the gap with `null`. A value that is in the
way is replaced:

```sql
SELECT jsonb_delta_set_path('{"items": ["a"]}', 'items[2]', '"c"');
-- Result: {"items": ["a", null, "c"]}

SELECT jsonb_delta_set_path('{"user": "Alice"}', 'user.name', '"Alice"');
-- Result: {"user": {"name": "Alice"}}
```

---

### jsonb_extract_id

```text
jsonb_extract_id(data jsonb, key text DEFAULT 'id') → text
```

Returns the string or number at a top-level key as text, and NULL for anything else.

```sql
SELECT jsonb_extract_id('{"id": 42, "name": "Alice"}');
-- Result: 42

SELECT jsonb_extract_id('{"uuid": "abc-def-ghi"}', 'uuid');
-- Result: abc-def-ghi

SELECT jsonb_extract_id('{"id": {"nested": true}}');
-- Result: NULL
```

## Smart patch functions

Other names for functions above. `source` is always the second argument.

### jsonb_smart_patch_scalar

```text
jsonb_smart_patch_scalar(target jsonb, source jsonb) → jsonb
```

The same as [jsonb_merge_shallow](#jsonb_merge_shallow).

```sql
SELECT jsonb_smart_patch_scalar('{"name": "Alice", "age": 30}', '{"age": 31}');
-- Result: {"name": "Alice", "age": 31}
```

### jsonb_smart_patch_nested

```text
jsonb_smart_patch_nested(target jsonb, source jsonb, path text[]) → jsonb
```

The same as [jsonb_merge_at_path](#jsonb_merge_at_path).

```sql
SELECT jsonb_smart_patch_nested(
    '{"user": {"name": "Alice", "verified": false}}',
    '{"verified": true}',
    ARRAY['user']
);
-- Result: {"user": {"name": "Alice", "verified": true}}
```

### jsonb_smart_patch_array

```text
jsonb_smart_patch_array(target jsonb, source jsonb, array_path text, match_key text, match_value jsonb) → jsonb
```

The same as [jsonb_array_update_where](#jsonb_array_update_where).

```sql
SELECT jsonb_smart_patch_array(
    '{"items": [{"id": 1, "qty": 5}, {"id": 2, "qty": 10}]}',
    '{"qty": 15}',
    'items',
    'id', '2'
);
-- Result: {"items": [{"id": 1, "qty": 5}, {"id": 2, "qty": 15}]}
```

## Changesets

### jsonb_apply_changeset

```text
jsonb_apply_changeset(doc jsonb, ops jsonb) → jsonb
```

Applies an array of operations in order, each seeing the effect of those before it. What they do not touch stays
exactly as it was.

| `op` | Fields | Effect |
| ------ | -------- | -------- |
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

`path` is a string, as described in [Paths](#paths), or an array of keys and indexes: `["items", 0, "id"]`. Unlike
`array_path` elsewhere, it can lead to an array at any depth. Without a path, `merge` and `deep_merge` apply to the
whole document.

If what `path` leads to is missing or has another type:

| `op` | Missing | Another type is there |
| --- | --- | --- |
| `array_update`, `array_update_all`, `array_replace`, `array_delete`, `remove` | Unchanged | Unchanged |
| `array_upsert`, `array_insert` | Array is created | Error; `null` becomes an array |
| `increment` | Counts as 0 | Error; `null` counts as 0 |
| `set`, `merge`, `deep_merge` | Created | It is replaced |

An operation that creates what is missing also replaces a value that is in its way.

```sql
SELECT jsonb_apply_changeset(
    '{"posts": [{"id": 1, "title": "Old"}, {"id": 2}], "stats": {"posts": 2}}',
    '[
        {"op": "array_update", "path": "posts", "match_key": "id", "match_value": 1, "value": {"title": "New"}},
        {"op": "array_delete", "path": "posts", "match_key": "id", "match_value": 2},
        {"op": "increment", "path": "stats.posts", "by": -1}
    ]'
);
-- Result: {"posts": [{"id": 1, "title": "New"}], "stats": {"posts": 1}}
```

An invalid operation raises an error that names its position, counted from 0:

```sql
SELECT jsonb_apply_changeset('{}', '[{"op": "set", "path": "a", "value": 1}, {"op": "rename", "path": "a"}]');
-- ERROR: changeset op #1 has unknown op type: rename
```

For one or two changes, the functions above are faster: see [PERFORMANCE.md](PERFORMANCE.md#changesets).

## Paths

Where a path is a `text`:

- `field.subfield` is a key in an object
- `field[0]` is an index in an array, counted from 0
- `orders[0].items[1].price` combines them

A malformed path raises an error: an unclosed bracket (`a[1`), a leading, trailing or double dot, a dot before a
bracket (`a.[0]`), or a key right after an index (`a[0]b`). Negative indexes and wildcards are not supported. A key
that contains a dot or bracket can only be given where the path is an array.

## Limits

Beyond these, a function raises an error.

| Limit | Applies to |
| --- | --- |
| 200 segments in a path, whether `text` or array | Every path |
| 256 bytes in a key of a path | Paths given as `text` |
| Array index below 100,000 | Every path |
| 100,000 `null`s added in one call to reach indexes beyond the end of arrays | Every path |
| 200 levels of nesting | The document and operations of `jsonb_apply_changeset`, and the `source` of `jsonb_deep_merge` |
| 10,000 operations | `jsonb_apply_changeset` |
| 512 MB of memory beyond what the arguments take: for copies of a value into several elements, containers created along paths, and numbers written out in full | `jsonb_apply_changeset` and, for the copies, `jsonb_array_update_where_batch` |

The other functions copy what they do not change without descending into it, and accept any document PostgreSQL can
store. All functions that walk a document can be stopped by `statement_timeout` and `pg_cancel_backend`. While PostgreSQL copies
one large nested value, the stop waits for the end of that copy, as it does with `||` and `jsonb_set`.

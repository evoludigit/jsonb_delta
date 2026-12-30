# Architecture

`jsonb_delta` is a PostgreSQL extension written in Rust with [pgrx](https://github.com/pgcentralfoundation/pgrx). Its
functions take a `jsonb` document and return a changed copy. They keep no state, read no tables and run no SQL.

## Where the time goes

An application that keeps denormalized documents changes a small part of a large document. The usual ways to do that cost
much more than the change:

- Native SQL finds an array element by its key only by taking the array apart, changing each element that matches, and
  aggregating the array again.
- An extension that uses pgrx's `JsonB` type converts the document to text, parses that into a tree, and does both again
  for the result.

The functions walk the form in which PostgreSQL stores the document instead. A key or element that does not change is
copied without being decoded. [PERFORMANCE.md](PERFORMANCE.md) has the measurements.

The exception is `jsonb_apply_changeset`, whose operations can touch any place in any order. It converts the document to
a tree once, applies all operations, and converts it back. That is why it is slower than the other functions for one or
two changes, and much faster for many.

PostgreSQL stores a changed row as a new version whatever function computed it, so none of this saves the cost of
writing the document.

## Modules

The exported functions are in `src/binary/`:

| File | Content |
| --- | --- |
| `array.rs` | Updating, deleting and inserting elements of a top-level array |
| `merge.rs` | Shallow, nested and deep merges |
| `path.rs` | Setting a value at a nested path |
| `changeset.rs` | `jsonb_apply_changeset`: conversion to `serde_json::Value` and back |
| `lookup.rs` | `jsonb_array_contains_id` and `jsonb_extract_id` |
| `value.rs` | Reading a stored document |
| `builder.rs` | Building one |
| `datum.rs` | SQL arguments and results |

The rest of `src/` is plain Rust without PostgreSQL, which is what the fuzz targets compile:

| File | Content |
| --- | --- |
| `changeset.rs` | The operations of a changeset |
| `path.rs` | Parsing paths, and setting a value at one |
| `number.rs` | Exact comparison and addition of decimals |
| `value.rs` | Finding, ordering and merging values |
| `depth.rs` | Limits on nesting, path length, array indexes and memory |

## Unsafe code

PostgreSQL's C functions trust their callers. `value.rs`, `builder.rs` and `datum.rs` wrap them so that safe code cannot
misuse them: values borrow the document they point into, and the builder checks that the pieces it is given make a
document. In code that ships, only these three
files contain `unsafe`; the compiler refuses it in the others.

## Errors

A function raises an error for an argument that cannot be right, such as a target that is not an object. So do the
functions that update one array if it does not exist: returning the document unchanged would leave it out of date without
anyone noticing. An element that does not match is not an error, because an `UPDATE` may well cover rows that do not
contain it. Deleting from an array that does not exist is not an error either, since the element is gone, nor are the
array updates of a changeset.

The rules for each function are in the [API reference](api-reference.md#common-rules), and
`src/argument_rules.rs` tests them.

## How results are checked

`src/reference.rs` implements every exported function a second time, without `unsafe` and as simply as possible. It
exists only in test builds, which compare the two on random documents. For `jsonb_apply_changeset` it repeats only the conversions; the operations
themselves are the same code. Other tests compare results with native SQL.
[TESTING.md](../TESTING.md) describes all the tests.

## Compatibility

`src/contract.rs` fixes the name, arguments, result and markings of every function, because
[other extensions](COMPATIBILITY.md#pg_tviews) depend on them. CI compares the SQL that pgrx generates with the install
script of the current version. A signature cannot change by accident.

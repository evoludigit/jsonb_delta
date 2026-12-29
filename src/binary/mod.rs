//! Spike: operate on `PostgreSQL`'s binary JSONB directly, without materializing
//! the document.
//!
//! # Why this exists
//!
//! Measurement (`benchmarks/2026-07-20-issue15-ccx13.md`) established that
//! essentially 100% of this extension's cost is a document round trip, and that
//! the element matching and mutation the extension actually does is free by
//! comparison. On a 1000-element document, a no-op that parses and re-serializes
//! costs 2.45 ms while a real update costs 2.25 ms -- the work is not measurable
//! next to the conversion.
//!
//! The conversion is worse than "serde is slow". `pgrx::JsonB` converts by
//! calling `PostgreSQL`'s `jsonb_out` to render the document as *text*, parsing
//! that text with `serde_json`, and reversing both steps on the way out. That is
//! four passes over the document, two of them through a text representation that
//! nothing needs.
//!
//! `PostgreSQL`'s own operators do none of this: `||` merges two documents in
//! 0.25 ms on the same input, ~10x faster than our no-op.
//!
//! # Why `unsafe` is justified here
//!
//! There is no safe route to this. `pgrx` models `jsonb` only as
//! `JsonB(serde_json::Value)`, so the binary representation is reachable only
//! through the C API (`JsonbIteratorInit`, `JsonbIteratorNext`, `pushJsonbValue`,
//! `JsonbValueToJsonb`). This module is the only place in the crate that uses
//! `unsafe`, and it is confined to walking and rebuilding a container.
//!
//! Correctness is not asserted on the strength of this reasoning: the benchmark
//! harness compares this function's output byte-for-byte against the native `||`
//! operator across the whole size sweep and refuses to report a ratio if they
//! ever differ.

mod array;
mod builder;
mod changeset;
mod datum;
mod lookup;
mod merge;
mod path;
mod value;

#[cfg(any(test, feature = "pg_test"))]
mod tests;

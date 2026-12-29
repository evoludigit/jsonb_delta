//! The exported functions, working on documents in the form in which `PostgreSQL`
//! stores them.
//!
//! `pgrx` offers `jsonb` only as a `serde_json::Value`, which costs a trip through
//! text in each direction, many times the cost of the change itself. Walking the
//! stored form decodes only what it has to.
//!
//! # Unsafe code
//!
//! All of it is in four files, behind interfaces that safe code cannot misuse:
//!
//! - `datum`: arguments and results
//! - `value`: reading a document
//! - `builder`: building one
//! - `encoding`: text in other encodings than UTF-8
//!
//! The files with the exported functions forbid it. The types borrow what they point
//! to, and rely on one rule: memory that `PostgreSQL` allocates during a call lives
//! until that call ends, so none of these types may be kept for longer.

#[allow(unsafe_code, reason = "described above")]
mod builder;
#[allow(unsafe_code, reason = "described above")]
mod datum;
#[allow(unsafe_code, reason = "described above")]
mod encoding;
#[allow(unsafe_code, reason = "described above")]
mod value;

#[forbid(unsafe_code)]
mod array;
#[forbid(unsafe_code)]
mod changeset;
#[forbid(unsafe_code)]
mod lookup;
#[forbid(unsafe_code)]
mod merge;
#[forbid(unsafe_code)]
mod path;

#[cfg(any(test, feature = "pg_test"))]
mod tests;

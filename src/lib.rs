//! Targeted updates of JSONB documents, as a `PostgreSQL` extension.
//!
//! `binary` holds the exported functions; they work on the form in which
//! `PostgreSQL` stores a document. `changeset`, `depth`, `number`, `path` and
//! `value` are plain Rust and know nothing of `PostgreSQL`.
//
// Copyright (c) 2025, Lionel Hamayon
// Licensed under the PostgreSQL License

pgrx::pg_module_magic!();

/// The exact `serde_json` this crate was built against.
///
/// `path::navigate_path` and friends take and return `serde_json::Value`, so a
/// caller that constructs values with its *own* `serde_json` gets a type error
/// whenever Cargo resolves two copies -- the error reads
/// "expected `serde_json::value::Value`, found `Value`", which is memorable for
/// the wrong reasons.
///
/// That is not hypothetical here. Under `--features pg_test`, `pgrx-tests`
/// straddles the normal and build-dependency graphs, which resolver v2 keeps
/// separately feature-resolved, so two `serde_json` compilations of the *same
/// version* end up in scope and the doctests below stop compiling. Going through
/// this re-export pins the identity and the problem disappears.
pub use serde_json;

mod binary;
mod changeset;
mod depth;
mod number;
pub mod path; // Public for its documentation examples.
mod value;

pub use changeset::{apply_changeset, MAX_CHANGESET_OPS};
pub use depth::{validate_depth, MAX_JSONB_DEPTH};
pub use path::*;
pub use value::{compare_values, deep_merge_recursive, find_insertion_point};

/// What `cargo pgrx test` calls before starting the server.
#[cfg(test)]
pub mod pg_test {
    pub fn setup(_options: Vec<&str>) {}

    #[must_use]
    pub fn postgresql_conf_options() -> Vec<&'static str> {
        vec![]
    }
}

// Tests that need more than one module, and what they compare with.
#[cfg(any(test, feature = "pg_test"))]
mod argument_rules;
#[cfg(any(test, feature = "pg_test"))]
mod contract;
#[cfg(test)]
mod property_tests;
#[cfg(any(test, feature = "pg_test"))]
mod reference;
#[cfg(any(test, feature = "pg_test"))]
mod resource_limits;
#[cfg(any(test, feature = "pg_test"))]
mod sql_properties;

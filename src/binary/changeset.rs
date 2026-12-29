//! Applying a changeset.
//!
//! Its operations touch any place in any order, each seeing the effect of those
//! before it, so the document is converted to a `serde_json::Value`, edited and
//! converted back. What the changeset does not touch comes out as it went in:
//! numbers are carried as decimal text.

use pgrx::prelude::*;
use serde_json::{Map, Value as Json};

use super::builder::Builder;
use super::datum::RawJsonb;
use super::value::{as_utf8, check_stack_depth, Kind, Value};
use crate::changeset::{apply_op, MAX_CHANGESET_OPS};
use crate::depth::{Allowance, MAX_JSONB_DEPTH};

/// Apply the operations in the array `ops` to `doc`, in order.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_apply_changeset(doc: RawJsonb, ops: RawJsonb) -> RawJsonb {
    let mut allowance = Allowance::new();
    let mut doc = to_json(doc.root(), 0, &mut allowance);
    let ops = ops.root();
    // Converted whole before the check, so that a value which cannot be converted is
    // reported first, whatever `ops` is.
    let Json::Array(ops) = to_json(ops, 0, &mut allowance) else {
        error!(
            "ops argument must be a JSONB array, got: {}",
            ops.type_name()
        );
    };
    if ops.len() > MAX_CHANGESET_OPS {
        error!(
            "changeset has {} ops, exceeds maximum {}",
            ops.len(),
            MAX_CHANGESET_OPS
        );
    }

    for (i, op) in ops.iter().enumerate() {
        pgrx::check_for_interrupts();
        apply_op(&mut doc, op, i, &mut allowance).unwrap_or_else(|e| error!("{}", e));
    }

    if let Some(scalar) = scalar_from_json(&doc) {
        return scalar.to_document();
    }
    let mut out = Builder::new();
    push_json(&mut out, &doc);
    out.finish()
}

/// `value`, which is `depth` levels down in its document, converted exactly.
///
/// This recurses once per level, so whatever takes room on the stack is elsewhere.
fn to_json(value: Value, depth: usize, allowance: &mut Allowance) -> Json {
    if depth > MAX_JSONB_DEPTH {
        raise_too_deep();
    }
    match value.kind() {
        Kind::Array(array) => {
            check_stack_depth();
            let mut elements = Vec::new();
            for element in array.iter() {
                elements.push(to_json(element, depth + 1, allowance));
            }
            Json::Array(elements)
        }
        Kind::Object(object) => {
            check_stack_depth();
            let mut members = Map::new();
            for (key, value) in object.iter() {
                members.insert(
                    as_utf8(key).to_owned(),
                    to_json(value, depth + 1, allowance),
                );
            }
            Json::Object(members)
        }
        scalar => scalar_to_json(&scalar, allowance),
    }
}

#[inline(never)]
fn scalar_to_json(scalar: &Kind, allowance: &mut Allowance) -> Json {
    match *scalar {
        Kind::Null => Json::Null,
        Kind::Bool(value) => Json::Bool(value),
        Kind::Number(number) => {
            let text = number.to_text();
            allowance
                .reserve(text.len())
                .unwrap_or_else(|e| error!("{}", e));
            text.parse().map_or_else(
                |_| error!("jsonb number has no JSON representation"),
                Json::Number,
            )
        }
        Kind::String(text) => Json::String(as_utf8(text).to_owned()),
        Kind::Array(_) | Kind::Object(_) => unreachable!("not a scalar"),
    }
}

#[inline(never)]
fn raise_too_deep() -> ! {
    error!(
        "JSONB nesting too deep (max {}, found depth {})",
        MAX_JSONB_DEPTH,
        MAX_JSONB_DEPTH + 1
    );
}

/// `json` as a value, or `None` if it is an array or object.
fn scalar_from_json(json: &Json) -> Option<Value<'_>> {
    match json {
        Json::Null => Some(Value::null()),
        Json::Bool(value) => Some(Value::bool(*value)),
        Json::Number(number) => Some(
            Value::number(number.as_str())
                .unwrap_or_else(|| error!("number is out of range for numeric")),
        ),
        Json::String(text) => Some(Value::string(text.as_bytes())),
        Json::Array(_) | Json::Object(_) => None,
    }
}

fn push_json<'a>(out: &mut Builder<'a>, json: &'a Json) {
    pgrx::check_for_interrupts();
    match json {
        Json::Object(object) => {
            check_stack_depth();
            out.begin_object();
            for (key, value) in object {
                out.key(key.as_bytes());
                push_json(out, value);
            }
            out.end_object();
        }
        Json::Array(array) => {
            check_stack_depth();
            out.begin_array();
            for element in array {
                push_json(out, element);
            }
            out.end_array();
        }
        scalar => out.value(scalar_from_json(scalar).expect("not a container")),
    }
}

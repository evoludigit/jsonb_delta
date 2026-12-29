//! Applying a changeset: the document is converted to a `serde_json::Value`, edited
//! and converted back.
//!
//! Values the changeset does not touch come out as they went in: numbers are carried
//! as decimal text, and strings are converted between the database encoding and UTF-8.

use super::builder::JsonbBuilder;
use super::datum::RawJsonb;
use super::value::{key_value, next_token, root_as_value, string_bytes};
use crate::depth::Allowance;
use pgrx::pg_sys;
use pgrx::prelude::*;

/// Apply an ordered changeset to a document in one parse/reserialize pass,
/// reading the document directly from its binary form and writing the result
/// straight back to binary.
///
/// Behaviourally identical to `jsonb_apply_changeset`: the op logic is the same
/// audited serde code, only the conversions on either side skip the text form.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_apply_changeset(doc: RawJsonb, ops: RawJsonb) -> RawJsonb {
    // Reason: pointers come from detoasted datums; the Value tree is Rust-owned.
    unsafe {
        let doc_root = root_as_value(&doc);
        let mut root = value_from_jbv(&doc_root, 0);

        let ops_root = root_as_value(&ops);
        let ops_value = value_from_jbv(&ops_root, 0);
        let Some(ops_arr) = ops_value.as_array() else {
            error!(
                "ops argument must be a JSONB array, got: {}",
                crate::value::value_type_name(&ops_value)
            );
        };
        if ops_arr.len() > crate::changeset::MAX_CHANGESET_OPS {
            error!(
                "changeset has {} ops, exceeds maximum {}",
                ops_arr.len(),
                crate::changeset::MAX_CHANGESET_OPS
            );
        }

        let mut allowance = Allowance::new();
        for (i, op) in ops_arr.iter().enumerate() {
            pgrx::check_for_interrupts();
            crate::changeset::apply_op(&mut root, op, i, &mut allowance)
                .unwrap_or_else(|e| error!("{}", e));
        }

        RawJsonb(value_to_jsonb(&root))
    }
}

/// `PG_UTF8` in the type PostgreSQL's conversion functions take.
// Reason: the constant is 6; a const context has no fallible conversion.
#[allow(clippy::cast_possible_wrap)]
const UTF8_ENCODING: std::ffi::c_int = pg_sys::pg_enc::PG_UTF8 as std::ffi::c_int;

/// Whether the database encoding is UTF-8, so that strings need no conversion.
fn database_is_utf8() -> bool {
    static IS_UTF8: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // Reason: takes no arguments and reads a setting that is fixed for the
    // lifetime of the backend.
    *IS_UTF8.get_or_init(|| unsafe { pg_sys::GetDatabaseEncoding() } == UTF8_ENCODING)
}

/// A `jbvString` as a Rust string, converted from the database encoding.
///
/// Raises an error for text that has no UTF-8 form.
///
/// # Safety
///
/// `v` must be a live `jbvString`.
unsafe fn string_from_jbv(v: &pg_sys::JsonbValue) -> String {
    unsafe {
        let bytes = if database_is_utf8() {
            string_bytes(v)
        } else {
            let (from, len) = (v.val.string.val, v.val.string.len);
            let to = pg_sys::pg_server_to_any(from, len, UTF8_ENCODING);
            if std::ptr::eq(to, from) {
                string_bytes(v)
            } else {
                std::ffi::CStr::from_ptr(to).to_bytes()
            }
        };
        std::str::from_utf8(bytes)
            .unwrap_or_else(|e| error!("invalid UTF-8 in jsonb string: {}", e))
            .to_owned()
    }
}

/// A Rust string as a `jbvString`, converted to the database encoding.
///
/// Raises an error for characters the database encoding does not have.
///
/// # Safety
///
/// The returned value borrows `s`, or memory in `CurrentMemoryContext`; both must
/// outlive its use.
unsafe fn string_to_jbv(s: &str) -> pg_sys::JsonbValue {
    let mut jbv = key_value(s);
    if !s.is_ascii() && !database_is_utf8() {
        unsafe {
            let (from, len) = (jbv.val.string.val, jbv.val.string.len);
            let to = pg_sys::pg_any_to_server(from, len, UTF8_ENCODING);
            if !std::ptr::eq(to, from) {
                let converted = std::ffi::CStr::from_ptr(to).to_bytes().len();
                jbv.val.string.len = i32::try_from(converted).unwrap_or(i32::MAX);
                jbv.val.string.val = to;
            }
        }
    }
    jbv
}

/// Convert a jsonb value to a `serde_json::Value`, exactly.
///
/// # Safety
///
/// `v`'s payload and everything reached through it must outlive the call.
// Reason: the `jbvNull` arm is enumerated explicitly so the JsonbValue type
// dispatch reads exhaustively, even though the `_` fallback handles it identically.
#[allow(clippy::match_same_arms)]
unsafe fn value_from_jbv(v: &pg_sys::JsonbValue, depth: usize) -> serde_json::Value {
    use serde_json::Value;
    unsafe {
        // Bound the recursion off the backend stack. The serde original cannot
        // reach this: its JsonB parse trips serde_json's ~128-level limit first.
        if depth > crate::MAX_JSONB_DEPTH {
            error!(
                "JSONB nesting too deep (max {}, found depth {})",
                crate::MAX_JSONB_DEPTH,
                crate::MAX_JSONB_DEPTH + 1
            );
        }
        match v.type_ {
            pg_sys::jbvType::jbvNull => Value::Null,
            pg_sys::jbvType::jbvBool => Value::Bool(v.val.boolean),
            pg_sys::jbvType::jbvString => Value::String(string_from_jbv(v)),
            pg_sys::jbvType::jbvNumeric => {
                // The canonical numeric text is what jsonb_out emits, and
                // arbitrary_precision keeps it as is.
                pgrx::AnyNumeric::from_datum(pg_sys::Datum::from(v.val.numeric), false)
                    .and_then(|n| n.to_string().parse().ok())
                    .map_or_else(
                        || error!("jsonb number has no JSON representation"),
                        Value::Number,
                    )
            }
            pg_sys::jbvType::jbvBinary => {
                let c = v.val.binary.data;
                if (*c).header & pg_sys::JB_FARRAY != 0 {
                    let mut arr = Vec::new();
                    let mut it = pg_sys::JsonbIteratorInit(c);
                    let mut e = std::mem::zeroed::<pg_sys::JsonbValue>();
                    next_token(&raw mut it, &raw mut e);
                    loop {
                        let tok = next_token(&raw mut it, &raw mut e);
                        if tok != pg_sys::JsonbIteratorToken::WJB_ELEM {
                            break;
                        }
                        arr.push(value_from_jbv(&e, depth + 1));
                    }
                    Value::Array(arr)
                } else {
                    let mut map = serde_json::Map::new();
                    let mut it = pg_sys::JsonbIteratorInit(c);
                    let mut k = std::mem::zeroed::<pg_sys::JsonbValue>();
                    let mut val = std::mem::zeroed::<pg_sys::JsonbValue>();
                    next_token(&raw mut it, &raw mut k);
                    loop {
                        let tok = next_token(&raw mut it, &raw mut k);
                        if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                            break;
                        }
                        next_token(&raw mut it, &raw mut val);
                        map.insert(string_from_jbv(&k), value_from_jbv(&val, depth + 1));
                    }
                    Value::Object(map)
                }
            }
            _ => Value::Null,
        }
    }
}

/// A scalar `serde_json::Value` as a `JsonbValue`, matching what `jsonb_in` builds
/// from that value's canonical text. Numbers go through `numeric_in` (via
/// `AnyNumeric`) on their serde text, so the result is exactly `jsonb_in`'s numeric.
///
/// # Safety
///
/// The returned value borrows `v`'s string bytes / a freshly palloc'd numeric,
/// both of which must outlive the `JsonbValueToJsonb` that consumes it.
// Reason: the `Value::Null` arm is enumerated explicitly so the serde-value
// dispatch reads exhaustively, even though the `_` fallback handles it identically.
#[allow(clippy::match_same_arms)]
unsafe fn scalar_to_jbv(v: &serde_json::Value) -> pg_sys::JsonbValue {
    use serde_json::Value;
    unsafe {
        let mut jbv = std::mem::zeroed::<pg_sys::JsonbValue>();
        match v {
            Value::Null => jbv.type_ = pg_sys::jbvType::jbvNull,
            Value::Bool(b) => {
                jbv.type_ = pg_sys::jbvType::jbvBool;
                jbv.val.boolean = *b;
            }
            Value::String(s) => {
                jbv = string_to_jbv(s);
            }
            Value::Number(n) => {
                jbv.type_ = pg_sys::jbvType::jbvNumeric;
                let numeric = pgrx::AnyNumeric::try_from(n.to_string().as_str())
                    .ok()
                    .and_then(pgrx::IntoDatum::into_datum)
                    .unwrap_or_else(|| error!("number is out of range for numeric"));
                jbv.val.numeric = numeric.cast_mut_ptr();
            }
            // containers are never passed here
            _ => jbv.type_ = pg_sys::jbvType::jbvNull,
        }
        jbv
    }
}

/// Push one member (`WJB_ELEM` in an array, `WJB_VALUE` in an object) of any
/// serde value: a scalar directly, a container by recursing.
///
/// # Safety
///
/// `v` and everything reached through it must outlive the call.
unsafe fn push_serde_member(v: &serde_json::Value, state: &mut JsonbBuilder, elem: bool) {
    use serde_json::Value;
    pgrx::check_for_interrupts();
    unsafe {
        match v {
            Value::Object(_) | Value::Array(_) => {
                push_serde_container(v, state);
            }
            scalar => {
                let mut jbv = scalar_to_jbv(scalar);
                let tok = if elem {
                    pg_sys::JsonbIteratorToken::WJB_ELEM
                } else {
                    pg_sys::JsonbIteratorToken::WJB_VALUE
                };
                state.push(tok, &raw mut jbv);
            }
        }
    }
}

/// Push a serde object or array as a complete jsonb value, recursing into
/// members.
///
/// # Safety
///
/// `v` must be an object or array, and outlive the call.
unsafe fn push_serde_container(v: &serde_json::Value, state: &mut JsonbBuilder) {
    use serde_json::Value;
    unsafe {
        match v {
            Value::Object(map) => {
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
                    std::ptr::null_mut(),
                );
                for (k, val) in map {
                    let mut kjbv = string_to_jbv(k);
                    state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut kjbv);
                    push_serde_member(val, state, false);
                }
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
                    std::ptr::null_mut(),
                );
            }
            Value::Array(arr) => {
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_BEGIN_ARRAY,
                    std::ptr::null_mut(),
                );
                for val in arr {
                    push_serde_member(val, state, true);
                }
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_END_ARRAY,
                    std::ptr::null_mut(),
                );
            }
            _ => unreachable!("push_serde_container only takes containers"),
        }
    }
}

/// Serialize a `serde_json::Value` straight to a jsonb datum, the inverse of
/// `value_from_jbv` and the exact output pgrx's `JsonB` would produce, without
/// the text form.
///
/// # Safety
///
/// `v` and everything reached through it must outlive the call.
unsafe fn value_to_jsonb(v: &serde_json::Value) -> *mut pg_sys::Jsonb {
    use serde_json::Value;
    unsafe {
        match v {
            Value::Object(_) | Value::Array(_) => {
                let mut state = JsonbBuilder::new();
                push_serde_container(v, &mut state);
                pg_sys::JsonbValueToJsonb(state.finish())
            }
            scalar => {
                let mut jbv = scalar_to_jbv(scalar);
                pg_sys::JsonbValueToJsonb(&raw mut jbv)
            }
        }
    }
}

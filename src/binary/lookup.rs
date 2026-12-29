//! Functions that only read.

use super::datum::{RawJsonb, ServerText};
use super::value::{
    element_matches, is_object, key_value, next_token, root_as_value, string_bytes,
};
use pgrx::pg_sys;
use pgrx::prelude::*;

/// Whether `array_path` holds an element whose `id_key` equals `id_value`.
///
/// Behaviourally identical to `jsonb_array_contains_id`: a non-object document,
/// a missing path, or a non-array at that path all answer `false` rather than
/// raising.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_contains_id(
    data: RawJsonb,
    array_path: &str,
    id_key: &str,
    id_value: RawJsonb,
) -> bool {
    crate::value::validate_match_key(id_key).unwrap_or_else(|e| error!("{}", e));
    if !is_object(&data) {
        return false;
    }
    // Reason: pointers come from detoasted datums; nothing is allocated here.
    unsafe {
        let mut key = key_value(array_path);
        let found =
            pg_sys::findJsonbValueFromContainer(data.container(), pg_sys::JB_FOBJECT, &raw mut key);
        if found.is_null() || (*found).type_ != pg_sys::jbvType::jbvBinary {
            return false;
        }
        let array = (*found).val.binary.data;
        if (*array).header & pg_sys::JB_FARRAY == 0 {
            return false;
        }

        let target = root_as_value(&id_value);
        let mut it = pg_sys::JsonbIteratorInit(array);
        let mut ev = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut it, &raw mut ev);
        loop {
            let tok = next_token(&raw mut it, &raw mut ev);
            if tok != pg_sys::JsonbIteratorToken::WJB_ELEM {
                return false;
            }
            if element_matches(&ev, id_key, &target) {
                return true;
            }
        }
    }
}

/// Read a top-level `key` as text, for string and number values.
///
/// Anything else -- a boolean, an object, an array, a missing key, a non-object
/// document -- yields NULL.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe)]
fn jsonb_extract_id(data: RawJsonb, key: default!(&str, "'id'")) -> Option<ServerText> {
    if !is_object(&data) {
        return None;
    }
    // Reason: pointers come from detoasted datums; the returned text is a copy.
    unsafe {
        let mut k = key_value(key);
        let found =
            pg_sys::findJsonbValueFromContainer(data.container(), pg_sys::JB_FOBJECT, &raw mut k);
        if found.is_null() {
            return None;
        }
        match (*found).type_ {
            pg_sys::jbvType::jbvString => Some(ServerText::new(string_bytes(&*found))),
            // Rendered by PostgreSQL's own numeric output, which is the canonical
            // spelling and matches what the serde version produced.
            pg_sys::jbvType::jbvNumeric => {
                pgrx::AnyNumeric::from_datum(pg_sys::Datum::from((*found).val.numeric), false)
                    .map(|n| ServerText::new(n.to_string().as_bytes()))
            }
            _ => None,
        }
    }
}

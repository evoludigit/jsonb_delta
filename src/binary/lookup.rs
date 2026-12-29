//! Functions that only read.

use pgrx::prelude::*;

use super::array::matching_object;
use super::datum::{RawJsonb, ServerText};
use super::value::Kind;
use crate::value::validate_match_key;

/// Whether the array at `array_path` has an element whose `id_key` equals
/// `id_value`. False if there is no such array.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_contains_id(
    data: RawJsonb,
    array_path: &str,
    id_key: &str,
    id_value: RawJsonb,
) -> bool {
    validate_match_key(id_key).unwrap_or_else(|e| error!("{}", e));
    let wanted = id_value.root();
    data.root()
        .as_object()
        .and_then(|doc| doc.get(array_path.as_bytes())?.as_array())
        .is_some_and(|array| {
            array
                .iter()
                .any(|element| matching_object(element, id_key, wanted).is_some())
        })
}

/// The string or number at a top-level `key` as text, and NULL for anything else.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe)]
fn jsonb_extract_id(data: RawJsonb, key: default!(&str, "'id'")) -> Option<ServerText> {
    match data.root().as_object()?.get(key.as_bytes())?.kind() {
        Kind::String(text) => Some(ServerText::new(text)),
        Kind::Number(number) => Some(ServerText::new(number.to_text().as_bytes())),
        _ => None,
    }
}

//! Changing elements of an array at the top level of a document.
//!
//! The native SQL these replace rebuilds the array with `jsonb_agg` over
//! `jsonb_array_elements`, once per call and per level.

use pgrx::prelude::*;

use super::builder::Builder;
use super::datum::{RawJsonb, Scratch};
use super::value::{Array, Kind, Object, Value};
use crate::depth::{excerpt, Allowance};
use crate::value::{is_ascending, validate_match_key};

/// Rebuild `doc`, with `edit` pushing the elements of the array at `path`.
///
/// Without an array there, the result is `doc` unchanged.
pub fn rebuild_array<'a>(
    doc: Object<'a>,
    path: &str,
    mut edit: impl FnMut(&mut Builder<'a>, Array<'a>),
) -> RawJsonb {
    let mut out = Builder::new();
    out.begin_object();
    for (key, value) in doc.iter() {
        out.key(key);
        let array = (key == path.as_bytes()).then(|| value.as_array()).flatten();
        if let Some(array) = array {
            out.begin_array();
            edit(&mut out, array);
            out.end_array();
        } else {
            out.value(value);
        }
    }
    out.end_object();
    out.finish()
}

/// `element` as an object, if its `match_key` equals `wanted`.
pub fn matching_object<'a>(
    element: Value<'a>,
    match_key: &str,
    wanted: Value,
) -> Option<Object<'a>> {
    element.as_object().filter(|object| {
        object
            .get(match_key.as_bytes())
            .is_some_and(|found| found.equals_scalar(wanted))
    })
}

/// Raise an error unless `doc` has an array at `path`.
fn require_array(doc: Value, path: &str) {
    let Some(found) = doc.as_object().and_then(|doc| doc.get(path.as_bytes())) else {
        error!("Path '{}' does not exist in document", excerpt(path));
    };
    if found.as_array().is_none() {
        error!(
            "Path '{}' does not point to an array, found: {}",
            excerpt(path),
            found.type_name()
        );
    }
}

/// Merge `updates` into the first matching element, or drop it for `None`.
fn edit_first_match<'a>(
    doc: Object<'a>,
    path: &str,
    match_key: &str,
    wanted: Value<'a>,
    updates: Option<Object<'a>>,
) -> RawJsonb {
    let mut done = false;
    rebuild_array(doc, path, |out, array| {
        for element in array.iter() {
            let hit = if done {
                None
            } else {
                matching_object(element, match_key, wanted)
            };
            match (hit, updates) {
                (None, _) => out.value(element),
                (Some(object), Some(updates)) => out.merged(object, updates),
                (Some(_), None) => {}
            }
            done |= hit.is_some();
        }
    })
}

/// Merge `updates` into the first element whose `match_key` equals `match_value`.
///
/// Raises an error if there is no array at `array_path`.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_update_where(
    target: RawJsonb,
    array_path: &str,
    match_key: &str,
    match_value: RawJsonb,
    updates: RawJsonb,
) -> RawJsonb {
    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    let doc = target.require_object("target");
    require_array(target.root(), array_path);
    let updates = updates.require_object("updates");
    edit_first_match(
        doc,
        array_path,
        match_key,
        match_value.root(),
        Some(updates),
    )
}

/// Delete the first element whose `match_key` equals `match_value`.
///
/// Returns the document unchanged if there is no array at `array_path`.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_delete_where(
    target: RawJsonb,
    array_path: &str,
    match_key: &str,
    match_value: RawJsonb,
) -> RawJsonb {
    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    let doc = target.require_object("target");
    edit_first_match(doc, array_path, match_key, match_value.root(), None)
}

/// `jsonb_array_update_where` with its arguments in another order.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_smart_patch_array(
    target: RawJsonb,
    source: RawJsonb,
    array_path: &str,
    match_key: &str,
    match_value: RawJsonb,
) -> RawJsonb {
    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    let doc = target.require_object("target");
    require_array(target.root(), array_path);
    let updates = source.require_object("source");
    edit_first_match(
        doc,
        array_path,
        match_key,
        match_value.root(),
        Some(updates),
    )
}

/// Apply many keyed updates to one array in a single pass.
///
/// `updates_array` holds objects with a `match_value` and an object `updates`; any
/// other entry is ignored. Every matching element is updated, with the first entry
/// for its key.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_update_where_batch(
    target: RawJsonb,
    array_path: &str,
    match_key: &str,
    updates_array: RawJsonb,
) -> RawJsonb {
    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    let doc = target.require_object("target");
    match doc.get(array_path.as_bytes()).map(Value::kind) {
        None => error!("Path '{}' does not exist in document", excerpt(array_path)),
        Some(Kind::Array(_)) => {}
        Some(_) => error!("Path '{}' does not point to an array", excerpt(array_path)),
    }
    let Some(entries) = updates_array.root().as_array() else {
        error!("updates_array must be a JSONB array");
    };

    let mut updates: Vec<(Value, Object, usize)> = entries
        .iter()
        .filter_map(|entry| {
            let entry = entry.as_object()?;
            let key = entry.get(b"match_value")?;
            let updates = entry.get(b"updates")?.as_object()?;
            // An object or array never equals an element's key.
            key.is_scalar()
                .then(|| (key, updates, updates.unpacked_size()))
        })
        .collect();
    // Sorted for lookup by value. The sort is stable and `dedup_by` keeps the first
    // of equal keys.
    updates.sort_by(|(a, ..), (b, ..)| a.compare(*b));
    updates.dedup_by(|(b, ..), (a, ..)| a.compare(*b).is_eq());

    let mut allowance = Allowance::new();
    rebuild_array(doc, array_path, |out, array| {
        for element in array.iter() {
            let hit = element.as_object().and_then(|object| {
                let id = object.get(match_key.as_bytes())?;
                let found = updates.binary_search_by(|(key, ..)| key.compare(id)).ok()?;
                Some((object, updates[found]))
            });
            match hit {
                Some((object, (_, updates, size))) => {
                    allowance.reserve(size).unwrap_or_else(|e| error!("{}", e));
                    out.merged(object, updates);
                }
                None => out.value(element),
            }
        }
    })
}

/// `jsonb_array_update_where` on each of many documents. NULLs are skipped.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_update_multi_row(
    targets: pgrx::Array<RawJsonb>,
    array_path: &str,
    match_key: &str,
    match_value: RawJsonb,
    updates: RawJsonb,
) -> TableIterator<'static, (name!(result, RawJsonb),)> {
    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    let updates = updates.require_object("updates");
    let wanted = match_value.root();
    // Every row is computed now: the iterator runs on across several calls from
    // PostgreSQL, and the arguments live only for the first. pgrx runs this function
    // in the memory context of the whole set, so the results do outlive it.
    let mut targets = targets.iter().flatten();
    let mut scratch = Scratch::new();
    let mut results = Vec::new();
    // Reading a target from the array copies it, so that is part of the work too.
    while let Some(result) = scratch.run(|| {
        targets.next().map(|target| {
            require_array(target.root(), array_path);
            let doc = target.require_object("target");
            edit_first_match(doc, array_path, match_key, wanted, Some(updates))
        })
    }) {
        results.push((result,));
    }
    TableIterator::new(results)
}

/// Insert an element into the array at `array_path`, which is created if absent.
///
/// With a `sort_key`, the element goes where a sorted array stays sorted. Without
/// one, or if the element has no such key, it goes to the end.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
// Not strict, because the sort arguments are optional. NULL elsewhere returns NULL,
// as in the other functions.
#[pg_extern(immutable, parallel_safe)]
fn jsonb_array_insert_where(
    target: Option<RawJsonb>,
    array_path: Option<&str>,
    new_element: Option<RawJsonb>,
    sort_key: Option<&str>,
    sort_order: Option<&str>,
) -> Option<RawJsonb> {
    let (target, array_path, new_element) = (target?, array_path?, new_element?);
    let doc = target.require_object("target");
    let new = new_element.root();
    let is_ascending = is_ascending(sort_order).unwrap_or_else(|e| error!("{}", e));

    match doc.get(array_path.as_bytes()) {
        None => {
            let mut out = Builder::new();
            out.begin_object();
            out.pairs(doc);
            out.key(array_path.as_bytes());
            out.begin_array();
            out.value(new);
            out.end_array();
            out.end_object();
            Some(out.finish())
        }
        Some(found) if found.as_array().is_none() => error!(
            "path '{}' must point to an array or not exist, got: {}",
            excerpt(array_path),
            found.type_name()
        ),
        Some(_) => Some(rebuild_array(doc, array_path, |out, array| {
            let elements: Vec<_> = array.iter().collect();
            let position = sort_key
                .and_then(|key| sorted_position(&elements, new, key, is_ascending))
                .unwrap_or(elements.len());
            let (before, after) = elements.split_at(position);
            for element in before.iter().chain([&new]).chain(after) {
                out.value(*element);
            }
        })),
    }
}

/// Where `new` goes among `elements`, as [`crate::find_insertion_point`] decides:
/// elements without the key come before those that have it. `None` if `new` has no
/// such key.
fn sorted_position(
    elements: &[Value],
    new: Value,
    sort_key: &str,
    is_ascending: bool,
) -> Option<usize> {
    let new = new.as_object()?.get(sort_key.as_bytes())?;
    Some(elements.partition_point(|element| {
        let value = element
            .as_object()
            .and_then(|object| object.get(sort_key.as_bytes()));
        value.is_none_or(|value| {
            let order = value.compare(new);
            if is_ascending {
                order.is_lt()
            } else {
                order.is_gt()
            }
        })
    }))
}

//! Updating, deleting and inserting elements of a top-level array.
//!
//! The native SQL these replace rebuilds the whole array with `jsonb_agg` over
//! `jsonb_array_elements`, so it decodes and encodes every element. Here an element
//! that does not match is copied without being decoded.

use super::builder::{push_object_pairs, JsonbBuilder};
use super::datum::RawJsonb;
use super::value::{
    array_container, binary_compare, collect_elements, element_matches, field_of, jsonb_type_name,
    key_value, next_token, require_object, root_as_value,
};
use crate::depth::excerpt;
use pgrx::pg_sys;
use pgrx::prelude::*;

/// What to do with an array element that matched.
pub(super) enum ElementAction {
    /// Merge `updates`' keys into the element.
    Merge(*mut pg_sys::JsonbContainer),
    /// Drop the element from the array.
    Drop,
}

/// Whether `array_path` names an array at the top level of `doc`: `None` when the
/// key is absent, `Some(Err(type name))` when it holds something else.
///
/// The callers word the error differently (only the batch function omits the
/// type), so this reports rather than decides.
///
/// # Safety
///
/// `doc` must be a valid object container outliving the call.
unsafe fn array_at(
    doc: *mut pg_sys::JsonbContainer,
    array_path: &str,
) -> Option<Result<(), &'static str>> {
    unsafe {
        let mut key = key_value(array_path);
        let found = pg_sys::findJsonbValueFromContainer(doc, pg_sys::JB_FOBJECT, &raw mut key);
        if found.is_null() {
            return None;
        }
        let is_array = (*found).type_ == pg_sys::jbvType::jbvBinary
            && (*(*found).val.binary.data).header & pg_sys::JB_FARRAY != 0;
        Some(if is_array {
            Ok(())
        } else {
            Err(jsonb_type_name(&*found))
        })
    }
}

/// Rebuild `doc`, transforming the array held at top-level key `array_path`.
///
/// Elements that do not match are pushed through untouched as binary values.
/// Keys of `doc` other than `array_path` are likewise passed through whole.
///
/// A document with no such key, or whose value there is not an array, is
/// reproduced unchanged -- the existing functions are deliberately no-ops in
/// that case so a cascading caller need not check first.
///
/// # Safety
///
/// `doc` must be a valid object container outliving the call.
unsafe fn rebuild_with_array_transform(
    doc: *mut pg_sys::JsonbContainer,
    array_path: &str,
    match_key: &str,
    match_value: &pg_sys::JsonbValue,
    action: &ElementAction,
    all_matches: bool,
) -> *mut pg_sys::Jsonb {
    unsafe {
        let mut state = JsonbBuilder::new();
        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
            std::ptr::null_mut(),
        );

        let mut it = pg_sys::JsonbIteratorInit(doc);
        let mut v = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut it, &raw mut v);

        let mut done = false;
        loop {
            let tok = next_token(&raw mut it, &raw mut v);
            if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                break;
            }
            let is_target = v.type_ == pg_sys::jbvType::jbvString
                && usize::try_from(v.val.string.len).unwrap_or(0) == array_path.len()
                && std::slice::from_raw_parts(v.val.string.val.cast::<u8>(), array_path.len())
                    == array_path.as_bytes();

            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut v);
            next_token(&raw mut it, &raw mut v);

            let is_array = v.type_ == pg_sys::jbvType::jbvBinary
                && (*v.val.binary.data).header & pg_sys::JB_FARRAY != 0;

            if !is_target || !is_array || done {
                state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut v);
                continue;
            }

            // Rewrite this array, element by element.
            state.push(
                pg_sys::JsonbIteratorToken::WJB_BEGIN_ARRAY,
                std::ptr::null_mut(),
            );

            let mut ait = pg_sys::JsonbIteratorInit(v.val.binary.data);
            let mut ev = std::mem::zeroed::<pg_sys::JsonbValue>();
            next_token(&raw mut ait, &raw mut ev);

            loop {
                let etok = next_token(&raw mut ait, &raw mut ev);
                if etok != pg_sys::JsonbIteratorToken::WJB_ELEM {
                    break;
                }

                if (!done || all_matches) && element_matches(&ev, match_key, match_value) {
                    if !all_matches {
                        done = true;
                    }
                    match *action {
                        ElementAction::Drop => {}
                        ElementAction::Merge(updates) => {
                            state.push(
                                pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
                                std::ptr::null_mut(),
                            );
                            push_object_pairs(ev.val.binary.data, &mut state);
                            push_object_pairs(updates, &mut state);
                            state.push(
                                pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
                                std::ptr::null_mut(),
                            );
                        }
                    }
                } else {
                    // The common path: hand the element straight through without
                    // decoding it.
                    state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut ev);
                }
            }

            state.push(
                pg_sys::JsonbIteratorToken::WJB_END_ARRAY,
                std::ptr::null_mut(),
            );
        }

        state.push(
            pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
            std::ptr::null_mut(),
        );
        pg_sys::JsonbValueToJsonb(state.finish())
    }
}

/// Update the first array element matching `match_key` = `match_value`.
///
/// Behaviourally identical to `jsonb_array_update_where`, without materializing
/// the document.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_update_where(
    target: RawJsonb,
    array_path: &str,
    match_key: &str,
    match_value: RawJsonb,
    updates: RawJsonb,
) -> RawJsonb {
    crate::value::validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    require_object(&target, "target");
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        // Matches the serde implementation, which errors rather than no-ops here.
        match array_at(target.container(), array_path) {
            None => error!("Path '{}' does not exist in document", excerpt(array_path)),
            Some(Err(found)) => error!(
                "Path '{}' does not point to an array, found: {}",
                excerpt(array_path),
                found
            ),
            Some(Ok(())) => {}
        }
        require_object(&updates, "updates");
        let mv = root_as_value(&match_value);
        RawJsonb(rebuild_with_array_transform(
            target.container(),
            array_path,
            match_key,
            &mv,
            &ElementAction::Merge(updates.container()),
            false,
        ))
    }
}

/// Delete every array element matching `match_key` = `match_value`.
///
/// Behaviourally identical to `jsonb_array_delete_where`, without materializing
/// the document.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_delete_where(
    target: RawJsonb,
    array_path: &str,
    match_key: &str,
    match_value: RawJsonb,
) -> RawJsonb {
    crate::value::validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    require_object(&target, "target");
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        let mv = root_as_value(&match_value);
        // First match only: the serde implementation removes a single index found
        // by `find_element_by_match`, and this must not quietly delete more.
        RawJsonb(rebuild_with_array_transform(
            target.container(),
            array_path,
            match_key,
            &mv,
            &ElementAction::Drop,
            false,
        ))
    }
}

/// Merge `source` into the first array element matching `match_key`.
///
/// Behaviourally identical to `jsonb_smart_patch_array`, including its contract
/// of erroring rather than no-oping when the path is absent or is not an array.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_smart_patch_array(
    target: RawJsonb,
    source: RawJsonb,
    array_path: &str,
    match_key: &str,
    match_value: RawJsonb,
) -> RawJsonb {
    crate::value::validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    require_object(&target, "target");
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        match array_at(target.container(), array_path) {
            None => error!("Path '{}' does not exist in document", excerpt(array_path)),
            Some(Err(found)) => error!(
                "Path '{}' does not point to an array, found: {}",
                excerpt(array_path),
                found
            ),
            Some(Ok(())) => {}
        }
        require_object(&source, "source");
        let mv = root_as_value(&match_value);
        RawJsonb(rebuild_with_array_transform(
            target.container(),
            array_path,
            match_key,
            &mv,
            &ElementAction::Merge(source.container()),
            false,
        ))
    }
}

/// Apply many keyed updates to one array in a single pass.
///
/// Behaviourally identical to `jsonb_array_update_where_batch`: specs are
/// `{"match_value": ..., "updates": {...}}`, malformed specs are skipped, a
/// missing path / non-array path / non-array spec list each raise, and *every*
/// element matching a spec is updated rather than only the first.
///
/// One deliberate extension: the serde version reads `match_value` with `as_i64`
/// and silently drops anything else, so text and UUID keys could not be batched
/// at all. Matching here goes through the same scalar comparison as the other
/// functions, so those keys now work. Every previously-working call behaves
/// identically; only cases that used to match nothing have changed.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_update_where_batch(
    target: RawJsonb,
    array_path: &str,
    match_key: &str,
    updates_array: RawJsonb,
) -> RawJsonb {
    crate::value::validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    require_object(&target, "target");

    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        // The serde version raises on all three of these rather than no-oping.
        match array_at(target.container(), array_path) {
            None => error!("Path '{}' does not exist in document", excerpt(array_path)),
            Some(Err(_)) => error!("Path '{}' does not point to an array", excerpt(array_path)),
            Some(Ok(())) => {}
        }
        // A top-level scalar is stored as an array too, flagged as a scalar.
        let header = (*updates_array.container()).header;
        if header & pg_sys::JB_FARRAY == 0 || header & pg_sys::JB_FSCALAR != 0 {
            error!("updates_array must be a JSONB array");
        }

        // Collect the specs once. Each entry borrows into `updates_array`, which
        // outlives the rebuild below.
        let mut specs: Vec<(pg_sys::JsonbValue, *mut pg_sys::JsonbContainer)> = Vec::new();
        let specs_root = updates_array.container();
        {
            let mut it = pg_sys::JsonbIteratorInit(specs_root);
            let mut sv = std::mem::zeroed::<pg_sys::JsonbValue>();
            next_token(&raw mut it, &raw mut sv);
            loop {
                let tok = next_token(&raw mut it, &raw mut sv);
                if tok != pg_sys::JsonbIteratorToken::WJB_ELEM {
                    break;
                }
                if sv.type_ != pg_sys::jbvType::jbvBinary {
                    continue; // malformed spec, skipped as before
                }
                let spec = sv.val.binary.data;
                if (*spec).header & pg_sys::JB_FOBJECT == 0 {
                    continue;
                }
                let mut mv_key = key_value("match_value");
                let mv =
                    pg_sys::findJsonbValueFromContainer(spec, pg_sys::JB_FOBJECT, &raw mut mv_key);
                let mut up_key = key_value("updates");
                let up =
                    pg_sys::findJsonbValueFromContainer(spec, pg_sys::JB_FOBJECT, &raw mut up_key);
                if mv.is_null() || up.is_null() {
                    continue;
                }
                if (*up).type_ != pg_sys::jbvType::jbvBinary
                    || (*(*up).val.binary.data).header & pg_sys::JB_FOBJECT == 0
                {
                    continue;
                }
                // An object or array never equals an element's key.
                if (*mv).type_ != pg_sys::jbvType::jbvBinary {
                    specs.push((*mv, (*up).val.binary.data));
                }
            }
        }
        // Sorted for lookup by value. The sort is stable and `dedup_by` keeps the
        // first of equal keys, so the first spec for a key still wins.
        specs.sort_by(|a, b| binary_compare(&a.0, &b.0));
        specs.dedup_by(|b, a| binary_compare(&a.0, &b.0).is_eq());

        RawJsonb(rebuild_with_batch_updates(
            target.container(),
            array_path,
            match_key,
            &specs,
        ))
    }
}

/// Rebuild `doc`, applying the first matching spec to each element of the array
/// at `array_path`.
///
/// # Safety
///
/// `doc` must be a valid object container, and every pointer in `specs` must
/// outlive the call. `specs` must be sorted by key, without duplicates.
unsafe fn rebuild_with_batch_updates(
    doc: *mut pg_sys::JsonbContainer,
    array_path: &str,
    match_key: &str,
    specs: &[(pg_sys::JsonbValue, *mut pg_sys::JsonbContainer)],
) -> *mut pg_sys::Jsonb {
    unsafe {
        let mut state = JsonbBuilder::new();
        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
            std::ptr::null_mut(),
        );

        let mut it = pg_sys::JsonbIteratorInit(doc);
        let mut v = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut it, &raw mut v);

        loop {
            let tok = next_token(&raw mut it, &raw mut v);
            if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                break;
            }
            let is_target = v.type_ == pg_sys::jbvType::jbvString
                && usize::try_from(v.val.string.len).unwrap_or(0) == array_path.len()
                && std::slice::from_raw_parts(v.val.string.val.cast::<u8>(), array_path.len())
                    == array_path.as_bytes();

            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut v);
            next_token(&raw mut it, &raw mut v);

            if !is_target || v.type_ != pg_sys::jbvType::jbvBinary {
                state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut v);
                continue;
            }

            state.push(
                pg_sys::JsonbIteratorToken::WJB_BEGIN_ARRAY,
                std::ptr::null_mut(),
            );
            let mut ait = pg_sys::JsonbIteratorInit(v.val.binary.data);
            let mut ev = std::mem::zeroed::<pg_sys::JsonbValue>();
            next_token(&raw mut ait, &raw mut ev);
            loop {
                let etok = next_token(&raw mut ait, &raw mut ev);
                if etok != pg_sys::JsonbIteratorToken::WJB_ELEM {
                    break;
                }
                let hit = field_of(&ev, match_key).and_then(|id| {
                    specs
                        .binary_search_by(|(key, _)| binary_compare(key, &id))
                        .ok()
                });
                if let Some(found) = hit {
                    let updates = &specs[found].1;
                    state.push(
                        pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
                        std::ptr::null_mut(),
                    );
                    push_object_pairs(ev.val.binary.data, &mut state);
                    push_object_pairs(*updates, &mut state);
                    state.push(
                        pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
                        std::ptr::null_mut(),
                    );
                } else {
                    state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut ev);
                }
            }
            state.push(
                pg_sys::JsonbIteratorToken::WJB_END_ARRAY,
                std::ptr::null_mut(),
            );
        }

        state.push(
            pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
            std::ptr::null_mut(),
        );
        pg_sys::JsonbValueToJsonb(state.finish())
    }
}

/// Apply the shared update to one document's array, or raise with the serde
/// single-row function's exact text. Mirrors `jsonb_array_update_where_reference`:
/// a missing key or a non-array value at the key raises rather than no-ops.
///
/// # Safety
///
/// `target` must wrap a live document; `mv` and `updates` must outlive the call.
unsafe fn update_one_row(
    target: &RawJsonb,
    array_path: &str,
    match_key: &str,
    mv: &pg_sys::JsonbValue,
    updates: *mut pg_sys::JsonbContainer,
) -> RawJsonb {
    unsafe {
        let mut k = key_value(array_path);
        let found =
            pg_sys::findJsonbValueFromContainer(target.container(), pg_sys::JB_FOBJECT, &raw mut k);
        if found.is_null() {
            error!("Path '{}' does not exist in document", excerpt(array_path));
        }
        let fv = *found;
        if array_container(&fv).is_null() {
            error!(
                "Path '{}' does not point to an array, found: {}",
                excerpt(array_path),
                jsonb_type_name(&fv)
            );
        }
        RawJsonb(rebuild_with_array_transform(
            target.container(),
            array_path,
            match_key,
            mv,
            &ElementAction::Merge(updates),
            false,
        ))
    }
}

/// Update the first matching element of one array across many documents, without
/// materializing any of them.
///
/// Behaviourally identical to `jsonb_array_update_multi_row`: `updates` must be an
/// object (checked once), each document's first matching element is shallow-merged,
/// and a document missing the array or holding a non-array there raises with the
/// single-row function's text.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_array_update_multi_row(
    targets: pgrx::Array<RawJsonb>,
    array_path: &str,
    match_key: &str,
    match_value: RawJsonb,
    updates: RawJsonb,
) -> TableIterator<'static, (name!(result, RawJsonb),)> {
    crate::value::validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    //
    // TableIterator is a value-per-call SRF: its `next` runs across several
    // PostgreSQL calls, and the argument datums (targets, match_value, updates)
    // live only for the first. A lazy closure over them would dangle on the
    // second row. So every row is computed here, on the first call, while the
    // arguments are valid; pgrx runs this body in the multi-call memory context,
    // so the result documents outlive the iteration. Only the finished set is
    // handed to the iterator, which captures nothing borrowed.
    unsafe {
        require_object(&updates, "updates");
        let mv = root_as_value(&match_value);
        let updates_c = updates.container();
        // NULL elements are skipped, matching `targets.iter().flatten()`.
        let results: Vec<(RawJsonb,)> = targets
            .iter()
            .flatten()
            .map(|target| {
                (update_one_row(
                    &target, array_path, match_key, &mv, updates_c,
                ),)
            })
            .collect();
        TableIterator::new(results)
    }
}

/// Insert `new_element` into the array at top-level key `array_path`, ordered by
/// `sort_key` if given (else appended), without materializing the document.
///
/// Behaviourally identical to `jsonb_array_insert_where`: the array is created if
/// the key is absent, a non-object target and a non-array value at the key each
/// raise, and the ordering is the same `partition_point` placement.
// Reason: `#[pg_extern]` requires owned arguments, as above. Not strict because
// sort_key and sort_order are optional; NULL elsewhere returns NULL, as in the
// other functions.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe)]
fn jsonb_array_insert_where(
    target: Option<RawJsonb>,
    array_path: Option<&str>,
    new_element: Option<RawJsonb>,
    sort_key: Option<&str>,
    sort_order: Option<&str>,
) -> Option<RawJsonb> {
    let (Some(target), Some(array_path), Some(new_element)) = (target, array_path, new_element)
    else {
        return None;
    };
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        require_object(&target, "target");
        let new_elem = root_as_value(&new_element);

        let mut state = JsonbBuilder::new();
        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
            std::ptr::null_mut(),
        );

        let mut it = pg_sys::JsonbIteratorInit(target.container());
        let mut key = std::mem::zeroed::<pg_sys::JsonbValue>();
        let mut val = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut it, &raw mut key);

        let mut found = false;
        loop {
            let tok = next_token(&raw mut it, &raw mut key);
            if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                break;
            }
            let is_target = key.type_ == pg_sys::jbvType::jbvString
                && usize::try_from(key.val.string.len).unwrap_or(0) == array_path.len()
                && std::slice::from_raw_parts(key.val.string.val.cast::<u8>(), array_path.len())
                    == array_path.as_bytes();
            next_token(&raw mut it, &raw mut val);
            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut key);

            if !is_target {
                state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut val);
                continue;
            }
            found = true;
            if val.type_ != pg_sys::jbvType::jbvBinary
                || (*val.val.binary.data).header & pg_sys::JB_FARRAY == 0
            {
                error!(
                    "path '{}' must point to an array or not exist, got: {}",
                    excerpt(array_path),
                    jsonb_type_name(&val)
                );
            }
            insert_into_array(
                val.val.binary.data,
                &new_elem,
                sort_key,
                sort_order,
                &mut state,
            );
        }

        if !found {
            // Absent key: create the array holding just the new element.
            let mut k = key_value(array_path);
            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut k);
            push_array_with_insert(&[], &new_elem, 0, &mut state);
        }

        state.push(
            pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
            std::ptr::null_mut(),
        );
        Some(RawJsonb(pg_sys::JsonbValueToJsonb(state.finish())))
    }
}

/// Push the array at `array` with `new_elem` inserted, ordered per `sort_key` /
/// `sort_order`. Appends when there is no sort key or the new element carries no
/// value for it, matching `find_insertion_point`.
///
/// # Safety
///
/// `array` must be a valid jsonb array container; every pointer must outlive it.
unsafe fn insert_into_array(
    array: *mut pg_sys::JsonbContainer,
    new_elem: &pg_sys::JsonbValue,
    sort_key: Option<&str>,
    sort_order: Option<&str>,
    state: &mut JsonbBuilder,
) {
    unsafe {
        // Append path: no sort key, or the new element has no value at it.
        let sorted_pos = sort_key.and_then(|sk| {
            field_of(new_elem, sk).map(|nv| {
                let is_asc = sort_order.unwrap_or("ASC").eq_ignore_ascii_case("ASC");
                let elements = collect_elements(array);
                let pos = insertion_point(&elements, &nv, sk, is_asc);
                (elements, pos)
            })
        });

        if let Some((elements, pos)) = sorted_pos {
            push_array_with_insert(&elements, new_elem, pos, state);
        } else {
            // Append: stream existing elements through, then the new one.
            state.push(
                pg_sys::JsonbIteratorToken::WJB_BEGIN_ARRAY,
                std::ptr::null_mut(),
            );
            let mut ait = pg_sys::JsonbIteratorInit(array);
            let mut ev = std::mem::zeroed::<pg_sys::JsonbValue>();
            next_token(&raw mut ait, &raw mut ev);
            loop {
                let tok = next_token(&raw mut ait, &raw mut ev);
                if tok != pg_sys::JsonbIteratorToken::WJB_ELEM {
                    break;
                }
                state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut ev);
            }
            let mut ne = *new_elem;
            state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut ne);
            state.push(
                pg_sys::JsonbIteratorToken::WJB_END_ARRAY,
                std::ptr::null_mut(),
            );
        }
    }
}

/// Insertion index keeping `elements` sorted by `sort_key`, mirroring
/// `crate::find_insertion_point`: a `partition_point` over the same predicate,
/// so the position is identical for a sorted input and identically arbitrary for
/// an unsorted one. An element without the key sorts before keyed ones.
///
/// # Safety
///
/// Every value referenced must outlive the call.
unsafe fn insertion_point(
    elements: &[pg_sys::JsonbValue],
    new_val: &pg_sys::JsonbValue,
    sort_key: &str,
    is_asc: bool,
) -> usize {
    use std::cmp::Ordering;
    elements.partition_point(|elem| unsafe {
        // None (keyless) sorts before keyed elements, hence the `true` default.
        field_of(elem, sort_key).is_none_or(|ev| {
            let ord = binary_compare(&ev, new_val);
            if is_asc {
                ord == Ordering::Less
            } else {
                ord == Ordering::Greater
            }
        })
    })
}

/// Push an array as `elements` with `new_elem` inserted at `pos` (before the
/// element currently there); `pos == elements.len()` appends.
///
/// # Safety
///
/// Every pointer must outlive the call.
unsafe fn push_array_with_insert(
    elements: &[pg_sys::JsonbValue],
    new_elem: &pg_sys::JsonbValue,
    pos: usize,
    state: &mut JsonbBuilder,
) {
    unsafe {
        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_ARRAY,
            std::ptr::null_mut(),
        );
        for (j, e) in elements.iter().enumerate() {
            if j == pos {
                let mut ne = *new_elem;
                state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut ne);
            }
            let mut ev = *e;
            state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut ev);
        }
        if pos >= elements.len() {
            let mut ne = *new_elem;
            state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut ne);
        }
        state.push(
            pg_sys::JsonbIteratorToken::WJB_END_ARRAY,
            std::ptr::null_mut(),
        );
    }
}

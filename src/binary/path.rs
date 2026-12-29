//! Setting a value at a nested path.

use super::builder::JsonbBuilder;
use super::datum::RawJsonb;
use super::value::{
    array_container, collect_elements, element_matches, empty_object_value, is_object,
    jsonb_type_name, key_value, navigate_read, next_token, object_container, root_as_value,
};
use crate::depth::{excerpt, Allowance};
use pgrx::pg_sys;
use pgrx::prelude::*;

/// Set `value` at `path` in `target`, creating intermediates, without
/// materializing the document.
///
/// The rebuild recurses once per path segment, which `parse_path` limits.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_delta_set_path(target: RawJsonb, path: &str, value: RawJsonb) -> RawJsonb {
    let segments = crate::path::parse_path(path)
        .unwrap_or_else(|e| error!("Invalid path '{}': {}", excerpt(path), e));
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        let vroot = root_as_value(&value);
        // Every index is validated (serde does this lazily while navigating; the
        // first over-limit index errors first either way, since the path is one
        // chain).
        for seg in &segments {
            if let crate::path::PathSegment::Index(idx) = seg {
                crate::depth::validate_array_index(*idx, crate::depth::MAX_JSONB_ARRAY_SIZE)
                    .unwrap_or_else(|e| error!("Failed to set path '{}': {}", excerpt(path), e));
            }
        }
        let troot = root_as_value(&target);
        let mut state = JsonbBuilder::new();
        push_value_for_level(
            Some(&troot),
            &segments,
            &vroot,
            &mut state,
            &mut Allowance::new(),
        )
        .unwrap_or_else(|e| error!("Failed to set path '{}': {}", excerpt(path), e));
        RawJsonb(pg_sys::JsonbValueToJsonb(state.finish()))
    }
}

/// Build the value for one path level: the existing `node` (or `None` when the
/// key/index was absent or the wrong type) with `value` set at `segs`.
///
/// Mirrors `crate::path::set_path` exactly, including its destructive create:
/// a level whose existing value is the wrong container type is replaced by a
/// fresh empty one (its contents dropped), and array indexing pads with JSON
/// nulls up to the index.
///
/// # Safety
///
/// `segs` must be non-empty; `node`, `value`, and every container reached
/// through them must outlive the call.
// Reason: a single recursive spine-rebuild whose Key/Index cases must stay in
// one place to be reviewable against the JsonbValue stream; splitting it would
// scatter the unsafe pointer handling for no correctness gain.
#[allow(clippy::too_many_lines)]
unsafe fn push_value_for_level(
    node: Option<&pg_sys::JsonbValue>,
    segs: &[crate::path::PathSegment],
    value: &pg_sys::JsonbValue,
    state: &mut JsonbBuilder,
    allowance: &mut Allowance,
) -> Result<(), String> {
    use crate::path::PathSegment;
    let is_last = segs.len() == 1;
    unsafe {
        match &segs[0] {
            PathSegment::Key(key) => {
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
                    std::ptr::null_mut(),
                );
                // Copy every off-path key of the existing object; remember the
                // on-path child if it is there.
                let mut child: Option<pg_sys::JsonbValue> = None;
                let container = node.map_or(std::ptr::null_mut(), |v| object_container(v));
                if !container.is_null() {
                    let mut it = pg_sys::JsonbIteratorInit(container);
                    let mut k = std::mem::zeroed::<pg_sys::JsonbValue>();
                    let mut v = std::mem::zeroed::<pg_sys::JsonbValue>();
                    next_token(&raw mut it, &raw mut k);
                    loop {
                        let tok = next_token(&raw mut it, &raw mut k);
                        if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                            break;
                        }
                        next_token(&raw mut it, &raw mut v);
                        let is_key = k.type_ == pg_sys::jbvType::jbvString
                            && usize::try_from(k.val.string.len).unwrap_or(0) == key.len()
                            && std::slice::from_raw_parts(k.val.string.val.cast::<u8>(), key.len())
                                == key.as_bytes();
                        if is_key {
                            child = Some(v);
                        } else {
                            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut k);
                            state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut v);
                        }
                    }
                }
                let mut kk = key_value(key);
                state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut kk);
                if is_last {
                    let mut val = *value;
                    state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut val);
                } else {
                    push_value_for_level(child.as_ref(), &segs[1..], value, state, allowance)?;
                }
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
                    std::ptr::null_mut(),
                );
            }
            PathSegment::Index(idx) => {
                let idx = *idx;
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_BEGIN_ARRAY,
                    std::ptr::null_mut(),
                );
                let arr = node.map_or(std::ptr::null_mut(), |v| array_container(v));
                let elements = if arr.is_null() {
                    Vec::new()
                } else {
                    collect_elements(arr)
                };
                let existing_len = elements.len();
                allowance.pad(idx.saturating_sub(existing_len))?;

                // Elements before the target index: the existing ones, then
                // JSON-null padding to reach the index (`ensure_array_capacity`).
                for e in elements.iter().take(idx.min(existing_len)) {
                    let mut e = *e;
                    state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut e);
                }
                for _ in existing_len..idx {
                    let mut n = std::mem::zeroed::<pg_sys::JsonbValue>();
                    n.type_ = pg_sys::jbvType::jbvNull;
                    state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut n);
                }
                // The target index itself.
                if is_last {
                    let mut val = *value;
                    state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut val);
                } else {
                    let child = elements.get(idx);
                    push_value_for_level(child, &segs[1..], value, state, allowance)?;
                }
                // Trailing elements the set did not disturb.
                for e in elements.iter().skip(idx + 1) {
                    let mut e = *e;
                    state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut e);
                }
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_END_ARRAY,
                    std::ptr::null_mut(),
                );
            }
        }
    }
    Ok(())
}

/// Set a nested field in the first matching element of a top-level array, without
/// materializing the document.
///
/// Behaviourally identical to `jsonb_delta_array_update_where_path`, error text
/// and the trailing-index no-op included.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
// Reason: the navigate-read then set-path-with-leaf flow, plus the trailing-Index
// quirk handling, reads as one procedure; extracting fragments would obscure it.
#[allow(clippy::too_many_lines)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_delta_array_update_where_path(
    target: RawJsonb,
    array_key: &str,
    match_key: &str,
    match_value: RawJsonb,
    update_path: &str,
    update_value: RawJsonb,
) -> RawJsonb {
    crate::value::validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    let segments = crate::path::parse_path(update_path)
        .unwrap_or_else(|e| error!("Invalid update path '{}': {}", excerpt(update_path), e));
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        // The array must be present at the top-level key and be an array. A
        // non-object target reads as "does not exist", matching `get_mut`.
        let arr_val = if is_object(&target) {
            let mut k = key_value(array_key);
            let f = pg_sys::findJsonbValueFromContainer(
                target.container(),
                pg_sys::JB_FOBJECT,
                &raw mut k,
            );
            if f.is_null() {
                None
            } else {
                Some(*f)
            }
        } else {
            None
        };
        match arr_val {
            None => error!(
                "Array path '{}' does not exist in document",
                excerpt(array_key)
            ),
            Some(v) if array_container(&v).is_null() => error!(
                "Path '{}' does not point to an array, found: {}",
                excerpt(array_key),
                jsonb_type_name(&v)
            ),
            Some(_) => {}
        }

        let uroot = root_as_value(&update_value);
        let mv = root_as_value(&match_value);

        // Rebuild the document, transforming the first matching element only.
        let mut state = JsonbBuilder::new();
        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
            std::ptr::null_mut(),
        );
        let mut it = pg_sys::JsonbIteratorInit(target.container());
        let mut key = std::mem::zeroed::<pg_sys::JsonbValue>();
        let mut val = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut it, &raw mut key);
        let mut done = false;
        loop {
            let tok = next_token(&raw mut it, &raw mut key);
            if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                break;
            }
            let is_target = key.type_ == pg_sys::jbvType::jbvString
                && usize::try_from(key.val.string.len).unwrap_or(0) == array_key.len()
                && std::slice::from_raw_parts(key.val.string.val.cast::<u8>(), array_key.len())
                    == array_key.as_bytes();
            next_token(&raw mut it, &raw mut val);
            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut key);

            if !is_target {
                state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut val);
                continue;
            }

            state.push(
                pg_sys::JsonbIteratorToken::WJB_BEGIN_ARRAY,
                std::ptr::null_mut(),
            );
            let mut ait = pg_sys::JsonbIteratorInit(val.val.binary.data);
            let mut ev = std::mem::zeroed::<pg_sys::JsonbValue>();
            next_token(&raw mut ait, &raw mut ev);
            loop {
                let etok = next_token(&raw mut ait, &raw mut ev);
                if etok != pg_sys::JsonbIteratorToken::WJB_ELEM {
                    break;
                }
                if !done && element_matches(&ev, match_key, &mv) {
                    done = true;
                    // Parent index segments are bounds-checked, only on a match,
                    // exactly as serde validates them while navigating.
                    for seg in &segments[..segments.len() - 1] {
                        if let crate::path::PathSegment::Index(idx) = seg {
                            crate::depth::validate_array_index(
                                *idx,
                                crate::depth::MAX_JSONB_ARRAY_SIZE,
                            )
                            .unwrap_or_else(|e| error!("{}", e));
                        }
                    }
                    push_updated_element(&ev, &segments, &uroot, &mut state)
                        .unwrap_or_else(|e| error!("{}", e));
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
        RawJsonb(pg_sys::JsonbValueToJsonb(state.finish()))
    }
}

/// Push the matched `element` with `value` set at `segments`, as one array
/// element. Reproduces the serde rule that a path ending in an array index sets
/// nothing (a no-op that still creates the parent intermediates).
///
/// # Safety
///
/// `segments` is non-empty; all pointers must outlive the call.
unsafe fn push_updated_element(
    element: &pg_sys::JsonbValue,
    segments: &[crate::path::PathSegment],
    value: &pg_sys::JsonbValue,
    state: &mut JsonbBuilder,
) -> Result<(), String> {
    use crate::path::PathSegment;
    let mut allowance = Allowance::new();
    unsafe {
        match segments.last().expect("segments is non-empty") {
            // The common case: a field name. Identical to set_path.
            PathSegment::Key(_) => {
                push_value_for_level(Some(element), segments, value, state, &mut allowance)
            }
            PathSegment::Index(_) => {
                if segments.len() == 1 {
                    // A lone trailing index sets nothing: the element is untouched.
                    let mut e = *element;
                    state.push(pg_sys::JsonbIteratorToken::WJB_ELEM, &raw mut e);
                    Ok(())
                } else {
                    // Navigate/create the parent path but leave its leaf as the
                    // navigation found or synthesized it -- serde skips the final
                    // index set. set_path over the parent with the leaf's own
                    // value reproduces exactly this (it overwrites the leaf with
                    // itself, or with the type-appropriate default when absent).
                    let parent = &segments[..segments.len() - 1];
                    let leaf = navigate_read(element, parent).unwrap_or_else(|| {
                        match parent.last().expect("parent is non-empty") {
                            PathSegment::Key(_) => empty_object_value(),
                            PathSegment::Index(_) => {
                                let mut n = std::mem::zeroed::<pg_sys::JsonbValue>();
                                n.type_ = pg_sys::jbvType::jbvNull;
                                n
                            }
                        }
                    });
                    push_value_for_level(Some(element), parent, &leaf, state, &mut allowance)
                }
            }
        }
    }
}

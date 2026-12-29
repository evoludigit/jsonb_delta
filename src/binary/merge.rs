//! Merging one document into another: shallow, at a path, and recursive.

use super::builder::{push_object_pairs, JsonbBuilder};
use super::datum::RawJsonb;
use super::value::{
    depth_within, is_object, jsonb_type_name, key_value, next_token, object_container,
    require_object, root_as_value,
};
use crate::depth::{excerpt, validate_path_length};
use pgrx::pg_sys;
use pgrx::prelude::*;

/// Shallow-merge two JSONB objects without materializing either one.
///
/// Semantically identical to `jsonb_merge_shallow`, and to the native `||`
/// operator for two objects: keys from `source` replace keys from `target`,
/// nested values are replaced wholesale rather than merged.
// Reason: `#[pg_extern]` requires owned arguments -- pgrx builds the C entry
// point from the by-value signature, so a reference is not expressible here.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_merge_shallow(target: RawJsonb, source: RawJsonb) -> RawJsonb {
    require_object(&target, "target");
    require_object(&source, "source");

    // Reason: every pointer below is either freshly obtained from a detoasted
    // datum or produced by the palloc'ing jsonb builder, and none escape the
    // current memory context.
    unsafe {
        let mut state = JsonbBuilder::new();
        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
            std::ptr::null_mut(),
        );

        // Target first, then source. Duplicate keys are resolved when the object
        // is closed, and the later push wins -- the same rule `||` follows, and
        // the reason source overrides target without an explicit lookup.
        push_object_pairs(target.container(), &mut state);
        push_object_pairs(source.container(), &mut state);

        state.push(
            pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
            std::ptr::null_mut(),
        );

        RawJsonb(pg_sys::JsonbValueToJsonb(state.finish()))
    }
}

/// Root-level shallow merge, without materializing either document.
///
/// Behaviourally identical to `jsonb_smart_patch_scalar`, which is itself defined
/// as `jsonb_merge_shallow`.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_smart_patch_scalar(target: RawJsonb, source: RawJsonb) -> RawJsonb {
    jsonb_merge_shallow(target, source)
}

/// Merge `source` into the object at `path`, creating it if absent.
///
/// A NULL path element raises, as in `jsonb_set`: skipping it would merge at
/// another place than the caller asked for.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_merge_at_path(target: RawJsonb, source: RawJsonb, path: pgrx::Array<&str>) -> RawJsonb {
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        require_object(&source, "source");
        let source_root = root_as_value(&source);
        let source_c = source_root.val.binary.data;

        // The rebuild recurses once per segment.
        validate_path_length(path.len()).unwrap_or_else(|e| error!("Invalid path: {}", e));
        let segments: Vec<&str> = path
            .iter()
            .enumerate()
            .map(|(i, segment)| {
                segment.unwrap_or_else(|| error!("path element at position {} is null", i + 1))
            })
            .collect();

        if segments.is_empty() {
            if !is_object(&target) {
                let t = root_as_value(&target);
                error!(
                    "target argument must be a JSONB object when path is empty, got: {}",
                    jsonb_type_name(&t)
                );
            }
            return jsonb_merge_shallow(target, source);
        }

        let root = root_as_value(&target);
        let mut state = JsonbBuilder::new();
        push_merged_at_path(Some(&root), &segments, &segments, 0, source_c, &mut state);
        RawJsonb(pg_sys::JsonbValueToJsonb(state.finish()))
    }
}

/// Merge `source` into the nested object at `path`.
///
/// Behaviourally identical to `jsonb_smart_patch_nested`, which is defined as
/// `jsonb_merge_at_path`.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_smart_patch_nested(
    target: RawJsonb,
    source: RawJsonb,
    path: pgrx::Array<&str>,
) -> RawJsonb {
    jsonb_merge_at_path(target, source, path)
}

/// The object container for a level of the path, or null when the key was absent.
///
/// Raises with the serde version's exact wording when the level exists but is not
/// an object. The message and the slice of the path it quotes both depend on
/// whether this is the last segment, which is reproduced rather than tidied.
///
/// # Safety
///
/// `node`'s payload must outlive the call; `path` must be non-empty.
unsafe fn resolve_path_object(
    node: Option<&pg_sys::JsonbValue>,
    path: &[&str],
    full: &[&str],
    depth: usize,
) -> *mut pg_sys::JsonbContainer {
    unsafe {
        let Some(v) = node else {
            return std::ptr::null_mut();
        };
        let c = object_container(v);
        if c.is_null() {
            if path.len() == 1 {
                error!(
                    "Path navigation failed: expected object at {}, got: {}",
                    excerpt(&format!("{:?}", &full[..depth])),
                    jsonb_type_name(v)
                );
            }
            error!(
                "Path navigation failed at {}, expected object, got: {}",
                excerpt(&format!("{:?}", &full[..=depth])),
                jsonb_type_name(v)
            );
        }
        c
    }
}

/// Push a complete object value: `node`, with `source` shallow-merged in at `path`.
///
/// `node` of `None` means the key was absent, which the serde version handles by
/// inserting an empty object -- so a path can be created wholesale.
///
/// The two "path navigation failed" messages differ in wording *and* in which
/// slice of the path they quote, depending on whether the level being indexed is
/// the last one. That is faithfully reproduced rather than tidied, because the
/// text is observable.
///
/// # Safety
///
/// `path` must be non-empty; all pointers must outlive the call.
unsafe fn push_merged_at_path(
    node: Option<&pg_sys::JsonbValue>,
    path: &[&str],
    full: &[&str],
    depth: usize,
    source: *mut pg_sys::JsonbContainer,
    state: &mut JsonbBuilder,
) {
    unsafe {
        let container = resolve_path_object(node, path, full, depth);

        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
            std::ptr::null_mut(),
        );

        let mut found = false;
        if !container.is_null() {
            let mut it = pg_sys::JsonbIteratorInit(container);
            let mut v = std::mem::zeroed::<pg_sys::JsonbValue>();
            next_token(&raw mut it, &raw mut v);

            loop {
                let tok = next_token(&raw mut it, &raw mut v);
                if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                    break;
                }
                let n = usize::try_from(v.val.string.len).unwrap_or(0);
                let is_target = v.type_ == pg_sys::jbvType::jbvString
                    && n == path[0].len()
                    && std::slice::from_raw_parts(v.val.string.val.cast::<u8>(), n)
                        == path[0].as_bytes();

                state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut v);
                let mut child = std::mem::zeroed::<pg_sys::JsonbValue>();
                next_token(&raw mut it, &raw mut child);

                if !is_target {
                    state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut child);
                    continue;
                }
                found = true;

                if path.len() == 1 {
                    let target = object_container(&child);
                    if target.is_null() {
                        error!(
                            "Cannot merge into non-object at path {}, found: {}",
                            excerpt(&format!("{full:?}")),
                            jsonb_type_name(&child)
                        );
                    }
                    state.push(
                        pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
                        std::ptr::null_mut(),
                    );
                    push_object_pairs(target, state);
                    push_object_pairs(source, state);
                    state.push(
                        pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
                        std::ptr::null_mut(),
                    );
                } else {
                    push_merged_at_path(Some(&child), &path[1..], full, depth + 1, source, state);
                }
            }
        }

        if !found {
            // The key was absent: synthesize it, and any remaining path below it.
            let mut k = key_value(path[0]);
            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut k);
            if path.len() == 1 {
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
                    std::ptr::null_mut(),
                );
                push_object_pairs(source, state);
                state.push(
                    pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
                    std::ptr::null_mut(),
                );
            } else {
                push_merged_at_path(None, &path[1..], full, depth + 1, source, state);
            }
        }

        // The push that closes the outermost object returns the finished value.
        state.push(
            pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
            std::ptr::null_mut(),
        );
    }
}

/// Recursively merge `source` into `target`, descending into shared object keys.
///
/// Behaviourally identical to `jsonb_deep_merge`: `source` depth is validated
/// first (so a too-deep source raises even when `target` is not an object), and
/// when either operand is not an object the result is `source`, unchanged.
// Reason: `#[pg_extern]` requires owned arguments, as above.
#[allow(clippy::needless_pass_by_value)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_deep_merge(target: RawJsonb, source: RawJsonb) -> RawJsonb {
    // Reason: pointers come from detoasted datums and the palloc'ing builder.
    unsafe {
        let sroot = root_as_value(&source);
        // The merge recurses into the levels that both sides share.
        if !depth_within(&sroot, 0, crate::MAX_JSONB_DEPTH) {
            error!(
                "JSONB nesting too deep (max {}, found depth {})",
                crate::MAX_JSONB_DEPTH,
                crate::MAX_JSONB_DEPTH + 1
            );
        }
        // deep_merge_recursive replaces with `source` unless BOTH are objects.
        if !is_object(&target) || !is_object(&source) {
            return source;
        }
        let mut state = JsonbBuilder::new();
        push_deep_merged(target.container(), source.container(), &mut state);
        RawJsonb(pg_sys::JsonbValueToJsonb(state.finish()))
    }
}

/// Push the deep merge of two object containers as a single object value.
///
/// Keys present in both, whose values are both objects, are merged recursively;
/// every other key is copied (present on one side only) or replaced (source
/// wins). The top-level caller takes the finished object from
/// `JsonbBuilder::finish`.
///
/// # Safety
///
/// Both containers must be valid jsonb object containers outliving the call.
unsafe fn push_deep_merged(
    target: *mut pg_sys::JsonbContainer,
    source: *mut pg_sys::JsonbContainer,
    state: &mut JsonbBuilder,
) {
    unsafe {
        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
            std::ptr::null_mut(),
        );

        // Pass 1: every target key, in target order. If source carries the same
        // key, merge (both objects) or replace (source wins); else copy it.
        let mut it = pg_sys::JsonbIteratorInit(target);
        let mut key = std::mem::zeroed::<pg_sys::JsonbValue>();
        let mut tv = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut it, &raw mut key);
        loop {
            let tok = next_token(&raw mut it, &raw mut key);
            if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                break;
            }
            next_token(&raw mut it, &raw mut tv);

            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut key);
            // `findJsonbValueFromContainer` reads the key for comparison only and
            // does not mutate it, so reusing `key` after the push above is sound.
            let sv = pg_sys::findJsonbValueFromContainer(source, pg_sys::JB_FOBJECT, &raw mut key);
            if sv.is_null() {
                state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut tv);
                continue;
            }
            let t_obj = object_container(&tv);
            let s_obj = object_container(&*sv);
            if !t_obj.is_null() && !s_obj.is_null() {
                push_deep_merged(t_obj, s_obj, state);
            } else {
                state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, sv);
            }
        }

        // Pass 2: source keys absent from target, in source order.
        let mut sit = pg_sys::JsonbIteratorInit(source);
        let mut skey = std::mem::zeroed::<pg_sys::JsonbValue>();
        let mut sval = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut sit, &raw mut skey);
        loop {
            let tok = next_token(&raw mut sit, &raw mut skey);
            if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                break;
            }
            next_token(&raw mut sit, &raw mut sval);
            let found =
                pg_sys::findJsonbValueFromContainer(target, pg_sys::JB_FOBJECT, &raw mut skey);
            if found.is_null() {
                state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut skey);
                state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut sval);
            }
        }

        state.push(
            pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
            std::ptr::null_mut(),
        );
    }
}

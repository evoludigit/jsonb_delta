//! Merging one document into another: shallow, at a path, and recursive.

use pgrx::prelude::*;

use super::builder::Builder;
use super::datum::RawJsonb;
use super::value::{check_stack_depth, Object, Value};
use crate::depth::{excerpt, validate_path_length, MAX_JSONB_DEPTH};

/// Merge the top-level keys of `source` into `target`, as `||` does.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_merge_shallow(target: RawJsonb, source: RawJsonb) -> RawJsonb {
    let mut out = Builder::new();
    out.merged(
        target.require_object("target"),
        source.require_object("source"),
    );
    out.finish()
}

/// `jsonb_merge_shallow` under another name.
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_smart_patch_scalar(target: RawJsonb, source: RawJsonb) -> RawJsonb {
    jsonb_merge_shallow(target, source)
}

/// Merge `source` into the object at `path`, creating it if absent.
///
/// A NULL path element raises an error, as in `jsonb_set`: skipping it would merge
/// at another place than the caller asked for.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_merge_at_path(target: RawJsonb, source: RawJsonb, path: pgrx::Array<&str>) -> RawJsonb {
    let updates = source.require_object("source");
    // The rebuild recurses once per segment.
    validate_path_length(path.len()).unwrap_or_else(|e| error!("Invalid path: {}", e));
    let path: Vec<&str> = path
        .iter()
        .enumerate()
        .map(|(i, segment)| {
            segment.unwrap_or_else(|| error!("path element at position {} is null", i + 1))
        })
        .collect();

    let mut out = Builder::new();
    let root = target.root();
    if !path.is_empty() {
        push_merged_at_path(&mut out, Some(root), &path, 0, updates);
    } else if let Some(root) = root.as_object() {
        out.merged(root, updates);
    } else {
        error!(
            "target argument must be a JSONB object when path is empty, got: {}",
            root.type_name()
        );
    }
    out.finish()
}

/// `jsonb_merge_at_path` under another name.
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_smart_patch_nested(
    target: RawJsonb,
    source: RawJsonb,
    path: pgrx::Array<&str>,
) -> RawJsonb {
    jsonb_merge_at_path(target, source, path)
}

/// Push `node`, the value at `path[..depth]`, with `source` merged in at `path`.
/// `None` stands for a value that is absent, and becomes an object.
fn push_merged_at_path<'a>(
    out: &mut Builder<'a>,
    node: Option<Value<'a>>,
    path: &[&'a str],
    depth: usize,
    source: Object<'a>,
) {
    check_stack_depth();
    let key = path[depth].as_bytes();
    let is_last = depth + 1 == path.len();

    out.begin_object();
    let mut child = None;
    if let Some(node) = node {
        let object = node
            .as_object()
            .unwrap_or_else(|| raise_not_an_object(node, path, depth));
        for (name, value) in object.iter() {
            if name == key {
                child = Some(value);
            } else {
                out.key(name);
                out.value(value);
            }
        }
    }

    out.key(key);
    if !is_last {
        push_merged_at_path(out, child, path, depth + 1, source);
    } else if let Some(child) = child {
        let Some(object) = child.as_object() else {
            error!(
                "Cannot merge into non-object at path {}, found: {}",
                excerpt(&format!("{path:?}")),
                child.type_name()
            );
        };
        out.merged(object, source);
    } else {
        out.begin_object();
        out.pairs(source);
        out.end_object();
    }
    out.end_object();
}

fn raise_not_an_object(node: Value, path: &[&str], depth: usize) -> ! {
    if depth + 1 == path.len() {
        error!(
            "Path navigation failed: expected object at {}, got: {}",
            excerpt(&format!("{:?}", &path[..depth])),
            node.type_name()
        );
    }
    error!(
        "Path navigation failed at {}, expected object, got: {}",
        excerpt(&format!("{:?}", &path[..=depth])),
        node.type_name()
    );
}

/// Merge `source` into `target`, and objects that both have into each other.
///
/// If either is not an object, the result is `source`.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_deep_merge(target: RawJsonb, source: RawJsonb) -> RawJsonb {
    // The merge recurses into the levels that both sides share.
    if !is_within_depth(source.root(), MAX_JSONB_DEPTH) {
        error!(
            "JSONB nesting too deep (max {}, found depth {})",
            MAX_JSONB_DEPTH,
            MAX_JSONB_DEPTH + 1
        );
    }
    let (Some(base), Some(updates)) = (target.root().as_object(), source.root().as_object()) else {
        return source;
    };
    let mut out = Builder::new();
    push_deep_merged(&mut out, base, updates);
    out.finish()
}

fn push_deep_merged<'a>(out: &mut Builder<'a>, target: Object<'a>, source: Object<'a>) {
    check_stack_depth();
    out.begin_object();
    for (key, value) in target.iter() {
        out.key(key);
        match source.get(key) {
            None => out.value(value),
            Some(update) => match (value.as_object(), update.as_object()) {
                (Some(value), Some(update)) => push_deep_merged(out, value, update),
                _ => out.value(update),
            },
        }
    }
    for (key, value) in source.iter() {
        if target.get(key).is_none() {
            out.key(key);
            out.value(value);
        }
    }
    out.end_object();
}

/// Whether `value` nests at most `levels` deep, as [`crate::validate_depth`] counts:
/// a scalar or an empty container is no level.
fn is_within_depth(value: Value, levels: usize) -> bool {
    check_stack_depth();
    let fits = |child: Value| levels > 0 && is_within_depth(child, levels - 1);
    match (value.as_object(), value.as_array()) {
        (Some(object), _) => object.iter().all(|(_, child)| fits(child)),
        (_, Some(array)) => array.iter().all(fits),
        _ => true,
    }
}

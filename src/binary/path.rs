//! Setting a value at a nested path.

use pgrx::prelude::*;

use super::array::{matching_object, rebuild_array};
use super::builder::Builder;
use super::datum::RawJsonb;
use super::value::Value;
use crate::depth::{excerpt, validate_array_index, Allowance, MAX_JSONB_ARRAY_SIZE};
use crate::path::{parse_path, PathSegment};
use crate::value::validate_match_key;

/// Set `value` at `path`, creating what is missing on the way.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_delta_set_path(target: RawJsonb, path: &str, value: RawJsonb) -> RawJsonb {
    let segments =
        parse_path(path).unwrap_or_else(|e| error!("Invalid path '{}': {}", excerpt(path), e));
    let mut out = Builder::new();
    validate_indexes(&segments)
        .and_then(|()| {
            push_with_value_set(
                &mut out,
                Some(target.root()),
                &segments,
                Some(value.root()),
                &mut Allowance::new(),
            )
        })
        .unwrap_or_else(|e| error!("Failed to set path '{}': {}", excerpt(path), e));
    out.finish()
}

/// Set a nested field in the first element whose `match_key` equals `match_value`.
#[allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]
#[pg_extern(immutable, parallel_safe, strict)]
fn jsonb_delta_array_update_where_path(
    target: RawJsonb,
    array_key: &str,
    match_key: &str,
    match_value: RawJsonb,
    update_path: &str,
    update_value: RawJsonb,
) -> RawJsonb {
    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));
    let segments = parse_path(update_path)
        .unwrap_or_else(|e| error!("Invalid update path '{}': {}", excerpt(update_path), e));

    let doc = target.root().as_object();
    let found = doc.and_then(|doc| Some((doc, doc.get(array_key.as_bytes())?)));
    let Some((doc, array)) = found else {
        error!(
            "Array path '{}' does not exist in document",
            excerpt(array_key)
        );
    };
    if array.as_array().is_none() {
        error!(
            "Path '{}' does not point to an array, found: {}",
            excerpt(array_key),
            array.type_name()
        );
    }

    let wanted = match_value.root();
    let value = update_value.root();
    let mut done = false;
    rebuild_array(doc, array_key, |out, array| {
        for element in array.iter() {
            if done || matching_object(element, match_key, wanted).is_none() {
                out.value(element);
                continue;
            }
            done = true;
            push_updated_element(out, element, &segments, value)
                .unwrap_or_else(|e| error!("{}", e));
        }
    })
}

fn validate_indexes(path: &[PathSegment]) -> Result<(), String> {
    path.iter().try_for_each(|segment| match segment {
        PathSegment::Key(_) => Ok(()),
        PathSegment::Index(index) => validate_array_index(*index, MAX_JSONB_ARRAY_SIZE),
    })
}

/// Push `element` with `value` set at `path`.
///
/// A path that ends in an array index sets nothing, but does create the containers
/// that lead there.
fn push_updated_element<'a>(
    out: &mut Builder<'a>,
    element: Value<'a>,
    path: &'a [PathSegment],
    value: Value<'a>,
) -> Result<(), String> {
    let (last, parent) = path.split_last().expect("a path has a segment");
    validate_indexes(parent)?;
    let allowance = &mut Allowance::new();
    match (last, parent.last()) {
        (PathSegment::Key(_), _) => {
            push_with_value_set(out, Some(element), path, Some(value), allowance)
        }
        (PathSegment::Index(_), None) => {
            out.value(element);
            Ok(())
        }
        (PathSegment::Index(_), Some(leaf)) => {
            // Setting the parent to what is there already creates the way to it.
            let current = navigate(element, parent).or_else(|| match leaf {
                PathSegment::Key(_) => None,
                PathSegment::Index(_) => Some(Value::null()),
            });
            push_with_value_set(out, Some(element), parent, current, allowance)
        }
    }
}

/// The value at `path`, as [`crate::path::navigate_path`] finds it.
fn navigate<'a>(start: Value<'a>, path: &[PathSegment]) -> Option<Value<'a>> {
    path.iter()
        .try_fold(start, |current, segment| match segment {
            PathSegment::Key(key) => current.as_object()?.get(key.as_bytes()),
            PathSegment::Index(index) => current.as_array()?.get(*index),
        })
}

/// Push `node` with `value` set at `path`, or an empty object for `None`.
///
/// As [`crate::path::set_path`] does, this replaces a container of the wrong type by
/// an empty one, and fills an array with nulls up to an index beyond its end. It
/// recurses once per segment, of which `parse_path` limits the number.
fn push_with_value_set<'a>(
    out: &mut Builder<'a>,
    node: Option<Value<'a>>,
    path: &'a [PathSegment],
    value: Option<Value<'a>>,
    allowance: &mut Allowance,
) -> Result<(), String> {
    let Some((segment, rest)) = path.split_first() else {
        if let Some(value) = value {
            out.value(value);
        } else {
            out.begin_object();
            out.end_object();
        }
        return Ok(());
    };
    match segment {
        PathSegment::Key(key) => {
            let key = key.as_bytes();
            let mut child = None;
            out.begin_object();
            if let Some(object) = node.and_then(Value::as_object) {
                for (name, member) in object.iter() {
                    if name == key {
                        child = Some(member);
                    } else {
                        out.key(name);
                        out.value(member);
                    }
                }
            }
            out.key(key);
            push_with_value_set(out, child, rest, value, allowance)?;
            out.end_object();
        }
        PathSegment::Index(index) => {
            let elements: Vec<_> = node
                .and_then(Value::as_array)
                .map_or_else(Vec::new, |array| array.iter().collect());
            allowance.pad(index.saturating_sub(elements.len()))?;

            out.begin_array();
            for i in 0..*index {
                out.value(elements.get(i).copied().unwrap_or_else(Value::null));
            }
            push_with_value_set(out, elements.get(*index).copied(), rest, value, allowance)?;
            for element in elements.iter().skip(index + 1) {
                out.value(*element);
            }
            out.end_array();
        }
    }
    Ok(())
}

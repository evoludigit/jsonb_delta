//! Applying an ordered list of edits to one document.
//!
//! The SQL function converts the document once, applies every edit and converts it
//! back, where a chain of single-edit calls would rebuild the document each time.
//!
//! This module does not depend on `PostgreSQL`: the fuzz targets in `fuzz/` compile
//! it without a server.

use serde_json::{Map, Value};

use crate::depth::{
    excerpt, heap_size, validate_depth, validate_path_length, Allowance, MAX_JSONB_DEPTH,
    MEMBER_SIZE,
};
use crate::number::{add_numbers, values_equal};
use crate::path::{create_path, parse_path, set_path_within, PathSegment};
use crate::value::{
    deep_merge_recursive, find_element_by_match, find_insertion_point, is_ascending,
    validate_match_key, value_type_name,
};

/// Maximum number of operations accepted in a single changeset (`DoS` guard: bounds the
/// total work of one call, since the ops array is otherwise attacker-controlled).
pub const MAX_CHANGESET_OPS: usize = 10_000;

/// Apply an ordered list of surgical edits to `doc` in place.
///
/// `ops` is a slice of operation objects. Each op is a JSON object with an `"op"`
/// discriminator:
///
/// | op                 | required fields                          | effect                                             |
/// |--------------------|------------------------------------------|----------------------------------------------------|
/// | `set`              | `path`, `value`                          | set value at path (creates intermediates)          |
/// | `remove`           | `path` (non-empty)                       | remove the key/index at path (no-op if absent)     |
/// | `merge`            | `value` (object); `path` optional        | shallow-merge object at path (empty path = root)   |
/// | `deep_merge`       | `value` (object); `path` optional        | recursive merge object at path                     |
/// | `increment`        | `path`, `by` (number)                    | add `by` to the number at path (0 if absent)       |
/// | `array_update`     | `path`, `match_key`, `match_value`, `value` (object) | shallow-merge into FIRST matching element |
/// | `array_update_all` | `path`, `match_key`, `match_value`, `value` (object) | shallow-merge into ALL matching elements  |
/// | `array_replace`    | `path`, `match_key`, `match_value`, `value` | replace first matching element wholesale        |
/// | `array_upsert`     | `path`, `match_key`, `match_value`, `value` (object); `sort_key`,`sort_order` optional | update first match, else insert `value` |
/// | `array_delete`     | `path`, `match_key`, `match_value`       | remove first matching element                      |
/// | `array_insert`     | `path`, `value`; `sort_key`,`sort_order` optional | insert element (ordered if `sort_key` given) |
///
/// `path` may be a dot-notation string (`"user.profile.name"`, `"items[0].id"`) OR an
/// array of segments (`["user","profile","name"]`, `["items", 0, "id"]`). The array form
/// is unambiguous and preferred for generated SQL.
///
/// Semantics chosen for cascade robustness (idempotent refresh, do not abort a whole
/// transaction over a document that legitimately lacks a path):
/// - `array_update` / `array_delete` on a missing or non-array path are **no-ops**.
/// - `set` / `merge` / `array_insert` **create** missing intermediate containers.
/// - A **malformed op** (unknown type, missing required field, wrong value type) is a
///   hard error — that is a generator bug and should fail loudly.
///
/// # Errors
/// Returns `Err` on a malformed op, an invalid path, an over-limit path/index, or a
/// value exceeding the depth cap.
pub fn apply_changeset(doc: &mut Value, ops: &[Value]) -> Result<(), String> {
    let mut allowance = Allowance::new();
    for (i, op) in ops.iter().enumerate() {
        apply_op(doc, op, i, &mut allowance)?;
    }
    Ok(())
}

/// Apply operation number `i` of a changeset. All operations of one changeset
/// share one `allowance`.
///
/// # Errors
/// As [`apply_changeset`].
pub fn apply_op(
    doc: &mut Value,
    op: &Value,
    i: usize,
    allowance: &mut Allowance,
) -> Result<(), String> {
    let Some(op_obj) = op.as_object() else {
        return Err(format!(
            "changeset op #{i} must be an object, got: {}",
            value_type_name(op)
        ));
    };
    let Some(kind) = op_obj.get("op").and_then(Value::as_str) else {
        return Err(format!(
            "changeset op #{i} is missing a string \"op\" field"
        ));
    };

    match kind {
        "set" => apply_set(doc, op_obj, i, allowance),
        "remove" => apply_remove(doc, op_obj, i),
        "merge" => apply_merge(doc, op_obj, i, MergeKind::Shallow, allowance),
        "deep_merge" => apply_merge(doc, op_obj, i, MergeKind::Deep, allowance),
        "increment" => apply_increment(doc, op_obj, i, allowance),
        "array_update" => apply_array_update(doc, op_obj, i, MatchScope::First, allowance),
        "array_update_all" => apply_array_update(doc, op_obj, i, MatchScope::All, allowance),
        "array_replace" => apply_array_replace(doc, op_obj, i),
        "array_upsert" => apply_array_upsert(doc, op_obj, i, allowance),
        "array_delete" => apply_array_delete(doc, op_obj, i),
        "array_insert" => apply_array_insert(doc, op_obj, i, allowance),
        other => Err(format!(
            "changeset op #{i} has unknown op type: {}",
            excerpt(other)
        )),
    }
}

// ---- op implementations -----------------------------------------------------------------

fn apply_set(
    doc: &mut Value,
    op: &Map<String, Value>,
    i: usize,
    allowance: &mut Allowance,
) -> Result<(), String> {
    let segments = require_path(op, i)?;
    let value = require_value(op, i)?;
    validate_depth(value, MAX_JSONB_DEPTH)?;
    if segments.is_empty() {
        *doc = value.clone();
        Ok(())
    } else {
        set_path_within(doc, &segments, value.clone(), allowance)
            .map_err(|e| format!("changeset op #{i}: {e}"))
    }
}

/// Whether a merge overwrites nested objects (shallow) or recurses into them (deep).
#[derive(Clone, Copy)]
enum MergeKind {
    Shallow,
    Deep,
}

/// Whether an array op affects the first match or every match.
#[derive(Clone, Copy, PartialEq)]
enum MatchScope {
    First,
    All,
}

fn apply_merge(
    doc: &mut Value,
    op: &Map<String, Value>,
    i: usize,
    kind: MergeKind,
    allowance: &mut Allowance,
) -> Result<(), String> {
    let segments = resolve_path(op, i)?;
    let value = require_value(op, i)?;
    validate_depth(value, MAX_JSONB_DEPTH)?;
    if !value.is_object() {
        return Err(format!(
            "changeset op #{i} (merge): value must be an object, got: {}",
            value_type_name(value)
        ));
    }
    // Navigate to (creating) the target object at path, then merge.
    let target = navigate_create_mut(doc, &segments, i, allowance)?;
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    match kind {
        MergeKind::Shallow => {
            let target_obj = target.as_object_mut().unwrap();
            for (k, v) in value.as_object().unwrap() {
                target_obj.insert(k.clone(), v.clone());
            }
        }
        MergeKind::Deep => {
            // Reuse the audited recursive merger; take() avoids cloning the target subtree.
            *target = deep_merge_recursive(std::mem::take(target), value.clone());
        }
    }
    Ok(())
}

fn apply_remove(doc: &mut Value, op: &Map<String, Value>, i: usize) -> Result<(), String> {
    let segments = require_path(op, i)?;
    let Some((last, parent_segs)) = segments.split_last() else {
        return Err(format!(
            "changeset op #{i} (remove) requires a non-empty path"
        ));
    };
    // No-op if the parent container is absent (cascade-robust).
    let Some(parent) = navigate_existing_mut(doc, parent_segs) else {
        return Ok(());
    };
    match last {
        PathSegment::Key(key) => {
            if let Some(obj) = parent.as_object_mut() {
                obj.remove(key);
            }
        }
        PathSegment::Index(idx) => {
            if let Some(arr) = parent.as_array_mut() {
                if *idx < arr.len() {
                    arr.remove(*idx);
                }
            }
        }
    }
    Ok(())
}

fn apply_increment(
    doc: &mut Value,
    op: &Map<String, Value>,
    i: usize,
    allowance: &mut Allowance,
) -> Result<(), String> {
    let segments = require_path(op, i)?;
    let Some(by) = op.get("by") else {
        return Err(format!(
            "changeset op #{i} (increment) requires a \"by\" field"
        ));
    };
    let Value::Number(by) = by else {
        return Err(format!(
            "changeset op #{i} (increment): \"by\" must be a number, got: {}",
            value_type_name(by)
        ));
    };
    let target = navigate_create_mut(doc, &segments, i, allowance)?;

    let sum = match &*target {
        // Absent counter starts at 0, so 0 + by == by.
        Value::Null => by.clone(),
        Value::Number(t) => add_numbers(t, by).ok_or_else(|| {
            format!("changeset op #{i} (increment): result is out of range for numeric")
        })?,
        other => {
            return Err(format!(
                "changeset op #{i} (increment): target at path is {}, not a number",
                value_type_name(other)
            ))
        }
    };
    *target = Value::Number(sum);
    Ok(())
}

fn apply_array_replace(doc: &mut Value, op: &Map<String, Value>, i: usize) -> Result<(), String> {
    let segments = require_path(op, i)?;
    let match_key = require_match_key(op, i)?;
    let match_value = require_match_value(op, i)?;
    let value = require_value(op, i)?;
    validate_depth(value, MAX_JSONB_DEPTH)?;

    let Some(node) = navigate_existing_mut(doc, &segments) else {
        return Ok(());
    };
    let Some(items) = node.as_array_mut() else {
        return Ok(());
    };
    if let Some(idx) = find_element_by_match(items, match_key, match_value) {
        items[idx] = value.clone();
    }
    Ok(())
}

fn apply_array_upsert(
    doc: &mut Value,
    op: &Map<String, Value>,
    i: usize,
    allowance: &mut Allowance,
) -> Result<(), String> {
    let segments = require_path(op, i)?;
    let match_key = require_match_key(op, i)?;
    let match_value = require_match_value(op, i)?;
    let value = require_value(op, i)?;
    validate_depth(value, MAX_JSONB_DEPTH)?;
    let Some(updates) = value.as_object() else {
        return Err(format!(
            "changeset op #{i} (array_upsert): value must be an object, got: {}",
            value_type_name(value)
        ));
    };

    let sorting = sorting(op, i)?;

    // Upsert creates the array if it does not exist yet.
    let node = navigate_create_mut(doc, &segments, i, allowance)?;
    if node.is_null() {
        *node = Value::Array(Vec::new());
    }
    let Some(items) = node.as_array_mut() else {
        return Err(format!(
            "changeset op #{i} (array_upsert): path points to {}, not an array",
            value_type_name(node)
        ));
    };

    if let Some(idx) = find_element_by_match(items, match_key, match_value) {
        if let Some(elem) = items[idx].as_object_mut() {
            for (k, v) in updates {
                elem.insert(k.clone(), v.clone());
            }
        }
    } else {
        // Insert the value as a new element (caller includes match_key in it).
        insert_element(items, value.clone(), sorting);
    }
    Ok(())
}

fn apply_array_update(
    doc: &mut Value,
    op: &Map<String, Value>,
    i: usize,
    scope: MatchScope,
    allowance: &mut Allowance,
) -> Result<(), String> {
    let segments = require_path(op, i)?;
    let match_key = require_match_key(op, i)?;
    let match_value = require_match_value(op, i)?;
    let value = require_value(op, i)?;
    validate_depth(value, MAX_JSONB_DEPTH)?;
    let Some(updates) = value.as_object() else {
        return Err(format!(
            "changeset op #{i} (array_update): value must be an object, got: {}",
            value_type_name(value)
        ));
    };

    // No-op if the array is absent / not an array (cascade-robust).
    let Some(node) = navigate_existing_mut(doc, &segments) else {
        return Ok(());
    };
    let Some(items) = node.as_array_mut() else {
        return Ok(());
    };

    match scope {
        MatchScope::First => {
            if let Some(idx) = find_element_by_match(items, match_key, match_value) {
                merge_into_element(&mut items[idx], updates);
            }
        }
        MatchScope::All => {
            for elem in items.iter_mut() {
                if elem
                    .get(match_key)
                    .is_some_and(|v| values_equal(v, match_value))
                {
                    for (key, new) in updates {
                        let size = |value: &Value| MEMBER_SIZE + key.len() + heap_size(value);
                        allowance
                            .reserve(size(new))
                            .map_err(|e| format!("changeset op #{i} (array_update_all): {e}"))?;
                        let object = elem.as_object_mut().expect("has a key");
                        if let Some(old) = object.insert(key.clone(), new.clone()) {
                            allowance.release(size(&old));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Shallow-merge `updates` into `elem` if `elem` is an object (no-op otherwise).
fn merge_into_element(elem: &mut Value, updates: &Map<String, Value>) {
    if let Some(obj) = elem.as_object_mut() {
        for (k, v) in updates {
            obj.insert(k.clone(), v.clone());
        }
    }
}

/// The optional `sort_key` of an operation, and whether its `sort_order` is ascending.
fn sorting(op: &Map<String, Value>, i: usize) -> Result<(Option<&str>, bool), String> {
    let text = |name: &str| match op.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(other) => Err(format!(
            "changeset op #{i}: {name} must be a string, got: {}",
            value_type_name(other)
        )),
    };
    let is_ascending =
        is_ascending(text("sort_order")?).map_err(|e| format!("changeset op #{i}: {e}"))?;
    Ok((text("sort_key")?, is_ascending))
}

/// Insert `element` into `items`, in order if there is a `sort_key`, else at the end.
fn insert_element(
    items: &mut Vec<Value>,
    element: Value,
    (sort_key, is_ascending): (Option<&str>, bool),
) {
    let position = sort_key.map_or(items.len(), |key| {
        find_insertion_point(items, element.get(key), key, is_ascending)
    });
    items.insert(position, element);
}

fn apply_array_delete(doc: &mut Value, op: &Map<String, Value>, i: usize) -> Result<(), String> {
    let segments = require_path(op, i)?;
    let match_key = require_match_key(op, i)?;
    let match_value = require_match_value(op, i)?;

    let Some(node) = navigate_existing_mut(doc, &segments) else {
        return Ok(());
    };
    let Some(items) = node.as_array_mut() else {
        return Ok(());
    };
    if let Some(idx) = find_element_by_match(items, match_key, match_value) {
        items.remove(idx);
    }
    Ok(())
}

fn apply_array_insert(
    doc: &mut Value,
    op: &Map<String, Value>,
    i: usize,
    allowance: &mut Allowance,
) -> Result<(), String> {
    let segments = require_path(op, i)?;
    let value = require_value(op, i)?;
    validate_depth(value, MAX_JSONB_DEPTH)?;
    let element = value.clone();
    let sorting = sorting(op, i)?;

    // Create the array (and any intermediates) if absent.
    let node = navigate_create_mut(doc, &segments, i, allowance)?;
    if !node.is_array() {
        if node.is_null() {
            *node = Value::Array(Vec::new());
        } else {
            return Err(format!(
                "changeset op #{i} (array_insert): path points to {}, not an array",
                value_type_name(node)
            ));
        }
    }
    let items = node.as_array_mut().unwrap();
    insert_element(items, element, sorting);
    Ok(())
}

// ---- helpers ----------------------------------------------------------------------------

fn require_value(op: &Map<String, Value>, i: usize) -> Result<&Value, String> {
    op.get("value")
        .ok_or_else(|| format!("changeset op #{i} is missing required field \"value\""))
}

fn require_match_key(op: &Map<String, Value>, i: usize) -> Result<&str, String> {
    let key = op
        .get("match_key")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("changeset op #{i} is missing string \"match_key\""))?;
    validate_match_key(key).map_err(|e| format!("changeset op #{i}: {e}"))?;
    Ok(key)
}

fn require_match_value(op: &Map<String, Value>, i: usize) -> Result<&Value, String> {
    op.get("match_value")
        .ok_or_else(|| format!("changeset op #{i} is missing required field \"match_value\""))
}

/// The path of an operation that must have one. Without this, a misspelled field would
/// make the operation apply to the whole document.
fn require_path(op: &Map<String, Value>, i: usize) -> Result<Vec<PathSegment>, String> {
    if op.get("path").is_none_or(Value::is_null) {
        return Err(format!(
            "changeset op #{i} is missing required field \"path\""
        ));
    }
    resolve_path(op, i)
}

/// Resolve an op's `"path"` (string dot-notation or array of segments) to path segments.
/// Absent / empty path means "root" (empty segment list).
fn resolve_path(op: &Map<String, Value>, i: usize) -> Result<Vec<PathSegment>, String> {
    let segments = match op.get("path") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) if s.is_empty() => Vec::new(),
        Some(Value::String(s)) => parse_path(s).map_err(|e| format!("changeset op #{i}: {e}"))?,
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|seg| match seg {
                Value::String(k) => Ok(PathSegment::Key(k.clone())),
                Value::Number(n) => n
                    .as_u64()
                    .and_then(|u| usize::try_from(u).ok().map(PathSegment::Index))
                    .ok_or_else(|| {
                        format!("changeset op #{i}: array index must be a non-negative integer")
                    }),
                other => Err(format!(
                    "changeset op #{i}: path segment must be a string or integer, got: {}",
                    value_type_name(other)
                )),
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(other) => {
            return Err(format!(
                "changeset op #{i}: path must be a string or array, got: {}",
                value_type_name(other)
            ))
        }
    };
    validate_path_length(segments.len()).map_err(|e| format!("changeset op #{i}: {e}"))?;
    Ok(segments)
}

/// [`create_path`] for operation number `i`.
fn navigate_create_mut<'a>(
    doc: &'a mut Value,
    segments: &[PathSegment],
    i: usize,
    allowance: &mut Allowance,
) -> Result<&'a mut Value, String> {
    create_path(doc, segments, allowance).map_err(|e| format!("changeset op #{i}: {e}"))
}

/// Navigate to an EXISTING node at `segments` without creating anything.
/// Returns `None` if any segment is missing or type-mismatched.
fn navigate_existing_mut<'a>(
    mut current: &'a mut Value,
    segments: &[PathSegment],
) -> Option<&'a mut Value> {
    for segment in segments {
        current = match segment {
            PathSegment::Key(key) => current.as_object_mut()?.get_mut(key)?,
            PathSegment::Index(idx) => current.as_array_mut()?.get_mut(*idx)?,
        };
    }
    Some(current)
}

// ---- SQL entry point --------------------------------------------------------------------

#[cfg(test)]
mod unit_tests {
    use super::*;
    use serde_json::json;

    #[allow(clippy::needless_pass_by_value, reason = "reads well with json!")]
    fn run(doc: Value, ops: Value) -> Value {
        try_run(doc, &ops).unwrap()
    }

    fn try_run(mut doc: Value, ops: &Value) -> Result<Value, String> {
        apply_changeset(&mut doc, ops.as_array().unwrap())?;
        Ok(doc)
    }

    #[test]
    fn test_set_nested_creates_intermediates() {
        let out = run(json!({}), json!([{"op":"set","path":"a.b.c","value":1}]));
        assert_eq!(out, json!({"a":{"b":{"c":1}}}));
    }

    #[test]
    fn test_merge_at_path() {
        let out = run(
            json!({"author":{"name":"Old","city":"NYC"}}),
            json!([{"op":"merge","path":["author"],"value":{"name":"New"}}]),
        );
        assert_eq!(out, json!({"author":{"name":"New","city":"NYC"}}));
    }

    #[test]
    fn test_array_update_uuid_key() {
        // UUID (string) match values must work — jsonb_array_update_where_batch cannot do this.
        let out = run(
            json!({"posts":[{"id":"aaa","t":"x"},{"id":"bbb","t":"y"}]}),
            json!([{"op":"array_update","path":"posts","match_key":"id",
                    "match_value":"bbb","value":{"t":"z"}}]),
        );
        assert_eq!(
            out,
            json!({"posts":[{"id":"aaa","t":"x"},{"id":"bbb","t":"z"}]})
        );
    }

    #[test]
    fn test_array_delete_int_key() {
        let out = run(
            json!({"posts":[{"id":1},{"id":2},{"id":3}]}),
            json!([{"op":"array_delete","path":"posts","match_key":"id","match_value":2}]),
        );
        assert_eq!(out, json!({"posts":[{"id":1},{"id":3}]}));
    }

    #[test]
    fn test_array_insert_sorted_desc() {
        let out = run(
            json!({"posts":[{"id":9,"c":9},{"id":5,"c":5}]}),
            json!([{"op":"array_insert","path":"posts","value":{"id":7,"c":7},
                    "sort_key":"c","sort_order":"DESC"}]),
        );
        assert_eq!(
            out,
            json!({"posts":[{"id":9,"c":9},{"id":7,"c":7},{"id":5,"c":5}]})
        );
    }

    /// PostgreSQL guarantees 512 kB beyond the point where it checks the stack, and
    /// nothing here can check it. An overflow aborts the test run.
    #[test]
    fn the_deepest_changeset_fits_the_stack_reserve() {
        let nested = |levels| (0..levels).fold(json!(1), |inner, _| json!({ "a": inner }));
        let mut path = vec!["b"];
        path.extend(["a"; crate::depth::MAX_PATH_SEGMENTS - 2]);
        // Frames are several times larger without optimization.
        let reserve = if cfg!(debug_assertions) { 512 } else { 128 };
        std::thread::Builder::new()
            .stack_size(reserve * 1024)
            .spawn(move || {
                let deepest = nested(crate::depth::MAX_JSONB_DEPTH);
                let member = nested(crate::depth::MAX_JSONB_DEPTH - 1);
                let ops = json!([
                    {"op":"deep_merge","path":[],"value":deepest},
                    {"op":"set","path":path,"value":deepest},
                    {"op":"array_insert","path":["p"],"value":{"v":member}},
                    {"op":"array_update_all","path":["p"],"match_key":"v","match_value":member,"value":{"w":1}},
                ]);
                drop(run(nested(crate::depth::MAX_JSONB_DEPTH), ops));
            })
            .expect("thread starts")
            .join()
            .expect("no panic");
    }

    /// A misspelled field must not make the operation apply to the whole document.
    #[test]
    fn a_missing_path_is_refused() {
        for path in [json!({}), json!({ "path": null }), json!({ "pth": "a" })] {
            for op in [
                "set",
                "remove",
                "increment",
                "array_update",
                "array_update_all",
                "array_replace",
                "array_upsert",
                "array_delete",
                "array_insert",
            ] {
                let mut op = json!({"op":op,"value":{},"by":1,"match_key":"k","match_value":1});
                op.as_object_mut()
                    .unwrap()
                    .extend(path.as_object().unwrap().clone());
                assert_eq!(
                    try_run(json!({"keep":1}), &json!([op])),
                    Err("changeset op #0 is missing required field \"path\"".into())
                );
            }
        }
    }

    #[test]
    fn wrong_sort_arguments_are_refused() {
        for (sort, message) in [
            (
                json!({"sort_key":"n","sort_order":"down"}),
                "sort_order must be 'ASC' or 'DESC', got: 'down'",
            ),
            (
                json!({"sort_key":"n","sort_order":1}),
                "sort_order must be a string, got: number",
            ),
            (
                json!({"sort_key":["n"]}),
                "sort_key must be a string, got: array",
            ),
        ] {
            for op in ["array_insert", "array_upsert"] {
                let mut op =
                    json!({"op":op,"path":"p","value":{"n":1},"match_key":"n","match_value":1});
                op.as_object_mut()
                    .unwrap()
                    .extend(sort.as_object().unwrap().clone());
                let error = try_run(json!({"p":[{"n":1}]}), &json!([op])).unwrap_err();
                assert_eq!(error, format!("changeset op #0: {message}"));
            }
        }
    }

    #[test]
    fn null_sort_arguments_count_as_absent() {
        let out = run(
            json!({"p":[{"n":2}]}),
            json!([{"op":"array_insert","path":"p","value":{"n":1},"sort_key":null,"sort_order":null},
                   {"op":"array_insert","path":"p","value":{"n":0},"sort_key":"n","sort_order":null}]),
        );
        assert_eq!(out, json!({"p":[{"n":0},{"n":2},{"n":1}]}));
    }

    #[test]
    fn test_mixed_changeset_applied_in_order() {
        let out = run(
            json!({"posts":[{"id":1,"t":"a"},{"id":2,"t":"b"}],"author":{"name":"Old"}}),
            json!([
                {"op":"array_update","path":"posts","match_key":"id","match_value":1,"value":{"t":"A"}},
                {"op":"array_delete","path":"posts","match_key":"id","match_value":2},
                {"op":"merge","path":["author"],"value":{"name":"New"}},
                {"op":"array_insert","path":"posts","value":{"id":3,"t":"c"}}
            ]),
        );
        assert_eq!(
            out,
            json!({"posts":[{"id":1,"t":"A"},{"id":3,"t":"c"}],"author":{"name":"New"}})
        );
    }

    #[test]
    fn test_array_update_missing_path_is_noop() {
        let out = run(
            json!({"other":1}),
            json!([{"op":"array_update","path":"posts","match_key":"id","match_value":1,"value":{"t":"x"}}]),
        );
        assert_eq!(out, json!({"other":1}));
    }

    #[test]
    fn test_remove_key_and_index() {
        let out = run(
            json!({"a":{"b":1,"c":2},"arr":[10,20,30]}),
            json!([{"op":"remove","path":"a.b"},{"op":"remove","path":"arr[1]"}]),
        );
        assert_eq!(out, json!({"a":{"c":2},"arr":[10,30]}));
    }

    #[test]
    fn test_remove_missing_path_is_noop() {
        let out = run(json!({"a":1}), json!([{"op":"remove","path":"x.y.z"}]));
        assert_eq!(out, json!({"a":1}));
    }

    #[test]
    fn test_deep_merge_recurses() {
        let out = run(
            json!({"author":{"name":"A","stats":{"posts":10,"likes":5}}}),
            json!([{"op":"deep_merge","path":["author"],"value":{"stats":{"posts":11}}}]),
        );
        // shallow merge would drop "likes"; deep merge keeps it
        assert_eq!(
            out,
            json!({"author":{"name":"A","stats":{"posts":11,"likes":5}}})
        );
    }

    #[test]
    fn test_increment_creates_and_adds() {
        let out = run(
            json!({"stats":{"n":41}}),
            json!([
                {"op":"increment","path":"stats.n","by":1},
                {"op":"increment","path":"stats.fresh","by":5}
            ]),
        );
        assert_eq!(out, json!({"stats":{"n":42,"fresh":5}}));
    }

    #[test]
    fn test_increment_is_exact_beyond_i64() {
        let out = run(
            json!({"n": i64::MAX}),
            json!([{"op":"increment","path":"n","by":1}]),
        );
        assert_eq!(out["n"].to_string(), "9223372036854775808");
    }

    #[test]
    fn test_array_upsert_update_branch() {
        let out = run(
            json!({"posts":[{"id":"u1","t":"old"}]}),
            json!([{"op":"array_upsert","path":"posts","match_key":"id",
                    "match_value":"u1","value":{"id":"u1","t":"new"}}]),
        );
        assert_eq!(out, json!({"posts":[{"id":"u1","t":"new"}]}));
    }

    #[test]
    fn test_array_upsert_insert_branch_creates_array() {
        let out = run(
            json!({}),
            json!([{"op":"array_upsert","path":"posts","match_key":"id",
                    "match_value":"u2","value":{"id":"u2","t":"fresh"}}]),
        );
        assert_eq!(out, json!({"posts":[{"id":"u2","t":"fresh"}]}));
    }

    #[test]
    fn test_array_replace_whole_element() {
        let out = run(
            json!({"posts":[{"id":1,"a":1,"b":2}]}),
            json!([{"op":"array_replace","path":"posts","match_key":"id",
                    "match_value":1,"value":{"id":1,"c":3}}]),
        );
        // replace drops a and b, unlike array_update which would keep them
        assert_eq!(out, json!({"posts":[{"id":1,"c":3}]}));
    }

    #[test]
    fn test_array_update_all_matches() {
        let out = run(
            json!({"posts":[{"id":1,"s":"draft"},{"id":2,"s":"draft"},{"id":3,"s":"live"}]}),
            json!([{"op":"array_update_all","path":"posts","match_key":"s",
                    "match_value":"draft","value":{"reviewed":true}}]),
        );
        assert_eq!(
            out,
            json!({"posts":[
                {"id":1,"s":"draft","reviewed":true},
                {"id":2,"s":"draft","reviewed":true},
                {"id":3,"s":"live"}
            ]})
        );
    }

    #[test]
    fn test_unknown_op_errors() {
        let mut doc = json!({});
        let err = apply_changeset(&mut doc, json!([{"op":"frobnicate"}]).as_array().unwrap())
            .unwrap_err();
        assert!(err.contains("unknown op type"));
    }

    #[test]
    fn test_too_many_path_segments_rejected() {
        let long = vec![Value::String("k".into()); crate::depth::MAX_PATH_SEGMENTS + 1];
        let mut doc = json!({});
        let err = apply_changeset(
            &mut doc,
            json!([{"op":"set","path":long,"value":1}])
                .as_array()
                .unwrap(),
        )
        .unwrap_err();
        assert!(err.contains("more than 200 segments"), "{err}");
    }
}

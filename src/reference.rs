//! The exported functions, implemented a second time on `serde_json::Value`.
//!
//! They exist only in test builds, as `<name>_reference`. Being safe, simple and
//! independent of the binary code, they are what that code is compared with; they
//! are slower, and refuse documents nested deeper than `serde_json` parses.
//! `jsonb_apply_changeset_reference` is the exception: it runs the same operations
//! as the function that ships and checks only the conversions around them.
#![allow(
    clippy::needless_pass_by_value,
    reason = "pg_extern takes owned arguments"
)]

use pgrx::prelude::*;
use pgrx::JsonB;
use serde_json::Value;

use crate::changeset::{apply_changeset, MAX_CHANGESET_OPS};
use crate::depth::{validate_array_index, MAX_JSONB_ARRAY_SIZE};
use crate::number::values_equal;
use crate::path::{parse_path, set_path, PathSegment};
use crate::value::{
    deep_merge_recursive, find_element_by_match, find_insertion_point, is_ascending,
    validate_match_key, value_type_name,
};

/// Whether `value` can match an element's key: an object or array never does.
const fn is_scalar(value: &Value) -> bool {
    !matches!(value, Value::Array(_) | Value::Object(_))
}

/// `find_element_by_match` as the functions other than `jsonb_apply_changeset`
/// have it: only a scalar matches.
fn find_element_by_scalar(array: &[Value], match_key: &str, match_value: &Value) -> Option<usize> {
    is_scalar(match_value)
        .then(|| find_element_by_match(array, match_key, match_value))
        .flatten()
}

/// Reference for `jsonb_array_update_where`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_array_update_where_reference"
)]
fn jsonb_array_update_where_reference(
    target: JsonB,
    array_path: &str,
    match_key: &str,
    match_value: JsonB,
    updates: JsonB,
) -> JsonB {
    // No Option unwrapping needed - strict guarantees non-NULL
    let mut target_value: Value = target.0;

    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));

    // Navigate to array location (single level for now)
    let Some(array) = target_value.get_mut(array_path) else {
        error!("Path '{}' does not exist in document", array_path);
    };

    // Validate it's an array
    let Some(array_items) = array.as_array_mut() else {
        error!(
            "Path '{}' does not point to an array, found: {}",
            array_path,
            value_type_name(array)
        );
    };

    // Extract match value as serde_json::Value
    let match_val = match_value.0;

    // Security: Validate depth limits to prevent DoS attacks
    crate::validate_depth(&updates.0, crate::MAX_JSONB_DEPTH).unwrap_or_else(|e| error!("{}", e));

    // Validate updates is an object
    let Some(updates_obj) = updates.0.as_object() else {
        error!(
            "updates argument must be a JSONB object, got: {}",
            value_type_name(&updates.0)
        );
    };

    // Find matching element using optimized search
    let match_idx = find_element_by_scalar(array_items, match_key, &match_val);

    // Apply update if match found
    if let Some(idx) = match_idx {
        if let Some(elem_obj) = array_items[idx].as_object_mut() {
            for (key, value) in updates_obj {
                elem_obj.insert(key.clone(), value.clone());
            }
        }
    }

    JsonB(target_value)
}

/// Reference for `jsonb_array_update_where_batch`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_array_update_where_batch_reference"
)]
fn jsonb_array_update_where_batch_reference(
    target: JsonB,
    array_path: &str,
    match_key: &str,
    updates_array: JsonB,
) -> JsonB {
    let mut target_value: Value = target.0;

    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));

    let Some(array) = target_value.get_mut(array_path) else {
        error!("Path '{}' does not exist in document", array_path)
    };

    let Some(array_items) = array.as_array_mut() else {
        error!("Path '{}' does not point to an array", array_path)
    };

    let Some(updates_list) = updates_array.0.as_array() else {
        error!("updates_array must be a JSONB array")
    };

    let specs: Vec<_> = updates_list
        .iter()
        .filter_map(|spec| Some((spec.get("match_value")?, spec.get("updates")?.as_object()?)))
        .filter(|(match_value, _)| is_scalar(match_value))
        .collect();

    // Every matching element takes the first spec for its key.
    for element in array_items.iter_mut() {
        let Some(id) = element.get(match_key) else {
            continue;
        };
        let spec = specs.iter().find(|(wanted, _)| values_equal(id, wanted));
        if let (Some((_, updates)), Some(object)) = (spec, element.as_object_mut()) {
            for (key, value) in *updates {
                object.insert(key.clone(), value.clone());
            }
        }
    }

    JsonB(target_value)
}

/// Reference for `jsonb_array_update_multi_row`.
#[allow(
    clippy::needless_collect,
    reason = "the iterator outlives the arguments, so the rows are computed first"
)]
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_array_update_multi_row_reference"
)]
fn jsonb_array_update_multi_row_reference(
    targets: pgrx::Array<JsonB>,
    array_path: &str,
    match_key: &str,
    match_value: JsonB,
    updates: JsonB,
) -> TableIterator<'static, (name!(result, JsonB),)> {
    let match_val = match_value.0;

    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));

    let Some(updates_obj) = updates.0.as_object() else {
        error!(
            "updates argument must be a JSONB object, got: {}",
            value_type_name(&updates.0)
        )
    };
    let updates_obj = updates_obj.clone();

    // Convert &str to owned String to satisfy 'static lifetime
    let array_path_owned = array_path.to_string();
    let match_key_owned = match_key.to_string();

    // Collect all targets into a Vec to own the data
    let targets_vec: Vec<JsonB> = targets.iter().flatten().collect();

    // Create iterator that will be returned as SETOF
    TableIterator::new(targets_vec.into_iter().map(move |target| {
        // Call single-row update for each document
        let result = jsonb_array_update_where_reference(
            target,
            &array_path_owned,
            &match_key_owned,
            JsonB(match_val.clone()),
            JsonB(Value::Object(updates_obj.clone())),
        );
        (result,)
    }))
}

/// Reference for `jsonb_array_delete_where`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_array_delete_where_reference"
)]
#[must_use]
fn jsonb_array_delete_where_reference(
    target: JsonB,
    array_path: &str,
    match_key: &str,
    match_value: JsonB,
) -> JsonB {
    let mut target_value: Value = target.0;

    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));

    if !target_value.is_object() {
        error!(
            "target argument must be a JSONB object, got: {}",
            value_type_name(&target_value)
        );
    }

    // Navigate to array location
    let Some(array) = target_value.get_mut(array_path) else {
        return JsonB(target_value);
    }; // Array doesn't exist, return unchanged

    // Validate it's an array
    let Some(array_items) = array.as_array_mut() else {
        return JsonB(target_value);
    }; // Not an array, return unchanged

    let match_val = match_value.0;

    // Find and remove matching element using optimized search
    if let Some(idx) = find_element_by_scalar(array_items, match_key, &match_val) {
        array_items.remove(idx);
    }

    JsonB(target_value)
}

/// Reference for `jsonb_array_insert_where`.
#[pg_extern(immutable, parallel_safe, name = "jsonb_array_insert_where_reference")]
fn jsonb_array_insert_where_reference(
    target: JsonB,
    array_path: &str,
    new_element: JsonB,
    sort_key: Option<&str>,
    sort_order: Option<&str>,
) -> JsonB {
    let mut target_value: Value = target.0;
    let new_elem = new_element.0;

    let is_ascending = is_ascending(sort_order).unwrap_or_else(|e| error!("{}", e));

    // Get or create array at path
    let Some(target_obj) = target_value.as_object_mut() else {
        error!(
            "target argument must be a JSONB object, got: {}",
            value_type_name(&target_value)
        );
    };

    let array = target_obj
        .entry(array_path.to_string())
        .or_insert_with(|| Value::Array(vec![]));

    let Some(array_items) = array.as_array_mut() else {
        error!(
            "path '{}' must point to an array or not exist, got: {}",
            array_path,
            value_type_name(array)
        );
    };

    if let Some(key) = sort_key {
        // Find insertion point to maintain sort order
        let new_sort_val = new_elem.get(key);
        let insert_pos = find_insertion_point(array_items, new_sort_val, key, is_ascending);
        array_items.insert(insert_pos, new_elem);
    } else {
        // No sort - append to end
        array_items.push(new_elem);
    }

    JsonB(target_value)
}

/// Reference for `jsonb_merge_shallow`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_merge_shallow_reference"
)]
fn jsonb_merge_shallow_reference(target: Option<JsonB>, source: Option<JsonB>) -> Option<JsonB> {
    // Handle NULL inputs - marked with `strict` so PostgreSQL handles this,
    // but we keep explicit handling for clarity
    let target = target?;
    let source = source?;

    // Extract inner serde_json::Value from pgrx JsonB wrapper
    let target_value = target.0;
    let source_value = source.0;

    // Security: Validate depth limits to prevent DoS attacks
    crate::validate_depth(&source_value, crate::MAX_JSONB_DEPTH)
        .unwrap_or_else(|e| error!("{}", e));

    // Validate that both are JSON objects (not arrays or scalars)
    let Some(target_obj) = target_value.as_object() else {
        error!(
            "target argument must be a JSONB object, got: {}",
            value_type_name(&target_value)
        );
    };

    let Some(source_obj) = source_value.as_object() else {
        error!(
            "source argument must be a JSONB object, got: {}",
            value_type_name(&source_value)
        );
    };

    // Perform shallow merge: clone target, then merge source keys
    let mut merged = target_obj.clone();

    for (key, value) in source_obj {
        merged.insert(key.clone(), value.clone());
    }

    // Wrap result in pgrx JsonB and return
    Some(JsonB(Value::Object(merged)))
}

/// Reference for `jsonb_merge_at_path`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_merge_at_path_reference"
)]
fn jsonb_merge_at_path_reference(target: JsonB, source: JsonB, path: pgrx::Array<&str>) -> JsonB {
    // No Option unwrapping needed - strict guarantees non-NULL
    let mut target_value: Value = target.0;

    // Validate source is an object
    let Some(source_obj) = source.0.as_object() else {
        error!(
            "source argument must be a JSONB object, got: {}",
            value_type_name(&source.0)
        );
    };

    // Collect path into owned Vec<String> to avoid lifetime issues
    let path_vec: Vec<String> = path
        .iter()
        .map(|key| {
            key.unwrap_or_else(|| error!("path element is null"))
                .to_string()
        })
        .collect();

    // If path is empty, merge at root
    if path_vec.is_empty() {
        let Some(target_obj) = target_value.as_object_mut() else {
            error!(
                "target argument must be a JSONB object when path is empty, got: {}",
                value_type_name(&target_value)
            );
        };

        // Shallow merge at root
        for (key, value) in source_obj {
            target_obj.insert(key.clone(), value.clone());
        }

        return JsonB(target_value);
    }

    // Navigate to parent of target path
    let mut current = &mut target_value;
    for (i, key) in path_vec.iter().enumerate() {
        let is_last = i == path_vec.len() - 1;

        if is_last {
            // At target location - merge here
            let Some(parent_obj) = current.as_object_mut() else {
                error!(
                    "Path navigation failed: expected object at {:?}, got: {}",
                    &path_vec[..i],
                    value_type_name(current)
                );
            };

            // Get existing value at key (or create empty object)
            let target_at_path = parent_obj
                .entry(key.clone())
                .or_insert_with(|| Value::Object(serde_json::Map::default()));

            // Merge source into target at path
            let Some(merge_target) = target_at_path.as_object_mut() else {
                error!(
                    "Cannot merge into non-object at path {:?}, found: {}",
                    path_vec,
                    value_type_name(target_at_path)
                );
            };

            for (key, value) in source_obj {
                merge_target.insert(key.clone(), value.clone());
            }
        } else {
            // Navigate deeper
            let current_type = value_type_name(current);
            let Some(obj) = current.as_object_mut() else {
                error!(
                    "Path navigation failed at {:?}, expected object, got: {}",
                    &path_vec[..=i],
                    current_type
                );
            };

            current = obj
                .entry(key.clone())
                .or_insert_with(|| Value::Object(serde_json::Map::default()));
        }
    }

    JsonB(target_value)
}

/// Reference for `jsonb_smart_patch_scalar`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_smart_patch_scalar_reference"
)]
#[must_use]
fn jsonb_smart_patch_scalar_reference(target: JsonB, source: JsonB) -> JsonB {
    jsonb_merge_shallow_reference(Some(target), Some(source))
        .expect("jsonb_merge_shallow should not return NULL with valid inputs")
}

/// Reference for `jsonb_smart_patch_nested`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_smart_patch_nested_reference"
)]
#[must_use]
fn jsonb_smart_patch_nested_reference(
    target: JsonB,
    source: JsonB,
    path: pgrx::Array<&str>,
) -> JsonB {
    jsonb_merge_at_path_reference(target, source, path)
}

/// Reference for `jsonb_smart_patch_array`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_smart_patch_array_reference"
)]
fn jsonb_smart_patch_array_reference(
    target: JsonB,
    source: JsonB,
    array_path: &str,
    match_key: &str,
    match_value: JsonB,
) -> JsonB {
    let mut target_value: Value = target.0;

    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));

    // Navigate to array location (single level for now)
    let Some(array) = target_value.get_mut(array_path) else {
        error!("Path '{}' does not exist in document", array_path);
    };

    // Validate it's an array
    let Some(array_items) = array.as_array_mut() else {
        error!(
            "Path '{}' does not point to an array, found: {}",
            array_path,
            value_type_name(array)
        );
    };

    // Extract match value as serde_json::Value
    let match_val = match_value.0;

    // Validate updates is an object
    let Some(updates_obj) = source.0.as_object() else {
        error!(
            "source argument must be a JSONB object, got: {}",
            value_type_name(&source.0)
        );
    };

    // Find matching element using optimized search
    let match_idx = find_element_by_scalar(array_items, match_key, &match_val);

    // Apply update if match found
    if let Some(idx) = match_idx {
        if let Some(elem_obj) = array_items[idx].as_object_mut() {
            for (key, value) in updates_obj {
                elem_obj.insert(key.clone(), value.clone());
            }
        }
    }

    JsonB(target_value)
}

/// Reference for `jsonb_deep_merge`.
#[pg_extern(immutable, parallel_safe, strict, name = "jsonb_deep_merge_reference")]
#[must_use]
fn jsonb_deep_merge_reference(target: JsonB, source: JsonB) -> JsonB {
    let target_val = target.0;
    let source_val = source.0;

    // Security: Validate depth limits to prevent DoS attacks
    crate::validate_depth(&source_val, crate::MAX_JSONB_DEPTH).unwrap_or_else(|e| error!("{}", e));

    JsonB(deep_merge_recursive(target_val, source_val))
}

/// Reference for `jsonb_extract_id`.
#[pg_extern(immutable, parallel_safe, name = "jsonb_extract_id_reference")]
fn jsonb_extract_id_reference(data: JsonB, key: default!(&str, "'id'")) -> Option<String> {
    let obj = data.0.as_object()?;
    let id_value = obj.get(key)?;

    match id_value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Reference for `jsonb_array_contains_id`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_array_contains_id_reference"
)]
fn jsonb_array_contains_id_reference(
    data: JsonB,
    array_path: &str,
    id_key: &str,
    id_value: JsonB,
) -> bool {
    validate_match_key(id_key).unwrap_or_else(|e| error!("{}", e));

    let Some(obj) = data.0.as_object() else {
        return false;
    };

    let Some(array) = obj.get(array_path).and_then(|v| v.as_array()) else {
        return false;
    };

    // Use optimized search helper
    find_element_by_scalar(array, id_key, &id_value.0).is_some()
}

/// Reference for `jsonb_delta_array_update_where_path`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_delta_array_update_where_path_reference"
)]
fn jsonb_delta_array_update_where_path_reference(
    target: JsonB,
    array_key: &str,
    match_key: &str,
    match_value: JsonB,
    update_path: &str,
    update_value: JsonB,
) -> JsonB {
    let mut target_value: Value = target.0;

    validate_match_key(match_key).unwrap_or_else(|e| error!("{}", e));

    // Parse the update path
    let update_segments = parse_path(update_path)
        .unwrap_or_else(|e| error!("Invalid update path '{}': {}", update_path, e));
    if matches!(update_segments[0], PathSegment::Index(_)) {
        error!(
            "Invalid update path '{}': it must start with a key",
            update_path
        );
    }

    // Navigate to array location (single level for now)
    let Some(array) = target_value.get_mut(array_key) else {
        error!("Array path '{}' does not exist in document", array_key);
    };

    let Some(array_items) = array.as_array_mut() else {
        error!(
            "Path '{}' does not point to an array, found: {}",
            array_key,
            value_type_name(array)
        );
    };

    // Extract match value
    let match_val = match_value.0;

    // Security: Validate depth limits
    crate::validate_depth(&update_value.0, crate::MAX_JSONB_DEPTH)
        .unwrap_or_else(|e| error!("{}", e));

    // Find matching element
    let match_idx = find_element_by_scalar(array_items, match_key, &match_val);

    // Apply update if match found
    if let Some(idx) = match_idx {
        // Navigate to the field within the element using the parsed path
        let mut current = &mut array_items[idx];
        for segment in &update_segments[..update_segments.len() - 1] {
            match segment {
                PathSegment::Key(key) => {
                    if !current.is_object() {
                        *current = Value::Object(serde_json::Map::new());
                    }
                    let obj = current.as_object_mut().unwrap();
                    current = obj
                        .entry(key.clone())
                        .or_insert(Value::Object(serde_json::Map::new()));
                }
                PathSegment::Index(idx) => {
                    validate_array_index(*idx, MAX_JSONB_ARRAY_SIZE)
                        .unwrap_or_else(|e| error!("{}", e));
                    if !current.is_array() {
                        *current = Value::Array(Vec::new());
                    }
                    let arr = current.as_array_mut().unwrap();
                    while arr.len() <= *idx {
                        arr.push(Value::Null);
                    }
                    current = &mut arr[*idx];
                }
            }
        }

        // Set the final value
        match update_segments.last().unwrap() {
            PathSegment::Key(final_key) => {
                if !current.is_object() {
                    *current = Value::Object(serde_json::Map::new());
                }
                let obj = current.as_object_mut().unwrap();
                obj.insert(final_key.clone(), update_value.0);
            }
            PathSegment::Index(idx) => {
                validate_array_index(*idx, MAX_JSONB_ARRAY_SIZE)
                    .unwrap_or_else(|e| error!("{}", e));
                if !current.is_array() {
                    *current = Value::Array(Vec::new());
                }
                let arr = current.as_array_mut().unwrap();
                while arr.len() <= *idx {
                    arr.push(Value::Null);
                }
                arr[*idx] = update_value.0;
            }
        }
    }

    JsonB(target_value)
}

/// Reference for `jsonb_delta_set_path`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_delta_set_path_reference"
)]
fn jsonb_delta_set_path_reference(target: JsonB, path: &str, value: JsonB) -> JsonB {
    let mut target_value: Value = target.0;

    // Parse the path
    let segments = parse_path(path).unwrap_or_else(|e| error!("Invalid path '{}': {}", path, e));

    // Security: Validate depth limits
    crate::validate_depth(&value.0, crate::MAX_JSONB_DEPTH).unwrap_or_else(|e| error!("{}", e));

    // Use the path module's set_path function
    set_path(&mut target_value, &segments, value.0)
        .unwrap_or_else(|e| error!("Failed to set path '{}': {}", path, e));

    JsonB(target_value)
}

/// Reference for `jsonb_apply_changeset`.
#[pg_extern(
    immutable,
    parallel_safe,
    strict,
    name = "jsonb_apply_changeset_reference"
)]
fn jsonb_apply_changeset_reference(doc: JsonB, ops: JsonB) -> JsonB {
    let mut root: Value = doc.0;

    let Some(ops_arr) = ops.0.as_array() else {
        error!(
            "ops argument must be a JSONB array, got: {}",
            value_type_name(&ops.0)
        );
    };
    if ops_arr.len() > MAX_CHANGESET_OPS {
        error!(
            "changeset has {} ops, exceeds maximum {}",
            ops_arr.len(),
            MAX_CHANGESET_OPS
        );
    }

    apply_changeset(&mut root, ops_arr).unwrap_or_else(|e| error!("{}", e));

    JsonB(root)
}

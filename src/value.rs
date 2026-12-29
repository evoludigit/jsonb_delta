//! Finding, ordering and merging JSON values.
//!
//! Like `changeset`, `depth`, `number` and `path`, this module does not depend on
//! `PostgreSQL`: the fuzz targets in `fuzz/` compile these files without a server.

use crate::depth::excerpt;
use serde_json::Value;

use crate::number::{compare_numbers, values_equal};

/// Helper function to get human-readable type name for error messages
pub const fn value_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Validate that `match_key` is non-empty.
///
/// # Errors
/// Returns `Err` if `key` is an empty string.
pub fn validate_match_key(key: &str) -> Result<(), String> {
    if key.is_empty() {
        Err("match_key must not be empty".into())
    } else {
        Ok(())
    }
}

/// Find the first element whose `match_key` equals `match_value`, comparing
/// numbers by value as `jsonb` equality does.
#[inline]
pub fn find_element_by_match(
    array: &[Value],
    match_key: &str,
    match_value: &Value,
) -> Option<usize> {
    array.iter().position(|elem| {
        elem.get(match_key)
            .is_some_and(|v| values_equal(v, match_value))
    })
}

/// Whether a `sort_order` argument means ascending, which is the default.
///
/// # Errors
/// Returns an error if it is neither `ASC` nor `DESC`, in any case.
pub fn is_ascending(sort_order: Option<&str>) -> Result<bool, String> {
    match sort_order {
        None => Ok(true),
        Some(order) if order.eq_ignore_ascii_case("ASC") => Ok(true),
        Some(order) if order.eq_ignore_ascii_case("DESC") => Ok(false),
        Some(order) => Err(format!(
            "sort_order must be 'ASC' or 'DESC', got: '{}'",
            excerpt(order)
        )),
    }
}

/// Find the insertion index to maintain sort order in a sorted array.
///
/// Uses binary search (`partition_point`) for O(log n) performance.
///
/// # Precondition
/// The array must already be sorted by `sort_key` in the given direction.
/// Calling this on an unsorted array returns an arbitrary but consistent index —
/// no worse than the previous linear implementation on unsorted data.
///
/// # Returns
/// Index at which `new_val` should be inserted so the array remains sorted.
#[inline]
#[must_use]
pub fn find_insertion_point(
    array: &[Value],
    new_val: Option<&Value>,
    sort_key: &str,
    is_ascending: bool,
) -> usize {
    let Some(new_val) = new_val else {
        return array.len(); // No sort value → append
    };

    // partition_point returns the first index where the predicate is false.
    // For ASC: predicate is true while elem_val < new_val (keep scanning).
    // For DESC: predicate is true while elem_val > new_val (keep scanning).
    array.partition_point(|elem| {
        let Some(elem_val) = elem.get(sort_key) else {
            return true; // Elements without the sort key sort before keyed elements
        };
        let ord = compare_values(elem_val, new_val);
        if is_ascending {
            ord == std::cmp::Ordering::Less
        } else {
            ord == std::cmp::Ordering::Greater
        }
    })
}

/// Compare two JSON values for ordering
#[inline]
#[must_use]
pub fn compare_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    match (a, b) {
        (Value::Number(a_num), Value::Number(b_num)) => compare_numbers(a_num, b_num),
        // Strings (includes timestamps)
        (Value::String(a_str), Value::String(b_str)) => a_str.cmp(b_str),
        // Booleans
        (Value::Bool(a_bool), Value::Bool(b_bool)) => a_bool.cmp(b_bool),
        // Mixed types - define a consistent ordering
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        (Value::Bool(_), _) => Ordering::Less,
        (_, Value::Bool(_)) => Ordering::Greater,
        (Value::Number(_), _) => Ordering::Less,
        (_, Value::Number(_)) => Ordering::Greater,
        (Value::String(_), _) => Ordering::Less,
        (_, Value::String(_)) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

/// Recursively merge two JSON values
///
/// If both are objects, recursively merge their keys.
/// Otherwise, source value replaces target value.
#[must_use]
pub fn deep_merge_recursive(target: Value, source: Value) -> Value {
    match (target, source) {
        (Value::Object(mut target_obj), Value::Object(source_obj)) => {
            use serde_json::map::Entry;
            for (key, source_value) in source_obj {
                match target_obj.entry(key) {
                    Entry::Occupied(mut e) => {
                        let target_value = e.get_mut();
                        if target_value.is_object() && source_value.is_object() {
                            // Recursively merge, taking ownership to avoid clone
                            *target_value =
                                deep_merge_recursive(std::mem::take(target_value), source_value);
                        } else {
                            // Replace with source
                            *target_value = source_value;
                        }
                    }
                    Entry::Vacant(e) => {
                        e.insert(source_value);
                    }
                }
            }
            Value::Object(target_obj)
        }
        // If not both objects, source wins (replaces target)
        (_, source) => source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_match_key_empty() {
        let err = validate_match_key("").unwrap_err();
        assert!(err.contains("empty"), "error should mention 'empty'");
    }

    #[test]
    fn test_validate_match_key_valid() {
        assert!(validate_match_key("id").is_ok());
        assert!(validate_match_key("user_id").is_ok());
    }

    #[test]
    fn test_binary_search_insertion_correctness() {
        use serde_json::json;

        // 5-element sorted array
        let arr: Vec<Value> = vec![
            json!({"id": 1}),
            json!({"id": 3}),
            json!({"id": 5}),
            json!({"id": 7}),
            json!({"id": 9}),
        ];

        // Insert 4 → should go between index 1 (id=3) and index 2 (id=5)
        let pos = find_insertion_point(&arr, Some(&json!(4)), "id", true);
        assert_eq!(pos, 2, "4 should insert at index 2");

        // Insert 0 → should go at the front
        let pos = find_insertion_point(&arr, Some(&json!(0)), "id", true);
        assert_eq!(pos, 0, "0 should insert at index 0");

        // Insert 10 → should go at the end
        let pos = find_insertion_point(&arr, Some(&json!(10)), "id", true);
        assert_eq!(pos, 5, "10 should insert at end");

        // DESC: insert 4 → array [9,7,5,3,1], 4 should go between 5 (idx 2) and 3 (idx 3)
        let arr_desc: Vec<Value> = vec![
            json!({"id": 9}),
            json!({"id": 7}),
            json!({"id": 5}),
            json!({"id": 3}),
            json!({"id": 1}),
        ];
        let pos = find_insertion_point(&arr_desc, Some(&json!(4)), "id", false);
        assert_eq!(pos, 3, "4 DESC should insert at index 3");
    }

    #[test]
    fn equal_values_compare_as_equal() {
        use serde_json::json;
        for value in [json!(null), json!(true), json!(1), json!("a"), json!([1])] {
            assert_eq!(compare_values(&value, &value), std::cmp::Ordering::Equal);
        }
    }
}

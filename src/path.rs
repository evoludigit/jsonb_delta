//! Path parsing and navigation for nested JSONB operations
//!
//! This module provides functionality to parse dot notation and array indexing
//! paths like `user.profile.name` or `orders[0].items[1].price`.

use serde_json::Value;

use crate::depth::{
    excerpt, validate_array_index, validate_path_length, Allowance, MAX_JSONB_ARRAY_SIZE,
};

/// Maximum allowed length (in bytes) for a single key segment in a path.
const MAX_KEY_LENGTH: usize = 256;

/// Represents a single segment in a JSONB path
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum PathSegment {
    /// Object key access (e.g., `.field`)
    Key(String),
    /// Array index access (e.g., `[0]`)
    Index(usize),
}

/// Parse a path string into a sequence of path segments
///
/// # Supported Syntax
/// - Dot notation: `a.b.c` → access nested objects
/// - Array indexing: `a[0]` → access array element by index
/// - Mixed paths: `orders[0].items[1].price` → combined access
/// - Backward compatibility: Single keys `user` still work
///
/// # Errors
///
/// Returns an error if:
/// - The path is empty
/// - The path contains consecutive dots (e.g., `a..b`)
/// - Array index is empty (e.g., `a[]`)
/// - Array index is not a valid number
/// - A bracket is not closed or not opened (e.g., `a[1`, `a]`)
/// - It starts or ends with a dot, or a dot precedes a bracket (e.g., `a.[0]`)
/// - A key follows an index without a dot (e.g., `a[0]b`)
/// - It has more than 1000 segments
///
/// # Examples
/// ```
/// use jsonb_delta::path::{parse_path, PathSegment};
///
/// assert_eq!(
///     parse_path("a.b.c").unwrap(),
///     vec![
///         PathSegment::Key("a".into()),
///         PathSegment::Key("b".into()),
///         PathSegment::Key("c".into()),
///     ]
/// );
///
/// assert_eq!(
///     parse_path("a[0].b[1]").unwrap(),
///     vec![
///         PathSegment::Key("a".into()),
///         PathSegment::Index(0),
///         PathSegment::Key("b".into()),
///         PathSegment::Index(1),
///     ]
/// );
/// ```
pub fn parse_path(path: &str) -> Result<Vec<PathSegment>, String> {
    if path.is_empty() {
        return Err("Invalid path: empty path".into());
    }

    let mut segments = Vec::new();
    let mut rest = path;
    loop {
        if let Some(bracketed) = rest.strip_prefix('[') {
            let (index, tail) = parse_index(bracketed)?;
            segments.push(PathSegment::Index(index));
            rest = tail;
        } else {
            let (key, tail) = parse_key(rest)?;
            segments.push(PathSegment::Key(key.into()));
            rest = tail;
        }
        validate_path_length(segments.len()).map_err(|e| format!("Invalid path: {e}"))?;

        if rest.is_empty() {
            return Ok(segments);
        }
        // Only a key may follow a dot; an index follows its array directly.
        if let Some(tail) = rest.strip_prefix('.') {
            if tail.is_empty() {
                return Err("Invalid path: trailing dot".into());
            }
            if tail.starts_with('[') {
                return Err("Invalid path: expected a key after the dot".into());
            }
            rest = tail;
        }
    }
}

/// Parse the key that `text` starts with. Returns it with what follows.
fn parse_key(text: &str) -> Result<(&str, &str), String> {
    let (key, tail) = text.split_at(text.find(['.', '[', ']']).unwrap_or(text.len()));
    if tail.starts_with(']') {
        return Err("Invalid path: unexpected closing bracket".into());
    }
    if key.is_empty() {
        return Err("Invalid path: consecutive dots or leading dot".into());
    }
    if key.len() > MAX_KEY_LENGTH {
        return Err(format!(
            "Invalid path: key segment exceeds maximum allowed length {MAX_KEY_LENGTH}"
        ));
    }
    Ok((key, tail))
}

/// Parse the array index in `text`, which starts after its opening bracket.
/// Returns it with what follows the closing one.
fn parse_index(text: &str) -> Result<(usize, &str), String> {
    let Some((digits, tail)) = text.split_once(']') else {
        return Err("Invalid path: missing closing bracket".into());
    };
    if digits.is_empty() {
        return Err("Invalid path: empty array index".into());
    }
    // `parse` alone would accept a leading plus sign.
    let index = digits
        .parse()
        .ok()
        .filter(|_| digits.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| format!("Invalid array index: {}", excerpt(digits)))?;
    if !(tail.is_empty() || tail.starts_with(['.', '['])) {
        return Err("Invalid path: expected a dot or a bracket after an array index".into());
    }
    Ok((index, tail))
}

/// Navigate to a value in a JSONB document using a parsed path
///
/// Returns `Some(&Value)` if the path exists, `None` if any segment doesn't exist.
///
/// # Examples
/// ```
/// use jsonb_delta::serde_json::json;
/// use jsonb_delta::path::{parse_path, navigate_path};
///
/// let data = json!({
///     "user": {
///         "profile": {
///             "name": "Alice"
///         }
///     }
/// });
///
/// let path = parse_path("user.profile.name").unwrap();
/// assert_eq!(navigate_path(&data, &path), Some(&json!("Alice")));
///
/// let invalid_path = parse_path("user.profile.age").unwrap();
/// assert_eq!(navigate_path(&data, &invalid_path), None);
/// ```
#[must_use]
pub fn navigate_path<'a>(json: &'a Value, path: &[PathSegment]) -> Option<&'a Value> {
    let mut current = json;

    for segment in path {
        match segment {
            PathSegment::Key(key) => {
                current = current.as_object()?.get(key)?;
            }
            PathSegment::Index(idx) => {
                current = current.as_array()?.get(*idx)?;
            }
        }
    }

    Some(current)
}

/// Extend `arr` to hold at least `idx + 1` elements, padding with `Value::Null`.
///
/// Returns `Err` if `idx` exceeds [`MAX_JSONB_ARRAY_SIZE`], or if the call has
/// used up its `allowance` for padding.
pub(crate) fn ensure_array_capacity(
    arr: &mut Vec<Value>,
    idx: usize,
    allowance: &mut Allowance,
) -> Result<(), String> {
    validate_array_index(idx, MAX_JSONB_ARRAY_SIZE)?;
    allowance.pad(idx.saturating_sub(arr.len()))?;
    while arr.len() <= idx {
        arr.push(Value::Null);
    }
    Ok(())
}

/// Set a value at a specific path in a JSONB document
///
/// This is a mutable version of navigation that can create intermediate objects/arrays
/// as needed. Used internally by the path-based update functions.
///
/// # Errors
///
/// Returns an error if the path is empty or too long, if an index is too large, or if
/// reaching the path would pad arrays with too many nulls.
///
/// # Panics
///
/// Panics if internal unwrap operations fail after successful type checks (should not happen in normal operation).
///
/// # Examples
/// ```
/// use jsonb_delta::serde_json::json;
/// use jsonb_delta::path::{parse_path, set_path};
///
/// let mut data = json!({"user": {"profile": {}}});
/// let path = parse_path("user.profile.name").unwrap();
/// set_path(&mut data, &path, json!("Alice"));
///
/// assert_eq!(data, json!({"user": {"profile": {"name": "Alice"}}}));
/// ```
pub fn set_path(json: &mut Value, path: &[PathSegment], value: Value) -> Result<(), String> {
    set_path_within(json, path, value, &mut Allowance::new())
}

/// [`set_path`], drawing on an `allowance` shared by several operations.
pub(crate) fn set_path_within(
    json: &mut Value,
    path: &[PathSegment],
    value: Value,
    allowance: &mut Allowance,
) -> Result<(), String> {
    if path.is_empty() {
        return Err("Cannot set empty path".into());
    }
    validate_path_length(path.len())?;

    // Navigate to the parent of the final segment
    let parent_path = &path[..path.len() - 1];
    let final_segment = &path[path.len() - 1];

    let mut current = json;
    for segment in parent_path {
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
                if !current.is_array() {
                    *current = Value::Array(Vec::new());
                }
                let arr = current.as_array_mut().unwrap();
                ensure_array_capacity(arr, *idx, allowance)?;
                current = &mut arr[*idx];
            }
        }
    }

    // Set the final value
    match final_segment {
        PathSegment::Key(key) => {
            if !current.is_object() {
                *current = Value::Object(serde_json::Map::new());
            }
            let obj = current.as_object_mut().unwrap();
            obj.insert(key.clone(), value);
        }
        PathSegment::Index(idx) => {
            if !current.is_array() {
                *current = Value::Array(Vec::new());
            }
            let arr = current.as_array_mut().unwrap();
            ensure_array_capacity(arr, *idx, allowance)?;
            arr[*idx] = value;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_parse_simple_key() {
        assert_eq!(
            parse_path("user").unwrap(),
            vec![PathSegment::Key("user".into())]
        );
    }

    #[test]
    fn test_parse_dot_notation() {
        assert_eq!(
            parse_path("a.b.c").unwrap(),
            vec![
                PathSegment::Key("a".into()),
                PathSegment::Key("b".into()),
                PathSegment::Key("c".into()),
            ]
        );
    }

    #[test]
    fn test_parse_array_index() {
        assert_eq!(
            parse_path("a[0]").unwrap(),
            vec![PathSegment::Key("a".into()), PathSegment::Index(0),]
        );
    }

    #[test]
    fn test_parse_mixed_path() {
        assert_eq!(
            parse_path("orders[0].items[1].price").unwrap(),
            vec![
                PathSegment::Key("orders".into()),
                PathSegment::Index(0),
                PathSegment::Key("items".into()),
                PathSegment::Index(1),
                PathSegment::Key("price".into()),
            ]
        );
    }

    #[test]
    fn test_parse_invalid_empty_index() {
        assert!(parse_path("a[]").is_err());
    }

    #[test]
    fn test_parse_invalid_consecutive_dots() {
        assert!(parse_path("a..b").is_err());
    }

    #[test]
    fn test_parse_invalid_unexpected_bracket() {
        assert!(parse_path("a]").is_err());
    }

    #[test]
    fn test_parse_rejects_malformed_paths() {
        for (path, message) in [
            ("a[1", "missing closing bracket"),
            ("a[", "missing closing bracket"),
            ("a[0]b", "after an array index"),
            ("a[0]]", "after an array index"),
            ("a.", "trailing dot"),
            ("a[0].", "trailing dot"),
            (".a", "leading dot"),
            (".", "leading dot"),
            ("a.[0]", "expected a key"),
            ("a[+1]", "Invalid array index"),
            ("a[-1]", "Invalid array index"),
            ("a[ 1]", "Invalid array index"),
        ] {
            let error = parse_path(path).expect_err(path);
            assert!(error.contains(message), "{path}: {error}");
        }
    }

    #[test]
    fn test_parse_accepts_consecutive_and_leading_indexes() {
        assert_eq!(
            parse_path("[0][1].a").unwrap(),
            vec![
                PathSegment::Index(0),
                PathSegment::Index(1),
                PathSegment::Key("a".into()),
            ]
        );
    }

    #[test]
    fn test_path_length_is_limited() {
        let path = |n: usize| vec!["a"; n].join(".");
        assert_eq!(parse_path(&path(1000)).unwrap().len(), 1000);
        assert!(parse_path(&path(1001)).is_err());

        let long = vec![PathSegment::Key("a".into()); 1001];
        assert!(set_path(&mut json!({}), &long[1..], json!(1)).is_ok());
        assert!(set_path(&mut json!({}), &long, json!(1)).is_err());
    }

    #[test]
    fn test_errors_do_not_echo_long_input() {
        let error = parse_path(&format!("a[{}]", "x".repeat(10_000))).unwrap_err();
        assert!(error.len() < 200, "{} bytes", error.len());
    }

    #[test]
    fn test_navigate_simple_path() {
        let data = json!({"user": {"name": "Alice"}});
        let path = parse_path("user.name").unwrap();
        assert_eq!(navigate_path(&data, &path), Some(&json!("Alice")));
    }

    #[test]
    fn test_navigate_array_path() {
        let data = json!({"items": ["a", "b", "c"]});
        let path = parse_path("items[1]").unwrap();
        assert_eq!(navigate_path(&data, &path), Some(&json!("b")));
    }

    #[test]
    fn test_navigate_nonexistent_path() {
        let data = json!({"user": {"name": "Alice"}});
        let path = parse_path("user.age").unwrap();
        assert_eq!(navigate_path(&data, &path), None);
    }

    #[test]
    fn test_navigate_invalid_array_access() {
        let data = json!({"user": {"name": "Alice"}});
        let path = parse_path("user[0]").unwrap();
        assert_eq!(navigate_path(&data, &path), None);
    }

    #[test]
    fn test_set_simple_path() {
        let mut data = json!({"user": {}});
        let path = parse_path("user.name").unwrap();
        set_path(&mut data, &path, json!("Alice")).unwrap();
        assert_eq!(data, json!({"user": {"name": "Alice"}}));
    }

    #[test]
    fn test_set_array_path() {
        let mut data = json!({"items": []});
        let path = parse_path("items[0]").unwrap();
        set_path(&mut data, &path, json!("first")).unwrap();
        assert_eq!(data, json!({"items": ["first"]}));
    }

    #[test]
    fn test_set_nested_path() {
        let mut data = json!({});
        let path = parse_path("user.profile.settings.theme").unwrap();
        set_path(&mut data, &path, json!("dark")).unwrap();
        assert_eq!(
            data,
            json!({"user": {"profile": {"settings": {"theme": "dark"}}}})
        );
    }

    #[test]
    fn test_set_path_rejects_huge_index() {
        let mut doc = serde_json::json!({});
        let path = parse_path("arr[200000]").unwrap();
        let result = set_path(&mut doc, &path, serde_json::json!(1));
        assert!(result.is_err());
        let msg = result.unwrap_err();
        assert!(msg.contains("200000"), "error should mention the index");
    }

    #[test]
    fn test_set_path_accepts_index_at_limit() {
        // Index 99,999 is the last legal index (array would be 100,000 elements)
        let mut doc = serde_json::json!({});
        let path = parse_path("arr[99999]").unwrap();
        // This allocates 100k nulls — just verify it doesn't panic
        assert!(set_path(&mut doc, &path, serde_json::json!(1)).is_ok());
    }

    #[test]
    fn test_parse_path_rejects_key_too_long() {
        let long_key = "a".repeat(257);
        let path = format!("{long_key}.b");
        let err = parse_path(&path).unwrap_err();
        assert!(
            err.contains("257") || err.contains("256"),
            "error should mention the length or limit: {err}"
        );
    }

    #[test]
    fn test_parse_path_accepts_key_at_limit() {
        let key_at_limit = "a".repeat(256);
        assert!(parse_path(&key_at_limit).is_ok());
    }
}

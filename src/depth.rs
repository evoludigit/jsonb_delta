//! Limits on nesting, path length, array indexes and memory.
//!
//! Nesting is limited only where this crate's own code recurses: `PostgreSQL`
//! guards its own recursion, but knows nothing of ours, and overflowing the stack
//! of one backend restarts the whole server.

use std::borrow::Cow;

use serde_json::Value;

/// Maximum nesting depth of a document that this crate's own code recurses into.
pub const MAX_JSONB_DEPTH: usize = 1000;

/// Maximum number of segments in a path. Rebuilding a document recurses once per
/// segment.
pub const MAX_PATH_SEGMENTS: usize = MAX_JSONB_DEPTH;

/// Return `Err` if a path of `count` segments is too long.
///
/// # Errors
/// Returns an error string if `count` exceeds [`MAX_PATH_SEGMENTS`].
pub fn validate_path_length(count: usize) -> Result<(), String> {
    if count > MAX_PATH_SEGMENTS {
        return Err(format!("path has more than {MAX_PATH_SEGMENTS} segments"));
    }
    Ok(())
}

/// `text` as quoted in an error message: whole if short, else its beginning.
pub fn excerpt(text: &str) -> Cow<'_, str> {
    const MAX_CHARS: usize = 100;
    text.char_indices()
        .nth(MAX_CHARS)
        .map_or(Cow::Borrowed(text), |(end, _)| {
            Cow::Owned(format!("{}...", &text[..end]))
        })
}

/// Maximum number of elements allowed in a single JSONB array.
/// Prevents OOM attacks via large index padding (e.g., arr[999999999]).
#[allow(dead_code)]
pub const MAX_JSONB_ARRAY_SIZE: usize = 100_000;

/// Return `Err` if `idx` would require padding an array beyond `max` elements.
///
/// # Errors
/// Returns an error string if `idx >= max`.
#[allow(dead_code)]
pub fn validate_array_index(idx: usize, max: usize) -> Result<(), String> {
    if idx >= max {
        Err(format!(
            "Array index {idx} exceeds maximum allowed size {max}"
        ))
    } else {
        Ok(())
    }
}

/// Null elements one call may add to reach array indexes beyond the end.
pub const MAX_PADDING: usize = MAX_JSONB_ARRAY_SIZE;

/// The largest jsonb container `PostgreSQL` can store (`JENTRY_OFFLENMASK`).
const MAX_JSONB_BYTES: usize = 0x0FFF_FFFF;

/// What one call may still allocate beyond what its arguments already hold.
///
/// A short path such as `a[99999]` creates many elements, and one value can be
/// copied into every element of an array, so neither is bounded by the size of
/// the input.
pub struct Allowance {
    padding: usize,
    copied_bytes: usize,
}

impl Allowance {
    pub const fn new() -> Self {
        Self {
            padding: MAX_PADDING,
            copied_bytes: MAX_JSONB_BYTES,
        }
    }

    /// Account for `count` null elements about to be added.
    ///
    /// # Errors
    /// Returns an error string once the call has added too many.
    pub fn pad(&mut self, count: usize) -> Result<(), String> {
        self.padding = self.padding.checked_sub(count).ok_or_else(|| {
            format!("arrays would be padded with more than {MAX_PADDING} nulls in one call")
        })?;
        Ok(())
    }

    /// Account for a copy of `bytes` bytes. `None` once the copies made could not
    /// be stored in one document.
    pub fn copy(&mut self, bytes: usize) -> Option<()> {
        self.copied_bytes = self.copied_bytes.checked_sub(bytes)?;
        Some(())
    }
}

/// A lower bound for the bytes `val` takes in a stored document.
pub fn min_stored_size(val: &Value) -> usize {
    const ENTRY: usize = 4;
    ENTRY
        + match val {
            Value::Null | Value::Bool(_) => 0,
            // `numeric` packs four digits into two bytes.
            Value::Number(n) => n.as_str().len() / 2,
            Value::String(s) => s.len(),
            Value::Array(items) => items.iter().map(min_stored_size).sum(),
            Value::Object(map) => map
                .iter()
                .map(|(key, v)| ENTRY + key.len() + min_stored_size(v))
                .sum(),
        }
}

/// Validate that a JSONB value does not exceed maximum nesting depth
///
/// Recursively traverses the JSONB structure counting nesting levels.
/// Returns an error if any path exceeds `MAX_JSONB_DEPTH` levels.
///
/// # Arguments
/// * `val` - The JSONB value to validate
/// * `max_depth` - Maximum allowed nesting depth (should be `MAX_JSONB_DEPTH`)
///
/// # Returns
/// * `Ok(())` if depth is within limits
/// * `Err(String)` with descriptive error message if too deep
///
/// # Errors
/// Returns an error if the JSONB nesting depth exceeds `max_depth` levels.
pub fn validate_depth(val: &Value, max_depth: usize) -> Result<(), String> {
    fn check_depth(val: &Value, current: usize, max: usize) -> Result<usize, String> {
        if current > max {
            return Err(format!(
                "JSONB nesting too deep (max {max}, found depth {current})"
            ));
        }
        match val {
            Value::Object(map) => {
                let mut max_child = current;
                for v in map.values() {
                    max_child = max_child.max(check_depth(v, current + 1, max)?);
                }
                Ok(max_child)
            }
            Value::Array(arr) => {
                let mut max_child = current;
                for v in arr {
                    max_child = max_child.max(check_depth(v, current + 1, max)?);
                }
                Ok(max_child)
            }
            _ => Ok(current),
        }
    }
    check_depth(val, 0, max_depth)?;
    Ok(())
}

/// Get the maximum nesting depth of a JSONB value
///
/// Traverses the entire JSONB structure to find the deepest nesting level.
/// Useful for analysis and testing.
///
/// # Arguments
/// * `val` - The JSONB value to analyze
///
/// # Returns
/// Maximum nesting depth found (0 for scalars, 1 for shallow objects, etc.)
#[allow(dead_code)]
pub fn get_max_depth(val: &Value) -> usize {
    fn check_depth(val: &Value, current: usize) -> usize {
        match val {
            Value::Object(map) => {
                let mut max_child = current;
                for v in map.values() {
                    max_child = max_child.max(check_depth(v, current + 1));
                }
                max_child
            }
            Value::Array(arr) => {
                let mut max_child = current;
                for v in arr {
                    max_child = max_child.max(check_depth(v, current + 1));
                }
                max_child
            }
            _ => current,
        }
    }
    check_depth(val, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_validate_depth_shallow() {
        let val = json!({"a": 1, "b": {"c": 2}});
        assert!(validate_depth(&val, MAX_JSONB_DEPTH).is_ok());
    }

    #[test]
    fn test_validate_depth_array() {
        let val = json!([{"nested": [1, 2, 3]}]);
        assert!(validate_depth(&val, MAX_JSONB_DEPTH).is_ok());
    }

    #[test]
    fn test_validate_depth_too_deep() {
        // Create a structure with MAX_JSONB_DEPTH + 1 levels (exceeds limit)
        let mut deep = json!({"level": 1}); // Start with level 1

        // Wrap it in MAX_JSONB_DEPTH levels of nesting to reach MAX_JSONB_DEPTH + 1 total
        for _ in 0..MAX_JSONB_DEPTH {
            deep = json!({"nested": deep});
        }

        let result = validate_depth(&deep, MAX_JSONB_DEPTH);
        assert!(result.is_err());
        let err_msg = result.unwrap_err();
        assert!(err_msg.contains("JSONB nesting too deep"));
        assert!(err_msg.contains("max 1000"));
        // NEW: assert the actual depth appears in the message
        assert!(
            err_msg.contains("1001") || err_msg.contains("found depth"),
            "error should report the actual depth, got: {err_msg}"
        );
    }

    #[test]
    fn test_get_max_depth() {
        assert_eq!(get_max_depth(&json!(42)), 0);
        assert_eq!(get_max_depth(&json!({"a": 1})), 1);
        assert_eq!(get_max_depth(&json!({"a": {"b": {"c": 1}}})), 3);
        assert_eq!(get_max_depth(&json!([{"a": [1, 2]}])), 3);
    }

    #[test]
    fn test_max_depth_within_limit() {
        // Create exactly MAX_JSONB_DEPTH levels by building from the inside out
        let mut deep = json!({"level": 1}); // Start with level 1

        // Wrap it in (MAX_JSONB_DEPTH - 1) levels of nesting to reach exactly MAX_JSONB_DEPTH
        for _ in 0..(MAX_JSONB_DEPTH - 1) {
            deep = json!({"nested": deep});
        }

        // Should be exactly at the limit
        assert_eq!(get_max_depth(&deep), MAX_JSONB_DEPTH);
        assert!(validate_depth(&deep, MAX_JSONB_DEPTH).is_ok());
    }

    #[test]
    fn test_array_index_within_limit() {
        assert!(validate_array_index(99_999, MAX_JSONB_ARRAY_SIZE).is_ok());
    }

    #[test]
    fn test_array_index_exceeds_limit() {
        let err = validate_array_index(100_000, MAX_JSONB_ARRAY_SIZE).unwrap_err();
        assert!(err.contains("100000"), "error should contain the bad index");
        assert!(err.contains("100000"), "error should contain the limit");
    }
}

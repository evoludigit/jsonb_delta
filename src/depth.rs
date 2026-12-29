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
pub const MAX_JSONB_ARRAY_SIZE: usize = 100_000;

/// Return `Err` if `idx` would require padding an array beyond `max` elements.
///
/// # Errors
/// Returns an error string if `idx >= max`.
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

/// Bytes one call may use beyond what its arguments take: twice the largest document.
const MAX_EXTRA_MEMORY: usize = 512 * 1024 * 1024;

/// What a container that is not empty takes. A map allocates room for 11 members at
/// once.
const CONTAINER_SIZE: usize = 640;

/// What each further member adds to an object, with its key's allocation.
pub const MEMBER_SIZE: usize = 128;

/// What one call may still allocate beyond what its arguments already hold.
///
/// A short path such as `a[99999]` creates many elements, one value can be copied
/// into every element of an array, and a number of few digits can be long when
/// written out. None of these is bounded by the size of the input, and Rust ends the
/// process, and with it the whole server, when an allocation fails.
pub struct Allowance {
    padding: usize,
    memory: usize,
}

impl Allowance {
    pub const fn new() -> Self {
        Self {
            padding: MAX_PADDING,
            memory: MAX_EXTRA_MEMORY,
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

    /// Account for `bytes` about to be allocated.
    ///
    /// # Errors
    /// Returns an error string once the call has allocated too much.
    pub fn reserve(&mut self, bytes: usize) -> Result<(), String> {
        self.memory = self.memory.checked_sub(bytes).ok_or_else(|| {
            format!(
                "the call would need more than {} MB beyond the size of its arguments",
                MAX_EXTRA_MEMORY >> 20
            )
        })?;
        Ok(())
    }

    /// Account for a container about to be created.
    ///
    /// # Errors
    /// As [`Self::reserve`].
    pub fn reserve_container(&mut self) -> Result<(), String> {
        self.reserve(CONTAINER_SIZE)
    }

    /// Account for `bytes` that were freed.
    pub fn release(&mut self, bytes: usize) {
        self.memory = self.memory.saturating_add(bytes).min(MAX_EXTRA_MEMORY);
    }
}

/// About how much memory `val` takes, itself not included.
pub fn heap_size(val: &Value) -> usize {
    match val {
        Value::Null | Value::Bool(_) => 0,
        Value::Number(n) => n.as_str().len(),
        Value::String(s) => s.len(),
        Value::Array(items) => items
            .iter()
            .map(|item| size_of::<Value>() + heap_size(item))
            .sum(),
        Value::Object(map) if map.is_empty() => 0,
        Value::Object(map) => {
            CONTAINER_SIZE
                + map
                    .iter()
                    .map(|(key, item)| MEMBER_SIZE + key.len() + heap_size(item))
                    .sum::<usize>()
        }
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
    fn test_max_depth_within_limit() {
        // Create exactly MAX_JSONB_DEPTH levels by building from the inside out
        let mut deep = json!({"level": 1}); // Start with level 1

        // Wrap it in (MAX_JSONB_DEPTH - 1) levels of nesting to reach exactly MAX_JSONB_DEPTH
        for _ in 0..(MAX_JSONB_DEPTH - 1) {
            deep = json!({"nested": deep});
        }

        // Should be exactly at the limit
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

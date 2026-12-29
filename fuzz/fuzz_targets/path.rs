//! Parsing a path, and setting a value at it.
#![no_main]

use jsonb_delta_fuzz::depth::MAX_PATH_SEGMENTS;
use jsonb_delta_fuzz::path::{navigate_path, parse_path, set_path, PathSegment};
use libfuzzer_sys::fuzz_target;
use serde_json::json;

fn to_text(segments: &[PathSegment]) -> String {
    let mut text = String::new();
    for segment in segments {
        match segment {
            PathSegment::Key(key) if text.is_empty() => text.push_str(key),
            PathSegment::Key(key) => {
                text.push('.');
                text.push_str(key);
            }
            PathSegment::Index(index) => text.push_str(&format!("[{index}]")),
        }
    }
    text
}

fuzz_target!(|text: &str| {
    let Ok(segments) = parse_path(text) else {
        return;
    };
    assert!((1..=MAX_PATH_SEGMENTS).contains(&segments.len()));
    // Writing the segments out gives the path back, but for zeros before an index.
    if !text.contains("[0") {
        assert_eq!(to_text(&segments), text);
    }

    let mut doc = json!({"a": [{"b": 1}, 2], "b": {"a": null}, "other": 3});
    let value = json!({"new": 1});
    if set_path(&mut doc, &segments, value.clone()).is_ok() {
        assert_eq!(navigate_path(&doc, &segments), Some(&value));
        if matches!(&segments[0], PathSegment::Key(key) if key != "other") {
            assert_eq!(doc["other"], json!(3));
        }
    }
});

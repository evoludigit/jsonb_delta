//! Applying a changeset to a document.
#![no_main]

use jsonb_delta_fuzz::changeset::apply_changeset;
use jsonb_delta_fuzz::depth::{validate_depth, MAX_JSONB_DEPTH};
use jsonb_delta_fuzz::generate::{document, operation};
use jsonb_delta_fuzz::number::values_equal;
use jsonb_delta_fuzz::path::{navigate_path, parse_path, PathSegment};
use libfuzzer_sys::arbitrary::{Result, Unstructured};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

/// The segments of an operation that succeeded.
fn segments(op: &Value) -> Vec<PathSegment> {
    match &op["path"] {
        Value::String(text) if !text.is_empty() => parse_path(text).expect("was accepted"),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(key) => PathSegment::Key(key.clone()),
                index => PathSegment::Index(index.as_u64().expect("was accepted") as usize),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// An array operation touches the first match, or for `array_update_all` every
/// match, and keeps all other elements in their order.
fn check_array_op(kind: &str, op: &Value, before: &[Value], after: &[Value]) {
    let matches = |element: &Value| {
        op["match_key"]
            .as_str()
            .and_then(|key| element.get(key))
            .is_some_and(|found| values_equal(found, &op["match_value"]))
    };
    let first = before.iter().position(matches);
    match (kind, first) {
        ("array_delete", Some(at)) => {
            assert_eq!(after.len(), before.len() - 1);
            assert_eq!(after[..at], before[..at]);
            assert_eq!(after[at..], before[at + 1..]);
        }
        ("array_insert", _) | ("array_upsert", None) => {
            let at = (0..after.len())
                .find(|&i| before.get(i) != Some(&after[i]))
                .expect("one element more");
            assert_eq!(after.len(), before.len() + 1);
            assert_eq!(after[at], op["value"]);
            assert_eq!(after[at + 1..], before[at..]);
        }
        (_, None) => assert_eq!(after, before),
        (_, Some(at)) => {
            assert_eq!(after.len(), before.len());
            for (i, (old, new)) in before.iter().zip(after).enumerate() {
                if kind == "array_update_all" && matches(old) || i == at {
                    if kind == "array_replace" {
                        assert_eq!(*new, op["value"]);
                    } else {
                        for (key, value) in op["value"].as_object().expect("was accepted") {
                            assert_eq!(new[key], *value);
                        }
                    }
                } else {
                    assert_eq!(new, old, "element {i} does not match");
                }
            }
        }
    }
}

/// What must hold after `op` turned `before` into `after`.
fn check_op(op: &Value, before: &Value, after: &Value) {
    let path = segments(op);
    let kind = op["op"].as_str().expect("was accepted");
    let target = navigate_path(after, &path);
    match kind {
        "set" => assert_eq!(target, Some(&op["value"])),
        "remove" => {
            if let Some(PathSegment::Key(_)) = path.last() {
                assert_eq!(target, None);
            }
        }
        "merge" => {
            let target = target.expect("created");
            for (key, value) in op["value"].as_object().expect("was accepted") {
                assert_eq!(target[key], *value);
            }
        }
        "increment" => assert!(target.expect("created").is_number()),
        "deep_merge" => assert!(target.expect("created").is_object()),
        _ => {
            if let (Some(Value::Array(old)), Some(Value::Array(new))) =
                (navigate_path(before, &path), target)
            {
                check_array_op(kind, op, old, new);
            }
        }
    }
}

fn check(u: &mut Unstructured) -> Result<()> {
    let start = document(u)?;
    let ops: Vec<Value> = (0..u.int_in_range(1..=4)?)
        .map(|_| operation(u))
        .collect::<Result<_>>()?;

    let mut together = start.clone();
    let accepted = apply_changeset(&mut together, &ops).is_ok();

    let mut doc = start;
    for op in &ops {
        let before = doc.clone();
        if apply_changeset(&mut doc, std::slice::from_ref(op)).is_err() {
            assert!(!accepted, "{op} is refused only on its own");
            return Ok(());
        }
        check_op(op, &before, &doc);
    }
    if accepted {
        assert_eq!(together, doc, "one call or one call per operation");
        // A path and a value, each as deep as allowed.
        assert_eq!(validate_depth(&doc, 2 * MAX_JSONB_DEPTH), Ok(()));
    }
    Ok(())
}

fuzz_target!(|data: &[u8]| {
    // An error means that the input was too short to make a changeset.
    let _ = check(&mut Unstructured::new(data));
});

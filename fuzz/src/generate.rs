//! Input that is mostly well formed, so that the fuzzer spends its time behind
//! the first checks.

use arbitrary::{Result, Unstructured};
use serde_json::{Map, Value};

/// Few distinct keys, so that generated paths often exist in generated documents.
const KEYS: [&str; 6] = ["a", "b", "id", "items", "n", ""];

const OPS: [&str; 11] = [
    "set",
    "remove",
    "merge",
    "deep_merge",
    "increment",
    "array_update",
    "array_update_all",
    "array_replace",
    "array_upsert",
    "array_delete",
    "array_insert",
];

pub fn key(u: &mut Unstructured) -> Result<String> {
    if u.ratio(1, 16)? {
        return u.arbitrary();
    }
    Ok((*u.choose(&KEYS)?).to_owned())
}

/// A string of up to `max` digits, possibly empty.
fn digits(u: &mut Unstructured, max: usize) -> Result<String> {
    let count = u.int_in_range(0..=max)?;
    (0..count)
        .map(|_| Ok(char::from(b'0' + u.int_in_range(0..=9)?)))
        .collect()
}

/// The text of a JSON number: at most `max` digits on each side of the point and
/// an exponent within `exponents` of zero.
pub fn number_text(u: &mut Unstructured, max: usize, exponents: i64) -> Result<String> {
    let sign = if u.arbitrary()? { "-" } else { "" };
    let integer = digits(u, max)?;
    let integer = match integer.trim_start_matches('0') {
        "" => "0",
        rest => rest,
    };
    let fraction = digits(u, max)?;
    let point = if fraction.is_empty() { "" } else { "." };
    let exponent = match u.int_in_range(-exponents..=exponents)? {
        0 => String::new(),
        n => format!("e{n}"),
    };
    Ok(format!("{sign}{integer}{point}{fraction}{exponent}"))
}

pub fn number(u: &mut Unstructured) -> Result<Value> {
    let text = if u.ratio(1, 4)? {
        number_text(u, 30, 400)?
    } else {
        number_text(u, 1, 0)?
    };
    Ok(serde_json::from_str(&text).expect("valid JSON number"))
}

pub fn value(u: &mut Unstructured, depth: usize) -> Result<Value> {
    Ok(match u.int_in_range(0..=if depth == 0 { 3 } else { 7 })? {
        0 => Value::Null,
        1 => Value::Bool(u.arbitrary()?),
        2 => number(u)?,
        3 => Value::String(key(u)?),
        4 | 5 => Value::Array(
            (0..u.int_in_range(0..=4)?)
                .map(|_| value(u, depth - 1))
                .collect::<Result<_>>()?,
        ),
        _ => object(u, depth - 1)?,
    })
}

fn object(u: &mut Unstructured, depth: usize) -> Result<Value> {
    let map: Result<Map<_, _>> = (0..u.int_in_range(0..=4)?)
        .map(|_| Ok((key(u)?, value(u, depth)?)))
        .collect();
    Ok(Value::Object(map?))
}

/// A path as text or as an array of segments, and at times anything at all.
fn path(u: &mut Unstructured) -> Result<Value> {
    if u.ratio(1, 16)? {
        return value(u, 1);
    }
    let count = u.int_in_range(0..=4)?;
    let mut segments = Vec::new();
    for _ in 0..count {
        segments.push(if u.ratio(1, 3)? {
            // Rarely far beyond the end, which pads the array with nulls.
            let index: u32 = if u.ratio(1, 64)? {
                u.arbitrary()?
            } else {
                u.int_in_range(0..=4)?
            };
            Value::from(index)
        } else {
            Value::String(key(u)?)
        });
    }
    if u.arbitrary()? {
        return Ok(Value::Array(segments));
    }
    let mut text = String::new();
    for segment in segments {
        match segment {
            Value::String(key) if text.is_empty() => text = key,
            Value::String(key) => text = format!("{text}.{key}"),
            index => text = format!("{text}[{index}]"),
        }
    }
    Ok(Value::String(text))
}

/// One changeset operation. Fields are present more often than not.
pub fn operation(u: &mut Unstructured) -> Result<Value> {
    let mut op = Map::new();
    op.insert("op".into(), Value::from(*u.choose(&OPS)?));
    let mut field = |u: &mut Unstructured, name: &str, field_value: Value| -> Result<()> {
        if !u.ratio(1, 16)? {
            op.insert(name.into(), field_value);
        }
        Ok(())
    };
    let path = path(u)?;
    field(u, "path", path)?;
    let content = if u.ratio(1, 4)? {
        value(u, 3)?
    } else {
        object(u, 2)?
    };
    field(u, "value", content)?;
    let by = number(u)?;
    field(u, "by", by)?;
    field(u, "match_key", Value::from("id"))?;
    let wanted = value(u, 1)?;
    field(u, "match_value", wanted)?;
    if u.ratio(1, 4)? {
        field(u, "sort_key", Value::from("n"))?;
        let order = *u.choose(&["ASC", "DESC", "desc", "x"])?;
        field(u, "sort_order", Value::from(order))?;
    }
    Ok(Value::Object(op))
}

/// A document that is mostly an object with an array of keyed elements.
pub fn document(u: &mut Unstructured) -> Result<Value> {
    let mut doc = value(u, 3)?;
    if let Value::Object(map) = &mut doc {
        let items = (0..u.int_in_range(0..=5)?)
            .map(|_| object(u, 1))
            .collect::<Result<_>>()?;
        map.insert("items".into(), Value::Array(items));
    }
    Ok(doc)
}

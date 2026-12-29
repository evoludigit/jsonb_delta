//! Reading jsonb values: walking, looking up, comparing.

use super::builder::JsonbBuilder;
use super::datum::RawJsonb;
use pgrx::pg_sys;
use pgrx::prelude::*;

/// The next token of a container, without descending into nested ones.
///
/// Every walk in this module goes through here, so that each of them can be
/// cancelled: `statement_timeout` and `pg_cancel_backend` only take effect where
/// interrupts are checked. The error unwinds as a panic, so Rust values are
/// dropped as usual.
///
/// # Safety
///
/// `it` must point to a live iterator and `v` to a writable `JsonbValue`.
#[inline]
pub(super) unsafe fn next_token(
    it: *mut *mut pg_sys::JsonbIterator,
    v: *mut pg_sys::JsonbValue,
) -> pg_sys::JsonbIteratorToken::Type {
    pgrx::check_for_interrupts();
    unsafe { pg_sys::JsonbIteratorNext(it, v, true) }
}

/// True when the container at the root of `j` is a JSONB object.
pub(super) fn is_object(j: &RawJsonb) -> bool {
    // Reason: JB_FOBJECT is a bit in the container header; reading it requires
    // dereferencing the container pointer obtained above.
    unsafe { (*j.container()).header & pg_sys::JB_FOBJECT != 0 }
}

/// Raise unless `value`, the argument called `name`, is an object.
pub(super) fn require_object(value: &RawJsonb, name: &str) {
    if !is_object(value) {
        // Reason: reading the root value dereferences the detoasted datum.
        let found = unsafe { jsonb_type_name(&root_as_value(value)) };
        error!("{} argument must be a JSONB object, got: {}", name, found);
    }
}

/// Read the root of a document as a single `JsonbValue`, for use as a match value.
///
/// # Safety
///
/// `j` must wrap a live, detoasted document.
pub(super) unsafe fn root_as_value(j: &RawJsonb) -> pg_sys::JsonbValue {
    unsafe {
        let mut v = std::mem::zeroed::<pg_sys::JsonbValue>();
        pg_sys::JsonbToJsonbValue(j.0, &raw mut v);
        // A top-level scalar is stored as a one-element pseudo-array; unwrap it so
        // the comparison sees the scalar the caller wrote.
        if v.type_ == pg_sys::jbvType::jbvBinary
            && (*v.val.binary.data).header & pg_sys::JB_FSCALAR != 0
        {
            let mut it = pg_sys::JsonbIteratorInit(v.val.binary.data);
            let mut inner = std::mem::zeroed::<pg_sys::JsonbValue>();
            next_token(&raw mut it, &raw mut inner);
            next_token(&raw mut it, &raw mut inner);
            return inner;
        }
        v
    }
}

/// A `JsonbValue` holding a borrowed string, for key lookups.
pub(super) fn key_value(key: &str) -> pg_sys::JsonbValue {
    let mut jbv = unsafe { std::mem::zeroed::<pg_sys::JsonbValue>() };
    jbv.type_ = pg_sys::jbvType::jbvString;
    jbv.val.string.len = i32::try_from(key.len()).unwrap_or(i32::MAX);
    jbv.val.string.val = key.as_ptr().cast::<std::ffi::c_char>().cast_mut();
    jbv
}

/// Type name matching `crate::value_type_name`, so error text is identical.
///
/// # Safety
///
/// `v` must be an initialized `JsonbValue` whose payload outlives the call.
pub(super) unsafe fn jsonb_type_name(v: &pg_sys::JsonbValue) -> &'static str {
    unsafe {
        match v.type_ {
            pg_sys::jbvType::jbvNull => "null",
            pg_sys::jbvType::jbvBool => "boolean",
            pg_sys::jbvType::jbvNumeric => "number",
            pg_sys::jbvType::jbvString => "string",
            pg_sys::jbvType::jbvArray => "array",
            pg_sys::jbvType::jbvObject => "object",
            pg_sys::jbvType::jbvBinary => {
                if (*v.val.binary.data).header & pg_sys::JB_FARRAY == 0 {
                    "object"
                } else {
                    "array"
                }
            }
            _ => "unknown",
        }
    }
}

/// The object container behind a value, or null when it is not an object.
///
/// # Safety
///
/// `v` must be an initialized `JsonbValue` whose payload outlives the call.
pub(super) unsafe fn object_container(v: &pg_sys::JsonbValue) -> *mut pg_sys::JsonbContainer {
    unsafe {
        if v.type_ == pg_sys::jbvType::jbvBinary
            && (*v.val.binary.data).header & pg_sys::JB_FOBJECT != 0
        {
            v.val.binary.data
        } else {
            std::ptr::null_mut()
        }
    }
}

/// The array container behind a value, or null when it is not an array.
///
/// # Safety
///
/// `v` must be an initialized `JsonbValue` whose payload outlives the call.
pub(super) unsafe fn array_container(v: &pg_sys::JsonbValue) -> *mut pg_sys::JsonbContainer {
    unsafe {
        if v.type_ == pg_sys::jbvType::jbvBinary
            && (*v.val.binary.data).header & pg_sys::JB_FARRAY != 0
        {
            v.val.binary.data
        } else {
            std::ptr::null_mut()
        }
    }
}

/// The value of object field `key` in `elem`, or `None` when `elem` is not an
/// object or lacks the key -- matching serde's `elem.get(key)`.
///
/// # Safety
///
/// `elem`'s payload must outlive the call.
pub(super) unsafe fn field_of(elem: &pg_sys::JsonbValue, key: &str) -> Option<pg_sys::JsonbValue> {
    unsafe {
        let c = object_container(elem);
        if c.is_null() {
            return None;
        }
        let mut k = key_value(key);
        let found = pg_sys::findJsonbValueFromContainer(c, pg_sys::JB_FOBJECT, &raw mut k);
        if found.is_null() {
            None
        } else {
            Some(*found)
        }
    }
}

/// Collect an array container's elements into a `Vec`, each borrowing into the
/// source. The allocation is proportional to the array, which is already in memory.
///
/// # Safety
///
/// `array` must be a valid jsonb array container outliving the returned values.
pub(super) unsafe fn collect_elements(
    array: *mut pg_sys::JsonbContainer,
) -> Vec<pg_sys::JsonbValue> {
    unsafe {
        let mut out = Vec::new();
        let mut it = pg_sys::JsonbIteratorInit(array);
        let mut ev = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut it, &raw mut ev);
        loop {
            let tok = next_token(&raw mut it, &raw mut ev);
            if tok != pg_sys::JsonbIteratorToken::WJB_ELEM {
                break;
            }
            out.push(ev);
        }
        out
    }
}

/// Scalar equality, mirroring `PostgreSQL`'s own `equalsJsonbScalarValue`.
///
/// Numbers are compared with `numeric_eq` rather than by bytes, so `1` and `1.0`
/// match exactly as they do in SQL. Anything non-scalar (an object or array used
/// as a match value) compares unequal, which is the existing behaviour.
///
/// # Safety
///
/// Both values must be initialized `JsonbValue`s whose payloads outlive the call.
pub(super) unsafe fn scalar_equals(a: &pg_sys::JsonbValue, b: &pg_sys::JsonbValue) -> bool {
    if a.type_ != b.type_ {
        return false;
    }
    unsafe {
        match a.type_ {
            pg_sys::jbvType::jbvNull => true,
            pg_sys::jbvType::jbvBool => a.val.boolean == b.val.boolean,
            pg_sys::jbvType::jbvString => {
                a.val.string.len == b.val.string.len && {
                    let n = usize::try_from(a.val.string.len).unwrap_or(0);
                    std::slice::from_raw_parts(a.val.string.val.cast::<u8>(), n)
                        == std::slice::from_raw_parts(b.val.string.val.cast::<u8>(), n)
                }
            }
            pg_sys::jbvType::jbvNumeric => {
                // Numbers compare by value rather than by bytes, so `1` matches
                // `1.0` exactly as it would in SQL. pgrx's AnyNumeric wraps
                // PostgreSQL's own numeric comparison, which avoids reimplementing
                // scale handling here.
                let an = pgrx::AnyNumeric::from_datum(pg_sys::Datum::from(a.val.numeric), false);
                let bn = pgrx::AnyNumeric::from_datum(pg_sys::Datum::from(b.val.numeric), false);
                match (an, bn) {
                    (Some(x), Some(y)) => x == y,
                    _ => false,
                }
            }
            _ => false,
        }
    }
}

/// Whether an array element is an object whose `match_key` equals `match_value`.
///
/// # Safety
///
/// `elem` must be a `jbvBinary` or scalar value produced by a live iterator.
pub(super) unsafe fn element_matches(
    elem: &pg_sys::JsonbValue,
    match_key: &str,
    match_value: &pg_sys::JsonbValue,
) -> bool {
    unsafe {
        if elem.type_ != pg_sys::jbvType::jbvBinary {
            return false;
        }
        let container = elem.val.binary.data;
        if (*container).header & pg_sys::JB_FOBJECT == 0 {
            return false;
        }
        let mut key = key_value(match_key);
        let found =
            pg_sys::findJsonbValueFromContainer(container, pg_sys::JB_FOBJECT, &raw mut key);
        !found.is_null() && scalar_equals(&*found, match_value)
    }
}

/// Total-ordering rank of a jsonb value's type, mirroring `crate::compare_values`:
/// null < bool < number < string < (array/object, which compare equal).
pub(super) const fn jbv_rank(t: pg_sys::jbvType::Type) -> u8 {
    match t {
        pg_sys::jbvType::jbvNull => 0,
        pg_sys::jbvType::jbvBool => 1,
        pg_sys::jbvType::jbvNumeric => 2,
        pg_sys::jbvType::jbvString => 3,
        _ => 4,
    }
}

/// Order two jsonb values exactly as `crate::compare_values` orders their serde
/// equivalents: by type rank first, then within a type. Numbers compare by
/// value through `AnyNumeric` (`PostgreSQL`'s own numeric comparison), which for
/// the integer and string sort keys these functions actually use gives the same
/// order as serde's integer-then-float path; containers compare equal.
///
/// # Safety
///
/// Both must be initialized `JsonbValue`s whose payloads outlive the call.
pub(super) unsafe fn binary_compare(
    a: &pg_sys::JsonbValue,
    b: &pg_sys::JsonbValue,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    // Sorting makes many comparisons without walking a container.
    pgrx::check_for_interrupts();
    let (ra, rb) = (jbv_rank(a.type_), jbv_rank(b.type_));
    if ra != rb {
        return ra.cmp(&rb);
    }
    unsafe {
        match a.type_ {
            pg_sys::jbvType::jbvBool => a.val.boolean.cmp(&b.val.boolean),
            pg_sys::jbvType::jbvNumeric => {
                let an = pgrx::AnyNumeric::from_datum(pg_sys::Datum::from(a.val.numeric), false);
                let bn = pgrx::AnyNumeric::from_datum(pg_sys::Datum::from(b.val.numeric), false);
                match (an, bn) {
                    (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
                    _ => Ordering::Equal,
                }
            }
            pg_sys::jbvType::jbvString => {
                let na = usize::try_from(a.val.string.len).unwrap_or(0);
                let nb = usize::try_from(b.val.string.len).unwrap_or(0);
                let sa = std::slice::from_raw_parts(a.val.string.val.cast::<u8>(), na);
                let sb = std::slice::from_raw_parts(b.val.string.val.cast::<u8>(), nb);
                sa.cmp(sb)
            }
            // Both null, or both containers: equal, as compare_values has it.
            _ => Ordering::Equal,
        }
    }
}

/// Whether `v` nests no deeper than `max`, bailing as soon as it does not.
///
/// Mirrors `crate::validate_depth`: a scalar or empty container is depth 0, and
/// each level of nesting that holds a value adds one. Object keys are strings,
/// so only values are descended -- exactly what `validate_depth` does with
/// `map.values()`. Returns `false` at the first scalar found at level `max + 1`,
/// which is the point where `validate_depth` raises, so the reported depth is
/// always `max + 1` regardless of how much deeper the document goes.
///
/// # Safety
///
/// `v` must be an initialized `JsonbValue` whose payload outlives the call.
pub(super) unsafe fn depth_within(v: &pg_sys::JsonbValue, current: usize, max: usize) -> bool {
    unsafe {
        if current > max {
            return false;
        }
        if v.type_ != pg_sys::jbvType::jbvBinary {
            return true; // a scalar sits at `current`, which is <= max here
        }
        let mut it = pg_sys::JsonbIteratorInit(v.val.binary.data);
        let mut child = std::mem::zeroed::<pg_sys::JsonbValue>();
        next_token(&raw mut it, &raw mut child);
        loop {
            let tok = next_token(&raw mut it, &raw mut child);
            match tok {
                // An object key: the value follows and is the thing to descend.
                pg_sys::JsonbIteratorToken::WJB_KEY => {
                    next_token(&raw mut it, &raw mut child);
                    if !depth_within(&child, current + 1, max) {
                        return false;
                    }
                }
                pg_sys::JsonbIteratorToken::WJB_ELEM => {
                    if !depth_within(&child, current + 1, max) {
                        return false;
                    }
                }
                _ => return true, // WJB_END_OBJECT / WJB_END_ARRAY
            }
        }
    }
}

/// Read the value at `segs` under `start`, or `None` if any step is missing or
/// type-mismatched -- exactly `crate::path::navigate_path`'s reading semantics.
///
/// # Safety
///
/// `start`'s payload and everything reached through it must outlive the call.
pub(super) unsafe fn navigate_read(
    start: &pg_sys::JsonbValue,
    segs: &[crate::path::PathSegment],
) -> Option<pg_sys::JsonbValue> {
    use crate::path::PathSegment;
    unsafe {
        let mut current = *start;
        for seg in segs {
            if current.type_ != pg_sys::jbvType::jbvBinary {
                return None;
            }
            let container = current.val.binary.data;
            match seg {
                PathSegment::Key(k) => {
                    if (*container).header & pg_sys::JB_FOBJECT == 0 {
                        return None;
                    }
                    let mut kk = key_value(k);
                    let found = pg_sys::findJsonbValueFromContainer(
                        container,
                        pg_sys::JB_FOBJECT,
                        &raw mut kk,
                    );
                    if found.is_null() {
                        return None;
                    }
                    current = *found;
                }
                PathSegment::Index(i) => {
                    if (*container).header & pg_sys::JB_FARRAY == 0 {
                        return None;
                    }
                    let idx = u32::try_from(*i).unwrap_or(u32::MAX);
                    let found = pg_sys::getIthJsonbValueFromContainer(container, idx);
                    if found.is_null() {
                        return None;
                    }
                    current = *found;
                }
            }
        }
        Some(current)
    }
}

/// A `JsonbValue` for an empty object `{}`, the intermediate serde's parent
/// navigation synthesizes for an absent object key (`or_insert(Object)`).
///
/// # Safety
///
/// Uses the palloc'ing builder in the current memory context.
pub(super) unsafe fn empty_object_value() -> pg_sys::JsonbValue {
    unsafe {
        let mut state = JsonbBuilder::new();
        state.push(
            pg_sys::JsonbIteratorToken::WJB_BEGIN_OBJECT,
            std::ptr::null_mut(),
        );
        state.push(
            pg_sys::JsonbIteratorToken::WJB_END_OBJECT,
            std::ptr::null_mut(),
        );
        let j = pg_sys::JsonbValueToJsonb(state.finish());
        let mut v = std::mem::zeroed::<pg_sys::JsonbValue>();
        pg_sys::JsonbToJsonbValue(j, &raw mut v);
        v
    }
}

/// The bytes of a `jbvString`, in the database encoding.
///
/// # Safety
///
/// `v` must be a `jbvString` whose payload outlives `'a`.
pub(super) unsafe fn string_bytes<'a>(v: &pg_sys::JsonbValue) -> &'a [u8] {
    unsafe {
        let n = usize::try_from(v.val.string.len).unwrap_or(0);
        std::slice::from_raw_parts(v.val.string.val.cast::<u8>(), n)
    }
}

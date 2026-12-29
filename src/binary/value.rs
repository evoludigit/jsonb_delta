//! Reading documents in the form in which `PostgreSQL` stores them.

use std::cmp::Ordering;
use std::ffi::{c_char, CStr};
use std::marker::PhantomData;

use pgrx::pg_sys;
use pgrx::prelude::*;
use pgrx::{direct_function_call_as_datum, AnyNumeric};

use super::datum::RawJsonb;

/// A value inside a document, or one made to be put into a document.
///
/// Invariant: what the value points to is initialized, matches its type tag, and
/// lives for `'a`.
#[derive(Clone, Copy)]
pub struct Value<'a> {
    raw: pg_sys::JsonbValue,
    borrowed: PhantomData<&'a ()>,
}

/// A [`Value`] by type.
pub enum Kind<'a> {
    Null,
    Bool(bool),
    Number(Number<'a>),
    /// UTF-8 text; see [`as_utf8`].
    String(&'a [u8]),
    Array(Array<'a>),
    Object(Object<'a>),
}

impl<'a> Value<'a> {
    /// # Safety
    ///
    /// The invariant of the type must hold.
    pub const unsafe fn from_raw(raw: pg_sys::JsonbValue) -> Self {
        Self {
            raw,
            borrowed: PhantomData,
        }
    }

    /// A document that holds only this value.
    pub fn to_document(self) -> RawJsonb {
        let mut raw = self.raw;
        // SAFETY: the parts of `raw` are live, by the invariant of the type.
        unsafe { RawJsonb::from_value(&raw mut raw) }
    }

    pub const fn into_raw(self) -> pg_sys::JsonbValue {
        self.raw
    }

    pub fn null() -> Self {
        Self::new(pg_sys::jbvType::jbvNull)
    }

    pub fn bool(value: bool) -> Self {
        let mut new = Self::new(pg_sys::jbvType::jbvBool);
        new.raw.val.boolean = value;
        new
    }

    /// `text` must be UTF-8.
    #[inline]
    pub fn string(text: &'a [u8]) -> Self {
        let mut new = Self::new(pg_sys::jbvType::jbvString);
        new.raw.val.string.len = i32::try_from(text.len()).expect("fits in memory");
        // PostgreSQL does not write through this pointer.
        new.raw.val.string.val = text.as_ptr().cast::<std::ffi::c_char>().cast_mut();
        new
    }

    /// The number that `text` denotes, or `None` if `numeric` cannot hold it.
    pub fn number(text: &str) -> Option<Self> {
        let numeric = AnyNumeric::try_from(text).ok()?.into_datum()?;
        let mut new = Self::new(pg_sys::jbvType::jbvNumeric);
        new.raw.val.numeric = numeric.cast_mut_ptr();
        Some(new)
    }

    fn new(type_: pg_sys::jbvType::Type) -> Self {
        Self {
            raw: pg_sys::JsonbValue {
                type_,
                ..Default::default()
            },
            borrowed: PhantomData,
        }
    }

    #[inline]
    pub fn kind(self) -> Kind<'a> {
        let val = self.raw.val;
        // SAFETY: the type tag says which field of the union is set. By the
        // invariant of the type, that field points to live data of that type.
        unsafe {
            match self.raw.type_ {
                pg_sys::jbvType::jbvNull => Kind::Null,
                pg_sys::jbvType::jbvBool => Kind::Bool(val.boolean),
                pg_sys::jbvType::jbvNumeric => Kind::Number(Number {
                    raw: val.numeric,
                    borrowed: PhantomData,
                }),
                pg_sys::jbvType::jbvString => {
                    let len = usize::try_from(val.string.len).expect("a length");
                    Kind::String(std::slice::from_raw_parts(val.string.val.cast(), len))
                }
                pg_sys::jbvType::jbvBinary => {
                    let container = Container {
                        raw: val.binary.data,
                        borrowed: PhantomData,
                    };
                    if (*container.raw).header & pg_sys::JB_FARRAY == 0 {
                        Kind::Object(Object(container))
                    } else {
                        Kind::Array(Array(container))
                    }
                }
                other => panic!("unexpected type of jsonb value: {other}"),
            }
        }
    }

    pub fn as_object(self) -> Option<Object<'a>> {
        match self.kind() {
            Kind::Object(object) => Some(object),
            _ => None,
        }
    }

    pub fn as_array(self) -> Option<Array<'a>> {
        match self.kind() {
            Kind::Array(array) => Some(array),
            _ => None,
        }
    }

    pub fn is_scalar(self) -> bool {
        !matches!(self.kind(), Kind::Array(_) | Kind::Object(_))
    }

    /// The name of the type, as used in error messages.
    pub fn type_name(self) -> &'static str {
        match self.kind() {
            Kind::Null => "null",
            Kind::Bool(_) => "boolean",
            Kind::Number(_) => "number",
            Kind::String(_) => "string",
            Kind::Array(_) => "array",
            Kind::Object(_) => "object",
        }
    }

    /// Whether two scalars are equal, numbers by value. Containers equal nothing.
    pub fn equals_scalar(self, other: Self) -> bool {
        match (self.kind(), other.kind()) {
            (Kind::Null, Kind::Null) => true,
            (Kind::Bool(a), Kind::Bool(b)) => a == b,
            (Kind::Number(a), Kind::Number(b)) => a.compare(b) == Ordering::Equal,
            (Kind::String(a), Kind::String(b)) => a == b,
            _ => false,
        }
    }

    /// The order of [`crate::compare_values`]: null, booleans, numbers, strings,
    /// then containers, which are equal to each other.
    pub fn compare(self, other: Self) -> Ordering {
        const fn rank(kind: &Kind) -> u8 {
            match kind {
                Kind::Null => 0,
                Kind::Bool(_) => 1,
                Kind::Number(_) => 2,
                Kind::String(_) => 3,
                Kind::Array(_) | Kind::Object(_) => 4,
            }
        }
        // Sorting makes many comparisons without walking a container.
        pgrx::check_for_interrupts();
        match (self.kind(), other.kind()) {
            (Kind::Bool(a), Kind::Bool(b)) => a.cmp(&b),
            (Kind::Number(a), Kind::Number(b)) => a.compare(b),
            (Kind::String(a), Kind::String(b)) => a.cmp(b),
            (a, b) => rank(&a).cmp(&rank(&b)),
        }
    }
}

/// A `numeric` inside a document.
#[derive(Clone, Copy)]
pub struct Number<'a> {
    raw: pg_sys::Numeric,
    borrowed: PhantomData<&'a ()>,
}

impl Number<'_> {
    fn to_numeric(self) -> AnyNumeric {
        // SAFETY: `raw` is a live `numeric`, from a value that holds one.
        unsafe { AnyNumeric::from_datum(pg_sys::Datum::from(self.raw), false) }
            .expect("is not null")
    }

    fn compare(self, other: Self) -> Ordering {
        self.to_numeric()
            .partial_cmp(&other.to_numeric())
            .expect("numeric is totally ordered")
    }

    /// The exact decimal text, as `PostgreSQL` prints it.
    pub fn to_text(self) -> String {
        // SAFETY: `raw` is a live `numeric`, from a value that holds one. The output
        // function returns a new C string, which nothing else refers to.
        unsafe {
            let text = direct_function_call_as_datum(
                pg_sys::numeric_out,
                &[Some(pg_sys::Datum::from(self.raw))],
            )
            .expect("is not null")
            .cast_mut_ptr::<c_char>();
            let copy = CStr::from_ptr(text).to_string_lossy().into_owned();
            pg_sys::pfree(text.cast());
            copy
        }
    }
}

/// An array or object inside a document.
///
/// Invariant: `raw` points to a container that lives for `'a`.
#[derive(Clone, Copy)]
struct Container<'a> {
    raw: *mut pg_sys::JsonbContainer,
    borrowed: PhantomData<&'a ()>,
}

impl<'a> Container<'a> {
    fn walk(self) -> Walk<'a> {
        let mut walk = Walk::new(self);
        // The first token only opens the container.
        walk.advance();
        walk
    }

    /// Copy a value that a lookup returned, null if none.
    ///
    /// # Safety
    ///
    /// `found` must be null or the result of a lookup in a container that lives for `'a`.
    unsafe fn found(found: *mut pg_sys::JsonbValue) -> Option<Value<'a>> {
        // SAFETY: PostgreSQL returned a valid value that points into the container.
        unsafe { found.as_ref().map(|raw| Value::from_raw(*raw)) }
    }
}

/// A walk through one container, without descending into nested ones.
struct Walk<'a> {
    iterator: *mut pg_sys::JsonbIterator,
    /// What came with the last token. It means nothing after the last member.
    current: Value<'a>,
}

impl<'a> Walk<'a> {
    fn new(container: Container<'a>) -> Self {
        Self {
            // SAFETY: the container is live, by the invariant of the type.
            iterator: unsafe { pg_sys::JsonbIteratorInit(container.raw) },
            current: Value::null(),
        }
    }

    /// Move to the next token, passing over the content of nested containers.
    fn advance(&mut self) -> pg_sys::JsonbIteratorToken::Type {
        self.next_token(true)
    }

    /// Move to the next token.
    ///
    /// Every loop over a document goes through here, so that all of them can be
    /// cancelled: `statement_timeout` and `pg_cancel_backend` take effect only where
    /// interrupts are checked.
    #[inline]
    fn next_token(&mut self, skip_nested: bool) -> pg_sys::JsonbIteratorToken::Type {
        pgrx::check_for_interrupts();
        // SAFETY: the iterator came from `JsonbIteratorInit`. At the end PostgreSQL
        // sets it to null, which it accepts, and then only reports the end again.
        // The value points into the container, which outlives the walk.
        unsafe {
            pg_sys::JsonbIteratorNext(
                &raw mut self.iterator,
                &raw mut self.current.raw,
                skip_nested,
            )
        }
    }
}

#[derive(Clone, Copy)]
pub struct Object<'a>(Container<'a>);

impl<'a> Object<'a> {
    pub fn get(self, key: &[u8]) -> Option<Value<'a>> {
        let mut key = Value::string(key).into_raw();
        // SAFETY: the container is live, and `key` is a string that is only read.
        unsafe {
            Container::found(pg_sys::findJsonbValueFromContainer(
                self.0.raw,
                pg_sys::JB_FOBJECT,
                &raw mut key,
            ))
        }
    }

    /// About how much memory pushing the content to a builder takes. Strings and
    /// numbers are borrowed until the document is finished, but nested containers are
    /// unpacked.
    pub fn unpacked_size(self) -> usize {
        let mut walk = Walk::new(self.0);
        let mut tokens = 0;
        while walk.next_token(false) != pg_sys::JsonbIteratorToken::WJB_DONE {
            tokens += 1;
        }
        tokens * size_of::<pg_sys::JsonbPair>()
    }

    pub fn iter(self) -> impl Iterator<Item = (&'a [u8], Value<'a>)> {
        let mut walk = self.0.walk();
        std::iter::from_fn(move || {
            if walk.advance() != pg_sys::JsonbIteratorToken::WJB_KEY {
                return None;
            }
            let Kind::String(key) = walk.current.kind() else {
                unreachable!("object keys are strings");
            };
            walk.advance();
            Some((key, walk.current))
        })
    }
}

#[derive(Clone, Copy)]
pub struct Array<'a>(Container<'a>);

impl<'a> Array<'a> {
    pub fn iter(self) -> impl Iterator<Item = Value<'a>> {
        let mut walk = self.0.walk();
        std::iter::from_fn(move || {
            (walk.advance() == pg_sys::JsonbIteratorToken::WJB_ELEM).then_some(walk.current)
        })
    }
}

impl RawJsonb {
    /// The whole document as a value.
    pub fn root(&self) -> Value<'_> {
        let mut raw = pg_sys::JsonbValue::default();
        // SAFETY: a `RawJsonb` points to a live, detoasted document.
        let (root, is_scalar) = unsafe {
            pg_sys::JsonbToJsonbValue(self.as_ptr(), &raw mut raw);
            let header = (*raw.val.binary.data).header;
            (Value::from_raw(raw), header & pg_sys::JB_FSCALAR != 0)
        };
        match root.kind() {
            // A lone scalar is stored as an array of one element, with a flag.
            Kind::Array(array) if is_scalar => array.iter().next().expect("one element"),
            _ => root,
        }
    }

    /// The document as an object. Raises an error naming the argument if it is not.
    pub fn require_object(&self, argument: &str) -> Object<'_> {
        let root = self.root();
        root.as_object().unwrap_or_else(|| {
            error!(
                "{} argument must be a JSONB object, got: {}",
                argument,
                root.type_name()
            )
        })
    }
}

/// Text from a document as a string. The database is UTF-8, so it always is one.
pub fn as_utf8(text: &[u8]) -> &str {
    std::str::from_utf8(text).unwrap_or_else(|e| error!("invalid UTF-8 in jsonb string: {}", e))
}

/// Raise an error if the stack is nearly used up.
///
/// Every function that recurses into a document calls this at each level. Their
/// limits on nesting keep them within the default `max_stack_depth`, but not within
/// what is left of it when they are called from deep inside a query.
pub fn check_stack_depth() {
    // SAFETY: it only compares the stack pointer with a limit.
    unsafe { pg_sys::check_stack_depth() }
}

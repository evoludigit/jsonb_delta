//! Building a document piece by piece.

use std::marker::PhantomData;

use pgrx::pg_sys;
use pgrx::pg_sys::JsonbIteratorToken as Token;

use super::datum::RawJsonb;
use super::value::{Object, Value};

/// A container that has been opened and not yet closed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Open {
    /// An object that expects a key or its end.
    Object,
    /// An object that expects the value of the key just given.
    ObjectValue,
    Array,
}

/// A document under construction, which borrows what is pushed for `'a`.
///
/// `pushJsonbValue` corrupts memory if pieces arrive in an order that makes no
/// document. The builder keeps track and panics instead, so its methods are safe.
///
/// Up to PostgreSQL 18, `pushJsonbValue` takes a `JsonbParseState **` and returns
/// the value built so far. PostgreSQL 19 replaced both with a caller-owned
/// `JsonbInState`, whose `result` holds the finished value.
///
/// Moving a builder is sound on every version: PostgreSQL keeps pointers to the
/// parse states it allocates, never to the field that the builder holds.
pub struct Builder<'a> {
    #[cfg(not(feature = "pg19"))]
    state: *mut pg_sys::JsonbParseState,
    #[cfg(not(feature = "pg19"))]
    result: *mut pg_sys::JsonbValue,
    #[cfg(feature = "pg19")]
    state: pg_sys::JsonbInState,
    open: Vec<Open>,
    borrowed: PhantomData<&'a ()>,
}

impl<'a> Builder<'a> {
    /// An empty builder, which allocates in the current memory context.
    pub fn new() -> Self {
        Self {
            #[cfg(not(feature = "pg19"))]
            state: std::ptr::null_mut(),
            #[cfg(not(feature = "pg19"))]
            result: std::ptr::null_mut(),
            // PostgreSQL requires a zeroed state: a NULL `outcontext` builds in
            // `CurrentMemoryContext`, a NULL `escontext` throws errors, and a false
            // `unique_keys` lets the last of duplicate keys win, as before PG19.
            #[cfg(feature = "pg19")]
            state: pg_sys::JsonbInState::default(),
            open: Vec::new(),
            borrowed: PhantomData,
        }
    }

    pub fn begin_object(&mut self) {
        self.begin(Open::Object, Token::WJB_BEGIN_OBJECT);
    }

    pub fn end_object(&mut self) {
        self.end(Open::Object, Token::WJB_END_OBJECT);
    }

    pub fn begin_array(&mut self) {
        self.begin(Open::Array, Token::WJB_BEGIN_ARRAY);
    }

    pub fn end_array(&mut self) {
        self.end(Open::Array, Token::WJB_END_ARRAY);
    }

    /// Push a key of the open object. If a key is pushed twice, the last value wins.
    #[inline]
    pub fn key(&mut self, key: &'a [u8]) {
        let top = self.open.last_mut().expect("a key needs an open object");
        assert_eq!(*top, Open::Object, "a key where a value is expected");
        *top = Open::ObjectValue;
        let mut raw = Value::string(key).into_raw();
        // SAFETY: an object is open and expects a key, which `Value::string` makes.
        unsafe { self.push(Token::WJB_KEY, &raw mut raw) }
    }

    /// Push an element of the open array, or the value of the key just pushed.
    #[inline]
    pub fn value(&mut self, value: Value<'a>) {
        let token = match self.open.last_mut() {
            Some(Open::Array) => Token::WJB_ELEM,
            Some(top @ Open::ObjectValue) => {
                *top = Open::Object;
                Token::WJB_VALUE
            }
            _ => panic!("a value where none is expected"),
        };
        let mut raw = value.into_raw();
        // SAFETY: the open container expects this token.
        unsafe { self.push(token, &raw mut raw) }
    }

    /// Push every key and value of `object` into the open object.
    pub fn pairs(&mut self, object: Object<'a>) {
        for (key, value) in object.iter() {
            self.key(key);
            self.value(value);
        }
    }

    /// Push `base` with the keys of `updates` added or replaced, as `||` does.
    pub fn merged(&mut self, base: Object<'a>, updates: Object<'a>) {
        self.begin_object();
        self.pairs(base);
        self.pairs(updates);
        self.end_object();
    }

    /// The finished document.
    pub fn finish(self) -> RawJsonb {
        assert!(self.open.is_empty(), "a container is still open");
        #[cfg(not(feature = "pg19"))]
        let result = self.result;
        #[cfg(feature = "pg19")]
        let result = self.state.result;
        assert!(!result.is_null(), "nothing was built");
        // SAFETY: closing the outermost container set `result` to the whole value,
        // and everything it borrows lives for `'a`.
        unsafe { RawJsonb::from_value(result) }
    }

    fn begin(&mut self, container: Open, token: Token::Type) {
        match self.open.last_mut() {
            // Only one value can be the outermost.
            None => assert!(self.is_unused(), "the document is already complete"),
            Some(Open::Array) => {}
            Some(top @ Open::ObjectValue) => *top = Open::Object,
            Some(Open::Object) => panic!("a container where a key is expected"),
        }
        self.open.push(container);
        // SAFETY: a container may start here.
        unsafe { self.push(token, std::ptr::null_mut()) }
    }

    fn end(&mut self, container: Open, token: Token::Type) {
        assert_eq!(self.open.pop(), Some(container), "nothing to close here");
        // SAFETY: this container is the innermost one that is open.
        unsafe { self.push(token, std::ptr::null_mut()) }
    }

    const fn is_unused(&self) -> bool {
        #[cfg(not(feature = "pg19"))]
        return self.result.is_null();
        #[cfg(feature = "pg19")]
        return self.state.result.is_null();
    }

    /// # Safety
    ///
    /// The container that is open must expect `token`. For a key, a value or an
    /// element, `value` must point to one that borrows for `'a`; else it is null.
    #[inline]
    unsafe fn push(&mut self, token: Token::Type, value: *mut pg_sys::JsonbValue) {
        // SAFETY: the caller vouches for both. PostgreSQL copies `value`.
        #[cfg(not(feature = "pg19"))]
        unsafe {
            self.result = pg_sys::pushJsonbValue(&raw mut self.state, token, value);
        }
        // SAFETY: as above.
        #[cfg(feature = "pg19")]
        unsafe {
            pg_sys::pushJsonbValue(&raw mut self.state, token, value);
        }
    }
}

/// PostgreSQL itself does not check any of this, so each must be caught here.
#[cfg(any(test, feature = "pg_test"))]
#[pgrx::pg_schema]
mod tests {
    use super::*;
    use pgrx::prelude::*;

    #[pg_test(error = "a key needs an open object")]
    fn a_key_outside_an_object_raises() {
        Builder::new().key(b"k");
    }

    #[pg_test(error = "a value where none is expected")]
    fn a_value_without_a_key_raises() {
        let mut out = Builder::new();
        out.begin_object();
        out.value(Value::null());
    }

    #[pg_test(error = "a container where a key is expected")]
    fn a_container_without_a_key_raises() {
        let mut out = Builder::new();
        out.begin_object();
        out.begin_array();
    }

    #[pg_test(error = "a container is still open")]
    fn an_unfinished_document_raises() {
        let mut out = Builder::new();
        out.begin_array();
        out.finish();
    }

    #[pg_test(error = "nothing was built")]
    fn an_empty_document_raises() {
        Builder::new().finish();
    }

    #[pg_test(error = "the document is already complete")]
    fn a_second_document_raises() {
        let mut out = Builder::new();
        out.begin_array();
        out.end_array();
        out.begin_array();
    }

    #[pg_test]
    fn closing_the_wrong_container_raises() {
        let closed = std::panic::catch_unwind(|| {
            let mut out = Builder::new();
            out.begin_array();
            out.end_object();
        });
        assert!(closed.is_err());
    }
}

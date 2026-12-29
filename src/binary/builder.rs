//! Building a jsonb document token by token.

use super::value::next_token;
use pgrx::pg_sys;

/// PostgreSQL's in-progress jsonb construction state, behind one interface for
/// every supported major version.
///
/// Up to PostgreSQL 18, `pushJsonbValue` takes a `JsonbParseState **` and returns
/// the value built so far. PostgreSQL 19 replaced both with a caller-owned
/// `JsonbInState`, whose `result` holds the finished value. The rest of this
/// module only pushes tokens and asks for the finished value.
///
/// Moving a builder between pushes is sound on every major: PostgreSQL keeps
/// pointers to the palloc'd parse-state stack, never to the `JsonbInState` (or
/// the `JsonbParseState *`) that the builder holds by value.
pub(super) struct JsonbBuilder {
    #[cfg(not(feature = "pg19"))]
    state: *mut pg_sys::JsonbParseState,
    #[cfg(not(feature = "pg19"))]
    last: *mut pg_sys::JsonbValue,
    #[cfg(feature = "pg19")]
    state: pg_sys::JsonbInState,
}

impl JsonbBuilder {
    /// An empty builder that allocates in `CurrentMemoryContext`.
    #[cfg(not(feature = "pg19"))]
    pub(super) const fn new() -> Self {
        Self {
            state: std::ptr::null_mut(),
            last: std::ptr::null_mut(),
        }
    }

    /// An empty builder that allocates in `CurrentMemoryContext`.
    #[cfg(feature = "pg19")]
    pub(super) fn new() -> Self {
        // PostgreSQL requires a zeroed state: a NULL `outcontext` builds in
        // `CurrentMemoryContext`, a NULL `escontext` throws errors, and a false
        // `unique_keys` resolves duplicate keys last-wins, as before PG19.
        Self {
            state: pg_sys::JsonbInState::default(),
        }
    }

    /// Push one token, as `pushJsonbValue` does.
    ///
    /// # Safety
    ///
    /// `value` must be null or point to a `JsonbValue` that is valid for the
    /// call, and the tokens must nest as `pushJsonbValue` requires.
    #[inline]
    pub(super) unsafe fn push(
        &mut self,
        token: pg_sys::JsonbIteratorToken::Type,
        value: *mut pg_sys::JsonbValue,
    ) {
        #[cfg(not(feature = "pg19"))]
        {
            self.last = unsafe { pg_sys::pushJsonbValue(&raw mut self.state, token, value) };
        }
        #[cfg(feature = "pg19")]
        unsafe {
            pg_sys::pushJsonbValue(&raw mut self.state, token, value);
        }
    }

    /// The finished value, once the outermost container has been closed.
    ///
    /// Panics (raising an ERROR) if the pushes did not close every container
    /// they opened, which would be a bug in this module.
    pub(super) fn finish(self) -> *mut pg_sys::JsonbValue {
        // Before PG19 the stack is empty (null) once the outermost container
        // closes, and that last push returned the finished value.
        #[cfg(not(feature = "pg19"))]
        let result = if self.state.is_null() {
            self.last
        } else {
            std::ptr::null_mut()
        };
        #[cfg(feature = "pg19")]
        let result = self.state.result;
        assert!(!result.is_null(), "unbalanced jsonb construction");
        result
    }
}

/// Copy every key/value pair of an object container into `state`.
///
/// `skipNested` is true, so a nested object or array arrives as a single
/// `jbvBinary` value pointing into the source document and is pushed through
/// without being walked. That is what makes this shallow merge O(top-level keys)
/// rather than O(document).
///
/// # Safety
///
/// `container` must point to a valid jsonb object container that outlives the
/// call, and `state` must be positioned inside an object.
pub(super) unsafe fn push_object_pairs(
    container: *mut pg_sys::JsonbContainer,
    state: &mut JsonbBuilder,
) {
    unsafe {
        let mut it = pg_sys::JsonbIteratorInit(container);
        let mut v = std::mem::zeroed::<pg_sys::JsonbValue>();

        // Consume the opening WJB_BEGIN_OBJECT.
        next_token(&raw mut it, &raw mut v);

        loop {
            let tok = next_token(&raw mut it, &raw mut v);
            if tok != pg_sys::JsonbIteratorToken::WJB_KEY {
                break;
            }
            state.push(pg_sys::JsonbIteratorToken::WJB_KEY, &raw mut v);

            next_token(&raw mut it, &raw mut v);
            state.push(pg_sys::JsonbIteratorToken::WJB_VALUE, &raw mut v);
        }
    }
}

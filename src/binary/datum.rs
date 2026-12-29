//! SQL arguments and results in the form `PostgreSQL` stores them.

use pgrx::pg_sys;
use pgrx::prelude::*;
use pgrx::PgMemoryContexts;

/// A `jsonb` document as `PostgreSQL` stores it.
///
/// Invariant: the pointer is to a complete, detoasted `jsonb` that lives until the
/// call of the SQL function ends.
pub struct RawJsonb(*mut pg_sys::Jsonb);

/// Raise an error unless the database uses UTF-8, which the text in every document
/// is taken to be. Without this, the functions could store text that is not valid.
fn require_utf8() {
    // SAFETY: reads a setting that is fixed for the connection.
    let encoding = unsafe { pg_sys::GetDatabaseEncoding() };
    if u32::try_from(encoding) != Ok(pg_sys::pg_enc::PG_UTF8) {
        ereport!(
            ERROR,
            PgSqlErrorCode::ERRCODE_FEATURE_NOT_SUPPORTED,
            "jsonb_delta requires a database whose encoding is UTF8"
        );
    }
}

// Creating the extension fails where its functions would, rather than succeeding and
// leaving the first call to fail. The upgrade script does the same.
extension_sql!(
    "SELECT jsonb_merge_shallow('{}', '{}');",
    name = "require_utf8",
    finalize,
);

impl RawJsonb {
    pub const fn as_ptr(&self) -> *mut pg_sys::Jsonb {
        self.0
    }

    /// The document made of `value`, in the current memory context.
    ///
    /// # Safety
    ///
    /// `value` must point to a value whose parts are all live.
    pub unsafe fn from_value(value: *mut pg_sys::JsonbValue) -> Self {
        // SAFETY: the caller vouches for `value`, which is copied.
        Self(unsafe { pg_sys::JsonbValueToJsonb(value) })
    }

    /// A detoasted copy of a `jsonb` datum, in the current memory context.
    ///
    /// # Safety
    ///
    /// `datum` must be a `jsonb` that is not null.
    unsafe fn copied_from(datum: pg_sys::Datum) -> Self {
        require_utf8();
        // SAFETY: the caller vouches for `datum`. Unlike `pg_detoast_datum`, this
        // always allocates, so the copy shares no memory with it.
        let copy = unsafe { pg_sys::pg_detoast_datum_copy(datum.cast_mut_ptr()) };
        Self(copy.cast())
    }
}

/// Memory for work whose only result is a document.
pub struct Scratch(PgMemoryContexts);

impl Scratch {
    pub fn new() -> Self {
        Self(PgMemoryContexts::new("jsonb_delta scratch"))
    }

    /// Call `work` and copy the document it returns to the current memory context.
    /// Everything else it allocated is freed, so `work` must not keep any of it.
    pub fn run(&mut self, work: impl FnOnce() -> Option<RawJsonb>) -> Option<RawJsonb> {
        // SAFETY: the context is this one's own. `work` keeps nothing it allocated.
        let result = unsafe { self.0.switch_to(|_| work()) };
        // SAFETY: a `RawJsonb` points to a complete document.
        let copy =
            result.map(|made| unsafe { RawJsonb::copied_from(pg_sys::Datum::from(made.as_ptr())) });
        // SAFETY: the result has been copied, and nothing else is left in use.
        unsafe { self.0.reset() };
        copy
    }
}

impl FromDatum for RawJsonb {
    // `from_polymorphic_datum` hands out a pointer into the Datum when it is
    // already detoasted, so the safe accessors in this module read the Datum's
    // memory. pgrx therefore needs the copying path below wherever a value may
    // outlive its source, such as an array element or a heap tuple attribute.
    const POINTS_INTO_DATUM: bool = true;

    unsafe fn from_polymorphic_datum(
        datum: pg_sys::Datum,
        is_null: bool,
        _: pg_sys::Oid,
    ) -> Option<Self> {
        if is_null {
            return None;
        }
        require_utf8();
        // SAFETY: the caller vouches for `datum`. Not `pg_detoast_datum_packed`:
        // that may leave a header of 1 byte, and `Jsonb` has one of 4.
        let detoasted = unsafe { pg_sys::pg_detoast_datum(datum.cast_mut_ptr()) };
        Some(Self(detoasted.cast()))
    }

    unsafe fn from_datum_in_memory_context(
        mut memory_context: PgMemoryContexts,
        datum: pg_sys::Datum,
        is_null: bool,
        _: pg_sys::Oid,
    ) -> Option<Self> {
        if is_null {
            return None;
        }
        // SAFETY: the caller vouches for `datum`.
        memory_context.switch_to(|_| Some(unsafe { Self::copied_from(datum) }))
    }
}

// SAFETY: this is what lets `RawJsonb` be an array element (`Array<RawJsonb>`).
// `As<'src>` does not name `'src`, so the trait requires that the value not let
// safe code read the source Datum's memory: arrays hand out elements that can
// outlive the array. Each element is therefore a detoasted copy of its own.
unsafe impl pgrx::datum::UnboxDatum for RawJsonb {
    type As<'src> = Self;
    unsafe fn unbox<'src>(d: pgrx::datum::Datum<'src>) -> Self::As<'src>
    where
        Self: 'src,
    {
        // SAFETY: the caller vouches for `d`.
        unsafe { Self::copied_from(d.sans_lifetime()) }
    }
}

impl IntoDatum for RawJsonb {
    fn into_datum(self) -> Option<pg_sys::Datum> {
        Some(pg_sys::Datum::from(self.0))
    }

    fn type_oid() -> pg_sys::Oid {
        pg_sys::JSONBOID
    }
}

// `RawJsonb` is a `*mut Jsonb`, which is exactly what a `jsonb` Datum is. `jsonb`
// is a built-in type, so the macro marks it as external to this extension.
impl_sql_translatable!(RawJsonb, "jsonb");

// pgrx generates the C entry point from these two traits. Both are normally
// supplied by macros private to pgrx, so they are written out here; each simply
// defers to the `FromDatum` / `IntoDatum` impls above, exactly as pgrx's own
// `argue_from_datum!` and `impl_repackage_into_datum!` do for `JsonB`.
//
// SAFETY: the datum handed over is of the SQL type declared in
// `SqlTranslatable`, which holds because both sides say `jsonb`.
unsafe impl<'fcx> pgrx::callconv::ArgAbi<'fcx> for RawJsonb {
    unsafe fn unbox_arg_unchecked(arg: pgrx::callconv::Arg<'_, 'fcx>) -> Self {
        let index = arg.index();
        // SAFETY: the caller vouches for `arg`.
        unsafe {
            arg.unbox_arg_using_from_datum()
                .unwrap_or_else(|| panic!("argument {index} must not be null"))
        }
    }
}

// SAFETY: as above.
unsafe impl pgrx::callconv::BoxRet for RawJsonb {
    unsafe fn box_into<'fcx>(
        self,
        fcinfo: &mut pgrx::callconv::FcInfo<'fcx>,
    ) -> pgrx::datum::Datum<'fcx> {
        match self.into_datum() {
            // SAFETY: `datum` was made for the declared type just now.
            Some(datum) => unsafe { fcinfo.return_raw_datum(datum) },
            None => fcinfo.return_null(),
        }
    }
}

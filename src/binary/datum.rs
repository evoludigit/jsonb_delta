//! SQL arguments and results in the form `PostgreSQL` stores them.

use pgrx::pg_sys;
use pgrx::prelude::*;
use pgrx::PgMemoryContexts;

/// A `jsonb` argument kept in `PostgreSQL`'s binary form.
///
/// Deliberately does *not* implement `Deref` to `serde_json::Value`: the entire
/// point is that the document is never materialized.
pub struct RawJsonb(pub(super) *mut pg_sys::Jsonb);

impl RawJsonb {
    /// The container at the root of the document.
    pub(super) fn container(&self) -> *mut pg_sys::JsonbContainer {
        // Reason: `self.0` came from `pg_detoast_datum` in `from_polymorphic_datum`
        // and is a fully detoasted, aligned `Jsonb`, so `root` is in bounds.
        unsafe { &raw mut (*self.0).root }
    }
}

impl RawJsonb {
    /// A detoasted copy of a `jsonb` Datum, allocated in `CurrentMemoryContext`, that
    /// shares no memory with the Datum it came from.
    ///
    /// # Safety
    /// `datum` must be a non-null `jsonb` Datum.
    unsafe fn copied_from(datum: pg_sys::Datum) -> Self {
        // Reason: `pg_detoast_datum_copy` always pallocs a fresh, fully detoasted
        // varlena with a 4-byte header, unlike `pg_detoast_datum`, which returns
        // its input unchanged when it is already detoasted.
        let copy = unsafe { pg_sys::pg_detoast_datum_copy(datum.cast_mut_ptr()) };
        Self(copy.cast())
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
        // `pg_detoast_datum` rather than `..._packed`: the packed form may carry a
        // 1-byte varlena header, and the `Jsonb` layout assumes the 4-byte one.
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
        memory_context.switch_to(|_| Some(unsafe { Self::copied_from(datum) }))
    }
}

// Reason: this is what lets `RawJsonb` be an array element (`Array<RawJsonb>`).
// `As<'src>` does not name `'src`, so the trait requires that the value not let
// safe code read the source Datum's memory: arrays hand out elements that can
// outlive the array. Each element is therefore a detoasted copy of its own.
unsafe impl pgrx::datum::UnboxDatum for RawJsonb {
    type As<'src> = Self;
    unsafe fn unbox<'src>(d: pgrx::datum::Datum<'src>) -> Self::As<'src>
    where
        Self: 'src,
    {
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
// Reason: `unsafe impl` is required by the traits themselves. The obligation is
// that the datum handed over really is of the SQL type declared in
// `SqlTranslatable`, which holds because both sides say `jsonb`.
unsafe impl<'fcx> pgrx::callconv::ArgAbi<'fcx> for RawJsonb {
    unsafe fn unbox_arg_unchecked(arg: pgrx::callconv::Arg<'_, 'fcx>) -> Self {
        let index = arg.index();
        unsafe {
            arg.unbox_arg_using_from_datum()
                .unwrap_or_else(|| panic!("argument {index} must not be null"))
        }
    }
}

unsafe impl pgrx::callconv::BoxRet for RawJsonb {
    unsafe fn box_into<'fcx>(
        self,
        fcinfo: &mut pgrx::callconv::FcInfo<'fcx>,
    ) -> pgrx::datum::Datum<'fcx> {
        match self.into_datum() {
            Some(datum) => unsafe { fcinfo.return_raw_datum(datum) },
            None => fcinfo.return_null(),
        }
    }
}

/// A `text` result whose bytes are already in the database encoding.
///
/// Returning a Rust `String` would store its UTF-8 bytes as they are, which is
/// wrong in a database with another encoding.
pub(super) struct ServerText(*mut pg_sys::text);

impl ServerText {
    /// Copy `bytes`, which must be valid in the database encoding, into a `text`.
    pub(super) fn new(bytes: &[u8]) -> Self {
        let len = i32::try_from(bytes.len()).unwrap_or_else(|_| error!("text is too long"));
        // Reason: `bytes` is a live slice of `len` bytes, and is copied.
        Self(unsafe { pg_sys::cstring_to_text_with_len(bytes.as_ptr().cast(), len) })
    }
}

impl IntoDatum for ServerText {
    fn into_datum(self) -> Option<pg_sys::Datum> {
        Some(pg_sys::Datum::from(self.0))
    }

    fn type_oid() -> pg_sys::Oid {
        pg_sys::TEXTOID
    }
}

impl_sql_translatable!(ServerText, "TEXT");

// Reason: the datum handed over is the `text` built in `new`, as declared to SQL.
unsafe impl pgrx::callconv::BoxRet for ServerText {
    unsafe fn box_into<'fcx>(
        self,
        fcinfo: &mut pgrx::callconv::FcInfo<'fcx>,
    ) -> pgrx::datum::Datum<'fcx> {
        match self.into_datum() {
            Some(datum) => unsafe { fcinfo.return_raw_datum(datum) },
            None => fcinfo.return_null(),
        }
    }
}

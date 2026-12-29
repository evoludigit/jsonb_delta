//! Text between the encoding of the database and UTF-8.

use std::borrow::Cow;
use std::ffi::{c_int, CStr};
use std::sync::OnceLock;

use pgrx::pg_sys;
use pgrx::prelude::*;

/// `PG_UTF8` in the type `PostgreSQL`'s conversion functions take.
#[allow(
    clippy::cast_possible_wrap,
    reason = "the constant is 6, and const contexts have no fallible conversion"
)]
const UTF8: c_int = pg_sys::pg_enc::PG_UTF8 as c_int;

fn database_is_utf8() -> bool {
    static IS_UTF8: OnceLock<bool> = OnceLock::new();
    // SAFETY: reads a setting that is fixed while the server process lives.
    *IS_UTF8.get_or_init(|| unsafe { pg_sys::GetDatabaseEncoding() } == UTF8)
}

/// `text` from the database as UTF-8. Raises an error if it has no such form.
pub fn to_utf8(text: &[u8]) -> Cow<'_, str> {
    let converted = if database_is_utf8() {
        text
    } else {
        convert(text, pg_sys::pg_server_to_any)
    };
    std::str::from_utf8(converted)
        .unwrap_or_else(|e| error!("invalid UTF-8 in jsonb string: {}", e))
        .into()
}

/// `text` in the encoding of the database. Raises an error for characters that it
/// does not have.
pub fn from_utf8(text: &str) -> &[u8] {
    if text.is_ascii() || database_is_utf8() {
        text.as_bytes()
    } else {
        convert(text.as_bytes(), pg_sys::pg_any_to_server)
    }
}

type Conversion = unsafe fn(*const std::ffi::c_char, c_int, c_int) -> *mut std::ffi::c_char;

/// Convert `text` from or to UTF-8, into the current memory context if it changes.
fn convert(text: &[u8], conversion: Conversion) -> &[u8] {
    let from = text.as_ptr().cast();
    let len = c_int::try_from(text.len()).unwrap_or_else(|_| error!("text is too long"));
    // SAFETY: `from` points to `len` bytes. The result is either `from` itself or a
    // new string that ends with a zero byte.
    unsafe {
        let to = conversion(from, len, UTF8);
        if std::ptr::eq(to, from) {
            text
        } else {
            CStr::from_ptr(to).to_bytes()
        }
    }
}

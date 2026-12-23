use std::ops::Deref;

use widestring::{U16CStr, U16CString};
use windows::Win32::Foundation::E_INVALIDARG;

use crate::Error;

/// A name passed to DbgModel. Use `&str` or `&String` for UTF-8, or
/// [`w!`](crate::w) and `&U16CStr` to borrow a pre-encoded name directly.
/// For a `String` behind a borrow guard, pass `guard.as_str()`.
/// UTF-8 names may have a trailing NUL but not an interior NUL.
#[derive(Clone, Copy)]
pub enum Name<'a> {
    /// A Rust string.
    Utf8(&'a str),
    /// A NUL-terminated wide string.
    Wide(&'a U16CStr),
}

impl<'a> From<&'a str> for Name<'a> {
    fn from(value: &'a str) -> Self {
        Self::Utf8(value)
    }
}

impl<'a> From<&'a String> for Name<'a> {
    fn from(value: &'a String) -> Self {
        Self::Utf8(value)
    }
}

impl<'a> From<&'a U16CStr> for Name<'a> {
    fn from(value: &'a U16CStr) -> Self {
        Self::Wide(value)
    }
}

impl<'a> From<&'a U16CString> for Name<'a> {
    fn from(value: &'a U16CString) -> Self {
        Self::Wide(value)
    }
}

const INLINE_UNITS: usize = 64;

pub(crate) enum Wide<'a> {
    Borrowed(&'a U16CStr),
    Inline([u16; INLINE_UNITS]),
    Owned(U16CString),
}

impl Deref for Wide<'_> {
    type Target = U16CStr;

    fn deref(&self) -> &U16CStr {
        match self {
            Self::Borrowed(text) => text,
            Self::Inline(buffer) => {
                U16CStr::from_slice_truncate(buffer).expect("inline name always has a terminator")
            }
            Self::Owned(text) => text,
        }
    }
}

pub(crate) fn wide<'a>(value: impl Into<Name<'a>>) -> Result<Wide<'a>, Error> {
    let text = match value.into() {
        Name::Wide(text) => return Ok(Wide::Borrowed(text)),
        Name::Utf8(text) => text,
    };
    let invalid = || Error::new(E_INVALIDARG, "string contains an interior NUL character");
    // Like U16CString::from_str, accept an explicit final terminator.
    let text = text.strip_suffix('\0').unwrap_or(text);
    if text.as_bytes().contains(&0) {
        return Err(invalid());
    }
    // UTF-8 byte length bounds the number of UTF-16 code units.
    if text.len() >= INLINE_UNITS {
        let mut units = Vec::with_capacity(text.len() + 1);
        units.extend(text.encode_utf16());
        units.push(0);
        return U16CString::from_vec(units)
            .map(Wide::Owned)
            .map_err(|_| invalid());
    }
    let mut buffer = [0; INLINE_UNITS];
    for (slot, unit) in buffer.iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
    Ok(Wide::Inline(buffer))
}

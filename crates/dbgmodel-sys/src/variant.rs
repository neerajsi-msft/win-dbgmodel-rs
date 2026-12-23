use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{E_OUTOFMEMORY, VARIANT_BOOL};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_BSTR, VT_EMPTY, VT_I1,
    VT_I2, VT_I4, VT_I8, VT_INT, VT_R4, VT_R8, VT_UI1, VT_UI2, VT_UI4, VT_UI8, VT_UINT, VT_UNKNOWN,
};
use windows_core::{IUnknown, BSTR};

use crate::error::{invalid_argument, required};

/// Encodes UTF-8 directly into an owned BSTR, preserving embedded NULs.
pub fn bstr_from_str(text: &str) -> windows_core::Result<BSTR> {
    // The projected SysAllocStringLen takes a slice, so it cannot request
    // a nonempty allocation with a null source.
    windows_core::link!("oleaut32.dll" "system" fn SysAllocStringLen(source: *const u16, len: u32) -> *mut u16);

    if text.is_empty() {
        return Ok(BSTR::new());
    }
    let len = text.encode_utf16().count();
    // The BSTR length prefix counts bytes, not UTF-16 code units.
    if len > (u32::MAX as usize / 2) || len > (isize::MAX as usize / 2) {
        return Err(invalid_argument());
    }
    // SAFETY: a null source requests space for `len` units plus a terminator.
    let buffer = unsafe { SysAllocStringLen(std::ptr::null(), len as u32) };
    if buffer.is_null() {
        return Err(E_OUTOFMEMORY.into());
    }
    for (index, unit) in text.encode_utf16().enumerate() {
        // SAFETY: the same immutable text yielded exactly `len` units above.
        unsafe { buffer.wrapping_add(index).write(unit) };
    }
    // SAFETY: the BSTR is fully initialized and ownership transfers once.
    Ok(unsafe { BSTR::from_raw(buffer) })
}

/// An owned copy of a DbgModel intrinsic value.
///
/// Strings retain their native UTF-16 BSTR representation. Interfaces hold
/// their own reference, so the value stays valid independently of its source.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Intrinsic {
    /// `VT_EMPTY`: no value.
    Empty,
    /// `VT_BOOL`.
    Bool(bool),
    /// `VT_I1`.
    I8(i8),
    /// `VT_I2`.
    I16(i16),
    /// `VT_I4` or `VT_INT`.
    I32(i32),
    /// `VT_I8`.
    I64(i64),
    /// `VT_UI1`.
    U8(u8),
    /// `VT_UI2`.
    U16(u16),
    /// `VT_UI4` or `VT_UINT`.
    U32(u32),
    /// `VT_UI8`.
    U64(u64),
    /// `VT_R4`.
    F32(f32),
    /// `VT_R8`.
    F64(f64),
    /// `VT_BSTR`, as an owned UTF-16 string.
    String(BSTR),
    /// `VT_UNKNOWN`, holding its own reference.
    Unknown(Option<IUnknown>),
    /// A VARIANT type this crate does not convert.
    Unsupported(VARENUM),
}

/// A borrowed view of an intrinsic value.
///
/// Strings are the BSTR's UTF-16 code units in place, and interfaces are
/// borrowed without an AddRef. Nothing outlives the VARIANT it was read from;
/// use [`IntrinsicRef::to_intrinsic`] to keep a value.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum IntrinsicRef<'a> {
    /// `VT_EMPTY`: no value.
    Empty,
    /// `VT_BOOL`.
    Bool(bool),
    /// `VT_I1`.
    I8(i8),
    /// `VT_I2`.
    I16(i16),
    /// `VT_I4` or `VT_INT`.
    I32(i32),
    /// `VT_I8`.
    I64(i64),
    /// `VT_UI1`.
    U8(u8),
    /// `VT_UI2`.
    U16(u16),
    /// `VT_UI4` or `VT_UINT`.
    U32(u32),
    /// `VT_UI8`.
    U64(u64),
    /// `VT_R4`.
    F32(f32),
    /// `VT_R8`.
    F64(f64),
    /// `VT_BSTR`, as the string's UTF-16 code units without the terminator.
    String(&'a [u16]),
    /// `VT_UNKNOWN`, borrowed without an AddRef.
    Unknown(Option<&'a IUnknown>),
    /// A VARIANT type this crate does not convert. Its payload was not read.
    Unsupported(VARENUM),
}

impl IntrinsicRef<'_> {
    /// Copies the value: a string is reallocated as a BSTR and an interface
    /// is AddRef'd.
    pub fn to_intrinsic(&self) -> Intrinsic {
        match *self {
            Self::Empty => Intrinsic::Empty,
            Self::Bool(value) => Intrinsic::Bool(value),
            Self::I8(value) => Intrinsic::I8(value),
            Self::I16(value) => Intrinsic::I16(value),
            Self::I32(value) => Intrinsic::I32(value),
            Self::I64(value) => Intrinsic::I64(value),
            Self::U8(value) => Intrinsic::U8(value),
            Self::U16(value) => Intrinsic::U16(value),
            Self::U32(value) => Intrinsic::U32(value),
            Self::U64(value) => Intrinsic::U64(value),
            Self::F32(value) => Intrinsic::F32(value),
            Self::F64(value) => Intrinsic::F64(value),
            Self::String(value) => Intrinsic::String(BSTR::from_wide(value)),
            Self::Unknown(value) => Intrinsic::Unknown(value.cloned()),
            Self::Unsupported(kind) => Intrinsic::Unsupported(kind),
        }
    }
}

/// A supported `ModelObject::intrinsic_as` target: `bool`, fixed-width
/// integers through 64 bits, `f32`, or `f64`.
pub trait IntrinsicScalar: sealed::Scalar {}

mod sealed {
    use super::{IntrinsicRef, VARENUM};

    pub trait Scalar: Sized {
        const VARTYPE: VARENUM;
        fn extract(value: IntrinsicRef<'_>) -> Option<Self>;
    }
}

macro_rules! scalar {
    ($ty:ty, $tag:ident, $variant:ident) => {
        impl IntrinsicScalar for $ty {}

        impl sealed::Scalar for $ty {
            const VARTYPE: VARENUM = $tag;

            fn extract(value: IntrinsicRef<'_>) -> Option<Self> {
                match value {
                    IntrinsicRef::$variant(value) => Some(value),
                    _ => None,
                }
            }
        }
    };
}

scalar!(bool, VT_BOOL, Bool);
scalar!(i8, VT_I1, I8);
scalar!(i16, VT_I2, I16);
scalar!(i32, VT_I4, I32);
scalar!(i64, VT_I8, I64);
scalar!(u8, VT_UI1, U8);
scalar!(u16, VT_UI2, U16);
scalar!(u32, VT_UI4, U32);
scalar!(u64, VT_UI8, U64);
scalar!(f32, VT_R4, F32);
scalar!(f64, VT_R8, F64);

/// A VARIANT whose payload this crate owns.
///
/// Dropping it clears the payload: windows-rs implements `Drop` for `VARIANT`
/// with `VariantClear`.
pub(crate) struct IntrinsicVariant(VARIANT);

impl IntrinsicVariant {
    /// Encodes a scalar or string value.
    ///
    /// Interface boxing uses the manager's kind-specific constructors.
    /// Empty and unsupported values have no encoding.
    pub(crate) fn encode(value: Intrinsic) -> windows_core::Result<Self> {
        let (vt, payload) = match value {
            Intrinsic::Bool(value) => (
                VT_BOOL,
                VARIANT_0_0_0 {
                    boolVal: VARIANT_BOOL(if value { -1 } else { 0 }),
                },
            ),
            Intrinsic::I8(value) => (VT_I1, VARIANT_0_0_0 { cVal: value }),
            Intrinsic::I16(value) => (VT_I2, VARIANT_0_0_0 { iVal: value }),
            Intrinsic::I32(value) => (VT_I4, VARIANT_0_0_0 { lVal: value }),
            Intrinsic::I64(value) => (VT_I8, VARIANT_0_0_0 { llVal: value }),
            Intrinsic::U8(value) => (VT_UI1, VARIANT_0_0_0 { bVal: value }),
            Intrinsic::U16(value) => (VT_UI2, VARIANT_0_0_0 { uiVal: value }),
            Intrinsic::U32(value) => (VT_UI4, VARIANT_0_0_0 { ulVal: value }),
            Intrinsic::U64(value) => (VT_UI8, VARIANT_0_0_0 { ullVal: value }),
            Intrinsic::F32(value) => (VT_R4, VARIANT_0_0_0 { fltVal: value }),
            Intrinsic::F64(value) => (VT_R8, VARIANT_0_0_0 { dblVal: value }),
            Intrinsic::String(value) => (
                VT_BSTR,
                VARIANT_0_0_0 {
                    bstrVal: ManuallyDrop::new(value),
                },
            ),
            Intrinsic::Empty | Intrinsic::Unknown(_) | Intrinsic::Unsupported(_) => {
                return Err(invalid_argument());
            }
        };
        Ok(Self::from_parts(vt, payload))
    }

    fn from_parts(vt: VARENUM, payload: VARIANT_0_0_0) -> Self {
        Self(VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: payload,
                }),
            },
        })
    }

    /// Takes ownership of a VARIANT returned by a call that transfers it.
    ///
    /// # Safety
    ///
    /// `value` must be initialized and its payload must be owned by the caller,
    /// so that clearing it exactly once is correct.
    pub(crate) unsafe fn adopt(value: VARIANT) -> Self {
        Self(value)
    }

    pub(crate) fn as_raw(&self) -> &VARIANT {
        &self.0
    }

    /// Borrows the value without copying its payload.
    pub(crate) fn view(&self) -> IntrinsicRef<'_> {
        // SAFETY: every constructor produces, or requires, an initialized
        // VARIANT whose tag matches its payload. The payload is owned by
        // `self`, which the borrow keeps alive and unmodified.
        unsafe { view_variant(&self.0) }
    }

    pub(crate) fn to_intrinsic(&self) -> Intrinsic {
        self.view().to_intrinsic()
    }

    pub(crate) fn decode_scalar<T: IntrinsicScalar>(&self) -> windows_core::Result<T> {
        // Check before view() normalizes VT_INT and VT_UINT to I32 and U32.
        // SAFETY: the initialized VARIANT's tag is valid for every payload.
        let tag = unsafe { self.0.Anonymous.Anonymous.vt };
        if tag != T::VARTYPE {
            return Err(invalid_argument());
        }
        T::extract(self.view()).ok_or_else(invalid_argument)
    }

    /// Moves out a `VT_BSTR` payload, rejecting any other tag.
    pub(crate) fn into_bstr(mut self) -> windows_core::Result<BSTR> {
        match self.take_pointer_intrinsic() {
            Some(Intrinsic::String(value)) => Ok(value),
            _ => Err(invalid_argument()),
        }
    }

    /// Moves out a non-null `VT_UNKNOWN` payload, rejecting any other tag.
    pub(crate) fn into_unknown(mut self) -> windows_core::Result<IUnknown> {
        match self.take_pointer_intrinsic() {
            Some(Intrinsic::Unknown(value)) => required(value),
            _ => Err(invalid_argument()),
        }
    }

    /// Moves an owned BSTR or interface payload out without copying it.
    ///
    /// Scalar payloads are copied. Unsupported payloads are described by
    /// their tag and then cleared when `self` is dropped.
    pub(crate) fn into_intrinsic(mut self) -> Intrinsic {
        if let Some(value) = self.take_pointer_intrinsic() {
            value
        } else {
            self.to_intrinsic()
        }
    }

    fn take_pointer_intrinsic(&mut self) -> Option<Intrinsic> {
        // SAFETY: this wrapper owns an initialized VARIANT with a matching
        // active payload.
        let inner = unsafe { &mut *self.0.Anonymous.Anonymous };
        let value = match inner.vt {
            VT_BSTR => {
                // SAFETY: the tag says the BSTR member is active.
                let slot = unsafe { &mut inner.Anonymous.bstrVal };
                // SAFETY: this VARIANT owns the BSTR, and the tag is reset to
                // VT_EMPTY below so it is never taken or freed again.
                let value = unsafe { ManuallyDrop::take(slot) };
                Some(Intrinsic::String(value))
            }
            VT_UNKNOWN => {
                // SAFETY: the tag says the interface member is active.
                let slot = unsafe { &mut inner.Anonymous.punkVal };
                // SAFETY: this VARIANT owns the reference, and the tag is
                // reset to VT_EMPTY below so it is never taken or released
                // again.
                let value = unsafe { ManuallyDrop::take(slot) };
                Some(Intrinsic::Unknown(value))
            }
            _ => None,
        };
        if value.is_some() {
            inner.vt = VT_EMPTY;
        }
        value
    }
}

/// Borrows a VARIANT's value for as long as the VARIANT reference lives.
///
/// # Safety
///
/// `value` must be initialized, with its tag describing the active payload,
/// and any BSTR or interface payload must stay valid and unmodified for `'a`.
#[allow(clippy::multiple_unsafe_ops_per_block)]
unsafe fn view_variant<'a>(value: &'a VARIANT) -> IntrinsicRef<'a> {
    // SAFETY: every union read below selects the member named by the tag, as
    // the caller guarantees. The BSTR and interface are borrowed in place;
    // nothing is copied, AddRef'd, freed or released.
    unsafe {
        let inner = &*value.Anonymous.Anonymous;
        let data = &inner.Anonymous;
        match inner.vt {
            VT_EMPTY => IntrinsicRef::Empty,
            VT_BOOL => IntrinsicRef::Bool(data.boolVal.0 != 0),
            VT_I1 => IntrinsicRef::I8(data.cVal),
            VT_I2 => IntrinsicRef::I16(data.iVal),
            VT_I4 => IntrinsicRef::I32(data.lVal),
            VT_INT => IntrinsicRef::I32(data.intVal),
            VT_I8 => IntrinsicRef::I64(data.llVal),
            VT_UI1 => IntrinsicRef::U8(data.bVal),
            VT_UI2 => IntrinsicRef::U16(data.uiVal),
            VT_UI4 => IntrinsicRef::U32(data.ulVal),
            VT_UINT => IntrinsicRef::U32(data.uintVal),
            VT_UI8 => IntrinsicRef::U64(data.ullVal),
            VT_R4 => IntrinsicRef::F32(data.fltVal),
            VT_R8 => IntrinsicRef::F64(data.dblVal),
            VT_BSTR => IntrinsicRef::String(&data.bstrVal),
            VT_UNKNOWN => IntrinsicRef::Unknown((*data.punkVal).as_ref()),
            other => IntrinsicRef::Unsupported(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};

    use super::*;

    #[test]
    fn typed_pointer_takes_reject_other_tags() {
        let string = IntrinsicVariant::encode(Intrinsic::String(BSTR::from("s"))).unwrap();
        assert_eq!(&*string.into_bstr().unwrap(), &*BSTR::from("s"));
        let number = IntrinsicVariant::encode(Intrinsic::U32(1)).unwrap();
        assert_eq!(number.into_unknown().unwrap_err().code(), E_INVALIDARG);
        let null = IntrinsicVariant::from_parts(
            VT_UNKNOWN,
            VARIANT_0_0_0 {
                punkVal: ManuallyDrop::new(None),
            },
        );
        assert_eq!(null.into_unknown().unwrap_err().code(), E_POINTER);
    }

    #[test]
    fn scalar_conversion_requires_the_requested_tag() {
        let value = IntrinsicVariant::encode(Intrinsic::I32(-42)).unwrap();
        assert_eq!(value.decode_scalar::<i32>().unwrap(), -42);
        assert_eq!(
            value.decode_scalar::<u32>().unwrap_err().code(),
            E_INVALIDARG
        );

        let alias = IntrinsicVariant::from_parts(VT_INT, VARIANT_0_0_0 { intVal: -42 });
        assert_eq!(
            alias.decode_scalar::<i32>().unwrap_err().code(),
            E_INVALIDARG
        );
    }

    #[test]
    fn encoded_values_round_trip() {
        for value in [
            Intrinsic::Bool(true),
            Intrinsic::I8(-8),
            Intrinsic::I16(-16),
            Intrinsic::I32(-32),
            Intrinsic::I64(-64),
            Intrinsic::U8(8),
            Intrinsic::U16(16),
            Intrinsic::U32(32),
            Intrinsic::U64(64),
            Intrinsic::F32(1.5),
            Intrinsic::F64(2.5),
            Intrinsic::String(BSTR::from("text")),
        ] {
            assert_eq!(
                IntrinsicVariant::encode(value.clone())
                    .unwrap()
                    .to_intrinsic(),
                value
            );
        }
    }

    #[test]
    fn owned_string_preserves_utf16_and_moves_through_variant() {
        let string = BSTR::from_wide(&[0x0041, 0xd800, 0x0042]);
        let pointer = string.as_ptr();
        let variant = IntrinsicVariant::encode(Intrinsic::String(string)).unwrap();

        match variant.into_intrinsic() {
            Intrinsic::String(value) => {
                assert_eq!(&*value, &[0x0041, 0xd800, 0x0042]);
                assert_eq!(value.as_ptr(), pointer);
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn owned_view_borrows_the_variants_string_in_place() {
        let variant = IntrinsicVariant::encode(Intrinsic::String(BSTR::from("owned"))).unwrap();
        let pointer = match variant.view() {
            IntrinsicRef::String(value) => value.as_ptr(),
            _ => unreachable!(),
        };
        match variant.view() {
            IntrinsicRef::String(value) => {
                assert_eq!(value.as_ptr(), pointer);
                assert_eq!(value, &*BSTR::from("owned"));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn values_without_an_encoding_are_rejected() {
        for value in [
            Intrinsic::Empty,
            Intrinsic::Unknown(None),
            Intrinsic::Unsupported(VARENUM(0x4000)),
        ] {
            assert!(IntrinsicVariant::encode(value).is_err());
        }
    }
}

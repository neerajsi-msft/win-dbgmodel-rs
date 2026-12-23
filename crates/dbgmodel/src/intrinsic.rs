use dbgmodel_sys::Intrinsic as SysIntrinsic;
use windows::Win32::Foundation::E_NOTIMPL;
use windows_core::BSTR;

use crate::{BoxObject, Error, Host, Object, UnboxObject};

/// An owned copy of an object's intrinsic value.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Intrinsic {
    /// No value. Boxes as a DbgModel no-value object.
    Empty,
    /// A boolean.
    Bool(bool),
    /// An `i8`.
    I8(i8),
    /// An `i16`.
    I16(i16),
    /// An `i32`.
    I32(i32),
    /// An `i64`.
    I64(i64),
    /// A `u8`.
    U8(u8),
    /// A `u16`.
    U16(u16),
    /// A `u32`.
    U32(u32),
    /// A `u64`.
    U64(u64),
    /// An `f32`.
    F32(f32),
    /// An `f64`.
    F64(f64),
    /// A string. Invalid UTF-16 is replaced with U+FFFD.
    String(String),
    /// A COM interface (for example a method or property accessor). Use the
    /// object itself, or `unchecked` interop, to work with it.
    Interface,
    /// A VARIANT type this crate does not convert.
    Unsupported(u16),
}

impl Intrinsic {
    pub(crate) fn from_sys(value: SysIntrinsic) -> Self {
        match value {
            SysIntrinsic::Empty => Self::Empty,
            SysIntrinsic::Bool(value) => Self::Bool(value),
            SysIntrinsic::I8(value) => Self::I8(value),
            SysIntrinsic::I16(value) => Self::I16(value),
            SysIntrinsic::I32(value) => Self::I32(value),
            SysIntrinsic::I64(value) => Self::I64(value),
            SysIntrinsic::U8(value) => Self::U8(value),
            SysIntrinsic::U16(value) => Self::U16(value),
            SysIntrinsic::U32(value) => Self::U32(value),
            SysIntrinsic::U64(value) => Self::U64(value),
            SysIntrinsic::F32(value) => Self::F32(value),
            SysIntrinsic::F64(value) => Self::F64(value),
            SysIntrinsic::String(value) => Self::String(String::from_utf16_lossy(&value)),
            SysIntrinsic::Unknown(_) => Self::Interface,
            SysIntrinsic::Unsupported(kind) => Self::Unsupported(kind.0),
            _ => Self::Unsupported(0),
        }
    }

    /// Converts a scalar or string value for boxing; `None` for values that
    /// cannot be boxed on their own.
    pub(crate) fn to_sys(&self) -> Option<SysIntrinsic> {
        Some(match self {
            Self::Empty => SysIntrinsic::Empty,
            Self::Bool(value) => SysIntrinsic::Bool(*value),
            Self::I8(value) => SysIntrinsic::I8(*value),
            Self::I16(value) => SysIntrinsic::I16(*value),
            Self::I32(value) => SysIntrinsic::I32(*value),
            Self::I64(value) => SysIntrinsic::I64(*value),
            Self::U8(value) => SysIntrinsic::U8(*value),
            Self::U16(value) => SysIntrinsic::U16(*value),
            Self::U32(value) => SysIntrinsic::U32(*value),
            Self::U64(value) => SysIntrinsic::U64(*value),
            Self::F32(value) => SysIntrinsic::F32(*value),
            Self::F64(value) => SysIntrinsic::F64(*value),
            Self::String(value) => SysIntrinsic::String(BSTR::from(value.as_str())),
            Self::Interface | Self::Unsupported(_) => return None,
        })
    }
}

impl BoxObject for Intrinsic {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        (&self).box_object(host)
    }
}

impl BoxObject for &Intrinsic {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        match self {
            Intrinsic::Empty => host.no_value(),
            Intrinsic::Interface => Err(Error::new(
                E_NOTIMPL,
                "interface intrinsics must be boxed with their DbgModel object kind",
            )),
            Intrinsic::Unsupported(kind) => Err(Error::new(
                E_NOTIMPL,
                format!("unsupported VARIANT type {kind}"),
            )),
            value => value
                .to_sys()
                .ok_or_else(|| Error::new(E_NOTIMPL, "unsupported intrinsic value"))
                .and_then(|value| host.intrinsic(&value)),
        }
    }
}

impl UnboxObject for Intrinsic {
    fn unbox_object(object: &Object) -> Result<Self, Error> {
        object.intrinsic()
    }
}

use widestring::U16CStr;
use windows::Win32::Foundation::E_INVALIDARG;
use windows_core::BSTR;

use crate::macro_support::{check_arity, unbox_argument};
use crate::{Error, Host, Intrinsic, Object, ObjectKind, ObjectRef};

/// Converts a Rust value into a DbgModel object using the supplied host.
///
/// Boxing consumes the value. Text can be borrowed as `&str`. For a debugger
/// handle, pass the owned [`Object`] or explicitly clone it to keep a reference.
///
/// ```compile_fail,E0277
/// fn borrowed(host: &dbgmodel::Host, object: &dbgmodel::Object) {
///     host.box_value(object).unwrap(); // use object.clone() instead
/// }
/// ```
pub trait BoxObject {
    /// Creates a DbgModel object holding this value.
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error>;
}

/// Extracts a Rust value from a DbgModel object.
///
/// Unboxing only reads the object's own value and never calls into the
/// engine, so it needs no host token.
pub trait UnboxObject: Sized {
    /// Reads a value of this type from `object`.
    fn unbox_object(object: &Object) -> Result<Self, Error>;
}

/// Extracts a member's arguments from DbgModel call arguments.
///
/// Implemented for tuples of [`UnboxObject`] values, which check the
/// argument count and decode directly from the borrowed slice, and for
/// `Vec<Object>`, which clones the handles to retain all arguments.
/// Mutating typed instance members receive their arguments this way so
/// that they are unboxed before the instance data is borrowed.
pub trait UnboxArguments: Sized {
    /// Unboxes `arguments` for the member named `member`.
    fn unbox_arguments(arguments: &[Object], member: &str) -> Result<Self, Error>;
}

impl UnboxArguments for Vec<Object> {
    fn unbox_arguments(arguments: &[Object], _member: &str) -> Result<Self, Error> {
        Ok(arguments.to_vec())
    }
}

macro_rules! unbox_tuple {
    ($count:literal $(, $name:ident $index:tt)*) => {
        impl<$($name: UnboxObject),*> UnboxArguments for ($($name,)*) {
            #[allow(unused_variables)]
            fn unbox_arguments(arguments: &[Object], member: &str) -> Result<Self, Error> {
                check_arity(arguments, $count, member)?;
                Ok(($(unbox_argument::<$name>(arguments, $index, member)?,)*))
            }
        }
    };
}

unbox_tuple!(0);
unbox_tuple!(1, A 0);
unbox_tuple!(2, A 0, B 1);
unbox_tuple!(3, A 0, B 1, C 2);
unbox_tuple!(4, A 0, B 1, C 2, D 3);
unbox_tuple!(5, A 0, B 1, C 2, D 3, E 4);
unbox_tuple!(6, A 0, B 1, C 2, D 3, E 4, F 5);
unbox_tuple!(7, A 0, B 1, C 2, D 3, E 4, F 5, G 6);
unbox_tuple!(8, A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);

impl Host<'_> {
    /// Boxes `value` into a DbgModel object.
    pub fn box_value<T: BoxObject>(&self, value: T) -> Result<Object, Error> {
        value.box_object(self)
    }
}

impl Object {
    /// Unboxes this object as a `T`.
    pub fn unbox<T: UnboxObject>(&self) -> Result<T, Error> {
        T::unbox_object(self)
    }
}

impl BoxObject for Object {
    fn box_object(self, _host: &Host<'_>) -> Result<Object, Error> {
        Ok(self)
    }
}

/// Boxes the bound object itself.
impl BoxObject for ObjectRef<'_> {
    fn box_object(self, _host: &Host<'_>) -> Result<Object, Error> {
        Ok(self.detach())
    }
}

impl UnboxObject for Object {
    fn unbox_object(object: &Object) -> Result<Self, Error> {
        Ok(object.clone())
    }
}

/// Boxes as DbgModel's "no value" object.
impl BoxObject for () {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        host.no_value()
    }
}

/// `None` boxes as DbgModel's "no value" object.
impl<T: BoxObject> BoxObject for Option<T> {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        match self {
            Some(value) => value.box_object(host),
            None => host.no_value(),
        }
    }
}

impl<'a, T> BoxObject for &'a Option<T>
where
    &'a T: BoxObject,
{
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        self.as_ref().box_object(host)
    }
}

/// DbgModel's "no value" object unboxes as `None`.
impl<T: UnboxObject> UnboxObject for Option<T> {
    fn unbox_object(object: &Object) -> Result<Self, Error> {
        if object.kind()? == ObjectKind::NoValue {
            Ok(None)
        } else {
            T::unbox_object(object).map(Some)
        }
    }
}

impl BoxObject for &str {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        dbgmodel_sys::bstr_from_str(self)?.box_object(host)
    }
}

impl BoxObject for &String {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        self.as_str().box_object(host)
    }
}

impl BoxObject for String {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        self.as_str().box_object(host)
    }
}

impl UnboxObject for String {
    fn unbox_object(object: &Object) -> Result<Self, Error> {
        String::try_from(object.intrinsic_bstr()?)
            .map_err(|_| Error::new(E_INVALIDARG, "DbgModel string contains invalid UTF-16"))
    }
}

/// Transfers the BSTR without transcoding or cloning it.
impl BoxObject for BSTR {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        host.intrinsic(dbgmodel_sys::Intrinsic::String(self))
    }
}

impl BoxObject for &BSTR {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        host.manager()
            .string_object(self)
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateIntrinsicObject failed", error))
    }
}

impl BoxObject for &U16CStr {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        BSTR::from_wide(self.as_slice()).box_object(host)
    }
}

/// Preserves the original UTF-16 code units, including unpaired surrogates.
impl UnboxObject for BSTR {
    fn unbox_object(object: &Object) -> Result<Self, Error> {
        object.intrinsic_bstr()
    }
}

macro_rules! intrinsic {
    ($ty:ty, $variant:ident, $unbox:expr) => {
        impl BoxObject for $ty {
            fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
                Intrinsic::$variant(self).box_object(host)
            }
        }

        impl BoxObject for &$ty {
            fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
                (*self).box_object(host)
            }
        }

        impl UnboxObject for $ty {
            fn unbox_object(object: &Object) -> Result<Self, Error> {
                $unbox(object)
            }
        }
    };
    ($ty:ty, $variant:ident) => {
        intrinsic!($ty, $variant, |object: &Object| object
            .intrinsic_as::<$ty>());
    };
}

/// Standard unboxing conversions for built-in values.
///
/// Boxing needs a host, so there is no `TryFrom<T> for Object`; use
/// `Host::box_value` instead.
macro_rules! std_conversions {
    ($($ty:ty),* $(,)?) => {
        $(
            impl TryFrom<&Object> for $ty {
                type Error = Error;

                fn try_from(object: &Object) -> Result<Self, Error> {
                    <$ty as UnboxObject>::unbox_object(object)
                }
            }

            impl TryFrom<&ObjectRef<'_>> for $ty {
                type Error = Error;

                fn try_from(object: &ObjectRef<'_>) -> Result<Self, Error> {
                    <$ty as UnboxObject>::unbox_object(object)
                }
            }

            impl TryFrom<Object> for $ty {
                type Error = Error;

                fn try_from(object: Object) -> Result<Self, Error> {
                    <$ty as UnboxObject>::unbox_object(&object)
                }
            }

            impl TryFrom<ObjectRef<'_>> for $ty {
                type Error = Error;

                fn try_from(object: ObjectRef<'_>) -> Result<Self, Error> {
                    <$ty as UnboxObject>::unbox_object(&object)
                }
            }
        )*
    };
}

std_conversions!(
    bool,
    i8,
    i16,
    i32,
    i64,
    u8,
    u16,
    u32,
    u64,
    f32,
    f64,
    String,
    BSTR,
    crate::HostContext
);

intrinsic!(bool, Bool);
intrinsic!(i8, I8);
intrinsic!(i16, I16);
intrinsic!(i32, I32);
intrinsic!(i64, I64);
intrinsic!(u8, U8);
intrinsic!(u16, U16);
intrinsic!(u32, U32);
intrinsic!(u64, U64);
intrinsic!(f32, F32);
intrinsic!(f64, F64);

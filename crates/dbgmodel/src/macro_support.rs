use std::cmp::Ordering;

use windows::Win32::Foundation::E_INVALIDARG;
use windows_core::BSTR;

use crate::{BoxObject, Error, Host, Object, UnboxObject};

// In a #[display] expansion, method lookup consumes known string types
// directly and auto-borrows the wrapper for other ToString results.
#[doc(hidden)]
pub struct DisplayValue<T>(pub T);

#[doc(hidden)]
pub trait IntoDisplayBstr {
    fn into_display_bstr(self) -> Result<BSTR, Error>;
}

impl<T: ToString> IntoDisplayBstr for &DisplayValue<T> {
    fn into_display_bstr(self) -> Result<BSTR, Error> {
        Ok(dbgmodel_sys::bstr_from_str(&self.0.to_string())?)
    }
}

impl IntoDisplayBstr for DisplayValue<String> {
    fn into_display_bstr(self) -> Result<BSTR, Error> {
        Ok(dbgmodel_sys::bstr_from_str(&self.0)?)
    }
}

impl IntoDisplayBstr for DisplayValue<&String> {
    fn into_display_bstr(self) -> Result<BSTR, Error> {
        Ok(dbgmodel_sys::bstr_from_str(self.0)?)
    }
}

impl IntoDisplayBstr for DisplayValue<&str> {
    fn into_display_bstr(self) -> Result<BSTR, Error> {
        Ok(dbgmodel_sys::bstr_from_str(self.0)?)
    }
}

impl IntoDisplayBstr for DisplayValue<BSTR> {
    fn into_display_bstr(self) -> Result<BSTR, Error> {
        Ok(self.0)
    }
}

impl IntoDisplayBstr for DisplayValue<&BSTR> {
    fn into_display_bstr(self) -> Result<BSTR, Error> {
        Ok(self.0.clone())
    }
}

/// Converts a provider comparison result into DbgModel's signed convention.
#[doc(hidden)]
pub trait IntoComparison {
    fn into_comparison(self) -> i32;
}

impl IntoComparison for Ordering {
    fn into_comparison(self) -> i32 {
        self as i32
    }
}

impl IntoComparison for i32 {
    fn into_comparison(self) -> i32 {
        self
    }
}

/// Boxes each element of a tuple or vector, e.g. deconstructor arguments.
#[doc(hidden)]
pub trait BoxValues {
    fn box_values(self, host: &Host) -> Result<Vec<Object>, Error>;
}

impl<T: BoxObject> BoxValues for Vec<T> {
    fn box_values(self, host: &Host) -> Result<Vec<Object>, Error> {
        self.into_iter()
            .map(|value| value.box_object(host))
            .collect()
    }
}

macro_rules! box_tuple {
    ($($name:ident $index:tt),*) => {
        impl<$($name: BoxObject),*> BoxValues for ($($name,)*) {
            #[allow(unused_variables)]
            fn box_values(self, host: &Host) -> Result<Vec<Object>, Error> {
                Ok(vec![$(self.$index.box_object(host)?),*])
            }
        }
    };
}

box_tuple!();
box_tuple!(A 0);
box_tuple!(A 0, B 1);
box_tuple!(A 0, B 1, C 2);
box_tuple!(A 0, B 1, C 2, D 3);
box_tuple!(A 0, B 1, C 2, D 3, E 4);
box_tuple!(A 0, B 1, C 2, D 3, E 4, F 5);
box_tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
box_tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);

#[doc(hidden)]
pub fn check_arity(arguments: &[Object], expected: usize, member: &str) -> Result<(), Error> {
    check_arity_range(arguments, expected, expected, member)
}

#[doc(hidden)]
pub fn check_arity_range(
    arguments: &[Object],
    required: usize,
    total: usize,
    member: &str,
) -> Result<(), Error> {
    if (required..=total).contains(&arguments.len()) {
        Ok(())
    } else {
        let expected = if required == total {
            required.to_string()
        } else {
            format!("{required} to {total}")
        };
        Err(Error::new(
            E_INVALIDARG,
            format!(
                "{member} expects {expected} argument(s) but received {}",
                arguments.len()
            ),
        ))
    }
}

#[doc(hidden)]
pub fn unbox_argument<T: UnboxObject>(
    arguments: &[Object],
    index: usize,
    member: &str,
) -> Result<T, Error> {
    T::unbox_object(&arguments[index]).map_err(|error| {
        Error::new(
            error.hresult(),
            format!("{member} argument {index}: {}", error.message()),
        )
    })
}

#[doc(hidden)]
pub fn unbox_optional_argument<T: UnboxObject>(
    arguments: &[Object],
    index: usize,
    member: &str,
) -> Result<Option<T>, Error> {
    if index < arguments.len() {
        unbox_argument::<Option<T>>(arguments, index, member)
    } else {
        Ok(None)
    }
}

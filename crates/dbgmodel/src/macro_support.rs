use std::cmp::Ordering;

use windows::Win32::Foundation::E_INVALIDARG;

use crate::{BoxObject, Error, Host, Object, UnboxObject};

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
    fn box_values(self, host: &Host<'_>) -> Result<Vec<Object>, Error>;
}

impl<T: BoxObject> BoxValues for Vec<T> {
    fn box_values(self, host: &Host<'_>) -> Result<Vec<Object>, Error> {
        self.into_iter()
            .map(|value| value.box_object(host))
            .collect()
    }
}

macro_rules! box_tuple {
    ($($name:ident $index:tt),*) => {
        impl<$($name: BoxObject),*> BoxValues for ($($name,)*) {
            #[allow(unused_variables)]
            fn box_values(self, host: &Host<'_>) -> Result<Vec<Object>, Error> {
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
    if arguments.len() == expected {
        Ok(())
    } else {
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

use windows::Win32::Foundation::{
    DISP_E_TYPEMISMATCH, ERROR_NOT_FOUND, E_BOUNDS, E_FAIL, E_ILLEGAL_METHOD_CALL, E_INVALIDARG,
    E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, E_UNEXPECTED,
};
use windows::Win32::System::Diagnostics::Debug::Extensions::IModelObject;
use windows_core::{Error, HRESULT};

use crate::object::ModelObject;

/// The SDK's `E_NOT_SET`, which windows-rs does not expose by name.
pub const E_NOT_SET: HRESULT = HRESULT::from_win32(ERROR_NOT_FOUND.0);

/// HRESULT categories used by `DbgModelClientEx.h`'s exception translator.
///
/// `TypeMismatch` and `InvalidArgument` stay distinct even though the C++
/// helper maps both to `std::invalid_argument`.
/// Its `object_detached` exception has no dedicated HRESULT and becomes `Failed`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ModelErrorKind {
    /// `E_INVALIDARG`: an argument is invalid.
    InvalidArgument,
    /// `DISP_E_TYPEMISMATCH`: a value has the wrong type.
    TypeMismatch,
    /// `E_OUTOFMEMORY`: an allocation failed.
    OutOfMemory,
    /// `E_BOUNDS`: an index is out of range, or an enumeration is exhausted.
    Bounds,
    /// `E_NOTIMPL`: the operation is not implemented.
    NotImplemented,
    /// `E_UNEXPECTED`: an unexpected internal failure.
    Unexpected,
    /// `E_ILLEGAL_METHOD_CALL`: the call is not valid in the object's current state.
    IllegalMethodCall,
    /// [`E_NOT_SET`]: a requested value or key is not present.
    NotSet,
    /// `E_FAIL`: an unspecified failure.
    Failed,
    /// Any other HRESULT, preserved unchanged.
    Other(HRESULT),
}

impl From<HRESULT> for ModelErrorKind {
    fn from(code: HRESULT) -> Self {
        match code {
            E_INVALIDARG => Self::InvalidArgument,
            DISP_E_TYPEMISMATCH => Self::TypeMismatch,
            E_OUTOFMEMORY => Self::OutOfMemory,
            E_BOUNDS => Self::Bounds,
            E_NOTIMPL => Self::NotImplemented,
            E_UNEXPECTED => Self::Unexpected,
            E_ILLEGAL_METHOD_CALL => Self::IllegalMethodCall,
            E_NOT_SET => Self::NotSet,
            E_FAIL => Self::Failed,
            code => Self::Other(code),
        }
    }
}

impl From<ModelErrorKind> for HRESULT {
    fn from(kind: ModelErrorKind) -> Self {
        match kind {
            ModelErrorKind::InvalidArgument => E_INVALIDARG,
            ModelErrorKind::TypeMismatch => DISP_E_TYPEMISMATCH,
            ModelErrorKind::OutOfMemory => E_OUTOFMEMORY,
            ModelErrorKind::Bounds => E_BOUNDS,
            ModelErrorKind::NotImplemented => E_NOTIMPL,
            ModelErrorKind::Unexpected => E_UNEXPECTED,
            ModelErrorKind::IllegalMethodCall => E_ILLEGAL_METHOD_CALL,
            ModelErrorKind::NotSet => E_NOT_SET,
            ModelErrorKind::Failed => E_FAIL,
            ModelErrorKind::Other(code) => code,
        }
    }
}

impl ModelErrorKind {
    /// Creates a plain COM error with this kind's HRESULT.
    pub fn into_windows_error(self) -> Error {
        Error::from_hresult(self.into())
    }
}

/// A failed DbgModel call, with any error object the callee returned.
///
/// Several DbgModel methods return a model object describing the failure
/// through the same out parameter that carries the result on success.
#[derive(Debug)]
pub struct ModelError {
    /// The failing HRESULT and any COM error information.
    pub error: Error,
    /// The error object the callee returned, if any.
    pub object: Option<ModelObject>,
}

impl ModelError {
    /// Returns the original HRESULT.
    pub fn code(&self) -> HRESULT {
        self.error.code()
    }

    /// Classifies the error without discarding its HRESULT or error object.
    pub fn kind(&self) -> ModelErrorKind {
        self.code().into()
    }
}

impl From<Error> for ModelError {
    fn from(error: Error) -> Self {
        Self {
            error,
            object: None,
        }
    }
}

impl From<HRESULT> for ModelError {
    fn from(code: HRESULT) -> Self {
        Error::from_hresult(code).into()
    }
}

impl From<ModelErrorKind> for ModelError {
    fn from(kind: ModelErrorKind) -> Self {
        kind.into_windows_error().into()
    }
}

/// The result of a DbgModel call that may return an error object.
pub type ModelResult<T> = Result<T, ModelError>;

/// Reports a missing required COM pointer as `E_POINTER`.
pub(crate) fn required<T>(value: Option<T>) -> windows_core::Result<T> {
    value.ok_or_else(|| Error::from_hresult(E_POINTER))
}

pub(crate) fn invalid_argument() -> Error {
    ModelErrorKind::InvalidArgument.into_windows_error()
}

/// Interprets `E_BOUNDS` as exhaustion only for enumerator `GetNext` calls.
pub(crate) fn enumeration_step<T>(
    result: windows_core::Result<T>,
) -> windows_core::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == E_BOUNDS => Ok(None),
        Err(error) => Err(error),
    }
}

/// Combines a call status with its object out parameter.
///
/// On failure the out parameter, if set, is the callee's error object.
pub(crate) fn object_result(
    status: windows_core::Result<()>,
    object: Option<IModelObject>,
) -> ModelResult<ModelObject> {
    let object = object.map(ModelObject);
    match status {
        Ok(()) => Ok(required(object)?),
        Err(error) => Err(ModelError { error, object }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpp_helper_errors_keep_their_hresult_in_both_directions() {
        for (code, kind) in [
            (E_INVALIDARG, ModelErrorKind::InvalidArgument),
            (DISP_E_TYPEMISMATCH, ModelErrorKind::TypeMismatch),
            (E_OUTOFMEMORY, ModelErrorKind::OutOfMemory),
            (E_BOUNDS, ModelErrorKind::Bounds),
            (E_NOTIMPL, ModelErrorKind::NotImplemented),
            (E_UNEXPECTED, ModelErrorKind::Unexpected),
            (E_ILLEGAL_METHOD_CALL, ModelErrorKind::IllegalMethodCall),
            (E_NOT_SET, ModelErrorKind::NotSet),
            (E_FAIL, ModelErrorKind::Failed),
            (E_POINTER, ModelErrorKind::Other(E_POINTER)),
        ] {
            assert_eq!(ModelError::from(code).kind(), kind);
            assert_eq!(ModelError::from(kind).code(), code);
        }
    }

    #[test]
    fn only_bounds_ends_an_enumeration() {
        assert_eq!(enumeration_step(Ok(42)).unwrap(), Some(42));
        assert_eq!(
            enumeration_step::<()>(Err(Error::from_hresult(E_BOUNDS))).unwrap(),
            None
        );
        assert_eq!(
            enumeration_step::<()>(Err(Error::from_hresult(E_NOT_SET)))
                .unwrap_err()
                .code(),
            E_NOT_SET
        );
    }
}

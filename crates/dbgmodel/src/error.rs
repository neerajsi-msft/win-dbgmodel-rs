use widestring::U16CString;
use windows::Win32::Foundation::{E_ABORT, E_BOUNDS, E_FAIL, E_INVALIDARG};
use windows_core::HRESULT;

use crate::{Host, Object};

/// An error returned by a DbgModel operation.
///
/// Provider methods report the message to the debugger as a DbgModel error
/// object unless one was supplied with [`Self::with_error_object`].
pub struct Error {
    hresult: HRESULT,
    message: String,
    object: Option<Object>,
}

impl Error {
    /// Reports cancellation to the debugger with `E_ABORT`.
    pub fn aborted(message: impl Into<String>) -> Self {
        Self::new(E_ABORT, message)
    }

    /// Creates a general failure with a descriptive message.
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(E_FAIL, message)
    }

    /// Reports an out-of-range index or value.
    pub fn out_of_bounds(message: impl Into<String>) -> Self {
        Self::new(E_BOUNDS, message)
    }

    pub fn new(hresult: HRESULT, message: impl Into<String>) -> Self {
        Self {
            hresult,
            message: message.into(),
            object: None,
        }
    }

    pub fn hresult(&self) -> HRESULT {
        self.hresult
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn append_context(&mut self, detail: impl std::fmt::Display) {
        use std::fmt::Write;
        write!(self.message, "; {detail}").expect("writing to a String cannot fail");
    }

    pub fn error_object(&self) -> Option<&Object> {
        self.object.as_ref()
    }

    pub fn with_error_object(mut self, object: Object) -> Self {
        self.object = Some(object);
        self
    }

    pub(crate) fn as_windows_error(&self) -> windows_core::Error {
        windows_core::Error::from_hresult(self.hresult)
    }

    pub(crate) fn from_windows(context: &'static str, error: windows_core::Error) -> Self {
        Self::new(error.code(), format!("{context}: {error}"))
    }

    /// Converts a failed DbgModel call, keeping any error object it returned.
    pub(crate) fn from_model(context: &'static str, error: dbgmodel_sys::ModelError) -> Self {
        let converted = Self::from_windows(context, error.error);
        match error.object {
            Some(object) => converted.with_error_object(Object::from_sys(object)),
            None => converted,
        }
    }

    pub(crate) fn into_iteration_error(mut self, host: &Host<'_>) -> dbgmodel_sys::ModelError {
        // GetNext reserves E_BOUNDS for exhaustion, not a failed item.
        if self.hresult == E_BOUNDS {
            self.hresult = E_FAIL;
        }
        self.into_method_error(host)
    }

    /// Attaches the message to a method failure if no error object was supplied.
    pub(crate) fn into_method_error(mut self, host: &Host<'_>) -> dbgmodel_sys::ModelError {
        if self.object.is_none() {
            match host.error_object(self.hresult, &self.message) {
                Ok(object) => self.object = Some(object),
                Err(creation_error) => {
                    eprintln!(
                        "failed to attach DbgModel provider error {:?}: {creation_error}",
                        self.message
                    );
                }
            }
        }
        self.into_model_error()
    }

    /// Converts a provider callback failure for return to DbgModel.
    pub(crate) fn into_model_error(self) -> dbgmodel_sys::ModelError {
        dbgmodel_sys::ModelError {
            error: self.as_windows_error(),
            object: self.object.map(Object::into_sys),
        }
    }
}

/// Converts a Rust string to the NUL-terminated UTF-16 form DbgModel expects.
pub(crate) fn wide(value: &str) -> Result<U16CString, Error> {
    U16CString::from_str(value)
        .map_err(|_| Error::new(E_INVALIDARG, "string contains an interior NUL character"))
}
impl std::fmt::Debug for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Error")
            .field("hresult", &self.hresult)
            .field("message", &self.message)
            .field("has_error_object", &self.object.is_some())
            .finish()
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} ({:#010x})", self.message, self.hresult.0)
    }
}

impl std::error::Error for Error {}

impl From<windows_core::Error> for Error {
    fn from(error: windows_core::Error) -> Self {
        Self::from_windows("DbgModel operation failed", error)
    }
}

impl Default for Error {
    fn default() -> Self {
        Self::failed("DbgModel operation failed")
    }
}

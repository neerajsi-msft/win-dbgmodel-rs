use windows::Win32::Foundation::{E_ABORT, E_BOUNDS, E_FAIL};
use windows_core::HRESULT;

use crate::{BoxObject, Host, Object, ObjectKind};

/// Helpers for returning a fallible value to the debugger.
pub trait ResultExt {
    /// Calls [`Host::or_error_object`] at the end of a chain. Ordinary errors
    /// become displayable values, while interrupts and boxing failures propagate.
    ///
    /// ```
    /// use dbgmodel::ResultExt;
    /// # use dbgmodel::{Error, Object, ObjectRef};
    /// # fn frame_count(thread: ObjectRef<'_>) -> Result<Object, Error> {
    /// thread.get_key("Stack")
    ///     .and_then(|stack| stack.get_key("FrameCount"))
    ///     .or_error_object(thread.host())
    /// # }
    /// ```
    fn or_error_object(self, host: &Host) -> Result<Object, Error>;
}

impl<T: BoxObject> ResultExt for Result<T, Error> {
    fn or_error_object(self, host: &Host) -> Result<Object, Error> {
        host.or_error_object(self)
    }
}

impl Host {
    /// Boxes a successful result or returns a DbgModel error object as a value.
    ///
    /// Use this when the operation should succeed with an [`ObjectKind::Error`]
    /// value. Ordinary property failures already display inline in `dx` and
    /// preserve the failing HRESULT for callers.
    ///
    /// Reuses an attached error object when available. Interrupts (`E_ABORT`)
    /// and failures while boxing or creating the error object still propagate.
    ///
    /// For method chaining, see [`ResultExt::or_error_object`].
    pub fn or_error_object<T: BoxObject>(&self, result: Result<T, Error>) -> Result<Object, Error> {
        match result {
            Ok(value) => self.box_value(value),
            Err(error) if error.is_aborted() => Err(error),
            Err(error) => {
                if let Some(object) = error.object {
                    if object.kind()? == ObjectKind::Error {
                        return Ok(object);
                    }
                }
                self.error_object(error.hresult, &error.message)
            }
        }
    }
}

/// An error returned by a DbgModel operation.
///
/// Provider methods and property getters report the message as a DbgModel
/// error object unless one was supplied with [`Self::with_error_object`].
/// Cancellation propagates without creating a diagnostic.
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

    /// Whether this failure signals debugger cancellation (`E_ABORT`).
    pub fn is_aborted(&self) -> bool {
        self.hresult == E_ABORT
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

    pub(crate) fn into_iteration_error(mut self, host: &Host) -> dbgmodel_sys::ModelError {
        // GetNext reserves E_BOUNDS for exhaustion, not a failed item.
        if self.hresult == E_BOUNDS {
            self.hresult = E_FAIL;
        }
        self.into_provider_error(host)
    }

    /// Attaches a diagnostic to a provider failure unless the user interrupted it.
    pub(crate) fn into_provider_error(mut self, host: &Host) -> dbgmodel_sys::ModelError {
        if !self.is_aborted() && self.object.is_none() {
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

use std::ops::Deref;
use std::rc::Rc;

use super::{Cursor, Object, ObjectRef};
use crate::host::Session;
use crate::{BoxObject, Error, Host, Name};

/// An owned object that can navigate the debugger across callbacks.
///
/// Unlike [`ObjectRef`], this handle does not borrow a host. Engine operations
/// require the innermost callback on this thread to belong to the original
/// session, or they return `E_ILLEGAL_METHOD_CALL`. Local [`Object`] operations
/// such as unboxing still work outside a callback.
///
/// Use this for traversals that suspend, such as a [`coroutine`](crate::coroutine).
/// Prefer `ObjectRef` otherwise: a `SessionObject` can call the engine even
/// during an exclusive [`ModelCell`](crate::ModelCell) borrow. A conflicting
/// re-entrant borrow will fail at run time.
#[derive(Clone)]
pub struct SessionObject {
    object: Object,
    session: Rc<Session>,
}

impl ObjectRef<'_> {
    /// Keeps the object and its session without retaining the callback's host.
    pub fn into_session(self) -> SessionObject {
        SessionObject {
            session: self.host().session(),
            object: self.detach(),
        }
    }
}

impl SessionObject {
    /// Releases the session binding, returning the underlying object.
    pub fn detach(self) -> Object {
        self.object
    }

    /// Runs any [`ObjectRef`] operation within the current callback. The
    /// temporary host and values borrowing it cannot escape the closure.
    ///
    /// ```compile_fail
    /// fn keep_view(object: &dbgmodel::SessionObject) {
    ///     let view = object.with_ref(|view| Ok(view));
    /// }
    /// ```
    pub fn with_ref<T>(
        &self,
        f: impl FnOnce(ObjectRef<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let host = self.session.active_host()?;
        f(self.object.with(&host))
    }

    /// Reads a key and binds its value to the same session.
    pub fn get_key<'a>(&self, key: impl Into<Name<'a>>) -> Result<Self, Error> {
        self.with_ref(|object| Ok(object.get_key(key)?.into_session()))
    }

    /// Iterates values without indices or metadata. Each step checks the
    /// active session and polls for interruption. An error ends the traversal.
    pub fn iter(&self) -> Result<impl Iterator<Item = Result<Self, Error>> + use<>, Error> {
        let mut cursor = Some(self.object.cursor(&self.session.active_host()?)?);
        let session = Rc::clone(&self.session);
        Ok(std::iter::from_fn(move || {
            let mut source = cursor.take()?;
            let value = session
                .active_host()
                .and_then(|host| source.advance(&host))
                .transpose()?;
            Some(value.map(|object| {
                cursor = Some(source);
                Self {
                    object,
                    session: Rc::clone(&session),
                }
            }))
        }))
    }
}

impl Deref for SessionObject {
    type Target = Object;

    fn deref(&self) -> &Object {
        &self.object
    }
}

impl AsRef<Object> for SessionObject {
    fn as_ref(&self) -> &Object {
        &self.object
    }
}

impl BoxObject for SessionObject {
    fn box_object(self, _host: &Host) -> Result<Object, Error> {
        Ok(self.detach())
    }
}

use std::cell::{Ref, RefCell, RefMut};
use std::fmt;

use windows::Win32::Foundation::E_ILLEGAL_METHOD_CALL;

use crate::{Error, Host};

/// Extension state whose borrows are tied to a [`Host`] token.
///
/// `ModelCell` is a `RefCell` whose borrows require the host token:
///
/// - [`try_borrow`](Self::try_borrow) borrows the host shared, so engine
///   calls (which take `&Host`) remain possible while the value is borrowed.
/// - [`try_borrow_mut`](Self::try_borrow_mut) borrows the host mutably for as
///   long as the guard lives, so engine calls using that token cannot compile.
///
/// Every provider callback receives a fresh token, so a re-entrant callback
/// can still try to borrow a value its caller has borrowed. The runtime
/// borrow flag catches conflicts and returns `E_ILLEGAL_METHOD_CALL` instead
/// of panicking. See the [reentrancy notes](crate#reentrancy) for paths that
/// don't use the borrowed token.
///
/// Holding an exclusive borrow across an engine call does not compile:
///
/// ```compile_fail,E0502
/// use dbgmodel::{Error, Host, ModelCell};
///
/// fn _bump(host: &mut Host, cell: &ModelCell<u32>) -> Result<(), Error> {
///     let mut value = cell.try_borrow_mut(host)?;
///     host.no_value()?; // error: `*host` is already borrowed as mutable
///     *value += 1;
///     Ok(())
/// }
/// ```
///
/// ```compile_fail,E0502
/// use dbgmodel::{Error, Host, ModelCell, Object};
///
/// fn _store(host: &mut Host, cell: &ModelCell<Vec<Object>>, object: &Object) -> Result<(), Error> {
///     let mut values = cell.try_borrow_mut(host)?;
///     values.push(object.with(host).get_key("Name")?.detach()); // may re-enter: rejected
///     Ok(())
/// }
/// ```
///
/// An [`ObjectRef`](crate::ObjectRef) borrows the host too, so an exclusive
/// borrow cannot start while one is alive:
///
/// ```compile_fail,E0502
/// use dbgmodel::{Error, Host, ModelCell, Object};
///
/// fn _count(host: &mut Host, cell: &ModelCell<u32>, object: &Object) -> Result<(), Error> {
///     let threads = object.with(host).get_key("Threads")?;
///     *cell.try_borrow_mut(host)? += 1; // error: `threads` still borrows `*host`
///     threads.iter()?;
///     Ok(())
/// }
/// ```
///
/// A shared borrow may span engine calls, and an exclusive borrow is fine
/// once the engine call has finished:
///
/// ```
/// use dbgmodel::{Error, Host, ModelCell, Object};
///
/// fn _read(host: &Host, cell: &ModelCell<String>, object: &Object) -> Result<Object, Error> {
///     let name = cell.try_borrow(host)?;
///     Ok(object.with(host).get_key(name.as_str())?.detach())
/// }
///
/// fn _store(host: &mut Host, cell: &ModelCell<Vec<Object>>, object: &Object) -> Result<(), Error> {
///     // `detach` ends the host borrow so the exclusive borrow can start.
///     let name = object.with(host).get_key("Name")?.detach();
///     cell.try_borrow_mut(host)?.push(name);
///     Ok(())
/// }
/// ```
pub struct ModelCell<T> {
    value: RefCell<T>,
}

impl<T> ModelCell<T> {
    /// Creates a cell containing `value`.
    pub const fn new(value: T) -> Self {
        Self {
            value: RefCell::new(value),
        }
    }

    /// Borrows the value shared while `host` stays usable for engine calls.
    ///
    /// Fails with `E_ILLEGAL_METHOD_CALL` if the value is exclusively
    /// borrowed by a caller further up the stack.
    pub fn try_borrow<'h>(&'h self, _host: &'h Host<'_>) -> Result<Ref<'h, T>, Error> {
        self.value.try_borrow().map_err(|_| {
            Error::new(
                E_ILLEGAL_METHOD_CALL,
                "extension state is exclusively borrowed by a caller further up the stack",
            )
        })
    }

    /// Borrows the value exclusively, borrowing `host` mutably so no engine
    /// call using that token can be made until the guard is dropped.
    ///
    /// Fails with `E_ILLEGAL_METHOD_CALL` if the value is borrowed by a
    /// caller further up the stack, for example by a property getter whose
    /// engine call re-entered this extension.
    pub fn try_borrow_mut<'h>(&'h self, _host: &'h mut Host<'_>) -> Result<RefMut<'h, T>, Error> {
        self.value.try_borrow_mut().map_err(|_| {
            Error::new(
                E_ILLEGAL_METHOD_CALL,
                "extension state is borrowed by a caller further up the stack and cannot be mutated by this re-entrant call",
            )
        })
    }

    /// Returns a mutable reference to the value; no borrow can be active.
    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }

    /// Consumes the cell and returns the value.
    pub fn into_inner(self) -> T {
        self.value.into_inner()
    }
}

impl<T: Default> Default for ModelCell<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> fmt::Debug for ModelCell<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ModelCell").finish_non_exhaustive()
    }
}

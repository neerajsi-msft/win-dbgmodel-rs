//! Rust values attached to DbgModel objects as data model contexts.
//!
//! `IModelObject::SetContextForDataModel` stores an opaque `IUnknown` per
//! parent model. A context created by [`DataModelContext::new`] carries an
//! `Rc<dyn Any>` that [`DataModelContext::value`] can recover.
//!
//! Another DLL built with this crate answers the same IID with its own,
//! possibly different, layout. Every request therefore carries this module's
//! token, and an implementation only writes the value when the token matches
//! its own, so a value never crosses between modules.

use std::any::Any;
use std::ffi::c_void;
use std::rc::Rc;

use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, S_OK};
use windows_core::{implement, interface, ComObject, IUnknown, IUnknown_Vtbl, Interface, HRESULT};

use crate::thread::ThreadBound;

/// The address of this static identifies the module that contains it.
static MODULE_TOKEN: u8 = 0;

fn module_token() -> *const c_void {
    std::ptr::addr_of!(MODULE_TOKEN).cast()
}

// Change this IID whenever the interface's ABI changes.
#[interface("3b8d9db5-9e40-4e73-b58c-0c8b206fd705")]
unsafe trait IRustContextStorage: IUnknown {
    /// Writes a clone of the stored value into `value`, which points to an
    /// `Option<Rc<dyn Any>>`, if `module` is this module's token. Otherwise
    /// returns `E_NOINTERFACE` without touching `value`.
    fn get_value(&self, module: *const c_void, value: *mut c_void) -> HRESULT;
}

#[implement(IRustContextStorage, Agile = false)]
struct ContextStorage {
    value: ThreadBound<Rc<dyn Any>>,
}

impl IRustContextStorage_Impl for ContextStorage_Impl {
    unsafe fn get_value(&self, module: *const c_void, value: *mut c_void) -> HRESULT {
        if module != module_token() {
            return E_NOINTERFACE;
        }
        if value.is_null() {
            return E_POINTER;
        }
        match self.value.get() {
            Ok(stored) => {
                // SAFETY: the token matched, so the caller is
                // `DataModelContext::value` in this module, which passes a
                // pointer to an initialized `Option<Rc<dyn Any>>`.
                unsafe { *value.cast::<Option<Rc<dyn Any>>>() = Some(stored.clone()) };
                S_OK
            }
            Err(error) => error.code(),
        }
    }
}

/// An owned, opaque data model context attached to a model object.
#[derive(Clone, Debug)]
pub struct DataModelContext(pub(crate) IUnknown);

impl DataModelContext {
    /// Creates a context object that carries `value`.
    pub fn new(value: Rc<dyn Any>) -> Self {
        let storage: IRustContextStorage = ComObject::new(ContextStorage {
            value: ThreadBound::new(value),
        })
        .into_interface();
        Self(storage.into())
    }

    /// Recovers the value from a context created by [`new`](Self::new) in
    /// this module, or returns `None` for any other context.
    pub fn value(&self) -> windows_core::Result<Option<Rc<dyn Any>>> {
        let storage: IRustContextStorage = match self.0.cast() {
            Ok(storage) => storage,
            Err(error) if error.code() == E_NOINTERFACE => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut value: Option<Rc<dyn Any>> = None;
        let slot: *mut Option<Rc<dyn Any>> = &mut value;
        // SAFETY: `slot` points to an initialized `Option<Rc<dyn Any>>` that
        // outlives the call. Only an implementation in this module writes
        // through it, and that implementation writes exactly this type.
        let status = unsafe { storage.get_value(module_token(), slot.cast()) };
        if status == E_NOINTERFACE {
            return Ok(None);
        }
        status.ok()?;
        Ok(value)
    }
}

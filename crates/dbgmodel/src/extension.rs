use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, Ordering};

use windows::Win32::Foundation::{S_FALSE, S_OK};

use crate::host::Session;
use crate::{Error, Host};

static EXTENSION_STATE: AtomicU8 = AtomicU8::new(EXTENSION_UNINITIALIZED);

const EXTENSION_UNINITIALIZED: u8 = 0;
const EXTENSION_INITIALIZING: u8 = 1;
const EXTENSION_INITIALIZED: u8 = 2;
const EXTENSION_UNINITIALIZING: u8 = 3;
const EXTENSION_CLEANUP_PENDING: u8 = 4;

struct Loaded {
    session: Rc<Session>,
    detach: fn(&Host) -> Result<(), Error>,
}

thread_local! {
    /// The session acquired by `DebugExtensionInitialize`, kept for
    /// `DebugExtensionUninitialize`, which receives no context. Only the
    /// export glue reads it; everything else receives a `Host`.
    static EXTENSION_SESSION: Cell<Option<Loaded>> = const { Cell::new(None) };
}

/// An extension's application state. Derive [`macro@crate::Extension`] to
/// generate the exports and compose the declared model modules.
pub trait Extension: Sized + 'static {
    /// Constructs the state before model registration.
    fn initialize(host: &mut Host) -> Result<Self, Error>;
}

/// Access to a module's typed registrations in the current extension.
#[doc(hidden)]
pub trait RegisteredModule: Sized {
    type State: Extension;

    fn registrations() -> Result<Rc<Self>, Error>;
}

/// A model registered automatically when the extension loads.
///
/// The model attributes add one of these to [`MODELS`] unless the model is
/// marked `manual`.
#[doc(hidden)]
#[cfg(feature = "linkme")]
pub struct ModelEntry {
    pub register: fn(&Host) -> Result<(), Error>,
    pub unregister: fn(&Host) -> Result<(), Error>,
}

#[doc(hidden)]
#[cfg(feature = "linkme")]
#[allow(unsafe_code)]
#[linkme::distributed_slice]
pub static MODELS: [ModelEntry];

/// Holds a model's automatic registration on the extension's thread.
#[doc(hidden)]
pub struct RegistrationSlot<R>(RefCell<Option<Rc<R>>>);

impl<R> RegistrationSlot<R> {
    pub const fn new() -> Self {
        Self(RefCell::new(None))
    }

    pub fn set(&self, registration: R) {
        let previous = self.0.replace(Some(Rc::new(registration)));
        drop(previous);
    }

    pub fn get(&self) -> Result<Rc<R>, Error> {
        self.0
            .borrow()
            .clone()
            .ok_or_else(|| Error::failed("the model is not registered"))
    }

    pub fn clear(&self, unregister: impl FnOnce(&R) -> Result<(), Error>) -> Result<(), Error> {
        let registration = self.0.borrow().clone();
        if let Some(registration) = registration {
            unregister(&registration)?;
            drop(self.0.replace(None));
        }
        Ok(())
    }
}

impl<R> Default for RegistrationSlot<R> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "linkme")]
pub fn register_models(host: &Host) -> Result<(), Error> {
    for entry in MODELS {
        (entry.register)(host)?;
    }
    Ok(())
}

#[cfg(feature = "linkme")]
pub fn unregister_models(host: &Host) -> Result<(), Error> {
    cleanup(MODELS.iter().rev().map(|entry| (entry.unregister)(host)))
}

pub fn cleanup(results: impl IntoIterator<Item = Result<(), Error>>) -> Result<(), Error> {
    let mut error: Option<Error> = None;
    for result in results {
        if let Err(failure) = result {
            if let Some(error) = &mut error {
                error.append_context(failure);
            } else {
                error = Some(failure);
            }
        }
    }
    error.map_or(Ok(()), Err)
}

fn teardown<T>(
    state: &AtomicU8,
    slot: &Cell<Option<T>>,
    expected: u8,
    cleanup: impl FnOnce(&T) -> Result<(), Error>,
) -> Result<(), Error> {
    if state.load(Ordering::Acquire) != expected {
        return Ok(());
    }
    // Only the owner has a session. Reject other threads before changing state.
    let session = slot.take().ok_or_else(|| {
        Error::failed("DbgModel extension teardown must run on its initialization thread")
    })?;
    // Removing a model can re-enter DebugExtensionCanUnload.
    state.store(EXTENSION_UNINITIALIZING, Ordering::Release);
    match cleanup(&session) {
        Ok(()) => {
            drop(session);
            state.store(EXTENSION_UNINITIALIZED, Ordering::Release);
            Ok(())
        }
        Err(error) => {
            slot.set(Some(session));
            state.store(EXTENSION_CLEANUP_PENDING, Ordering::Release);
            Err(error)
        }
    }
}

fn detach_models(expected: u8, uninitialize: impl FnOnce(&mut Host)) -> Result<(), Error> {
    EXTENSION_SESSION.with(|slot| {
        teardown(&EXTENSION_STATE, slot, expected, |loaded| {
            let mut host = Host::new(&loaded.session);
            uninitialize(&mut host);
            (loaded.detach)(&host)
        })
    })
}

pub(crate) fn initialize_extension(
    initialize: impl FnOnce(&mut Host) -> Result<(), Error>,
    uninitialize: impl FnOnce(&mut Host),
    detach: fn(&Host) -> Result<(), Error>,
) -> Result<(), Error> {
    EXTENSION_STATE
        .compare_exchange(
            EXTENSION_UNINITIALIZED,
            EXTENSION_INITIALIZING,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .map_err(|_| Error::failed("DbgModel extension is already initializing or initialized"))?;

    let session = match Session::acquire() {
        Ok(session) => session,
        Err(error) => {
            EXTENSION_STATE.store(EXTENSION_UNINITIALIZED, Ordering::Release);
            return Err(error);
        }
    };

    let result = initialize(&mut Host::new(&session));
    EXTENSION_SESSION.with(|slot| slot.set(Some(Loaded { session, detach })));
    match result {
        Ok(()) => {
            EXTENSION_STATE.store(EXTENSION_INITIALIZED, Ordering::Release);
            Ok(())
        }
        Err(mut error) => {
            if let Err(cleanup) = detach_models(EXTENSION_INITIALIZING, uninitialize) {
                error.append_context(format_args!("model cleanup failed: {cleanup}"));
            }
            if !dbgmodel_sys::can_unload() {
                error.append_context("provider objects still hold references into the extension");
            }
            Err(error)
        }
    }
}

pub(crate) fn uninitialize_extension(uninitialize: impl FnOnce(&mut Host)) {
    if let Err(error) = detach_models(EXTENSION_INITIALIZED, uninitialize) {
        eprintln!("failed to unregister DbgModel extension models: {error}");
    }
}

pub(crate) fn extension_can_unload() -> windows_core::HRESULT {
    // DbgEng calls Uninitialize once, but may ask CanUnload repeatedly.
    if EXTENSION_STATE.load(Ordering::Acquire) == EXTENSION_CLEANUP_PENDING {
        if let Err(error) = detach_models(EXTENSION_CLEANUP_PENDING, |_| {}) {
            eprintln!("failed to retry DbgModel extension cleanup: {error}");
            return S_FALSE;
        }
    }
    if EXTENSION_STATE.load(Ordering::Acquire) != EXTENSION_UNINITIALIZED
        || !dbgmodel_sys::can_unload()
    {
        return S_FALSE;
    }
    S_OK
}

#[doc(hidden)]
pub mod __private {
    #[diagnostic::on_unimplemented(
        message = "`{Self}` needs `#[derive(dbgmodel::DbgModel)]` to use `#[dbgmodel::instance_model]`"
    )]
    pub trait DbgModelFields: Sized + 'static {
        const NAMES: &'static [&'static str];
        fn register_fields(model: &mut crate::TypedInstanceModel<Self>)
            -> Result<(), crate::Error>;
    }

    pub use super::{cleanup, RegisteredModule, RegistrationSlot};
    #[cfg(feature = "linkme")]
    pub use super::{register_models, unregister_models, ModelEntry, MODELS};
    pub use crate::macro_support::{
        check_arity, check_arity_range, unbox_argument, unbox_optional_argument, BoxValues,
        DisplayValue, IntoComparison, IntoDisplayBstr,
    };
    #[cfg(feature = "linkme")]
    pub use linkme;
    pub use windows::Win32::Foundation::{E_INVALIDARG, S_OK};

    /// # Safety
    ///
    /// Must be called only from the extension's DbgEng initialization callback.
    #[allow(unsafe_code)]
    pub unsafe fn initialize_extension(
        initialize: impl FnOnce(&mut crate::Host) -> Result<(), crate::Error>,
        uninitialize: impl FnOnce(&mut crate::Host),
        detach: fn(&crate::Host) -> Result<(), crate::Error>,
    ) -> Result<(), crate::Error> {
        crate::extension::initialize_extension(initialize, uninitialize, detach)
    }

    /// # Safety
    ///
    /// Must be called only from the extension's DbgEng uninitialization callback.
    #[allow(unsafe_code)]
    pub unsafe fn uninitialize_extension(uninitialize: impl FnOnce(&mut crate::Host)) {
        crate::extension::uninitialize_extension(uninitialize)
    }

    pub fn extension_can_unload() -> windows_core::HRESULT {
        crate::extension::extension_can_unload()
    }
}

/// Defines the DbgEng extension exports.
///
/// With the default `linkme` feature, `extension_entry!()` registers every
/// standalone model declared
/// with `#[dbgmodel::extend]`, `#[dbgmodel::type_model]`,
/// `#[dbgmodel::type_extension]`, or `#[dbgmodel::instance_model]` when the
/// extension loads. Models are unregistered, newest first, when
/// it unloads or if loading fails. Models marked `manual` are left to the
/// extension.
///
/// For setup that can't be declared that way, add callbacks:
/// `initialize = f` runs after the declared models are registered and has the
/// signature `fn(&mut dbgmodel::Host) -> Result<(), dbgmodel::Error>`;
/// `uninitialize = g` runs before they are unregistered and has the signature
/// `fn(&mut dbgmodel::Host)`. The uninitialization callback also runs if
/// initialization fails. The notification callback, `notify = h`, receives
/// the raw DbgEng notification code and argument.
/// Teardown must run on the initialization thread. A call from another
/// thread reports an error and leaves the extension non-unloadable.
/// If automatic detachment fails, each `DebugExtensionCanUnload` on the
/// initialization thread retries outstanding removals once, without
/// repeating the extension's uninitialization callback.
///
/// The macro also exports `DebugExtensionCanUnload`, which keeps the DLL
/// loaded while provider objects are alive. Objects created by
/// `dbgmodel-sys` are counted automatically. Custom COM providers must store
/// a `dbgmodel::ProviderObjectGuard`.
#[macro_export]
macro_rules! extension_entry {
    (@parse [$($initialize:path)?] [$($uninitialize:path)?] [$($notify:path)?]) => {
        $crate::extension_entry!(@exports
            initialize = |host: &mut $crate::Host| -> ::core::result::Result<(), $crate::Error> {
                $crate::__private::register_models(host)?;
                $( $initialize(host)?; )?
                let _ = host;
                ::core::result::Result::Ok(())
            },
            uninitialize = |host: &mut $crate::Host| {
                $( $uninitialize(host); )?
                let _ = host;
            },
            detach = $crate::__private::unregister_models
            $(, notify = $notify)?
        );
    };
    (@parse [$($i:path)?] [$($u:path)?] [$($n:path)?] initialize = $value:path $(, $($rest:tt)*)?) => {
        $crate::extension_entry!(@parse [$value] [$($u)?] [$($n)?] $($($rest)*)?);
    };
    (@parse [$($i:path)?] [$($u:path)?] [$($n:path)?] uninitialize = $value:path $(, $($rest:tt)*)?) => {
        $crate::extension_entry!(@parse [$($i)?] [$value] [$($n)?] $($($rest)*)?);
    };
    (@parse [$($i:path)?] [$($u:path)?] [$($n:path)?] notify = $value:path $(, $($rest:tt)*)?) => {
        $crate::extension_entry!(@parse [$($i)?] [$($u)?] [$value] $($($rest)*)?);
    };
    (@exports initialize = $initialize:expr, uninitialize = $uninitialize:expr, detach = $detach:expr $(, notify = $notify:path)?) => {
        #[no_mangle]
        pub unsafe extern "system" fn DebugExtensionInitialize(
            version: *mut u32,
            flags: *mut u32,
        ) -> $crate::windows_core::HRESULT {
            if version.is_null() || flags.is_null() {
                return $crate::__private::E_INVALIDARG;
            }
            unsafe {
                *version = 0x0001_0000;
                *flags = 0;
            }
            match unsafe {
                $crate::__private::initialize_extension($initialize, $uninitialize, $detach)
            } {
                Ok(()) => $crate::__private::S_OK,
                Err(error) => {
                    eprintln!("failed to initialize DbgModel extension: {error}");
                    error.hresult()
                }
            }

        }

        #[no_mangle]
        pub unsafe extern "system" fn DebugExtensionUninitialize() {
            unsafe {
                $crate::__private::uninitialize_extension($uninitialize);
            }
        }

        #[no_mangle]
        pub extern "system" fn DebugExtensionCanUnload() -> $crate::windows_core::HRESULT {
            $crate::__private::extension_can_unload()
        }

        #[no_mangle]
        pub extern "system" fn DebugExtensionUnload() {}

        #[no_mangle]
        pub unsafe extern "system" fn DebugExtensionNotify(notification: u32, argument: u64) {
            $(
                $notify(notification, argument);
            )?
        }
    };
    ($($options:tt)*) => {
        $crate::extension_entry!(@parse [] [] [] $($options)*);
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_thread_cannot_begin_teardown() {
        let state = AtomicU8::new(EXTENSION_INITIALIZED);
        let owner = Cell::new(Some(()));
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    assert!(teardown(
                        &state,
                        &Cell::<Option<()>>::new(None),
                        EXTENSION_INITIALIZED,
                        |_| panic!("foreign cleanup")
                    )
                    .is_err());
                    assert_eq!(state.load(Ordering::Acquire), EXTENSION_INITIALIZED);
                })
                .join()
                .unwrap();
        });
        teardown(&state, &owner, EXTENSION_INITIALIZED, |_| Ok(())).unwrap();
        assert_eq!(state.load(Ordering::Acquire), EXTENSION_UNINITIALIZED);
    }

    #[test]
    fn pending_cleanup_only_retries_on_the_owner_and_cannot_reenter() {
        let state = AtomicU8::new(EXTENSION_INITIALIZED);
        let owner = Cell::new(Some(()));
        assert!(teardown(&state, &owner, EXTENSION_INITIALIZED, |_| {
            Err(Error::failed("busy"))
        })
        .is_err());
        assert!(teardown(
            &state,
            &Cell::<Option<()>>::new(None),
            EXTENSION_CLEANUP_PENDING,
            |_| panic!("foreign retry")
        )
        .is_err());
        teardown(&state, &owner, EXTENSION_INITIALIZED, |_| {
            panic!("duplicate uninitialize")
        })
        .unwrap();
        teardown(&state, &owner, EXTENSION_CLEANUP_PENDING, |_| {
            assert_eq!(state.load(Ordering::Acquire), EXTENSION_UNINITIALIZING);
            teardown(&state, &owner, EXTENSION_CLEANUP_PENDING, |_| {
                panic!("nested retry")
            })
        })
        .unwrap();
        assert_eq!(state.load(Ordering::Acquire), EXTENSION_UNINITIALIZED);
        assert!(owner.get().is_none());
    }

    #[test]
    fn clearing_a_slot_detaches_before_the_last_reference_drops() {
        let slot = RegistrationSlot::new();
        slot.set(Cell::new(true));
        let retained = slot.get().unwrap();
        assert!(slot.clear(|_| Err(Error::failed("busy"))).is_err());
        assert!(slot.get().is_ok());
        slot.clear(|registered| {
            registered.set(false);
            Ok(())
        })
        .unwrap();
        assert!(!retained.get());
        assert!(slot.get().is_err());
    }
}

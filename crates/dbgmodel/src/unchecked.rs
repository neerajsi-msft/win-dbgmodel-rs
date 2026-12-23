//! Raw DbgModel interop that is **not checked** for reentrancy.
//!
//! Enabled by the `unchecked` cargo feature. Everything here bypasses the
//! [`Host`] token: calls made through the raw [`sys`] wrappers are not tied
//! to a host borrow, so the compiler cannot stop them from re-entering
//! extension code while extension state is exclusively borrowed. The raw
//! wrappers still expose safe Rust APIs; what is lost is the token-based
//! check described in the [crate documentation](crate#reentrancy).
//!
//! Use it for interop with hand-written COM providers or for DbgModel
//! features the high-level API does not cover. Keep mutable state touched by
//! raw providers in a [`ModelCell`](crate::ModelCell) or another structure
//! that reports conflicts instead of panicking.

pub use dbgmodel_sys as sys;
pub use windows;

use crate::{
    BaseClass, CallingConventionKind, Constant, Error, Field, Host, HostContext, IntrinsicKind,
    LanguageKind, Location, LocationKind, Metadata, Module, Object, ObjectKind, PointerKind,
    PreferredFormat, Symbol, SymbolKind, Type, TypeKind, TypeSignature, VarArgsKind,
};

/// Runs `f` with a host token for DbgModel interfaces acquired by the caller.
///
/// This is for tests and embedders. Extensions receive their host from
/// `extension_entry!` and from provider callbacks instead. The token is
/// scoped to `f` so it cannot escape. A host created here is independent of
/// any other host, so `ModelCell` conflicts with borrows made through
/// another token are only detected at run time.
pub fn with_interfaces<R>(
    manager: sys::manager::DataModelManager,
    debug_host: sys::host::DebugHost,
    f: impl FnOnce(&mut Host) -> R,
) -> R {
    Host::with_interfaces(manager, debug_host, f)
}

/// Returns the raw data model manager behind `host`.
pub fn manager(host: &Host) -> &sys::manager::DataModelManager {
    host.manager()
}

/// Returns the raw debug host behind `host`.
pub fn debug_host(host: &Host) -> &sys::host::DebugHost {
    host.debug_host()
}

/// Wraps a raw data model concept in a model object.
pub fn data_model_object(
    host: &Host,
    concept: &sys::concepts::DataModelConcept,
) -> Result<Object, Error> {
    host.data_model_object(concept)
}

/// Wraps a raw property accessor in a property object.
pub fn property_accessor_object(
    host: &Host,
    accessor: &sys::concepts::PropertyAccessor,
) -> Result<Object, Error> {
    host.property_accessor_object(accessor)
}

/// Wraps a raw method in a method object.
pub fn method_object(host: &Host, method: &sys::concepts::ModelMethod) -> Result<Object, Error> {
    host.method_object(method)
}

/// Converts between high-level types and their raw `dbgmodel-sys` or
/// Windows equivalents.
pub trait SysInterop: Sized {
    /// The raw type.
    type Sys;

    /// Returns the raw value (a new reference for COM handles).
    fn to_sys(&self) -> Self::Sys;

    /// Wraps a raw value.
    fn from_sys(value: Self::Sys) -> Self;
}

macro_rules! handle_interop {
    ($($ty:ty => $sys:ty),* $(,)?) => {
        $(
            impl SysInterop for $ty {
                type Sys = $sys;

                fn to_sys(&self) -> $sys {
                    self.as_sys().clone()
                }

                fn from_sys(value: $sys) -> Self {
                    <$ty>::from_sys(value)
                }
            }
        )*
    };
}

handle_interop!(
    Object => sys::ModelObject,
    Metadata => sys::KeyStore,
    HostContext => sys::host::HostContext,
    Symbol => sys::symbols::HostSymbol,
    Module => sys::symbols::HostModule,
    Type => sys::symbols::HostType,
    TypeSignature => sys::host::HostTypeSignature,
    Field => sys::symbols::HostField,
    Constant => sys::symbols::HostConstant,
    BaseClass => sys::symbols::HostBaseClass,
);

macro_rules! value_interop {
    ($($ty:ty => $raw:ident),* $(,)?) => {
        $(
            impl SysInterop for $ty {
                type Sys = windows::Win32::System::Diagnostics::Debug::Extensions::$raw;

                fn to_sys(&self) -> Self::Sys {
                    self.to_raw()
                }

                fn from_sys(value: Self::Sys) -> Self {
                    <$ty>::from_raw(value)
                }
            }
        )*
    };
}

value_interop!(
    Location => Location,
    ObjectKind => ModelObjectKind,
    PreferredFormat => PreferredFormat,
    SymbolKind => SymbolKind,
    TypeKind => TypeKind,
    PointerKind => PointerKind,
    LocationKind => LocationKind,
    LanguageKind => LanguageKind,
    CallingConventionKind => CallingConventionKind,
    VarArgsKind => VarArgsKind,
    IntrinsicKind => IntrinsicKind,
);

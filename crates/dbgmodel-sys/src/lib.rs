//! Safe wrappers around the DbgModel COM interfaces.
//!
//! Wrappers own their COM references; cloning a wrapper retains the same
//! underlying object. String inputs use NUL-terminated [`widestring::U16CStr`].
//! [`Intrinsic`] holds owned values, while [`IntrinsicRef`] borrows them.
//!
//! Calls return [`windows_core::Result`] or [`ModelResult`]. The latter
//! preserves any error object supplied by DbgModel in [`ModelError`].
//!
//! # Implemented objects
//!
//! COM objects implemented here forward to safe Rust traits ([`provider`]).
//! They are not agile and only run callbacks on the thread that created them.
//! Context values attached to model objects ([`storage`]) are only returned to
//! the module that created them.

#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]
#![deny(clippy::multiple_unsafe_ops_per_block)]

// In SAFETY comments, "live receiver" means the wrapper owns the reference
// used for the call. Queried service interfaces are owned local references.

pub mod concepts;
pub mod engine;
mod error;
pub mod host;
pub mod key_store;
pub mod manager;
pub mod object;
pub mod provider;
pub mod storage;
pub mod symbols;
mod thread;
mod unload;
mod variant;

pub use concepts::Concept;
pub use error::{ModelError, ModelErrorKind, ModelResult, E_NOT_SET};
pub use key_store::KeyStore;
pub use object::ModelObject;
pub use unload::{can_unload, ProviderObjectGuard};
pub use variant::bstr_from_str;
pub use variant::{Intrinsic, IntrinsicRef, IntrinsicScalar};
pub use windows::Win32::System::Diagnostics::Debug::Extensions::{
    RawSearchFlags, RawSearchNoBases, RawSearchNone,
};

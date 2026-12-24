//! Rust bindings for writing Windows Debugger Data Model (DbgModel) extensions.
//!
//! # The host token
//!
//! Engine access goes through a [`Host`] token. The crate creates a token
//! for extension initialization and uninitialization (see
//! [`derive@Extension`] and [`extension_entry!`]) and a fresh one on entry to every provider callback;
//! user code cannot create, clone or store one.
//!
//! By default, operations that can run extension-provided code require an
//! explicit host borrow. [`ObjectRef::into_session`] opts into a runtime
//! callback check instead, for traversals that span multiple callbacks.
//!
//! # Extension state
//!
//! Derive [`derive@Extension`] on the state and select [`macro@models`]
//! modules with `#[dbgmodel(models(module_a, module_b))]`. Named model
//! members on that struct can take `&self` and use a [`ModelCell`] to share
//! mutable state. A typed instance's `&self` is instead its own backing
//! value. Return that value directly to box it with its [`InstanceModel`].
//!
//! # Instance fields
//!
//! Derive [`DbgModel`] on the backing struct inside a [`macro@models`]
//! module; its impls in that module supply the members. (Outside one, use
//! `#[instance_model(manual)]` on one impl.) Only `#[dbgmodel_property]`
//! fields are exposed. A projected field and a computed member cannot share
//! a debugger name:
//!
//! ```compile_fail,E0080
//! #[derive(dbgmodel::DbgModel)]
//! struct Row {
//!     #[dbgmodel_property]
//!     item_count: u64,
//! }
//!
//! #[dbgmodel::instance_model(manual)]
//! impl Row {
//!     #[dbgmodel::method(name = "ItemCount")]
//!     fn count(&self) -> u64 { self.item_count }
//! }
//! ```
//!
//! # Method arguments
//!
//! In a `#[dbgmodel::method]`, an omitted `Option<T>` parameter and an
//! explicit "no value" object both become `None`. Optional parameters
//! must follow all required parameters:
//!
//! ```compile_fail
//! struct Methods;
//!
//! #[dbgmodel::extend("Debugger.Models.Process", manual)]
//! impl Methods {
//!     #[dbgmodel::method]
//!     fn find(search_path: Option<String>, name: String) {}
//! }
//! ```
//!
//! # `Object` and `ObjectRef`
//!
//! [`Object`] is an owned, storable handle. Without a host it only offers
//! operations that cannot run extension code: kind,
//! intrinsic value and unboxing, location, target type, context, parent
//! model list and raw (native) value access.
//!
//! [`ObjectRef<'h>`](ObjectRef) is a short-lived view of an object bound to
//! a host, created with [`Object::with`]. It offers everything that may run
//! extension code: key reads and writes and key enumeration (keys may be
//! properties or dynamic keys), calls, iteration (creating *and* advancing an
//! iterator: [`ModelIterator`] and [`KeyEnumerator`] borrow the host),
//! indexing, display strings, equality and comparison, construction and
//! deconstruction, dereferencing, runtime-type casts and parent model
//! changes. Engine operations that return objects return `ObjectRef`s bound
//! to the same host, so chains need the host only once:
//!
//! ```no_run
//! # fn f(host: &dbgmodel::Host, process: &dbgmodel::Object) -> Result<(), dbgmodel::Error> {
//! for thread in process.with(host).get_key("Threads")?.iter()? {
//!     let _id: u64 = thread?.value().get_key("Id")?.try_into()?;
//! }
//! let _owned: u64 = u64::try_from(host.box_value(42u64)?)?;
//! # Ok(()) }
//! ```
//!
//! `ObjectRef` dereferences to `Object`; [`ObjectRef::detach`] returns an
//! owned `Object` for storage. The host also creates objects
//! (`host.box_value(..)`, `host.synthetic_object()`, ...),
//! which return plain `Object`s because they are usually stored or passed as
//! arguments, and navigates the debugger namespace
//! (`host.current_process()`, `host.evaluate_expression(..)`, ...), which
//! returns `ObjectRef`s. [`Metadata`] key reads take the host explicitly.
//! [`Object::cursor`] opens a [`ModelCursor`] that can be stored between
//! callbacks. Use [`Cursor::map_with_host`] for lazy projections or
//! [`ModelCursor::with_host`] for ordinary iteration within one callback.
//! For nested loops that yield across callbacks, use [`coroutine`] with
//! [`SessionObject`].
//! Inspecting an existing symbol, type or module needs no host.
//!
//! # Strings
//!
//! Use `&str` for names or [`w!`] for a pre-encoded key literal. For
//! string values, [`BSTR`] supports boxing and unboxing without transcoding.
//! [`ObjectRef::to_display_bstr`] and [`TypedInstanceModel::add_display_bstr`]
//! preserve UTF-16 even when it cannot be represented as a Rust `String`.
//!
//! # Debugger targets
//!
//! [`Host::current_target_kind`], [`Host::current_dump_path`] and
//! [`Host::current_target_pdb`] query the active DbgEng target, even in a
//! callback on another session. For native objects in a saved address space,
//! pass the same [`HostContext`] to [`Host::find_module_in_context`],
//! [`Host::find_type_in_context`] and [`Host::create_typed_object`]. In user
//! mode, capture the context of a process or thread in the session, not just
//! the session itself.
//!
//! # Reentrancy
//!
//! Any engine call made from a callback may call back into this extension on
//! the same thread. Where a call lands depends on the models registered at
//! run time. An exclusive [`ModelCell`] borrow prevents calls through the
//! host token it borrowed. It does not prevent engine calls through a
//! different token, including those made by [`SessionObject`] or registration
//! destructors, or through raw interop. Runtime borrow checks are still needed.
//!
//! - Keep mutable extension state in a [`ModelCell`]. A shared borrow
//!   borrows the host shared and may span engine calls; an exclusive borrow
//!   borrows the host mutably. If a re-entrant callback attempts a
//!   conflicting borrow, it gets `E_ILLEGAL_METHOD_CALL` instead of a panic.
//! - Data stored on typed instances lives in a `ModelCell` that the
//!   framework borrows for you: shared members receive `&Host` and `&T`,
//!   mutating members receive `&mut T` and no host (see
//!   [`TypedInstanceModel`]).
//! - [`ExtensionModel`] callbacks receive `&mut Host`, so they may take
//!   exclusive borrows of their own `ModelCell` state between engine calls.
//! - Avoid plain `RefCell`s for state touched by callbacks: `borrow` and
//!   `borrow_mut` panic on conflict, and a panic in a callback aborts the
//!   debugger process.
//! - An `ObjectRef` borrows the host shared, so an exclusive `ModelCell`
//!   borrow cannot start while one is alive; `detach` it first.
//!
//! A `&mut self` member of an `#[instance_model]` cannot ask for the host:
//!
//! ```compile_fail
//! #[derive(dbgmodel::DbgModel)]
//! struct Counter(u64);
//!
//! #[dbgmodel::instance_model(manual)]
//! impl Counter {
//!     #[dbgmodel::method]
//!     fn bump(&mut self, host: &dbgmodel::Host) -> u64 {
//!         self.0 += 1;
//!         self.0
//!     }
//! }
//! ```
//!
//! nor for a host-bound [`ObjectRef`] context:
//!
//! ```compile_fail
//! #[derive(dbgmodel::DbgModel)]
//! struct Counter(u64);
//!
//! #[dbgmodel::instance_model(manual)]
//! impl Counter {
//!     #[dbgmodel::method]
//!     fn bump(&mut self, instance: dbgmodel::ObjectRef<'_>) -> u64 {
//!         self.0 += 1;
//!         self.0
//!     }
//! }
//! ```
//!
//! # Unchecked interop
//!
//! The raw `dbgmodel-sys` layer is not part of the normal API. The
//! `unchecked` cargo feature enables `dbgmodel::unchecked`, which re-exports
//! it and converts between high-level and raw types. Calls made through it
//! are not tied to the host token and so are **not checked for
//! reentrancy**.
//!

#![cfg(windows)]
// DbgModel COM calls go through the wrappers in dbgmodel-sys.
// Only the DbgEng export contract and borrowed views of transparent
// handles opt in to unsafe code.
#![deny(unsafe_code)]

mod boxing;
mod cell;
mod context;
mod coroutine;
mod error;
mod extension;
mod host;
mod intrinsic;
mod macro_support;
mod metadata;
mod name;
mod object;
mod provider;
mod symbols;
#[cfg(test)]
mod tests;
mod types;
#[cfg(feature = "unchecked")]
pub mod unchecked;

pub use boxing::{BoxObject, UnboxArguments, UnboxObject};
pub use cell::ModelCell;
pub use context::HostContext;
pub use coroutine::{coroutine, Yielder};
pub use dbgmodel_macros::{
    comparable, constructor, deconstructor, display, equatable, extend, function_alias, indexer,
    instance_model, iterable, lazy_iterable, method, models, property, type_extension, type_model,
    DbgModel, Extension,
};
pub use dbgmodel_sys::engine::{PdbIdentity, TargetKind};
pub use dbgmodel_sys::{can_unload, ProviderObjectGuard};
pub use error::{Error, ResultExt};
pub use extension::{__private, Extension};
pub use host::Host;
pub use intrinsic::Intrinsic;
pub use metadata::{Metadata, MetadataExt, MetadataRef};
pub use name::Name;
pub use object::{
    Cursor, IteratedObject, Key, KeyEnumerator, ModelCursor, ModelIterator, Object, ObjectRef,
    RawEnumerator, RawValue, SessionObject,
};
pub use symbols::{
    BaseClass, Constant, Field, Module, Symbol, SymbolChildren, Type, TypeSignature,
};
pub use types::{
    ArrayDimension, CallingConventionKind, IntrinsicKind, LanguageKind, Location, LocationKind,
    ObjectKind, PointerKind, PreferredFormat, RawSearchFlags, SymbolKind, TypeKind, VarArgsKind,
};
pub use widestring::{u16cstr as w, U16CStr, U16CString};
pub use windows::Win32::System::Variant::VARENUM as VariantType;
pub use windows_core;
pub use windows_core::BSTR;

pub use provider::{
    ExtensionModel, FunctionAlias, Getter, InstanceModel, Member, Method, Setter, Shared,
    TypedInstanceModel,
};

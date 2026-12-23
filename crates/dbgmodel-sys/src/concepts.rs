//! References to existing DbgModel concepts, iterators, enumerators, methods
//! and property accessors.
//!
//! Use these wrappers to call an implementation without needing to know where
//! it was defined. To provide your own implementation in Rust, use
//! [`crate::provider`].
//!
//! Concept wrappers implement [`Concept`] so they can be retrieved with
//! [`ModelObject::concept`] and registered with [`ModelObject::set_concept`].

use std::ffi::c_void;

use widestring::U16CStr;
use windows::Win32::System::Diagnostics::Debug::Extensions::{
    IComparableConcept, IDataModelConcept, IEquatableConcept, IIndexableConcept, IIterableConcept,
    IKeyEnumerator, IKeyStore, IModelIterator, IModelMethod, IModelObject, IRawEnumerator,
    IStringDisplayableConcept, SymbolKind,
};
use windows_core::{
    interface, IUnknown, IUnknown_Vtbl, Interface, Ref, BSTR, GUID, HRESULT, PCWSTR,
};

use crate::error::{
    enumeration_step, invalid_argument, object_result, required, ModelError, ModelResult,
};
use crate::host::HostTypeSignature;
use crate::key_store::KeyStore;
use crate::object::ModelObject;
use crate::symbols::HostSymbolEnumerator;

// The windows-rs projection folds GetValue's out parameter into Result,
// losing the diagnostic object that DbgModel permits alongside a failure.
#[interface("5a0c63d9-0526-42b8-960c-9516a3254c85")]
pub(crate) unsafe trait IModelPropertyAccessor: IUnknown {
    fn get_value(
        &self,
        key: PCWSTR,
        context: Ref<IModelObject>,
        value: *mut Option<IModelObject>,
    ) -> HRESULT;
    fn set_value(
        &self,
        key: PCWSTR,
        context: Ref<IModelObject>,
        value: Ref<IModelObject>,
    ) -> HRESULT;
}

#[interface("1a9409f1-f0e0-4b48-9a4e-5783548fb57a")]
pub(crate) unsafe trait IConstructableConcept: IUnknown {
    fn create_instance(
        &self,
        arg_count: u64,
        arguments: *const Option<IModelObject>,
        instance: *mut Option<IModelObject>,
    ) -> HRESULT;
}

#[interface("f798139e-1b2c-4077-8d87-9fa5d044f3eb")]
pub(crate) unsafe trait IDeconstructableConcept: IUnknown {
    fn get_constructable_model_name(
        &self,
        context_object: Ref<IModelObject>,
        model_name: *mut BSTR,
    ) -> HRESULT;
    fn get_constructor_argument_count(
        &self,
        context_object: Ref<IModelObject>,
        argument_count: *mut u64,
    ) -> HRESULT;
    fn get_constructor_arguments(
        &self,
        context_object: Ref<IModelObject>,
        argument_count: u64,
        arguments: *mut Option<IModelObject>,
    ) -> HRESULT;
}

mod sealed {
    pub trait Sealed {}
}

/// A concept wrapper that can be retrieved from or registered on a [`ModelObject`].
///
/// Sealed: only the wrappers in this module implement it.
pub trait Concept: sealed::Sealed + Sized {
    /// The concept's interface IID, used as the concept key.
    #[doc(hidden)]
    const IID: GUID;

    /// Adopts one owned reference to the concept interface.
    ///
    /// # Safety
    ///
    /// `raw` must be a non-null pointer to this concept's exact interface,
    /// carrying one reference that the result takes over.
    #[doc(hidden)]
    unsafe fn from_raw(raw: *mut c_void) -> Self;

    /// Borrows the concept interface pointer.
    #[doc(hidden)]
    fn as_raw(&self) -> *mut c_void;
}

macro_rules! concept {
    ($wrapper:ident, $interface:ident) => {
        impl sealed::Sealed for $wrapper {}

        impl Concept for $wrapper {
            const IID: GUID = <$interface as Interface>::IID;

            unsafe fn from_raw(raw: *mut c_void) -> Self {
                // SAFETY: the caller guarantees `raw` is a non-null pointer to this concept's
                // exact interface carrying one reference, which the result adopts.
                Self(unsafe { <$interface as Interface>::from_raw(raw) })
            }

            fn as_raw(&self) -> *mut c_void {
                self.0.as_raw()
            }
        }
    };
}

/// Collects objects returned through an output array, rejecting null slots.
fn output_array(objects: Vec<Option<IModelObject>>) -> windows_core::Result<Vec<ModelObject>> {
    objects
        .into_iter()
        .map(|object| required(object).map(ModelObject))
        .collect()
}

/// An owned `IDataModelConcept` reference.
#[derive(Clone, Debug)]
pub struct DataModelConcept(pub(crate) IDataModelConcept);

concept!(DataModelConcept, IDataModelConcept);

impl DataModelConcept {
    /// Initializes an object that the model was attached to by a type signature match.
    pub fn initialize_object(
        &self,
        object: &ModelObject,
        matching_signature: Option<&HostTypeSignature>,
        wildcard_matches: Option<&HostSymbolEnumerator>,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; every argument is borrowed for the call and the callee takes any
        // references it keeps.
        unsafe {
            self.0.InitializeObject(
                &object.0,
                matching_signature.map(|signature| &signature.0),
                wildcard_matches.map(|matches| &matches.0),
            )
        }
    }

    /// Returns the name the model was registered under, if it is a named model.
    pub fn name(&self) -> windows_core::Result<BSTR> {
        // SAFETY: live receiver; windows-rs adopts the returned BSTR.
        unsafe { self.0.GetName() }
    }
}

/// An owned `IIterableConcept` reference.
#[derive(Clone, Debug)]
pub struct IterableConcept(pub(crate) IIterableConcept);

concept!(IterableConcept, IIterableConcept);

impl IterableConcept {
    /// Returns the number of indexers the iterator returns per item, or zero if none.
    pub fn default_index_dimensionality(&self, context: &ModelObject) -> windows_core::Result<u64> {
        // SAFETY: live receiver; `context` is borrowed for the call and the result is copied.
        unsafe { self.0.GetDefaultIndexDimensionality(&context.0) }
    }

    /// Returns a new iterator over `context`.
    pub fn iterator(&self, context: &ModelObject) -> windows_core::Result<ModelIterator> {
        // SAFETY: live receiver; `context` is borrowed for the call and windows-rs adopts the
        // AddRef'd [out] interface.
        unsafe { self.0.GetIterator(&context.0) }.map(ModelIterator)
    }
}

/// An item produced by an iterator.
///
/// `metadata` is only populated when requested.
#[derive(Clone, Debug)]
pub struct IteratedItem {
    /// The item's value.
    pub value: ModelObject,
    /// The item's indexers, one per requested dimension.
    pub indexers: Vec<ModelObject>,
    /// The item's metadata, if requested and provided.
    pub metadata: Option<KeyStore>,
}

/// An owned `IModelIterator` reference.
#[derive(Clone, Debug)]
pub struct ModelIterator(pub(crate) IModelIterator);

impl ModelIterator {
    /// Resets the iterator to the first item.
    pub fn reset(&self) -> windows_core::Result<()> {
        // SAFETY: live receiver; there are no arguments or outputs.
        unsafe { self.0.Reset() }
    }

    /// Returns the next item with `dimensions` indexers, or `None` at the end.
    pub fn get_next(&self, dimensions: usize) -> ModelResult<Option<IteratedItem>> {
        self.get_next_into(dimensions, None)
    }

    /// Returns the next item and its metadata, or `None` at the end.
    pub fn get_next_with_metadata(&self, dimensions: usize) -> ModelResult<Option<IteratedItem>> {
        let mut metadata = None;
        let item = self.get_next_into(dimensions, Some(&mut metadata))?;
        Ok(item.map(|item| IteratedItem {
            metadata: metadata.map(KeyStore),
            ..item
        }))
    }

    fn get_next_into(
        &self,
        dimensions: usize,
        metadata: Option<&mut Option<IKeyStore>>,
    ) -> ModelResult<Option<IteratedItem>> {
        let mut value = None;
        let mut indexers = vec![None; dimensions];
        let indexer_slots = (dimensions != 0).then_some(indexers.as_mut_slice());
        let metadata = metadata.map(|slot| slot as *mut Option<IKeyStore>);
        // SAFETY: live receiver; windows-rs passes the indexer buffer's length and pointer. Every
        // out slot starts empty and takes the AddRef'd [out] interfaces, including an error object
        // returned through `value`.
        let status = unsafe { self.0.GetNext(&mut value, indexer_slots, metadata) };
        match enumeration_step(status) {
            Ok(Some(())) => Ok(Some(IteratedItem {
                value: ModelObject(required(value)?),
                indexers: output_array(indexers)?,
                metadata: None,
            })),
            Ok(None) => Ok(None),
            Err(error) => Err(ModelError {
                error,
                object: value.map(ModelObject),
            }),
        }
    }
}

/// An owned `IIndexableConcept` reference.
#[derive(Clone, Debug)]
pub struct IndexableConcept(pub(crate) IIndexableConcept);

concept!(IndexableConcept, IIndexableConcept);

impl IndexableConcept {
    /// Returns the number of indexers the object takes.
    pub fn dimensionality(&self, context: &ModelObject) -> windows_core::Result<u64> {
        // SAFETY: live receiver; `context` is borrowed for the call and the result is copied.
        unsafe { self.0.GetDimensionality(&context.0) }
    }

    /// Gets the element of `context` at `indexers`.
    pub fn get_at(
        &self,
        context: &ModelObject,
        indexers: &[ModelObject],
    ) -> ModelResult<ModelObject> {
        self.get_at_into(context, indexers, None)
    }

    /// Gets the element of `context` at `indexers` and its metadata.
    pub fn get_at_with_metadata(
        &self,
        context: &ModelObject,
        indexers: &[ModelObject],
    ) -> ModelResult<(ModelObject, Option<KeyStore>)> {
        let mut metadata = None;
        let value = self.get_at_into(context, indexers, Some(&mut metadata))?;
        Ok((value, metadata.map(KeyStore)))
    }

    fn get_at_into(
        &self,
        context: &ModelObject,
        indexers: &[ModelObject],
        metadata: Option<&mut Option<IKeyStore>>,
    ) -> ModelResult<ModelObject> {
        let mut value = None;
        let metadata = metadata.map(|slot| slot as *mut Option<IKeyStore>);
        // SAFETY: live receiver; `context` and `indexers` are borrowed for the call and windows-rs
        // passes the indexer slice's length and pointer. `value` and the optional `metadata` slot
        // start empty and take the AddRef'd [out] interfaces, including an error object.
        let status = unsafe {
            self.0.GetAt(
                &context.0,
                ModelObject::as_input_array(indexers),
                &mut value,
                metadata,
            )
        };
        object_result(status, value)
    }

    /// Sets the element of `context` at `indexers` to `value`.
    pub fn set_at(
        &self,
        context: &ModelObject,
        indexers: &[ModelObject],
        value: &ModelObject,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; every argument is borrowed for the call, windows-rs passes the
        // indexer slice's length and pointer, and the callee takes any references it keeps.
        unsafe {
            self.0
                .SetAt(&context.0, ModelObject::as_input_array(indexers), &value.0)
        }
    }
}

/// An owned `IStringDisplayableConcept` reference.
#[derive(Clone, Debug)]
pub struct StringDisplayableConcept(pub(crate) IStringDisplayableConcept);

concept!(StringDisplayableConcept, IStringDisplayableConcept);

impl StringDisplayableConcept {
    /// Converts `context` to a display string, honoring display options in `metadata`.
    pub fn to_display_string(
        &self,
        context: &ModelObject,
        metadata: Option<&KeyStore>,
    ) -> windows_core::Result<BSTR> {
        // SAFETY: live receiver; `context` and `metadata` are borrowed for the call and windows-rs
        // adopts the returned BSTR.
        unsafe {
            self.0
                .ToDisplayString(&context.0, metadata.map(|store| &store.0))
        }
    }
}

/// An owned `IEquatableConcept` reference.
#[derive(Clone, Debug)]
pub struct EquatableConcept(pub(crate) IEquatableConcept);

concept!(EquatableConcept, IEquatableConcept);

impl EquatableConcept {
    /// Returns whether `context` and `other` are equal.
    pub fn are_objects_equal(
        &self,
        context: &ModelObject,
        other: &ModelObject,
    ) -> windows_core::Result<bool> {
        // SAFETY: live receiver; both objects are borrowed for the call and the result is copied.
        unsafe { self.0.AreObjectsEqual(&context.0, &other.0) }
    }
}

/// An owned `IComparableConcept` reference.
#[derive(Clone, Debug)]
pub struct ComparableConcept(pub(crate) IComparableConcept);

concept!(ComparableConcept, IComparableConcept);

impl ComparableConcept {
    /// Compares `context` with `other`, returning a negative, zero or positive ordering.
    pub fn compare_objects(
        &self,
        context: &ModelObject,
        other: &ModelObject,
    ) -> windows_core::Result<i32> {
        // SAFETY: live receiver; both objects are borrowed for the call and the result is copied.
        unsafe { self.0.CompareObjects(&context.0, &other.0) }
    }
}

/// An owned `IConstructableConcept` reference.
#[derive(Clone, Debug)]
pub struct ConstructableConcept(pub(crate) IConstructableConcept);

concept!(ConstructableConcept, IConstructableConcept);

impl ConstructableConcept {
    /// Creates an instance of the model from constructor arguments.
    pub fn create_instance(&self, arguments: &[ModelObject]) -> windows_core::Result<ModelObject> {
        let count = u64::try_from(arguments.len()).map_err(|_| invalid_argument())?;
        let pointer = if arguments.is_empty() {
            std::ptr::null()
        } else {
            ModelObject::as_input_array(arguments).as_ptr()
        };
        let mut instance = None;
        // SAFETY: live receiver; `pointer` is null or addresses `count` borrowed, non-null
        // arguments that outlive the call, and `instance` is an empty out slot released on drop.
        unsafe { self.0.create_instance(count, pointer, &mut instance) }.ok()?;
        required(instance).map(ModelObject)
    }
}

/// An owned `IDeconstructableConcept` reference.
#[derive(Clone, Debug)]
pub struct DeconstructableConcept(pub(crate) IDeconstructableConcept);

concept!(DeconstructableConcept, IDeconstructableConcept);

impl DeconstructableConcept {
    /// Returns the name of the constructable model that can recreate `context`.
    pub fn constructable_model_name(&self, context: &ModelObject) -> windows_core::Result<BSTR> {
        let mut name = BSTR::new();
        // SAFETY: live receiver; `context` is borrowed for the call and `name` is an empty BSTR
        // out slot that takes the callee's string and frees it on drop.
        unsafe { self.0.get_constructable_model_name(&context.0, &mut name) }.ok()?;
        Ok(name)
    }

    /// Returns the constructor arguments that recreate `context`.
    pub fn constructor_arguments(
        &self,
        context: &ModelObject,
    ) -> windows_core::Result<Vec<ModelObject>> {
        let mut count = 0u64;
        // SAFETY: live receiver; `context` is borrowed for the call and `count` is plain data.
        unsafe {
            self.0
                .get_constructor_argument_count(&context.0, &mut count)
        }
        .ok()?;
        let length = usize::try_from(count).map_err(|_| invalid_argument())?;
        let mut arguments = vec![None; length];
        // SAFETY: live receiver; `context` is borrowed for the call and `arguments` holds `count`
        // empty out slots, released on drop.
        unsafe {
            self.0
                .get_constructor_arguments(&context.0, count, arguments.as_mut_ptr())
        }
        .ok()?;
        output_array(arguments)
    }
}

/// A key produced by a key enumerator.
///
/// `metadata` is only populated when requested.
#[derive(Clone, Debug)]
pub struct EnumeratedKey {
    /// The key's name.
    pub name: BSTR,
    /// The key's value, or a reference to the key for a reference enumeration.
    pub value: ModelObject,
    /// The key's metadata, if requested and provided.
    pub metadata: Option<KeyStore>,
}

/// An owned `IKeyEnumerator` reference.
#[derive(Clone, Debug)]
pub struct KeyEnumerator(pub(crate) IKeyEnumerator);

impl KeyEnumerator {
    /// Resets the enumeration to the first key.
    pub fn reset(&self) -> windows_core::Result<()> {
        // SAFETY: live receiver; there are no arguments or outputs.
        unsafe { self.0.Reset() }
    }

    /// Returns the next key, or `None` at the end of the enumeration.
    pub fn get_next(&self) -> windows_core::Result<Option<EnumeratedKey>> {
        self.get_next_into(None)
    }

    /// Returns the next key and its metadata, or `None` at the end of the enumeration.
    pub fn get_next_with_metadata(&self) -> windows_core::Result<Option<EnumeratedKey>> {
        let mut metadata = None;
        let key = self.get_next_into(Some(&mut metadata))?;
        Ok(key.map(|key| EnumeratedKey {
            metadata: metadata.map(KeyStore),
            ..key
        }))
    }

    fn get_next_into(
        &self,
        metadata: Option<&mut Option<IKeyStore>>,
    ) -> windows_core::Result<Option<EnumeratedKey>> {
        let mut name = BSTR::new();
        let mut value = None;
        let metadata = metadata.map(|slot| slot as *mut Option<IKeyStore>);
        // SAFETY: live receiver; every out slot starts empty and windows-rs frees or releases
        // whatever the callee stores in it.
        let status = unsafe { self.0.GetNext(&mut name, Some(&mut value), metadata) };
        Ok(match enumeration_step(status)? {
            Some(()) => Some(EnumeratedKey {
                name,
                value: ModelObject(required(value)?),
                metadata: None,
            }),
            None => None,
        })
    }
}

/// A native child produced by a raw enumerator.
#[derive(Clone, Debug)]
pub struct EnumeratedRawValue {
    /// The child's name.
    pub name: BSTR,
    /// The child's symbol kind.
    pub kind: SymbolKind,
    /// The child's value, or a reference to it for a reference enumeration.
    pub value: ModelObject,
}

/// An owned `IRawEnumerator` reference.
#[derive(Clone, Debug)]
pub struct RawEnumerator(pub(crate) IRawEnumerator);

impl RawEnumerator {
    /// Resets the enumeration to the first child.
    pub fn reset(&self) -> windows_core::Result<()> {
        // SAFETY: live receiver; there are no arguments or outputs.
        unsafe { self.0.Reset() }
    }

    /// Returns the next native child, or `None` at the end of the enumeration.
    pub fn get_next(&self) -> windows_core::Result<Option<EnumeratedRawValue>> {
        let mut name = BSTR::new();
        let mut kind = SymbolKind::default();
        let mut value = None;
        // SAFETY: live receiver; every out slot starts empty or is plain data, and windows-rs
        // frees or releases whatever the callee stores in it.
        let status = unsafe {
            self.0
                .GetNext(Some(&mut name), Some(&mut kind), Some(&mut value))
        };
        Ok(match enumeration_step(status)? {
            Some(()) => Some(EnumeratedRawValue {
                name,
                kind,
                value: ModelObject(required(value)?),
            }),
            None => None,
        })
    }
}

/// An owned `IModelMethod` reference.
#[derive(Clone, Debug)]
pub struct ModelMethod(pub(crate) IModelMethod);

impl ModelMethod {
    /// Calls the method with `context` as its instance.
    pub fn call(
        &self,
        context: &ModelObject,
        arguments: &[ModelObject],
    ) -> ModelResult<ModelObject> {
        self.call_into(context, arguments, None)
    }

    /// Calls the method and returns the result's metadata.
    pub fn call_with_metadata(
        &self,
        context: &ModelObject,
        arguments: &[ModelObject],
    ) -> ModelResult<(ModelObject, Option<KeyStore>)> {
        let mut metadata = None;
        let result = self.call_into(context, arguments, Some(&mut metadata))?;
        Ok((result, metadata.map(KeyStore)))
    }

    fn call_into(
        &self,
        context: &ModelObject,
        arguments: &[ModelObject],
        metadata: Option<&mut Option<IKeyStore>>,
    ) -> ModelResult<ModelObject> {
        let mut result = None;
        let metadata = metadata.map(|slot| slot as *mut Option<IKeyStore>);
        // SAFETY: live receiver; `context` and `arguments` are borrowed for the call, and
        // windows-rs passes the argument slice's pointer and length. `result` and the optional
        // `metadata` slot start empty and take the AddRef'd [out] interfaces, including an error
        // object on failure.
        let status = unsafe {
            self.0.Call(
                &context.0,
                ModelObject::as_input_array(arguments),
                &mut result,
                metadata,
            )
        };
        object_result(status, result)
    }
}

/// An owned `IModelPropertyAccessor` reference.
#[derive(Clone, Debug)]
pub struct PropertyAccessor(pub(crate) IModelPropertyAccessor);

impl PropertyAccessor {
    /// Reads the property named `key` for `context`.
    pub fn get_value(&self, key: &U16CStr, context: &ModelObject) -> ModelResult<ModelObject> {
        let mut value = None;
        // SAFETY: key and context outlive the call. The empty slot takes
        // the owned interface on success or the diagnostic on failure.
        let status = unsafe {
            self.0
                .get_value(PCWSTR(key.as_ptr()), &context.0, &mut value)
        };
        object_result(status.ok(), value)
    }

    /// Writes the property named `key` for `context`.
    pub fn set_value(
        &self,
        key: &U16CStr,
        context: &ModelObject,
        value: &ModelObject,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; `key`, `context` and `value` are borrowed for the call, and the
        // callee takes any references it keeps.
        unsafe { self.0.set_value(PCWSTR(key.as_ptr()), &context.0, &value.0) }.ok()
    }
}

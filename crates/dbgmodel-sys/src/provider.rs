//! Traits and adapters for implementing DbgModel concepts and related objects
//! in Rust.
//!
//! Factories take implementations by `Rc`, so one value implementing several
//! traits can back several adapters by passing `Rc::clone` to each factory.
//!
//! Each `*_object` function wraps a trait implementation in a COM object and
//! returns the matching wrapper from [`crate::concepts`]. The objects
//! are not agile: they do not implement `IAgileObject` or the free-threaded
//! marshaler, and every callback runs only on the thread that created the
//! object; calls from another thread fail with `RPC_E_WRONG_THREAD`.
//!
//! Inputs are borrowed for the duration of a callback as wrapper views over
//! the caller's references, without AddRef. Outputs follow COM rules: out
//! slots may be uninitialized on entry, so they are written without reading
//! or releasing their previous contents, and on failure they are set to null
//! or, where the interface allows it, to an error object.
//!
//! # Reentrancy
//!
//! Any DbgModel call made from a callback may call back into the same
//! implementation on the same thread, because where a call lands depends on
//! the models registered at run time. Trait methods therefore take `&self`,
//! and mutable state needs interior mutability. Use [`RefCell::try_borrow`]
//! and [`RefCell::try_borrow_mut`] and return an error on conflict:
//! `borrow` and `borrow_mut` panic, and a panic in a callback aborts the
//! debugger process. A conflict can only occur while some borrow is held
//! across a DbgModel call, so `borrow` is safe only for a borrow that ends
//! before any DbgModel call. Do not hold a mutable borrow across a DbgModel
//! call.
//!
//! [`RefCell::try_borrow`]: std::cell::RefCell::try_borrow
//! [`RefCell::try_borrow_mut`]: std::cell::RefCell::try_borrow_mut

use std::mem::MaybeUninit;
use std::rc::Rc;

use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER, S_OK};
use windows::Win32::System::Diagnostics::Debug::Extensions::{
    IComparableConcept, IComparableConcept_Impl, IDataModelConcept, IDataModelConcept_Impl,
    IDebugHostSymbolEnumerator, IDebugHostTypeSignature, IEquatableConcept, IEquatableConcept_Impl,
    IIndexableConcept, IIndexableConcept_Impl, IIterableConcept, IIterableConcept_Impl, IKeyStore,
    IModelIterator, IModelIterator_Impl, IModelMethod, IModelMethod_Impl, IModelObject,
    IStringDisplayableConcept, IStringDisplayableConcept_Impl,
};
use windows_core::{implement, ComObject, OutRef, Ref, BSTR, HRESULT, PCWSTR};

use crate::concepts::{
    self, IConstructableConcept, IConstructableConcept_Impl, IDeconstructableConcept,
    IDeconstructableConcept_Impl, IModelPropertyAccessor, IModelPropertyAccessor_Impl,
    IteratedItem,
};
use crate::error::{invalid_argument, ModelErrorKind, ModelResult};
use crate::host::HostTypeSignature;
use crate::key_store::KeyStore;
use crate::object::ModelObject;
use crate::symbols::HostSymbolEnumerator;
use crate::thread::ThreadBound;

/// Implements `IDataModelConcept` for a data model attached to objects.
pub trait DataModelConcept: 'static {
    /// Initializes an object that the model was attached to by a type signature match.
    ///
    /// The default does nothing.
    fn initialize_object(
        &self,
        object: &ModelObject,
        matching_signature: Option<&HostTypeSignature>,
        wildcard_matches: Option<&HostSymbolEnumerator>,
    ) -> windows_core::Result<()> {
        let _ = (object, matching_signature, wildcard_matches);
        Ok(())
    }

    /// Returns the name the model was registered under, or `None` if it is not a named model.
    fn name(&self) -> Option<&str>;
}

/// Implements `IModelPropertyAccessor` for a property key.
pub trait PropertyAccessor: 'static {
    /// Returns the property's value for `context`.
    /// A failure may supply a diagnostic object alongside the HRESULT.
    fn get_value(&self, context: &ModelObject) -> ModelResult<ModelObject>;
    /// Sets the property's value for `context`.
    fn set_value(&self, context: &ModelObject, value: &ModelObject) -> windows_core::Result<()>;
}

/// Implements `IModelMethod` for a callable key.
pub trait ModelMethod: 'static {
    /// Calls the method with `context` as its instance.
    ///
    /// On failure, an error object in the returned error is passed back to
    /// the caller.
    fn call(&self, context: &ModelObject, arguments: &[ModelObject]) -> ModelResult<ModelObject>;
}

/// Implements `IIterableConcept` so objects can be iterated.
pub trait IterableConcept: 'static {
    /// Returns the number of indexers the iterator returns per item, or zero if none.
    fn default_index_dimensionality(&self, context: &ModelObject) -> windows_core::Result<u64>;
    /// Returns a new iterator over `context`.
    fn get_iterator(&self, context: &ModelObject) -> windows_core::Result<concepts::ModelIterator>;
}

/// Implements `IModelIterator` for an iterator returned by an [`IterableConcept`].
pub trait ModelIterator: 'static {
    /// Resets the iterator to the first item.
    fn reset(&self) -> windows_core::Result<()>;
    /// Returns the next item, or `None` at the end.
    ///
    /// The item must have exactly `dimensions` indexers. Its metadata is
    /// discarded if the caller did not request metadata.
    fn next(&self, dimensions: usize) -> ModelResult<Option<IteratedItem>>;
}

/// Implements `IIndexableConcept` so objects can be indexed.
pub trait IndexableConcept: 'static {
    /// Returns the number of indexers the object takes.
    fn dimensionality(&self, context: &ModelObject) -> windows_core::Result<u64>;
    /// Gets the element of `context` at `indexers` and its optional metadata.
    ///
    /// The metadata is discarded if the caller did not request metadata.
    fn get_at(
        &self,
        context: &ModelObject,
        indexers: &[ModelObject],
    ) -> ModelResult<(ModelObject, Option<KeyStore>)>;
    /// Sets the element of `context` at `indexers` to `value`.
    fn set_at(
        &self,
        context: &ModelObject,
        indexers: &[ModelObject],
        value: &ModelObject,
    ) -> windows_core::Result<()>;
}

/// Implements `IStringDisplayableConcept` so objects have a display string.
pub trait StringDisplayableConcept: 'static {
    /// Converts `context` to a display string, honoring display options in `metadata`.
    fn to_display_string(
        &self,
        context: &ModelObject,
        metadata: Option<&KeyStore>,
    ) -> windows_core::Result<BSTR>;
}

/// Implements `IEquatableConcept` so objects can be compared for equality.
pub trait EquatableConcept: 'static {
    /// Returns whether `context` and `other` are equal.
    fn are_objects_equal(
        &self,
        context: &ModelObject,
        other: &ModelObject,
    ) -> windows_core::Result<bool>;
}

/// Implements `IComparableConcept` so objects can be ordered.
pub trait ComparableConcept: 'static {
    /// Compares `context` with `other`, returning a negative, zero or positive ordering.
    fn compare_objects(
        &self,
        context: &ModelObject,
        other: &ModelObject,
    ) -> windows_core::Result<i32>;
}

/// Implements `IConstructableConcept` so a model can create instances.
pub trait ConstructableConcept: 'static {
    /// Creates an instance of the model from constructor arguments.
    fn create_instance(&self, arguments: &[ModelObject]) -> windows_core::Result<ModelObject>;
}

/// Implements `IDeconstructableConcept` so objects can be recreated from arguments.
pub trait DeconstructableConcept: 'static {
    /// Returns the name of the constructable model that can recreate `context`.
    fn constructable_model_name(&self, context: &ModelObject) -> windows_core::Result<&str>;
    /// Returns the constructor arguments that recreate `context`.
    ///
    /// Must return the same number of arguments each time it is called for
    /// the same object; DbgModel asks for the count and the values separately.
    fn constructor_arguments(
        &self,
        context: &ModelObject,
    ) -> windows_core::Result<Vec<ModelObject>>;
}

/// Borrows a required object argument as a wrapper view, without AddRef.
fn object<'a>(argument: &'a Ref<'_, IModelObject>) -> windows_core::Result<&'a ModelObject> {
    argument.ok().map(ModelObject::from_ref)
}

/// Borrows the objects in a COM input array as wrapper views, without AddRef.
///
/// # Safety
///
/// If `count` is nonzero, `pointer` must address `count` initialized,
/// readable interface slots that stay valid for `'a`.
unsafe fn read_input_array<'a>(
    count: u64,
    pointer: *const Option<IModelObject>,
) -> windows_core::Result<&'a [ModelObject]> {
    let count = usize::try_from(count).map_err(|_| invalid_argument())?;
    if count == 0 {
        return Ok(&[]);
    }
    if pointer.is_null() {
        return Err(windows_core::Error::from_hresult(E_POINTER));
    }
    // SAFETY: `pointer` is non-null, and the caller guarantees it addresses `count` initialized
    // slots that stay valid for `'a`.
    let slots = unsafe { std::slice::from_raw_parts(pointer, count) };
    ModelObject::from_input_array(slots).ok_or_else(|| windows_core::Error::from_hresult(E_POINTER))
}

/// Fills a COM output array, padding with null, without reading or
/// releasing its previous contents.
///
/// # Safety
///
/// `pointer` must address `count` writable interface slots, which may be
/// uninitialized.
unsafe fn write_output_array(
    pointer: *mut Option<IModelObject>,
    count: usize,
    values: Vec<ModelObject>,
) {
    // SAFETY: the caller guarantees `pointer` addresses `count` writable slots. `MaybeUninit`
    // makes no claim about the slots' current contents, and writing through it drops nothing.
    let slots = unsafe {
        std::slice::from_raw_parts_mut(pointer.cast::<MaybeUninit<Option<IModelObject>>>(), count)
    };
    let mut values = values.into_iter();
    for slot in slots {
        slot.write(values.next().map(|value| value.0));
    }
}

fn write_object(
    slot: OutRef<IModelObject>,
    value: Option<ModelObject>,
) -> windows_core::Result<()> {
    if slot.is_null() {
        Ok(())
    } else {
        slot.write(value.map(|value| value.0))
    }
}

fn write_metadata(slot: OutRef<IKeyStore>, value: Option<KeyStore>) -> windows_core::Result<()> {
    if slot.is_null() {
        Ok(())
    } else {
        slot.write(value.map(|value| value.0))
    }
}

// IDataModelConcept

#[implement(IDataModelConcept, Agile = false)]
struct DataModelConceptObject {
    inner: ThreadBound<Rc<dyn DataModelConcept>>,
}

/// Wraps `implementation` in a COM object implementing `IDataModelConcept`.
pub fn data_model_concept_object(
    implementation: Rc<impl DataModelConcept>,
) -> concepts::DataModelConcept {
    concepts::DataModelConcept(
        ComObject::new(DataModelConceptObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IDataModelConcept_Impl for DataModelConceptObject_Impl {
    fn InitializeObject(
        &self,
        model_object: Ref<IModelObject>,
        matching_type_signature: Ref<IDebugHostTypeSignature>,
        wildcard_matches: Ref<IDebugHostSymbolEnumerator>,
    ) -> windows_core::Result<()> {
        self.inner.get()?.initialize_object(
            object(&model_object)?,
            matching_type_signature
                .as_ref()
                .map(HostTypeSignature::from_ref),
            wildcard_matches
                .as_ref()
                .map(HostSymbolEnumerator::from_ref),
        )
    }

    fn GetName(&self) -> windows_core::Result<BSTR> {
        let name = self
            .inner
            .get()?
            .name()
            .ok_or_else(|| ModelErrorKind::NotImplemented.into_windows_error())?;
        crate::bstr_from_str(name)
    }
}

// IModelPropertyAccessor

#[implement(IModelPropertyAccessor, Agile = false)]
struct PropertyAccessorObject {
    inner: ThreadBound<Rc<dyn PropertyAccessor>>,
}

/// Wraps `implementation` in a COM object implementing `IModelPropertyAccessor`.
pub fn property_accessor_object(
    implementation: Rc<impl PropertyAccessor>,
) -> concepts::PropertyAccessor {
    concepts::PropertyAccessor(
        ComObject::new(PropertyAccessorObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IModelPropertyAccessor_Impl for PropertyAccessorObject_Impl {
    unsafe fn get_value(
        &self,
        _key: PCWSTR,
        context: Ref<IModelObject>,
        value: *mut Option<IModelObject>,
    ) -> HRESULT {
        if value.is_null() {
            return E_POINTER;
        }
        let outcome = (|| self.inner.get()?.get_value(object(&context)?))();
        let (result, status) = match outcome {
            Ok(object) => (Some(object), S_OK),
            Err(error) => (error.object, error.error.code()),
        };
        // SAFETY: GetValue supplies a writable, potentially uninitialized
        // slot. Transfer the owned reference without reading the old slot.
        unsafe { value.write(result.map(|object| object.0)) };
        status
    }

    unsafe fn set_value(
        &self,
        _key: PCWSTR,
        context: Ref<IModelObject>,
        value: Ref<IModelObject>,
    ) -> HRESULT {
        (|| {
            self.inner
                .get()?
                .set_value(object(&context)?, object(&value)?)
        })()
        .into()
    }
}

// IModelMethod

type MethodCallback = dyn Fn(Option<&ModelObject>, &[ModelObject]) -> ModelResult<ModelObject>;

#[implement(IModelMethod, Agile = false)]
struct MethodObject {
    inner: ThreadBound<Box<MethodCallback>>,
}

/// Wraps `implementation` in a COM object implementing `IModelMethod`.
pub fn method_object(implementation: Rc<impl ModelMethod>) -> concepts::ModelMethod {
    callable(Box::new(move |context, arguments| {
        implementation.call(context.ok_or(E_POINTER)?, arguments)
    }))
}

/// Boxes a standalone function. Unlike a method, it needs no receiver.
pub fn function_object(
    function: impl Fn(&[ModelObject]) -> ModelResult<ModelObject> + 'static,
) -> concepts::ModelMethod {
    callable(Box::new(move |_, arguments| function(arguments)))
}

fn callable(callback: Box<MethodCallback>) -> concepts::ModelMethod {
    concepts::ModelMethod(
        ComObject::new(MethodObject {
            inner: ThreadBound::new(callback),
        })
        .into_interface(),
    )
}

impl IModelMethod_Impl for MethodObject_Impl {
    fn Call(
        &self,
        context: Ref<IModelObject>,
        argument_count: u64,
        arguments: *const Option<IModelObject>,
        result: OutRef<IModelObject>,
        metadata: OutRef<IKeyStore>,
    ) -> windows_core::Result<()> {
        let outcome = (|| -> ModelResult<ModelObject> {
            let inner = self.inner.get()?;
            // IModelMethod::Call permits a null receiver for function aliases.
            let context = context.as_ref().map(ModelObject::from_ref);
            // SAFETY: IModelMethod::Call passes `argument_count` initialized
            // arguments in `arguments`, valid for the duration of the call.
            let arguments = unsafe { read_input_array(argument_count, arguments) }?;
            inner(context, arguments)
        })();
        write_metadata(metadata, None)?;
        match outcome {
            Ok(value) => result.write(Some(value.0)),
            Err(error) => {
                write_object(result, error.object)?;
                Err(error.error)
            }
        }
    }
}

// IIterableConcept and IModelIterator

#[implement(IIterableConcept, Agile = false)]
struct IterableConceptObject {
    inner: ThreadBound<Rc<dyn IterableConcept>>,
}

/// Wraps `implementation` in a COM object implementing `IIterableConcept`.
pub fn iterable_concept_object(
    implementation: Rc<impl IterableConcept>,
) -> concepts::IterableConcept {
    concepts::IterableConcept(
        ComObject::new(IterableConceptObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IIterableConcept_Impl for IterableConceptObject_Impl {
    fn GetDefaultIndexDimensionality(
        &self,
        context: Ref<IModelObject>,
    ) -> windows_core::Result<u64> {
        self.inner
            .get()?
            .default_index_dimensionality(object(&context)?)
    }

    fn GetIterator(&self, context: Ref<IModelObject>) -> windows_core::Result<IModelIterator> {
        self.inner
            .get()?
            .get_iterator(object(&context)?)
            .map(|iterator| iterator.0)
    }
}

#[implement(IModelIterator, Agile = false)]
struct ModelIteratorObject {
    inner: ThreadBound<Rc<dyn ModelIterator>>,
}

/// Wraps `implementation` in a COM object implementing `IModelIterator`.
pub fn model_iterator_object(implementation: Rc<impl ModelIterator>) -> concepts::ModelIterator {
    concepts::ModelIterator(
        ComObject::new(ModelIteratorObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IModelIterator_Impl for ModelIteratorObject_Impl {
    fn Reset(&self) -> windows_core::Result<()> {
        self.inner.get()?.reset()
    }

    fn GetNext(
        &self,
        object: OutRef<IModelObject>,
        dimensions: u64,
        indexers: *mut Option<IModelObject>,
        metadata: OutRef<IKeyStore>,
    ) -> windows_core::Result<()> {
        let dimensions = usize::try_from(dimensions).ok();
        let outcome = (|| -> ModelResult<Option<IteratedItem>> {
            let dimensions = dimensions.ok_or(E_INVALIDARG)?;
            if dimensions != 0 && indexers.is_null() {
                return Err(E_POINTER.into());
            }
            let item = self.inner.get()?.next(dimensions)?;
            if item
                .as_ref()
                .is_some_and(|item| item.indexers.len() != dimensions)
            {
                return Err(E_INVALIDARG.into());
            }
            Ok(item)
        })();
        let (value, item_indexers, item_metadata, result) = match outcome {
            Ok(Some(item)) => (Some(item.value), item.indexers, item.metadata, Ok(())),
            Ok(None) => (
                None,
                Vec::new(),
                None,
                Err(ModelErrorKind::Bounds.into_windows_error()),
            ),
            Err(error) => (error.object, Vec::new(), None, Err(error.error)),
        };
        if let Some(dimensions) = dimensions.filter(|dimensions| *dimensions != 0) {
            if !indexers.is_null() {
                // SAFETY: IModelIterator::GetNext passes `dimensions` writable
                // indexer slots in `indexers`, which is non-null.
                unsafe { write_output_array(indexers, dimensions, item_indexers) };
            }
        }
        write_metadata(metadata, item_metadata)?;
        write_object(object, value)?;
        result
    }
}

// IIndexableConcept

#[implement(IIndexableConcept, Agile = false)]
struct IndexableConceptObject {
    inner: ThreadBound<Rc<dyn IndexableConcept>>,
}

/// Wraps `implementation` in a COM object implementing `IIndexableConcept`.
pub fn indexable_concept_object(
    implementation: Rc<impl IndexableConcept>,
) -> concepts::IndexableConcept {
    concepts::IndexableConcept(
        ComObject::new(IndexableConceptObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IIndexableConcept_Impl for IndexableConceptObject_Impl {
    fn GetDimensionality(&self, context: Ref<IModelObject>) -> windows_core::Result<u64> {
        self.inner.get()?.dimensionality(object(&context)?)
    }

    fn GetAt(
        &self,
        context: Ref<IModelObject>,
        indexer_count: u64,
        indexers: *const Option<IModelObject>,
        value: OutRef<IModelObject>,
        metadata: OutRef<IKeyStore>,
    ) -> windows_core::Result<()> {
        let outcome = (|| -> ModelResult<(ModelObject, Option<KeyStore>)> {
            let inner = self.inner.get()?;
            let context = object(&context)?;
            // SAFETY: IIndexableConcept::GetAt passes `indexer_count`
            // initialized indexers in `indexers`, valid for the call.
            let indexers = unsafe { read_input_array(indexer_count, indexers) }?;
            inner.get_at(context, indexers)
        })();
        match outcome {
            Ok((result, result_metadata)) => {
                write_metadata(metadata, result_metadata)?;
                value.write(Some(result.0))
            }
            Err(error) => {
                write_metadata(metadata, None)?;
                write_object(value, error.object)?;
                Err(error.error)
            }
        }
    }

    fn SetAt(
        &self,
        context: Ref<IModelObject>,
        indexer_count: u64,
        indexers: *const Option<IModelObject>,
        value: Ref<IModelObject>,
    ) -> windows_core::Result<()> {
        let inner = self.inner.get()?;
        // SAFETY: IIndexableConcept::SetAt passes `indexer_count` initialized
        // indexers in `indexers`, valid for the call.
        let indexers = unsafe { read_input_array(indexer_count, indexers) }?;
        inner.set_at(object(&context)?, indexers, object(&value)?)
    }
}

// IStringDisplayableConcept, IEquatableConcept, IComparableConcept

#[implement(IStringDisplayableConcept, Agile = false)]
struct StringDisplayableConceptObject {
    inner: ThreadBound<Rc<dyn StringDisplayableConcept>>,
}

/// Wraps `implementation` in a COM object implementing `IStringDisplayableConcept`.
pub fn string_displayable_concept_object(
    implementation: Rc<impl StringDisplayableConcept>,
) -> concepts::StringDisplayableConcept {
    concepts::StringDisplayableConcept(
        ComObject::new(StringDisplayableConceptObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IStringDisplayableConcept_Impl for StringDisplayableConceptObject_Impl {
    fn ToDisplayString(
        &self,
        context: Ref<IModelObject>,
        metadata: Ref<IKeyStore>,
    ) -> windows_core::Result<BSTR> {
        self.inner
            .get()?
            .to_display_string(object(&context)?, metadata.as_ref().map(KeyStore::from_ref))
    }
}

#[implement(IEquatableConcept, Agile = false)]
struct EquatableConceptObject {
    inner: ThreadBound<Rc<dyn EquatableConcept>>,
}

/// Wraps `implementation` in a COM object implementing `IEquatableConcept`.
pub fn equatable_concept_object(
    implementation: Rc<impl EquatableConcept>,
) -> concepts::EquatableConcept {
    concepts::EquatableConcept(
        ComObject::new(EquatableConceptObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IEquatableConcept_Impl for EquatableConceptObject_Impl {
    fn AreObjectsEqual(
        &self,
        context: Ref<IModelObject>,
        other: Ref<IModelObject>,
    ) -> windows_core::Result<bool> {
        self.inner
            .get()?
            .are_objects_equal(object(&context)?, object(&other)?)
    }
}

#[implement(IComparableConcept, Agile = false)]
struct ComparableConceptObject {
    inner: ThreadBound<Rc<dyn ComparableConcept>>,
}

/// Wraps `implementation` in a COM object implementing `IComparableConcept`.
pub fn comparable_concept_object(
    implementation: Rc<impl ComparableConcept>,
) -> concepts::ComparableConcept {
    concepts::ComparableConcept(
        ComObject::new(ComparableConceptObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IComparableConcept_Impl for ComparableConceptObject_Impl {
    fn CompareObjects(
        &self,
        context: Ref<IModelObject>,
        other: Ref<IModelObject>,
    ) -> windows_core::Result<i32> {
        self.inner
            .get()?
            .compare_objects(object(&context)?, object(&other)?)
    }
}

// IConstructableConcept and IDeconstructableConcept

#[implement(IConstructableConcept, Agile = false)]
struct ConstructableConceptObject {
    inner: ThreadBound<Rc<dyn ConstructableConcept>>,
}

/// Wraps `implementation` in a COM object implementing `IConstructableConcept`.
pub fn constructable_concept_object(
    implementation: Rc<impl ConstructableConcept>,
) -> concepts::ConstructableConcept {
    concepts::ConstructableConcept(
        ComObject::new(ConstructableConceptObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IConstructableConcept_Impl for ConstructableConceptObject_Impl {
    unsafe fn create_instance(
        &self,
        argument_count: u64,
        arguments: *const Option<IModelObject>,
        instance: *mut Option<IModelObject>,
    ) -> HRESULT {
        if instance.is_null() {
            return E_POINTER;
        }
        let outcome = (|| -> windows_core::Result<ModelObject> {
            let inner = self.inner.get()?;
            // SAFETY: IConstructableConcept::CreateInstance passes
            // `argument_count` initialized arguments in `arguments`, valid for
            // the call.
            let arguments = unsafe { read_input_array(argument_count, arguments) }?;
            inner.create_instance(arguments)
        })();
        let (value, status) = match outcome {
            Ok(value) => (Some(value.0), S_OK),
            Err(error) => (None, error.code()),
        };
        // SAFETY: `instance` is a non-null out slot that may be uninitialized;
        // `write` neither reads nor drops its previous contents.
        unsafe { instance.write(value) };
        status
    }
}

#[implement(IDeconstructableConcept, Agile = false)]
struct DeconstructableConceptObject {
    inner: ThreadBound<Rc<dyn DeconstructableConcept>>,
}

/// Wraps `implementation` in a COM object implementing `IDeconstructableConcept`.
pub fn deconstructable_concept_object(
    implementation: Rc<impl DeconstructableConcept>,
) -> concepts::DeconstructableConcept {
    concepts::DeconstructableConcept(
        ComObject::new(DeconstructableConceptObject {
            inner: ThreadBound::new(implementation),
        })
        .into_interface(),
    )
}

impl IDeconstructableConcept_Impl for DeconstructableConceptObject_Impl {
    unsafe fn get_constructable_model_name(
        &self,
        context: Ref<IModelObject>,
        model_name: *mut BSTR,
    ) -> HRESULT {
        if model_name.is_null() {
            return E_POINTER;
        }
        let outcome = self
            .inner
            .get()
            .and_then(|inner| inner.constructable_model_name(object(&context)?))
            .and_then(crate::bstr_from_str);
        let (value, status) = match outcome {
            Ok(name) => (name, S_OK),
            Err(error) => (BSTR::new(), error.code()),
        };
        // SAFETY: `model_name` is a non-null out slot that may be
        // uninitialized; `write` neither reads nor frees its previous
        // contents, and ownership of the string passes to the caller.
        unsafe { model_name.write(value) };
        status
    }

    unsafe fn get_constructor_argument_count(
        &self,
        context: Ref<IModelObject>,
        argument_count: *mut u64,
    ) -> HRESULT {
        if argument_count.is_null() {
            return E_POINTER;
        }
        let outcome = (|| -> windows_core::Result<u64> {
            let arguments = self.inner.get()?.constructor_arguments(object(&context)?)?;
            u64::try_from(arguments.len()).map_err(|_| invalid_argument())
        })();
        let (value, status) = match outcome {
            Ok(count) => (count, S_OK),
            Err(error) => (0, error.code()),
        };
        // SAFETY: `argument_count` is a non-null out slot for plain data.
        unsafe { argument_count.write(value) };
        status
    }

    unsafe fn get_constructor_arguments(
        &self,
        context: Ref<IModelObject>,
        argument_count: u64,
        arguments: *mut Option<IModelObject>,
    ) -> HRESULT {
        let Ok(count) = usize::try_from(argument_count) else {
            return E_INVALIDARG;
        };
        if count != 0 && arguments.is_null() {
            return E_POINTER;
        }
        let outcome = (|| -> windows_core::Result<Vec<ModelObject>> {
            let values = self.inner.get()?.constructor_arguments(object(&context)?)?;
            if values.len() != count {
                return Err(invalid_argument());
            }
            Ok(values)
        })();
        let (values, status) = match outcome {
            Ok(values) => (values, S_OK),
            Err(error) => (Vec::new(), error.code()),
        };
        if count != 0 {
            // SAFETY: IDeconstructableConcept::GetConstructorArguments passes
            // `argument_count` writable slots in `arguments`, which is
            // non-null.
            unsafe { write_output_array(arguments, count, values) };
        }
        status
    }
}

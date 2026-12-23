use std::borrow::Cow;
use std::ops::Deref;

use dbgmodel_sys::concepts::{
    ComparableConcept, ConstructableConcept, DeconstructableConcept, EquatableConcept,
    IndexableConcept, IterableConcept, StringDisplayableConcept,
};
use dbgmodel_sys::{Concept, IntrinsicScalar, ModelObject, E_NOT_SET};
use windows::Win32::Foundation::{E_BOUNDS, E_INVALIDARG, E_NOINTERFACE};
use windows_core::BSTR;

use crate::name::wide;
use crate::{
    Error, Host, HostContext, Intrinsic, Location, Metadata, Name, ObjectKind, RawSearchFlags,
    SymbolKind, Type,
};

mod iter;
mod session;
pub use iter::{
    Cursor, IteratedObject, Key, KeyEnumerator, ModelCursor, ModelIterator, RawEnumerator, RawValue,
};
pub use session::SessionObject;

/// An owned, storable DbgModel object handle.
///
/// Reading an object's own state (its kind, intrinsic value, location, type,
/// native fields, ...) cannot run extension-provided code and needs no [`Host`].
///
/// Operations that may run extension code normally need a host, either explicitly
/// ([`Object::cursor`]) or via the short-lived [`ObjectRef`] view returned
/// by [`Object::with`]. An `ObjectRef` borrows the host, so holding one
/// rules out exclusive borrows of
/// [`ModelCell`](crate::ModelCell) state for as long as it is alive. For
/// traversal across callbacks, see [`ObjectRef::into_session`].
///
/// An `Object` alone cannot run extension code; bind it to a host first:
///
/// ```compile_fail,E0599
/// fn _name(object: &dbgmodel::Object) -> Result<dbgmodel::Object, dbgmodel::Error> {
///     object.get_key("Name") // error: no method `get_key` on `&Object`
/// }
/// ```
#[repr(transparent)]
#[derive(Clone)]
pub struct Object(ModelObject);

impl Object {
    pub(crate) fn from_sys(object: ModelObject) -> Self {
        Self(object)
    }

    pub(crate) fn from_sys_ref(object: &ModelObject) -> &Self {
        &Self::from_sys_slice(std::slice::from_ref(object))[0]
    }

    #[allow(unsafe_code)]
    pub(crate) fn from_sys_slice(objects: &[ModelObject]) -> &[Self] {
        // SAFETY: Object is transparent over ModelObject with no additional
        // invariants. The slice borrows the same handles for the same lifetime.
        unsafe { std::slice::from_raw_parts(objects.as_ptr().cast(), objects.len()) }
    }

    #[allow(unsafe_code)]
    fn as_sys_slice(objects: &[Self]) -> &[ModelObject] {
        // SAFETY: Object is transparent over ModelObject. The shared view
        // preserves the length and cannot outlive the original slice.
        unsafe { std::slice::from_raw_parts(objects.as_ptr().cast(), objects.len()) }
    }

    pub(crate) fn as_sys(&self) -> &ModelObject {
        &self.0
    }

    pub(crate) fn into_sys(self) -> ModelObject {
        self.0
    }

    /// Binds this object to `host`, giving access to engine operations.
    pub fn with<'h>(&'h self, host: &'h Host) -> ObjectRef<'h> {
        ObjectRef {
            host,
            object: Cow::Borrowed(self),
        }
    }

    /// Opens a value cursor that can outlive this callback. Each step needs
    /// a host, but neither the host nor this object is borrowed by the cursor.
    /// For indices or metadata use [`ObjectRef::iter_with_indices`] instead.
    pub fn cursor(&self, host: &Host) -> Result<ModelCursor, Error> {
        self.create_cursor(host, &self.concept::<IterableConcept>()?)
    }

    fn create_cursor(
        &self,
        _host: &Host,
        iterable: &IterableConcept,
    ) -> Result<ModelCursor, Error> {
        iterable
            .iterator(self.as_sys())
            .map(ModelCursor::new)
            .map_err(|error| Error::from_windows("IIterableConcept::GetIterator failed", error))
    }

    /// Stores `value` and `metadata` under `key` directly, without running
    /// property setters (`IModelObject::SetKey`).
    pub(crate) fn define_key<'a>(
        &self,
        key: impl Into<Name<'a>>,
        value: &Self,
        metadata: Option<&Metadata>,
    ) -> Result<(), Error> {
        let key = wide(key)?;
        self.0
            .set_key(&key, &value.0, metadata.map(Metadata::as_sys))
            .map_err(|error| Error::from_windows("IModelObject::SetKey failed", error))
    }

    /// Returns the object's kind.
    pub fn kind(&self) -> Result<ObjectKind, Error> {
        self.0
            .kind()
            .map(ObjectKind::from_raw)
            .map_err(|error| Error::from_windows("IModelObject::GetKind failed", error))
    }

    /// Returns an owned copy of the object's intrinsic value, or
    /// [`Intrinsic::Empty`] for a DbgModel no-value object.
    pub fn intrinsic(&self) -> Result<Intrinsic, Error> {
        if self.kind()? == ObjectKind::NoValue {
            return Ok(Intrinsic::Empty);
        }
        self.sys_intrinsic().map(Intrinsic::from_sys)
    }

    fn sys_intrinsic(&self) -> Result<dbgmodel_sys::Intrinsic, Error> {
        self.0
            .intrinsic()
            .map_err(|error| Error::from_windows("IModelObject::GetIntrinsicValue failed", error))
    }

    /// Converts the intrinsic value to the scalar type `T`.
    pub(crate) fn intrinsic_as<T: IntrinsicScalar>(&self) -> Result<T, Error> {
        self.0
            .intrinsic_as::<T>()
            .map_err(|error| Error::from_windows("IModelObject::GetIntrinsicValueAs failed", error))
    }

    /// Read the stored value rather than asking DbgModel to coerce it to text.
    pub(crate) fn intrinsic_bstr(&self) -> Result<BSTR, Error> {
        match self.sys_intrinsic()? {
            dbgmodel_sys::Intrinsic::String(value) => Ok(value),
            _ => Err(Error::new(
                E_INVALIDARG,
                "DbgModel object does not contain a string",
            )),
        }
    }

    /// Returns the target location of a typed object.
    pub fn location(&self) -> Result<Location, Error> {
        self.0
            .location()
            .map(Location::from_raw)
            .map_err(|error| Error::from_windows("IModelObject::GetLocation failed", error))
    }

    /// Returns the location and native type of a typed object.
    pub fn target_info(&self) -> Result<(Location, Type), Error> {
        self.0
            .target_info()
            .map(|(location, ty)| (Location::from_raw(location), Type::from_sys(ty)))
            .map_err(|error| Error::from_windows("IModelObject::GetTargetInfo failed", error))
    }

    /// Reads a native (symbol-backed) value by name, without consulting data
    /// models.
    pub fn get_raw_value<'a>(
        &self,
        kind: SymbolKind,
        name: impl Into<Name<'a>>,
        search_flags: RawSearchFlags,
    ) -> Result<Self, Error> {
        let name = wide(name)?;
        self.0
            .raw_value(kind.to_raw(), &name, search_flags.to_raw())
            .map(Self)
            .map_err(|error| Error::from_windows("IModelObject::GetRawValue failed", error))
    }

    /// Reads a native field by name.
    pub fn field_value<'a>(&self, name: impl Into<Name<'a>>) -> Result<Self, Error> {
        self.get_raw_value(SymbolKind::Field, name, RawSearchFlags::NONE)
    }

    /// Enumerates the native fields.
    pub fn fields(&self) -> Result<RawEnumerator, Error> {
        self.enumerate_raw_values(SymbolKind::Field, RawSearchFlags::NONE)
    }

    /// Returns a reference to a native (symbol-backed) value by name.
    pub fn get_raw_reference<'a>(
        &self,
        kind: SymbolKind,
        name: impl Into<Name<'a>>,
        search_flags: RawSearchFlags,
    ) -> Result<Self, Error> {
        let name = wide(name)?;
        self.0
            .raw_reference(kind.to_raw(), &name, search_flags.to_raw())
            .map(Self)
            .map_err(|error| Error::from_windows("IModelObject::GetRawReference failed", error))
    }

    /// Enumerates native values of `kind`.
    pub fn enumerate_raw_values(
        &self,
        kind: SymbolKind,
        search_flags: RawSearchFlags,
    ) -> Result<RawEnumerator, Error> {
        self.0
            .raw_values(kind.to_raw(), search_flags.to_raw())
            .map(RawEnumerator::new)
            .map_err(|error| Error::from_windows("IModelObject::EnumerateRawValues failed", error))
    }

    /// Enumerates references to native values of `kind`.
    pub fn enumerate_raw_references(
        &self,
        kind: SymbolKind,
        search_flags: RawSearchFlags,
    ) -> Result<RawEnumerator, Error> {
        self.0
            .raw_references(kind.to_raw(), search_flags.to_raw())
            .map(RawEnumerator::new)
            .map_err(|error| {
                Error::from_windows("IModelObject::EnumerateRawReferences failed", error)
            })
    }

    /// Returns the parent models and their optional context adjustors.
    pub fn parent_models(&self) -> Result<Vec<(Self, Option<Self>)>, Error> {
        self.iter_parent_models()?.collect()
    }

    pub(crate) fn iter_parent_models(
        &self,
    ) -> Result<impl Iterator<Item = Result<(Self, Option<Self>), Error>> + '_, Error> {
        let count = self.0.number_of_parent_models().map_err(|error| {
            Error::from_windows("IModelObject::GetNumberOfParentModels failed", error)
        })?;
        Ok((0..count).map(|index| {
            self.0
                .parent_model(index)
                .map(|(model, context)| (Self(model), context.map(Self)))
                .map_err(|error| Error::from_windows("IModelObject::GetParentModel failed", error))
        }))
    }

    /// Returns the host context the object belongs to.
    pub fn context(&self) -> Result<HostContext, Error> {
        self.0
            .context()
            .map(HostContext::from_sys)
            .map_err(|error| Error::from_windows("IModelObject::GetContext failed", error))
    }

    /// Returns the native type of a typed object.
    pub fn type_info(&self) -> Result<Type, Error> {
        self.0
            .type_info()
            .map(Type::from_sys)
            .map_err(|error| Error::from_windows("IModelObject::GetTypeInfo failed", error))
    }

    /// Returns the object's implementation of concept `C`.
    pub(crate) fn concept<C: Concept>(&self) -> Result<C, Error> {
        self.0
            .concept::<C>()
            .map_err(|error| Error::from_windows("IModelObject::GetConcept failed", error))
    }

    /// Registers `concept` as this object's implementation of concept `C`.
    pub(crate) fn set_concept<C: Concept>(&self, concept: &C) -> Result<(), Error> {
        self.0
            .set_concept(concept, None)
            .map_err(|error| Error::from_windows("IModelObject::SetConcept failed", error))
    }
}

impl AsRef<Object> for Object {
    fn as_ref(&self) -> &Object {
        self
    }
}

/// An [`Object`] bound to a [`Host`], offering the operations that may run
/// extension-provided code.
///
/// Get one with [`Object::with`]; engine operations that return objects
/// return `ObjectRef`s bound to the same host, so chains read naturally:
///
/// ```no_run
/// # fn f(host: &dbgmodel::Host, context: &dbgmodel::Object) -> Result<(), dbgmodel::Error> {
/// let first = context.with(host).get_key("Threads")?.index(&[host.box_value(0u64)?])?;
/// let stored: dbgmodel::Object = first.detach();
/// # Ok(()) }
/// ```
///
/// An `ObjectRef` dereferences to [`Object`] for local operations. It
/// borrows the host, so it is short-lived; call [`detach`](Self::detach) to
/// keep the object. While any `ObjectRef` is alive the host is shared-borrowed,
/// so [`ModelCell::try_borrow_mut`](crate::ModelCell::try_borrow_mut) cannot be
/// called with that host.
#[derive(Clone)]
pub struct ObjectRef<'h> {
    host: &'h Host,
    object: Cow<'h, Object>,
}

impl Deref for ObjectRef<'_> {
    type Target = Object;

    fn deref(&self) -> &Object {
        &self.object
    }
}

impl AsRef<Object> for ObjectRef<'_> {
    fn as_ref(&self) -> &Object {
        &self.object
    }
}

impl From<ObjectRef<'_>> for Object {
    fn from(object: ObjectRef<'_>) -> Self {
        object.detach()
    }
}

impl<'h> ObjectRef<'h> {
    pub(crate) fn new(host: &'h Host, object: Object) -> Self {
        Self {
            host,
            object: Cow::Owned(object),
        }
    }

    fn bind(&self, object: ModelObject) -> Self {
        Self::new(self.host, Object(object))
    }

    fn sys(&self) -> &ModelObject {
        &self.object.0
    }

    /// Returns the host this view is bound to.
    pub fn host(&self) -> &'h Host {
        self.host
    }

    /// Returns the underlying object.
    pub fn object(&self) -> &Object {
        &self.object
    }

    /// Releases the host borrow, returning an owned, storable [`Object`].
    pub fn detach(self) -> Object {
        self.object.into_owned()
    }

    /// Reads a key's value, running property accessors.
    pub fn get_key<'a>(&self, key: impl Into<Name<'a>>) -> Result<Self, Error> {
        let key = wide(key)?;
        self.sys()
            .key_value(&key)
            .map(|value| self.bind(value))
            .map_err(|error| Error::from_model("IModelObject::GetKeyValue failed", error))
    }

    /// Reads a key's value; `None` for a missing or unset key without a
    /// diagnostic. A getter that supplies an error object still returns `Err`.
    pub fn try_get_key_value<'a>(&self, key: impl Into<Name<'a>>) -> Result<Option<Self>, Error> {
        let key = wide(key)?;
        match self.sys().key_value(&key) {
            Ok(value) => Ok(Some(self.bind(value))),
            Err(error)
                if error.object.is_none() && matches!(error.code(), E_BOUNDS | E_NOT_SET) =>
            {
                Ok(None)
            }
            Err(error) => Err(Error::from_model("IModelObject::GetKeyValue failed", error)),
        }
    }

    /// Reads a key's value and its metadata.
    pub fn get_key_with_metadata<'a>(
        &self,
        key: impl Into<Name<'a>>,
    ) -> Result<(Self, Option<Metadata>), Error> {
        let key = wide(key)?;
        self.sys()
            .key_value_with_metadata(&key)
            .map(|(value, metadata)| (self.bind(value), metadata.map(Metadata::from_sys)))
            .map_err(|error| Error::from_model("IModelObject::GetKeyValue failed", error))
    }

    /// Returns a reference to a key.
    pub fn get_key_reference<'a>(&self, key: impl Into<Name<'a>>) -> Result<Self, Error> {
        let key = wide(key)?;
        self.sys()
            .key_reference(&key)
            .map(|value| self.bind(value))
            .map_err(|error| Error::from_model("IModelObject::GetKeyReference failed", error))
    }

    /// Reads a key without running property accessors.
    pub fn get_key_object<'a>(
        &self,
        key: impl Into<Name<'a>>,
    ) -> Result<(Self, Option<Metadata>), Error> {
        let key = wide(key)?;
        self.sys()
            .key_with_metadata(&key)
            .map(|(object, metadata)| (self.bind(object), metadata.map(Metadata::from_sys)))
            .map_err(|error| Error::from_model("IModelObject::GetKey failed", error))
    }

    /// Assigns an existing key's value, running its property setter if present.
    /// To replace the key itself or attach metadata, use [`Self::define_key`].
    pub fn set_key_value<'a>(&self, key: impl Into<Name<'a>>, value: &Object) -> Result<(), Error> {
        let key = wide(key)?;
        self.sys()
            .set_key_value(&key, &value.0)
            .map_err(|error| Error::from_windows("IModelObject::SetKeyValue failed", error))
    }

    /// Defines, replaces, or shadows a key without calling a property setter.
    /// To assign a value through an existing setter, use [`Self::set_key_value`].
    pub fn define_key<'a>(
        &self,
        key: impl Into<Name<'a>>,
        value: &Object,
        metadata: Option<&Metadata>,
    ) -> Result<(), Error> {
        self.object.define_key(key, value, metadata)
    }

    /// Removes all keys.
    pub fn clear_keys(&self) -> Result<(), Error> {
        self.sys()
            .clear_keys()
            .map_err(|error| Error::from_windows("IModelObject::ClearKeys failed", error))
    }

    /// Casts a typed object to its runtime type.
    pub fn try_cast_to_runtime_type(&self) -> Result<Self, Error> {
        self.sys()
            .try_cast_to_runtime_type()
            .map(|value| self.bind(value))
            .map_err(|error| {
                Error::from_windows("IModelObject::TryCastToRuntimeType failed", error)
            })
    }

    /// Enumerates keys and their values.
    pub fn enumerate_key_values(&self) -> Result<KeyEnumerator<'h>, Error> {
        self.sys()
            .key_values()
            .map(|enumerator| KeyEnumerator::new(self.host, enumerator))
            .map_err(|error| Error::from_windows("IModelObject::EnumerateKeyValues failed", error))
    }

    /// Enumerates keys and references to them.
    pub fn enumerate_key_references(&self) -> Result<KeyEnumerator<'h>, Error> {
        self.sys()
            .key_references()
            .map(|enumerator| KeyEnumerator::new(self.host, enumerator))
            .map_err(|error| {
                Error::from_windows("IModelObject::EnumerateKeyReferences failed", error)
            })
    }

    /// Adds `model` as a parent model.
    pub fn add_parent_model(
        &self,
        model: &Object,
        context: Option<&Object>,
        override_existing: bool,
    ) -> Result<(), Error> {
        self.sys()
            .add_parent_model(&model.0, context.map(|object| &object.0), override_existing)
            .map_err(|error| Error::from_windows("IModelObject::AddParentModel failed", error))
    }

    /// Removes parent model `model`.
    pub fn remove_parent_model(&self, model: &Object) -> Result<(), Error> {
        self.sys()
            .remove_parent_model(&model.0)
            .map_err(|error| Error::from_windows("IModelObject::RemoveParentModel failed", error))
    }

    /// Dereferences a pointer or reference.
    pub fn dereference(&self) -> Result<Self, Error> {
        self.sys()
            .dereference()
            .map(|value| self.bind(value))
            .map_err(|error| Error::from_windows("IModelObject::Dereference failed", error))
    }

    /// Calls this method object with the supplied instance as its context.
    pub fn call(&self, instance: &Object, arguments: &[Object]) -> Result<Self, Error> {
        let method = self.sys().intrinsic_method().map_err(|error| {
            Error::from_windows("reading the IModelMethod of a method object failed", error)
        })?;
        method
            .call(&instance.0, Object::as_sys_slice(arguments))
            .map(|value| self.bind(value))
            .map_err(|error| Error::from_model("IModelMethod::Call failed", error))
    }

    /// Looks up a method by name and calls it with this object as its context.
    pub fn call_method<'a>(
        &self,
        name: impl Into<Name<'a>>,
        arguments: &[Object],
    ) -> Result<Self, Error> {
        self.get_key(name)?.call(self, arguments)
    }

    /// Indexes the object.
    pub fn index(&self, indexers: &[Object]) -> Result<Self, Error> {
        let indexable = self.indexable_concept(indexers)?;
        indexable
            .get_at(self.sys(), Object::as_sys_slice(indexers))
            .map(|value| self.bind(value))
            .map_err(|error| Error::from_model("IIndexableConcept::GetAt failed", error))
    }

    /// Indexes the object, also returning the element's metadata.
    pub fn index_with_metadata(
        &self,
        indexers: &[Object],
    ) -> Result<(Self, Option<Metadata>), Error> {
        let indexable = self.indexable_concept(indexers)?;
        indexable
            .get_at_with_metadata(self.sys(), Object::as_sys_slice(indexers))
            .map(|(object, metadata)| (self.bind(object), metadata.map(Metadata::from_sys)))
            .map_err(|error| Error::from_model("IIndexableConcept::GetAt failed", error))
    }

    /// Assigns an indexed element.
    pub fn set_index(&self, indexers: &[Object], value: &Object) -> Result<(), Error> {
        let indexable = self.indexable_concept(indexers)?;
        indexable
            .set_at(self.sys(), Object::as_sys_slice(indexers), &value.0)
            .map_err(|error| Error::from_windows("IIndexableConcept::SetAt failed", error))
    }

    /// Returns the indexable concept after checking that `indexers` matches its dimensionality.
    fn indexable_concept(&self, indexers: &[Object]) -> Result<IndexableConcept, Error> {
        let indexable = self.concept::<IndexableConcept>()?;
        let dimensionality = indexable.dimensionality(self.sys()).map_err(|error| {
            Error::from_windows("IIndexableConcept::GetDimensionality failed", error)
        })?;
        if u64::try_from(indexers.len()).map_err(|_| Error::default())? != dimensionality {
            return Err(Error::new(
                E_INVALIDARG,
                "indexer count does not match IIndexableConcept dimensionality",
            ));
        }
        Ok(indexable)
    }

    /// Converts the object to its display string.
    pub fn to_display_string(&self, metadata: Option<&Metadata>) -> Result<String, Error> {
        self.to_display_bstr(metadata)
            .map(|value| value.to_string())
    }

    /// Returns the engine's display string without converting it to UTF-8.
    pub fn to_display_bstr(&self, metadata: Option<&Metadata>) -> Result<BSTR, Error> {
        let displayable = self.concept::<StringDisplayableConcept>()?;
        self.display_bstr(&displayable, metadata)
    }

    fn display_bstr(
        &self,
        displayable: &StringDisplayableConcept,
        metadata: Option<&Metadata>,
    ) -> Result<BSTR, Error> {
        displayable
            .to_display_string(self.sys(), metadata.map(Metadata::as_sys))
            .map_err(|error| {
                Error::from_windows("IStringDisplayableConcept::ToDisplayString failed", error)
            })
    }

    /// Returns `None` when no display concept or display string is available.
    pub fn try_to_display_string(
        &self,
        metadata: Option<&Metadata>,
    ) -> Result<Option<String>, Error> {
        self.try_to_display_bstr(metadata)
            .map(|value| value.map(|text| text.to_string()))
    }

    /// Like [`Self::try_to_display_string`], but preserves native UTF-16.
    pub fn try_to_display_bstr(&self, metadata: Option<&Metadata>) -> Result<Option<BSTR>, Error> {
        let displayable = match self.concept::<StringDisplayableConcept>() {
            Ok(displayable) => displayable,
            Err(error) if error.hresult() == E_NOINTERFACE => return Ok(None),
            Err(error) => return Err(error),
        };
        match self.display_bstr(&displayable, metadata) {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.hresult() == E_NOT_SET => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Compares for equality using the object's equatable concept.
    pub fn is_equal_to(&self, other: &Object) -> Result<bool, Error> {
        let equatable = self.concept::<EquatableConcept>()?;
        equatable
            .are_objects_equal(self.sys(), &other.0)
            .map_err(|error| {
                Error::from_windows("IEquatableConcept::AreObjectsEqual failed", error)
            })
    }

    /// Compares using the object's comparable concept; negative, zero or
    /// positive.
    pub fn compare(&self, other: &Object) -> Result<i32, Error> {
        let comparable = self.concept::<ComparableConcept>()?;
        comparable
            .compare_objects(self.sys(), &other.0)
            .map_err(|error| {
                Error::from_windows("IComparableConcept::CompareObjects failed", error)
            })
    }

    /// Iterates the object.
    pub fn iter(&self) -> Result<ModelIterator<'h>, Error> {
        Ok(ModelIterator::new(
            self.host,
            self.object.cursor(self.host)?,
            0,
        ))
    }

    /// Iterates the object, also returning each element's indices.
    pub fn iter_with_indices(&self) -> Result<ModelIterator<'h>, Error> {
        let iterable = self.concept::<IterableConcept>()?;
        let dimensionality =
            iterable
                .default_index_dimensionality(self.sys())
                .map_err(|error| {
                    Error::from_windows(
                        "IIterableConcept::GetDefaultIndexDimensionality failed",
                        error,
                    )
                })?;
        let dimensionality = usize::try_from(dimensionality).map_err(|_| Error::default())?;
        let cursor = self.object.create_cursor(self.host, &iterable)?;
        Ok(ModelIterator::new(self.host, cursor, dimensionality))
    }

    /// Constructs an instance using this object's DbgModel constructable concept.
    pub fn construct_instance(&self, arguments: &[Object]) -> Result<Self, Error> {
        let concept = self.concept::<ConstructableConcept>()?;
        concept
            .create_instance(Object::as_sys_slice(arguments))
            .map(|value| self.bind(value))
            .map_err(|error| {
                Error::from_windows("IConstructableConcept::CreateInstance failed", error)
            })
    }

    /// Decomposes this object into its named model and constructor arguments.
    pub fn deconstruct(&self) -> Result<(String, Vec<Object>), Error> {
        let concept = self.concept::<DeconstructableConcept>()?;
        let model_name = concept
            .constructable_model_name(self.sys())
            .map_err(|error| {
                Error::from_windows(
                    "IDeconstructableConcept::GetConstructableModelName failed",
                    error,
                )
            })?;
        let arguments = concept.constructor_arguments(self.sys()).map_err(|error| {
            Error::from_windows(
                "IDeconstructableConcept::GetConstructorArguments failed",
                error,
            )
        })?;
        Ok((
            model_name.to_string(),
            arguments.into_iter().map(Object).collect(),
        ))
    }
}

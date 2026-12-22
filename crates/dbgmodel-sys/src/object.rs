//! `IModelObject`.

use widestring::U16CStr;
use windows::Win32::System::Diagnostics::Debug::Extensions::{
    IKeyStore, IModelObject, Location, ModelObjectKind, ObjectContext, ObjectMethod,
    ObjectPropertyAccessor, RawSearchFlags, SymbolKind,
};
use windows::Win32::System::Variant::{VARENUM, VT_BSTR};
use windows_core::{IUnknown, Interface, BSTR, PCWSTR};

use crate::concepts::{Concept, KeyEnumerator, ModelMethod, PropertyAccessor, RawEnumerator};
use crate::error::{invalid_argument, object_result, required, ModelResult};
use crate::host::HostContext;
use crate::key_store::KeyStore;
use crate::storage::DataModelContext;
use crate::symbols::HostType;
use crate::variant::IntrinsicVariant;
use crate::{Intrinsic, IntrinsicScalar};

/// An owned `IModelObject` reference.
///
/// Key and member names borrow a `U16CStr` without allocation or transcoding.
#[repr(transparent)]
#[derive(Clone, Debug)]
pub struct ModelObject(pub(crate) IModelObject);

impl ModelObject {
    /// Views a borrowed interface as a borrowed wrapper, without an AddRef.
    pub(crate) fn from_ref(object: &IModelObject) -> &Self {
        // SAFETY: ModelObject is transparent over IModelObject, so this is a borrowed view of the
        // same live COM reference.
        unsafe { &*(object as *const IModelObject).cast::<Self>() }
    }

    /// Views wrappers as the nullable interface array COM input parameters use, without copying
    /// or AddRef.
    pub(crate) fn as_input_array(objects: &[Self]) -> &[Option<IModelObject>] {
        // SAFETY: ModelObject is transparent over IModelObject, a transparent non-null interface
        // pointer, so `Option<IModelObject>` has the same layout with `None` as null. Every
        // element is a live, non-null reference borrowed for the slice's lifetime.
        unsafe { std::slice::from_raw_parts(objects.as_ptr().cast(), objects.len()) }
    }

    /// Views a COM input array as wrappers if no slot is null, without copying or AddRef.
    pub(crate) fn from_input_array(slots: &[Option<IModelObject>]) -> Option<&[Self]> {
        if slots.iter().any(Option::is_none) {
            return None;
        }
        // SAFETY: `Option<IModelObject>` and ModelObject share the layout of a nullable interface
        // pointer (see `as_input_array`), and every slot was just checked to be non-null, so each
        // is a live reference borrowed for the slice's lifetime.
        Some(unsafe { std::slice::from_raw_parts(slots.as_ptr().cast(), slots.len()) })
    }

    /// Returns the object's data model kind, not its native type.
    pub fn kind(&self) -> windows_core::Result<ModelObjectKind> {
        // SAFETY: live receiver; the result is a copied enum.
        unsafe { self.0.GetKind() }
    }

    /// Returns the debugger host context associated with this object.
    pub fn context(&self) -> windows_core::Result<HostContext> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetContext() }.map(HostContext)
    }

    /// Returns the location of the native object in the debug target.
    pub fn location(&self) -> windows_core::Result<Location> {
        // SAFETY: live receiver; the result is a copied struct.
        unsafe { self.0.GetLocation() }
    }

    /// Returns the object's native language type when available.
    pub fn type_info(&self) -> windows_core::Result<HostType> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetTypeInfo() }.map(HostType)
    }

    /// Returns the native object's location and type.
    pub fn target_info(&self) -> windows_core::Result<(Location, HostType)> {
        let mut location = Location::default();
        let mut ty = None;
        // SAFETY: live receiver; `location` receives a copy and `ty` is an empty slot that takes
        // the AddRef'd [out] interface.
        unsafe { self.0.GetTargetInfo(&mut location, &mut ty) }?;
        Ok((location, HostType(required(ty)?)))
    }

    /// Returns the intrinsic value boxed in this object.
    pub fn intrinsic(&self) -> windows_core::Result<Intrinsic> {
        self.intrinsic_value().map(IntrinsicVariant::into_intrinsic)
    }

    /// Converts the intrinsic value to the requested scalar type.
    pub fn intrinsic_as<T: IntrinsicScalar>(&self) -> windows_core::Result<T> {
        self.intrinsic_value_as(T::VARTYPE)?.decode_scalar()
    }

    /// Converts the intrinsic value to an owned UTF-16 `BSTR`.
    pub fn intrinsic_string(&self) -> windows_core::Result<BSTR> {
        self.intrinsic_value_as(VT_BSTR)?.into_bstr()
    }

    /// Returns the `IModelMethod` boxed in this object.
    pub fn intrinsic_method(&self) -> windows_core::Result<ModelMethod> {
        self.intrinsic_interface(ObjectMethod).map(ModelMethod)
    }

    /// Returns the `IModelPropertyAccessor` boxed in this object.
    pub fn intrinsic_property_accessor(&self) -> windows_core::Result<PropertyAccessor> {
        self.intrinsic_interface(ObjectPropertyAccessor)
            .map(PropertyAccessor)
    }

    /// Returns the `IDebugHostContext` boxed in this object.
    pub fn intrinsic_context(&self) -> windows_core::Result<HostContext> {
        self.intrinsic_interface(ObjectContext).map(HostContext)
    }

    fn intrinsic_interface<T: Interface>(&self, kind: ModelObjectKind) -> windows_core::Result<T> {
        if self.kind()? != kind {
            return Err(invalid_argument());
        }
        // GetIntrinsicValueAs(VT_UNKNOWN) returns E_FAIL for method objects,
        // so read the stored VARIANT and let QI select the interface.
        self.intrinsic_value()?.into_unknown()?.cast()
    }

    fn intrinsic_value(&self) -> windows_core::Result<IntrinsicVariant> {
        // SAFETY: live receiver; the VARIANT is returned by value.
        unsafe { self.0.GetIntrinsicValue() }.map(|value| {
            // SAFETY: the documented [out] contract makes the caller own the VARIANT.
            unsafe { IntrinsicVariant::adopt(value) }
        })
    }

    fn intrinsic_value_as(&self, vt: VARENUM) -> windows_core::Result<IntrinsicVariant> {
        // SAFETY: live receiver; `vt` is plain data and the VARIANT is returned by value.
        unsafe { self.0.GetIntrinsicValueAs(vt) }.map(|value| {
            // SAFETY: `GetIntrinsicValueAs` returns an owned [out] VARIANT.
            unsafe { IntrinsicVariant::adopt(value) }
        })
    }

    /// Reads a key's value, invoking any property accessor, without metadata.
    pub fn key_value(&self, key: &U16CStr) -> ModelResult<Self> {
        self.key_value_impl(key, false).map(|(value, _)| value)
    }

    /// Reads a key's value and its optional metadata, invoking any property accessor.
    pub fn key_value_with_metadata(&self, key: &U16CStr) -> ModelResult<(Self, Option<KeyStore>)> {
        self.key_value_impl(key, true)
    }

    fn key_value_impl(
        &self,
        key: &U16CStr,
        with_metadata: bool,
    ) -> ModelResult<(Self, Option<KeyStore>)> {
        let mut value = None;
        let mut metadata = None;
        let metadata_out = if with_metadata {
            Some(&mut metadata as *mut _)
        } else {
            None
        };
        // SAFETY: live receiver; `key` is borrowed for the call. The value slot starts empty and takes the
        // AddRef'd [out] interface, including an error object on failure. If requested,
        // `metadata_out` points to an empty slot that takes the AddRef'd [out] interface; None
        // requests no metadata.
        let status = unsafe {
            self.0
                .GetKeyValue(PCWSTR(key.as_ptr()), Some(&mut value), metadata_out)
        };
        object_result(status, value).map(|value| (value, metadata.map(KeyStore)))
    }

    /// Reads a key's stored object without invoking a property accessor or requesting metadata.
    pub fn key(&self, key: &U16CStr) -> ModelResult<Self> {
        self.key_impl(key, false).map(|(value, _)| value)
    }

    /// Reads a key's stored object and its optional metadata without invoking a property accessor.
    pub fn key_with_metadata(&self, key: &U16CStr) -> ModelResult<(Self, Option<KeyStore>)> {
        self.key_impl(key, true)
    }

    fn key_impl(
        &self,
        key: &U16CStr,
        with_metadata: bool,
    ) -> ModelResult<(Self, Option<KeyStore>)> {
        let mut value = None;
        let mut metadata = None;
        let metadata_out = if with_metadata {
            Some(&mut metadata as *mut _)
        } else {
            None
        };
        // SAFETY: live receiver; `key` is borrowed for the call. The value slot starts empty and takes the
        // AddRef'd [out] interface. If requested, `metadata_out` points to an empty slot that
        // takes the AddRef'd [out] interface; None requests no metadata.
        let status = unsafe {
            self.0
                .GetKey(PCWSTR(key.as_ptr()), Some(&mut value), metadata_out)
        };
        object_result(status, value).map(|value| (value, metadata.map(KeyStore)))
    }

    /// Gets a key reference without requesting metadata.
    pub fn key_reference(&self, key: &U16CStr) -> ModelResult<Self> {
        self.key_reference_impl(key, false).map(|(value, _)| value)
    }

    /// Gets a key reference and its optional metadata.
    pub fn key_reference_with_metadata(
        &self,
        key: &U16CStr,
    ) -> ModelResult<(Self, Option<KeyStore>)> {
        self.key_reference_impl(key, true)
    }

    fn key_reference_impl(
        &self,
        key: &U16CStr,
        with_metadata: bool,
    ) -> ModelResult<(Self, Option<KeyStore>)> {
        let mut reference = None;
        let mut metadata = None;
        let metadata_out = if with_metadata {
            Some(&mut metadata as *mut _)
        } else {
            None
        };
        // SAFETY: live receiver; `key` is borrowed for the call. The reference slot starts empty and takes the
        // AddRef'd [out] interface. If requested, `metadata_out` points to an empty slot that
        // takes the AddRef'd [out] interface; None requests no metadata.
        let status = unsafe {
            self.0
                .GetKeyReference(PCWSTR(key.as_ptr()), Some(&mut reference), metadata_out)
        };
        object_result(status, reference).map(|reference| (reference, metadata.map(KeyStore)))
    }

    /// Sets an existing key's value, invoking its property setter if present.
    pub fn set_key_value(&self, key: &U16CStr, value: &Self) -> windows_core::Result<()> {
        // SAFETY: live receiver; `key` and `value` are borrowed for the call and the callee
        // takes its own reference to `value`.
        unsafe { self.0.SetKeyValue(PCWSTR(key.as_ptr()), &value.0) }
    }

    /// Creates or replaces a key and its optional metadata on this object.
    pub fn set_key(
        &self,
        key: &U16CStr,
        value: &Self,
        metadata: Option<&KeyStore>,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; `key`, `value` and `metadata` are borrowed for the call and
        // the callee takes its own references.
        unsafe {
            self.0.SetKey(
                PCWSTR(key.as_ptr()),
                &value.0,
                metadata.map(|store| &store.0),
            )
        }
    }

    /// Removes this object's keys and metadata without affecting its parent models.
    pub fn clear_keys(&self) -> windows_core::Result<()> {
        // SAFETY: live receiver; it has no arguments or outputs.
        unsafe { self.0.ClearKeys() }
    }

    /// Enumerates key values on this object and its parent models, resolving properties.
    pub fn key_values(&self) -> windows_core::Result<KeyEnumerator> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.EnumerateKeyValues() }.map(KeyEnumerator)
    }

    /// Enumerates references to keys on this object and its parent models.
    pub fn key_references(&self) -> windows_core::Result<KeyEnumerator> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.EnumerateKeyReferences() }.map(KeyEnumerator)
    }

    /// Finds a native child by name and symbol kind.
    pub fn raw_value(
        &self,
        kind: SymbolKind,
        name: &U16CStr,
        search_flags: RawSearchFlags,
    ) -> windows_core::Result<Self> {
        // SAFETY: live receiver; `name` is borrowed for the call and windows-rs adopts the AddRef'd [out]
        // interface.
        unsafe {
            self.0
                .GetRawValue(kind, PCWSTR(name.as_ptr()), search_flags.0 as u32)
        }
        .map(Self)
    }

    /// Returns a data model reference to a native child by name and symbol kind.
    pub fn raw_reference(
        &self,
        kind: SymbolKind,
        name: &U16CStr,
        search_flags: RawSearchFlags,
    ) -> windows_core::Result<Self> {
        // SAFETY: live receiver; `name` is borrowed for the call and windows-rs adopts the AddRef'd [out]
        // interface.
        unsafe {
            self.0
                .GetRawReference(kind, PCWSTR(name.as_ptr()), search_flags.0 as u32)
        }
        .map(Self)
    }

    /// Enumerates native children of the given symbol kind.
    pub fn raw_values(
        &self,
        kind: SymbolKind,
        search_flags: RawSearchFlags,
    ) -> windows_core::Result<RawEnumerator> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.EnumerateRawValues(kind, search_flags.0 as u32) }.map(RawEnumerator)
    }

    /// Enumerates data model references to native children of the given symbol kind.
    pub fn raw_references(
        &self,
        kind: SymbolKind,
        search_flags: RawSearchFlags,
    ) -> windows_core::Result<RawEnumerator> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.EnumerateRawReferences(kind, search_flags.0 as u32) }.map(RawEnumerator)
    }

    /// Dereferences one level of a data model reference, native pointer, or native reference.
    pub fn dereference(&self) -> windows_core::Result<Self> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.Dereference() }.map(Self)
    }

    /// Casts to the detected runtime type, or returns the original if no type is found.
    pub fn try_cast_to_runtime_type(&self) -> windows_core::Result<Self> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.TryCastToRuntimeType() }.map(Self)
    }

    /// Returns the number of parent models attached to this object.
    pub fn number_of_parent_models(&self) -> windows_core::Result<u64> {
        // SAFETY: live receiver; the result is a copied integer.
        unsafe { self.0.GetNumberOfParentModels() }
    }

    /// Returns the parent model at the given index and its optional adjusted context.
    pub fn parent_model(&self, index: u64) -> windows_core::Result<(Self, Option<Self>)> {
        let mut model = None;
        let mut context = None;
        // SAFETY: live receiver; both slots start empty and take the AddRef'd [out] interfaces.
        unsafe { self.0.GetParentModel(index, &mut model, &mut context) }?;
        Ok((Self(required(model)?), context.map(Self)))
    }

    /// Adds a parent model at the front or back of the lookup chain.
    pub fn add_parent_model(
        &self,
        model: &Self,
        context: Option<&Self>,
        override_existing: bool,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; `model` and `context` are borrowed for the call and the callee
        // takes its own references.
        unsafe {
            self.0.AddParentModel(
                &model.0,
                context.map(|object| &object.0),
                u8::from(override_existing),
            )
        }
    }

    /// Removes the specified parent model from this object's lookup chain.
    pub fn remove_parent_model(&self, model: &Self) -> windows_core::Result<()> {
        // SAFETY: live receiver; `model` is borrowed for the call.
        unsafe { self.0.RemoveParentModel(&model.0) }
    }

    /// Finds concept `C` on this object or its parent models.
    pub fn concept<C: Concept>(&self) -> windows_core::Result<C> {
        self.concept_into(None)
    }

    /// Finds concept `C` on this object or its parent models and returns its metadata.
    pub fn concept_with_metadata<C: Concept>(&self) -> windows_core::Result<(C, Option<KeyStore>)> {
        let mut metadata = None;
        let concept = self.concept_into(Some(&mut metadata))?;
        Ok((concept, metadata.map(KeyStore)))
    }

    fn concept_into<C: Concept>(
        &self,
        metadata: Option<&mut Option<IKeyStore>>,
    ) -> windows_core::Result<C> {
        let mut concept: Option<IUnknown> = None;
        let metadata = metadata.map(|slot| slot as *mut Option<IKeyStore>);
        // SAFETY: live receiver; `C::IID` is a static GUID, and `concept` and the optional
        // `metadata` slot start empty and take the AddRef'd [out] interfaces.
        unsafe { self.0.GetConcept(&C::IID, &mut concept, metadata) }?;
        let concept = required(concept)?;
        // SAFETY: GetConcept returns the interface registered for the requested concept IID, typed
        // as IUnknown. It is reinterpreted, not queried, because the registered pointer is the
        // concept interface itself (`set_concept` registers exactly that pointer). Ownership of
        // the one reference moves to the result.
        Ok(unsafe { C::from_raw(concept.into_raw()) })
    }

    /// Registers `concept` as the object's implementation of concept `C`.
    pub fn set_concept<C: Concept>(
        &self,
        concept: &C,
        metadata: Option<&KeyStore>,
    ) -> windows_core::Result<()> {
        let raw = concept.as_raw();
        // SAFETY: every COM interface pointer is a valid IUnknown pointer, and `raw` is borrowed
        // from `concept`, which outlives this function. This passes the exact concept interface
        // pointer rather than the object's IUnknown identity, matching what `concept`
        // reinterprets.
        let unknown = required(unsafe { IUnknown::from_raw_borrowed(&raw) })?;
        // SAFETY: live receiver; `C::IID` is static, `unknown` and `metadata` are borrowed for its
        // duration, and the callee takes its own references.
        unsafe {
            self.0
                .SetConcept(&C::IID, unknown, metadata.map(|store| &store.0))
        }
    }

    /// Stores an opaque context object for a parent data model.
    pub fn set_context_for_data_model(
        &self,
        model: &Self,
        context: &DataModelContext,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; `model` and `context` are borrowed for the call and the callee
        // takes its own reference to `context`.
        unsafe { self.0.SetContextForDataModel(&model.0, &context.0) }
    }

    /// Retrieves the opaque context stored on this object for a parent data model.
    pub fn context_for_data_model(&self, model: &Self) -> windows_core::Result<DataModelContext> {
        // SAFETY: live receiver; `model` is borrowed for the call and windows-rs adopts the
        // AddRef'd [out] interface.
        unsafe { self.0.GetContextForDataModel(&model.0) }.map(DataModelContext)
    }
}

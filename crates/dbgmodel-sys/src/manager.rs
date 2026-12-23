//! `IDataModelManager` and host acquisition.

use std::mem::ManuallyDrop;

use widestring::U16CStr;
use windows::Win32::System::Diagnostics::Debug::Extensions::{
    DebugCreate, IDataModelManager, IDataModelManager2, IDebugClient, IHostDataModelAccess,
    Location, ModelObjectKind, ObjectContext, ObjectIntrinsic, ObjectMethod,
    ObjectPropertyAccessor,
};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BSTR, VT_UNKNOWN,
};
use windows_core::{Interface, BSTR, PCWSTR};

use crate::concepts::{DataModelConcept, ModelMethod, PropertyAccessor};
use crate::error::{required, ModelErrorKind};
use crate::host::{DebugHost, HostContext, HostTypeSignature};
use crate::key_store::KeyStore;
use crate::object::ModelObject;
use crate::symbols::HostType;
use crate::variant::IntrinsicVariant;
use crate::Intrinsic;

/// Acquires the data model manager and debug host from the current DbgEng
/// process.
pub fn acquire_data_model() -> windows_core::Result<(DataModelManager, DebugHost)> {
    // SAFETY: DebugCreate takes the IID of the requested interface type, and windows-rs adopts
    // the AddRef'd [out] interface.
    let client: IDebugClient = unsafe { DebugCreate() }?;
    let access: IHostDataModelAccess = client.cast()?;
    let mut manager = None;
    let mut host = None;
    // SAFETY: `access` is a live reference; both out slots start empty and take the AddRef'd
    // [out] interfaces, which windows-rs releases on drop.
    unsafe { access.GetDataModel(&mut manager, &mut host) }?;
    Ok((
        DataModelManager(required(manager)?),
        DebugHost(required(host)?),
    ))
}

/// An owned `IDataModelManager` reference.
#[derive(Clone, Debug)]
pub struct DataModelManager(pub(crate) IDataModelManager);

impl DataModelManager {
    /// Creates an object that represents the absence of a value.
    pub fn no_value(&self) -> windows_core::Result<ModelObject> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.CreateNoValue() }.map(ModelObject)
    }

    /// Creates an error object with the given error and message.
    pub fn error_object(
        &self,
        kind: ModelErrorKind,
        message: &U16CStr,
    ) -> windows_core::Result<ModelObject> {
        // SAFETY: live receiver; `message` is borrowed for the call and has a terminating NUL, and
        // windows-rs adopts the AddRef'd [out] interface.
        unsafe {
            self.0
                .CreateErrorObject(kind.into(), PCWSTR(message.as_ptr()))
        }
        .map(ModelObject)
    }

    /// Creates an object for a native value of type `ty` at `location`.
    pub fn typed_object(
        &self,
        context: Option<&HostContext>,
        location: Location,
        ty: &HostType,
    ) -> windows_core::Result<ModelObject> {
        // SAFETY: live receiver; `context` and `ty` are borrowed for the call, `location` is
        // copied, and windows-rs adopts the AddRef'd [out] interface.
        unsafe {
            self.0
                .CreateTypedObject(context.map(|context| &context.0), location, &ty.0)
        }
        .map(ModelObject)
    }

    /// Creates a reference to a native value of type `ty` at `location`.
    pub fn typed_object_reference(
        &self,
        context: Option<&HostContext>,
        location: Location,
        ty: &HostType,
    ) -> windows_core::Result<ModelObject> {
        // SAFETY: live receiver; `context` and `ty` are borrowed for the call, `location` is
        // copied, and windows-rs adopts the AddRef'd [out] interface.
        unsafe {
            self.0
                .CreateTypedObjectReference(context.map(|context| &context.0), location, &ty.0)
        }
        .map(ModelObject)
    }

    /// Creates an empty synthetic object for keys, values and concepts.
    pub fn synthetic_object(
        &self,
        context: Option<&HostContext>,
    ) -> windows_core::Result<ModelObject> {
        // SAFETY: live receiver; `context` is borrowed for the call and windows-rs adopts the
        // AddRef'd [out] interface.
        unsafe {
            self.0
                .CreateSyntheticObject(context.map(|context| &context.0))
        }
        .map(ModelObject)
    }

    /// Creates a data model object from a data model concept implementation.
    pub fn data_model_object(
        &self,
        concept: &DataModelConcept,
    ) -> windows_core::Result<ModelObject> {
        // SAFETY: live receiver; `concept` is borrowed for the call and windows-rs adopts the
        // AddRef'd [out] interface.
        unsafe { self.0.CreateDataModelObject(&concept.0) }.map(ModelObject)
    }

    /// Boxes a scalar or string value as an intrinsic object.
    ///
    /// Moves a string's BSTR into the input VARIANT. Interface values must
    /// use the kind-specific constructors below.
    pub fn intrinsic_object(&self, value: Intrinsic) -> windows_core::Result<ModelObject> {
        let variant = IntrinsicVariant::encode(value)?;
        // SAFETY: live receiver; `variant` is initialized and outlives the call. DbgModel copies
        // the input VARIANT (VariantCopy), so the local retains ownership and clears its payload
        // on return.
        unsafe {
            self.0
                .CreateIntrinsicObject(ObjectIntrinsic, variant.as_raw())
        }
        .map(ModelObject)
    }

    /// Boxes a borrowed BSTR without making a temporary copy of its contents.
    pub fn string_object(&self, value: &BSTR) -> windows_core::Result<ModelObject> {
        // SAFETY: copy just the handle, not ownership. Neither this slot nor
        // the temporary VARIANT is dropped; `value` lives through VariantCopy.
        let bstr = ManuallyDrop::new(unsafe { std::ptr::read(value) });
        // SAFETY: VT_BSTR selects bstrVal and the caller owns the live BSTR.
        unsafe { self.borrowed_object(ObjectIntrinsic, VT_BSTR, VARIANT_0_0_0 { bstrVal: bstr }) }
    }

    /// Boxes a host context as an `ObjectContext` object.
    pub fn context_object(&self, context: &HostContext) -> windows_core::Result<ModelObject> {
        // SAFETY: `ObjectContext` expects the exact `IDebugHostContext` pointer.
        unsafe { self.interface_object(ObjectContext, &context.0) }
    }

    /// Boxes a method implementation as an `ObjectMethod` object.
    pub fn method_object(&self, method: &ModelMethod) -> windows_core::Result<ModelObject> {
        // SAFETY: `ObjectMethod` expects the exact `IModelMethod` pointer.
        unsafe { self.interface_object(ObjectMethod, &method.0) }
    }

    /// Boxes a property accessor as an `ObjectPropertyAccessor` object.
    pub fn property_accessor_object(
        &self,
        accessor: &PropertyAccessor,
    ) -> windows_core::Result<ModelObject> {
        // SAFETY: `ObjectPropertyAccessor` expects the exact `IModelPropertyAccessor` pointer.
        unsafe { self.interface_object(ObjectPropertyAccessor, &accessor.0) }
    }

    /// # Safety
    ///
    /// `interface` must be the exact interface pointer `kind` expects, not a
    /// queried `IUnknown` identity.
    unsafe fn interface_object(
        &self,
        kind: ModelObjectKind,
        interface: &impl Interface,
    ) -> windows_core::Result<ModelObject> {
        // Use the union's raw pointer storage, not an owning IUnknown.
        // The tag is VT_UNKNOWN, not VT_BYREF.
        let payload = VARIANT_0_0_0 {
            byref: interface.as_raw(),
        };
        // SAFETY: the caller guarantees the exact interface required by `kind`,
        // and `interface` keeps it live for the call.
        unsafe { self.borrowed_object(kind, VT_UNKNOWN, payload) }
    }

    /// # Safety
    ///
    /// The payload must match `kind` and `vt` and remain valid for the call.
    unsafe fn borrowed_object(
        &self,
        kind: ModelObjectKind,
        vt: VARENUM,
        payload: VARIANT_0_0_0,
    ) -> windows_core::Result<ModelObject> {
        // The temporary owns no payload, so it must never be cleared. windows-rs `VARIANT`
        // clears itself on drop; `ManuallyDrop` suppresses that.
        let mut variant = ManuallyDrop::new(VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt,
                    Anonymous: payload,
                    ..Default::default()
                }),
            },
        });
        // DbgModel writes through this [in] pointer: for methods and property accessors it wraps
        // the interface in an interceptor proxy and replaces `punkVal` with the proxy, without
        // giving the temporary a reference. Derive the pointer from a unique borrow so the write is
        // permitted. This rewrite is observed dbgmodel.dll behavior, not a documented contract.
        let raw: *const VARIANT = std::ptr::from_mut::<VARIANT>(&mut variant);
        // SAFETY: live receiver. `raw` points to an initialized, writable VARIANT that outlives the
        // call, holding the live payload `kind` requires (guaranteed by the caller).
        // DbgModel takes its own copy through VariantCopy.
        unsafe { self.0.CreateIntrinsicObject(kind, raw) }.map(ModelObject)
    }

    /// Creates a typed pointer object with the given address.
    pub fn typed_pointer_object(
        &self,
        context: Option<&HostContext>,
        address: u64,
        pointer_type: &HostType,
    ) -> windows_core::Result<ModelObject> {
        let variant = IntrinsicVariant::encode(Intrinsic::U64(address))?;
        match context {
            Some(context) => {
                let manager: IDataModelManager2 = self.0.cast()?;
                // SAFETY: `manager` is a live reference; `context`, `variant` and `pointer_type`
                // are borrowed for the call, `variant` is an initialized scalar that DbgModel
                // copies, and windows-rs adopts the AddRef'd [out] interface.
                unsafe {
                    manager.CreateTypedIntrinsicObjectEx(
                        &context.0,
                        variant.as_raw(),
                        &pointer_type.0,
                    )
                }
            }
            // SAFETY: live receiver; `variant` and `pointer_type` are borrowed for the call,
            // `variant` is an initialized scalar that DbgModel copies, and windows-rs adopts the
            // AddRef'd [out] interface.
            None => unsafe {
                self.0
                    .CreateTypedIntrinsicObject(variant.as_raw(), &pointer_type.0)
            },
        }
        .map(ModelObject)
    }

    /// Registers `model` as the canonical data model for types matching `signature`.
    pub fn register_model_for_type_signature(
        &self,
        signature: &HostTypeSignature,
        model: &ModelObject,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; both arguments are borrowed for the call and the callee
        // takes its own references.
        unsafe { self.0.RegisterModelForTypeSignature(&signature.0, &model.0) }
    }

    /// Unregisters a canonical data model registration for `signature`.
    pub fn unregister_model_for_type_signature(
        &self,
        model: &ModelObject,
        signature: &HostTypeSignature,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; both arguments are borrowed for the call.
        unsafe {
            self.0
                .UnregisterModelForTypeSignature(&model.0, &signature.0)
        }
    }

    /// Registers `model` as an extension of types matching `signature`.
    pub fn register_extension_for_type_signature(
        &self,
        signature: &HostTypeSignature,
        model: &ModelObject,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; both arguments are borrowed for the call and the callee
        // takes its own references.
        unsafe {
            self.0
                .RegisterExtensionForTypeSignature(&signature.0, &model.0)
        }
    }

    /// Unregisters an extension registration for `signature`.
    pub fn unregister_extension_for_type_signature(
        &self,
        model: &ModelObject,
        signature: &HostTypeSignature,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; both arguments are borrowed for the call.
        unsafe {
            self.0
                .UnregisterExtensionForTypeSignature(&model.0, &signature.0)
        }
    }

    /// Creates a metadata key store, optionally chained to a parent store.
    pub fn metadata_store(&self, parent: Option<&KeyStore>) -> windows_core::Result<KeyStore> {
        // SAFETY: live receiver; `parent` is borrowed for the call and windows-rs adopts the
        // AddRef'd [out] interface.
        unsafe { self.0.CreateMetadataStore(parent.map(|store| &store.0)) }.map(KeyStore)
    }

    /// Returns the root namespace of the data model.
    pub fn root_namespace(&self) -> windows_core::Result<ModelObject> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetRootNamespace() }.map(ModelObject)
    }

    /// Registers `model` under `name` so other components can find it.
    pub fn register_named_model(
        &self,
        name: &U16CStr,
        model: &ModelObject,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; `name` and `model` are borrowed for the call and the callee
        // takes its own reference to `model`.
        unsafe { self.0.RegisterNamedModel(PCWSTR(name.as_ptr()), &model.0) }
    }

    /// Unregisters the model previously registered under `name`.
    pub fn unregister_named_model(&self, name: &U16CStr) -> windows_core::Result<()> {
        // SAFETY: live receiver; `name` is borrowed for the call.
        unsafe { self.0.UnregisterNamedModel(PCWSTR(name.as_ptr())) }
    }

    /// Gets the model registered under `name`, or a placeholder resolved when it is registered.
    pub fn acquire_named_model(&self, name: &U16CStr) -> windows_core::Result<ModelObject> {
        // SAFETY: live receiver; `name` is borrowed for the call and windows-rs adopts the
        // AddRef'd [out] interface.
        unsafe { self.0.AcquireNamedModel(PCWSTR(name.as_ptr())) }.map(ModelObject)
    }
}

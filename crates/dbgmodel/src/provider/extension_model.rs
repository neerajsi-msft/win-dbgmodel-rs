use std::rc::Rc;

use dbgmodel_sys::{provider as sys_provider, ModelObject, ModelResult};
use windows::Win32::Foundation::E_NOTIMPL;

use super::registration::{Registration, Registrations};
use super::Member;
use crate::host::Session;
use crate::{Error, Host, Object, TypeSignature};

/// An [`ExtensionModel`] property getter: `(host, context)`.
pub type Getter = dyn Fn(&mut Host<'_>, &Object) -> Result<Object, Error> + 'static;
/// An [`ExtensionModel`] property setter: `(host, context, value)`.
pub type Setter = dyn Fn(&mut Host<'_>, &Object, &Object) -> Result<(), Error> + 'static;
/// An [`ExtensionModel`] method: `(host, context, arguments)`.
pub type Method = dyn Fn(&mut Host<'_>, &Object, &[Object]) -> Result<Object, Error> + 'static;

enum ModelTarget {
    Named(Object),
    TypeSignatureModel(Vec<TypeSignature>),
    TypeSignatureExtension(Vec<TypeSignature>),
}

pub(super) struct ParentModelConcept {
    pub(super) name: Option<Rc<str>>,
}

impl sys_provider::DataModelConcept for ParentModelConcept {
    fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

struct ClosurePropertyAccessor {
    session: Rc<Session>,
    getter: Rc<Getter>,
    setter: Option<Rc<Setter>>,
}

impl sys_provider::PropertyAccessor for ClosurePropertyAccessor {
    fn get_value(&self, context: &ModelObject) -> windows_core::Result<ModelObject> {
        let mut host = Host::new(&self.session);
        (self.getter)(&mut host, Object::from_sys_ref(context))
            .map(Object::into_sys)
            .map_err(|error| error.as_windows_error())
    }

    fn set_value(&self, context: &ModelObject, value: &ModelObject) -> windows_core::Result<()> {
        let setter = self
            .setter
            .as_ref()
            .ok_or_else(|| windows_core::Error::from_hresult(E_NOTIMPL))?;
        let mut host = Host::new(&self.session);
        setter(
            &mut host,
            Object::from_sys_ref(context),
            Object::from_sys_ref(value),
        )
        .map_err(|error| error.as_windows_error())
    }
}

struct ClosureMethod {
    session: Rc<Session>,
    callback: Rc<Method>,
}

impl sys_provider::ModelMethod for ClosureMethod {
    fn call(&self, context: &ModelObject, arguments: &[ModelObject]) -> ModelResult<ModelObject> {
        invoke(&self.session, arguments, |host, args| {
            (self.callback)(host, Object::from_sys_ref(context), args)
        })
    }
}

fn invoke(
    session: &Rc<Session>,
    arguments: &[ModelObject],
    callback: impl FnOnce(&mut Host<'_>, &[Object]) -> Result<Object, Error>,
) -> ModelResult<ModelObject> {
    let mut host = Host::new(session);
    callback(&mut host, Object::from_sys_slice(arguments))
        .map(Object::into_sys)
        .map_err(|error| error.into_method_error(&host))
}

impl Host<'_> {
    /// Registers a standalone callback as both `@$name(...)` and `!name`.
    /// Keep the returned guard alive for as long as the alias should exist.
    pub fn register_function_alias(
        &self,
        name: &str,
        function: impl Fn(&mut Host<'_>, &[Object]) -> Result<Object, Error> + 'static,
    ) -> Result<FunctionAlias, Error> {
        let function = self.function_object(function)?;
        let alias = FunctionAlias {
            name: name.to_owned(),
            session: self.session(),
            registration: Registration::default(),
        };
        self.create_function_alias(name, &function)?;
        alias.registration.activate();
        Ok(alias)
    }

    /// Boxes a standalone callback for [`Host::create_function_alias`].
    /// An alias has no instance; the callback receives only its host and arguments.
    pub fn function_object(
        &self,
        function: impl Fn(&mut Host<'_>, &[Object]) -> Result<Object, Error> + 'static,
    ) -> Result<Object, Error> {
        let session = self.session();
        let method =
            sys_provider::function_object(move |arguments| invoke(&session, arguments, &function));
        self.method_object(&method)
    }
}

/// An owning function alias registration. Dropping it removes the alias.
#[must_use = "dropping the registration removes the alias"]
pub struct FunctionAlias {
    name: String,
    session: Rc<Session>,
    registration: Registration,
}

impl FunctionAlias {
    /// Detaches the alias. A failed removal can be retried.
    pub fn unregister(&self, host: &Host<'_>) -> Result<(), Error> {
        self.registration
            .remove(|| host.destroy_function_alias(&self.name))
    }
}

impl Drop for FunctionAlias {
    fn drop(&mut self) {
        if let Err(error) = self.unregister(&Host::new(&self.session)) {
            eprintln!("failed to remove function alias {}: {error}", self.name);
        }
    }
}

/// A model attached as a parent of a named debugger model, such as
/// `Debugger.Models.Process`, or registered for a native type signature.
///
/// Callbacks receive `&mut Host` for the duration of the callback. They may
/// call the engine with it, and because no borrow is held by the framework
/// they may also take exclusive borrows of their own [`ModelCell`] state
/// (between engine calls).
///
/// [`ModelCell`]: crate::ModelCell
pub struct ExtensionModel {
    session: Rc<Session>,
    target: ModelTarget,
    model: Object,
    registrations: Registrations,
}

pub(super) fn add_method_to_model(
    host: &Host<'_>,
    model: &Object,
    member: Member<'_>,
    method: impl Fn(&mut Host<'_>, &Object, &[Object]) -> Result<Object, Error> + 'static,
) -> Result<(), Error> {
    let method = sys_provider::method_object(Rc::new(ClosureMethod {
        session: host.session(),
        callback: Rc::new(method),
    }));
    let method = host.method_object(&method)?;
    member.define(host, model, &method)
}

pub(super) fn add_property_to_model(
    host: &Host<'_>,
    model: &Object,
    member: Member<'_>,
    getter: impl Fn(&mut Host<'_>, &Object) -> Result<Object, Error> + 'static,
    setter: Option<Rc<Setter>>,
) -> Result<(), Error> {
    let accessor = sys_provider::property_accessor_object(Rc::new(ClosurePropertyAccessor {
        session: host.session(),
        getter: Rc::new(getter),
        setter,
    }));
    let property = host.property_accessor_object(&accessor)?;
    member.define(host, model, &property)
}

impl ExtensionModel {
    /// Creates a model object that can extend the named model.
    pub fn new(host: &Host<'_>, parent_model_name: &str) -> Result<Self, Error> {
        let parent = host.acquire_named_model(parent_model_name)?;
        Self::with_target(host, ModelTarget::Named(parent))
    }

    /// Creates an extension model applied to native objects matching any of
    /// `signatures`.
    pub fn for_type_signature(
        host: &Host<'_>,
        signatures: &[TypeSignature],
    ) -> Result<Self, Error> {
        Self::with_target(
            host,
            ModelTarget::TypeSignatureExtension(non_empty(signatures)?),
        )
    }

    /// Creates the model registered for native objects matching any of
    /// `signatures`.
    pub fn for_type_signature_model(
        host: &Host<'_>,
        signatures: &[TypeSignature],
    ) -> Result<Self, Error> {
        Self::with_target(
            host,
            ModelTarget::TypeSignatureModel(non_empty(signatures)?),
        )
    }

    fn with_target(host: &Host<'_>, target: ModelTarget) -> Result<Self, Error> {
        let concept =
            sys_provider::data_model_concept_object(Rc::new(ParentModelConcept { name: None }));
        let model = host.data_model_object(&concept)?;
        let registrations = Registrations::new(match &target {
            ModelTarget::Named(_) => 1,
            ModelTarget::TypeSignatureModel(signatures)
            | ModelTarget::TypeSignatureExtension(signatures) => signatures.len(),
        });
        Ok(Self {
            session: host.session(),
            target,
            model,
            registrations,
        })
    }

    /// Adds a read-only property.
    pub fn add_read_only_property<'a>(
        &mut self,
        member: impl Into<Member<'a>>,
        getter: impl Fn(&mut Host<'_>, &Object) -> Result<Object, Error> + 'static,
    ) -> Result<(), Error> {
        self.add_property_with_setter(member.into(), getter, None)
    }

    /// Adds a read/write property.
    pub fn add_property<'a>(
        &mut self,
        member: impl Into<Member<'a>>,
        getter: impl Fn(&mut Host<'_>, &Object) -> Result<Object, Error> + 'static,
        setter: impl Fn(&mut Host<'_>, &Object, &Object) -> Result<(), Error> + 'static,
    ) -> Result<(), Error> {
        self.add_property_with_setter(member.into(), getter, Some(Rc::new(setter)))
    }

    /// Adds a method.
    pub fn add_method<'a>(
        &mut self,
        member: impl Into<Member<'a>>,
        method: impl Fn(&mut Host<'_>, &Object, &[Object]) -> Result<Object, Error> + 'static,
    ) -> Result<(), Error> {
        if self.registrations.is_outstanding() {
            return Err(Error::failed(
                "Methods cannot be added after the model is registered",
            ));
        }
        add_method_to_model(
            &Host::new(&self.session),
            &self.model,
            member.into(),
            method,
        )
    }

    fn add_property_with_setter(
        &mut self,
        member: Member<'_>,
        getter: impl Fn(&mut Host<'_>, &Object) -> Result<Object, Error> + 'static,
        setter: Option<Rc<Setter>>,
    ) -> Result<(), Error> {
        if self.registrations.is_outstanding() {
            return Err(Error::failed(
                "Properties cannot be added after the model is registered",
            ));
        }
        add_property_to_model(
            &Host::new(&self.session),
            &self.model,
            member,
            getter,
            setter,
        )
    }

    /// Adds the extension model to its named parent, or registers it for each
    /// of its type signatures. On failure, rolls back registrations made
    /// by this call. If rollback fails, the error includes the cleanup
    /// failure and the remaining registrations can be removed again.
    pub fn register(&mut self, host: &Host<'_>) -> Result<(), Error> {
        self.registrations.register(
            |index| match &self.target {
                ModelTarget::Named(parent) => {
                    parent.with(host).add_parent_model(&self.model, None, false)
                }
                ModelTarget::TypeSignatureModel(signatures)
                | ModelTarget::TypeSignatureExtension(signatures) => {
                    self.register_signature(host, &signatures[index])
                }
            },
            |index| self.remove_registration(host, index),
        )
    }

    /// Reverses [`register`](Self::register). Failed removals stay tracked
    /// so another call or dropping the model can retry them.
    pub fn unregister(&self, host: &Host<'_>) -> Result<(), Error> {
        self.registrations
            .unregister(|index| self.remove_registration(host, index))
    }

    fn remove_registration(&self, host: &Host<'_>, index: usize) -> Result<(), Error> {
        match &self.target {
            ModelTarget::Named(parent) => parent.with(host).remove_parent_model(&self.model),
            ModelTarget::TypeSignatureModel(signatures)
            | ModelTarget::TypeSignatureExtension(signatures) => {
                self.unregister_signature(host, &signatures[index])
            }
        }
    }

    fn register_signature(&self, host: &Host<'_>, signature: &TypeSignature) -> Result<(), Error> {
        let model = self.model.as_sys();
        if matches!(self.target, ModelTarget::TypeSignatureModel(_)) {
            host.manager()
                .register_model_for_type_signature(signature.as_sys(), model)
                .map_err(|error| Error::from_windows("RegisterModelForTypeSignature failed", error))
        } else {
            host.manager()
                .register_extension_for_type_signature(signature.as_sys(), model)
                .map_err(|error| {
                    Error::from_windows("RegisterExtensionForTypeSignature failed", error)
                })
        }
    }

    fn unregister_signature(
        &self,
        host: &Host<'_>,
        signature: &TypeSignature,
    ) -> Result<(), Error> {
        let model = self.model.as_sys();
        if matches!(self.target, ModelTarget::TypeSignatureModel(_)) {
            host.manager()
                .unregister_model_for_type_signature(model, signature.as_sys())
                .map_err(|error| {
                    Error::from_windows("UnregisterModelForTypeSignature failed", error)
                })
        } else {
            host.manager()
                .unregister_extension_for_type_signature(model, signature.as_sys())
                .map_err(|error| {
                    Error::from_windows("UnregisterExtensionForTypeSignature failed", error)
                })
        }
    }

    /// Returns the model object.
    pub fn model_object(&self) -> &Object {
        &self.model
    }
}

fn non_empty(signatures: &[TypeSignature]) -> Result<Vec<TypeSignature>, Error> {
    if signatures.is_empty() {
        return Err(Error::new(
            windows::Win32::Foundation::E_INVALIDARG,
            "a type-signature model needs at least one signature",
        ));
    }
    Ok(signatures.to_vec())
}

impl Drop for ExtensionModel {
    fn drop(&mut self) {
        if let Err(error) = self.unregister(&Host::new(&self.session)) {
            eprintln!("failed to unregister DbgModel extension model: {error}");
        }
    }
}

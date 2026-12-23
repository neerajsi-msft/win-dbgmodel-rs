use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::rc::Rc;

use dbgmodel_sys::concepts::{DataModelConcept, ModelMethod, PropertyAccessor};
use dbgmodel_sys::host::{DebugHost, DebugHostStatus};
use dbgmodel_sys::manager::{self as sys_manager, DataModelManager};
use dbgmodel_sys::{Intrinsic as SysIntrinsic, ModelErrorKind};
use windows::Win32::Foundation::E_ILLEGAL_METHOD_CALL;

use crate::context::HostContext;
use crate::name::wide;
use crate::{
    Error, Location, Module, Object, ObjectRef, PdbIdentity, TargetKind, Type, TypeKind,
    TypeSignature,
};

/// The DbgModel interfaces of one engine session.
///
/// Provider adapters keep an `Rc<Session>` so they can mint a fresh [`Host`]
/// for every callback.
pub(crate) struct Session {
    manager: DataModelManager,
    debug_host: DebugHost,
    status: windows_core::Result<DebugHostStatus>,
    #[cfg(test)]
    interrupt_poll: std::cell::OnceCell<Box<dyn Fn() -> bool>>,
}

thread_local! {
    static ACTIVE_SESSION: RefCell<Option<Rc<Session>>> = const { RefCell::new(None) };
}

// Keep the scope on the entry stack, separate from the token lent to user code.
struct CallbackHost {
    host: Host,
    previous: Option<Rc<Session>>,
}

impl Deref for CallbackHost {
    type Target = Host;

    fn deref(&self) -> &Host {
        &self.host
    }
}

impl DerefMut for CallbackHost {
    fn deref_mut(&mut self) -> &mut Host {
        &mut self.host
    }
}

impl Drop for CallbackHost {
    fn drop(&mut self) {
        ACTIVE_SESSION.replace(self.previous.take());
    }
}

impl Session {
    fn new(manager: DataModelManager, debug_host: DebugHost) -> Rc<Self> {
        Rc::new(Self {
            manager,
            status: debug_host.status(),
            debug_host,
            #[cfg(test)]
            interrupt_poll: std::cell::OnceCell::new(),
        })
    }

    /// Enter a framework callback, shadowing any re-entered session.
    pub(crate) fn enter(self: &Rc<Self>) -> impl DerefMut<Target = Host> {
        CallbackHost {
            host: Host::new(self),
            previous: ACTIVE_SESSION.replace(Some(Rc::clone(self))),
        }
    }

    pub(crate) fn active_host(self: &Rc<Self>) -> Result<Host, Error> {
        let active = ACTIVE_SESSION.try_with(|current| {
            current
                .borrow()
                .as_ref()
                .is_some_and(|s| Rc::ptr_eq(s, self))
        });
        if !matches!(active, Ok(true)) {
            return Err(Error::new(
                E_ILLEGAL_METHOD_CALL,
                "no active callback for this debugger session",
            ));
        }
        Ok(Host::new(self))
    }

    /// Acquires DbgModel interfaces from the current DbgEng process.
    pub(crate) fn acquire() -> Result<Rc<Self>, Error> {
        sys_manager::acquire_data_model()
            .map(|(manager, debug_host)| Self::new(manager, debug_host))
            .map_err(|error| Error::from_windows("acquiring the DbgModel host failed", error))
    }
}

/// A token proving that the caller may call into the DbgModel engine.
///
/// By default, high-level operations that can run extension-provided code (reading
/// or writing keys, calls, iteration, indexing, display strings,
/// comparisons, ...) need the host, either directly or through an
/// [`ObjectRef`](crate::ObjectRef) created with
/// [`Object::with`](crate::Object::with). Any such call may re-enter this
/// extension, so the borrow checker prevents engine calls through this token
/// while it is exclusively borrowed: see [`ModelCell`]. The opt-in
/// [`SessionObject`](crate::SessionObject) checks access at run time instead.
///
/// Each token owns a share of the session, but callbacks only borrow the
/// token. A `Host` is neither `Clone` nor `Copy` and cannot be constructed
/// by user code. The crate creates one for extension initialization and
/// uninitialization and a fresh one on entry to every provider callback
/// (including re-entrant ones). Tests and embedders that hold the DbgModel
/// interfaces themselves can use `dbgmodel::unchecked::with_interfaces`
/// (`unchecked` feature).
///
/// [`ModelCell`]: crate::ModelCell
pub struct Host {
    session: Rc<Session>,
}

impl Host {
    /// Internal registration and cleanup do not establish a callback scope.
    pub(crate) fn new(session: &Rc<Session>) -> Self {
        Self {
            session: Rc::clone(session),
        }
    }

    /// Returns a new reference to the session, for adapters that outlive the
    /// current call.
    pub(crate) fn session(&self) -> Rc<Session> {
        Rc::clone(&self.session)
    }

    /// Runs `f` with a host token for the supplied DbgModel interfaces; see
    /// `unchecked::with_interfaces`.
    #[cfg_attr(not(feature = "unchecked"), allow(dead_code))]
    pub(crate) fn with_interfaces<R>(
        manager: DataModelManager,
        debug_host: DebugHost,
        f: impl FnOnce(&mut Host) -> R,
    ) -> R {
        f(&mut Session::new(manager, debug_host).enter())
    }

    /// Returns the raw data model manager.
    pub(crate) fn manager(&self) -> &DataModelManager {
        &self.session.manager
    }

    /// Returns the raw debug host.
    pub(crate) fn debug_host(&self) -> &DebugHost {
        &self.session.debug_host
    }

    /// Returns the debugger's current context.
    pub fn current_context(&self) -> Result<HostContext, Error> {
        self.debug_host()
            .current_context()
            .map(HostContext::from_sys)
            .map_err(|error| Error::from_windows("IDebugHost::GetCurrentContext failed", error))
    }

    /// Classifies the active DbgEng target, not a session held by a model object.
    pub fn current_target_kind(&self) -> Result<TargetKind, Error> {
        self.debug_host().current_target_kind().map_err(|error| {
            Error::from_windows("querying the current debuggee type failed", error)
        })
    }

    /// The active dump's primary file name, if DbgEng supplies an absolute path.
    /// Live targets and dumps without a usable name return `None`.
    pub fn current_dump_path(&self) -> Result<Option<PathBuf>, Error> {
        self.debug_host()
            .current_dump_path()
            .map_err(|error| Error::from_windows("querying the current dump path failed", error))
    }

    /// Returns the active module's loaded PDB identity. Deferred, absent or
    /// non-PDB symbols return `None`. Check [`PdbIdentity::unmatched`] before
    /// relying on the identity. A different debugger context is rejected:
    /// DbgEng looks up the image by base address in the current target only.
    pub fn current_target_pdb(&self, module: &Module) -> Result<Option<PdbIdentity>, Error> {
        let base = module.base_location()?;
        // Module contexts are process-scoped, whereas current_context may
        // include a thread. Compare two module contexts at the same address.
        let active = self
            .find_module_by_location(&self.current_context()?, base)?
            .as_symbol();
        let requested = module.as_symbol();
        if !requested.context()?.is_equal_to(&active.context()?)? || !requested.compare(&active)? {
            return Err(Error::failed("module is not in the current target"));
        }
        self.debug_host()
            .current_target_pdb(base.offset)
            .map_err(|error| Error::from_windows("querying loaded PDB information failed", error))
    }

    /// Writes literal Unicode text to the invoking debugger, without adding
    /// a newline or interpreting format directives or debugger markup.
    pub fn output(&self, text: &str) -> Result<(), Error> {
        self.debug_host()
            .output(&wide(text)?)
            .map_err(|error| Error::from_windows("writing debugger output failed", error))
    }

    /// Checks for a user interrupt on the callback thread. After cleanup,
    /// a cancelled operation can return [`Error::aborted`].
    pub fn poll_user_interrupt(&self) -> Result<bool, Error> {
        #[cfg(test)]
        if let Some(poll) = self.session.interrupt_poll.get() {
            return Ok(poll());
        }
        self.session
            .status
            .as_ref()
            .map_err(Clone::clone)
            .and_then(DebugHostStatus::poll_user_interrupt)
            .map_err(|error| {
                Error::from_windows("IDebugHostStatus::PollUserInterrupt failed", error)
            })
    }

    /// Returns `E_ABORT` if the user interrupted the current operation.
    pub fn check_interrupt(&self) -> Result<(), Error> {
        if self.poll_user_interrupt()? {
            return Err(Error::aborted("interrupted by user"));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_interrupt_poll(&mut self, poll: impl Fn() -> bool + 'static) {
        assert!(self.session.interrupt_poll.set(Box::new(poll)).is_ok());
    }

    /// Finds a module in the current debugger context.
    pub fn find_module(&self, name: &str) -> Result<Module, Error> {
        self.find_module_in_context(&self.current_context()?, name)
    }

    /// Finds a module only in `context`, without changing the current target.
    /// For user-mode targets use a process or thread context; the session
    /// alone does not identify a process address space.
    pub fn find_module_in_context(
        &self,
        context: &HostContext,
        name: &str,
    ) -> Result<Module, Error> {
        let name = wide(name)?;
        self.debug_host()
            .find_module_by_name(&context.0, &name)
            .map(Module::from_sys)
            .map_err(|error| {
                Error::from_windows("IDebugHostSymbols::FindModuleByName failed", error)
            })
    }

    pub fn find_module_by_location(
        &self,
        context: &HostContext,
        location: Location,
    ) -> Result<Module, Error> {
        self.debug_host()
            .find_module_by_location(&context.0, location.to_raw())
            .map(Module::from_sys)
            .map_err(|error| {
                Error::from_windows("IDebugHostSymbols::FindModuleByLocation failed", error)
            })
    }

    pub fn find_type(&self, module: &str, name: &str) -> Result<Type, Error> {
        self.find_type_in_context(&self.current_context()?, module, name)
    }

    /// Resolves a type only in `context`, without switching targets or falling back.
    pub fn find_type_in_context(
        &self,
        context: &HostContext,
        module: &str,
        name: &str,
    ) -> Result<Type, Error> {
        self.find_module_in_context(context, module)?
            .find_type(name)
    }

    pub fn type_signature(
        &self,
        signature: &str,
        module: Option<&Module>,
    ) -> Result<TypeSignature, Error> {
        let signature = wide(signature)?;
        self.debug_host()
            .create_type_signature(&signature, module.map(Module::as_sys))
            .map(TypeSignature::from_sys)
            .map_err(|error| {
                Error::from_windows("IDebugHostSymbols::CreateTypeSignature failed", error)
            })
    }

    pub fn type_signature_for_module_range(
        &self,
        signature: &str,
        module_name: &str,
        minimum_version: Option<&str>,
        maximum_version: Option<&str>,
    ) -> Result<TypeSignature, Error> {
        let signature = wide(signature)?;
        let module_name = wide(module_name)?;
        let minimum_version = minimum_version.map(wide).transpose()?;
        let maximum_version = maximum_version.map(wide).transpose()?;
        self.debug_host()
            .create_type_signature_for_module_range(
                &signature,
                &module_name,
                minimum_version.as_deref(),
                maximum_version.as_deref(),
            )
            .map(TypeSignature::from_sys)
            .map_err(|error| {
                Error::from_windows(
                    "IDebugHostSymbols::CreateTypeSignatureForModuleRange failed",
                    error,
                )
            })
    }

    /// Registers a [`Self::function_object`] as `@$name(...)` and `!name`.
    /// Supply the bare name and remove the alias during uninitialization.
    pub fn create_function_alias(&self, name: &str, function: &Object) -> Result<(), Error> {
        let name = wide(name)?;
        self.debug_host()
            .create_function_alias(&name, function.as_sys())
            .map_err(|error| Error::from_windows("CreateFunctionAlias failed", error))
    }

    pub fn destroy_function_alias(&self, name: &str) -> Result<(), Error> {
        let name = wide(name)?;
        self.debug_host()
            .destroy_function_alias(&name)
            .map_err(|error| Error::from_windows("DestroyFunctionAlias failed", error))
    }

    pub fn acquire_named_model(&self, name: &str) -> Result<Object, Error> {
        let name = wide(name)?;
        self.manager()
            .acquire_named_model(&name)
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("AcquireNamedModel failed", error))
    }

    pub(crate) fn register_named_model(&self, name: &str, model: &Object) -> Result<(), Error> {
        let name = wide(name)?;
        self.manager()
            .register_named_model(&name, model.as_sys())
            .map_err(|error| Error::from_windows("RegisterNamedModel failed", error))
    }

    pub(crate) fn unregister_named_model(&self, name: &str) -> Result<(), Error> {
        let name = wide(name)?;
        self.manager()
            .unregister_named_model(&name)
            .map_err(|error| Error::from_windows("UnregisterNamedModel failed", error))
    }

    /// Returns the root namespace (`dx @$root`).
    pub fn root_namespace(&self) -> Result<ObjectRef<'_>, Error> {
        self.manager()
            .root_namespace()
            .map(|object| ObjectRef::new(self, Object::from_sys(object)))
            .map_err(|error| Error::from_windows("GetRootNamespace failed", error))
    }

    /// Returns the session object for an object holding a host context.
    pub fn session_of(&self, object: &Object) -> Result<ObjectRef<'_>, Error> {
        self.root_namespace()?
            .get_key(crate::w!("Debugger"))?
            .get_key(crate::w!("Sessions"))?
            .index(std::slice::from_ref(object))
    }

    /// Returns the process object for an object holding a host context.
    pub fn process_of(&self, object: &Object) -> Result<ObjectRef<'_>, Error> {
        self.session_of(object)?
            .get_key(crate::w!("Processes"))?
            .index(std::slice::from_ref(object))
    }

    /// Returns the thread object for an object holding a host context.
    pub fn thread_of(&self, object: &Object) -> Result<ObjectRef<'_>, Error> {
        self.process_of(object)?
            .get_key(crate::w!("Threads"))?
            .index(std::slice::from_ref(object))
    }

    /// Returns the current session object.
    pub fn current_session(&self) -> Result<ObjectRef<'_>, Error> {
        self.session_of(&self.box_value(HostContext::current(self)?)?)
    }

    /// Returns the current process object.
    pub fn current_process(&self) -> Result<ObjectRef<'_>, Error> {
        self.process_of(&self.box_value(HostContext::current(self)?)?)
    }

    /// Returns the current thread object.
    pub fn current_thread(&self) -> Result<ObjectRef<'_>, Error> {
        self.thread_of(&self.box_value(HostContext::current(self)?)?)
    }

    pub fn create_typed_object(
        &self,
        context: Option<&HostContext>,
        location: Location,
        ty: &Type,
    ) -> Result<Object, Error> {
        self.manager()
            .typed_object(
                context.map(HostContext::as_sys),
                location.to_raw(),
                ty.as_sys(),
            )
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateTypedObject failed", error))
    }

    pub fn create_typed_object_reference(
        &self,
        context: Option<&HostContext>,
        location: Location,
        ty: &Type,
    ) -> Result<Object, Error> {
        self.manager()
            .typed_object_reference(
                context.map(HostContext::as_sys),
                location.to_raw(),
                ty.as_sys(),
            )
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateTypedObjectReference failed", error))
    }

    pub fn create_pointer(
        &self,
        context: Option<&HostContext>,
        pointer_type: &Type,
        value: u64,
    ) -> Result<Object, Error> {
        if pointer_type.kind()? != TypeKind::Pointer {
            return Err(Error::failed("pointer_type must be a pointer type"));
        }
        self.manager()
            .typed_pointer_object(
                context.map(HostContext::as_sys),
                value,
                pointer_type.as_sys(),
            )
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateTypedIntrinsicObject failed", error))
    }

    pub fn no_value(&self) -> Result<Object, Error> {
        self.manager()
            .no_value()
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateNoValue failed", error))
    }

    pub fn error_object(
        &self,
        hresult: windows_core::HRESULT,
        message: &str,
    ) -> Result<Object, Error> {
        let message = wide(message)?;
        self.manager()
            .error_object(ModelErrorKind::from(hresult), &message)
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateErrorObject failed", error))
    }

    /// Evaluates a debugger expression (C++ syntax; `extended` enables
    /// data-model extensions such as LINQ).
    pub fn evaluate_expression(
        &self,
        context: &HostContext,
        expression: &str,
        extended: bool,
    ) -> Result<ObjectRef<'_>, Error> {
        let expression = wide(expression)?;
        let result = if extended {
            self.debug_host()
                .evaluate_extended(&context.0, &expression, None)
        } else {
            self.debug_host().evaluate(&context.0, &expression, None)
        };
        result
            .map(|object| ObjectRef::new(self, Object::from_sys(object)))
            .map_err(|error| {
                Error::from_model(
                    if extended {
                        "EvaluateExtendedExpression failed"
                    } else {
                        "EvaluateExpression failed"
                    },
                    error,
                )
            })
    }

    /// Boxes a scalar or string intrinsic.
    pub(crate) fn intrinsic(&self, value: SysIntrinsic) -> Result<Object, Error> {
        self.manager()
            .intrinsic_object(value)
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateIntrinsicObject failed", error))
    }

    pub fn synthetic_object(&self) -> Result<Object, Error> {
        self.synthetic_object_in_context(None)
    }

    pub fn synthetic_object_in_context(
        &self,
        context: Option<&HostContext>,
    ) -> Result<Object, Error> {
        self.manager()
            .synthetic_object(context.map(HostContext::as_sys))
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateSyntheticObject failed", error))
    }

    pub fn create_instance_of(
        &self,
        model: &Object,
        context: Option<&HostContext>,
    ) -> Result<Object, Error> {
        let instance = self.synthetic_object_in_context(context)?;
        instance.with(self).add_parent_model(model, None, false)?;
        Ok(instance)
    }

    pub(crate) fn data_model_object(&self, concept: &DataModelConcept) -> Result<Object, Error> {
        self.manager()
            .data_model_object(concept)
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateDataModelObject failed", error))
    }

    pub(crate) fn property_accessor_object(
        &self,
        accessor: &PropertyAccessor,
    ) -> Result<Object, Error> {
        self.manager()
            .property_accessor_object(accessor)
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateIntrinsicObject(property) failed", error))
    }

    pub(crate) fn method_object(&self, method: &ModelMethod) -> Result<Object, Error> {
        self.manager()
            .method_object(method)
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateIntrinsicObject(method) failed", error))
    }
}

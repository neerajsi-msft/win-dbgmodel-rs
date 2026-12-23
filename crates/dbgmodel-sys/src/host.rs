//! `IDebugHost` and the host services reached from it.

use widestring::U16CStr;
use windows::Win32::System::Diagnostics::Debug::Extensions::{
    IDebugHost, IDebugHostContext, IDebugHostEvaluator, IDebugHostExtensibility, IDebugHostStatus,
    IDebugHostSymbols, IDebugHostTypeSignature, IKeyStore, Location, SignatureComparison,
};
use windows_core::{Interface, PCWSTR};

use crate::error::{object_result, ModelResult};
use crate::key_store::KeyStore;
use crate::object::ModelObject;
use crate::symbols::{HostModule, HostSymbolEnumerator, HostType};

/// An owned `IDebugHost` reference.
///
/// Host services (`IDebugHostSymbols`, `IDebugHostEvaluator`,
/// `IDebugHostExtensibility`) are separate interfaces on the same object.
/// Retain the result of [`Self::status`] when polling for interrupts repeatedly.
#[derive(Clone, Debug)]
pub struct DebugHost(pub(crate) IDebugHost);

/// An owned `IDebugHostStatus` reference.
pub struct DebugHostStatus(IDebugHostStatus);

impl DebugHostStatus {
    /// Checks for a user interrupt on the calling debugger thread.
    pub fn poll_user_interrupt(&self) -> windows_core::Result<bool> {
        // SAFETY: live receiver; the wrapper supplies the boolean out parameter.
        unsafe { self.0.PollUserInterrupt() }
    }
}

impl DebugHost {
    /// Queries the host's status service.
    pub fn status(&self) -> windows_core::Result<DebugHostStatus> {
        self.0.cast().map(DebugHostStatus)
    }

    /// Checks for a user interrupt on the calling debugger thread.
    pub fn poll_user_interrupt(&self) -> windows_core::Result<bool> {
        self.status()?.poll_user_interrupt()
    }

    /// Returns the host's current context (session, process, and thread).
    pub fn current_context(&self) -> windows_core::Result<HostContext> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetCurrentContext() }.map(HostContext)
    }

    /// Returns the host's default metadata store, used for display options.
    pub fn default_metadata(&self) -> windows_core::Result<KeyStore> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetDefaultMetadata() }.map(KeyStore)
    }

    /// Finds a loaded module by name in the given context.
    pub fn find_module_by_name(
        &self,
        context: &HostContext,
        name: &U16CStr,
    ) -> windows_core::Result<HostModule> {
        let symbols: IDebugHostSymbols = self.0.cast()?;
        // SAFETY: `symbols` is a live reference; `context` and `name` are borrowed for the call,
        // `name` has a terminating NUL, and windows-rs adopts the AddRef'd [out] interface.
        unsafe { symbols.FindModuleByName(&context.0, PCWSTR(name.as_ptr())) }.map(HostModule)
    }

    /// Finds the module that contains the given location.
    pub fn find_module_by_location(
        &self,
        context: &HostContext,
        location: Location,
    ) -> windows_core::Result<HostModule> {
        let symbols: IDebugHostSymbols = self.0.cast()?;
        // SAFETY: `symbols` is a live reference; `context` is borrowed for the call, `location`
        // is copied, and windows-rs adopts the AddRef'd [out] interface.
        unsafe { symbols.FindModuleByLocation(&context.0, location) }.map(HostModule)
    }

    /// Creates a type signature, optionally restricted to a module.
    pub fn create_type_signature(
        &self,
        signature: &U16CStr,
        module: Option<&HostModule>,
    ) -> windows_core::Result<HostTypeSignature> {
        let symbols: IDebugHostSymbols = self.0.cast()?;
        // SAFETY: `symbols` is a live reference; `signature` and `module` are borrowed for the
        // call, `signature` has a terminating NUL, and windows-rs adopts the AddRef'd [out]
        // interface.
        unsafe {
            symbols.CreateTypeSignature(PCWSTR(signature.as_ptr()), module.map(|module| &module.0))
        }
        .map(HostTypeSignature)
    }

    /// Creates a type signature restricted to a module name and optional version range.
    pub fn create_type_signature_for_module_range(
        &self,
        signature: &U16CStr,
        module_name: &U16CStr,
        minimum_version: Option<&U16CStr>,
        maximum_version: Option<&U16CStr>,
    ) -> windows_core::Result<HostTypeSignature> {
        let symbols: IDebugHostSymbols = self.0.cast()?;
        let optional =
            |value: Option<&U16CStr>| value.map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr()));
        // SAFETY: `symbols` is a live reference; every string is null or a borrowed U16CStr with a
        // terminating NUL that outlives the call, and windows-rs adopts the AddRef'd [out]
        // interface.
        unsafe {
            symbols.CreateTypeSignatureForModuleRange(
                PCWSTR(signature.as_ptr()),
                PCWSTR(module_name.as_ptr()),
                optional(minimum_version),
                optional(maximum_version),
            )
        }
        .map(HostTypeSignature)
    }

    /// Evaluates a language expression, optionally binding names to `binding_context`.
    pub fn evaluate(
        &self,
        context: &HostContext,
        expression: &U16CStr,
        binding_context: Option<&ModelObject>,
    ) -> ModelResult<ModelObject> {
        self.evaluate_into(false, context, expression, binding_context, None)
    }

    /// Evaluates a language expression and returns the result's metadata.
    pub fn evaluate_with_metadata(
        &self,
        context: &HostContext,
        expression: &U16CStr,
        binding_context: Option<&ModelObject>,
    ) -> ModelResult<(ModelObject, Option<KeyStore>)> {
        let mut metadata = None;
        let result = self.evaluate_into(
            false,
            context,
            expression,
            binding_context,
            Some(&mut metadata),
        )?;
        Ok((result, metadata.map(KeyStore)))
    }

    /// Evaluates an expression that may use debugger-only extended syntax.
    pub fn evaluate_extended(
        &self,
        context: &HostContext,
        expression: &U16CStr,
        binding_context: Option<&ModelObject>,
    ) -> ModelResult<ModelObject> {
        self.evaluate_into(true, context, expression, binding_context, None)
    }

    /// Evaluates an extended expression and returns the result's metadata.
    pub fn evaluate_extended_with_metadata(
        &self,
        context: &HostContext,
        expression: &U16CStr,
        binding_context: Option<&ModelObject>,
    ) -> ModelResult<(ModelObject, Option<KeyStore>)> {
        let mut metadata = None;
        let result = self.evaluate_into(
            true,
            context,
            expression,
            binding_context,
            Some(&mut metadata),
        )?;
        Ok((result, metadata.map(KeyStore)))
    }

    fn evaluate_into(
        &self,
        extended: bool,
        context: &HostContext,
        expression: &U16CStr,
        binding_context: Option<&ModelObject>,
        metadata: Option<&mut Option<IKeyStore>>,
    ) -> ModelResult<ModelObject> {
        let evaluator: IDebugHostEvaluator = self.0.cast()?;
        let expression = PCWSTR(expression.as_ptr());
        let binding_context = binding_context.map(|object| &object.0);
        let metadata = metadata.map(|slot| slot as *mut Option<IKeyStore>);
        let mut result = None;
        let status = if extended {
            // SAFETY: `evaluator` is a live reference; `context`, `expression` and
            // `binding_context` are borrowed for the call, and `expression` has a terminating NUL.
            // `result` and the optional `metadata` slot start empty and take the AddRef'd [out]
            // interfaces, including an error object on failure.
            unsafe {
                evaluator.EvaluateExtendedExpression(
                    &context.0,
                    expression,
                    binding_context,
                    &mut result,
                    metadata,
                )
            }
        } else {
            // SAFETY: `evaluator` is a live reference; `context`, `expression` and
            // `binding_context` are borrowed for the call, and `expression` has a terminating NUL.
            // `result` and the optional `metadata` slot start empty and take the AddRef'd [out]
            // interfaces, including an error object on failure.
            unsafe {
                evaluator.EvaluateExpression(
                    &context.0,
                    expression,
                    binding_context,
                    &mut result,
                    metadata,
                )
            }
        };
        object_result(status, result)
    }

    /// Creates a debugger function alias (`!name`) that calls `function`.
    pub fn create_function_alias(
        &self,
        name: &U16CStr,
        function: &ModelObject,
    ) -> windows_core::Result<()> {
        let extensibility: IDebugHostExtensibility = self.0.cast()?;
        // SAFETY: `extensibility` is a live reference; `name` and `function` are borrowed for the
        // call, `name` has a terminating NUL, and the callee takes its own reference to
        // `function`.
        unsafe { extensibility.CreateFunctionAlias(PCWSTR(name.as_ptr()), &function.0) }
    }

    /// Removes a function alias created by [`create_function_alias`](Self::create_function_alias).
    pub fn destroy_function_alias(&self, name: &U16CStr) -> windows_core::Result<()> {
        let extensibility: IDebugHostExtensibility = self.0.cast()?;
        // SAFETY: `extensibility` is a live reference; `name` is borrowed for the call and has a
        // terminating NUL.
        unsafe { extensibility.DestroyFunctionAlias(PCWSTR(name.as_ptr())) }
    }
}

/// An owned `IDebugHostContext` reference.
#[derive(Clone, Debug)]
pub struct HostContext(pub(crate) IDebugHostContext);

impl HostContext {
    /// Returns whether two host contexts are equivalent, not merely the same interface.
    pub fn is_equal_to(&self, other: &HostContext) -> windows_core::Result<bool> {
        // SAFETY: live receiver; `other` is borrowed for the call and the result is a copied
        // bool.
        unsafe { self.0.IsEqualTo(&other.0) }
    }
}

/// An owned `IDebugHostTypeSignature` reference.
#[repr(transparent)]
#[derive(Clone, Debug)]
pub struct HostTypeSignature(pub(crate) IDebugHostTypeSignature);

impl HostTypeSignature {
    pub(crate) fn from_ref(signature: &IDebugHostTypeSignature) -> &Self {
        // SAFETY: HostTypeSignature is transparent over IDebugHostTypeSignature,
        // so this borrows the same live COM reference.
        unsafe { &*std::ptr::from_ref(signature).cast::<Self>() }
    }

    /// Returns a 32-bit hash code for the signature.
    pub fn hash_code(&self) -> windows_core::Result<u32> {
        // SAFETY: live receiver; the result is a copied integer.
        unsafe { self.0.GetHashCode() }
    }

    /// Returns whether `ty` matches the signature.
    pub fn is_match(&self, ty: &HostType) -> windows_core::Result<bool> {
        let mut matched = false;
        // SAFETY: live receiver; `ty` is borrowed for the call, `matched` is a plain-data out
        // slot, and no wildcard enumerator is requested.
        unsafe { self.0.IsMatch(&ty.0, &mut matched, None) }?;
        Ok(matched)
    }

    /// Returns whether `ty` matches and, on a match, the symbols bound to the signature's
    /// wildcards.
    pub fn is_match_with_wildcards(
        &self,
        ty: &HostType,
    ) -> windows_core::Result<(bool, Option<HostSymbolEnumerator>)> {
        let mut matched = false;
        let mut wildcards = None;
        // SAFETY: live receiver; `ty` is borrowed for the call, `matched` is a plain-data out
        // slot, and `wildcards` starts empty and takes the AddRef'd [out] interface.
        unsafe { self.0.IsMatch(&ty.0, &mut matched, Some(&mut wildcards)) }?;
        Ok((matched, wildcards.map(HostSymbolEnumerator)))
    }

    /// Compares two signatures for overlap and specificity.
    pub fn compare_against(
        &self,
        other: &HostTypeSignature,
    ) -> windows_core::Result<SignatureComparison> {
        // SAFETY: live receiver; `other` is borrowed for the call and the result is a copied enum.
        unsafe { self.0.CompareAgainst(&other.0) }
    }
}

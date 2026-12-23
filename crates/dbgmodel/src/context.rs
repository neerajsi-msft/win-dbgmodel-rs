use dbgmodel_sys::host as sys_host;

use crate::{BoxObject, Error, Host, Object, UnboxObject};

/// A captured debugger host context.
#[derive(Clone)]
pub struct HostContext(pub(crate) sys_host::HostContext);

impl HostContext {
    /// Returns the debugger's current context.
    pub fn current(host: &Host<'_>) -> Result<Self, Error> {
        host.current_context()
    }

    pub(crate) fn from_sys(context: sys_host::HostContext) -> Self {
        Self(context)
    }

    pub(crate) fn as_sys(&self) -> &sys_host::HostContext {
        &self.0
    }

    /// Compares two contexts.
    pub fn is_equal_to(&self, other: &Self) -> Result<bool, Error> {
        self.0
            .is_equal_to(&other.0)
            .map_err(|error| Error::from_windows("IDebugHostContext::IsEqualTo failed", error))
    }
}

impl BoxObject for HostContext {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        (&self).box_object(host)
    }
}

impl BoxObject for &HostContext {
    fn box_object(self, host: &Host<'_>) -> Result<Object, Error> {
        host.manager()
            .context_object(&self.0)
            .map(Object::from_sys)
            .map_err(|error| Error::from_windows("CreateIntrinsicObject(context) failed", error))
    }
}

impl UnboxObject for HostContext {
    fn unbox_object(object: &Object) -> Result<Self, Error> {
        object
            .as_sys()
            .intrinsic_context()
            .map(Self)
            .map_err(|error| Error::from_windows("IModelObject::GetIntrinsicValue failed", error))
    }
}

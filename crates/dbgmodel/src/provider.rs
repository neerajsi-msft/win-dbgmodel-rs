mod extension_model;
mod registration;
mod typed_instance;

pub use extension_model::{ExtensionModel, FunctionAlias, Getter, Method, Setter};
pub use typed_instance::TypedInstanceModel;

use crate::{Error, Host, Metadata, ModelCell, Object};
use std::rc::Rc;

/// The automatic registration associated with a Rust instance type.
/// Manually registered projections use their explicit model handles instead.
pub trait InstanceModel: Sized + 'static {
    fn registered_model() -> Result<Rc<TypedInstanceModel<Self>>, Error>;
}

impl Host<'_> {
    /// Moves a Rust value into an instance of its registered model.
    pub fn create_instance<T: InstanceModel>(&self, value: T) -> Result<Object, Error> {
        T::registered_model()?.create_instance(self, value)
    }

    /// Gets the original backing storage, checking the model's identity.
    pub fn instance_data<T: InstanceModel>(
        &self,
        object: &Object,
    ) -> Result<Rc<ModelCell<T>>, Error> {
        T::registered_model()?.instance_data(object)
    }
}

/// A method or property name with optional debugger help.
///
/// Model builders accept either a string reference or
/// `Member::with_help("Count", "Number of entries.")`.
pub struct Member<'a> {
    name: &'a str,
    help: Option<&'a str>,
}

impl<'a> Member<'a> {
    /// Supplies the `Help` metadata shown by `dx -h`.
    pub fn with_help(name: &'a str, help: &'a str) -> Self {
        Self {
            name,
            help: Some(help),
        }
    }

    fn define(self, host: &Host<'_>, model: &Object, value: &Object) -> Result<(), Error> {
        let metadata = match self.help {
            Some(help) => {
                let store = Metadata::new(host, None)?;
                store.set_key(crate::w!("Help"), &host.box_value(help)?, None)?;
                Some(store)
            }
            None => None,
        };
        model.define_key(self.name, value, metadata.as_ref())
    }
}

impl<'a, S: AsRef<str> + ?Sized> From<&'a S> for Member<'a> {
    fn from(name: &'a S) -> Self {
        Self {
            name: name.as_ref(),
            help: None,
        }
    }
}

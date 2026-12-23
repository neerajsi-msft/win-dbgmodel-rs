mod extension_model;
mod registration;
mod typed_instance;

pub use extension_model::{ExtensionModel, Getter, Method, Setter};
pub use typed_instance::TypedInstanceModel;

use crate::{Error, Host, Metadata, Object};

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
                store.set_key("Help", &host.box_value(help)?, None)?;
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

mod extension_model;
mod registration;
mod typed_instance;

pub use extension_model::{ExtensionModel, FunctionAlias, Getter, Method, Setter};
pub use typed_instance::TypedInstanceModel;

use crate::{BoxObject, Error, Host, Metadata, ModelCell, Object};
use std::ops::Deref;
use std::rc::Rc;

/// The automatic registration associated with a Rust instance type.
/// Manually registered projections use their explicit model handles instead.
pub trait InstanceModel: Sized + 'static {
    fn registered_model() -> Result<Rc<TypedInstanceModel<Self>>, Error>;
}

/// Shared Rust backing storage for typed debugger instances.
///
/// Returning `T` from a member moves it into a new instance. Return `Shared<T>`
/// instead when several instances should see the same mutations. Cloning the
/// handle never clones `T`. Each boxing creates a distinct debugger object;
/// only the backing value and its [`ModelCell`] borrow checks are shared.
///
/// Both `Shared<T>` and `&Shared<T>` implement [`BoxObject`] when `T` has a
/// registered [`InstanceModel`], so a nested field needs no custom getter.
/// Here `Report.Summary` and the separately boxed summary share one count:
///
/// ```
/// #[derive(Default, dbgmodel::Extension)]
/// #[dbgmodel(models(results))]
/// struct Extension;
///
/// #[dbgmodel::models]
/// mod results {
///     use dbgmodel::{Error, Host, Object, Shared};
///
///     #[derive(dbgmodel::DbgModel)]
///     struct Summary {
///         #[dbgmodel_property(writable)]
///         count: u64,
///     }
///
///     #[dbgmodel::instance_model]
///     impl Summary {}
///
///     #[derive(dbgmodel::DbgModel)]
///     struct Report {
///         #[dbgmodel_property]
///         summary: Shared<Summary>,
///     }
///
///     #[dbgmodel::instance_model]
///     impl Report {}
///
///     fn make_report(host: &Host) -> Result<(Object, Object), Error> {
///         let summary = Shared::new(Summary { count: 42 });
///         let report = Report { summary: summary.clone() };
///         Ok((host.box_value(report)?, host.box_value(summary)?))
///     }
/// }
/// ```
///
/// Borrow the value through [`ModelCell::try_borrow`] or
/// [`ModelCell::try_borrow_mut`]. For a manually registered model, use
/// [`TypedInstanceModel::create_shared_instance`].
pub struct Shared<T>(Rc<ModelCell<T>>);

impl<T> Shared<T> {
    /// Starts sharing `value` without creating a debugger object.
    pub fn new(value: T) -> Self {
        Self(Rc::new(ModelCell::new(value)))
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(Rc::clone(&self.0))
    }
}

impl<T> From<Rc<ModelCell<T>>> for Shared<T> {
    /// Shares the storage returned by [`Host::instance_data`].
    fn from(value: Rc<ModelCell<T>>) -> Self {
        Self(value)
    }
}

impl<T> Deref for Shared<T> {
    type Target = ModelCell<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T: InstanceModel> BoxObject for Shared<T> {
    fn box_object(self, host: &Host) -> Result<Object, Error> {
        T::registered_model()?.create_shared_instance(host, self)
    }
}

impl<T: InstanceModel> BoxObject for &Shared<T> {
    fn box_object(self, host: &Host) -> Result<Object, Error> {
        self.clone().box_object(host)
    }
}

impl Host {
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

    fn define(self, host: &Host, model: &Object, value: &Object) -> Result<(), Error> {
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

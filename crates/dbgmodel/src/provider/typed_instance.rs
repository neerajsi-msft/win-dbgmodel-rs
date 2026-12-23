use std::any::Any;
use std::cell::{Cell, RefCell, RefMut};
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Mutex;

use dbgmodel_sys::concepts::{self as sys_concepts, IteratedItem};
use dbgmodel_sys::provider as sys_provider;
use dbgmodel_sys::storage::DataModelContext;
use dbgmodel_sys::{KeyStore, ModelObject, ModelResult};
use windows::Win32::Foundation::{
    E_FAIL, E_ILLEGAL_METHOD_CALL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL,
};
use windows_core::BSTR;

use super::extension_model::{add_method_to_model, add_property_to_model, ParentModelConcept};
use super::registration::Registration;
use super::{Member, Shared};
use crate::host::Session;
use crate::{
    BoxObject, Cursor, Error, Host, Metadata, ModelCell, Object, UnboxArguments, UnboxObject,
};

type InstanceConstructor = dyn Fn(&mut Host, &[Object]) -> Result<Object, Error> + 'static;
type IterableGenerator = dyn Fn(&Host, &Object) -> Result<sys_concepts::ModelIterator, Error>;
type IteratorFactory<I> = dyn Fn(&Host) -> Result<I, Error>;
type IndexGetter = dyn Fn(&mut Host, &Object, &[Object]) -> Result<Object, Error> + 'static;
type IndexSetter = dyn Fn(&mut Host, &Object, &[Object], &Object) -> Result<(), Error> + 'static;
type DisplayString = dyn Fn(&mut Host, &Object, Option<&Metadata>) -> Result<BSTR, Error> + 'static;
type Equality = dyn Fn(&mut Host, &Object, &Object) -> Result<bool, Error> + 'static;
type Comparison = dyn Fn(&mut Host, &Object, &Object) -> Result<i32, Error> + 'static;
type Deconstructor = dyn Fn(&mut Host, &Object) -> Result<Vec<Object>, Error> + 'static;

/// The payload stored in each instance's context for its typed model.
struct InstanceData {
    model_id: u64,
    value: Rc<dyn Any>,
}

struct TypedInstanceContext {
    session: Rc<Session>,
    model: Object,
    model_id: u64,
}

struct TypedInstanceConstructor {
    session: Rc<Session>,
    constructor: Rc<InstanceConstructor>,
}

struct TypedInstanceDeconstructor {
    session: Rc<Session>,
    model_name: Rc<str>,
    deconstructor: Rc<Deconstructor>,
}

struct TypedIterableConcept {
    session: Rc<Session>,
    generator: Box<IterableGenerator>,
}

struct TypedIndexableConcept {
    session: Rc<Session>,
    dimensionality: u64,
    getter: Rc<IndexGetter>,
    setter: Option<Rc<IndexSetter>>,
}

struct TypedStringDisplayableConcept {
    session: Rc<Session>,
    display_string: Rc<DisplayString>,
}

struct TypedEquatableConcept {
    session: Rc<Session>,
    are_equal: Rc<Equality>,
}

struct TypedComparableConcept {
    session: Rc<Session>,
    compare: Rc<Comparison>,
}

struct TypedModelIterator {
    values: Vec<Object>,
    position: Cell<usize>,
}

struct LazyModelIterator<I> {
    session: Rc<Session>,
    restart: Box<IteratorFactory<I>>,
    cursor: RefCell<Option<I>>,
}

impl sys_provider::ConstructableConcept for TypedInstanceConstructor {
    fn create_instance(&self, arguments: &[ModelObject]) -> windows_core::Result<ModelObject> {
        (self.constructor)(&mut self.session.enter(), Object::from_sys_slice(arguments))
            .map(Object::into_sys)
            .map_err(|error| error.as_windows_error())
    }
}

impl sys_provider::DeconstructableConcept for TypedInstanceDeconstructor {
    fn constructable_model_name(&self, _context: &ModelObject) -> windows_core::Result<&str> {
        Ok(&self.model_name)
    }

    fn constructor_arguments(
        &self,
        context: &ModelObject,
    ) -> windows_core::Result<Vec<ModelObject>> {
        (self.deconstructor)(&mut self.session.enter(), Object::from_sys_ref(context))
            .map(|values| values.into_iter().map(Object::into_sys).collect())
            .map_err(|error| error.as_windows_error())
    }
}

impl sys_provider::IterableConcept for TypedIterableConcept {
    fn default_index_dimensionality(&self, _context: &ModelObject) -> windows_core::Result<u64> {
        Ok(0)
    }

    fn get_iterator(
        &self,
        context: &ModelObject,
    ) -> windows_core::Result<sys_concepts::ModelIterator> {
        (self.generator)(&self.session.enter(), Object::from_sys_ref(context))
            .map_err(|error| error.as_windows_error())
    }
}

impl<I> LazyModelIterator<I> {
    // Polling, traversal, boxing and restart can re-enter the same COM iterator.
    // Keep this guard so they cannot advance or replace an in-flight cursor.
    fn cursor(&self) -> windows_core::Result<RefMut<'_, Option<I>>> {
        self.cursor
            .try_borrow_mut()
            .map_err(|_| windows_core::Error::from_hresult(E_ILLEGAL_METHOD_CALL))
    }
}

impl<I, V> sys_provider::ModelIterator for LazyModelIterator<I>
where
    I: Cursor<Item = V> + 'static,
    V: BoxObject,
{
    fn reset(&self) -> windows_core::Result<()> {
        let mut cursor = self.cursor()?;
        let host = self.session.enter();
        let fresh = (self.restart)(&host).map_err(|error| error.as_windows_error())?;
        *cursor = Some(fresh);
        Ok(())
    }

    fn next(&self, dimensions: usize) -> ModelResult<Option<IteratedItem>> {
        if dimensions != 0 {
            return Err(E_INVALIDARG.into());
        }
        let mut cursor = self.cursor()?;
        let Some(source) = cursor.as_mut() else {
            return Ok(None);
        };
        let host = self.session.enter();
        let Some(item) = host
            .check_interrupt()
            .and_then(|()| source.advance(&host))
            .transpose()
        else {
            *cursor = None;
            return Ok(None);
        };
        let value = item
            .and_then(|item| item.box_object(&host))
            .map_err(|error| {
                *cursor = None;
                error.into_iteration_error(&host)
            })?;
        Ok(Some(IteratedItem {
            value: value.into_sys(),
            indexers: Vec::new(),
            metadata: None,
        }))
    }
}

impl sys_provider::ModelIterator for TypedModelIterator {
    fn reset(&self) -> windows_core::Result<()> {
        self.position.set(0);
        Ok(())
    }

    fn next(&self, dimensions: usize) -> ModelResult<Option<IteratedItem>> {
        if dimensions != 0 {
            return Err(E_INVALIDARG.into());
        }
        let Some(value) = self.values.get(self.position.get()) else {
            return Ok(None);
        };
        self.position.set(self.position.get() + 1);
        Ok(Some(IteratedItem {
            value: value.as_sys().clone(),
            indexers: Vec::new(),
            metadata: None,
        }))
    }
}

impl TypedIndexableConcept {
    fn check_dimensions<'a>(
        &self,
        indexers: &'a [ModelObject],
    ) -> windows_core::Result<&'a [Object]> {
        if u64::try_from(indexers.len()).ok() != Some(self.dimensionality) {
            return Err(windows_core::Error::from_hresult(E_INVALIDARG));
        }
        Ok(Object::from_sys_slice(indexers))
    }
}

impl sys_provider::IndexableConcept for TypedIndexableConcept {
    fn dimensionality(&self, _context: &ModelObject) -> windows_core::Result<u64> {
        Ok(self.dimensionality)
    }

    fn get_at(
        &self,
        context: &ModelObject,
        indexers: &[ModelObject],
    ) -> ModelResult<(ModelObject, Option<KeyStore>)> {
        let indexers = self.check_dimensions(indexers)?;
        (self.getter)(
            &mut self.session.enter(),
            Object::from_sys_ref(context),
            indexers,
        )
        .map(|value| (value.into_sys(), None))
        .map_err(Error::into_model_error)
    }

    fn set_at(
        &self,
        context: &ModelObject,
        indexers: &[ModelObject],
        value: &ModelObject,
    ) -> windows_core::Result<()> {
        let setter = self
            .setter
            .as_ref()
            .ok_or_else(|| windows_core::Error::from_hresult(E_NOTIMPL))?;
        let indexers = self.check_dimensions(indexers)?;
        setter(
            &mut self.session.enter(),
            Object::from_sys_ref(context),
            indexers,
            Object::from_sys_ref(value),
        )
        .map_err(|error| error.as_windows_error())
    }
}

impl sys_provider::StringDisplayableConcept for TypedStringDisplayableConcept {
    fn to_display_string(
        &self,
        context: &ModelObject,
        metadata: Option<&KeyStore>,
    ) -> windows_core::Result<BSTR> {
        (self.display_string)(
            &mut self.session.enter(),
            Object::from_sys_ref(context),
            metadata.map(Metadata::from_sys_ref),
        )
        .map_err(|error| error.as_windows_error())
    }
}

impl sys_provider::EquatableConcept for TypedEquatableConcept {
    fn are_objects_equal(
        &self,
        context: &ModelObject,
        other: &ModelObject,
    ) -> windows_core::Result<bool> {
        (self.are_equal)(
            &mut self.session.enter(),
            Object::from_sys_ref(context),
            Object::from_sys_ref(other),
        )
        .map_err(|error| error.as_windows_error())
    }
}

impl sys_provider::ComparableConcept for TypedComparableConcept {
    fn compare_objects(
        &self,
        context: &ModelObject,
        other: &ModelObject,
    ) -> windows_core::Result<i32> {
        (self.compare)(
            &mut self.session.enter(),
            Object::from_sys_ref(context),
            Object::from_sys_ref(other),
        )
        .map_err(|error| error.as_windows_error())
    }
}

static NEXT_TYPED_INSTANCE_MODEL_ID: Mutex<u64> = Mutex::new(1);

fn next_typed_instance_model_id() -> Result<u64, Error> {
    let mut next = NEXT_TYPED_INSTANCE_MODEL_ID
        .lock()
        .map_err(|_| Error::new(E_FAIL, "typed instance model identifier lock is poisoned"))?;
    let model_id = *next;
    *next = model_id
        .checked_add(1)
        .ok_or_else(|| Error::new(E_FAIL, "typed instance model identifier space exhausted"))?;
    Ok(model_id)
}

fn typed_instance_value<T: 'static>(
    instance: &Object,
    model_id: u64,
) -> Result<Rc<ModelCell<T>>, Error> {
    for parent in instance.iter_parent_models()? {
        let (model, _) = parent?;
        let context = match instance.as_sys().context_for_data_model(model.as_sys()) {
            Ok(context) => context,
            Err(error) if error.code() == E_FAIL || error.code() == E_NOINTERFACE => continue,
            Err(error) => {
                return Err(Error::from_windows(
                    "IModelObject::GetContextForDataModel failed",
                    error,
                ))
            }
        };
        // Storage created by another module (or not by this library) is
        // reported as `None` and skipped.
        let Some(payload) = context
            .value()
            .map_err(|error| Error::from_windows("IRustContextStorage::GetValue failed", error))?
        else {
            continue;
        };
        let Ok(data) = payload.downcast::<InstanceData>() else {
            continue;
        };
        if data.model_id != model_id {
            continue;
        }
        return data
            .value
            .clone()
            .downcast::<ModelCell<T>>()
            .map_err(|_| Error::new(E_FAIL, "typed instance data has an unexpected Rust type"));
    }
    Err(Error::new(
        E_NOINTERFACE,
        "object does not contain data for this typed instance model",
    ))
}

/// Runs `f` with a shared borrow of the instance's data; `host` stays usable.
fn read<T: 'static, R>(
    host: &Host,
    instance: &Object,
    model_id: u64,
    f: impl FnOnce(&T) -> Result<R, Error>,
) -> Result<R, Error> {
    let data = typed_instance_value::<T>(instance, model_id)?;
    let value = data.try_borrow(host)?;
    f(&value)
}

/// Runs `f` with an exclusive borrow of the instance's data without passing
/// it the host token.
fn write<T: 'static, R>(
    host: &mut Host,
    instance: &Object,
    model_id: u64,
    f: impl FnOnce(&mut T) -> Result<R, Error>,
) -> Result<R, Error> {
    let data = typed_instance_value::<T>(instance, model_id)?;
    let mut value = data.try_borrow_mut(host)?;
    f(&mut value)
}

fn typed_instance_object<T: 'static>(
    host: &Host,
    context: &TypedInstanceContext,
    value: Shared<T>,
) -> Result<Object, Error> {
    let storage = DataModelContext::new(Rc::new(InstanceData {
        model_id: context.model_id,
        value: value.0,
    }));
    let instance = host.create_instance_of(&context.model, None)?;
    instance
        .as_sys()
        .set_context_for_data_model(context.model.as_sys(), &storage)
        .map_err(|error| {
            Error::from_windows("IModelObject::SetContextForDataModel failed", error)
        })?;
    Ok(instance)
}

/// A factory model that attaches Rust-owned data to synthetic DbgModel objects.
///
/// Each instance stores its value in an `Rc<ModelCell<T>>`, which the
/// framework borrows for the duration of each member callback:
///
/// - Shared members (getters, read-only methods and indexers, iteration,
///   display, comparison, deconstruction) receive `(&Host, &Object, &T, ...)`
///   and may call the engine; a re-entrant call can take further shared
///   borrows.
/// - Mutating members (setters, mutating methods, indexer setters) receive
///   `(&Object, &mut T, ...)` and no host token. Their arguments are unboxed
///   before the borrow is taken and their result is boxed after it ends.
///
/// A mutating member re-entered while a caller holds a shared borrow of the
/// same instance fails with `E_ILLEGAL_METHOD_CALL`.
pub struct TypedInstanceModel<T: 'static> {
    context: Rc<TypedInstanceContext>,
    name: Option<Rc<str>>,
    registration: Registration,
    constructor_installed: bool,
    _instance_type: PhantomData<fn() -> T>,
}

impl<T: 'static> TypedInstanceModel<T> {
    /// Creates an anonymous typed instance model.
    pub fn new(host: &Host) -> Result<Self, Error> {
        Self::create(host, None)
    }

    /// Creates and registers a named model, enabling DbgModel construction.
    pub fn named(host: &Host, name: &str) -> Result<Self, Error> {
        let mut model = Self::named_unregistered(host, name)?;
        model.register_name(host)?;
        Ok(model)
    }

    #[doc(hidden)]
    pub fn named_unregistered(host: &Host, name: &str) -> Result<Self, Error> {
        if name.is_empty() {
            return Err(Error::new(E_INVALIDARG, "named model name cannot be empty"));
        }
        Self::create(host, Some(name))
    }

    #[doc(hidden)]
    pub fn register_name(&mut self, host: &Host) -> Result<(), Error> {
        if let Some(name) = &self.name {
            if !self.registration.is_outstanding() {
                host.register_named_model(name, &self.context.model)?;
                self.registration.activate();
            }
        }
        Ok(())
    }

    fn create(host: &Host, name: Option<&str>) -> Result<Self, Error> {
        let name = name.map(Rc::<str>::from);
        let concept = sys_provider::data_model_concept_object(Rc::new(ParentModelConcept {
            name: name.clone(),
        }));
        let model = host.data_model_object(&concept)?;
        let context = Rc::new(TypedInstanceContext {
            session: host.session(),
            model,
            model_id: next_typed_instance_model_id()?,
        });
        Ok(Self {
            context,
            name,
            registration: Registration::default(),
            constructor_installed: false,
            _instance_type: PhantomData,
        })
    }

    /// Creates an object carrying `value` and inheriting this model's members.
    pub fn create_instance(&self, host: &Host, value: T) -> Result<Object, Error> {
        self.create_shared_instance(host, Shared::new(value))
    }

    /// Creates a new debugger object backed by the same [`ModelCell`] as
    /// every other instance created from this [`Shared`] handle.
    pub fn create_shared_instance(&self, host: &Host, value: Shared<T>) -> Result<Object, Error> {
        typed_instance_object(host, &self.context, value)
    }

    /// Retrieves this model's data on an instance.
    ///
    /// Borrow it with [`ModelCell::try_borrow`] or
    /// [`ModelCell::try_borrow_mut`]: a member callback for the same
    /// instance may already hold a borrow.
    pub fn instance_data(&self, instance: &Object) -> Result<Rc<ModelCell<T>>, Error> {
        typed_instance_value(instance, self.context.model_id)
    }

    /// Reports whether an object carries data created by this typed model.
    pub fn is_instance(&self, instance: &Object) -> Result<bool, Error> {
        match typed_instance_value::<T>(instance, self.context.model_id) {
            Ok(_) => Ok(true),
            Err(error) if error.hresult() == E_NOINTERFACE => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// A host for registration-time calls on this model's own objects.
    fn host(&self) -> Host {
        Host::new(&self.context.session)
    }

    /// Adds a read-only property whose callback receives the stored Rust value.
    pub fn add_read_only_property<'a>(
        &mut self,
        member: impl Into<Member<'a>>,
        getter: impl Fn(&Host, &Object, &T) -> Result<Object, Error> + 'static,
    ) -> Result<(), Error> {
        let model_id = self.context.model_id;
        add_property_to_model(
            &self.host(),
            &self.context.model,
            member.into(),
            move |host, instance| {
                let host: &Host = host;
                read(host, instance, model_id, |value| {
                    getter(host, instance, value)
                })
            },
            None,
        )
    }

    /// Adds a property whose getter inspects and whose setter mutates the
    /// stored value.
    ///
    /// The assigned value is unboxed as `V` before the stored value is
    /// borrowed exclusively.
    pub fn add_property<'a, V: UnboxObject + 'static>(
        &mut self,
        member: impl Into<Member<'a>>,
        getter: impl Fn(&Host, &Object, &T) -> Result<Object, Error> + 'static,
        setter: impl Fn(&Object, &mut T, V) -> Result<(), Error> + 'static,
    ) -> Result<(), Error> {
        let model_id = self.context.model_id;
        let setter = Rc::new(move |host: &mut Host, instance: &Object, value: &Object| {
            let value = V::unbox_object(value)?;
            write(host, instance, model_id, |data| {
                setter(instance, data, value)
            })
        });
        add_property_to_model(
            &self.host(),
            &self.context.model,
            member.into(),
            move |host, instance| {
                let host: &Host = host;
                read(host, instance, model_id, |value| {
                    getter(host, instance, value)
                })
            },
            Some(setter),
        )
    }

    /// Adds a method that mutates the stored value.
    ///
    /// The arguments are unboxed as `A` (a tuple of [`UnboxObject`] values, or
    /// `Vec<Object>` for the raw arguments) before the stored value is
    /// borrowed exclusively, and the result is boxed after the borrow ends.
    pub fn add_method<'a, A, R>(
        &mut self,
        member: impl Into<Member<'a>>,
        method: impl Fn(&Object, &mut T, A) -> Result<R, Error> + 'static,
    ) -> Result<(), Error>
    where
        A: UnboxArguments + 'static,
        R: BoxObject + 'static,
    {
        let member = member.into();
        let name = member.name.to_owned();
        self.add_method_with_decoder(member, move |args| A::unbox_arguments(args, &name), method)
    }

    // Generated methods know which trailing parameters may be omitted.
    // Run their decoder before taking the exclusive borrow, just like `add_method`.
    #[doc(hidden)]
    pub fn add_method_with_decoder<'a, A, R: BoxObject + 'static>(
        &mut self,
        member: impl Into<Member<'a>>,
        decode: impl Fn(&[Object]) -> Result<A, Error> + 'static,
        method: impl Fn(&Object, &mut T, A) -> Result<R, Error> + 'static,
    ) -> Result<(), Error> {
        let model_id = self.context.model_id;
        add_method_to_model(
            &self.host(),
            &self.context.model,
            member.into(),
            move |host, instance, arguments| {
                let arguments = decode(arguments)?;
                let result = write(host, instance, model_id, |data| {
                    method(instance, data, arguments)
                })?;
                result.box_object(host)
            },
        )
    }

    /// Adds a method whose callback only inspects the stored value.
    ///
    /// Unlike `add_method`, this borrows the value shared, so the callback
    /// may call the engine, and it can run while other shared borrows of the
    /// same instance are active.
    pub fn add_read_only_method<'a>(
        &mut self,
        member: impl Into<Member<'a>>,
        method: impl Fn(&Host, &Object, &T, &[Object]) -> Result<Object, Error> + 'static,
    ) -> Result<(), Error> {
        let model_id = self.context.model_id;
        add_method_to_model(
            &self.host(),
            &self.context.model,
            member.into(),
            move |host, instance, arguments| {
                let host: &Host = host;
                read(host, instance, model_id, |value| {
                    method(host, instance, value, arguments)
                })
            },
        )
    }

    /// Makes each typed instance iterable through its stored Rust data.
    ///
    /// The generator returns every boxed item before the iterator yields the
    /// first one. The iterator retains this snapshot until it is dropped.
    /// For on-demand generation, see [`Self::add_lazy_iterable`].
    pub fn add_iterable(
        &mut self,
        generator: impl Fn(&Host, &Object, &T) -> Result<Vec<Object>, Error> + 'static,
    ) -> Result<(), Error> {
        let model_id = self.context.model_id;
        self.set_iterable_concept(move |host, instance| {
            let values = read(host, instance, model_id, |value| {
                generator(host, instance, value)
            })?;
            Ok(TypedModelIterator {
                values,
                position: Cell::new(0),
            })
        })
    }

    /// Generates and boxes one item per `GetNext`, without taking a snapshot.
    ///
    /// `GetIterator` and `Reset` each call `factory` with the current instance
    /// data. The iterator keeps the instance alive for reset, but the returned
    /// [`Cursor`] must own its state: it cannot borrow the data or host.
    /// Return an ordinary iterator of `V` or `Result<V, Error>`, or use
    /// [`Cursor::map_with_host`] to access the engine on each `GetNext`.
    /// For nested traversals, [`coroutine`](crate::coroutine) can suspend
    /// inside a loop and resume on the next request.
    /// The provider checks for a user interrupt before each active step.
    /// Interruption, exhaustion, traversal errors and boxing errors end the
    /// traversal until reset. Item errors with `E_BOUNDS` are reported as
    /// `E_FAIL` because DbgModel reserves `E_BOUNDS` for exhaustion.
    ///
    /// ```
    /// # fn register(model: &mut dbgmodel::TypedInstanceModel<u64>) -> Result<(), dbgmodel::Error> {
    /// model.add_lazy_iterable(|_, _, count| Ok(0..*count))?;
    /// # Ok(()) }
    /// ```
    pub fn add_lazy_iterable<I, V>(
        &mut self,
        factory: impl Fn(&Host, &Object, &T) -> Result<I, Error> + 'static,
    ) -> Result<(), Error>
    where
        I: Cursor<Item = V> + 'static,
        V: BoxObject,
    {
        let model_id = self.context.model_id;
        let factory = Rc::new(factory);
        self.set_iterable_concept(move |host, instance| {
            let factory = Rc::clone(&factory);
            let instance = instance.clone();
            let restart = move |host: &Host| {
                read(host, &instance, model_id, |value| {
                    factory(host, &instance, value)
                })
            };
            let cursor = restart(host)?;
            Ok(LazyModelIterator {
                session: host.session(),
                restart: Box::new(restart),
                cursor: RefCell::new(Some(cursor)),
            })
        })
    }

    fn set_iterable_concept<I: sys_provider::ModelIterator>(
        &self,
        create: impl Fn(&Host, &Object) -> Result<I, Error> + 'static,
    ) -> Result<(), Error> {
        let concept = sys_provider::iterable_concept_object(Rc::new(TypedIterableConcept {
            session: Rc::clone(&self.context.session),
            generator: Box::new(move |host, instance| {
                let iterator = create(host, instance)?;
                Ok(sys_provider::model_iterator_object(Rc::new(iterator)))
            }),
        }));
        self.context.model.set_concept(&concept)
    }

    /// Adds a read-only indexer over each typed instance.
    ///
    /// The getter receives exactly `dimensionality` index objects.
    pub fn add_read_only_indexer(
        &mut self,
        dimensionality: u64,
        getter: impl Fn(&Host, &Object, &T, &[Object]) -> Result<Object, Error> + 'static,
    ) -> Result<(), Error> {
        let getter = self.index_getter(getter);
        self.set_indexable_concept(dimensionality, getter, None)
    }

    /// Adds a read/write indexer over each typed instance.
    ///
    /// The getter receives exactly `dimensionality` index objects. The setter
    /// receives the indices unboxed as `I` (see [`UnboxArguments`]) and the
    /// assigned value unboxed as `V`, both unboxed before the stored value is
    /// borrowed exclusively.
    pub fn add_indexer<I, V>(
        &mut self,
        dimensionality: u64,
        getter: impl Fn(&Host, &Object, &T, &[Object]) -> Result<Object, Error> + 'static,
        setter: impl Fn(&Object, &mut T, I, V) -> Result<(), Error> + 'static,
    ) -> Result<(), Error>
    where
        I: UnboxArguments + 'static,
        V: UnboxObject + 'static,
    {
        let model_id = self.context.model_id;
        let getter = self.index_getter(getter);
        let setter = Rc::new(
            move |host: &mut Host, instance: &Object, indexers: &[Object], value: &Object| {
                let indices = I::unbox_arguments(indexers, "indexer")?;
                let value = V::unbox_object(value)?;
                write(host, instance, model_id, |data| {
                    setter(instance, data, indices, value)
                })
            },
        );
        self.set_indexable_concept(dimensionality, getter, Some(setter))
    }

    fn index_getter(
        &self,
        getter: impl Fn(&Host, &Object, &T, &[Object]) -> Result<Object, Error> + 'static,
    ) -> Rc<IndexGetter> {
        let model_id = self.context.model_id;
        Rc::new(
            move |host: &mut Host, instance: &Object, indexers: &[Object]| {
                let host: &Host = host;
                read(host, instance, model_id, |value| {
                    getter(host, instance, value, indexers)
                })
            },
        )
    }

    fn set_indexable_concept(
        &self,
        dimensionality: u64,
        getter: Rc<IndexGetter>,
        setter: Option<Rc<IndexSetter>>,
    ) -> Result<(), Error> {
        if dimensionality == 0 {
            return Err(Error::new(
                E_INVALIDARG,
                "indexable concept dimensionality must be nonzero",
            ));
        }
        let concept = sys_provider::indexable_concept_object(Rc::new(TypedIndexableConcept {
            session: Rc::clone(&self.context.session),
            dimensionality,
            getter,
            setter,
        }));
        self.context.model.set_concept(&concept)
    }

    /// Adds a display-string conversion for each typed instance.
    ///
    /// The callback receives any metadata supplied by the display-string
    /// request. The returned string is intended for display, not parsing.
    pub fn add_display_string(
        &mut self,
        display_string: impl Fn(&Host, &Object, &T, Option<&Metadata>) -> Result<String, Error>
            + 'static,
    ) -> Result<(), Error> {
        self.add_display_bstr(move |host, instance, value, metadata| {
            let text = display_string(host, instance, value, metadata)?;
            Ok(dbgmodel_sys::bstr_from_str(&text)?)
        })
    }

    /// Adds a display callback that transfers a native UTF-16 string to the engine.
    pub fn add_display_bstr(
        &mut self,
        display_string: impl Fn(&Host, &Object, &T, Option<&Metadata>) -> Result<BSTR, Error> + 'static,
    ) -> Result<(), Error> {
        let model_id = self.context.model_id;
        let display_string = Rc::new(
            move |host: &mut Host, instance: &Object, metadata: Option<&Metadata>| {
                let host: &Host = host;
                read(host, instance, model_id, |value| {
                    display_string(host, instance, value, metadata)
                })
            },
        );
        let concept = sys_provider::string_displayable_concept_object(Rc::new(
            TypedStringDisplayableConcept {
                session: Rc::clone(&self.context.session),
                display_string,
            },
        ));
        self.context.model.set_concept(&concept)
    }

    /// Adds an equality comparison against arbitrary DbgModel objects.
    pub fn add_equatable(
        &mut self,
        are_equal: impl Fn(&Host, &Object, &T, &Object) -> Result<bool, Error> + 'static,
    ) -> Result<(), Error> {
        let model_id = self.context.model_id;
        let are_equal = Rc::new(move |host: &mut Host, instance: &Object, other: &Object| {
            let host: &Host = host;
            read(host, instance, model_id, |value| {
                are_equal(host, instance, value, other)
            })
        });
        let concept = sys_provider::equatable_concept_object(Rc::new(TypedEquatableConcept {
            session: Rc::clone(&self.context.session),
            are_equal,
        }));
        self.context.model.set_concept(&concept)
    }

    /// Adds an ordering comparison against arbitrary DbgModel objects.
    pub fn add_comparable(
        &mut self,
        compare: impl Fn(&Host, &Object, &T, &Object) -> Result<i32, Error> + 'static,
    ) -> Result<(), Error> {
        let model_id = self.context.model_id;
        let compare = Rc::new(move |host: &mut Host, instance: &Object, other: &Object| {
            let host: &Host = host;
            read(host, instance, model_id, |value| {
                compare(host, instance, value, other)
            })
        });
        let concept = sys_provider::comparable_concept_object(Rc::new(TypedComparableConcept {
            session: Rc::clone(&self.context.session),
            compare,
        }));
        self.context.model.set_concept(&concept)
    }

    /// Installs a constructor invoked by DbgModel's constructable concept.
    ///
    /// The model must have been created with [`named`](Self::named).
    pub fn set_constructor(
        &mut self,
        constructor: impl Fn(&mut Host, &[Object]) -> Result<T, Error> + 'static,
    ) -> Result<(), Error> {
        if self.name.is_none() {
            return Err(Error::new(
                E_FAIL,
                "DbgModel constructors require a named typed instance model",
            ));
        }
        let context = Rc::downgrade(&self.context);
        let constructor = Rc::new(move |host: &mut Host, arguments: &[Object]| {
            let context = context
                .upgrade()
                .ok_or_else(|| Error::new(E_FAIL, "typed instance model has been dropped"))?;
            let value = constructor(host, arguments)?;
            typed_instance_object(host, &context, Shared::new(value))
        });
        let concept =
            sys_provider::constructable_concept_object(Rc::new(TypedInstanceConstructor {
                session: Rc::clone(&self.context.session),
                constructor,
            }));
        self.context.model.set_concept(&concept)?;
        self.constructor_installed = true;
        Ok(())
    }

    /// Adds a deconstructor for instances created by this named model.
    ///
    /// A constructor must already be installed. The returned arguments should
    /// be accepted by that constructor to recreate an equivalent instance.
    pub fn add_deconstructor(
        &mut self,
        deconstructor: impl Fn(&Host, &Object, &T) -> Result<Vec<Object>, Error> + 'static,
    ) -> Result<(), Error> {
        let model_name = self.name.clone().ok_or_else(|| {
            Error::new(
                E_FAIL,
                "DbgModel deconstructors require a named typed instance model",
            )
        })?;
        if !self.constructor_installed {
            return Err(Error::new(
                E_FAIL,
                "DbgModel deconstructors require an installed constructor",
            ));
        }
        let model_id = self.context.model_id;
        let deconstructor = Rc::new(move |host: &mut Host, instance: &Object| {
            let host: &Host = host;
            read(host, instance, model_id, |value| {
                deconstructor(host, instance, value)
            })
        });
        let concept =
            sys_provider::deconstructable_concept_object(Rc::new(TypedInstanceDeconstructor {
                session: Rc::clone(&self.context.session),
                model_name,
                deconstructor,
            }));
        self.context.model.set_concept(&concept)
    }

    /// Invokes the model's DbgModel constructor concept with the supplied arguments.
    pub fn construct_instance(&self, host: &Host, arguments: &[Object]) -> Result<Object, Error> {
        self.context
            .model
            .with(host)
            .construct_instance(arguments)
            .map(crate::ObjectRef::detach)
    }

    /// Returns the model object inherited by each created instance.
    pub fn model_object(&self) -> &Object {
        &self.context.model
    }

    /// Unregisters the named model if it was created with [`named`](Self::named).
    ///
    /// Dropping the model also unregisters it.
    pub fn unregister(&self, host: &Host) -> Result<(), Error> {
        if let Some(name) = &self.name {
            self.registration
                .remove(|| host.unregister_named_model(name))?;
        }
        Ok(())
    }
}

impl<T: 'static> Drop for TypedInstanceModel<T> {
    fn drop(&mut self) {
        if let Err(error) = self.unregister(&Host::new(&self.context.session)) {
            eprintln!("failed to unregister typed instance model: {error}");
        }
    }
}

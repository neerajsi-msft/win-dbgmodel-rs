//! Queries objects created by an in-process DbgModel manager.
#![cfg(windows)]

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use dbgmodel_sys::concepts::{IndexableConcept, IterableConcept, IteratedItem};
use dbgmodel_sys::manager::DataModelManager;
use dbgmodel_sys::storage::DataModelContext;
use dbgmodel_sys::{manager, provider, Intrinsic, KeyStore, ModelObject, ModelResult};
use widestring::u16cstr;
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::System::Diagnostics::Debug::Extensions::Identical;
use windows_core::BSTR;

/// Returns its first argument, or fails without arguments.
struct FirstArgument;

impl provider::ModelMethod for FirstArgument {
    fn call(&self, _: &ModelObject, arguments: &[ModelObject]) -> ModelResult<ModelObject> {
        arguments
            .first()
            .cloned()
            .ok_or_else(|| windows_core::Error::from_hresult(E_NOTIMPL).into())
    }
}

struct Accessor;

impl provider::PropertyAccessor for Accessor {
    fn get_value(&self, _: &ModelObject) -> windows_core::Result<ModelObject> {
        Err(windows_core::Error::from_hresult(E_NOTIMPL))
    }

    fn set_value(&self, _: &ModelObject, _: &ModelObject) -> windows_core::Result<()> {
        Err(windows_core::Error::from_hresult(E_NOTIMPL))
    }
}

/// A one-dimensional view where element `i` is `i`.
struct Identity(DataModelManager);

impl provider::IndexableConcept for Identity {
    fn dimensionality(&self, _: &ModelObject) -> windows_core::Result<u64> {
        Ok(1)
    }

    fn get_at(
        &self,
        _: &ModelObject,
        indexers: &[ModelObject],
    ) -> ModelResult<(ModelObject, Option<KeyStore>)> {
        Ok((indexers[0].clone(), None))
    }

    fn set_at(
        &self,
        _: &ModelObject,
        _: &[ModelObject],
        _: &ModelObject,
    ) -> windows_core::Result<()> {
        Err(windows_core::Error::from_hresult(E_NOTIMPL))
    }
}

impl provider::IterableConcept for Identity {
    fn default_index_dimensionality(&self, _: &ModelObject) -> windows_core::Result<u64> {
        Ok(1)
    }

    fn get_iterator(
        &self,
        _: &ModelObject,
    ) -> windows_core::Result<dbgmodel_sys::concepts::ModelIterator> {
        Ok(provider::model_iterator_object(Rc::new(Counter(
            self.0.clone(),
            Cell::new(0),
        ))))
    }
}

/// Yields 0 and 1, each indexed by itself.
struct Counter(DataModelManager, Cell<u64>);

impl provider::ModelIterator for Counter {
    fn reset(&self) -> windows_core::Result<()> {
        self.1.set(0);
        Ok(())
    }

    fn next(&self, dimensions: usize) -> ModelResult<Option<IteratedItem>> {
        let index = self.1.get();
        if index == 2 {
            return Ok(None);
        }
        self.1.set(index + 1);
        let value = self.0.intrinsic_object(&Intrinsic::U64(index))?;
        Ok(Some(IteratedItem {
            indexers: vec![value.clone(); dimensions],
            value,
            metadata: None,
        }))
    }
}

fn intrinsic(manager: &DataModelManager, value: Intrinsic) -> ModelObject {
    manager.intrinsic_object(&value).unwrap()
}

#[test]
fn typed_intrinsic_getters_round_trip_manager_objects() {
    let (manager, debug_host) = manager::acquire_data_model().expect("acquire DbgModel");

    let number = intrinsic(&manager, Intrinsic::U64(0x1234));
    assert_eq!(number.intrinsic_as::<u64>().unwrap(), 0x1234);
    assert!(number.intrinsic_method().is_err());
    assert_eq!(
        String::try_from(number.intrinsic_string().unwrap()).unwrap(),
        "4660"
    );

    let text = intrinsic(&manager, Intrinsic::String(BSTR::from("hello")));
    assert_eq!(&*text.intrinsic_string().unwrap(), &*BSTR::from("hello"));
    assert!(text.intrinsic_property_accessor().is_err());
    let keyed = manager.synthetic_object(None).unwrap();
    let key = u16cstr!("number");
    keyed.set_key(key, &number, None).unwrap();
    assert_eq!(
        keyed.key(key).unwrap().intrinsic_as::<u64>().unwrap(),
        0x1234
    );
    assert!(keyed.key_with_metadata(key).unwrap().1.is_none());
    assert_eq!(
        keyed.key_value(key).unwrap().intrinsic_as::<u64>().unwrap(),
        0x1234
    );
    assert!(keyed.key_value_with_metadata(key).unwrap().1.is_none());
    let keys = keyed.key_values().unwrap();
    let first = keys.get_next().unwrap().expect("one key");
    assert_eq!(first.name, "number");
    assert_eq!(first.value.intrinsic_as::<u64>().unwrap(), 0x1234);
    assert!(keys.get_next().unwrap().is_none());
    let method = provider::method_object(Rc::new(FirstArgument));
    let direct = method
        .call(&keyed, &[number.clone(), text.clone()])
        .unwrap();
    assert_eq!(direct.intrinsic_as::<u64>().unwrap(), 0x1234);
    let method = manager.method_object(&method).unwrap();
    let method = method.intrinsic_method().expect("unbox method");
    let echoed = method
        .call(&keyed, &[number.clone(), text.clone()])
        .unwrap();
    assert_eq!(echoed.intrinsic_as::<u64>().unwrap(), 0x1234);
    assert!(method.call(&keyed, &[]).is_err());

    let accessor = provider::property_accessor_object(Rc::new(Accessor));
    let accessor = manager.property_accessor_object(&accessor).unwrap();
    accessor
        .intrinsic_property_accessor()
        .expect("unbox accessor");
    assert!(accessor.intrinsic_method().is_err());

    let context = debug_host.current_context().expect("current context");
    let context = manager.context_object(&context).unwrap();
    context.intrinsic_context().expect("unbox context");
    assert!(context.intrinsic_method().is_err());
}

#[test]
fn concepts_registered_from_rust_are_retrieved_and_called_through_dbgmodel() {
    let (manager, _) = manager::acquire_data_model().expect("acquire DbgModel");
    let object = manager.synthetic_object(None).unwrap();
    let implementation = Rc::new(Identity(manager.clone()));
    let indexable = provider::indexable_concept_object(Rc::clone(&implementation));
    let iterable = provider::iterable_concept_object(Rc::clone(&implementation));
    object.set_concept(&indexable, None).unwrap();
    object.set_concept(&iterable, None).unwrap();

    let indexable: IndexableConcept = object.concept().unwrap();
    assert_eq!(indexable.dimensionality(&object).unwrap(), 1);
    let seven = intrinsic(&manager, Intrinsic::U64(7));
    let element = indexable.get_at(&object, &[seven]).unwrap();
    assert_eq!(element.intrinsic_as::<u64>().unwrap(), 7);

    let (iterable, metadata) = object.concept_with_metadata::<IterableConcept>().unwrap();
    assert!(metadata.is_none());
    let iterator = iterable.iterator(&object).unwrap();
    for _ in 0..2 {
        for expected in 0..2u64 {
            let item = iterator.get_next(1).unwrap().expect("item");
            assert_eq!(item.value.intrinsic_as::<u64>().unwrap(), expected);
            assert_eq!(item.indexers[0].intrinsic_as::<u64>().unwrap(), expected);
        }
        assert!(iterator.get_next(1).unwrap().is_none());
        iterator.reset().unwrap();
    }
}

#[test]
fn data_model_context_recovers_its_value() {
    let (manager, _) = manager::acquire_data_model().expect("acquire DbgModel");
    let model = manager.synthetic_object(None).unwrap();
    let object = manager.synthetic_object(None).unwrap();
    let value: Rc<dyn Any> = Rc::new(42u32);
    object
        .set_context_for_data_model(&model, &DataModelContext::new(value))
        .unwrap();
    let stored = object.context_for_data_model(&model).unwrap();
    let value = stored.value().unwrap().expect("context value");
    assert_eq!(value.downcast_ref::<u32>(), Some(&42));
}

#[test]
fn type_signatures_compare_against_themselves() {
    let (_, debug_host) = manager::acquire_data_model().expect("acquire DbgModel");
    let signature = debug_host
        .create_type_signature(u16cstr!("std::vector<*>"), None)
        .unwrap();
    assert_eq!(signature.compare_against(&signature).unwrap(), Identical);
    signature.hash_code().unwrap();
}

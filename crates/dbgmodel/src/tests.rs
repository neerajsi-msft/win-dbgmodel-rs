use dbgmodel_sys::E_NOT_SET;
use windows::Win32::Foundation::E_FAIL;

use crate::{Error, Host, Intrinsic, Metadata, ObjectKind, TypedInstanceModel};

fn with_host(test: impl FnOnce(&Host<'_>)) {
    let (manager, debug_host) = dbgmodel_sys::manager::acquire_data_model().unwrap();
    Host::with_interfaces(manager, debug_host, |host| test(host));
}

#[test]
fn intrinsic_values_can_be_read_repeatedly() {
    with_host(|host| {
        let boxed = host.box_value(&Intrinsic::Empty).unwrap();
        assert_eq!(boxed.kind().unwrap(), ObjectKind::NoValue);
        assert_eq!(boxed.unbox::<Intrinsic>().unwrap(), Intrinsic::Empty);

        let text = host.box_value(&"hello").unwrap();
        assert_eq!(text.unbox::<String>().unwrap(), "hello");
        assert_eq!(text.intrinsic().unwrap(), Intrinsic::String("hello".into()));
        assert_eq!(text.unbox::<String>().unwrap(), "hello");
    });
}

#[test]
fn defining_a_key_is_distinct_from_assigning_it() {
    with_host(|host| {
        let object = host.synthetic_object().unwrap();
        let view = object.with(host);
        let initial = host.box_value(&1u64).unwrap();
        let replacement = host.box_value(&2u64).unwrap();
        assert!(view.set_key_value("Value", &initial).is_err());
        view.define_key("Value", &initial, None).unwrap();
        view.set_key_value("Value", &replacement).unwrap();
        assert_eq!(view.get_key("Value").unwrap().unbox::<u64>().unwrap(), 2);

        let metadata = Metadata::new(host, None).unwrap();
        metadata.set_key("Limit", &replacement, None).unwrap();
        view.define_key("Value", &initial, Some(&metadata)).unwrap();
        let (value, metadata) = view.get_key_with_metadata("Value").unwrap();
        assert_eq!(value.unbox::<u64>().unwrap(), 1);
        assert_eq!(
            metadata
                .unwrap()
                .get_key(host, "Limit")
                .unwrap()
                .unbox::<u64>()
                .unwrap(),
            2
        );
        assert!(view.try_get_key_value("Missing").unwrap().is_none());
    });
}

#[test]
fn optional_key_lookup_does_not_hide_unrelated_provider_errors() {
    with_host(|host| {
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_read_only_property("Unset", |_, _, _| {
                Err(Error::new(E_NOT_SET, "property unavailable"))
            })
            .unwrap();
        model
            .add_read_only_property("Failure", |_, _, _| Err(Error::failed("getter failed")))
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let view = instance.with(host);
        assert!(view.try_get_key_value("Unset").unwrap().is_none());
        match view.try_get_key_value("Failure") {
            Err(error) => assert_eq!(error.hresult(), E_FAIL),
            Ok(_) => panic!("expected a provider failure"),
        }
    });
}

#[test]
fn typed_instance_round_trips_through_indexing_and_construction() {
    with_host(|host| {
        let name = "Rust.DbgModel.TestCounter";
        let mut model = TypedInstanceModel::<u64>::named(host, name).unwrap();
        model
            .set_constructor(|_, arguments| arguments[0].unbox())
            .unwrap();
        model
            .add_deconstructor(|host, _, value| Ok(vec![host.box_value(value)?]))
            .unwrap();
        model
            .add_indexer(
                1,
                |host, _, value, _| host.box_value(value),
                |_, value, (_index,): (u64,), replacement| {
                    *value = replacement;
                    Ok(())
                },
            )
            .unwrap();

        let instance = model
            .construct_instance(host, &[host.box_value(&42u64).unwrap()])
            .unwrap();
        assert!(model.is_instance(&instance).unwrap());
        let view = instance.with(host);
        let index = host.box_value(&0u64).unwrap();
        // The setter callback takes its decoded index tuple.
        let indexes = [index];
        view.set_index(&indexes, &host.box_value(&43u64).unwrap())
            .unwrap();
        assert_eq!(view.index(&indexes).unwrap().unbox::<u64>().unwrap(), 43);

        let (model_name, arguments) = view.deconstruct().unwrap();
        assert_eq!(model_name, name);
        let rebuilt = model.construct_instance(host, &arguments).unwrap();
        let data = model.instance_data(&rebuilt).unwrap();
        assert_eq!(*data.try_borrow(host).unwrap(), 43);
        model.unregister(host).unwrap();
    });
}

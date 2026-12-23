use std::cell::Cell;
use std::rc::Rc;

use dbgmodel_sys::concepts::{IterableConcept, ModelIterator};
use dbgmodel_sys::E_NOT_SET;
use windows::Win32::Foundation::{E_ABORT, E_FAIL, E_ILLEGAL_METHOD_CALL, E_INVALIDARG};

use crate::{
    coroutine, w, BoxObject, Cursor, Error, Host, Intrinsic, Metadata, MetadataExt, Object,
    ObjectKind, PreferredFormat, ResultExt, Shared, TypedInstanceModel, BSTR,
};

fn with_host<R>(test: impl FnOnce(&mut Host) -> R) -> R {
    let (manager, debug_host) = dbgmodel_sys::manager::acquire_data_model().unwrap();
    Host::with_interfaces(manager, debug_host, test)
}

#[test]
fn session_access_tracks_the_innermost_callback() {
    let (object, mut values) = with_host(|host| {
        let mut model = TypedInstanceModel::<u64>::new(host).unwrap();
        model
            .add_read_only_property("Id", |host, _, id| host.box_value(*id))
            .unwrap();
        model.add_lazy_iterable(|_, _, id| Ok(0..*id)).unwrap();
        let instance = model.create_instance(host, 42).unwrap();
        let data = model.instance_data(&instance).unwrap();
        let object = instance.with(host).into_session();
        let mut values = object.iter().unwrap();
        let error = || object.get_key("Id").err().unwrap().hresult();
        with_host(|_| assert_eq!(error(), E_ILLEGAL_METHOD_CALL));
        assert_eq!(object.get_key("Id").unwrap().unbox::<u64>().unwrap(), 42);
        let mut guard = data.try_borrow_mut(host).unwrap();
        assert_eq!(error(), E_ILLEGAL_METHOD_CALL);
        *guard = 7;
        drop(guard);
        assert_eq!(object.get_key("Id").unwrap().unbox::<u64>().unwrap(), 7);
        assert_eq!(values.next().unwrap().unwrap().unbox::<u64>().unwrap(), 0);
        (object, values)
    });

    assert_eq!(
        object.get_key("Id").err().unwrap().hresult(),
        E_ILLEGAL_METHOD_CALL
    );
    assert_eq!(
        values.next().unwrap().err().unwrap().hresult(),
        E_ILLEGAL_METHOD_CALL
    );
    assert!(values.next().is_none());
}

#[test]
fn intrinsic_values_can_be_read_repeatedly() {
    with_host(|host| {
        let boxed = host.box_value(Intrinsic::Empty).unwrap();
        assert_eq!(boxed.kind().unwrap(), ObjectKind::NoValue);
        assert_eq!(boxed.unbox::<Intrinsic>().unwrap(), Intrinsic::Empty);

        let text = host.box_value("hello").unwrap();
        assert_eq!(text.unbox::<String>().unwrap(), "hello");
        assert_eq!(text.intrinsic().unwrap(), Intrinsic::String("hello".into()));
        assert_eq!(text.unbox::<String>().unwrap(), "hello");
    });
}

#[test]
fn string_values_preserve_nuls_and_native_utf16() {
    with_host(|host| {
        for text in ["", "ab\0cd", "a\u{e9}\u{1f680}"] {
            let value = host.box_value(text).unwrap();
            assert_eq!(value.unbox::<String>().unwrap(), text);
            assert_eq!(value.unbox::<BSTR>().unwrap(), text);
        }
        let units = [0x41, 0xd800, 0, 0x42];
        let native = BSTR::from_wide(&units);
        let value = host.box_value(&native).unwrap();
        assert_eq!(&*native, &units);
        drop(native);
        assert_eq!(value.unbox::<String>().unwrap_err().hresult(), E_INVALIDARG);
        let reflected = host.box_value(value.unbox::<BSTR>().unwrap()).unwrap();
        assert_eq!(&*reflected.unbox::<BSTR>().unwrap(), &units);
        let number = host.box_value(42u64).unwrap();
        assert_eq!(number.unbox::<BSTR>().unwrap_err().hresult(), E_INVALIDARG);
    });
}

#[test]
fn utf8_and_preencoded_keys_are_interchangeable() {
    with_host(|host| {
        let object = host.synthetic_object().unwrap();
        let view = object.with(host);
        let value = host.box_value(w!("text")).unwrap();
        view.define_key(w!("Value"), &value, None).unwrap();
        assert_eq!(
            view.get_key("Value").unwrap().unbox::<String>().unwrap(),
            "text"
        );
        assert_eq!(
            view.get_key(w!("Value"))
                .unwrap()
                .unbox::<String>()
                .unwrap(),
            "text"
        );
        for len in [63, 64, 128] {
            let key = "a".repeat(len);
            let wide = crate::U16CString::from_str(&key).unwrap();
            view.define_key(&key, &value, None).unwrap();
            assert_eq!(
                view.get_key(&wide).unwrap().unbox::<String>().unwrap(),
                "text"
            );
        }
        assert_eq!(
            view.define_key("Value\0extra", &value, None)
                .unwrap_err()
                .hresult(),
            E_INVALIDARG
        );
    });
}

#[test]
fn calls_borrow_the_original_argument_slots_at_any_arity() {
    with_host(|host| {
        let context = host.synthetic_object().unwrap();
        let arguments: Vec<_> = (0..9u64).map(|n| host.box_value(n).unwrap()).collect();
        let start = arguments.as_ptr();
        let function = host
            .function_object(move |host, args| {
                if !args.is_empty() && args.as_ptr() != start {
                    return Err(Error::failed("the argument buffer was copied"));
                }
                host.box_value(args.len() as u64)
            })
            .unwrap();

        for count in [0, 1, 8, 9] {
            let result = function
                .with(host)
                .call(&context, &arguments[..count])
                .unwrap();
            assert_eq!(result.unbox::<u64>().unwrap(), count as u64);
        }
    });
}

#[test]
fn defining_a_key_is_distinct_from_assigning_it() {
    with_host(|host| {
        let object = host.synthetic_object().unwrap();
        let view = object.with(host);
        let initial = host.box_value(1u64).unwrap();
        let replacement = host.box_value(2u64).unwrap();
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
fn optional_metadata_distinguishes_missing_preferences_from_explicit_values() {
    with_host(|host| {
        let store = Metadata::new(host, None).unwrap();
        let view = store.with(host);
        for metadata in [None, Some(view)] {
            assert_eq!(metadata.preferred_format().unwrap(), None);
            assert_eq!(metadata.try_get::<u64>("Limit").unwrap(), None);
        }
        assert!(view.get_key("Limit").is_err());

        store
            .set_key("Limit", &host.box_value(42u64).unwrap(), None)
            .unwrap();
        store
            .set_key("PreferShow", &host.box_value(false).unwrap(), None)
            .unwrap();
        store
            .set_key("PreferredFormat", &host.box_value(0u32).unwrap(), None)
            .unwrap();
        let inherited = Metadata::new(host, Some(&store)).unwrap();
        let options = Some(inherited.with(host));
        assert_eq!(options.try_get::<u64>("Limit").unwrap(), Some(42));
        assert_eq!(options.prefer_show().unwrap(), Some(false));
        assert_eq!(
            options.preferred_format().unwrap(),
            Some(PreferredFormat::None)
        );

        inherited
            .set_key("PreferredFormat", &host.box_value(1234u32).unwrap(), None)
            .unwrap();
        assert_eq!(
            options.preferred_format().unwrap(),
            Some(PreferredFormat::Other(1234))
        );
        assert_eq!(
            view.preferred_format().unwrap(),
            Some(PreferredFormat::None)
        );
    });
}

#[test]
fn optional_metadata_propagates_lookup_and_unboxing_errors() {
    with_host(|host| {
        let store = Metadata::new(host, None).unwrap();
        store
            .set_key("PreferredRadix", &host.box_value("invalid").unwrap(), None)
            .unwrap();
        let metadata = Some(store.with(host));
        assert!(metadata.preferred_radix().is_err());
        assert_eq!(
            metadata.try_get::<u32>("bad\0key").unwrap_err().hresult(),
            E_INVALIDARG
        );
    });
}

#[test]
fn display_metadata_reaches_the_provider_for_each_call() {
    with_host(|host| {
        let mut model = TypedInstanceModel::<u64>::new(host).unwrap();
        model
            .add_display_string(|host, _, value, metadata| {
                let Some(store) = metadata else {
                    return Ok(format!("no metadata: {value}"));
                };
                let Some(radix) = store.with(host).preferred_radix()? else {
                    return Ok(format!("no radix: {value}"));
                };
                match radix {
                    16 => Ok(format!("{value:#x}")),
                    10 => Ok(value.to_string()),
                    _ => Err(Error::failed("unexpected radix")),
                }
            })
            .unwrap();
        let instance = model.create_instance(host, 42).unwrap();
        let view = instance.with(host);
        let defaults = Metadata::new(host, None).unwrap();
        assert_eq!(
            view.to_display_string(Some(&defaults)).unwrap(),
            "no radix: 42"
        );
        defaults
            .set_key("PreferredRadix", &host.box_value(16u32).unwrap(), None)
            .unwrap();
        let options = Metadata::new(host, Some(&defaults)).unwrap();
        assert_eq!(view.to_display_string(Some(&options)).unwrap(), "0x2a");
        options
            .set_key("PreferredRadix", &host.box_value(10u32).unwrap(), None)
            .unwrap();
        assert_eq!(
            view.try_to_display_string(Some(&options))
                .unwrap()
                .as_deref(),
            Some("42")
        );
        assert_eq!(view.to_display_string(Some(&defaults)).unwrap(), "0x2a");
        assert_eq!(view.to_display_string(None).unwrap(), "no metadata: 42");
    });
}

#[test]
fn error_values_preserve_debugger_diagnostics_but_not_arbitrary_payloads() {
    with_host(|host| {
        let value = Ok(42u64).or_error_object(host).unwrap();
        assert_eq!(value.unbox::<u64>().unwrap(), 42);

        let error = Error::failed("detail unavailable").with_error_object(value);
        let detail = host.or_error_object::<u64>(Err(error)).unwrap();
        assert_eq!(detail.kind().unwrap(), ObjectKind::Error);

        let error = Error::failed("outer failure").with_error_object(detail);
        let preserved = Err::<u64, _>(error).or_error_object(host).unwrap();
        assert_eq!(
            preserved.with(host).to_display_string(None).unwrap(),
            "detail unavailable"
        );
    });
}

#[test]
fn error_values_propagate_interrupts_and_conversion_failures() {
    with_host(|host| {
        let interrupted = Error::aborted("stop").with_error_object(host.box_value(7u64).unwrap());
        let error = Err::<u64, _>(interrupted)
            .or_error_object(host)
            .err()
            .unwrap();
        assert_eq!(error.hresult(), E_ABORT);
        assert_eq!(error.error_object().unwrap().unbox::<u64>().unwrap(), 7);

        let invalid = Error::failed("embedded\0nul");
        let error = host.or_error_object::<u64>(Err(invalid)).err().unwrap();
        assert_eq!(error.hresult(), E_INVALIDARG);
    });
}

#[test]
fn property_failures_keep_diagnostics_even_for_optional_lookups() {
    with_host(|host| {
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_read_only_property("Unset", |_, _, _| {
                Err(Error::new(E_NOT_SET, "property unavailable"))
            })
            .unwrap();
        model
            .add_read_only_property("Failure", |host, _, _| {
                let detail = host.error_object(E_FAIL, "original diagnostic")?;
                Err(Error::failed("getter failed").with_error_object(detail))
            })
            .unwrap();
        model
            .add_read_only_property("Interrupted", |_, _, _| Err(Error::aborted("stop")))
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let view = instance.with(host);
        assert!(view.try_get_key_value("Missing").unwrap().is_none());
        for (name, code, message) in [
            ("Unset", E_NOT_SET, "property unavailable"),
            ("Failure", E_FAIL, "original diagnostic"),
        ] {
            for error in [
                view.get_key(name).err().unwrap(),
                view.get_key_with_metadata(name).err().unwrap(),
                view.try_get_key_value(name).err().unwrap(),
            ] {
                assert_eq!(error.hresult(), code);
                let detail = error.error_object().unwrap();
                assert_eq!(detail.kind().unwrap(), ObjectKind::Error);
                assert_eq!(detail.with(host).to_display_string(None).unwrap(), message);
            }
        }
        let interrupted = view.get_key("Interrupted").err().unwrap();
        assert!(interrupted.is_aborted());
        assert!(interrupted.error_object().is_none());
    });
}

#[test]
fn shared_instances_observe_mutations_and_reject_conflicting_borrows() {
    struct Counter(u64);

    with_host(|host| {
        let mut model = TypedInstanceModel::<Counter>::new(host).unwrap();
        model
            .add_property(
                "Count",
                |host, _, counter| host.box_value(counter.0),
                |_, counter, count| {
                    counter.0 = count;
                    Ok(())
                },
            )
            .unwrap();
        let counter = Shared::new(Counter(1));
        let first = model.create_shared_instance(host, counter.clone()).unwrap();
        let data = model.instance_data(&first).unwrap();
        let second = model
            .create_shared_instance(host, data.clone().into())
            .unwrap();
        let replacement = host.box_value(2u64).unwrap();
        first
            .with(host)
            .define_key("Local", &replacement, None)
            .unwrap();
        assert!(second
            .with(host)
            .try_get_key_value("Local")
            .unwrap()
            .is_none());

        let guard = data.try_borrow(host).unwrap();
        let set = || second.with(host).set_key_value("Count", &replacement);
        assert_eq!(set().unwrap_err().hresult(), E_ILLEGAL_METHOD_CALL);
        drop(guard);
        set().unwrap();
        drop(second);
        assert_eq!(counter.try_borrow(host).unwrap().0, 2);
        counter.try_borrow_mut(host).unwrap().0 = 3;
        let count = first.with(host).get_key("Count").unwrap();
        assert_eq!(count.unbox::<u64>().unwrap(), 3);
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
            .construct_instance(host, &[host.box_value(42u64).unwrap()])
            .unwrap();
        assert!(model.is_instance(&instance).unwrap());
        let view = instance.with(host);
        let index = host.box_value(0u64).unwrap();
        // The setter callback takes its decoded index tuple.
        let indexes = [index];
        view.set_index(&indexes, &host.box_value(43u64).unwrap())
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

fn raw_iterator(instance: &Object) -> ModelIterator {
    instance
        .as_sys()
        .concept::<IterableConcept>()
        .unwrap()
        .iterator(instance.as_sys())
        .unwrap()
}

#[test]
fn walking_objects_reads_nested_properties_one_at_a_time() {
    with_host(|host| {
        let reads = Rc::new(Cell::new(0));
        let counter = Rc::clone(&reads);
        let mut row = TypedInstanceModel::<Option<u64>>::new(host).unwrap();
        row.add_read_only_property("Detail", move |host, _, id| {
            counter.set(counter.get() + 1);
            let id = id.ok_or_else(|| Error::failed("detail unavailable"))?;
            let detail = host.synthetic_object()?;
            detail
                .with(host)
                .define_key("Id", &host.box_value(id)?, None)?;
            Ok(detail)
        })
        .unwrap();

        let mut collection = TypedInstanceModel::<Vec<Object>>::new(host).unwrap();
        collection
            .add_iterable(|_, _, rows| Ok(rows.clone()))
            .unwrap();
        let rows = [Some(11), None, Some(33)]
            .into_iter()
            .map(|id| row.create_instance(host, id).unwrap())
            .collect();
        let instance = collection.create_instance(host, rows).unwrap();
        let mut ids = instance.with(host).iter().unwrap().map(|item| {
            item?
                .value()
                .get_key("Detail")?
                .get_key("Id")?
                .unbox::<u64>()
        });
        assert_eq!(reads.get(), 0);
        assert_eq!(ids.next().unwrap().unwrap(), 11);
        assert_eq!(reads.get(), 1);
        // A failed property read is not a failure of the source iterator.
        assert_eq!(ids.next().unwrap().unwrap_err().hresult(), E_FAIL);
        assert_eq!(ids.next().unwrap().unwrap(), 33);
        assert!(ids.next().is_none());
        assert_eq!(reads.get(), 3);
    });
}

#[test]
fn cursor_resumes_after_a_borrowed_iterator_and_keeps_source_errors() {
    with_host(|host| {
        let mut source = TypedInstanceModel::<()>::new(host).unwrap();
        source
            .add_lazy_iterable(|host, _, _| {
                let error = Error::failed("read failed").with_error_object(host.box_value(99u64)?);
                Ok([Ok(11u64), Ok(22), Err(error)].into_iter())
            })
            .unwrap();
        let instance = source.create_instance(host, ()).unwrap();
        let mut cursor = instance.cursor(host).unwrap();
        let first = cursor.with_host(host).next().unwrap().unwrap();
        let second = cursor.advance(host).unwrap().unwrap();
        assert_eq!(first.unbox::<u64>().unwrap(), 11);
        assert_eq!(second.unbox::<u64>().unwrap(), 22);
        let error = cursor.with_host(host).next().unwrap().err().unwrap();
        assert_eq!(error.error_object().unwrap().unbox::<u64>().unwrap(), 99);
        assert!(cursor.advance(host).unwrap().is_none());
    });
}

#[test]
fn coroutine_resumes_nested_iterators_across_callbacks_and_resets() {
    let iterator = with_host(|host| {
        let mut groups = TypedInstanceModel::<Vec<Object>>::new(host).unwrap();
        groups
            .add_iterable(|_, _, items| Ok(items.clone()))
            .unwrap();
        let rows = [vec![1u64, 2], vec![], vec![3]]
            .into_iter()
            .map(|row| {
                let items = row
                    .into_iter()
                    .map(|n| host.box_value(n).unwrap())
                    .collect();
                groups.create_instance(host, items).unwrap()
            })
            .collect();
        let source = groups.create_instance(host, rows).unwrap();
        let mut flat = TypedInstanceModel::<Object>::new(host).unwrap();
        flat.add_lazy_iterable(|host, _, source| {
            let groups = source.with(host).into_session();
            Ok(coroutine(move |mut co| async move {
                for group in groups.iter()? {
                    for value in group?.iter()? {
                        co.yield_value(value?).await;
                    }
                }
                Ok(())
            }))
        })
        .unwrap();
        raw_iterator(&flat.create_instance(host, source).unwrap())
    });

    let next = || {
        iterator
            .get_next(0)
            .unwrap()
            .map(|item| item.value.intrinsic_as::<u64>().unwrap())
    };
    assert_eq!(next(), Some(1));
    iterator.reset().unwrap();
    assert_eq!(
        [next(), next(), next(), next()],
        [Some(1), Some(2), Some(3), None]
    );
    assert_eq!(next(), None);
}

#[test]
fn repolling_a_yield_cannot_run_past_the_current_item() {
    use std::future::{poll_fn, Future};
    use std::task::Poll;

    with_host(|host| {
        let mut cursor = coroutine(|mut co| async move {
            let mut first = std::pin::pin!(co.yield_value(1u64));
            poll_fn(|cx| match first.as_mut().poll(cx) {
                Poll::Pending => first.as_mut().poll(cx),
                ready => ready,
            })
            .await;
            Ok(())
        });
        assert_eq!(cursor.advance(host).unwrap(), Some(1));
        assert_eq!(cursor.advance(host).unwrap(), None);
    });
}

#[test]
fn coroutine_reports_errors_once_and_rejects_unrelated_suspension() {
    with_host(|host| {
        let mut cursor = coroutine(|mut co| async move {
            co.yield_value(1u64).await;
            Err(Error::new(E_INVALIDARG, "invalid frame"))
        });
        assert_eq!(cursor.advance(host).unwrap(), Some(1));
        assert_eq!(cursor.advance(host).unwrap_err().hresult(), E_INVALIDARG);
        assert_eq!(cursor.advance(host).unwrap(), None);

        let mut invalid = coroutine(|mut co| async move {
            std::future::pending::<()>().await;
            co.yield_value(1u64).await;
            Ok(())
        });
        assert_eq!(
            invalid.advance(host).unwrap_err().hresult(),
            E_ILLEGAL_METHOD_CALL
        );
        assert_eq!(invalid.advance(host).unwrap(), None);
    });
}

#[test]
fn interrupt_drops_a_suspended_coroutine_without_resuming_it() {
    with_host(|host| {
        interrupt_on_poll(host, 2);
        let state = Rc::new(Cell::new(0));
        let counter = Rc::clone(&state);
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_lazy_iterable(move |_, _, _| {
                let counter = Rc::clone(&counter);
                Ok(coroutine(move |mut co| async move {
                    counter.set(1);
                    co.yield_value(1u64).await;
                    counter.set(2);
                    Ok(())
                }))
            })
            .unwrap();
        let iterator = raw_iterator(&model.create_instance(host, ()).unwrap());
        let initial = Rc::strong_count(&state);
        assert_eq!(state.get(), 0);
        assert!(iterator.get_next(0).unwrap().is_some());
        assert_eq!(state.get(), 1);
        assert_eq!(iterator.get_next(0).unwrap_err().code(), E_ABORT);
        assert_eq!(state.get(), 1);
        assert_eq!(Rc::strong_count(&state), initial - 1);
        assert!(iterator.get_next(0).unwrap().is_none());
    });
}

#[test]
fn lazy_projection_pulls_one_object_per_step_and_restarts_on_reset() {
    with_host(|host| {
        let reads = Rc::new(Cell::new(0));
        let counter = Rc::clone(&reads);
        let mut rows = TypedInstanceModel::<()>::new(host).unwrap();
        rows.add_lazy_iterable(move |_, _, _| {
            let counter = Rc::clone(&counter);
            Ok((1..=3u64).map_with_host(move |host, id| {
                counter.set(counter.get() + 1);
                let row = host.synthetic_object()?;
                row.with(host)
                    .define_key("Id", &host.box_value(id)?, None)?;
                Ok(row)
            }))
        })
        .unwrap();
        let source = rows.create_instance(host, ()).unwrap();
        let mut projection = TypedInstanceModel::<Object>::new(host).unwrap();
        projection
            .add_lazy_iterable(|host, _, source| {
                Ok(source.cursor(host)?.map_with_host(|host, row| {
                    let id = row.with(host).get_key("Id")?.unbox::<u64>()?;
                    if id == 2 {
                        return Err(Error::new(E_INVALIDARG, "invalid row"));
                    }
                    Ok(id)
                }))
            })
            .unwrap();
        let instance = projection.create_instance(host, source).unwrap();
        let iterator = raw_iterator(&instance);
        let next = || iterator.get_next(0);
        assert_eq!(reads.get(), 0);
        assert_eq!(
            next()
                .unwrap()
                .unwrap()
                .value
                .intrinsic_as::<u64>()
                .unwrap(),
            1
        );
        assert_eq!(reads.get(), 1);
        assert_eq!(next().unwrap_err().code(), E_INVALIDARG);
        assert!(next().unwrap().is_none());
        assert_eq!(reads.get(), 2);
        iterator.reset().unwrap();
        assert_eq!(reads.get(), 2);
        assert_eq!(
            next()
                .unwrap()
                .unwrap()
                .value
                .intrinsic_as::<u64>()
                .unwrap(),
            1
        );
        assert_eq!(reads.get(), 3);
    });
}

#[test]
fn enumerating_keys_reads_fields_on_object_values() {
    with_host(|host| {
        let parent = host.synthetic_object().unwrap();
        let view = parent.with(host);
        for (name, id) in [("Left", 11u64), ("Right", 22)] {
            let child = host.synthetic_object().unwrap();
            child
                .with(host)
                .define_key("Id", &host.box_value(id).unwrap(), None)
                .unwrap();
            view.define_key(name, &child, None).unwrap();
        }

        let mut fields = Vec::new();
        for key in view.enumerate_key_values().unwrap() {
            let key = key.unwrap();
            let id = key.value().get_key("Id").unwrap().unbox::<u64>().unwrap();
            fields.push((key.name().to_owned(), id));
        }
        fields.sort_unstable();
        assert_eq!(fields, [("Left".to_owned(), 11), ("Right".to_owned(), 22)]);
    });
}

#[test]
fn snapshot_iteration_replays_original_values_on_reset() {
    with_host(|host| {
        let mut model = TypedInstanceModel::<u64>::new(host).unwrap();
        model
            .add_iterable(|host, _, value| Ok(vec![host.box_value(value)?]))
            .unwrap();
        let instance = model.create_instance(host, 1).unwrap();
        let iterator = raw_iterator(&instance);
        let data = model.instance_data(&instance).unwrap();
        *data.try_borrow_mut(host).unwrap() = 2;
        for _ in 0..2 {
            let item = iterator.get_next(0).unwrap().unwrap();
            assert_eq!(Object::from_sys(item.value).unbox::<u64>().unwrap(), 1);
            iterator.reset().unwrap();
        }
    });
}

#[test]
fn lazy_iteration_advances_on_demand_and_reset_reads_current_data() {
    with_host(|host| {
        let advances = Rc::new(Cell::new(0));
        let mut model = TypedInstanceModel::<u64>::new(host).unwrap();
        let counter = Rc::clone(&advances);
        model
            .add_lazy_iterable(move |_, _, start| {
                let counter = Rc::clone(&counter);
                Ok((*start..10).map(move |value| {
                    counter.set(counter.get() + 1);
                    Ok(value)
                }))
            })
            .unwrap();

        let instance = model.create_instance(host, 1).unwrap();
        let data = model.instance_data(&instance).unwrap();
        let iterator = raw_iterator(&instance);
        let next = || {
            let item = iterator.get_next(0).unwrap().unwrap();
            Object::from_sys(item.value).unbox::<u64>().unwrap()
        };
        assert_eq!(iterator.get_next(1).unwrap_err().code(), E_INVALIDARG);
        assert_eq!(advances.get(), 0);
        assert_eq!(next(), 1);
        assert_eq!(advances.get(), 1);
        assert_eq!(next(), 2);
        iterator.reset().unwrap();
        assert_eq!(advances.get(), 2);
        assert_eq!(next(), 1);

        *data.try_borrow_mut(host).unwrap() = 9;
        drop(instance);
        drop(model);
        assert_eq!(next(), 2);
        iterator.reset().unwrap();
        assert_eq!(next(), 9);
        assert!(iterator.get_next(0).unwrap().is_none());
        assert_eq!(advances.get(), 5);
    });
}

#[test]
fn lazy_iteration_reports_traversal_errors_with_their_object() {
    with_host(|host| {
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_lazy_iterable(|host, _, _| {
                let detail = host.box_value("item failed")?;
                let error = Error::new(E_INVALIDARG, "item failed").with_error_object(detail);
                Ok([Ok(0u64), Err(error), Ok(2)].into_iter())
            })
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let mut iter = instance.with(host).iter().unwrap();
        let first = iter.next().unwrap().unwrap();
        assert_eq!(first.value().unbox::<u64>().unwrap(), 0);
        let error = iter.next().unwrap().err().unwrap();
        assert_eq!(error.hresult(), E_INVALIDARG);
        assert_eq!(
            error.error_object().unwrap().unbox::<String>().unwrap(),
            "item failed"
        );
        assert!(iter.next().is_none());
    });
}

#[test]
fn lazy_iteration_does_not_mistake_a_bounds_error_for_exhaustion() {
    with_host(|host| {
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_lazy_iterable(|_, _, _| {
                let error = Error::out_of_bounds("invalid source index");
                Ok(std::iter::once(Err::<u64, _>(error)))
            })
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let iterator = raw_iterator(&instance);
        let error = iterator.get_next(0).unwrap_err();
        assert_eq!(error.code(), E_FAIL);
        assert!(error.object.is_some());
        assert!(iterator.get_next(0).unwrap().is_none());
    });
}

#[test]
fn lazy_projection_rejects_reentrant_advancement() {
    with_host(|host| {
        let slot = Rc::new(Cell::new(None::<ModelIterator>));
        let target = Rc::clone(&slot);
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_lazy_iterable(move |_, _, _| {
                let target = Rc::clone(&target);
                Ok((1..=2u64).map_with_host(move |_, value| {
                    if let Some(iterator) = target.take() {
                        iterator.get_next(0).map_err(|error| {
                            Error::from_model("nested advancement failed", error)
                        })?;
                    }
                    Ok(value)
                }))
            })
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let iterator = raw_iterator(&instance);
        slot.set(Some(iterator.clone()));
        assert_eq!(
            iterator.get_next(0).unwrap_err().code(),
            E_ILLEGAL_METHOD_CALL
        );
        assert!(iterator.get_next(0).unwrap().is_none());
        iterator.reset().unwrap();
        assert!(iterator.get_next(0).unwrap().is_some());
    });
}

#[test]
fn lazy_boxing_rejects_reentrant_reset_and_can_restart_after_failure() {
    struct Reenter(Rc<Cell<Option<ModelIterator>>>);
    impl BoxObject for Reenter {
        fn box_object(self, host: &Host) -> Result<Object, Error> {
            if let Some(iterator) = self.0.take() {
                iterator.reset()?;
            }
            host.box_value(42u64)
        }
    }

    with_host(|host| {
        let slot = Rc::new(Cell::new(None));
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        let target = Rc::clone(&slot);
        model
            .add_lazy_iterable(move |_, _, _| Ok(std::iter::once(Reenter(Rc::clone(&target)))))
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let iterator = raw_iterator(&instance);
        slot.set(Some(iterator.clone()));
        assert_eq!(
            iterator.get_next(0).unwrap_err().code(),
            E_ILLEGAL_METHOD_CALL
        );
        assert!(iterator.get_next(0).unwrap().is_none());
        iterator.reset().unwrap();
        assert!(iterator.get_next(0).unwrap().is_some());
    });
}

fn interrupt_on_poll(host: &mut Host, interrupt_at: usize) -> Rc<Cell<usize>> {
    let polls = Rc::new(Cell::new(0));
    let counter = Rc::clone(&polls);
    host.set_interrupt_poll(move || {
        counter.set(counter.get() + 1);
        counter.get() == interrupt_at
    });
    polls
}

#[test]
fn debugger_cursor_polls_once_per_active_step_not_per_projection() {
    with_host(|host| {
        let polls = interrupt_on_poll(host, 2);
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_iterable(|host, _, _| Ok(vec![host.box_value(1u64)?, host.box_value(2u64)?]))
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let mut cursor = instance
            .cursor(host)
            .unwrap()
            .map_with_host(|_, item| item.unbox::<u64>())
            .map_with_host(|_, value| Ok(value + 1));
        assert_eq!(polls.get(), 0);
        assert_eq!(cursor.advance(host).unwrap(), Some(2));
        assert_eq!(cursor.advance(host).unwrap_err().hresult(), E_ABORT);
        assert!(cursor.advance(host).unwrap().is_none());
        assert_eq!(polls.get(), 2);
    });
}

#[test]
fn lazy_provider_interrupt_precedes_advancement_and_reset_restarts() {
    with_host(|host| {
        let polls = interrupt_on_poll(host, 1);
        let advances = Rc::new(Cell::new(0));
        let counter = Rc::clone(&advances);
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_lazy_iterable(move |_, _, _| {
                let counter = Rc::clone(&counter);
                Ok(std::iter::once(42u64).map_with_host(move |_, value| {
                    counter.set(counter.get() + 1);
                    Ok(value)
                }))
            })
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let iterator = raw_iterator(&instance);
        assert_eq!(iterator.get_next(1).unwrap_err().code(), E_INVALIDARG);
        let error = iterator.get_next(0).unwrap_err();
        assert_eq!(error.code(), E_ABORT);
        assert!(error.object.is_none());
        assert!(iterator.get_next(0).unwrap().is_none());
        assert_eq!(advances.get(), 0);
        assert_eq!(polls.get(), 1);
        iterator.reset().unwrap();
        assert!(iterator.get_next(0).unwrap().is_some());
        assert!(iterator.get_next(0).unwrap().is_none());
        assert!(iterator.get_next(0).unwrap().is_none());
        assert_eq!(advances.get(), 1);
        assert_eq!(polls.get(), 3);
    });
}

#[test]
fn mapped_cursor_stops_on_source_or_projection_abort_only() {
    with_host(|host| {
        let mut source = [Err(Error::aborted("source")), Ok(2u64)]
            .into_iter()
            .map_with_host(|_, value| Ok(value));
        assert!(source.advance(host).unwrap_err().is_aborted());
        assert!(source.advance(host).unwrap().is_none());

        let mut projection = (0..3u64).map_with_host(|_, value| match value {
            0 => Err(Error::failed("recoverable")),
            1 => Err(Error::aborted("projection")),
            _ => Ok(value),
        });
        assert_eq!(projection.advance(host).unwrap_err().hresult(), E_FAIL);
        assert!(projection.advance(host).unwrap_err().is_aborted());
        assert!(projection.advance(host).unwrap().is_none());
    });
}

#[test]
fn debugger_iterator_preserves_underlying_provider_abort_once() {
    with_host(|host| {
        let polls = interrupt_on_poll(host, 3);
        let mut model = TypedInstanceModel::<()>::new(host).unwrap();
        model
            .add_lazy_iterable(|_, _, _| {
                Ok([Err(Error::aborted("underlying")), Ok(1u64)].into_iter())
            })
            .unwrap();
        let instance = model.create_instance(host, ()).unwrap();
        let mut iter = instance.with(host).iter().unwrap();
        let error = iter.next().unwrap().err().unwrap();
        assert!(error.is_aborted());
        assert!(error.error_object().is_none());
        assert!(iter.next().is_none());
        // One poll each at the debugger cursor and lazy provider boundaries.
        assert_eq!(polls.get(), 2);
    });
}

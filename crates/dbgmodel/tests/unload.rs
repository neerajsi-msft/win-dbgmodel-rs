#![cfg(windows)]

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use dbgmodel::w;
use dbgmodel_sys::concepts::{ConstructableConcept, IterableConcept, ModelIterator};
use dbgmodel_sys::manager::{acquire_data_model, DataModelManager};
use dbgmodel_sys::{Intrinsic, ModelObject};
use windows::Win32::Foundation::{E_FAIL, S_FALSE, S_OK};

static DROPS: AtomicUsize = AtomicUsize::new(0);

#[derive(Default, dbgmodel::Extension)]
#[dbgmodel(models(members))]
struct State(Cell<u64>);

impl Drop for State {
    fn drop(&mut self) {
        DROPS.fetch_add(1, Ordering::Relaxed);
    }
}

#[dbgmodel::models]
mod members {
    use super::State;

    #[derive(dbgmodel::DbgModel)]
    struct Row;

    #[dbgmodel::instance_model(name = "Rust.DbgModel.UnloadTest")]
    impl Row {
        #[dbgmodel::constructor]
        fn new() -> Self {
            Self
        }

        #[dbgmodel::iterable]
        fn values(&self) -> [u64; 2] {
            [11, 22]
        }
    }

    #[dbgmodel::extend("Rust.DbgModel.UnloadTest")]
    impl State {
        #[dbgmodel::method]
        fn read(&self) -> u64 {
            self.0.get()
        }

        #[dbgmodel::property(setter = set_value)]
        fn value(&self) -> u64 {
            self.0.get()
        }

        fn set_value(&self, value: u64) {
            self.0.set(value);
        }
    }
}

unsafe extern "system" {
    fn DebugExtensionInitialize(version: *mut u32, flags: *mut u32) -> windows_core::HRESULT;
    fn DebugExtensionUninitialize();
    safe fn DebugExtensionCanUnload() -> windows_core::HRESULT;
}

fn across_unload<T>(
    retain: impl FnOnce(&DataModelManager, &ModelObject) -> T,
    check: impl FnOnce(&T),
) {
    // The exports and live provider count are shared by this test binary.
    static LIFECYCLE: Mutex<()> = Mutex::new(());
    let _lock = LIFECYCLE.lock().unwrap();
    let drops = DROPS.load(Ordering::Relaxed);
    let (mut version, mut flags) = (0, 0);
    // SAFETY: emulate DbgEng with writable output slots and a single load
    // and teardown on the same thread.
    assert_eq!(
        unsafe { DebugExtensionInitialize(&mut version, &mut flags) },
        S_OK
    );
    let retained = {
        let (manager, _) = acquire_data_model().unwrap();
        let model = manager
            .acquire_named_model(w!("Rust.DbgModel.UnloadTest"))
            .unwrap();
        retain(&manager, &model)
    };
    // SAFETY: initialization succeeded and no callback is running.
    unsafe { DebugExtensionUninitialize() };
    assert_eq!(DROPS.load(Ordering::Relaxed), drops + 1);
    assert_eq!(DebugExtensionCanUnload(), S_FALSE);
    check(&retained);
    assert_eq!(DebugExtensionCanUnload(), S_FALSE);
    drop(retained);
    assert_eq!(DebugExtensionCanUnload(), S_OK);
}

#[test]
fn retained_method_rejects_calls_after_state_drops() {
    across_unload(
        |manager, model| {
            let method = model.key(w!("Read")).unwrap().intrinsic_method().unwrap();
            // Use the same receiver on both calls without retaining the model.
            let context = manager.synthetic_object(None).unwrap();
            let result = method.call(&context, &[]).unwrap();
            assert_eq!(result.intrinsic_as::<u64>().unwrap(), 0);
            (method, context)
        },
        |(method, context)| {
            let error = method.call(context, &[]).unwrap_err();
            assert_eq!(error.code(), E_FAIL);
            assert!(error.object.is_some());
        },
    );
}

#[test]
fn retained_accessor_rejects_reads_and_writes_after_state_drops() {
    let key = w!("Value");
    across_unload(
        |manager, model| {
            let accessor = model
                .key(key)
                .unwrap()
                .intrinsic_property_accessor()
                .unwrap();
            let context = manager.synthetic_object(None).unwrap();
            let value = manager.intrinsic_object(Intrinsic::U64(42)).unwrap();
            accessor.set_value(key, &context, &value).unwrap();
            let result = accessor.get_value(key, &context).unwrap();
            assert_eq!(result.intrinsic_as::<u64>().unwrap(), 42);
            (accessor, context, value)
        },
        |(accessor, context, value)| {
            let read = accessor.get_value(key, context).unwrap_err();
            let write = accessor.set_value(key, context, value).unwrap_err();
            assert_eq!(read.code(), E_FAIL);
            assert!(read.object.is_some());
            assert_eq!(write.code(), E_FAIL);
        },
    );
}

#[test]
fn retained_snapshot_iterator_survives_detach_without_its_instance() {
    let next = |iterator: &ModelIterator| {
        iterator
            .get_next(0)
            .unwrap()
            .map(|item| item.value.intrinsic_as::<u64>().unwrap())
    };
    across_unload(
        |_, model| {
            let instance = model
                .concept::<ConstructableConcept>()
                .unwrap()
                .create_instance(&[])
                .unwrap();
            let iterator = instance
                .concept::<IterableConcept>()
                .unwrap()
                .iterator(&instance)
                .unwrap();
            assert_eq!(next(&iterator), Some(11));
            iterator
        },
        |iterator| {
            assert_eq!(next(iterator), Some(22));
            assert_eq!(next(iterator), None);
            iterator.reset().unwrap();
            assert_eq!(next(iterator), Some(11));
        },
    );
}

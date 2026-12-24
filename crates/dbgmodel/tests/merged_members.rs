#![cfg(windows)]

use dbgmodel::w;
use dbgmodel_sys::concepts::{ConstructableConcept, StringDisplayableConcept};
use dbgmodel_sys::manager::acquire_data_model;
use windows::Win32::Foundation::S_OK;

#[derive(Default, dbgmodel::Extension)]
#[dbgmodel(models(points))]
struct State;

#[dbgmodel::models]
mod points {
    #[derive(dbgmodel::DbgModel)]
    #[dbgmodel(name = "Rust.DbgModel.MergedTest", display)]
    struct Point {
        #[dbgmodel_property]
        x: u64,
    }

    impl std::fmt::Display for Point {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "Point({})", self.x)
        }
    }

    impl Point {
        #[dbgmodel::constructor]
        fn new() -> Self {
            Self { x: 3 }
        }
    }

    impl Point {
        #[dbgmodel::property]
        fn doubled(&self) -> u64 {
            self.x * 2
        }
    }

    // A disabled block's members, including a second display, are excluded.
    #[cfg(any())]
    impl Point {
        #[dbgmodel::display]
        fn display(&self) -> &str {
            "excluded"
        }

        #[dbgmodel::property]
        fn excluded(&self) -> u64 {
            0
        }
    }
}

unsafe extern "system" {
    fn DebugExtensionInitialize(version: *mut u32, flags: *mut u32) -> windows_core::HRESULT;
    fn DebugExtensionUninitialize();
}

#[test]
fn members_from_every_enabled_impl_block_join_the_struct_model() {
    let (mut version, mut flags) = (0, 0);
    // SAFETY: emulate DbgEng with writable output slots on one thread.
    assert_eq!(
        unsafe { DebugExtensionInitialize(&mut version, &mut flags) },
        S_OK
    );
    {
        let (manager, _) = acquire_data_model().unwrap();
        let model = manager
            .acquire_named_model(w!("Rust.DbgModel.MergedTest"))
            .unwrap();
        let instance = model
            .concept::<ConstructableConcept>()
            .unwrap()
            .create_instance(&[])
            .unwrap();
        let value = |key| {
            instance
                .key_value(key)
                .unwrap()
                .intrinsic_as::<u64>()
                .unwrap()
        };
        assert_eq!(value(w!("X")), 3);
        assert_eq!(value(w!("Doubled")), 6);
        assert!(instance.key_value(w!("Excluded")).is_err());
        let display = instance
            .concept::<StringDisplayableConcept>()
            .unwrap()
            .to_display_string(&instance, None)
            .unwrap();
        assert_eq!(display.to_string(), "Point(3)");
    }
    // SAFETY: initialization succeeded and no callback is running.
    unsafe { DebugExtensionUninitialize() };
}

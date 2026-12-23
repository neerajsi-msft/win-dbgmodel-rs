#![cfg(windows)]

use std::sync::atomic::{AtomicUsize, Ordering};

static DROPS: AtomicUsize = AtomicUsize::new(0);

#[derive(Default, dbgmodel::Extension)]
#[dbgmodel(models(first, failing))]
struct State;

impl Drop for State {
    fn drop(&mut self) {
        DROPS.fetch_add(1, Ordering::Relaxed);
    }
}

#[dbgmodel::models]
mod first {
    #[derive(dbgmodel::DbgModel)]
    pub(super) struct Row;

    #[dbgmodel::instance_model]
    impl Row {
        #[dbgmodel::property]
        fn value(&self) -> u64 {
            1
        }
    }

    #[cfg(any())]
    #[dbgmodel::extend("Disabled")]
    impl Missing {
        #[dbgmodel::property]
        fn disabled(&self) {}
    }
}

#[dbgmodel::models]
mod failing {
    #[derive(dbgmodel::DbgModel)]
    struct Invalid;

    #[dbgmodel::instance_model(name = "")]
    impl Invalid {
        #[dbgmodel::property]
        fn unused(&self) {}
    }
}

unsafe extern "system" {
    fn DebugExtensionInitialize(version: *mut u32, flags: *mut u32) -> windows_core::HRESULT;
    fn DebugExtensionCanUnload() -> windows_core::HRESULT;
}

#[test]
fn late_registration_failure_rolls_back_and_allows_another_load() {
    for attempt in 1..=2 {
        let (mut version, mut flags) = (0, 0);
        // SAFETY: simulate the engine's load sequence with valid out slots
        // on the same thread, using the exports generated in this binary.
        let result = unsafe { DebugExtensionInitialize(&mut version, &mut flags) };
        assert_eq!(result, windows::Win32::Foundation::E_INVALIDARG);
        assert!(first::Row::registered_model().is_err());
        assert_eq!(DROPS.load(Ordering::Relaxed), attempt);
        // SAFETY: the initialization attempt has returned.
        assert_eq!(
            unsafe { DebugExtensionCanUnload() },
            windows::Win32::Foundation::S_OK
        );
    }
}

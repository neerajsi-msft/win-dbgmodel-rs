use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::RPC_E_WRONG_THREAD;

static NEXT_THREAD: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static THREAD: u64 = NEXT_THREAD.fetch_add(1, Ordering::Relaxed);
}

fn current_thread() -> Option<u64> {
    THREAD.try_with(|thread| *thread).ok()
}

/// A value that is only used on the thread that created it.
///
/// DbgModel may call or release a COM object from any thread, but provider
/// state such as `Rc` is not thread safe. Calls from another thread fail with
/// `RPC_E_WRONG_THREAD`, and a final release on another thread leaks the value
/// instead of dropping it there. The guard keeps the module loaded for as long
/// as the COM object can call back into it.
pub(crate) struct ThreadBound<T> {
    owner: Option<u64>,
    value: Option<T>,
    _provider_object: crate::ProviderObjectGuard,
}

impl<T> ThreadBound<T> {
    pub(crate) fn new(value: T) -> Self {
        Self {
            owner: current_thread(),
            value: Some(value),
            _provider_object: crate::ProviderObjectGuard::new(),
        }
    }

    pub(crate) fn get(&self) -> windows_core::Result<&T> {
        match &self.value {
            Some(value) if self.owner.is_some() && current_thread() == self.owner => Ok(value),
            _ => Err(windows_core::Error::from_hresult(RPC_E_WRONG_THREAD)),
        }
    }
}

impl<T> Drop for ThreadBound<T> {
    fn drop(&mut self) {
        if self.owner.is_none() || current_thread() != self.owner {
            std::mem::forget(self.value.take());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    #[test]
    fn value_is_only_available_on_its_thread() {
        let bound = ThreadBound::new(7);
        assert_eq!(*bound.get().unwrap(), 7);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let error = bound.get().unwrap_err();
                assert_eq!(error.code(), RPC_E_WRONG_THREAD);
            });
        });
    }

    #[test]
    fn release_on_another_thread_leaks_instead_of_dropping() {
        struct SendAnyway(ThreadBound<Rc<()>>);
        // SAFETY: test-only; the wrapper moves a value whose drop must not
        // touch the `Rc` off its thread, which is what this test verifies.
        unsafe impl Send for SendAnyway {}
        impl SendAnyway {
            fn into_inner(self) -> ThreadBound<Rc<()>> {
                self.0
            }
        }

        let value = Rc::new(());
        let bound = SendAnyway(ThreadBound::new(value.clone()));
        std::thread::spawn(move || drop(bound.into_inner()))
            .join()
            .unwrap();
        assert_eq!(Rc::strong_count(&value), 2);
    }
}

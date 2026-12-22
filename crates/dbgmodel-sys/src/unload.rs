use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static LIVE_PROVIDER_OBJECTS: AtomicUsize = AtomicUsize::new(0);
static COUNT_OVERFLOWED: AtomicBool = AtomicBool::new(false);

/// Keeps the current module loaded while a custom COM provider object exists.
///
/// The objects created by [`crate::provider`] and [`crate::storage::DataModelContext`]
/// are counted automatically. Include this guard in custom COM objects that
/// can call code or access data in the current module.
pub struct ProviderObjectGuard {
    counted: bool,
}

impl ProviderObjectGuard {
    /// Marks one custom COM provider object as preventing module unload.
    pub fn new() -> Self {
        let mut count = LIVE_PROVIDER_OBJECTS.load(Ordering::Acquire);
        let counted = loop {
            let Some(next_count) = count.checked_add(1) else {
                COUNT_OVERFLOWED.store(true, Ordering::Release);
                break false;
            };
            match LIVE_PROVIDER_OBJECTS.compare_exchange_weak(
                count,
                next_count,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break true,
                Err(actual_count) => count = actual_count,
            }
        };
        Self { counted }
    }
}

impl Default for ProviderObjectGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ProviderObjectGuard {
    fn drop(&mut self) {
        if self.counted {
            LIVE_PROVIDER_OBJECTS.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Returns whether no tracked provider object can call into this module.
///
/// Objects created by this crate are tracked automatically. Custom COM
/// providers must contain a [`ProviderObjectGuard`]. An overflowed object
/// count is treated as non-unloadable.
pub fn can_unload() -> bool {
    !COUNT_OVERFLOWED.load(Ordering::Acquire) && LIVE_PROVIDER_OBJECTS.load(Ordering::Acquire) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_provider_guard_prevents_unload() {
        let guard = ProviderObjectGuard::new();
        assert!(!can_unload());
        drop(guard);
    }
}

//! `IKeyStore`, used for metadata.

use widestring::U16CStr;
use windows::Win32::System::Diagnostics::Debug::Extensions::IKeyStore;
use windows_core::PCWSTR;

use crate::error::{object_result, ModelResult};
use crate::object::ModelObject;

/// An owned `IKeyStore` reference.
#[repr(transparent)]
#[derive(Clone, Debug)]
pub struct KeyStore(pub(crate) IKeyStore);

impl KeyStore {
    /// Views a borrowed interface as a borrowed wrapper, without an AddRef.
    pub(crate) fn from_ref(store: &IKeyStore) -> &Self {
        // SAFETY: KeyStore is transparent over IKeyStore, so this is a borrowed view of the same
        // live COM reference.
        unsafe { &*(store as *const IKeyStore).cast::<Self>() }
    }

    /// Gets a key's value and its optional metadata.
    pub fn key_value(&self, key: &U16CStr) -> ModelResult<(ModelObject, Option<KeyStore>)> {
        let mut value = None;
        let mut metadata = None;
        // SAFETY: live receiver; `key` is borrowed for the call. Both slots start empty and take the AddRef'd
        // [out] interfaces, including an error object on failure.
        let status = unsafe {
            self.0
                .GetKeyValue(PCWSTR(key.as_ptr()), Some(&mut value), Some(&mut metadata))
        };
        object_result(status, value).map(|value| (value, metadata.map(KeyStore)))
    }

    /// Gets a key's stored object and optional metadata without invoking a property accessor.
    pub fn key(&self, key: &U16CStr) -> ModelResult<(ModelObject, Option<KeyStore>)> {
        let mut value = None;
        let mut metadata = None;
        // SAFETY: live receiver; `key` is borrowed for the call. Both slots start empty and take the AddRef'd
        // [out] interfaces, including an error object on failure.
        let status = unsafe {
            self.0
                .GetKey(PCWSTR(key.as_ptr()), Some(&mut value), Some(&mut metadata))
        };
        object_result(status, value).map(|value| (value, metadata.map(KeyStore)))
    }

    /// Sets a key's value and optional metadata, creating the key if needed.
    pub fn set_key(
        &self,
        key: &U16CStr,
        value: &ModelObject,
        metadata: Option<&KeyStore>,
    ) -> windows_core::Result<()> {
        // SAFETY: live receiver; `key`, `value` and `metadata` are borrowed for the call and
        // the callee takes its own references.
        unsafe {
            self.0.SetKey(
                PCWSTR(key.as_ptr()),
                &value.0,
                metadata.map(|store| &store.0),
            )
        }
    }

    /// Sets an existing key's value.
    pub fn set_key_value(&self, key: &U16CStr, value: &ModelObject) -> windows_core::Result<()> {
        // SAFETY: live receiver; `key` and `value` are borrowed for the call and the callee
        // takes its own reference to `value`.
        unsafe { self.0.SetKeyValue(PCWSTR(key.as_ptr()), &value.0) }
    }

    /// Removes all keys from the store.
    pub fn clear_keys(&self) -> windows_core::Result<()> {
        // SAFETY: live receiver; it has no arguments or outputs.
        unsafe { self.0.ClearKeys() }
    }
}

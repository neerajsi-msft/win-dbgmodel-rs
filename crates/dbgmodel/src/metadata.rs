use dbgmodel_sys::{KeyStore, ModelError};
use windows::Win32::Foundation::E_BOUNDS;

use crate::name::wide;
use crate::{Error, Host, Name, Object, ObjectRef};

/// An owned DbgModel key store used for metadata.
#[repr(transparent)]
#[derive(Clone)]
pub struct Metadata(KeyStore);

impl Metadata {
    /// Creates an empty metadata store, optionally inheriting from `parent`.
    pub fn new(host: &Host<'_>, parent: Option<&Metadata>) -> Result<Self, Error> {
        host.manager()
            .metadata_store(parent.map(Self::as_sys))
            .map(Self)
            .map_err(|error| {
                Error::from_windows("IDataModelManager::CreateMetadataStore failed", error)
            })
    }

    pub(crate) fn from_sys(store: KeyStore) -> Self {
        Self(store)
    }

    #[allow(unsafe_code)]
    pub(crate) fn from_sys_ref(store: &KeyStore) -> &Self {
        // SAFETY: Metadata is transparent over KeyStore with no additional
        // invariants. The view borrows the same live reference.
        unsafe { &*std::ptr::from_ref(store).cast::<Self>() }
    }

    pub(crate) fn as_sys(&self) -> &KeyStore {
        &self.0
    }

    /// Reads a metadata key. Key values may be properties, so this takes
    /// the host.
    pub fn get_key<'h, 'a>(
        &self,
        host: &'h Host<'_>,
        key: impl Into<Name<'a>>,
    ) -> Result<ObjectRef<'h>, Error> {
        let value = self.key_value(key)?.map_err(key_error)?;
        Ok(ObjectRef::new(host, value))
    }

    /// Reads a metadata key, returning `None` if it is not set.
    pub fn try_get_key<'h, 'a>(
        &self,
        host: &'h Host<'_>,
        key: impl Into<Name<'a>>,
    ) -> Result<Option<ObjectRef<'h>>, Error> {
        match self.key_value(key)? {
            Ok(value) => Ok(Some(ObjectRef::new(host, value))),
            Err(error) if error.code() == E_BOUNDS => Ok(None),
            Err(error) => Err(key_error(error)),
        }
    }

    fn key_value<'a>(&self, key: impl Into<Name<'a>>) -> Result<Result<Object, ModelError>, Error> {
        let key = wide(key)?;
        Ok(self
            .0
            .key_value(&key)
            .map(|(value, _metadata)| Object::from_sys(value)))
    }

    /// Sets a metadata key.
    pub fn set_key<'a>(
        &self,
        key: impl Into<Name<'a>>,
        value: &Object,
        metadata: Option<&Metadata>,
    ) -> Result<(), Error> {
        let key = wide(key)?;
        self.0
            .set_key(&key, value.as_sys(), metadata.map(Self::as_sys))
            .map_err(|error| Error::from_windows("IKeyStore::SetKey failed", error))
    }
}

fn key_error(error: ModelError) -> Error {
    Error::from_model("IKeyStore::GetKeyValue failed", error)
}

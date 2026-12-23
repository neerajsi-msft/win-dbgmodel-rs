use dbgmodel_sys::{KeyStore, ModelError};
use windows::Win32::Foundation::E_BOUNDS;

use crate::name::wide;
use crate::{w, Error, Host, Name, Object, ObjectRef, PreferredFormat, UnboxObject};

/// An owned DbgModel key store used for metadata.
#[repr(transparent)]
#[derive(Clone)]
pub struct Metadata(KeyStore);

/// A borrowed metadata store bound to the current host.
#[derive(Clone, Copy)]
pub struct MetadataRef<'h> {
    host: &'h Host,
    metadata: &'h Metadata,
}

impl<'h> MetadataRef<'h> {
    pub fn host(&self) -> &'h Host {
        self.host
    }

    pub fn metadata(&self) -> &'h Metadata {
        self.metadata
    }

    /// Reads a required key, reporting an absent key as an error.
    pub fn get_key<'a>(&self, key: impl Into<Name<'a>>) -> Result<ObjectRef<'h>, Error> {
        self.metadata.get_key(self.host, key)
    }
}

/// Lookups on a bound or optional store. An absent store or key yields
/// `None`; lookup and conversion failures propagate.
pub trait MetadataExt<'h> {
    fn try_get_key<'a>(&self, key: impl Into<Name<'a>>) -> Result<Option<ObjectRef<'h>>, Error>;

    fn try_get<'a, T: UnboxObject>(&self, key: impl Into<Name<'a>>) -> Result<Option<T>, Error> {
        self.try_get_key(key)?
            .map(|value| value.unbox())
            .transpose()
    }

    fn preferred_radix(&self) -> Result<Option<u32>, Error> {
        self.try_get(w!("PreferredRadix"))
    }

    fn preferred_format(&self) -> Result<Option<PreferredFormat>, Error> {
        self.try_get(w!("PreferredFormat"))
    }

    fn preferred_length(&self) -> Result<Option<u64>, Error> {
        self.try_get(w!("PreferredLength"))
    }

    fn prefer_show(&self) -> Result<Option<bool>, Error> {
        self.try_get(w!("PreferShow"))
    }

    fn prefer_auto_expand(&self) -> Result<Option<bool>, Error> {
        self.try_get(w!("PreferAutoExpand"))
    }

    fn preferred_expansion_depth(&self) -> Result<Option<u32>, Error> {
        self.try_get(w!("PreferredExpansionDepth"))
    }

    fn prefer_tabular_format(&self) -> Result<Option<bool>, Error> {
        self.try_get(w!("PreferTabularFormat"))
    }

    fn help(&self) -> Result<Option<String>, Error> {
        self.try_get(w!("Help"))
    }
}

impl<'h> MetadataExt<'h> for MetadataRef<'h> {
    fn try_get_key<'a>(&self, key: impl Into<Name<'a>>) -> Result<Option<ObjectRef<'h>>, Error> {
        self.metadata.try_get_key(self.host, key)
    }
}

impl<'h> MetadataExt<'h> for Option<MetadataRef<'h>> {
    fn try_get_key<'a>(&self, key: impl Into<Name<'a>>) -> Result<Option<ObjectRef<'h>>, Error> {
        match self {
            Some(store) => store.try_get_key(key),
            None => Ok(None),
        }
    }
}

impl Metadata {
    /// Binds the store to a host for the duration of a callback.
    pub fn with<'h>(&'h self, host: &'h Host) -> MetadataRef<'h> {
        MetadataRef {
            host,
            metadata: self,
        }
    }

    /// Creates an empty metadata store, optionally inheriting from `parent`.
    pub fn new(host: &Host, parent: Option<&Metadata>) -> Result<Self, Error> {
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
        host: &'h Host,
        key: impl Into<Name<'a>>,
    ) -> Result<ObjectRef<'h>, Error> {
        let value = self.key_value(key)?.map_err(key_error)?;
        Ok(ObjectRef::new(host, value))
    }

    /// Reads a metadata key, returning `None` if it is not set.
    pub fn try_get_key<'h, 'a>(
        &self,
        host: &'h Host,
        key: impl Into<Name<'a>>,
    ) -> Result<Option<ObjectRef<'h>>, Error> {
        match self.key_value(key)? {
            Ok(value) => Ok(Some(ObjectRef::new(host, value))),
            Err(error) if error.code() == E_BOUNDS && error.object.is_none() => Ok(None),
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

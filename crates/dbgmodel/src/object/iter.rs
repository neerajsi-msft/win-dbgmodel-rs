use dbgmodel_sys::concepts::{self as sys_concepts, EnumeratedKey, EnumeratedRawValue};

use super::{Object, ObjectRef};
use crate::{Error, Host, Metadata, SymbolKind};

/// A key yielded by [`KeyEnumerator`].
pub struct Key<'h> {
    name: String,
    value: ObjectRef<'h>,
    metadata: Option<Metadata>,
}

impl<'h> Key<'h> {
    /// The key's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The key's value (or reference, for
    /// [`enumerate_key_references`](ObjectRef::enumerate_key_references)).
    pub fn value(&self) -> &ObjectRef<'h> {
        &self.value
    }

    /// Takes the key's value.
    pub fn into_value(self) -> ObjectRef<'h> {
        self.value
    }

    /// The key's metadata, if any.
    pub fn metadata(&self) -> Option<&Metadata> {
        self.metadata.as_ref()
    }
}

/// Enumerates an object's keys; advancing it may run extension code, so it
/// borrows the host.
pub struct KeyEnumerator<'h> {
    host: &'h Host<'h>,
    enumerator: sys_concepts::KeyEnumerator,
    done: bool,
}

/// A native value yielded by [`RawEnumerator`].
pub struct RawValue {
    name: String,
    kind: SymbolKind,
    value: Object,
}

impl RawValue {
    /// The symbol name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The symbol kind.
    pub fn kind(&self) -> SymbolKind {
        self.kind
    }

    /// The value.
    pub fn value(&self) -> &Object {
        &self.value
    }
}

/// Enumerates native values; reads only target memory and symbols, so it
/// needs no host.
pub struct RawEnumerator {
    enumerator: sys_concepts::RawEnumerator,
    done: bool,
}

/// An element yielded by [`ModelIterator`].
pub struct IteratedObject<'h> {
    value: ObjectRef<'h>,
    indices: Vec<Object>,
    metadata: Option<Metadata>,
}

impl<'h> IteratedObject<'h> {
    /// The element.
    pub fn value(&self) -> &ObjectRef<'h> {
        &self.value
    }

    /// Takes the element.
    pub fn into_value(self) -> ObjectRef<'h> {
        self.value
    }

    /// The element's indices (empty unless created by
    /// [`iter_with_indices`](ObjectRef::iter_with_indices)).
    pub fn indices(&self) -> &[Object] {
        &self.indices
    }

    /// The element's metadata, if any.
    pub fn metadata(&self) -> Option<&Metadata> {
        self.metadata.as_ref()
    }
}

/// Iterates an iterable object; advancing it may run extension code, so it
/// borrows the host.
pub struct ModelIterator<'h> {
    host: &'h Host<'h>,
    iterator: sys_concepts::ModelIterator,
    dimensionality: usize,
    done: bool,
}

impl<'h> ModelIterator<'h> {
    pub(super) fn new(
        host: &'h Host<'_>,
        iterator: sys_concepts::ModelIterator,
        dimensionality: usize,
    ) -> Self {
        Self {
            host,
            iterator,
            dimensionality,
            done: false,
        }
    }
}

impl<'h> Iterator for ModelIterator<'h> {
    type Item = Result<IteratedObject<'h>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.iterator.get_next_with_metadata(self.dimensionality) {
            Ok(Some(item)) => Some(Ok(IteratedObject {
                value: ObjectRef::new(self.host, Object(item.value)),
                indices: item.indexers.into_iter().map(Object).collect(),
                metadata: item.metadata.map(Metadata::from_sys),
            })),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(Error::from_model(
                    "IModelIterator::GetNext failed",
                    error,
                )))
            }
        }
    }
}

impl RawEnumerator {
    pub(super) fn new(enumerator: sys_concepts::RawEnumerator) -> Self {
        Self {
            enumerator,
            done: false,
        }
    }
}

impl Iterator for RawEnumerator {
    type Item = Result<RawValue, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.enumerator.get_next() {
            Ok(Some(EnumeratedRawValue { name, kind, value })) => Some(Ok(RawValue {
                name: name.to_string(),
                kind: SymbolKind::from_raw(kind),
                value: Object(value),
            })),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(Error::from_windows(
                    "IRawEnumerator::GetNext failed",
                    error,
                )))
            }
        }
    }
}

impl<'h> KeyEnumerator<'h> {
    pub(super) fn new(host: &'h Host<'_>, enumerator: sys_concepts::KeyEnumerator) -> Self {
        Self {
            host,
            enumerator,
            done: false,
        }
    }
}

impl<'h> Iterator for KeyEnumerator<'h> {
    type Item = Result<Key<'h>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.enumerator.get_next_with_metadata() {
            Ok(Some(EnumeratedKey {
                name,
                value,
                metadata,
            })) => Some(Ok(Key {
                name: name.to_string(),
                value: ObjectRef::new(self.host, Object(value)),
                metadata: metadata.map(Metadata::from_sys),
            })),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(Error::from_windows(
                    "IKeyEnumerator::GetNext failed",
                    error,
                )))
            }
        }
    }
}

use dbgmodel_sys::concepts::{self as sys_concepts, EnumeratedKey, EnumeratedRawValue};

use super::{Object, ObjectRef};
use crate::{BoxObject, Error, Host, Metadata, SymbolKind};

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
    host: &'h Host,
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

/// A fallible traversal that receives a host at each step. A lazy provider
/// can keep the cursor between callbacks without keeping a host token.
///
/// Ordinary iterators over `T: BoxObject` or `Result<T, Error>` are also
/// cursors. Both yield `T` on a successful step.
pub trait Cursor {
    /// The value produced by a successful step.
    type Item;

    /// Reads one item, or `None` at the end of the traversal.
    fn advance(&mut self, host: &Host) -> Result<Option<Self::Item>, Error>;

    /// Projects each item with the host supplied to that step. The projection
    /// can keep its own state but cannot return a borrow of that host.
    /// An `E_ABORT` from either the source or the projection ends the mapped
    /// cursor after reporting the error once.
    ///
    /// ```
    /// use dbgmodel::{Cursor, Error, Host, Object};
    ///
    /// fn ids(threads: &Object, host: &Host) -> Result<impl Cursor<Item = u64> + use<>, Error> {
    ///     Ok(threads.cursor(host)?.map_with_host(|host, thread| {
    ///         thread.with(host).get_key("Id")?.unbox::<u64>()
    ///     }))
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// # use dbgmodel::{Cursor, ModelCursor};
    /// fn keep_host(cursor: ModelCursor) {
    ///     let _ = cursor.map_with_host(|host, _| Ok(host));
    /// }
    /// ```
    fn map_with_host<V, F>(self, map: F) -> impl Cursor<Item = V>
    where
        Self: Sized,
        F: FnMut(&Host, Self::Item) -> Result<V, Error>,
    {
        MapWithHost {
            source: self,
            map,
            aborted: false,
        }
    }
}

trait IntoCursorItem {
    type Value;

    fn into_result(self) -> Result<Self::Value, Error>;
}

// Deliberately disjoint: implementing BoxObject for Result<T, Error>
// would make these impls overlap and turn a traversal error into data.
impl<T: BoxObject> IntoCursorItem for T {
    type Value = T;

    fn into_result(self) -> Result<T, Error> {
        Ok(self)
    }
}

impl<T> IntoCursorItem for Result<T, Error> {
    type Value = T;

    fn into_result(self) -> Result<T, Error> {
        self
    }
}

impl<I, V> Cursor for I
where
    I: Iterator,
    I::Item: IntoCursorItem<Value = V>,
{
    type Item = V;

    fn advance(&mut self, _host: &Host) -> Result<Option<V>, Error> {
        self.next().map(IntoCursorItem::into_result).transpose()
    }
}

struct MapWithHost<C, F> {
    source: C,
    map: F,
    aborted: bool,
}

impl<C, F, V> Cursor for MapWithHost<C, F>
where
    C: Cursor,
    F: FnMut(&Host, C::Item) -> Result<V, Error>,
{
    type Item = V;

    fn advance(&mut self, host: &Host) -> Result<Option<V>, Error> {
        if self.aborted {
            return Ok(None);
        }
        let result = self
            .source
            .advance(host)
            .and_then(|item| item.map(|item| (self.map)(host, item)).transpose());
        self.aborted = result.as_ref().is_err_and(Error::is_aborted);
        result
    }
}

/// An owned debugger iterator created by [`Object::cursor`]. It yields values
/// without indices or metadata. Each active step checks for user interrupts.
/// Exhaustion, interruption or a source error ends the traversal.
pub struct ModelCursor {
    iterator: sys_concepts::ModelIterator,
    done: bool,
}

impl ModelCursor {
    pub(super) fn new(iterator: sys_concepts::ModelIterator) -> Self {
        Self {
            iterator,
            done: false,
        }
    }

    /// Borrows the cursor for ordinary Rust iteration. Dropping this view
    /// leaves the cursor at its current position.
    ///
    /// ```
    /// # use dbgmodel::{Error, Host, ModelCursor};
    /// # fn ids(cursor: &mut ModelCursor, host: &Host) -> Result<Vec<u64>, Error> {
    /// cursor.with_host(host)
    ///     .map(|thread| thread?.get_key("Id")?.unbox::<u64>())
    ///     .collect()
    /// # }
    /// ```
    pub fn with_host<'c, 'h: 'c>(
        &'c mut self,
        host: &'h Host,
    ) -> impl Iterator<Item = Result<ObjectRef<'h>, Error>> + 'c {
        std::iter::from_fn(move || {
            let item = self.advance(host).transpose()?;
            Some(item.map(|value| ObjectRef::new(host, value)))
        })
    }

    fn next_item(
        &mut self,
        host: &Host,
        dimensions: usize,
        metadata: bool,
    ) -> Result<Option<sys_concepts::IteratedItem>, Error> {
        if self.done {
            return Ok(None);
        }
        let result = host.check_interrupt().and_then(|()| {
            let item = if metadata {
                self.iterator.get_next_with_metadata(dimensions)
            } else {
                self.iterator.get_next(dimensions)
            };
            item.map_err(|error| Error::from_model("IModelIterator::GetNext failed", error))
        });
        self.done = !matches!(result, Ok(Some(_)));
        result
    }
}

impl Cursor for ModelCursor {
    type Item = Object;

    fn advance(&mut self, host: &Host) -> Result<Option<Object>, Error> {
        Ok(self
            .next_item(host, 0, false)?
            .map(|item| Object(item.value)))
    }
}

/// Iterates an iterable object; advancing it may run extension code, so it
/// borrows the host.
pub struct ModelIterator<'h> {
    host: &'h Host,
    cursor: ModelCursor,
    dimensionality: usize,
}

impl<'h> ModelIterator<'h> {
    pub(super) fn new(host: &'h Host, cursor: ModelCursor, dimensionality: usize) -> Self {
        Self {
            host,
            cursor,
            dimensionality,
        }
    }
}

impl<'h> Iterator for ModelIterator<'h> {
    type Item = Result<IteratedObject<'h>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self
            .cursor
            .next_item(self.host, self.dimensionality, true)
            .transpose()?;
        Some(item.map(|item| IteratedObject {
            value: ObjectRef::new(self.host, Object(item.value)),
            indices: item.indexers.into_iter().map(Object).collect(),
            metadata: item.metadata.map(Metadata::from_sys),
        }))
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
    pub(super) fn new(host: &'h Host, enumerator: sys_concepts::KeyEnumerator) -> Self {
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

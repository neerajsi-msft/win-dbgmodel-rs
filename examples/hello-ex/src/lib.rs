//! A complete high-level extension: `HelloModel` adds members to the current
//! process, and `SamplePoint` exposes Rust-owned instance data.
//!
//! Start with `HelloModel::hello`, then `label` for shared mutable state.
//! Compare `typed_point` and `shared_point` for fresh and shared instance data.
//! `thread_count` walks one collection; `StackFrames::frames` lazily walks two.

#![cfg(windows)]

use std::cmp::Ordering;

use dbgmodel::{Error, Host, MetadataExt, MetadataRef, ModelCell, Object, ObjectRef, Shared};

#[derive(dbgmodel::Extension)]
#[dbgmodel(models(points, process, type_registration_examples), initialize = HelloModel::new)]
struct HelloModel {
    label: ModelCell<String>,
    point: Shared<points::SamplePoint>,
    _loaded_module: Option<dbgmodel::ExtensionModel>,
}

#[dbgmodel::models]
mod points {
    use super::*;

    /// A Rust value projected into the data model as a typed instance.
    ///
    /// The framework stores each instance in an `Rc<ModelCell<SamplePoint>>`.
    /// Read-only members borrow `&self` and may call the engine. Mutating members
    /// borrow `&mut self`, cannot take a host or `ObjectRef`, and return Rust values
    /// that are boxed after the exclusive borrow ends.
    #[derive(dbgmodel::DbgModel)]
    #[dbgmodel(name = "Rust.DbgModel.SamplePoint")]
    pub(super) struct SamplePoint {
        #[dbgmodel_property]
        value: u64,
    }

    impl SamplePoint {
        #[dbgmodel::constructor]
        pub(super) fn new(value: u64) -> Self {
            Self { value }
        }

        /// Together with the named model and constructor, these arguments let
        /// DbgModel recreate an instance.
        #[dbgmodel::deconstructor]
        fn constructor_arguments(&self) -> (u64,) {
            (self.value,)
        }

        /// `dx @$curprocess.TypedPoint,x` requests hexadecimal formatting.
        #[dbgmodel::display]
        fn display(&self, metadata: Option<MetadataRef<'_>>) -> Result<String, Error> {
            let value = self.value;
            Ok(match metadata.preferred_radix()? {
                Some(16) => format!("SamplePoint({value:#x})"),
                Some(8) => format!("SamplePoint({value:#o})"),
                _ => format!("SamplePoint({value})"),
            })
        }

        #[dbgmodel::property]
        fn display_text(&self, instance: ObjectRef<'_>) -> Result<dbgmodel::BSTR, Error> {
            instance.to_display_bstr(None)
        }

        /// Compares the value to 42 and reports ordering and equality.
        ///
        /// A bound context already carries its host; no separate `&Host` parameter
        /// is needed to box the comparison operand.
        #[dbgmodel::property]
        fn comparison_to_42(&self, instance: ObjectRef<'_>) -> Result<String, Error> {
            let other = instance.host().box_value(42u64)?;
            Ok(format!(
                "{}:{}",
                instance.compare(&other)?,
                instance.is_equal_to(&other)?
            ))
        }

        /// Returns the value at index zero.
        ///
        /// Engine operations return host-bound views. Detach the result to return
        /// an owned `Object` from a member.
        #[dbgmodel::property]
        fn indexed_value(&self, instance: ObjectRef<'_>) -> Result<Object, Error> {
            let host = instance.host();
            Ok(instance.index(&[host.box_value(0u64)?])?.detach())
        }

        #[dbgmodel::property]
        fn iterated_sum(&self, instance: &ObjectRef<'_>) -> Result<u64, Error> {
            let mut sum = 0u64;
            for item in instance.iter()? {
                sum = sum
                    .checked_add(item?.value().unbox::<u64>()?)
                    .ok_or_else(|| Error::failed("iterated sum overflowed"))?;
            }
            Ok(sum)
        }

        /// Doubles the stored value and returns it.
        ///
        /// No host is available while `&mut self` is borrowed.
        #[dbgmodel::method]
        fn double(&mut self) -> Result<u64, Error> {
            let doubled = self.doubled()?;
            self.value = doubled;
            Ok(doubled)
        }

        /// `None` becomes DbgModel's "no value", rather than an error.
        #[dbgmodel::method(help = "Returns the value multiplied by the given factor.")]
        fn scaled(&self, factor: u64) -> Option<u64> {
            self.value.checked_mul(factor)
        }

        #[dbgmodel::iterable]
        fn values(&self) -> Result<[u64; 2], Error> {
            Ok([self.value, self.doubled()?])
        }

        fn doubled(&self) -> Result<u64, Error> {
            self.value
                .checked_mul(2)
                .ok_or_else(|| Error::failed("SamplePoint doubling overflowed"))
        }

        #[dbgmodel::indexer(setter = set_at)]
        fn at(&self, index: u64) -> Result<u64, Error> {
            Self::check_index(index)?;
            Ok(self.value)
        }

        fn set_at(&mut self, index: u64, value: u64) -> Result<(), Error> {
            Self::check_index(index)?;
            self.value = value;
            Ok(())
        }

        fn check_index(index: u64) -> Result<(), Error> {
            if index == 0 {
                Ok(())
            } else {
                Err(Error::out_of_bounds("SamplePoint index is out of bounds"))
            }
        }
    }

    /// Members can be split across impl blocks in the struct's module.
    impl SamplePoint {
        #[dbgmodel::equatable]
        fn equals(&self, other: u64) -> bool {
            self.value == other
        }

        #[dbgmodel::comparable]
        fn compare_to(&self, other: u64) -> Ordering {
            self.value.cmp(&other)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn doubled_values_check_the_boundary_without_mutating_on_failure() {
            let mut point = SamplePoint::new(u64::MAX / 2);
            assert_eq!(point.values().unwrap(), [u64::MAX / 2, u64::MAX - 1]);
            assert_eq!(point.double().unwrap(), u64::MAX - 1);
            assert!(point.values().is_err());
            assert!(point.double().is_err());
            assert_eq!(point.value, u64::MAX - 1);
        }
    }
}

/// Members attach to `Debugger.Models.Process`, so they're available through
/// `@$curprocess` in WinDbg. The macros check arity, unbox arguments, and box
/// results. Names become PascalCase (`thread_count` becomes `ThreadCount`);
/// use `name = "..."` on a member attribute to override that.
#[dbgmodel::models]
mod process {
    use super::*;
    use dbgmodel::{coroutine, Cursor, SessionObject};
    use points::SamplePoint;

    #[derive(dbgmodel::DbgModel)]
    struct StackFrames(SessionObject);

    impl StackFrames {
        #[dbgmodel::lazy_iterable]
        fn frames(&self) -> impl Cursor<Item = SessionObject> + use<> {
            let threads = self.0.clone();
            coroutine(move |mut co| async move {
                for thread in threads.iter()? {
                    for frame in thread?.get_key("Stack")?.get_key("Frames")?.iter()? {
                        co.yield_value(frame?).await;
                    }
                }
                Ok(())
            })
        }
    }

    #[dbgmodel::extend("Debugger.Models.Process")]
    impl HelloModel {
        #[dbgmodel::property]
        fn hello() -> &'static str {
            "Hello from Rust DbgModel"
        }

        /// Gets or sets the process label.
        ///
        /// Both callbacks access the same `ModelCell`. The shared borrow can span
        /// engine calls; the setter's exclusive borrow prevents calls through its
        /// host token. `try_borrow` reports re-entrant conflicts instead of panicking.
        #[dbgmodel::property(setter = set_label)]
        fn label(&self, host: &Host) -> Result<String, Error> {
            Ok(self.label.try_borrow(host)?.clone())
        }

        fn set_label(&self, host: &mut Host, value: String) -> Result<(), Error> {
            *self.label.try_borrow_mut(host)? = value;
            Ok(())
        }

        /// Creates a sample point with value 42.
        ///
        /// Returning the backing value moves it into the registered model.
        #[dbgmodel::property]
        fn typed_point() -> SamplePoint {
            SamplePoint::new(42)
        }

        /// Returns the same backing point on every read.
        ///
        /// After `dx @$curprocess.SharedPoint.Double()`, read
        /// `dx @$curprocess.SharedPoint.Value` to see the change.
        #[dbgmodel::property]
        fn shared_point(&self) -> &Shared<SamplePoint> {
            &self.point
        }

        #[dbgmodel::method]
        fn greet() -> String {
            String::from("Hello from a Rust DbgModel method")
        }

        /// Adds two unsigned integers and reports an error on overflow.
        ///
        /// A method's `Error` message is returned to the debugger as an error
        /// object: an overflowing `@$curprocess.Add(...)` prints "Add overflowed".
        #[dbgmodel::method]
        fn add(left: u64, right: u64) -> Result<u64, Error> {
            left.checked_add(right)
                .ok_or_else(|| Error::failed("Add overflowed"))
        }

        /// Counts the threads in this process.
        ///
        /// `ObjectRef` supplies both the context and its host. Returned views keep
        /// that host binding across chained calls.
        #[dbgmodel::method]
        fn thread_count(context: ObjectRef<'_>) -> Result<u64, Error> {
            let threads = context.get_key("Threads")?;
            threads
                .iter()?
                .try_fold(0, |count, item| item.map(|_| count + 1))
        }

        /// Enumerates stack frames across all threads in this process.
        #[dbgmodel::property]
        fn stack_frames(context: ObjectRef<'_>) -> Result<StackFrames, Error> {
            Ok(StackFrames(context.get_key("Threads")?.into_session()))
        }
    }
}

/// `type_model` supplies the base model for a native type, and
/// `type_extension` extends its existing model. These examples don't depend
/// on the target actually having this placeholder type.
#[dbgmodel::models]
mod type_registration_examples {
    use dbgmodel::{Error, Host, Object};

    /// Declared for the type in two specific modules; any version matches
    /// unless `min_version` or `max_version` is given.
    pub(super) struct TypeModel;

    #[dbgmodel::type_model("_RUST_DBGModelExample", module = ["ntdll", "kernelbase"])]
    impl TypeModel {
        #[dbgmodel::property]
        fn description(host: &Host, _context: &Object) -> Result<Object, Error> {
            host.box_value("type-signature model")
        }
    }

    /// `manual`: `initialize` decides at load time which modules it covers.
    pub(super) struct TypeExtension;

    #[dbgmodel::type_extension("_RUST_DBGModelExample", manual)]
    impl TypeExtension {
        #[dbgmodel::property]
        fn description(host: &Host, _context: &Object) -> Result<Object, Error> {
            host.box_value("type-signature extension")
        }
    }
}

impl HelloModel {
    fn new(host: &mut Host) -> Result<Self, Error> {
        Ok(Self {
            label: ModelCell::new("initial label".into()),
            point: Shared::new(points::SamplePoint::new(42)),
            _loaded_module: register_loaded_modules(host)?,
        })
    }
}

/// The state owns this dynamic registration until the extension detaches.
fn register_loaded_modules(host: &Host) -> Result<Option<dbgmodel::ExtensionModel>, Error> {
    let mut signatures = Vec::new();
    for module_name in ["ntdll", "kernelbase"] {
        if let Ok(module) = host.find_module(module_name) {
            signatures.push(host.type_signature(
                type_registration_examples::TypeExtension::TYPE_SIGNATURE,
                Some(&module),
            )?);
        }
    }
    if signatures.is_empty() {
        return Ok(None);
    }
    let mut extension =
        type_registration_examples::TypeExtension::create_dbgmodel_model_for(host, &signatures)?;
    extension.register(host)?;
    Ok(Some(extension))
}

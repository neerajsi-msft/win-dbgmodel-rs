# win-dbgmodel-rs

[![CI](https://github.com/neerajsi-msft/win-dbgmodel-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/neerajsi-msft/win-dbgmodel-rs/actions/workflows/ci.yml)

Rust support for writing WinDbg extensions against the Debugger Data Model
(DbgModel).

The goal is a Rust counterpart to the useful client and provider surface of
Microsoft's `DbgModelClientEx.h`, with Rust-native ownership, errors, iterators,
and provider declarations. The project is inspired by that MIT-licensed helper
library and Microsoft's public WinDbg-Samples; it is an independent
implementation.

## Quick start

On Windows, build the [minimal extension](examples/hello/src/lib.rs) with
`cargo build -p hello`. Open a user-mode process or dump in WinDbg or CDB and
run:

```text
.load "C:\\path\\to\\win-dbgmodel-rs\\target\\debug\\hello.dll"
dx @$curprocess.Hello
.unload hello.dll
```

The property returns `Hello from Rust DbgModel`. The
[larger example](examples/hello-ex/src/lib.rs) adds mutable state, typed
instances, and native type registration.

## The host and mutable state

DbgModel can call back into your extension while you're making an engine call.
That means shared state can be accessed again before the first call has
finished. The `Host` token makes this boundary visible in Rust: the crate
passes one to initialization, uninitialization, and each provider callback,
and you can't create or store one yourself. Engine operations use the host;
reading an owned `Object`'s local state doesn't. An `ObjectRef` already carries
a host, so you don't need to take a separate one alongside it.

Put callback-shared mutable state in a `ModelCell`. Use `try_borrow(&host)` to
read it; that shared borrow can stay alive across engine calls. Use
`try_borrow_mut(&mut host)` to change it; Rust then prevents engine calls
through that token until the exclusive borrow ends. Re-entrant callbacks and
registration destructors can use other tokens. The `try_` methods catch
conflicts at runtime and return `E_ILLEGAL_METHOD_CALL` instead of panicking.

Typed instance models handle this borrowing for you: read-only members
receive `&T` and can take a host, while mutating members receive `&mut T` and no
host. If you have an `ObjectRef`, remember that it holds a shared borrow of the
host; drop it or detach it before taking an exclusive `ModelCell` borrow.

## `Object` and `ObjectRef`

An `Object` is an owned handle you can keep in your state. It lets you read
local information such as the object's kind, intrinsic value, location, and
native type. Bind it to a host with `Object::with` to get an `ObjectRef` and
access keys, call methods, index, or iterate.

Operations on an `ObjectRef` return views bound to the same host, so you only
need to supply it once for a chain of calls. `ObjectRef` also dereferences to
`Object` for local reads. Use `detach()` when you need an owned handle to keep.
Object factories return owned `Object`s; debugger namespace navigation returns
`ObjectRef`s.

Use `ObjectRef::set_key_value` to assign an existing key through its setter,
or `ObjectRef::define_key` to define or replace a key, with optional metadata.
Ordinary short names such as `view.get_key("Threads")` are encoded on the
stack. For repeated lookups, `view.get_key(dbgmodel::w!("Threads"))` uses a
compile-time UTF-16 literal. The macro produces a borrowed `&U16CStr`, not
a raw Windows pointer. For a `String` behind a borrow guard, pass
`view.get_key(guard.as_str())`.

## Conversions

`BoxObject` and `UnboxObject` convert between Rust values and debugger objects.
Boxing creates an object and needs a host; unboxing doesn't. Strings, primitive
numbers, booleans, host contexts, `Object`, and `Intrinsic` have conversions.
`()` and `Option::None` box as DbgModel's "no value"; a no-value object unboxes
as `Option::None` or `Intrinsic::Empty`, depending on the requested type.
You can implement the traits for your own types.

`Host::box_value` takes its argument by value. Pass `host.box_value(42u64)`
or `host.box_value("hello")`. Boxing an `Object` transfers its handle; use
`host.box_value(object.clone())` to retain it. There is no conversion from
`&Object`. Boxing an `ObjectRef` consumes the view and calls `detach()`.
Custom `BoxObject` implementations take `self`, not `&self`.

Use `Object::unbox` to unbox. Built-in scalar,
string, and host-context conversions also support `TryFrom` and `TryInto`,
with either owned or borrowed `Object`s and `ObjectRef`s.
`Object::intrinsic` returns an owned `Intrinsic` enum: strings are copied,
interface values are identified without exposing the COM pointer, and
unsupported VARIANT types are reported explicitly.

### Returning Windows strings

Use `String` and `&str` for ordinary text. If you're passing a value from the
debuggee back to the engine, `dbgmodel::BSTR` preserves embedded NULs and
unpaired UTF-16 surrogates without a round trip through UTF-8:

```rust
#[dbgmodel::property]
fn display_text(&self, instance: dbgmodel::ObjectRef<'_>) -> Result<dbgmodel::BSTR, dbgmodel::Error> {
    instance.to_display_bstr(None)
}
```

`object.unbox::<BSTR>()` reads a string value without coercing other types.
`object.unbox::<String>()` rejects invalid UTF-16. Boxing a `BSTR` moves it;
boxing `&BSTR` borrows it until the engine copies the value. A `#[display]`
member can also return `BSTR` directly, transferring ownership to the engine.
For closure-based models, use `TypedInstanceModel::add_display_bstr`.

## Provider models

A few attributes turn Rust functions into DbgModel members. The generated
adapters check argument counts, unbox arguments, and box results. Members can
return a value or a `Result`; Rust's snake_case names become PascalCase
debugger names unless overridden.

When a property is unavailable but `dx` should still show its siblings,
import `dbgmodel::ResultExt` and end the getter with `result.or_error_object(host)`
or call `host.or_error_object(result)` directly. Both box a successful value
or display the failure on that property. Interrupts still propagate. Use `?`
instead when the failure should stop the operation.

Each attribute says where its members go:

- `#[dbgmodel::extend("Debugger.Models.Process")]` adds them to a named
  debugger model.
- `#[dbgmodel::type_model("_LIST_ENTRY")]` provides the model for a native
  type, and `#[dbgmodel::type_extension("_LIST_ENTRY")]` extends the model it
  already has. Both can be limited to particular modules and module versions.
- `#[dbgmodel::instance_model]` exposes Rust-owned instance data, with support
  for constructors, deconstructors, iteration, indexing, display strings, and
  comparisons. Instance state uses the borrowing rules described above;
  results from mutating members are boxed after the exclusive borrow ends.

### Extension state and registration

For an extension with shared state, derive `dbgmodel::Extension` on one
struct. List the `#[dbgmodel::models]` modules in registration order:

```rust
#[derive(Default, dbgmodel::Extension)]
#[dbgmodel(models(points, process))]
struct Example {
    origin: u64,
}

#[dbgmodel::models]
mod points {
    pub(super) struct Point(pub u64);

    #[dbgmodel::instance_model]
    impl Point {
        #[dbgmodel::property]
        fn value(&self) -> u64 { self.0 }
    }
}

#[dbgmodel::models]
mod process {
    use super::{points::Point, Example};

    #[dbgmodel::extend("Debugger.Models.Process")]
    impl Example {
        #[dbgmodel::property]
        fn origin(&self) -> Point { Point(self.origin) }

        #[dbgmodel::function_alias("point_at")]
        fn point_at(&self, offset: u64) -> Point {
            Point(self.origin.saturating_add(offset))
        }
    }
}
```

Here `dx @$curprocess.Origin.Value` reads the backing `Point`. Both
`dx @$point_at(3)` and `!point_at 3` call the alias. `&self` on `Example`
is the extension state, not the process. Take an additional `&Object` or
`ObjectRef` parameter to access the process; aliases have no debugger
receiver. Use `ModelCell` for mutable state, not `&mut self`.

The derive emits the DLL exports. It creates the state with `Default` or
`#[dbgmodel(initialize = Example::new)]`, where `new(&mut Host)` returns
`Result<Self, Error>`. The constructor runs **before** registration.
Models register in declaration order within each module. The framework
detaches them and their aliases in reverse order on unload or failed setup,
retries failed removals before allowing unload, and releases the state on
the initialization thread. Use ordinary `Drop` for owned resources.
Debugger-held instances can keep the DLL loaded after detachment.

To split bindings across files, declare `mod session;` normally and put
`#[dbgmodel::models] pub(crate) mod bindings { ... }` in `session.rs`.
List `session::bindings` in `models(...)`. The attribute reads only direct
implementations in its inline module. This approach works with
`default-features = false` and needs no linker-based discovery.

For standalone declarations, `extension_entry!()` uses the default `linkme`
feature. Use one registration approach per DLL; the derive does not load
standalone registrations. For dynamic registrations, mark the model `manual`
and keep the registered handle in your state. `Host::register_function_alias`
likewise returns an owning guard for a dynamically created alias.

### Returning typed instances

Automatically registered instance types implement `InstanceModel` and
`BoxObject`. Return the backing value directly from a property, method,
indexer or iterator. It moves into the instance without `Clone` or a
debugger-visible constructor. `host.create_instance(value)` does this
explicitly; `host.instance_data::<Point>(&object)` retrieves the original
`Rc<ModelCell<Point>>` after checking model identity. For manual projections
use `model.create_instance(host, value)` on the specific model instead.

See `HelloModel` in the [example model](examples/hello-ex/src/lib.rs) for
properties, setters, and methods, and `SamplePoint` for typed instances.
The same file explains callback parameters, state access, and registration
where they're used. The closure-based `ExtensionModel` and
`TypedInstanceModel` APIs are also available for dynamic registration.

### Debugger help

`dx -h -v @$curprocess` lists help for properties and methods, including
those added by an extension. The macros use the first paragraph of the
getter's or method's `///` comments, joining wrapped lines with spaces.
Use `#[dbgmodel::method(help = "Adds two numbers.")]` to override it or
`help = ""` to omit it. The same options work on `#[dbgmodel::property]`.
With a closure-based builder, pass `Member::with_help("Add", "Adds two numbers.")`
instead of the member name.

### Iterating typed instances

`#[dbgmodel::iterable]` and `TypedInstanceModel::add_iterable` box all values
up front. Reset replays that snapshot. For large or fallible sequences, use
`#[dbgmodel::lazy_iterable]` or `TypedInstanceModel::add_lazy_iterable` instead:

```rust
struct Counters(u64);

#[dbgmodel::instance_model]
impl Counters {
    #[dbgmodel::lazy_iterable]
    fn values(&self) -> impl Iterator<Item = u64> + use<> {
        0..self.0
    }
}
```

The factory runs on `GetIterator` and again on `Reset`, so reset sees current
instance data. The iterator keeps the instance alive but must own its state:
copy or clone what you need rather than borrowing `self` or the host.
`use<>` keeps Rust 2024's `impl Iterator` from capturing the lifetime of `&self`.

Each `GetNext` advances once and boxes only the requested value. If traversal
can fail, yield `Result<T, dbgmodel::Error>` instead of `T`. `Err` reports a
failure; `None` ends the iterator. COM reserves `E_BOUNDS`
for exhaustion, so an item returning that error is reported as `E_FAIL`.
After either a failure or exhaustion, reset to start again.

### Walking a debugger collection lazily

`Object::cursor(host)` opens an iterator without borrowing the host for its
whole lifetime. A `#[lazy_iterable]` member can return a `Cursor` that reads
one source object per request, using the host from that `GetNext` callback:

```rust
use dbgmodel::{Cursor, Error, Host, Object};

struct ThreadIds(Object);

#[dbgmodel::instance_model]
impl ThreadIds {
    #[dbgmodel::lazy_iterable]
    fn ids(&self, host: &Host) -> Result<impl Cursor<Item = u64> + use<>, Error> {
        Ok(self.0.cursor(host)?.map_with_host(|host, thread| {
            thread.with(host).get_key("Id")?.unbox::<u64>()
        }))
    }
}
```

For a single callback, `cursor.with_host(host)` yields `Result<ObjectRef<'_>,
Error>` through a standard Rust iterator. Drop the iterator to resume the
cursor later. Use `cursor.advance(host)?` for an owned `Option<Object>`.
The cursor reads values only; use `ObjectRef::iter_with_indices` when you
also need indices and metadata.

## Unchecked interop

The raw COM layer (`dbgmodel-sys`) is not part of the normal API. The
`unchecked` feature exposes it through `dbgmodel::unchecked`, along with
`windows`, raw host interfaces, and conversions between high-level and raw
types. Tests and embedders can use `unchecked::with_interfaces` to run a
closure with a host token for interfaces they already hold.

Raw calls bypass the host token and are **not checked for reentrancy**.
The [raw provider example](examples/hello-raw/src/lib.rs) shows this approach
and the extra lifetime management it needs.

## Workspace

- `crates/dbgmodel`: client and provider APIs.
- `crates/dbgmodel-sys`: COM wrappers used by the high-level crate.
- `crates/dbgmodel-macros`: procedural macros for provider declarations.
- `examples/hello`: a minimal extension.
- `examples/hello-ex`: higher-level provider example.
- `examples/hello-raw`: direct DbgModel COM example (uses `unchecked`).

## Requirements

- Windows
- Rust 1.82 or newer
- The Windows SDK / DbgEng headers and libraries for building extensions

See [Contributing](CONTRIBUTING.md) for test and packaging instructions.

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE),
at your option.

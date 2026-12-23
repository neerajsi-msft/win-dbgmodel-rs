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

## Conversions

`BoxObject` and `UnboxObject` convert between Rust values and debugger objects.
Boxing creates an object and needs a host; unboxing doesn't. Strings, primitive
numbers, booleans, host contexts, `Object`, and `Intrinsic` have conversions.
`()` and `Option::None` box as DbgModel's "no value"; a no-value object unboxes
as `Option::None` or `Intrinsic::Empty`, depending on the requested type.
You can implement the traits for your own types.

Use `Host::box_value` to box and `Object::unbox` to unbox. Built-in scalar,
string, and host-context conversions also support `TryFrom` and `TryInto`,
with either owned or borrowed `Object`s and `ObjectRef`s.
`Object::intrinsic` returns an owned `Intrinsic` enum: strings are copied,
interface values are identified without exposing the COM pointer, and
unsupported VARIANT types are reported explicitly.

## Provider models

A few attributes turn Rust functions into DbgModel members. The generated
adapters check argument counts, unbox arguments, and box results. Members can
return a value or a `Result`; Rust's snake_case names become PascalCase
debugger names unless overridden.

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

You don't have to register these yourself. `extension_entry!()` registers
declared models when the extension loads and detaches them when it
uninitializes. DbgEng can defer unloading the DLL while any COM provider
objects are still held by the debugger. A model's `registered_model()`
returns its handle, for example to create typed instances. When registration
depends on something only known at runtime, mark the model `manual` and
register it from an `initialize` callback; `create_dbgmodel_model_for` builds a
type model for the signatures you supply.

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
    fn values(&self) -> impl Iterator<Item = Result<u64, dbgmodel::Error>> + use<> {
        (0..self.0).map(Ok)
    }
}
```

The factory runs on `GetIterator` and again on `Reset`, so reset sees current
instance data. The iterator keeps the instance alive but must own its state:
copy or clone what you need rather than borrowing `self` or the host.
`use<>` keeps Rust 2024's `impl Iterator` from capturing the lifetime of `&self`.

Each `GetNext` advances once and boxes only the requested value. Yield `Err` to
report a traversal failure; use `None` for exhaustion. COM reserves `E_BOUNDS`
for exhaustion, so an item returning that error is reported as `E_FAIL`.
After either a failure or exhaustion, reset to start again.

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

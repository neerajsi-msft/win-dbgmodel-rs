# win-dbgmodel-rs

[![CI](https://github.com/neerajsi-msft/win-dbgmodel-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/neerajsi-msft/win-dbgmodel-rs/actions/workflows/ci.yml)

Write WinDbg extensions in Rust using the Debugger Data Model (DbgModel).
Read debugger objects such as processes and threads, add properties and
methods to them, or expose your own Rust types for use in `dx` expressions.

This is an independent Rust counterpart to Microsoft's `DbgModelClientEx.h`,
inspired by that MIT-licensed helper library and the public WinDbg-Samples.

## Getting started

You'll need Windows, Rust 1.82 or newer, the Windows SDK with DbgEng headers
and libraries, and WinDbg or CDB.

From the workspace root, run `cargo build -p hello`. Open a user-mode process
or dump in the debugger and run these commands, substituting your DLL path:

```text
.load "C:\path\to\win-dbgmodel-rs\target\debug\hello.dll"
dx @$curprocess.Hello
.unload hello.dll
```

The property returns `Hello from Rust DbgModel`. Open the [minimal extension][hello]
and look for `Hello::hello` to see how the Rust function becomes a property
on `Debugger.Models.Process`.

## Working examples

| To learn how to... | Open | Look for |
| --- | --- | --- |
| Add a property and export an extension | [hello] | `Hello::hello`, `#[derive(Default, dbgmodel::Extension)]` |
| Accept arguments and report an error | [hello-ex] | `HelloModel::add` |
| Walk a process's threads | [hello-ex] | `HelloModel::thread_count` |
| Share state between a getter and setter | [hello-ex] | `HelloModel::label`, `HelloModel::set_label` |
| Return a Rust struct and customize its display | [hello-ex] | `HelloModel::typed_point`, `SamplePoint::display` |
| Register models for native types | [hello-ex] | `type_registration_examples`, `register_loaded_modules` |
| Implement the minimal extension directly with COM | [hello-raw] | `HelloProperty`, `Registration` |

For more examples, the [host-services test extension][host-services] runs
inside CDB. Look for `Report::index_report` for optional arguments and
`ThreadIds::ids` for lazy iteration. The [CDB test][cdb-test] shows the
debugger commands and expected results.

## Core concepts

### The host and debugger objects

The framework supplies a `Host` token during initialization, callbacks, and
teardown. Keep an `Object` when you need to store a debugger handle between
callbacks. Bind it to the current host with `object.with(host)` to get an
`ObjectRef` for reading properties, calling methods, or iterating.

An `ObjectRef` carries its host through a chain of operations. For example,
`HelloModel::thread_count` in [hello-ex] starts with the process as an
`ObjectRef` and walks `Threads` without passing a separate host. Use
`detach()` to keep an owned handle after the callback returns.

### Rust values and debugger values

The macros unbox debugger arguments into Rust values and box return values
back into debugger objects. For explicit conversions, use `Object::unbox`
and `Host::box_value`. Implement `UnboxObject` or `BoxObject` for custom
conversions.

A missing value is different from an error. `None` and `()` become DbgModel's
"no value". Trailing `Option<T>` method arguments accept either an omitted
argument or an explicit "no value" as `None`.

### Strings and UTF-16

**Names** such as `view.get_key("Threads")` can be ordinary Rust strings.
Short names are encoded on the stack. For repeated lookups,
`view.get_key(dbgmodel::w!("Threads"))` uses a compile-time UTF-16 literal.

**Values** normally use `String` or `&str`. To pass Windows text back to the
debugger without losing embedded NULs or unpaired UTF-16 surrogates, use
`dbgmodel::BSTR`. See `SamplePoint::display_text` in [hello-ex].

### Collections and cancellation

Use `ObjectRef::iter` to walk a collection in one callback. For a traversal
that spans callbacks, `Object::cursor` keeps the iterator and takes a host
on each step. Compare `Probe::print_thread_ids` with `ThreadIds::ids` in
[host-services].

When exposing a collection, `#[dbgmodel::iterable]` takes a snapshot.
`#[dbgmodel::lazy_iterable]` produces one item at a time and starts a fresh
traversal on reset. Debugger cursors and lazy providers poll for interrupts,
return `E_ABORT` once, then stop. In other long-running operations, use
`host.check_interrupt()?`.

### Reporting errors

Return `Err` or use `?` in a property getter. `dx` shows the diagnostic
beside the property and continues displaying its siblings. Rust callers
receive the failing HRESULT and can inspect `Error::error_object`.

Use `ResultExt::or_error_object` only when the getter should *succeed* with
an error object as its value. Compare `Report::unavailable` and
`Report::detail` in [host-services]. Both approaches propagate cancellation.

### Mutable state and reentrancy

An engine call can invoke your extension again before the first callback
returns. Keep shared mutable state in a `ModelCell`. A shared borrow can
span engine calls; an exclusive borrow prevents calls through the borrowed
host token. Conflicting borrows return an error rather than panicking.

For Rust-owned instances, the framework manages these borrows. A member
taking `&self` can use the host. A member taking `&mut self` cannot; the
framework unboxes arguments before the exclusive borrow and boxes the result
afterward. Compare `SamplePoint::display` and `SamplePoint::double` in [hello-ex].

## Choosing a provider model

| What you want to expose | What to use |
| --- | --- |
| New members on a named debugger model | `#[dbgmodel::extend("Debugger.Models.Process")]` |
| A Rust-owned instance | `#[derive(dbgmodel::DbgModel)]` on the struct and `#[dbgmodel::instance_model]` on one impl |
| A read-only field on that instance | `#[dbgmodel_property]` on the field; unmarked fields stay private to Rust |
| A computed property or callable method | `#[dbgmodel::property]` or `#[dbgmodel::method]` |
| A base model for a native type | `#[dbgmodel::type_model("...")]` |
| Additional members on an existing native type model | `#[dbgmodel::type_extension("...")]` |

Member names default to PascalCase. `dx -h -v @$curprocess` shows generated
method signatures and the first paragraph of each member's doc comments.
Use `name = "..."` or `help = "..."` to override the defaults, or `help = ""`
to suppress help.

In [hello], `#[derive(dbgmodel::Extension)]` exports the DLL entry points
and `#[dbgmodel(models(process))]` selects the `#[dbgmodel::models]` module
to register. For several modules, list them in registration order as in
[hello-ex]. If you manage all registrations yourself, use `extension_entry!`
instead of the derive, as in [hello-raw].

## Crates and API documentation

Start with [dbgmodel](crates/dbgmodel/src/lib.rs) for the client and provider
APIs. It re-exports the attributes and derives from
[dbgmodel-macros](crates/dbgmodel-macros/src/lib.rs). The `unchecked` feature
exposes [dbgmodel-sys](crates/dbgmodel-sys/src/lib.rs) for direct COM access.
Raw calls bypass the host token's reentrancy checks.

Run `cargo doc -p dbgmodel --all-features --no-deps --open` to browse the
API reference locally. See [Contributing](CONTRIBUTING.md) for build, test,
and packaging instructions.

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE),
at your option.

[hello]: examples/hello/src/lib.rs
[hello-ex]: examples/hello-ex/src/lib.rs
[hello-raw]: examples/hello-raw/src/lib.rs
[host-services]: tests/host-services/src/lib.rs
[cdb-test]: examples/hello-ex/tests/host_services/mod.rs

# Contributing

Build on Windows with the MSVC Rust toolchain. Install
[Debugging Tools for Windows](https://learn.microsoft.com/windows-hardware/drivers/debugger/debugger-download-tools)
from the Windows SDK. Put the debugger directory on `PATH` for the DbgEng
integration tests; CI provisions the tools and sets `CDB` explicitly.

```powershell
cargo build --workspace --locked
cargo test --workspace --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
```

The CDB tests load the `hello-ex` and `host-services` DLLs, so build the
workspace first. They look beside `hello-target.exe` unless `HELLO_EX_DLL`
and `HOST_SERVICES_DLL` specify the respective DLL paths.
Set `CDB` to its full executable path to require the tests; an invalid
configured path fails. With no `CDB` and no debugger found locally, only the
CDB tests are skipped. The host services test creates a small minidump of
`hello-target` and opens two copies to check cross-session lookup. It keeps
the dumps and debugger logs in a temporary directory and removes it on exit.

For publication, package `dbgmodel-macros` and `dbgmodel-sys` first. The
`dbgmodel` package depends on those same versions; verify it against the
registry once they are available there. Confirm the intended public Git
author and committer identities before publishing.

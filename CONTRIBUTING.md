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

The CDB test runs `hello-target` live and loads the built `hello-ex` DLL,
so the build must come first. It looks beside `hello-target.exe` unless
`HELLO_EX_DLL` specifies the full path to the DLL.
Set `CDB` to its full executable path to require the test; an invalid
configured path fails. With no `CDB` and no debugger found locally, only the
CDB test is skipped. The test does not create a dump or a debugger profile.

For publication, package `dbgmodel-macros` and `dbgmodel-sys` first. The
`dbgmodel` package depends on those same versions; verify it against the
registry once they are available there. Confirm the intended public Git
author and committer identities before publishing.

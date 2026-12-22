//! A minimal extension that adds `Hello` to the current process.
#![cfg(windows)]

struct Hello;

#[dbgmodel::extend("Debugger.Models.Process")]
impl Hello {
    #[dbgmodel::property]
    fn hello() -> &'static str {
        "Hello from Rust DbgModel"
    }
}

dbgmodel::extension_entry!();

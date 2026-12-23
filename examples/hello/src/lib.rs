//! A minimal extension that adds `Hello` to the current process.
#![cfg(windows)]

#[derive(Default, dbgmodel::Extension)]
#[dbgmodel(models(process))]
struct Hello;

#[dbgmodel::models]
mod process {
    #[dbgmodel::extend("Debugger.Models.Process")]
    impl super::Hello {
        #[dbgmodel::property]
        fn hello() -> &'static str {
            "Hello from Rust DbgModel"
        }
    }
}

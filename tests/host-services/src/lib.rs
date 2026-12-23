//! Debugger-side fixture for the CDB host service tests.

#![cfg(windows)]

use std::cell::Cell;

use dbgmodel::{Error, Host, HostContext, ObjectRef};

struct Session;

#[dbgmodel::extend("Debugger.Models.Session")]
impl Session {
    #[dbgmodel::property]
    fn target_kind(host: &Host) -> Result<String, Error> {
        Ok(format!("{:?}", host.current_target_kind()?))
    }

    #[dbgmodel::method]
    fn dump_path(host: &Host) -> Result<String, Error> {
        let Some(path) = host.current_dump_path()? else {
            return Ok("none".into());
        };
        Ok(path.display().to_string())
    }

    #[dbgmodel::method]
    fn fixture_pdb(host: &Host) -> Result<String, Error> {
        let module = host.find_module("hello_target")?;
        let Some(pdb) = host.current_target_pdb(&module)? else {
            return Ok("unavailable".into());
        };
        Ok(format!("{:?}:{}:{}", pdb.guid, pdb.dbi_age, pdb.unmatched))
    }

    #[dbgmodel::method]
    fn process_context(session: ObjectRef<'_>) -> Result<HostContext, Error> {
        let process = session
            .get_key("Processes")?
            .iter()?
            .next()
            .ok_or_else(|| Error::failed("fixture session has no process"))??;
        process.value().context()
    }

    #[dbgmodel::method]
    fn lookup(host: &Host, context: HostContext) -> Result<String, Error> {
        let current = host.current_context()?;
        if context.is_equal_to(&host.current_process()?.context()?)? {
            return Err(Error::failed("expected a different target"));
        }
        let module = host.find_module_in_context(&context, "hello_target")?;
        let ty = host.find_type_in_context(&context, "hello_target", "hello_target::Fixture")?;
        let object = host.create_typed_object(Some(&context), module.base_location()?, &ty)?;
        Ok(format!(
            "module={} type={} object={} rejected={} unchanged={}",
            module.as_symbol().context()?.is_equal_to(&context)?,
            ty.as_symbol().context()?.is_equal_to(&context)?,
            object.context()?.is_equal_to(&context)?,
            host.current_target_pdb(&module).is_err(),
            current.is_equal_to(&host.current_context()?)?,
        ))
    }
}

const ALIAS: &str = "rust_host_probe";
thread_local! {
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

fn initialize(host: &mut Host) -> Result<(), Error> {
    let function = host.function_object(|host, args| {
        if host.poll_user_interrupt()? {
            return Err(Error::aborted("interrupted"));
        }
        host.output("literal 100% %s %p <b>text</b>\nsecond line \u{03bb}\n")?;
        host.box_value(&(args.len() as u64))
    })?;
    host.create_function_alias(ALIAS, &function)?;
    REGISTERED.set(true);
    Ok(())
}

fn uninitialize(host: &mut Host) {
    if REGISTERED.replace(false) {
        if let Err(error) = host.destroy_function_alias(ALIAS) {
            eprintln!("failed to remove {ALIAS}: {error}");
        }
    }
}

dbgmodel::extension_entry!(initialize = initialize, uninitialize = uninitialize);

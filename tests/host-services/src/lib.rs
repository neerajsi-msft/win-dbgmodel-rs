//! Debugger-side fixture for the CDB host service tests.

#![cfg(windows)]

#[derive(Default, dbgmodel::Extension)]
#[dbgmodel(models(session))]
struct Probe {
    calls: std::cell::Cell<u64>,
}

#[dbgmodel::models]
mod session {
    use super::Probe;
    use dbgmodel::{Cursor, Error, Host, HostContext, Object, ObjectRef, ResultExt};

    #[derive(dbgmodel::DbgModel)]
    struct Report {
        #[dbgmodel_property]
        count: u64,
    }

    #[dbgmodel::instance_model]
    impl Report {
        #[dbgmodel::property]
        fn detail(&self, host: &Host) -> Result<Object, Error> {
            Err::<u64, _>(Error::failed("detail unavailable")).or_error_object(host)
        }

        #[dbgmodel::property]
        fn unavailable(&self) -> Result<u64, Error> {
            Err(Error::failed("getter failed"))
        }

        /// Shows the supplied options.
        #[dbgmodel::method(name = "Index")]
        fn index_report(
            &self,
            _host: &Host,
            _context: ObjectRef<'_>,
            force: Option<bool>,
            path: Option<String>,
        ) -> String {
            format!(
                "{}:{}",
                force.unwrap_or(false),
                path.as_deref().unwrap_or("default")
            )
        }
    }

    #[derive(dbgmodel::DbgModel)]
    struct ThreadIds(Object);

    #[dbgmodel::instance_model]
    impl ThreadIds {
        #[dbgmodel::lazy_iterable]
        fn ids(&self, host: &Host) -> Result<impl Cursor<Item = Object> + use<>, Error> {
            Ok(self
                .0
                .cursor(host)?
                .map_with_host(|host, thread| Ok(thread.with(host).get_key("Id")?.detach())))
        }
    }

    #[dbgmodel::extend("Debugger.Models.Session")]
    impl Probe {
        #[dbgmodel::property]
        fn report() -> Report {
            Report { count: 42 }
        }

        #[dbgmodel::property]
        fn alias_calls(&self) -> u64 {
            self.calls.get()
        }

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
        fn print_thread_ids(host: &Host) -> Result<u64, Error> {
            let mut count = 0;
            for thread in host.current_process()?.get_key("Threads")?.iter()? {
                let id = thread?.value().get_key("Id")?.unbox::<u64>()?;
                host.output(&format!("walked thread: {id:x}\n"))?;
                count += 1;
            }
            Ok(count)
        }

        #[dbgmodel::property]
        fn thread_ids(host: &Host) -> Result<ThreadIds, Error> {
            Ok(ThreadIds(
                host.current_process()?.get_key("Threads")?.detach(),
            ))
        }

        #[dbgmodel::method]
        fn lookup(host: &Host, context: HostContext) -> Result<String, Error> {
            let current = host.current_context()?;
            if context.is_equal_to(&host.current_process()?.context()?)? {
                return Err(Error::failed("expected a different target"));
            }
            let module = host.find_module_in_context(&context, "hello_target")?;
            let ty =
                host.find_type_in_context(&context, "hello_target", "hello_target::Fixture")?;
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

        #[dbgmodel::function_alias("rust_host_probe")]
        fn probe(&self, host: &Host, args: &[Object]) -> Result<u64, Error> {
            host.check_interrupt()?;
            self.calls.set(self.calls.get() + 1);
            host.output("literal 100% %s %p <b>text</b>\nsecond line \u{03bb}\n")?;
            Ok(args.len() as u64)
        }
    }
}

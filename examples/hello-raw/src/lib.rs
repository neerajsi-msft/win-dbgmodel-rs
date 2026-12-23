//! A provider written directly against the raw `dbgmodel-sys` layer through
//! `dbgmodel::unchecked`. Calls made this way are not checked for
//! reentrancy by the host token.

#![cfg(windows)]

use std::cell::RefCell;
use std::rc::Rc;

use dbgmodel::unchecked::sys::manager::DataModelManager;
use dbgmodel::unchecked::sys::{bstr_from_str, provider, Intrinsic, ModelObject, ModelResult};
use dbgmodel::unchecked::windows::Win32::Foundation::E_NOTIMPL;
use dbgmodel::unchecked::{self};
use dbgmodel::{Error, Host};
use widestring::u16cstr;

struct Registration {
    parent: ModelObject,
    model: ModelObject,
    linked: bool,
}

impl Registration {
    fn unregister(&mut self) -> Result<(), Error> {
        if self.linked {
            self.parent.remove_parent_model(&self.model)?;
            self.linked = false;
        }
        Ok(())
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Err(error) = self.unregister() {
            eprintln!("failed to remove hello-raw model: {error}");
        }
    }
}

struct HelloModel {}

impl provider::DataModelConcept for HelloModel {
    fn name(&self) -> Option<&str> {
        None
    }
}

struct HelloProperty {
    manager: DataModelManager,
}

impl provider::PropertyAccessor for HelloProperty {
    fn get_value(&self, _context: &ModelObject) -> ModelResult<ModelObject> {
        self.manager
            .intrinsic_object(Intrinsic::String(bstr_from_str(
                "Hello from raw DbgModel COM",
            )?))
            .map_err(Into::into)
    }

    fn set_value(
        &self,
        _context: &ModelObject,
        _value: &ModelObject,
    ) -> dbgmodel::windows_core::Result<()> {
        Err(dbgmodel::windows_core::Error::from_hresult(E_NOTIMPL))
    }
}

thread_local! {
    static REGISTRATION: RefCell<Option<Registration>> = const { RefCell::new(None) };
}

fn initialize(host: &mut Host) -> Result<(), Error> {
    if REGISTRATION.with(|slot| slot.borrow().is_some()) {
        return Err(Error::failed("hello-raw is already initialized"));
    }

    let manager = unchecked::manager(host).clone();
    let parent = manager.acquire_named_model(u16cstr!("Debugger.Models.Process"))?;
    let model =
        manager.data_model_object(&provider::data_model_concept_object(Rc::new(HelloModel {})))?;
    let property = manager.property_accessor_object(&provider::property_accessor_object(
        Rc::new(HelloProperty {
            manager: manager.clone(),
        }),
    ))?;
    model.set_key(u16cstr!("Hello"), &property, None)?;
    parent.add_parent_model(&model, None, false)?;

    let registration = Registration {
        parent,
        model,
        linked: true,
    };
    REGISTRATION.with(|slot| *slot.borrow_mut() = Some(registration));
    Ok(())
}

fn uninitialize(_host: &mut Host) {
    if let Some(mut registration) = REGISTRATION.with(|slot| slot.borrow_mut().take()) {
        registration
            .unregister()
            .expect("failed to unregister hello-raw model");
    }
}

dbgmodel::extension_entry!(initialize = initialize, uninitialize = uninitialize);

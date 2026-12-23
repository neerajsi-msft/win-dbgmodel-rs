#![cfg(windows)]

#[cfg(feature = "unchecked")]
#[test]
fn native_strings_round_trip_through_methods_and_display() {
    use dbgmodel::BSTR;

    struct Text(BSTR);
    #[dbgmodel::instance_model(manual)]
    impl Text {
        #[dbgmodel::display]
        fn display(&self) -> &BSTR {
            &self.0
        }

        #[dbgmodel::method]
        fn echo(&self, text: BSTR) -> BSTR {
            text
        }
    }

    let (manager, debug_host) = dbgmodel_sys::manager::acquire_data_model().unwrap();
    dbgmodel::unchecked::with_interfaces(manager, debug_host, |host| {
        let units = [0x41, 0xd800, 0, 0x42];
        let model = Text::register_dbgmodel_instance_model(host).unwrap();
        let instance = model
            .create_instance(host, Text(BSTR::from_wide(&units)))
            .unwrap();
        let view = instance.with(host);
        let display = view.to_display_bstr(None).unwrap();
        assert_eq!(&*display, &units);
        let output = view
            .call_method(dbgmodel::w!("Echo"), &[host.box_value(display).unwrap()])
            .unwrap();
        assert_eq!(&*output.unbox::<BSTR>().unwrap(), &units);
    });
}

#[dbgmodel::extend("Debugger.Models.Process")]
#[cfg(any())]
impl DisabledExtension {
    #[dbgmodel::property]
    fn hello() -> &'static str {
        "unreachable"
    }
}

#[test]
fn conditional_provider_members_compile() {
    struct Extension;
    #[dbgmodel::extend("Debugger.Models.Process", manual)]
    impl Extension {
        #[cfg(any())]
        #[dbgmodel::property]
        fn excluded() -> u64 {
            0
        }

        #[cfg_attr(all(), cfg(any()), inline)]
        #[dbgmodel::method]
        fn also_excluded() {}

        /// The current
        /// value.
        ///
        /// This paragraph is for Rust readers only.
        #[dbgmodel::property(setter = set_value)]
        fn value() -> u64 {
            1
        }

        #[cfg(any())]
        fn set_value(_value: u64) {}

        #[dbgmodel::property]
        fn included() -> u64 {
            1
        }
    }

    struct Instance;
    #[dbgmodel::instance_model(manual, name = "Rust.DbgModel.ConditionalTest")]
    impl Instance {
        #[dbgmodel::display]
        fn display(&self) -> u64 {
            self.value()
        }

        #[dbgmodel::constructor]
        fn new() -> Self {
            Self
        }

        #[cfg(any())]
        #[dbgmodel::constructor]
        fn excluded_constructor() -> Self {
            Self
        }

        /// Rust documentation for the getter.
        #[dbgmodel::property(setter = set_value, help = "The current value.")]
        fn value(&self) -> u64 {
            42
        }

        #[cfg_attr(all(), cfg_attr(all(), cfg(any())))]
        fn set_value(&mut self, _value: u64) {}

        #[dbgmodel::indexer(setter = set_at)]
        fn at(&self, index: u64) -> u64 {
            index
        }

        #[cfg(any())]
        fn set_at(&mut self, _index: u64, _value: u64) {}

        #[cfg(any())]
        #[dbgmodel::lazy_iterable]
        fn excluded_values(&self) -> NotDefined {
            unreachable!()
        }

        #[dbgmodel::lazy_iterable]
        fn values(&self) -> impl Iterator<Item = Result<u64, dbgmodel::Error>> + use<> {
            (0..self.value()).map(Ok)
        }

        #[cfg_attr(all(), cfg(any()))]
        #[dbgmodel::deconstructor]
        fn excluded_deconstructor(&self) {}

        #[cfg(any())]
        #[dbgmodel::method]
        fn excluded(&self) {}

        /// Only for Rust readers.
        #[dbgmodel::property(help = "")]
        fn included(&self) -> u64 {
            1
        }
    }

    let _ = Extension::create_dbgmodel_model;
    let _ = Instance::register_dbgmodel_instance_model;
    assert_eq!(Extension::value(), 1);
    assert_eq!(Extension::included(), 1);
    assert_eq!(Instance.included(), 1);

    #[cfg(feature = "unchecked")]
    {
        let (manager, debug_host) = dbgmodel_sys::manager::acquire_data_model().unwrap();
        dbgmodel::unchecked::with_interfaces(manager, debug_host, |host| {
            let extension = Extension::create_dbgmodel_model(host).unwrap();
            let model = Instance::register_dbgmodel_instance_model(host).unwrap();
            let instance = model.construct_instance(host, &[]).unwrap();
            let replacement = host.box_value(7u64).unwrap();
            for (object, expected) in [(extension.model_object(), 1), (&instance, 42)] {
                let view = object.with(host);
                let (_, metadata) = view.get_key_object("Value").unwrap();
                let help = metadata.unwrap().get_key(host, "Help").unwrap();
                assert_eq!(help.unbox::<String>().unwrap(), "The current value.");
                assert!(view.get_key_object("Included").unwrap().1.is_none());
                assert_eq!(
                    view.get_key("Value").unwrap().unbox::<u64>().unwrap(),
                    expected
                );
                assert!(view.set_key_value("Value", &replacement).is_err());
            }
            let view = instance.with(host);
            assert_eq!(view.to_display_string(None).unwrap(), "42");
            let first = view.iter().unwrap().next().unwrap().unwrap();
            assert_eq!(first.value().unbox::<u64>().unwrap(), 0);
            let indices = [host.box_value(5u64).unwrap()];
            assert_eq!(view.index(&indices).unwrap().unbox::<u64>().unwrap(), 5);
            assert!(view.set_index(&indices, &replacement).is_err());
        });
    }
}

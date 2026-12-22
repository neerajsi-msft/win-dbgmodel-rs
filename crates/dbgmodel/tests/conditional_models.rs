#![cfg(windows)]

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
        #[cfg(any())]
        #[dbgmodel::constructor]
        fn excluded_constructor() -> Self {
            Self
        }

        #[cfg_attr(all(), cfg(any()))]
        #[dbgmodel::deconstructor]
        fn excluded_deconstructor(&self) {}

        #[cfg(any())]
        #[dbgmodel::method]
        fn excluded(&self) {}

        #[dbgmodel::property]
        fn included(&self) -> u64 {
            1
        }
    }

    let _ = Extension::create_dbgmodel_model;
    let _ = Instance::register_dbgmodel_instance_model;
    assert_eq!(Extension::value(), 1);
    assert_eq!(Extension::included(), 1);
    assert_eq!(Instance.included(), 1);
}

use std::collections::HashMap;

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::quote;
use syn::punctuated::Punctuated;
use syn::{
    parse_macro_input, parse_quote, Attribute, Expr, FnArg, Ident, ImplItem, ImplItemFn, ItemImpl,
    Lit, LitStr, Meta, Pat, PatType, Receiver, ReturnType, Signature, Token, Type,
};

mod composition;
mod fields;

/// Declares the backing struct of an [`macro@instance_model`].
/// Only fields marked `#[dbgmodel_property]` are exposed, read-only by default.
/// The getter boxes `&self.field`, so the borrowed field type must implement
/// `BoxObject`. Names default to PascalCase and help to the first doc paragraph.
/// Override either with `#[dbgmodel_property(name = "ID", help = "...")]`.
///
/// `#[dbgmodel_property(writable)]` assigns directly to the stored Rust field.
/// The field type must implement `UnboxObject`. For validation or other custom
/// behavior, use `#[dbgmodel::property(setter = ...)]` on a getter instead.
#[proc_macro_derive(DbgModel, attributes(dbgmodel_property))]
pub fn derive_dbgmodel(item: TokenStream) -> TokenStream {
    fields::derive(parse_macro_input!(item as syn::DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Generates DbgEng exports for this state struct. List inline model modules
/// with `#[dbgmodel(models(points, session::bindings))]`. State is built with
/// `Default` or `#[dbgmodel(initialize = MyState::new)]`, a function taking
/// `&mut Host` and returning `Result<Self, Error>`. Do not also invoke
/// `extension_entry!`. Modules register in list order and detach in reverse.
#[proc_macro_derive(Extension, attributes(dbgmodel))]
pub fn derive_extension(item: TokenStream) -> TokenStream {
    composition::derive(parse_macro_input!(item as syn::DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Groups direct model implementations in an inline module for the
/// [`Extension`](derive@Extension) derive. Each non-manual model registers
/// in source order. Named and native model members on the extension state
/// can take `&self`. Annotate an inherent method with
/// `#[function_alias("my_command")]` for a receiver-less debugger alias.
#[proc_macro_attribute]
pub fn models(attr: TokenStream, item: TokenStream) -> TokenStream {
    parse_macro_input!(attr as syn::parse::Nothing);
    composition::models(parse_macro_input!(item as syn::ItemMod))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Marks an alias on an inherent method inside a [`macro@models`] module.
#[proc_macro_attribute]
pub fn function_alias(_: TokenStream, _: TokenStream) -> TokenStream {
    quote!(::core::compile_error!("`function_alias` requires a `#[dbgmodel::models]` module");)
        .into()
}

/// Extends a named debugger model, such as `Debugger.Models.Process`, with
/// the annotated implementation's members:
/// `#[dbgmodel::extend("Debugger.Models.Process")]`.
///
/// Mark members with `#[property]` or `#[method]`. In a [`macro@models`]
/// module, methods on the extension state may take `&self`. Standalone
/// implementations use associated functions and `dbgmodel::extension_entry!`;
/// `registered_model()` returns the live `ExtensionModel`. With `manual`,
/// use `create_dbgmodel_model(host)` and register the result yourself.
///
/// Member functions are ordinary Rust functions. Before their value
/// parameters they may take, in any order, a `&Host` or `&mut Host`
/// parameter receiving the host token and a context parameter receiving the
/// context object: either `&Object` or the host-bound view `ObjectRef<'_>`
/// (or `&ObjectRef<'_>`), which offers engine operations directly
/// (`context.get_key("Threads")?.iter()?`). An `ObjectRef` borrows the host,
/// so it cannot be combined with `&mut Host`; its `host()` method returns
/// the token. Remaining method parameters are unboxed with `UnboxObject` (a
/// single `&[Object]` parameter receives the raw arguments), and return
/// values are boxed with `BoxObject`. Functions may return `T` or
/// `Result<T, E>` where `E: Into<Error>`. The special parameters are
/// recognized by the last segment of their type path (`Host`,
/// `dbgmodel::Host`, `ObjectRef`, ...).
/// Trailing `Option<T>` method arguments may be omitted. Both omission and
/// a DbgModel "no value" object pass `None` to the method.
///
/// Members are exposed using the PascalCase form of the function name unless
/// overridden with `name = "..."`. Writable properties name their setter:
/// `#[property(setter = set_label)]`. If `cfg` disables the setter, the
/// property remains readable.
/// Methods and properties use the first paragraph of the function's `///`
/// comments as debugger help. Method help starts with the call signature,
/// e.g. `Find(Name, [SearchPath])`, even without a description. Override
/// the description with `help = "..."` or suppress all help with `help = ""`.
///
/// Members may be re-entered by DbgModel calls they make. Keep mutable state
/// in a `dbgmodel::ModelCell`: with `&mut Host` a member can borrow it
/// exclusively, and the compiler rejects engine calls through the borrowed
/// token. See the `dbgmodel` crate's reentrancy documentation.
#[proc_macro_attribute]
pub fn extend(attributes: TokenStream, item: TokenStream) -> TokenStream {
    expand_target(Target::Extend, attributes, item)
}

/// Registers the annotated implementation as the model for a native type:
/// `#[dbgmodel::type_model("_LIST_ENTRY")]`.
///
/// Members are written as for [`macro@extend`]. By default the signature
/// matches the type in any module. `module = "ntdll"` or
/// `module = ["ntdll", "kernelbase"]` restricts it to the named modules, and
/// `min_version = "..."` / `max_version = "..."` further restrict those
/// modules' versions. The generated `TYPE_SIGNATURE` constant and
/// `create_dbgmodel_model_for(host, &[TypeSignature])` cover signatures that
/// are only known at runtime; combine them with `manual`.
#[proc_macro_attribute]
pub fn type_model(attributes: TokenStream, item: TokenStream) -> TokenStream {
    expand_target(Target::TypeModel, attributes, item)
}

/// Extends the existing model of a native type:
/// `#[dbgmodel::type_extension("_LIST_ENTRY")]`.
///
/// Accepts the same options as [`macro@type_model`].
#[proc_macro_attribute]
pub fn type_extension(attributes: TokenStream, item: TokenStream) -> TokenStream {
    expand_target(Target::TypeExtension, attributes, item)
}

fn expand_target(target: Target, attributes: TokenStream, item: TokenStream) -> TokenStream {
    let implementation = parse_macro_input!(item as ItemImpl);
    syn::parse::Parser::parse(
        |input: syn::parse::ParseStream| TargetOptions::parse(target, input),
        attributes,
    )
    .and_then(|options| expand_model(options, implementation, None))
    .unwrap_or_else(syn::Error::into_compile_error)
    .into()
}

/// Registers the annotated implementation as a `TypedInstanceModel<Self>`.
///
/// Derive [`derive@DbgModel`] on the struct, even when all its properties
/// are implemented as functions. Use one annotated impl per struct.
///
/// Unless the `manual` option is given, the model is registered when the
/// extension loads and unregistered when it unloads, and the generated
/// `registered_model()` returns the live `TypedInstanceModel`, for example to
/// create instances. Automatic models implement `InstanceModel` and
/// `BoxObject`: returning `Self` moves it into a new debugger instance.
/// `register_dbgmodel_instance_model(host)` creates a
/// separate copy for code that registers models itself. Members take `&self`
/// (or `&mut self` for setters and mutating methods) and receive the Rust
/// value stored on the DbgModel instance. After the receiver and before the
/// value parameters, members may take, in either order, a context parameter
/// receiving the instance object and, for `&self` members only, a `&Host`
/// parameter receiving the host token. The context parameter is `&Object`
/// or, for `&self` members only, the host-bound `ObjectRef<'_>` /
/// `&ObjectRef<'_>`.
///
/// The value is borrowed for the duration of each member call: shared for
/// `&self`, exclusive for `&mut self`. Because the exclusive borrow must not
/// span an engine call that could re-enter the extension, `&mut self`
/// members cannot take a `Host` or an `ObjectRef`: their arguments are
/// unboxed before the
/// borrow and their result is boxed after it. A re-entrant `&mut self` call
/// on an instance whose caller holds a shared borrow fails with
/// `E_ILLEGAL_METHOD_CALL`.
///
/// Constructors take no receiver and may take a `&Host` or `&mut Host`.
/// A `#[display]` member can take a final `Option<&Metadata>` to read the
/// caller's formatting preferences, such as `PreferredRadix`.
/// Return `String` or `&str` for Rust text, or `dbgmodel::BSTR` or `&BSTR`
/// to preserve native UTF-16. Other results are formatted with `ToString`.
/// Methods and properties support the same doc comments and `help` override
/// as [`macro@extend`].
///
/// Supported member attributes: `#[property]`, `#[method]`, `#[display]`,
/// `#[iterable]`, `#[lazy_iterable]`, `#[indexer]`, `#[equatable]`, `#[comparable]`,
/// `#[constructor]`, and `#[deconstructor]`. Model options are
/// `name = "..."` (registers a named model, required for construction),
/// `display` (uses the type's `std::fmt::Display` implementation), and
/// `manual`.
/// Only one iteration member may be enabled.
/// An `#[iterable]` member eagerly materializes and boxes all its items
/// when iteration starts. Use `#[lazy_iterable]` instead to return an owned
/// iterator yielding `V` or `Result<V, dbgmodel::Error>` where `V: BoxObject`.
/// Return a `dbgmodel::Cursor<Item = V>` to receive a host on each step.
/// In Rust 2024, use `+ use<>` on the opaque return type to avoid capturing `&self`.
/// The member runs once per iterator creation or reset; each `GetNext`
/// advances the iterator and boxes just one item.
/// A property or indexer whose setter is disabled by `cfg` is read-only.
#[proc_macro_attribute]
pub fn instance_model(attributes: TokenStream, item: TokenStream) -> TokenStream {
    let attributes =
        parse_macro_input!(attributes with Punctuated::<Meta, Token![,]>::parse_terminated);
    let implementation = parse_macro_input!(item as ItemImpl);
    expand_instance_model(attributes, implementation, None)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

macro_rules! member_attribute {
    ($($name:ident),* $(,)?) => {
        $(
            /// Marks a member of a model implementation.
            #[proc_macro_attribute]
            pub fn $name(_attributes: TokenStream, _item: TokenStream) -> TokenStream {
                syn::Error::new(
                    Span::call_site(),
                    concat!(
                        "`#[",
                        stringify!($name),
                        "]` must be used inside a `#[dbgmodel::extend]`, `#[dbgmodel::type_model]`, `#[dbgmodel::type_extension]`, or `#[dbgmodel::instance_model]` implementation",
                    ),
                )
                .into_compile_error()
                .into()
            }
        )*
        const MEMBER_ATTRIBUTES: &[&str] = &[$(stringify!($name)),*];
    };
}

member_attribute!(
    property,
    method,
    display,
    iterable,
    lazy_iterable,
    indexer,
    equatable,
    comparable,
    constructor,
    deconstructor,
);

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Extend,
    TypeModel,
    TypeExtension,
}

struct TargetOptions {
    target: Target,
    name: LitStr,
    modules: Vec<LitStr>,
    min_version: Option<LitStr>,
    max_version: Option<LitStr>,
    manual: bool,
}

impl TargetOptions {
    fn parse(target: Target, input: syn::parse::ParseStream) -> syn::Result<Self> {
        let name: LitStr = input.parse().map_err(|error| {
            let expected = if target == Target::Extend {
                "expected the parent model name, such as \"Debugger.Models.Process\""
            } else {
                "expected a type signature, such as \"_LIST_ENTRY\""
            };
            syn::Error::new(error.span(), expected)
        })?;
        let mut options = Self {
            target,
            name,
            modules: Vec::new(),
            min_version: None,
            max_version: None,
            manual: false,
        };
        while !input.is_empty() {
            input.parse::<Token![,]>()?;
            if input.is_empty() {
                break;
            }
            let option: Ident = input.parse()?;
            match option.to_string().as_str() {
                "manual" => options.manual = true,
                "module" if target != Target::Extend => {
                    input.parse::<Token![=]>()?;
                    if !options.modules.is_empty() {
                        return Err(syn::Error::new_spanned(option, "duplicate `module`"));
                    }
                    if input.peek(syn::token::Bracket) {
                        let content;
                        let brackets = syn::bracketed!(content in input);
                        options.modules =
                            Punctuated::<LitStr, Token![,]>::parse_terminated(&content)?
                                .into_iter()
                                .collect();
                        if options.modules.is_empty() {
                            return Err(syn::Error::new(
                                brackets.span.join(),
                                "`module` list must not be empty",
                            ));
                        }
                    } else {
                        options.modules = vec![input.parse()?];
                    }
                }
                "min_version" if target != Target::Extend => {
                    input.parse::<Token![=]>()?;
                    options.min_version = Some(input.parse()?);
                }
                "max_version" if target != Target::Extend => {
                    input.parse::<Token![=]>()?;
                    options.max_version = Some(input.parse()?);
                }
                _ => {
                    let expected = if target == Target::Extend {
                        "expected `manual`"
                    } else {
                        "expected `module`, `min_version`, `max_version`, or `manual`"
                    };
                    return Err(syn::Error::new_spanned(option, expected));
                }
            }
        }
        if options.modules.is_empty() {
            if let Some(version) = options
                .min_version
                .as_ref()
                .or(options.max_version.as_ref())
            {
                return Err(syn::Error::new_spanned(
                    version,
                    "version bounds require `module`",
                ));
            }
        }
        Ok(options)
    }
}

fn expand_model(
    options: TargetOptions,
    mut implementation: ItemImpl,
    group: Option<&mut composition::Group>,
) -> syn::Result<Tokens> {
    let target_name = &options.name;
    let self_ty = implementation.self_ty.clone();
    let grouped = group.is_some();
    let owner = if grouped {
        quote!(<#self_ty>)
    } else {
        quote!(Self)
    };
    let signatures = signatures(&implementation);
    let mut registrations = Vec::new();
    for function in member_functions(&mut implementation) {
        let (kind, options, attribute) = take_member_attribute(function)?;
        let condition = cfg_condition(&function.attrs)?;
        let signature = &function.sig;
        let shape = Shape::analyze(signature)?;
        shape.check_extension_receiver(grouped)?;
        let name = options.exposed_name(signature);
        let registration = match kind {
            "property" => {
                let member = options.member(&name);
                shape.expect_values(signature, 0, "property getters")?;
                let get = box_result(&lift(
                    &shape.extension_call(&owner, signature, &[]),
                    signature,
                ));
                let getter = shape.callback(quote!(|__host, __context|), get);
                setter_registration(
                    &signatures,
                    options.setter.as_ref(),
                    quote! {
                        extension.add_read_only_property(#member, #getter)?;
                    },
                    |setter_signature| {
                        let setter_shape = Shape::analyze(setter_signature)?;
                        setter_shape.check_extension_receiver(grouped)?;
                        setter_shape.expect_values(setter_signature, 1, "property setters")?;
                        let set = discard(&lift(
                            &setter_shape.extension_call(
                                &owner,
                                setter_signature,
                                &[unbox_value()],
                            ),
                            setter_signature,
                        ));
                        let setter =
                            setter_shape.callback(quote!(|__host, __context, __value|), set);
                        Ok(quote! { extension.add_property(#member, #getter, #setter)?; })
                    },
                )?
            }
            "method" => {
                options.reject_setter()?;
                let (member, arity, arguments) = shape.method(&name, &options)?;
                let call = box_result(&lift(
                    &shape.extension_call(&owner, signature, &arguments),
                    signature,
                ));
                let callback = shape.callback(
                    quote!(|__host, __context, __arguments|),
                    quote!(#arity #call),
                );
                quote! { extension.add_method(#member, #callback)?; }
            }
            other => {
                return Err(syn::Error::new_spanned(
                    attribute,
                    format!(
                        "`#[{other}]` is only supported in `#[dbgmodel::instance_model]` implementations"
                    ),
                ));
            }
        };
        registrations.push(quote!(#[cfg(#condition)] { #registration }));
    }

    if registrations.is_empty() {
        return Err(syn::Error::new_spanned(
            &implementation.self_ty,
            "model implementation must contain at least one #[property] or #[method]",
        ));
    }

    let create_body = if options.target == Target::Extend {
        quote! { ::dbgmodel::ExtensionModel::new(host, #target_name)? }
    } else {
        let constructor = if options.target == Target::TypeModel {
            quote!(for_type_signature_model)
        } else {
            quote!(for_type_signature)
        };
        if !grouped {
            implementation.items.push(parse_quote! {
                /// The type signature named in the model attribute.
                pub const TYPE_SIGNATURE: &'static str = #target_name;
            });
            implementation.items.push(parse_quote! {
                /// Creates this model for `signatures` without registering it.
                pub fn create_dbgmodel_model_for(
                    host: &::dbgmodel::Host,
                    signatures: &[::dbgmodel::TypeSignature],
                ) -> ::core::result::Result<::dbgmodel::ExtensionModel, ::dbgmodel::Error> {
                    let mut extension = ::dbgmodel::ExtensionModel::#constructor(host, signatures)?;
                    #(#registrations)*
                    ::core::result::Result::Ok(extension)
                }
            });
        }
        let signatures = if options.modules.is_empty() {
            quote! { [host.type_signature(#target_name, ::core::option::Option::None)?] }
        } else {
            let optional = |version: &Option<LitStr>| match version {
                Some(version) => quote!(::core::option::Option::Some(#version)),
                None => quote!(::core::option::Option::None),
            };
            let min_version = optional(&options.min_version);
            let max_version = optional(&options.max_version);
            let modules = &options.modules;
            quote! {[
                #(host.type_signature_for_module_range(
                    #target_name,
                    #modules,
                    #min_version,
                    #max_version,
                )?),*
            ]}
        };
        if grouped {
            quote! { ::dbgmodel::ExtensionModel::#constructor(host, &#signatures)? }
        } else {
            quote! { Self::create_dbgmodel_model_for(host, &#signatures) }
        }
    };
    if let Some(group) = group {
        group.extension(
            &implementation,
            quote! {
                let mut extension = #create_body;
                #(#registrations)*
            },
        )?;
        group.aliases(&mut implementation)?;
        return Ok(quote!(#implementation));
    }
    let create_body = if options.target == Target::Extend {
        quote! {
            let mut extension = #create_body;
            #(#registrations)*
            ::core::result::Result::Ok(extension)
        }
    } else {
        create_body
    };
    implementation.items.push(parse_quote! {
        /// Creates this model without registering it.
        pub fn create_dbgmodel_model(
            host: &::dbgmodel::Host,
        ) -> ::core::result::Result<::dbgmodel::ExtensionModel, ::dbgmodel::Error> {
            #create_body
        }
    });
    let automatic = automatic_registration(
        &mut implementation,
        options.manual,
        quote!(::dbgmodel::ExtensionModel),
        quote! {{
            let mut extension = <#self_ty>::create_dbgmodel_model(host)?;
            let result = extension.register(host);
            (extension, result)
        }},
    )?;
    Ok(quote!(#implementation #automatic))
}

/// Adds `registered_model()` and an entry in the extension's model list,
/// unless the model is registered manually.
fn automatic_registration(
    implementation: &mut ItemImpl,
    manual: bool,
    registration: Tokens,
    create: Tokens,
) -> syn::Result<Tokens> {
    if manual {
        return Ok(Tokens::new());
    }
    composition::require_concrete(implementation)?;
    let self_ty = implementation.self_ty.clone();
    let condition = cfg_condition(&implementation.attrs)?;
    let slot = quote!(::dbgmodel::__private::RegistrationSlot<#registration>);
    implementation.items.push(parse_quote! {
        #[doc(hidden)]
        fn __dbgmodel_registration() -> &'static ::std::thread::LocalKey<#slot> {
            ::std::thread_local! {
                static SLOT: #slot = const { ::dbgmodel::__private::RegistrationSlot::new() };
            }
            &SLOT
        }
    });
    implementation.items.push(parse_quote! {
        /// Returns the registration made when the extension loaded.
        pub fn registered_model(
        ) -> ::core::result::Result<::std::rc::Rc<#registration>, ::dbgmodel::Error> {
            Self::__dbgmodel_registration().with(::dbgmodel::__private::RegistrationSlot::get)
        }
    });
    Ok(quote! {
        #[cfg(#condition)]
        const _: () = {
            #[allow(unsafe_code)]
            #[::dbgmodel::__private::linkme::distributed_slice(::dbgmodel::__private::MODELS)]
            #[linkme(crate = ::dbgmodel::__private::linkme)]
            static ENTRY: ::dbgmodel::__private::ModelEntry = ::dbgmodel::__private::ModelEntry {
                register: |host| {
                    let (registration, result) = #create;
                    <#self_ty>::__dbgmodel_registration().with(|slot| slot.set(registration));
                    result
                },
                unregister: |host| {
                    <#self_ty>::__dbgmodel_registration()
                        .with(|slot| slot.clear(|model| model.unregister(host)))
                },
            };
        };
    })
}

fn expand_instance_model(
    attributes: Punctuated<Meta, Token![,]>,
    mut implementation: ItemImpl,
    group: Option<&mut composition::Group>,
) -> syn::Result<Tokens> {
    let mut model_name = None;
    let mut use_display_trait = false;
    let mut manual = false;
    for attribute in attributes {
        match &attribute {
            Meta::NameValue(_) if attribute.path().is_ident("name") => {
                model_name = Some(string_value(&attribute)?);
            }
            Meta::Path(path) if path.is_ident("display") => use_display_trait = true,
            Meta::Path(path) if path.is_ident("manual") => manual = true,
            _ => {
                return Err(syn::Error::new_spanned(
                    attribute,
                    "expected `name = \"...\"`, `display`, or `manual`",
                ))
            }
        }
    }

    let signatures = signatures(&implementation);
    let mut constructors = Vec::new();
    let mut constructor_conditions = Vec::new();
    let mut registrations = Vec::new();
    let mut members = Vec::new();
    let mut deconstructors = Vec::new();
    let mut display_conditions = Vec::new();
    let mut iterable_conditions = Vec::new();
    if use_display_trait {
        display_conditions.push(quote!(all()));
    }
    for function in member_functions(&mut implementation) {
        let (kind, options, attribute) = take_member_attribute(function)?;
        let condition = cfg_condition(&function.attrs)?;
        let signature = &function.sig;
        let shape = Shape::analyze(signature)?;
        if kind != "constructor" {
            shape.expect_receiver(signature, kind == "method")?;
            shape.check_instance_host()?;
        }
        if !matches!(kind, "property" | "indexer") {
            options.reject_setter()?;
        }
        let name = options.exposed_name(signature);
        if matches!(kind, "property" | "method") {
            members.push((condition.clone(), name.clone()));
        }
        let data = Some(quote!(__data));
        let registration = match kind {
            "property" => {
                let member = options.member(&name);
                shape.expect_values(signature, 0, "property getters")?;
                let get = box_result(&lift(&shape.call(signature, data.clone(), &[]), signature));
                setter_registration(
                    &signatures,
                    options.setter.as_ref(),
                    quote! {
                        model.add_read_only_property(#member, move |__host, __context, __data| #get)?;
                    },
                    |setter_signature| {
                        let setter_shape = Shape::analyze(setter_signature)?;
                        setter_shape.expect_mutable_receiver(setter_signature)?;
                        setter_shape.check_instance_host()?;
                        setter_shape.expect_values(setter_signature, 1, "property setters")?;
                        let value_type = &setter_shape.values[0].ty;
                        let set = discard(&lift(
                            &setter_shape.call(setter_signature, data.clone(), &[quote!(__value)]),
                            setter_signature,
                        ));
                        Ok(quote! {
                            model.add_property(
                                #member,
                                move |__host, __context, __data| #get,
                                move |__context, __data, __value: #value_type| #set,
                            )?;
                        })
                    },
                )?
            }
            "method" => {
                let (member, arity, arguments) = shape.method(&name, &options)?;
                if shape.is_mutable() {
                    let decoded = if shape.raw_arguments() {
                        quote!(__arguments.to_vec())
                    } else {
                        quote!((#(#arguments,)*))
                    };
                    let (pattern, ty, values) = tuple_arguments(&shape.values);
                    let call = lift(&shape.call(signature, data, &values), signature);
                    quote! {
                        model.add_method_with_decoder(
                            #member,
                            move |__arguments| {
                                #arity
                                ::core::result::Result::Ok(#decoded)
                            },
                            move |__context, __data, __arguments: #ty| {
                                let #pattern = __arguments;
                                #call
                            },
                        )?;
                    }
                } else {
                    let call =
                        box_result(&lift(&shape.call(signature, data, &arguments), signature));
                    quote! {
                        model.add_read_only_method(#member, move |__host, __context, __data, __arguments| {
                            #arity
                            #call
                        })?;
                    }
                }
            }
            "display" => {
                let previous = quote!(any(#(#display_conditions),*));
                display_conditions.push(condition.clone());
                let arguments = match shape.values.as_slice() {
                    [] => vec![],
                    [arg] if option_inner(&arg.ty)
                        .and_then(last_segment)
                        .is_some_and(|segment| segment.ident == "MetadataRef") =>
                    {
                        vec![quote!(__metadata.map(|store| store.with(__host)))]
                    }
                    [_] => vec![quote!(__metadata)],
                    _ => return Err(syn::Error::new_spanned(
                        signature,
                        "display functions accept only `Option<MetadataRef<'_>>` or `Option<&Metadata>` after the context and host",
                    )),
                };
                let value = lift(&shape.call(signature, data, &arguments), signature);
                quote! {
                    #[cfg(#previous)]
                    ::core::compile_error!("only one display implementation may be enabled");
                    model.add_display_bstr(move |__host, __context, __data, __metadata| {
                        use ::dbgmodel::__private::IntoDisplayBstr as _;
                        ::dbgmodel::__private::DisplayValue(#value?).into_display_bstr()
                    })?;
                }
            }
            "iterable" | "lazy_iterable" => {
                let previous = quote!(any(#(#iterable_conditions),*));
                iterable_conditions.push(condition.clone());
                shape.expect_values(signature, 0, "iterable functions")?;
                let value = lift(&shape.call(signature, data, &[]), signature);
                let register = if kind == "lazy_iterable" {
                    quote! {
                        model.add_lazy_iterable(move |__host, __context, __data| #value)?;
                    }
                } else {
                    quote! {
                        model.add_iterable(move |__host, __context, __data| {
                            ::core::iter::IntoIterator::into_iter(#value?)
                                .map(|__item| ::dbgmodel::BoxObject::box_object(__item, __host))
                                .collect()
                        })?;
                    }
                };
                quote! {
                    #[cfg(#previous)]
                    ::core::compile_error!("only one iteration member may be enabled");
                    #register
                }
            }
            "indexer" => {
                let dimensionality = shape.values.len();
                if dimensionality == 0 {
                    return Err(syn::Error::new_spanned(
                        signature,
                        "indexers must take at least one index parameter",
                    ));
                }
                let indices = unboxed_arguments(dimensionality, quote!(__indexers), &name);
                let get = box_result(&lift(
                    &shape.call(signature, data.clone(), &indices),
                    signature,
                ));
                let dimensionality = dimensionality as u64;
                setter_registration(
                    &signatures,
                    options.setter.as_ref(),
                    quote! {
                        model.add_read_only_indexer(#dimensionality, move |__host, __context, __data, __indexers| #get)?;
                    },
                    |setter_signature| {
                        let setter_shape = Shape::analyze(setter_signature)?;
                        setter_shape.expect_mutable_receiver(setter_signature)?;
                        setter_shape.check_instance_host()?;
                        setter_shape.expect_values(
                            setter_signature,
                            indices.len() + 1,
                            "indexer setters (indices followed by the value)",
                        )?;
                        let (index_types, value_type) = setter_shape.values.split_at(indices.len());
                        let value_type = &value_type[0].ty;
                        let (pattern, ty, mut arguments) = tuple_arguments(index_types);
                        arguments.push(quote!(__value));
                        let set = discard(&lift(
                            &setter_shape.call(setter_signature, data.clone(), &arguments),
                            setter_signature,
                        ));
                        Ok(quote! {
                            model.add_indexer(
                                #dimensionality,
                                move |__host, __context, __data, __indexers| #get,
                                move |__context, __data, __indices: #ty, __value: #value_type| {
                                    let #pattern = __indices;
                                    #set
                                },
                            )?;
                        })
                    },
                )?
            }
            "equatable" | "comparable" => {
                shape.expect_values(signature, 1, "comparison functions")?;
                let other = quote!(::dbgmodel::UnboxObject::unbox_object(__other)?);
                let value = lift(&shape.call(signature, data, &[other]), signature);
                if kind == "equatable" {
                    quote! {
                        model.add_equatable(move |__host, __context, __data, __other| #value)?;
                    }
                } else {
                    quote! {
                        model.add_comparable(move |__host, __context, __data, __other| {
                            #value.map(::dbgmodel::__private::IntoComparison::into_comparison)
                        })?;
                    }
                }
            }
            "constructor" => {
                if let Some(receiver) = shape.receiver {
                    return Err(syn::Error::new_spanned(
                        receiver,
                        "constructors must not take `self`",
                    ));
                }
                if shape.context {
                    return Err(syn::Error::new_spanned(
                        signature,
                        "constructors do not receive a context object",
                    ));
                }
                require_name(&model_name, &attribute, "constructors")?;
                let (arity, arguments) = method_arguments(&shape, &name);
                let value = lift(&shape.call(signature, None, &arguments), signature);
                constructors.push(quote! {
                    #[cfg(#condition)] {
                        #[cfg(any(#(#constructor_conditions),*))]
                        ::core::compile_error!("only one `#[constructor]` may be enabled");
                        model.set_constructor(move |__host, __arguments| {
                            #arity
                            #value
                        })?;
                    }
                });
                constructor_conditions.push(condition);
                continue;
            }
            "deconstructor" => {
                require_name(&model_name, &attribute, "deconstructors")?;
                shape.expect_values(signature, 0, "deconstructors")?;
                let value = lift(&shape.call(signature, data, &[]), signature);
                deconstructors.push((condition, value));
                continue;
            }
            _ => unreachable!(),
        };
        registrations.push(quote!(#[cfg(#condition)] { #registration }));
    }
    let has_constructor = quote!(any(#(#constructor_conditions),*));
    let deconstructors = deconstructors.into_iter().map(|(condition, value)| {
        quote! {
            #[cfg(#condition)] {
                #[cfg(not(#has_constructor))]
                ::core::compile_error!("`#[deconstructor]` requires an enabled `#[constructor]`");
                model.add_deconstructor(move |__host, __context, __data| {
                    ::dbgmodel::__private::BoxValues::box_values(#value?, __host)
                })?;
            }
        }
    });
    if use_display_trait {
        registrations.push(quote! {
            model.add_display_string(|_, _, __data, _| {
                ::core::result::Result::Ok(::std::string::ToString::to_string(__data))
            })?;
        });
    }

    let (create, publish) = match &model_name {
        Some(name) => (
            quote! { ::dbgmodel::TypedInstanceModel::<Self>::named_unregistered(host, #name)? },
            quote! { model.register_name(host)?; },
        ),
        None => (
            quote! { ::dbgmodel::TypedInstanceModel::<Self>::new(host)? },
            Tokens::new(),
        ),
    };
    let check_fields = fields::check_collisions(&implementation, &members);
    implementation.items.push(parse_quote! {
        pub fn register_dbgmodel_instance_model(
            host: &::dbgmodel::Host,
        ) -> ::core::result::Result<::dbgmodel::TypedInstanceModel<Self>, ::dbgmodel::Error> {
            #check_fields
            let mut model = #create;
            <Self as ::dbgmodel::__private::DbgModelFields>::register_fields(&mut model)?;
            #(#constructors)*
            #(#registrations)*
            #(#deconstructors)*
            #publish
            ::core::result::Result::Ok(model)
        }
    });
    let self_ty = implementation.self_ty.clone();
    if manual {
        return Ok(quote!(#implementation));
    }
    let boxing = instance_boxing(&self_ty, &cfg_condition(&implementation.attrs)?);
    let automatic = if let Some(group) = group {
        composition::require_concrete(&implementation)?;
        group.instance(&implementation)?
    } else {
        automatic_registration(
            &mut implementation,
            false,
            quote!(::dbgmodel::TypedInstanceModel<#self_ty>),
            quote!((<#self_ty>::register_dbgmodel_instance_model(host)?, ::core::result::Result::Ok(()))),
        )?
    };
    Ok(quote!(#implementation #automatic #boxing))
}

fn instance_boxing(ty: &Type, condition: &Tokens) -> Tokens {
    quote! {
        #[cfg(#condition)]
        impl ::dbgmodel::InstanceModel for #ty {
            fn registered_model() -> ::core::result::Result<::std::rc::Rc<::dbgmodel::TypedInstanceModel<Self>>, ::dbgmodel::Error> {
                Self::registered_model()
            }
        }
        #[cfg(#condition)]
        impl ::dbgmodel::BoxObject for #ty {
            fn box_object(self, host: &::dbgmodel::Host) -> ::core::result::Result<::dbgmodel::Object, ::dbgmodel::Error> {
                host.create_instance(self)
            }
        }
    }
}

#[derive(Default)]
struct MemberOptions {
    name: Option<LitStr>,
    setter: Option<Ident>,
    writable: bool,
    help: Option<LitStr>,
}

impl MemberOptions {
    fn parse(attribute: &Attribute) -> syn::Result<Self> {
        let mut options = Self::default();
        if matches!(attribute.meta, Meta::Path(_)) {
            return Ok(options);
        }
        let field = attribute.path().is_ident("dbgmodel_property");
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("name") {
                if options.name.is_some() {
                    return Err(meta.error("duplicate `name` option"));
                }
                options.name = Some(meta.value()?.parse()?);
            } else if field && meta.path.is_ident("writable") {
                if options.writable {
                    return Err(meta.error("duplicate `writable` option"));
                }
                options.writable = true;
            } else if !field && meta.path.is_ident("setter") {
                options.setter = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("help") {
                if options.help.is_some() {
                    return Err(meta.error("duplicate `help` option"));
                }
                options.help = Some(meta.value()?.parse()?);
            } else if field {
                return Err(
                    meta.error("expected `name = \"...\"`, `help = \"...\"`, or `writable`")
                );
            } else {
                return Err(meta
                    .error("expected `name = \"...\"`, `help = \"...\"`, or `setter = function`"));
            }
            Ok(())
        })?;
        Ok(options)
    }

    fn exposed_name(&self, signature: &Signature) -> LitStr {
        self.name
            .clone()
            .unwrap_or_else(|| LitStr::new(&pascal_case(&signature.ident), signature.ident.span()))
    }

    fn member(&self, name: &LitStr) -> Tokens {
        match &self.help {
            Some(help) if !help.value().trim().is_empty() => {
                quote!(::dbgmodel::Member::with_help(#name, #help))
            }
            _ => quote!(#name),
        }
    }

    fn reject_setter(&self) -> syn::Result<()> {
        match &self.setter {
            Some(setter) => Err(syn::Error::new_spanned(
                setter,
                "`setter` is only supported on properties and indexers",
            )),
            None => Ok(()),
        }
    }
}

/// A parameter supplied by the framework rather than unboxed from DbgModel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Special {
    /// `&Object`: the context object.
    Context,
    /// `ObjectRef<'_>` or `&ObjectRef<'_>`: the context object bound to the
    /// host.
    ContextRef { by_ref: bool },
    /// `&Host` or `&mut Host`: the host token.
    Host { mutable: bool },
}

/// The parameter layout of a member function.
struct Shape<'a> {
    receiver: Option<&'a Receiver>,
    context: bool,
    /// The `ObjectRef` context parameter, if any.
    context_ref: Option<&'a Type>,
    /// The host parameter, if any.
    host: Option<&'a Type>,
    /// Framework-supplied parameters, in declaration order.
    specials: Vec<Special>,
    values: Vec<&'a PatType>,
}

impl<'a> Shape<'a> {
    fn analyze(signature: &'a Signature) -> syn::Result<Self> {
        let mut shape = Shape {
            receiver: None,
            context: false,
            context_ref: None,
            host: None,
            specials: Vec::new(),
            values: Vec::new(),
        };
        for input in &signature.inputs {
            match input {
                FnArg::Receiver(receiver) => {
                    if receiver.reference.is_none() {
                        return Err(syn::Error::new_spanned(
                            receiver,
                            "model members must take `&self` or `&mut self`",
                        ));
                    }
                    shape.receiver = Some(receiver);
                }
                FnArg::Typed(typed) => {
                    let leading = shape.values.is_empty();
                    if leading && !shape.context && is_object_reference(&typed.ty) {
                        shape.context = true;
                        shape.specials.push(Special::Context);
                    } else if let Some(by_ref) = object_ref_type(&typed.ty) {
                        if !leading || shape.context {
                            return Err(syn::Error::new_spanned(
                                &typed.ty,
                                "an `ObjectRef` context must appear once, before any value parameters",
                            ));
                        }
                        shape.context = true;
                        shape.context_ref = Some(&typed.ty);
                        shape.specials.push(Special::ContextRef { by_ref });
                    } else if let Some(mutable) = host_reference(&typed.ty) {
                        if !leading || shape.host.is_some() {
                            return Err(syn::Error::new_spanned(
                                &typed.ty,
                                "a `Host` parameter must appear once, before any value parameters",
                            ));
                        }
                        shape.host = Some(&typed.ty);
                        shape.specials.push(Special::Host { mutable });
                    } else {
                        shape.values.push(typed);
                    }
                }
            }
        }
        if let (Some(context), true) = (
            shape.context_ref,
            shape.specials.contains(&Special::Host { mutable: true }),
        ) {
            return Err(syn::Error::new_spanned(
                context,
                "an `ObjectRef` context borrows the host, so it cannot be combined with `&mut Host`; take `&Object` and call `context.with(host)` where needed",
            ));
        }
        Ok(shape)
    }

    fn is_mutable(&self) -> bool {
        self.receiver
            .is_some_and(|receiver| receiver.mutability.is_some())
    }

    fn raw_arguments(&self) -> bool {
        matches!(self.values.as_slice(), [only] if is_object_slice(&only.ty))
    }

    fn method(
        &self,
        name: &LitStr,
        options: &MemberOptions,
    ) -> syn::Result<(Tokens, Tokens, Vec<Tokens>)> {
        let total = self.values.len();
        let mut required = total;
        let raw = self.raw_arguments();
        let mut parameters = Vec::with_capacity(total);
        for (index, value) in self.values.iter().enumerate() {
            let parameter = match &*value.pat {
                Pat::Ident(binding) => pascal_case(&binding.ident),
                _ => format!("Argument{}", index + 1),
            };
            if raw {
                parameters.push(format!("[{parameter}...]"));
            } else if option_inner(&value.ty).is_some() {
                required = required.min(index);
                parameters.push(format!("[{parameter}]"));
            } else if required < total {
                return Err(syn::Error::new_spanned(
                    value,
                    "required method parameters cannot follow an optional `Option<T>` parameter",
                ));
            } else {
                parameters.push(parameter);
            }
        }
        let usage = format!("{}({})", name.value(), parameters.join(", "));
        let member = match &options.help {
            Some(help) if help.value().trim().is_empty() => quote!(#name),
            Some(help) => {
                let help = format!("{usage} - {}", help.value());
                quote!(::dbgmodel::Member::with_help(#name, #help))
            }
            None => quote!(::dbgmodel::Member::with_help(#name, #usage)),
        };
        if required == total {
            let (arity, arguments) = method_arguments(self, name);
            return Ok((member, arity, arguments));
        }
        let arity = quote! {
            ::dbgmodel::__private::check_arity_range(__arguments, #required, #total, #name)?;
        };
        let mut arguments = unboxed_arguments(required, quote!(__arguments), name);
        arguments.extend((required..total).map(|index| {
            quote!(::dbgmodel::__private::unbox_optional_argument(__arguments, #index, #name)?)
        }));
        Ok((member, arity, arguments))
    }

    fn expect_receiver(&self, signature: &Signature, allow_mutable: bool) -> syn::Result<()> {
        match self.receiver {
            None => Err(syn::Error::new_spanned(
                signature,
                "instance model members must take `&self`",
            )),
            Some(receiver) if receiver.mutability.is_some() && !allow_mutable => {
                Err(syn::Error::new_spanned(
                    receiver,
                    "this member must take `&self`; only methods and setters may take `&mut self`",
                ))
            }
            Some(_) => Ok(()),
        }
    }

    /// Rejects host parameters that instance members cannot receive.
    ///
    /// Shared members run under a shared borrow of the instance data and get
    /// `&Host`. Mutating members run under an exclusive borrow, which must not
    /// span an engine call, so they get no host at all.
    fn check_instance_host(&self) -> syn::Result<()> {
        if let (Some(context), true) = (self.context_ref, self.is_mutable()) {
            return Err(syn::Error::new_spanned(
                context,
                "mutating members cannot call the engine: `&mut self` members cannot take an `ObjectRef` context; take `&Object` instead",
            ));
        }
        let Some(host) = self.host else {
            return Ok(());
        };
        if self.is_mutable() {
            return Err(syn::Error::new_spanned(
                host,
                "mutating members cannot call the engine: `&mut self` members cannot take a `Host`",
            ));
        }
        if self.specials.contains(&Special::Host { mutable: true }) {
            return Err(syn::Error::new_spanned(
                host,
                "instance model members receive `&Host`, not `&mut Host`",
            ));
        }
        Ok(())
    }

    fn expect_mutable_receiver(&self, signature: &Signature) -> syn::Result<()> {
        if self.is_mutable() {
            Ok(())
        } else {
            Err(syn::Error::new_spanned(
                signature,
                "instance model setters must take `&mut self`",
            ))
        }
    }

    fn expect_values(&self, signature: &Signature, count: usize, what: &str) -> syn::Result<()> {
        if self.values.len() == count {
            Ok(())
        } else {
            Err(syn::Error::new_spanned(
                signature,
                format!(
                    "{what} must take {count} value parameter(s) after the optional `&Object` context and `&Host` token"
                ),
            ))
        }
    }

    fn check_extension_receiver(&self, grouped: bool) -> syn::Result<()> {
        if let Some(receiver) = self.receiver {
            if !grouped || self.is_mutable() {
                return Err(syn::Error::new_spanned(receiver,
                    "extension receivers require `&self` on the extension state inside `#[dbgmodel::models]`"));
            }
        }
        Ok(())
    }

    fn callback(&self, parameters: Tokens, body: Tokens) -> Tokens {
        if self.receiver.is_none() {
            return quote!(move #parameters { #body });
        }
        quote! {{
            let __weak = ::std::rc::Rc::downgrade(__state);
            move #parameters {
                let __receiver = __weak.upgrade().ok_or_else(|| ::dbgmodel::Error::failed("extension state is no longer available"))?;
                #body
            }
        }}
    }

    fn extension_call(&self, owner: &Tokens, signature: &Signature, values: &[Tokens]) -> Tokens {
        self.call_on(owner, signature, Some(quote!(&*__receiver)), values)
    }

    fn call(&self, signature: &Signature, data: Option<Tokens>, values: &[Tokens]) -> Tokens {
        self.call_on(&quote!(Self), signature, data, values)
    }

    fn call_on(
        &self,
        owner: &Tokens,
        signature: &Signature,
        data: Option<Tokens>,
        values: &[Tokens],
    ) -> Tokens {
        let function = &signature.ident;
        let mut arguments = Vec::new();
        if self.receiver.is_some() {
            arguments.extend(data);
        }
        for special in &self.specials {
            arguments.push(match special {
                Special::Context => quote!(__context),
                Special::ContextRef { by_ref: false } => {
                    quote!(::dbgmodel::Object::with(__context, &*__host))
                }
                Special::ContextRef { by_ref: true } => {
                    quote!(&::dbgmodel::Object::with(__context, &*__host))
                }
                Special::Host { mutable: false } => quote!(&*__host),
                Special::Host { mutable: true } => quote!(&mut *__host),
            });
        }
        arguments.extend(values.iter().cloned());
        quote!(#owner::#function(#(#arguments),*))
    }
}

fn method_arguments(shape: &Shape<'_>, name: &LitStr) -> (Tokens, Vec<Tokens>) {
    if shape.raw_arguments() {
        return (Tokens::new(), vec![quote!(__arguments)]);
    }
    let count = shape.values.len();
    let arity = quote! { ::dbgmodel::__private::check_arity(__arguments, #count, #name)?; };
    (arity, unboxed_arguments(count, quote!(__arguments), name))
}

fn unboxed_arguments(count: usize, source: Tokens, name: &LitStr) -> Vec<Tokens> {
    (0..count)
        .map(|index| quote!(::dbgmodel::__private::unbox_argument(#source, #index, #name)?))
        .collect()
}

/// Builds a tuple type, a destructuring pattern, and call arguments for
/// values unboxed by `dbgmodel::UnboxArguments`. A single `&[Object]`
/// parameter receives the raw arguments as a `Vec<Object>`.
fn tuple_arguments(values: &[&PatType]) -> (Tokens, Tokens, Vec<Tokens>) {
    if let [only] = values {
        if is_object_slice(&only.ty) {
            return (
                quote!(__raw),
                quote!(::std::vec::Vec<::dbgmodel::Object>),
                vec![quote!(&__raw)],
            );
        }
    }
    let names: Vec<_> = (0..values.len())
        .map(|index| quote::format_ident!("__argument{}", index))
        .collect();
    let types = values.iter().map(|value| &value.ty);
    (
        quote!((#(#names,)*)),
        quote!((#(#types,)*)),
        names.iter().map(|name| quote!(#name)).collect(),
    )
}

fn unbox_value() -> Tokens {
    quote!(::dbgmodel::UnboxObject::unbox_object(__value)?)
}

/// Converts a call into an expression of type `Result<_, dbgmodel::Error>`.
fn lift(call: &Tokens, signature: &Signature) -> Tokens {
    match &signature.output {
        ReturnType::Default => quote! {({
            #call;
            ::core::result::Result::<(), ::dbgmodel::Error>::Ok(())
        })},
        ReturnType::Type(_, ty) if is_result(ty) => quote! {
            ((#call).map_err(::core::convert::Into::<::dbgmodel::Error>::into))
        },
        ReturnType::Type(..) => quote! {
            (::core::result::Result::<_, ::dbgmodel::Error>::Ok(#call))
        },
    }
}

fn box_result(lifted: &Tokens) -> Tokens {
    quote! {{
        let __result = #lifted?;
        ::dbgmodel::BoxObject::box_object(__result, &*__host)
    }}
}

fn discard(lifted: &Tokens) -> Tokens {
    quote!(#lifted.map(|_| ()))
}

fn require_name(name: &Option<LitStr>, attribute: &Attribute, what: &str) -> syn::Result<()> {
    if name.is_some() {
        Ok(())
    } else {
        Err(syn::Error::new_spanned(
            attribute,
            format!("{what} require a named model: `#[dbgmodel::instance_model(name = \"...\")]`"),
        ))
    }
}

fn signatures(implementation: &ItemImpl) -> HashMap<String, Vec<ImplItemFn>> {
    let mut signatures = HashMap::new();
    for item in &implementation.items {
        if let ImplItem::Fn(function) = item {
            signatures
                .entry(function.sig.ident.to_string())
                .or_insert_with(Vec::new)
                .push(function.clone());
        }
    }
    signatures
}

fn setter_registration(
    signatures: &HashMap<String, Vec<ImplItemFn>>,
    setter: Option<&Ident>,
    read_only: Tokens,
    writable: impl Fn(&Signature) -> syn::Result<Tokens>,
) -> syn::Result<Tokens> {
    let Some(setter) = setter else {
        return Ok(read_only);
    };
    // Mutually exclusive cfgs can give several setters the same Rust name.
    let candidates = signatures.get(&setter.to_string()).ok_or_else(|| {
        syn::Error::new_spanned(setter, "setter must be a function in this implementation")
    })?;
    let mut conditions = Vec::new();
    let mut registrations = Tokens::new();
    for candidate in candidates {
        let condition = cfg_condition(&candidate.attrs)?;
        let registration = writable(&candidate.sig)?;
        registrations.extend(quote! { #[cfg(#condition)] { #registration } });
        conditions.push(condition);
    }
    Ok(quote! {
        #registrations
        #[cfg(not(any(#(#conditions),*)))] { #read_only }
    })
}

fn cfg_condition(attributes: &[Attribute]) -> syn::Result<Tokens> {
    let mut conditions = Vec::new();
    for attribute in attributes {
        conditions.extend(conditional_meta(&attribute.meta)?);
    }
    Ok(quote!(all(#(#conditions),*)))
}

fn conditional_meta(meta: &Meta) -> syn::Result<Option<Tokens>> {
    if let Meta::List(list) = meta {
        if list.path.is_ident("cfg") {
            let predicate = &list.tokens;
            return Ok(Some(quote!(all(#predicate))));
        }
        if list.path.is_ident("cfg_attr") {
            let args = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?;
            let mut args = args.iter();
            if let Some(predicate) = args.next() {
                let mut conditions = Vec::new();
                for attribute in args {
                    conditions.extend(conditional_meta(attribute)?);
                }
                if !conditions.is_empty() {
                    // cfg_attr(P, cfg(Q)) excludes the item only when P && !Q.
                    return Ok(Some(quote!(any(not(#predicate), all(#(#conditions),*)))));
                }
            }
        }
    }
    Ok(None)
}

fn member_functions(implementation: &mut ItemImpl) -> Vec<&mut ImplItemFn> {
    implementation
        .items
        .iter_mut()
        .filter_map(|item| match item {
            ImplItem::Fn(function)
                if function
                    .attrs
                    .iter()
                    .any(|attribute| member_attribute_name(attribute).is_some()) =>
            {
                Some(function)
            }
            _ => None,
        })
        .collect()
}

fn take_member_attribute(
    function: &mut ImplItemFn,
) -> syn::Result<(&'static str, MemberOptions, Attribute)> {
    let mut found = None;
    let mut retained = Vec::new();
    for attribute in function.attrs.drain(..) {
        match member_attribute_name(&attribute) {
            Some(_) if found.is_some() => {
                return Err(syn::Error::new_spanned(
                    attribute,
                    "a function may have only one model member attribute",
                ))
            }
            Some(kind) => found = Some((kind, MemberOptions::parse(&attribute)?, attribute)),
            None => retained.push(attribute),
        }
    }
    function.attrs = retained;
    let (kind, mut options, attribute) = found.expect("member function has a member attribute");
    if matches!(kind, "method" | "property") {
        options.help = options.help.or_else(|| doc_summary(&function.attrs));
    } else if let Some(help) = options.help {
        return Err(syn::Error::new_spanned(
            help,
            "`help` is only supported on methods and properties",
        ));
    }
    Ok((kind, options, attribute))
}

fn doc_summary(attributes: &[Attribute]) -> Option<LitStr> {
    let mut lines = Vec::new();
    'docs: for attr in attributes.iter().filter(|attr| attr.path().is_ident("doc")) {
        if !matches!(attr.meta, Meta::NameValue(_)) {
            continue;
        }
        let Ok(text) = string_value(&attr.meta) else {
            // An unexpanded doc expression could contain a paragraph break.
            break;
        };
        for line in text.value().split('\n').map(str::trim) {
            if !line.is_empty() {
                lines.push(line.to_owned());
            } else if !lines.is_empty() {
                break 'docs;
            }
        }
    }
    (!lines.is_empty()).then(|| LitStr::new(&lines.join(" "), Span::call_site()))
}

fn member_attribute_name(attribute: &Attribute) -> Option<&'static str> {
    attribute_name(attribute, MEMBER_ATTRIBUTES)
}

fn attribute_name(attribute: &Attribute, names: &[&'static str]) -> Option<&'static str> {
    let segments = &attribute.path().segments;
    let last = segments.last()?;
    let qualified = match segments.len() {
        1 => true,
        2 => segments[0].ident == "dbgmodel",
        _ => false,
    };
    if !qualified {
        return None;
    }
    names.iter().copied().find(|name| last.ident == name)
}

fn string_value(meta: &Meta) -> syn::Result<LitStr> {
    if let Meta::NameValue(name_value) = meta {
        if let Expr::Lit(expression) = &name_value.value {
            if let Lit::Str(value) = &expression.lit {
                return Ok(value.clone());
            }
        }
    }
    Err(syn::Error::new_spanned(
        meta,
        "expected a string literal value",
    ))
}

fn last_segment(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(path) if path.qself.is_none() => path.path.segments.last(),
        Type::Group(group) => last_segment(&group.elem),
        Type::Paren(paren) => last_segment(&paren.elem),
        _ => None,
    }
}

fn is_object_reference(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference)
        if reference.mutability.is_none()
            && last_segment(&reference.elem).is_some_and(|segment| segment.ident == "Object"))
}

/// Recognizes `ObjectRef<'_>` and `&ObjectRef<'_>` (by the last path
/// segment), returning whether the parameter is a reference.
fn object_ref_type(ty: &Type) -> Option<bool> {
    let is_object_ref =
        |ty: &Type| last_segment(ty).is_some_and(|segment| segment.ident == "ObjectRef");
    match ty {
        Type::Reference(reference) if reference.mutability.is_none() => {
            is_object_ref(&reference.elem).then_some(true)
        }
        ty => is_object_ref(ty).then_some(false),
    }
}

/// Recognizes `&Host` and `&mut Host` (by the last path segment), returning
/// whether the reference is mutable.
fn host_reference(ty: &Type) -> Option<bool> {
    match ty {
        Type::Reference(reference)
            if last_segment(&reference.elem).is_some_and(|segment| segment.ident == "Host") =>
        {
            Some(reference.mutability.is_some())
        }
        _ => None,
    }
}

fn is_object_slice(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference)
        if matches!(&*reference.elem, Type::Slice(slice)
            if last_segment(&slice.elem).is_some_and(|segment| segment.ident == "Object")))
}

fn is_result(ty: &Type) -> bool {
    last_segment(ty).is_some_and(|segment| segment.ident == "Result")
}

fn option_inner(ty: &Type) -> Option<&Type> {
    let segment = last_segment(ty).filter(|segment| segment.ident == "Option")?;
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    match args.args.first()? {
        syn::GenericArgument::Type(inner) => Some(inner),
        _ => None,
    }
}

/// Converts `snake_case` to the PascalCase convention used by DbgModel.
fn pascal_case(ident: &Ident) -> String {
    let ident = ident.to_string();
    let ident = ident.strip_prefix("r#").unwrap_or(&ident);
    ident
        .split('_')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut characters = word.chars();
            characters
                .next()
                .map(|first| first.to_uppercase().chain(characters).collect::<String>())
                .unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_module_list_is_not_an_unrestricted_signature() {
        use syn::parse::Parser;

        let parse = |input: syn::parse::ParseStream| TargetOptions::parse(Target::TypeModel, input);
        let error = parse.parse_str(r#""_FOO", module = []"#).err().unwrap();
        assert!(error.to_string().contains("must not be empty"));
        assert!(parse.parse_str(r#""_FOO""#).is_ok());
    }

    #[test]
    fn exposes_pascal_case_names() {
        let names = [
            ("thread_count", "ThreadCount"),
            ("comparison_to_42", "ComparisonTo42"),
            ("Hello", "Hello"),
            ("r#type", "Type"),
            ("_private_value", "PrivateValue"),
        ];
        for (ident, expected) in names {
            let ident: Ident = syn::parse_str(ident).unwrap();
            assert_eq!(pascal_case(&ident), expected);
        }
    }

    #[test]
    fn rejects_required_method_parameters_after_optional_ones() {
        let signature: Signature =
            syn::parse_str("fn f(&mut self, first: Option<u64>, second: u64)").unwrap();
        let shape = Shape::analyze(&signature).unwrap();
        let options = MemberOptions::default();
        let error = shape
            .method(&options.exposed_name(&signature), &options)
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("required method parameters cannot follow"));
    }

    #[test]
    fn detects_context_and_raw_argument_parameters() {
        let signature: Signature = syn::parse_str(
            "fn f(&self, context: &dbgmodel::Object, values: &[Object], count: u32)",
        )
        .unwrap();
        let shape = Shape::analyze(&signature).unwrap();
        assert!(shape.receiver.is_some() && shape.context);
        assert_eq!(shape.values.len(), 2);
        assert!(is_object_slice(&shape.values[0].ty));
        assert!(!is_object_slice(&shape.values[1].ty));
    }

    #[test]
    fn detects_host_parameters_in_any_leading_position() {
        let signature: Signature =
            syn::parse_str("fn f(&self, host: &dbgmodel::Host, context: &Object, count: u32)")
                .unwrap();
        let shape = Shape::analyze(&signature).unwrap();
        assert_eq!(
            shape.specials,
            [Special::Host { mutable: false }, Special::Context]
        );
        assert_eq!(shape.values.len(), 1);
        assert!(shape.check_instance_host().is_ok());

        let signature: Signature =
            syn::parse_str("fn f(context: &Object, host: &mut Host) -> u32").unwrap();
        let shape = Shape::analyze(&signature).unwrap();
        assert_eq!(
            shape.specials,
            [Special::Context, Special::Host { mutable: true }]
        );
        assert!(shape.values.is_empty());

        let signature: Signature = syn::parse_str("fn f(count: u32, host: &Host) -> u32").unwrap();
        assert!(Shape::analyze(&signature).is_err());
    }

    #[test]
    fn detects_object_ref_context_parameters() {
        let signature: Signature =
            syn::parse_str("fn f(&self, context: dbgmodel::ObjectRef<'_>, count: u32)").unwrap();
        let shape = Shape::analyze(&signature).unwrap();
        assert_eq!(shape.specials, [Special::ContextRef { by_ref: false }]);
        assert_eq!(shape.values.len(), 1);
        assert!(shape.check_instance_host().is_ok());

        let signature: Signature =
            syn::parse_str("fn f(host: &Host, context: &ObjectRef) -> u32").unwrap();
        let shape = Shape::analyze(&signature).unwrap();
        assert_eq!(
            shape.specials,
            [
                Special::Host { mutable: false },
                Special::ContextRef { by_ref: true }
            ]
        );

        let signature: Signature =
            syn::parse_str("fn f(context: ObjectRef, host: &mut Host) -> u32").unwrap();
        assert!(Shape::analyze(&signature).is_err());

        let signature: Signature =
            syn::parse_str("fn f(&mut self, context: ObjectRef, value: u32)").unwrap();
        let error = Shape::analyze(&signature)
            .unwrap()
            .check_instance_host()
            .unwrap_err();
        assert!(error.to_string().contains("`ObjectRef` context"));
    }

    #[test]
    fn rejects_host_on_mutating_instance_members() {
        let signature: Signature =
            syn::parse_str("fn f(&mut self, host: &Host, value: u32)").unwrap();
        let error = Shape::analyze(&signature)
            .unwrap()
            .check_instance_host()
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("`&mut self` members cannot take a `Host`"));

        let signature: Signature = syn::parse_str("fn f(&self, host: &mut Host)").unwrap();
        assert!(Shape::analyze(&signature)
            .unwrap()
            .check_instance_host()
            .is_err());
    }
}

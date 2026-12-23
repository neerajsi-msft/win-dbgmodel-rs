use super::*;
use quote::format_ident;
use syn::{DeriveInput, Item, ItemMod, Path};

const MODEL_ATTRIBUTES: &[&str] = &["extend", "type_model", "type_extension", "instance_model"];

pub(super) fn derive(input: DeriveInput) -> syn::Result<Tokens> {
    let ty = input.ident;
    if !matches!(input.data, syn::Data::Struct(_)) || !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            ty,
            "expected a non-generic extension state struct",
        ));
    }
    let mut modules = Vec::new();
    let mut initialize = None;
    for attr in input
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("dbgmodel"))
    {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("models") {
                let content;
                syn::parenthesized!(content in meta.input);
                modules.extend(Punctuated::<Path, Token![,]>::parse_terminated(&content)?);
            } else if meta.path.is_ident("initialize") && initialize.is_none() {
                initialize = Some(meta.value()?.parse::<Path>()?);
            } else {
                return Err(meta.error("expected `models(...)` or `initialize = path`"));
            }
            Ok(())
        })?;
    }
    let create = match initialize {
        Some(path) => quote!(#path(host)),
        None => quote!(::core::result::Result::Ok(
            ::core::default::Default::default()
        )),
    };
    let fields: Vec<_> = (0..modules.len())
        .map(|i| format_ident!("module_{i}"))
        .collect();
    let reverse = fields.iter().rev();
    Ok(quote! {
        impl ::dbgmodel::Extension for #ty {
            fn initialize(host: &mut ::dbgmodel::Host) -> ::core::result::Result<Self, ::dbgmodel::Error> {
                let _ = &host;
                #create
            }
        }

        const _: () = {
            struct __DbgModelRuntime {
                state: ::std::rc::Rc<#ty>,
                #(#fields: ::std::rc::Rc<#modules::__DbgModelRegistrations>,)*
            }
            ::std::thread_local! {
                static RUNTIME: ::dbgmodel::__private::RegistrationSlot<__DbgModelRuntime> =
                    const { ::dbgmodel::__private::RegistrationSlot::new() };
            }
            #(
                impl ::dbgmodel::__private::RegisteredModule for #modules::__DbgModelRegistrations {
                    type State = #ty;

                    fn registrations() -> ::core::result::Result<::std::rc::Rc<Self>, ::dbgmodel::Error> {
                        RUNTIME.with(|slot| ::core::result::Result::Ok(slot.get()?.#fields.clone()))
                    }
                }
            )*
            ::dbgmodel::extension_entry!(@exports
                initialize = |host| {
                    let state = <#ty as ::dbgmodel::Extension>::initialize(host)?;
                    RUNTIME.with(|slot| {
                        slot.set(__DbgModelRuntime {
                            state: ::std::rc::Rc::new(state),
                            #(#fields: ::core::default::Default::default(),)*
                        });
                        let runtime = slot.get()?;
                        #(runtime.#fields.register(host, &runtime.state)?;)*
                        ::core::result::Result::Ok(())
                    })
                },
                uninitialize = |_| {},
                detach = |host| RUNTIME.with(|slot| slot.clear(|runtime| {
                    ::dbgmodel::__private::cleanup([#(runtime.#reverse.unregister(host)),*])
                }))
            );
        };
    })
}

#[derive(Default)]
pub(super) struct Group {
    fields: Vec<Tokens>,
    register: Vec<Tokens>,
    unregister: Vec<Tokens>,
}

impl Group {
    fn slot(&mut self, condition: &Tokens, registration: Tokens) -> Ident {
        let name = format_ident!("registration_{}", self.fields.len());
        self.fields.push(quote! {
            #[cfg(#condition)]
            #name: ::dbgmodel::__private::RegistrationSlot<#registration>,
        });
        self.unregister.push(quote! {
            #[cfg(#condition)]
            self.#name.clear(|registration| registration.unregister(host)),
        });
        name
    }

    pub(super) fn extension(
        &mut self,
        implementation: &ItemImpl,
        create: Tokens,
    ) -> syn::Result<()> {
        let condition = cfg_condition(&implementation.attrs)?;
        let field = self.slot(&condition, quote!(::dbgmodel::ExtensionModel));
        // Keep even a partially attached model if rollback needs a retry.
        self.register.push(quote! {
            #[cfg(#condition)]
            {
                #create
                let result = extension.register(host);
                self.#field.set(extension);
                result?;
            }
        });
        Ok(())
    }

    pub(super) fn instance(&mut self, implementation: &ItemImpl) -> syn::Result<Tokens> {
        let ty = &implementation.self_ty;
        let condition = cfg_condition(&implementation.attrs)?;
        let field = self.slot(&condition, quote!(::dbgmodel::TypedInstanceModel<#ty>));
        self.register.push(quote! {
            #[cfg(#condition)]
            self.#field.set(<#ty>::register_dbgmodel_instance_model(host)?);
        });
        Ok(quote! {
            #[cfg(#condition)]
            impl #ty {
                /// The typed model owned by the current extension.
                pub fn registered_model() -> ::core::result::Result<::std::rc::Rc<::dbgmodel::TypedInstanceModel<Self>>, ::dbgmodel::Error> {
                    <__DbgModelRegistrations as ::dbgmodel::__private::RegisteredModule>::registrations()?.#field.get()
                }
            }
        })
    }

    pub(super) fn aliases(&mut self, implementation: &mut ItemImpl) -> syn::Result<()> {
        let ty = &implementation.self_ty;
        let outer = cfg_condition(&implementation.attrs)?;
        for item in &mut implementation.items {
            let ImplItem::Fn(method) = item else { continue };
            let Some(i) = method
                .attrs
                .iter()
                .position(|a| attribute_name(a, &["function_alias"]).is_some())
            else {
                continue;
            };
            let name: LitStr = method.attrs.remove(i).parse_args()?;
            let shape = Shape::analyze(&method.sig)?;
            shape.check_extension_receiver(true)?;
            if shape.context {
                return Err(syn::Error::new_spanned(
                    &method.sig,
                    "a function alias has no debugger object context",
                ));
            }
            let inner = cfg_condition(&method.attrs)?;
            let condition = quote!(all(#outer, #inner));
            let field = self.slot(&condition, quote!(::dbgmodel::FunctionAlias));
            let (arity, args) = method_arguments(&shape, &name);
            let call = shape.extension_call(&quote!(<#ty>), &method.sig, &args);
            let body = box_result(&lift(&call, &method.sig));
            let callback = shape.callback(quote!(|__host, __arguments|), quote!(#arity #body));
            self.register.push(quote! {
                #[cfg(#condition)]
                self.#field.set(host.register_function_alias(#name, #callback)?);
            });
        }
        Ok(())
    }

    fn expand(&mut self, mut implementation: ItemImpl) -> syn::Result<Tokens> {
        let model = implementation
            .attrs
            .iter()
            .enumerate()
            .find_map(|(i, attr)| attribute_name(attr, MODEL_ATTRIBUTES).map(|kind| (i, kind)));
        let Some((index, kind)) = model else {
            self.aliases(&mut implementation)?;
            return Ok(quote!(#implementation));
        };
        let attr = implementation.attrs.remove(index);
        let args = match attr.meta {
            Meta::Path(_) => Tokens::new(),
            Meta::List(list) => list.tokens,
            other => return Err(syn::Error::new_spanned(other, "expected a model attribute")),
        };
        if kind == "instance_model" {
            let options =
                syn::parse::Parser::parse2(Punctuated::<Meta, Token![,]>::parse_terminated, args)?;
            expand_instance_model(options, implementation, Some(self))
        } else {
            let target = match kind {
                "extend" => Target::Extend,
                "type_model" => Target::TypeModel,
                _ => Target::TypeExtension,
            };
            let options = syn::parse::Parser::parse2(
                |input: syn::parse::ParseStream| TargetOptions::parse(target, input),
                args,
            )?;
            expand_model(options, implementation, Some(self))
        }
    }

    fn finish(self) -> Tokens {
        let fields = self.fields;
        let register = self.register;
        let unregister = self.unregister.iter().rev();
        quote! {
            #[doc(hidden)]
            #[derive(Default)]
            pub(crate) struct __DbgModelRegistrations {
                #(#fields)*
            }
            impl __DbgModelRegistrations {
                pub(crate) fn register(&self, host: &::dbgmodel::Host, __state: &::std::rc::Rc<<Self as ::dbgmodel::__private::RegisteredModule>::State>)
                    -> ::core::result::Result<(), ::dbgmodel::Error> {
                    #(#register)*
                    ::core::result::Result::Ok(())
                }
                pub(crate) fn unregister(&self, host: &::dbgmodel::Host) -> ::core::result::Result<(), ::dbgmodel::Error> {
                    ::dbgmodel::__private::cleanup([#(#unregister)*])
                }
            }
        }
    }
}

pub(super) fn registration_group<'a>(
    group: Option<&'a mut Group>,
    manual: bool,
    implementation: &ItemImpl,
) -> syn::Result<Option<&'a mut Group>> {
    if manual {
        return Ok(None);
    }
    if group.is_none() {
        return Err(syn::Error::new_spanned(
            &implementation.self_ty,
            "model impls outside a `#[dbgmodel::models]` module require `manual`",
        ));
    }
    if !implementation.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &implementation.generics,
            "generic models must use the `manual` option",
        ));
    }
    Ok(group)
}

pub(super) fn models(mut module: ItemMod) -> syn::Result<Tokens> {
    let Some((_, items)) = &mut module.content else {
        return Err(syn::Error::new_spanned(
            module,
            "`models` requires an inline module",
        ));
    };
    let mut group = Group::default();
    for item in items.iter_mut() {
        if let Item::Impl(implementation) = item {
            match group.expand(implementation.clone()) {
                Ok(expansion) => *item = Item::Verbatim(expansion),
                Err(error) => {
                    // Keep the original methods visible to the editor, but don't
                    // expand the failed declaration again as a standalone model.
                    implementation
                        .attrs
                        .retain(|a| attribute_name(a, MODEL_ATTRIBUTES).is_none());
                    for item in &mut implementation.items {
                        if let ImplItem::Fn(method) = item {
                            method.attrs.retain(|a| {
                                member_attribute_name(a).is_none()
                                    && attribute_name(a, &["function_alias"]).is_none()
                            });
                        }
                    }
                    let message = error.into_compile_error();
                    *item = Item::Verbatim(quote!(#implementation #message));
                }
            }
        }
    }
    items.push(Item::Verbatim(group.finish()));
    Ok(quote!(#module))
}

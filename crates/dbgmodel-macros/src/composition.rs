use super::*;
use quote::format_ident;
use syn::{DeriveInput, Item, ItemMod, ItemStruct, Path};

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

    pub(super) fn instance(&mut self, ty: &Type, condition: &Tokens) -> Tokens {
        let field = self.slot(condition, quote!(::dbgmodel::TypedInstanceModel<#ty>));
        self.register.push(quote! {
            #[cfg(#condition)]
            self.#field.set(<#ty>::register_dbgmodel_instance_model(host)?);
        });
        quote! {
            #[cfg(#condition)]
            impl #ty {
                /// The typed model owned by the current extension.
                pub fn registered_model() -> ::core::result::Result<::std::rc::Rc<::dbgmodel::TypedInstanceModel<Self>>, ::dbgmodel::Error> {
                    <__DbgModelRegistrations as ::dbgmodel::__private::RegisteredModule>::registrations()?.#field.get()
                }
            }
        }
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
        if kind == "instance_model" {
            return Err(syn::Error::new_spanned(
                attr,
                "in a `#[dbgmodel::models]` module, `#[derive(dbgmodel::DbgModel)]` on the struct \
                 declares the instance model; put options in `#[dbgmodel(...)]` on the struct",
            ));
        }
        let args = match attr.meta {
            Meta::Path(_) => Tokens::new(),
            Meta::List(list) => list.tokens,
            other => return Err(syn::Error::new_spanned(other, "expected a model attribute")),
        };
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

/// An instance model declared by a `#[derive(DbgModel)]` struct.
struct ModelStruct {
    ty: Type,
    condition: Tokens,
    members: InstanceMembers,
}

fn derives_dbgmodel(attributes: &[syn::Attribute]) -> bool {
    attributes
        .iter()
        .filter(|a| a.path().is_ident("derive"))
        .any(|a| {
            a.parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)
                .is_ok_and(|paths| {
                    paths
                        .iter()
                        .any(|p| p.segments.last().is_some_and(|s| s.ident == "DbgModel"))
                })
        })
}

/// Takes the model options in `#[dbgmodel(...)]` off the struct.
fn model_struct(item: &mut ItemStruct, errors: &mut Tokens) -> syn::Result<ModelStruct> {
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            "a generic instance model cannot be registered automatically; define it outside \
             the `#[dbgmodel::models]` module and use `#[dbgmodel::instance_model(manual)]`",
        ));
    }
    let mut options = InstanceOptions::default();
    item.attrs.retain(|attr| {
        if !attr.path().is_ident("dbgmodel") {
            return true;
        }
        let parsed = attr
            .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            .and_then(|metas| {
                metas.iter().try_for_each(|meta| {
                    options.parse(meta, "expected `name = \"...\"` or `display`")
                })
            });
        if let Err(error) = parsed {
            errors.extend(error.into_compile_error());
        }
        false
    });
    let ident = &item.ident;
    Ok(ModelStruct {
        ty: parse_quote!(#ident),
        condition: cfg_condition(&item.attrs)?,
        members: InstanceMembers::new(options),
    })
}

/// The name of the struct whose members an inherent, non-generic impl in
/// this module can declare.
fn local_owner(implementation: &ItemImpl) -> Option<String> {
    if implementation.trait_.is_some() || !implementation.generics.params.is_empty() {
        return None;
    }
    match &*implementation.self_ty {
        Type::Path(path) if path.qself.is_none() => path.path.get_ident().map(Ident::to_string),
        _ => None,
    }
}

fn has_members(implementation: &ItemImpl) -> bool {
    implementation.items.iter().any(|item| {
        matches!(item, ImplItem::Fn(function)
            if function.attrs.iter().any(|a| member_attribute_name(a).is_some()))
    })
}

/// Keeps the original methods visible to the editor without expanding the
/// failed declaration again as a standalone model.
fn strip_model_attributes(implementation: &mut ItemImpl) {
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
}

pub(super) fn models(mut module: ItemMod) -> syn::Result<Tokens> {
    let Some((_, items)) = &mut module.content else {
        return Err(syn::Error::new_spanned(
            module,
            "`models` requires an inline module",
        ));
    };
    let mut errors = Tokens::new();
    let mut models = HashMap::new();
    let mut order = Vec::new();
    for item in items.iter_mut() {
        let Item::Struct(item) = item else { continue };
        if !derives_dbgmodel(&item.attrs) {
            continue;
        }
        let name = item.ident.to_string();
        if models.contains_key(&name) {
            errors.extend(
                syn::Error::new_spanned(&item.ident, "duplicate instance model struct")
                    .into_compile_error(),
            );
            continue;
        }
        match model_struct(item, &mut errors) {
            Ok(model) => {
                order.push(name.clone());
                models.insert(name, model);
            }
            Err(error) => errors.extend(error.into_compile_error()),
        }
    }

    // Models register in source order: instance models at their struct.
    let mut group = Group::default();
    let mut output = Vec::with_capacity(items.len() + models.len() + 2);
    for mut item in std::mem::take(items) {
        match &mut item {
            Item::Struct(declaration) => {
                if let Some(model) = models.get(&declaration.ident.to_string()) {
                    let registered = group.instance(&model.ty, &model.condition);
                    let boxing = instance_boxing(&model.ty, &model.condition);
                    output.push(item);
                    output.push(Item::Verbatim(quote!(#registered #boxing)));
                    continue;
                }
            }
            Item::Impl(implementation) => {
                let attributed = implementation
                    .attrs
                    .iter()
                    .any(|a| attribute_name(a, MODEL_ATTRIBUTES).is_some());
                let owner = local_owner(implementation).and_then(|name| models.get_mut(&name));
                let result = match owner {
                    Some(model) if !attributed => model
                        .members
                        .add(implementation)
                        .and_then(|()| group.aliases(implementation)),
                    _ if !attributed && has_members(implementation) => {
                        Err(syn::Error::new_spanned(
                            &implementation.self_ty,
                            "model members need a `#[derive(dbgmodel::DbgModel)]` struct defined \
                             in this module, or a model attribute such as \
                             `#[dbgmodel::extend(...)]` on the impl",
                        ))
                    }
                    _ => match group.expand(implementation.clone()) {
                        Ok(expansion) => {
                            output.push(Item::Verbatim(expansion));
                            continue;
                        }
                        Err(error) => Err(error),
                    },
                };
                if let Err(error) = result {
                    strip_model_attributes(implementation);
                    errors.extend(error.into_compile_error());
                }
            }
            _ => {}
        }
        output.push(item);
    }
    for name in order {
        let ModelStruct {
            ty,
            condition,
            members,
        } = models.remove(&name).expect("model struct was collected");
        let register = members.finish(&ty, false);
        output.push(Item::Verbatim(quote! {
            #[cfg(#condition)]
            impl #ty {
                #register
            }
        }));
    }
    output.push(Item::Verbatim(group.finish()));
    output.push(Item::Verbatim(errors));
    *items = output;
    Ok(quote!(#module))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(module: ItemMod) -> String {
        models(module).unwrap().to_string()
    }

    #[test]
    fn members_need_their_struct_in_the_module() {
        let output = expand(parse_quote! {
            mod points {
                impl super::Point {
                    #[dbgmodel::property]
                    fn x(&self) -> u64 { 0 }
                }
            }
        });
        assert!(output.contains("struct defined in this module"));
        assert!(!output.contains("register_dbgmodel_instance_model"));
    }

    #[test]
    fn instance_model_attributes_point_to_the_struct() {
        let output = expand(parse_quote! {
            mod points {
                #[derive(dbgmodel::DbgModel)]
                struct Point;

                #[dbgmodel::instance_model(name = "Point")]
                impl Point {}
            }
        });
        assert!(output.contains("on the struct declares the instance model"));
    }

    #[test]
    fn struct_options_and_impl_blocks_form_one_model() {
        let output = expand(parse_quote! {
            mod points {
                #[derive(Clone, DbgModel)]
                #[dbgmodel(name = "Rust.Point")]
                struct Point;

                impl Point {
                    #[dbgmodel::property]
                    fn x(&self) -> u64 { 0 }
                }

                impl Point {
                    #[dbgmodel::property]
                    fn y(&self) -> u64 { 0 }
                }
            }
        });
        assert_eq!(
            output
                .matches("fn register_dbgmodel_instance_model")
                .count(),
            1
        );
        assert!(output.contains("\"Rust.Point\""));
        assert!(output.contains("\"X\"") && output.contains("\"Y\""));
        assert!(!output.contains("dbgmodel (name"));
    }
}

use std::collections::HashSet;

use proc_macro2::TokenStream as Tokens;
use quote::{quote, quote_spanned};
use syn::{Data, DeriveInput, LitByteStr, LitStr};

use super::{doc_summary, pascal_case, MemberOptions};

pub(super) fn derive(input: DeriveInput) -> syn::Result<Tokens> {
    if let Some(attr) = input
        .attrs
        .iter()
        .find(|a| a.path().is_ident("dbgmodel_property"))
    {
        return Err(syn::Error::new_spanned(
            attr,
            "`dbgmodel_property` belongs on a field",
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            input.ident,
            "DbgModel requires a struct",
        ));
    };
    let mut names = HashSet::new();
    let mut properties = Vec::new();
    let mut registrations = Vec::new();
    for (index, field) in data.fields.iter().enumerate() {
        let mut attributes = field
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("dbgmodel_property"));
        let Some(attribute) = attributes.next() else {
            continue;
        };
        if let Some(extra) = attributes.next() {
            return Err(syn::Error::new_spanned(
                extra,
                "duplicate `dbgmodel_property` attribute",
            ));
        }
        let mut options = MemberOptions::parse(attribute)?;
        options.help = options.help.or_else(|| doc_summary(&field.attrs));
        let name = match (&options.name, &field.ident) {
            (Some(name), _) => name.clone(),
            (_, Some(ident)) => LitStr::new(&pascal_case(ident), ident.span()),
            _ => {
                return Err(syn::Error::new_spanned(
                    attribute,
                    "tuple fields require `name = \"...\"`",
                ))
            }
        };
        if name.value().is_empty() {
            return Err(syn::Error::new_spanned(
                name,
                "property name must not be empty",
            ));
        }
        if !names.insert(name.value()) {
            return Err(syn::Error::new_spanned(
                &name,
                format!("duplicate projected property `{}`", name.value()),
            ));
        }
        let member = options.member(&name);
        let field = field
            .ident
            .clone()
            .map(syn::Member::Named)
            .unwrap_or_else(|| syn::Member::from(index));
        properties.push(name);
        let getter = quote! {
            |__host, _, __data| {
                ::dbgmodel::BoxObject::box_object(&__data.#field, __host)
            }
        };
        registrations.push(if options.writable {
            quote! {
                __model.add_property(#member, #getter, |_, __data, __value| {
                    __data.#field = __value;
                    ::core::result::Result::Ok(())
                })?;
            }
        } else {
            quote! { __model.add_read_only_property(#member, #getter)?; }
        });
    }
    let ty = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::dbgmodel::__private::DbgModelFields for #ty #ty_generics #where_clause {
            const NAMES: &'static [&'static str] = &[#(#properties),*];

            fn register_fields(__model: &mut ::dbgmodel::TypedInstanceModel<Self>)
                -> ::core::result::Result<(), ::dbgmodel::Error> {
                #(#registrations)*
                ::core::result::Result::Ok(())
            }
        }
    })
}

// The derive and impl can be in different modules. Match byte literals
// because string equality is not const on the minimum supported Rust.
pub(super) fn check_collisions(
    implementation: &syn::ItemImpl,
    members: &[(Tokens, LitStr)],
) -> Tokens {
    if members.is_empty() {
        return Tokens::new();
    }

    let checks = members.iter().map(|(condition, name)| {
        let bytes = LitByteStr::new(name.value().as_bytes(), name.span());
        let message = format!("member `{}` conflicts with a projected field", name.value());
        quote_spanned! {name.span()=>
            #[cfg(#condition)]
            #bytes => ::core::panic!("{}", #message),
        }
    });
    // An anonymous constant runs during `cargo check`. Generic impls need
    // an inline constant instead, evaluated at monomorphization.
    let ty = &implementation.self_ty;
    let check = quote! {
        let mut fields = <#ty as ::dbgmodel::__private::DbgModelFields>::NAMES;
        while let [field, rest @ ..] = fields {
            match field.as_bytes() {
                #(#checks)*
                _ => {}
            }
            fields = rest;
        }
    };
    if implementation.generics.params.is_empty() {
        quote! { const _: () = { #check }; }
    } else {
        quote! { const { #check } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_is_a_field_only_flag_not_a_custom_setter() {
        for attribute in [
            syn::parse_quote!(#[dbgmodel_property(writable, writable)]),
            syn::parse_quote!(#[dbgmodel_property(setter = set_value)]),
            syn::parse_quote!(#[dbgmodel::property(writable)]),
        ] {
            assert!(MemberOptions::parse(&attribute).is_err());
        }
    }

    #[test]
    fn duplicate_projected_names_use_the_debugger_spelling() {
        let error = derive(syn::parse_quote! {
            struct Row {
                #[dbgmodel_property]
                item_count: u64,
                #[dbgmodel_property(name = "ItemCount")]
                other: u64,
            }
        })
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("duplicate projected property `ItemCount`"));
    }
}

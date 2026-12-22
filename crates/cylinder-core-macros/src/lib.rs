//! Derive macros for `cylinder-core`.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

use proc_macro::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields, GenericArgument, PathArguments, Type, parse_macro_input};

/// Derives `cylinder_core::Inject` for a struct of injected services.
///
/// - `Arc<T>` fields are required and resolved by `T`'s `Service::NAME`.
/// - `Option<Arc<T>>` fields are optional; `#[inject(optional)]` says so explicitly and is
///   refused on any other field type.
/// - `#[inject(key = PATH)]` resolves the field through the `ServiceKey` constant `PATH` instead.
#[proc_macro_derive(Inject, attributes(inject))]
pub fn derive_inject(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

fn inner_arc(ty: &Type) -> Option<&Type> {
    generic_arg(ty, "Arc")
}

fn generic_arg<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else { return None };
    let last = path.path.segments.last()?;
    if last.ident != wrapper {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return None;
    };
    args.args.iter().find_map(|a| match a {
        GenericArgument::Type(t) => Some(t),
        _ => None,
    })
}

fn expand(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let name = &input.ident;
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            input,
            "Inject can only be derived for structs",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new_spanned(input, "Inject needs named fields"));
    };
    let mut requirements = Vec::new();
    let mut resolves = Vec::new();
    for field in &fields.named {
        let ident = field.ident.as_ref().expect("named field");
        let mut key: Option<syn::Path> = None;
        let mut marked_optional = false;
        for attr in &field.attrs {
            if attr.path().is_ident("inject") {
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("key") {
                        key = Some(meta.value()?.parse()?);
                        Ok(())
                    } else if meta.path.is_ident("optional") {
                        marked_optional = true;
                        Ok(())
                    } else {
                        Err(meta.error("expected `key = PATH` or `optional`"))
                    }
                })?;
            }
        }
        let (optional, service) = if let Some(inner) = generic_arg(&field.ty, "Option") {
            let service = inner_arc(inner)
                .ok_or_else(|| syn::Error::new_spanned(&field.ty, "expected `Option<Arc<T>>`"))?;
            (true, service)
        } else if marked_optional {
            return Err(syn::Error::new_spanned(
                &field.ty,
                "`#[inject(optional)]` needs a field of type `Option<Arc<T>>`",
            ));
        } else {
            let service = inner_arc(&field.ty)
                .ok_or_else(|| syn::Error::new_spanned(&field.ty, "expected `Arc<T>`"))?;
            (false, service)
        };
        let key_expr = if let Some(path) = &key {
            quote! { #path }
        } else {
            quote! { <#service as ::cylinder_core::Service>::key() }
        };
        requirements.push(quote! {
            ::cylinder_core::Requirement { name: (#key_expr).name, optional: #optional }
        });
        if optional {
            resolves.push(quote! { #ident: ctx.get(&#key_expr), });
        } else {
            resolves.push(quote! { #ident: ctx.get(&#key_expr)?, });
        }
    }
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::cylinder_core::Inject for #name #ty_generics #where_clause {
            fn requirements() -> ::std::vec::Vec<::cylinder_core::Requirement> {
                ::std::vec![#(#requirements),*]
            }
            fn resolve(ctx: &::cylinder_core::Ctx) -> ::std::option::Option<Self> {
                ::std::option::Option::Some(Self { #(#resolves)* })
            }
        }
    })
}

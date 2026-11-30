use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::quote;
use syn::{Error, ItemFn, parse_macro_input, spanned::Spanned};

#[proc_macro_attribute]
pub fn test(args: TokenStream, item: TokenStream) -> TokenStream {
    let case = parse_macro_input!(item as ItemFn);
    if !args.is_empty() {
        return Error::new(Tokens::from(args).span(), "#[db::test] takes no arguments")
            .to_compile_error()
            .into();
    }
    match check_takes_only_a_db(&case) {
        Ok(()) => run_on_both_backends(case).into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn check_takes_only_a_db(case: &ItemFn) -> Result<(), Error> {
    if case.sig.asyncness.is_none() {
        return Err(Error::new(case.sig.span(), "#[db::test] needs an async fn"));
    }
    if case.sig.inputs.len() != 1 {
        return Err(Error::new(
            case.sig.inputs.span(),
            "#[db::test] needs a fn taking only the `Db`",
        ));
    }
    Ok(())
}

fn run_on_both_backends(case: ItemFn) -> Tokens {
    let ItemFn {
        attrs, sig, block, ..
    } = case;
    let name = &sig.ident;
    let db = &sig.inputs;
    let output = &sig.output;
    quote! {
        async fn #name(#db) #output #block

        mod #name {
            #[allow(unused_imports)]
            use super::*;

            #(#attrs)*
            #[::core::prelude::v1::test]
            fn postgres() #output {
                ::db::testing::run_on_postgres(module_path!(), |pool| {
                    super::#name(::db::testing::postgres_db(pool))
                })
            }

            #(#attrs)*
            #[::core::prelude::v1::test]
            fn sqlite() #output {
                ::db::testing::run_on_sqlite(super::#name)
            }
        }
    }
}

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
        Ok(()) => run_on_postgres(case).into(),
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

fn run_on_postgres(case: ItemFn) -> Tokens {
    let ItemFn {
        attrs, sig, block, ..
    } = case;
    let name = &sig.ident;
    let db = &sig.inputs;
    let output = &sig.output;
    quote! {
        #(#attrs)*
        #[::core::prelude::v1::test]
        fn #name() #output {
            async fn #name(#db) #output #block
            ::db::testing::run_on_postgres(
                concat!(module_path!(), "::", stringify!(#name)),
                |pool| #name(::db::testing::postgres_db(pool)),
            )
        }
    }
}

use std::future::Future;

use leptos::prelude::*;

pub fn load<T, Fut>(
    fetch: impl Fn() -> Fut + 'static,
    apply: impl Fn(T) + 'static,
) -> LocalResource<T>
where
    T: Clone + 'static,
    Fut: Future<Output = T> + 'static,
{
    let resource = LocalResource::new(fetch);
    Effect::new(move |_| {
        if let Some(value) = resource.get() {
            untrack(|| apply(value));
        }
    });
    resource
}

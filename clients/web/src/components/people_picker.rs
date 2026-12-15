use leptos::prelude::*;

use client_core::people::{Pickable, matching};

use crate::icon::{Icon, person_icon};

const SEARCH_PEOPLE: &str = "Search people";
const NOBODY_MATCHES: &str = "Nobody else matches.";
const SERVER_ONLY: &str = "Only people on this server are listed.";

#[component]
pub fn PeoplePicker<P>(
    #[prop(into)] people: Signal<Vec<P>>,
    #[prop(into)] picked: Signal<Vec<P::Id>>,
    toggle: Callback<P>,
) -> impl IntoView
where
    P: Pickable + Send + Sync + 'static,
    P::Id: Send + Sync + 'static,
{
    let query = RwSignal::new(String::new());
    view! {
        <div class="user-picker">
            <label class="user-picker__search">
                <Icon name="search" />
                <input
                    class="user-picker__input"
                    type="search"
                    placeholder=SEARCH_PEOPLE
                    aria-label=SEARCH_PEOPLE
                    prop:value=move || query.get()
                    on:input:target=move |event| query.set(event.target().value())
                />
            </label>
            <ul class="user-picker__list">
                {move || {
                    let people = people.read();
                    let shown = matching(&people, &query.read());
                    if shown.is_empty() {
                        return view! { <li class="user-picker__empty">{NOBODY_MATCHES}</li> }
                            .into_any();
                    }
                    shown
                        .into_iter()
                        .cloned()
                        .map(|person| {
                            let id = person.id();
                            let checked = move || picked.read().contains(&id);
                            let name = person.name().to_owned();
                            let accessible_name = person.accessible_name();
                            let icon = person_icon(person.kind());
                            view! {
                                <li>
                                    <label class="user-picker__row">
                                        <input
                                            type="checkbox"
                                            class="user-picker__check"
                                            aria-label=accessible_name
                                            prop:checked=checked
                                            on:change=move |_| toggle.run(person.clone())
                                        />
                                        <span class="avatar avatar--small" aria-hidden="true">
                                            <Icon name=icon />
                                        </span>
                                        {name}
                                    </label>
                                </li>
                            }
                        })
                        .collect_view()
                        .into_any()
                }}
            </ul>
            <p class="user-picker__note">{SERVER_ONLY}</p>
        </div>
    }
}

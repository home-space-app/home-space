use leptos::{prelude::*, task::spawn_local};

use client_core::{
    labels::platform,
    people::{self, Pickable, Recipient, groups_then_users},
    share::{ADD_PEOPLE, REMOVE_PERSON},
    transfers::{
        VISIBILITIES, people_seeing, visibility_hint, visibility_request, visibility_title,
    },
};
use protocol::{Device, DeviceVisibility, GroupRef, UserRef};

use crate::{
    components::{ErrorAlert, Menu, PeoplePicker},
    icon::{Icon, person_icon},
    load,
    session::{self, Auth},
};

const VISIBILITY_GROUP: &str = "device-visibility";
const PICKER_ID: &str = "visibility-people";

#[component]
pub fn VisibilityDialog(device: Device, auth: Auth, on_close: Callback<bool>) -> impl IntoView {
    let id = device.id;
    let choice = RwSignal::new(device.visibility);
    let picked = RwSignal::new(people_seeing(&device));
    let users = RwSignal::new(Vec::<UserRef>::new());
    let groups = RwSignal::new(Vec::<GroupRef>::new());
    let people = Signal::derive(move || groups_then_users(&groups.read(), &users.read()));
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);

    load::load(
        || async { session::client().users().await },
        move |result| match result {
            Ok(listed) => users.set(listed),
            Err(err) => error.set(Some(auth.fail(&err))),
        },
    );

    load::load(
        || async { session::client().device_viewer_groups().await },
        move |result| match result {
            Ok(listed) => groups.set(listed),
            Err(err) => error.set(Some(auth.fail(&err))),
        },
    );

    let toggle = move |person: Recipient| {
        picked.update(|picked| people::toggle(picked, person));
    };
    let can_save = move || {
        !saving.get() && (choice.get() != DeviceVisibility::Users || !picked.read().is_empty())
    };
    let save = move |_| {
        let request = visibility_request(choice.get_untracked(), &picked.read_untracked());
        saving.set(true);
        spawn_local(async move {
            match session::client().set_device_visibility(id, &request).await {
                Ok(()) => on_close.run(true),
                Err(err) => {
                    saving.set(false);
                    error.set(Some(auth.fail(&err)));
                }
            }
        });
    };
    let title = format!("Who can see {}?", device.name);
    let subtitle = format!("{} · Only affects this device", platform(&device.platform));

    view! {
        <div class="modal" on:click=move |_| on_close.run(false)>
            <div
                class="modal__panel modal__panel--wide"
                role="dialog"
                aria-modal="true"
                aria-labelledby="visibility-title"
                on:click=|event| event.stop_propagation()
            >
                <header class="modal__header">
                    <h2 id="visibility-title" class="modal__title">{title}</h2>
                    <p class="modal__subtitle">{subtitle}</p>
                </header>
                <div class="choices" role="radiogroup">
                    {VISIBILITIES
                        .into_iter()
                        .map(|visibility| {
                            let selected = move || choice.get() == visibility;
                            view! {
                                <div class="choice" class:choice--selected=selected>
                                    <label class="choice__label">
                                        <input
                                            type="radio"
                                            class="choice__radio"
                                            name=VISIBILITY_GROUP
                                            prop:checked=selected
                                            on:change=move |_| choice.set(visibility)
                                        />
                                        <span class="choice__copy">
                                            <span class="choice__title">
                                                {visibility_title(visibility)}
                                            </span>
                                            <span class="choice__hint">
                                                {visibility_hint(visibility)}
                                            </span>
                                        </span>
                                    </label>
                                    {(visibility == DeviceVisibility::Users)
                                        .then(|| {
                                            view! {
                                                <Show when=selected>
                                                    <PeopleChips picked people toggle />
                                                </Show>
                                            }
                                        })}
                                </div>
                            }
                        })
                        .collect_view()}
                </div>
                <p class="modal__note">
                    "New devices start visible only to you. Your other devices keep their own setting."
                </p>
                <ErrorAlert message=error />
                <div class="modal__actions">
                    <button class="button" on:click=move |_| on_close.run(false)>
                        "Cancel"
                    </button>
                    <button
                        class="button button--primary"
                        disabled=move || !can_save()
                        on:click=save
                    >
                        <Icon name="check" />
                        "Save"
                    </button>
                </div>
            </div>
        </div>
    }
}

#[component]
fn PeopleChips(
    picked: RwSignal<Vec<Recipient>>,
    people: Signal<Vec<Recipient>>,
    toggle: impl Fn(Recipient) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    view! {
        <div class="chips">
            <For
                each=move || picked.get()
                key=Pickable::id
                children=move |person| {
                    let name = person.name().to_owned();
                    let label = format!("{REMOVE_PERSON} {}", person.accessible_name());
                    let icon = person_icon(person.kind());
                    view! {
                        <span class="chip">
                            <span class="avatar avatar--small" aria-hidden="true">
                                <Icon name=icon />
                            </span>
                            {name}
                            <button
                                class="chip__remove"
                                aria-label=label
                                on:click=move |_| toggle(person.clone())
                            >
                                <Icon name="close" />
                            </button>
                        </span>
                    }
                }
            />
            <Menu
                id=PICKER_ID.to_owned()
                label=ADD_PEOPLE
                icon="person_add"
                text=Signal::stored(ADD_PEOPLE.to_owned())
                align_start=true
            >
                <PeoplePicker
                    people
                    picked=Signal::derive(move || {
                        picked.read().iter().map(Pickable::id).collect()
                    })
                    toggle=Callback::new(toggle)
                />
            </Menu>
        </div>
    }
}

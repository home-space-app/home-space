use leptos::{ev::SubmitEvent, prelude::*, task::spawn_local};

use api_client::ApiError;
use client_core::{
    groups::{
        NAME_REQUIRED, NAME_TAKEN, assignable_people, drop_group, matches_search, members_label,
        put_group,
    },
    shared_link::initial,
};
use protocol::{ErrorCode, Group, GroupId, UserRef, rules::group_name_problem};

use crate::{
    components::{ErrorAlert, Menu, MenuItem, PeoplePicker},
    icon::Icon,
    load,
    session::{self, Auth},
};

#[component]
pub fn GroupsTab(auth: Auth) -> impl IntoView {
    let groups = RwSignal::new(Vec::<Group>::new());
    let people = RwSignal::new(Vec::<UserRef>::new());
    let loaded = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let query = RwSignal::new(String::new());
    let creating = RwSignal::new(false);
    let assigning = RwSignal::new(None::<GroupId>);
    let deleting = RwSignal::new(None::<Group>);

    load::load(
        || async { session::client().groups().await },
        move |result| match result {
            Ok(found) => {
                groups.set(found);
                loaded.set(true);
            }
            Err(err) => error.set(Some(auth.fail(&err))),
        },
    );
    load::load(
        || async { session::client().accounts().await },
        move |result| match result {
            Ok(accounts) => people.set(assignable_people(&accounts)),
            Err(err) => error.set(Some(auth.fail(&err))),
        },
    );

    let replace = Callback::new(move |group: Group| groups.update(|all| put_group(all, group)));
    let toggle_member = Callback::new(move |(id, user): (GroupId, UserRef)| {
        let member = groups.with_untracked(|all| {
            all.iter()
                .any(|group| group.id == id && group.has_member(user.id))
        });
        spawn_local(async move {
            let client = session::client();
            let changed = if member {
                client.remove_group_member(id, user.id).await
            } else {
                client.add_group_member(id, user.id).await
            };
            match changed {
                Ok(group) => replace.run(group),
                Err(err) => error.set(Some(auth.fail(&err))),
            }
        });
    });
    let confirm_delete = Callback::new(move |group: Group| {
        deleting.set(None);
        spawn_local(async move {
            match session::client().delete_group(group.id).await {
                Ok(()) => groups.update(|all| drop_group(all, group.id)),
                Err(err) => error.set(Some(auth.fail(&err))),
            }
        });
    });
    let assign = Callback::new(move |id: GroupId| assigning.set(Some(id)));
    let ask_delete = Callback::new(move |group: Group| deleting.set(Some(group)));

    let visible = move || {
        let query = query.get();
        groups.with(|all| {
            all.iter()
                .filter(|group| matches_search(group, &query))
                .cloned()
                .collect::<Vec<_>>()
        })
    };

    view! {
        <div class="admin-toolbar">
            <label class="search-field">
                <Icon name="search" />
                <input
                    class="search-field__input"
                    type="search"
                    placeholder="Search groups"
                    aria-label="Search groups"
                    prop:value=move || query.get()
                    on:input:target=move |event| query.set(event.target().value())
                />
            </label>
            <span class="page-header__spacer"></span>
            <button class="button button--primary" on:click=move |_| creating.set(true)>
                <Icon name="add" />
                <span class="label">"New group"</span>
            </button>
        </div>
        <ErrorAlert message=error />
        <section class="card card--table">
            <div class="table-scroll">
                <table class="data-table groups-table">
                    <thead>
                        <tr>
                            <th>"Group"</th>
                            <th>"Members"</th>
                            <th class="accounts-table__actions">
                                <span class="visually-hidden">"Actions"</span>
                            </th>
                        </tr>
                    </thead>
                    <tbody>
                        {move || {
                            let rows = visible();
                            if rows.is_empty() && loaded.get() {
                                let empty = if groups.with(Vec::is_empty) {
                                    "No groups yet."
                                } else {
                                    "No groups match."
                                };
                                return view! {
                                    <tr>
                                        <td colspan="3" class="accounts-table__empty">{empty}</td>
                                    </tr>
                                }
                                    .into_any();
                            }
                            rows.into_iter()
                                .map(|group| view! { <GroupRow group toggle_member assign ask_delete /> })
                                .collect_view()
                                .into_any()
                        }}
                    </tbody>
                </table>
            </div>
        </section>
        {move || {
            creating
                .get()
                .then(|| {
                    view! {
                        <NewGroupDialog
                            auth
                            on_close=Callback::new(move |created: Option<Group>| {
                                creating.set(false);
                                if let Some(created) = created {
                                    replace.run(created);
                                }
                            })
                        />
                    }
                })
        }}
        {move || {
            assigning
                .get()
                .map(|id| {
                    let group = Signal::derive(move || {
                        groups.with(|all| all.iter().find(|group| group.id == id).cloned())
                    });
                    view! {
                        <MembersDialog
                            group
                            people
                            toggle=Callback::new(move |user: UserRef| toggle_member.run((id, user)))
                            on_close=Callback::new(move |()| assigning.set(None))
                        />
                    }
                })
        }}
        {move || {
            deleting
                .get()
                .map(|group| {
                    view! {
                        <DeleteGroupDialog
                            group
                            on_cancel=Callback::new(move |()| deleting.set(None))
                            on_confirm=confirm_delete
                        />
                    }
                })
        }}
    }
}

#[component]
fn GroupRow(
    group: Group,
    toggle_member: Callback<(GroupId, UserRef)>,
    assign: Callback<GroupId>,
    ask_delete: Callback<Group>,
) -> impl IntoView {
    let id = group.id;
    let count = members_label(group.members.len());
    let target = group.clone();
    let delete = Callback::new(move |()| ask_delete.run(target.clone()));
    view! {
        <tr>
            <td>
                <span class="user-cell">
                    <span class="avatar" aria-hidden="true">{initial(&group.name)}</span>
                    <span class="user-cell__text">
                        <span class="user-cell__name">{group.name.clone()}</span>
                        <span class="user-cell__detail">{count}</span>
                    </span>
                </span>
            </td>
            <td>
                <ul class="member-chips" aria-label=format!("Members of {}", group.name)>
                    {group
                        .members
                        .into_iter()
                        .map(|member| view! { <MemberChip group=id member toggle_member /> })
                        .collect_view()}
                </ul>
            </td>
            <td class="accounts-table__actions">
                <span class="accounts-table__buttons">
                    <button class="button button--small" on:click=move |_| assign.run(id)>
                        <Icon name="person_add" />
                        "Members"
                    </button>
                    <Menu id=format!("group-menu-{id}") label="Group actions">
                        <MenuItem icon="delete" label="Delete" danger=true on_select=delete />
                    </Menu>
                </span>
            </td>
        </tr>
    }
}

#[component]
fn MemberChip(
    group: GroupId,
    member: UserRef,
    toggle_member: Callback<(GroupId, UserRef)>,
) -> impl IntoView {
    let name = member.username.clone();
    view! {
        <li class="chip">
            <span class="avatar avatar--small" aria-hidden="true">{initial(&name)}</span>
            {name.clone()}
            <button
                class="chip__remove"
                aria-label=format!("Remove {name}")
                on:click=move |_| toggle_member.run((group, member.clone()))
            >
                <Icon name="close" />
            </button>
        </li>
    }
}

#[component]
fn NewGroupDialog(auth: Auth, on_close: Callback<Option<Group>>) -> impl IntoView {
    let name = RwSignal::new(String::new());
    let problem = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        if busy.get_untracked() {
            return;
        }
        let chosen = name.get_untracked().trim().to_owned();
        if chosen.is_empty() {
            problem.set(Some(NAME_REQUIRED.to_owned()));
            return;
        }
        if let Some(message) = group_name_problem(&chosen) {
            problem.set(Some(message.to_owned()));
            return;
        }
        busy.set(true);
        spawn_local(async move {
            match session::client().create_group(&chosen).await {
                Ok(created) => on_close.run(Some(created)),
                Err(err) => {
                    busy.set(false);
                    problem.set(Some(match err {
                        ApiError::Api {
                            code: ErrorCode::Conflict,
                            ..
                        } => NAME_TAKEN.to_owned(),
                        other => auth.fail(&other),
                    }));
                }
            }
        });
    };

    view! {
        <div class="modal" on:click=move |_| on_close.run(None)>
            <form
                class="modal__panel modal__panel--form"
                role="dialog"
                aria-modal="true"
                aria-labelledby="new-group-title"
                on:click=|event| event.stop_propagation()
                on:submit=submit
            >
                <header class="modal__header modal__header--close">
                    <h2 class="modal__title" id="new-group-title">"New group"</h2>
                    <button
                        type="button"
                        class="button button--ghost button--small"
                        aria-label="Close"
                        on:click=move |_| on_close.run(None)
                    >
                        <Icon name="close" />
                    </button>
                </header>
                <label class="field">
                    <span class="field__label">"Name"</span>
                    <input
                        class="field__input"
                        autocomplete="off"
                        autofocus
                        prop:value=move || name.get()
                        on:input:target=move |event| name.set(event.target().value())
                    />
                </label>
                {move || {
                    problem
                        .get()
                        .map(|message| {
                            view! { <p class="alert alert--error" role="alert">{message}</p> }
                        })
                }}
                <div class="modal__actions">
                    <button type="button" class="button" on:click=move |_| on_close.run(None)>
                        "Cancel"
                    </button>
                    <button type="submit" class="button button--primary" disabled=move || busy.get()>
                        "Create group"
                    </button>
                </div>
            </form>
        </div>
    }
}

#[component]
fn MembersDialog(
    #[prop(into)] group: Signal<Option<Group>>,
    #[prop(into)] people: Signal<Vec<UserRef>>,
    toggle: Callback<UserRef>,
    on_close: Callback<()>,
) -> impl IntoView {
    let title = move || {
        group.with(|group| {
            group
                .as_ref()
                .map_or_else(String::new, |group| format!("Members of {}", group.name))
        })
    };
    let picked = Signal::derive(move || {
        group.with(|group| {
            group
                .iter()
                .flat_map(|group| group.members.iter().map(|member| member.id))
                .collect::<Vec<_>>()
        })
    });
    view! {
        <div class="modal" on:click=move |_| on_close.run(())>
            <div
                class="modal__panel"
                role="dialog"
                aria-modal="true"
                aria-labelledby="group-members-title"
                on:click=|event| event.stop_propagation()
            >
                <header class="modal__header modal__header--close">
                    <h2 class="modal__title" id="group-members-title">{title}</h2>
                    <button
                        type="button"
                        class="button button--ghost button--small"
                        aria-label="Close"
                        on:click=move |_| on_close.run(())
                    >
                        <Icon name="close" />
                    </button>
                    <p class="modal__subtitle">"Tick a user to assign them, untick to unassign."</p>
                </header>
                <PeoplePicker people picked toggle />
                <div class="modal__actions">
                    <button class="button button--primary" on:click=move |_| on_close.run(())>
                        "Done"
                    </button>
                </div>
            </div>
        </div>
    }
}

#[component]
fn DeleteGroupDialog(
    group: Group,
    on_cancel: Callback<()>,
    on_confirm: Callback<Group>,
) -> impl IntoView {
    let name = group.name.clone();
    let members = members_label(group.members.len()).to_lowercase();
    view! {
        <div class="modal modal--top" on:click=move |_| on_cancel.run(())>
            <div
                class="modal__panel"
                role="alertdialog"
                aria-modal="true"
                aria-labelledby="delete-group-title"
                on:click=|event| event.stop_propagation()
            >
                <header class="modal__header">
                    <h2 class="modal__title" id="delete-group-title">
                        {format!("Delete {name}?")}
                    </h2>
                    <p class="modal__subtitle">
                        {format!(
                            "The group is deleted and its members ({members}) are unassigned from it. They lose access to what is shared with the group. Their accounts and files stay as they are.",
                        )}
                    </p>
                </header>
                <div class="modal__actions">
                    <button class="button" on:click=move |_| on_cancel.run(())>
                        "Cancel"
                    </button>
                    <button
                        class="button button--danger"
                        on:click=move |_| on_confirm.run(group.clone())
                    >
                        "Delete group"
                    </button>
                </div>
            </div>
        </div>
    }
}

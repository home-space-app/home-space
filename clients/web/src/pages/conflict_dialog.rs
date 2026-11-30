use leptos::prelude::*;

use client_core::labels::describe;
use protocol::{Conflict, Node, OnConflict};

use crate::locale::short_date;

#[component]
pub fn ConflictDialog(
    title: String,
    conflicts: Vec<Conflict>,
    on_choose: Callback<Option<OnConflict>>,
) -> impl IntoView {
    let rows = conflicts
        .into_iter()
        .map(|conflict| {
            let existing = conflict.existing.as_ref().map(describe_node);
            view! {
                <li class="conflict-list__item">
                    <p class="conflict-list__name">{conflict.source.name.clone()}</p>
                    <p class="conflict-list__path">{conflict.path.clone()}</p>
                    <dl class="conflict-list__versions">
                        <dt>"Incoming"</dt>
                        <dd>{describe_node(&conflict.source)}</dd>
                        <dt>"Existing"</dt>
                        <dd>{existing.unwrap_or_else(|| "Also selected".to_owned())}</dd>
                    </dl>
                </li>
            }
        })
        .collect_view();

    view! {
        <div class="modal" on:click=move |_| on_choose.run(None)>
            <div
                class="modal__panel modal__panel--wide"
                role="alertdialog"
                aria-modal="true"
                on:click=|event| event.stop_propagation()
            >
                <header class="modal__header">
                    <h2 class="modal__title">{title}</h2>
                    <p class="modal__subtitle">
                        "Override replaces the current content and keeps it as a version."
                    </p>
                </header>
                <ul class="conflict-list">{rows}</ul>
                <div class="modal__actions">
                    <button class="button" on:click=move |_| on_choose.run(None)>
                        "Cancel"
                    </button>
                    <button
                        class="button"
                        on:click=move |_| on_choose.run(Some(OnConflict::Skip))
                    >
                        "Skip these files"
                    </button>
                    <button
                        class="button button--danger"
                        on:click=move |_| on_choose.run(Some(OnConflict::Override))
                    >
                        "Override"
                    </button>
                </div>
            </div>
        </div>
    }
}

fn describe_node(node: &Node) -> String {
    describe(node, short_date)
}

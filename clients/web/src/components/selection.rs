use std::collections::HashSet;

use leptos::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, MouseEvent};

use client_core::selection::{Coverage, coverage};
use protocol::NodeId;

use crate::icon::Icon;

const ICON_CHECKED: &str = "check_box";
const ICON_UNCHECKED: &str = "check_box_outline_blank";
const ICON_MIXED: &str = "indeterminate_check_box";

const INTERACTIVE_SELECTOR: &str = "a, button, input, .node-table__cell--actions";

fn toggle(selected: RwSignal<HashSet<NodeId>>, id: NodeId) {
    selected.update(|ids| {
        if !ids.remove(&id) {
            ids.insert(id);
        }
    });
}

pub fn select_on_click(
    id: NodeId,
    selected: RwSignal<HashSet<NodeId>>,
) -> impl Fn(MouseEvent) + Copy + 'static {
    move |event: MouseEvent| {
        let interactive = event
            .target()
            .and_then(|target| target.dyn_into::<Element>().ok())
            .is_some_and(|element| matches!(element.closest(INTERACTIVE_SELECTOR), Ok(Some(_))));
        if !interactive {
            if event.ctrl_key() || event.meta_key() || event.shift_key() {
                toggle(selected, id);
            } else {
                selected.set(HashSet::from([id]));
            }
        }
    }
}

#[component]
fn Checkbox(
    #[prop(into)] icon: Signal<&'static str>,
    #[prop(into)] checked: Signal<String>,
    #[prop(into)] label: Signal<String>,
    on_toggle: Callback<()>,
) -> impl IntoView {
    view! {
        <button
            class="node-table__checkbox"
            role="checkbox"
            aria-checked=move || checked.get()
            aria-label=move || label.get()
            on:click=move |_| on_toggle.run(())
        >
            {move || view! { <Icon name=icon.get() /> }}
        </button>
    }
}

#[component]
pub fn SelectAll(
    #[prop(into)] ids: Signal<Vec<NodeId>>,
    selected: RwSignal<HashSet<NodeId>>,
) -> impl IntoView {
    let state = Memo::new(move |_| {
        coverage(ids.read().iter().copied(), |id| {
            selected.read().contains(&id)
        })
    });
    let icon = move || match state.get() {
        Coverage::None => ICON_UNCHECKED,
        Coverage::Some => ICON_MIXED,
        Coverage::All => ICON_CHECKED,
    };
    let checked = move || {
        match state.get() {
            Coverage::None => "false",
            Coverage::Some => "mixed",
            Coverage::All => "true",
        }
        .to_owned()
    };
    let on_toggle = Callback::new(move |()| {
        if state.get_untracked() == Coverage::All {
            selected.update(HashSet::clear);
        } else {
            selected.set(ids.get_untracked().into_iter().collect());
        }
    });
    view! { <Checkbox icon checked label="Select all" on_toggle /> }
}

#[component]
pub fn RowCheckbox(id: NodeId, name: String, selected: RwSignal<HashSet<NodeId>>) -> impl IntoView {
    let is_selected = move || selected.read().contains(&id);
    let icon = move || {
        if is_selected() {
            ICON_CHECKED
        } else {
            ICON_UNCHECKED
        }
    };
    let checked = move || is_selected().to_string();
    view! {
        <Checkbox
            icon=Signal::derive(icon)
            checked=Signal::derive(checked)
            label=format!("Select {name}")
            on_toggle=Callback::new(move |()| toggle(selected, id))
        />
    }
}

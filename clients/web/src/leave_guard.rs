use leptos::{ev, prelude::*};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{Element, MouseEvent};

const CLICK: &str = "click";
const ANCHOR: &str = "a[href]";
const HREF: &str = "href";
const TARGET: &str = "target";
const DOWNLOAD: &str = "download";
const SELF_TARGET: &str = "_self";
const MAIN_BUTTON: i16 = 0;

#[derive(Clone, Copy)]
pub struct LeaveGuard {
    unsaved: RwSignal<bool>,
    pending: RwSignal<Option<String>>,
}

impl LeaveGuard {
    pub fn allows(self, path: &str) -> bool {
        if self.unsaved.get_untracked() {
            self.pending.set(Some(path.to_owned()));
            false
        } else {
            true
        }
    }

    pub fn set_unsaved(self, unsaved: bool) {
        self.unsaved.set(unsaved);
        if !unsaved {
            self.pending.set(None);
        }
    }

    pub fn pending(self) -> ReadSignal<Option<String>> {
        self.pending.read_only()
    }

    pub fn stay(self) {
        self.pending.set(None);
    }

    pub fn take(self) -> Option<String> {
        self.unsaved.set(false);
        self.pending.try_update(Option::take).flatten()
    }
}

pub fn provide() {
    let guard = LeaveGuard {
        unsaved: RwSignal::new(false),
        pending: RwSignal::new(None),
    };
    provide_context(guard);
    catch_links(guard);
    let unload = window_event_listener(ev::beforeunload, move |event| {
        if guard.unsaved.get_untracked() {
            event.prevent_default();
        }
    });
    on_cleanup(move || unload.remove());
}

pub fn use_leave_guard() -> LeaveGuard {
    expect_context()
}

fn catch_links(guard: LeaveGuard) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let on_click = Closure::<dyn Fn(MouseEvent)>::new(move |event: MouseEvent| {
        if !guard.unsaved.get_untracked() || !plain_click(&event) {
            return;
        }
        if let Some(path) = in_app_path(&event) {
            event.prevent_default();
            guard.pending.set(Some(path));
        }
    });
    let added = window.add_event_listener_with_callback_and_bool(
        CLICK,
        on_click.as_ref().unchecked_ref(),
        true,
    );
    if added.is_ok() {
        on_click.forget();
    }
}

fn plain_click(event: &MouseEvent) -> bool {
    event.button() == MAIN_BUTTON
        && !event.default_prevented()
        && !(event.ctrl_key() || event.meta_key() || event.shift_key() || event.alt_key())
}

fn in_app_path(event: &MouseEvent) -> Option<String> {
    let anchor = event
        .target()?
        .dyn_into::<Element>()
        .ok()?
        .closest(ANCHOR)
        .ok()??;
    let opens_here = anchor
        .get_attribute(TARGET)
        .is_none_or(|target| target.is_empty() || target == SELF_TARGET);
    let path = anchor.get_attribute(HREF)?;
    (opens_here && !anchor.has_attribute(DOWNLOAD) && is_in_app(&path)).then_some(path)
}

fn is_in_app(href: &str) -> bool {
    href.starts_with('/') && !href.starts_with("//")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_of_the_app_are_in_app() {
        assert!(is_in_app("/folder/abc"));
    }

    #[test]
    fn other_sites_are_not_in_app() {
        assert!(!is_in_app("https://example.com/"));
        assert!(!is_in_app("//example.com/"));
    }
}

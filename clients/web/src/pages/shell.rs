use leptos::prelude::*;
use leptos_router::components::{Outlet, Redirect};

use client_core::disk_health::attention;
use protocol::{ServerAlert, features};

use super::{
    admin_disks::{alert_class, is_not_available_here},
    security::{FEW_RECOVERY_CODES, recovery_left},
    sidebar::Sidebar,
    viewer::FileViewer,
};
use crate::{
    events, load, route,
    session::{self, Auth},
};

#[component]
pub fn Shell(auth: Auth) -> impl IntoView {
    view! {
        <Show
            when=move || auth.user.get().is_some()
            fallback=|| view! { <Redirect path="/login" /> }
        >
            <div class="layout">
                <Sidebar auth />
                <div class="layout__main">
                    <FewRecoveryCodes auth />
                    <ServerAlertsBanner auth />
                    <Outlet />
                </div>
            </div>
            <FileViewer auth />
        </Show>
    }
}

#[component]
fn FewRecoveryCodes(auth: Auth) -> impl IntoView {
    let left = move || {
        auth.user.with(|me| {
            me.as_ref()
                .map(|me| me.second_factors)
                .filter(|factors| factors.totp && factors.recovery_codes_left <= FEW_RECOVERY_CODES)
                .map(|factors| factors.recovery_codes_left)
        })
    };
    move || {
        left().map(|left| {
            view! {
                <p class="alert alert--warning banner" role="status">
                    {recovery_left(left)}
                    " "
                    <leptos_router::components::A href=route::SETTINGS_PATH>
                        "Make new ones in Settings."
                    </leptos_router::components::A>
                </p>
            }
        })
    }
}

fn sees_server_alerts(auth: Auth) -> bool {
    auth.user
        .with(|me| me.as_ref().is_some_and(|me| me.is_admin))
        && session::client().supports(features::SERVER_ALERTS)
}

#[component]
fn ServerAlertsBanner(auth: Auth) -> impl IntoView {
    let alerts = RwSignal::new(Vec::<ServerAlert>::new());
    let resource = load::load(
        move || {
            let allowed = sees_server_alerts(auth);
            async move {
                if allowed {
                    session::client().server_alerts().await
                } else {
                    Ok(Vec::new())
                }
            }
        },
        move |result| match result {
            Ok(found) => alerts.set(found),
            Err(err) if is_not_available_here(&err) => alerts.set(Vec::new()),
            Err(err) => {
                // The Alerts card on the administration page shows the error; a banner on every
                // page only signs out an expired session.
                auth.fail(&err);
            }
        },
    );
    events::use_events(move |event| {
        if matches!(
            event,
            protocol::Event::ServerAlertsChanged | protocol::Event::Resync
        ) {
            resource.refetch();
        }
    });
    move || {
        alerts.with(|alerts| attention(alerts)).map(|attention| {
            view! {
                <p class=format!("{} banner", alert_class(attention.tone)) role="status">
                    {attention.message}
                    ". "
                    <leptos_router::components::A href=route::ADMIN_PATH>
                        "Open Server status."
                    </leptos_router::components::A>
                </p>
            }
        })
    }
}

#[component]
pub fn Tabs(children: Children) -> impl IntoView {
    view! {
        <nav class="tabs" aria-label="Sections of this page">
            {children()}
        </nav>
    }
}

#[component]
pub fn Tab(href: &'static str, icon: &'static str, label: &'static str) -> impl IntoView {
    view! {
        <leptos_router::components::A href=href exact=true attr:class="tabs__tab">
            <crate::icon::Icon name=icon />
            {label}
        </leptos_router::components::A>
    }
}

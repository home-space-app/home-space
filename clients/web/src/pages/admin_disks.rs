use leptos::{prelude::*, task::spawn_local};
use uuid::Uuid;

use api_client::ApiError;
use client_core::disk_health::{
    NO_CHANNEL, Tone, alert_label, alert_times, alert_tone, channel_outcome, collector_text,
    collector_tone, disk_details, disk_title, finding_tone, health_label, health_tone,
    open_alerts_text, reading_note, worst_first,
};
use protocol::{AlertTestResult, Disk, DisksOverview, ErrorCode, Event, ServerAlert};

use crate::{
    components::ErrorAlert,
    events, load,
    locale::now,
    session::{self, Auth},
};

const NO_REPORT: &str = "No smartctl output has been kept for this disk yet.";
const NOT_FOUND_STATUS: u16 = 404;
const LOADING: &str = "Loading…";

/// Administrators of other tenants get 404: server-wide facts are shown only to the operator's.
pub(super) fn is_not_available_here(err: &ApiError) -> bool {
    matches!(
        err,
        ApiError::Api {
            code: ErrorCode::NotFound,
            ..
        } | ApiError::Status {
            status: NOT_FOUND_STATUS,
            ..
        }
    )
}

pub(super) fn pill_class(tone: Tone) -> &'static str {
    match tone {
        Tone::Neutral => "pill",
        Tone::Success => "pill pill--success",
        Tone::Warning => "pill pill--warning",
        Tone::Danger => "pill pill--danger",
    }
}

pub(super) fn alert_class(tone: Tone) -> &'static str {
    match tone {
        Tone::Neutral => "alert",
        Tone::Success => "alert alert--success",
        Tone::Warning => "alert alert--warning",
        Tone::Danger => "alert alert--error",
    }
}

fn finding_class(tone: Tone) -> &'static str {
    match tone {
        Tone::Neutral | Tone::Success => "disk__finding",
        Tone::Warning => "disk__finding disk__finding--warning",
        Tone::Danger => "disk__finding disk__finding--danger",
    }
}

fn pretty_report(report: &serde_json::Value) -> String {
    serde_json::to_string_pretty(report).unwrap_or_else(|_| report.to_string())
}

fn refreshes_alerts(event: &Event) -> bool {
    matches!(event, Event::ServerAlertsChanged | Event::Resync)
}

#[component]
pub fn DisksCard(auth: Auth) -> impl IntoView {
    let overview = RwSignal::new(None::<DisksOverview>);
    let unavailable = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let resource = load::load(
        || async { session::client().disks().await },
        move |result| match result {
            Ok(mut loaded) => {
                worst_first(&mut loaded.disks);
                overview.set(Some(loaded));
                error.set(None);
            }
            Err(err) if is_not_available_here(&err) => unavailable.set(true),
            Err(err) => error.set(Some(auth.fail(&err))),
        },
    );
    events::use_events(move |event| {
        if refreshes_alerts(&event) {
            resource.refetch();
        }
    });
    let retired = Callback::new(move |id: Uuid| {
        overview.update(|overview| {
            if let Some(overview) = overview {
                overview.disks.retain(|disk| disk.id != id);
            }
        });
    });

    view! {
        <Show when=move || !unavailable.get()>
            <section class="card">
                <h2 class="card__title">"Disks"</h2>
                {move || overview.with(|overview| overview.as_ref().map(collector_view))}
                <ErrorAlert message=error />
                <ul class="disk-list">
                    <For
                        each=move || {
                            overview.with(|overview| {
                                overview
                                    .as_ref()
                                    .map(|overview| overview.disks.clone())
                                    .unwrap_or_default()
                            })
                        }
                        key=|disk| (disk.id, disk.last_seen, disk.health)
                        children=move |disk| {
                            view! { <DiskItem auth disk error on_retired=retired /> }
                        }
                    />
                </ul>
            </section>
        </Show>
    }
}

fn collector_view(overview: &DisksOverview) -> impl IntoView + use<> {
    let text = collector_text(overview.state, overview.collector.as_ref(), now());
    match collector_tone(overview.state) {
        Tone::Neutral => view! { <p class="card__subtitle">{text}</p> }.into_any(),
        tone => view! { <p class=alert_class(tone) role="status">{text}</p> }.into_any(),
    }
}

#[component]
fn DiskItem(
    auth: Auth,
    disk: Disk,
    error: RwSignal<Option<String>>,
    on_retired: Callback<Uuid>,
) -> impl IntoView {
    let id = disk.id;
    let title = disk_title(&disk);
    let health = health_tone(disk.health);
    let report_open = RwSignal::new(false);
    let report = RwSignal::new(None::<String>);
    view! {
        <li class="disk">
            <div class="disk__head">
                <span class="disk__title">{title.clone()}</span>
                <span class=pill_class(health)>{health_label(disk.health)}</span>
            </div>
            <p class="disk__details">{disk_details(&disk)}</p>
            {reading_note(&disk).map(|note| view! { <p class="disk__note">{note}</p> })}
            <ul class="disk__findings">
                {disk
                    .findings
                    .into_iter()
                    .map(|finding| {
                        let class = finding_class(finding_tone(finding.level));
                        view! { <li class=class>{finding.message}</li> }
                    })
                    .collect_view()}
            </ul>
            <div class="card__actions">
                <ReportToggle auth id open=report_open report error />
                <RetireDisk auth id title error on_retired />
            </div>
            <Show when=move || report_open.get()>
                <pre class="disk__report">
                    {move || report.get().unwrap_or_else(|| LOADING.to_owned())}
                </pre>
            </Show>
        </li>
    }
}

#[component]
fn ReportToggle(
    auth: Auth,
    id: Uuid,
    open: RwSignal<bool>,
    report: RwSignal<Option<String>>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let toggle = move |_| {
        let opening = !open.get_untracked();
        open.set(opening);
        if !opening || report.with_untracked(Option::is_some) {
            return;
        }
        spawn_local(async move {
            match session::client().disk_report(id).await {
                Ok(found) => report.set(Some(pretty_report(&found))),
                Err(err) if is_not_available_here(&err) => report.set(Some(NO_REPORT.to_owned())),
                Err(err) => {
                    open.set(false);
                    error.set(Some(auth.fail(&err)));
                }
            }
        });
    };
    let label = move || {
        if open.get() {
            "Hide smartctl output"
        } else {
            "Show smartctl output"
        }
    };
    view! {
        <button
            type="button"
            class="button button--small"
            aria-expanded=move || open.get().to_string()
            on:click=toggle
        >
            {label}
        </button>
    }
}

#[component]
fn RetireDisk(
    auth: Auth,
    id: Uuid,
    title: String,
    error: RwSignal<Option<String>>,
    on_retired: Callback<Uuid>,
) -> impl IntoView {
    let asking = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let retire = move |_| {
        busy.set(true);
        spawn_local(async move {
            let result = session::client().retire_disk(id).await;
            busy.set(false);
            asking.set(false);
            match result {
                Ok(_) => on_retired.run(id),
                Err(err) => error.set(Some(auth.fail(&err))),
            }
        });
    };
    view! {
        <Show
            when=move || asking.get()
            fallback=move || {
                view! {
                    <button
                        type="button"
                        class="button button--small"
                        on:click=move |_| asking.set(true)
                    >
                        "Mark as removed"
                    </button>
                }
            }
        >
            <span class="card__confirm">
                {format!(
                    "Was {title} taken out of the server? Its alerts are resolved and it is hidden.",
                )}
                <button
                    type="button"
                    class="button button--small"
                    on:click=move |_| asking.set(false)
                >
                    "Cancel"
                </button>
                <button
                    type="button"
                    class="button button--danger button--small"
                    disabled=move || busy.get()
                    on:click=retire
                >
                    "Mark as removed"
                </button>
            </span>
        </Show>
    }
}

#[component]
pub fn AlertsCard(auth: Auth) -> impl IntoView {
    let alerts = RwSignal::new(Vec::<ServerAlert>::new());
    let unavailable = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let resource = load::load(
        || async { session::client().server_alerts().await },
        move |result| match result {
            Ok(found) => {
                alerts.set(found);
                error.set(None);
            }
            Err(err) if is_not_available_here(&err) => unavailable.set(true),
            Err(err) => error.set(Some(auth.fail(&err))),
        },
    );
    events::use_events(move |event| {
        if refreshes_alerts(&event) {
            resource.refetch();
        }
    });
    let acknowledged = Callback::new(move |updated: ServerAlert| {
        alerts.update(|all| {
            if let Some(slot) = all.iter_mut().find(|alert| alert.id == updated.id) {
                *slot = updated;
            }
        });
    });

    view! {
        <Show when=move || !unavailable.get()>
            <section class="card">
                <h2 class="card__title">"Alerts"</h2>
                <p class="card__subtitle">{move || open_alerts_text(alerts.with(Vec::len))}</p>
                <ErrorAlert message=error />
                <ul class="server-alerts">
                    <For
                        each=move || alerts.get()
                        key=|alert| (alert.id, alert.last_seen, alert.level, alert.acknowledged_at)
                        children=move |alert| {
                            view! { <AlertItem auth alert error on_acknowledged=acknowledged /> }
                        }
                    />
                </ul>
                <TestNotification auth error />
            </section>
        </Show>
    }
}

#[component]
fn AlertItem(
    auth: Auth,
    alert: ServerAlert,
    error: RwSignal<Option<String>>,
    on_acknowledged: Callback<ServerAlert>,
) -> impl IntoView {
    let id = alert.id;
    let busy = RwSignal::new(false);
    let acknowledge = move |_| {
        busy.set(true);
        spawn_local(async move {
            let result = session::client().acknowledge_alert(id).await;
            busy.set(false);
            match result {
                Ok(updated) => on_acknowledged.run(updated),
                Err(err) => error.set(Some(auth.fail(&err))),
            }
        });
    };
    let times = alert_times(&alert, now());
    view! {
        <li class="server-alert">
            <span class=pill_class(alert_tone(alert.level))>{alert_label(alert.level)}</span>
            <span class="server-alert__text">
                <span class="server-alert__message">{alert.message}</span>
                <span class="server-alert__times">{times}</span>
            </span>
            {alert
                .acknowledged_at
                .is_none()
                .then(|| {
                    view! {
                        <button
                            type="button"
                            class="button button--small"
                            disabled=move || busy.get()
                            on:click=acknowledge
                        >
                            "Acknowledge"
                        </button>
                    }
                })}
        </li>
    }
}

#[component]
fn TestNotification(auth: Auth, error: RwSignal<Option<String>>) -> impl IntoView {
    let sending = RwSignal::new(false);
    let sent = RwSignal::new(None::<AlertTestResult>);
    let send = move |_| {
        sending.set(true);
        spawn_local(async move {
            let result = session::client().send_test_alert().await;
            sending.set(false);
            match result {
                Ok(outcome) => sent.set(Some(outcome)),
                Err(err) => error.set(Some(auth.fail(&err))),
            }
        });
    };
    view! {
        <div class="card__actions">
            <button
                type="button"
                class="button button--small"
                disabled=move || sending.get()
                on:click=send
            >
                "Send test notification"
            </button>
        </div>
        {move || sent.get().map(|outcome| view! { <TestOutcome outcome /> })}
    }
}

#[component]
fn TestOutcome(outcome: AlertTestResult) -> impl IntoView {
    if outcome.channels.is_empty() {
        return view! { <p class="alert alert--warning" role="status">{NO_CHANNEL}</p> }.into_any();
    }
    view! {
        <ul class="channel-results" role="status">
            {outcome
                .channels
                .iter()
                .map(|channel| {
                    let (tone, text) = channel_outcome(channel);
                    view! { <li class=alert_class(tone)>{text}</li> }
                })
                .collect_view()}
        </ul>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_missing_page_means_the_feature_is_not_available_here() {
        let not_found = ApiError::Api {
            code: ErrorCode::NotFound,
            message: String::new(),
        };
        assert!(is_not_available_here(&not_found));
        assert!(!is_not_available_here(&ApiError::Unauthorized));
    }

    #[test]
    fn tones_map_to_the_existing_pill_and_alert_styles() {
        assert_eq!(pill_class(Tone::Danger), "pill pill--danger");
        assert_eq!(alert_class(Tone::Danger), "alert alert--error");
    }

    #[test]
    fn the_report_is_indented_for_reading() {
        assert_eq!(
            pretty_report(&json!({ "smart_status": { "passed": true } })),
            "{\n  \"smart_status\": {\n    \"passed\": true\n  }\n}"
        );
    }

    #[test]
    fn alert_changes_and_reconnects_refresh_the_cards() {
        assert!(refreshes_alerts(&Event::ServerAlertsChanged));
        assert!(refreshes_alerts(&Event::Resync));
        assert!(!refreshes_alerts(&Event::TrashChanged));
    }
}
